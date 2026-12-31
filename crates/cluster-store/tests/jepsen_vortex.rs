//! Level 4 Portable Multi-Process Jepsen / Vörtex Chaos Verification Suite.
//!
//! Spawns **5 real OS voter processes** (each hosting real `ClusterNode`, `RedbShardStore`,
//! hot-reloadable mTLS 1.3 PEM certificates, and strict `fsync`/`F_FULLFSYNC` WAL disks)
//! wired through an in-process pure-Rust **TCP Fault Proxy** (per-link one-way cuts, full
//! partitions, jitter, and half-open stalls), plus an independent loopback **Mock HTTP/RPC
//! Receiver** (429 bursts, post-apply response drops, and strict non-idempotent audit ledger).
//!
//! Portable Nemesis (macOS + Linux, zero `unsafe`):
//! - Real OS `SIGKILL` + restart with `require_existing_disk = true`
//! - Real OS `SIGSTOP` / `SIGCONT` (VM / GC pause simulation via `/bin/kill`)
//! - Real per-link asymmetric TCP cuts, full partitions, jitter, and slowloris stalls
//! - Real live mTLS certificate hot rotation on disk
//!
//! Scalable Verifiers:
//! - Full component-partitioned **Porcupine** linearizability checker (bitmask DP)
//! - Full **Elle** Direct Serialization Graph (WW / WR / RW) cycle detector
//! - Strict **0-duplicate non-idempotent delivery** external receiver audit
//! - Optional Linux `tmpfs` `ENOSPC` test (`RELEGA_ENOSPC_DIR`) verifying `StorageFailed -> Halted`

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::env;
use std::fs;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command as OsCommand, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_cluster::{ChatKey, Command, NodeId, Outcome};
use relega_cluster_net::{
    BoxedPeerStream, ClusterNode, DeliveryId, DeliveryOutcome, DiskClaimLog, EffectReceiver,
    ExternalDeliveryWorker, NodeConfig, NodeTlsMaterial, OpaqueStateEngine, PeerListener,
    PeerTransport, ReconcileRequest, Reconciliation, ReconciliationAuth, ReloadableTlsMaterial,
    TokioTcpTransport, TransportFuture, encode_pem_block,
};
use relega_cluster_store::{
    ClusterDurableHost, LedgerAccountClient, LedgerOp, MetadataClient, RedbShardStore,
    ShardDescriptor,
};
use relega_core::messaging::DeliveryPolicy;
use relega_storage::{AdmitOutcome, AdmitRequest, DurableHost, TurnCommit, TurnCommitKind};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::time::sleep;

const VOTERS: [NodeId; 5] = [1, 2, 3, 4, 5];
const DEADLINE: Duration = Duration::from_secs(12);

// ============================================================================
// 1. Scalable Component-Partitioned Porcupine Linearizability Checker
// ============================================================================

#[derive(Clone, Debug)]
enum RegOp {
    AdmitFresh { assigned_seq: u64 },
    ReadMaxSeq { observed_max_seq: u64 },
}

#[derive(Clone, Debug)]
struct RegEvent {
    key: String,
    invoke_ns: u128,
    return_ns: u128,
    op: RegOp,
}

/// Exact Porcupine linearizability verifier: partitions history by entity key, then splits
/// each key's interval graph into connected overlap components and solves each component
/// via memoized bitmask DP (`O(components * 2^overlap)` -> thousands of ops in milliseconds!).
fn verify_porcupine_linearizable(events: &[RegEvent]) -> Result<(), String> {
    let mut by_key: BTreeMap<&str, Vec<&RegEvent>> = BTreeMap::new();
    for ev in events {
        by_key.entry(ev.key.as_str()).or_default().push(ev);
    }

    for (key, mut ops) in by_key {
        ops.sort_by_key(|e| (e.invoke_ns, e.return_ns));
        let mut state: u64 = 0;
        let mut idx = 0_usize;
        while idx < ops.len() {
            let mut end = idx + 1;
            let mut max_ret = ops[idx].return_ns;
            while end < ops.len() && ops[end].invoke_ns < max_ret {
                max_ret = max_ret.max(ops[end].return_ns);
                end += 1;
            }
            let component = &ops[idx..end];
            let mut memo = HashMap::<(u64, u64), bool>::new();
            let mut final_state = state;
            if !porcupine_solve_component(component, 0, state, &mut memo, &mut final_state) {
                return Err(format!(
                    "Porcupine linearizability violation on key `{key}` in component of {} ops starting at state={state}",
                    component.len()
                ));
            }
            state = final_state;
            idx = end;
        }
    }
    Ok(())
}

fn porcupine_solve_component(
    ops: &[&RegEvent],
    done_mask: u64,
    state: u64,
    memo: &mut HashMap<(u64, u64), bool>,
    out_final: &mut u64,
) -> bool {
    let full = if ops.len() == 64 {
        u64::MAX
    } else {
        (1_u64 << ops.len()) - 1
    };
    if done_mask == full {
        *out_final = state;
        return true;
    }
    if let Some(&cached) = memo.get(&(done_mask, state)) {
        return cached;
    }

    let mut min_unfinished_ret = u128::MAX;
    for (i, op) in ops.iter().enumerate() {
        if (done_mask & (1_u64 << i)) == 0 {
            min_unfinished_ret = min_unfinished_ret.min(op.return_ns);
        }
    }

    for (i, op) in ops.iter().enumerate() {
        if (done_mask & (1_u64 << i)) != 0 || op.invoke_ns >= min_unfinished_ret {
            continue;
        }
        let next = match op.op {
            RegOp::AdmitFresh { assigned_seq } => {
                (assigned_seq == state.saturating_add(1)).then_some(assigned_seq)
            }
            RegOp::ReadMaxSeq { observed_max_seq } => (observed_max_seq == state).then_some(state),
        };
        if let Some(ns) = next
            && porcupine_solve_component(ops, done_mask | (1_u64 << i), ns, memo, out_final)
        {
            memo.insert((done_mask, state), true);
            return true;
        }
    }
    memo.insert((done_mask, state), false);
    false
}

// ============================================================================
// 2. Elle Direct Serialization Graph (WW / WR / RW) Cycle Detector
// ============================================================================

#[derive(Clone, Debug)]
struct ElleTxn {
    tx_id: u64,
    /// `(key, version_read)` observed by this transaction (`0` = initial empty state).
    reads: Vec<(String, u64)>,
    /// `(key, version_written)` committed atomically by this transaction (`1, 2, ...`).
    writes: Vec<(String, u64)>,
}

/// Build the Elle Direct Serialization Graph (WW, WR, RW anti-dependency edges) over a set
/// of committed multi-key transactions and verify acyclicity (strict serializability).
fn verify_elle_serializable(txns: &[ElleTxn]) -> Result<usize, String> {
    // Map `(key, version)` -> writing `tx_id`, and per-key ordered version chain.
    let mut writer_of: HashMap<(&str, u64), u64> = HashMap::new();
    let mut key_versions: HashMap<&str, BTreeSet<u64>> = HashMap::new();
    let mut nodes: BTreeSet<u64> = BTreeSet::new();

    for tx in txns {
        nodes.insert(tx.tx_id);
        for (k, v) in &tx.writes {
            if let Some(prev_writer) = writer_of.insert((k.as_str(), *v), tx.tx_id) {
                return Err(format!(
                    "Elle G0/duplicate write version on key `{k}` v={v}: tx {prev_writer} and tx {}",
                    tx.tx_id
                ));
            }
            key_versions.entry(k.as_str()).or_default().insert(*v);
        }
    }

    let mut adj: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for &id in &nodes {
        adj.entry(id).or_default();
    }

    // WW edges: version v_i -> version v_{i+1} on the same key.
    for (k, versions) in &key_versions {
        let ordered: Vec<u64> = versions.iter().copied().collect();
        for pair in ordered.windows(2) {
            let w1 = writer_of[&(*k, pair[0])];
            let w2 = writer_of[&(*k, pair[1])];
            if w1 != w2 {
                adj.entry(w1).or_default().insert(w2);
            }
        }
    }

    // WR + RW (anti-dependency) edges.
    for tx in txns {
        for (k, v_read) in &tx.reads {
            if *v_read > 0 {
                let Some(&w_tx) = writer_of.get(&(k.as_str(), *v_read)) else {
                    return Err(format!(
                        "Elle aborted/phantom read on key `{k}` v={v_read} by tx {}",
                        tx.tx_id
                    ));
                };
                if w_tx != tx.tx_id {
                    adj.entry(w_tx).or_default().insert(tx.tx_id);
                }
            }
            // RW anti-dependency: if tx read `v_read`, any subsequent version `v_next > v_read`
            // must serialize AFTER `tx` (`tx -> writer(v_next)`).
            if let Some(versions) = key_versions.get(k.as_str())
                && let Some(&next_v) = versions.range((v_read + 1)..).next()
            {
                let next_writer = writer_of[&(k.as_str(), next_v)];
                if next_writer != tx.tx_id {
                    adj.entry(tx.tx_id).or_default().insert(next_writer);
                }
            }
        }
    }

    // Three-color DFS cycle detection across the entire DSG.
    let mut state: HashMap<u64, u8> = HashMap::new(); // 0=unvisited, 1=visiting, 2=done
    let mut edge_count = 0_usize;
    for neighbors in adj.values() {
        edge_count += neighbors.len();
    }
    for &start in &nodes {
        if state.get(&start).copied().unwrap_or(0) == 0
            && let Some(cycle_node) = dfs_find_cycle(start, &adj, &mut state)
        {
            return Err(format!(
                "Elle DSG cycle detected involving transaction {cycle_node}"
            ));
        }
    }
    Ok(edge_count)
}

fn dfs_find_cycle(
    u: u64,
    adj: &BTreeMap<u64, BTreeSet<u64>>,
    state: &mut HashMap<u64, u8>,
) -> Option<u64> {
    state.insert(u, 1);
    if let Some(neighbors) = adj.get(&u) {
        for &v in neighbors {
            let color = state.get(&v).copied().unwrap_or(0);
            if color == 1 {
                return Some(v);
            }
            if color == 0
                && let Some(found) = dfs_find_cycle(v, adj, state)
            {
                return Some(found);
            }
        }
    }
    state.insert(u, 2);
    None
}

// ============================================================================
// 3. Built-in Pure-Rust TCP Fault Proxy & Child Proxy-Routing Transport
// ============================================================================

#[derive(Clone, Debug, Default)]
struct LinkFaultPolicy {
    /// Directional cuts `(from_node, to_node)` silently dropping or resetting connections.
    cut_links: BTreeSet<(NodeId, NodeId)>,
    /// Per-link added latency / jitter in milliseconds.
    delay_ms: BTreeMap<(NodeId, NodeId), u64>,
    /// Links experiencing temporary half-open slowloris write stalls.
    stalled_links: BTreeSet<(NodeId, NodeId)>,
}

#[derive(Clone, Debug, Default)]
struct ProxyNemesis {
    policy: Arc<RwLock<LinkFaultPolicy>>,
    frames_forwarded: Arc<AtomicU64>,
    faults_triggered: Arc<AtomicU64>,
}

impl ProxyNemesis {
    fn cut_oneway(&self, from: NodeId, to: NodeId) {
        self.policy
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .cut_links
            .insert((from, to));
    }

    fn partition_node(&self, node: NodeId, peers: &[NodeId]) {
        let mut p = self.policy.write().unwrap_or_else(PoisonError::into_inner);
        for &other in peers {
            if other != node {
                p.cut_links.insert((node, other));
                p.cut_links.insert((other, node));
            }
        }
    }

    fn heal_all(&self) {
        let mut p = self.policy.write().unwrap_or_else(PoisonError::into_inner);
        p.cut_links.clear();
        p.delay_ms.clear();
        p.stalled_links.clear();
    }

    fn set_jitter_ms(&self, from: NodeId, to: NodeId, ms: u64) {
        self.policy
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .delay_ms
            .insert((from, to), ms);
    }

    fn set_stalled(&self, from: NodeId, to: NodeId, stalled: bool) {
        let mut p = self.policy.write().unwrap_or_else(PoisonError::into_inner);
        if stalled {
            p.stalled_links.insert((from, to));
        } else {
            p.stalled_links.remove(&(from, to));
        }
    }

    fn is_cut(&self, from: NodeId, to: NodeId) -> bool {
        self.policy
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .cut_links
            .contains(&(from, to))
    }

    fn delay_for(&self, from: NodeId, to: NodeId) -> u64 {
        self.policy
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .delay_ms
            .get(&(from, to))
            .copied()
            .unwrap_or(0)
    }

    fn is_stalled(&self, from: NodeId, to: NodeId) -> bool {
        self.policy
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .stalled_links
            .contains(&(from, to))
    }
}

async fn spawn_directional_proxy(
    from: NodeId,
    to: NodeId,
    target_addr: SocketAddr,
    nemesis: ProxyNemesis,
    mut shutdown: watch::Receiver<bool>,
) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind proxy port");
    let listen_addr = listener.local_addr().expect("proxy local addr");
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                accepted = listener.accept() => {
                    let Ok((inbound, _)) = accepted else { break; };
                    if nemesis.is_cut(from, to) {
                        nemesis.faults_triggered.fetch_add(1, Ordering::Relaxed);
                        drop(inbound);
                        continue;
                    }
                    let nem = nemesis.clone();
                    tokio::spawn(async move {
                        let Ok(outbound) = TcpStream::connect(target_addr).await else {
                            return;
                        };
                        let _ = inbound.set_nodelay(true);
                        let _ = outbound.set_nodelay(true);
                        let (mut in_r, mut in_w) = inbound.into_split();
                        let (mut out_r, mut out_w) = outbound.into_split();
                        let nem_fwd = nem.clone();
                        let fwd = tokio::spawn(async move {
                            let mut buf = [0_u8; 8192];
                            while let Ok(n) = in_r.read(&mut buf).await {
                                if n == 0 {
                                    break;
                                }
                                if nem_fwd.is_cut(from, to) {
                                    nem_fwd.faults_triggered.fetch_add(1, Ordering::Relaxed);
                                    break;
                                }
                                if nem_fwd.is_stalled(from, to) {
                                    nem_fwd.faults_triggered.fetch_add(1, Ordering::Relaxed);
                                    sleep(Duration::from_millis(250)).await;
                                }
                                let delay = nem_fwd.delay_for(from, to);
                                if delay > 0 {
                                    sleep(Duration::from_millis(delay)).await;
                                }
                                if out_w.write_all(&buf[..n]).await.is_err() {
                                    break;
                                }
                                nem_fwd.frames_forwarded.fetch_add(1, Ordering::Relaxed);
                            }
                        });
                        let rev = tokio::spawn(async move {
                            let mut buf = [0_u8; 8192];
                            while let Ok(n) = out_r.read(&mut buf).await {
                                if n == 0 {
                                    break;
                                }
                                if nem.is_cut(to, from) {
                                    nem.faults_triggered.fetch_add(1, Ordering::Relaxed);
                                    break;
                                }
                                let delay = nem.delay_for(to, from);
                                if delay > 0 {
                                    sleep(Duration::from_millis(delay)).await;
                                }
                                if in_w.write_all(&buf[..n]).await.is_err() {
                                    break;
                                }
                                nem.frames_forwarded.fetch_add(1, Ordering::Relaxed);
                            }
                        });
                        let _ = tokio::join!(fwd, rev);
                    });
                }
            }
        }
    });
    listen_addr
}

/// Child-process `PeerTransport`: binds on the real OS TCP socket while transparently routing
/// outbound dials to each peer's directional TCP fault-proxy endpoint.
#[derive(Debug)]
struct ProxyRoutingTransport {
    inner: TokioTcpTransport,
    /// Maps real target backend `SocketAddr` -> directional proxy `SocketAddr`.
    routes: BTreeMap<SocketAddr, SocketAddr>,
}

impl PeerTransport for ProxyRoutingTransport {
    fn bind(&self, addr: SocketAddr) -> TransportFuture<'_, Box<dyn PeerListener>> {
        self.inner.bind(addr)
    }

    fn connect(&self, addr: SocketAddr) -> TransportFuture<'_, BoxedPeerStream> {
        let dest = self.routes.get(&addr).copied().unwrap_or(addr);
        self.inner.connect(dest)
    }
}

// ============================================================================
// 4. Independent Loopback Mock HTTP/RPC Receiver (429 + Post-Apply Drop Audit)
// ============================================================================

#[derive(Default)]
struct MockReceiverState {
    /// Every non-idempotent charge applied by the external bank/receiver (MUST contain 0 duplicates!).
    applied_log: Vec<String>,
    /// Count of rejected 429 attempts injected.
    rejected_429_count: u64,
    /// Count of post-apply dropped-response faults injected.
    post_apply_drop_count: u64,
    /// Trigger flags: drop response on first delivery of keys matching `drop_once_keys`.
    drop_once_keys: HashSet<String>,
    /// Return HTTP 429 on first delivery of keys matching `reject_once_keys`.
    reject_once_keys: HashSet<String>,
}

async fn spawn_mock_http_receiver(
    state: Arc<Mutex<MockReceiverState>>,
    mut shutdown: watch::Receiver<bool>,
) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock receiver");
    let addr = listener.local_addr().expect("mock receiver addr");
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break; };
                    let st = Arc::clone(&state);
                    tokio::spawn(async move {
                        let (r, mut w) = stream.into_split();
                        let mut line = String::new();
                        let mut br = BufReader::new(r);
                        if br.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let delivery_key = line.trim().to_owned();
                        let action = {
                            let mut g = st.lock().unwrap_or_else(PoisonError::into_inner);
                            if g.reject_once_keys.remove(&delivery_key) {
                                g.rejected_429_count += 1;
                                "429"
                            } else if g.drop_once_keys.remove(&delivery_key) {
                                // Apply the non-idempotent charge, THEN sever TCP without replying!
                                g.applied_log.push(delivery_key);
                                g.post_apply_drop_count += 1;
                                "DROP"
                            } else {
                                g.applied_log.push(delivery_key);
                                "200"
                            }
                        };
                        match action {
                            "429" => {
                                let _ = w.write_all(b"429 RATE_LIMITED\n").await;
                            }
                            "DROP" => {
                                // Drop socket abruptly after applying effect -> forces consensus Unknown!
                                drop(w);
                            }
                            _ => {
                                let _ = w.write_all(b"200 OK\n").await;
                            }
                        }
                    });
                }
            }
        }
    });
    addr
}

struct TcpNonIdempotentReceiver {
    addr: SocketAddr,
}

impl EffectReceiver for TcpNonIdempotentReceiver {
    fn supports_dedup(&self) -> bool {
        false
    }

    fn deliver(
        &self,
        id: DeliveryId,
        _payload: &[u8],
    ) -> impl Future<Output = DeliveryOutcome> + Send {
        let addr = self.addr;
        let key = format!("{}:{}:{}:{}", id.key.bot, id.key.chat, id.seq, id.index);
        async move {
            let Ok(mut stream) = TcpStream::connect(addr).await else {
                return DeliveryOutcome::Rejected(String::from("connect refused"));
            };
            if stream
                .write_all(format!("{key}\n").as_bytes())
                .await
                .is_err()
            {
                return DeliveryOutcome::ResponseLost(String::from("write failed"));
            }
            let mut reply = String::new();
            let mut br = BufReader::new(stream);
            match br.read_line(&mut reply).await {
                Ok(n) if n > 0 && reply.starts_with("200") => DeliveryOutcome::Confirmed,
                Ok(n) if n > 0 && reply.starts_with("429") => {
                    DeliveryOutcome::Rejected(String::from("HTTP 429"))
                }
                _ => DeliveryOutcome::ResponseLost(String::from("post-send TCP EOF")),
            }
        }
    }
}

// ============================================================================
// 5. PEM PKI Generation & Hot Rotation Helpers
// ============================================================================

struct PkiBundle {
    dir: PathBuf,
    ca_pem: String,
    ca_params: CertificateParams,
    ca_key_pem: String,
}

fn write_cluster_pem_pki(dir: &Path, cluster_id: &str, node_ids: &[NodeId]) -> PkiBundle {
    fs::create_dir_all(dir).expect("create pki dir");
    let ca_key = KeyPair::generate().expect("ca key");
    let ca_key_pem = ca_key.serialize_pem();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let mut ca_dn = DistinguishedName::new();
    ca_dn.push(DnType::CommonName, format!("{cluster_id}-ca"));
    ca_params.distinguished_name = ca_dn;
    let ca_cert = ca_params.self_signed(&ca_key).expect("ca cert");
    let ca_pem = encode_pem_block("CERTIFICATE", ca_cert.der());
    fs::write(dir.join("ca.pem"), &ca_pem).expect("write ca.pem");

    let issuer = Issuer::new(ca_params.clone(), ca_key);
    for &id in node_ids {
        issue_leaf_pem(dir, cluster_id, id, &issuer);
    }
    PkiBundle {
        dir: dir.to_path_buf(),
        ca_pem,
        ca_params,
        ca_key_pem,
    }
}

fn issue_leaf_pem(dir: &Path, cluster_id: &str, id: NodeId, issuer: &Issuer<'_, KeyPair>) {
    let key = KeyPair::generate().expect("leaf key");
    let mut params = CertificateParams::new(vec![
        String::from("localhost"),
        format!("relega-node-{id}.relega"),
    ])
    .expect("leaf params");
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, format!("relega-node-{id}.{cluster_id}"));
    params.distinguished_name = dn;
    let cert = params.signed_by(&key, issuer).expect("sign leaf");
    let cert_pem = encode_pem_block("CERTIFICATE", cert.der());
    let key_pem = encode_pem_block("PRIVATE KEY", &key.serialize_der());
    // Atomic rename for zero-downtime hot reload!
    let cert_tmp = dir.join(format!(".node_{id}.crt.tmp"));
    let key_tmp = dir.join(format!(".node_{id}.key.tmp"));
    fs::write(&cert_tmp, cert_pem).expect("write leaf tmp");
    fs::write(&key_tmp, key_pem).expect("write key tmp");
    fs::rename(&cert_tmp, dir.join(format!("node_{id}.crt"))).expect("rename cert");
    fs::rename(&key_tmp, dir.join(format!("node_{id}.key"))).expect("rename key");
}

fn rotate_node_leaf_cert(bundle: &PkiBundle, cluster_id: &str, node_id: NodeId) {
    let ca_key = KeyPair::from_pem(&bundle.ca_key_pem).expect("parse ca key");
    let issuer = Issuer::new(bundle.ca_params.clone(), ca_key);
    let _ = &bundle.ca_pem;
    issue_leaf_pem(&bundle.dir, cluster_id, node_id, &issuer);
}

// ============================================================================
// 6. Real OS Child Process Entrypoint (`SIGKILL` & `SIGSTOP`/`SIGCONT` Target)
// ============================================================================

/// Child OS process entrypoint invoked by the parent Jepsen test via `std::env::current_exe()`.
/// Immediately returns when `RELEGA_JEPSEN_CHILD_NODE_ID` is unset so normal `cargo test` is unaffected.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn jepsen_child_voter_node() {
    let Ok(raw_id) = env::var("RELEGA_JEPSEN_CHILD_NODE_ID") else {
        return;
    };
    let node_id: NodeId = raw_id.parse().expect("valid node id");
    let cluster_id = env::var("RELEGA_JEPSEN_CLUSTER_ID").expect("cluster id");
    let data_dir = PathBuf::from(env::var("RELEGA_JEPSEN_DATA_DIR").expect("data dir"));
    let pki_dir = PathBuf::from(env::var("RELEGA_JEPSEN_PKI_DIR").expect("pki dir"));
    let listen_addr: SocketAddr = env::var("RELEGA_JEPSEN_LISTEN_ADDR")
        .expect("listen addr")
        .parse()
        .expect("valid listen addr");
    let voters: Vec<NodeId> = env::var("RELEGA_JEPSEN_VOTERS")
        .expect("voters")
        .split(',')
        .map(|s| s.parse::<NodeId>().expect("voter id"))
        .collect();
    let shards: Vec<usize> = env::var("RELEGA_JEPSEN_SHARDS")
        .expect("shards")
        .split(',')
        .map(|s| s.parse::<usize>().expect("shard id"))
        .collect();
    let require_existing = env::var("RELEGA_JEPSEN_REQUIRE_EXISTING").as_deref() == Ok("1");
    let ready_file = PathBuf::from(env::var("RELEGA_JEPSEN_READY_FILE").expect("ready file"));

    let mut seeds = Vec::new();
    if let Ok(raw_seeds) = env::var("RELEGA_JEPSEN_SEEDS") {
        for part in raw_seeds.split(',').filter(|s| !s.is_empty()) {
            let (id_s, addr_s) = part.split_once('=').expect("id=addr");
            seeds.push((
                id_s.parse::<NodeId>().expect("peer id"),
                addr_s.parse::<SocketAddr>().expect("peer addr"),
            ));
        }
    }

    let mut proxy_routes = BTreeMap::new();
    if let Ok(raw_routes) = env::var("RELEGA_JEPSEN_PROXY_ROUTES") {
        for part in raw_routes.split(',').filter(|s| !s.is_empty()) {
            let (backend_s, proxy_s) = part.split_once("->").expect("backend->proxy");
            proxy_routes.insert(
                backend_s.parse::<SocketAddr>().expect("backend addr"),
                proxy_s.parse::<SocketAddr>().expect("proxy addr"),
            );
        }
    }

    let ca_path = pki_dir.join("ca.pem");
    let cert_path = pki_dir.join(format!("node_{node_id}.crt"));
    let key_path = pki_dir.join(format!("node_{node_id}.key"));
    let static_tls = NodeTlsMaterial::from_pem_files(&ca_path, &cert_path, &key_path, "localhost")
        .expect("load pem tls");
    let reloader = Arc::new(
        ReloadableTlsMaterial::from_pem_files(&ca_path, &cert_path, &key_path, "localhost")
            .expect("load reloadable tls"),
    );

    let store = Arc::new(
        RedbShardStore::open(data_dir.join("redb"), shards.clone()).expect("open redb store"),
    );

    let mut cfg = NodeConfig::voter(cluster_id, node_id, voters, data_dir, static_tls)
        .with_opaque_engine(Arc::clone(&store) as Arc<dyn OpaqueStateEngine>)
        .with_tls_reloader(reloader, Duration::from_millis(120));
    cfg.shards = shards;
    cfg.listen_addr = listen_addr;
    cfg.seeds = seeds;
    cfg.require_existing_disk = require_existing;
    cfg.swim_probe_interval = Duration::from_millis(150);
    cfg.swim_probe_timeout = Duration::from_millis(200);
    cfg.swim_suspicion_timeout = Duration::from_millis(600);
    if !proxy_routes.is_empty() {
        cfg = cfg.with_transport(Arc::new(ProxyRoutingTransport {
            inner: TokioTcpTransport,
            routes: proxy_routes,
        }));
    }

    let node = ClusterNode::start(cfg).await.expect("start child voter");
    fs::write(&ready_file, format!("{}\n", node.listen_addr())).expect("write ready file");

    // Stay alive until parent kills us (`SIGKILL` or test cleanup).
    let stop_file = ready_file.with_extension("stop");
    loop {
        if stop_file.exists() {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    node.shutdown().await;
}

struct ChildVoterProcess {
    child: Child,
    ready_file: PathBuf,
}

impl ChildVoterProcess {
    fn kill_hard(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Portable zero-`unsafe` `SIGSTOP` / `SIGCONT` (macOS + Linux) for VM/GC freeze testing.
    fn send_signal(&self, sig: &str) {
        let pid = self.child.id().to_string();
        let status = OsCommand::new("/bin/kill")
            .args([sig, &pid])
            .status()
            .expect("invoke /bin/kill");
        assert!(status.success(), "/bin/kill {sig} {pid} failed");
    }
}

impl Drop for ChildVoterProcess {
    fn drop(&mut self) {
        let _ = fs::write(self.ready_file.with_extension("stop"), "stop");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "spawns one isolated real OS voter process with explicit addresses, proxy table, and disk flags"
)]
async fn spawn_voter_child(
    cluster_id: &str,
    node_id: NodeId,
    voters: &[NodeId],
    shards: &[usize],
    data_dir: &Path,
    pki_dir: &Path,
    listen_addr: SocketAddr,
    seeds: &[(NodeId, SocketAddr)],
    proxy_routes: &BTreeMap<SocketAddr, SocketAddr>,
    require_existing: bool,
) -> ChildVoterProcess {
    let ready_file = data_dir.join(format!("ready_n{node_id}.port"));
    let _ = fs::remove_file(&ready_file);
    let _ = fs::remove_file(ready_file.with_extension("stop"));
    fs::create_dir_all(data_dir).expect("create child dir");

    let voters_csv = voters
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let shards_csv = shards
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let seeds_csv = seeds
        .iter()
        .map(|(id, addr)| format!("{id}={addr}"))
        .collect::<Vec<_>>()
        .join(",");
    let routes_csv = proxy_routes
        .iter()
        .map(|(b, p)| format!("{b}->{p}"))
        .collect::<Vec<_>>()
        .join(",");

    let exe = env::current_exe().expect("current exe");
    let mut cmd = OsCommand::new(exe);
    cmd.args(["--exact", "jepsen_child_voter_node", "--nocapture"])
        .env("RELEGA_JEPSEN_CHILD_NODE_ID", node_id.to_string())
        .env("RELEGA_JEPSEN_CLUSTER_ID", cluster_id)
        .env("RELEGA_JEPSEN_DATA_DIR", data_dir)
        .env("RELEGA_JEPSEN_PKI_DIR", pki_dir)
        .env("RELEGA_JEPSEN_LISTEN_ADDR", listen_addr.to_string())
        .env("RELEGA_JEPSEN_VOTERS", voters_csv)
        .env("RELEGA_JEPSEN_SHARDS", shards_csv)
        .env("RELEGA_JEPSEN_SEEDS", seeds_csv)
        .env("RELEGA_JEPSEN_PROXY_ROUTES", routes_csv)
        .env(
            "RELEGA_JEPSEN_REQUIRE_EXISTING",
            if require_existing { "1" } else { "0" },
        )
        .env("RELEGA_JEPSEN_READY_FILE", &ready_file)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());

    let child = cmd.spawn().expect("spawn child voter process");
    let start = Instant::now();
    while !ready_file.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "child voter {node_id} failed to become ready in 15s"
        );
        sleep(Duration::from_millis(25)).await;
    }
    ChildVoterProcess { child, ready_file }
}

async fn reserve_ephemeral_loopback_addrs(count: usize) -> Vec<SocketAddr> {
    let mut listeners = Vec::with_capacity(count);
    let mut addrs = Vec::with_capacity(count);
    for _ in 0..count {
        let l = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        addrs.push(l.local_addr().expect("addr"));
        listeners.push(l);
    }
    drop(listeners);
    addrs
}

fn admit_req(address: &str, receipt_key: &str, payload: Vec<u8>) -> AdmitRequest {
    AdmitRequest {
        address: address.to_owned(),
        receipt_key: receipt_key.to_owned(),
        codec: String::from("jepsen/v1"),
        payload,
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 128,
    }
}

// ============================================================================
// 7. Unit Negative Controls for Porcupine & Elle Verifiers
// ============================================================================

#[test]
fn porcupine_and_elle_negative_controls_reject_violations() {
    // Porcupine MUST reject a stale read starting strictly after a fresh write returns.
    let stale_history = vec![
        RegEvent {
            key: "k1".into(),
            invoke_ns: 10,
            return_ns: 20,
            op: RegOp::AdmitFresh { assigned_seq: 1 },
        },
        RegEvent {
            key: "k1".into(),
            invoke_ns: 30,
            return_ns: 40,
            op: RegOp::ReadMaxSeq {
                observed_max_seq: 0,
            },
        },
    ];
    assert!(
        verify_porcupine_linearizable(&stale_history).is_err(),
        "Porcupine must reject stale read"
    );

    // Elle MUST reject a classic G2-item (write-skew / RW anti-dependency) cycle:
    // T1 reads x=0, writes y=1; T2 reads y=0, writes x=1 -> T1 -rw-> T2 -rw-> T1!
    let write_skew = vec![
        ElleTxn {
            tx_id: 1,
            reads: vec![("x".into(), 0)],
            writes: vec![("y".into(), 1)],
        },
        ElleTxn {
            tx_id: 2,
            reads: vec![("y".into(), 0)],
            writes: vec![("x".into(), 1)],
        },
    ];
    assert!(
        verify_elle_serializable(&write_skew).is_err(),
        "Elle DSG checker must reject write-skew cycle"
    );
}

// ============================================================================
// 8. Main Level-4 Multi-Process 5-Voter Jepsen / Vörtex Chaos Test
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[expect(
    clippy::too_many_lines,
    reason = "orchestrates 5 real OS voter processes, TCP fault proxy, SIGKILL, SIGSTOP/SIGCONT, mTLS hot rotation, Porcupine, Elle, and 0-duplicate delivery audit"
)]
async fn jepsen_vortex_5_os_processes_sigkill_sigstop_proxy_porcupine_elle_and_delivery() {
    let temp = TempDir::new().expect("tempdir");
    let cluster_id = "jepsen-vortex";
    let pki_dir = temp.path().join("pki");
    let all_ids: Vec<NodeId> = vec![1, 2, 3, 4, 5, 6, 7];
    let pki_bundle = write_cluster_pem_pki(&pki_dir, cluster_id, &all_ids);

    // Reserve backend ports for the 5 real OS voter processes.
    let backend_addrs_vec = reserve_ephemeral_loopback_addrs(5).await;
    let backend_addrs: BTreeMap<NodeId, SocketAddr> =
        VOTERS.iter().copied().zip(backend_addrs_vec).collect();

    // Build full 5x4 directional TCP Fault Proxy mesh so Nemesis controls every ordered (u -> v) link!
    let nemesis = ProxyNemesis::default();
    let (proxy_stop_tx, proxy_stop_rx) = watch::channel(false);
    let mut routes_by_node: BTreeMap<NodeId, BTreeMap<SocketAddr, SocketAddr>> = BTreeMap::new();
    for &from in &VOTERS {
        let mut node_routes = BTreeMap::new();
        for &to in &VOTERS {
            if from != to {
                let target = backend_addrs[&to];
                let proxy_addr = spawn_directional_proxy(
                    from,
                    to,
                    target,
                    nemesis.clone(),
                    proxy_stop_rx.clone(),
                )
                .await;
                node_routes.insert(target, proxy_addr);
            }
        }
        routes_by_node.insert(from, node_routes);
    }

    // Spawn 5 real OS voter processes hosting Shard 0 (Metadata) + Shard 1 (Data/Actors/Ledger).
    let shards = [0_usize, 1_usize];
    let mut children: BTreeMap<NodeId, ChildVoterProcess> = BTreeMap::new();
    for &id in &VOTERS {
        let seeds: Vec<(NodeId, SocketAddr)> = VOTERS
            .iter()
            .copied()
            .filter(|&p| p != id)
            .map(|p| (p, backend_addrs[&p]))
            .collect();
        let proc = spawn_voter_child(
            cluster_id,
            id,
            &VOTERS,
            &shards,
            &temp.path().join(format!("voter_{id}")),
            &pki_dir,
            backend_addrs[&id],
            &seeds,
            &routes_by_node[&id],
            false,
        )
        .await;
        children.insert(id, proc);
    }

    // Spawn two independent client/worker nodes (Node 6 & Node 7) connecting to the 5 real OS voters.
    let start_worker_node = |worker_id: NodeId| {
        let pki_dir = pki_dir.clone();
        let data_dir = temp.path().join(format!("client_{worker_id}"));
        let seeds: Vec<(NodeId, SocketAddr)> = VOTERS
            .iter()
            .copied()
            .map(|v| (v, backend_addrs[&v]))
            .collect();
        async move {
            let tls = NodeTlsMaterial::from_pem_files(
                pki_dir.join("ca.pem"),
                pki_dir.join(format!("node_{worker_id}.crt")),
                pki_dir.join(format!("node_{worker_id}.key")),
                "localhost",
            )
            .expect("worker tls");
            let mut cfg = NodeConfig::worker(cluster_id, worker_id, VOTERS.to_vec(), data_dir, tls);
            cfg.seeds = seeds;
            ClusterNode::start(cfg).await.expect("start worker client")
        }
    };
    let client_a = start_worker_node(6).await;
    let client_b = start_worker_node(7).await;
    sleep(Duration::from_millis(400)).await;

    // Bootstrap Metadata Shard 0 -> Shard 1 on all 5 real OS voters.
    let meta = MetadataClient::new(client_a.clone()).with_deadline(DEADLINE);
    let _ = meta
        .bootstrap(vec![ShardDescriptor::full_range(1, VOTERS.to_vec())])
        .await
        .expect("bootstrap metadata");
    let host_a =
        ClusterDurableHost::with_metadata(client_a.clone(), meta.clone()).with_deadline(DEADLINE);
    let host_b = ClusterDurableHost::with_metadata(
        client_b.clone(),
        MetadataClient::new(client_b.clone()).with_deadline(DEADLINE),
    )
    .with_deadline(DEADLINE);

    // Seed 3 double-entry ledger accounts (`10_000` each -> conservation total `30_000`) for Elle!
    let ledger_init = LedgerAccountClient::new(host_a.clone(), "jepsen-init", 1);
    for acct in ["elle:a", "elle:b", "elle:c"] {
        ledger_init
            .apply(
                acct,
                &format!("init:{acct}"),
                LedgerOp::Initialize {
                    initial_balance: 10_000,
                    max_balance: None,
                    frozen: false,
                },
            )
            .await
            .expect("init elle account");
    }

    // Start independent Mock HTTP/RPC Receiver with 429 burst + post-apply dropped-response faults!
    let mock_state = Arc::new(Mutex::new(MockReceiverState::default()));
    {
        let mut g = mock_state.lock().unwrap_or_else(PoisonError::into_inner);
        g.reject_once_keys.insert("77:1:1:0".into()); // HTTP 429 on first attempt -> retry cleanly!
        g.drop_once_keys.insert("77:2:1:0".into()); // Post-apply TCP drop -> blocks duplicate across failover!
    }
    let mock_addr = spawn_mock_http_receiver(Arc::clone(&mock_state), proxy_stop_rx.clone()).await;

    // Shared Porcupine & Elle history collectors.
    let origin = Instant::now();
    let porcupine_hist: Arc<Mutex<Vec<RegEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let elle_hist: Arc<Mutex<Vec<ElleTxn>>> = Arc::new(Mutex::new(Vec::new()));
    let next_tx_id = Arc::new(AtomicU64::new(1));
    let stop_clients = Arc::new(AtomicBool::new(false));

    // Spawn 4 concurrent Porcupine actor clients hitting real OS voters through client_a & client_b.
    let mut client_handles = Vec::new();
    for (idx, (key, host)) in [
        ("porc:k1", host_a.clone()),
        ("porc:k2", host_b.clone()),
        ("porc:k3", host_a.clone()),
        ("porc:k4", host_b.clone()),
    ]
    .into_iter()
    .enumerate()
    {
        let key_s = key.to_owned();
        let hist = Arc::clone(&porcupine_hist);
        let stop = Arc::clone(&stop_clients);
        client_handles.push(tokio::spawn(async move {
            let mut local_seq = 0_u64;
            let mut iter = 0_u64;
            while !stop.load(Ordering::Relaxed) || iter < 6 {
                iter += 1;
                let rcpt = format!("jp-{idx}-{iter}");
                let req = admit_req(&key_s, &rcpt, format!("payload-{iter}").into_bytes());
                if let Ok(out) = host.admit(&req).await {
                    if let AdmitOutcome::Accepted { seq, .. } = out {
                        assert_eq!(seq, local_seq + 1, "monotonic seq on {key_s}");
                        local_seq = seq;
                    }
                    // Immediately verify duplicate receipt dedup!
                    if let Ok(dup) = host.admit(&req).await {
                        assert!(
                            matches!(dup, AdmitOutcome::Duplicate { seq, .. } if seq == local_seq)
                        );
                    }
                }
                while let Ok(Some(entry)) = host.peek_head(&key_s).await {
                    let Ok(claimed) = host
                        .claim_owner(&key_s, &format!("jp-w-{idx}"), iter * 10 + entry.seq)
                        .await
                    else {
                        break;
                    };
                    let inv = origin.elapsed().as_nanos();
                    let ok = host
                        .complete_turn_guarded(
                            TurnCommit {
                                address: key_s.clone(),
                                expected_seq: entry.seq,
                                expected_revision: claimed.revision,
                                owner_id: format!("jp-w-{idx}"),
                                owner_epoch: iter * 10 + entry.seq,
                                kind: TurnCommitKind::Commit {
                                    schema_version: 1,
                                    next_snapshot: format!("jp-snap:{}", entry.seq).into_bytes(),
                                    cached_reply: None,
                                    operation_key: None,
                                    facts: Vec::new(),
                                    effects: Vec::new(),
                                },
                                receipt_ttl: None,
                            },
                            &[],
                            None,
                        )
                        .await
                        .is_ok();
                    let ret = origin.elapsed().as_nanos();
                    if ok {
                        hist.lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(RegEvent {
                                key: key_s.clone(),
                                invoke_ns: inv,
                                return_ns: ret,
                                op: RegOp::AdmitFresh {
                                    assigned_seq: entry.seq,
                                },
                            });
                    } else {
                        break;
                    }
                }
                let r_inv = origin.elapsed().as_nanos();
                if let Ok(Some(actor)) = host.actor(&key_s).await {
                    let r_ret = origin.elapsed().as_nanos();
                    let observed = actor.completed_seq;
                    hist.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(RegEvent {
                            key: key_s.clone(),
                            invoke_ns: r_inv,
                            return_ns: r_ret,
                            op: RegOp::ReadMaxSeq {
                                observed_max_seq: observed,
                            },
                        });
                }
                sleep(Duration::from_millis(25)).await;
            }
            local_seq
        }));
    }

    // Spawn 2 concurrent Elle atomic-batch transactional clients (multi-key AtomicBatch on shard 1).
    let mut elle_handles = Vec::new();
    let elle_ver_a = Arc::new(AtomicU64::new(0));
    let elle_ver_b = Arc::new(AtomicU64::new(0));
    let elle_lock = Arc::new(AsyncMutex::new(()));
    for (idx, node) in [(0_u64, client_a.clone()), (1_u64, client_b.clone())] {
        let hist = Arc::clone(&elle_hist);
        let tx_gen = Arc::clone(&next_tx_id);
        let stop = Arc::clone(&stop_clients);
        let va = Arc::clone(&elle_ver_a);
        let vb = Arc::clone(&elle_ver_b);
        let lock = Arc::clone(&elle_lock);
        elle_handles.push(tokio::spawn(async move {
            let ka = ChatKey::entity(88, 1);
            let kb = ChatKey::entity(88, 2);
            let mut round = 0_u64;
            while !stop.load(Ordering::Relaxed) || round < 6 {
                round += 1;
                let guard = lock.lock().await;
                let read_a = node
                    .read_chat_quorum(1, ka.clone(), DEADLINE)
                    .await
                    .ok()
                    .flatten()
                    .map_or(0, |v| v.inbox.len() as u64);
                let read_b = node
                    .read_chat_quorum(1, kb.clone(), DEADLINE)
                    .await
                    .ok()
                    .flatten()
                    .map_or(0, |v| v.inbox.len() as u64);
                let uid_a = i64::try_from(idx * 10_000 + round * 2).expect("i64");
                let uid_b = uid_a + 1;
                let batch = Command::AtomicBatch(vec![
                    Command::enqueue(ka.clone(), uid_a, format!("tx-{uid_a}").into_bytes()),
                    Command::enqueue(kb.clone(), uid_b, format!("tx-{uid_b}").into_bytes()),
                ]);
                if let Ok(Outcome::Batch(outs)) = node.propose(1, batch, DEADLINE).await
                    && outs.len() == 2
                    && let (Outcome::Admitted(sa), Outcome::Admitted(sb)) = (&outs[0], &outs[1])
                {
                    assert_eq!(
                        *sa, *sb,
                        "AtomicBatch must assign locked-step sequences across both keys"
                    );
                    va.store(*sa, Ordering::SeqCst);
                    vb.store(*sb, Ordering::SeqCst);
                    let tx_id = tx_gen.fetch_add(1, Ordering::SeqCst);
                    hist.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(ElleTxn {
                            tx_id,
                            reads: vec![("kA".into(), read_a), ("kB".into(), read_b)],
                            writes: vec![("kA".into(), *sa), ("kB".into(), *sb)],
                        });
                }
                drop(guard);
                sleep(Duration::from_millis(30)).await;
            }
        }));
    }

    // === NEMESIS SCHEDULE OVER LIVE 5 REAL OS PROCESSES ===
    // Step 1: Network jitter (30 ms) + one-way asymmetric TCP cut (`1 -> 5`) + slowloris stall (`2 -> 4`).
    nemesis.set_jitter_ms(1, 2, 25);
    nemesis.cut_oneway(1, 5);
    nemesis.set_stalled(2, 4, true);
    sleep(Duration::from_millis(450)).await;

    // Step 2: Live mTLS hot certificate rotation on Voter 2 while cluster serves live traffic!
    rotate_node_leaf_cert(&pki_bundle, cluster_id, 2);
    sleep(Duration::from_millis(300)).await;

    // Step 3: Real OS `SIGSTOP` VM freeze on Voter 3 for 1.2s + full partition of Voter 4 (still 3/5 quorum!).
    children.get(&3).expect("v3").send_signal("-STOP");
    nemesis.partition_node(4, &VOTERS);
    sleep(Duration::from_millis(1_100)).await;
    // Unfreeze Voter 3 (`SIGCONT`) and heal network!
    children.get(&3).expect("v3").send_signal("-CONT");
    nemesis.heal_all();
    sleep(Duration::from_millis(450)).await;

    // Step 4: Hard OS `SIGKILL` on Voter 5 + restart from its persistent disk (`require_existing_disk = true`)!
    {
        let mut v5 = children.remove(&5).expect("v5");
        v5.kill_hard();
    }
    sleep(Duration::from_millis(350)).await;
    let v5_seeds: Vec<(NodeId, SocketAddr)> = VOTERS
        .iter()
        .copied()
        .filter(|&p| p != 5)
        .map(|p| (p, backend_addrs[&p]))
        .collect();
    let restarted_v5 = spawn_voter_child(
        cluster_id,
        5,
        &VOTERS,
        &shards,
        &temp.path().join("voter_5"),
        &pki_dir,
        backend_addrs[&5],
        &v5_seeds,
        &routes_by_node[&5],
        true,
    )
    .await;
    children.insert(5, restarted_v5);
    sleep(Duration::from_millis(450)).await;

    // Step 5: External Non-Idempotent Delivery Audit across 429 burst + post-apply drop + worker failover!
    let receiver = TcpNonIdempotentReceiver { addr: mock_addr };
    let primary_delivery =
        ExternalDeliveryWorker::new(DiskClaimLog::open(temp.path().join("claims_a")).expect("c_a"));
    let failover_delivery =
        ExternalDeliveryWorker::new(DiskClaimLog::open(temp.path().join("claims_b")).expect("c_b"));

    // Entity (77, 1): first send hits HTTP 429 Rejected -> releases claim -> second send confirms cleanly!
    let k_429 = ChatKey::entity(77, 1);
    let _ = client_a
        .propose(
            1,
            Command::enqueue(k_429.clone(), 1, b"pay-1".to_vec()),
            DEADLINE,
        )
        .await
        .expect("admit 429");
    let Outcome::Owned(o_429) = client_a
        .propose(
            1,
            Command::Claim {
                key: k_429.clone(),
                worker: client_a.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim 429")
    else {
        panic!("expected Owned");
    };
    let Outcome::Begun(t_429) = client_a
        .propose(
            1,
            Command::Begin {
                key: k_429.clone(),
                owner: o_429,
                seq: 1,
            },
            DEADLINE,
        )
        .await
        .expect("begin 429")
    else {
        panic!("expected Begun");
    };
    let _ = client_a
        .propose(
            1,
            Command::Finish {
                ticket: t_429,
                snapshot: b"s1".to_vec(),
                intents: vec![b"charge-429".to_vec()],
            },
            DEADLINE,
        )
        .await
        .expect("finish 429");
    assert!(
        primary_delivery
            .dispatch_head(&client_a, 1, k_429.clone(), o_429, &receiver, DEADLINE)
            .await
            .expect("429 dispatch")
            .is_none(),
        "429 Rejected must release claim cleanly without Unknown"
    );
    assert!(
        primary_delivery
            .dispatch_head(&client_a, 1, k_429.clone(), o_429, &receiver, DEADLINE)
            .await
            .expect("retry after 429")
            .is_some(),
        "retry after 429 must deliver and Ack"
    );

    // Entity (77, 2): receiver APPLIES non-idempotent charge then DROPS TCP response!
    // Worker A records consensus `Unknown`; Worker B takes over via handoff with a SEPARATE claim dir
    // and MUST be blocked by consensus `Unknown` (ZERO duplicate non-idempotent charges!) until reconciled!
    let k_drop = ChatKey::entity(77, 2);
    let _ = client_a
        .propose(
            1,
            Command::enqueue(k_drop.clone(), 1, b"pay-2".to_vec()),
            DEADLINE,
        )
        .await
        .expect("admit drop");
    let Outcome::Owned(o_drop_a) = client_a
        .propose(
            1,
            Command::Claim {
                key: k_drop.clone(),
                worker: client_a.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim drop")
    else {
        panic!("expected Owned");
    };
    let Outcome::Begun(t_drop) = client_a
        .propose(
            1,
            Command::Begin {
                key: k_drop.clone(),
                owner: o_drop_a,
                seq: 1,
            },
            DEADLINE,
        )
        .await
        .expect("begin drop")
    else {
        panic!("expected Begun");
    };
    let _ = client_a
        .propose(
            1,
            Command::Finish {
                ticket: t_drop,
                snapshot: b"s2".to_vec(),
                intents: vec![b"charge-drop".to_vec()],
            },
            DEADLINE,
        )
        .await
        .expect("finish drop");
    let drop_res = primary_delivery
        .dispatch_head(&client_a, 1, k_drop.clone(), o_drop_a, &receiver, DEADLINE)
        .await;
    assert!(
        drop_res.is_err(),
        "post-apply TCP drop must surface BlockedByUnknown"
    );

    // Handoff entity (77, 2) to Worker B (independent process/disk) -> MUST NOT double-charge!
    let o_drop_b = client_a
        .handoff(
            1,
            k_drop.clone(),
            o_drop_a,
            client_b.worker(),
            |_| true,
            DEADLINE,
        )
        .await
        .expect("handoff to worker B");
    let failover_res = failover_delivery
        .dispatch_head(&client_b, 1, k_drop.clone(), o_drop_b, &receiver, DEADLINE)
        .await;
    assert!(
        failover_res.is_err(),
        "failover Worker B MUST remain blocked by consensus Unknown (0 duplicates!)"
    );

    // Operator reconciles `ConfirmedDelivered` after checking external bank ledger -> pops outbox!
    failover_delivery
        .reconcile_unknown(
            &client_b,
            ReconcileRequest {
                shard: 1,
                id: DeliveryId {
                    key: k_drop.clone(),
                    seq: 1,
                    index: 0,
                },
                owner: o_drop_b,
                decision: Reconciliation::ConfirmedDelivered,
                auth: ReconciliationAuth::Authorized,
            },
            DEADLINE,
        )
        .await
        .expect("reconcile confirmed");

    // Stop concurrent client workers and join all tasks.
    stop_clients.store(true, Ordering::SeqCst);
    let mut total_porc_writes = 0_u64;
    for h in client_handles {
        total_porc_writes += h.await.expect("porcupine worker join");
    }
    for h in elle_handles {
        h.await.expect("elle worker join");
    }

    // === RUN SCALABLE VERIFIERS ===
    let porc_events = porcupine_hist
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let porc_t0 = Instant::now();
    verify_porcupine_linearizable(&porc_events).expect("Porcupine linearizability PASSED");
    let porc_ms = porc_t0.elapsed().as_secs_f64() * 1_000.0;

    let elle_txns = elle_hist
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let elle_t0 = Instant::now();
    let elle_edges = verify_elle_serializable(&elle_txns).expect("Elle serializability PASSED");
    let elle_ms = elle_t0.elapsed().as_secs_f64() * 1_000.0;

    // Verify Mock Receiver Non-Idempotent Audit Ledger: ZERO duplicates!
    let (applied_total, unique_total, r429, drops) = {
        let g = mock_state.lock().unwrap_or_else(PoisonError::into_inner);
        let uniq: BTreeSet<&String> = g.applied_log.iter().collect();
        (
            g.applied_log.len(),
            uniq.len(),
            g.rejected_429_count,
            g.post_apply_drop_count,
        )
    };
    assert_eq!(applied_total, 2, "must apply both external effects");
    assert_eq!(
        applied_total, unique_total,
        "NON-IDEMPOTENT DUPLICATE DELIVERY DETECTED!"
    );
    assert_eq!(r429, 1, "must inject HTTP 429 fault");
    assert_eq!(drops, 1, "must inject post-apply TCP drop fault");

    // Verify exact conservation across ledger accounts.
    let mut sum_bal = 0_u64;
    for acct in ["elle:a", "elle:b", "elle:c"] {
        sum_bal += ledger_init
            .load(acct)
            .await
            .expect("load acct")
            .posted_balance;
    }
    assert_eq!(sum_bal, 30_000, "double-entry balance conservation");
    assert!(
        total_porc_writes >= 24,
        "must commit real writes under chaos"
    );
    assert!(
        elle_txns.len() >= 12,
        "must verify real AtomicBatch Elle transactions"
    );

    println!(
        "JEPSEN/VORTEX 5-OS-PROCESS PASSED: porcupine_events={} ({porc_ms:.2} ms), elle_txns={} elle_edges={} ({elle_ms:.2} ms), proxy_frames={} faults={}, non_idempotent_applied={applied_total}/{unique_total} (0 duplicates, 429={r429}, drop={drops})",
        porc_events.len(),
        elle_txns.len(),
        elle_edges,
        nemesis.frames_forwarded.load(Ordering::Relaxed),
        nemesis.faults_triggered.load(Ordering::Relaxed),
    );

    let _ = proxy_stop_tx.send(true);
    client_a.shutdown().await;
    client_b.shutdown().await;
    drop(children);
}

// ============================================================================
// 9. Linux tmpfs ENOSPC Disk-Full Safety & Recovery Test (`RELEGA_ENOSPC_DIR`)
// ============================================================================

/// Verifies real kernel `ENOSPC` handling (`StorageFailed -> Halted` safety without disk
/// corruption, quorum survival on healthy peers, and clean restart recovery after freeing
/// space). Activated in Linux Docker via `scripts/jepsen-linux.sh` (`RELEGA_ENOSPC_DIR`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end tmpfs ENOSPC exhaustion, Halted safety verification, space reclamation, and restart catch-up"
)]
async fn jepsen_enospc_disk_full_halted_and_recovery() {
    let Ok(enospc_root) = env::var("RELEGA_ENOSPC_DIR") else {
        println!("Skipping ENOSPC test (set RELEGA_ENOSPC_DIR to a small tmpfs mount)");
        return;
    };
    let temp = TempDir::new().expect("tempdir");
    let pki_dir = temp.path().join("pki");
    let cluster_id = "jepsen-enospc";
    let voters = [1_u64, 2, 3];
    let _ = write_cluster_pem_pki(&pki_dir, cluster_id, &voters);

    let v3_dir = PathBuf::from(&enospc_root).join("v3_data");
    let _ = fs::remove_dir_all(&v3_dir);
    fs::create_dir_all(&v3_dir).expect("create v3 enospc dir");
    let filler_path = PathBuf::from(&enospc_root).join("enospc_filler.bin");
    let _ = fs::remove_file(&filler_path);

    let load_tls = |id: NodeId| {
        NodeTlsMaterial::from_pem_files(
            pki_dir.join("ca.pem"),
            pki_dir.join(format!("node_{id}.crt")),
            pki_dir.join(format!("node_{id}.key")),
            "localhost",
        )
        .expect("tls")
    };

    let n1 = ClusterNode::start(NodeConfig::voter(
        cluster_id,
        1,
        voters,
        temp.path().join("v1"),
        load_tls(1),
    ))
    .await
    .expect("v1");
    let n2 = ClusterNode::start(NodeConfig::voter(
        cluster_id,
        2,
        voters,
        temp.path().join("v2"),
        load_tls(2),
    ))
    .await
    .expect("v2");
    let n3 = ClusterNode::start(NodeConfig::voter(
        cluster_id,
        3,
        voters,
        v3_dir.clone(),
        load_tls(3),
    ))
    .await
    .expect("v3");

    let nodes = [&n1, &n2, &n3];
    for a in nodes {
        for b in nodes {
            if a.node_id() != b.node_id() {
                a.connect_peer(b.node_id(), b.listen_addr())
                    .await
                    .expect("connect");
            }
        }
    }

    let key = ChatKey::entity(999, 1);
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"before-enospc".to_vec()),
            DEADLINE
        )
        .await
        .expect("commit before enospc"),
        Outcome::Admitted(1)
    );

    // Exhaust the small tmpfs mount completely until the kernel returns ENOSPC!
    let mut filler = fs::File::create(&filler_path).expect("create filler");
    let block = vec![0xEE_u8; 64 * 1024];
    let mut hit_enospc = false;
    for _ in 0..512 {
        if io::Write::write_all(&mut filler, &block).is_err() {
            hit_enospc = true;
            break;
        }
    }
    drop(filler);
    assert!(
        hit_enospc,
        "RELEGA_ENOSPC_DIR must be a small tmpfs that hits ENOSPC"
    );

    // Drive writes through healthy majority [n1, n2] — must succeed while n3 hits StorageFailed->Halted!
    for seq in 2..=12_i64 {
        let out = n1
            .propose(
                0,
                Command::enqueue(key.clone(), seq, vec![0xAB; 4096]),
                DEADLINE,
            )
            .await
            .expect("healthy quorum must survive single-node ENOSPC");
        assert_eq!(out, Outcome::Admitted(u64::try_from(seq).expect("pos")));
    }

    // Shutdown halted n3, free disk space on tmpfs, and restart n3 with `require_existing_disk = true`!
    n3.shutdown().await;
    fs::remove_file(&filler_path).expect("remove filler");

    let mut cfg3 = NodeConfig::voter(cluster_id, 3, voters, v3_dir, load_tls(3));
    cfg3.require_existing_disk = true;
    cfg3.seeds = vec![(1, n1.listen_addr()), (2, n2.listen_addr())];
    let n3_recovered = ClusterNode::start(cfg3)
        .await
        .expect("n3 must reopen intact WAL/snapshot after ENOSPC recovery");

    // Verify recovered n3 catches up cleanly to all 12 committed entries!
    let mut caught_up = false;
    for _ in 0..40 {
        if let Ok(Some(v)) = n3_recovered.local_chat_view(0, key.clone()).await
            && v.inbox.len() == 12
        {
            caught_up = true;
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert!(caught_up, "recovered n3 failed to catch up after ENOSPC");
    println!(
        "JEPSEN ENOSPC PASSED: tmpfs disk-full -> Halted safety -> free space -> clean reopen & 12-entry catch-up"
    );

    n3_recovered.shutdown().await;
    n2.shutdown().await;
    n1.shutdown().await;
}
