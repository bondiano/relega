//! `A03`: Command, receipt, outbox, timer, and TTL contract verification for `MemoryDurableHost`,
//! explicitly asserting volatile restart loss vs durable SQLite persistence (see
//! `crates/sqlite/tests/logged_effects.rs` for the matching on-disk SQLite + `AsyncSQLite` run).

use std::time::Duration;

use relega_core::messaging::{AckStatus, DeliveryPolicy};
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableError, DurableHost, EffectStatus, ManualClock,
    MemoryDurableHost, OutboxSpec, ReconcileAction, ScheduleOp, ScheduleSpec, TurnCommit,
    TurnCommitKind,
};

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end A03 MemoryDurableHost contract test covering receipts, TTL pinning, outbox, timers, and volatile restart loss"
)]
async fn a03_memory_provider_verifies_receipts_ttl_outbox_timers_and_explicit_volatile_restart_loss()
 {
    let clock = ManualClock::new(10_000);
    let host = MemoryDurableHost::new(clock.clone());
    let addr = "a03:room:1";

    let actor = host.claim_owner(addr, "node-1", 1).expect("claim owner");
    let req = AdmitRequest {
        address: String::from(addr),
        receipt_key: String::from("a03:rcpt:1"),
        codec: String::from("booking/v1"),
        payload: b"hold-1".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: Some(10),
        source_stream: Some(String::from("ingress-main")),
        inbox_capacity: 8,
    };
    let seq = match host.admit(&req).expect("admit") {
        AdmitOutcome::Accepted { seq, .. } => seq,
        other @ AdmitOutcome::Duplicate { .. } => panic!("expected accepted, got {other:?}"),
    };

    // Mutated payload with same receipt key MUST conflict.
    let mut bad_req = req.clone();
    bad_req.payload = b"hold-mutated".to_vec();
    assert_eq!(host.admit(&bad_req), Err(DurableError::Conflict));

    // Commit snapshot + outbox effect + durable schedule atomically with 5s receipt TTL.
    let status = host
        .complete_turn_guarded(
            TurnCommit {
                address: String::from(addr),
                expected_seq: seq,
                expected_revision: actor.revision,
                owner_id: String::from("node-1"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: b"snap-v1".to_vec(),
                    cached_reply: Some(b"ok-v1".to_vec()),
                    operation_key: None,
                    facts: Vec::new(),
                    effects: vec![OutboxSpec {
                        target: String::from("binding:tg"),
                        payload: b"notify".to_vec(),
                        idempotent: false,
                    }],
                },
                receipt_ttl: Some(Duration::from_secs(5)),
            },
            &[ScheduleOp::Upsert(ScheduleSpec::one_shot(
                "sched-expire-1",
                addr,
                "expire",
                b"expire-1".to_vec(),
                20_000,
            ))],
            None,
        )
        .expect("complete turn");
    assert_eq!(status, AckStatus::Committed { seq });

    // Duplicate within TTL returns cached outcome without new seq.
    assert!(matches!(
        host.admit(&req).expect("dup within ttl"),
        AdmitOutcome::Duplicate {
            status: AckStatus::Committed { .. },
            cached_outcome: Some(_),
            ..
        }
    ));

    // Advance past receipt TTL: still pinned while ingress source_offset <= 10!
    clock.advance(Duration::from_secs(6));
    assert_eq!(
        DurableHost::prune_completed_receipts(&host)
            .await
            .expect("prune pinned"),
        0
    );

    // Advance confirmed source offset past 10 -> receipt prunes cleanly and difference is observable.
    host.confirm_source_offset("ingress-main", 11);
    assert_eq!(
        DurableHost::prune_completed_receipts(&host)
            .await
            .expect("prune unpinned"),
        1
    );
    assert!(host.receipt("a03:rcpt:1").is_none());

    // Outbox Unknown fence + explicit reconcile work identically to SQLite.
    let eff = host
        .claim_next_effect_for_target(addr, "binding:tg", "node-1", 1)
        .expect("claim")
        .expect("effect");
    host.mark_effect_unknown(&eff.id, "node-1", 1, "timeout")
        .expect("mark unknown");
    assert_eq!(
        host.claim_next_effect_for_target(addr, "binding:tg", "node-1", 1),
        Err(DurableError::BlockedByUnknown(eff.id.clone()))
    );
    assert_eq!(
        host.reconcile_unknown(&eff.id, ReconcileAction::ConfirmDelivered, true)
            .expect("reconcile"),
        EffectStatus::Delivered
    );

    // Timer fires when clock reaches 20_000 ms.
    clock.advance(Duration::from_secs(10));
    let due = host.admit_due_msg5(None).expect("admit due");
    assert_eq!(due.admitted.len(), 1);

    // Explicit volatile-restart difference: a fresh MemoryDurableHost loses all volatile state.
    let after_restart = MemoryDurableHost::new(clock);
    assert!(after_restart.actor(addr).is_none());
    assert!(after_restart.outbox_for(addr).is_empty());
    assert!(
        DurableHost::list_pending_schedules(&after_restart)
            .await
            .expect("schedules")
            .is_empty()
    );
}

#[test]
fn k01_distributed_kv_contract_covers_all_operations_counterexamples_and_atomicity_boundaries() {
    use std::hint::black_box;

    use relega_storage::{
        DISTRIBUTED_KV_CONTRACT, KvAtomicityScope, KvConsistencyModel, KvCursorPolicy,
        KvTtlClockModel,
    };

    let contract = black_box(&DISTRIBUTED_KV_CONTRACT);
    assert_eq!(contract.consistency, KvConsistencyModel::LinearizableQuorum);
    assert_eq!(
        contract.ttl_clock,
        KvTtlClockModel::ReplicatedMonotonicLogicalMs
    );
    assert_eq!(
        contract.cursor_policy,
        KvCursorPolicy::OpaqueKeyAndEpochResumeOrInvalidate
    );
    assert!(contract.monotonic_version_across_delete);
    assert!(!contract.quorum_loss_behavior.is_empty());

    let ops = contract.operations;
    assert!(ops.len() >= 6);
    for op in ops {
        assert!(!op.operation.is_empty());
        assert!(
            !op.expected_outcome.is_empty(),
            "missing outcome for {}",
            op.operation
        );
        assert!(
            !op.counterexample.is_empty(),
            "missing counterexample for {}",
            op.operation
        );
    }
    assert!(
        ops.iter()
            .any(|o| o.atomicity == KvAtomicityScope::SingleKeyAtomic)
    );
    assert!(
        ops.iter()
            .any(|o| o.atomicity == KvAtomicityScope::MultiKeyNonTransactionalScan)
    );
    assert!(
        ops.iter()
            .any(|o| o.atomicity == KvAtomicityScope::MultiKeyTransactionUnsupported)
    );
}
