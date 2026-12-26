//! Comprehensive acceptance tests for `D2` persistent `Flow` (`AC-D2.1`–`AC-D2.7`).

use std::mem;
use std::sync::Mutex;

use pretty_assertions::assert_eq;
use relega_flow::{
    CallFrame, ConfirmAdmitOutcome, ConfirmCommand, DurableFlowDecision, DurableFlowDriver,
    FLOW_ENVELOPE_VERSION, Flow, FlowBuildError, FlowCodecError, FlowEngine, FlowError,
    FlowErrorAction, FlowInstance, FlowOutcome, FlowStep, FlowStore, JsonCodec, KvFlowStore,
    StepDecision, TextStep, WaitInput, WaitKind, callback_step, decode_instance, encode_instance,
    message_step,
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

    // Confirm enters inbox first; timeout becomes due right as confirm is about to commit.
    assert!(matches!(
        driver
            .admit_confirm(address, "cmd-confirm-1", &confirm_cmd)
            .await
            .expect("admit confirm"),
        ConfirmAdmitOutcome::Accepted { .. }
    ));
    clock.set(20_001);
    assert_eq!(driver.admit_due_timeouts().await.expect("admit timeout"), 1);

    // Winning confirm commits in Tx2 -> deletes flow, commits unique operation_key, cancels schedule.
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
