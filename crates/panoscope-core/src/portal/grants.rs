//! Topic grants, co-publishing, multi-publisher topics, audiences and govern admins.

use super::*;

/// A preemptive data-access grant to create (ADR 1075 §12, data-access
/// program D1). `grantee_kind` is "org" | "principal"; `effective_to` is an
/// optional unix expiry. Mirrors the portal `POST /api/access/grants` body.
#[derive(Debug, Clone, Serialize)]
pub struct GrantSpec {
    pub producer: String,
    pub grantee_kind: String,
    pub grantee_id: String,
    pub justification: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_to: Option<i64>,
}

/// Add a publisher to a REGISTERED multi-publisher topic (ADR 1105,
/// PUBSUB-ORG-ADMIN). Lets a second same-org member (`writer`) also publish the
/// multi-publisher topic identified by `multipub_topic_id`. Single-owner roots
/// are never involved — co-publish only ever targets a deliberately-created
/// multi-publisher topic.
/// Mirrors the portal `POST /api/access/co-publish` body; the server enforces
/// at-most-own-org (`data.govern.org`) and records the audit.
#[derive(Debug, Clone, Serialize)]
pub struct CoPublishSpec {
    pub writer: String,
    pub multipub_topic_id: String,
    pub justification: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_to: Option<i64>,
}

/// Create a multi-publisher topic for an org (ADR 1105, PUBSUB-ORG-ADMIN)
/// — a deliberate govern-admin act. Mirrors the portal
/// `POST /api/access/multipub-topics` body; the server enforces at-most-own-org
/// on `org` and records the audit.
#[derive(Debug, Clone, Serialize)]
pub struct MultipubTopicSpec {
    pub org: String,
    pub display_name: String,
    pub justification: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persist: Option<bool>,
}

/// A multipub-topic row as the portal returns it (`POST`/`GET
/// /api/access/multipub-topics`). The `MULTI-PUBLISHER` class marker + owning
/// `org` are the discoverability surface; `publishers` is populated on the list
/// read (the declared writer anchors), empty on a create response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultipubTopicRow {
    pub topic_id: String,
    pub org: String,
    pub pool_handle: String,
    pub key_base: String,
    pub display_name: String,
    #[serde(default)]
    pub persist: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub class: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub publishers: Vec<String>,
}

/// A grant row as the portal returns it (subset consumed by the CLI).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantRow {
    pub id: String,
    pub grantee_kind: String,
    pub grantee_id: String,
    pub producer: String,
    #[serde(default)]
    pub justification: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub effective_to: Option<i64>,
    // Additive: the grant action ("write" for a co-publish grant). `serde(default)`
    // keeps this backward-compatible with view/read grant rows that omit it.
    #[serde(default)]
    pub action: String,
}

/// The derived machine-plane audience for one release-set, as
/// `GET /api/access/audience` returns it (mirrors the portal's audienceResponse).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudienceRow {
    pub release_set: String,
    #[serde(default)]
    pub members: Vec<String>,
    #[serde(default)]
    pub derived_at: String,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// One governance-admin nomination row (ADR 1102 decision 1 / U9).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GovernAdminRow {
    pub id: String,
    pub org: String,
    pub identity_id: String,
    #[serde(default)]
    pub nominated_by: String,
    #[serde(default)]
    pub justification: String,
    #[serde(default)]
    pub status: String,
}

/// `GET /api/access/govern-admins` result: the rows plus which mode the org is
/// in ("bootstrap …" while it has no active nominations, "nominated …" once
/// narrowed to the listed admins).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GovernAdminsResult {
    #[serde(default)]
    pub org: String,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub admins: Vec<GovernAdminRow>,
}

/// The recipient-cert store's answer for one anchor (U7 publish-my-key):
/// either the current public leaf PEM, or an honest miss whose message names
/// the remedy (rotate — the re-mint persists).
#[derive(Debug, Clone)]
pub enum RecipientCert {
    Published { pem: String },
    Missing { message: String },
}

impl PortalClient {
    pub async fn create_grant(&self, req: &GrantSpec) -> Result<GrantRow, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/grants", inner.base_url);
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
                .json::<GrantRow>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => {
                warn!(url = %url, status = %s, "create_grant non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `POST /api/access/co-publish` — mint an ADR 1105 co-publish write grant:
    /// let `writer` also publish under one of its own org's anchors/topics. The
    /// server enforces at-most-own-org (`data.govern.org`) and audits it; the
    /// returned row is an ordinary grant row (`action = "write"`).
    pub async fn create_copublish_grant(
        &self,
        req: &CoPublishSpec,
    ) -> Result<GrantRow, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/co-publish", inner.base_url);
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
                .json::<GrantRow>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => {
                warn!(url = %url, status = %s, "create_copublish_grant non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `GET /api/access/co-publish-grants` — the materialized
    /// `zenoh_copublish_grants` ansible group_var for the ACL render
    /// (operator-only). Returned verbatim as JSON for capture into
    /// `group_vars/<env>/data-access.yml`.
    pub async fn copublish_grants_export(&self) -> Result<serde_json::Value, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/co-publish-grants", inner.base_url);
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<serde_json::Value>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => {
                warn!(url = %url, status = %s, "copublish_grants_export non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `POST /api/access/multipub-topics` — create a multi-publisher topic
    /// for an org (ADR 1105, a deliberate govern-admin act). Single-owner roots
    /// are never touched; this mints a separate, marked `multi-publisher` class.
    /// The server enforces at-most-own-org and audits it; the returned row
    /// carries the assigned `key_base` + `topic_id`.
    pub async fn create_multipub_topic(
        &self,
        req: &MultipubTopicSpec,
    ) -> Result<MultipubTopicRow, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/multipub-topics", inner.base_url);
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
                .json::<MultipubTopicRow>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => {
                warn!(url = %url, status = %s, "create_multipub_topic non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `GET /api/access/multipub-topics[?org=<org>]` — list/discover
    /// registered
    /// multi-publisher topics: the `MULTI-PUBLISHER` marker, owning org,
    /// key base, and declared publishers. Optionally narrowed to one org.
    pub async fn list_multipub_topics(
        &self,
        org: Option<&str>,
    ) -> Result<Vec<MultipubTopicRow>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/multipub-topics", inner.base_url);
        let mut req = inner.http.get(&url).bearer_auth(&inner.api_key);
        if let Some(o) = org {
            req = req.query(&[("org", o)]);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => {
                #[derive(Deserialize)]
                struct Env {
                    #[serde(default)]
                    multipub_topics: Vec<MultipubTopicRow>,
                }
                let env: Env = resp
                    .json()
                    .await
                    .map_err(|e| PortalError::Decode(e.to_string()))?;
                Ok(env.multipub_topics)
            }
            s => {
                warn!(url = %url, status = %s, "list_multipub_topics non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `GET /api/access/audience?release_set=<K>` — the derived machine-plane
    /// audience: the anchors a producer's DEK is wrapped to. Owner-facing "who
    /// can actually read my stream" (WS4). Operator/service-token gated like the
    /// other access reads.
    pub async fn audience(&self, release_set: &str) -> Result<AudienceRow, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/audience", inner.base_url);
        let resp = inner
            .http
            .get(&url)
            .query(&[("release_set", release_set)])
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<AudienceRow>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => {
                warn!(url = %url, status = %s, "audience non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `GET /api/access/govern-admins[?org=<O>][&all=1]` — who administers an
    /// org's data governance, and whether the org is in bootstrap or nominated
    /// (narrowed) mode (ADR 1102 / U9).
    pub async fn govern_admins(
        &self,
        org: Option<&str>,
        all: bool,
    ) -> Result<GovernAdminsResult, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let mut url = format!("{}/api/access/govern-admins", inner.base_url);
        let mut q: Vec<(&str, &str)> = Vec::new();
        if let Some(o) = org {
            q.push(("org", o));
        }
        if all {
            q.push(("all", "1"));
        }
        if !q.is_empty() {
            url.push('?');
            url.push_str(
                &q.iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join("&"),
            );
        }
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<GovernAdminsResult>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => {
                warn!(url = %url, status = %s, "govern_admins non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `POST /api/access/govern-admins` — nominate a governance admin for an
    /// org (at-most-own-scope; the nominee must be an active member of the
    /// org). Exactly one of `email` / `identity_id` selects the nominee. The
    /// FIRST active nomination narrows the org: from then on only nominated
    /// admins carry `data.govern.org:<O>`, on both planes.
    pub async fn nominate_govern_admin(
        &self,
        org: &str,
        email: Option<&str>,
        identity_id: Option<&str>,
        justification: &str,
    ) -> Result<GovernAdminRow, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/govern-admins", inner.base_url);
        #[derive(Serialize)]
        struct Body<'a> {
            org: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            email: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            identity_id: Option<&'a str>,
            justification: &'a str,
        }
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(&Body {
                org,
                email,
                identity_id,
                justification,
            })
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK | StatusCode::CREATED => resp
                .json::<GovernAdminRow>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => {
                warn!(url = %url, status = %s, "nominate_govern_admin non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `POST /api/access/govern-admins/<id>/remove` — end-date a nomination.
    /// Removing an org's LAST active admin is refused server-side (HTTP 409,
    /// monotonic narrowing) — nominate a replacement first.
    pub async fn remove_govern_admin(&self, id: &str) -> Result<(), PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/govern-admins/{}/remove", inner.base_url, id);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => Ok(()),
            s => {
                warn!(url = %url, status = %s, "remove_govern_admin non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `GET /api/access/recipient-cert?anchor=<a>` — the by-anchor PUBLIC
    /// recipient-cert store (U7). 200 → the current leaf PEM; 404 → an honest
    /// miss whose message carries the remedy (a leaf minted before the store
    /// existed publishes on its next rotation).
    pub async fn recipient_cert(&self, anchor: &str) -> Result<RecipientCert, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/recipient-cert", inner.base_url);
        let resp = inner
            .http
            .get(&url)
            .query(&[("anchor", anchor)])
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .text()
                .await
                .map(|pem| RecipientCert::Published { pem })
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::NOT_FOUND => {
                #[derive(Deserialize)]
                struct Err1 {
                    error: Err2,
                }
                #[derive(Deserialize)]
                struct Err2 {
                    #[serde(default)]
                    message: String,
                }
                let message = resp
                    .json::<Err1>()
                    .await
                    .map(|e| e.error.message)
                    .unwrap_or_else(|_| "no persisted recipient cert for this anchor".into());
                Ok(RecipientCert::Missing { message })
            }
            s => {
                warn!(url = %url, status = %s, "recipient_cert non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `POST /api/access/grants/<id>/revoke` — end-date a grant (D1 mutation
    /// verb). Deprecate-never-delete: the row stays for audit history. Idempotent
    /// re-revoke is the server's concern; a non-2xx surfaces as `Http`.
    pub async fn revoke_grant(&self, id: &str) -> Result<(), PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/grants/{}/revoke", inner.base_url, id);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK | StatusCode::CREATED => Ok(()),
            s => {
                warn!(url = %url, status = %s, "revoke_grant non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Regression for the `goat schema show`/`diff` decode failure that
    // surfaced as `E_PORTAL_UNREACHABLE` ("portal transient: decode: ..."):
    // the live `GET /api/schemas/render/{key}` (HTTP 200) emits
    // `proto_source` as a per-file `map[string]string` and `enums` as
    // `null` when a schema has no enums — but `RenderResponse.proto_source`
    // was typed `String` (map is not a string) and the collection fields
    // rejected a present `null` (serde `default` only fills *absent* keys).
    // This payload is a trimmed copy of a real response for a
    // namespaced topic. Both fields must decode without error.
    #[test]
    fn govern_admins_result_decodes_bootstrap_and_nominated() {
        let boot: GovernAdminsResult = serde_json::from_str(
            r#"{"org":"acme","mode":"bootstrap (every registry member of the org governs — ADR 1102 bootstrap rule)","admins":[]}"#,
        ).expect("bootstrap decodes");
        assert_eq!(boot.org, "acme");
        assert!(boot.mode.starts_with("bootstrap"));
        assert!(boot.admins.is_empty());
        let nom: GovernAdminsResult = serde_json::from_str(
            r#"{"org":"acme","mode":"nominated (narrowed: only the active admins listed govern)","admins":[
                {"id":"gadm-abc","org":"acme","identity_id":"uuid-1","nominated_by":"operator","justification":"handover","status":"active"}
            ]}"#,
        ).expect("nominated decodes");
        assert_eq!(nom.admins.len(), 1);
        assert_eq!(nom.admins[0].id, "gadm-abc");
        assert_eq!(nom.admins[0].identity_id, "uuid-1");
        assert_eq!(nom.admins[0].status, "active");
    }

    #[test]
    fn govern_admin_row_tolerates_absent_optional_fields() {
        let row: GovernAdminRow = serde_json::from_str(
            r#"{"id":"gadm-9","org":"acme","identity_id":"uuid-2","status":"active"}"#,
        )
        .expect("minimal row decodes");
        assert_eq!(row.nominated_by, "");
        assert_eq!(row.justification, "");
    }
}
