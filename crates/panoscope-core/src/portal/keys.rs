//! Operator keys and SSH keys: requests, decisions, delivery and reconciliation.

use super::*;

/// One row from `GET /api/onboard/ssh-keys` — a submitted host-shell key and
/// where it is in the gate. `status` is the whole story: `submitted` grants
/// nothing, `approved` means an admin decided but the key is NOT on any host
/// yet, `installed` means it actually is. Never collapse the last two when
/// reporting to a human (docs/design/ssh-key-self-service.md).
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct SshKey {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub env: String,
    #[serde(default)]
    pub key_type: String,
    /// The base64 key body. The console serves it to operator keys so an
    /// installer can write the line and a revoke can remove it by body.
    #[serde(default)]
    pub key_body: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub decided_by: String,
    #[serde(default)]
    pub expires_at: i64,
    #[serde(default)]
    pub note: String,
}

/// One row from `/api/onboard/operator-keys`.
///
/// The key VALUE is deliberately absent: the console serialises it as `-`, so
/// no listing can carry live key material however wide the caller sets its
/// filter. The fingerprint is what identifies a key in a listing or an audit
/// record.
#[derive(Debug, Clone, Deserialize)]
pub struct OperatorKeyRow {
    pub id: String,
    pub handle: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub env: String,
    #[serde(default)]
    pub reason: String,
    pub status: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub decided_by: String,
}

/// Response from `/api/onboard/operator-keys/{id}/collect` — the one and only
/// time the key value crosses the wire.
#[derive(Debug, Clone, Deserialize)]
pub struct OperatorKeyDelivery {
    pub handle: String,
    pub key: String,
}

/// Response from `POST /api/onboard/operator-keys/reconcile`.
///
/// Named for what each side MEANS rather than for the direction of the diff:
/// a grant with no record is somebody with access nobody decided to give them,
/// and a record with no grant is somebody holding a key the portal refuses.
#[derive(Debug, Clone, Deserialize)]
pub struct OperatorKeyReconcile {
    #[serde(default)]
    pub dir: String,
    #[serde(default)]
    pub applied: bool,
    /// Revoked in the record, still granted by the portal. The only case
    /// `--apply` acts on.
    #[serde(default)]
    pub revoked_but_still_granted: Vec<String>,
    /// A grant with no request behind it — a service's own deploy, or a key
    /// issued before this registry existed. Reported, never removed.
    #[serde(default)]
    pub granted_but_not_ours: Vec<String>,
    /// An active record with no grant: somebody holds a key the portal refuses.
    #[serde(default)]
    pub recorded_but_not_granted: Vec<String>,
    /// Revoked in the record with no revocation tombstone on disk: a key for
    /// the handle pinned in the portal's env is still accepted (GHSA-2w7v).
    /// `--apply` writes the tombstone.
    #[serde(default)]
    pub revoked_without_tombstone: Vec<String>,
}

impl PortalClient {
    /// `POST /api/onboard/operator-keys` — record a request for `handle`.
    ///
    /// Records only. The key is minted at APPROVAL, so nothing here grants
    /// anything, and a request that never reached an admin is a request that
    /// never worked rather than a credential loose in the world.
    pub async fn request_operator_key(
        &self,
        handle: &str,
        email: &str,
        env: &str,
        reason: &str,
    ) -> Result<OperatorKeyRow, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/onboard/operator-keys", inner.onboard_base_url);
        let body = serde_json::json!({
            "handle": handle, "email": email, "env": env, "reason": reason,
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
                .json::<OperatorKeyRow>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            _ => Err(non_2xx(resp).await),
        }
    }

    /// `GET /api/onboard/operator-keys?status=` — list requests by state.
    pub async fn list_operator_keys(
        &self,
        status: &str,
    ) -> Result<Vec<OperatorKeyRow>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/onboard/operator-keys", inner.onboard_base_url);
        let resp = inner
            .http
            .get(&url)
            .query(&[("status", status)])
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<Vec<OperatorKeyRow>>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `POST /api/onboard/operator-keys/{id}/{action}` — approve, reject, revoke.
    ///
    /// The server writes or removes the portal's key file as part of the same
    /// call and rolls the decision back if that fails, so a 200 here means the
    /// record and what the portal will accept already agree.
    pub async fn decide_operator_key(
        &self,
        id: &str,
        action: &str,
        note: &str,
    ) -> Result<OperatorKeyRow, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!(
            "{}/api/onboard/operator-keys/{}/{}",
            inner.onboard_base_url, id, action
        );
        let resp = inner
            .http
            .post(&url)
            // query() rather than interpolation: a note is free text, and an
            // unescaped one would truncate the request at the first ampersand.
            .query(&[("note", note)])
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<OperatorKeyRow>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `GET /api/onboard/operator-keys/{id}/collect?handle=` — the single
    /// delivery of the key value.
    ///
    /// Collecting twice is a 409, not a repeat: the console clears the value on
    /// read. The caller must be ready to tell somebody their key is
    /// unrecoverable rather than retrying.
    pub async fn collect_operator_key(
        &self,
        id: &str,
        handle: &str,
    ) -> Result<OperatorKeyDelivery, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!(
            "{}/api/onboard/operator-keys/{}/collect",
            inner.onboard_base_url, id
        );
        let resp = inner
            .http
            .get(&url)
            .query(&[("handle", handle)])
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<OperatorKeyDelivery>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            _ => Err(non_2xx(resp).await),
        }
    }

    /// `POST /api/onboard/operator-keys/reconcile` — compare the record against
    /// the directory the portal actually reads. Dry unless `apply`.
    pub async fn reconcile_operator_keys(
        &self,
        env: &str,
        apply: bool,
    ) -> Result<OperatorKeyReconcile, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!(
            "{}/api/onboard/operator-keys/reconcile",
            inner.onboard_base_url
        );
        let resp = inner
            .http
            .post(&url)
            .query(&[
                ("env", env),
                ("apply", if apply { "true" } else { "false" }),
            ])
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<OperatorKeyReconcile>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `GET /api/onboard/ssh-keys?status=…` — the host-shell key queue.
    /// Empty status uses the server default (submitted); `all` selects every state.
    pub async fn list_ssh_keys(&self, status: &str) -> Result<Vec<SshKey>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let mut url = format!("{}/api/onboard/ssh-keys", inner.onboard_base_url);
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
                .json::<Vec<SshKey>>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `POST /api/onboard/ssh-keys` — record a public key for `handle`.
    ///
    /// This is the "a fellow admin pushes it over for me" path: the route is
    /// operator-only, so submitting on someone's behalf is deliberate, not a
    /// hole. It GRANTS NOTHING — an admin still has to approve, and the
    /// installer only ever acts on approved rows.
    pub async fn submit_ssh_key(
        &self,
        handle: &str,
        pubkey: &str,
        env: &str,
        note: &str,
        email: &str,
    ) -> Result<SshKey, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/onboard/ssh-keys", inner.onboard_base_url);
        let body = serde_json::json!({
            "handle": handle, "pubkey": pubkey, "env": env, "note": note, "email": email,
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
            StatusCode::OK | StatusCode::CREATED => resp
                .json::<SshKey>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `POST /api/onboard/ssh-keys/{id}/{action}` — approve | reject | revoke.
    ///
    /// `installed` is deliberately NOT reachable from here: it is a statement
    /// of fact about a host, and only the installer that wrote the file is in
    /// a position to make it.
    pub async fn decide_ssh_key(&self, id: &str, action: &str) -> Result<SshKey, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!(
            "{}/api/onboard/ssh-keys/{id}/{action}",
            inner.onboard_base_url
        );
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<SshKey>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => Err(PortalError::http(s, &resp)),
        }
    }
}
