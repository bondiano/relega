//! Comprehensive acceptance tests for `D2` persistent `Flow` (`AC-D2.1`–`AC-D2.7`).

use std::mem;
use std::sync::Mutex;

use pretty_assertions::assert_eq;
use relega_flow::{
    CallFrame, ConfirmAdmitOutcome, ConfirmCommand, DurableFlowDecision, DurableFlowDriver,
    EnvelopeHeader, FLOW_ENVELOPE_VERSION, Flow, FlowBuildError, FlowCodecError, FlowEngine,
    FlowError, FlowErrorAction, FlowInstance, FlowOutcome, FlowStep, FlowStore, JsonCodec,
    KvFlowStore, StepDecision, TextStep, WaitInput, WaitKind, callback_step, decode_instance,
    encode_instance, message_step,
};
use relega_storage::{
    CodecError, ManualClock, MemoryDurableHost, MemoryStore, OperationLedger, SessionCodec,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RegStep {
    #[step("intro")]
    Welcome,
    #[step("ask_name")]
    GuestName,
    #[step("route_vip")]
    VipBranch,
    #[step("ask_phone")]
    PhoneNumber,
    #[step("ask_email")]
    EmailAddress,
    #[step("confirm_step")]
    Confirm,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RegData {
    name: Option<String>,
    phone: Option<String>,
    email: Option<String>,
    vip: bool,
}

#[derive(Default)]
struct Log(Mutex<Vec<String>>);

impl Log {
    fn push(&self, item: impl Into<String>) {
        self.0.lock().expect("log").push(item.into());
    }

    fn entries(&self) -> Vec<String> {
        self.0.lock().expect("log").clone()
    }

    fn take(&self) -> Vec<String> {
        mem::take(&mut *self.0.lock().expect("log"))
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn ac_d2_1_instance_round_trip_version_fencing_and_schema_migration() {
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct ProfileV2 {
        name: String,
        locale: String,
    }

    struct ProfileV2Codec;
    impl SessionCodec<ProfileV2> for ProfileV2Codec {
        const CURRENT_VERSION: u32 = 2;

        fn encode(&self, state: &ProfileV2) -> Result<Value, CodecError> {
            serde_json::to_value(state).map_err(|e| CodecError::Encode(e.to_string()))
        }

        fn decode_version(&self, version: u32, raw: Value) -> Result<ProfileV2, CodecError> {
            match version {
                1 => {
                    let name = raw.get("name").and_then(Value::as_str).ok_or_else(|| {
                        CodecError::MigrationFailed {
                            from: 1,
                            reason: "missing name".into(),
                        }
                    })?;
                    Ok(ProfileV2 {
                        name: name.to_owned(),
                        locale: "en".into(),
                    })
                }
                2 => {
                    serde_json::from_value(raw).map_err(|e| CodecError::CorruptJson(e.to_string()))
                }
                other => Err(CodecError::UnsupportedFutureVersion {
                    found: other,
                    max_supported: Self::CURRENT_VERSION,
                }),
            }
        }
    }

    let mut inst = FlowInstance::new(
        "inst-1",
        "register",
        "bot-main",
        "cs:10:20",
        2,
        RegStep::EmailAddress.wire_name(),
        ProfileV2 {
            name: "Anya".into(),
            locale: "ru".into(),
        },
        1_000,
        Some(60_000),
    );
    inst.scratch.input = WaitInput::Text("in-progress-email".into());
    inst.scratch.attempts = 2;
    inst.scratch.last_hint = Some("enter email".into());
    inst.scratch.set("draft", json!("anya@"));
    inst.history = vec![
        RegStep::GuestName.wire_name().into(),
        RegStep::PhoneNumber.wire_name().into(),
    ];
    inst.call_stack.push(CallFrame {
        flow_name: "parent".into(),
        return_step: "after_reg".into(),
        saved_data: json!({"table": 4}),
        subflow_id: String::new(),
        saved_history: Vec::new(),
    });
    inst.wait_kind = Some(WaitKind::Text);
    let tok = inst.next_attempt_token();
    assert_eq!(tok, "inst-1:a1");
    inst.record_delivery("tg:100");
    inst.updated_at_ms = 2_500;
    inst.wait_timeout_at_ms = Some(12_500);

    // Full round-trip preserves completed fields, scratch, history, stack, wait, token, timestamps.
    let encoded = encode_instance(&inst, &ProfileV2Codec).expect("encode");
    let decoded = decode_instance(&encoded, &ProfileV2Codec).expect("decode");
    assert_eq!(decoded, inst);

    // Wire step name is decoupled from Rust enum variant identifier (`GuestName` -> `"ask_name"`).
    assert_eq!(RegStep::GuestName.wire_name(), "ask_name");
    assert_eq!(
        RegStep::from_wire_name("ask_name"),
        Some(RegStep::GuestName)
    );

    // Migration from v1 data_version -> v2 succeeds cleanly.
    let mut v1_json: Value = serde_json::from_slice(&encoded).expect("json");
    v1_json["data_version"] = json!(1);
    v1_json["data"] = json!({"name": "Legacy"});
    let migrated = decode_instance(&serde_json::to_vec(&v1_json).expect("v1"), &ProfileV2Codec)
        .expect("migrated");
    assert_eq!(
        migrated.data,
        ProfileV2 {
            name: "Legacy".into(),
            locale: "en".into(),
        }
    );

    // Newer incompatible `envelope_version` NEVER reads partially.
    let mut future_env: Value = serde_json::from_slice(&encoded).expect("json");
    future_env["envelope_version"] = json!(FLOW_ENVELOPE_VERSION + 1);
    let err = decode_instance(
        &serde_json::to_vec(&future_env).expect("future env"),
        &ProfileV2Codec,
    )
    .expect_err("must reject future envelope");
    assert_eq!(
        err,
        FlowCodecError::UnsupportedEnvelopeVersion {
            found: FLOW_ENVELOPE_VERSION + 1,
            max_supported: FLOW_ENVELOPE_VERSION,
        }
    );

    // Newer incompatible `data_version` NEVER reads partially.
    let mut future_data: Value = serde_json::from_slice(&encoded).expect("json");
    future_data["data_version"] = json!(99);
    let err = decode_instance(
        &serde_json::to_vec(&future_data).expect("future data"),
        &ProfileV2Codec,
    )
    .expect_err("must reject future data");
    assert!(matches!(
        err,
        FlowCodecError::DataCodec(CodecError::UnsupportedFutureVersion {
            found: 99,
            max_supported: 2
        })
    ));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d2_2_and_d2_3_lifecycle_validation_dedup_history_conditionals_reset_and_empty_back() {
    let clock = ManualClock::new(10_000);
    let kv = MemoryStore::new(clock.clone());
    let engine = FlowEngine::new(KvFlowStore::new(kv), clock.clone());
    let log = Log::default();

    let name_step = TextStep::validated(
        |log: &Log, _| {
            Box::pin(async move {
                log.push("prompt:name");
                Ok(())
            })
        },
        |raw| {
            let trimmed = raw.trim();
            if trimmed.len() >= 2 {
                Ok(trimmed.to_owned())
            } else {
                Err("name too short".into())
            }
        },
        |data: &mut RegData, name| data.name = Some(name),
        RegStep::VipBranch,
    )
    .filter(|raw| !raw.starts_with('/'))
    .on_hint(|log: &Log, _, hint, attempts| {
        let msg = format!("hint:{hint}:#{attempts}");
        Box::pin(async move {
            log.push(msg);
            Ok(())
        })
    })
    .build::<RegData>();

    let phone_step = TextStep::new(
        |log: &Log, _| {
            Box::pin(async move {
                log.push("prompt:phone");
                Ok(())
            })
        },
        |data: &mut RegData, phone| data.phone = Some(phone),
        RegStep::Confirm,
    )
    .build::<RegData>();

    let email_step = TextStep::new(
        |log: &Log, _| {
            Box::pin(async move {
                log.push("prompt:email");
                Ok(())
            })
        },
        |data: &mut RegData, email| data.email = Some(email),
        RegStep::Confirm,
    )
    .build::<RegData>();

    let confirm_step = callback_step(
        Some("reg:".into()),
        Some(30_000),
        |log: &Log, _| {
            Box::pin(async move {
                log.push("prompt:confirm");
                Ok(())
            })
        },
        |log: &Log, mut inst: FlowInstance<RegData>, _cb_id, data| {
            Box::pin(async move {
                match data.as_str() {
                    "reg:back" => Ok(StepDecision::back(inst)),
                    "reg:reset" => {
                        inst.call_stack.push(CallFrame {
                            flow_name: "outer".into(),
                            return_step: "ret".into(),
                            saved_data: json!({}),
                            subflow_id: String::new(),
                            saved_history: Vec::new(),
                        });
                        inst.scratch.set("tmp", json!(1));
                        Ok(StepDecision::reset_to(inst, RegStep::GuestName))
                    }
                    "reg:exit" => {
                        let out = inst.data.clone();
                        Ok(StepDecision::exit(inst, Some(out)))
                    }
                    "reg:ok" => {
                        log.push("confirm:ok");
                        let out = inst.data.clone();
                        Ok(StepDecision::complete(inst, out))
                    }
                    _ => Ok(StepDecision::cancel_with_message(inst, "aborted")),
                }
            })
        },
    );

    let flow =
        Flow::<RegStep, RegData, Log, &'static str, RegData>::builder("register", RegStep::Welcome)
            .step(
                RegStep::Welcome,
                message_step(
                    |log: &Log, inst: &FlowInstance<RegData>| {
                        let vip = inst.data.vip;
                        Box::pin(async move {
                            log.push(format!("welcome:vip={vip}"));
                            Ok(())
                        })
                    },
                    RegStep::GuestName,
                ),
            )
            .step(RegStep::GuestName, move |ctx, inst| {
                if inst.input().as_text() == Some("<<back>>") {
                    return Box::pin(async move { Ok(StepDecision::back(inst)) });
                }
                name_step(ctx, inst)
            })
            .conditional(
                RegStep::VipBranch,
                |inst: &FlowInstance<RegData>| inst.data.vip,
                RegStep::EmailAddress,
                RegStep::PhoneNumber,
            )
            .step(RegStep::PhoneNumber, move |ctx, inst| {
                if inst.input().as_text() == Some("<<back>>") {
                    return Box::pin(async move { Ok(StepDecision::back(inst)) });
                }
                phone_step(ctx, inst)
            })
            .step(RegStep::EmailAddress, move |ctx, inst| {
                if inst.input().as_text() == Some("<<back>>") {
                    return Box::pin(async move { Ok(StepDecision::back(inst)) });
                }
                email_step(ctx, inst)
            })
            .step(RegStep::Confirm, confirm_step)
            .build()
            .expect("valid flow");

    // 1. Start with initial data (`vip = true`): Welcome auto-continues -> GuestName parks.
    let started = engine
        .start(
            &flow,
            &log,
            "bot1",
            "cs:1:1",
            RegData {
                vip: true,
                ..RegData::default()
            },
        )
        .await
        .expect("start");
    assert!(matches!(
        started,
        FlowOutcome::Waiting {
            step: RegStep::GuestName,
            wait_kind: WaitKind::Text,
            ..
        }
    ));
    assert_eq!(log.take(), vec!["welcome:vip=true", "prompt:name"]);

    // 2. Filter rejection + validation hint + attempt counter; re-wait clears prior answer.
    let _ = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:1",
            "d1",
            WaitInput::Text("/bad".into()),
        )
        .await
        .expect("filter reject");
    let _ = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:1",
            "d2",
            WaitInput::Text("A".into()),
        )
        .await
        .expect("short name");
    let stored = engine
        .load(&flow, "bot1", "cs:1:1")
        .await
        .expect("load")
        .expect("inst");
    assert_eq!(
        stored.scratch.input,
        WaitInput::Pending,
        "re-wait must clear prior reply"
    );
    assert_eq!(stored.scratch.attempts, 2);
    assert_eq!(
        log.take(),
        vec!["hint:input rejected by filter:#1", "hint:name too short:#2"]
    );

    // 3. Valid name advances through conditional `VipBranch` (NOT pushed to history!) -> EmailAddress.
    let moved = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:1",
            "d3",
            WaitInput::Text("Anya".into()),
        )
        .await
        .expect("valid name");
    assert!(matches!(
        moved,
        FlowOutcome::Waiting {
            step: RegStep::EmailAddress,
            ..
        }
    ));

    // Duplicate delivery of `d3` does NOT cause a second transition (`AC-D2.2`)!
    let dup = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:1",
            "d3",
            WaitInput::Text("Anya".into()),
        )
        .await
        .expect("duplicate");
    assert_eq!(
        dup,
        FlowOutcome::Duplicate {
            delivery_id: "d3".into()
        }
    );

    // Conditional branch `VipBranch` is NOT in history (`AC-D2.3`); `back` skips straight to GuestName!
    let inst = engine
        .load(&flow, "bot1", "cs:1:1")
        .await
        .expect("load")
        .expect("inst");
    assert!(
        !inst
            .history
            .contains(&RegStep::VipBranch.wire_name().to_owned())
    );
    let backed = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:1",
            "d4",
            WaitInput::Text("<<back>>".into()),
        )
        .await
        .expect("back to name");
    assert!(matches!(
        backed,
        FlowOutcome::Waiting {
            step: RegStep::GuestName,
            ..
        }
    ));

    // Advance back to Confirm (`WaitKind::Callback { prefix: Some("reg:") }`).
    let _ = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:1",
            "d5",
            WaitInput::Text("Anna".into()),
        )
        .await
        .expect("name again");
    let at_confirm = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:1",
            "d6",
            WaitInput::Text("anna@bistro.org".into()),
        )
        .await
        .expect("email");
    assert!(matches!(
        at_confirm,
        FlowOutcome::Waiting {
            step: RegStep::Confirm,
            wait_kind: WaitKind::Callback { .. },
            ..
        }
    ));

    // Text NEVER wakes a callback wait; foreign callback prefix is ignored (`AC-D2.2`).
    assert_eq!(
        engine
            .resume(
                &flow,
                &log,
                "bot1",
                "cs:1:1",
                "d7",
                WaitInput::Text("reg:ok".into())
            )
            .await
            .expect("text ignored"),
        FlowOutcome::Ignored
    );
    assert_eq!(
        engine
            .resume(
                &flow,
                &log,
                "bot1",
                "cs:1:1",
                "d8",
                WaitInput::Callback {
                    id: "cb1".into(),
                    data: "other:ok".into(),
                },
            )
            .await
            .expect("foreign ignored"),
        FlowOutcome::Ignored
    );

    // `reset_to` clears history, call_stack, and scratch (`AC-D2.3`), so `back` hits empty history -> AtBeginning!
    let reset = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:1",
            "d9",
            WaitInput::Callback {
                id: "cb2".into(),
                data: "reg:reset".into(),
            },
        )
        .await
        .expect("reset");
    assert!(matches!(
        reset,
        FlowOutcome::Waiting {
            step: RegStep::GuestName,
            ..
        }
    ));
    let after_reset = engine
        .load(&flow, "bot1", "cs:1:1")
        .await
        .expect("load")
        .expect("inst");
    assert!(after_reset.history.is_empty());
    assert!(after_reset.call_stack.is_empty());
    assert!(after_reset.scratch.extra.is_empty());

    // `back` on empty history returns documented `AtBeginning` without index error (`AC-D2.3`).
    let at_start = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:1",
            "d10",
            WaitInput::Text("<<back>>".into()),
        )
        .await
        .expect("empty back");
    assert!(matches!(
        at_start,
        FlowOutcome::AtBeginning {
            step: RegStep::GuestName,
            ..
        }
    ));

    // Complete flow cleanly.
    let _ = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:1",
            "d11",
            WaitInput::Text("Anna".into()),
        )
        .await
        .expect("name");
    let _ = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:1",
            "d12",
            WaitInput::Text("anna@bistro.org".into()),
        )
        .await
        .expect("email");
    let done = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:1",
            "d13",
            WaitInput::Callback {
                id: "cb3".into(),
                data: "reg:ok".into(),
            },
        )
        .await
        .expect("complete");
    assert!(matches!(
        done,
        FlowOutcome::Completed {
            result: RegData {
                name: Some(_),
                email: Some(_),
                ..
            },
            ..
        }
    ));
    assert!(
        engine
            .load(&flow, "bot1", "cs:1:1")
            .await
            .expect("load")
            .is_none()
    );

    // Also verify `Exit` deletes instance cleanly.
    let _ = engine
        .start(&flow, &log, "bot1", "cs:1:2", RegData::default())
        .await
        .expect("start exit");
    let _ = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:2",
            "e1",
            WaitInput::Text("Bob".into()),
        )
        .await
        .expect("name");
    let _ = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:2",
            "e2",
            WaitInput::Text("+1555".into()),
        )
        .await
        .expect("phone");
    let exited = engine
        .resume(
            &flow,
            &log,
            "bot1",
            "cs:1:2",
            "e3",
            WaitInput::Callback {
                id: "cb4".into(),
                data: "reg:exit".into(),
            },
        )
        .await
        .expect("exit");
    assert!(matches!(
        exited,
        FlowOutcome::Exited {
            result: Some(_),
            ..
        }
    ));
    assert!(
        engine
            .load(&flow, "bot1", "cs:1:2")
            .await
            .expect("load")
            .is_none()
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d2_4_dual_deadlines_exact_equality_plus_1ms_activity_and_on_timeout_retention() {
    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum TwoStep {
        #[step("s1")]
        One,
        #[step("s2")]
        Two,
    }

    // 1. Unit boundary matrix: both deadline orders, exact equality, +1 ms, unbounded.
    let mut a = FlowInstance::new("i1", "f", "b", "s", 1, "s1", (), 1_000, Some(5_000));
    a.wait_timeout_at_ms = Some(10_000); // TTL (6000) < wait (10000)
    assert!(
        !a.is_expired(6_000),
        "exact equality on TTL must NOT expire"
    );
    assert!(a.is_expired(6_001), "+1 ms past TTL MUST expire");

    let mut b = FlowInstance::new("i2", "f", "b", "s", 1, "s1", (), 1_000, Some(50_000));
    b.wait_timeout_at_ms = Some(4_000); // wait (4000) < TTL (51000)
    assert!(
        !b.is_expired(4_000),
        "exact equality on wait_timeout_at must NOT expire"
    );
    assert!(
        b.is_expired(4_001),
        "+1 ms past wait_timeout_at MUST expire"
    );

    let unbounded = FlowInstance::new("i3", "f", "b", "s", 1, "s1", (), 1_000, None);
    assert!(!unbounded.is_expired(u64::MAX));

    // 2. End-to-end: activity updates `updated_at` without extending total TTL; record stays
    //    readable in KvFlowStore past logical expiration so `on_timeout` executes AFTER delete!
    let clock = ManualClock::new(1_000);
    let store = KvFlowStore::new(MemoryStore::new(clock.clone()));
    let store_probe = store.clone();
    let engine = FlowEngine::new(store, clock.clone());
    let log = Log::default();

    let flow = Flow::<TwoStep, u32, Log, &'static str, u32>::builder("ttl_test", TwoStep::One)
        .ttl_ms(10_000) // expires at > 11_000
        .step(TwoStep::One, |_, mut inst| {
            Box::pin(async move {
                if let WaitInput::Text(_) = inst.input() {
                    inst.data += 1;
                    return Ok(StepDecision::next(inst, TwoStep::Two));
                }
                Ok(StepDecision::wait_with_timeout(inst, WaitKind::Text, 20_000))
            })
        })
        .step(TwoStep::Two, |_, inst| {
            Box::pin(async move {
                Ok(StepDecision::wait_with_timeout(inst, WaitKind::Text, 20_000))
            })
        })
        .on_timeout(move |log: &Log, inst: &FlowInstance<u32>| {
            let probe = store_probe.clone();
            let bot = inst.bot_key.clone();
            let sess = inst.session_key.clone();
            let name = inst.flow_name.clone();
            Box::pin(async move {
                // Active instance MUST already be deleted before `on_timeout` runs (`AC-D2.5`).
                let still_there = probe.load_raw(&bot, &sess, &name).await.expect("probe");
                assert!(still_there.is_none(), "instance must be deleted before on_timeout");
                log.push("timeout_ran");
                Ok(())
            })
        })
        .build()
        .expect("flow");

    let _ = engine
        .start(&flow, &log, "bot", "sess", 0)
        .await
        .expect("start");
    // Activity at t=9_000 advances step and sets wait_timeout_at=29_000, but MUST NOT extend created_at=1_000!
    clock.set(9_000);
    let _ = engine
        .resume(
            &flow,
            &log,
            "bot",
            "sess",
            "u1",
            WaitInput::Text("hi".into()),
        )
        .await
        .expect("step 1 -> 2");
    let mid = engine
        .load(&flow, "bot", "sess")
        .await
        .expect("load")
        .expect("inst");
    assert_eq!(mid.created_at_ms, 1_000);
    assert_eq!(mid.updated_at_ms, 9_000);

    // At exact boundary t=11_000 -> NOT expired yet.
    clock.set(11_000);
    assert!(!mid.is_expired(11_000));

    // At t=11_001 -> record is STILL persisted in KV so `on_timeout` can run when resumed!
    clock.set(11_001);
    assert!(
        engine
            .load(&flow, "bot", "sess")
            .await
            .expect("load")
            .is_some(),
        "record must remain retained past logical expiry so on_timeout can run"
    );
    let timed_out = engine
        .resume(
            &flow,
            &log,
            "bot",
            "sess",
            "u2",
            WaitInput::Text("late".into()),
        )
        .await
        .expect("timeout outcome");
    assert!(matches!(timed_out, FlowOutcome::TimedOut { .. }));
    assert_eq!(log.entries(), vec!["timeout_ran"]);
    assert!(
        engine
            .load(&flow, "bot", "sess")
            .await
            .expect("load")
            .is_none()
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d2_5_error_handling_fallback_and_terminal_delete_before_failing_hook() {
    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum ErrStep {
        #[step("work")]
        Work,
    }

    let clock = ManualClock::new(1_000);
    let store = KvFlowStore::new(MemoryStore::new(clock.clone()));
    let engine = FlowEngine::new(store.clone(), clock);
    let log = Log::default();

    // 1. Failing `on_complete` hook surfaces error AND does NOT resurrect the deleted instance.
    let store_check = store.clone();
    let hook_fail_flow =
        Flow::<ErrStep, (), Log, &'static str, ()>::builder("hook_fail", ErrStep::Work)
            .step(ErrStep::Work, |_, inst| {
                Box::pin(async move {
                    match inst.input() {
                        WaitInput::Text(_) => Ok(StepDecision::complete(inst, ())),
                        _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                    }
                })
            })
            .on_complete(move |log: &Log, inst, ()| {
                let probe = store_check.clone();
                let bot = inst.bot_key.clone();
                let sess = inst.session_key.clone();
                let name = inst.flow_name.clone();
                Box::pin(async move {
                    assert!(
                        probe
                            .load_raw(&bot, &sess, &name)
                            .await
                            .expect("probe")
                            .is_none()
                    );
                    log.push("on_complete_failed");
                    Err("notify_down")
                })
            })
            .build()
            .expect("flow");

    let _ = engine
        .start(&hook_fail_flow, &log, "bot", "u1", ())
        .await
        .expect("start");
    let err = engine
        .resume(
            &hook_fail_flow,
            &log,
            "bot",
            "u1",
            "d1",
            WaitInput::Text("go".into()),
        )
        .await
        .expect_err("hook error must surface");
    assert!(matches!(err, FlowError::Hook("notify_down")));
    assert!(
        engine
            .load(&hook_fail_flow, "bot", "u1")
            .await
            .expect("load")
            .is_none(),
        "failed hook must never resurrect deleted form"
    );

    // 2. Local `on_error` supporting KeepWaiting, Cancel with message, and Propagate -> global handler.
    let local_err_flow =
        Flow::<ErrStep, (), Log, &'static str, ()>::builder("local_err", ErrStep::Work)
            .step(ErrStep::Work, |_, inst| {
                Box::pin(async move {
                    match inst.input() {
                        WaitInput::Text(cmd) if cmd == "retry" => Err("transient"),
                        WaitInput::Text(cmd) if cmd == "cancel" => Err("cancel_me"),
                        WaitInput::Text(_) => Err("fatal"),
                        _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                    }
                })
            })
            .on_error(|log: &Log, _, err: &&'static str| {
                let e = *err;
                Box::pin(async move {
                    log.push(format!("local:{e}"));
                    match e {
                        "transient" => Ok(FlowErrorAction::KeepWaiting),
                        "cancel_me" => Ok(FlowErrorAction::Cancel {
                            reply: Some("cancelled by local handler".into()),
                        }),
                        _ => Ok(FlowErrorAction::Propagate),
                    }
                })
            })
            .on_cancel(|log: &Log, _, msg| {
                let m = msg.unwrap_or("").to_owned();
                Box::pin(async move {
                    log.push(format!("cancel_msg:{m}"));
                    Ok(())
                })
            })
            .on_global_error(|log: &Log, _, err| {
                Box::pin(async move {
                    log.push(format!("global:{err}"));
                    Ok(())
                })
            })
            .build()
            .expect("flow");

    let _ = engine
        .start(&local_err_flow, &log, "bot", "u2", ())
        .await
        .expect("start");
    let kept = engine
        .resume(
            &local_err_flow,
            &log,
            "bot",
            "u2",
            "e1",
            WaitInput::Text("retry".into()),
        )
        .await
        .expect("keep waiting");
    assert!(matches!(kept, FlowOutcome::Waiting { .. }));
    assert!(
        engine
            .load(&local_err_flow, "bot", "u2")
            .await
            .expect("load")
            .is_some()
    );

    let cancelled = engine
        .resume(
            &local_err_flow,
            &log,
            "bot",
            "u2",
            "e2",
            WaitInput::Text("cancel".into()),
        )
        .await
        .expect("cancel");
    assert!(matches!(
        cancelled,
        FlowOutcome::Cancelled {
            reply: Some(ref msg),
            ..
        } if msg == "cancelled by local handler"
    ));
    assert!(
        engine
            .load(&local_err_flow, "bot", "u2")
            .await
            .expect("load")
            .is_none()
    );

    // Propagate deletes instance and invokes global handler.
    let _ = engine
        .start(&local_err_flow, &log, "bot", "u3", ())
        .await
        .expect("start");
    let _ = engine
        .resume(
            &local_err_flow,
            &log,
            "bot",
            "u3",
            "e3",
            WaitInput::Text("boom".into()),
        )
        .await
        .expect("global handled");
    assert!(
        engine
            .load(&local_err_flow, "bot", "u3")
            .await
            .expect("load")
            .is_none()
    );

    // 3. No local `on_error`: auto-deletes instance BEFORE falling back to global handler!
    let no_local_flow =
        Flow::<ErrStep, (), Log, &'static str, ()>::builder("no_local", ErrStep::Work)
            .step(ErrStep::Work, |_, inst| {
                Box::pin(async move {
                    match inst.input() {
                        WaitInput::Pending => Ok(StepDecision::wait(inst, WaitKind::Text)),
                        _ => Err("unhandled_step_err"),
                    }
                })
            })
            .on_global_error(|log: &Log, _, err| {
                Box::pin(async move {
                    log.push(format!("global_fallback:{err}"));
                    Ok(())
                })
            })
            .build()
            .expect("flow");

    let _ = engine
        .start(&no_local_flow, &log, "bot", "u4", ())
        .await
        .expect("start");
    let _ = engine
        .resume(
            &no_local_flow,
            &log,
            "bot",
            "u4",
            "e4",
            WaitInput::Text("x".into()),
        )
        .await
        .expect("fallback");
    assert!(
        engine
            .load(&no_local_flow, "bot", "u4")
            .await
            .expect("load")
            .is_none()
    );
    assert_eq!(
        log.entries(),
        vec![
            "on_complete_failed",
            "local:transient",
            "local:cancel_me",
            "cancel_msg:cancelled by local handler",
            "local:fatal",
            "global:fatal",
            "global_fallback:unhandled_step_err"
        ]
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d2_6_and_d2_7_s3_domain_commit_before_complete_and_msg5_confirm_vs_timeout_race() {
    // 1. S3 OperationLedger guarantees single booking commit BEFORE Complete.
    let clock = ManualClock::new(10_000);
    let kv = MemoryStore::new(clock.clone());
    let ledger = OperationLedger::new(kv);

    let (_, existed_first) = ledger
        .commit_once("booking:bot1:cs:1:1:slot-19:00", br#"{"guest":"Anya"}"#)
        .await
        .expect("first commit");
    let (_, existed_second) = ledger
        .commit_once("booking:bot1:cs:1:1:slot-19:00", br#"{"guest":"Anya"}"#)
        .await
        .expect("idempotent retry");
    assert!(!existed_first);
    assert!(existed_second);

    // 2. MSG5 confirm vs timeout race with owner epoch handoff (`AC-D2.7`):
    //    (Full SQLite + real OS child-process `abort()` matrix runs in `examples/restaurant`.)
    let codec = JsonCodec::<RegData>::new();
    let address = "flow:restaurant:bot1:cs:1:1";

    let mut inst1 = FlowInstance::new(
        "booking-inst-1",
        "booking",
        "bot1",
        "cs:1:1",
        1,
        RegStep::Confirm.wire_name(),
        RegData {
            name: Some("Anya".into()),
            phone: Some("+15550001".into()),
            email: Some("anya@bistro.org".into()),
            vip: false,
        },
        10_000,
        Some(60_000),
    );
    inst1.wait_kind = Some(WaitKind::callback_prefix("book:"));
    let attempt1 = inst1.next_attempt_token();
    inst1.wait_timeout_at_ms = Some(20_000);

    let confirm_cmd = ConfirmCommand {
        instance_id: inst1.instance_id.clone(),
        attempt_token: attempt1.clone(),
        operation_key: "booking:bot1:cs:1:1:inst-1".into(),
        domain_payload: br#"{"table":"terrace","guest":"Anya"}"#.to_vec(),
        notification_target: "telegram:sendMessage".into(),
        notification_payload: b"Booking confirmed!".to_vec(),
        notification_idempotent: false,
    };

    let host = MemoryDurableHost::new(clock.clone());
    let driver = DurableFlowDriver::new(host, clock.clone());
    let _sched = driver
        .install_waiting_flow(address, "node-1", 1, "install-1", &inst1, &codec)
        .await
        .expect("install 1");

    // Confirm enters inbox first at exact equality `t = 20_000` (NOT expired under strict `>`!).
    clock.set(20_000);
    assert_eq!(
        driver
            .admit_due_timeouts()
            .await
            .expect("exact equality not due"),
        0,
        "strict `>` must not schedule or fire timeout at exact equality"
    );
    assert!(matches!(
        driver
            .admit_confirm(address, "cmd-confirm-1", &confirm_cmd)
            .await
            .expect("admit confirm"),
        ConfirmAdmitOutcome::Accepted { .. }
    ));
    // Advance +1 ms past deadline so the losing timeout becomes due while confirm is ahead in inbox.
    clock.set(20_001);
    assert_eq!(driver.admit_due_timeouts().await.expect("admit timeout"), 1);

    // Set clock back to exact equality for the winning confirm commit (confirm arrived before expiry).
    clock.set(20_000);
    let win = driver
        .process_next(address, "node-1", 1, &codec)
        .await
        .expect("process confirm");
    assert_eq!(
        win,
        Some(DurableFlowDecision::Confirmed {
            instance_id: "booking-inst-1".into(),
            operation_key: "booking:bot1:cs:1:1:inst-1".into(),
        })
    );

    // Handoff to a new owner epoch before the losing timeout delivery executes.
    clock.set(20_001);
    let _ = driver
        .host()
        .claim_owner(address, "node-2", 2)
        .expect("claim epoch 2");

    // The losing timeout sitting in inbox evaluates -> StaleAttempt (active flow already gone).
    let loser = driver
        .process_next(address, "node-2", 2, &codec)
        .await
        .expect("process stale timeout");
    assert!(matches!(
        loser,
        Some(DurableFlowDecision::StaleAttempt { .. })
    ));

    // Install a brand-new flow wait (`inst2`, new attempt token) and verify retrying the
    // winning `cmd-confirm-1` returns the cached `Confirmed` outcome without double booking
    // or touching `inst2`.
    let mut inst2 = FlowInstance::new(
        "booking-inst-2",
        "booking",
        "bot1",
        "cs:1:1",
        1,
        RegStep::Confirm.wire_name(),
        RegData::default(),
        25_000,
        Some(60_000),
    );
    inst2.wait_kind = Some(WaitKind::callback_prefix("book:"));
    let attempt2 = inst2.next_attempt_token();
    inst2.wait_timeout_at_ms = Some(50_000);
    let _ = driver
        .install_waiting_flow(address, "node-2", 3, "install-2", &inst2, &codec)
        .await
        .expect("install 2");

    // Retry winning confirm with original command ID -> returns recorded outcome directly.
    let retry = driver
        .admit_confirm(address, "cmd-confirm-1", &confirm_cmd)
        .await
        .expect("retry confirm");
    assert!(matches!(
        retry,
        ConfirmAdmitOutcome::AlreadyCompleted {
            decision: DurableFlowDecision::Confirmed { ref instance_id, .. },
            ..
        } if instance_id == "booking-inst-1"
    ));

    // New flow wait `inst2` is completely intact.
    let active = driver
        .active_flow(address, &codec)
        .await
        .expect("active")
        .expect("inst2 must survive");
    assert_eq!(active.instance_id, "booking-inst-2");
    assert_eq!(active.attempt_token, attempt2);
}

#[test]
fn build_validation_rejects_empty_name_missing_initial_and_unknown_conditional_targets() {
    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum Small {
        #[step("a")]
        A,
        #[step("b")]
        B,
    }

    assert_eq!(
        Flow::<Small, (), (), ()>::builder("", Small::A)
            .step(Small::A, |(), inst| Box::pin(async move {
                Ok(StepDecision::complete(inst, ()))
            }))
            .build()
            .expect_err("empty name"),
        FlowBuildError::EmptyFlowName
    );
    assert_eq!(
        Flow::<Small, (), (), ()>::builder("f", Small::A)
            .build()
            .expect_err("missing initial"),
        FlowBuildError::MissingInitialStep("a".into())
    );
    assert_eq!(
        Flow::<Small, (), (), ()>::builder("f", Small::A)
            .conditional(Small::A, |_| true, Small::B, Small::A)
            .build()
            .expect_err("unknown target"),
        FlowBuildError::UnknownConditionalTarget("b".into())
    );
}

#[cfg(feature = "telegram")]
#[tokio::test]
async fn telegram_flow_plugin_integrates_with_bot_and_chat_actor() {
    use std::sync::Arc;

    use relega_core::bot::{Bot, ChatActor, Outcome, Program};
    use relega_flow::FlowPlugin;
    use relega_types::model::Update;

    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum QuickStep {
        #[step("ask")]
        Ask,
    }

    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let completed = Arc::new(Mutex::new(Vec::<String>::new()));
    let completed_hook = Arc::clone(&completed);

    let flow = Arc::new(
        Flow::<QuickStep, String, (), &'static str, String>::builder("quick", QuickStep::Ask)
            .step(QuickStep::Ask, |(), mut inst| {
                Box::pin(async move {
                    match inst.input() {
                        WaitInput::Text(name) => {
                            let val = name.clone();
                            inst.data = val.clone();
                            Ok(StepDecision::complete(inst, val))
                        }
                        _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                    }
                })
            })
            .on_complete(move |(), _, out| {
                let target = Arc::clone(&completed_hook);
                let out = out.clone();
                Box::pin(async move {
                    target.lock().expect("done").push(out);
                    Ok(())
                })
            })
            .build()
            .expect("flow"),
    );

    let plugin = FlowPlugin::on_command(
        "bot-tg",
        "/quick",
        Arc::clone(&flow),
        Arc::clone(&engine),
        |_| String::new(),
    );
    let program = Bot::<(), _, _>::new(()).plugin(plugin);
    let mut actor = ChatActor::new(());

    let cmd: Update = serde_json::from_value(json!({
        "update_id": 1,
        "message": {
            "message_id": 1, "date": 1,
            "chat": { "id": 7, "type": "private" },
            "from": { "id": 7, "is_bot": false, "first_name": "Anya" },
            "text": "/quick",
            "entities": [{ "offset": 0, "length": 6, "type": "bot_command" }]
        }
    }))
    .expect("cmd");
    let reply: Update = serde_json::from_value(json!({
        "update_id": 2,
        "message": {
            "message_id": 2, "date": 2,
            "chat": { "id": 7, "type": "private" },
            "from": { "id": 7, "is_bot": false, "first_name": "Anya" },
            "text": "Anya"
        }
    }))
    .expect("reply");

    assert_eq!(
        actor.receive(&program, &cmd).await.expect("start"),
        Outcome::Handled
    );
    assert_eq!(
        actor.receive(&program, &reply).await.expect("finish"),
        Outcome::Handled
    );
    assert_eq!(*completed.lock().expect("done"), vec!["Anya".to_owned()]);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d2_4_d2_5_d2_7_followup_guarantees() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use relega_core::messaging::DeliveryPolicy;
    use relega_flow::{
        FLOW_INSTALL_CODEC, FLOW_TIMEOUT_CODEC, FLOW_TIMEOUT_HANDLER, TimeoutPayload,
    };
    use relega_storage::{AdmitRequest, SCHEDULE_INBOX_CODEC, ScheduledCommandEnvelope};

    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum Step2 {
        #[step("first")]
        First,
        #[step("second")]
        Second,
    }

    // 1. AC-D2.5: KeepWaiting after `start`/`Next`/`ResetTo`/`Back` must NOT brick flow in `wait_kind: None`,
    //    AND `on_exit` MUST run even when a terminal hook (`on_complete`/`on_cancel`/`on_timeout`) fails!
    let clock = ManualClock::new(1_000);
    let store = KvFlowStore::new(MemoryStore::new(clock.clone()));
    let engine = FlowEngine::new(store.clone(), clock.clone());
    let log = Log::default();
    let fail_once = Arc::new(AtomicBool::new(true));
    let fail_next = Arc::clone(&fail_once);

    let flow = Flow::<Step2, u32, Log, &'static str, u32>::builder("keep_wait", Step2::First)
        .step(Step2::First, move |_, inst| {
            let f = Arc::clone(&fail_next);
            Box::pin(async move {
                if f.swap(false, Ordering::SeqCst) {
                    return Err("transient_on_start");
                }
                match inst.input() {
                    WaitInput::Text(_) => Ok(StepDecision::next(inst, Step2::Second)),
                    _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                }
            })
        })
        .step(Step2::Second, |_, inst| {
            Box::pin(async move {
                match inst.input() {
                    WaitInput::Pending => Err("transient_on_next"),
                    WaitInput::Text(_) => Ok(StepDecision::complete(inst, 7)),
                    _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                }
            })
        })
        .on_error(|log: &Log, _, err: &&'static str| {
            let e = *err;
            Box::pin(async move {
                log.push(format!("err:{e}"));
                Ok(FlowErrorAction::KeepWaiting)
            })
        })
        .on_complete(|log: &Log, _, _| {
            Box::pin(async move {
                log.push("on_complete_boom");
                Err("complete_failed")
            })
        })
        .on_exit(|log: &Log, _| {
            Box::pin(async move {
                log.push("on_exit_guaranteed");
                Ok(())
            })
        })
        .build()
        .expect("flow");

    // Error on `start` with KeepWaiting -> flow is persisted with valid WaitKind and remains resumable!
    let started = engine
        .start(&flow, &log, "b", "u1", 0)
        .await
        .expect("start");
    assert!(matches!(
        started,
        FlowOutcome::Waiting {
            step: Step2::First,
            ..
        }
    ));
    let stored = engine
        .load(&flow, "b", "u1")
        .await
        .expect("load")
        .expect("active");
    assert!(
        stored.wait_kind.is_some(),
        "KeepWaiting after start must persist non-None wait_kind"
    );

    // Reply advances via `Next` to `Second`, which fails on entry with KeepWaiting -> STILL resumable!
    let moved = engine
        .resume(&flow, &log, "b", "u1", "d1", WaitInput::Text("go".into()))
        .await
        .expect("next keep waiting");
    assert!(matches!(
        moved,
        FlowOutcome::Waiting {
            step: Step2::Second,
            ..
        }
    ));
    let stored2 = engine
        .load(&flow, "b", "u1")
        .await
        .expect("load")
        .expect("active");
    assert!(
        stored2.wait_kind.is_some(),
        "KeepWaiting after Next must persist non-None wait_kind"
    );

    // Next reply completes; `on_complete` fails, yet `on_exit` MUST still run and instance stays deleted!
    let err = engine
        .resume(
            &flow,
            &log,
            "b",
            "u1",
            "d2",
            WaitInput::Text("finish".into()),
        )
        .await
        .expect_err("on_complete error must surface");
    assert!(matches!(err, FlowError::Hook("complete_failed")));
    assert!(engine.load(&flow, "b", "u1").await.expect("load").is_none());
    assert_eq!(
        log.entries(),
        vec![
            "err:transient_on_start",
            "err:transient_on_next",
            "on_complete_boom",
            "on_exit_guaranteed"
        ]
    );

    // 2. AC-D2.5: CAS-fenced delete detects concurrent overwrite and refuses to delete the newer record!
    let ver1 = store
        .put_raw("b", "u_cas", "f", b"v1")
        .await
        .expect("put v1");
    let ver2 = store
        .put_raw("b", "u_cas", "f", b"v2")
        .await
        .expect("put v2");
    assert_ne!(ver1, ver2);
    assert!(
        !store
            .delete_if_version("b", "u_cas", "f", ver1)
            .await
            .expect("stale cas delete"),
        "stale version must not delete newer flow record"
    );
    assert_eq!(
        store
            .load_raw("b", "u_cas", "f")
            .await
            .expect("load")
            .expect("still v2")
            .bytes,
        b"v2"
    );
    assert!(
        store
            .delete_if_version("b", "u_cas", "f", ver2)
            .await
            .expect("fresh cas delete")
    );
    assert!(
        store
            .load_raw("b", "u_cas", "f")
            .await
            .expect("load")
            .is_none()
    );

    // 3. AC-D2.4 & AC-D2.7 in DurableFlowDriver:
    //    - Strict `>` on `ttl_ms` (without `wait_timeout_at_ms`), refuses confirming expired flow.
    //    - Crash-recovery of `relega.flow.install.v1` in `process_next`.
    //    - Real delayed timeout from older attempt delivered ON TOP OF an already-active newer wait!
    let dclock = ManualClock::new(10_000);
    let host = MemoryDurableHost::new(dclock.clone());
    let driver = DurableFlowDriver::new(host, dclock.clone());
    let codec = JsonCodec::<RegData>::new();
    let addr = "flow:durable:ttl_and_race";

    // Crash recovery of `relega.flow.install.v1`: admit install directly (simulating crash before Tx2)
    // and let `process_next` finish installing the flow + arming its TTL schedule!
    let mut ttl_inst = FlowInstance::new(
        "ttl-inst-1",
        "booking",
        "b",
        "s",
        1,
        RegStep::Confirm.wire_name(),
        RegData::default(),
        10_000,
        Some(5_000), // expires strictly > 15_000 (at 15_001), no wait_timeout_at_ms!
    );
    ttl_inst.wait_kind = Some(WaitKind::Text);
    let ttl_tok = ttl_inst.next_attempt_token();
    let raw_install = encode_instance(&ttl_inst, &codec).expect("encode");
    let _ = driver.host().claim_owner(addr, "node-1", 1).expect("claim");
    let _ = driver
        .host()
        .admit(&AdmitRequest {
            address: addr.into(),
            receipt_key: "crash-install-1".into(),
            codec: FLOW_INSTALL_CODEC.into(),
            payload: raw_install,
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 64,
        })
        .expect("admit install");
    let installed = driver
        .process_next(addr, "node-1", 1, &codec)
        .await
        .expect("recover install");
    assert_eq!(
        installed,
        Some(DurableFlowDecision::Installed {
            instance_id: "ttl-inst-1".into(),
            attempt_token: ttl_tok.clone(),
        })
    );

    // At exact equality t = 15_000 -> NOT due yet!
    dclock.set(15_000);
    assert_eq!(driver.admit_due_timeouts().await.expect("exact eq"), 0);

    // At t = 15_001 (+1 ms past ttl_ms) -> confirm MUST be rejected as TimedOut (never confirms expired flow)!
    dclock.set(15_001);
    let late_confirm = ConfirmCommand {
        instance_id: "ttl-inst-1".into(),
        attempt_token: ttl_tok.clone(),
        operation_key: "op:expired".into(),
        domain_payload: b"{}".to_vec(),
        notification_target: "telegram:sendMessage".into(),
        notification_payload: b"ok".to_vec(),
        notification_idempotent: false,
    };
    let _ = driver
        .admit_confirm(addr, "cmd-late-confirm", &late_confirm)
        .await
        .expect("admit late");
    let rejected = driver
        .process_next(addr, "node-1", 1, &codec)
        .await
        .expect("process late confirm");
    assert_eq!(
        rejected,
        Some(DurableFlowDecision::TimedOut {
            instance_id: "ttl-inst-1".into(),
            attempt_token: ttl_tok,
        })
    );

    // Real delayed-timeout-vs-active-newer-wait test (`AC-D2.7`):
    // Install `new_inst` (`new_tok`, deadline 50_000), then deliver a delayed `MSG5` timeout
    // carrying `old_inst` + `old_tok` ON TOP OF the already-active `new_inst` ->
    // MUST return `StaleAttempt` and leave `new_inst` active and intact!
    dclock.set(20_001);
    let old_tok = String::from("old-inst:a1");
    let mut new_inst = FlowInstance::new(
        "new-inst",
        "booking",
        "b",
        "s2",
        1,
        RegStep::Confirm.wire_name(),
        RegData::default(),
        20_001,
        None,
    );
    new_inst.wait_kind = Some(WaitKind::Text);
    let new_tok = new_inst.next_attempt_token();
    new_inst.wait_timeout_at_ms = Some(50_000);

    let addr3 = "flow:durable:active_new_vs_delayed_old";
    let _ = driver
        .install_waiting_flow(addr3, "node-2", 2, "inst-new", &new_inst, &codec)
        .await
        .expect("install new");

    let delayed_env = ScheduledCommandEnvelope {
        schedule_id: format!("flow_timeout:old-inst:{old_tok}"),
        generation: 1,
        occurrence_seq: 1,
        occurrence_id: format!("flow_timeout:old-inst:{old_tok}:20001"),
        handler_name: FLOW_TIMEOUT_HANDLER.into(),
        inner_codec: FLOW_TIMEOUT_CODEC.into(),
        scheduled_for_ms: 20_001,
        payload: serde_json::to_vec(&TimeoutPayload {
            flow_name: "booking".into(),
            instance_id: "old-inst".into(),
            attempt_token: old_tok.clone(),
        })
        .expect("payload"),
    };
    let _ = driver
        .host()
        .admit(&AdmitRequest {
            address: addr3.into(),
            receipt_key: delayed_env.occurrence_id.clone(),
            codec: SCHEDULE_INBOX_CODEC.into(),
            payload: delayed_env.encode_bytes().expect("env bytes"),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 64,
        })
        .expect("admit delayed old timer");

    let outcome = driver
        .process_next(addr3, "node-2", 2, &codec)
        .await
        .expect("process delayed old timer");
    assert_eq!(
        outcome,
        Some(DurableFlowDecision::StaleAttempt {
            expected_instance_id: "old-inst".into(),
            expected_attempt_token: old_tok,
            actual_instance_id: Some("new-inst".into()),
            actual_attempt_token: Some(new_tok.clone()),
        })
    );
    let still_active = driver
        .active_flow(addr3, &codec)
        .await
        .expect("load active")
        .expect("new_inst MUST remain active!");
    assert_eq!(still_active.instance_id, "new-inst");
    assert_eq!(still_active.attempt_token, new_tok);
}

#[test]
fn envelope_header_fail_closed_and_wait_kind_message_and_any_of() {
    // Future envelope version with completely different fields MUST return
    // `UnsupportedEnvelopeVersion` rather than `CorruptJson`!
    let future_bytes = serde_json::to_vec(&json!({
        "envelope_version": FLOW_ENVELOPE_VERSION + 5,
        "renamed_future_field": "vNext"
    }))
    .expect("json");
    assert_eq!(
        EnvelopeHeader::decode(&future_bytes).expect_err("must fail closed"),
        FlowCodecError::UnsupportedEnvelopeVersion {
            found: FLOW_ENVELOPE_VERSION + 5,
            max_supported: FLOW_ENVELOPE_VERSION,
        }
    );

    // `WaitKind::Message` accepts text/media/location/OtherMessage, NEVER Command/Callback/Pending.
    let msg_kind = WaitKind::Message;
    assert!(msg_kind.accepts(&WaitInput::Text("hi".into())));
    assert!(msg_kind.accepts(&WaitInput::Photo {
        file_id: "p1".into(),
        file_ids: vec!["p1".into()],
    }));
    assert!(msg_kind.accepts(&WaitInput::Audio {
        file_id: "a1".into()
    }));
    assert!(msg_kind.accepts(&WaitInput::Video {
        file_id: "v1".into()
    }));
    assert!(msg_kind.accepts(&WaitInput::Voice {
        file_id: "vo1".into()
    }));
    assert!(msg_kind.accepts(&WaitInput::Location {
        latitude: 1.0,
        longitude: 2.0,
    }));
    assert!(msg_kind.accepts(&WaitInput::OtherMessage {
        kind: "document".into(),
        file_id: Some("doc1".into()),
    }));
    assert!(!msg_kind.accepts(&WaitInput::Pending));
    assert!(!msg_kind.accepts(&WaitInput::Command {
        name: "start".into(),
        args: String::new(),
    }));
    assert!(!msg_kind.accepts(&WaitInput::Callback {
        id: "cb".into(),
        data: "x".into(),
    }));

    // `WaitKind::AnyOf` matches inner kinds AND survives JSON envelope round-trip!
    let any_of = WaitKind::AnyOf(vec![WaitKind::Text, WaitKind::callback_prefix("dlg:")]);
    assert!(any_of.accepts(&WaitInput::Text("ok".into())));
    assert!(any_of.accepts(&WaitInput::Callback {
        id: "1".into(),
        data: "dlg:next".into(),
    }));
    assert!(!any_of.accepts(&WaitInput::Callback {
        id: "2".into(),
        data: "other:next".into(),
    }));
    assert!(!any_of.accepts(&WaitInput::Pending));

    let mut inst = FlowInstance::new("i-anyof", "f", "b", "s", 1, "ask", (), 100, None);
    inst.wait_kind = Some(any_of);
    let codec = JsonCodec::<()>::new();
    let encoded = encode_instance(&inst, &codec).expect("encode AnyOf");
    let decoded = decode_instance(&encoded, &codec).expect("decode AnyOf");
    assert_eq!(decoded, inst);
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "covers handle_timeout boundary cases and DurableFlowDriver NotYetExpired schedule re-arm"
)]
async fn handle_timeout_enforces_strict_expiry_and_durable_not_yet_expired_rearms() {
    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum WaitStep {
        #[step("ask")]
        Ask,
    }

    // 1. `FlowEngine::handle_timeout` MUST refuse expiring at exact equality (`now == deadline`)
    //    and on an unbounded flow!
    let clock = ManualClock::new(1_000);
    let engine = FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock.clone(),
    );
    let timed_flow = Flow::<WaitStep, (), (), &'static str, ()>::builder("timed", WaitStep::Ask)
        .step(WaitStep::Ask, |(), inst| {
            Box::pin(
                async move { Ok(StepDecision::wait_with_timeout(inst, WaitKind::Text, 5_000)) },
            )
        })
        .build()
        .expect("timed");
    let FlowOutcome::Waiting {
        instance_id,
        attempt_token,
        ..
    } = engine
        .start(&timed_flow, &(), "b", "s", ())
        .await
        .expect("start")
    else {
        panic!("expected waiting");
    };

    // Exact deadline equality (`1_000 + 5_000 = 6_000`) -> NOT expired -> StaleTimeout!
    clock.set(6_000);
    assert_eq!(
        engine
            .handle_timeout(&timed_flow, &(), "b", "s", &instance_id, &attempt_token)
            .await
            .expect("eq timeout"),
        FlowOutcome::StaleTimeout
    );
    assert!(
        engine
            .load(&timed_flow, "b", "s")
            .await
            .expect("load")
            .is_some()
    );

    // +1 ms past deadline (`6_001`) -> expires cleanly!
    clock.set(6_001);
    assert_eq!(
        engine
            .handle_timeout(&timed_flow, &(), "b", "s", &instance_id, &attempt_token)
            .await
            .expect("expired timeout"),
        FlowOutcome::TimedOut { instance_id }
    );
    assert!(
        engine
            .load(&timed_flow, "b", "s")
            .await
            .expect("load")
            .is_none()
    );

    // Unbounded flow (`ttl_ms: None`, `wait_timeout_at_ms: None`) NEVER expires on `handle_timeout`.
    let unbounded_flow =
        Flow::<WaitStep, (), (), &'static str, ()>::builder("unbounded", WaitStep::Ask)
            .step(WaitStep::Ask, |(), inst| {
                Box::pin(async move { Ok(StepDecision::wait(inst, WaitKind::Text)) })
            })
            .build()
            .expect("unbounded");
    let FlowOutcome::Waiting {
        instance_id: u_id,
        attempt_token: u_tok,
        ..
    } = engine
        .start(&unbounded_flow, &(), "b", "u", ())
        .await
        .expect("start unbounded")
    else {
        panic!("expected waiting");
    };
    clock.set(999_999);
    assert_eq!(
        engine
            .handle_timeout(&unbounded_flow, &(), "b", "u", &u_id, &u_tok)
            .await
            .expect("unbounded timeout"),
        FlowOutcome::StaleTimeout
    );
    assert!(
        engine
            .load(&unbounded_flow, "b", "u")
            .await
            .expect("load")
            .is_some()
    );

    // 2. `DurableFlowDriver::decide_timeout` on `NotYetExpired` MUST re-arm the one-shot schedule!
    let dclock = ManualClock::new(10_000);
    let driver = DurableFlowDriver::new(MemoryDurableHost::new(dclock.clone()), dclock.clone());
    let codec = JsonCodec::<RegData>::new();
    let addr = "flow:durable:rearm_early_timeout";

    let mut inst = FlowInstance::new(
        "rearm-1",
        "booking",
        "b",
        "s",
        1,
        RegStep::Confirm.wire_name(),
        RegData::default(),
        10_000,
        None,
    );
    inst.wait_kind = Some(WaitKind::Text);
    let tok = inst.next_attempt_token();
    inst.wait_timeout_at_ms = Some(20_000); // expires strictly > 20_000 (due at 20_001)

    let _ = driver
        .install_waiting_flow(addr, "n1", 1, "inst-rearm", &inst, &codec)
        .await
        .expect("install");

    // Simulate clock skew: schedule admitted at 20_001, then clock steps back to 20_000 before turn runs!
    dclock.set(20_001);
    assert_eq!(driver.admit_due_timeouts().await.expect("admit 1"), 1);
    dclock.set(20_000);
    let early = driver
        .process_next(addr, "n1", 1, &codec)
        .await
        .expect("early timeout");
    assert_eq!(
        early,
        Some(DurableFlowDecision::NotYetExpired {
            instance_id: "rearm-1".into(),
            attempt_token: tok.clone(),
        })
    );
    assert!(
        driver
            .active_flow(addr, &codec)
            .await
            .expect("active")
            .is_some()
    );

    // Re-armed one-shot schedule MUST fire once the clock actually passes 20_000!
    dclock.set(20_001);
    assert_eq!(
        driver.admit_due_timeouts().await.expect("re-armed due"),
        1,
        "NotYetExpired must re-arm one-shot MSG5 schedule"
    );
    let expired = driver
        .process_next(addr, "n1", 1, &codec)
        .await
        .expect("re-armed fire");
    assert_eq!(
        expired,
        Some(DurableFlowDecision::TimedOut {
            instance_id: "rearm-1".into(),
            attempt_token: tok,
        })
    );
    assert!(
        driver
            .active_flow(addr, &codec)
            .await
            .expect("deleted")
            .is_none()
    );
}

#[tokio::test]
async fn build_validation_cross_map_duplicates_invalid_wires_dynamic_targets_and_back_exit_hook() {
    use relega_flow::DynStep;

    // Cross-map duplicate wire (registered in both `.step` and `.conditional`) -> DuplicateStep!
    let cross_dup = Flow::<DynStep, (), (), ()>::builder("dup", DynStep::new("a"))
        .step(DynStep::new("a"), |(), inst| {
            Box::pin(async move { Ok(StepDecision::complete(inst, ())) })
        })
        .conditional(
            DynStep::new("a"),
            |_| true,
            DynStep::new("a"),
            DynStep::new("a"),
        )
        .build();
    assert_eq!(
        cross_dup.expect_err("cross-map duplicate"),
        FlowBuildError::DuplicateStep("a".into())
    );

    // Invalid empty wire name on conditional / parallel / initial_step -> InvalidWireName!
    let bad_cond = Flow::<DynStep, (), (), ()>::builder("bad", DynStep::new("start"))
        .step(DynStep::new("start"), |(), inst| {
            Box::pin(async move { Ok(StepDecision::complete(inst, ())) })
        })
        .conditional(
            DynStep::new("   "),
            |_| true,
            DynStep::new("start"),
            DynStep::new("start"),
        )
        .build();
    assert_eq!(
        bad_cond.expect_err("blank conditional wire"),
        FlowBuildError::InvalidWireName
    );

    // Dynamic `Next` to unknown step fails BEFORE mutating persisted storage, AND `Back` at
    // beginning does NOT fire `on_step_exit`!
    let clock = ManualClock::new(1_000);
    let engine = FlowEngine::new(KvFlowStore::new(MemoryStore::new(clock.clone())), clock);
    let log = Log::default();
    let flow = Flow::<DynStep, (), Log, &'static str, ()>::builder("dyn_guard", DynStep::new("s1"))
        .step(DynStep::new("s1"), |_log, inst| {
            Box::pin(async move {
                match inst.input().as_text() {
                    Some("bad_next") => Ok(StepDecision::next(inst, DynStep::new("ghost_step"))),
                    Some("back") => Ok(StepDecision::back(inst)),
                    Some("go") => Ok(StepDecision::next(inst, DynStep::new("s2"))),
                    _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                }
            })
        })
        .on_step_exit(DynStep::new("s1"), |log: &Log, inst| {
            Box::pin(async move {
                log.push("s1:exit");
                Ok(inst)
            })
        })
        .step(DynStep::new("s2"), |_log, inst| {
            Box::pin(async move { Ok(StepDecision::wait(inst, WaitKind::Text)) })
        })
        .build()
        .expect("flow");

    let _ = engine
        .start(&flow, &log, "b", "u1", ())
        .await
        .expect("start");

    // `Back` at beginning must NOT fire `s1:exit`!
    let at_begin = engine
        .resume(&flow, &log, "b", "u1", "d1", WaitInput::Text("back".into()))
        .await
        .expect("back at beginning");
    assert!(matches!(at_begin, FlowOutcome::AtBeginning { .. }));
    assert!(
        log.entries().is_empty(),
        "on_step_exit must not fire on AtBeginning"
    );

    // Dynamic `Next("ghost_step")` returns `UnknownStep` WITHOUT overwriting stored step `s1`!
    let err = engine
        .resume(
            &flow,
            &log,
            "b",
            "u1",
            "d2",
            WaitInput::Text("bad_next".into()),
        )
        .await
        .expect_err("unknown dynamic target");
    assert!(matches!(err, FlowError::UnknownStep(ref s) if s == "ghost_step"));
    let still_s1 = engine
        .load(&flow, "b", "u1")
        .await
        .expect("load")
        .expect("record preserved");
    assert_eq!(still_s1.step, "s1");
    assert_eq!(still_s1.wait_kind, Some(WaitKind::Text));
}

#[cfg(feature = "telegram")]
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "integration test covering Telegram WaitInput extraction, bot filtering, and FlowPlugin short-wait rollback"
)]
async fn telegram_other_message_bot_username_filter_and_flow_plugin_short_wait_guard() {
    use std::future::{Future, ready};
    use std::sync::Arc;

    use relega_core::bot::{Bot, Change, ChatActor, Context, Plugin, Program};
    use relega_core::wait::{WaitHandle, wait_text};
    use relega_flow::FlowPlugin;
    use relega_types::model::Update;

    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum BadStep {
        #[step("ask_illegal")]
        AskIllegal,
    }

    #[derive(Clone, Default)]
    struct WaitSink(Arc<Mutex<Option<WaitHandle<(), Self, Update>>>>);

    struct CaptureWait;
    impl Plugin<(), FlowError<&'static str>, WaitSink, Update> for CaptureWait {
        fn handle(
            &self,
            ctx: Context<'_, (), WaitSink, Update>,
        ) -> impl Future<Output = Result<Change<()>, FlowError<&'static str>>> {
            *ctx.deps.0.lock().expect("sink") = Some(ctx.wait());
            ready(Ok(Change::Pass))
        }
    }

    // 1. `WaitInput::from_update` emits `OtherMessage` for document, animation, sticker, contact.
    let doc_upd: Update = serde_json::from_value(json!({
        "update_id": 1,
        "message": {
            "message_id": 1, "date": 1,
            "chat": { "id": 1, "type": "private" },
            "document": { "file_id": "doc_42", "file_unique_id": "u42" }
        }
    }))
    .expect("doc");
    assert_eq!(
        WaitInput::from_update(&doc_upd),
        Some(WaitInput::OtherMessage {
            kind: "document".into(),
            file_id: Some("doc_42".into()),
        })
    );

    let anim_upd: Update = serde_json::from_value(json!({
        "update_id": 2,
        "message": {
            "message_id": 2, "date": 1,
            "chat": { "id": 1, "type": "private" },
            "animation": { "file_id": "gif_1", "file_unique_id": "ug1", "width": 10, "height": 10, "duration": 1 },
            "document": { "file_id": "gif_1", "file_unique_id": "ug1" }
        }
    }))
    .expect("anim");
    assert_eq!(
        WaitInput::from_update(&anim_upd),
        Some(WaitInput::OtherMessage {
            kind: "animation".into(),
            file_id: Some("gif_1".into()),
        })
    );

    let contact_upd: Update = serde_json::from_value(json!({
        "update_id": 3,
        "message": {
            "message_id": 3, "date": 1,
            "chat": { "id": 1, "type": "private" },
            "contact": { "phone_number": "+1555", "first_name": "Ada" }
        }
    }))
    .expect("contact");
    assert_eq!(
        WaitInput::from_update(&contact_upd),
        Some(WaitInput::OtherMessage {
            kind: "contact".into(),
            file_id: None,
        })
    );

    // 2. `/cmd@other_bot` is ignored by `from_update` and matched only by `from_update_for_bot`.
    let foreign_cmd: Update = serde_json::from_value(json!({
        "update_id": 4,
        "message": {
            "message_id": 4, "date": 1,
            "chat": { "id": 1, "type": "group" },
            "text": "/go@other_bot arg",
            "entities": [{ "offset": 0, "length": 13, "type": "bot_command" }]
        }
    }))
    .expect("foreign cmd");
    assert_eq!(WaitInput::from_update(&foreign_cmd), None);
    assert_eq!(
        WaitInput::from_update_for_bot(&foreign_cmd, Some("my_bot")),
        None
    );
    assert_eq!(
        WaitInput::from_update_for_bot(&foreign_cmd, Some("other_bot")),
        Some(WaitInput::Command {
            name: "go".into(),
            args: "arg".into(),
        })
    );

    // 3. `FlowPlugin` diagnoses short waits with exact flow/step name and leaves ZERO persisted state!
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let bad_flow = Arc::new(
        Flow::<BadStep, (), WaitSink, &'static str, ()>::builder("plugin_bad", BadStep::AskIllegal)
            .step(BadStep::AskIllegal, |sink: &WaitSink, inst| {
                Box::pin(async move {
                    let handle = sink.0.lock().expect("sink").clone().expect("wait handle");
                    let plan =
                        wait_text().then(|_t: String, _c: Context<'_, (), WaitSink>| async {
                            Ok::<Change<()>, FlowError<&'static str>>(Change::Handled)
                        });
                    assert!(handle.try_arm(plan).is_err());
                    Ok(StepDecision::wait(inst, WaitKind::Text))
                })
            })
            .build()
            .expect("bad_flow"),
    );

    let program = Bot::<(), FlowError<&'static str>, WaitSink>::new(WaitSink::default())
        .plugin(CaptureWait)
        .plugin(FlowPlugin::on_command(
            "bot-p",
            "/bad",
            Arc::clone(&bad_flow),
            Arc::clone(&engine),
            |_| (),
        ));
    let mut actor = ChatActor::new(());
    let start_upd: Update = serde_json::from_value(json!({
        "update_id": 10,
        "message": {
            "message_id": 10, "date": 1,
            "chat": { "id": 77, "type": "private" },
            "from": { "id": 77, "is_bot": false, "first_name": "Ada" },
            "text": "/bad",
            "entities": [{ "offset": 0, "length": 4, "type": "bot_command" }]
        }
    }))
    .expect("start_upd");
    let res = actor.receive(&program, &start_upd).await;
    assert!(matches!(
        res,
        Err(FlowError::ShortWaitInPersistentStep { ref flow_name, ref step })
            if flow_name == "plugin_bad" && step == "ask_illegal"
    ));
    assert!(
        engine
            .load(&bad_flow, "bot-p", "cs:77:77")
            .await
            .expect("load")
            .is_none(),
        "short-wait violation must roll back with zero persisted state"
    );
}
