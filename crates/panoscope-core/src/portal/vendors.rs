//! Vendors: listing, creating, rotating and rekeying them, their aliases,
//! data roles and envelopes, and their bundles.

use super::*;

/// Vendor row as returned by `GET /api/vendors`. The portal carries
/// more fields than this; we deserialize only the prefix + display
/// name (everything else is ignored via #[serde(default)]).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Vendor {
    pub prefix: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    /// Notional/synthetic org flag (the shipped precursor of the ADR 1075
    /// `fidelity: notional` label). Default false for portals that predate
    /// the field.
    #[serde(default)]
    pub synthetic: bool,
    #[serde(default)]
    pub sponsor_authorized: bool,
    #[serde(default)]
    pub sponsor_max_tier: String,
    /// Live (non-retired) declared topic rows for this org. `None` when the
    /// portal predates the field — unknown, which a catalog must render as
    /// "shown", never as "nothing declared".
    #[serde(default)]
    pub declared_topics: Option<i64>,
}

/// Listing envelope from `GET /api/orgs` (or legacy `/api/vendors`). The
/// migrated portal dual-emits BOTH `orgs` and `vendors` (identical rows), so
/// these are distinct optional fields — a `#[serde(alias)]` would trip a
/// duplicate-field error when both are present (ADR 1052 Phase 2). Prefer
/// `orgs`; fall back to `vendors` for an un-migrated portal.
#[derive(Deserialize)]
struct VendorsEnvelope {
    #[serde(default)]
    orgs: Option<Vec<Vendor>>,
    #[serde(default)]
    vendors: Option<Vec<Vendor>>,
}

impl VendorsEnvelope {
    fn into_rows(self) -> Vec<Vendor> {
        self.orgs.or(self.vendors).unwrap_or_default()
    }
}

/// One slot's UUID↔alias mapping from `GET /api/aliases` (ADR 1039).
/// `slot_id` is the canonical machine key; `alias` is the human name.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AliasRow {
    pub slot_id: String,
    pub alias: String,
}

#[derive(Deserialize)]
struct AliasesEnvelope {
    aliases: Vec<AliasRow>,
}

/// The `GET /api/access/data-roles` resolver response (ADR 1074 B1). Only
/// the `roles` array is consumed here (the derived `data.view.*` grammar);
/// `principal`/`producers`/`derived_at`/`freshness`/`notes` are ignored —
/// panoscope folds the roles into its `ViewerScope`, nothing else.
#[derive(Deserialize)]
struct DataRolesEnvelope {
    #[serde(default)]
    roles: Vec<String>,
}

/// One actor's declared throughput envelope from `GET /api/envelopes`
/// (ADR 1045). The eight `{min,mean,high,max}` × `{msgs/s,bytes/s}` numbers a
/// live footprint is judged against, keyed by the write `anchor`. `source` is
/// "default" (rough class-baseline placeholder) or "edited" (party-set). Extra
/// portal fields (created_at/updated_at/class_key) are ignored.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvelopeRow {
    pub anchor: String,
    pub min_msgs_per_s: f64,
    pub mean_msgs_per_s: f64,
    pub high_msgs_per_s: f64,
    pub max_msgs_per_s: f64,
    pub min_bytes_per_s: f64,
    pub mean_bytes_per_s: f64,
    pub high_bytes_per_s: f64,
    pub max_bytes_per_s: f64,
    #[serde(default)]
    pub source: String,
}

#[derive(Deserialize)]
struct EnvelopesEnvelope {
    envelopes: Vec<EnvelopeRow>,
}

/// Request body for `POST /api/vendors`. Mirrors the Go reference's
/// `createVendorReq`. The portal accepts `auto_approve: true` only
/// when the operator token has admin scope.
#[derive(Debug, Clone, Default, Serialize)]
pub struct NewVendor {
    pub prefix: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(default)]
    pub synthetic: bool,
    #[serde(default)]
    pub auto_approve: bool,
    /// Sponsorship annotation (ADR 1071), copied from the manifest's
    /// `sponsorship:` block at onboard so the identity can mint
    /// candidate-onboarding invites / vouch at stage 2 from day one.
    #[serde(default)]
    pub sponsor_authorized: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sponsor_max_tier: String,
    /// Optional Ory-login console binding for the sponsorship (ADR 1072).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sponsor_email: String,
    /// Machine-enrollment grant seeded at onboard (ADR 1096): how many machines
    /// this custodian may enroll without a separate operator grant. Paired with
    /// `affiliation` (the unit a machine inherits) — a quota with no affiliation
    /// is skipped server-side. Omitted (0) leaves the grant unset.
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub machine_quota: i64,
    /// The custodian's unit, stamped on every machine they enroll (from the
    /// manifest `affiliation.id`). Only meaningful alongside `machine_quota`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub affiliation: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub site: String,
    /// Onboard the slot WITHOUT minting its fabric credential (mint-on-collect,
    /// docs/design/fabric-credential-collection.md). The slot, the person
    /// linkage and the org row are created; the api_key and cert are not. Their
    /// owner mints them by collecting from the console, which is the only way
    /// the plaintext reaches the person rather than passing through an operator.
    ///
    /// PEOPLE ONLY: a machine cannot complete an Ory login and so can never
    /// collect, so deferring a machine's credential would strand it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub defer_credential: bool,
    /// Allocate this org's slot from the PRE-CUT PARTNER BLOCK bound to this
    /// lane-set (ADR 1138), e.g. `["REL-ALL","REL-PARTNER"]`, instead of the lowest
    /// free slot. Order-insensitive.
    ///
    /// This is what makes a partner mint land on a slot whose
    /// `partner-<anchor>` subject the router has ALREADY rendered — no ACL
    /// edit, no fabric restart. Omitted = an ordinary slot, which for a partner
    /// means they are NOT partitioned and read the whole fabric until someone
    /// hand-carves them.
    ///
    /// EXPLICIT, never inferred from affiliation: which lanes a partner may
    /// read is a release decision with an owner. The portal REFUSES the mint if
    /// no block declares this exact lane-set rather than falling back to an
    /// ordinary slot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partner_lanes: Vec<String>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Response from `POST /api/vendors/{vendor}/rotate` — the in-place
/// cert re-issue. Carries the fresh one-time bundle URL + portal api_key
/// for the SAME anchor; the operator hands the tarball to the peer and
/// restarts it. Only the leaf cert + api_key are new (the anchor / alias
/// / write namespace / ACL are unchanged). The server emits the full
/// createVendorResponse shape; we keep only the rotation-relevant fields.
#[derive(Debug, Clone, Deserialize)]
pub struct RotatedCert {
    pub prefix: String,
    pub api_key: String,
    pub bundle_url: String,
    pub bundle_token: String,
    pub uri_san: String,
    #[serde(default)]
    pub system_handle: String,
}

/// Response from `POST /api/orgs/{vendor}/rekey` — the key-only reissue
/// (goat#1193). Carries the fresh portal api_key and its anchor, nothing else:
/// rekey mints no cert, so there is no bundle URL or token to return.
#[derive(Debug, Clone, Deserialize)]
pub struct RekeyedKey {
    pub prefix: String,
    pub api_key: String,
}

impl PortalClient {
    /// `GET /api/vendors` → all registered vendor prefixes. Returns
    /// an empty vec if the portal exists but has no vendors enrolled;
    /// `Err(Disabled)` if no client is configured.
    pub async fn list_vendors(&self) -> Result<Vec<Vendor>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = self.vurl(inner, "").await;
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => {
                let env: VendorsEnvelope = resp
                    .json()
                    .await
                    .map_err(|e| PortalError::Decode(e.to_string()))?;
                Ok(env.into_rows())
            }
            s => {
                warn!(url = %url, status = %s, "list_vendors non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `GET /api/aliases` → the slot_id↔human-alias map (ADR 1039) used by
    /// the display layer. Empty vec if the goatnet is per-vendor (no slots);
    /// `Err(Disabled)` if no client is configured. The caller caches this and
    /// degrades to raw UUIDs when it can't be fetched — aliases never block.
    pub async fn list_aliases(&self) -> Result<Vec<AliasRow>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/aliases", inner.base_url);
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => {
                let env: AliasesEnvelope = resp
                    .json()
                    .await
                    .map_err(|e| PortalError::Decode(e.to_string()))?;
                Ok(env.aliases)
            }
            s => {
                warn!(url = %url, status = %s, "list_aliases non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `GET /api/access/data-roles?email=<addr>` → the registry-derived
    /// `data.view.*` roles for a human principal (ADR 1074 resolver, build
    /// item B1). The portal owns the derivation (Kratos identity ↔ roster
    /// email-hash join + in-effect grant rows); this returns only the
    /// `roles` array. Auth is the client's bearer key, which MUST be
    /// lookup-authorized (an operator token or the console↔portal lookup
    /// secret — the resolver gates on `lookupAuthorized`). `Err(Disabled)`
    /// if no client is configured; a non-2xx (incl. 404 unknown principal)
    /// is surfaced so the caller can fail closed (leave the base scope).
    pub async fn fetch_data_roles(&self, email: &str) -> Result<Vec<String>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/access/data-roles", inner.base_url);
        let resp = inner
            .http
            .get(&url)
            .query(&[("email", email)])
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => {
                let env: DataRolesEnvelope = resp
                    .json()
                    .await
                    .map_err(|e| PortalError::Decode(e.to_string()))?;
                Ok(env.roles)
            }
            s => {
                warn!(url = %url, status = %s, "fetch_data_roles non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `GET /api/envelopes` → the anchor↔throughput-envelope map (ADR 1045)
    /// the reveal layer (`goat top`) caches to render each producer's band.
    /// Empty vec when no envelopes are declared; `Err(Disabled)` if no client
    /// is configured. The caller caches this and degrades to "no envelope"
    /// (an honest `—`, never a faked verdict) when it can't be fetched.
    pub async fn list_envelopes(&self) -> Result<Vec<EnvelopeRow>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/envelopes", inner.base_url);
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => {
                let env: EnvelopesEnvelope = resp
                    .json()
                    .await
                    .map_err(|e| PortalError::Decode(e.to_string()))?;
                Ok(env.envelopes)
            }
            s => {
                warn!(url = %url, status = %s, "list_envelopes non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `POST /api/vendors` — admin: register a new vendor. Mirrors
    /// the Go reference at ops/goat-zenoh-portal/internal/pubsubstate/
    /// client.go CreateVendor. Returns `Err(Http {status: 409})` on
    /// already-exists (caller can map to "ok, exists" idempotency).
    /// Admin-gated server-side via the PORTAL_OPERATOR_API_KEY token
    /// scope; this client just submits the request and surfaces the
    /// portal's 401/403 if the token isn't admin.
    pub async fn create_vendor(&self, req: NewVendor) -> Result<(), PortalError> {
        // Same endpoint + admin gate as onboard_org; the only difference is
        // that `goat admin vendor create` does not render an onboarding bundle,
        // so it drops the response body. Delegate to keep one HTTP path.
        self.onboard_org(req).await.map(|_| ())
    }

    /// GET a one-time onboarding-bundle tarball and write it to `dest`. `path`
    /// is the portal-relative `bundle_url` from [`OnboardedOrg`] /
    /// [`RotatedCert`] (e.g. `/api/vendor-bundle/<anchor>/<token>.tar.gz`); the
    /// portal base is prepended. The URL is token-gated in its path (no Bearer
    /// auth, matching the playbook's `curl`); it is one-time and ~24 h-lived.
    /// Bundles are small (a cert tarball), so the body is buffered, not streamed.
    pub async fn download_bundle(
        &self,
        path: &str,
        dest: &std::path::Path,
    ) -> Result<(), PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}{}", inner.base_url, path);
        let resp = inner
            .http
            .get(&url)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => {
                let bytes = resp
                    .bytes()
                    .await
                    .map_err(|e| PortalError::Transient(format!("read bundle body: {e}")))?;
                std::fs::write(dest, &bytes)
                    .map_err(|e| PortalError::Transient(format!("write {}: {e}", dest.display())))
            }
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => {
                warn!(url = %url, status = %s, "download_bundle non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `DELETE /api/vendors/{vendor}` — admin: revoke a vendor.
    /// Portal may refuse with 409 if the vendor has non-retired
    /// topics (caller must retire them first); we surface the
    /// status verbatim.
    pub async fn delete_vendor(&self, prefix: &str) -> Result<(), PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = self.vurl(inner, &format!("/{}", prefix)).await;
        let resp = inner
            .http
            .delete(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK | StatusCode::NO_CONTENT => Ok(()),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => {
                warn!(prefix, url = %url, status = %s, "delete_vendor non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `POST /api/vendors/{vendor}/rotate` — admin: re-issue a peer's
    /// cert in place (the "rotate" sibling of revocation). `vendor` is
    /// the existing anchor (= vendor prefix); no slot is allocated and
    /// the anchor / alias / write namespace / ACL are unchanged — only
    /// the leaf cert + portal api_key are fresh. Returns the new bundle
    /// URL + api_key. `Err(NotFound)` on a 404 (rotation re-issues an
    /// existing cert; it does not create — onboard a new one instead).
    pub async fn rotate_vendor(&self, prefix: &str) -> Result<RotatedCert, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = self.vurl(inner, &format!("/{}/rotate", prefix)).await;
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK | StatusCode::CREATED => resp
                .json::<RotatedCert>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => {
                warn!(prefix, url = %url, status = %s, "rotate_vendor non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `POST /api/orgs/{vendor}/rekey` — admin: reissue only the portal api_key
    /// of an existing peer (goat#1193). The lighter sibling of [`rotate_vendor`]:
    /// the mTLS cert, anchor, alias, write namespace, and ACL are untouched, so
    /// there is no bundle to download and no peer restart. Returns the new key;
    /// `Err(NotFound)` on a 404 (rekey reissues, it does not create).
    pub async fn rekey_vendor(&self, prefix: &str) -> Result<RekeyedKey, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        // Hardcoded `orgs`, NOT vurl: rekey is an org-only surface with no
        // /api/vendors twin, so the segment is not a choice. vurl resolves the
        // segment through `seg()`, which caches `vendors` when the probe hits a
        // transport error — that would POST a route the portal never registers
        // and surface the 404 as "portal has no peer" for a live peer.
        let url = format!("{}/api/orgs/{}/rekey", inner.base_url, prefix);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK | StatusCode::CREATED => resp
                .json::<RekeyedKey>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => {
                warn!(prefix, url = %url, status = %s, "rekey_vendor non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ADR 1052 Phase 2: the listing dual-read prefers `orgs`, falls back to the
    // deprecated `vendors`, and tolerates the migrated portal emitting BOTH
    // (identical rows) without a duplicate-field error.
    #[test]
    fn listing_envelope_prefers_orgs_falls_back_to_vendors() {
        // Legacy portal: only `vendors`.
        let legacy: VendorsEnvelope =
            serde_json::from_str(r#"{"vendors":[{"prefix":"acme"}]}"#).unwrap();
        assert_eq!(
            legacy
                .into_rows()
                .into_iter()
                .map(|v| v.prefix)
                .collect::<Vec<_>>(),
            vec!["acme"]
        );

        // Migrated portal: BOTH keys present (dual-emit) — must parse, prefer orgs.
        let dual: VendorsEnvelope = serde_json::from_str(
            r#"{"orgs":[{"prefix":"neworg"}],"vendors":[{"prefix":"neworg"}]}"#,
        )
        .unwrap();
        assert_eq!(
            dual.into_rows()
                .into_iter()
                .map(|v| v.prefix)
                .collect::<Vec<_>>(),
            vec!["neworg"]
        );

        // Org-only (future Phase-3 portal that stopped emitting vendors).
        let org_only: VendorsEnvelope =
            serde_json::from_str(r#"{"orgs":[{"prefix":"o1"}]}"#).unwrap();
        assert_eq!(org_only.into_rows().len(), 1);

        // Empty listing.
        let empty: VendorsEnvelope = serde_json::from_str(r#"{}"#).unwrap();
        assert!(empty.into_rows().is_empty());
    }

    // goat#1193 — key-only reissue decodes the minimal server body: the anchor
    // it belongs to and the fresh api_key, and nothing else. Rekey mints no
    // cert, so there are deliberately no bundle fields to carry.
    #[test]
    fn rekeyed_key_decodes_minimal_body() {
        let body = r#"{"prefix":"acme","api_key":"vp_acme_newkey","note_to_share":"Portal key reissued in place."}"#;
        let k: RekeyedKey = serde_json::from_str(body).unwrap();
        assert_eq!(k.prefix, "acme");
        assert_eq!(k.api_key, "vp_acme_newkey");
    }

    #[tokio::test]
    async fn disabled_client_short_circuits_onboard_and_download() {
        let c = PortalClient::new(String::new(), String::new());
        let req = NewVendor {
            prefix: "x".into(),
            display_name: String::new(),
            synthetic: false,
            auto_approve: true,
            sponsor_authorized: false,
            sponsor_max_tier: String::new(),
            sponsor_email: String::new(),
            ..Default::default()
        };
        assert!(matches!(
            c.onboard_org(req).await,
            Err(PortalError::Disabled)
        ));
        assert!(matches!(
            c.download_bundle(
                "/api/vendor-bundle/x/t.tar.gz",
                std::path::Path::new("/tmp/none")
            )
            .await,
            Err(PortalError::Disabled)
        ));
    }
}
