//! Integration tests for v2 append-only WAL, Multi-Paxos steady-state leader,
//! Group Commit (`Command::Batch`), `Command::PruneCommitted`, `cluster_topology()`,
//! and `ClusterWorkerHost` (`--features worker`).

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::generate_cluster_pki;
use relega_cluster::{ChatKey, Command, NodeId, Outcome, Owner};
use relega_cluster_net::{ClusterNode, NodeConfig, NodeTlsMaterial};
use tempfile::TempDir;

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(5);

async fn start_trio(
    dirs: &[PathBuf; 3],
    pki: &BTreeMap<NodeId, NodeTlsMaterial>,
) -> [ClusterNode; 3] {
    let mut nodes = Vec::with_capacity(3);
    for (idx, &id) in VOTERS.iter().enumerate() {
        let mut cfg = NodeConfig::voter("m3-test", id, VOTERS, dirs[idx].clone(), pki[&id].clone());
        cfg.entity_scope = true;
        cfg.max_pending_admits = 128;
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let addrs: Vec<(NodeId, _)> = nodes
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for node in &nodes {
        for &(peer_id, addr) in &addrs {
            if peer_id != node.node_id() {
                node.connect_peer(peer_id, addr)
                    .await
                    .expect("connect peer");
            }
        }
    }
    nodes.try_into().expect("three voters")
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end test covering Multi-Paxos steady leader, Group Commit, PruneCommitted, and topology"
)]
async fn multi_paxos_steady_leader_group_commit_prune_committed_and_topology() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("m3-test", &VOTERS);
    let [n1, n2, n3] = start_trio(&dirs, &pki).await;

    // 1. First commit establishes steady-state leader on node 1.
    let key = ChatKey::entity(10, 1);
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"first".to_vec()),
            DEADLINE
        )
        .await
        .expect("first commit"),
        Outcome::Admitted(1)
    );
    let topo_after_1 = n1.cluster_topology().await;
    assert_eq!(topo_after_1.shards.len(), 1);
    assert!(
        topo_after_1.shards[0].steady_leader.is_some(),
        "node 1 must hold steady-state Multi-Paxos leader lease after slot 1"
    );

    // 2. Concurrent burst of 32 Admit proposals coalesces via Group Commit (`Command::Batch`)!
    let t0 = Instant::now();
    let mut handles = Vec::with_capacity(32);
    for i in 2..=33_i64 {
        let h = n1.clone();
        let k = ChatKey::entity(10, i);
        handles.push(tokio::spawn(async move {
            (
                i,
                h.propose(0, Command::enqueue(k, i, b"batch-item".to_vec()), DEADLINE)
                    .await
                    .expect("batch admit"),
            )
        }));
    }
    for handle in handles {
        let (id, out) = handle.await.expect("join");
        assert_eq!(out, Outcome::Admitted(1), "key {id} got seq 1");
    }
    let burst_elapsed = t0.elapsed();
    let topo_after_burst = n1.cluster_topology().await;
    let slots_used = topo_after_burst.shards[0].last_slot;
    assert!(
        slots_used < 33,
        "Group Commit must coalesce 32 concurrent admits into fewer than 32 Paxos slots (used {slots_used} in {burst_elapsed:?})"
    );
    assert_eq!(topo_after_burst.shards[0].chats_count, 33);
    assert!(topo_after_burst.shards[0].disk_bytes > 0);
    assert_eq!(topo_after_burst.peers.len(), 3);

    // 3. PruneCommitted prunes acknowledged committed entries while protecting pending outbox!
    let claim_key = ChatKey::entity(20, 7);
    let Outcome::Owned(owner) = n1
        .propose(
            0,
            Command::Claim {
                key: claim_key.clone(),
                worker: n1.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim")
    else {
        panic!("expected Owned");
    };
    for i in 1..=2_i64 {
        let _ = n1
            .propose(
                0,
                Command::enqueue(claim_key.clone(), i, format!("in-{i}").into_bytes()),
                DEADLINE,
            )
            .await
            .expect("admit");
        let seq = u64::try_from(i).expect("seq");
        let Outcome::Begun(ticket) = n1
            .propose(
                0,
                Command::Begin {
                    key: claim_key.clone(),
                    owner,
                    seq,
                },
                DEADLINE,
            )
            .await
            .expect("begin")
        else {
            panic!("expected Begun");
        };
        assert_eq!(
            n1.propose(
                0,
                Command::Finish {
                    ticket,
                    snapshot: format!("s{i}").into_bytes(),
                    intents: vec![format!("out-{i}").into_bytes()],
                },
                DEADLINE,
            )
            .await
            .expect("finish"),
            Outcome::Finished
        );
    }
    // Ack turn 1 only (turn 2 stays pending in outbox).
    assert_eq!(
        n1.propose(
            0,
            Command::Ack {
                key: claim_key.clone(),
                owner: Owner {
                    worker: n1.worker(),
                    epoch: owner.epoch,
                },
                seq: 1,
                index: 0,
            },
            DEADLINE,
        )
        .await
        .expect("ack 1"),
        Outcome::Acknowledged
    );
    // PruneCommitted up_to_seq_exclusive = 3 MUST remove seq 1 (acked) and keep seq 2 (still in outbox)!
    assert_eq!(
        n1.propose(
            0,
            Command::PruneCommitted {
                key: claim_key.clone(),
                up_to_seq_exclusive: 3,
            },
            DEADLINE,
        )
        .await
        .expect("prune committed"),
        Outcome::CommittedPruned(1)
    );
    let view = n2
        .read_chat_quorum(0, claim_key, DEADLINE)
        .await
        .expect("read")
        .expect("chat");
    assert_eq!(view.committed, vec![(2, vec![b"out-2".to_vec()])]);

    for node in [n1, n2, n3] {
        node.shutdown().await;
    }
}

#[cfg(feature = "worker")]
mod worker_fixtures {
    use std::future::{Future, ready};

    use relega_cluster_net::ClusterOutboxCollector;
    use relega_core::bot::{Change, Context, Plugin};
    use relega_core::domain::Aggregate;
    use serde::{Deserialize, Serialize};

    #[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
    pub(super) struct Counter {
        pub(super) total: i64,
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    pub(super) struct Add(pub(super) i64);

    impl Aggregate for Counter {
        type Command = Add;
        type Event = i64;
        type Rejection = &'static str;

        fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
            if command.0 > 0 {
                Ok(command.0)
            } else {
                Err("non_positive")
            }
        }

        fn evolve(&self, event: &Self::Event) -> Self {
            Self {
                total: self.total + *event,
            }
        }
    }

    pub(super) struct ProgramAdder;
    impl Plugin<Counter, &'static str, (), Add> for ProgramAdder {
        fn handle(
            &self,
            ctx: Context<'_, Counter, (), Add>,
        ) -> impl Future<Output = Result<Change<Counter>, &'static str>> + Send {
            let outbox = ClusterOutboxCollector::from_scope(ctx.scope_ref()).expect("collector");
            outbox.record_intent(format!("added:{}", ctx.update.0).into_bytes());
            ready(Ok(Change::Set(Counter {
                total: ctx.session.total + ctx.update.0,
            })))
        }
    }
}

#[cfg(feature = "worker")]
#[tokio::test]
async fn cluster_worker_host_drives_aggregate_and_program_with_outbox_collector() {
    use relega_cluster_net::{ClusterStep, ClusterWorkerHost};
    use relega_core::bot::{Bot, Program as _};
    use worker_fixtures::{Add, Counter, ProgramAdder};

    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("m3-test", &VOTERS);
    let [n1, n2, n3] = start_trio(&dirs, &pki).await;
    let host = ClusterWorkerHost::new(n1.clone(), DEADLINE);

    // 1. Pure Aggregate runner over ClusterNode.
    let agg_key = ChatKey::entity(50, 1);
    let _ = n1
        .propose(
            0,
            Command::enqueue(
                agg_key.clone(),
                1,
                serde_json::to_vec(&Add(15)).expect("json"),
            ),
            DEADLINE,
        )
        .await
        .expect("admit agg");
    let step = host
        .step_aggregate::<Counter, _>(0, &agg_key, Counter::default, |ev| {
            vec![format!("ev:{ev}").into_bytes()]
        })
        .await
        .expect("step agg");
    assert_eq!(step, ClusterStep::Finished { seq: 1, intents: 1 });
    let agg_view = n2
        .read_chat_quorum(0, agg_key, DEADLINE)
        .await
        .expect("read")
        .expect("view");
    let decoded: Counter = serde_json::from_slice(&agg_view.snapshot).expect("decode");
    assert_eq!(decoded, Counter { total: 15 });
    assert_eq!(agg_view.outbox, vec![(1, 0, b"ev:15".to_vec())]);

    // 2. Async Program runner with ClusterOutboxCollector over ClusterNode.
    let prog_key = ChatKey::entity(50, 2);
    let _ = n1
        .propose(
            0,
            Command::enqueue(
                prog_key.clone(),
                1,
                serde_json::to_vec(&Add(9)).expect("json"),
            ),
            DEADLINE,
        )
        .await
        .expect("admit prog");
    let program = Bot::new(()).plugin(ProgramAdder);
    let pstep = host
        .step_program(0, &prog_key, &program, Counter::default)
        .await
        .expect("step prog");
    assert_eq!(pstep, ClusterStep::Finished { seq: 1, intents: 1 });
    let prog_view = n3
        .read_chat_quorum(0, prog_key, DEADLINE)
        .await
        .expect("read")
        .expect("view");
    let decoded_prog: Counter = serde_json::from_slice(&prog_view.snapshot).expect("decode");
    assert_eq!(decoded_prog, Counter { total: 9 });
    assert_eq!(prog_view.outbox, vec![(1, 0, b"added:9".to_vec())]);

    for node in [n1, n2, n3] {
        node.shutdown().await;
    }
}
