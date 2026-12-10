//! Repository access grants for a person.

use super::*;

/// One repo grant/override target: `owner/name` split, plus a permission for an
/// add (blank for a remove). Mirrors the console `repoaccess.Grant` /
/// `repoaccess.RepoRef` wire shapes (docs/design/onboarding-github-repo-grants.md).
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct RepoGrantRef {
    #[serde(default)]
    pub repo: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub permission: String,
    /// Optional explicit owner for a remove (an add carries it in `repo` as
    /// `owner/name`). Omitted on the wire when blank.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner: String,
}

/// The stored per-onboardee override set: repos to add on top of the policy, and
/// repos to remove from it. Mirrors the console `repoaccess.Overrides`.
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct RepoOverrides {
    #[serde(default)]
    pub add: Vec<RepoGrantRef>,
    #[serde(default)]
    pub remove: Vec<RepoGrantRef>,
}

/// One row of the effective (policy ⊕ overrides) repo-access set, tagged with the
/// source that put it there (`policy` | `audible`).
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct EffectiveRepoGrant {
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub permission: String,
    #[serde(default)]
    pub source: String,
}

/// Response of `GET`/`POST /api/onboard/proposals/{id}/repo-access`: the computed
/// effective set, the stored overrides, the captured github username, and whether
/// the onboarding token is configured (grants are skipped without it).
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct RepoAccessView {
    #[serde(default)]
    pub effective: Vec<EffectiveRepoGrant>,
    #[serde(default)]
    pub overrides: RepoOverrides,
    #[serde(default)]
    pub github: String,
    #[serde(default)]
    pub has_token: bool,
}

impl PortalClient {
    /// `GET /api/onboard/proposals/{id}/repo-access` — the effective repo-access
    /// set (policy ⊕ overrides) for a proposal, plus the stored overrides + github
    /// username + token state. Read-scoped server-side like the proposal GET.
    pub async fn repo_access_get(&self, id: &str) -> Result<RepoAccessView, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!(
            "{}/api/onboard/proposals/{id}/repo-access",
            inner.onboard_base_url
        );
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<RepoAccessView>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `GET /api/onboard/repo-access/policy` — the loaded on-rails repo-access
    /// policy (default owner + rules). Returned as a raw JSON value since the
    /// CLI only renders it (the rule shape uses the console's Go field names).
    pub async fn repo_access_policy(&self) -> Result<serde_json::Value, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/onboard/repo-access/policy", inner.onboard_base_url);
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
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `POST /api/onboard/proposals/{id}/repo-access` — REPLACE the stored override
    /// set with `add`/`remove` (the caller sends the full desired override). Returns
    /// the recomputed effective set. 409 if the proposal is already onboarded.
    pub async fn repo_access_set(
        &self,
        id: &str,
        add: Vec<RepoGrantRef>,
        remove: Vec<RepoGrantRef>,
    ) -> Result<RepoAccessView, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!(
            "{}/api/onboard/proposals/{id}/repo-access",
            inner.onboard_base_url
        );
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(&serde_json::json!({ "add": add, "remove": remove }))
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<RepoAccessView>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => Err(PortalError::http(s, &resp)),
        }
    }
}
