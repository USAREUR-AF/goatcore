//! Machines: enrollment, affiliation repair, grants, mesh keys and revocation.

use super::*;

/// Enroll one machine (system principal) against a custodian's enrollment_grant
/// (ADR 1096 stage 2). Mirrors the portal `POST /api/machines/enroll` body.
/// `custodian` is omitted for self-service (the server uses the caller's own
/// identity) and required when an operator enrolls on someone's behalf or for an
/// infrastructure node-class.
#[derive(Debug, Clone, Serialize)]
pub struct MachineEnrollSpec {
    pub machine_handle: String,
    pub node_class: String,
    pub autonomy: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custodian: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// A PLATFORM's declared sub-workload composition (function classes) — ADR 1098.
    /// Omitted for a simple system.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workloads: Option<Vec<String>>,
    /// Scope the minted MESH KEY to an exercise's synthetic-site groups
    /// (`EX-<PREFIX>-<class>`) instead of the goatnet site scope
    /// (machine-mesh-alignment). The name must be in the portal's exercise
    /// map; identity is untouched — the exercise is a key scope, not a cert
    /// attribute. Omitted = site scope.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exercise: Option<String>,
    /// ADR 1251: the same keyless-source and carriage fields as a bulk entry
    /// ([`MachineBulkSpec`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyless: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adapters: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receive: Option<MachineReceiveSpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pods: Option<Vec<String>>,
}

/// The machine's minted bundle as the portal returns it (`POST /api/machines/enroll`
/// 201). `slot_id` is the machine's own anchor (cert CN + write namespace);
/// `bundle_url` is a portal-relative PATH. `quota_remaining` is the custodian's
/// remaining enrollment quota after this mint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineEnrollResult {
    pub slot_id: String,
    pub system_handle: String,
    pub custodian: String,
    pub node_class: String,
    pub autonomy: String,
    pub affiliation: String,
    #[serde(default)]
    pub workloads: Vec<String>,
    /// Empty for a keyless source, which is minted no key (ADR 1251).
    #[serde(default)]
    pub api_key: String,
    /// Empty for a keyless source, which has no bundle (ADR 1251).
    #[serde(default)]
    pub bundle_url: String,
    #[serde(default)]
    pub bundle_token: String,
    #[serde(default)]
    pub uri_san: String,
    #[serde(default)]
    pub quota_remaining: i64,
    #[serde(default)]
    pub note_to_share: String,
    /// Full NetBird group names DERIVED from the node-class (ADR 1116 §9) —
    /// the answer to "which groups does this machine belong in", which nobody
    /// types any more. Always populated, whether or not the portal minted the
    /// key itself.
    #[serde(default)]
    pub mesh_groups: Vec<String>,
    /// One-off setup key carrying exactly those groups. Empty when the portal
    /// is not configured to mint (`mesh-key-mint-enabled` off), in which case
    /// `mesh_note` says so rather than letting an absent key read as "no mesh
    /// membership needed".
    #[serde(default)]
    pub mesh_setup_key: String,
    #[serde(default)]
    pub mesh_note: String,
    /// Names the exercise the mesh key was scoped to; empty for the goatnet
    /// site scope.
    #[serde(default)]
    pub mesh_scope: String,
    /// A keyless source (ADR 1251): a slot and custody, no key.
    #[serde(default)]
    pub keyless: bool,
    /// The named carriage rules the entry's `pods` asked for, one per pod:
    /// `{pod_slot, rule_id, state, error_code, error}` (ADR 1251).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub carriage: Vec<serde_json::Value>,
}

/// The per-machine half of an enrollment act — what varies machine-to-machine
/// inside a bulk act (mirrors the portal's `machineSpec`). `Deserialize` so
/// the CLI can read a YAML/JSON list of these straight from a spec file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineBulkSpec {
    pub machine_handle: String,
    pub node_class: String,
    pub autonomy: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// A PLATFORM's declared sub-workload composition (function classes) —
    /// ADR 1098. Omitted for a simple system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workloads: Option<Vec<String>>,
    /// A keyless source (ADR 1251, pod-carriage-and-provenance.md §7.3): the
    /// portal allocates a slot and records custody but mints no key or
    /// certificate. Omitted for an ordinary machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyless: Option<bool>,
    /// The ingress adapters (their slots) that may publish for a keyless
    /// source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapters: Option<Vec<String>>,
    /// How a keyless source is received by its adapter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receive: Option<MachineReceiveSpec>,
    /// Pods (their slots) asked to carry this machine: each becomes a named
    /// carriage rule request at enrollment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pods: Option<Vec<String>>,
}

/// How an ingress adapter receives a keyless source (§7.3): the interface
/// (`udp`), the port it listens on and the one sender address it accepts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineReceiveSpec {
    pub interface: String,
    pub port: u16,
    pub sender: String,
}

/// `POST /api/machines/enroll-bulk` body (machine-mesh-alignment D7): N
/// machines under ONE custodian in one operator act — N independent mints,
/// one authorization, one summary audit act. `custodian`/`exercise` follow
/// the single-door contract; the server caps an act at 100 entries.
#[derive(Debug, Clone, Serialize)]
pub struct MachineBulkEnrollSpec {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custodian: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exercise: Option<String>,
    pub machines: Vec<MachineBulkSpec>,
}

/// One entry of the bulk-enroll response: `status` is `"minted"` (with the
/// full single-enroll bundle in `result`) or `"failed"` (with the same
/// error-code vocabulary the single door refuses with).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineBulkEnrollEntry {
    pub machine_handle: String,
    pub status: String,
    #[serde(default)]
    pub error_code: String,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub result: Option<MachineEnrollResult>,
}

/// The `POST /api/machines/enroll-bulk` 200 body. The server returns 200 even
/// with partial failures — the per-entry statuses ARE the result of the act;
/// a caller that wants all-or-nothing checks `failed == 0` and revokes.
/// `quota_remaining` is `-1` when the post-act quota read failed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineBulkEnrollResult {
    pub custodian: String,
    #[serde(default)]
    pub minted: i64,
    #[serde(default)]
    pub failed: i64,
    #[serde(default)]
    pub quota_remaining: i64,
    #[serde(default)]
    pub entries: Vec<MachineBulkEnrollEntry>,
}

/// The `POST /api/machines/{anchor}/mesh-key` 200 body (machine-mesh-alignment
/// D1): the quota-neutral mesh-key re-mint for an already-enrolled machine —
/// groups re-derived from the BORN-AS node-class, a fresh one-off key. Same
/// mesh-field semantics as [`MachineEnrollResult`]: an empty `mesh_setup_key`
/// means minting is off and `mesh_note` says so.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineMeshKeyResult {
    pub slot_id: String,
    pub system_handle: String,
    pub node_class: String,
    #[serde(default)]
    pub mesh_groups: Vec<String>,
    #[serde(default)]
    pub mesh_setup_key: String,
    #[serde(default)]
    pub mesh_note: String,
    #[serde(default)]
    pub mesh_scope: String,
}

/// The `DELETE /api/machines/{anchor}` 200 body — the machine revoke leg
/// (mesh-first, ADR 1031). Every list is the inventory of what was actually
/// removed rather than a count, because "cut" is only checkable if it names
/// the peer and key ids. `mesh_cut: false` is a real answer, not a failure: a
/// portal with no mgmt credential never minted the key either, and `mesh_note`
/// names the manual step.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineRevokeResult {
    pub slot_id: String,
    pub system_handle: String,
    #[serde(default)]
    pub node_class: String,
    #[serde(default)]
    pub custodian: String,
    #[serde(default)]
    pub mesh_cut: bool,
    #[serde(default)]
    pub peers_deleted: Vec<String>,
    #[serde(default)]
    pub keys_deleted: Vec<String>,
    #[serde(default)]
    pub keys_already_spent: Vec<String>,
    #[serde(default)]
    pub mesh_note: String,
    #[serde(default)]
    pub slot_freed: bool,
    #[serde(default)]
    pub quota_remaining: i64,
    #[serde(default)]
    pub note: String,
}

/// One enrolled machine as the custody surface returns it (`GET /api/machines`,
/// ADR 1096 stage 5).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineListItem {
    pub slot_id: String,
    pub system_handle: String,
    pub custodian: String,
    pub node_class: String,
    pub autonomy: String,
    pub affiliation: String,
    #[serde(default)]
    pub workloads: Vec<String>,
    #[serde(default)]
    pub enrolled_at: i64,
}

/// A custodian's derived quota view, as carried on a single-custodian machine
/// list (`GET /api/machines?custodian=…` or a vendor-scoped call).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineQuotaView {
    pub custodian: String,
    pub quota: i64,
    pub used: i64,
    pub remaining: i64,
}

/// Set a custodian's machine enrollment quota (`POST /api/machines/grant`,
/// operator-only). Include `affiliation` (and optional `site`) to seed or
/// replace the full grant — required the first time, since a machine inherits
/// its custodian's unit. Omit `affiliation` to adjust only the quota of a grant
/// that already exists.
#[derive(Debug, Clone, Serialize)]
pub struct MachineGrantSpec {
    pub custodian: String,
    pub quota: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub affiliation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    /// ADR 1113 delegated network-admin entitlement. `None` means "say nothing"
    /// — the server leaves the existing entitlement untouched, so a routine
    /// quota bump can never silently revoke it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_admin: Option<bool>,
}
/// Preview by default; applying requires the exact server preview revision.
#[derive(Debug, Clone, Serialize)]
pub struct AffiliationRepairSpec {
    pub from: Vec<String>,
    pub to: String,
    pub reason: String,
    pub apply: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AffiliationRepairRow {
    pub kind: String,
    pub id: String,
    pub affiliation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AffiliationRepairResult {
    pub from: Vec<String>,
    pub to: String,
    pub revision: String,
    pub rows: Vec<AffiliationRepairRow>,
    pub grants: usize,
    pub slots: usize,
    pub applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audit_id: Option<i64>,
}

/// The `GET /api/machines` body: the fleet (operator) or a custodian's machines,
/// with the quota present only on a single-custodian view.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineListResult {
    #[serde(default)]
    pub machines: Vec<MachineListItem>,
    #[serde(default)]
    pub quota: Option<MachineQuotaView>,
}

impl PortalClient {
    /// `POST /api/orgs` — admin: onboard an entity (org / unit / system /
    /// partner — ADR 1052, no longer "vendor"-specific) and RETURN the full
    /// onboarding bundle (api_key + bundle_url + uri_san + slot_id). The
    /// bundle-returning sibling of [`create_vendor`](Self::create_vendor)
    /// (the pre-ADR-1052 name kept until that rename track lands), used by the
    /// native fast-path onboard (`goat admin onboard --native`, P2.1). In
    /// per-uuid slot-pool mode (ADR 1025) `req.prefix` is the human
    /// handle and the portal allocates a slot anchor; the response's
    /// `slot_id`/`system_handle` carry the assignment. `req` reuses the
    /// pre-existing `NewVendor` request type (renamed wholesale by ADR 1052).
    ///
    /// Status mapping (verified against the Go reference, internal/api/handlers.go):
    /// 201 = fresh mint (success); 409 = the prefix/alias is already
    /// onboarded (the api_key + bundle are NOT regenerable — surfaced as
    /// `Http {status: 409}` so the caller can point at rotate/revoke); 200 =
    /// partial success (the row exists but ACL render / storage provision
    /// failed and the credential won't authorize writes) — surfaced as
    /// [`PortalError::Transient`] carrying the portal's `note_to_share`, the
    /// fail-loud answer to silent partials (the playbook's Phase 4.0a).
    /// `POST /api/access/grants` — create a preemptive data-access grant
    /// (ADR 1075 §12, D1 mutation verb). The key must be operator or the
    /// producer's custodian (server-enforced). Returns the created row.
    /// `POST /api/machines/enroll` — ADR 1096 stage 2: enroll one machine
    /// against a custodian's enrollment_grant, returning its minted bundle.
    /// Custodian-authed; the server applies the infra-vs-self-service gate per
    /// node-class and enforces the quota atomically. 201 = minted; a non-2xx
    /// (403 no-grant/gate, 409 quota/alias, 400 bad grammar) surfaces as
    /// [`PortalError::Http`] / [`PortalError::HttpWithBody`] so the caller can print the specific refusal.
    pub async fn enroll_machine(
        &self,
        req: &MachineEnrollSpec,
    ) -> Result<MachineEnrollResult, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/machines/enroll", inner.base_url);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(req)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::CREATED => resp
                .json::<MachineEnrollResult>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => {
                warn!(url = %url, status = %s, "enroll_machine non-2xx");
                Err(non_2xx(resp).await)
            }
        }
    }

    /// Operator-only preview or atomic repair of legacy affiliation spellings.
    /// Mutations are never automatically retried. An older portal's 404 is an error.
    pub async fn repair_machine_affiliation(
        &self,
        spec: &AffiliationRepairSpec,
    ) -> Result<AffiliationRepairResult, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        // This mutation must never be replayed by redirect or transport policy.
        // Build separately so existing portal operations retain their policies.
        let timeout = portal_timeout();
        let mut builder = Client::builder()
            .timeout(timeout)
            .connect_timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never());
        if let Some((host, addr)) = &inner.repair_resolve {
            builder = builder.resolve(host, *addr);
        }
        if let Some(actor) = &inner.repair_actor {
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert("x-goat-operator-actor", actor.clone());
            builder = builder.default_headers(headers);
        }
        let http = builder
            .build()
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        let resp = http
            .post(format!(
                "{}/api/machines/affiliation/repair",
                inner.base_url
            ))
            .bearer_auth(&inner.api_key)
            .json(spec)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        if resp.status() != StatusCode::OK {
            return Err(non_2xx(resp).await);
        }
        resp.json::<AffiliationRepairResult>()
            .await
            .map_err(|e| PortalError::Decode(e.to_string()))
    }

    /// `POST /api/machines/grant` — operator-only: set (create or adjust) a
    /// custodian's machine enrollment quota. Include `affiliation` in `spec` to
    /// seed a new grant; omit it to bump only the quota of an existing one.
    /// Returns the resulting quota view (quota/used/remaining). A non-2xx (403
    /// non-operator, 400 missing-affiliation-on-first-grant) surfaces as
    /// [`PortalError::Http`] / [`PortalError::HttpWithBody`].
    pub async fn set_machine_grant(
        &self,
        spec: &MachineGrantSpec,
    ) -> Result<MachineQuotaView, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/machines/grant", inner.base_url);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(spec)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => {
                #[derive(Deserialize)]
                struct Wrap {
                    quota: MachineQuotaView,
                }
                resp.json::<Wrap>()
                    .await
                    .map(|w| w.quota)
                    .map_err(|e| PortalError::Decode(e.to_string()))
            }
            s => {
                warn!(url = %url, status = %s, "set_machine_grant non-2xx");
                Err(non_2xx(resp).await)
            }
        }
    }

    /// `GET /api/machines[?custodian=<handle>]` — ADR 1096 stage 5 custody
    /// surface. With no custodian an operator gets the whole fleet; a
    /// vendor-scoped caller always gets only its own machines (the server scopes
    /// it). A single-custodian view carries that custodian's quota.
    pub async fn list_machines(
        &self,
        custodian: Option<&str>,
    ) -> Result<MachineListResult, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        // Custodian handles are lowercase [a-z0-9-], so no percent-encoding needed.
        let url = match custodian {
            Some(c) if !c.is_empty() => format!("{}/api/machines?custodian={}", inner.base_url, c),
            _ => format!("{}/api/machines", inner.base_url),
        };
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<MachineListResult>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => {
                warn!(url = %url, status = %s, "list_machines non-2xx");
                Err(non_2xx(resp).await)
            }
        }
    }

    /// `POST /api/machines/{anchor}/mesh-key` — quota-neutral mesh-key re-mint
    /// for an already-enrolled machine (machine-mesh-alignment D1): the
    /// join-window recovery when the enroll-time key expired before the box
    /// joined. `exercise` scopes the key to an exercise's synthetic-site
    /// groups; `None` = the goatnet site scope. 200 = minted; a non-2xx (404
    /// not-a-machine, 403 custodian mismatch, 409 no mesh derivation for a
    /// legacy born-as class, 400 unknown exercise, 502 mint failure) surfaces
    /// as [`PortalError::Http`] / [`PortalError::HttpWithBody`] so the caller can print the specific refusal.
    pub async fn machine_mesh_key(
        &self,
        anchor: &str,
        exercise: Option<&str>,
    ) -> Result<MachineMeshKeyResult, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/machines/{}/mesh-key", inner.base_url, anchor);
        #[derive(Serialize)]
        struct Body<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            exercise: Option<&'a str>,
        }
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(&Body { exercise })
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<MachineMeshKeyResult>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => {
                warn!(url = %url, status = %s, "machine_mesh_key non-2xx");
                Err(non_2xx(resp).await)
            }
        }
    }

    /// `DELETE /api/machines/{anchor}` — retire an enrolled machine: cut its
    /// peer and any unconsumed setup key on the mgmt server, then free the
    /// slot and delete the anchor row (mesh-first, ADR 1031). Accepts the
    /// machine's handle as well as its 32-hex anchor. Quota returns by
    /// construction. A non-2xx (404 not-a-machine or already revoked, 403
    /// custodian mismatch, 409 the anchor still owns non-retired topics, 502
    /// the mesh cut failed and NOTHING was changed) surfaces as
    /// [`PortalError::Http`] / [`PortalError::HttpWithBody`].
    pub async fn revoke_machine(&self, anchor: &str) -> Result<MachineRevokeResult, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/machines/{}", inner.base_url, anchor);
        let resp = inner
            .http
            .delete(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<MachineRevokeResult>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => {
                warn!(url = %url, status = %s, "revoke_machine non-2xx");
                Err(non_2xx(resp).await)
            }
        }
    }

    /// `POST /api/machines/enroll-bulk` — enroll N machines under ONE
    /// custodian in one operator act (machine-mesh-alignment D7). The server
    /// returns 200 even with partial failures; the per-entry statuses in the
    /// result carry the act's outcome, so a 200 here is NOT "all minted" —
    /// check `failed`. A non-2xx (whole-act refusal: bad body, mixed
    /// custodians, over the 100-entry cap, no grant) surfaces as
    /// [`PortalError::Http`] / [`PortalError::HttpWithBody`].
    pub async fn enroll_machines_bulk(
        &self,
        req: &MachineBulkEnrollSpec,
    ) -> Result<MachineBulkEnrollResult, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/machines/enroll-bulk", inner.base_url);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(req)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<MachineBulkEnrollResult>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            s => {
                warn!(url = %url, status = %s, "enroll_machines_bulk non-2xx");
                Err(non_2xx(resp).await)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ADR 1096 stage 2 — decode the machine-enroll 201 bundle the portal emits.
    #[test]
    fn machine_enroll_result_decodes() {
        let body = r#"{
            "slot_id":"a1b2c3d4e5f60718293a4b5c6d7e8f90",
            "system_handle":"fra-sensor-01",
            "custodian":"alice",
            "node_class":"SENSOR",
            "autonomy":"supervised",
            "affiliation":"usareur-af",
            "api_key":"sk-machine-xyz",
            "bundle_url":"/api/vendor-bundle/a1b2c3d4e5f60718293a4b5c6d7e8f90/tok.tar.gz",
            "bundle_token":"tok",
            "uri_san":"urn:goat:zagros:org=a1b2c3d4e5f60718293a4b5c6d7e8f90",
            "quota_remaining":3,
            "note_to_share":"Deliver the cert tarball OOB."
        }"#;
        let r: MachineEnrollResult = serde_json::from_str(body).unwrap();
        assert_eq!(r.custodian, "alice");
        assert_eq!(r.node_class, "SENSOR");
        assert_eq!(r.autonomy, "supervised");
        assert_eq!(r.affiliation, "usareur-af");
        assert_eq!(r.slot_id, "a1b2c3d4e5f60718293a4b5c6d7e8f90");
        assert_eq!(r.quota_remaining, 3);
        assert!(!r.api_key.is_empty());
    }

    // custodian/display_name are skipped when None (self-service body).
    #[test]
    fn machine_enroll_spec_omits_none_fields() {
        let spec = MachineEnrollSpec {
            machine_handle: "proc-1".into(),
            node_class: "PROCESSOR".into(),
            autonomy: "autonomous".into(),
            custodian: None,
            display_name: None,
            workloads: None,
            exercise: None,
            keyless: None,
            adapters: None,
            receive: None,
            pods: None,
        };
        let j = serde_json::to_string(&spec).unwrap();
        assert!(
            !j.contains("custodian"),
            "custodian must be omitted when None: {j}"
        );
        assert!(
            !j.contains("display_name"),
            "display_name must be omitted when None: {j}"
        );
        assert!(
            !j.contains("workloads"),
            "workloads must be omitted when None: {j}"
        );
        assert!(
            !j.contains("exercise"),
            "exercise must be omitted when None: {j}"
        );
        assert!(j.contains("\"node_class\":\"PROCESSOR\""));
        // present when set
        let spec2 = MachineEnrollSpec {
            custodian: Some("bob".into()),
            ..spec
        };
        assert!(serde_json::to_string(&spec2)
            .unwrap()
            .contains("\"custodian\":\"bob\""));
    }

    #[tokio::test]
    async fn disabled_client_short_circuits_enroll_machine() {
        let c = PortalClient::new(String::new(), String::new());
        let spec = MachineEnrollSpec {
            machine_handle: "x".into(),
            node_class: "SENSOR".into(),
            autonomy: "manual".into(),
            custodian: None,
            display_name: None,
            workloads: None,
            exercise: None,
            keyless: None,
            adapters: None,
            receive: None,
            pods: None,
        };
        assert!(matches!(
            c.enroll_machine(&spec).await,
            Err(PortalError::Disabled)
        ));
        assert!(matches!(
            c.list_machines(None).await,
            Err(PortalError::Disabled)
        ));
        assert!(matches!(
            c.list_machines(Some("alice")).await,
            Err(PortalError::Disabled)
        ));
        assert!(matches!(
            c.machine_mesh_key("a1b2c3d4e5f60718293a4b5c6d7e8f90", None)
                .await,
            Err(PortalError::Disabled)
        ));
        let bulk = MachineBulkEnrollSpec {
            custodian: None,
            exercise: None,
            machines: vec![],
        };
        assert!(matches!(
            c.enroll_machines_bulk(&bulk).await,
            Err(PortalError::Disabled)
        ));
    }

    // ADR 1096 stage 5 — decode a single-custodian machine list (machines + quota).
    #[test]
    fn machine_list_result_decodes() {
        let body = r#"{
            "machines":[
                {"slot_id":"aa","system_handle":"alice-sensor-1","custodian":"alice",
                 "node_class":"SENSOR","autonomy":"supervised","affiliation":"usareur-af","enrolled_at":1700},
                {"slot_id":"bb","system_handle":"alice-eff-1","custodian":"alice",
                 "node_class":"EFFECTOR","autonomy":"remote","affiliation":"usareur-af","enrolled_at":1701}
            ],
            "quota":{"custodian":"alice","quota":5,"used":2,"remaining":3}
        }"#;
        let r: MachineListResult = serde_json::from_str(body).unwrap();
        assert_eq!(r.machines.len(), 2);
        assert_eq!(r.machines[0].node_class, "SENSOR");
        let q = r.quota.expect("single-custodian view carries quota");
        assert_eq!(q.remaining, 3);
        assert_eq!(q.used, 2);
    }

    // Fleet view: machines present, quota omitted; and a fully empty body.
    #[test]
    fn machine_list_tolerates_missing_quota_and_empty() {
        let fleet: MachineListResult =
            serde_json::from_str(r#"{"machines":[{"slot_id":"x","system_handle":"h","custodian":"c","node_class":"PLATFORM","autonomy":"manual","affiliation":"u"}]}"#).unwrap();
        assert_eq!(fleet.machines.len(), 1);
        assert!(fleet.quota.is_none());
        assert_eq!(fleet.machines[0].enrolled_at, 0); // defaulted

        let empty: MachineListResult = serde_json::from_str("{}").unwrap();
        assert!(empty.machines.is_empty());
        assert!(empty.quota.is_none());
    }

    // machine-mesh-alignment — the enroll 201 now carries the mesh half
    // (groups + one-off key + note) and an optional exercise scope; a body
    // without them (older portal) still decodes with empty defaults.
    #[test]
    fn machine_enroll_result_decodes_mesh_fields_and_scope() {
        let body = r#"{
            "slot_id":"a1b2c3d4e5f60718293a4b5c6d7e8f90",
            "system_handle":"fra-sensor-01",
            "custodian":"alice",
            "node_class":"SENSOR-FEED",
            "autonomy":"supervised",
            "affiliation":"usareur-af",
            "api_key":"sk-machine-xyz",
            "bundle_url":"/api/vendor-bundle/a1b2c3d4e5f60718293a4b5c6d7e8f90/tok.tar.gz",
            "mesh_groups":["ZAGROS-SENSOR-FEEDS","ZAGROS-SITE-A"],
            "mesh_setup_key":"nbsk-one-off",
            "mesh_note":"single-use, 24h join window",
            "mesh_scope":"lion-strike"
        }"#;
        let r: MachineEnrollResult = serde_json::from_str(body).unwrap();
        assert_eq!(r.mesh_groups, vec!["ZAGROS-SENSOR-FEEDS", "ZAGROS-SITE-A"]);
        assert_eq!(r.mesh_setup_key, "nbsk-one-off");
        assert_eq!(r.mesh_scope, "lion-strike");

        let bare: MachineEnrollResult = serde_json::from_str(
            r#"{"slot_id":"a","system_handle":"h","custodian":"c","node_class":"KID",
                "autonomy":"manual","affiliation":"u","api_key":"k","bundle_url":"/b"}"#,
        )
        .unwrap();
        assert!(bare.mesh_groups.is_empty());
        assert!(bare.mesh_setup_key.is_empty());
        assert!(bare.mesh_scope.is_empty());
    }

    // machine-mesh-alignment D1 — decode the mesh-key re-mint 200, with and
    // without a minted key (mint-disabled portals return note-only).
    #[test]
    fn machine_mesh_key_result_decodes() {
        let body = r#"{
            "slot_id":"a1b2c3d4e5f60718293a4b5c6d7e8f90",
            "system_handle":"fra-sensor-01",
            "node_class":"SENSOR-FEED",
            "mesh_groups":["ZAGROS-SENSOR-FEEDS"],
            "mesh_setup_key":"nbsk-fresh",
            "mesh_note":"single-use, 24h join window",
            "mesh_scope":"lion-strike"
        }"#;
        let r: MachineMeshKeyResult = serde_json::from_str(body).unwrap();
        assert_eq!(r.system_handle, "fra-sensor-01");
        assert_eq!(r.mesh_groups, vec!["ZAGROS-SENSOR-FEEDS"]);
        assert_eq!(r.mesh_setup_key, "nbsk-fresh");
        assert_eq!(r.mesh_scope, "lion-strike");

        let off: MachineMeshKeyResult = serde_json::from_str(
            r#"{"slot_id":"a","system_handle":"h","node_class":"KID",
                "mesh_groups":["G"],"mesh_note":"mesh-key minting is off on this portal"}"#,
        )
        .unwrap();
        assert!(off.mesh_setup_key.is_empty());
        assert!(!off.mesh_note.is_empty());
        assert!(off.mesh_scope.is_empty());
    }

    // machine-mesh-alignment D7 — the bulk request omits None custodian/exercise
    // (self-service, site scope) and carries them when set.
    #[test]
    fn machine_bulk_enroll_spec_omits_none_fields() {
        let spec = MachineBulkEnrollSpec {
            custodian: None,
            exercise: None,
            machines: vec![MachineBulkSpec {
                machine_handle: "fra-sensor-01".into(),
                node_class: "SENSOR-FEED".into(),
                autonomy: "supervised".into(),
                display_name: None,
                workloads: None,
                keyless: None,
                adapters: None,
                receive: None,
                pods: None,
            }],
        };
        let j = serde_json::to_string(&spec).unwrap();
        assert!(
            !j.contains("custodian"),
            "custodian must be omitted when None: {j}"
        );
        assert!(
            !j.contains("exercise"),
            "exercise must be omitted when None: {j}"
        );
        assert!(
            !j.contains("display_name"),
            "display_name must be omitted when None: {j}"
        );
        assert!(j.contains("\"machine_handle\":\"fra-sensor-01\""));

        let spec2 = MachineBulkEnrollSpec {
            custodian: Some("alice".into()),
            exercise: Some("lion-strike".into()),
            ..spec
        };
        let j2 = serde_json::to_string(&spec2).unwrap();
        assert!(j2.contains("\"custodian\":\"alice\""));
        assert!(j2.contains("\"exercise\":\"lion-strike\""));
    }

    // machine-mesh-alignment D7 — decode a mixed bulk result (one minted with
    // its full bundle, one failed with the single-door error vocabulary).
    #[test]
    fn machine_bulk_enroll_result_decodes_mixed() {
        let body = r#"{
            "custodian":"alice",
            "minted":1,
            "failed":1,
            "quota_remaining":3,
            "entries":[
                {"machine_handle":"fra-sensor-01","status":"minted","result":{
                    "slot_id":"a1b2c3d4e5f60718293a4b5c6d7e8f90","system_handle":"fra-sensor-01",
                    "custodian":"alice","node_class":"SENSOR-FEED","autonomy":"supervised",
                    "affiliation":"usareur-af","api_key":"sk-1","bundle_url":"/b1",
                    "mesh_groups":["ZAGROS-SENSOR-FEEDS"],"mesh_setup_key":"nbsk-1","mesh_note":"n"}},
                {"machine_handle":"bad-box","status":"failed",
                 "error_code":"reserved_node_class","error":"SENSOR is RESERVED"}
            ]
        }"#;
        let r: MachineBulkEnrollResult = serde_json::from_str(body).unwrap();
        assert_eq!(r.custodian, "alice");
        assert_eq!((r.minted, r.failed, r.quota_remaining), (1, 1, 3));
        assert_eq!(r.entries.len(), 2);
        let minted = r.entries[0]
            .result
            .as_ref()
            .expect("minted entry carries the bundle");
        assert_eq!(minted.mesh_setup_key, "nbsk-1");
        assert!(r.entries[0].error_code.is_empty());
        assert_eq!(r.entries[1].status, "failed");
        assert_eq!(r.entries[1].error_code, "reserved_node_class");
        assert!(r.entries[1].result.is_none());
    }
}
