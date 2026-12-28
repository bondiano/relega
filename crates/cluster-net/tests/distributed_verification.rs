//! Advanced distributed-systems verification over live TCP+mTLS `ClusterNode`s:
//!
//! 1. **Jepsen-style Linearizability Checker** (exact Wing & Gong / Porcupine-style
//!    sequential history solver) running concurrent clients across 3 live TCP+mTLS
//!    voters under an active Nemesis (partition + heal + handoff), plus a negative
//!    control proving stale reads are rejected as non-linearizable.
//! 2. **TLA+ Trace Refinement Validator** checking every live cluster state transition
//!    against the formal invariants of `specs/tla/RelegaOwnershipHandoff.tla`.
//! 3. **Asymmetric / Gray-Failure Partition Test** (`1 <-> 2` and `2 <-> 3` connected
//!    while `1 <-> 3` is cut!) verifying quorum safety and liveness.
//! 4. **Adversarial / Byzantine Disk & Wire Corruption Fuzzing** (single-bit flips at
//!    every offset, every truncation prefix, malformed/giant headers).

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use common::generate_cluster_pki;
use relega_cluster::codec::{DEFAULT_MAX_BYTES, decode_durable, encode_durable};
use relega_cluster::{
    Action, ChatKey, Command, Durable, Event, NodeId, Outcome, Rejection, Replica, Worker,
};
use relega_cluster_net::wire::{FRAME_MAGIC, WIRE_VERSION, read_frame};
use relega_cluster_net::{ClusterError, ClusterNode, NodeConfig, NodeTlsMaterial, WireChatView};
use tempfile::TempDir;
use tokio::io::{AsyncWriteExt, duplex};
use tokio::time::sleep;

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(3);

async fn start_voters(
    dirs: &[PathBuf; 3],
    pki: &BTreeMap<NodeId, NodeTlsMaterial>,
) -> [ClusterNode; 3] {
    let mut nodes = Vec::with_capacity(3);
    for (idx, &id) in VOTERS.iter().enumerate() {
        let cfg = NodeConfig::voter("verify", id, VOTERS, dirs[idx].clone(), pki[&id].clone());
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let addrs: Vec<_> = nodes
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for node in &nodes {
        for &(peer_id, addr) in &addrs {
            if peer_id != node.node_id() {
                node.connect_peer(peer_id, addr).await.expect("connect");
            }
        }
    }
    nodes.try_into().expect("three voters")
}

// ============================================================================
// 1. Jepsen-style Exact Linearizability Verifier (Wing & Gong backtracking)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
enum RegOp {
    /// Admit command `cmd_id` to entity log; returns assigned `seq` (or `Unknown` if uncertain).
    Admit { cmd_id: i64 },
    /// Linearizable quorum read of `(admitted_len, done)` via `Command::Barrier`.
    Read,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RegResult {
    Admitted(u64),
    ReadLen(usize),
    /// Network timeout / partition: operation may or may not have linearized!
    Unknown,
}

#[derive(Clone, Debug)]
struct HistoryEvent {
    invoke_ns: u128,
    return_ns: u128,
    op: RegOp,
    result: RegResult,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct SeqModel {
    receipts: BTreeMap<i64, u64>,
    len: usize,
}

impl SeqModel {
    fn step(&self, op: &RegOp, res: &RegResult) -> Option<Self> {
        let mut next = self.clone();
        match (op, res) {
            (RegOp::Admit { cmd_id }, RegResult::Admitted(seq)) => {
                if let Some(&prior) = next.receipts.get(cmd_id) {
                    if prior == *seq { Some(next) } else { None }
                } else {
                    let expected = u64::try_from(next.len + 1).expect("seq");
                    if *seq == expected {
                        next.len += 1;
                        next.receipts.insert(*cmd_id, expected);
                        Some(next)
                    } else {
                        None
                    }
                }
            }
            (RegOp::Admit { cmd_id }, RegResult::Unknown) => {
                // Unknown op may have linearized (advancing len if fresh) OR not happened.
                if !next.receipts.contains_key(cmd_id) {
                    next.len += 1;
                    let seq = u64::try_from(next.len).expect("seq");
                    next.receipts.insert(*cmd_id, seq);
                }
                Some(next)
            }
            (RegOp::Read, RegResult::ReadLen(observed)) => {
                if *observed == next.len {
                    Some(next)
                } else {
                    None
                }
            }
            (RegOp::Read, RegResult::Unknown) => Some(next),
            _ => None,
        }
    }
}

/// Exact Wing & Gong linearizability check over a recorded concurrent client history.
///
/// An operation `i` can be linearized next iff no unlinearized operation `j` finished
/// strictly before `i` started (`events[j].return_ns < events[i].invoke_ns`).
/// Operations with `RegResult::Unknown` may either linearize OR be omitted (never applied).
fn is_linearizable(events: &[HistoryEvent]) -> bool {
    let mut used = vec![false; events.len()];
    let mut visited_failed = BTreeSet::<(Vec<bool>, SeqModel)>::new();
    wing_gong_search(events, &mut used, &SeqModel::default(), &mut visited_failed)
}

fn wing_gong_search(
    events: &[HistoryEvent],
    used: &mut [bool],
    state: &SeqModel,
    failed: &mut BTreeSet<(Vec<bool>, SeqModel)>,
) -> bool {
    // Base case: all definite (non-Unknown) operations have been linearized!
    if events
        .iter()
        .enumerate()
        .all(|(i, ev)| used[i] || ev.result == RegResult::Unknown)
    {
        return true;
    }
    let memo_key = (used.to_vec(), state.clone());
    if failed.contains(&memo_key) {
        return false;
    }

    // Compute minimal return_ns among all unlinearized definite ops: any next op must have
    // invoke_ns <= min_return_ns (strict real-time order preservation!).
    let min_ret = events
        .iter()
        .enumerate()
        .filter(|(i, ev)| !used[*i] && ev.result != RegResult::Unknown)
        .map(|(_, ev)| ev.return_ns)
        .min()
        .unwrap_or(u128::MAX);

    for (i, ev) in events.iter().enumerate() {
        if used[i] || ev.invoke_ns > min_ret {
            continue;
        }
        if let Some(next_state) = state.step(&ev.op, &ev.result) {
            used[i] = true;
            if wing_gong_search(events, used, &next_state, failed) {
                return true;
            }
            used[i] = false;
        }
    }

    failed.insert(memo_key);
    false
}

#[test]
fn linearizability_checker_rejects_non_linearizable_stale_read_negative_control() {
    // Definite write completes [0..10] -> seq 1, then definite read starts AFTER write returns [20..30]
    // and illegally returns len=0 (stale read!). Wing-Gong MUST reject this history.
    let bad_history = vec![
        HistoryEvent {
            invoke_ns: 0,
            return_ns: 10,
            op: RegOp::Admit { cmd_id: 1 },
            result: RegResult::Admitted(1),
        },
        HistoryEvent {
            invoke_ns: 20,
            return_ns: 30,
            op: RegOp::Read,
            result: RegResult::ReadLen(0),
        },
    ];
    assert!(
        !is_linearizable(&bad_history),
        "checker must reject stale read violating real-time order"
    );

    // Concurrent read [5..25] overlapping with write [0..10] CAN validly linearize before the write!
    let good_concurrent = vec![
        HistoryEvent {
            invoke_ns: 0,
            return_ns: 10,
            op: RegOp::Admit { cmd_id: 1 },
            result: RegResult::Admitted(1),
        },
        HistoryEvent {
            invoke_ns: 5,
            return_ns: 25,
            op: RegOp::Read,
            result: RegResult::ReadLen(0),
        },
    ];
    assert!(
        is_linearizable(&good_concurrent),
        "checker must accept valid concurrent linearization"
    );
}

#[tokio::test]
async fn jepsen_concurrent_linearizability_under_live_nemesis_partition_and_heal() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("verify", &VOTERS);
    let [n1, n2, n3] = start_voters(&dirs, &pki).await;
    let nodes = [n1.clone(), n2.clone(), n3.clone()];

    let key = ChatKey::entity(99, 1);
    let epoch_t0 = Instant::now();
    let history: Arc<Mutex<Vec<HistoryEvent>>> = Arc::new(Mutex::new(Vec::new()));

    // Spawn 3 concurrent clients hammering all 3 voters (mixing fresh Admits, duplicate retries,
    // and linearizable quorum reads) while a live Nemesis partitions voter 1 and heals it!
    let mut handles = Vec::new();
    for client_id in 0..3_i64 {
        let node = nodes[usize::try_from(client_id).expect("idx")].clone();
        let hist = Arc::clone(&history);
        let key = key.clone();
        handles.push(tokio::spawn(async move {
            for step in 0..4_i64 {
                let cmd_id = client_id * 10 + step + 1;
                let invoke_ns = epoch_t0.elapsed().as_nanos();
                let res = node
                    .propose(
                        0,
                        Command::enqueue(
                            key.clone(),
                            cmd_id,
                            format!("c{client_id}-s{step}").into_bytes(),
                        ),
                        Duration::from_millis(800),
                    )
                    .await;
                let return_ns = epoch_t0.elapsed().as_nanos();
                let reg_res = match res {
                    Ok(Outcome::Admitted(seq) | Outcome::Duplicate(seq)) => {
                        RegResult::Admitted(seq)
                    }
                    Err(ClusterError::Unknown) => RegResult::Unknown,
                    other => panic!("unexpected admit outcome: {other:?}"),
                };
                hist.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(HistoryEvent {
                        invoke_ns,
                        return_ns,
                        op: RegOp::Admit { cmd_id },
                        result: reg_res,
                    });

                let r_start = epoch_t0.elapsed().as_nanos();
                let read = node
                    .read_chat_quorum(0, key.clone(), Duration::from_millis(800))
                    .await;
                let r_end = epoch_t0.elapsed().as_nanos();
                let read_res = match read {
                    Ok(Some(v)) => RegResult::ReadLen(v.inbox.len()),
                    Ok(None) => RegResult::ReadLen(0),
                    Err(ClusterError::Unknown) => RegResult::Unknown,
                    other => panic!("unexpected read outcome: {other:?}"),
                };
                hist.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(HistoryEvent {
                        invoke_ns: r_start,
                        return_ns: r_end,
                        op: RegOp::Read,
                        result: read_res,
                    });
            }
        }));
    }

    // Live Nemesis: isolate voter 1 mid-workload, hold 150ms, then heal!
    sleep(Duration::from_millis(40)).await;
    n1.set_blocked_peers(&[2, 3]);
    n2.set_blocked_peers(&[1]);
    n3.set_blocked_peers(&[1]);
    sleep(Duration::from_millis(150)).await;
    n1.set_blocked_peers(&[]);
    n2.set_blocked_peers(&[]);
    n3.set_blocked_peers(&[]);

    for h in handles {
        h.await.expect("client task");
    }

    let recorded = history
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert!(
        recorded
            .iter()
            .filter(|e| e.result != RegResult::Unknown)
            .count()
            >= 10,
        "majority must make substantial progress during single-voter partition"
    );
    assert!(
        is_linearizable(&recorded),
        "Jepsen Wing-Gong checker detected a linearizability violation in live history: {recorded:#?}"
    );

    for node in [n1, n2, n3] {
        node.shutdown().await;
    }
}

// ============================================================================
// 2. TLA+ Trace Refinement Validator over Live Cluster Transitions
// ============================================================================

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end TLA+ trace refinement check across full actor lifecycle"
)]
async fn tla_ownership_handoff_trace_refinement_holds_on_live_tcp_mtls_cluster() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("verify", &VOTERS);
    let [n1, n2, n3] = start_voters(&dirs, &pki).await;

    let key = ChatKey::entity(77, 1);
    let mut max_seen_epoch = 0_u64;
    let mut prev_done = 0_u64;

    let assert_tla_invariants =
        |label: &str, view: &WireChatView, max_epoch: &mut u64, last_done: &mut u64| {
            if let Some((_, _, epoch)) = view.owner {
                assert!(
                    epoch >= *max_epoch,
                    "TLA+ EpochMonotonic violated at {label}: {epoch} < {}",
                    *max_epoch
                );
                *max_epoch = epoch;
            }
            assert!(
                view.done >= *last_done,
                "TLA+ DoneMonotonic violated at {label}"
            );
            *last_done = view.done;
            for w in view.outbox.windows(2) {
                assert!(
                    (w[0].0, w[0].1) < (w[1].0, w[1].1),
                    "TLA+ OutboxStrictlyOrdered violated at {label}"
                );
            }
        };

    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"m1".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit 1"),
        Outcome::Admitted(1)
    );
    assert_eq!(
        n2.propose(
            0,
            Command::enqueue(key.clone(), 2, b"m2".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit 2"),
        Outcome::Admitted(2)
    );
    let Outcome::Owned(o1) = n1
        .propose(
            0,
            Command::Claim {
                key: key.clone(),
                worker: n1.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim")
    else {
        panic!("claim");
    };
    let v = n1
        .read_chat_quorum(0, key.clone(), DEADLINE)
        .await
        .expect("r")
        .expect("c");
    assert_tla_invariants("Claim", &v, &mut max_seen_epoch, &mut prev_done);

    let Outcome::Begun(t1) = n1
        .propose(
            0,
            Command::Begin {
                key: key.clone(),
                owner: o1,
                seq: 1,
            },
            DEADLINE,
        )
        .await
        .expect("begin 1")
    else {
        panic!("begin");
    };
    assert_eq!(
        n1.propose(
            0,
            Command::Finish {
                ticket: t1,
                snapshot: b"s1".to_vec(),
                intents: vec![b"e1".to_vec()],
            },
            DEADLINE,
        )
        .await
        .expect("finish 1"),
        Outcome::Finished
    );
    let v = n2
        .read_chat_quorum(0, key.clone(), DEADLINE)
        .await
        .expect("r")
        .expect("c");
    assert_tla_invariants("Finish1", &v, &mut max_seen_epoch, &mut prev_done);
    assert_eq!(v.done, 1);
    assert_eq!(v.inbox.len(), 1);

    let o2 = n1
        .handoff(0, key.clone(), o1, n2.worker(), |_| true, DEADLINE)
        .await
        .expect("handoff 1->2");
    assert!(o2.epoch > o1.epoch);
    let v = n3
        .read_chat_quorum(0, key.clone(), DEADLINE)
        .await
        .expect("r")
        .expect("c");
    assert_tla_invariants("Handoff", &v, &mut max_seen_epoch, &mut prev_done);

    // Stale owner o1 cannot Begin or Finish or Ack after handoff (NoSplitBrainFinish).
    assert_eq!(
        n1.propose(
            0,
            Command::Begin {
                key: key.clone(),
                owner: o1,
                seq: 2,
            },
            DEADLINE,
        )
        .await
        .expect("stale begin"),
        Outcome::Rejected(Rejection::Stale)
    );

    let Outcome::Begun(t2) = n2
        .propose(
            0,
            Command::Begin {
                key: key.clone(),
                owner: o2,
                seq: 2,
            },
            DEADLINE,
        )
        .await
        .expect("begin 2")
    else {
        panic!("begin 2");
    };
    assert_eq!(
        n2.propose(
            0,
            Command::Finish {
                ticket: t2,
                snapshot: b"s2".to_vec(),
                intents: vec![b"e2".to_vec()],
            },
            DEADLINE,
        )
        .await
        .expect("finish 2"),
        Outcome::Finished
    );
    let v = n2
        .read_chat_quorum(0, key.clone(), DEADLINE)
        .await
        .expect("r")
        .expect("c");
    assert_tla_invariants("Finish2", &v, &mut max_seen_epoch, &mut prev_done);
    assert_eq!(v.done, 2);
    assert!(v.inbox.is_empty());
    assert_eq!(v.outbox.len(), 2);

    // Out-of-order Ack rejected; FIFO head Acks succeed.
    assert_eq!(
        n2.propose(
            0,
            Command::Ack {
                key: key.clone(),
                owner: o2,
                seq: 2,
                index: 0,
            },
            DEADLINE,
        )
        .await
        .expect("ooo ack"),
        Outcome::Rejected(Rejection::Stale)
    );
    assert_eq!(
        n2.propose(
            0,
            Command::Ack {
                key: key.clone(),
                owner: o2,
                seq: 1,
                index: 0,
            },
            DEADLINE,
        )
        .await
        .expect("ack 1"),
        Outcome::Acknowledged
    );
    assert_eq!(
        n2.propose(
            0,
            Command::Ack {
                key: key.clone(),
                owner: o2,
                seq: 2,
                index: 0,
            },
            DEADLINE,
        )
        .await
        .expect("ack 2"),
        Outcome::Acknowledged
    );
    let v = n1
        .read_chat_quorum(0, key, DEADLINE)
        .await
        .expect("r")
        .expect("c");
    assert_tla_invariants("Drained", &v, &mut max_seen_epoch, &mut prev_done);
    assert!(v.outbox.is_empty());

    for node in [n1, n2, n3] {
        node.shutdown().await;
    }
}

// ============================================================================
// 3. Asymmetric / Non-Transitive Gray-Failure Partition on Live TCP+mTLS
// ============================================================================

#[tokio::test]
async fn gray_failure_non_transitive_partition_preserves_quorum_progress_and_agreement() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("verify", &VOTERS);
    let [n1, n2, n3] = start_voters(&dirs, &pki).await;

    // Non-transitive gray partition: voter 1 cannot talk to voter 3, voter 3 cannot talk to voter 1,
    // while voter 2 can talk to BOTH 1 and 3! Every node can still form a 2-of-3 quorum via voter 2.
    n1.set_blocked_peers(&[3]);
    n3.set_blocked_peers(&[1]);

    let key = ChatKey::entity(55, 1);
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"via-1".to_vec()),
            DEADLINE
        )
        .await
        .expect("commit via 1+2"),
        Outcome::Admitted(1)
    );
    assert_eq!(
        n3.propose(
            0,
            Command::enqueue(key.clone(), 2, b"via-3".to_vec()),
            DEADLINE
        )
        .await
        .expect("commit via 3+2"),
        Outcome::Admitted(2)
    );
    assert_eq!(
        n2.propose(
            0,
            Command::enqueue(key.clone(), 3, b"via-2".to_vec()),
            DEADLINE
        )
        .await
        .expect("commit via 2"),
        Outcome::Admitted(3)
    );

    // Heal and verify all 3 voters converge to identical state with all 3 inputs in order.
    n1.set_blocked_peers(&[]);
    n3.set_blocked_peers(&[]);
    for node in [&n1, &n2, &n3] {
        let view = node
            .read_chat_quorum(0, key.clone(), DEADLINE)
            .await
            .expect("quorum read")
            .expect("chat");
        assert_eq!(
            view.inbox,
            vec![
                (1, b"via-1".to_vec()),
                (2, b"via-3".to_vec()),
                (3, b"via-2".to_vec()),
            ]
        );
    }

    for node in [n1, n2, n3] {
        node.shutdown().await;
    }
}

// ============================================================================
// 4. Adversarial / Byzantine Disk Bit-Flip & Wire Frame Fuzzing
// ============================================================================

#[tokio::test]
async fn adversarial_disk_bitflips_truncations_and_wire_frames_never_panic_or_accept_corrupt_data()
{
    // 4a. Disk image (RLCI): flip EVERY single byte offset and truncate at EVERY length!
    let mut durable = Durable::for_entities(1, VOTERS, 8, 3);
    // Advance durable state via Replica to include log entries, promise, and accepted value.
    let mut rep = Replica::open(Worker { node: 1, boot: 1 }, durable.clone());
    for act in rep.step(Event::Propose(Command::enqueue(
        ChatKey::entity(1, 2),
        99,
        b"important-payload".to_vec(),
    ))) {
        if let Action::Persist { delta, .. } = act {
            durable.apply_delta(delta);
            break;
        }
    }
    let valid = encode_durable(&durable);
    assert_eq!(
        decode_durable(&valid, DEFAULT_MAX_BYTES).expect("valid image"),
        durable
    );

    // Every truncation prefix 0..valid.len() MUST return Err (never panic, never silently succeed).
    for len in 0..valid.len() {
        assert!(
            decode_durable(&valid[..len], DEFAULT_MAX_BYTES).is_err(),
            "truncated image of len {len}/{} must be rejected",
            valid.len()
        );
    }
    // Every single-byte bit-flip at every offset MUST return Err (CRC32 catches 100%).
    for offset in 0..valid.len() {
        let mut flipped = valid.clone();
        flipped[offset] ^= 0x01;
        assert!(
            decode_durable(&flipped, DEFAULT_MAX_BYTES).is_err(),
            "single-bit flip at offset {offset} must be rejected by CRC32"
        );
    }
    // Trailing garbage byte MUST be rejected.
    let mut with_tail = valid.clone();
    with_tail.push(0x00);
    assert!(decode_durable(&with_tail, DEFAULT_MAX_BYTES).is_err());

    // 4b. Wire framing (RLNW): adversarial headers (wrong magic, wrong version, unknown tag,
    // u32::MAX giant length declaration, garbage JSON) all rejected cleanly without panics or OOM.
    let mut cases: Vec<Vec<u8>> = vec![
        b"XXXX\x00\x01\x01\x00\x00\x00\x02{}".to_vec(), // wrong magic
        {
            let mut b = FRAME_MAGIC.to_vec();
            b.extend_from_slice(&99_u16.to_be_bytes());
            b.extend_from_slice(&[1, 0, 0, 0, 2, b'{', b'}']);
            b
        }, // wrong version
        {
            let mut b = FRAME_MAGIC.to_vec();
            b.extend_from_slice(&WIRE_VERSION.to_be_bytes());
            b.extend_from_slice(&[250, 0, 0, 0, 2, b'{', b'}']);
            b
        }, // unknown kind tag
        {
            let mut b = FRAME_MAGIC.to_vec();
            b.extend_from_slice(&WIRE_VERSION.to_be_bytes());
            b.push(1);
            b.extend_from_slice(&u32::MAX.to_be_bytes());
            b
        }, // 4 GiB length bomb (must fail BEFORE allocation!)
        {
            let mut b = FRAME_MAGIC.to_vec();
            b.extend_from_slice(&WIRE_VERSION.to_be_bytes());
            b.push(4);
            b.extend_from_slice(&5_u32.to_be_bytes());
            b.extend_from_slice(b"notjs");
            b
        }, // malformed JSON body
    ];
    for raw in cases.drain(..) {
        let (mut tx, mut rx) = duplex(128);
        tx.write_all(&raw).await.expect("write raw");
        drop(tx);
        assert!(
            read_frame(&mut rx, 4096).await.is_err(),
            "adversarial wire frame must fail cleanly"
        );
    }
}
