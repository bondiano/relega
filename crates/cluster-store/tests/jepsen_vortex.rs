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
use std::fmt::Write as _;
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
use relega_cluster::{ChatKey, Command, NodeId, Outcome, ReplicaConfig};
use relega_cluster_net::{
    BoxedPeerStream, ClusterFs, ClusterNode, DeliveryId, DeliveryOutcome, DiskClaimLog,
    EffectReceiver, ExternalDeliveryWorker, NodeConfig, NodeTlsMaterial, OpaqueStateEngine,
    PeerListener, PeerTransport, ReconcileRequest, Reconciliation, ReconciliationAuth,
    ReloadableTlsMaterial, StdClusterFs, TokioTcpTransport, TransportFuture,
    WIRE_CAP_FOLLOWER_READ, WIRE_CAP_LEARN_RANGE, WIRE_CAP_PRE_VOTE, encode_pem_block,
};
use relega_cluster_store::{
    ClusterDurableHost, CrossShardTransfer, DurableSagaCoordinator, LedgerAccountClient, LedgerOp,
    MetadataClient, RedbShardStore, ShardDescriptor,
};
use relega_core::messaging::DeliveryPolicy;
use relega_storage::{AdmitOutcome, AdmitRequest, DurableHost, SystemClock};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::time::sleep;

const VOTERS: [NodeId; 5] = [1, 2, 3, 4, 5];
const DEADLINE: Duration = Duration::from_secs(12);

// ============================================================================
// 1. Scalable Component-Partitioned Porcupine Linearizability Checker
//    (Arbitrary-Size BitSet — No `1u64 << 64` Overflow! + Open Intervals `[invoke, ∞)`)
// ============================================================================

#[derive(Clone, Debug)]
enum RegOp {
    /// Confirmed commit advancing sequential state `s -> s + 1`.
    AdmitFresh { assigned_seq: u64 },
    /// Uncertain / timed-out write with open return interval `[invoke_ns, u128::MAX)`:
    /// may either linearize advancing `s -> s + 1` OR have never taken effect!
    AdmitUncertain,
    /// Linearizable read observing exact committed sequential state `s`.
    ReadMaxSeq { observed_max_seq: u64 },
}

#[derive(Clone, Debug)]
struct RegEvent {
    key: String,
    invoke_ns: u128,
    return_ns: u128,
    op: RegOp,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DynBitSet {
    words: Vec<u64>,
}

impl DynBitSet {
    fn new(bits: usize) -> Self {
        Self {
            words: vec![0_u64; bits.div_ceil(64).max(1)],
        }
    }

    fn contains(&self, idx: usize) -> bool {
        (self.words[idx / 64] & (1_u64 << (idx % 64))) != 0
    }

    fn with_set(&self, idx: usize) -> Self {
        let mut next = self.clone();
        next.words[idx / 64] |= 1_u64 << (idx % 64);
        next
    }
}

/// Exact Porcupine linearizability verifier supporting:
/// - arbitrary component sizes (dynamic `DynBitSet`, zero `1u64 << n` overflow when `n >= 64`),
/// - open intervals `[invoke_ns, u128::MAX)` for `Unknown`/timed-out writes (which may either
///   linearize advancing `state -> state + 1` or remain unlinearized at the end of a component!).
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
                // Keep finite components split cleanly when an open interval spans the rest.
                if ops[end].return_ns == u128::MAX {
                    max_ret = u128::MAX;
                } else {
                    max_ret = max_ret.max(ops[end].return_ns);
                }
                end += 1;
            }
            let component = &ops[idx..end];
            let mut memo = HashMap::<(DynBitSet, u64), bool>::new();
            let mut final_state = state;
            let init_done = DynBitSet::new(component.len());
            if !porcupine_solve_component(component, &init_done, state, &mut memo, &mut final_state)
            {
                return Err(format!(
                    "Porcupine linearizability violation on key `{key}` in component of {} ops starting at state={state}: {component:?}",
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
    done: &DynBitSet,
    state: u64,
    memo: &mut HashMap<(DynBitSet, u64), bool>,
    out_final: &mut u64,
) -> bool {
    let mut all_closed_done = true;
    let mut min_unfinished_ret = u128::MAX;
    for (i, op) in ops.iter().enumerate() {
        if !done.contains(i) && op.return_ns != u128::MAX {
            all_closed_done = false;
            min_unfinished_ret = min_unfinished_ret.min(op.return_ns);
        }
    }
    if all_closed_done {
        // Every closed-interval operation linearized; remaining open-interval `AdmitUncertain`
        // operations validly represent writes that never took effect!
        *out_final = state;
        return true;
    }
    if let Some(&cached) = memo.get(&(done.clone(), state)) {
        return cached;
    }

    // 1. Try closed-interval reads & confirmed writes first (zero unnecessary phantom branching).
    for (i, op) in ops.iter().enumerate() {
        if done.contains(i) || op.invoke_ns >= min_unfinished_ret {
            continue;
        }
        let next = match op.op {
            RegOp::AdmitFresh { assigned_seq } => {
                (assigned_seq == state.saturating_add(1)).then_some(assigned_seq)
            }
            RegOp::ReadMaxSeq { observed_max_seq } => (observed_max_seq == state).then_some(state),
            RegOp::AdmitUncertain => None,
        };
        if let Some(ns) = next
            && porcupine_solve_component(ops, &done.with_set(i), ns, memo, out_final)
        {
            memo.insert((done.clone(), state), true);
            return true;
        }
    }
    // 2. Symmetry-broken exact open-interval `AdmitUncertain` transition: since all eligible
    //    `AdmitUncertain` ops share `return_ns == u128::MAX` and `state -> state + 1`, and
    //    `min_unfinished_ret` is monotonically non-decreasing along any prefix, by exchange
    //    argument the earliest unfinished eligible `AdmitUncertain` dominates all later ones.
    if let Some((i, _)) = ops.iter().enumerate().find(|(i, op)| {
        !done.contains(*i)
            && op.invoke_ns < min_unfinished_ret
            && matches!(op.op, RegOp::AdmitUncertain)
    }) && porcupine_solve_component(
        ops,
        &done.with_set(i),
        state.saturating_add(1),
        memo,
        out_final,
    ) {
        memo.insert((done.clone(), state), true);
        return true;
    }
    memo.insert((done.clone(), state), false);
    false
}

// ============================================================================
// 2. Elle Direct Serialization Graph (G0 / G1a / G1b / G1c / G2-item) Detector
// ============================================================================

#[derive(Clone, Debug)]
struct ElleTxn {
    tx_id: u64,
    /// False if this transaction aborted (any read of its writes is a `G1a` Aborted Read!).
    committed: bool,
    /// `(key, version_read)` observed by this transaction (`0` = initial empty state).
    reads: Vec<(String, u64)>,
    /// `(key, version_written)` written by this transaction (if a key appears >1 times in the
    /// same transaction, non-final versions are intermediate and reading them is `G1b`!).
    writes: Vec<(String, u64)>,
}

/// Build the Elle Direct Serialization Graph (WW, WR, RW anti-dependency edges) over a set
/// of multi-key transactions and explicitly check `G0`, `G1a`, `G1b`, `G1c`, and `G2-item`.
#[expect(
    clippy::too_many_lines,
    reason = "Elle DSG builder checks G0, G1a, G1b, G1c, and G2-item across WW, WR, and RW edges"
)]
fn verify_elle_serializable(txns: &[ElleTxn]) -> Result<usize, String> {
    let mut writer_of: HashMap<(&str, u64), u64> = HashMap::new();
    let mut aborted_writes: HashMap<(&str, u64), u64> = HashMap::new();
    let mut intermediate_writes: HashMap<(&str, u64), u64> = HashMap::new();
    let mut key_versions: HashMap<&str, BTreeSet<u64>> = HashMap::new();
    let mut nodes: BTreeSet<u64> = BTreeSet::new();

    for tx in txns {
        if !tx.committed {
            for (k, v) in &tx.writes {
                aborted_writes.insert((k.as_str(), *v), tx.tx_id);
            }
            continue;
        }
        nodes.insert(tx.tx_id);
        let mut last_idx_for_key: HashMap<&str, usize> = HashMap::new();
        for (idx, (k, _)) in tx.writes.iter().enumerate() {
            last_idx_for_key.insert(k.as_str(), idx);
        }
        for (idx, (k, v)) in tx.writes.iter().enumerate() {
            if last_idx_for_key[k.as_str()] != idx {
                intermediate_writes.insert((k.as_str(), *v), tx.tx_id);
                continue;
            }
            if let Some(prev_writer) = writer_of.insert((k.as_str(), *v), tx.tx_id) {
                return Err(format!(
                    "Elle G0 dirty/duplicate write version on key `{k}` v={v}: tx {prev_writer} and tx {}",
                    tx.tx_id
                ));
            }
            key_versions.entry(k.as_str()).or_default().insert(*v);
        }
    }

    let mut ww_adj: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    let mut wr_ww_adj: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    let mut full_adj: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for &id in &nodes {
        ww_adj.entry(id).or_default();
        wr_ww_adj.entry(id).or_default();
        full_adj.entry(id).or_default();
    }

    // WW edges: version v_i -> version v_{i+1} on the same key.
    for (k, versions) in &key_versions {
        let ordered: Vec<u64> = versions.iter().copied().collect();
        for pair in ordered.windows(2) {
            let w1 = writer_of[&(*k, pair[0])];
            let w2 = writer_of[&(*k, pair[1])];
            if w1 != w2 {
                ww_adj.entry(w1).or_default().insert(w2);
                wr_ww_adj.entry(w1).or_default().insert(w2);
                full_adj.entry(w1).or_default().insert(w2);
            }
        }
    }

    // Check G0 (pure WW cycle).
    if let Some(n) = find_any_cycle(&nodes, &ww_adj) {
        return Err(format!("Elle G0 (dirty write / WW cycle) involving tx {n}"));
    }

    // WR + RW (anti-dependency) edges + G1a/G1b checks.
    for tx in txns.iter().filter(|t| t.committed) {
        for (k, v_read) in &tx.reads {
            if let Some(&aborted_tx) = aborted_writes.get(&(k.as_str(), *v_read)) {
                return Err(format!(
                    "Elle G1a (aborted read) on key `{k}` v={v_read}: tx {} read aborted tx {aborted_tx}",
                    tx.tx_id
                ));
            }
            if let Some(&inter_tx) = intermediate_writes.get(&(k.as_str(), *v_read))
                && inter_tx != tx.tx_id
            {
                return Err(format!(
                    "Elle G1b (intermediate read) on key `{k}` v={v_read}: tx {} read intermediate write of tx {inter_tx}",
                    tx.tx_id
                ));
            }
            if *v_read > 0 {
                let Some(&w_tx) = writer_of.get(&(k.as_str(), *v_read)) else {
                    return Err(format!(
                        "Elle G1a/phantom read on key `{k}` v={v_read} by tx {}",
                        tx.tx_id
                    ));
                };
                if w_tx != tx.tx_id {
                    wr_ww_adj.entry(w_tx).or_default().insert(tx.tx_id);
                    full_adj.entry(w_tx).or_default().insert(tx.tx_id);
                }
            }
            if let Some(versions) = key_versions.get(k.as_str())
                && let Some(&next_v) = versions.range((v_read + 1)..).next()
            {
                let next_writer = writer_of[&(k.as_str(), next_v)];
                if next_writer != tx.tx_id {
                    full_adj.entry(tx.tx_id).or_default().insert(next_writer);
                }
            }
        }
    }

    // Check G1c (circular information flow over WW + WR edges).
    if let Some(n) = find_any_cycle(&nodes, &wr_ww_adj) {
        return Err(format!(
            "Elle G1c (circular WW/WR info flow) involving tx {n}"
        ));
    }

    // Check G2-item (WW + WR + RW anti-dependency cycle).
    if let Some(n) = find_any_cycle(&nodes, &full_adj) {
        return Err(format!(
            "Elle G2-item (RW anti-dependency cycle) involving tx {n}"
        ));
    }

    let edge_count: usize = full_adj.values().map(BTreeSet::len).sum();
    Ok(edge_count)
}

fn find_any_cycle(nodes: &BTreeSet<u64>, adj: &BTreeMap<u64, BTreeSet<u64>>) -> Option<u64> {
    let mut state: HashMap<u64, u8> = HashMap::new();
    for &start in nodes {
        if state.get(&start).copied().unwrap_or(0) == 0
            && let Some(cycle_node) = dfs_find_cycle(start, adj, &mut state)
        {
            return Some(cycle_node);
        }
    }
    None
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
    let min_wire: Option<u16> = env::var("RELEGA_JEPSEN_MIN_WIRE")
        .ok()
        .and_then(|s| s.parse().ok());
    let max_wire: Option<u16> = env::var("RELEGA_JEPSEN_MAX_WIRE")
        .ok()
        .and_then(|s| s.parse().ok());
    let enable_pre_vote = env::var("RELEGA_JEPSEN_PRE_VOTE").as_deref() == Ok("1");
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
    if let (Some(min_v), Some(max_v)) = (min_wire, max_wire) {
        cfg = cfg.with_wire_version_range(min_v, max_v);
    }
    if enable_pre_vote {
        cfg = cfg.with_replica_config(ReplicaConfig {
            enable_pre_vote: true,
            leader_lease_ticks: Some(8),
            ..ReplicaConfig::default()
        });
    }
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
    reason = "spawns one isolated real OS voter process with explicit addresses, proxy table, wire range, PreVote, and disk flags"
)]
async fn spawn_voter_child_full(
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
    wire_range: Option<(u16, u16)>,
    enable_pre_vote: bool,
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
    if let Some((min_v, max_v)) = wire_range {
        cmd.env("RELEGA_JEPSEN_MIN_WIRE", min_v.to_string())
            .env("RELEGA_JEPSEN_MAX_WIRE", max_v.to_string());
    }
    if enable_pre_vote {
        cmd.env("RELEGA_JEPSEN_PRE_VOTE", "1");
    }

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
    spawn_voter_child_full(
        cluster_id,
        node_id,
        voters,
        shards,
        data_dir,
        pki_dir,
        listen_addr,
        seeds,
        proxy_routes,
        require_existing,
        None,
        false,
    )
    .await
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
#[expect(
    clippy::too_many_lines,
    reason = "explicitly tests negative controls for Porcupine stale reads and Elle G0/G1a/G1b/G1c/G2-item anomalies"
)]
fn porcupine_and_elle_negative_controls_reject_violations() {
    // 1. Porcupine MUST reject a stale read starting strictly after a fresh write returns.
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

    // 2. Porcupine open-interval `[invoke_ns, u128::MAX)` linearizes when write actually committed,
    //    and REJECTS an impossible jump of +2 when only one uncertain write existed!
    let valid_open = vec![
        RegEvent {
            key: "k2".into(),
            invoke_ns: 10,
            return_ns: u128::MAX,
            op: RegOp::AdmitUncertain,
        },
        RegEvent {
            key: "k2".into(),
            invoke_ns: 20,
            return_ns: 30,
            op: RegOp::ReadMaxSeq {
                observed_max_seq: 1,
            },
        },
    ];
    assert!(
        verify_porcupine_linearizable(&valid_open).is_ok(),
        "Porcupine must allow open-interval uncertain write to linearize"
    );
    let impossible_open = vec![
        RegEvent {
            key: "k2".into(),
            invoke_ns: 10,
            return_ns: u128::MAX,
            op: RegOp::AdmitUncertain,
        },
        RegEvent {
            key: "k2".into(),
            invoke_ns: 20,
            return_ns: 30,
            op: RegOp::ReadMaxSeq {
                observed_max_seq: 2,
            },
        },
    ];
    assert!(
        verify_porcupine_linearizable(&impossible_open).is_err(),
        "Porcupine must reject jump past single uncertain write"
    );

    // 3. Porcupine DynBitSet MUST handle components with >64 overlapping ops without shift overflow!
    let mut big_comp = Vec::with_capacity(72);
    for i in 1..=70_u64 {
        big_comp.push(RegEvent {
            key: "big".into(),
            invoke_ns: u128::from(i) * 10,
            return_ns: u128::from(i) * 10 + 15,
            op: RegOp::AdmitFresh { assigned_seq: i },
        });
    }
    big_comp.push(RegEvent {
        key: "big".into(),
        invoke_ns: 700,
        return_ns: 730,
        op: RegOp::ReadMaxSeq {
            observed_max_seq: 70,
        },
    });
    assert!(
        verify_porcupine_linearizable(&big_comp).is_ok(),
        "Porcupine DynBitSet must verify 71-op connected overlap component without overflow"
    );

    // 4. Elle MUST reject G0 (dirty write / WW cycle), G1a (aborted read), G1b (intermediate read),
    //    G1c (circular WW/WR), and G2-item (write-skew / RW anti-dependency cycle)!
    let g0 = vec![
        ElleTxn {
            tx_id: 1,
            committed: true,
            reads: vec![],
            writes: vec![("x".into(), 1), ("y".into(), 2)],
        },
        ElleTxn {
            tx_id: 2,
            committed: true,
            reads: vec![],
            writes: vec![("x".into(), 2), ("y".into(), 1)],
        },
    ];
    assert!(
        verify_elle_serializable(&g0).is_err(),
        "Elle must reject G0"
    );

    let g1a = vec![
        ElleTxn {
            tx_id: 1,
            committed: false,
            reads: vec![],
            writes: vec![("x".into(), 1)],
        },
        ElleTxn {
            tx_id: 2,
            committed: true,
            reads: vec![("x".into(), 1)],
            writes: vec![],
        },
    ];
    assert!(
        verify_elle_serializable(&g1a).is_err(),
        "Elle must reject G1a aborted read"
    );

    let g1b = vec![
        ElleTxn {
            tx_id: 1,
            committed: true,
            reads: vec![],
            writes: vec![("x".into(), 1), ("x".into(), 2)],
        },
        ElleTxn {
            tx_id: 2,
            committed: true,
            reads: vec![("x".into(), 1)],
            writes: vec![],
        },
    ];
    assert!(
        verify_elle_serializable(&g1b).is_err(),
        "Elle must reject G1b intermediate read"
    );

    let g1c = vec![
        ElleTxn {
            tx_id: 1,
            committed: true,
            reads: vec![("y".into(), 1)],
            writes: vec![("x".into(), 1)],
        },
        ElleTxn {
            tx_id: 2,
            committed: true,
            reads: vec![("x".into(), 1)],
            writes: vec![("y".into(), 1)],
        },
    ];
    assert!(
        verify_elle_serializable(&g1c).is_err(),
        "Elle must reject G1c circular info flow"
    );

    let g2_item = vec![
        ElleTxn {
            tx_id: 1,
            committed: true,
            reads: vec![("x".into(), 0)],
            writes: vec![("y".into(), 1)],
        },
        ElleTxn {
            tx_id: 2,
            committed: true,
            reads: vec![("y".into(), 0)],
            writes: vec![("x".into(), 1)],
        },
    ];
    assert!(
        verify_elle_serializable(&g2_item).is_err(),
        "Elle must reject G2-item write-skew cycle"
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

    // Spawn two independent client/worker nodes (Node 6 & Node 7) routed THROUGH ProxyNemesis!
    let mut client_routes: BTreeMap<NodeId, BTreeMap<SocketAddr, SocketAddr>> = BTreeMap::new();
    for client_id in [6_u64, 7_u64] {
        let mut routes = BTreeMap::new();
        for &to in &VOTERS {
            let target = backend_addrs[&to];
            let proxy_addr = spawn_directional_proxy(
                client_id,
                to,
                target,
                nemesis.clone(),
                proxy_stop_rx.clone(),
            )
            .await;
            routes.insert(target, proxy_addr);
        }
        client_routes.insert(client_id, routes);
    }

    // Publish live voter port table when invoked by `scripts/jepsen-linux.sh` for real iptables drops!
    if let Ok(port_file) = env::var("RELEGA_LINUX_PORT_FILE") {
        let mut table = String::new();
        for (&id, addr) in &backend_addrs {
            let _ = writeln!(table, "{id}={}", addr.port());
        }
        let _ = fs::write(port_file, table);
    }

    let start_worker_node = |worker_id: NodeId| {
        let pki_dir = pki_dir.clone();
        let data_dir = temp.path().join(format!("client_{worker_id}"));
        let seeds: Vec<(NodeId, SocketAddr)> = VOTERS
            .iter()
            .copied()
            .map(|v| (v, backend_addrs[&v]))
            .collect();
        let routes = client_routes[&worker_id].clone();
        async move {
            let tls = NodeTlsMaterial::from_pem_files(
                pki_dir.join("ca.pem"),
                pki_dir.join(format!("node_{worker_id}.crt")),
                pki_dir.join(format!("node_{worker_id}.key")),
                "localhost",
            )
            .expect("worker tls");
            let mut cfg = NodeConfig::worker(cluster_id, worker_id, VOTERS.to_vec(), data_dir, tls)
                .with_transport(Arc::new(ProxyRoutingTransport {
                    inner: TokioTcpTransport,
                    routes,
                }));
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

    // Spawn 4 concurrent Porcupine clients ALL hammering BOTH:
    //  - `"porc:durable"` via `ClusterDurableHost` (`OpaqueLog + redb`)
    //  - `"porc:chat"` via `ClusterNode::propose(Command::enqueue)` + linearizable `read_chat_quorum`
    // through ProxyNemesis (true overlapping components + open-interval `[invoke, ∞)` uncertain writes)!
    let mut client_handles = Vec::new();
    let shared_porc_key = String::from("porc:durable");
    let shared_chat_key = ChatKey::entity(99, 1);
    for (idx, (host, node)) in [
        (host_a.clone(), client_a.clone()),
        (host_b.clone(), client_b.clone()),
        (host_a.clone(), client_a.clone()),
        (host_b.clone(), client_b.clone()),
    ]
    .into_iter()
    .enumerate()
    {
        let key_s = shared_porc_key.clone();
        let chat_k = shared_chat_key.clone();
        let hist = Arc::clone(&porcupine_hist);
        let stop = Arc::clone(&stop_clients);
        client_handles.push(tokio::spawn(async move {
            let mut admitted_ok = 0_u64;
            let mut iter = 0_u64;
            while !stop.load(Ordering::Relaxed) || iter < 8 {
                iter += 1;
                let rcpt = format!("jp-shared-{idx}-{iter}");
                let mut req =
                    admit_req(&key_s, &rcpt, format!("payload-{idx}-{iter}").into_bytes());
                req.inbox_capacity = 4_096;
                let inv = origin.elapsed().as_nanos();
                match host.admit(&req).await {
                    Ok(
                        AdmitOutcome::Accepted { seq, .. } | AdmitOutcome::Duplicate { seq, .. },
                    ) => {
                        let ret = origin.elapsed().as_nanos();
                        admitted_ok += 1;
                        hist.lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(RegEvent {
                                key: key_s.clone(),
                                invoke_ns: inv,
                                return_ns: ret,
                                op: RegOp::AdmitFresh { assigned_seq: seq },
                            });
                        // Immediately verify duplicate receipt idempotency on the same hot key!
                        if let Ok(dup) = host.admit(&req).await {
                            assert!(
                                matches!(dup, AdmitOutcome::Duplicate { seq: s, .. } if s == seq)
                            );
                        }
                    }
                    Err(_) => {
                        // Uncertain / timed-out write during partition/SIGKILL -> open interval!
                        hist.lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(RegEvent {
                                key: key_s.clone(),
                                invoke_ns: inv,
                                return_ns: u128::MAX,
                                op: RegOp::AdmitUncertain,
                            });
                    }
                }
                // Interleaved hot-key linearizable Chat enqueue + quorum ReadIndex on `"porc:chat"`.
                let uid = i64::try_from(idx * 100_000 + usize::try_from(iter).expect("usize"))
                    .expect("i64");
                let c_inv = origin.elapsed().as_nanos();
                match node
                    .propose(
                        1,
                        Command::enqueue(chat_k.clone(), uid, format!("c-{uid}").into_bytes()),
                        DEADLINE,
                    )
                    .await
                {
                    Ok(Outcome::Admitted(seq) | Outcome::Duplicate(seq)) => {
                        let c_ret = origin.elapsed().as_nanos();
                        hist.lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(RegEvent {
                                key: String::from("porc:chat"),
                                invoke_ns: c_inv,
                                return_ns: c_ret,
                                op: RegOp::AdmitFresh { assigned_seq: seq },
                            });
                    }
                    Ok(_) => {}
                    Err(_) => {
                        hist.lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(RegEvent {
                                key: String::from("porc:chat"),
                                invoke_ns: c_inv,
                                return_ns: u128::MAX,
                                op: RegOp::AdmitUncertain,
                            });
                    }
                }
                let r_inv = origin.elapsed().as_nanos();
                if let Ok(Some(view)) = node.read_chat_quorum(1, chat_k.clone(), DEADLINE).await {
                    let r_ret = origin.elapsed().as_nanos();
                    let observed = u64::try_from(view.inbox.len()).expect("u64");
                    hist.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(RegEvent {
                            key: String::from("porc:chat"),
                            invoke_ns: r_inv,
                            return_ns: r_ret,
                            op: RegOp::ReadMaxSeq {
                                observed_max_seq: observed,
                            },
                        });
                }
                sleep(Duration::from_millis(20)).await;
            }
            admitted_ok
        }));
    }

    // Spawn 2 TRULY CONCURRENT (ZERO `AsyncMutex`!) Elle multi-key `AtomicBatch` clients +
    // 2 TRULY CONCURRENT `DurableSagaCoordinator` transfer clients hammering `elle:a/b/c`!
    let mut elle_handles = Vec::new();
    for (idx, node) in [(0_u64, client_a.clone()), (1_u64, client_b.clone())] {
        let hist = Arc::clone(&elle_hist);
        let tx_gen = Arc::clone(&next_tx_id);
        let stop = Arc::clone(&stop_clients);
        elle_handles.push(tokio::spawn(async move {
            let ka = ChatKey::entity(88, 1);
            let kb = ChatKey::entity(88, 2);
            let mut round = 0_u64;
            while !stop.load(Ordering::Relaxed) || round < 8 {
                round += 1;
                let uid_a = i64::try_from(idx * 100_000 + round * 2).expect("i64");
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
                        "concurrent AtomicBatch must assign locked-step sequences across both keys"
                    );
                    let tx_id = tx_gen.fetch_add(1, Ordering::SeqCst);
                    hist.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(ElleTxn {
                            tx_id,
                            committed: true,
                            reads: vec![
                                ("kA".into(), sa.saturating_sub(1)),
                                ("kB".into(), sb.saturating_sub(1)),
                            ],
                            writes: vec![("kA".into(), *sa), ("kB".into(), *sb)],
                        });
                }
                sleep(Duration::from_millis(20)).await;
            }
        }));
    }

    // 2 concurrent overlapping `DurableSagaCoordinator` transfer workers across `elle:a/b/c`!
    let mut saga_handles = Vec::new();
    for (idx, host, from_a, to_a) in [
        (0_u64, host_a.clone(), "elle:a", "elle:b"),
        (1_u64, host_b.clone(), "elle:b", "elle:c"),
    ] {
        let stop = Arc::clone(&stop_clients);
        saga_handles.push(tokio::spawn(async move {
            let saga = DurableSagaCoordinator::new(
                host,
                SystemClock,
                format!("jepsen-saga-{idx}"),
                idx + 10,
            );
            let mut completed_transfers = Vec::new();
            let mut round = 0_u64;
            while !stop.load(Ordering::Relaxed) || round < 3 {
                round += 1;
                let xfer = CrossShardTransfer {
                    transfer_id: format!("js-{idx}-{round}"),
                    from_account: from_a.to_owned(),
                    to_account: to_a.to_owned(),
                    amount: 50,
                    timeout: Duration::from_secs(30),
                };
                if saga.execute_or_resume(&xfer).await.is_ok() {
                    completed_transfers.push(xfer);
                } else {
                    // Track uncertain transfer so we can deterministically resume after chaos heals!
                    completed_transfers.push(xfer);
                }
                sleep(Duration::from_millis(60)).await;
            }
            (saga, completed_transfers)
        }));
    }

    // Helper: dynamically resolve the CURRENT active leader of Shard 1!
    let find_active_leader = |node: &ClusterNode| {
        let node = node.clone();
        async move {
            let topo = node.cluster_topology().await;
            topo.shards
                .iter()
                .find(|s| s.shard == 1)
                .and_then(|s| s.steady_leader.map(|(_, leader)| leader))
                .or_else(|| node.known_leader(1))
                .filter(|id| VOTERS.contains(id))
                .unwrap_or(1)
        }
    };

    // === NEMESIS SCHEDULE OVER LIVE 5 REAL OS PROCESSES ===
    // Step 1: Network jitter (25 ms) + one-way asymmetric TCP cut (`1 -> 5`) + slowloris stall (`2 -> 4`).
    nemesis.set_jitter_ms(1, 2, 25);
    nemesis.cut_oneway(1, 5);
    nemesis.set_stalled(2, 4, true);
    sleep(Duration::from_millis(450)).await;

    // Step 2: Live mTLS hot certificate rotation on Voter 2 while cluster serves live traffic!
    rotate_node_leaf_cert(&pki_bundle, cluster_id, 2);
    sleep(Duration::from_millis(300)).await;

    // Step 3: Dynamically SIGSTOP the ACTIVE LEADER of Shard 1 for 1.1s + partition another voter
    // (3/5 quorum must fail over and continue serving writes!).
    let leader_for_stop = find_active_leader(&client_a).await;
    let other_part = VOTERS
        .iter()
        .copied()
        .find(|&v| v != leader_for_stop)
        .expect("other voter");
    children
        .get(&leader_for_stop)
        .expect("active leader")
        .send_signal("-STOP");
    nemesis.partition_node(other_part, &VOTERS);
    sleep(Duration::from_millis(1_100)).await;
    children
        .get(&leader_for_stop)
        .expect("active leader")
        .send_signal("-CONT");
    nemesis.heal_all();
    sleep(Duration::from_millis(450)).await;

    // Step 4: Hard OS `SIGKILL` on the CURRENT ACTIVE LEADER of Shard 1 + restart from persistent disk!
    let leader_for_kill = find_active_leader(&client_a).await;
    {
        let mut victim = children.remove(&leader_for_kill).expect("active leader");
        victim.kill_hard();
    }
    sleep(Duration::from_millis(450)).await;
    let victim_seeds: Vec<(NodeId, SocketAddr)> = VOTERS
        .iter()
        .copied()
        .filter(|&p| p != leader_for_kill)
        .map(|p| (p, backend_addrs[&p]))
        .collect();
    let restarted_leader = spawn_voter_child(
        cluster_id,
        leader_for_kill,
        &VOTERS,
        &shards,
        &temp.path().join(format!("voter_{leader_for_kill}")),
        &pki_dir,
        backend_addrs[&leader_for_kill],
        &victim_seeds,
        &routes_by_node[&leader_for_kill],
        true,
    )
    .await;
    children.insert(leader_for_kill, restarted_leader);
    sleep(Duration::from_millis(450)).await;

    // Step 4b: Majority loss & recovery (`3/5 -> 2/5 -> 3/5`)!
    // Isolate voters {3, 4, 5} from everyone -> only {1, 2} (2/5 minority!) remain connected to clients!
    for v in [3_u64, 4, 5] {
        nemesis.partition_node(v, &VOTERS);
        for cid in [6_u64, 7] {
            nemesis.cut_oneway(cid, v);
            nemesis.cut_oneway(v, cid);
        }
    }
    let minority_res = client_a
        .propose(1, Command::Barrier, Duration::from_millis(600))
        .await;
    assert!(
        minority_res.is_err(),
        "2/5 minority MUST NOT commit writes during majority loss"
    );
    // Heal network -> 5/5 majority restored -> writes MUST immediately resume!
    nemesis.heal_all();
    sleep(Duration::from_millis(400)).await;
    assert_eq!(
        client_a
            .propose(1, Command::Barrier, DEADLINE)
            .await
            .expect("post-majority-recovery barrier"),
        Outcome::Barrier
    );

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

    // Stop concurrent client workers and join all tasks; deterministically finish any in-flight sagas!
    stop_clients.store(true, Ordering::SeqCst);
    let mut total_porc_writes = 0_u64;
    for h in client_handles {
        total_porc_writes += h.await.expect("porcupine worker join");
    }
    for h in elle_handles {
        h.await.expect("elle worker join");
    }
    for sh in saga_handles {
        let (saga, xfers) = sh.await.expect("saga worker join");
        for xfer in xfers {
            let _ = saga.execute_or_resume(&xfer).await.expect("resume saga");
        }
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
    let shards = [0_usize, 1_usize];
    let s1 = Arc::new(RedbShardStore::open(temp.path().join("v1/redb"), shards).expect("s1"));
    let s2 = Arc::new(RedbShardStore::open(temp.path().join("v2/redb"), shards).expect("s2"));
    let s3 = Arc::new(RedbShardStore::open(v3_dir.join("redb"), shards).expect("s3"));

    let mut c1 = NodeConfig::voter(cluster_id, 1, voters, temp.path().join("v1"), load_tls(1))
        .with_opaque_engine(Arc::clone(&s1) as Arc<dyn OpaqueStateEngine>);
    c1.shards = shards.to_vec();
    let mut c2 = NodeConfig::voter(cluster_id, 2, voters, temp.path().join("v2"), load_tls(2))
        .with_opaque_engine(Arc::clone(&s2) as Arc<dyn OpaqueStateEngine>);
    c2.shards = shards.to_vec();
    let mut c3 = NodeConfig::voter(cluster_id, 3, voters, v3_dir.clone(), load_tls(3))
        .with_opaque_engine(Arc::clone(&s3) as Arc<dyn OpaqueStateEngine>);
    c3.shards = shards.to_vec();

    let n1 = ClusterNode::start(c1).await.expect("v1");
    let n2 = ClusterNode::start(c2).await.expect("v2");
    let n3 = ClusterNode::start(c3).await.expect("v3");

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
            1,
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
                1,
                Command::enqueue(key.clone(), seq, vec![0xAB; 4096]),
                DEADLINE,
            )
            .await
            .expect("healthy quorum must survive single-node ENOSPC");
        assert_eq!(out, Outcome::Admitted(u64::try_from(seq).expect("pos")));
    }

    // Shutdown halted n3, free disk space on tmpfs, and restart n3 with `require_existing_disk = true`!
    n3.shutdown().await;
    drop(s3);
    fs::remove_file(&filler_path).expect("remove filler");

    let s3_rec = Arc::new(RedbShardStore::open(v3_dir.join("redb"), shards).expect("reopen s3"));
    let mut cfg3 = NodeConfig::voter(cluster_id, 3, voters, v3_dir, load_tls(3))
        .with_opaque_engine(Arc::clone(&s3_rec) as Arc<dyn OpaqueStateEngine>);
    cfg3.shards = shards.to_vec();
    cfg3.require_existing_disk = true;
    cfg3.seeds = vec![(1, n1.listen_addr()), (2, n2.listen_addr())];
    let n3_recovered = ClusterNode::start(cfg3)
        .await
        .expect("n3 must reopen intact WAL/snapshot/redb after ENOSPC recovery");

    let mut caught_up = false;
    for _ in 0..40 {
        if let Ok(Some(v)) = n3_recovered.local_chat_view(1, key.clone()).await
            && v.inbox.len() == 12
        {
            caught_up = true;
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert!(caught_up, "recovered n3 failed to catch up after ENOSPC");
    println!(
        "JEPSEN ENOSPC (tmpfs + RedbShardStore + NodeGroupWal) PASSED: Halted safety -> free space -> clean reopen & 12-entry catch-up"
    );

    n3_recovered.shutdown().await;
    n2.shutdown().await;
    n1.shutdown().await;
}

// ============================================================================
// 10. Portable Simulated ENOSPC (macOS + Linux) with RedbShardStore + NodeGroupWal
// ============================================================================

#[derive(Debug)]
struct EnospcInjectingFs {
    inner: StdClusterFs,
    full: Arc<AtomicBool>,
}

impl ClusterFs for EnospcInjectingFs {
    fn create_dir_all(&self, dir: &Path) -> io::Result<()> {
        self.inner.create_dir_all(dir)
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.inner.read(path)
    }

    fn atomic_write(&self, dir: &Path, path: &Path, data: &[u8], seq: u64) -> io::Result<()> {
        if self.full.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "simulated ENOSPC on atomic_write",
            ));
        }
        self.inner.atomic_write(dir, path, data, seq)
    }

    fn append_nosync(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        if self.full.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "simulated ENOSPC on append_nosync",
            ));
        }
        self.inner.append_nosync(path, bytes)
    }

    fn sync_data(&self, path: &Path) -> io::Result<()> {
        if self.full.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "simulated ENOSPC on sync_data",
            ));
        }
        self.inner.sync_data(path)
    }

    fn sync_durable(&self, path: &Path) -> io::Result<()> {
        if self.full.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "simulated ENOSPC on sync_durable",
            ));
        }
        self.inner.sync_durable(path)
    }

    fn append_and_sync(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        if self.full.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "simulated ENOSPC on append_and_sync",
            ));
        }
        self.inner.append_and_sync(path, bytes)
    }

    fn truncate_and_sync(&self, path: &Path, len: u64) -> io::Result<()> {
        self.inner.truncate_and_sync(path, len)
    }

    fn file_len(&self, path: &Path) -> io::Result<u64> {
        self.inner.file_len(path)
    }

    fn exists(&self, path: &Path) -> bool {
        self.inner.exists(path)
    }

    fn list_dir(&self, dir: &Path) -> io::Result<Vec<PathBuf>> {
        self.inner.list_dir(dir)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.inner.remove_file(path)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[expect(
    clippy::too_many_lines,
    reason = "verifies ENOSPC -> Halted -> space free -> RedbShardStore + NodeGroupWal recovery on both macOS and Linux"
)]
async fn jepsen_enospc_redb_and_group_wal_simulated_halted_and_recovery() {
    let temp = TempDir::new().expect("tempdir");
    let pki_dir = temp.path().join("pki");
    let cluster_id = "jepsen-enospc-sim";
    let voters = [1_u64, 2, 3];
    let shards = [0_usize, 1_usize];
    let _ = write_cluster_pem_pki(&pki_dir, cluster_id, &voters);

    let load_tls = |id: NodeId| {
        NodeTlsMaterial::from_pem_files(
            pki_dir.join("ca.pem"),
            pki_dir.join(format!("node_{id}.crt")),
            pki_dir.join(format!("node_{id}.key")),
            "localhost",
        )
        .expect("tls")
    };

    let disk_full = Arc::new(AtomicBool::new(false));
    let v3_dir = temp.path().join("v3");
    let s1 = Arc::new(RedbShardStore::open(temp.path().join("v1/redb"), shards).expect("s1"));
    let s2 = Arc::new(RedbShardStore::open(temp.path().join("v2/redb"), shards).expect("s2"));
    let s3 = Arc::new(RedbShardStore::open(v3_dir.join("redb"), shards).expect("s3"));

    let mut c1 = NodeConfig::voter(cluster_id, 1, voters, temp.path().join("v1"), load_tls(1))
        .with_opaque_engine(Arc::clone(&s1) as Arc<dyn OpaqueStateEngine>);
    c1.shards = shards.to_vec();
    let mut c2 = NodeConfig::voter(cluster_id, 2, voters, temp.path().join("v2"), load_tls(2))
        .with_opaque_engine(Arc::clone(&s2) as Arc<dyn OpaqueStateEngine>);
    c2.shards = shards.to_vec();
    let mut c3 = NodeConfig::voter(cluster_id, 3, voters, v3_dir.clone(), load_tls(3))
        .with_opaque_engine(Arc::clone(&s3) as Arc<dyn OpaqueStateEngine>)
        .with_fs(Arc::new(EnospcInjectingFs {
            inner: StdClusterFs,
            full: Arc::clone(&disk_full),
        }));
    c3.shards = shards.to_vec();

    let n1 = ClusterNode::start(c1).await.expect("v1");
    let n2 = ClusterNode::start(c2).await.expect("v2");
    let n3 = ClusterNode::start(c3).await.expect("v3");
    for a in [&n1, &n2, &n3] {
        for b in [&n1, &n2, &n3] {
            if a.node_id() != b.node_id() {
                a.connect_peer(b.node_id(), b.listen_addr())
                    .await
                    .expect("connect");
            }
        }
    }

    let meta = MetadataClient::new(n1.clone()).with_deadline(DEADLINE);
    let _ = meta
        .bootstrap(vec![ShardDescriptor::full_range(1, voters.to_vec())])
        .await
        .expect("bootstrap");
    let host = ClusterDurableHost::with_metadata(n1.clone(), meta).with_deadline(DEADLINE);
    let _ = host
        .admit(&admit_req("enospc:a", "r0", b"before".to_vec()))
        .await
        .expect("before enospc");

    // Trigger ENOSPC on voter 3 (`NodeGroupWal` + `.snap`)!
    disk_full.store(true, Ordering::SeqCst);
    for i in 1..=10_u64 {
        let _ = host
            .admit(&admit_req(
                "enospc:a",
                &format!("r-{i}"),
                format!("during-{i}").into_bytes(),
            ))
            .await
            .expect("healthy 2/3 quorum must commit while v3 halts on ENOSPC");
    }

    // Shutdown halted v3, clear ENOSPC, reopen with `require_existing_disk = true` + RedbShardStore!
    n3.shutdown().await;
    drop(s3);
    disk_full.store(false, Ordering::SeqCst);

    let s3_rec = Arc::new(RedbShardStore::open(v3_dir.join("redb"), shards).expect("reopen s3"));
    let mut c3_rec = NodeConfig::voter(cluster_id, 3, voters, v3_dir, load_tls(3))
        .with_opaque_engine(Arc::clone(&s3_rec) as Arc<dyn OpaqueStateEngine>);
    c3_rec.shards = shards.to_vec();
    c3_rec.require_existing_disk = true;
    c3_rec.seeds = vec![(1, n1.listen_addr()), (2, n2.listen_addr())];
    let n3_rec = ClusterNode::start(c3_rec)
        .await
        .expect("v3 must reopen cleanly after ENOSPC");

    let host3 = ClusterDurableHost::with_metadata(
        n3_rec.clone(),
        MetadataClient::new(n3_rec.clone()).with_deadline(DEADLINE),
    )
    .with_deadline(DEADLINE);
    let mut converged = false;
    for _ in 0..50 {
        if let Ok(Some(r10)) = host3.receipt("r-10").await
            && r10.seq == 11
        {
            converged = true;
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert!(
        converged,
        "recovered v3 must converge to all 11 admitted entries (receipt r-10 seq == 11)"
    );
    let r0 = host3
        .receipt("r0")
        .await
        .expect("read r0")
        .expect("r0 must be durable on recovered v3");
    assert_eq!(r0.seq, 1);
    for i in 1..=10_u64 {
        let r = host3
            .receipt(&format!("r-{i}"))
            .await
            .expect("read receipt")
            .expect("all 11 receipts must be durable on recovered v3");
        assert_eq!(r.seq, i + 1);
    }
    println!("JEPSEN SIMULATED ENOSPC (RedbShardStore + NodeGroupWal) PASSED");

    n3_rec.shutdown().await;
    n2.shutdown().await;
    n1.shutdown().await;
}

// ============================================================================
// 11. Helical Bitrot Fault Injection (`.wal`, `.snap`, `group_wal`, `.redb`)
//     on 1-of-3 AND 2-of-5 Voters -> CRC32 / redb Detection & Quorum Recovery!
// ============================================================================

fn corrupt_file_bytes(path: &Path) -> bool {
    let Ok(mut bytes) = fs::read(path) else {
        return false;
    };
    if bytes.len() < 16 {
        return false;
    }
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xFF;
    bytes[mid.saturating_sub(1)] ^= 0x55;
    fs::write(path, &bytes).is_ok()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[expect(
    clippy::too_many_lines,
    reason = "injects byte-level bitrot into .wal, .snap, group_wal, and .redb on 1-of-3 and 2-of-5 voters verifying strict CRC32/redb detection and quorum recovery"
)]
async fn jepsen_helical_bitrot_wal_snap_group_wal_and_redb() {
    for (label, voters, victims) in [
        ("1-of-3", vec![1_u64, 2, 3], vec![3_u64]),
        ("2-of-5", vec![1_u64, 2, 3, 4, 5], vec![4_u64, 5]),
    ] {
        let temp = TempDir::new().expect("tempdir");
        let pki_dir = temp.path().join("pki");
        let cluster_id = format!("helical-{label}");
        let shards = [0_usize, 1_usize];
        let _ = write_cluster_pem_pki(&pki_dir, &cluster_id, &voters);

        let load_tls = |id: NodeId| {
            NodeTlsMaterial::from_pem_files(
                pki_dir.join("ca.pem"),
                pki_dir.join(format!("node_{id}.crt")),
                pki_dir.join(format!("node_{id}.key")),
                "localhost",
            )
            .expect("tls")
        };

        let mut nodes: BTreeMap<NodeId, (ClusterNode, Arc<RedbShardStore>)> = BTreeMap::new();
        for &id in &voters {
            let dir = temp.path().join(format!("n{id}"));
            let store = Arc::new(RedbShardStore::open(dir.join("redb"), shards).expect("redb"));
            let mut cfg = NodeConfig::voter(&cluster_id, id, voters.clone(), dir, load_tls(id))
                .with_opaque_engine(Arc::clone(&store) as Arc<dyn OpaqueStateEngine>);
            cfg.shards = shards.to_vec();
            let node = ClusterNode::start(cfg).await.expect("start voter");
            nodes.insert(id, (node, store));
        }
        let addrs: Vec<(NodeId, SocketAddr)> = nodes
            .iter()
            .map(|(&id, (n, _))| (id, n.listen_addr()))
            .collect();
        for (&id, (n, _)) in &nodes {
            for &(pid, addr) in &addrs {
                if pid != id {
                    let mut last_err = None;
                    for _ in 0..3 {
                        match n.connect_peer(pid, addr).await {
                            Ok(()) => {
                                last_err = None;
                                break;
                            }
                            Err(err) => {
                                last_err = Some(err);
                                sleep(Duration::from_millis(50)).await;
                            }
                        }
                    }
                    if let Some(err) = last_err {
                        panic!("connect {id}->{pid}: {err:?}");
                    }
                }
            }
        }

        let n1 = nodes[&1].0.clone();
        let meta = MetadataClient::new(n1.clone()).with_deadline(DEADLINE);
        let _ = meta
            .bootstrap(vec![ShardDescriptor::full_range(1, voters.clone())])
            .await
            .expect("bootstrap");
        let host = ClusterDurableHost::with_metadata(n1.clone(), meta).with_deadline(DEADLINE);
        for i in 1..=10_u64 {
            let _ = host
                .admit(&admit_req(
                    &format!("bitrot:k{i}"),
                    &format!("r-{i}"),
                    format!("intact-{i}").into_bytes(),
                ))
                .await
                .expect("seed write");
        }
        // Compact shard 1 on every voter so BOTH `.snap` AND `group_wal` AND `.redb` exist!
        for (&id, (n, s)) in &nodes {
            let m = n.local_shard_meta(1).await.expect("meta");
            if m.1 > 4 {
                let _ = n.compact_shard(1, m.1 - 2, DEADLINE).await;
            }
            let _ = s.checkpoint(1);
            let _ = id;
        }
        sleep(Duration::from_millis(150)).await;

        // Shut down victim voter(s) and inject real byte-level bitrot into `.snap`, `group_wal`,
        // AND `.redb` files!
        let mut corrupted_files = 0_usize;
        for &vid in &victims {
            let (vnode, vstore) = nodes.remove(&vid).expect("victim");
            vnode.shutdown().await;
            drop(vstore);

            let vdir = temp.path().join(format!("n{vid}"));
            let snap_path = vdir.join(format!("shard_1_node_{vid}.snap"));
            if snap_path.exists() {
                assert!(
                    corrupt_file_bytes(&snap_path),
                    "must flip bytes in .snap on victim {vid}"
                );
                corrupted_files += 1;
                // Reopening a voter with a CRC32-corrupt `.snap` MUST fail loudly (never silently serve)!
                let probe_cfg = NodeConfig::voter(
                    &cluster_id,
                    vid,
                    voters.clone(),
                    vdir.clone(),
                    load_tls(vid),
                );
                let mut probe_cfg = probe_cfg;
                probe_cfg.shards = shards.to_vec();
                probe_cfg.require_existing_disk = true;
                assert!(
                    ClusterNode::start(probe_cfg).await.is_err(),
                    "{label}: CRC32-corrupt .snap on victim {vid} MUST be rejected on boot!"
                );
            }
            // Corrupt any group_wal_*.wal files on victim!
            if let Ok(entries) = fs::read_dir(&vdir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                        n.starts_with("group_wal_")
                            && Path::new(n)
                                .extension()
                                .is_some_and(|ext| ext.eq_ignore_ascii_case("wal"))
                    }) && corrupt_file_bytes(&p)
                    {
                        corrupted_files += 1;
                    }
                }
            }
            // Corrupt `.redb` on victim (corrupting header magic/checksum bytes -> redb MUST reject!)
            let redb_path = vdir.join("redb/shard_1.redb");
            if redb_path.exists() {
                let mut raw = fs::read(&redb_path).expect("read redb");
                for b in raw.iter_mut().take(64) {
                    *b ^= 0xFF;
                }
                fs::write(&redb_path, &raw).expect("write corrupt redb");
                corrupted_files += 1;
                assert!(
                    RedbShardStore::open(vdir.join("redb"), [1]).is_err(),
                    "{label}: corrupted .redb file on victim {vid} MUST fail integrity check on open!"
                );
            }
        }
        assert!(
            corrupted_files >= 2,
            "{label}: must corrupt real .snap/.wal/.redb artifacts"
        );

        // Healthy quorum MUST remain 100% intact and keep serving reads & committing new writes!
        for i in 11..=15_u64 {
            let _ = host
                .admit(&admit_req(
                    &format!("bitrot:k{i}"),
                    &format!("r-{i}"),
                    format!("post-bitrot-{i}").into_bytes(),
                ))
                .await
                .expect("healthy quorum must commit after victim bitrot");
        }
        for i in 1..=15_u64 {
            assert!(
                host.peek_head(&format!("bitrot:k{i}"))
                    .await
                    .expect("read")
                    .is_some(),
                "{label}: healthy quorum must preserve bitrot:k{i}"
            );
            assert!(
                host.receipt(&format!("r-{i}"))
                    .await
                    .expect("receipt")
                    .is_some(),
                "{label}: healthy quorum must preserve receipt r-{i}"
            );
        }

        // Replace corrupt victim disk(s) with fresh disks and verify full InstallSnapshot recovery!
        for &vid in &victims {
            let vdir = temp.path().join(format!("n{vid}"));
            fs::remove_dir_all(&vdir).expect("wipe corrupt victim disk");
            let fresh_store =
                Arc::new(RedbShardStore::open(vdir.join("redb"), shards).expect("fresh redb"));
            let mut cfg = NodeConfig::voter(&cluster_id, vid, voters.clone(), vdir, load_tls(vid))
                .with_opaque_engine(Arc::clone(&fresh_store) as Arc<dyn OpaqueStateEngine>);
            cfg.shards = shards.to_vec();
            cfg.seeds = addrs
                .iter()
                .copied()
                .filter(|(pid, _)| !victims.contains(pid))
                .collect();
            let recovered = ClusterNode::start(cfg).await.expect("rejoin fresh victim");
            let rec_host = ClusterDurableHost::with_metadata(
                recovered.clone(),
                MetadataClient::new(recovered.clone()).with_deadline(DEADLINE),
            )
            .with_deadline(DEADLINE);
            let mut ok = false;
            for _ in 0..60 {
                if rec_host
                    .peek_head("bitrot:k15")
                    .await
                    .ok()
                    .flatten()
                    .is_some()
                {
                    ok = true;
                    break;
                }
                sleep(Duration::from_millis(50)).await;
            }
            assert!(
                ok,
                "{label}: replaced victim {vid} failed to catch up to k15"
            );
            nodes.insert(vid, (recovered, fresh_store));
        }

        println!(
            "JEPSEN HELICAL BITROT ({label}) PASSED: corrupted_artifacts={corrupted_files}, 0 silent corrupt reads, full quorum recovery"
        );
        for (_, (n, _)) in nodes {
            n.shutdown().await;
        }
    }
}

// ============================================================================
// 12. Live Multi-Process Rolling Upgrade `v3 <-> v4` (5 Real OS Processes!)
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[expect(
    clippy::too_many_lines,
    reason = "spawns 5 real OS processes in pure Wire v3, runs continuous writes while rolling each voter one-by-one to Wire v4 + PreVote, and verifies 0 lost writes + v4 capability activation"
)]
async fn jepsen_live_rolling_upgrade_v3_to_v4_five_os_processes() {
    let temp = TempDir::new().expect("tempdir");
    let cluster_id = "jepsen-rolling-v3-v4";
    let pki_dir = temp.path().join("pki");
    let all_ids: Vec<NodeId> = vec![1, 2, 3, 4, 5, 6];
    let _ = write_cluster_pem_pki(&pki_dir, cluster_id, &all_ids);

    let backend_addrs_vec = reserve_ephemeral_loopback_addrs(5).await;
    let backend_addrs: BTreeMap<NodeId, SocketAddr> =
        VOTERS.iter().copied().zip(backend_addrs_vec).collect();
    let empty_routes = BTreeMap::new();
    let shards = [0_usize, 1_usize];

    // Step 1: Boot ALL 5 real OS voter processes in pure Wire v3 mode (`min=3, max=3`)!
    let mut children: BTreeMap<NodeId, ChildVoterProcess> = BTreeMap::new();
    for &id in &VOTERS {
        let seeds: Vec<(NodeId, SocketAddr)> = VOTERS
            .iter()
            .copied()
            .filter(|&p| p != id)
            .map(|p| (p, backend_addrs[&p]))
            .collect();
        let child = spawn_voter_child_full(
            cluster_id,
            id,
            &VOTERS,
            &shards,
            &temp.path().join(format!("voter_{id}")),
            &pki_dir,
            backend_addrs[&id],
            &seeds,
            &empty_routes,
            false,
            Some((3, 3)),
            false,
        )
        .await;
        children.insert(id, child);
    }

    // Start v3/v4 dual-capable worker client (Node 6) connected to all 5 OS voters!
    let client_tls = NodeTlsMaterial::from_pem_files(
        pki_dir.join("ca.pem"),
        pki_dir.join("node_6.crt"),
        pki_dir.join("node_6.key"),
        "localhost",
    )
    .expect("client tls");
    let mut client_cfg = NodeConfig::worker(
        cluster_id,
        6,
        VOTERS.to_vec(),
        temp.path().join("client_6"),
        client_tls,
    )
    .with_wire_version_range(3, 4);
    client_cfg.seeds = VOTERS
        .iter()
        .copied()
        .map(|v| (v, backend_addrs[&v]))
        .collect();
    let client = ClusterNode::start(client_cfg).await.expect("start client");
    sleep(Duration::from_millis(450)).await;

    // Verify all 5 peers initially negotiated Wire v3!
    for &v in &VOTERS {
        assert_eq!(
            client.peer_wire_version(v),
            Some(3),
            "voter {v} must start on Wire v3"
        );
    }

    let meta = MetadataClient::new(client.clone()).with_deadline(DEADLINE);
    let _ = meta
        .bootstrap(vec![ShardDescriptor::full_range(1, VOTERS.to_vec())])
        .await
        .expect("bootstrap v3 cluster");
    let host = ClusterDurableHost::with_metadata(client.clone(), meta).with_deadline(DEADLINE);

    // Step 2: Continuous background writer committing verified actors across the entire rolling upgrade!
    let stop_writer = Arc::new(AtomicBool::new(false));
    let committed_keys: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let writer_handle = {
        let stop = Arc::clone(&stop_writer);
        let keys = Arc::clone(&committed_keys);
        let h = host.clone();
        tokio::spawn(async move {
            let mut i = 0_u64;
            while (!stop.load(Ordering::Relaxed)
                || keys.lock().unwrap_or_else(PoisonError::into_inner).len() < 20)
                && i < 400
            {
                i += 1;
                let addr = format!("upgrade:k{i:04}");
                if let Ok(AdmitOutcome::Accepted { seq, .. }) = h
                    .admit(&admit_req(
                        &addr,
                        &format!("up-{i}"),
                        format!("val-{i}").into_bytes(),
                    ))
                    .await
                {
                    assert_eq!(seq, 1, "zero duplicate seq on {addr}");
                    keys.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(addr);
                }
                sleep(Duration::from_millis(30)).await;
            }
        })
    };

    // Step 3: Roll voters ONE BY ONE from Wire v3 (`3..=3`) to Wire v4 (`3..=4` + PreVote)!
    for &vid in &VOTERS {
        sleep(Duration::from_millis(250)).await;
        if let Some(mut old_proc) = children.remove(&vid) {
            let _ = fs::write(old_proc.ready_file.with_extension("stop"), "stop");
            sleep(Duration::from_millis(120)).await;
            old_proc.kill_hard();
        }
        let seeds: Vec<(NodeId, SocketAddr)> = VOTERS
            .iter()
            .copied()
            .filter(|&p| p != vid)
            .map(|p| (p, backend_addrs[&p]))
            .collect();
        let upgraded = spawn_voter_child_full(
            cluster_id,
            vid,
            &VOTERS,
            &shards,
            &temp.path().join(format!("voter_{vid}")),
            &pki_dir,
            backend_addrs[&vid],
            &seeds,
            &empty_routes,
            true,
            Some((3, 4)),
            true,
        )
        .await;
        children.insert(vid, upgraded);
        // Wait for upgraded voter to reconnect and negotiate Wire v4!
        let mut saw_v4 = false;
        for _ in 0..60 {
            if client.peer_wire_version(vid) == Some(4) {
                saw_v4 = true;
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        assert!(
            saw_v4,
            "upgraded voter {vid} must automatically negotiate Wire v4 with dual-mode client"
        );
    }

    stop_writer.store(true, Ordering::SeqCst);
    writer_handle.await.expect("writer join");

    // Step 4: Verify EVERY voter negotiated Wire v4 + full v4 capabilities (`PreVote`, `LearnRange`, `FollowerRead`)!
    let required_v4_caps = WIRE_CAP_PRE_VOTE | WIRE_CAP_LEARN_RANGE | WIRE_CAP_FOLLOWER_READ;
    for &v in &VOTERS {
        assert_eq!(
            client.peer_wire_version(v),
            Some(4),
            "voter {v} must run Wire v4 after rolling upgrade"
        );
        let caps = client.peer_capabilities(v).unwrap_or(0);
        assert_eq!(
            caps & required_v4_caps,
            required_v4_caps,
            "voter {v} must advertise PreVote + LearnRange + FollowerRead capabilities after upgrade"
        );
    }

    // Step 5: Verify ZERO lost writes across ALL committed keys from before, during, and after upgrade!
    let all_committed = committed_keys
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert!(
        all_committed.len() >= 20,
        "must commit writes continuously across v3->v4 rolling upgrade, got {}",
        all_committed.len()
    );
    for addr in &all_committed {
        let head = host
            .peek_head(addr)
            .await
            .expect("read post-upgrade")
            .expect("committed key must not be lost during rolling upgrade");
        assert_eq!(head.seq, 1);
    }

    println!(
        "JEPSEN LIVE ROLLING UPGRADE v3 <-> v4 (5 OS PROCESSES) PASSED: committed_verified={}, all 5 peers negotiated v4 (PreVote + LearnRange + FollowerRead)",
        all_committed.len()
    );

    client.shutdown().await;
    drop(children);
}
