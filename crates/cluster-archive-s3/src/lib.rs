//! Pure-Rust AWS `SigV4` S3-compatible [`SnapshotArchiveStore`] backend for `relega-cluster-store`.
//!
//! Supports AWS S3, `MinIO`, Cloudflare R2, and Ceph RGW via path-style or virtual-hosted URLs,
//! streaming multipart uploads for large MVCC snapshots, retry/backoff on `429`/`5xx`/transient
//! network failures, `x-amz-content-sha256` payload signing, and strict IEEE CRC32 manifest
//! verification on every download.

#![forbid(unsafe_code)]

mod sigv4;

use std::fmt::{self, Write as _};
use std::time::Duration;

use relega_cluster_store::archive::{
    ArchiveError, ArchiveFuture, SnapshotArchiveStore, SnapshotManifest, WalSegmentManifest,
    verify_snapshot_bytes, verify_wal_segment_bytes,
};
use reqwest::{Client, Method, StatusCode};
use thiserror::Error;
use tokio::time::sleep;
use tracing::{debug, warn};
use url::Url;

use crate::sigv4::{
    SigV4Credentials, canonical_query_string, sign_s3_request, utc_now_amz_timestamps,
};

/// Default multipart upload threshold (8 MiB).
pub const DEFAULT_MULTIPART_THRESHOLD_BYTES: usize = 8 * 1024 * 1024;
/// Default multipart chunk size (8 MiB).
pub const DEFAULT_MULTIPART_PART_SIZE_BYTES: usize = 8 * 1024 * 1024;

/// Configuration errors constructing an [`S3ArchiveStore`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum S3ConfigError {
    /// Endpoint URL was invalid or missing host.
    #[error("invalid S3 endpoint URL: {0}")]
    InvalidEndpoint(String),
    /// Bucket name or credentials were empty.
    #[error("invalid S3 configuration: {0}")]
    InvalidConfig(String),
    /// Failed to build the HTTP client.
    #[error("failed to initialize HTTP client: {0}")]
    HttpClient(String),
}

/// Configuration for [`S3ArchiveStore`].
#[derive(Clone)]
pub struct S3ArchiveConfig {
    /// S3-compatible endpoint URL (e.g. `https://s3.us-east-1.amazonaws.com` or `http://127.0.0.1:9000`).
    pub endpoint: String,
    /// Target bucket name.
    pub bucket: String,
    /// AWS region (e.g. `us-east-1`, `auto` for Cloudflare R2).
    pub region: String,
    /// Optional key prefix isolating archive objects within the bucket.
    pub prefix: String,
    /// AWS access key ID.
    pub access_key_id: String,
    /// AWS secret access key.
    pub secret_access_key: String,
    /// Optional AWS STS session token.
    pub session_token: Option<String>,
    /// True for path-style URLs (`{endpoint}/{bucket}/{key}`), false for virtual-hosted (`{scheme}://{bucket}.{host}/{key}`).
    pub path_style: bool,
    /// Byte threshold above which uploads switch from single `PUT` to S3 Multipart Upload.
    pub multipart_threshold_bytes: usize,
    /// Part size for S3 Multipart Upload chunks.
    pub multipart_part_size_bytes: usize,
    /// Maximum retry attempts on `429`, `5xx`, or transient network drops.
    pub max_retries: u32,
    /// Base backoff duration for retries (doubled per attempt).
    pub retry_base_backoff: Duration,
    /// Per-HTTP-request timeout.
    pub request_timeout: Duration,
}

impl fmt::Debug for S3ArchiveConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3ArchiveConfig")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("prefix", &self.prefix)
            .field("access_key_id", &self.access_key_id)
            .field("secret_access_key", &"<redacted>")
            .field(
                "session_token",
                &self.session_token.as_ref().map(|_| "<redacted>"),
            )
            .field("path_style", &self.path_style)
            .field("multipart_threshold_bytes", &self.multipart_threshold_bytes)
            .field("multipart_part_size_bytes", &self.multipart_part_size_bytes)
            .field("max_retries", &self.max_retries)
            .field("retry_base_backoff", &self.retry_base_backoff)
            .field("request_timeout", &self.request_timeout)
            .finish()
    }
}

impl S3ArchiveConfig {
    /// Construct a default S3 archive configuration with path-style disabled (standard AWS S3).
    #[must_use]
    pub fn new(
        endpoint: impl Into<String>,
        bucket: impl Into<String>,
        region: impl Into<String>,
        access_key_id: impl Into<String>,
        secret_access_key: impl Into<String>,
    ) -> Self {
        Self {
            endpoint: endpoint.into(),
            bucket: bucket.into(),
            region: region.into(),
            prefix: String::from("relega-archive"),
            access_key_id: access_key_id.into(),
            secret_access_key: secret_access_key.into(),
            session_token: None,
            path_style: false,
            multipart_threshold_bytes: DEFAULT_MULTIPART_THRESHOLD_BYTES,
            multipart_part_size_bytes: DEFAULT_MULTIPART_PART_SIZE_BYTES,
            max_retries: 4,
            retry_base_backoff: Duration::from_millis(50),
            request_timeout: Duration::from_secs(30),
        }
    }

    /// Enable or disable path-style addressing (`true` for `MinIO` / Ceph RGW / local endpoints).
    #[must_use]
    pub const fn with_path_style(mut self, path_style: bool) -> Self {
        self.path_style = path_style;
        self
    }

    /// Override the key prefix within the bucket.
    #[must_use]
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    /// Override multipart upload threshold and part size (clamped `>= 1024` bytes).
    #[must_use]
    pub fn with_multipart_sizes(mut self, threshold_bytes: usize, part_size_bytes: usize) -> Self {
        self.multipart_threshold_bytes = threshold_bytes.max(1024);
        self.multipart_part_size_bytes = part_size_bytes.max(1024);
        self
    }

    /// Override retry count and base backoff duration.
    #[must_use]
    pub const fn with_retries(mut self, max_retries: u32, base_backoff: Duration) -> Self {
        self.max_retries = max_retries;
        self.retry_base_backoff = base_backoff;
        self
    }
}

/// Pure-Rust S3-compatible [`SnapshotArchiveStore`] implementation using AWS `SigV4`.
pub struct S3ArchiveStore {
    config: S3ArchiveConfig,
    base_url: Url,
    client: Client,
}

impl fmt::Debug for S3ArchiveStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3ArchiveStore")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl S3ArchiveStore {
    /// Validate `config` and create an [`S3ArchiveStore`].
    pub fn new(config: S3ArchiveConfig) -> Result<Self, S3ConfigError> {
        if config.bucket.trim().is_empty() {
            return Err(S3ConfigError::InvalidConfig(String::from(
                "bucket name must not be empty",
            )));
        }
        if config.region.trim().is_empty() {
            return Err(S3ConfigError::InvalidConfig(String::from(
                "region must not be empty",
            )));
        }
        if config.access_key_id.is_empty() || config.secret_access_key.is_empty() {
            return Err(S3ConfigError::InvalidConfig(String::from(
                "access_key_id and secret_access_key must not be empty",
            )));
        }
        let base_url = Url::parse(&config.endpoint)
            .map_err(|e| S3ConfigError::InvalidEndpoint(e.to_string()))?;
        if base_url.host_str().is_none() {
            return Err(S3ConfigError::InvalidEndpoint(String::from(
                "endpoint URL must include a host",
            )));
        }
        let client = Client::builder()
            .timeout(config.request_timeout)
            .build()
            .map_err(|e| S3ConfigError::HttpClient(e.to_string()))?;
        Ok(Self {
            config,
            base_url,
            client,
        })
    }

    fn key_prefix(&self, cluster_id: &str, shard_id: usize) -> String {
        let p = self.config.prefix.trim_matches('/');
        if p.is_empty() {
            format!("{cluster_id}/shard_{shard_id}")
        } else {
            format!("{p}/{cluster_id}/shard_{shard_id}")
        }
    }

    fn snapshot_keys(&self, cluster_id: &str, shard_id: usize, base_slot: u64) -> (String, String) {
        let base = self.key_prefix(cluster_id, shard_id);
        (
            format!("{base}/snap_{base_slot:020}.bin"),
            format!("{base}/snap_{base_slot:020}.manifest.json"),
        )
    }

    fn wal_keys(
        &self,
        cluster_id: &str,
        shard_id: usize,
        start_slot: u64,
        end_slot: u64,
    ) -> (String, String) {
        let base = self.key_prefix(cluster_id, shard_id);
        (
            format!("{base}/wal_{start_slot:020}_{end_slot:020}.bin"),
            format!("{base}/wal_{start_slot:020}_{end_slot:020}.manifest.json"),
        )
    }

    fn build_request_target(
        &self,
        key: Option<&str>,
        query: &[(&str, &str)],
    ) -> Result<(String, String, String), ArchiveError> {
        let scheme = self.base_url.scheme();
        let raw_host = self
            .base_url
            .host_str()
            .ok_or_else(|| ArchiveError::Backend(String::from("missing S3 endpoint host")))?;
        let port_suffix = self
            .base_url
            .port()
            .map_or(String::new(), |p| format!(":{p}"));
        let (host_header, raw_path) = if self.config.path_style {
            let host = format!("{raw_host}{port_suffix}");
            let path = match key {
                Some(k) if !k.is_empty() => {
                    format!("/{}/{}", self.config.bucket, k.trim_start_matches('/'))
                }
                _ => format!("/{}", self.config.bucket),
            };
            (host, path)
        } else {
            let host = format!("{}.{raw_host}{port_suffix}", self.config.bucket);
            let path = match key {
                Some(k) if !k.is_empty() => format!("/{}", k.trim_start_matches('/')),
                _ => String::from("/"),
            };
            (host, path)
        };
        let qs = canonical_query_string(query);
        let full_url = if qs.is_empty() {
            format!("{scheme}://{host_header}{raw_path}")
        } else {
            format!("{scheme}://{host_header}{raw_path}?{qs}")
        };
        Ok((host_header, raw_path, full_url))
    }

    async fn send_signed(
        &self,
        method: Method,
        key: Option<&str>,
        query: &[(&str, &str)],
        payload: &[u8],
    ) -> Result<(StatusCode, Option<String>, Vec<u8>), ArchiveError> {
        let (host_header, raw_path, full_url) = self.build_request_target(key, query)?;
        let creds = SigV4Credentials {
            access_key_id: &self.config.access_key_id,
            secret_access_key: &self.config.secret_access_key,
            session_token: self.config.session_token.as_deref(),
            region: &self.config.region,
        };
        let mut last_err = String::new();
        for attempt in 0..=self.config.max_retries {
            let (amz_date, date_stamp) = utc_now_amz_timestamps();
            let signed = sign_s3_request(
                &creds,
                method.as_str(),
                &host_header,
                &raw_path,
                query,
                payload,
                &amz_date,
                &date_stamp,
            );
            let mut req = self
                .client
                .request(method.clone(), &full_url)
                .header("host", &host_header)
                .header("x-amz-date", &signed.amz_date)
                .header("x-amz-content-sha256", &signed.content_sha256)
                .header("authorization", &signed.authorization)
                .body(payload.to_vec());
            if let Some(ref token) = signed.security_token {
                req = req.header("x-amz-security-token", token);
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let etag = resp
                        .headers()
                        .get("etag")
                        .and_then(|v| v.to_str().ok())
                        .map(ToOwned::to_owned);
                    let body = match resp.bytes().await {
                        Ok(b) => b.to_vec(),
                        Err(err) => {
                            last_err = format!("read S3 response body failed: {err}");
                            if attempt < self.config.max_retries {
                                self.backoff(attempt).await;
                                continue;
                            }
                            return Err(ArchiveError::Backend(last_err));
                        }
                    };
                    let retryable =
                        status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
                    if retryable && attempt < self.config.max_retries {
                        last_err = format!(
                            "retryable S3 HTTP {status} for {method} {raw_path}: {}",
                            String::from_utf8_lossy(&body)
                        );
                        warn!(attempt, %status, path = %raw_path, "retrying S3 archive request");
                        self.backoff(attempt).await;
                        continue;
                    }
                    return Ok((status, etag, body));
                }
                Err(err) => {
                    last_err = format!("S3 HTTP request failed for {method} {raw_path}: {err}");
                    if attempt < self.config.max_retries {
                        warn!(attempt, error = %err, path = %raw_path, "retrying S3 archive transport error");
                        self.backoff(attempt).await;
                        continue;
                    }
                    return Err(ArchiveError::Backend(last_err));
                }
            }
        }
        Err(ArchiveError::Backend(last_err))
    }

    async fn backoff(&self, attempt: u32) {
        let shift = attempt.min(6);
        let mult = 1_u32 << shift;
        sleep(self.config.retry_base_backoff.saturating_mul(mult)).await;
    }

    async fn put_object(&self, key: &str, data: &[u8]) -> Result<(), ArchiveError> {
        if data.len() > self.config.multipart_threshold_bytes {
            return self.put_object_multipart(key, data).await;
        }
        let (status, _, body) = self.send_signed(Method::PUT, Some(key), &[], data).await?;
        if !status.is_success() {
            return Err(ArchiveError::Backend(format!(
                "S3 PUT {key} failed with HTTP {status}: {}",
                String::from_utf8_lossy(&body)
            )));
        }
        Ok(())
    }

    async fn put_object_multipart(&self, key: &str, data: &[u8]) -> Result<(), ArchiveError> {
        let (status, _, init_body) = self
            .send_signed(Method::POST, Some(key), &[("uploads", "")], b"")
            .await?;
        if !status.is_success() {
            return Err(ArchiveError::Backend(format!(
                "S3 InitiateMultipartUpload {key} failed ({status}): {}",
                String::from_utf8_lossy(&init_body)
            )));
        }
        let init_xml = String::from_utf8_lossy(&init_body);
        let upload_id = extract_xml_tag(&init_xml, "UploadId").ok_or_else(|| {
            ArchiveError::Backend(format!(
                "S3 InitiateMultipartUpload response missing <UploadId>: {init_xml}"
            ))
        })?;

        let part_size = self.config.multipart_part_size_bytes.max(1024);
        let mut completed_parts: Vec<(usize, String)> = Vec::new();
        for (idx, chunk) in data.chunks(part_size).enumerate() {
            let part_num = idx + 1;
            let part_str = part_num.to_string();
            let res = self
                .send_signed(
                    Method::PUT,
                    Some(key),
                    &[("partNumber", &part_str), ("uploadId", &upload_id)],
                    chunk,
                )
                .await;
            match res {
                Ok((st, etag, _)) if st.is_success() => {
                    let tag = etag.unwrap_or_else(|| format!("\"part-{part_num}\""));
                    completed_parts.push((part_num, tag));
                    debug!(
                        key,
                        part_num,
                        bytes = chunk.len(),
                        "uploaded S3 multipart chunk"
                    );
                }
                Ok((st, _, body)) => {
                    let _ = self.abort_multipart(key, &upload_id).await;
                    return Err(ArchiveError::Backend(format!(
                        "S3 UploadPart {part_num} for {key} failed ({st}): {}",
                        String::from_utf8_lossy(&body)
                    )));
                }
                Err(err) => {
                    let _ = self.abort_multipart(key, &upload_id).await;
                    return Err(err);
                }
            }
        }

        let mut complete_xml = String::from("<CompleteMultipartUpload>");
        for (num, etag) in &completed_parts {
            let _ = write!(
                complete_xml,
                "<Part><PartNumber>{num}</PartNumber><ETag>{etag}</ETag></Part>"
            );
        }
        complete_xml.push_str("</CompleteMultipartUpload>");

        let (st, _, body) = self
            .send_signed(
                Method::POST,
                Some(key),
                &[("uploadId", &upload_id)],
                complete_xml.as_bytes(),
            )
            .await?;
        if !st.is_success() {
            let _ = self.abort_multipart(key, &upload_id).await;
            return Err(ArchiveError::Backend(format!(
                "S3 CompleteMultipartUpload {key} failed ({st}): {}",
                String::from_utf8_lossy(&body)
            )));
        }
        Ok(())
    }

    async fn abort_multipart(&self, key: &str, upload_id: &str) -> Result<(), ArchiveError> {
        let _ = self
            .send_signed(Method::DELETE, Some(key), &[("uploadId", upload_id)], b"")
            .await;
        Ok(())
    }

    async fn get_object(&self, key: &str) -> Result<Vec<u8>, ArchiveError> {
        let (status, _, body) = self.send_signed(Method::GET, Some(key), &[], b"").await?;
        if status == StatusCode::NOT_FOUND {
            return Err(ArchiveError::NotFound(key.to_owned()));
        }
        if !status.is_success() {
            return Err(ArchiveError::Backend(format!(
                "S3 GET {key} failed ({status}): {}",
                String::from_utf8_lossy(&body)
            )));
        }
        Ok(body)
    }

    async fn delete_object(&self, key: &str) -> Result<(), ArchiveError> {
        let (status, _, body) = self
            .send_signed(Method::DELETE, Some(key), &[], b"")
            .await?;
        if status == StatusCode::NOT_FOUND || status.is_success() {
            return Ok(());
        }
        Err(ArchiveError::Backend(format!(
            "S3 DELETE {key} failed ({status}): {}",
            String::from_utf8_lossy(&body)
        )))
    }

    async fn list_keys_with_prefix(&self, prefix: &str) -> Result<Vec<String>, ArchiveError> {
        let mut keys = Vec::new();
        let mut continuation: Option<String> = None;
        loop {
            let mut query: Vec<(&str, &str)> = vec![("list-type", "2"), ("prefix", prefix)];
            let token_ref = continuation.as_deref();
            if let Some(tok) = token_ref {
                query.push(("continuation-token", tok));
            }
            let (status, _, body) = self.send_signed(Method::GET, None, &query, b"").await?;
            if !status.is_success() {
                return Err(ArchiveError::Backend(format!(
                    "S3 ListObjectsV2 prefix={prefix} failed ({status}): {}",
                    String::from_utf8_lossy(&body)
                )));
            }
            let xml = String::from_utf8_lossy(&body);
            keys.extend(extract_all_xml_tags(&xml, "Key"));
            let truncated = extract_xml_tag(&xml, "IsTruncated")
                .is_some_and(|v| v.eq_ignore_ascii_case("true"));
            if truncated {
                continuation = extract_xml_tag(&xml, "NextContinuationToken");
                if continuation.is_none() {
                    break;
                }
            } else {
                break;
            }
        }
        Ok(keys)
    }
}

impl SnapshotArchiveStore for S3ArchiveStore {
    fn put_snapshot<'a>(
        &'a self,
        manifest: &'a SnapshotManifest,
        data: Vec<u8>,
    ) -> ArchiveFuture<'a, ()> {
        Box::pin(async move {
            verify_snapshot_bytes(manifest, &data)?;
            let (data_key, meta_key) =
                self.snapshot_keys(&manifest.cluster_id, manifest.shard_id, manifest.base_slot);
            let meta_bytes =
                serde_json::to_vec(manifest).map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
            // Upload data blob BEFORE manifest so manifest visibility guarantees blob durability.
            self.put_object(&data_key, &data).await?;
            self.put_object(&meta_key, &meta_bytes).await?;
            Ok(())
        })
    }

    fn get_snapshot<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
        base_slot: u64,
    ) -> ArchiveFuture<'a, (SnapshotManifest, Vec<u8>)> {
        Box::pin(async move {
            let (data_key, meta_key) = self.snapshot_keys(cluster_id, shard_id, base_slot);
            let meta_bytes = self.get_object(&meta_key).await?;
            let manifest: SnapshotManifest = serde_json::from_slice(&meta_bytes)
                .map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
            let data = self.get_object(&data_key).await?;
            verify_snapshot_bytes(&manifest, &data)?;
            Ok((manifest, data))
        })
    }

    fn put_wal_segment<'a>(
        &'a self,
        manifest: &'a WalSegmentManifest,
        data: Vec<u8>,
    ) -> ArchiveFuture<'a, ()> {
        Box::pin(async move {
            verify_wal_segment_bytes(manifest, &data)?;
            let (data_key, meta_key) = self.wal_keys(
                &manifest.cluster_id,
                manifest.shard_id,
                manifest.start_slot,
                manifest.end_slot,
            );
            let meta_bytes =
                serde_json::to_vec(manifest).map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
            self.put_object(&data_key, &data).await?;
            self.put_object(&meta_key, &meta_bytes).await?;
            Ok(())
        })
    }

    fn get_wal_segment<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
        start_slot: u64,
        end_slot: u64,
    ) -> ArchiveFuture<'a, (WalSegmentManifest, Vec<u8>)> {
        Box::pin(async move {
            let (data_key, meta_key) = self.wal_keys(cluster_id, shard_id, start_slot, end_slot);
            let meta_bytes = self.get_object(&meta_key).await?;
            let manifest: WalSegmentManifest = serde_json::from_slice(&meta_bytes)
                .map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
            let data = self.get_object(&data_key).await?;
            verify_wal_segment_bytes(&manifest, &data)?;
            Ok((manifest, data))
        })
    }

    fn list_snapshots<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
    ) -> ArchiveFuture<'a, Vec<SnapshotManifest>> {
        Box::pin(async move {
            let prefix = format!("{}/snap_", self.key_prefix(cluster_id, shard_id));
            let keys = self.list_keys_with_prefix(&prefix).await?;
            let mut manifests = Vec::new();
            for key in keys {
                if key.ends_with(".manifest.json") {
                    let bytes = self.get_object(&key).await?;
                    let manifest: SnapshotManifest = serde_json::from_slice(&bytes)
                        .map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
                    manifests.push(manifest);
                }
            }
            manifests.sort_by_key(|m| m.base_slot);
            Ok(manifests)
        })
    }

    fn list_wal_segments<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
    ) -> ArchiveFuture<'a, Vec<WalSegmentManifest>> {
        Box::pin(async move {
            let prefix = format!("{}/wal_", self.key_prefix(cluster_id, shard_id));
            let keys = self.list_keys_with_prefix(&prefix).await?;
            let mut manifests = Vec::new();
            for key in keys {
                if key.ends_with(".manifest.json") {
                    let bytes = self.get_object(&key).await?;
                    let manifest: WalSegmentManifest = serde_json::from_slice(&bytes)
                        .map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
                    manifests.push(manifest);
                }
            }
            manifests.sort_by_key(|m| (m.start_slot, m.end_slot));
            Ok(manifests)
        })
    }

    fn delete_before<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
        cutoff_timestamp_ms: u64,
    ) -> ArchiveFuture<'a, usize> {
        Box::pin(async move {
            let snaps = self.list_snapshots(cluster_id, shard_id).await?;
            let newest = snaps.last().map(|m| m.base_slot);
            let mut deleted = 0_usize;
            for snap in snaps {
                if Some(snap.base_slot) != newest && snap.timestamp_ms < cutoff_timestamp_ms {
                    let (data_key, meta_key) =
                        self.snapshot_keys(cluster_id, shard_id, snap.base_slot);
                    self.delete_object(&meta_key).await?;
                    self.delete_object(&data_key).await?;
                    deleted += 1;
                }
            }
            let wals = self.list_wal_segments(cluster_id, shard_id).await?;
            for wal in wals {
                if wal.timestamp_ms < cutoff_timestamp_ms {
                    let (data_key, meta_key) =
                        self.wal_keys(cluster_id, shard_id, wal.start_slot, wal.end_slot);
                    self.delete_object(&meta_key).await?;
                    self.delete_object(&data_key).await?;
                    deleted += 1;
                }
            }
            Ok(deleted)
        })
    }
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)?.checked_add(open.len())?;
    let end = xml[start..].find(&close)?;
    Some(xml[start..start + end].to_owned())
}

fn extract_all_xml_tags(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut cursor = 0_usize;
    while let Some(rel_start) = xml[cursor..].find(&open) {
        let content_start = cursor + rel_start + open.len();
        let Some(rel_end) = xml[content_start..].find(&close) else {
            break;
        };
        out.push(xml[content_start..content_start + rel_end].to_owned());
        cursor = content_start + rel_end + close.len();
    }
    out
}
