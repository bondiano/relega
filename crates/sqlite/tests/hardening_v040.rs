//! Phase 4.2 SQLite & Memory `DurableHost` hardening tests:
//! 1. Secondary indexes verified via `EXPLAIN QUERY PLAN`.
//! 2. `prune_delivered_outbox`, `prune_domain_operations`, and `prune_inactive_schedules`
//!    across `MemoryDurableHost`, `SqliteDurableHost`, and `AsyncSqliteDurableHost`.
//! 3. Bounded `AsyncSqliteDurableHost` write queue backpressure returning `StorageError::Overloaded`.

use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_core::messaging::DeliveryPolicy;
use relega_sqlite::{AsyncSqliteDurableHost, GroupCommitConfig, SqliteDurableHost};
use relega_storage::{
    AdmitRequest, DurableError, DurableHost, ManualClock, MemoryDurableHost, OutboxSpec,
    ScheduleSpec, StorageError, TurnCommit, TurnCommitKind,
};
use rusqlite::Connection;
use tempfile::TempDir;

async fn seed_pruning_fixture<H: DurableHost>(host: &H) {
    let _ = host.claim_owner("a:1", "w1", 1).await.expect("claim");
    for i in 1_u8..=3 {
        let seq = u64::from(i);
        let _ = host
            .admit(&AdmitRequest {
                address: String::from("a:1"),
                receipt_key: format!("r:{seq}"),
                codec: String::from("bin"),
                payload: vec![i],
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 8,
            })
            .await
            .expect("admit");
        let _ = host
            .complete_turn_guarded(
                TurnCommit {
                    address: String::from("a:1"),
                    expected_seq: seq,
                    expected_revision: seq - 1,
                    owner_id: String::from("w1"),
                    owner_epoch: 1,
                    kind: TurnCommitKind::Commit {
                        schema_version: 1,
                        next_snapshot: vec![i],
                        cached_reply: None,
                        operation_key: Some((format!("op:{seq}"), vec![i])),
                        facts: Vec::new(),
                        effects: vec![OutboxSpec {
                            target: String::from("webhook"),
                            payload: vec![i],
                            idempotent: true,
                        }],
                    },
                    receipt_ttl: None,
                },
                &[],
                None,
            )
            .await
            .expect("commit");
        let eff = host
            .claim_next_effect("a:1", "w1", 1)
            .await
            .expect("claim eff")
            .expect("some eff");
        host.mark_effect_delivered(&eff.id, "w1", 1)
            .await
            .expect("delivered");
    }

    for i in 1..=3 {
        let _ = host
            .upsert_schedule(&ScheduleSpec::one_shot(
                format!("s:{i}"),
                "a:1",
                "h",
                Vec::new(),
                50_000,
            ))
            .await
            .expect("upsert");
        if i <= 2 {
            assert!(
                host.cancel_schedule(&format!("s:{i}"))
                    .await
                    .expect("cancel")
            );
        }
    }
}

async fn verify_pruning_contract<H: DurableHost>(host: &H) {
    seed_pruning_fixture(host).await;

    // Bounded pruning: limit=2 removes exactly 2 of 3 delivered outbox rows, then 1 remains.
    assert_eq!(host.prune_delivered_outbox(2).await.expect("prune ob 1"), 2);
    assert_eq!(host.outbox_for("a:1").await.expect("outbox_for").len(), 1);
    assert_eq!(
        host.prune_delivered_outbox(10).await.expect("prune ob 2"),
        1
    );
    assert!(
        host.outbox_for("a:1")
            .await
            .expect("outbox empty")
            .is_empty()
    );

    // Bounded domain_ops pruning.
    assert_eq!(
        host.prune_domain_operations(2).await.expect("prune ops 1"),
        2
    );
    assert_eq!(
        host.prune_domain_operations(10).await.expect("prune ops 2"),
        1
    );
    assert_eq!(
        host.prune_domain_operations(10).await.expect("prune ops 3"),
        0
    );

    // Bounded inactive schedule pruning leaves active s:3 untouched.
    assert_eq!(
        host.prune_inactive_schedules(1)
            .await
            .expect("prune sched 1"),
        1
    );
    assert_eq!(
        host.prune_inactive_schedules(10)
            .await
            .expect("prune sched 2"),
        1
    );
    assert!(host.schedule("s:3").await.expect("s:3").is_some());
    assert_eq!(
        host.list_pending_schedules().await.expect("pending").len(),
        1
    );
}

#[tokio::test]
async fn pruning_contracts_match_across_memory_sync_sqlite_and_async_sqlite() {
    let mem = MemoryDurableHost::new(ManualClock::new(1_000));
    verify_pruning_contract(&mem).await;

    let sync_sq = SqliteDurableHost::open_in_memory_with_clock(ManualClock::new(1_000))
        .expect("open sync sqlite");
    verify_pruning_contract(&sync_sq).await;

    let temp = TempDir::new().expect("tempdir");
    let db_path = temp.path().join("async_hardening.sqlite");
    let async_sq = AsyncSqliteDurableHost::open_with_clock_and_config(
        &db_path,
        ManualClock::new(1_000),
        GroupCommitConfig::default(),
    )
    .expect("open async sqlite");
    verify_pruning_contract(&async_sq).await;

    // Verify all 4 secondary indexes exist and are chosen by SQLite query planner!
    let conn = Connection::open(&db_path).expect("raw sqlite");
    let plan = |sql: &str| -> String {
        let mut stmt = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .expect("explain");
        let rows: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(3))
            .expect("map")
            .map(|r| r.expect("detail"))
            .collect();
        rows.join(" | ")
    };

    assert!(
        plan("SELECT receipt_key FROM durable_receipts WHERE status = 'committed' AND expires_at_ms <= 100")
            .contains("idx_durable_receipts_status_exp"),
        "receipts expiry query must use idx_durable_receipts_status_exp"
    );
    assert!(
        plan("SELECT address, seq, idx FROM durable_outbox WHERE status = 'delivered' ORDER BY address, seq, idx LIMIT 10")
            .contains("idx_durable_outbox_status_order"),
        "outbox status query must use idx_durable_outbox_status_order"
    );
    assert!(
        plan("SELECT schedule_id FROM durable_timers WHERE active = 1 AND next_run_ms <= 100")
            .contains("idx_durable_timers_active_next"),
        "timers query must use idx_durable_timers_active_next"
    );
    assert!(
        plan("SELECT address, seq FROM durable_inbox WHERE exhausted = 1")
            .contains("idx_durable_inbox_exhausted"),
        "inbox exhausted query must use idx_durable_inbox_exhausted"
    );
}

#[tokio::test]
async fn async_sqlite_bounded_writer_queue_returns_overloaded_under_burst() {
    let temp = TempDir::new().expect("tempdir");
    let db_path = temp.path().join("backpressure.sqlite");
    // Tiny bounded queue (cap = 2) with 40ms linger so a concurrent burst saturates the queue!
    let host = AsyncSqliteDurableHost::open_with_clock_and_config(
        &db_path,
        ManualClock::new(1_000),
        GroupCommitConfig::new()
            .with_max_batch(2)
            .with_linger(Duration::from_millis(40))
            .with_max_pending_writes(2),
    )
    .expect("open");

    let mut handles = Vec::new();
    for i in 0_u64..32 {
        let h = host.clone();
        handles.push(tokio::spawn(async move {
            h.claim_owner(&format!("bp:{i}"), "w", 1).await
        }));
    }

    let mut overloaded = 0_usize;
    let mut succeeded = 0_usize;
    for handle in handles {
        match handle.await.expect("join") {
            Ok(_) => succeeded += 1,
            Err(DurableError::Storage(StorageError::Overloaded)) => overloaded += 1,
            Err(other) => panic!("unexpected error under bounded queue saturation: {other:?}"),
        }
    }
    assert!(succeeded >= 1, "at least one write must succeed");
    assert!(
        overloaded >= 1,
        "burst exceeding max_pending_writes=2 must return StorageError::Overloaded (got {overloaded})"
    );
}
