//! Who can reach what (the access views) and probation holds.

use super::*;

/// One anomaly-probation entry (ADR 1068). Mirrors the portal's
/// `registry.Probation` (internal/registry/probation.go).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Probation {
    #[serde(default)]
    pub id: String,
    /// The held entity's stable reference. `ref` is a Rust keyword, so the
    /// field is `ref_` mapped to the wire `ref`.
    #[serde(default, rename = "ref")]
    pub ref_: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub held_at: i64,
    #[serde(default)]
    pub held_by: String,
    #[serde(default)]
    pub cure_by: i64,
    #[serde(default)]
    pub disposition: String,
    #[serde(default)]
    pub decided_by: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub expired: bool,
}

/// `POST /api/access/probation` body — hold an entity.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ProbationHold {
    #[serde(rename = "ref")]
    pub ref_: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub cure_by: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

/// `GET /api/access/probation` envelope.
#[derive(Debug, Clone, Default, Deserialize)]
struct ProbationList {
    #[serde(default)]
    probation: Vec<Probation>,
}

/// `POST /api/access/probation/{id}/decide` result.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ProbationDecided {
    #[serde(default)]
    pub disposition: String,
    #[serde(default)]
    pub next: String,
}

/// One write/read permission with its deciding layer + record. Mirrors the
/// portal's `access.Access` (internal/access/query.go).
#[derive(Debug, Clone, Deserialize)]
pub struct AccessEntry {
    #[serde(default)]
    pub topic: String,
    #[serde(default)]
    pub layer: String,
    #[serde(default)]
    pub reason: String,
}

/// `GET /api/access/who` result — the forward query.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AccessWho {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub resolved: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub state: String,
    /// Identity-grammar affiliation (ADR 1043): org kind. Empty = none declared.
    #[serde(default)]
    pub affiliation: String,
    /// Org nation (ISO code). Empty = none declared.
    #[serde(default)]
    pub nation: String,
    /// Why a stray didn't reconcile (untracked / unregistered-key /
    /// no-declared-member). Empty for non-strays.
    #[serde(default)]
    pub recon_reason: String,
    #[serde(default)]
    pub on_mesh: bool,
    /// Where a person's on-mesh answer came from: `peer` (their own enrolled
    /// device, matched by the peer-name custody link) / `org` (org-spine
    /// roll-up — describes the org, not the person) / `none` (nothing
    /// attributable — render "unattributed", never a confident "no").
    /// Empty for non-person identities and pre-field portals.
    #[serde(default)]
    pub mesh_attribution: String,
    /// HOW this person's write anchor was attributed to them: `recorded`
    /// (slots.identity_id, stamped at onboard — ground truth) or `tag-join`
    /// (the slot alias equals the identity's org short-tag — a NAME join, and
    /// coarse: org-mates sharing a tag share the anchor). Empty on a
    /// pre-field portal or when no anchor resolved.
    ///
    /// A consumer that renders an anchor without this distinction is telling
    /// an operator that ownership is a fact when it may be a guess — the
    /// indistinguishability ADR 1051 and the fragility audit added
    /// the recorded linkage to retire.
    #[serde(default)]
    pub anchor_linkage: String,
    #[serde(default)]
    pub writes: Vec<AccessEntry>,
    #[serde(default)]
    pub reads: Vec<AccessEntry>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// One identity's slim cross-layer summary from `GET /api/access/roster`.
/// Mirrors the portal's `access.RosterRow` (internal/access/query.go): the
/// W/R counts + reconcile state + on-mesh / last-activity for the bulk roster,
/// so the CLI renders the whole fleet's permissions from one call.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AccessRosterEntry {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub state: String,
    /// Identity-grammar affiliation (ADR 1043): org kind `vendor`/`organic`/
    /// `partner`. Empty = none declared (rendered `·`, never guessed).
    #[serde(default)]
    pub affiliation: String,
    /// Org nation (ISO code). Empty = none declared.
    #[serde(default)]
    pub nation: String,
    /// Why a stray (state=out_of_band) didn't reconcile: `untracked` /
    /// `unregistered-key` / `no-declared-member`. Empty for non-strays. The
    /// safe-sweep signal — `unregistered-key` is the "don't blind-cut" class.
    #[serde(default)]
    pub recon_reason: String,
    #[serde(default)]
    pub on_mesh: bool,
    /// See [`AccessWho::mesh_attribution`]: `peer` / `org` / `none` (persons only).
    #[serde(default)]
    pub mesh_attribution: String,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub last_seen_unix: i64,
    #[serde(default)]
    pub writes: usize,
    #[serde(default)]
    pub reads: usize,
    #[serde(default)]
    pub write_anchor: String,
    /// Furthest onboarding step with positive evidence behind it, keyed off
    /// this row's write anchor (the portal's `/api/progress` `stage`
    /// vocabulary: `registered` → `bundle-minted` → `bundle-downloaded` →
    /// `mesh-enrolled` → `topics-registered` → `hello-world-published` →
    /// `publishing`).
    ///
    /// Empty means the portal found no progress row for the anchor, OR the
    /// portal predates the field — render that as UNKNOWN, never as "did not
    /// start". The COP carries it so "who is here" and "who never finished
    /// arriving" are one question rather than two surfaces.
    #[serde(default)]
    pub onboarding_stage: String,
}

/// `GET /api/access/roster` result — the bulk forward query over every
/// identity-bearing spine node, one summary row each.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AccessRoster {
    #[serde(default)]
    pub rows: Vec<AccessRosterEntry>,
    #[serde(default)]
    pub notes: Vec<String>,
    /// Declared-registry provenance (roster.json's `generated_at` +
    /// `source_digest`), so the CLI can report roster age and detect a portal
    /// serving a stale copy. `None` when the portal predates the stamp.
    #[serde(default)]
    pub freshness: Option<RosterFreshness>,
}

/// Provenance of the declared registry the portal reconciled against. Mirrors
/// the portal's `access.RosterFreshness` (internal/access/query.go).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RosterFreshness {
    #[serde(default)]
    pub generated_at: String,
    #[serde(default)]
    pub source_digest: String,
    #[serde(default)]
    pub member_count: i64,
    #[serde(default)]
    pub loaded_unix: i64,
}

/// `GET /api/whoami` result — the caller's own resolved principal.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Whoami {
    #[serde(default)]
    pub operator: bool,
    /// Person handle for a per-person operator key; empty for
    /// vendor/org principals.
    #[serde(default)]
    pub actor: String,
    /// Org prefix for a vendor/org principal; empty for operators.
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub alias: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AccessWriter {
    #[serde(default)]
    pub identity: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub layer: String,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AccessReader {
    #[serde(default)]
    pub identity: String,
    #[serde(default)]
    pub layer: String,
    #[serde(default)]
    pub reason: String,
}

/// `GET /api/access/topic` result — the reverse query.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AccessTopic {
    #[serde(default)]
    pub topic: String,
    #[serde(default)]
    pub found: bool,
    #[serde(default)]
    pub writers: Vec<AccessWriter>,
    #[serde(default)]
    pub readers: Vec<AccessReader>,
    #[serde(default)]
    pub receivers: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// One layer's verdict in a why-trace.
#[derive(Debug, Clone, Deserialize)]
pub struct AccessStep {
    #[serde(default)]
    pub layer: String,
    #[serde(default)]
    pub verdict: String,
    #[serde(default)]
    pub reason: String,
}

/// `GET /api/access/why` result — the single allow/deny trace.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AccessWhy {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub topic: String,
    #[serde(default)]
    pub resolved: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub write_verdict: String,
    #[serde(default)]
    pub read_verdict: String,
    #[serde(default)]
    pub steps: Vec<AccessStep>,
    #[serde(default)]
    pub notes: Vec<String>,
}

impl PortalClient {
    /// `POST /api/access/peers` — batch resolve NetBird peer names to the
    /// person who owns each (ADR-free; `peer-identity-resolution.md` Option B,
    /// live).
    ///
    /// Resolution parses the deterministic peer name minted at onboard
    /// (`peer-<handle>[-<tag>]-<site>-<date>`) and looks the handle up in the
    /// registry — deterministic, not fuzzy. Peers whose names do NOT follow
    /// that convention resolve to nothing, and that is the honest answer: the
    /// name carries no handle, so nothing can be inferred from it.
    ///
    /// Returns the raw per-name object so a caller can read `handle`,
    /// `deep_links.id_console_user` (which embeds the Ory identity id), or
    /// whatever the portal adds later, without this client gating the shape.
    pub async fn access_peers(
        &self,
        names: &[String],
    ) -> Result<std::collections::HashMap<String, serde_json::Value>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        if names.is_empty() {
            return Ok(Default::default());
        }
        let url = format!("{}/api/access/peers", inner.base_url);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(&serde_json::json!({ "netbird_names": names }))
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        if !resp.status().is_success() {
            let s = resp.status();
            warn!(url = %url, status = %s, "access_peers non-2xx");
            return Err(PortalError::http(s, &resp));
        }
        resp.json()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))
    }

    /// `GET /api/access/who?id=<identity>` — Data-Access COP forward query
    /// (what this identity may write/read + the reason at each layer). The
    /// portal is self-or-operator scoped: a vendor token may query only its
    /// own prefix, else `Err(Http { status: 403 })`.
    pub async fn access_who(&self, id: &str) -> Result<AccessWho, PortalError> {
        self.access_get("who", &[("id", id)]).await
    }

    /// `GET /api/access/topic?key=<key>` — reverse query (who may write/read
    /// this topic + who receives it if released). Operator-only server-side.
    pub async fn access_topic(&self, key: &str) -> Result<AccessTopic, PortalError> {
        self.access_get("topic", &[("key", key)]).await
    }

    /// `GET /api/access/roster` — the BULK forward query: a slim cross-layer
    /// summary (W/R counts + reconcile state + on-mesh / last-activity) for
    /// every identity, assembled once. The responsiveness path for `goat who`:
    /// one call seeds the whole roster instead of one `who` round-trip per
    /// selected row over the lossy mesh. Operator-only server-side.
    pub async fn access_roster(&self) -> Result<AccessRoster, PortalError> {
        self.access_get("roster", &[]).await
    }

    /// `GET /api/access/why?id=<identity>&key=<key>` — single allow/deny
    /// trace across mesh → identity → Zenoh ACL → release. Self-or-operator
    /// scoped on `id`.
    pub async fn access_why(&self, id: &str, key: &str) -> Result<AccessWhy, PortalError> {
        self.access_get("why", &[("id", id), ("key", key)]).await
    }

    /// Shared GET+decode for the `/api/access/*` read surface.
    /// `GET /api/whoami` — resolve the presented key's OWN principal
    /// (org prefix / alias for a vendor key; actor handle for a per-person
    /// operator key). The CLI's `me` selector resolves through this.
    pub async fn whoami(&self) -> Result<Whoami, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/whoami", inner.base_url);
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    async fn access_get<T: for<'de> Deserialize<'de>>(
        &self,
        sub: &str,
        params: &[(&str, &str)],
    ) -> Result<T, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/{}", inner.base_url, sub);
        let resp = inner
            .http
            .get(&url)
            .query(params)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => {
                warn!(sub, url = %url, status = %s, "access_get non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `GET /api/access/probation` — the anomaly-probation list (ADR 1068).
    /// `all=false` returns just the open (undecided) entries; `all=true` the
    /// full history. Operator-only server-side.
    pub async fn probation_list(&self, all: bool) -> Result<Vec<Probation>, PortalError> {
        let params: &[(&str, &str)] = if all { &[("all", "true")] } else { &[] };
        let resp: ProbationList = self.access_get("probation", params).await?;
        Ok(resp.probation)
    }

    /// `POST /api/access/probation` — hold an entity on probation. `409` maps to
    /// `PortalError::Http` (already held). Operator-only.
    pub async fn probation_hold(&self, req: &ProbationHold) -> Result<Probation, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/probation", inner.base_url);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(req)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK | StatusCode::CREATED => resp
                .json::<Probation>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `POST /api/access/probation/{id}/decide` — record a terminal disposition
    /// (`repaired` | `purged`) + note. Returns the recorded decision + the
    /// suggested follow-up command. Operator-only.
    pub async fn probation_decide(
        &self,
        id: &str,
        disposition: &str,
        note: &str,
    ) -> Result<ProbationDecided, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/probation/{}/decide", inner.base_url, id);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(&serde_json::json!({ "disposition": disposition, "note": note }))
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<ProbationDecided>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => Err(PortalError::http(s, &resp)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1309 — reqwest was built with `default-features = false` and no
    /// `gzip` feature, so the client never sent `Accept-Encoding: gzip`
    /// and a gzip-compressing portal response would have been handed to
    /// `resp.json()` as raw, undecoded bytes (a decode error, not silent
    /// corruption, but still a request that should have worked). This
    /// proves both halves: the request carries the header, and a
    /// gzip-encoded response decodes transparently.
    #[tokio::test]
    async fn whoami_requests_gzip_and_decodes_a_gzip_response() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            loop {
                let mut buf = [0; 1024];
                let n = socket.read(&mut buf).await.unwrap();
                assert_ne!(n, 0);
                bytes.extend_from_slice(&buf[..n]);
                assert!(bytes.len() < 16384);
                if bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let request = String::from_utf8(bytes).unwrap();

            let body = br#"{"operator":true,"actor":"fixture","vendor":"","display_name":"Fixture Operator","alias":"fixture"}"#;
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(body).unwrap();
            let gz = encoder.finish().unwrap();

            let mut response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                gz.len()
            )
            .into_bytes();
            response.extend_from_slice(&gz);
            socket.write_all(&response).await.unwrap();
            request
        });

        let client = PortalClient::new(format!("http://{addr}"), "fixture-key".into());
        let who = tokio::time::timeout(std::time::Duration::from_secs(5), client.whoami())
            .await
            .unwrap()
            .expect("gzip-encoded whoami response decodes");

        let request = tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
        let headers = request.to_ascii_lowercase();
        assert!(
            headers
                .lines()
                .any(|l| l.starts_with("accept-encoding:") && l.contains("gzip")),
            "request did not carry an Accept-Encoding header with gzip:\n{request}"
        );
        assert_eq!(who.actor, "fixture");
        assert_eq!(who.display_name, "Fixture Operator");
    }
}
