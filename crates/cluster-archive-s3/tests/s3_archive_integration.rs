//! End-to-end integration tests for [`S3ArchiveStore`] against a loopback S3-compatible HTTP
//! mock server (`SigV4` header verification, multipart upload, mid-stream drop/retry, chunk
//! corruption detection, PITR restore by slot & timestamp, Learner archive bootstrap) plus an
//! optional `#[ignore]` `MinIO` test (`RELEGA_S3_ENDPOINT`).

use std::collections::BTreeMap;
use std::env;
use std::path::Path;
use std::str;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_cluster_archive_s3::{S3ArchiveConfig, S3ArchiveStore};
use relega_cluster_net::OpaqueStateEngine;
use relega_cluster_store::RedbShardStore;
use relega_cluster_store::archive::{
    ArchiveError, ArchiveManager, ArchivedWalEntry, SnapshotArchiveStore,
};
use relega_cluster_store::protocol::{
    DURABLE_LOG_NAMESPACE, DurableLogOp, DurableQuery, DurableQueryReply, WireDeliveryPolicy,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Default)]
struct MockS3State {
    objects: BTreeMap<String, Vec<u8>>,
    multiparts: BTreeMap<String, (String, BTreeMap<usize, Vec<u8>>)>,
    next_upload_id: usize,
    multipart_initiated: usize,
    multipart_parts_uploaded: usize,
    multipart_completed: usize,
    multipart_aborted: usize,
    sigv4_headers_seen: usize,
    fail_part_once: bool,
    drop_conn_once: bool,
    corrupt_next_get: bool,
}

async fn start_mock_s3() -> (String, Arc<Mutex<MockS3State>>, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock s3");
    let addr = listener.local_addr().expect("local addr");
    let state = Arc::new(Mutex::new(MockS3State::default()));
    let stop = Arc::new(AtomicBool::new(false));

    let state_ref = Arc::clone(&state);
    let stop_ref = Arc::clone(&stop);
    tokio::spawn(async move {
        while !stop_ref.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let st = Arc::clone(&state_ref);
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0_u8; 4096];
                let header_end;
                loop {
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = find_bytes(&raw, b"\r\n\r\n") {
                        header_end = pos + 4;
                        break;
                    }
                }
                let header_text = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                let mut lines = header_text.lines();
                let request_line = lines.next().unwrap_or("");
                let mut parts = request_line.split_whitespace();
                let method = parts.next().unwrap_or("").to_owned();
                let target = parts.next().unwrap_or("/").to_owned();

                let mut content_length = 0_usize;
                let mut has_auth = false;
                let mut has_amz_date = false;
                let mut has_sha256 = false;
                for line in lines {
                    if let Some((k, v)) = line.split_once(':') {
                        let kl = k.trim().to_ascii_lowercase();
                        let vt = v.trim();
                        if kl == "content-length" {
                            content_length = vt.parse::<usize>().unwrap_or(0);
                        } else if kl == "authorization" && vt.starts_with("AWS4-HMAC-SHA256 ") {
                            has_auth = true;
                        } else if kl == "x-amz-date" && vt.ends_with('Z') {
                            has_amz_date = true;
                        } else if kl == "x-amz-content-sha256" && vt.len() == 64 {
                            has_sha256 = true;
                        }
                    }
                }
                while raw.len() < header_end + content_length {
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                }
                let body = raw[header_end..raw.len().min(header_end + content_length)].to_vec();

                let (path_raw, query_raw) = target.split_once('?').unwrap_or((&target, ""));
                let query_map = parse_query(query_raw);

                let (status_line, extra_headers, resp_body, drop_now) = {
                    let mut guard = st.lock().unwrap_or_else(PoisonError::into_inner);
                    if has_auth && has_amz_date && has_sha256 {
                        guard.sigv4_headers_seen += 1;
                    }
                    handle_mock_s3_request(&mut guard, &method, path_raw, &query_map, body)
                };
                if drop_now {
                    // Simulate mid-stream TCP connection reset without sending a valid HTTP response.
                    drop(stream);
                    return;
                }
                let header = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n{extra_headers}\r\n",
                    resp_body.len()
                );
                let _ = stream.write_all(header.as_bytes()).await;
                let _ = stream.write_all(&resp_body).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    (format!("http://{addr}"), state, stop)
}

#[expect(
    clippy::too_many_lines,
    reason = "in-process mock S3 HTTP router handles ListV2, multipart upload lifecycle, PUT, GET, HEAD, and DELETE"
)]
fn handle_mock_s3_request(
    st: &mut MockS3State,
    method: &str,
    path_raw: &str,
    query: &BTreeMap<String, String>,
    body: Vec<u8>,
) -> (&'static str, String, Vec<u8>, bool) {
    // Path-style URL: /{bucket}/{key...} or /{bucket}
    let trimmed = path_raw.trim_start_matches('/');
    let key = trimmed.split_once('/').map_or("", |(_, k)| k).to_owned();

    if method == "GET" && query.get("list-type").map(String::as_str) == Some("2") {
        let prefix = query.get("prefix").map_or("", String::as_str);
        let mut xml = String::from("<ListBucketResult><IsTruncated>false</IsTruncated>");
        for obj_key in st.objects.keys() {
            if obj_key.starts_with(prefix) {
                xml.push_str("<Contents><Key>");
                xml.push_str(obj_key);
                xml.push_str("</Key></Contents>");
            }
        }
        xml.push_str("</ListBucketResult>");
        return ("200 OK", String::new(), xml.into_bytes(), false);
    }

    if method == "POST" && query.contains_key("uploads") {
        st.next_upload_id += 1;
        st.multipart_initiated += 1;
        let uid = format!("upload-{}", st.next_upload_id);
        st.multiparts.insert(uid.clone(), (key, BTreeMap::new()));
        let xml = format!(
            "<InitiateMultipartUploadResult><UploadId>{uid}</UploadId></InitiateMultipartUploadResult>"
        );
        return ("200 OK", String::new(), xml.into_bytes(), false);
    }

    if method == "PUT"
        && let (Some(part_str), Some(uid)) = (query.get("partNumber"), query.get("uploadId"))
    {
        let part_num = part_str.parse::<usize>().unwrap_or(0);
        if part_num == 2 && st.drop_conn_once {
            st.drop_conn_once = false;
            return ("200 OK", String::new(), Vec::new(), true);
        }
        if part_num == 3 && st.fail_part_once {
            st.fail_part_once = false;
            return (
                "503 Service Unavailable",
                String::new(),
                b"transient 503".to_vec(),
                false,
            );
        }
        if let Some((_, parts)) = st.multiparts.get_mut(uid) {
            parts.insert(part_num, body);
            st.multipart_parts_uploaded += 1;
            let etag = format!("ETag: \"etag-part-{part_num}\"\r\n");
            return ("200 OK", etag, Vec::new(), false);
        }
        return ("404 Not Found", String::new(), Vec::new(), false);
    }

    if method == "POST"
        && let Some(uid) = query.get("uploadId")
    {
        if let Some((obj_key, parts)) = st.multiparts.remove(uid) {
            let mut assembled = Vec::new();
            for (_, chunk) in parts {
                assembled.extend_from_slice(&chunk);
            }
            st.objects.insert(obj_key, assembled);
            st.multipart_completed += 1;
            return (
                "200 OK",
                String::new(),
                b"<CompleteMultipartUploadResult/>".to_vec(),
                false,
            );
        }
        return ("404 Not Found", String::new(), Vec::new(), false);
    }

    if method == "DELETE"
        && let Some(uid) = query.get("uploadId")
    {
        let _ = st.multiparts.remove(uid);
        st.multipart_aborted += 1;
        return ("204 No Content", String::new(), Vec::new(), false);
    }

    if method == "PUT" {
        st.objects.insert(key, body);
        return ("200 OK", String::new(), Vec::new(), false);
    }

    if method == "GET" {
        if let Some(mut data) = st.objects.get(&key).cloned() {
            if st.corrupt_next_get
                && Path::new(&key)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("bin"))
            {
                st.corrupt_next_get = false;
                if let Some(first) = data.first_mut() {
                    *first ^= 0xFF;
                }
            }
            return ("200 OK", String::new(), data, false);
        }
        return ("404 Not Found", String::new(), Vec::new(), false);
    }

    if method == "DELETE" {
        let _ = st.objects.remove(&key);
        return ("204 No Content", String::new(), Vec::new(), false);
    }

    ("400 Bad Request", String::new(), Vec::new(), false)
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse_query(raw: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if raw.is_empty() {
        return out;
    }
    for pair in raw.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        out.insert(percent_decode(k), percent_decode(v));
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn admit_op_bytes(address: &str, receipt: &str, payload: Vec<u8>) -> Vec<u8> {
    serde_json::to_vec(&DurableLogOp::Admit {
        address: address.to_owned(),
        receipt_key: receipt.to_owned(),
        codec: String::from("test/v1"),
        payload,
        policy: WireDeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 64,
    })
    .expect("serialize admit op")
}

fn query_inbox_head(
    store: &RedbShardStore,
    shard: usize,
    slot: u64,
    address: &str,
) -> Option<Vec<u8>> {
    let req = serde_json::to_vec(&DurableQuery::PeekHead {
        address: address.to_owned(),
    })
    .expect("encode query");
    let raw = store.query(shard, slot, &req).expect("query redb");
    let reply: DurableQueryReply = serde_json::from_slice(&raw).expect("decode reply");
    match reply {
        DurableQueryReply::OptInbox(opt) => opt.map(|e| e.payload),
        other => panic!("unexpected query reply: {other:?}"),
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end S3 multipart upload, mid-stream retry, CRC32 corruption, PITR, and Learner bootstrap verification"
)]
async fn s3_multipart_upload_midstream_retry_corruption_detection_and_pitr_restore() {
    let (endpoint, mock_state, stop) = start_mock_s3().await;
    {
        let mut guard = mock_state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.drop_conn_once = true;
        guard.fail_part_once = true;
    }

    let cfg = S3ArchiveConfig::new(&endpoint, "relega-backups", "us-east-1", "AKIA_TEST", "SECRET_TEST")
        .with_path_style(true)
        .with_prefix("prod")
        // Force multipart across 4+ parts on our test snapshot.
        .with_multipart_sizes(4096, 4096)
        .with_retries(4, Duration::from_millis(10));
    let s3 = Arc::new(S3ArchiveStore::new(cfg).expect("build S3ArchiveStore"));
    let manager = ArchiveManager::new(
        "cluster-pitr",
        Arc::clone(&s3) as Arc<dyn SnapshotArchiveStore>,
    );

    // 1. Populate source RedbShardStore with slots 1..=5 (enough payload bytes to span >= 4 multipart chunks).
    let src_dir = TempDir::new().expect("src tempdir");
    let src_store = RedbShardStore::open(src_dir.path(), [0]).expect("open src redb");
    for slot in 1_u64..=5 {
        let addr = format!("actor:{slot}");
        let payload = vec![u8::try_from(slot).unwrap_or(1); 4096];
        let op = admit_op_bytes(&addr, &format!("rcpt-{slot}"), payload);
        src_store
            .apply_batch(0, slot, &[(DURABLE_LOG_NAMESPACE, op.as_slice())])
            .expect("apply slot");
    }
    let _ = src_store.checkpoint(0).expect("checkpoint src");

    // 2. Upload MVCC snapshot at slot 5 (triggers multipart + mid-stream TCP reset on part 2 + 503 on part 3 -> both recover!).
    let snap_manifest = manager
        .upload_shard_snapshot(&src_store, 0, 1_000)
        .await
        .expect("multipart snapshot upload must recover from drop & 503");
    assert_eq!(snap_manifest.base_slot, 5);
    assert!(snap_manifest.byte_len > 16_384);
    {
        let guard = mock_state.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(guard.multipart_initiated, 1);
        assert_eq!(guard.multipart_completed, 1);
        assert!(guard.multipart_parts_uploaded >= 4);
        assert!(guard.sigv4_headers_seen >= 6);
        assert!(
            !guard.drop_conn_once,
            "drop_conn_once fault must have fired"
        );
        assert!(
            !guard.fail_part_once,
            "fail_part_once fault must have fired"
        );
    }

    // 3. Archive WAL segment covering slots 6..=9 with distinct timestamps 2000..=5000.
    let mut wal_entries = Vec::new();
    for slot in 6_u64..=9 {
        let op = admit_op_bytes(
            &format!("actor:{slot}"),
            &format!("rcpt-{slot}"),
            format!("wal-payload-{slot}").into_bytes(),
        );
        wal_entries.push(ArchivedWalEntry {
            slot,
            timestamp_ms: 1_000 + (slot - 5) * 1_000,
            entries: vec![(DURABLE_LOG_NAMESPACE, op)],
        });
    }
    let wal_manifest = manager
        .upload_wal_segment(0, &wal_entries, 5_000)
        .await
        .expect("upload wal segment");
    assert_eq!(wal_manifest.start_slot, 6);
    assert_eq!(wal_manifest.end_slot, 9);

    // 4. Chunk corruption test: flip a byte on GET -> ArchiveError::Corrupt MUST reject cleanly!
    {
        let mut guard = mock_state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.corrupt_next_get = true;
    }
    let corrupt_dir = TempDir::new().expect("corrupt tempdir");
    let corrupt_store = RedbShardStore::open(corrupt_dir.path(), [0]).expect("open corrupt redb");
    let corrupt_err = manager
        .restore_shard_to_slot(&corrupt_store, 0, 7)
        .await
        .expect_err("corrupted snapshot bytes must fail CRC32 check");
    assert!(
        matches!(corrupt_err, ArchiveError::Corrupt(_)),
        "expected ArchiveError::Corrupt, got {corrupt_err:?}"
    );
    assert_eq!(
        corrupt_store.applied_slot(0),
        0,
        "corrupted snapshot must never mutate target engine"
    );

    // 5. PITR restore by exact `target_slot = 7` -> slots 1..=7 present, slots 8..=9 absent!
    let pitr_slot_dir = TempDir::new().expect("pitr slot tempdir");
    let pitr_slot_store = RedbShardStore::open(pitr_slot_dir.path(), [0]).expect("open pitr redb");
    let restored_slot = manager
        .restore_shard_to_slot(&pitr_slot_store, 0, 7)
        .await
        .expect("PITR restore to slot 7");
    assert_eq!(restored_slot, 7);
    assert_eq!(pitr_slot_store.applied_slot(0), 7);
    assert_eq!(
        query_inbox_head(&pitr_slot_store, 0, 7, "actor:5"),
        Some(vec![5_u8; 4096])
    );
    assert_eq!(
        query_inbox_head(&pitr_slot_store, 0, 7, "actor:7"),
        Some(b"wal-payload-7".to_vec())
    );
    assert_eq!(query_inbox_head(&pitr_slot_store, 0, 7, "actor:8"), None);

    // 6. PITR restore by `target_timestamp_ms = 3_000` (slot 6=2000, slot 7=3000, slot 8=4000) -> exact slot 7!
    let pitr_ts_dir = TempDir::new().expect("pitr ts tempdir");
    let pitr_ts_store = RedbShardStore::open(pitr_ts_dir.path(), [0]).expect("open ts redb");
    let restored_ts_slot = manager
        .restore_shard_to_timestamp(&pitr_ts_store, 0, 3_000)
        .await
        .expect("PITR restore to timestamp 3000");
    assert_eq!(restored_ts_slot, 7);
    assert_eq!(
        query_inbox_head(&pitr_ts_store, 0, 7, "actor:7"),
        Some(b"wal-payload-7".to_vec())
    );
    assert_eq!(query_inbox_head(&pitr_ts_store, 0, 7, "actor:8"), None);

    // 7. Learner bootstrap from archive -> catches all the way up to slot 9!
    let learner_dir = TempDir::new().expect("learner tempdir");
    let learner_store = RedbShardStore::open(learner_dir.path(), [0]).expect("open learner redb");
    let learner_slot = manager
        .bootstrap_learner_from_archive(&learner_store, 0)
        .await
        .expect("bootstrap learner from S3 archive");
    assert_eq!(learner_slot, 9);
    assert_eq!(
        query_inbox_head(&learner_store, 0, 9, "actor:9"),
        Some(b"wal-payload-9".to_vec())
    );

    // 8. Prune retention retains the newest snapshot while removing expired WAL segments.
    let deleted = manager.prune_before(0, 10_000).await.expect("prune");
    assert_eq!(
        deleted, 1,
        "expired WAL segment deleted, newest snapshot preserved"
    );
    let remaining_snaps = s3
        .list_snapshots("cluster-pitr", 0)
        .await
        .expect("list snaps");
    assert_eq!(remaining_snaps.len(), 1);
    assert_eq!(remaining_snaps[0].base_slot, 5);

    stop.store(true, Ordering::Relaxed);
}

#[tokio::test]
#[ignore = "requires live MinIO / S3 endpoint configured via RELEGA_S3_ENDPOINT"]
async fn live_minio_s3_archive_smoke() {
    let endpoint = env::var("RELEGA_S3_ENDPOINT").expect("RELEGA_S3_ENDPOINT");
    let bucket = env::var("RELEGA_S3_BUCKET").unwrap_or_else(|_| String::from("relega-test"));
    let access = env::var("RELEGA_S3_ACCESS_KEY").unwrap_or_else(|_| String::from("minioadmin"));
    let secret = env::var("RELEGA_S3_SECRET_KEY").unwrap_or_else(|_| String::from("minioadmin"));
    let region = env::var("RELEGA_S3_REGION").unwrap_or_else(|_| String::from("us-east-1"));

    let cfg = S3ArchiveConfig::new(endpoint, bucket, region, access, secret).with_path_style(true);
    let s3 = Arc::new(S3ArchiveStore::new(cfg).expect("build S3ArchiveStore"));
    let manager = ArchiveManager::new("live-minio", s3 as Arc<dyn SnapshotArchiveStore>);

    let dir = TempDir::new().expect("tempdir");
    let store = RedbShardStore::open(dir.path(), [0]).expect("open redb");
    let op = admit_op_bytes("live:actor", "live-rcpt", b"hello-minio".to_vec());
    store
        .apply_batch(0, 1, &[(DURABLE_LOG_NAMESPACE, op.as_slice())])
        .expect("apply");
    let _ = store.checkpoint(0).expect("cp");
    let manifest = manager
        .upload_shard_snapshot(&store, 0, 1_700_000_000_000)
        .await
        .expect("upload to MinIO");
    assert_eq!(manifest.base_slot, 1);

    let restore_dir = TempDir::new().expect("restore dir");
    let restored = RedbShardStore::open(restore_dir.path(), [0]).expect("open restore");
    let slot = manager
        .restore_shard_to_slot(&restored, 0, 1)
        .await
        .expect("restore from MinIO");
    assert_eq!(slot, 1);
    assert_eq!(
        query_inbox_head(&restored, 0, 1, "live:actor"),
        Some(b"hello-minio".to_vec())
    );
    let _ = AtomicUsize::new(0);
}
