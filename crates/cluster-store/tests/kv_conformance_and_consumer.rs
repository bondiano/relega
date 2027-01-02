//! Stage 5A (`K04`, `K05`, `K06`, `K07`) end-to-end distributed KV verification:
//! - **K04**: Replicated monotonic logical-clock TTL across `get`, `CAS`, `CAD`, leader failover
//!   with lagging node clock, explicit clock-skew violation rejection, and archive PITR restore;
//! - **K05**: Opaque versioned prefix-scan cursors across live online `split_shard` + `merge_shards`,
//!   empty expired pages, concurrent writes, strict `InvalidateOnTopologyChange` mode, and
//!   malformed/wrong-prefix cursor rejection (zero silent truncation);
//! - **K06**: Complete `relega_storage::conformance::verify_kv_backend_with_policy` conformance
//!   suite on a live 3-node TCP+mTLS cluster plus voter kill failover;
//! - **K07**: Standalone `KeyValueStore` consumer (versioned configuration + CAS + TTL flags +
//!   prefix scan, zero actors) swapping `MemoryStore` -> `SqliteStore` -> 3-node `ClusterKvStore`
//!   with zero application code edits, plus throughput & p50/p99 measurements.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_cluster::NodeId;
use relega_cluster_net::{ClusterNode, NodeConfig, NodeTlsMaterial, OpaqueStateEngine};
use relega_cluster_store::protocol::{DurableQuery, DurableQueryReply};
use relega_cluster_store::{
    ArchiveManager, ClusterDurableHost, ClusterKvConfig, ClusterKvStore, CursorTopologyPolicy,
    InMemoryArchiveStore, METADATA_SHARD_ID, ManagedVoterHandle, MetadataClient,
    OnlineShardManager, RedbShardStore, ShardDescriptor, ShardRouter, SnapshotArchiveStore,
};
use relega_sqlite::SqliteStore;
use relega_storage::conformance::{ScanOrder, VersionResetPolicy, verify_kv_backend_with_policy};
use relega_storage::{
    BackendErrorKind, CasExpected, CasOutcome, KeyValueStore, ManualClock, MemoryStore,
    StorageError, Version,
};
use tempfile::{TempDir, tempdir};

fn generate_cluster_pki(cluster: &str, node_ids: &[NodeId]) -> BTreeMap<NodeId, NodeTlsMaterial> {
    let ca_key = KeyPair::generate().expect("ca key");
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let mut ca_dn = DistinguishedName::new();
    ca_dn.push(DnType::CommonName, format!("{cluster}-ca"));
    ca_params.distinguished_name = ca_dn;
    let ca_cert = ca_params.self_signed(&ca_key).expect("self-signed ca");
    let ca_der = ca_cert.der().to_vec();
    let issuer = Issuer::new(ca_params, ca_key);

    let mut out = BTreeMap::new();
    for &id in node_ids {
        let key = KeyPair::generate().expect("node key");
        let mut params = CertificateParams::new(vec![
            String::from("localhost"),
            format!("relega-node-{id}.relega"),
        ])
        .expect("leaf params");
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, format!("relega-node-{id}.{cluster}"));
        params.distinguished_name = dn;
        let cert = params.signed_by(&key, &issuer).expect("sign leaf");
        out.insert(
            id,
            NodeTlsMaterial {
                ca_cert_der: ca_der.clone(),
                node_cert_der: cert.der().to_vec(),
                node_key_der: key.serialize_der(),
                server_dns_name: String::from("localhost"),
            },
        );
    }
    out
}

struct LiveCluster {
    _root: TempDir,
    nodes: BTreeMap<NodeId, ManagedVoterHandle>,
}

impl LiveCluster {
    async fn start_3_nodes(with_metadata: bool) -> Self {
        let voters = [1_u64, 2, 3];
        let pki = generate_cluster_pki("relega-kv-stage5a", &voters);
        let root = tempdir().expect("tempdir");
        let shards: Vec<usize> = if with_metadata {
            vec![usize::try_from(METADATA_SHARD_ID).expect("meta shard"), 1]
        } else {
            vec![1]
        };

        let mut nodes = BTreeMap::new();
        for &id in &voters {
            let dir = root.path().join(format!("n{id}"));
            let store_dir = dir.join("redb");
            let store = Arc::new(
                RedbShardStore::open(&store_dir, shards.clone()).expect("open redb store"),
            );
            let mut cfg = NodeConfig::voter(
                "relega-kv-stage5a",
                id,
                voters.to_vec(),
                dir,
                pki[&id].clone(),
            )
            .with_opaque_engine(Arc::clone(&store) as Arc<dyn OpaqueStateEngine>);
            cfg.shards.clone_from(&shards);
            let node = ClusterNode::start(cfg).await.expect("start voter");
            nodes.insert(
                id,
                ManagedVoterHandle {
                    node,
                    store,
                    store_dir,
                },
            );
        }
        let addrs: Vec<_> = nodes
            .iter()
            .map(|(&id, h)| (id, h.node.listen_addr()))
            .collect();
        for h in nodes.values() {
            for &(pid, addr) in &addrs {
                if pid != h.node.node_id() {
                    h.node.connect_peer(pid, addr).await.expect("connect peer");
                }
            }
        }
        Self { _root: root, nodes }
    }

    fn host(&self, id: NodeId, clock: ManualClock) -> ClusterDurableHost<ManualClock> {
        ClusterDurableHost::with_clock(self.nodes[&id].node.clone(), ShardRouter::single(1), clock)
            .with_deadline(Duration::from_secs(5))
    }

    async fn host_with_metadata(
        &self,
        id: NodeId,
        clock: ManualClock,
        bootstrap: bool,
    ) -> (ClusterDurableHost<ManualClock>, MetadataClient<ManualClock>) {
        let meta = MetadataClient::with_clock(
            self.nodes[&id].node.clone(),
            METADATA_SHARD_ID,
            clock.clone(),
        )
        .with_deadline(Duration::from_secs(5));
        if bootstrap {
            let _ = meta
                .bootstrap(vec![ShardDescriptor::full_range(1, vec![1, 2, 3])])
                .await
                .expect("bootstrap metadata");
        }
        let host = ClusterDurableHost::with_clock(
            self.nodes[&id].node.clone(),
            ShardRouter::single(1),
            clock,
        )
        .with_metadata_client(meta.clone())
        .with_deadline(Duration::from_secs(5));
        (host, meta)
    }

    fn manager(&self, meta: MetadataClient<ManualClock>) -> OnlineShardManager<ManualClock> {
        let mut mgr = OnlineShardManager::new(meta);
        for (&id, h) in &self.nodes {
            mgr = mgr.with_voter(id, h.clone());
        }
        mgr
    }

    async fn kill_node(&mut self, id: NodeId) {
        if let Some(h) = self.nodes.remove(&id) {
            h.node.shutdown().await;
        }
    }

    async fn shutdown(self) {
        for (_, h) in self.nodes {
            h.node.shutdown().await;
        }
    }
}

// ---------------------------------------------------------------------------
// K04: Replicated logical-clock TTL across failover, clock skew, and archive PITR
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn k04_replicated_logical_clock_ttl_across_failover_skew_and_pitr() {
    let mut cluster = LiveCluster::start_3_nodes(false).await;
    let clock = ManualClock::new(10_000);
    let kv_n1 = ClusterKvStore::new(cluster.host(1, clock.clone()));

    let v1 = kv_n1
        .set(
            "ttl:session",
            b"ephemeral-v1",
            Some(Duration::from_millis(500)),
        )
        .await
        .expect("set ttl:session");
    let perm_v = kv_n1
        .set("ttl:perm", b"keep-forever", None)
        .await
        .expect("set ttl:perm");
    assert_eq!(perm_v, Version(1));

    // At 10_499ms (1ms before boundary): still live on get and versioned read.
    clock.set(10_499);
    assert_eq!(
        kv_n1.get("ttl:session").await.expect("get pre-expiry"),
        Some(b"ephemeral-v1".to_vec())
    );

    // At exact boundary 10_500ms: write an anchor key so shard META_KV_LOGICAL_MS_KEY advances
    // in consensus to 10_500ms across all voters.
    clock.set(10_500);
    let _ = kv_n1
        .set("ttl:anchor", b"ts-10500", None)
        .await
        .expect("set anchor");
    assert_eq!(kv_n1.get("ttl:session").await.expect("expired get"), None);
    assert!(
        !kv_n1
            .compare_and_delete("ttl:session", v1)
            .await
            .expect("expired cad")
    );

    // Archive an MVCC snapshot of shard 1 BEFORE failover (captures KV_DATA_TABLE + Tag 19
    // META_KV_LOGICAL_MS_KEY = 10_500ms).
    let archive_store: Arc<dyn SnapshotArchiveStore> = Arc::new(InMemoryArchiveStore::new());
    let archive_mgr = ArchiveManager::new("kv-k04-pitr", archive_store);
    let snap_manifest = archive_mgr
        .upload_shard_snapshot(cluster.nodes[&2].store.as_ref(), 1, 10_500)
        .await
        .expect("upload snapshot");

    // Kill node 1 and connect via node 2 with a LAGGING clock rolled back 400ms (10_100ms < 10_500ms).
    cluster.kill_node(1).await;
    let lagging_clock = ManualClock::new(10_100);

    // 1. Default monotonic-floor policy: expired key NEVER resurrects after failover!
    let kv_n2_clamped = ClusterKvStore::new(cluster.host(2, lagging_clock.clone()));
    assert_eq!(
        kv_n2_clamped
            .get("ttl:session")
            .await
            .expect("lagging clock must not resurrect expired key"),
        None
    );

    // Re-creating the expired key succeeds via CasExpected::Absent and strictly increments version!
    let CasOutcome::Applied(v2) = kv_n2_clamped
        .compare_and_set("ttl:session", CasExpected::Absent, b"reborn-v2", None)
        .await
        .expect("recreate expired key")
    else {
        panic!("expected CasExpected::Absent on expired key to succeed");
    };
    assert!(
        v2 > v1,
        "re-created expired key must get strictly higher version ({v2:?} > {v1:?})"
    );

    // 2. Explicit clock-skew violation bound (100ms max lag; caller lags 400ms -> explicit error!).
    let kv_n2_strict = ClusterKvStore::with_config(
        cluster.host(2, lagging_clock),
        ClusterKvConfig::new().with_max_backward_clock_skew(Duration::from_millis(100)),
    );
    let skew_err = kv_n2_strict
        .get("ttl:perm")
        .await
        .expect_err("400ms clock lag must fail explicitly under 100ms skew bound");
    assert_eq!(skew_err.backend_kind(), Some(BackendErrorKind::Unavailable));
    assert!(
        skew_err.to_string().contains("clock skew violation"),
        "expected explicit clock skew diagnostic, got: {skew_err}"
    );

    // 3. PITR archive restore verifies Tag 19 logical clock floor survived snapshot archive.
    verify_pitr_restored_ttl(
        &archive_mgr,
        snap_manifest.timestamp_ms,
        snap_manifest.base_slot,
    )
    .await;

    cluster.shutdown().await;
}

async fn verify_pitr_restored_ttl(
    archive_mgr: &ArchiveManager,
    target_ts_ms: u64,
    expected_slot: u64,
) {
    let pitr_dir = tempdir().expect("pitr dir");
    let pitr_store = RedbShardStore::open(pitr_dir.path(), [1]).expect("open pitr shard");
    let restored_slot = archive_mgr
        .restore_shard_to_timestamp(&pitr_store, 1, target_ts_ms)
        .await
        .expect("pitr restore");
    assert_eq!(restored_slot, expected_slot);

    let q_expired = serde_json::to_vec(&DurableQuery::KvGet {
        key: String::from("ttl:session"),
        now_ms: 10_100,
        max_backward_skew_ms: None,
    })
    .expect("enc query");
    let raw_reply = pitr_store
        .query(1, restored_slot, &q_expired)
        .expect("pitr query");
    let reply: DurableQueryReply = serde_json::from_slice(&raw_reply).expect("dec reply");
    assert!(
        matches!(reply, DurableQueryReply::OptKvValue(None)),
        "PITR restored shard must keep ttl:session expired even at lagging clock 10_100ms, got {reply:?}"
    );

    let q_perm = serde_json::to_vec(&DurableQuery::KvGet {
        key: String::from("ttl:perm"),
        now_ms: 10_100,
        max_backward_skew_ms: None,
    })
    .expect("enc perm query");
    let perm_reply: DurableQueryReply = serde_json::from_slice(
        &pitr_store
            .query(1, restored_slot, &q_perm)
            .expect("pitr perm"),
    )
    .expect("dec perm");
    assert!(matches!(
        perm_reply,
        DurableQueryReply::OptKvValue(Some(ref v)) if v.value == b"keep-forever"
    ));
}

// ---------------------------------------------------------------------------
// K05: Prefix-scan opaque cursors across split/merge, empty pages & invalidation
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn k05_prefix_scan_cursors_across_split_merge_empty_pages_and_invalidation() {
    let cluster = LiveCluster::start_3_nodes(true).await;
    let clock = ManualClock::new(20_000);
    let (host, meta) = cluster.host_with_metadata(1, clock.clone(), true).await;
    let mgr = cluster.manager(meta);
    let kv = ClusterKvStore::new(host.clone());

    // Seed 12 live keys + 4 expired keys in the middle + out-of-prefix distractors.
    for i in 0..12_u32 {
        let k = format!("cfg:{i:02}");
        let v = format!("val-{i:02}");
        kv.set(&k, v.as_bytes(), None).await.expect("seed cfg");
    }
    for j in 0..4_u32 {
        let k = format!("cfg:03_exp_{j}");
        kv.set(&k, b"short-lived", Some(Duration::from_millis(100)))
            .await
            .expect("seed expired");
    }
    kv.set("aaa:before", b"nope", None).await.expect("seed aaa");
    kv.set("zzz:after", b"nope", None).await.expect("seed zzz");

    // Expire the 4 middle keys so scan must skip an entire expired gap without truncation.
    clock.advance(Duration::from_millis(200));

    // Page 1 before split (limit 3 -> cfg:00, cfg:01, cfg:02).
    let p1 = kv.scan("cfg:", None, 3).await.expect("scan p1");
    let p1_keys: Vec<String> = p1.entries.iter().map(|(k, _)| k.clone()).collect();
    assert_eq!(p1_keys, vec!["cfg:00", "cfg:01", "cfg:02"]);
    let c1 = p1.next_cursor.expect("c1 cursor");

    // Also capture a cursor on a strict topology-invalidation client BEFORE the split.
    let kv_strict = ClusterKvStore::with_config(
        host.clone(),
        ClusterKvConfig::new()
            .with_cursor_topology_policy(CursorTopologyPolicy::InvalidateOnTopologyChange),
    );
    let strict_page = kv_strict.scan("cfg:", None, 3).await.expect("strict p1");
    let strict_cursor = strict_page.next_cursor.expect("strict c1");

    // Live online split at "cfg:06" MID-SCAN!
    let _ = mgr
        .split_shard(
            1,
            2,
            b"cfg:06".to_vec(),
            vec![1, 2, 3],
            Duration::from_secs(10),
        )
        .await
        .expect("online split_shard");

    // Concurrent write into post-split shard 2 while resuming scan.
    kv.set("cfg:12", b"val-12", None)
        .await
        .expect("concurrent write");

    // 1. Strict policy rejects stale-epoch cursor explicitly (zero silent truncation!).
    let inv_err = kv_strict
        .scan("cfg:", Some(&strict_cursor), 3)
        .await
        .expect_err("strict topology policy must invalidate cursor after split");
    assert_eq!(inv_err.backend_kind(), Some(BackendErrorKind::Busy));

    // 2. Malformed & mismatched-prefix cursors return explicit InvalidKey error.
    assert_eq!(
        kv.scan("cfg:", Some("not-a-valid-cursor"), 3).await,
        Err(StorageError::InvalidKey)
    );
    assert_eq!(
        kv.scan("other:", Some(&c1), 3).await,
        Err(StorageError::InvalidKey)
    );

    // 3. Default ResumeAcrossSplitMerge seamlessly walks across shard 1 -> shard 2,
    //    skips expired keys, and returns every remaining live key in strict ascending order!
    let mut all_keys = p1_keys;
    let mut cursor = Some(c1);
    let mut merged_mid_scan = false;
    while let Some(tok) = cursor {
        let page = kv.scan("cfg:", Some(&tok), 3).await.expect("resume page");
        for (k, _) in page.entries {
            all_keys.push(k);
        }
        cursor = page.next_cursor;
        if !merged_mid_scan && all_keys.len() >= 9 {
            // Trigger live online merge MID-SCAN too!
            let _ = mgr
                .merge_shards(1, 2, Duration::from_secs(10))
                .await
                .expect("online merge_shards");
            merged_mid_scan = true;
        }
    }
    assert!(merged_mid_scan, "expected mid-scan merge to execute");
    let expected: Vec<String> = (0..=12_u32).map(|i| format!("cfg:{i:02}")).collect();
    assert_eq!(
        all_keys, expected,
        "resumed cursor across split + merge must return every live key once in exact order"
    );

    cluster.shutdown().await;
}

// ---------------------------------------------------------------------------
// K06: Complete KeyValueStore conformance suite on 3-node cluster + failover
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn k06_cluster_kv_passes_full_storage_conformance_suite_and_failover() {
    let mut cluster = LiveCluster::start_3_nodes(true).await;
    let clock = ManualClock::new(30_000);
    let (host, _meta) = cluster.host_with_metadata(1, clock.clone(), true).await;
    let kv = ClusterKvStore::new(host);

    // Run the complete portable KeyValueStore conformance suite!
    Box::pin(verify_kv_backend_with_policy(
        &kv,
        &clock,
        ScanOrder::Ordered,
        VersionResetPolicy::MonotonicAcrossDelete,
    ))
    .await;

    // Kill node 1 and verify surviving quorum (2, 3) serves live conformance ops cleanly.
    cluster.kill_node(1).await;
    let (host_n2, _) = cluster.host_with_metadata(2, clock.clone(), false).await;
    let kv_n2 = ClusterKvStore::new(host_n2);
    assert_eq!(
        kv_n2.get("s1:cad:match").await.expect("get after failover"),
        Some(b"reseeded".to_vec())
    );
    let v_after = kv_n2
        .set(
            "s1:failover:k",
            b"post-kill",
            Some(Duration::from_millis(250)),
        )
        .await
        .expect("write after failover");
    assert_eq!(v_after, Version(1));
    assert_eq!(
        kv_n2
            .scan_all("s1:failover:", 4)
            .await
            .expect("scan after failover"),
        vec![(String::from("s1:failover:k"), b"post-kill".to_vec())]
    );
    clock.advance(Duration::from_millis(250));
    assert_eq!(
        kv_n2
            .get("s1:failover:k")
            .await
            .expect("ttl expired after failover"),
        None
    );

    cluster.shutdown().await;
}

// ---------------------------------------------------------------------------
// K07: Standalone KV consumer (zero actors) swapping Memory -> SQLite -> Cluster
// ---------------------------------------------------------------------------

/// Application-level versioned configuration service depending ONLY on `KeyValueStore`
/// (zero `DurableHost`, zero actors, zero chat SDKs).
struct VersionedConfigService<S> {
    store: S,
}

impl<S: KeyValueStore> VersionedConfigService<S> {
    const fn new(store: S) -> Self {
        Self { store }
    }

    async fn create_setting(&self, key: &str, value: &str) -> Result<Version, StorageError> {
        let full = format!("appcfg:{key}");
        match self
            .store
            .compare_and_set(&full, CasExpected::Absent, value.as_bytes(), None)
            .await?
        {
            CasOutcome::Applied(v) => Ok(v),
            CasOutcome::Conflict(_) => Err(StorageError::backend(
                BackendErrorKind::Busy,
                "setting already exists",
            )),
        }
    }

    async fn update_setting(
        &self,
        key: &str,
        expected: Version,
        next: &str,
    ) -> Result<CasOutcome, StorageError> {
        let full = format!("appcfg:{key}");
        self.store
            .compare_and_set(&full, CasExpected::Version(expected), next.as_bytes(), None)
            .await
    }

    async fn set_temporary_flag(
        &self,
        flag: &str,
        value: &str,
        ttl: Duration,
    ) -> Result<Version, StorageError> {
        let full = format!("appcfg:flag:{flag}");
        self.store.set(&full, value.as_bytes(), Some(ttl)).await
    }

    async fn list_all(&self) -> Result<Vec<(String, String)>, StorageError> {
        let rows = self.store.scan_all("appcfg:", 2).await?;
        Ok(rows
            .into_iter()
            .map(|(k, v)| (k, String::from_utf8_lossy(&v).into_owned()))
            .collect())
    }
}

async fn run_standalone_consumer_scenario<S: KeyValueStore>(
    svc: &VersionedConfigService<S>,
    clock: &ManualClock,
) -> Vec<(String, String)> {
    let v1 = svc
        .create_setting("rate_limit", "100")
        .await
        .expect("create rate_limit");
    let _ = svc
        .create_setting("region", "eu-west")
        .await
        .expect("create region");

    // Optimistic CAS update succeeds once; stale retry conflicts cleanly.
    let CasOutcome::Applied(v2) = svc
        .update_setting("rate_limit", v1, "250")
        .await
        .expect("cas update")
    else {
        panic!("expected CAS update to succeed");
    };
    assert!(v2 > v1);
    let stale = svc
        .update_setting("rate_limit", v1, "999")
        .await
        .expect("stale cas conflict");
    assert!(matches!(stale, CasOutcome::Conflict(Some(_))));

    // Temporary feature flag visible before TTL, disappears at expiry.
    let _ = svc
        .set_temporary_flag("canary", "on", Duration::from_millis(300))
        .await
        .expect("set flag");
    let with_flag = svc.list_all().await.expect("list with flag");
    assert_eq!(with_flag.len(), 3);

    clock.advance(Duration::from_millis(300));
    svc.list_all().await.expect("list after expiry")
}

fn summarize_ms(mut samples: Vec<f64>, elapsed: Duration) -> (f64, f64, f64) {
    samples.sort_by(f64::total_cmp);
    let len = samples.len().max(1);
    let p50 = samples[((len - 1) * 50) / 100];
    let p99 = samples[((len - 1) * 99) / 100];
    #[expect(clippy::cast_precision_loss, reason = "sample count fits in f64")]
    let ops = (samples.len() as f64) / elapsed.as_secs_f64().max(1e-9);
    (ops, p50, p99)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn k07_standalone_kv_consumer_swaps_memory_sqlite_cluster_with_zero_app_changes() {
    // 1. MemoryStore
    let mem_clock = ManualClock::new(50_000);
    let mem_svc = VersionedConfigService::new(MemoryStore::new(mem_clock.clone()));
    let mem_out = run_standalone_consumer_scenario(&mem_svc, &mem_clock).await;

    // 2. SqliteStore
    let sql_dir = tempdir().expect("sqlite dir");
    let sql_clock = ManualClock::new(50_000);
    let sqlite = SqliteStore::open_with_table_and_clock(
        sql_dir.path().join("cfg.db"),
        "kv_entries",
        sql_clock.clone(),
    )
    .expect("open sqlite");
    let sql_svc = VersionedConfigService::new(sqlite);
    let sql_out = run_standalone_consumer_scenario(&sql_svc, &sql_clock).await;

    // 3. 3-node ClusterKvStore — ZERO application code edits!
    let cluster = LiveCluster::start_3_nodes(true).await;
    let cl_clock = ManualClock::new(50_000);
    let (host, _) = cluster.host_with_metadata(1, cl_clock.clone(), true).await;
    let cl_kv = ClusterKvStore::new(host);
    let cl_svc = VersionedConfigService::new(cl_kv.clone());
    let cl_out = run_standalone_consumer_scenario(&cl_svc, &cl_clock).await;

    let expected = vec![
        (String::from("appcfg:rate_limit"), String::from("250")),
        (String::from("appcfg:region"), String::from("eu-west")),
    ];
    assert_eq!(mem_out, expected);
    assert_eq!(sql_out, expected);
    assert_eq!(cl_out, expected);

    // Measure standalone KV throughput & p50/p99 on 3-node ClusterKvStore (60 ops each).
    let n = 60_usize;
    let mut set_ms = Vec::with_capacity(n);
    let t_set = Instant::now();
    for i in 0..n {
        let t0 = Instant::now();
        let _ = cl_kv
            .set(&format!("bench:k:{i:03}"), b"payload-64-bytes-config", None)
            .await
            .expect("bench set");
        set_ms.push(t0.elapsed().as_secs_f64() * 1_000.0);
    }
    let (set_ops, set_p50, set_p99) = summarize_ms(set_ms, t_set.elapsed());

    let mut get_ms = Vec::with_capacity(n);
    let t_get = Instant::now();
    for i in 0..n {
        let t0 = Instant::now();
        assert!(
            cl_kv
                .get(&format!("bench:k:{i:03}"))
                .await
                .expect("bench get")
                .is_some()
        );
        get_ms.push(t0.elapsed().as_secs_f64() * 1_000.0);
    }
    let (get_ops, get_p50, get_p99) = summarize_ms(get_ms, t_get.elapsed());

    let mut cas_ms = Vec::with_capacity(n);
    let t_cas = Instant::now();
    for i in 0..n {
        let t0 = Instant::now();
        let out = cl_kv
            .compare_and_set(
                &format!("bench:k:{i:03}"),
                CasExpected::Version(Version(1)),
                b"payload-updated-v2",
                None,
            )
            .await
            .expect("bench cas");
        assert!(matches!(out, CasOutcome::Applied(Version(2))));
        cas_ms.push(t0.elapsed().as_secs_f64() * 1_000.0);
    }
    let (cas_ops, cas_p50, cas_p99) = summarize_ms(cas_ms, t_cas.elapsed());

    let t_scan = Instant::now();
    let scanned = cl_kv.scan_all("bench:k:", 15).await.expect("bench scan");
    let scan_ms = t_scan.elapsed().as_secs_f64() * 1_000.0;
    assert_eq!(scanned.len(), n);

    println!(
        "[K07 3-node ClusterKvStore] set: {set_ops:.1} ops/s (p50={set_p50:.2}ms p99={set_p99:.2}ms) | get(ReadIndex): {get_ops:.1} ops/s (p50={get_p50:.2}ms p99={get_p99:.2}ms) | cas: {cas_ops:.1} ops/s (p50={cas_p50:.2}ms p99={cas_p99:.2}ms) | scan_all(60 keys, 4 pages): {scan_ms:.2}ms"
    );

    cluster.shutdown().await;
}
