# relega-cluster-archive-s3

Pure-Rust S3-compatible [`SnapshotArchiveStore`](../cluster-store/src/archive.rs) backend for `relega-cluster-store` (AWS S3, MinIO, Cloudflare R2, Ceph RGW).

## Highlights

- **Zero external AWS SDK crates:** pure-Rust AWS Signature V4 (`SigV4`) over workspace `hmac` + `sha2` + `reqwest`.
- **Multipart uploads:** streams large MVCC snapshots across S3 multipart uploads (`InitiateMultipartUpload` → `UploadPart` with per-part retry → `CompleteMultipartUpload`, with automatic `AbortMultipartUpload` cleanup on fatal failure).
- **Path-style and virtual-hosted URLs:** works seamlessly with AWS S3, MinIO, Cloudflare R2, and Ceph RGW.
- **End-to-end integrity:** signs every payload with `x-amz-content-sha256` and verifies both `byte_len` and IEEE CRC32 against `SnapshotManifest` / `WalSegmentManifest` before returning restored bytes.
- **Isolated dependency graph:** isolated under `Build::ClusterArchiveS3` in `xtask/src/graph.rs` so `reqwest` never leaks into `relega-cluster-net`, `relega-cluster-store`, or `relega`.
