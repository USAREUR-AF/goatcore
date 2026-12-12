//! Onboarding people and organizations: invites, proposals, user state and
//! reinstatement, sponsorship.

use super::*;

/// Response from `POST /api/orgs` (slot-pool onboard, ADR 1025) — the full
/// `createVendorResponse` the server emits. The native onboard path (P2.1 of
/// docs/design/onboard-rotate-revoke-streamlining.md) keeps the WHOLE body
/// (api_key, bundle_url, uri_san, slot_id) — unlike [`PortalClient::create_vendor`],
/// which discards it. The shape is identical to [`RotatedCert`] plus the
/// slot/approval fields the onboard adds. `bundle_url` is a portal-relative PATH
/// (`/api/vendor-bundle/<anchor>/<token>.tar.gz`); prepend the portal base to fetch.
#[derive(Debug, Clone, Deserialize)]
pub struct OnboardedOrg {
    pub prefix: String,
    pub api_key: String,
    pub bundle_url: String,
    #[serde(default)]
    pub bundle_token: String,
    #[serde(default)]
    pub uri_san: String,
    #[serde(default)]
    pub approved: bool,
    /// Per-uuid slot-pool mode (ADR 1025): the assigned anchor (= cert CN =
    /// write namespace). Empty in per-vendor mode (prefix is then the anchor).
    #[serde(default)]
    pub slot_id: String,
    /// The human handle the operator onboarded (the slot alias, ADR 1039).
    #[serde(default)]
    pub system_handle: String,
    /// Set non-empty by the portal on a partial success (HTTP 200): the row was
    /// created but a follow-on step — ACL render / storage provision — failed, so
    /// the credential won't authorize writes yet. The caller fails loud on it.
    #[serde(default)]
    pub note_to_share: String,
    /// True when a deferred onboard found the handle already holding a live slot
    /// and returned it rather than allocating one (#1576). The slot pre-dates the
    /// call, so the caller must never roll it back.
    #[serde(default)]
    pub reused: bool,
    /// The person linkage recorded on the slot (Kratos identity UUID), echoed by
    /// the portal; empty when none is recorded.
    #[serde(default)]
    pub identity_id: String,
}

/// Request body for `POST /api/onboard/invite` (ADR 1062, three-stage candidate
/// onboarding). Every field is optional (minimal-burden, Amendment 1): mint a
/// bare invite and let the enrollee fill the rest. Escalated admin tiers
/// (`iam-admin`/`platform-admin`) may be set here — sponsor-offered — but never
/// by the enrollee.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NewInvite {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub env: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tier: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub affiliation: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub site: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub machine_quota: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub ttl_hours: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// When set, the console emails the one-time nomination link to this
    /// candidate right after minting (the machine-path equivalent of the web
    /// invite page's "email the link" action). Empty = mint only.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub email: String,
    /// Collaboration-environment decision, pre-bound onto the invite exactly as
    /// the web invite page's checkbox does (Outline / filedrop / Zulip, separate
    /// from the mesh).
    ///
    /// `None` = say nothing and inherit the server default (which matches the
    /// web form's checked-by-default). This field did not exist until F-363:
    /// the web page defaulted it ON and the machine path could not express it at
    /// all, so every CLI-minted invite silently landed on the opposite of what
    /// the same request through the page would have produced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collab: Option<bool>,
}

/// Response from `POST /api/onboard/invite`. The plaintext `token` is shown
/// once (never persisted server-side); `nomination_url` is the link a sponsor
/// hands the candidate.
#[derive(Debug, Clone, Deserialize)]
pub struct InviteMinted {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub sponsor: String,
    #[serde(default)]
    pub env: String,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub nomination_url: String,
    #[serde(default)]
    pub nomination_path: String,
    /// The PUBLIC front-desk link (external candidates), when the portal has a
    /// public intake base configured; empty otherwise.
    #[serde(default)]
    pub intake_url: String,
    #[serde(default)]
    pub expires_at: i64,
    #[serde(default)]
    pub escalated: bool,
    /// Set to the candidate address when the mint was asked to email the link
    /// and the send succeeded; empty otherwise.
    #[serde(default)]
    pub emailed_to: String,
    /// Set when a requested email send failed (the link is still returned).
    #[serde(default)]
    pub email_error: String,
}

/// One row from `GET /api/onboard/invites` (the operator invite queue). The
/// token hash is never serialized by the server. `prebound` carries the
/// pre-bound tier/affiliation/site as raw JSON (a nested object).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Invite {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub sponsor: String,
    #[serde(default)]
    pub env: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub expires_at: i64,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub escalated: bool,
    /// Server sends `prebound_json` as a JSON STRING; parse lazily via `tier()`.
    #[serde(default, rename = "prebound_json")]
    pub prebound_json: String,
}

impl Invite {
    /// The pre-bound tier, parsed from the prebound_json blob ("" if none).
    pub fn tier(&self) -> String {
        serde_json::from_str::<serde_json::Value>(&self.prebound_json)
            .ok()
            .and_then(|v| v.get("tier").and_then(|t| t.as_str()).map(String::from))
            .unwrap_or_default()
    }
}

/// An onboarding proposal (the admin/sponsor review queue). Mirrors the portal
/// `onboard_proposals` row surfaced by `GET /api/onboard/proposals`.
#[derive(Debug, Clone, Deserialize)]
pub struct Proposal {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub sponsor: String,
    #[serde(default)]
    pub env: String,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub escalated: bool,
    #[serde(default)]
    pub complete: bool,
    /// JSON array of `{field, sponsor_value, requested_value}` petitions; "[]" if none.
    #[serde(default)]
    pub petitions: String,
    #[serde(default)]
    pub note: String,
}

/// Result of `POST /api/onboard/proposals/{id}/approve` — the manifest + the
/// operator command (the manual mint fallback when no runner is deployed).
#[derive(Debug, Clone, Deserialize)]
pub struct ApproveResult {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub env: String,
    #[serde(default)]
    pub manifest_yaml: String,
    #[serde(default)]
    pub manifest_path: String,
    #[serde(default)]
    pub command: String,
}

/// Response from `POST /api/users/groups` and `POST /api/users/state` — the
/// machine siblings of the console user-admin routes. `groups` is set by the
/// group endpoint, `state` by the state endpoint.
#[derive(Debug, Clone, Deserialize)]
pub struct UserMutated {
    pub id: String,
    pub email: String,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default)]
    pub state: String,
}

impl PortalClient {
    pub async fn onboard_org(&self, req: NewVendor) -> Result<OnboardedOrg, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = self.vurl(inner, "").await;
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(&req)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        let status = resp.status();
        match status {
            StatusCode::CREATED => resp
                .json::<OnboardedOrg>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::OK => {
                // 200 is only ever the partial-success path server-side. Decode
                // it for the note, then fail loud — a created-but-unrenderable
                // row hands out a credential that the router will silently deny.
                let body = resp
                    .json::<OnboardedOrg>()
                    .await
                    .map_err(|e| PortalError::Decode(e.to_string()))?;
                if body.note_to_share.is_empty() {
                    // A portal variant that returns 200 on full success — accept.
                    Ok(body)
                } else {
                    warn!(prefix = %req.prefix, url = %url, "onboard partial success (HTTP 200)");
                    Err(PortalError::Transient(format!(
                        "portal partial success (HTTP 200): {}. The row was created but the \
                         credential won't authorize writes until an operator clears it — revoke \
                         the row at the portal and re-run.",
                        body.note_to_share
                    )))
                }
            }
            s => {
                warn!(prefix = %req.prefix, url = %url, status = %s, "onboard_org non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// Mint a one-time candidate-onboarding invite (ADR 1062). POSTs the
    /// all-optional [`NewInvite`] to `/api/onboard/invite`; the response carries
    /// the one-time token + the nomination link (shown once). The server
    /// enforces the minimal-burden + escalated-role rules regardless of caller.
    pub async fn mint_invite(&self, req: &NewInvite) -> Result<InviteMinted, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/onboard/invite", inner.onboard_base_url);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(req)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        let status = resp.status();
        if status == StatusCode::CREATED || status == StatusCode::OK {
            resp.json::<InviteMinted>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string()))
        } else {
            Err(PortalError::http(status, &resp))
        }
    }

    /// `POST /api/users/groups` — set a tenant identity's Ory login groups by
    /// email (the machine sibling of the console's user group patch). `groups`
    /// is the FULL desired set (empty clears). Operator-key; server-side this
    /// funnels through the same core as the web UI — same last-admin guard,
    /// audit, and best-effort role-change email. See
    /// docs/design/onboarding-notifications.md §"CLI/web parity".
    pub async fn patch_user_groups(
        &self,
        email: &str,
        groups: &[String],
        revoke_sessions: bool,
    ) -> Result<UserMutated, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/users/groups", inner.onboard_base_url);
        let body = serde_json::json!({
            "email": email,
            "groups": groups,
            "revoke_sessions": revoke_sessions,
        });
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<UserMutated>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            // The console's message and code (a group a recorded removal
            // holds, a change that landed with its read-back failed) are
            // what the operator acts on: keep them.
            _ => Err(non_2xx(resp).await),
        }
    }

    /// Authorize an explicit reinstatement before the CLI uses privileged SSH.
    /// This endpoint neither changes state nor provides database credentials.
    pub async fn check_identity_reinstatement(
        &self,
        email: &str,
        reason: &str,
        env: &str,
    ) -> Result<(String, String), PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let resp = inner
            .http
            .post(format!(
                "{}/api/users/reinstatement-check",
                inner.onboard_base_url
            ))
            .bearer_auth(&inner.api_key)
            .json(&serde_json::json!({"email":email,"reason":reason,"env":env}))
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        if resp.status() != StatusCode::OK {
            return Err(PortalError::http(resp.status(), &resp));
        }
        let value: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| PortalError::Decode(e.to_string()))?;
        if value.get("env").and_then(|v| v.as_str()) != Some(env) {
            return Err(PortalError::Decode(
                "reinstatement console goatnet mismatch".into(),
            ));
        }
        let id = value
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| PortalError::Decode("missing reinstatement identity".into()))?;
        let actor = value
            .get("actor")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| PortalError::Decode("missing reinstatement actor".into()))?;
        Ok((id.into(), actor.into()))
    }

    /// Use the exact identity authorized for reinstatement, not a second email resolution.
    pub async fn activate_reinstated_identity(&self, id: &str) -> Result<UserMutated, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let resp = inner
            .http
            .post(format!("{}/api/users/state", inner.onboard_base_url))
            .bearer_auth(&inner.api_key)
            .json(&serde_json::json!({"id":id,"state":"active"}))
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        if resp.status() != StatusCode::OK {
            return Err(PortalError::http(resp.status(), &resp));
        }
        resp.json::<UserMutated>()
            .await
            .map_err(|e| PortalError::Decode(e.to_string()))
    }

    /// `POST /api/users/state` — flip a tenant identity's activation state
    /// (`active` / `inactive`) by email. The reactivate-before-grant path;
    /// operator-key, same audit shape as the console.
    pub async fn patch_user_state(
        &self,
        email: &str,
        state: &str,
    ) -> Result<UserMutated, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/users/state", inner.onboard_base_url);
        let body = serde_json::json!({ "email": email, "state": state });
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<UserMutated>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `GET /api/onboard/proposals?status=<status>` — the review queue. `status`
    /// empty = all. Operator-gated (the admin view).
    pub async fn list_proposals(&self, status: &str) -> Result<Vec<Proposal>, PortalError> {
        self.list_proposals_filtered(status, None).await
    }

    /// Review queue narrowed by exact email at the server. Sponsor scoping
    /// still applies. Older consoles can ignore email; callers retain their
    /// local exact filter for that deployment transition.
    pub async fn list_proposals_filtered(
        &self,
        status: &str,
        email: Option<&str>,
    ) -> Result<Vec<Proposal>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/onboard/proposals", inner.onboard_base_url);
        let mut params = Vec::new();
        if !status.is_empty() {
            params.push(("status", status));
        }
        if let Some(email) = email {
            params.push(("email", email));
        }
        let resp = inner
            .http
            .get(&url)
            .query(&params)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<Vec<Proposal>>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `GET /api/onboard/invites?status=<status>` — the operator invite queue.
    /// `status` empty = all. Operator-gated.
    /// `GET /api/onboard/proposals/{id}` — one proposal with its manifest
    /// (`manifest_json`), returned raw: callers read single fields out of the
    /// manifest and a typed struct would drop every field it did not name.
    pub async fn get_proposal_detail(&self, id: &str) -> Result<serde_json::Value, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/onboard/proposals/{}", inner.onboard_base_url, id);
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

    pub async fn list_invites(&self, status: &str) -> Result<Vec<Invite>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let mut url = format!("{}/api/onboard/invites", inner.onboard_base_url);
        if !status.is_empty() {
            url.push_str(&format!("?status={status}"));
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
                .json::<Vec<Invite>>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    pub async fn revoke_invite(&self, id: &str) -> Result<(), PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/onboard/invites/{id}/revoke", inner.onboard_base_url);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => Ok(()),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `POST /api/onboard/proposals/{id}/<action>` where action is one of
    /// `approve` / `reject` / `sponsor-approve` / `sponsor-reject`. Approve
    /// returns the manifest + command; the others return a minimal ack, so the
    /// caller can ignore the body for those. `note` rides the JSON body.
    /// Record an onboarding that happened OUTSIDE the review queue.
    ///
    /// `goat admin onboard` mints directly, and until this existed it wrote the
    /// operator manifest and nothing the console could see — so every lifecycle
    /// lane, all of which enumerate the console store, was blind to those
    /// people.
    ///
    /// Returns `true` when a row was created and `false` when one already
    /// existed for that email, which is a SUCCESS and not a conflict — a
    /// re-run of a mint records the same fact.
    pub async fn register_minted_proposal(
        &self,
        handle: &str,
        email: &str,
        env_name: &str,
        minted_by: &str,
        note: &str,
    ) -> Result<bool, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/onboard/register", inner.onboard_base_url);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(&serde_json::json!({
                "handle": handle,
                "email": email,
                "env": env_name,
                "minted_by": minted_by,
                "note": note,
            }))
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        let status = resp.status();
        if status == StatusCode::CREATED {
            Ok(true)
        } else if status == StatusCode::OK {
            Ok(false)
        } else {
            Err(PortalError::http(status, &resp))
        }
    }

    pub async fn decide_proposal(
        &self,
        id: &str,
        action: &str,
        note: &str,
    ) -> Result<ApproveResult, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!(
            "{}/api/onboard/proposals/{id}/{action}",
            inner.onboard_base_url
        );
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(&serde_json::json!({ "note": note }))
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        let status = resp.status();
        if status == StatusCode::OK {
            // approve returns the full ApproveResult; reject/sponsor-* return a
            // small ack that decodes into the same struct's defaults.
            resp.json::<ApproveResult>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string()))
        } else {
            Err(PortalError::http(status, &resp))
        }
    }

    /// `PUT /api/slots/{anchor}/identity` — record the person→slot linkage
    /// (`slots.identity_id`).
    ///
    /// Called after the Ory leg of an onboard, NOT at slot allocation: the
    /// native onboard mints the slot BEFORE the Kratos identity exists, so
    /// there is no UUID to send at allocation time. That ordering is
    /// deliberate — a failed login leg rolls the slot back, which is what
    /// makes the onboard atomic — so the linkage is recorded in a second
    /// call rather than by reordering the legs.
    ///
    /// Without it, ownership of a namespace falls back to a name join
    /// (alias↔handle), the derivation ADR 1051 and the identity
    /// fragility audit added `identity_id` to retire.
    ///
    /// Note the path is `/api/slots/...`, NOT the lexicon-mapped vendor
    /// segment — slots are not renamed by the display lexicon.
    pub async fn stamp_slot_identity(
        &self,
        anchor: &str,
        identity_id: &str,
    ) -> Result<(), PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/slots/{}/identity", inner.base_url, anchor);
        let resp = inner
            .http
            .put(&url)
            .bearer_auth(&inner.api_key)
            .json(&serde_json::json!({ "identity_id": identity_id }))
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK | StatusCode::NO_CONTENT => Ok(()),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => {
                warn!(anchor, url = %url, status = %s, "stamp_slot_identity non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `POST /api/orgs/{prefix}/sponsorship` — admin: grant or revoke an
    /// identity's sponsorship annotation (ADR 1071), the case-by-case lever
    /// for identities that didn't get it by tier default at onboarding.
    /// Granting requires a valid `max_tier` (server-validated).
    pub async fn set_sponsorship(
        &self,
        prefix: &str,
        authorized: bool,
        max_tier: &str,
        email: Option<&str>,
    ) -> Result<(), PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = self.vurl(inner, &format!("/{}/sponsorship", prefix)).await;
        // Optional Ory-login binding: lets the id-admin-console resolve this
        // sponsor's web session to their registry identity (sponsor-scoped
        // console access). Omitted = no console binding, CLI/API unaffected.
        let mut body = serde_json::json!({ "authorized": authorized, "max_tier": max_tier });
        if let Some(e) = email {
            body["email"] = serde_json::json!(e);
        }
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => Ok(()),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => {
                warn!(prefix, url = %url, status = %s, "set_sponsorship non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn proposal_email_query_is_encoded_and_uses_onboard_endpoint() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (status, email) in [
            ("archived", Some("person+tag&other=#@example.test")),
            ("", Some("person+tag@example.test")),
            ("sponsor_approved", None),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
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
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]").await.unwrap();
                String::from_utf8(bytes).unwrap()
            });
            let client = PortalClient::new("http://127.0.0.1:1".into(), "fixture-key".into())
                .with_onboard_endpoint(&endpoint);
            let rows = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                if email.is_some() {
                    client.list_proposals_filtered(status, email).await
                } else {
                    client.list_proposals(status).await
                }
            })
            .await
            .unwrap()
            .unwrap();
            assert!(rows.is_empty());
            let request = tokio::time::timeout(std::time::Duration::from_secs(5), server)
                .await
                .unwrap()
                .unwrap();
            let target = request
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap();
            let url = reqwest::Url::parse(&format!("http://fixture{target}")).unwrap();
            assert_eq!(url.path(), "/api/onboard/proposals");
            let pairs: Vec<_> = url.query_pairs().into_owned().collect();
            let mut expected = Vec::new();
            if !status.is_empty() {
                expected.push(("status".into(), status.into()));
            }
            if let Some(email) = email {
                expected.push(("email".into(), email.into()));
            }
            assert_eq!(pairs, expected);
            assert!(request
                .to_ascii_lowercase()
                .contains("authorization: bearer fixture-key"));
        }
    }

    // P2.1 — the native onboard keeps the whole createVendorResponse. Decode the
    // slot-pool (ADR 1025) shape the server emits: handle→anchor remap +
    // one-time api_key/bundle_url/uri_san.
    #[test]
    fn onboarded_org_decodes_slot_pool_response() {
        let body = r#"{
            "prefix":"e7a9c75b1f2e4d3c8a9b0c1d2e3f4a5b",
            "api_key":"sk-abc123",
            "bundle_url":"/api/vendor-bundle/e7a9c75b1f2e4d3c8a9b0c1d2e3f4a5b/tok99.tar.gz",
            "bundle_token":"tok99",
            "uri_san":"urn:goat:zagros:org=e7a9c75b1f2e4d3c8a9b0c1d2e3f4a5b",
            "approved":true,
            "slot_id":"e7a9c75b1f2e4d3c8a9b0c1d2e3f4a5b",
            "system_handle":"fra-land-bde",
            "note_to_share":"Per-uuid slot onboarded."
        }"#;
        let o: OnboardedOrg = serde_json::from_str(body).unwrap();
        assert_eq!(o.system_handle, "fra-land-bde");
        assert_eq!(o.slot_id, o.prefix);
        assert!(o.bundle_url.ends_with(".tar.gz"));
        assert!(o.uri_san.starts_with("urn:goat:zagros:org="));
        assert!(o.approved);
    }

    // The per-vendor shape: no slot_id/system_handle, defaults hold.
    #[test]
    fn onboarded_org_tolerates_missing_slot_fields() {
        let o: OnboardedOrg = serde_json::from_str(
            r#"{"prefix":"acme","api_key":"k","bundle_url":"/api/vendor-bundle/acme/t.tar.gz"}"#,
        )
        .unwrap();
        assert_eq!(o.prefix, "acme");
        assert!(o.slot_id.is_empty());
        assert!(o.note_to_share.is_empty());
        assert!(!o.approved);
    }
}
