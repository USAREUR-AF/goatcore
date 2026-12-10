// SPDX-License-Identifier: Apache-2.0
//
// Portal HTTP client for goat-zenoh-portal's vendor + topic + schema
// surface. Used by:
//   - panoscope's descriptor cache (fetch_fds)
//   - stethoscope's registration / schema-body checks (list_topics,
//     get_topic, list_schemas, fetch_fds)
//
// Auth: every endpoint is Bearer-token gated. The client is constructed
// with an operator API key (env-driven on each consumer's side); empty
// key returns a Disabled client whose every call yields
// `FetchOutcome::Disabled` / `Err(PortalError::Disabled)`. Graceful for
// partial deploys where the key isn't wired yet.
//
// Endpoints (per ops/goat-zenoh-portal/internal/api/server.go):
//   GET /api/orgs/{anchor}/topics            (legacy alias: /api/vendors/...)
//   GET /api/orgs/{anchor}/topics/{id}
//   GET /api/orgs/{anchor}/topics/{id}/schemas
//   GET /api/schemas/{key...}     (catch-all by key_pattern)
//
// ADR 1052 Phase 2: this client prefers the `/api/orgs*` surface and falls
// back to the deprecated `/api/vendors*` on a 404 from an un-migrated portal
// (the segment is probed once per client by `seg()`). The listing response is
// dual-read (`orgs` preferred, `vendors` fallback). See
// docs/design/vendor-to-org-machine-rename.md.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::warn;

mod access;
mod audit;
mod error;
mod grants;
mod keys;
mod machines;
mod onboarding;
mod org_registry;
mod repo_access;
mod topics;
mod vendors;

pub use access::*;
pub use audit::*;
pub use error::*;
pub use grants::*;
pub use keys::*;
pub use machines::*;
pub use onboarding::*;
pub use org_registry::*;
pub use repo_access::*;
pub use topics::*;
pub use vendors::*;

fn is_zero_i64(n: &i64) -> bool {
    *n == 0
}

#[derive(Clone)]
pub struct PortalClient {
    inner: Option<PortalInner>,
}

#[derive(Clone)]
struct PortalInner {
    http: Client,
    repair_resolve: Option<(String, std::net::SocketAddr)>,
    repair_actor: Option<reqwest::header::HeaderValue>,
    base_url: String,
    // The base URL for the onboarding surface (`/api/onboard/*`). The onboarding
    // engine moved from the data-fabric portal to goat-id-console
    // (docs/design/onboarding-extraction-plan.md), so `goat admin invite/queue`
    // must target the console while the cert-mint (`/api/orgs`) + whoami + access
    // calls stay on the portal `base_url`. Defaults to `base_url` (back-compat: a
    // profile without an `onboard_endpoint` keeps the pre-cutover behaviour);
    // overridden by [`PortalClient::with_onboard_endpoint`].
    onboard_base_url: String,
    // True once a distinct onboard endpoint was configured via
    // `with_onboard_endpoint`. Defaults to false so a client built
    // without an override reads as "fallback in play".
    onboard_endpoint_configured: bool,
    api_key: String,
    // Resolved-once API segment for the org/vendor surface (ADR 1052 Phase 2):
    // `true` once we've confirmed the portal serves `/api/orgs*`, `false` if it
    // only serves the legacy `/api/vendors*`. Arc<OnceLock> so the cloneable
    // Inner shares one cell. See `seg()`.
    orgs_seg: Arc<OnceLock<bool>>,
}

/// Default portal request timeout (seconds). Sized for a degraded tactical
/// mesh where a round-trip to the portal can take ~10 s; override with
/// `GOAT_PORTAL_TIMEOUT_SECS`.
pub const DEFAULT_PORTAL_TIMEOUT_SECS: u64 = 20;

/// Resolve the portal request timeout: `GOAT_PORTAL_TIMEOUT_SECS` if set to a
/// positive integer, else [`DEFAULT_PORTAL_TIMEOUT_SECS`].
fn portal_timeout_secs() -> u64 {
    std::env::var("GOAT_PORTAL_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_PORTAL_TIMEOUT_SECS)
}

/// The resolved portal request budget as a [`Duration`] — the single source of
/// truth for "how long are we willing to wait on the portal". [`PortalClient`]
/// applies this internally; any caller that wraps a portal call in its own
/// outer timeout (e.g. `goat doctor`'s step-4 probe) MUST use this same value,
/// or the two disagree and a slow-but-healthy portal gets reported as down.
pub fn portal_timeout() -> Duration {
    Duration::from_secs(portal_timeout_secs())
}

impl PortalClient {
    /// Build a client. `base_url` is the portal origin (e.g.
    /// `https://portal.example.net`; `api_key` is
    /// the operator Bearer token. Either-empty → disabled client.
    ///
    /// The request timeout defaults to [`DEFAULT_PORTAL_TIMEOUT_SECS`] and is
    /// overridable via `GOAT_PORTAL_TIMEOUT_SECS`. The old 5 s budget was
    /// tuned for a LAN-fast portal; over a degraded tactical mesh the portal
    /// answers but a single round-trip can take ~10 s (~3 s RTT with
    /// 50 % loss gives a 9 s response), so a 5 s client times out on a
    /// portal that is actually up and surfaces it as a false "unreachable". A
    /// generous ceiling costs nothing on a fast network — calls still return
    /// in ms — and is the difference between names+perms loading or not at the
    /// edge.
    pub fn new(base_url: String, api_key: String) -> Self {
        if base_url.is_empty() || api_key.is_empty() {
            return Self { inner: None };
        }
        let timeout = portal_timeout();
        let http = Client::builder()
            .timeout(timeout)
            // Connect (incl. the TLS handshake) is the slow leg on a lossy
            // mesh; allow it the full budget rather than a separate shorter
            // one, so a slow-but-up portal isn't cut off mid-handshake.
            .connect_timeout(timeout)
            .build()
            .unwrap_or_else(|_| Client::new());
        let base_url = base_url.trim_end_matches('/').to_string();
        Self {
            inner: Some(PortalInner {
                http,
                repair_resolve: None,
                repair_actor: None,
                // Onboard defaults to the portal origin; a profile with a distinct
                // `onboard_endpoint` re-points it via with_onboard_endpoint().
                onboard_base_url: base_url.clone(),
                onboard_endpoint_configured: false,
                base_url,
                api_key,
                orgs_seg: Arc::new(OnceLock::new()),
            }),
        }
    }

    /// Re-point the onboarding surface (`/api/onboard/*`) at a distinct origin —
    /// goat-id-console, which owns the onboarding engine post-cutover
    /// (docs/design/onboarding-extraction-plan.md). The portal `base_url` still
    /// serves the cert-mint (`/api/orgs`), whoami, and access surfaces. A CLI
    /// mint against the *portal's* onboard path would land in the portal store
    /// that nothing reads anymore, so re-pointing here is what makes
    /// `goat admin invite`/`queue` land in the live console store. Empty `url`
    /// or a disabled client is a no-op (keeps the base_url default).
    pub fn with_onboard_endpoint(mut self, url: &str) -> Self {
        let url = url.trim().trim_end_matches('/');
        if url.is_empty() {
            return self;
        }
        if let Some(inner) = self.inner.as_mut() {
            inner.onboard_base_url = url.to_string();
            inner.onboard_endpoint_configured = true;
        }
        self
    }

    /// Pin `host` to `addr` for this client's connections (reqwest
    /// `ClientBuilder::resolve`) — the goat-cli name-fallback resolver
    /// (ADR 1082) applies this ONLY after live DNS already failed and a
    /// validly-signed name snapshot answered, so live DNS is never
    /// shadowed. TLS SNI + certificate verification still use the
    /// hostname; only the socket address is overridden. No-op on a
    /// disabled client or a builder failure (keeps the default client).
    pub fn with_resolve(mut self, host: &str, addr: std::net::SocketAddr) -> Self {
        if let Some(inner) = self.inner.as_mut() {
            inner.repair_resolve = Some((host.to_owned(), addr));
            let timeout = Duration::from_secs(portal_timeout_secs());
            if let Ok(http) = Client::builder()
                .timeout(timeout)
                .connect_timeout(timeout)
                .resolve(host, addr)
                .build()
            {
                inner.http = http;
            }
        }
        self
    }

    pub fn is_enabled(&self) -> bool {
        self.inner.is_some()
    }

    /// Name the human operator behind this client's shared operator key. Every
    /// request then carries the delegated-attribution header
    /// `X-Goat-Operator-Actor`, so portal-side sponsor/actor attribution
    /// records the person, not the shared "operator" label. The portal
    /// honors the header only for operator principals — holding the operator
    /// key is the trust boundary. The generic `operator` fallback is skipped
    /// (it adds nothing over the server default), as is a handle the header
    /// can't carry.
    pub fn with_operator_actor(mut self, actor: &str) -> Self {
        let actor = actor.trim();
        if actor.is_empty() || actor == "operator" {
            return self;
        }
        if let Some(inner) = self.inner.as_mut() {
            if let Ok(v) = reqwest::header::HeaderValue::from_str(actor) {
                inner.repair_actor = Some(v.clone());
                let mut headers = reqwest::header::HeaderMap::new();
                headers.insert("x-goat-operator-actor", v);
                let timeout = portal_timeout();
                if let Ok(http) = Client::builder()
                    .timeout(timeout)
                    .connect_timeout(timeout)
                    .default_headers(headers)
                    .build()
                {
                    inner.http = http;
                }
            }
        }
        self
    }

    /// The portal's base URL (e.g. `https://portal.example.net`). Used
    /// by goat-cli's `--narrate` to render the `POST <path>` line.
    /// Returns `None` if the client is disabled.
    pub fn base_url(&self) -> Option<&str> {
        self.inner.as_ref().map(|i| i.base_url.as_str())
    }

    /// The base URL the onboarding surface (`/api/onboard/*`) targets — the
    /// console post-cutover, or the portal `base_url` when no separate
    /// onboard endpoint was configured. Returns `None` if the client is
    /// disabled.
    pub fn onboard_base_url(&self) -> Option<&str> {
        self.inner.as_ref().map(|i| i.onboard_base_url.as_str())
    }

    /// True when this client is enabled and its onboard surface still falls
    /// back to the portal `base_url` (no distinct onboard endpoint was
    /// configured). Disabled clients report `false` so profile-missing paths
    /// stay clean.
    pub fn onboard_endpoint_is_fallback(&self) -> bool {
        self.inner
            .as_ref()
            .map(|inner| !inner.onboard_endpoint_configured)
            .unwrap_or(false)
    }

    /// Resolve (once, cached) the API path segment for the org/vendor surface
    /// (ADR 1052 Phase 2). Prefers the `orgs` surface; falls back to the
    /// deprecated `vendors` on a 404 from an un-migrated portal. The fleet is
    /// mixed during the migration window (some portals serve `/api/orgs*`, others may
    /// still be vendor-only), and the same client binary talks to either — so
    /// the segment is probed per client, not compiled in. A network error on
    /// the probe falls back to `vendors`, which every portal still serves.
    async fn seg(&self, inner: &PortalInner) -> &'static str {
        if let Some(&orgs) = inner.orgs_seg.get() {
            return if orgs { "orgs" } else { "vendors" };
        }
        let probe = format!("{}/api/orgs", inner.base_url);
        let orgs = match inner
            .http
            .get(&probe)
            .bearer_auth(&inner.api_key)
            .send()
            .await
        {
            // 404 ⇒ the portal doesn't register /api/orgs (legacy). Any other
            // status (200/401/403/5xx) ⇒ the route exists; use it.
            Ok(r) => r.status() != StatusCode::NOT_FOUND,
            Err(_) => false,
        };
        let _ = inner.orgs_seg.set(orgs);
        if orgs {
            "orgs"
        } else {
            "vendors"
        }
    }

    /// Build a `/api/<orgs|vendors><suffix>` URL with the resolved segment.
    /// `suffix` is the path AFTER the segment (e.g. `/{anchor}/topics`), or
    /// `""` for the bare listing.
    async fn vurl(&self, inner: &PortalInner, suffix: &str) -> String {
        format!("{}/api/{}{}", inner.base_url, self.seg(inner).await, suffix)
    }

    /// One JSON call against a portal route this client has no typed method
    /// for: `method` on `path` (starting `/api/`, query included), an optional
    /// JSON body, the decoded JSON answer (`null` for an empty 2xx). A non-2xx
    /// answer is [`PortalError::HttpWithBody`] when the body carried a message
    /// (its `error.code` kept), so a caller can map refusals by code. Used by
    /// `goat carriage` (ADR 1251), whose routes are new and versioned in one
    /// place (pod-carriage-and-provenance.md §7.5).
    pub async fn call_json(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}{}", inner.base_url, path);
        let mut req = inner.http.request(method, &url).bearer_auth(&inner.api_key);
        if let Some(b) = body {
            req = req.json(b);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        if !resp.status().is_success() {
            warn!(url = %url, status = %resp.status(), "call_json non-2xx");
            return Err(non_2xx(resp).await);
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(serde_json::Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|e| PortalError::Decode(e.to_string()))
    }

    /// `GET /api/health` — lightweight liveness probe. Returns Ok on
    /// any 2xx. Used by `goat status` to render a single portal-
    /// liveness glyph; deliberately ignores the response body so it
    /// doesn't have to track portal-schema drift.
    pub async fn health(&self) -> Result<(), PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/health", inner.base_url);
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(PortalError::http(resp.status(), &resp))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Onboarding-extraction cutover: the onboard surface (`/api/onboard/*`) can
    // target a distinct origin (goat-id-console) while the portal `base_url`
    // keeps the cert-mint/whoami/access surfaces. Default = same as base_url
    // (back-compat); with_onboard_endpoint re-points only the onboard surface.
    #[test]
    fn onboard_endpoint_defaults_to_base_then_repoints() {
        let portal = "https://portal.zagros.netbird.zagros.example";
        let console = "https://onboard.zagros.netbird.zagros.example";

        // No override: onboard falls back to the portal base (pre-cutover).
        let c = PortalClient::new(portal.to_string(), "k".to_string());
        assert_eq!(c.base_url(), Some(portal));
        assert_eq!(c.onboard_base_url(), Some(portal));
        assert!(c.onboard_endpoint_is_fallback());

        // Re-pointed: onboard surface moves, portal base is untouched. Trailing
        // slash is trimmed to match the base_url normalization.
        let c = PortalClient::new(portal.to_string(), "k".to_string())
            .with_onboard_endpoint(&format!("{console}/"));
        assert_eq!(c.base_url(), Some(portal));
        assert_eq!(c.onboard_base_url(), Some(console));
        assert!(!c.onboard_endpoint_is_fallback());

        // Empty override is a no-op (keeps the base fallback).
        let c = PortalClient::new(portal.to_string(), "k".to_string()).with_onboard_endpoint("  ");
        assert_eq!(c.onboard_base_url(), Some(portal));
        assert!(c.onboard_endpoint_is_fallback());

        // Disabled client (empty key) stays disabled through the builder.
        let c = PortalClient::new(portal.to_string(), String::new()).with_onboard_endpoint(console);
        assert!(!c.is_enabled());
        assert_eq!(c.onboard_base_url(), None);
        assert!(!c.onboard_endpoint_is_fallback());
    }

    #[tokio::test]
    async fn missing_api_key_disables_client() {
        let c = PortalClient::new("https://portal.example".into(), String::new());
        assert!(!c.is_enabled());
    }

    #[tokio::test]
    async fn disabled_client_short_circuits_rekey() {
        let c = PortalClient::new(String::new(), String::new());
        assert!(matches!(
            c.rekey_vendor("acme").await,
            Err(PortalError::Disabled)
        ));
    }
}
