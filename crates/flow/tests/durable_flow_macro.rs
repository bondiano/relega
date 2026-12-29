//! End-to-end tests for `durable_flow!` and `#[durable_dialog]` compiled state machines.

use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use relega_core::messaging::DeliveryPolicy;
use relega_flow::{
    DurableInput, DurableMachineError, DurableMachineRunner, durable_dialog, durable_flow,
};
use relega_storage::{
    AdmitOutcome, AdmitRequest, ExecutionError, ExecutionStatus, ManualClock, MemoryDurableHost,
    StepReconcileAction,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::task::yield_now;

#[derive(Debug)]
struct TestErr(String);

impl fmt::Display for TestErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<ExecutionError> for TestErr {
    fn from(value: ExecutionError) -> Self {
        Self(value.to_string())
    }
}

impl From<DurableMachineError> for TestErr {
    fn from(value: DurableMachineError) -> Self {
        Self(value.to_string())
    }
}

#[derive(Default)]
struct CheckoutDeps {
    idempotent_calls: AtomicUsize,
    charge_calls: AtomicUsize,
    fail_charge_once: AtomicUsize,
}

impl CheckoutDeps {
    async fn quote(&self, name: &str) -> Result<u64, TestErr> {
        yield_now().await;
        self.idempotent_calls.fetch_add(1, Ordering::SeqCst);
        Ok(u64::try_from(name.len()).unwrap_or(0) * 100)
    }

    async fn charge(&self, name: &str, amount: u64) -> Result<String, TestErr> {
        yield_now().await;
        let n = self.charge_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_charge_once.load(Ordering::SeqCst) > 0 && n == 0 {
            return Err(TestErr(String::from("network timeout after send")));
        }
        Ok(format!("tx:{name}:{amount}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct OrderReceipt {
    name: String,
    amount: u64,
    tx_id: String,
    tier: String,
}

#[durable_dialog(name = "checkout", version = 1)]
async fn checkout_flow(
    ctx: &mut DurableMachineCtx<'_, CheckoutDeps>,
) -> Result<OrderReceipt, TestErr> {
    let name: String = wait_text!("Enter your name:");
    let mut attempts: u32 = 0;
    let mut choice: String = String::new();
    while attempts < 2 {
        let picked: String = wait_action!("Confirm?", ["pay", "retry"]);
        choice = picked;
        if choice == "pay" {
            break;
        }
        attempts += 1;
    }

    let amount: u64 = step!("quote", idempotent = true, {
        ctx.deps().quote(&name).await
    });

    let tx_id: String = step!("charge", idempotent = false, {
        ctx.deps().charge(&name, amount).await
    });

    let approved: bool = awakeable!("manager_approval", timeout_ms = 5_000);
    if !approved {
        return Err(TestErr(String::from("manager rejected")));
    }

    sleep!(1_000);

    let mut tier: String = String::from("standard");
    match name.as_str() {
        "vip" => {
            tier = String::from("gold");
        }
        _ => {
            tier = String::from("regular");
        }
    }

    ctx.emit_reply(format!("Receipt ready for {name}"));
    Ok(OrderReceipt {
        name,
        amount,
        tx_id,
        tier,
    })
}

fn migrate_v1_to_v2(
    from_version: u32,
    raw: &Value,
) -> Result<UpgradedFlowState, DurableMachineError> {
    if from_version != 1 {
        return Err(DurableMachineError::UnsupportedVersion {
            found: from_version,
            expected: 2,
        });
    }
    let mut state: UpgradedFlowState = serde_json::from_value(raw.clone())
        .map_err(|e| DurableMachineError::Payload(e.to_string()))?;
    if state.vars.note.is_none() {
        state.vars.note = Some(String::from("migrated-from-v1"));
    }
    Ok(state)
}

durable_flow! {
    async fn upgraded_flow(
        ctx: &mut DurableMachineCtx<'_, ()>,
    ) -> Result<String, TestErr> [
        name = "upgraded",
        version = 2,
        migrate = migrate_v1_to_v2,
    ] {
        let note: String = wait_text!("Note:");
        let _ = ctx.now_ms();
        return Ok(note);
    }
}

#[tokio::test]
async fn durable_dialog_runs_end_to_end_with_loop_steps_awakeable_and_sleep() {
    let clock = ManualClock::new(10_000);
    let host = MemoryDurableHost::new(clock.clone());
    let deps = CheckoutDeps::default();
    let runner = DurableMachineRunner::with_clock(checkout_flow(), host, clock.clone(), "w1", 1);

    // 1. Start -> WaitText
    let r = runner
        .start("chat:1", "cmd-start", "exec-1", &deps)
        .await
        .expect("start");
    assert!(matches!(r.status, ExecutionStatus::WaitingText { .. }));

    // 2. Text "vip" -> WaitAction
    let r = runner
        .deliver(
            "chat:1",
            "cmd-name",
            DurableInput::Text(String::from("vip")),
            &deps,
        )
        .await
        .expect("name");
    assert!(matches!(r.status, ExecutionStatus::WaitingAction { .. }));

    // 3. First click "retry" loops back to WaitAction
    let r = runner
        .deliver(
            "chat:1",
            "cmd-act-1",
            DurableInput::Action {
                id: String::from("retry"),
                payload: None,
            },
            &deps,
        )
        .await
        .expect("retry");
    assert!(matches!(r.status, ExecutionStatus::WaitingAction { .. }));

    // 4. Second click "pay" breaks loop, runs both steps, suspends on awakeable
    let r = runner
        .deliver(
            "chat:1",
            "cmd-act-2",
            DurableInput::Action {
                id: String::from("pay"),
                payload: None,
            },
            &deps,
        )
        .await
        .expect("pay");
    let awk_id = match r.status {
        ExecutionStatus::WaitingAwakeable { id, .. } => id,
        other => panic!("expected WaitingAwakeable, got {other:?}"),
    };
    assert_eq!(deps.idempotent_calls.load(Ordering::SeqCst), 1);
    assert_eq!(deps.charge_calls.load(Ordering::SeqCst), 1);

    // 5. Resolve awakeable -> suspends on sleep!(1_000)
    let r = runner
        .resolve_awakeable(
            "chat:1",
            "cmd-approve",
            awk_id,
            &true,
            Some(String::from("admin:1")),
            &deps,
        )
        .await
        .expect("approve");
    assert!(matches!(r.status, ExecutionStatus::Sleeping { .. }));

    // 6. Advance clock past 1_000ms and fire durable sleep schedule -> Completed!
    clock.advance(Duration::from_millis(1_500));
    let r = runner
        .poll_timers_and_process("chat:1", &deps)
        .await
        .expect("poll sleep")
        .expect("turn processed");
    assert_eq!(r.status, ExecutionStatus::Completed);
    assert_eq!(
        r.output,
        Some(OrderReceipt {
            name: String::from("vip"),
            amount: 300,
            tx_id: String::from("tx:vip:300"),
            tier: String::from("gold"),
        })
    );
    assert_eq!(r.replies, vec![String::from("Receipt ready for vip")]);
    // Steps were memoized and never re-executed on subsequent turns.
    assert_eq!(deps.idempotent_calls.load(Ordering::SeqCst), 1);
    assert_eq!(deps.charge_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn non_idempotent_step_failure_blocks_unknown_until_reconciled() {
    let clock = ManualClock::new(1_000);
    let host = MemoryDurableHost::new(clock.clone());
    let deps = CheckoutDeps {
        idempotent_calls: AtomicUsize::new(0),
        charge_calls: AtomicUsize::new(0),
        fail_charge_once: AtomicUsize::new(1),
    };
    let runner = DurableMachineRunner::with_clock(checkout_flow(), host, clock, "w1", 1);

    let _ = runner
        .start("chat:2", "c1", "e2", &deps)
        .await
        .expect("start");
    let _ = runner
        .deliver(
            "chat:2",
            "c2",
            DurableInput::Text(String::from("anya")),
            &deps,
        )
        .await
        .expect("name");
    let r = runner
        .deliver(
            "chat:2",
            "c3",
            DurableInput::Action {
                id: String::from("pay"),
                payload: None,
            },
            &deps,
        )
        .await
        .expect("pay -> unknown");

    assert!(matches!(
        r.status,
        ExecutionStatus::BlockedByUnknown { ref step_id, .. } if step_id == "charge"
    ));
    assert_eq!(deps.charge_calls.load(Ordering::SeqCst), 1);

    // Operator confirms bank received charge with tx_id "tx:manual:99" -> resumes without re-calling charge!
    let r = runner
        .reconcile_step(
            "chat:2",
            "c4-reconcile",
            "charge",
            StepReconcileAction::ConfirmCompleted(b"\"tx:manual:99\"".to_vec()),
            &deps,
        )
        .await
        .expect("reconcile");
    assert!(matches!(r.status, ExecutionStatus::WaitingAwakeable { .. }));
    assert_eq!(deps.charge_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn durable_flow_migrates_v1_state_to_v2_explicitly() {
    let clock = ManualClock::new(100);
    let host = MemoryDurableHost::new(clock.clone());
    let runner = DurableMachineRunner::with_clock(upgraded_flow(), host.clone(), clock, "w1", 1);

    // Seed a v1 snapshot directly in durable storage.
    let v1_env = relega_storage::DurableExecutionEnvelope::new(
        "e-mig",
        "upgraded",
        1,
        &UpgradedFlowState::default(),
    )
    .expect("v1 env");
    let actor = host.claim_owner("chat:mig", "w1", 1).expect("claim");
    let admit = host
        .admit(&AdmitRequest {
            address: String::from("chat:mig"),
            receipt_key: String::from("seed"),
            codec: String::from("seed"),
            payload: Vec::new(),
            policy: DeliveryPolicy::AtLeastOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .expect("admit seed");
    let seq = match admit {
        AdmitOutcome::Accepted { seq, .. }
        | relega_storage::AdmitOutcome::Duplicate { seq, .. } => seq,
    };
    let _ = host
        .complete_turn(relega_storage::TurnCommit {
            address: String::from("chat:mig"),
            expected_seq: seq,
            expected_revision: actor.revision,
            owner_id: String::from("w1"),
            owner_epoch: 1,
            kind: relega_storage::TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: v1_env.encode_bytes().expect("encode"),
                cached_reply: None,
                operation_key: None,
                facts: Vec::new(),
                effects: Vec::new(),
            },
            receipt_ttl: None,
        })
        .expect("commit v1");

    // Delivering input under v2 runner invokes migrate_v1_to_v2 cleanly.
    let report = runner
        .deliver(
            "chat:mig",
            "cmd-1",
            DurableInput::Text(String::from("hello")),
            &(),
        )
        .await
        .expect("migrated turn");
    assert!(matches!(report.status, ExecutionStatus::WaitingText { .. }));
    let persisted = runner
        .inspect_envelope("chat:mig")
        .await
        .expect("inspect")
        .expect("exists");
    assert_eq!(persisted.schema_version, 2);
}
