//! The catalog, topics and schemas: reading, creating, importing and rendering them.

use super::*;

/// Per-fetch outcome for the legacy fetch_fds path. Distinguishes the
/// three operator-visible cases panoscope already shapes its UX around.
#[derive(Debug)]
pub enum FetchOutcome {
    Ready(Vec<u8>),
    NoSchema,
    Disabled,
    Transient(String),
}

/// `GET /api/catalog` — every org with its topics inline, one request.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Catalog {
    #[serde(default)]
    pub orgs: Vec<CatalogOrg>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct CatalogOrg {
    pub prefix: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub synthetic: bool,
    #[serde(default)]
    pub topics: Vec<CatalogTopic>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct CatalogTopic {
    /// The topic row's id; 0 from a portal that predates the field.
    #[serde(default)]
    pub id: i64,
    pub key_pattern: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub schema_ref: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub publish_count: i64,
    #[serde(default)]
    pub last_seen_at: Option<i64>,
    #[serde(default)]
    pub created_at: i64,
}

/// Topic row as returned by `GET /api/vendors/{vendor}/topics`. The
/// portal serializes more fields than this; we deserialize only what
/// stethoscope's checks consume (serde ignores the rest).
#[derive(Debug, Clone, Serialize)]
pub struct Topic {
    pub id: i64,
    /// The owning anchor prefix. Deserialized from `org_prefix` (primary)
    /// OR the deprecated `vendor_prefix` — see the manual `Deserialize` impl
    /// below. The Rust field name + serialized output stay `vendor_prefix`
    /// so the 20 consumers + `--json` shape are untouched (that rename is the
    /// deferred internal-identifier cosmetic).
    pub vendor_prefix: String,
    pub key_pattern: String,
    /// e.g. `protobuf:DenObservation`, `json`, `cbor`. Empty for
    /// rows that don't declare one (portal allows missing format).
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub schema_ref: String,
    #[serde(default)]
    pub description: String,
    /// The portal's `topics.publish_count` column. NOTE: no `UPDATE`
    /// anywhere in the portal writes it — it is created `DEFAULT 0` and
    /// stays there ("audit-logger integration is a follow-on", schema.sql).
    /// Kept on the wire shape for contract stability; `goat topic show`
    /// stopped rendering it because a hardcoded 0 reads as "nothing
    /// published" rather than "nobody counts". Use `goat flow` instead.
    #[serde(default)]
    pub publish_count: i64,
    /// The registry's own monotonic last-publish stamp. The portal already
    /// emits it (`omitempty`) and both web surfaces render it; this client
    /// was the only consumer dropping it. `None` until the audit tailer
    /// stamps the column, which is why `skip_serializing_if` matters —
    /// today the field is always absent, so `topic ls --json` output stays
    /// byte-identical and no golden moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<i64>,
    #[serde(default)]
    pub created_at: i64,
}

// ADR 1052 Phase 3 client-read flip. The portal dual-emits BOTH `org_prefix`
// and `vendor_prefix` (identical value) on each topic row, so a plain
// `#[serde(alias)]` would dup-error. Resolve via a shadow struct that captures
// both as optionals and prefers `org_prefix` — so when a Phase-4 portal drops
// `vendor_prefix`, the anchor still populates. Serialize stays derived (emits
// `vendor_prefix`), so there is no `--json`/consumer churn.
impl<'de> Deserialize<'de> for Topic {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Raw {
            id: i64,
            #[serde(default)]
            vendor_prefix: Option<String>,
            #[serde(default)]
            org_prefix: Option<String>,
            key_pattern: String,
            #[serde(default)]
            format: String,
            #[serde(default)]
            schema_ref: String,
            #[serde(default)]
            description: String,
            #[serde(default)]
            publish_count: i64,
            #[serde(default)]
            last_seen_at: Option<i64>,
            #[serde(default)]
            created_at: i64,
        }
        let r = Raw::deserialize(deserializer)?;
        Ok(Topic {
            id: r.id,
            vendor_prefix: r.org_prefix.or(r.vendor_prefix).unwrap_or_default(),
            key_pattern: r.key_pattern,
            format: r.format,
            schema_ref: r.schema_ref,
            description: r.description,
            publish_count: r.publish_count,
            last_seen_at: r.last_seen_at,
            created_at: r.created_at,
        })
    }
}

/// Schema metadata row from `GET /api/vendors/{v}/topics/{id}/schemas`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaMeta {
    pub id: i64,
    pub topic_id: i64,
    pub version: String,
    #[serde(default)]
    pub compatibility: String,
    /// e.g. `protobuf-fds`, `protobuf-source`, `json-schema`.
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub size_bytes: i64,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub uploaded_at: i64,
    #[serde(default)]
    pub uploaded_by: String,
}

#[derive(Deserialize)]
struct TopicsEnvelope {
    topics: Vec<Topic>,
}

/// One row of the import diff returned by
/// `POST /api/vendors/{v}/topics/import`. `action` is one of
/// `create` / `update` / `unchanged` / `retire` (see the portal's
/// `importDiffEntry` in internal/api/bulk.go).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportDiffEntry {
    pub key_pattern: String,
    pub action: String,
}

/// Response body of the bulk topic import. Returned for both the
/// `dry_run=true` preview and the applied run (the portal sends the
/// same diff either way; `dry_run` distinguishes them). Mirrors the
/// portal's `importDiff` struct.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportDiff {
    pub vendor: String,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub entries: Vec<ImportDiffEntry>,
    #[serde(default)]
    pub summary: std::collections::HashMap<String, i64>,
}

/// Deserialize a value that may legitimately arrive as JSON `null` into
/// its `Default`. The portal serializes Go nil slices/maps as `null`
/// (e.g. `"enums": null` when a schema has no enums), and plain
/// `#[serde(default)]` only fills *absent* keys — a present `null` still
/// hits the field's own deserializer, which rejects it for `Vec`/`Map`/
/// `String`. Using this on every portal-populated collection makes the
/// decode tolerant of null, absent, and present-with-value alike.
fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// Response envelope from `GET /api/schemas/render/{key}`. Mirrors the
/// portal's `renderSchemaByKey` writeJSON map (schema_render.go). We
/// deserialize only the fields `goat schema show`/`diff` consume; serde
/// ignores `examples` + the schema-meta fields we don't render.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RenderResponse {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub format: String,
    /// The protobuf message the topic's `format` points the viewer at
    /// (`protobuf:<Name>` → `<Name>`); empty for non-protobuf topics.
    #[serde(default)]
    pub primary_message: String,
    #[serde(default)]
    pub schema: RenderSchemaMeta,
    #[serde(default, deserialize_with = "null_default")]
    pub rendered: RenderedSchema,
    /// Reconstructed `.proto` source, keyed by file name. The portal
    /// emits `decoder::WriteProtoText`'s per-file `map[string]string`
    /// (a nil map serializes as `null`); `show --proto` concatenates the
    /// files in name order.
    #[serde(default, deserialize_with = "null_default")]
    pub proto_source: std::collections::BTreeMap<String, String>,
}

/// The `schema` sub-object of a render response — version-scoped
/// metadata plus the sibling-version list the picker offers.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RenderSchemaMeta {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub compatibility: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: i64,
    #[serde(default, deserialize_with = "null_default")]
    pub all_versions: Vec<String>,
    #[serde(default)]
    pub format_storage: String,
}

/// The flattened message + enum tree from `decoder.RenderDescriptorSet`.
/// Nested types are emitted at the top level and referenced by full
/// name, matching the portal's render walker.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RenderedSchema {
    #[serde(default, deserialize_with = "null_default")]
    pub files: Vec<RenderedFile>,
    #[serde(default, deserialize_with = "null_default")]
    pub messages: Vec<RenderedMessage>,
    #[serde(default, deserialize_with = "null_default")]
    pub enums: Vec<RenderedEnum>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RenderedFile {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub package: String,
    #[serde(default)]
    pub syntax: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RenderedMessage {
    #[serde(default)]
    pub full_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "null_default")]
    pub fields: Vec<RenderedField>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RenderedField {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub number: i32,
    /// `singular` | `optional` | `repeated` | `map`.
    #[serde(default)]
    pub cardinality: String,
    /// Scalar kind (`string`, `uint64`, …) or `message` / `enum` / `map`.
    #[serde(default, rename = "type")]
    pub ty: String,
    /// Full name of the referenced message/enum when `ty` is composite.
    #[serde(default)]
    pub type_ref: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RenderedEnum {
    #[serde(default)]
    pub full_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "null_default")]
    pub values: Vec<RenderedEnumValue>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RenderedEnumValue {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub number: i32,
}

/// Request body for `POST /api/vendors/{vendor}/topics`. Mirrors the
/// Go reference's `createTopicReq`. `schema_ref` + `description` +
/// `publish_to_storage` are optional from the operator's view but the
/// JSON field is always serialized (matching the Go side).
#[derive(Debug, Clone, Serialize)]
pub struct NewTopic {
    pub key_pattern: String,
    pub format: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub schema_ref: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub publish_to_storage: bool,
}

#[derive(Deserialize)]
struct SchemasEnvelope {
    schemas: Vec<SchemaMeta>,
}

/// Multipart form fields for `POST /api/vendors/{v}/topics/{id}/schemas`.
/// `bytes` are the raw file body (a `.proto` source when
/// `format = "protobuf-source"`, or a serialized FileDescriptorSet when
/// `format = "protobuf-fds"`); `file_name` is the multipart part's
/// filename (cosmetic — the portal reads the bytes, not the name).
#[derive(Debug, Clone)]
pub struct NewSchema {
    pub file_name: String,
    pub bytes: Vec<u8>,
    pub version: String,
    pub compatibility: String,
    pub format: String,
}

/// One sample from `/api/topics/decoded`. Exactly one of `decoded` /
/// `error` is meaningful per sample: `decoded` is the server-side
/// protobuf→JSON result (present on success), `error` is the per-sample
/// decode failure string (e.g. `invalid wire type: …`). Both absent
/// means the sample carried no payload.
#[derive(Debug, Clone, Deserialize)]
pub struct DecodedSample {
    #[serde(default)]
    pub decoded: Option<serde_json::Value>,
    #[serde(default)]
    pub error: Option<String>,
}

impl DecodedSample {
    /// True when the portal decoded this sample's bytes against the
    /// declared format without error.
    pub fn is_decoded(&self) -> bool {
        self.decoded.is_some() && self.error.is_none()
    }
}

#[derive(Debug, Deserialize)]
struct DecodedEnvelope {
    #[serde(default)]
    samples: Vec<DecodedSample>,
}

impl PortalClient {
    /// `GET /api/vendors/{vendor}/topics` → all topics declared by
    /// `vendor`. Returns empty vec if the vendor exists but has no
    /// topics; `Err(NotFound)` if the vendor row itself is absent.
    /// Every org and its topics in ONE request (`GET /api/catalog`).
    ///
    /// WHY THIS EXISTS. The directory view used to call `list_vendors` and
    /// then `list_topics` once PER ORG, concurrently. With hundreds of orgs that is
    /// hundreds of simultaneous requests, and the portal's shared per-source rate limit
    /// refuses most of them, leaving the directory sparse rather than empty. The
    /// caller was not doing anything unreasonable per call — the shape of the
    /// call was the problem.
    ///
    /// Returns `Ok(None)` on 404 so a caller can fall back to the per-org
    /// walk: not every goatnet's portal serves this endpoint yet, and a
    /// surface that hard-fails against an older portal is worse than one that
    /// is briefly chattier.
    pub async fn catalog(&self) -> Result<Option<Catalog>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/catalog", inner.base_url.trim_end_matches('/'));
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<Catalog>()
                .await
                .map(Some)
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::NOT_FOUND => Ok(None),
            _ => Err(non_2xx(resp).await),
        }
    }

    pub async fn list_topics(&self, vendor: &str) -> Result<Vec<Topic>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = self.vurl(inner, &format!("/{}/topics", vendor)).await;
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => {
                let env: TopicsEnvelope = resp
                    .json()
                    .await
                    .map_err(|e| PortalError::Decode(e.to_string()))?;
                Ok(env.topics)
            }
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => {
                warn!(vendor, url = %url, status = %s, "list_topics non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// Find a topic by its key_pattern (e.g.
    /// `org-1/radar1/RADAR-EXAMPLE/status`). Convenience wrapper around
    /// `list_topics`: extracts the vendor prefix from the leading slash
    /// segment, lists that vendor's topics, returns the row whose
    /// `key_pattern` matches exactly. Returns `Ok(None)` when the vendor
    /// or the specific key isn't registered. Used by the decoder to
    /// discover the topic's declared `format: protobuf:<Name>` so it
    /// can resolve the right message from a multi-message `.fds`
    /// (fixes the "first message in FDS != actual wire
    /// message" failure mode where vendors land their topic with the
    /// dropdown placeholder format and protoc --include_imports puts
    /// a different message first in the descriptor).
    pub async fn find_topic_by_key(&self, key_pattern: &str) -> Result<Option<Topic>, PortalError> {
        let vendor = key_pattern.split('/').next().unwrap_or("");
        if vendor.is_empty() {
            return Ok(None);
        }
        match self.list_topics(vendor).await {
            Ok(topics) => Ok(topics.into_iter().find(|t| t.key_pattern == key_pattern)),
            Err(PortalError::NotFound { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// `GET /api/vendors/{vendor}/topics/{id}` → one topic.
    pub async fn get_topic(&self, vendor: &str, id: i64) -> Result<Topic, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = self
            .vurl(inner, &format!("/{}/topics/{}", vendor, id))
            .await;
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<Topic>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `POST /api/vendors/{vendor}/topics` — create a topic. Mirrors
    /// the Go reference at ops/goat-zenoh-portal/internal/pubsubstate/
    /// client.go CreateTopic. Returns the new topic's ID, or
    /// `Err(NotFound)` mapped to `Err(Http {status: 409})` for
    /// already-exists. (Caller can `list_topics` to fetch the existing
    /// ID in the 409 case.)
    pub async fn create_topic(&self, vendor: &str, req: NewTopic) -> Result<i64, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = self.vurl(inner, &format!("/{}/topics", vendor)).await;
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .json(&req)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK | StatusCode::CREATED => {
                let topic: Topic = resp
                    .json()
                    .await
                    .map_err(|e| PortalError::Decode(e.to_string()))?;
                Ok(topic.id)
            }
            s => {
                warn!(vendor, url = %url, status = %s, "create_topic non-2xx");
                Err(non_2xx(resp).await)
            }
        }
    }

    /// `DELETE /api/vendors/{vendor}/topics/{id}` — retire a topic.
    /// Portal-side semantics decide soft-vs-hard retention (the goat-
    /// cli passes `?hard=true` for the operator's explicit purge
    /// request; the portal may still refuse based on audit-tail policy).
    pub async fn delete_topic(&self, vendor: &str, id: i64, hard: bool) -> Result<(), PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = self
            .vurl(
                inner,
                &format!(
                    "/{}/topics/{}{}",
                    vendor,
                    id,
                    if hard { "?hard=true" } else { "" }
                ),
            )
            .await;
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
                warn!(vendor, id, url = %url, status = %s, "delete_topic non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `GET /api/vendors/{vendor}/topics/export?format=<fmt>` → the
    /// vendor's topics serialized as a `bulkFile` (the same shape
    /// `import_topics` consumes). `format` is `yaml` or `json`; the
    /// portal defaults to yaml. Returns the raw body verbatim so the
    /// caller can stream it to a file without re-serializing (preserving
    /// the portal's field order + indentation). The interactive
    /// state-as-code on-ramp; the canonical declarative path stays
    /// `pubsub-apply` + `pubsubstate.yaml`.
    pub async fn export_topics(&self, vendor: &str, format: &str) -> Result<String, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = self
            .vurl(
                inner,
                &format!("/{}/topics/export?format={}", vendor, format),
            )
            .await;
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .text()
                .await
                .map_err(|e| PortalError::Transient(format!("read body: {e}"))),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => {
                warn!(vendor, url = %url, status = %s, "export_topics non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `POST /api/vendors/{vendor}/topics/import` — apply a `bulkFile`
    /// (the shape `export_topics` produces). `content_type` is
    /// `application/yaml` or `application/json` (drives the portal's
    /// parse). `mode` is `additive` (create/update only) or `replace`
    /// (also retire topics absent from the file). `dry_run` previews
    /// the diff without applying. The portal returns the same
    /// `ImportDiff` for both the preview and the applied run.
    pub async fn import_topics(
        &self,
        vendor: &str,
        body: String,
        content_type: &str,
        mode: &str,
        dry_run: bool,
    ) -> Result<ImportDiff, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = self
            .vurl(
                inner,
                &format!(
                    "/{}/topics/import?mode={}&dry_run={}",
                    vendor, mode, dry_run
                ),
            )
            .await;
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .header("Content-Type", content_type.to_string())
            .body(body)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<ImportDiff>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => {
                warn!(vendor, url = %url, status = %s, "import_topics non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `GET /api/vendors/{vendor}/topics/{id}/schemas` → all schema
    /// rows for the topic. Empty vec means "no schema body uploaded
    /// yet" (the row is parented to a vendor + topic but topic_schemas
    /// has no entries); `Err(NotFound)` means the topic itself doesn't
    /// exist.
    pub async fn list_schemas(
        &self,
        vendor: &str,
        topic_id: i64,
    ) -> Result<Vec<SchemaMeta>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = self
            .vurl(inner, &format!("/{}/topics/{}/schemas", vendor, topic_id))
            .await;
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => {
                let env: SchemasEnvelope = resp
                    .json()
                    .await
                    .map_err(|e| PortalError::Decode(e.to_string()))?;
                Ok(env.schemas)
            }
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => Err(PortalError::http(s, &resp)),
        }
    }

    /// `POST /api/vendors/{vendor}/topics/{id}/schemas` — upload a schema
    /// body as a multipart form. `req.format` is `protobuf-fds` (a
    /// serialized FileDescriptorSet) or `protobuf-source` (raw `.proto`
    /// bytes the portal compiles in-process on ingress, F-158 — no
    /// client-side protoc). `req.version` must match `^v\d+$`;
    /// `req.compatibility` is one of backward | forward | none. Returns
    /// the created schema row. The portal's 409 "version already exists"
    /// surfaces as `Err(Http { status: 409 })`; an unknown vendor/topic
    /// as `Err(NotFound)`.
    pub async fn upload_schema(
        &self,
        vendor: &str,
        topic_id: i64,
        req: NewSchema,
    ) -> Result<SchemaMeta, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = self
            .vurl(inner, &format!("/{}/topics/{}/schemas", vendor, topic_id))
            .await;
        let part = reqwest::multipart::Part::bytes(req.bytes).file_name(req.file_name);
        let form = reqwest::multipart::Form::new()
            .text("version", req.version)
            .text("compatibility", req.compatibility)
            .text("format", req.format)
            .part("file", part);
        let resp = inner
            .http
            .post(&url)
            .bearer_auth(&inner.api_key)
            .multipart(form)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK | StatusCode::CREATED => resp
                .json()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => {
                warn!(vendor, topic_id, url = %url, status = %s, "upload_schema non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `GET /api/schemas/render/{key}[?version=v2]` → the structured
    /// message + enum tree for a topic's schema body. `version = None`
    /// selects the latest. Used by `goat schema show` (render one) and
    /// `goat schema diff` (render two and compare). `Err(NotFound)` when
    /// the topic exists but has no schema body uploaded (or no such
    /// version).
    pub async fn render_schema(
        &self,
        key_pattern: &str,
        version: Option<&str>,
    ) -> Result<RenderResponse, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let mut url = format!("{}/api/schemas/render/{}", inner.base_url, key_pattern);
        if let Some(v) = version {
            url.push_str("?version=");
            url.push_str(v);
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
                .json()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => {
                warn!(key = %key_pattern, url = %url, status = %s, "render_schema non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }

    /// `GET /api/schemas/<key_pattern>` → raw FileDescriptorSet bytes
    /// for the latest schema version of the topic identified by
    /// `key_pattern`. Preserves panoscope's existing FetchOutcome
    /// shape verbatim so the migration is a one-line import swap.
    pub async fn fetch_fds(&self, key_pattern: &str) -> FetchOutcome {
        let Some(inner) = &self.inner else {
            return FetchOutcome::Disabled;
        };
        let url = format!("{}/api/schemas/{}", inner.base_url, key_pattern);
        match inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
        {
            Ok(resp) => {
                let status = resp.status();
                if status == StatusCode::OK {
                    match resp.bytes().await {
                        Ok(b) => FetchOutcome::Ready(b.to_vec()),
                        Err(e) => FetchOutcome::Transient(format!("body read: {e}")),
                    }
                } else if status == StatusCode::NOT_FOUND {
                    FetchOutcome::NoSchema
                } else {
                    warn!(key = %key_pattern, url = %url, status = %status, "fetch_fds non-2xx");
                    FetchOutcome::Transient(format!("portal returned {status}"))
                }
            }
            Err(e) => {
                warn!(key = %key_pattern, error = %e, "fetch_fds network error");
                FetchOutcome::Transient(e.to_string())
            }
        }
    }

    /// `GET /api/topics/decoded?key=<key>&n=<n>` → up to `n` recent
    /// samples, each decoded server-side against the topic's declared
    /// `format`. The portal sets `decoded` on success and `error` on a
    /// per-sample decode failure. Used by the stethoscope decode-rate
    /// check: schema-body only proves the descriptor parses and the
    /// declared name exists — it never proves a single wire byte
    /// conforms to that message. This endpoint closes that gap by
    /// surfacing the actual decode success ratio on live samples.
    pub async fn decoded_samples(
        &self,
        key_pattern: &str,
        n: usize,
    ) -> Result<Vec<DecodedSample>, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!(
            "{}/api/topics/decoded?key={}&n={}",
            inner.base_url, key_pattern, n
        );
        let resp = inner
            .http
            .get(&url)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => {
                let env: DecodedEnvelope = resp
                    .json()
                    .await
                    .map_err(|e| PortalError::Decode(e.to_string()))?;
                Ok(env.samples)
            }
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            s => {
                warn!(key = %key_pattern, url = %url, status = %s, "decoded_samples non-2xx");
                Err(PortalError::http(s, &resp))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_response_decodes_map_proto_source_and_null_enums() {
        let body = r#"{
            "key": "f52455d54703f0207090a335861e1d0a/tak-test/v1",
            "vendor": "f52455d54703f0207090a335861e1d0a",
            "format": "protobuf:TakTest",
            "primary_message": "TakTest",
            "proto_source": {"taktest.proto": "syntax = \"proto3\";\n\nmessage TakTest {\n  string uid = 1;\n}\n"},
            "rendered": {
                "files": [{"name": "taktest.proto", "package": "toorbo.taktest.v1", "syntax": "proto3"}],
                "messages": [{"full_name": "toorbo.taktest.v1.TakTest", "name": "TakTest", "fields": [
                    {"name": "uid", "number": 1, "cardinality": "singular", "type": "string"}
                ]}],
                "enums": null
            },
            "schema": {"version": "v1", "compatibility": "none", "all_versions": ["v1"], "size_bytes": 637, "format_storage": "protobuf-fds"}
        }"#;
        let resp: RenderResponse =
            serde_json::from_str(body).expect("live render payload must decode");
        assert_eq!(resp.primary_message, "TakTest");
        assert_eq!(
            resp.proto_source
                .get("taktest.proto")
                .map(|s| s.starts_with("syntax")),
            Some(true)
        );
        assert_eq!(resp.rendered.messages.len(), 1);
        assert!(resp.rendered.enums.is_empty()); // null → default, not an error
        assert_eq!(resp.schema.all_versions, vec!["v1"]);
    }

    // The nil-map / no-schema-body shape: proto_source and the rendered
    // collections all arrive as `null`. Must still decode to empty rather
    // than erroring.
    #[test]
    fn render_response_tolerates_all_null_collections() {
        let body = r#"{
            "key": "acme/topic/v1",
            "proto_source": null,
            "rendered": {"files": null, "messages": null, "enums": null},
            "schema": {"version": "v1", "all_versions": null}
        }"#;
        let resp: RenderResponse =
            serde_json::from_str(body).expect("null collections must decode");
        assert!(resp.proto_source.is_empty());
        assert!(resp.rendered.messages.is_empty());
        assert!(resp.schema.all_versions.is_empty());
    }

    // ADR 1052 Phase 3: a Topic row deserializes its anchor from `org_prefix`
    // (primary) OR the deprecated `vendor_prefix` (alias) — so a Phase-4 portal
    // that drops `vendor_prefix` still populates the field. Serialized output
    // stays `vendor_prefix` (no `--json` break / no consumer churn).
    #[test]
    fn topic_reads_org_prefix_or_vendor_prefix() {
        // Migrated portal: both keys present (dual-emit), identical value.
        let dual: Topic = serde_json::from_str(
            r#"{"id":1,"org_prefix":"acme","vendor_prefix":"acme","key_pattern":"acme/foo/v1"}"#,
        )
        .unwrap();
        assert_eq!(dual.vendor_prefix, "acme");

        // Phase-4 portal: only `org_prefix` — the alias keeps the field populated.
        let org_only: Topic =
            serde_json::from_str(r#"{"id":2,"org_prefix":"neworg","key_pattern":"neworg/bar/v1"}"#)
                .unwrap();
        assert_eq!(org_only.vendor_prefix, "neworg");

        // Legacy portal: only `vendor_prefix` (the field's own name).
        let legacy: Topic = serde_json::from_str(
            r#"{"id":3,"vendor_prefix":"oldco","key_pattern":"oldco/baz/v1"}"#,
        )
        .unwrap();
        assert_eq!(legacy.vendor_prefix, "oldco");

        // Serialize side is unchanged: emits `vendor_prefix`, not `org_prefix`.
        let out = serde_json::to_string(&legacy).unwrap();
        assert!(out.contains("\"vendor_prefix\":\"oldco\""));
        assert!(!out.contains("org_prefix"));
    }

    #[tokio::test]
    #[rustfmt::skip]
    async fn disabled_client_short_circuits_all_calls() {
        let c = PortalClient::new(String::new(), String::new());
        assert!(!c.is_enabled());
        assert!(matches!(c.list_topics("demo").await, Err(PortalError::Disabled)));
        assert!(matches!(c.get_topic("demo", 1).await, Err(PortalError::Disabled)));
        assert!(matches!(c.list_schemas("demo", 1).await, Err(PortalError::Disabled)));
        assert!(matches!(c.fetch_fds("demo/foo/bar/v1").await, FetchOutcome::Disabled));
    }
}
