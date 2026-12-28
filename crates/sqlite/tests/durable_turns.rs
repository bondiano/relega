//! End-to-end tests for durable two-transaction turns (including real OS child-process crash
//! matrix and polling gap retention), reliable outbox delivery (memory vs disk, `Unknown`
//! blocking and reconciliation, retry backoff/isolation), and resumable event streams
//! (committed facts, independent subscribers, contiguous prefix ack, compaction gap + resync).

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::future::{Future, ready};
use std::path::Path;
use std::process::{Command, abort};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_core::messaging::{AckStatus, AdmissionLevel, DeliveryPolicy};
use relega_sqlite::{CrashPoint, SqliteDurableHost, TurnFailure};
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableError, EffectStatus, FactSpec, ManualClock,
    MemoryDurableHost, OutboxSpec, ReconcileAction, StreamCheckpoint, SubscriptionPoll, TurnCommit,
    TurnCommitKind,
};
use relega_telegram_client::Execute;
use relega_telegram_client::model::Update;
use relega_telegram_client::requests::GetUpdates;
use relega_tokio::{DurableIngress, IngressAdmission, IngressFuture, Polling, Registry, Retry};
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::sync::Notify;
use tokio::time::timeout;

const CHILD_TEST: &str = "durable_child_worker_entrypoint";

fn spawn_crash_child(db_path: &Path, scenario: &str, crash_at: &str, extra: Option<(&str, &str)>) {
    let exe = env::current_exe().expect("current test exe");
    let mut cmd = Command::new(exe);
    cmd.env_clear()
        .env("RELEGA_CHILD_DB", db_path)
        .env("RELEGA_CHILD_SCENARIO", scenario)
        .env("RELEGA_CHILD_CRASH_AT", crash_at)
        .arg("--exact")
        .arg(CHILD_TEST)
        .arg("--nocapture");
    if let Some((k, v)) = extra {
        cmd.env(k, v);
    }
    let output = cmd.output().expect("spawn crash child");
    assert!(
        !output.status.success(),
        "expected child process to abort at {crash_at}, stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn durable_child_worker_entrypoint() {
    let Ok(db_str) = env::var("RELEGA_CHILD_DB") else {
        return;
    };
    let scenario = env::var("RELEGA_CHILD_SCENARIO").expect("scenario");
    let crash_at = env::var("RELEGA_CHILD_CRASH_AT").expect("crash_at");
    let host = SqliteDurableHost::open(&db_str).expect("open child sqlite");

    match scenario.as_str() {
        "admit" => run_child_admit(&host, &crash_at),
        "complete" => run_child_complete(&host, &crash_at),
        "claim_and_send" => run_child_claim_send(&host, &crash_at),
        other => panic!("unknown child scenario: {other}"),
    }
}

fn run_child_admit(host: &SqliteDurableHost, crash_at: &str) {
    let point = match crash_at {
        "before_admit" => CrashPoint::BeforeAdmitCommit,
        "after_admit" => CrashPoint::AfterAdmitCommit,
        other => panic!("unknown admit crash point: {other}"),
    };
    host.arm_crash_point(Some(point));
    let _ = host.admit(&yes_admit_request(b"yes"));
}

fn run_child_complete(host: &SqliteDurableHost, crash_at: &str) {
    let point = match crash_at {
        "before_complete" => CrashPoint::BeforeCompletionCommit,
        "after_complete" => CrashPoint::AfterCompletionCommit,
        other => panic!("unknown complete crash point: {other}"),
    };
    let epoch: u64 = env::var("RELEGA_CHILD_EPOCH")
        .expect("epoch")
        .parse()
        .expect("u64 epoch");
    let actor = host
        .claim_owner("reg:user-1", "worker-crash", epoch)
        .expect("claim");
    let head = host.peek_head("reg:user-1").expect("peek").expect("head");
    host.arm_crash_point(Some(point));
    let _ = host.complete_turn(TurnCommit {
        address: "reg:user-1".into(),
        expected_seq: head.seq,
        expected_revision: actor.revision,
        owner_id: "worker-crash".into(),
        owner_epoch: epoch,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: br#"{"step":"saved","name":"Anya"}"#.to_vec(),
            cached_reply: Some(b"Done".to_vec()),
            operation_key: Some(("profile:user-1:anya".into(), b"ok".to_vec())),
            facts: vec![],
            effects: vec![OutboxSpec {
                target: "telegram:sendMessage".into(),
                payload: b"Done".to_vec(),
                idempotent: false,
            }],
        },
        receipt_ttl: Some(Duration::from_secs(60)),
    });
}

fn run_child_claim_send(host: &SqliteDurableHost, crash_at: &str) {
    let marker = env::var("RELEGA_SENT_MARKER").expect("sent marker");
    let actor = host
        .claim_owner("reg:user-1", "worker-send", 4)
        .expect("claim");
    if crash_at == "after_claim_before_send" {
        host.arm_crash_point(Some(CrashPoint::AfterEffectClaim));
        let _ = host.claim_next_effect("reg:user-1", "worker-send", actor.owner_epoch);
    } else if crash_at == "after_remote_send" {
        let claimed = host
            .claim_next_effect("reg:user-1", "worker-send", actor.owner_epoch)
            .expect("claim")
            .expect("effect");
        fs::write(&marker, &claimed.payload).expect("record remote send");
        abort();
    }
}

fn yes_admit_request(payload: &[u8]) -> AdmitRequest {
    AdmitRequest {
        address: "reg:user-1".into(),
        receipt_key: "web:user-1:cmd-2".into(),
        codec: "text/v1".into(),
        payload: payload.to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 1,
    }
}

fn seed_confirm_anya(db_path: &Path) {
    let host = SqliteDurableHost::open(db_path).expect("seed open");
    let actor = host.claim_owner("reg:user-1", "seed", 1).expect("claim 1");
    host.admit(&AdmitRequest {
        address: "reg:user-1".into(),
        receipt_key: "web:user-1:cmd-1".into(),
        codec: "text/v1".into(),
        payload: b"Anya".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 2,
    })
    .expect("admit 1");
    host.complete_turn(TurnCommit {
        address: "reg:user-1".into(),
        expected_seq: 1,
        expected_revision: actor.revision,
        owner_id: "seed".into(),
        owner_epoch: 1,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: br#"{"step":"confirm","name":"Anya"}"#.to_vec(),
            cached_reply: Some(b"Save name Anya?".to_vec()),
            operation_key: None,
            facts: vec![],
            effects: vec![],
        },
        receipt_ttl: None,
    })
    .expect("complete 1");
}

#[test]
fn admission_crash_recovery_and_full_inbox_dedup() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("s7_rows12.sqlite3");
    seed_confirm_anya(&db_path);

    // Row 1: crash before admission commit leaves no inbox or receipt row.
    spawn_crash_child(&db_path, "admit", "before_admit", None);
    let host = SqliteDurableHost::open(&db_path).expect("reopen row 1");
    assert!(host.peek_head("reg:user-1").expect("peek").is_none());
    assert!(host.receipt("web:user-1:cmd-2").expect("receipt").is_none());
    drop(host);

    // Row 2: crash after admission commit retains input; retry returns seq=2 even at full inbox.
    spawn_crash_child(&db_path, "admit", "after_admit", None);
    let host = SqliteDurableHost::open(&db_path).expect("reopen row 2");
    let pending = host.pending_for("reg:user-1").expect("pending");
    assert_eq!(pending.len(), 1);
    assert_eq!(
        (pending[0].seq, pending[0].payload.as_slice()),
        (2, b"yes".as_slice())
    );
    assert_eq!(
        host.admit(&yes_admit_request(b"yes")).expect("dup on full"),
        AdmitOutcome::Duplicate {
            seq: 2,
            status: AckStatus::Accepted {
                level: AdmissionLevel::LocalDisk,
                seq: 2
            },
            cached_outcome: None,
        }
    );
    assert_eq!(
        host.admit(&yes_admit_request(b"no")),
        Err(DurableError::Conflict)
    );
}

#[test]
fn completion_and_effect_claim_crash_recovery() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("s7_rows34.sqlite3");
    seed_confirm_anya(&db_path);
    spawn_crash_child(&db_path, "admit", "after_admit", None);

    // Row 3a: crash before completion commit preserves Confirm("Anya") and queued "yes".
    spawn_crash_child(
        &db_path,
        "complete",
        "before_complete",
        Some(("RELEGA_CHILD_EPOCH", "2")),
    );
    {
        let host = SqliteDurableHost::open(&db_path).expect("reopen 3a");
        assert_eq!(
            host.peek_head("reg:user-1")
                .expect("peek")
                .expect("head")
                .seq,
            2
        );
        assert!(host.outbox_for("reg:user-1").expect("outbox").is_empty());
    }

    // Row 3b: crash after completion commit saves Saved("Anya"), op key, and 1 Done intent.
    spawn_crash_child(
        &db_path,
        "complete",
        "after_complete",
        Some(("RELEGA_CHILD_EPOCH", "3")),
    );
    {
        let host = SqliteDurableHost::open(&db_path).expect("reopen 3b");
        assert!(host.peek_head("reg:user-1").expect("peek").is_none());
        let actor = host.actor("reg:user-1").expect("actor").expect("exists");
        assert_eq!(actor.snapshot, br#"{"step":"saved","name":"Anya"}"#);
        assert_eq!(
            host.domain_operation("profile:user-1:anya").expect("op"),
            Some(b"ok".to_vec())
        );
        let outbox = host.outbox_for("reg:user-1").expect("outbox");
        assert_eq!((outbox.len(), outbox[0].status), (1, EffectStatus::Pending));
    }

    // Row 4: crash after remote sendMessage accepted (non-idempotent) -> Unknown, no auto resend.
    let marker = dir.path().join("remote_sent.txt");
    spawn_crash_child(
        &db_path,
        "claim_and_send",
        "after_remote_send",
        Some(("RELEGA_SENT_MARKER", marker.to_str().expect("utf8"))),
    );
    assert_eq!(fs::read(&marker).expect("remote received"), b"Done");

    let host = SqliteDurableHost::open(&db_path).expect("reopen row 4");
    host.claim_owner("reg:user-1", "worker-recover", 5)
        .expect("claim 5");
    let DurableError::BlockedByUnknown(unknown_id) = host
        .claim_next_effect("reg:user-1", "worker-recover", 5)
        .expect_err("must promote unresolved non-idempotent claim to Unknown")
    else {
        panic!("expected BlockedByUnknown");
    };
    assert_eq!(
        host.reconcile_unknown(&unknown_id, ReconcileAction::ConfirmDelivered, false),
        Err(DurableError::Unauthorized)
    );
    assert_eq!(
        host.reconcile_unknown(&unknown_id, ReconcileAction::ConfirmDelivered, true)
            .expect("reconcile"),
        EffectStatus::Delivered
    );
    assert!(
        host.claim_next_effect("reg:user-1", "worker-recover", 5)
            .expect("drained")
            .is_none()
    );
}

fn seed_msg2_two_effects(disk: &SqliteDurableHost<ManualClock>) {
    disk.claim_owner("room:1", "w1", 1).expect("disk claim");
    disk.admit(&AdmitRequest {
        address: "room:1".into(),
        receipt_key: "p1:cmd1".into(),
        codec: "json".into(),
        payload: b"visit:1".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 4,
    })
    .expect("disk admit");
    assert_eq!(
        disk.complete_turn(TurnCommit {
            address: "room:1".into(),
            expected_seq: 1,
            expected_revision: 0,
            owner_id: "w1".into(),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"total=1".to_vec(),
                cached_reply: Some(b"ok:1".to_vec()),
                operation_key: None,
                facts: vec![],
                effects: vec![
                    OutboxSpec {
                        target: "dedup-sink".into(),
                        payload: b"notify:1".to_vec(),
                        idempotent: true,
                    },
                    OutboxSpec {
                        target: "non-idemp-sink".into(),
                        payload: b"email:1".to_vec(),
                        idempotent: false,
                    },
                ],
            },
            receipt_ttl: Some(Duration::from_secs(30)),
        })
        .expect("disk commit"),
        AckStatus::Committed { seq: 1 }
    );
}

#[test]
fn memory_vs_disk_parity_and_policy_rejection() {
    let clock = ManualClock::new(10_000);
    let mem = MemoryDurableHost::new(clock.clone());
    let disk = SqliteDurableHost::open_in_memory_with_clock(clock).expect("sqlite");

    let best_effort = AdmitRequest {
        address: "room:1".into(),
        receipt_key: "sig:1".into(),
        codec: "json".into(),
        payload: b"typing".to_vec(),
        policy: DeliveryPolicy::BestEffort,
        source_id: None,
        source_stream: None,
        inbox_capacity: 4,
    };
    assert_eq!(
        mem.admit(&best_effort),
        Err(DurableError::UnsupportedPolicy(DeliveryPolicy::BestEffort))
    );
    assert_eq!(
        disk.admit(&best_effort),
        Err(DurableError::UnsupportedPolicy(DeliveryPolicy::BestEffort))
    );

    mem.claim_owner("room:1", "w1", 1).expect("mem claim");
    let valid_req = AdmitRequest {
        address: "room:1".into(),
        receipt_key: "p1:cmd1".into(),
        codec: "json".into(),
        payload: b"visit:1".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 4,
    };
    assert_eq!(
        mem.admit(&valid_req).expect("mem admit"),
        AdmitOutcome::Accepted {
            level: AdmissionLevel::Memory,
            seq: 1
        }
    );
    assert_eq!(
        disk.admit(&valid_req).expect("disk admit"),
        AdmitOutcome::Accepted {
            level: AdmissionLevel::LocalDisk,
            seq: 1
        }
    );
    assert_eq!(
        mem.complete_turn(TurnCommit {
            address: "room:1".into(),
            expected_seq: 1,
            expected_revision: 0,
            owner_id: "w1".into(),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"total=1".to_vec(),
                cached_reply: Some(b"ok:1".to_vec()),
                operation_key: None,
                facts: vec![],
                effects: vec![],
            },
            receipt_ttl: Some(Duration::from_secs(30)),
        })
        .expect("mem commit"),
        AckStatus::Committed { seq: 1 }
    );
}

#[test]
fn idempotent_redelivery_and_unknown_blocking() {
    let clock = ManualClock::new(10_000);
    let disk = SqliteDurableHost::open_in_memory_with_clock(clock.clone()).expect("sqlite");
    seed_msg2_two_effects(&disk);

    // Idempotent effect redelivers across handoff with identical permanent EffectId.
    let e0 = disk
        .claim_next_effect("room:1", "w1", 1)
        .expect("claim e0")
        .expect("e0");
    disk.claim_owner("room:1", "w2", 2).expect("handoff w2");
    assert_eq!(
        disk.mark_effect_delivered(&e0.id, "w1", 1),
        Err(DurableError::StaleOwner)
    );
    let e0_retry = disk
        .claim_next_effect("room:1", "w2", 2)
        .expect("reclaim e0")
        .expect("same e0");
    assert_eq!((e0_retry.id.clone(), e0_retry.attempts), (e0.id, 2));
    disk.mark_effect_delivered(&e0_retry.id, "w2", 2)
        .expect("deliver e0");

    // Non-idempotent effect 1 respects backoff then blocks on Unknown.
    let e1 = disk
        .claim_next_effect("room:1", "w2", 2)
        .expect("claim e1")
        .expect("e1");
    assert_eq!(
        disk.mark_effect_retry_or_fail(
            &e1.id,
            "w2",
            2,
            "http_503",
            Some(Duration::from_secs(5)),
            3,
        )
        .expect("backoff"),
        EffectStatus::Pending
    );
    assert!(
        disk.claim_next_effect("room:1", "w2", 2)
            .expect("backoff active")
            .is_none()
    );
    clock.advance(Duration::from_secs(5));
    let e1_again = disk
        .claim_next_effect("room:1", "w2", 2)
        .expect("after backoff")
        .expect("e1");
    disk.mark_effect_unknown(&e1_again.id, "w2", 2, "reset_after_write")
        .expect("unknown");
    assert_eq!(
        disk.claim_next_effect("room:1", "w2", 2),
        Err(DurableError::BlockedByUnknown(e1_again.id))
    );
}

#[test]
fn exhausted_key_isolates_siblings_and_manual_recovery_checks_auth() {
    let clock = ManualClock::new(10_000);
    let disk = SqliteDurableHost::open_in_memory_with_clock(clock).expect("sqlite");
    disk.claim_owner("room:1", "w1", 1).expect("claim 1");
    disk.claim_owner("room:2", "w1", 1).expect("claim 2");

    disk.admit(&AdmitRequest {
        address: "room:1".into(),
        receipt_key: "p1:flaky".into(),
        codec: "json".into(),
        payload: b"flaky".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 4,
    })
    .expect("admit flaky");
    let failed = disk
        .record_turn_failure(&TurnFailure {
            address: "room:1",
            expected_seq: 1,
            owner_id: "w1",
            owner_epoch: 1,
            safe_cause: "downstream_timeout",
            backoff: Duration::from_secs(1),
            max_attempts: 1,
        })
        .expect("exhaust");
    assert!(failed.exhausted);

    // Sibling room:2 stays responsive and records a typed refusal.
    disk.admit(&AdmitRequest {
        address: "room:2".into(),
        receipt_key: "p2:cmd1".into(),
        codec: "json".into(),
        payload: b"empty".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 4,
    })
    .expect("admit room 2");
    assert_eq!(
        disk.complete_turn(TurnCommit {
            address: "room:2".into(),
            expected_seq: 1,
            expected_revision: 0,
            owner_id: "w1".into(),
            owner_epoch: 1,
            kind: TurnCommitKind::Reject {
                cached_rejection: b"empty_group".to_vec(),
            },
            receipt_ttl: None,
        })
        .expect("reject room 2"),
        AckStatus::Rejected { seq: 1 }
    );
    assert_eq!(
        disk.manual_retry_head("room:1", false),
        Err(DurableError::Unauthorized)
    );
    assert!(
        !disk
            .manual_retry_head("room:1", true)
            .expect("retry")
            .exhausted
    );
}

fn seed_msg3_stream(host: &SqliteDurableHost<ManualClock>) -> u64 {
    host.claim_owner("room:lobby", "w1", 1).expect("claim");
    for id in 1..=4_u64 {
        host.admit(&AdmitRequest {
            address: "room:lobby".into(),
            receipt_key: format!("cmd:{id}"),
            codec: "json".into(),
            payload: format!("v{id}").into_bytes(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .expect("admit");
    }
    let mut rev = 0_u64;
    let mut total = 0_u64;
    for seq in 1..=4_u64 {
        if seq == 2 {
            assert_eq!(
                host.complete_turn(TurnCommit {
                    address: "room:lobby".into(),
                    expected_seq: seq,
                    expected_revision: rev,
                    owner_id: "w1".into(),
                    owner_epoch: 1,
                    kind: TurnCommitKind::Reject {
                        cached_rejection: b"empty".to_vec(),
                    },
                    receipt_ttl: None,
                })
                .expect("reject #2"),
                AckStatus::Rejected { seq: 2 }
            );
            continue;
        }
        total += seq;
        host.complete_turn(TurnCommit {
            address: "room:lobby".into(),
            expected_seq: seq,
            expected_revision: rev,
            owner_id: "w1".into(),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: total.to_le_bytes().to_vec(),
                cached_reply: None,
                operation_key: None,
                facts: vec![FactSpec {
                    stream_id: "stream:lobby".into(),
                    schema_version: 1,
                    payload: json!({"delta": seq, "total": total})
                        .to_string()
                        .into_bytes(),
                }],
                effects: vec![],
            },
            receipt_ttl: None,
        })
        .expect("commit");
        rev += 1;
    }
    total
}

#[test]
fn committed_facts_independent_consumers_prefix_ack_and_compaction_gap_resync() {
    let host = SqliteDurableHost::open_in_memory_with_clock(ManualClock::new(1_000)).expect("db");
    let running_total = seed_msg3_stream(&host);

    host.register_subscription("sub-fast", "stream:lobby", 2)
        .expect("reg fast");
    host.register_subscription("sub-slow", "stream:lobby", 2)
        .expect("reg slow");

    let SubscriptionPoll::Events(batch) = host
        .poll_subscription("sub-fast", "stream:lobby", 10)
        .expect("poll fast")
    else {
        panic!("expected events");
    };
    assert_eq!(batch.len(), 2);
    assert_eq!((batch[0].position, batch[0].turn_seq), (1, 1));
    assert_eq!((batch[1].position, batch[1].turn_seq), (2, 3));
    assert_eq!(
        host.poll_subscription("sub-fast", "stream:lobby", 1),
        Err(DurableError::InFlightLimit)
    );

    // Out-of-order ack for pos 2 cannot skip unacked pos 1.
    assert_eq!(
        host.ack_subscription("sub-fast", "stream:lobby", 2)
            .expect("ooo"),
        0
    );
    let mut projection = BTreeSet::new();
    projection.insert(batch[0].position);
    host.reset_subscription_in_flight("sub-fast", "stream:lobby");
    let SubscriptionPoll::Events(redelivered) = host
        .poll_subscription("sub-fast", "stream:lobby", 2)
        .expect("redeliver")
    else {
        panic!("expected redelivered");
    };
    assert!(!projection.insert(redelivered[0].position));
    assert_eq!(
        host.ack_subscription("sub-fast", "stream:lobby", 1)
            .expect("ack1"),
        1
    );
    assert_eq!(
        host.ack_subscription("sub-fast", "stream:lobby", 2)
            .expect("ack2"),
        2
    );

    // Compact up to pos 3 with checkpoint at pos 2 (total = 4).
    host.compact_stream(
        "stream:lobby",
        3,
        &StreamCheckpoint {
            position: 2,
            schema_version: 1,
            snapshot: 4_u64.to_le_bytes().to_vec(),
        },
    )
    .expect("compact");

    let SubscriptionPoll::Events(fast_tail) = host
        .poll_subscription("sub-fast", "stream:lobby", 5)
        .expect("fast tail")
    else {
        panic!("fast subscriber must not see gap");
    };
    assert_eq!(fast_tail[0].position, 3);

    let SubscriptionPoll::Gap { report, checkpoint } = host
        .poll_subscription("sub-slow", "stream:lobby", 5)
        .expect("slow gap")
    else {
        panic!("slow subscriber must see gap");
    };
    assert_eq!((report.expected_next, report.earliest_available), (1, 3));
    let cp = checkpoint.expect("checkpoint");
    let mut slow_total = u64::from_le_bytes(cp.snapshot.try_into().expect("8 bytes"));
    host.resync_subscription("sub-slow", "stream:lobby", cp.position)
        .expect("resync");
    let SubscriptionPoll::Events(slow_tail) = host
        .poll_subscription("sub-slow", "stream:lobby", 5)
        .expect("slow tail")
    else {
        panic!("expected tail");
    };
    let parsed: Value = serde_json::from_slice(&slow_tail[0].payload).expect("json");
    slow_total += parsed["delta"].as_u64().expect("delta");
    assert_eq!(slow_total, running_total);
}

struct SqliteTelegramIngress {
    host: SqliteDurableHost<ManualClock>,
    bot_id: u64,
    stream: String,
    block_update_id: Option<i64>,
}

impl DurableIngress for SqliteTelegramIngress {
    fn admit<'a>(
        &'a self,
        update: &'a Update,
    ) -> IngressFuture<'a, Result<IngressAdmission, String>> {
        Box::pin(async move {
            if self.block_update_id == Some(update.update_id) {
                return Ok(IngressAdmission::Full);
            }
            let payload = serde_json::to_vec(update).map_err(|e| e.to_string())?;
            let chat_id = update.message.as_ref().map_or(0, |m| m.chat.id);
            match self.host.admit(&AdmitRequest {
                address: format!("tg:{}:{chat_id}", self.bot_id),
                receipt_key: format!("tg:{}:{}", self.bot_id, update.update_id),
                codec: "telegram/update/v1".into(),
                payload,
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: Some(update.update_id),
                source_stream: Some(self.stream.clone()),
                inbox_capacity: 16,
            }) {
                Ok(AdmitOutcome::Accepted { .. }) => Ok(IngressAdmission::Accepted),
                Ok(AdmitOutcome::Duplicate { .. }) => Ok(IngressAdmission::Duplicate),
                Err(DurableError::InboxFull) => Ok(IngressAdmission::Full),
                Err(err) => Err(err.to_string()),
            }
        })
    }

    fn confirm_offset(&self, next_offset: i64) -> IngressFuture<'_, Result<(), String>> {
        Box::pin(async move {
            self.host
                .confirm_source_offset(&self.stream, next_offset)
                .map_err(|e| e.to_string())
        })
    }
}

struct ScriptedFeed {
    batches: Mutex<Vec<Vec<Update>>>,
}

impl Execute<GetUpdates> for ScriptedFeed {
    type Error = &'static str;

    fn execute(
        &self,
        _request: GetUpdates,
    ) -> impl Future<Output = Result<Vec<Update>, Self::Error>> + Send {
        let next = self
            .batches
            .lock()
            .expect("batches")
            .pop()
            .unwrap_or_default();
        ready(Ok(next))
    }
}

struct RecordPlugin {
    executed: Arc<Mutex<Vec<i64>>>,
    notify: Arc<Notify>,
}

impl Plugin<(), &'static str, ()> for RecordPlugin {
    fn handle(
        &self,
        ctx: Context<'_, (), ()>,
    ) -> impl Future<Output = Result<Change<()>, &'static str>> {
        self.executed
            .lock()
            .expect("exec")
            .push(ctx.update.update_id);
        self.notify.notify_waiters();
        ready(Ok(Change::Handled))
    }
}

fn text_update(update_id: i64, chat_id: i64, text: &str) -> Update {
    serde_json::from_value(json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id,
            "date": 1_700_000_000,
            "chat": { "id": chat_id, "type": "private" },
            "from": { "id": chat_id, "is_bot": false, "first_name": "User" },
            "text": text
        }
    }))
    .expect("valid telegram Update fixture")
}

#[tokio::test]
async fn polling_retains_ticket_44_past_gap_43_across_restart_until_offset_45() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("polling_gap.sqlite3");
    let clock = ManualClock::new(10_000);

    // Run 1: update 43 delayed, update 44 admitted & completed with 5s TTL; offset remains 43.
    {
        let host = SqliteDurableHost::open_with_clock(&db_path, clock.clone()).expect("open 1");
        let ingress = SqliteTelegramIngress {
            host: host.clone(),
            bot_id: 77,
            stream: "tg_poll:77".into(),
            block_update_id: Some(43),
        };
        assert_eq!(
            ingress
                .admit(&text_update(43, 100, "A3"))
                .await
                .expect("43"),
            IngressAdmission::Full
        );
        assert_eq!(
            ingress
                .admit(&text_update(44, 200, "B1"))
                .await
                .expect("44"),
            IngressAdmission::Accepted
        );
        host.claim_owner("tg:77:200", "p1", 1).expect("claim");
        host.complete_turn(TurnCommit {
            address: "tg:77:200".into(),
            expected_seq: 1,
            expected_revision: 0,
            owner_id: "p1".into(),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"done".to_vec(),
                cached_reply: None,
                operation_key: None,
                facts: vec![],
                effects: vec![],
            },
            receipt_ttl: Some(Duration::from_secs(5)),
        })
        .expect("complete 44");
        host.confirm_source_offset("tg_poll:77", 43)
            .expect("offset 43");

        clock.advance(Duration::from_secs(60));
        assert_eq!(host.prune_completed_receipts().expect("prune"), 0);
        assert!(host.receipt("tg:77:44").expect("44 kept").is_some());
    }

    // Run 2: restart poller and receive [43, 44] -> only 43 runs; offset -> 45; prune frees 44.
    let host2 = SqliteDurableHost::open_with_clock(&db_path, clock).expect("open 2");
    let executed = Arc::new(Mutex::new(Vec::<i64>::new()));
    let actors = Registry::new(
        Bot::new(()).plugin(RecordPlugin {
            executed: Arc::clone(&executed),
            notify: Arc::new(Notify::new()),
        }),
        || (),
    )
    .start()
    .expect("start actors");

    let feed = ScriptedFeed {
        batches: Mutex::new(vec![vec![
            text_update(43, 100, "A3"),
            text_update(44, 200, "B1"),
        ]]),
    };
    let mut poller = Polling::from_updates(feed, actors, |_| Retry::Stop)
        .timeout(0)
        .interval(Duration::from_millis(5))
        .durable_ingress(SqliteTelegramIngress {
            host: host2.clone(),
            bot_id: 77,
            stream: "tg_poll:77".into(),
            block_update_id: None,
        })
        .start()
        .expect("start poller");

    let mut progress = poller.subscribe();
    timeout(Duration::from_secs(3), async {
        loop {
            if progress.borrow().offset >= 45 && !executed.lock().expect("exec").is_empty() {
                break;
            }
            progress.changed().await.expect("progress");
        }
    })
    .await
    .expect("offset advanced to 45");
    poller.stop();
    poller.wait().await.expect("clean stop");

    assert_eq!(*executed.lock().expect("exec"), vec![43]);
    assert_eq!(
        host2.confirmed_source_offset("tg_poll:77").expect("offset"),
        45
    );
    assert_eq!(host2.prune_completed_receipts().expect("prune"), 1);
    assert!(host2.receipt("tg:77:44").expect("44 pruned").is_none());
}
