//! The organisation registry: listing, suggesting, registering and merging organizations.

use super::*;

/// One org in the first-class org registry (ADR 1112, console
/// `/api/org-registry/*`). Distinct from the portal's producer/vendor org —
/// this is the affiliation registry (nation → service → unit relations).
#[derive(Debug, Clone, Deserialize)]
pub struct OrgRegistryOrg {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub kind: String,
    /// ADR 1171. national | multinational; "" = not yet declared, which every
    /// org registered before that axis existed carries.
    #[serde(default)]
    pub composition: String,
    #[serde(default)]
    pub nation: String,
    #[serde(default)]
    pub provenance: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub parent: String,
    #[serde(default)]
    pub aliases: Vec<String>,
}

/// One ranked fuzzy-match candidate (ADR 1112 §7). `band` is
/// exact | high | low; `demoted` marks a pairing a human already judged
/// distinct — never auto-collapse, a human confirms every attach.
#[derive(Debug, Clone, Deserialize)]
pub struct OrgRegistryCandidate {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub nation: String,
    #[serde(default)]
    pub parent: String,
    #[serde(default)]
    pub score: f64,
    #[serde(default)]
    pub band: String,
    #[serde(default)]
    pub via: String,
    #[serde(default)]
    pub demoted: bool,
}

impl PortalClient {
    /// `POST /api/onboard/invites/{id}/revoke` — kill an open invite before use.
    /// Operator-gated; 409 if the invite is no longer open.
    /// `GET /api/org-registry/orgs` — the first-class org registry (ADR 1112),
    /// console-side. Operator or any authenticated machine-realm principal.
    pub async fn org_registry_list(&self) -> Result<Vec<OrgRegistryOrg>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/org-registry/orgs", inner.onboard_base_url);
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => {
                #[derive(Deserialize)]
                struct Envelope {
                    #[serde(default)]
                    orgs: Vec<OrgRegistryOrg>,
                }
                resp.json::<Envelope>()
                    .await
                    .map(|e| e.orgs)
                    .map_err(|e| PortalError::Decode(e.to_string()))
            }
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `GET /api/org-registry/suggest?q=&nation=` — fuzzy candidates
    /// (ADR 1112 increment 2). 404 when `ORG_MATCH_ENABLED` is off on the
    /// goatnet — surface that verdict, don't mask it.
    pub async fn org_registry_suggest(
        &self,
        q: &str,
        nation: &str,
    ) -> Result<Vec<OrgRegistryCandidate>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/org-registry/suggest", inner.onboard_base_url);
        let mut query: Vec<(&str, &str)> = vec![("q", q)];
        if !nation.is_empty() {
            query.push(("nation", nation));
        }
        let resp = inner
            .http
            .get(&url)
            .query(&query)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => {
                #[derive(Deserialize)]
                struct Envelope {
                    #[serde(default)]
                    candidates: Vec<OrgRegistryCandidate>,
                }
                resp.json::<Envelope>()
                    .await
                    .map(|e| e.candidates)
                    .map_err(|e| PortalError::Decode(e.to_string()))
            }
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `POST` helper for the org-registry mutation endpoints — all share the
    /// shape (JSON body in, `OrgRegistryOrg` out, operator-only server-side).
    async fn org_registry_post(
        &self,
        path: &str,
        body: serde_json::Value,
    ) -> Result<OrgRegistryOrg, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/org-registry/{path}", inner.onboard_base_url);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK | StatusCode::CREATED => resp
                .json::<OrgRegistryOrg>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `POST /api/org-registry/orgs` — register an org (optionally under a
    /// parent; `despite` records human-judged-distinct negative pairs).
    #[allow(clippy::too_many_arguments)]
    pub async fn org_registry_register(
        &self,
        id: &str,
        display_name: &str,
        kind: &str,
        nation: &str,
        parent: &str,
        provenance: &str,
        justification: &str,
        despite: &[String],
    ) -> Result<OrgRegistryOrg, PortalError> {
        self.org_registry_post(
            "orgs",
            serde_json::json!({
                "id": id, "display_name": display_name, "kind": kind,
                "nation": nation, "parent": parent, "provenance": provenance,
                "justification": justification, "despite": despite,
            }),
        )
        .await
    }

    /// `POST /api/org-registry/orgs/{id}/parent` — set (or clear, with an
    /// empty parent) the effective-dated containment edge.
    pub async fn org_registry_set_parent(
        &self,
        id: &str,
        parent: &str,
        justification: &str,
    ) -> Result<OrgRegistryOrg, PortalError> {
        self.org_registry_post(
            &format!("orgs/{id}/parent"),
            serde_json::json!({"parent": parent, "justification": justification}),
        )
        .await
    }

    /// `POST /api/org-registry/orgs/{id}/update` — correct an org's facts
    /// (kind / nation / composition / display name) in place. Absent fields are left
    /// unchanged (JSON nulls are omitted, matching the handler's pointer
    /// semantics); the server refuses empty kind/nation replacements.
    pub async fn org_registry_update(
        &self,
        id: &str,
        kind: Option<&str>,
        nation: Option<&str>,
        display_name: Option<&str>,
        // ADR 1171. Unlike kind/nation this MAY be sent empty: "not yet
        // declared" is a real state for this axis, and refusing to return to
        // it would make a wrong guess permanent.
        composition: Option<&str>,
        justification: &str,
    ) -> Result<OrgRegistryOrg, PortalError> {
        let mut body = serde_json::Map::new();
        if let Some(k) = kind {
            body.insert("kind".into(), k.into());
        }
        if let Some(n) = nation {
            body.insert("nation".into(), n.into());
        }
        if let Some(d) = display_name {
            body.insert("display_name".into(), d.into());
        }
        if let Some(c) = composition {
            body.insert("composition".into(), c.into());
        }
        body.insert("justification".into(), justification.into());
        self.org_registry_post(
            &format!("orgs/{id}/update"),
            serde_json::Value::Object(body),
        )
        .await
    }

    /// `POST /api/org-registry/orgs/{id}/aliases` — record a name variant that
    /// resolves to this org. Accretes matcher recall; never re-keys anything.
    pub async fn org_registry_add_alias(
        &self,
        id: &str,
        alias: &str,
        kind: &str,
    ) -> Result<OrgRegistryOrg, PortalError> {
        self.org_registry_post(
            &format!("orgs/{id}/aliases"),
            serde_json::json!({"alias": alias, "kind": kind}),
        )
        .await
    }

    /// `POST /api/org-registry/orgs/{loser}/merge` — alias-absorb merge
    /// (ADR 1112 §8). Fail-closed server-side without the acknowledgment.
    pub async fn org_registry_merge(
        &self,
        loser: &str,
        into: &str,
        justification: &str,
        acknowledge_governance_union: bool,
    ) -> Result<OrgRegistryOrg, PortalError> {
        self.org_registry_post(
            &format!("orgs/{loser}/merge"),
            serde_json::json!({
                "into": into, "justification": justification,
                "acknowledge_governance_union": acknowledge_governance_union,
            }),
        )
        .await
    }

    /// `POST /api/org-registry/orgs/{id}/unmerge` — reactivate an absorbed
    /// org (parent edges are NOT auto-reverted; re-attach deliberately).
    pub async fn org_registry_unmerge(&self, id: &str) -> Result<OrgRegistryOrg, PortalError> {
        self.org_registry_post(&format!("orgs/{id}/unmerge"), serde_json::json!({}))
            .await
    }
}
