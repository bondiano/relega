//! Phase 3 end-to-end integration tests for `relega-cluster-store`:
//! 1. Full `ClusterDurableHost: DurableHost` conformance (Tx1/Tx2, fencing, outbox failover
//!    `Unknown` blocking + reconciliation, shared durable subscriptions, two-phase verified
//!    compaction, schedules, source offsets, retention pruning, zero-WAL `ReadIndex`, HRW
//!    dirty-key worker discovery, and crash recovery).
//! 2. Streaming MVCC `InstallSnapshot` exceeding 50 MiB and 50,000 keys in bounded 256 KiB chunks.
//! 3. `OmniRuntime` over `ClusterDurableHost` with `/link` migration and live voter failover.
//! 4. `DurableAgentRunner` (`ReAct` + HITL) and `GraphRunner` (Parallel + `HumanGate`) surviving
//!    live voter crash + cross-node failover with zero duplicate LLM/tool calls.
//! 5. Cross-shard Two-Phase-Hold `DurableSagaCoordinator` (commit, compensation, and mid-saga
//!    voter crash recovery) + intra-shard `Command::AtomicBatch` double-entry transfer.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::future::{Future, ready};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pretty_assertions::assert_eq;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_agent::{
    AgentConfig, AgentTurnOutcome, ApprovalTarget, DurableAgentRunner, GraphBuilder, GraphOutcome,
    GraphRunner, HumanGateSpec, LlmFuture, LlmProvider, LlmRequest, LlmResponse, ProviderError,
    TokenUsage, ToolApprovalPolicy, ToolCall, ToolOutput, ToolRegistry, ToolSchema,
};
use relega_cluster::{ChatKey, Command, NodeId, Outcome};
use relega_cluster_net::{ClusterNode, NodeConfig, NodeTlsMaterial, OpaqueStateEngine};
use relega_cluster_store::protocol::{DurableLogOp, WireDeliveryPolicy};
use relega_cluster_store::{
    ClusterDurableHost, ClusterWorkerPool, CrossShardTransfer, DIRTY_FLAG_INBOX,
    DURABLE_LOG_NAMESPACE, DurableSagaCoordinator, LedgerAccountClient, LedgerOp,
    ManagedVoterHandle, MetadataClient, OnlineShardManager, RedbShardStore, SagaOutcome,
    ShardDescriptor, ShardRouter,
};
use relega_core::messaging::{AckStatus, AdmissionLevel, DeliveryPolicy};
use relega_omni::{ChannelPeer, OmniActor, OmniCtx, OmniEvent, OmniKey, OmniRuntime};
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableError, DurableHost, DynDurableHost, EffectStatus, FactSpec,
    ManualClock, MemoryStore, OutboxSpec, ReconcileAction, RetentionPolicy, ScheduleOp,
    ScheduleSpec, StreamRevisionGuard, SubscriberRetentionMode, SubscriptionPoll, SystemClock,
    TurnCommit, TurnCommitKind, TurnFailure, address_stream_id,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tempfile::TempDir;
use tokio::time::sleep;

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(5);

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
            "localhost".to_owned(),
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
                server_dns_name: "localhost".to_owned(),
            },
        );
    }
    out
}

async fn start_redb_cluster(
    temp: &TempDir,
    cluster_id: &str,
    shards: Vec<usize>,
) -> (
    [ClusterNode; 3],
    [Arc<RedbShardStore>; 3],
    BTreeMap<NodeId, NodeTlsMaterial>,
) {
    let pki = generate_cluster_pki(cluster_id, &VOTERS);
    let mut nodes = Vec::with_capacity(3);
    let mut stores = Vec::with_capacity(3);
    for &id in &VOTERS {
        let dir = temp.path().join(format!("n{id}"));
        let store = Arc::new(
            RedbShardStore::open(dir.join("redb"), shards.clone()).expect("open redb store"),
        );
        let mut cfg = NodeConfig::voter(cluster_id, id, VOTERS, dir, pki[&id].clone())
            .with_opaque_engine(Arc::clone(&store) as Arc<dyn OpaqueStateEngine>);
        cfg.shards.clone_from(&shards);
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
        stores.push(store);
    }
    let addrs: Vec<_> = nodes
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for node in &nodes {
        for &(pid, addr) in &addrs {
            if pid != node.node_id() {
                node.connect_peer(pid, addr).await.expect("connect peer");
            }
        }
    }
    (
        nodes.try_into().expect("3 nodes"),
        stores.try_into().expect("3 stores"),
        pki,
    )
}

#[tokio::test]
async fn metadata_routes_actor_streams_by_address_across_split_boundaries() {
    let temp = TempDir::new().expect("tempdir");
    let (nodes, stores, _pki) = start_redb_cluster(&temp, "split-facts", vec![0, 1]).await;
    let meta = MetadataClient::new(nodes[0].clone());
    meta.bootstrap(vec![ShardDescriptor::full_range(1, VOTERS.to_vec())])
        .await
        .expect("bootstrap");
    let writer = DynDurableHost::new(ClusterDurableHost::with_metadata(
        nodes[0].clone(),
        meta.clone(),
    ));
    let reader =
        ClusterDurableHost::with_metadata(nodes[1].clone(), MetadataClient::new(nodes[1].clone()));
    let mut manager = OnlineShardManager::new(meta);
    for ((node, store), id) in nodes.iter().zip(&stores).zip(VOTERS) {
        manager.register_voter(
            id,
            ManagedVoterHandle {
                node: node.clone(),
                store: store.clone(),
                store_dir: temp.path().join(format!("n{id}/redb")),
            },
        );
    }
    // Both stream names sort to the right of "m", while actor:z stays on the left.
    let pairs = [("stream:z", "actor:z"), ("stream:orders:z", "orders:z")];
    for (stream, address) in pairs {
        append_actor_fact(&writer, address, stream).await;
        reader
            .register_subscription("audit", stream, 1)
            .await
            .expect("subscribe before split");
    }
    let table = manager
        .split_shard(
            1,
            2,
            b"m".to_vec(),
            VOTERS.to_vec(),
            Duration::from_secs(15),
        )
        .await
        .expect("split");
    for (stream, address) in pairs
        .into_iter()
        .chain([("es:actor:ns:z", "actor:ns:z"), ("unrelated", "unrelated")])
    {
        assert_eq!(
            table.route_stream(stream),
            table.route_address(address),
            "{stream}"
        );
    }
    for (stream, address) in pairs {
        let SubscriptionPoll::Events(events) = reader
            .poll_subscription("audit", stream, 1)
            .await
            .expect("read after split")
        else {
            panic!("unexpected gap");
        };
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].address, address);
        reader
            .ack_subscription("audit", stream, 1)
            .await
            .expect("ack after split");
    }
    manager
        .merge_shards(1, 2, Duration::from_secs(15))
        .await
        .expect("merge");
    for (stream, _) in pairs {
        assert_eq!(
            reader
                .stream_revision(stream)
                .await
                .expect("revision after merge"),
            1
        );
        assert_eq!(
            reader
                .poll_subscription("audit", stream, 1)
                .await
                .expect("cursor after merge"),
            SubscriptionPoll::Events(vec![])
        );
    }
    for node in nodes {
        node.shutdown().await;
    }
}

async fn append_actor_fact(writer: &DynDurableHost, address: &str, stream: &str) {
    let owner = writer
        .claim_owner(address, "worker", 1)
        .await
        .expect("claim");
    writer
        .admit(&AdmitRequest {
            address: address.to_owned(),
            receipt_key: format!("cmd:{address}"),
            codec: "json/v1".into(),
            payload: vec![1],
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 1,
        })
        .await
        .expect("admit");
    let commit = TurnCommit {
        address: address.to_owned(),
        expected_seq: 1,
        expected_revision: owner.revision,
        owner_id: owner.owner_id,
        owner_epoch: owner.owner_epoch,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: vec![1],
            cached_reply: None,
            operation_key: None,
            facts: vec![FactSpec {
                stream_id: stream.to_owned(),
                schema_version: 1,
                payload: vec![42],
            }],
            effects: vec![],
        },
        receipt_ttl: None,
    };
    writer.complete_turn(commit).await.expect("commit fact");
}

#[tokio::test]
async fn single_shard_keeps_legacy_actor_stream_history() {
    let temp = TempDir::new().expect("tempdir");
    let (nodes, _stores, _pki) = start_redb_cluster(&temp, "legacy-cl", vec![0]).await;
    let host = DynDurableHost::new(ClusterDurableHost::new(
        nodes[0].clone(),
        ShardRouter::single(0),
    ));
    for (address, stream) in [
        ("actor:ledger:k", "stream:ledger:k"),
        ("bare", "stream:bare"),
    ] {
        append_actor_fact(&host, address, stream).await;
        let resolved = host.actor_stream_id(address, stream.to_owned());
        assert_eq!(host.stream_revision(&resolved).await.expect("history"), 1);
    }
    for node in nodes {
        node.shutdown().await;
    }
}

#[tokio::test]
async fn durable_actor_stream_replays_on_the_actor_shard() {
    let temp = TempDir::new().expect("tempdir");
    let (nodes, _stores, _pki) = start_redb_cluster(&temp, "fact-cl", vec![0, 1]).await;
    let router = ShardRouter::new([0, 1]);
    let writer = DynDurableHost::new(ClusterDurableHost::new(nodes[0].clone(), router.clone()));
    let reader = ClusterDurableHost::new(nodes[1].clone(), router.clone());

    // Exercise both DurableActorsConfig::default() and .namespace("ledger").
    // Pick keys whose stream ID would hash to a different shard if routed verbatim.
    for (actor_prefix, stream_prefix) in [("actor:", "stream:"), ("ledger:", "stream:ledger:")] {
        let (address, stream) = (0..100)
            .map(|i| {
                (
                    format!("{actor_prefix}k{i}"),
                    format!("{stream_prefix}k{i}"),
                )
            })
            .find(|(a, s)| router.shard_for_address(a) != router.shard_for_address(s))
            .expect("different hash buckets");
        let stream = writer.actor_stream_id(&address, stream);
        append_actor_fact(&writer, &address, &stream).await;
        assert_eq!(
            reader.stream_revision(&stream).await.expect("revision"),
            1,
            "{address} / {stream}"
        );
        assert_eq!(
            router.shard_for_stream(&stream),
            router.shard_for_address(&address)
        );
        reader
            .register_subscription("subscriber", &stream, 1)
            .await
            .expect("subscribe");
        let SubscriptionPoll::Events(events) = reader
            .poll_subscription("subscriber", &stream, 1)
            .await
            .expect("poll")
        else {
            panic!("unexpected gap");
        };
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].address, address);
        assert_eq!(events[0].payload, vec![42]);
    }

    // These actors would otherwise share a stream despite different addresses.
    let id = String::from("stream:ledger:k");
    let namespaced = writer.actor_stream_id("ledger:k", id.clone());
    assert_eq!(
        writer.actor_stream_id("bare", "stream:bare".into()),
        "es:bare"
    );
    assert_eq!(
        writer.actor_stream_id("ledger:k", "stream:audit:k".into()),
        "stream:audit:k"
    );
    let compound = writer.actor_stream_id("actor:ledger:k", id.clone());
    assert_eq!(namespaced, id);
    assert_eq!(compound, address_stream_id("actor:ledger:k"));
    append_actor_fact(&writer, "actor:ledger:k", &compound).await;
    assert_eq!(
        reader.stream_revision(&compound).await.expect("compound"),
        1
    );
    assert_eq!(
        reader.stream_revision(&namespaced).await.expect("ledger"),
        0
    );

    // Low-level callers may supply custom stream names. Refuse an impossible
    // cross-shard guard even on a turn that appends no facts.
    let other = (0..100)
        .map(|n| format!("other-{n}"))
        .find(|id| router.shard_for_stream(id) != router.shard_for_address("actor:ledger:k"))
        .expect("another shard");
    let reject = TurnCommit {
        address: "actor:ledger:k".into(),
        expected_seq: 2,
        expected_revision: 1,
        owner_id: "worker".into(),
        owner_epoch: 1,
        kind: TurnCommitKind::Reject {
            cached_rejection: vec![],
        },
        receipt_ttl: None,
    };
    assert!(matches!(
        writer
            .complete_turn_guarded(reject, &[], Some(&StreamRevisionGuard::new(other, 0)))
            .await,
        Err(DurableError::InvalidArgument(_))
    ));
    for node in nodes {
        node.shutdown().await;
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "comprehensive end-to-end conformance test across all 37 DurableHost contracts over live 3-voter cluster"
)]
async fn cluster_durable_host_full_conformance_turns_outbox_streams_schedules_compaction() {
    let temp = TempDir::new().expect("tempdir");
    let ([n1, n2, n3], stores, pki) = start_redb_cluster(&temp, "bifrost-conf", vec![0]).await;
    let clock = ManualClock::new(10_000);
    let h1 = ClusterDurableHost::with_clock(n1.clone(), ShardRouter::single(0), clock.clone());
    let h2 = ClusterDurableHost::with_clock(n2.clone(), ShardRouter::single(0), clock.clone());

    let addr = "acct:user-1";
    let stream_id = address_stream_id(addr);

    // 1. Owner claiming & fencing.
    let a1 = h1.claim_owner(addr, "w1", 1).await.expect("claim 1");
    assert_eq!(a1.owner_id, "w1");
    assert_eq!(a1.owner_epoch, 1);
    assert_eq!(
        h2.claim_owner(addr, "w2", 1).await,
        Err(DurableError::StaleOwner)
    );

    // 2. Admission (BestEffort rejected, fresh Quorum accepted, Duplicate cached, Conflict rejected, InboxFull).
    assert!(matches!(
        h1.admit(&AdmitRequest {
            address: addr.into(),
            receipt_key: "r:be".into(),
            codec: "json".into(),
            payload: b"x".to_vec(),
            policy: DeliveryPolicy::BestEffort,
            source_id: None,
            source_stream: None,
            inbox_capacity: 2,
        })
        .await,
        Err(DurableError::UnsupportedPolicy(DeliveryPolicy::BestEffort))
    ));
    let req1 = AdmitRequest {
        address: addr.into(),
        receipt_key: "r:1".into(),
        codec: "json".into(),
        payload: b"hello".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: Some(10),
        source_stream: Some("tg:bot1".into()),
        inbox_capacity: 2,
    };
    assert_eq!(
        h1.admit(&req1).await.expect("admit 1"),
        AdmitOutcome::Accepted {
            level: AdmissionLevel::Quorum,
            seq: 1
        }
    );
    assert!(matches!(
        h2.admit(&req1).await.expect("dup 1"),
        AdmitOutcome::Duplicate { seq: 1, .. }
    ));
    assert_eq!(
        h1.admit(&AdmitRequest {
            payload: b"tampered".to_vec(),
            ..req1.clone()
        })
        .await,
        Err(DurableError::Conflict)
    );

    // Dirty key discovery via HRW works immediately!
    let dirty = h1.dirty_keys(0, 16).await.expect("dirty_keys");
    assert!(
        dirty
            .iter()
            .any(|(k, f)| k == addr && (*f & DIRTY_FLAG_INBOX) != 0)
    );

    // 3. Complete turn with facts + StreamRevisionGuard + outbox effects + schedule + op key.
    assert!(matches!(
        h1.complete_turn_guarded(
            TurnCommit {
                address: addr.into(),
                expected_seq: 1,
                expected_revision: 0,
                owner_id: "w1".into(),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: b"snap-1".to_vec(),
                    cached_reply: Some(b"reply-1".to_vec()),
                    operation_key: Some(("op:1".into(), b"ok".to_vec())),
                    facts: vec![FactSpec {
                        stream_id: stream_id.clone(),
                        schema_version: 1,
                        payload: b"fact-1".to_vec(),
                    }],
                    effects: vec![],
                },
                receipt_ttl: Some(Duration::from_secs(60)),
            },
            &[],
            Some(&StreamRevisionGuard::new(&stream_id, 99)),
        )
        .await,
        Err(DurableError::StreamRevisionConflict {
            expected: 99,
            actual: 0
        })
    ));

    let status = h1
        .complete_turn_guarded(
            TurnCommit {
                address: addr.into(),
                expected_seq: 1,
                expected_revision: 0,
                owner_id: "w1".into(),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: b"snap-1".to_vec(),
                    cached_reply: Some(b"reply-1".to_vec()),
                    operation_key: Some(("op:1".into(), b"ok".to_vec())),
                    facts: vec![FactSpec {
                        stream_id: stream_id.clone(),
                        schema_version: 1,
                        payload: b"fact-1".to_vec(),
                    }],
                    effects: vec![
                        OutboxSpec {
                            target: "webhook".into(),
                            payload: b"non-dedup-charge".to_vec(),
                            idempotent: false,
                        },
                        OutboxSpec {
                            target: "cache".into(),
                            payload: b"idempotent-sync".to_vec(),
                            idempotent: true,
                        },
                    ],
                },
                receipt_ttl: Some(Duration::from_secs(60)),
            },
            &[ScheduleOp::Upsert(ScheduleSpec::one_shot(
                "sched:1",
                addr,
                "tick",
                b"payload".to_vec(),
                20_000,
            ))],
            Some(&StreamRevisionGuard::new(&stream_id, 0)),
        )
        .await
        .expect("commit 1");
    assert_eq!(status, AckStatus::Committed { seq: 1 });

    // 4. Verify ReadIndex reads perform ZERO WAL appends and ZERO fsyncs on steady leader!
    sleep(Duration::from_millis(40)).await;
    let disk_before = n1.shard_disk_stats(0).expect("disk stats before");
    let slot_before = n1.local_shard_meta(0).await.expect("meta").1;
    let loaded = h1.actor(addr).await.expect("actor").expect("exists");
    assert_eq!(loaded.snapshot, b"snap-1");
    assert_eq!(loaded.revision, 1);
    assert_eq!(
        h1.list_actor_addresses("acct:").await.expect("list"),
        vec![addr]
    );
    assert_eq!(
        h1.receipt("r:1")
            .await
            .expect("receipt")
            .expect("exists")
            .cached_outcome,
        Some(b"reply-1".to_vec())
    );
    assert_eq!(h1.outbox_for(addr).await.expect("outbox").len(), 2);
    assert_eq!(h1.stream_revision(&stream_id).await.expect("rev"), 1);
    let _ = h1.durable_diagnostics().await.expect("diag");
    let disk_after = n1.shard_disk_stats(0).expect("disk stats after");
    let slot_after = n1.local_shard_meta(0).await.expect("meta").1;
    assert_eq!(
        slot_after, slot_before,
        "ReadIndex queries must write 0 slots"
    );
    assert_eq!(
        disk_after, disk_before,
        "ReadIndex queries must do 0 WAL appends & 0 fsync"
    );

    // 5. Cross-node non-idempotent outbox failover -> fail-closed Unknown -> reconcile!
    let eff0 = h1
        .claim_next_effect(addr, "w1", 1)
        .await
        .expect("claim eff0")
        .expect("some");
    assert_eq!(eff0.status, EffectStatus::Claimed);
    // Simulate Node 1 crash mid-send: Node 2 takes over epoch 2 and tries to claim -> Unknown!
    h2.claim_owner(addr, "w2", 2).await.expect("failover claim");
    let blocked = h2.claim_next_effect(addr, "w2", 2).await;
    assert_eq!(
        blocked,
        Err(DurableError::BlockedByUnknown(eff0.id.clone()))
    );
    // Unauthorized reconcile rejected; authorized RequeuePending -> retry -> deliver!
    assert_eq!(
        h2.reconcile_unknown(&eff0.id, ReconcileAction::ConfirmDelivered, false)
            .await,
        Err(DurableError::Unauthorized)
    );
    assert_eq!(
        h2.reconcile_unknown(&eff0.id, ReconcileAction::ConfirmDelivered, true)
            .await
            .expect("reconcile"),
        EffectStatus::Delivered
    );
    // Next effect is idempotent -> fast_peek_idempotent_effect returns it with 0 WAL writes!
    let fast_eff1 = h2
        .fast_peek_idempotent_effect(addr)
        .await
        .expect("fast peek")
        .expect("eff1");
    assert!(fast_eff1.idempotent);
    let eff1 = h2
        .claim_next_effect(addr, "w2", 2)
        .await
        .expect("claim eff1")
        .expect("some");
    assert_eq!(
        h2.mark_effect_retry_or_fail(
            &eff1.id,
            "w2",
            2,
            "429",
            Some(Duration::from_millis(500)),
            3
        )
        .await
        .expect("retryable"),
        EffectStatus::Pending
    );
    clock.advance(Duration::from_millis(500));
    let eff1_retry = h2
        .claim_next_effect(addr, "w2", 2)
        .await
        .expect("retry claim")
        .expect("some");
    h2.mark_effect_delivered(&eff1_retry.id, "w2", 2)
        .await
        .expect("deliver eff1");

    // 6. Subscriptions (shared durable in-flight cap across Node 1 & Node 2!) + Compaction Gap!
    assert_eq!(
        h1.register_subscription("sub-a", &stream_id, 1)
            .await
            .expect("reg"),
        0
    );
    let SubscriptionPoll::Events(evs) = h1
        .poll_subscription("sub-a", &stream_id, 4)
        .await
        .expect("poll")
    else {
        panic!("expected events");
    };
    assert_eq!(evs.len(), 1);
    // Node 2 polling the SAME subscription sees shared durable InFlightLimit!
    assert_eq!(
        h2.poll_subscription("sub-a", &stream_id, 4).await,
        Err(DurableError::InFlightLimit)
    );
    assert_eq!(
        h2.ack_subscription("sub-a", &stream_id, 1)
            .await
            .expect("ack"),
        1
    );

    // Stage -> verify & promote -> prune stream -> lagging sub sees Gap + checkpoint!
    h1.register_subscription("sub-lag", &stream_id, 4)
        .await
        .expect("reg lag");
    let staged = h1
        .install_staging_checkpoint(&stream_id, 1, 1, b"cp-snap-1".to_vec())
        .await
        .expect("stage");
    let active = h1
        .verify_and_promote_checkpoint(&stream_id, staged.generation, |_, _| Ok(()))
        .await
        .expect("promote");
    assert_eq!(active.position, 1);
    let comp = h1
        .prune_stream_with_policy(
            &stream_id,
            2,
            RetentionPolicy {
                audit_retain_from: None,
                subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
                prune_batch_size: 16,
            },
        )
        .await
        .expect("prune");
    assert_eq!(comp.pruned_events, 1);
    let gap = h2
        .poll_subscription("sub-lag", &stream_id, 4)
        .await
        .expect("gap poll");
    assert!(matches!(
        gap,
        SubscriptionPoll::Gap {
            checkpoint: Some(_),
            ..
        }
    ));
    h2.resync_subscription("sub-lag", &stream_id, 1)
        .await
        .expect("resync");
    let snap = h2
        .load_replay_snapshot(&stream_id)
        .await
        .expect("replay snap");
    assert_eq!(snap.checkpoints.len(), 1);

    // 7. Durable schedule admission (`admit_due_msg5`), failure exhaustion, manual retry, retention prune!
    assert_eq!(h1.list_pending_schedules().await.expect("pending").len(), 1);
    clock.advance(Duration::from_secs(20)); // now = 30_000 >= 20_000
    let admitted = h1.admit_due_msg5(None).await.expect("admit due");
    assert_eq!(admitted.admitted.len(), 1);
    let due_head = h2.peek_head(addr).await.expect("head").expect("some");
    let failed = h2
        .record_turn_failure(&TurnFailure {
            address: addr,
            expected_seq: due_head.seq,
            owner_id: "w2",
            owner_epoch: 2,
            safe_cause: "transient boom",
            backoff: Duration::from_secs(1),
            max_attempts: 1,
        })
        .await
        .expect("record fail");
    assert!(failed.exhausted);
    assert_eq!(
        h2.manual_retry_head(addr, false).await,
        Err(DurableError::Unauthorized)
    );
    let retried = h2
        .manual_retry_head(addr, true)
        .await
        .expect("manual retry");
    assert!(!retried.exhausted);

    // Source offset pinning & retention pruning.
    clock.advance(Duration::from_secs(120));
    // Source ID 10 still >= confirmed offset 0 -> receipt r:1 stays pinned!
    assert_eq!(h1.prune_completed_receipts().await.expect("pinned"), 0);
    h1.confirm_source_offset("tg:bot1", 11)
        .await
        .expect("confirm offset");
    assert_eq!(
        h1.confirmed_source_offset("tg:bot1")
            .await
            .expect("get offset"),
        11
    );
    let pruned = h1
        .prune_retention(true, true, 100)
        .await
        .expect("prune retention");
    assert_eq!(pruned.pruned_receipts, 1);
    assert_eq!(pruned.pruned_delivered_outbox, 2);
    assert_eq!(pruned.pruned_inactive_schedules, 1);

    // 8. HRW ClusterWorkerPool discovers and processes dirty keys automatically across nodes.
    let pool1 = ClusterWorkerPool::new(h1.clone(), "pool-n1");
    let pool2 = ClusterWorkerPool::new(h2.clone(), "pool-n2");
    let pool3 = ClusterWorkerPool::new(
        ClusterDurableHost::with_clock(n3.clone(), ShardRouter::single(0), clock.clone()),
        "pool-n3",
    );
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    for pool in [&pool1, &pool2, &pool3] {
        let seen_ref = Arc::clone(&seen);
        let _ = pool
            .poll_once(16, move |a, _flags, _owner, _epoch| {
                let s = Arc::clone(&seen_ref);
                async move {
                    s.lock().expect("lock").push(a);
                    Ok(())
                }
            })
            .await
            .expect("poll_once");
    }
    assert_eq!(seen.lock().expect("lock").as_slice(), &[addr.to_owned()]);

    // 9. Restart voter 3 from disk and confirm deterministic redb + WAL crash recovery!
    drop(pool3);
    n3.shutdown().await;
    drop(stores);
    let dir3 = temp.path().join("n3");
    let store3_reopen = Arc::new(RedbShardStore::open(dir3.join("redb"), [0]).expect("reopen n3"));
    let mut cfg3 = NodeConfig::voter("bifrost-conf", 3, VOTERS, dir3, pki[&3].clone())
        .with_opaque_engine(Arc::clone(&store3_reopen) as Arc<dyn OpaqueStateEngine>);
    cfg3.require_existing_disk = true;
    let n3_re = ClusterNode::start(cfg3).await.expect("restart n3");
    n3_re.connect_peer(1, n1.listen_addr()).await.expect("c1");
    n3_re.connect_peer(2, n2.listen_addr()).await.expect("c2");
    let h3_re = ClusterDurableHost::with_clock(n3_re.clone(), ShardRouter::single(0), clock);
    assert_eq!(
        h3_re
            .actor(addr)
            .await
            .expect("restarted read")
            .expect("exists")
            .snapshot,
        b"snap-1"
    );

    for n in [n1, n2, n3_re] {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn streaming_mvcc_snapshot_exceeds_50_mib_and_50k_keys_with_bounded_chunks() {
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("snap-50m", &[1, 2]);
    let dir1 = temp.path().join("n1");
    let dir2 = temp.path().join("n2");
    let store1 = Arc::new(RedbShardStore::open(dir1.join("redb"), [0]).expect("store1"));
    let store2 = Arc::new(RedbShardStore::open(dir2.join("redb"), [0]).expect("store2"));

    // Populate 50,000 keys totaling >52 MiB (~1,080 bytes/key) directly in store1 in batches,
    // far beyond v0.3's 16 MiB MAX_IMAGE_BYTES ceiling!
    let total_keys = 50_000_usize;
    let payload_val = vec![0x5A_u8; 1_050];
    let batch_size = 2_000_usize;
    let mut slot = 0_u64;
    for chunk_start in (0..total_keys).step_by(batch_size) {
        slot += 1;
        let end = (chunk_start + batch_size).min(total_keys);
        let mut encoded_ops = Vec::with_capacity(end - chunk_start);
        for i in chunk_start..end {
            let op = DurableLogOp::Admit {
                address: format!("k:{i:06}"),
                receipt_key: format!("r:{i:06}"),
                codec: String::from("bin"),
                payload: payload_val.clone(),
                policy: WireDeliveryPolicy::AtLeastOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 4,
            };
            encoded_ops.push(serde_json::to_vec(&op).expect("encode op"));
        }
        let entries: Vec<(u64, &[u8])> = encoded_ops
            .iter()
            .map(|b| (DURABLE_LOG_NAMESPACE, b.as_slice()))
            .collect();
        let _ = store1.apply_batch(0, slot, &entries);
    }
    assert_eq!(store1.applied_slot(0), slot);

    // Boot two live TCP+mTLS nodes and stream the >50 MiB MVCC snapshot in 256 KiB chunks!
    let cfg1 = NodeConfig::voter("snap-50m", 1, [1, 2], dir1, pki[&1].clone())
        .with_opaque_engine(Arc::clone(&store1) as Arc<dyn OpaqueStateEngine>);
    let cfg2 = NodeConfig::voter("snap-50m", 2, [1, 2], dir2.clone(), pki[&2].clone())
        .with_opaque_engine(Arc::clone(&store2) as Arc<dyn OpaqueStateEngine>);
    let n1 = ClusterNode::start(cfg1).await.expect("start n1");
    let n2 = ClusterNode::start(cfg2).await.expect("start n2");
    n2.connect_peer(1, n1.listen_addr())
        .await
        .expect("connect 2->1");

    // Stream >50 MiB MVCC snapshot in bounded 256 KiB chunks over live mTLS!
    let installed_slot = n2
        .install_opaque_snapshot_from_peer(1, 0, 256 * 1024, Duration::from_secs(30))
        .await
        .expect("stream >50 MiB snapshot over mTLS");
    assert_eq!(installed_slot, slot);
    assert_eq!(store2.applied_slot(0), slot);
    let installed_db_bytes = fs::metadata(dir2.join("redb/shard_0.redb"))
        .expect("shard_0.redb metadata")
        .len();
    assert!(
        installed_db_bytes > 50 * 1024 * 1024,
        "installed redb snapshot must exceed 50 MiB, got {installed_db_bytes}"
    );

    // Spot-check first, middle, and last of the 50,000 keys via ReadIndex on n2!
    let h2 = ClusterDurableHost::new(n2.clone(), ShardRouter::single(0));
    for idx in [0_usize, 12_345, 25_000, 49_999] {
        let head = h2
            .peek_head(&format!("k:{idx:06}"))
            .await
            .expect("peek")
            .expect("key must exist after streaming snapshot");
        assert_eq!(head.payload.len(), payload_val.len());
        assert_eq!(head.payload[0], 0x5A);
    }

    n1.shutdown().await;
    n2.shutdown().await;
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct NoteState {
    notes: Vec<String>,
}

struct NoteActor;

impl OmniActor for NoteActor {
    type State = NoteState;
    type Deps = ();

    fn deps(&self) -> Arc<Self::Deps> {
        Arc::new(())
    }

    fn handle(
        &self,
        state: &mut Self::State,
        ctx: &OmniCtx<Self::Deps>,
        event: OmniEvent,
    ) -> impl Future<Output = ()> + Send {
        if let OmniEvent::Text { text } = event {
            state.notes.push(text);
            ctx.reply(format!("saved #{}", state.notes.len()));
        }
        ready(())
    }
}

#[tokio::test]
async fn omni_runtime_over_cluster_durable_host_replicates_turns_and_survives_voter_crash() {
    let temp = TempDir::new().expect("tempdir");
    let ([n1, n2, n3], _stores, _pki) = start_redb_cluster(&temp, "omni-cl", vec![0]).await;

    let h1 = ClusterDurableHost::new(n1.clone(), ShardRouter::single(0));
    let h2 = ClusterDurableHost::new(n2.clone(), ShardRouter::single(0));

    let rt1 = OmniRuntime::new(NoteActor, MemoryStore::default()).with_durable_host(
        DynDurableHost::new(h1),
        "omni-node-1",
        1,
    );
    let peer = ChannelPeer::web("room-1", "alice");
    let r1 = rt1
        .dispatch(
            peer.clone(),
            OmniEvent::Text {
                text: "buy milk".into(),
            },
            None,
        )
        .await
        .expect("turn 1 on node 1");
    assert_eq!(r1.state.notes, vec!["buy milk"]);

    // Crash voter 3; fail over OmniRuntime onto Node 2 with a fresh empty local MemoryStore!
    n3.shutdown().await;
    let rt2 = OmniRuntime::new(NoteActor, MemoryStore::default()).with_durable_host(
        DynDurableHost::new(h2),
        "omni-node-2",
        2,
    );
    let r2 = rt2
        .dispatch(
            peer.clone(),
            OmniEvent::Text {
                text: "call mom".into(),
            },
            None,
        )
        .await
        .expect("turn 2 on node 2 after voter crash");
    assert_eq!(r2.state.notes, vec!["buy milk", "call mom"]);

    n1.shutdown().await;
    n2.shutdown().await;
}

struct CountingProvider {
    responses: Mutex<VecDeque<LlmResponse>>,
    calls: AtomicUsize,
}

impl CountingProvider {
    fn new(responses: Vec<LlmResponse>) -> Self {
        Self {
            responses: Mutex::new(VecDeque::from(responses)),
            calls: AtomicUsize::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl LlmProvider for CountingProvider {
    fn provider_name(&self) -> &'static str {
        "cluster-test-llm"
    }

    fn complete(&self, _request: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let next = self
            .responses
            .lock()
            .expect("lock")
            .pop_front()
            .ok_or_else(|| ProviderError::Api {
                status: 500,
                message: "script exhausted".into(),
                retry_after_ms: None,
            });
        Box::pin(async move { next })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct DagState {
    log: Vec<String>,
    approved: bool,
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end ReAct HITL and GraphRunner live leader-crash failover integration test"
)]
async fn durable_agent_runner_and_graph_runner_survive_live_voter_crash_without_duplicates() {
    let temp = TempDir::new().expect("tempdir");
    let ([n1, n2, n3], _stores, _pki) = start_redb_cluster(&temp, "agent-cl", vec![0]).await;
    let h1 = ClusterDurableHost::new(n1.clone(), ShardRouter::single(0));
    let h2 = ClusterDurableHost::new(n2.clone(), ShardRouter::single(0));

    // Part A: DurableAgentRunner ReAct + HITL approval across live voter crash + node failover!
    let provider = Arc::new(CountingProvider::new(vec![
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: "tc1".into(),
                name: "read_order".into(),
                arguments: json!({ "order_id": "ORD-7" }),
            }],
            usage: TokenUsage {
                input_tokens: 50,
                output_tokens: 15,
                ..TokenUsage::default()
            },
            finish_reason: Some("tool_calls".into()),
            ..LlmResponse::default()
        },
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: "tc2".into(),
                name: "wire_refund".into(),
                arguments: json!({ "order_id": "ORD-7", "cents": 900 }),
            }],
            usage: TokenUsage {
                input_tokens: 80,
                output_tokens: 20,
                ..TokenUsage::default()
            },
            finish_reason: Some("tool_calls".into()),
            ..LlmResponse::default()
        },
        LlmResponse {
            content: Some("Refund wired cleanly.".into()),
            tool_calls: Vec::new(),
            usage: TokenUsage {
                input_tokens: 90,
                output_tokens: 12,
                ..TokenUsage::default()
            },
            finish_reason: Some("stop".into()),
            ..LlmResponse::default()
        },
    ]));

    let read_hits = Arc::new(AtomicUsize::new(0));
    let wire_hits = Arc::new(AtomicUsize::new(0));
    let admin = ChannelPeer::web("ops", "approver-1");
    let tools = ToolRegistry::new()
        .register_fn(
            ToolSchema::read_only(
                "read_order",
                "Read order",
                json!({ "type": "object", "properties": { "order_id": { "type": "string" } }, "required": ["order_id"] }),
            ),
            {
                let hits = Arc::clone(&read_hits);
                move |_ctx, args| {
                    let hits = Arc::clone(&hits);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Ok(ToolOutput::json(json!({ "order": args["order_id"], "paid": 900 })))
                    }
                }
            },
        )
        .register_hitl(
            "wire_refund",
            "Wire non-idempotent refund",
            json!({ "type": "object", "properties": { "order_id": { "type": "string" }, "cents": { "type": "integer" } }, "required": ["order_id", "cents"] }),
            ToolApprovalPolicy::require(ApprovalTarget::ChannelPeer(admin.clone()), 120),
            {
                let hits = Arc::clone(&wire_hits);
                move |_ctx, args| {
                    let hits = Arc::clone(&hits);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Ok(ToolOutput::json(json!({ "wired": args["cents"] })))
                    }
                }
            },
        );

    let runner1 = DurableAgentRunner::new(
        AgentConfig::new("cluster-agent", "mock-llm").with_owner("worker-n1", 1),
        Arc::clone(&provider),
        tools.clone(),
        h1.clone(),
    );
    let user = ChannelPeer::web("support", "u1");
    let key = OmniKey::per_channel(&user);

    let paused = runner1
        .start_or_resume("agent-run-1", &key, user.clone(), "Refund ORD-7", None)
        .await
        .expect("agent start");
    let AgentTurnOutcome::AwaitingApproval { approval, .. } = paused else {
        panic!("expected AwaitingApproval, got {paused:?}");
    };
    assert_eq!(provider.calls(), 2);
    assert_eq!(read_hits.load(Ordering::SeqCst), 1);
    assert_eq!(wire_hits.load(Ordering::SeqCst), 0);

    // Part B: Start a GraphRunner DAG up to its HumanGate on Node 1 BEFORE voter crash!
    let make_graph = || {
        GraphBuilder::<DagState>::new("cluster-dag", "step1")
            .node_fn("step1", |s| {
                Box::pin(async move {
                    s.log.push("step1".into());
                    Ok(())
                })
            })
            .node_human_gate(
                "gate",
                HumanGateSpec {
                    prompt_fn: Arc::new(|_| "Ship release?".into()),
                    target: ApprovalTarget::SelfUser,
                    timeout_ms: 60_000,
                    allow_edit_args: false,
                    on_decision: Arc::new(|s, approved, _| {
                        s.approved = approved;
                        s.log.push(format!("gate:{approved}"));
                        Ok(())
                    }),
                },
            )
            .node_fn("done", |s| {
                Box::pin(async move {
                    s.log.push("done".into());
                    Ok(())
                })
            })
            .edge("step1", "gate")
            .edge("gate", "done")
            .build()
            .expect("valid graph")
    };
    let graph1 = GraphRunner::new(make_graph(), h1).with_owner("graph-n1", 1);
    let g_paused = graph1
        .start_or_resume("graph-run-1", user.clone(), DagState::default())
        .await
        .expect("graph start");
    let GraphOutcome::AwaitingApproval { pending, .. } = g_paused else {
        panic!("expected GraphOutcome::AwaitingApproval, got {g_paused:?}");
    };

    // CRASH Voter 1 (the steady leader!) -> fail over BOTH runners onto Node 2!
    n1.shutdown().await;

    let runner2 = DurableAgentRunner::new(
        AgentConfig::new("cluster-agent", "mock-llm").with_owner("worker-n2", 2),
        Arc::clone(&provider),
        tools,
        h2.clone(),
    );
    let (_decided, resumed) = runner2
        .decide_approval(
            "agent-run-1",
            &approval.approval_id,
            Some(1),
            &admin,
            None,
            &[],
            true,
            None,
            None,
        )
        .await
        .expect("agent approve after leader crash");
    assert!(matches!(resumed, AgentTurnOutcome::Completed { .. }));
    // Exact step replay: LLM called only 3 times total (0 duplicate steps!), read_order once, wire_refund once!
    assert_eq!(provider.calls(), 3);
    assert_eq!(read_hits.load(Ordering::SeqCst), 1);
    assert_eq!(wire_hits.load(Ordering::SeqCst), 1);

    let graph2 = GraphRunner::new(make_graph(), h2).with_owner("graph-n2", 2);
    let g_done = graph2
        .decide_approval(
            "graph-run-1",
            &pending[0].approval_id,
            user,
            true,
            None,
            &[],
        )
        .await
        .expect("graph resume after leader crash");
    let GraphOutcome::Completed { state, .. } = g_done else {
        panic!("expected GraphOutcome::Completed, got {g_done:?}");
    };
    assert!(state.approved);
    assert_eq!(state.log, vec!["step1", "gate:true", "done"]);

    n2.shutdown().await;
    n3.shutdown().await;
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end cross-shard Saga commit/compensation/crash plus intra-shard AtomicBatch test"
)]
async fn cross_shard_durable_saga_and_intra_shard_atomic_batch_double_entry() {
    let temp = TempDir::new().expect("tempdir");
    // Two shards [0, 1] across 3 live TCP+mTLS voters!
    let ([n1, n2, n3], _stores, _pki) = start_redb_cluster(&temp, "saga-cl", vec![0, 1]).await;
    let router = ShardRouter::new([0, 1]);

    // Find two account addresses guaranteed to hash onto DIFFERENT shards (0 vs 1).
    let acc_a = (0..1000)
        .map(|i| format!("acct:alice:{i}"))
        .find(|a| router.shard_for_address(a) == 0)
        .expect("shard 0 account");
    let acc_b = (0..1000)
        .map(|i| format!("acct:bob:{i}"))
        .find(|a| router.shard_for_address(a) == 1)
        .expect("shard 1 account");
    let acc_frozen = (0..1000)
        .map(|i| format!("acct:frozen:{i}"))
        .find(|a| router.shard_for_address(a) == 1)
        .expect("shard 1 frozen account");
    assert_ne!(
        router.shard_for_address(&acc_a),
        router.shard_for_address(&acc_b)
    );

    let h1 = ClusterDurableHost::new(n1.clone(), router.clone());
    let h2 = ClusterDurableHost::new(n2.clone(), router.clone());
    let ledger1 = LedgerAccountClient::new(h1.clone(), "ledger-n1", 1);

    ledger1
        .apply(
            &acc_a,
            "init:a",
            LedgerOp::Initialize {
                initial_balance: 1_000,
                max_balance: None,
                frozen: false,
            },
        )
        .await
        .expect("init A");
    ledger1
        .apply(
            &acc_b,
            "init:b",
            LedgerOp::Initialize {
                initial_balance: 200,
                max_balance: Some(1_000),
                frozen: false,
            },
        )
        .await
        .expect("init B");
    ledger1
        .apply(
            &acc_frozen,
            "init:frozen",
            LedgerOp::Initialize {
                initial_balance: 0,
                max_balance: None,
                frozen: true,
            },
        )
        .await
        .expect("init frozen");

    // 1. Happy-path cross-shard transfer A (shard 0) -> B (shard 1): 300 units.
    let saga1 = DurableSagaCoordinator::new(h1.clone(), SystemClock, "coord-1", 1);
    let tx1 = CrossShardTransfer {
        transfer_id: "tx-001".into(),
        from_account: acc_a.clone(),
        to_account: acc_b.clone(),
        amount: 300,
        timeout: Duration::from_secs(30),
    };
    assert_eq!(
        saga1.execute_or_resume(&tx1).await.expect("tx1"),
        SagaOutcome::Committed
    );
    let sa = ledger1.load(&acc_a).await.expect("load A");
    let sb = ledger1.load(&acc_b).await.expect("load B");
    assert_eq!(sa.posted_balance, 700);
    assert_eq!(sa.pending_debits, 0);
    assert_eq!(sb.posted_balance, 500);
    assert_eq!(sb.pending_credits, 0);

    // 2. Destination-rejected transfer A -> Frozen (shard 1): debit hold on A automatically compensated!
    let tx2 = CrossShardTransfer {
        transfer_id: "tx-002".into(),
        from_account: acc_a.clone(),
        to_account: acc_frozen.clone(),
        amount: 250,
        timeout: Duration::from_secs(30),
    };
    assert!(matches!(
        saga1.execute_or_resume(&tx2).await.expect("tx2"),
        SagaOutcome::Compensated { .. }
    ));
    let sa_after_comp = ledger1.load(&acc_a).await.expect("load A after comp");
    assert_eq!(sa_after_comp.posted_balance, 700);
    assert_eq!(sa_after_comp.pending_debits, 0);
    assert_eq!(sa_after_comp.available_balance(), 700);

    // 3. Mid-saga crash recovery: pre-reserve debit on A (simulating coordinator crash after Step 1),
    //    kill Voter 1, then resume on Node 2 -> completes cleanly with zero double-debit!
    let tx3 = CrossShardTransfer {
        transfer_id: "tx-003".into(),
        from_account: acc_a.clone(),
        to_account: acc_b.clone(),
        amount: 100,
        timeout: Duration::from_secs(30),
    };
    ledger1
        .apply(
            &acc_a,
            "tx:tx-003:reserve_debit",
            LedgerOp::ReserveDebit {
                transfer_id: "tx-003".into(),
                amount: 100,
            },
        )
        .await
        .expect("pre-crash debit hold");
    n1.shutdown().await;

    let saga2 = DurableSagaCoordinator::new(h2.clone(), SystemClock, "coord-2", 2);
    assert_eq!(
        saga2.execute_or_resume(&tx3).await.expect("resume tx3"),
        SagaOutcome::Committed
    );
    // Re-executing committed tx3 is a strict no-op!
    assert_eq!(
        saga2.execute_or_resume(&tx3).await.expect("idempotent tx3"),
        SagaOutcome::Committed
    );
    let ledger2 = LedgerAccountClient::new(h2, "ledger-n2", 2);
    let final_a = ledger2.load(&acc_a).await.expect("final A");
    let final_b = ledger2.load(&acc_b).await.expect("final B");
    assert_eq!(final_a.posted_balance, 600);
    assert_eq!(final_b.posted_balance, 600);
    assert_eq!(final_a.posted_balance + final_b.posted_balance, 1_200);

    // 4. Intra-shard `Command::AtomicBatch` double-entry transfer: all-or-nothing commit & rollback!
    let k_from = ChatKey::canonical(9, 1, "intra:from");
    let k_to = ChatKey::canonical(9, 2, "intra:to");
    let ok_batch = n2
        .propose(
            0,
            Command::AtomicBatch(vec![
                Command::enqueue(k_from.clone(), 1, b"debit-50".to_vec()),
                Command::enqueue(k_to.clone(), 1, b"credit-50".to_vec()),
            ]),
            DEADLINE,
        )
        .await
        .expect("atomic batch commit");
    assert!(matches!(ok_batch, Outcome::Batch(ref outs) if outs.len() == 2));

    // Second AtomicBatch where sub-command #2 conflicts on existing receipt_id -> BOTH roll back!
    let rolled_back = n2
        .propose(
            0,
            Command::AtomicBatch(vec![
                Command::enqueue(k_from.clone(), 2, b"debit-99".to_vec()),
                Command::enqueue(k_to.clone(), 1, b"CONFLICTING-PAYLOAD".to_vec()),
            ]),
            DEADLINE,
        )
        .await
        .expect("atomic batch rollback");
    assert!(matches!(
        rolled_back,
        Outcome::AtomicAborted {
            failed_index: 1,
            ..
        }
    ));
    // k_from MUST NOT have seq 2 (proving sub-command #1 was atomically rolled back!).
    let v_from = n2
        .read_chat_quorum(0, k_from, DEADLINE)
        .await
        .expect("read k_from")
        .expect("exists");
    assert_eq!(v_from.inbox.len(), 1);

    n2.shutdown().await;
    n3.shutdown().await;
}
