//! External delivery integration tests covering pre-send claims, handoff dedup,
//! `Unknown` reconciliation, multi-gateway retries, and SQLite projection parity.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::future::{Future, ready};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use common::generate_cluster_pki;
use relega_cluster::{ChatKey, Command, NodeId, Outcome};
use relega_cluster_net::{
    ClaimState, ClusterNode, DeliveryError, DeliveryId, DeliveryOutcome, DiskClaimLog,
    EffectReceiver, ExternalDeliveryWorker, NodeConfig, NodeTlsMaterial, ReconcileRequest,
    Reconciliation, ReconciliationAuth,
};
use relega_core::messaging::{AckStatus, DeliveryPolicy};
use relega_sqlite::SqliteDurableHost;
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableError, FactSpec, OutboxSpec, SubscriptionPoll, TurnCommit,
    TurnCommitKind,
};
use tempfile::TempDir;

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(3);

async fn start_voters(
    dirs: &[PathBuf; 3],
    pki: &BTreeMap<NodeId, NodeTlsMaterial>,
) -> [ClusterNode; 3] {
    let mut nodes = Vec::with_capacity(3);
    for (idx, &id) in VOTERS.iter().enumerate() {
        let cfg = NodeConfig::voter("dm4-test", id, VOTERS, dirs[idx].clone(), pki[&id].clone());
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

struct DedupReceiver {
    drop_first_response: AtomicBool,
    applied: Mutex<BTreeSet<DeliveryId>>,
    attempts: AtomicUsize,
}

impl DedupReceiver {
    fn new(drop_first_response: bool) -> Self {
        Self {
            drop_first_response: AtomicBool::new(drop_first_response),
            applied: Mutex::new(BTreeSet::new()),
            attempts: AtomicUsize::new(0),
        }
    }

    fn applied_count(&self) -> usize {
        self.applied
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

impl EffectReceiver for DedupReceiver {
    fn supports_dedup(&self) -> bool {
        true
    }

    fn deliver(&self, id: DeliveryId, _payload: &[u8]) -> impl Future<Output = DeliveryOutcome> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        self.applied
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id);
        ready(if self.drop_first_response.swap(false, Ordering::SeqCst) {
            DeliveryOutcome::ResponseLost("tcp reset after remote apply".into())
        } else {
            DeliveryOutcome::Confirmed
        })
    }
}

struct NonIdempotentReceiver {
    drop_response: AtomicBool,
    received: Mutex<Vec<(DeliveryId, Vec<u8>)>>,
}

impl NonIdempotentReceiver {
    fn new(drop_response: bool) -> Self {
        Self {
            drop_response: AtomicBool::new(drop_response),
            received: Mutex::new(Vec::new()),
        }
    }

    fn count(&self) -> usize {
        self.received
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

impl EffectReceiver for NonIdempotentReceiver {
    fn supports_dedup(&self) -> bool {
        false
    }

    fn deliver(&self, id: DeliveryId, payload: &[u8]) -> impl Future<Output = DeliveryOutcome> {
        self.received
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((id, payload.to_vec()));
        ready(if self.drop_response.load(Ordering::SeqCst) {
            DeliveryOutcome::ResponseLost("http timeout after sendMessage".into())
        } else {
            DeliveryOutcome::Confirmed
        })
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end multi-step external delivery, handoff, and Unknown reconciliation scenario"
)]
async fn presend_claim_handoff_dedup_and_unknown_reconciliation() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("dm4-test", &VOTERS);
    let [n1, n2, n3] = start_voters(&dirs, &pki).await;

    let key = ChatKey::entity(50, 1);
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"visit".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit"),
        Outcome::Admitted(1)
    );
    let Outcome::Owned(owner1) = n1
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
    let Outcome::Begun(ticket) = n1
        .propose(
            0,
            Command::Begin {
                key: key.clone(),
                owner: owner1,
                seq: 1,
            },
            DEADLINE,
        )
        .await
        .expect("begin")
    else {
        panic!("begin");
    };
    // Commit TWO intents atomically in Finish.
    assert_eq!(
        n1.propose(
            0,
            Command::Finish {
                ticket,
                snapshot: b"visits=1".to_vec(),
                intents: vec![b"intent-0".to_vec(), b"intent-1".to_vec()],
            },
            DEADLINE,
        )
        .await
        .expect("finish"),
        Outcome::Finished
    );

    // Deduplicating receiver:
    // Owner 1 attempts intent-0, response is lost after remote apply, then handoff 1 -> 2 happens!
    let claim_dir = temp.path().join("claims_dedup");
    let worker1 = ExternalDeliveryWorker::new(DiskClaimLog::open(&claim_dir).expect("claim log"));
    let dedup = DedupReceiver::new(true);
    let first = worker1
        .dispatch_head(&n1, 0, key.clone(), owner1, &dedup, DEADLINE)
        .await
        .expect("dedup response loss returns Ok(None)");
    assert_eq!(first, None);
    assert_eq!(dedup.applied_count(), 1);

    // Handoff 1 -> 2 before Ack: new owner 2 retries with the EXACT permanent DeliveryId(key, 1, 0).
    let owner2 = n1
        .handoff(0, key.clone(), owner1, n2.worker(), |_| true, DEADLINE)
        .await
        .expect("handoff 1 -> 2");
    let worker2 = ExternalDeliveryWorker::new(DiskClaimLog::open(&claim_dir).expect("reopen log"));
    let delivered_id = worker2
        .dispatch_head(&n2, 0, key.clone(), owner2, &dedup, DEADLINE)
        .await
        .expect("retry on new owner")
        .expect("acked");
    assert_eq!(
        delivered_id,
        DeliveryId {
            key: key.clone(),
            seq: 1,
            index: 0,
        }
    );
    assert_eq!(
        dedup.applied_count(),
        1,
        "dedup receiver saw same DeliveryId"
    );
    assert_eq!(dedup.attempts.load(Ordering::SeqCst), 2);

    // Non-idempotent receiver: intent-1 response lost -> persisted Unknown, blocks
    // automatic resend, rejects unauthorized reconciliation, unblocks only after authorized reconcile!
    let non_idem = NonIdempotentReceiver::new(true);
    let id1 = DeliveryId {
        key: key.clone(),
        seq: 1,
        index: 1,
    };
    let err = worker2
        .dispatch_head(&n2, 0, key.clone(), owner2, &non_idem, DEADLINE)
        .await
        .expect_err("non-idempotent response loss must block as Unknown");
    assert!(matches!(err, DeliveryError::BlockedByUnknown(got) if got == id1));
    assert_eq!(non_idem.count(), 1);
    assert!(matches!(
        worker2.claim_state(&id1).expect("read claim"),
        Some(ClaimState::Unknown { .. })
    ));

    // Reopening from real disk still sees Unknown and refuses automatic resend (still count == 1).
    let reopened_worker =
        ExternalDeliveryWorker::new(DiskClaimLog::open(&claim_dir).expect("reopen after crash"));
    let still_blocked = reopened_worker
        .dispatch_head(&n2, 0, key.clone(), owner2, &non_idem, DEADLINE)
        .await
        .expect_err("must remain blocked after restart");
    assert!(matches!(still_blocked, DeliveryError::BlockedByUnknown(got) if got == id1));
    assert_eq!(non_idem.count(), 1, "zero automatic duplicate sends");

    // Unauthorized reconciliation rejected.
    let unauth = reopened_worker
        .reconcile_unknown(
            &n2,
            ReconcileRequest {
                shard: 0,
                id: id1.clone(),
                owner: owner2,
                decision: Reconciliation::ConfirmedDelivered,
                auth: ReconciliationAuth::Denied,
            },
            DEADLINE,
        )
        .await
        .expect_err("unauth reconcile");
    assert!(matches!(unauth, DeliveryError::Unauthorized));

    // Authorized reconciliation confirming delivery marks Delivered and Acks cluster outbox.
    reopened_worker
        .reconcile_unknown(
            &n2,
            ReconcileRequest {
                shard: 0,
                id: id1,
                owner: owner2,
                decision: Reconciliation::ConfirmedDelivered,
                auth: ReconciliationAuth::Authorized,
            },
            DEADLINE,
        )
        .await
        .expect("authorized reconcile");
    let view = n2
        .read_chat_quorum(0, key, DEADLINE)
        .await
        .expect("read")
        .expect("chat");
    assert!(view.outbox.is_empty(), "all intents acknowledged");

    for node in [n1, n2, n3] {
        node.shutdown().await;
    }
}

#[tokio::test]
async fn two_gateways_routing_to_three_voters_deduplicate_retry_across_reconnect() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("dm4-test", &[1, 2, 3, 4, 5]);
    let [n1, n2, n3] = start_voters(&dirs, &pki).await;
    let seeds = vec![
        (1, n1.listen_addr()),
        (2, n2.listen_addr()),
        (3, n3.listen_addr()),
    ];

    let mut gw1_cfg = NodeConfig::worker(
        "dm4-test",
        4,
        VOTERS,
        temp.path().join("gw1"),
        pki[&4].clone(),
    );
    gw1_cfg.seeds = seeds.clone();
    let gw1 = ClusterNode::start(gw1_cfg).await.expect("gw1");

    let mut gw2_cfg = NodeConfig::worker(
        "dm4-test",
        5,
        VOTERS,
        temp.path().join("gw2"),
        pki[&5].clone(),
    );
    gw2_cfg.seeds = seeds;
    let gw2 = ClusterNode::start(gw2_cfg).await.expect("gw2");

    let room = ChatKey::entity(77, 1);
    let visit_cmd = Command::enqueue(room.clone(), 501, b"/visit".to_vec());

    // Client sends /visit via gateway 1; gateway 1 commits admission, then disconnects before client sees reply.
    assert_eq!(
        gw1.propose(0, visit_cmd.clone(), DEADLINE)
            .await
            .expect("gw1 admit"),
        Outcome::Admitted(1)
    );
    gw1.shutdown().await;

    // Client reconnects via gateway 2 and retries exact same command ID (501): gets identical seq=1.
    assert_eq!(
        gw2.propose(0, visit_cmd, DEADLINE)
            .await
            .expect("gw2 retry"),
        Outcome::Duplicate(1)
    );

    // Owner on voter 1 executes the single admitted visit -> Room visits: 1.
    let Outcome::Owned(owner) = n1
        .propose(
            0,
            Command::Claim {
                key: room.clone(),
                worker: n1.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim")
    else {
        panic!("claim");
    };
    let Outcome::Begun(ticket) = n1
        .propose(
            0,
            Command::Begin {
                key: room.clone(),
                owner,
                seq: 1,
            },
            DEADLINE,
        )
        .await
        .expect("begin")
    else {
        panic!("begin");
    };
    assert_eq!(
        n1.propose(
            0,
            Command::Finish {
                ticket,
                snapshot: b"visits=1".to_vec(),
                intents: vec![b"Room visits: 1".to_vec()],
            },
            DEADLINE,
        )
        .await
        .expect("finish"),
        Outcome::Finished
    );

    // Gateway 2 reads committed reply by sequence after reconnect.
    let view = gw2
        .read_chat_quorum(0, room, DEADLINE)
        .await
        .expect("gw2 read")
        .expect("room");
    assert_eq!(view.done, 1);
    assert_eq!(view.committed, vec![(1, vec![b"Room visits: 1".to_vec()])]);

    for node in [gw2, n1, n2, n3] {
        node.shutdown().await;
    }
}

#[test]
fn effectively_once_sqlite_projection_vs_non_idempotent_external_sink() {
    let temp = TempDir::new().expect("tempdir");
    let db_path = temp.path().join("dm4_projection.sqlite");
    let host = SqliteDurableHost::open(&db_path).expect("open sqlite");

    // Emit one domain event into a durable stream via a durable turn.
    let actor = host.claim_owner("room:1", "worker-1", 1).expect("claim");
    let admitted = host
        .admit(&AdmitRequest {
            address: "room:1".into(),
            receipt_key: "client-a:1".into(),
            codec: "text/plain".into(),
            payload: b"/visit".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .expect("admit");
    assert!(matches!(admitted, AdmitOutcome::Accepted { seq: 1, .. }));

    let done = host
        .complete_turn(TurnCommit {
            address: "room:1".into(),
            expected_seq: 1,
            expected_revision: actor.revision,
            owner_id: "worker-1".into(),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"visits=1".to_vec(),
                cached_reply: Some(b"Room visits: 1".to_vec()),
                operation_key: Some(("op-visit-1".into(), b"ok".to_vec())),
                facts: vec![FactSpec {
                    stream_id: "stream:room:1".into(),
                    schema_version: 1,
                    payload: b"total=1".to_vec(),
                }],
                effects: vec![OutboxSpec {
                    target: "external-webhook".into(),
                    payload: b"total=1".to_vec(),
                    idempotent: false,
                }],
            },
            receipt_ttl: Some(Duration::from_secs(60)),
        })
        .expect("complete turn");
    assert_eq!(done, AckStatus::Committed { seq: 1 });

    // 1. EffectivelyOnce consumer inside SQLite projection: crash BEFORE cursor ack -> replay
    // applies idempotently using unique stream position (projection total stays 1!).
    host.register_subscription("proj-sub", "stream:room:1", 10)
        .expect("subscribe");
    let SubscriptionPoll::Events(batch1) = host
        .poll_subscription("proj-sub", "stream:room:1", 10)
        .expect("poll 1")
    else {
        panic!("expected events");
    };
    assert_eq!(batch1.len(), 1);
    let mut projection_applied: BTreeSet<u64> = BTreeSet::new();
    for ev in &batch1 {
        projection_applied.insert(ev.position);
    }
    // Simulated crash BEFORE ack_subscription -> reopened host replays position 1.
    drop(host);
    let reopened = SqliteDurableHost::open(&db_path).expect("reopen sqlite");
    let SubscriptionPoll::Events(batch2) = reopened
        .poll_subscription("proj-sub", "stream:room:1", 10)
        .expect("poll 2")
    else {
        panic!("expected replayed events");
    };
    assert_eq!(batch2.len(), 1);
    for ev in &batch2 {
        projection_applied.insert(ev.position);
    }
    assert_eq!(
        projection_applied.len(),
        1,
        "idempotent projection sees exact once effect"
    );
    reopened
        .ack_subscription("proj-sub", "stream:room:1", batch2[0].position)
        .expect("ack cursor");

    // 2. Non-idempotent external HTTP effect: crash after claim -> promoted to Unknown!
    let eff = reopened
        .claim_next_effect("room:1", "worker-1", 1)
        .expect("claim effect")
        .expect("effect");
    assert_eq!(eff.target, "external-webhook");
    // Crash before mark_effect_delivered -> next claim under new epoch promotes to Unknown!
    reopened
        .claim_owner("room:1", "worker-2", 2)
        .expect("claim owner 2");
    let err = reopened
        .claim_next_effect("room:1", "worker-2", 2)
        .expect_err("unresolved non-idempotent claim must become Unknown");
    assert!(matches!(err, DurableError::BlockedByUnknown(_)));
}
