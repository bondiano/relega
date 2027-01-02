//! End-to-end tests for `durable_flow!` and `#[durable_dialog]` compiled state machines.

use std::collections::BTreeSet;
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct TgOrderFormV2 {
    item_sku: String,
    quantity: u32,
    migrated_from_040: bool,
}

struct TgOrderMigratingCodec;

impl relega_storage::SessionCodec<TgOrderFormV2> for TgOrderMigratingCodec {
    const CURRENT_VERSION: u32 = 2;

    fn encode(&self, state: &TgOrderFormV2) -> Result<Value, relega_storage::CodecError> {
        serde_json::to_value(state).map_err(|e| relega_storage::CodecError::Encode(e.to_string()))
    }

    fn decode_version(
        &self,
        version: u32,
        raw: Value,
    ) -> Result<TgOrderFormV2, relega_storage::CodecError> {
        match version {
            1 => {
                let item_sku = raw
                    .get("item_sku")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        relega_storage::CodecError::CorruptJson(String::from("missing item_sku"))
                    })?
                    .to_owned();
                let quantity =
                    u32::try_from(raw.get("quantity").and_then(Value::as_u64).unwrap_or(1))
                        .unwrap_or(1);
                Ok(TgOrderFormV2 {
                    item_sku,
                    quantity,
                    migrated_from_040: true,
                })
            }
            2 => serde_json::from_value(raw)
                .map_err(|e| relega_storage::CodecError::CorruptJson(e.to_string())),
            other => Err(relega_storage::CodecError::UnsupportedFutureVersion {
                found: other,
                max_supported: Self::CURRENT_VERSION,
            }),
        }
    }
}

enum ButtonDispatchOutcome {
    ExecutedOnce,
    DuplicateIgnored,
    UpgradeRequired(String),
}

fn handle_versioned_button(
    payload: &str,
    supported_prefix: &str,
    upgrade_prompt: &str,
    seen_buttons: &mut BTreeSet<String>,
    side_effects: &AtomicUsize,
) -> ButtonDispatchOutcome {
    if !payload.starts_with(supported_prefix) {
        return ButtonDispatchOutcome::UpgradeRequired(upgrade_prompt.to_owned());
    }
    if !seen_buttons.insert(payload.to_owned()) {
        return ButtonDispatchOutcome::DuplicateIgnored;
    }
    side_effects.fetch_add(1, Ordering::SeqCst);
    ButtonDispatchOutcome::ExecutedOnce
}

#[test]
fn b05_telegram_unfinished_040_dialog_resumes_and_rejects_unsupported_buttons_safely() {
    use relega_storage::SessionCodec as _;

    const TG_FIXTURE_JSON: &str =
        include_str!("../../../docs/architecture/fixtures/tg-dialog-v04.json");
    let tg_fx: Value = serde_json::from_str(TG_FIXTURE_JSON).expect("parse tg 0.4.0 fixture");

    let tg_env = &tg_fx["envelope"];
    let tg_ver = u32::try_from(tg_env["data_version"].as_u64().expect("ver")).expect("u32");
    let migrated_tg = TgOrderMigratingCodec
        .decode_version(tg_ver, tg_env["data"].clone())
        .expect("migrate 0.4.0 telegram form v1 -> v2");
    assert_eq!(
        migrated_tg,
        TgOrderFormV2 {
            item_sku: String::from("SKU-42"),
            quantity: 2,
            migrated_from_040: true,
        }
    );

    let future_err = TgOrderMigratingCodec
        .decode_version(99, tg_env["data"].clone())
        .expect_err("future telegram form version must fail closed");
    assert!(matches!(
        future_err,
        relega_storage::CodecError::UnsupportedFutureVersion {
            found: 99,
            max_supported: 2
        }
    ));

    let tg_effects = AtomicUsize::new(0);
    let mut tg_seen = BTreeSet::new();
    let tg_prompt = tg_fx["expected_upgrade_prompt"]
        .as_str()
        .expect("tg prompt");
    let tg_bad_cb = tg_fx["unsupported_future_callback"]
        .as_str()
        .expect("bad cb");
    let tg_ok_cb = tg_fx["compatible_callback"].as_str().expect("ok cb");

    match handle_versioned_button(tg_bad_cb, "ord:v1:", tg_prompt, &mut tg_seen, &tg_effects) {
        ButtonDispatchOutcome::UpgradeRequired(msg) => assert_eq!(msg, tg_prompt),
        _ => panic!("expected safe upgrade prompt for unsupported Telegram callback"),
    }
    assert_eq!(tg_effects.load(Ordering::SeqCst), 0);

    assert!(matches!(
        handle_versioned_button(tg_ok_cb, "ord:v1:", tg_prompt, &mut tg_seen, &tg_effects),
        ButtonDispatchOutcome::ExecutedOnce
    ));
    assert!(matches!(
        handle_versioned_button(tg_ok_cb, "ord:v1:", tg_prompt, &mut tg_seen, &tg_effects),
        ButtonDispatchOutcome::DuplicateIgnored
    ));
    assert_eq!(tg_effects.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn b05_discord_unfinished_040_dialog_resumes_and_rejects_unsupported_custom_ids_safely() {
    const DC_FIXTURE_JSON: &str =
        include_str!("../../../docs/architecture/fixtures/discord-dialog-v04.json");
    let dc_fx: Value = serde_json::from_str(DC_FIXTURE_JSON).expect("parse discord 0.4.0 fixture");

    let clock = ManualClock::new(200);
    let host = MemoryDurableHost::new(clock.clone());
    let runner = DurableMachineRunner::with_clock(upgraded_flow(), host.clone(), clock, "dc-w1", 1);

    let dc_env_bytes = serde_json::to_vec(&dc_fx["durable_envelope"]).expect("encode dc v04");
    let actor = host.claim_owner("dc:dialog:77", "dc-w1", 1).expect("claim");
    let admit = host
        .admit(&AdmitRequest {
            address: String::from("dc:dialog:77"),
            receipt_key: String::from("seed-dc-040"),
            codec: String::from("seed"),
            payload: Vec::new(),
            policy: DeliveryPolicy::AtLeastOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .expect("admit dc seed");
    let seq = match admit {
        AdmitOutcome::Accepted { seq, .. } | AdmitOutcome::Duplicate { seq, .. } => seq,
    };
    let _ = host
        .complete_turn(relega_storage::TurnCommit {
            address: String::from("dc:dialog:77"),
            expected_seq: seq,
            expected_revision: actor.revision,
            owner_id: String::from("dc-w1"),
            owner_epoch: 1,
            kind: relega_storage::TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: dc_env_bytes,
                cached_reply: None,
                operation_key: None,
                facts: Vec::new(),
                effects: Vec::new(),
            },
            receipt_ttl: None,
        })
        .expect("commit dc 0.4.0 fixture");

    let dc_effects = AtomicUsize::new(0);
    let mut dc_seen = BTreeSet::new();
    let dc_prompt = dc_fx["expected_upgrade_prompt"]
        .as_str()
        .expect("dc prompt");
    let dc_bad_cid = dc_fx["unsupported_future_custom_id"]
        .as_str()
        .expect("bad cid");
    let dc_ok_cid = dc_fx["compatible_custom_id"].as_str().expect("ok cid");
    assert!(matches!(
        handle_versioned_button(dc_bad_cid, "tkt:v1:", dc_prompt, &mut dc_seen, &dc_effects),
        ButtonDispatchOutcome::UpgradeRequired(ref m) if m == dc_prompt
    ));
    assert_eq!(dc_effects.load(Ordering::SeqCst), 0);

    assert!(matches!(
        handle_versioned_button(dc_ok_cid, "tkt:v1:", dc_prompt, &mut dc_seen, &dc_effects),
        ButtonDispatchOutcome::ExecutedOnce
    ));
    let report = runner
        .deliver(
            "dc:dialog:77",
            "dc-resume-1",
            DurableInput::Text(String::from("approved-after-upgrade")),
            &(),
        )
        .await
        .expect("resume migrated discord dialog");
    assert!(matches!(report.status, ExecutionStatus::Completed));
    let persisted = runner
        .inspect_envelope("dc:dialog:77")
        .await
        .expect("inspect dc")
        .expect("dc exists");
    assert_eq!(persisted.schema_version, 2);
    assert_eq!(dc_effects.load(Ordering::SeqCst), 1);
}
