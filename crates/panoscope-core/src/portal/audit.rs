//! Presigned reads of the audit and replay history.

use super::*;

/// One presigned audit object: its bucket key and a short-TTL GET URL the
/// client fetches NDJSON from directly (goat-cli G.6 / ADR 1038).
#[derive(Debug, Clone, Deserialize)]
pub struct PresignedObject {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub schema_version: u8,
    #[serde(default)]
    pub audit_url: String,
    pub key: String,
    pub url: String,
}

/// Response of `GET /api/audit/presign`: the presigned objects covering the
/// requested window, plus the TTL and a truncation flag.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct AuditPresign {
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub since: String,
    #[serde(default)]
    pub ttl_seconds: u64,
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub objects: Vec<PresignedObject>,
}

impl PortalClient {
    /// List authenticated portal references for metadata-only audit history.
    /// Fetch with `audit_metadata`; no client connection to MinIO is required.
    pub async fn audit_presign(
        &self,
        since: Option<&str>,
        key: Option<&str>,
    ) -> Result<AuditPresign, PortalError> {
        self.history_presign("audit", since, key, None).await
    }

    /// Payload history from the separately governed replay store. No fallback
    /// to a legacy server route: missing support is a rollout error.
    pub async fn replay_presign(
        &self,
        since: Option<&str>,
        key: Option<&str>,
    ) -> Result<AuditPresign, PortalError> {
        self.history_presign("replay", since, key, None).await
    }

    /// Paginated, metadata-only history. No raw S3 credentials are exposed.
    pub async fn audit_history_page(
        &self,
        since: &str,
        after: Option<&str>,
    ) -> Result<AuditPresign, PortalError> {
        self.history_presign("audit", Some(since), None, after)
            .await
    }

    pub async fn audit_metadata(
        &self,
        objects: &[PresignedObject],
    ) -> anyhow::Result<crate::audit_tail::PresignedFetch> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let base = url::Url::parse(&inner.base_url)?;
        anyhow::ensure!(
            base.scheme() == "https" || (cfg!(test) && base.host_str() == Some("127.0.0.1")),
            "metadata portal must use HTTPS"
        );
        let http = Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let mut out = crate::audit_tail::PresignedFetch::default();
        let mut total_bytes = 0usize;
        let mut total_rows = 0usize;
        for object in objects {
            let result: anyhow::Result<Vec<crate::audit_event::AuditEvent>> =
                async {
                    anyhow::ensure!(
                        matches!(
                            object.source.as_str(),
                            "legacy-projection" | "metadata-projection"
                        ),
                        "history server does not support metadata projection"
                    );
                    let url = base.join(&object.url)?;
                    anyhow::ensure!(
                        url.origin() == base.origin()
                            && url.path() == "/api/audit/object"
                            && url.username().is_empty()
                            && url.password().is_none(),
                        "invalid projection origin or route"
                    );
                    let mut response = http
                        .get(url)
                        .bearer_auth(&inner.api_key)
                        .send()
                        .await
                        .map_err(|e| {
                            anyhow::anyhow!(
                                "portal request failed (no HTTP status): {}",
                                e.without_url()
                            )
                        })?;
                    let status = response.status();
                    if !status.is_success() {
                        let error = non_2xx(response).await;
                        anyhow::bail!(
                            "portal HTTP {status}: {}",
                            error
                                .server_message()
                                .unwrap_or("audit metadata request refused")
                        );
                    }
                    let mut body = Vec::new();
                    while let Some(chunk) = response.chunk().await.map_err(|e| {
                        anyhow::anyhow!("portal body read failed: {}", e.without_url())
                    })? {
                        total_bytes += chunk.len();
                        anyhow::ensure!(
                            total_bytes <= 64 * 1024 * 1024,
                            "metadata projection aggregate byte limit exceeded"
                        );
                        body.extend_from_slice(&chunk);
                    }
                    let mut events = Vec::new();
                    for line in body.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
                        let raw: serde_json::Value = serde_json::from_slice(line)?;
                        anyhow::ensure!(
                            raw.get("payload_bytes_b64").is_none(),
                            "body field in metadata projection"
                        );
                        total_rows += 1;
                        anyhow::ensure!(
                            total_rows <= 100_000,
                            "metadata projection aggregate row limit exceeded"
                        );
                        events.push(serde_json::from_value(raw)?);
                    }
                    Ok(events)
                }
                .await;
            match result {
                Ok(events) => out.events.extend(events),
                Err(error) => out.skipped.push(crate::audit_tail::SkippedObject {
                    object: object.key.clone(),
                    reason: error.to_string(),
                }),
            }
        }
        Ok(out)
    }

    async fn history_presign(
        &self,
        store: &str,
        since: Option<&str>,
        key: Option<&str>,
        after: Option<&str>,
    ) -> Result<AuditPresign, PortalError> {
        let inner = self.inner.as_ref().ok_or(PortalError::Disabled)?;
        let url = format!("{}/api/{store}/presign", inner.base_url);
        let mut params: Vec<(&str, &str)> = vec![("projection", "1")];
        if let Some(after) = after {
            params.push(("after", after));
        }
        if let Some(s) = since {
            if !s.is_empty() {
                params.push(("since", s));
            }
        }
        if let Some(k) = key {
            if !k.is_empty() {
                params.push(("key", k));
            }
        }
        let base =
            url::Url::parse(&inner.base_url).map_err(|e| PortalError::Transient(e.to_string()))?;
        if base.scheme() != "https" && !(cfg!(test) && base.host_str() == Some("127.0.0.1")) {
            return Err(PortalError::Transient(
                "history portal requires HTTPS".into(),
            ));
        }
        let http = Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        let resp = http
            .get(&url)
            .query(&params)
            .bearer_auth(&inner.api_key)
            .send()
            .await
            .map_err(|e| PortalError::Transient(e.to_string()))?;
        match resp.status() {
            StatusCode::OK => resp
                .json::<AuditPresign>()
                .await
                .map_err(|e| PortalError::Decode(e.to_string())),
            StatusCode::NOT_FOUND => Err(PortalError::not_found(&resp)),
            _ => Err(non_2xx(resp).await),
        }
    }
}
