//! Acceptance tests for `D3` multi-flow registry, composition, hooks, middleware,
//! subflows, fork/join, and graph declarations (`AC-D3.1`–`AC-D3.6`).

#[cfg(feature = "telegram")]
use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use relega_flow::{
    ComposedStage, ComposedState, DeclaredTarget, DispatchOutcome, DynStep, Flow, FlowBuildError,
    FlowEngine, FlowError, FlowInstance, FlowOutcome, FlowRegistry, FlowStep, FlowTrigger,
    KvFlowStore, ReentryPolicy, StepDecision, WaitInput, WaitKind, compose_conditional,
    compose_sequential,
};
use relega_storage::{ManualClock, MemoryStore};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Default)]
struct Trace(Mutex<Vec<String>>);

impl Trace {
    fn push(&self, item: impl Into<String>) {
        self.0.lock().expect("trace").push(item.into());
    }

    fn entries(&self) -> Vec<String> {
        self.0.lock().expect("trace").clone()
    }
}

#[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum SimpleStep {
    #[step("ask")]
    Ask,
    #[step("done")]
    Done,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct SimpleData {
    tag: String,
    answer: Option<String>,
}

fn make_simple_flow(
    name: &str,
    wait_kind: WaitKind,
    ttl_ms: Option<u64>,
) -> Arc<Flow<SimpleStep, SimpleData, Trace, String, SimpleData>> {
    let flow_name = name.to_owned();
    let fn_wait = flow_name.clone();
    let fn_cancel = flow_name.clone();
    let fn_timeout = flow_name.clone();
    let fn_exit = flow_name.clone();
    let mut builder = Flow::builder(name, SimpleStep::Ask)
        .step(
            SimpleStep::Ask,
            move |trace: &Trace, mut inst: FlowInstance<SimpleData>| {
                let fn_wait = fn_wait.clone();
                let wk = wait_kind.clone();
                Box::pin(async move {
                    match inst.input().clone() {
                        WaitInput::Pending => {
                            trace.push(format!("{fn_wait}:prompt:{}", inst.data.tag));
                            Ok(StepDecision::wait(inst, wk))
                        }
                        WaitInput::Text(txt) => {
                            trace.push(format!("{fn_wait}:text:{txt}"));
                            inst.data.answer = Some(txt);
                            let out = inst.data.clone();
                            Ok(StepDecision::complete(inst, out))
                        }
                        WaitInput::Callback { data, .. } => {
                            trace.push(format!("{fn_wait}:cb:{data}"));
                            inst.data.answer = Some(data);
                            let out = inst.data.clone();
                            Ok(StepDecision::complete(inst, out))
                        }
                        WaitInput::Photo { file_id, .. } => {
                            trace.push(format!("{fn_wait}:photo:{file_id}"));
                            inst.data.answer = Some(file_id);
                            let out = inst.data.clone();
                            Ok(StepDecision::complete(inst, out))
                        }
                        _ => Ok(StepDecision::wait(inst, wk)),
                    }
                })
            },
        )
        .on_cancel(move |trace: &Trace, _inst, reply| {
            let fn_cancel = fn_cancel.clone();
            let reply = reply.map(ToOwned::to_owned);
            Box::pin(async move {
                trace.push(format!("{fn_cancel}:cancel:{reply:?}"));
                Ok(())
            })
        })
        .on_timeout(move |trace: &Trace, _inst| {
            let fn_timeout = fn_timeout.clone();
            Box::pin(async move {
                trace.push(format!("{fn_timeout}:timeout"));
                Ok(())
            })
        })
        .on_exit(move |trace: &Trace, _inst| {
            let fn_exit = fn_exit.clone();
            Box::pin(async move {
                trace.push(format!("{fn_exit}:exit"));
                Ok(())
            })
        });
    if let Some(ms) = ttl_ms {
        builder = builder.ttl_ms(ms);
    }
    Arc::new(builder.build().expect("simple flow"))
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d3_1_registry_triggers_explicit_call_cancel_background_and_reentry() {
    let clock = ManualClock::new(1_000);
    let store = KvFlowStore::new(MemoryStore::new(clock.clone()));
    let engine = Arc::new(FlowEngine::new(store, clock.clone()));
    let trace = Trace::default();

    let cmd_flow = make_simple_flow("cmd_flow", WaitKind::Text, None);
    let match_flow = make_simple_flow("match_flow", WaitKind::Text, None);
    let callable_flow = make_simple_flow("callable_flow", WaitKind::Text, None);

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    reg.register(Arc::clone(&cmd_flow), FlowTrigger::command("go"), |_| {
        SimpleData {
            tag: "init".into(),
            answer: None,
        }
    })
    .register(
        Arc::clone(&match_flow),
        FlowTrigger::matcher(|inp| matches!(inp, WaitInput::Text(s) if s == "OPEN_MATCH")),
        |_| SimpleData {
            tag: "matched".into(),
            answer: None,
        },
    )
    .register_callable(Arc::clone(&callable_flow), |_| SimpleData {
        tag: "callable".into(),
        answer: None,
    })
    .register_cancel_command("cancel");

    // Unknown flow returns `Err(FlowError::UnknownFlow)`.
    let err = reg
        .call_flow(&trace, "u1", "nonexistent", None)
        .await
        .expect_err("unknown flow");
    assert!(matches!(err, FlowError::UnknownFlow(ref n) if n == "nonexistent"));

    // Start by command -> default `ResumeExisting` re-entry re-renders without resetting!
    let out = reg
        .dispatch_input(
            &trace,
            "u1",
            "d1",
            WaitInput::Command {
                name: "go".into(),
                args: String::new(),
            },
        )
        .await
        .expect("start cmd");
    assert_eq!(
        out,
        DispatchOutcome::Consumed {
            flow_name: "cmd_flow".into()
        }
    );

    // Background mutation + refresh updates active flow without resetting it!
    assert!(
        reg.mutate_active_flow("u1", "cmd_flow", |data| {
            data["tag"] = json!("patched_bg");
        })
        .await
        .expect("bg mutate")
    );
    assert!(
        reg.refresh_flow(&trace, "u1", "cmd_flow")
            .await
            .expect("bg refresh")
    );
    // Refresh on inactive flow returns Ok(false).
    assert!(
        !reg.refresh_flow(&trace, "u1", "callable_flow")
            .await
            .expect("inactive refresh")
    );

    // Re-entering under default `ResumeExisting` preserves `patched_bg`!
    let _ = reg
        .dispatch_input(
            &trace,
            "u1",
            "d2",
            WaitInput::Command {
                name: "go".into(),
                args: String::new(),
            },
        )
        .await
        .expect("reenter resume");
    assert_eq!(
        trace.entries(),
        vec![
            "cmd_flow:prompt:init",
            "cmd_flow:prompt:patched_bg",
            "cmd_flow:prompt:patched_bg",
        ]
    );

    // `RejectIfActive` refuses re-entry with `AlreadyActive`.
    reg.with_reentry("cmd_flow", ReentryPolicy::RejectIfActive);
    let reject = reg
        .call_flow(&trace, "u1", "cmd_flow", None)
        .await
        .expect_err("reject");
    assert!(matches!(
        reject,
        FlowError::AlreadyActive { ref flow_name } if flow_name == "cmd_flow"
    ));

    // `RestartFresh` cancels existing with hooks and starts fresh with explicit initial data.
    reg.with_reentry("cmd_flow", ReentryPolicy::RestartFresh);
    let _ = reg
        .call_flow(
            &trace,
            "u1",
            "cmd_flow",
            Some(json!({"tag": "fresh_seed", "answer": null})),
        )
        .await
        .expect("restart fresh");
    assert!(trace.entries().contains(&"cmd_flow:cancel:None".to_owned()));
    assert!(
        trace
            .entries()
            .contains(&"cmd_flow:prompt:fresh_seed".to_owned())
    );

    // Start second flow by matcher and third flow explicitly via `call_flow`.
    let _ = reg
        .dispatch_input(&trace, "u1", "d3", WaitInput::Text("OPEN_MATCH".into()))
        .await
        .expect("matcher start");
    let _ = reg
        .call_flow(&trace, "u1", "callable_flow", None)
        .await
        .expect("explicit call");

    // Cancel specific instance (`callable_flow`) leaves others intact.
    assert!(
        reg.cancel_instance(&trace, "u1", "callable_flow", Some("bye".into()))
            .await
            .expect("cancel one")
    );
    assert!(
        engine
            .load(&callable_flow, "bot1", "u1")
            .await
            .expect("load")
            .is_none()
    );
    assert!(
        engine
            .load(&cmd_flow, "bot1", "u1")
            .await
            .expect("load")
            .is_some()
    );

    // Cancel all remaining user flows via `/cancel`.
    let cancel_out = reg
        .dispatch_input(
            &trace,
            "u1",
            "d4",
            WaitInput::Command {
                name: "cancel".into(),
                args: String::new(),
            },
        )
        .await
        .expect("cancel all");
    assert_eq!(cancel_out, DispatchOutcome::Cancelled { count: 2 });
    assert!(
        engine
            .load(&cmd_flow, "bot1", "u1")
            .await
            .expect("load")
            .is_none()
    );
    assert!(
        engine
            .load(&match_flow, "bot1", "u1")
            .await
            .expect("load")
            .is_none()
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d3_2_conflict_resolution_tiebreak_expired_cleanup_and_callback_filters() {
    let clock = ManualClock::new(1_000);
    let store = KvFlowStore::new(MemoryStore::new(clock.clone()));
    let engine = Arc::new(FlowEngine::new(store, clock.clone()));
    let trace = Trace::default();

    let alpha = make_simple_flow("alpha", WaitKind::Text, None);
    let beta = make_simple_flow("beta", WaitKind::Text, Some(500));
    let cb_flow = make_simple_flow("cb_flow", WaitKind::callback_prefix("dlg:a:"), None);

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    reg.register_callable(Arc::clone(&alpha), |_| SimpleData {
        tag: "a".into(),
        answer: None,
    })
    .register_callable(Arc::clone(&beta), |_| SimpleData {
        tag: "b".into(),
        answer: None,
    })
    .register_callable(Arc::clone(&cb_flow), |_| SimpleData {
        tag: "cb".into(),
        answer: None,
    })
    .with_callback_filter("cb_flow", |data| data.starts_with("dlg:a:"))
    .with_orphan_callback_handler(
        |data| data.starts_with("dlg:a:"),
        |trace: &Trace, _id, data| {
            let data = data.to_owned();
            Box::pin(async move {
                trace.push(format!("orphan:{data}"));
                Ok(())
            })
        },
    );

    // 1. Tie at exact same `updated_at_ms = 1000`: ascending flow name (`alpha` < `beta`) wins!
    let _ = reg
        .call_flow(&trace, "u1", "beta", None)
        .await
        .expect("beta");
    let _ = reg
        .call_flow(&trace, "u1", "alpha", None)
        .await
        .expect("alpha");
    let res = reg
        .dispatch_input(&trace, "u1", "d1", WaitInput::Text("tie".into()))
        .await
        .expect("tie dispatch");
    assert_eq!(
        res,
        DispatchOutcome::Consumed {
            flow_name: "alpha".into()
        }
    );
    // Only ONE flow consumed the update: `beta` is still active!
    assert!(
        engine
            .load(&beta, "bot1", "u1")
            .await
            .expect("load beta")
            .is_some()
    );

    // 2. Most recently updated wins while BOTH `alpha` and `beta` are live:
    //    `beta` refreshed at t=1100 beats lexicographically earlier `alpha` started at t=1050!
    clock.set(1_050);
    let _ = reg
        .call_flow(&trace, "u1", "alpha", None)
        .await
        .expect("alpha2");
    clock.set(1_100);
    let _ = reg
        .refresh_flow(&trace, "u1", "beta")
        .await
        .expect("refresh beta");

    clock.set(1_200); // `< 1500`, so BOTH `alpha` and `beta` are live!
    let live_recent = reg
        .dispatch_input(
            &trace,
            "u1",
            "d1_live",
            WaitInput::Text("recent_wins".into()),
        )
        .await
        .expect("live recent wins");
    assert_eq!(
        live_recent,
        DispatchOutcome::Consumed {
            flow_name: "beta".into()
        }
    );
    assert!(
        trace
            .entries()
            .contains(&"beta:text:recent_wins".to_owned())
    );
    assert!(
        engine
            .load(&alpha, "bot1", "u1")
            .await
            .expect("alpha still active")
            .is_some()
    );

    // 3. Re-start `beta` at t=1200 (`updated_at=1200 > alpha's 1050`, `ttl=500` -> expires at 1701),
    //    then advance past `beta`'s TTL: expired `beta` cleans up and yields to `alpha`!
    let _ = reg
        .call_flow(&trace, "u1", "beta", None)
        .await
        .expect("beta2");
    clock.set(1_701);
    let res2 = reg
        .dispatch_input(&trace, "u1", "d2", WaitInput::Text("after_expiry".into()))
        .await
        .expect("after expiry");
    assert_eq!(
        res2,
        DispatchOutcome::Consumed {
            flow_name: "alpha".into()
        }
    );
    assert!(trace.entries().contains(&"beta:timeout".to_owned()));
    assert!(trace.entries().contains(&"beta:exit".to_owned()));
    assert!(
        trace
            .entries()
            .contains(&"alpha:text:after_expiry".to_owned())
    );
    assert!(
        engine
            .load(&beta, "bot1", "u1")
            .await
            .expect("beta deleted")
            .is_none()
    );

    // 3. Callback prefix match, foreign callback passes through, finished button hits orphan handler!
    let _ = reg
        .call_flow(&trace, "u1", "cb_flow", None)
        .await
        .expect("cb_flow");
    let foreign = reg
        .dispatch_input(
            &trace,
            "u1",
            "d3",
            WaitInput::Callback {
                id: "q1".into(),
                data: "other:btn".into(),
            },
        )
        .await
        .expect("foreign cb");
    assert_eq!(foreign, DispatchOutcome::Ignored);

    let own = reg
        .dispatch_input(
            &trace,
            "u1",
            "d4",
            WaitInput::Callback {
                id: "q2".into(),
                data: "dlg:a:ok".into(),
            },
        )
        .await
        .expect("own cb");
    assert_eq!(
        own,
        DispatchOutcome::Consumed {
            flow_name: "cb_flow".into()
        }
    );
    // Now `cb_flow` is finished: pressing its button triggers orphan callback handler!
    let stale = reg
        .dispatch_input(
            &trace,
            "u1",
            "d5",
            WaitInput::Callback {
                id: "q3".into(),
                data: "dlg:a:ok".into(),
            },
        )
        .await
        .expect("orphan cb");
    assert_eq!(stale, DispatchOutcome::OrphanCallbackHandled);
    assert!(trace.entries().contains(&"orphan:dlg:a:ok".to_owned()));
}

#[cfg(feature = "telegram")]
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d3_3_and_d3_4_telegram_attachment_order_and_short_wait_diagnostic() {
    use relega_core::bot::{Actor, Bot, Change, Context, Plugin, Program};
    use relega_core::wait::wait_text;
    use relega_flow::{FlowRegistryPlugin, TelegramFlowCtx};
    use relega_types::model::Update;

    struct PhotoPlugin(Arc<Trace>);
    impl Plugin<(), FlowError<String>, Arc<Trace>, Update> for PhotoPlugin {
        fn handle(
            &self,
            ctx: Context<'_, (), Arc<Trace>, Update>,
        ) -> impl Future<Output = Result<Change<()>, FlowError<String>>> {
            if ctx
                .update
                .message
                .as_deref()
                .and_then(|m| m.photo.as_ref())
                .is_some()
            {
                self.0.push("photo_plugin");
                return ready(Ok(Change::Handled));
            }
            ready(Ok(Change::Pass))
        }
    }

    let photo_update = |uid: i64| -> Update {
        serde_json::from_value(json!({
            "update_id": uid,
            "message": {
                "message_id": uid,
                "date": 0,
                "chat": {"id": 99, "type": "private"},
                "from": {"id": 99, "is_bot": false, "first_name": "Ada"},
                "photo": [{"file_id": "ph_1", "file_unique_id": "u1", "width": 100, "height": 100}]
            }
        }))
        .expect("photo update")
    };
    let cmd_update = |uid: i64, cmd: &str| -> Update {
        serde_json::from_value(json!({
            "update_id": uid,
            "message": {
                "message_id": uid,
                "date": 0,
                "chat": {"id": 99, "type": "private"},
                "from": {"id": 99, "is_bot": false, "first_name": "Ada"},
                "text": cmd,
                "entities": [{"type": "bot_command", "offset": 0, "length": cmd.len()}]
            }
        }))
        .expect("cmd update")
    };

    // Compare both attachment orders:
    // Order A: FlowRegistryPlugin FIRST, then PhotoPlugin.
    // Order B: PhotoPlugin FIRST, then FlowRegistryPlugin.
    for flow_first in [true, false] {
        let trace = Arc::new(Trace::default());
        let clock = ManualClock::new(100);
        let engine = Arc::new(FlowEngine::new(
            KvFlowStore::new(MemoryStore::new(clock.clone())),
            clock,
        ));
        let photo_flow = Arc::new(
            Flow::builder("photo_flow", SimpleStep::Ask)
                .step(
                    SimpleStep::Ask,
                    |ctx: &TelegramFlowCtx<(), Arc<Trace>>, inst: FlowInstance<SimpleData>| {
                        Box::pin(async move {
                            match inst.input().clone() {
                                WaitInput::Photo { file_id, .. } => {
                                    ctx.deps.push(format!("flow_photo:{file_id}"));
                                    let data = inst.data.clone();
                                    Ok(StepDecision::complete(inst, data))
                                }
                                _ => Ok(StepDecision::wait(inst, WaitKind::Photo)),
                            }
                        })
                    },
                )
                .build()
                .expect("photo_flow"),
        );
        // Sibling flow waiting on callbacks must NOT alter photo_flow's filter!
        let sibling_flow = Arc::new(
            Flow::<SimpleStep, SimpleData, TelegramFlowCtx<(), Arc<Trace>>, String>::builder(
                "sibling_cb",
                SimpleStep::Ask,
            )
            .step(
                SimpleStep::Ask,
                |_ctx: &TelegramFlowCtx<(), Arc<Trace>>, inst: FlowInstance<SimpleData>| {
                    Box::pin(async move {
                        Ok(StepDecision::wait(inst, WaitKind::callback_prefix("sib:")))
                    })
                },
            )
            .build()
            .expect("sibling_flow"),
        );

        let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
        reg.register(
            Arc::clone(&photo_flow),
            FlowTrigger::command("upload"),
            |_| SimpleData::default(),
        )
        .register(
            Arc::clone(&sibling_flow),
            FlowTrigger::command("sib"),
            |_| SimpleData::default(),
        )
        .with_callback_filter("sibling_cb", |d| d.starts_with("sib:"));
        let reg = Arc::new(reg);

        let make_ctx =
            |ctx: &Context<'_, (), Arc<Trace>, Update>, bot_key: &str, sess_key: &str| {
                TelegramFlowCtx {
                    session: (),
                    deps: Arc::clone(ctx.deps),
                    update: ctx.update.clone(),
                    scope: ctx.scope(),
                    wait: ctx.wait(),
                    bot_key: bot_key.to_owned(),
                    session_key: sess_key.to_owned(),
                    chat_id: Some(99),
                    user_id: Some(99),
                }
            };

        let mut actor = Actor::new(());
        if flow_first {
            let bot = Bot::new(Arc::clone(&trace))
                .plugin(FlowRegistryPlugin::new(Arc::clone(&reg), make_ctx))
                .plugin(PhotoPlugin(Arc::clone(&trace)));

            // Inactive flow NEVER intercepts photos!
            let _ = actor.receive(&bot, &photo_update(1)).await;
            assert_eq!(trace.entries(), vec!["photo_plugin"]);

            // Activate photo_flow -> FlowRegistryPlugin is mounted first, so it wins!
            let _ = actor.receive(&bot, &cmd_update(2, "/upload")).await;
            let _ = actor.receive(&bot, &photo_update(3)).await;
            assert_eq!(trace.entries(), vec!["photo_plugin", "flow_photo:ph_1"]);
        } else {
            let bot = Bot::new(Arc::clone(&trace))
                .plugin(PhotoPlugin(Arc::clone(&trace)))
                .plugin(FlowRegistryPlugin::new(Arc::clone(&reg), make_ctx));

            // Inactive flow never intercepts photos.
            let _ = actor.receive(&bot, &photo_update(1)).await;
            assert_eq!(trace.entries(), vec!["photo_plugin"]);

            // Even when photo_flow is active, PhotoPlugin mounted earlier wins by P2 order!
            let _ = actor.receive(&bot, &cmd_update(2, "/upload")).await;
            let _ = actor.receive(&bot, &photo_update(3)).await;
            assert_eq!(trace.entries(), vec!["photo_plugin", "photo_plugin"]);
        }
    }

    // `AC-D3.4`: Attempting a short in-memory `wait` inside a persistent flow step is diagnosed!
    let trace = Arc::new(Trace::default());
    let clock = ManualClock::new(100);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let illegal_flow = Arc::new(
        Flow::<SimpleStep, SimpleData, TelegramFlowCtx<(), Arc<Trace>>, String>::builder(
            "illegal_wait",
            SimpleStep::Ask,
        )
        .step(
            SimpleStep::Ask,
            |ctx: &TelegramFlowCtx<(), Arc<Trace>>, inst: FlowInstance<SimpleData>| {
                Box::pin(async move {
                    let plan =
                        wait_text().then(|_txt: String, _c: Context<'_, (), Arc<Trace>>| async {
                            Ok::<Change<()>, FlowError<String>>(Change::Handled)
                        });
                    // Both `try_arm` returns Err AND `arm` records the violation!
                    assert!(ctx.wait.try_arm(plan).is_err());
                    Ok(StepDecision::wait(inst, WaitKind::Text))
                })
            },
        )
        .build()
        .expect("illegal_flow"),
    );
    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    reg.register(
        Arc::clone(&illegal_flow),
        FlowTrigger::command("bad"),
        |_| SimpleData::default(),
    );
    let plugin = FlowRegistryPlugin::new(
        Arc::new(reg),
        |ctx: &Context<'_, (), Arc<Trace>, Update>, bot_key: &str, sess_key: &str| {
            TelegramFlowCtx {
                session: (),
                deps: Arc::clone(ctx.deps),
                update: ctx.update.clone(),
                scope: ctx.scope(),
                wait: ctx.wait(),
                bot_key: bot_key.to_owned(),
                session_key: sess_key.to_owned(),
                chat_id: Some(99),
                user_id: Some(99),
            }
        },
    );
    let bot = Bot::new(trace).plugin(plugin);
    let mut actor = Actor::new(());
    let outcome = actor.receive(&bot, &cmd_update(10, "/bad")).await;
    assert!(matches!(
        outcome,
        Err(FlowError::ShortWaitInPersistentStep {
            ref flow_name,
            ref step,
        }) if flow_name == "illegal_wait" && step == "ask"
    ));
    assert!(!actor.has_active_wait());
    assert!(
        engine
            .load(&illegal_flow, "bot1", "cs:99:99")
            .await
            .expect("load")
            .is_none(),
        "short-wait violation must roll back with zero persisted state on disk"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d3_4_branches_composition_middleware_and_hooks() {
    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum TraceStep {
        #[step("route")]
        Route,
        #[step("tier_a")]
        TierA,
        #[step("tier_b")]
        TierB,
        #[step("tier_c")]
        TierC,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct TierData {
        score: u32,
        note: String,
    }

    let clock = ManualClock::new(1_000);
    let engine = FlowEngine::new(KvFlowStore::new(MemoryStore::new(clock.clone())), clock);
    let trace = Trace::default();

    // Multi-way branch + global middleware + per-step middleware + enter/exit hooks.
    // Waiting MUST NOT fire `on_step_exit`; advancing/completing DOES fire `on_step_exit`!
    let flow = Flow::<TraceStep, TierData, Trace, String>::builder("tiered", TraceStep::Route)
        .multi_conditional(
            TraceStep::Route,
            vec![
                (
                    Arc::new(|i: &FlowInstance<TierData>| i.data.score >= 90),
                    TraceStep::TierA,
                ),
                (
                    Arc::new(|i: &FlowInstance<TierData>| i.data.score >= 50),
                    TraceStep::TierB,
                ),
            ],
            TraceStep::TierC,
        )
        .on_flow_enter(|t: &Trace, inst| {
            Box::pin(async move {
                t.push("flow:enter");
                Ok(inst)
            })
        })
        .middleware(|t: &Trace, inst, next| {
            Box::pin(async move {
                t.push(format!("mw:global:before:{}", inst.step));
                let res = next(t, inst).await;
                t.push("mw:global:after");
                res
            })
        })
        .step(TraceStep::TierA, |_t, inst| {
            Box::pin(async move { Ok(StepDecision::complete(inst.clone(), inst.data)) })
        })
        .step(
            TraceStep::TierB,
            |t: &Trace, mut inst: FlowInstance<TierData>| {
                Box::pin(async move {
                    match inst.input().clone() {
                        WaitInput::Pending => {
                            t.push("step:tier_b:wait");
                            Ok(StepDecision::wait(inst, WaitKind::Text))
                        }
                        WaitInput::Text(txt) => {
                            t.push(format!("step:tier_b:resume:{txt}"));
                            inst.data.note = txt;
                            let out = inst.data.clone();
                            Ok(StepDecision::complete(inst, out))
                        }
                        _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                    }
                })
            },
        )
        .step_middleware(TraceStep::TierB, |t: &Trace, inst, next| {
            Box::pin(async move {
                t.push("mw:step:before");
                let res = next(t, inst).await;
                t.push("mw:step:after");
                res
            })
        })
        .on_step_enter(TraceStep::TierB, |t: &Trace, inst| {
            Box::pin(async move {
                t.push("step:tier_b:enter");
                Ok(inst)
            })
        })
        .on_step_exit(TraceStep::TierB, |t: &Trace, inst| {
            Box::pin(async move {
                t.push("step:tier_b:exit");
                Ok(inst)
            })
        })
        .step(TraceStep::TierC, |_t, inst| {
            Box::pin(async move { Ok(StepDecision::complete(inst.clone(), inst.data)) })
        })
        .on_exit(|t: &Trace, _inst| {
            Box::pin(async move {
                t.push("flow:exit");
                Ok(())
            })
        })
        .build()
        .expect("tiered flow");

    let out1 = engine
        .start(
            &flow,
            &trace,
            "b",
            "s1",
            TierData {
                score: 75,
                note: String::new(),
            },
        )
        .await
        .expect("start");
    assert!(matches!(
        out1,
        FlowOutcome::Waiting {
            step: TraceStep::TierB,
            ..
        }
    ));
    // Notice `step:tier_b:exit` did NOT fire when entering `Wait`!
    assert_eq!(
        trace.entries(),
        vec![
            "flow:enter",
            "step:tier_b:enter",
            "mw:global:before:tier_b",
            "mw:step:before",
            "step:tier_b:wait",
            "mw:step:after",
            "mw:global:after",
        ]
    );

    let out2 = engine
        .resume(&flow, &trace, "b", "s1", "d1", WaitInput::Text("ok".into()))
        .await
        .expect("resume");
    assert!(matches!(out2, FlowOutcome::Completed { .. }));
    assert_eq!(
        trace.entries(),
        vec![
            "flow:enter",
            "step:tier_b:enter",
            "mw:global:before:tier_b",
            "mw:step:before",
            "step:tier_b:wait",
            "mw:step:after",
            "mw:global:after",
            "step:tier_b:enter",
            "mw:global:before:tier_b",
            "mw:step:before",
            "step:tier_b:resume:ok",
            "mw:step:after",
            "mw:global:after",
            "step:tier_b:exit",
            "flow:exit",
        ]
    );

    // Persistent sequential + conditional composition surviving `Wait`!
    let stage1 = make_simple_flow("s1", WaitKind::Text, None);
    let stage2 = make_simple_flow("s2", WaitKind::Text, None);
    let seq = compose_sequential(
        "seq_flow",
        vec![
            ComposedStage::new(Arc::clone(&stage1), |st| SimpleData {
                tag: st.seed.as_str().unwrap_or("seed").to_owned(),
                answer: None,
            }),
            ComposedStage::new(Arc::clone(&stage2), |st| SimpleData {
                tag: st
                    .last_output()
                    .and_then(|v| v.get("answer"))
                    .and_then(Value::as_str)
                    .unwrap_or("prev")
                    .to_owned(),
                answer: None,
            }),
        ],
    )
    .expect("seq");

    let seq_trace = Trace::default();
    let w1 = engine
        .start(
            &seq,
            &seq_trace,
            "b",
            "u_seq",
            ComposedState::new(json!("first")),
        )
        .await
        .expect("seq start");
    assert!(matches!(w1, FlowOutcome::Waiting { .. }));
    let w2 = engine
        .resume(
            &seq,
            &seq_trace,
            "b",
            "u_seq",
            "sd1",
            WaitInput::Text("from1".into()),
        )
        .await
        .expect("seq step1");
    assert!(matches!(w2, FlowOutcome::Waiting { .. }));
    let done = engine
        .resume(
            &seq,
            &seq_trace,
            "b",
            "u_seq",
            "sd2",
            WaitInput::Text("from2".into()),
        )
        .await
        .expect("seq step2");
    let FlowOutcome::Completed { result, .. } = done else {
        panic!("expected sequential completion, got {done:?}");
    };
    assert_eq!(result.len(), 2);
    assert_eq!(result[0]["answer"], "from1");
    assert_eq!(result[1]["tag"], "from1");
    assert_eq!(result[1]["answer"], "from2");

    let cond = compose_conditional(
        "cond_flow",
        |st| st.seed.as_bool().unwrap_or(false),
        ComposedStage::new(Arc::clone(&stage1), |_| SimpleData {
            tag: "yes".into(),
            answer: None,
        }),
        ComposedStage::new(Arc::clone(&stage2), |_| SimpleData {
            tag: "no".into(),
            answer: None,
        }),
    )
    .expect("cond");
    let cond_trace = Trace::default();
    let _ = engine
        .start(
            &cond,
            &cond_trace,
            "b",
            "u_cond",
            ComposedState::new(json!(false)),
        )
        .await
        .expect("cond start");
    let cond_done = engine
        .resume(
            &cond,
            &cond_trace,
            "b",
            "u_cond",
            "cd1",
            WaitInput::Text("picked_false".into()),
        )
        .await
        .expect("cond resume");
    let FlowOutcome::Completed { result, .. } = cond_done else {
        panic!("expected conditional completion");
    };
    assert_eq!(result["tag"], "no");
    assert_eq!(result["answer"], "picked_false");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d3_5_subflows_embedded_steps_and_restart_recovery() {
    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum AddrStep {
        #[step("city")]
        City,
        #[step("street")]
        Street,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct AddrData {
        city: String,
        street: String,
    }

    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum OrderStep {
        #[step("collect_addr")]
        CollectAddr,
        #[step("summary")]
        Summary,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct OrderData {
        customer: String,
        address: Option<String>,
        return_count: u32,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct EmbeddedParentData {
        addr: AddrData,
        final_line: Option<String>,
    }

    let build_parent = || {
        let addr_flow = Arc::new(
            Flow::<AddrStep, AddrData, Trace, String, String>::builder(
                "address_sub",
                AddrStep::City,
            )
            .step(
                AddrStep::City,
                |_ctx: &Trace, mut inst: FlowInstance<AddrData>| {
                    Box::pin(async move {
                        match inst.input().clone() {
                            WaitInput::Text(city) => {
                                inst.data.city = city;
                                Ok(StepDecision::next(inst, AddrStep::Street))
                            }
                            _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                        }
                    })
                },
            )
            .step(
                AddrStep::Street,
                |_ctx: &Trace, mut inst: FlowInstance<AddrData>| {
                    Box::pin(async move {
                        match inst.input().clone() {
                            WaitInput::Text(street) => {
                                inst.data.street = street;
                                let formatted = format!("{}, {}", inst.data.city, inst.data.street);
                                Ok(StepDecision::complete(inst, formatted))
                            }
                            _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                        }
                    })
                },
            )
            .build()
            .expect("addr_flow"),
        );

        let parent = Flow::builder("order", OrderStep::CollectAddr)
            .on_flow_leave(|t: &Trace, inst| {
                Box::pin(async move {
                    t.push("parent:leave");
                    Ok(inst)
                })
            })
            .subflow(
                "address",
                OrderStep::CollectAddr,
                OrderStep::Summary,
                Arc::clone(&addr_flow),
                |_parent: &FlowInstance<OrderData>, _args| AddrData::default(),
                |parent: &mut FlowInstance<OrderData>, formatted: String| {
                    parent.data.address = Some(formatted);
                    parent.data.return_count += 1;
                },
            )
            .step(
                OrderStep::Summary,
                |t: &Trace, inst: FlowInstance<OrderData>| {
                    Box::pin(async move {
                        t.push(format!(
                            "summary:{}:{}:{}",
                            inst.data.customer,
                            inst.data.address.as_deref().unwrap_or(""),
                            inst.data.return_count
                        ));
                        let out = inst.data.clone();
                        Ok(StepDecision::complete(inst, out))
                    })
                },
            )
            .build()
            .expect("order flow");
        (parent, addr_flow)
    };

    // Shared persistent KV backend surviving simulated process restart!
    let backing = MemoryStore::new(ManualClock::new(1_000));
    let trace = Trace::default();

    // Process 1: start parent, answer child step 1 (`city`), stop while parked on `street`!
    {
        let engine1 = FlowEngine::new(KvFlowStore::new(backing.clone()), ManualClock::new(1_000));
        let (parent1, _) = build_parent();
        let w1 = engine1
            .start(
                &parent1,
                &trace,
                "bot1",
                "u1",
                OrderData {
                    customer: "Alice".into(),
                    address: None,
                    return_count: 0,
                },
            )
            .await
            .expect("start");
        assert!(matches!(w1, FlowOutcome::Waiting { .. }));
        let w2 = engine1
            .resume(
                &parent1,
                &trace,
                "bot1",
                "u1",
                "d_city",
                WaitInput::Text("Moscow".into()),
            )
            .await
            .expect("city");
        assert!(matches!(w2, FlowOutcome::Waiting { .. }));
        // Process 1 drops here with child parked at `street`!
    }

    // Process 2 (fresh engine & freshly constructed flows against the same backing store):
    let engine2 = FlowEngine::new(KvFlowStore::new(backing.clone()), ManualClock::new(2_000));
    let (parent2, addr_flow2) = build_parent();
    let completed = engine2
        .resume(
            &parent2,
            &trace,
            "bot1",
            "u1",
            "d_street",
            WaitInput::Text("Arbat 1".into()),
        )
        .await
        .expect("street after restart");
    let FlowOutcome::Completed { result, .. } = completed else {
        panic!("expected parent completion after restart, got {completed:?}");
    };
    assert_eq!(result.address.as_deref(), Some("Moscow, Arbat 1"));
    assert_eq!(result.return_count, 1);
    assert_eq!(
        trace.entries(),
        vec!["parent:leave", "summary:Alice:Moscow, Arbat 1:1"]
    );
    // Re-delivering `d_street` after completion does nothing (result returned strictly once!).
    let replay = engine2
        .resume(
            &parent2,
            &trace,
            "bot1",
            "u1",
            "d_street",
            WaitInput::Text("Arbat 1".into()),
        )
        .await
        .expect("replay");
    assert_eq!(replay, FlowOutcome::Ignored);

    // Also verify `embed_steps` namespaced step embedding (`address::city`, `address::street`)!
    let embedded_flow = Flow::builder("embedded_order", DynStep::new("address::city"))
        .embed_steps(
            "address",
            &addr_flow2,
            DynStep::new("done"),
            |p: &EmbeddedParentData| p.addr.clone(),
            |p: &mut EmbeddedParentData, c: AddrData| p.addr = c,
            |p: &mut EmbeddedParentData, line: String| p.final_line = Some(line),
        )
        .step(
            DynStep::new("done"),
            |_t: &Trace, inst: FlowInstance<EmbeddedParentData>| {
                Box::pin(async move {
                    let out = inst.data.clone();
                    Ok(StepDecision::complete(inst, out))
                })
            },
        )
        .build()
        .expect("embedded flow");

    let e1 = engine2
        .start(
            &embedded_flow,
            &trace,
            "bot1",
            "u2",
            EmbeddedParentData::default(),
        )
        .await
        .expect("start embedded");
    assert!(matches!(
        e1,
        FlowOutcome::Waiting { ref step, .. } if step.as_str() == "address::city"
    ));
    let e2 = engine2
        .resume(
            &embedded_flow,
            &trace,
            "bot1",
            "u2",
            "e1",
            WaitInput::Text("Paris".into()),
        )
        .await
        .expect("embed city");
    assert!(matches!(
        e2,
        FlowOutcome::Waiting { ref step, .. } if step.as_str() == "address::street"
    ));
    let e3 = engine2
        .resume(
            &embedded_flow,
            &trace,
            "bot1",
            "u2",
            "e2",
            WaitInput::Text("Rivoli 5".into()),
        )
        .await
        .expect("embed street");
    let FlowOutcome::Completed { result, .. } = e3 else {
        panic!("expected embedded completion");
    };
    assert_eq!(result.final_line.as_deref(), Some("Paris, Rivoli 5"));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d3_6_fork_join_declared_order_and_graph_declarations() {
    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum ForkStep {
        #[step("fork")]
        Fork,
        #[step("branch_a")]
        BranchA,
        #[step("branch_b")]
        BranchB,
        #[step("branch_c")]
        BranchC,
        #[step("join")]
        Join,
    }

    // Build-time validation of declared transitions rejects unknown steps!
    let bad = Flow::<DynStep, SimpleData, Trace, String>::builder("bad", DynStep::new("start"))
        .step(DynStep::new("start"), |_t, inst| {
            Box::pin(async move { Ok(StepDecision::wait(inst, WaitKind::Any)) })
        })
        .declare_next(DynStep::new("start"), DynStep::new("missing_target"))
        .build();
    assert_eq!(
        bad.expect_err("unknown declared target"),
        FlowBuildError::UnknownDeclaredStep("missing_target".into())
    );

    let trace = Trace::default();
    let flow = Flow::<ForkStep, SimpleData, Trace, String>::builder("checkout", ForkStep::Fork)
        .parallel(
            ForkStep::Fork,
            vec![ForkStep::BranchA, ForkStep::BranchB, ForkStep::BranchC],
            ForkStep::Join,
        )
        .step(ForkStep::BranchA, |t: &Trace, inst: FlowInstance<SimpleData>| {
            Box::pin(async move {
                t.push("run:branch_a");
                Ok(StepDecision::complete_parallel_step(
                    inst,
                    ForkStep::BranchA,
                    json!({"ok": "A"}),
                ))
            })
        })
        .step(ForkStep::BranchB, |t: &Trace, inst: FlowInstance<SimpleData>| {
            Box::pin(async move {
                match inst.input().clone() {
                    WaitInput::Pending => {
                        t.push("wait:branch_b");
                        Ok(StepDecision::wait(inst, WaitKind::Text))
                    }
                    WaitInput::Text(v) => {
                        t.push(format!("run:branch_b:{v}"));
                        Ok(StepDecision::complete_parallel_step(
                            inst,
                            ForkStep::BranchB,
                            json!({"input": v}),
                        ))
                    }
                    _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                }
            })
        })
        .step(ForkStep::BranchC, |t: &Trace, inst: FlowInstance<SimpleData>| {
            Box::pin(async move {
                t.push("run:branch_c");
                Ok(StepDecision::complete_parallel_step(
                    inst,
                    ForkStep::BranchC,
                    json!(42),
                ))
            })
        })
        .step(ForkStep::Join, |t: &Trace, mut inst: FlowInstance<SimpleData>| {
            Box::pin(async move {
                let results = inst.parallel_results().cloned().expect("parallel results");
                t.push(format!(
                    "join:a={}:b={}:c={}",
                    results["branch_a"]["ok"], results["branch_b"]["input"], results["branch_c"]
                ));
                inst.data.tag = "joined".into();
                let out = inst.data.clone();
                Ok(StepDecision::complete(inst, out))
            })
        })
        // Declared transitions are validated and readable for T3 graph export,
        // and intentionally point differently (`Join -> BranchA`) to prove they NEVER alter execution!
        .declare_next(ForkStep::Join, ForkStep::BranchA)
        .declare_complete(ForkStep::Join)
        .declare_cancel(ForkStep::BranchB)
        .build()
        .expect("fork/join flow");

    let meta = flow.graph_metadata();
    assert_eq!(meta.parallels.len(), 1);
    assert_eq!(
        meta.parallels[0].steps,
        vec!["branch_a", "branch_b", "branch_c"]
    );
    assert_eq!(meta.parallels[0].join_step, "join");
    assert_eq!(meta.declared_transitions.len(), 3);
    assert_eq!(
        meta.declared_transitions[1].targets,
        vec![DeclaredTarget::ToComplete]
    );

    let clock = ManualClock::new(1_000);
    let engine = FlowEngine::new(KvFlowStore::new(MemoryStore::new(clock.clone())), clock);
    let w = engine
        .start(&flow, &trace, "b", "u1", SimpleData::default())
        .await
        .expect("start fork");
    assert!(matches!(
        w,
        FlowOutcome::Waiting {
            step: ForkStep::BranchB,
            ..
        }
    ));
    let done = engine
        .resume(
            &flow,
            &trace,
            "b",
            "u1",
            "d1",
            WaitInput::Text("mid".into()),
        )
        .await
        .expect("resume branch_b");
    assert!(matches!(
        done,
        FlowOutcome::Completed {
            result: SimpleData { ref tag, .. },
            ..
        } if tag == "joined"
    ));
    assert_eq!(
        trace.entries(),
        vec![
            "run:branch_a",
            "wait:branch_b",
            "run:branch_b:mid",
            "run:branch_c",
            "join:a=\"A\":b=\"mid\":c=42",
        ]
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies reusing one child flow across two subflow attachments and two sequential stages"
)]
async fn reused_child_flow_attachments_and_compose_sequential() {
    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum ParentStep {
        #[step("pick_first")]
        PickFirst,
        #[step("pick_second")]
        PickSecond,
        #[step("done")]
        Done,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct PairData {
        first: Option<String>,
        second: Option<String>,
    }

    let child = make_simple_flow("shared_child", WaitKind::Text, None);
    let parent = Flow::<ParentStep, PairData, Trace, String, PairData>::builder(
        "two_picks",
        ParentStep::PickFirst,
    )
    .subflow(
        "first_pick",
        ParentStep::PickFirst,
        ParentStep::PickSecond,
        Arc::clone(&child),
        |_p, _args| SimpleData {
            tag: "slot1".into(),
            answer: None,
        },
        |p: &mut FlowInstance<PairData>, out: SimpleData| {
            p.data.first = out.answer;
        },
    )
    .subflow(
        "second_pick",
        ParentStep::PickSecond,
        ParentStep::Done,
        Arc::clone(&child),
        |_p, _args| SimpleData {
            tag: "slot2".into(),
            answer: None,
        },
        |p: &mut FlowInstance<PairData>, out: SimpleData| {
            p.data.second = out.answer;
        },
    )
    .step(ParentStep::Done, |_t, inst: FlowInstance<PairData>| {
        Box::pin(async move {
            let out = inst.data.clone();
            Ok(StepDecision::complete(inst, out))
        })
    })
    .build()
    .expect("parent with reused child");

    let clock = ManualClock::new(1_000);
    let engine = FlowEngine::new(KvFlowStore::new(MemoryStore::new(clock.clone())), clock);
    let trace = Trace::default();

    let _ = engine
        .start(&parent, &trace, "b", "u1", PairData::default())
        .await
        .expect("start");
    let loaded1 = engine
        .load(&parent, "b", "u1")
        .await
        .expect("load1")
        .expect("waiting1");
    assert_eq!(
        loaded1.subflow_state.as_ref().expect("sub1").subflow_name,
        "first_pick"
    );

    let _ = engine
        .resume(
            &parent,
            &trace,
            "b",
            "u1",
            "d1",
            WaitInput::Text("one".into()),
        )
        .await
        .expect("resume1");
    let loaded2 = engine
        .load(&parent, "b", "u1")
        .await
        .expect("load2")
        .expect("waiting2");
    assert_eq!(
        loaded2.subflow_state.as_ref().expect("sub2").subflow_name,
        "second_pick"
    );

    let done = engine
        .resume(
            &parent,
            &trace,
            "b",
            "u1",
            "d2",
            WaitInput::Text("two".into()),
        )
        .await
        .expect("resume2");
    assert_eq!(
        done,
        FlowOutcome::Completed {
            instance_id: loaded1.instance_id,
            result: PairData {
                first: Some("one".into()),
                second: Some("two".into()),
            },
        }
    );

    // Same reusable child flow used twice inside `compose_sequential` succeeds without DuplicateSubflow!
    let seq = compose_sequential(
        "seq_reused",
        vec![
            ComposedStage::new(Arc::clone(&child), |_| SimpleData {
                tag: "first".into(),
                answer: None,
            }),
            ComposedStage::new(Arc::clone(&child), |st| SimpleData {
                tag: st
                    .last_output()
                    .and_then(|v| v.get("answer"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                answer: None,
            }),
        ],
    )
    .expect("compose_sequential with reused child");

    let _ = engine
        .start(&seq, &trace, "b", "u2", ComposedState::new(json!("seed")))
        .await
        .expect("seq start");
    let _ = engine
        .resume(&seq, &trace, "b", "u2", "s1", WaitInput::Text("A".into()))
        .await
        .expect("seq stage1");
    let FlowOutcome::Completed { result, .. } = engine
        .resume(&seq, &trace, "b", "u2", "s2", WaitInput::Text("B".into()))
        .await
        .expect("seq stage2")
    else {
        panic!("expected seq completion");
    };
    assert_eq!(result.len(), 2);
    assert_eq!(result[0]["answer"], "A");
    assert_eq!(result[1]["tag"], "A");
    assert_eq!(result[1]["answer"], "B");
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies nested sequential/conditional composition across process restart"
)]
async fn nested_composition_both_directions_survives_process_restart() {
    let build_cond_in_seq = || {
        let yes_flow = make_simple_flow("yes_branch", WaitKind::Text, None);
        let no_flow = make_simple_flow("no_branch", WaitKind::Text, None);
        let tail_flow = make_simple_flow("tail", WaitKind::Text, None);
        let inner_cond = Arc::new(
            compose_conditional(
                "inner_cond",
                |st| st.seed.as_bool().unwrap_or(false),
                ComposedStage::new(yes_flow, |_| SimpleData {
                    tag: "T".into(),
                    answer: None,
                }),
                ComposedStage::new(no_flow, |_| SimpleData {
                    tag: "F".into(),
                    answer: None,
                }),
            )
            .expect("inner_cond"),
        );
        compose_sequential(
            "outer_seq",
            vec![
                ComposedStage::new(inner_cond, |st| ComposedState::new(st.seed.clone())),
                ComposedStage::new(tail_flow, |st| SimpleData {
                    tag: st
                        .last_output()
                        .and_then(|v| v.get("answer"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    answer: None,
                }),
            ],
        )
        .expect("outer_seq")
    };

    let backing = MemoryStore::new(ManualClock::new(1_000));
    let trace = Trace::default();

    // Process 1: start `compose_conditional` inside `compose_sequential`; parks in grandchild!
    {
        let eng1 = FlowEngine::new(KvFlowStore::new(backing.clone()), ManualClock::new(1_000));
        let flow1 = build_cond_in_seq();
        let w = eng1
            .start(&flow1, &trace, "b", "u1", ComposedState::new(json!(true)))
            .await
            .expect("start nested");
        assert!(matches!(w, FlowOutcome::Waiting { .. }));
    }

    // Process 2 (fresh engine + freshly built flows): resume grandchild -> completes inner_cond -> runs tail!
    let eng2 = FlowEngine::new(KvFlowStore::new(backing.clone()), ManualClock::new(2_000));
    let flow2 = build_cond_in_seq();
    let w2 = eng2
        .resume(
            &flow2,
            &trace,
            "b",
            "u1",
            "n1",
            WaitInput::Text("from_cond".into()),
        )
        .await
        .expect("resume grandchild");
    assert!(matches!(w2, FlowOutcome::Waiting { .. }));
    let FlowOutcome::Completed { result, .. } = eng2
        .resume(
            &flow2,
            &trace,
            "b",
            "u1",
            "n2",
            WaitInput::Text("from_tail".into()),
        )
        .await
        .expect("resume tail")
    else {
        panic!("expected completion");
    };
    assert_eq!(result.len(), 2);
    assert_eq!(result[0]["tag"], "T");
    assert_eq!(result[0]["answer"], "from_cond");
    assert_eq!(result[1]["tag"], "from_cond");
    assert_eq!(result[1]["answer"], "from_tail");

    // Also verify `compose_sequential` nested inside `compose_conditional`!
    let s_a = make_simple_flow("sa", WaitKind::Text, None);
    let s_b = make_simple_flow("sb", WaitKind::Text, None);
    let inner_seq = Arc::new(
        compose_sequential(
            "inner_seq",
            vec![
                ComposedStage::new(Arc::clone(&s_a), |_| SimpleData {
                    tag: "1".into(),
                    answer: None,
                }),
                ComposedStage::new(Arc::clone(&s_b), |_| SimpleData {
                    tag: "2".into(),
                    answer: None,
                }),
            ],
        )
        .expect("inner_seq"),
    );
    let outer_cond = compose_conditional(
        "outer_cond",
        |st| st.seed.as_bool().unwrap_or(false),
        ComposedStage::new(inner_seq, |_| ComposedState::new(json!(null))),
        ComposedStage::new(s_a, |_| SimpleData::default()),
    )
    .expect("outer_cond");

    let _ = eng2
        .start(
            &outer_cond,
            &trace,
            "b",
            "u2",
            ComposedState::new(json!(true)),
        )
        .await
        .expect("start outer_cond");
    let _ = eng2
        .resume(
            &outer_cond,
            &trace,
            "b",
            "u2",
            "c1",
            WaitInput::Text("x".into()),
        )
        .await
        .expect("step 1");
    let FlowOutcome::Completed {
        result: cond_res, ..
    } = eng2
        .resume(
            &outer_cond,
            &trace,
            "b",
            "u2",
            "c2",
            WaitInput::Text("y".into()),
        )
        .await
        .expect("step 2")
    else {
        panic!("expected outer_cond completion");
    };
    assert_eq!(cond_res[0]["answer"], "x");
    assert_eq!(cond_res[1]["answer"], "y");
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies child flow hooks, child TTL, empty Back wait preservation, and error cleanup"
)]
async fn child_subflow_hooks_ttl_empty_back_and_error_cleanup() {
    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum ChildStep {
        #[step("c_ask")]
        Ask,
    }

    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum ParentStep {
        #[step("run_child")]
        RunChild,
        #[step("done")]
        Done,
    }

    let clock = ManualClock::new(1_000);
    let engine = FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock.clone(),
    );
    let trace = Trace::default();

    let child = Arc::new(
        Flow::<ChildStep, String, Trace, String, String>::builder("child_life", ChildStep::Ask)
            .ttl_ms(5_000)
            .on_flow_enter(|t: &Trace, inst| {
                Box::pin(async move {
                    t.push("child:enter");
                    Ok(inst)
                })
            })
            .step(ChildStep::Ask, |_t: &Trace, inst: FlowInstance<String>| {
                Box::pin(async move {
                    match inst.input().as_text() {
                        Some("back") => Ok(StepDecision::back(inst)),
                        Some("boom") => Err(String::from("child_boom")),
                        Some("cancel") => Ok(StepDecision::cancel_with_message(inst, "bye")),
                        Some(ok) => {
                            let out = ok.to_owned();
                            Ok(StepDecision::complete(inst, out))
                        }
                        None => Ok(StepDecision::wait_with_timeout(
                            inst,
                            WaitKind::Text,
                            20_000,
                        )),
                    }
                })
            })
            .on_complete(|t: &Trace, _inst, out| {
                let out = out.clone();
                Box::pin(async move {
                    t.push(format!("child:complete:{out}"));
                    Ok(())
                })
            })
            .on_cancel(|t: &Trace, _inst, reply| {
                let r = reply.unwrap_or("").to_owned();
                Box::pin(async move {
                    t.push(format!("child:cancel:{r}"));
                    Ok(())
                })
            })
            .on_timeout(|t: &Trace, _inst| {
                Box::pin(async move {
                    t.push("child:timeout");
                    Ok(())
                })
            })
            .on_exit(|t: &Trace, _inst| {
                Box::pin(async move {
                    t.push("child:exit");
                    Ok(())
                })
            })
            .build()
            .expect("child"),
    );

    let parent = Flow::<ParentStep, String, Trace, String, String>::builder(
        "parent_life",
        ParentStep::RunChild,
    )
    .subflow(
        "sub_life",
        ParentStep::RunChild,
        ParentStep::Done,
        Arc::clone(&child),
        |_p, _args| String::new(),
        |p: &mut FlowInstance<String>, out: String| p.data = out,
    )
    .step(ParentStep::Done, |_t, inst: FlowInstance<String>| {
        Box::pin(async move {
            let out = inst.data.clone();
            Ok(StepDecision::complete(inst, out))
        })
    })
    .on_timeout(|t: &Trace, _| {
        Box::pin(async move {
            t.push("parent:timeout");
            Ok(())
        })
    })
    .on_exit(|t: &Trace, _| {
        Box::pin(async move {
            t.push("parent:exit");
            Ok(())
        })
    })
    .build()
    .expect("parent");

    // 1. Enter child -> `child:enter` runs once; empty `Back` preserves WaitKind::Text & remaining deadline!
    let _ = engine
        .start(&parent, &trace, "b", "u1", String::new())
        .await
        .expect("start");
    clock.set(2_000);
    let after_back = engine
        .resume(
            &parent,
            &trace,
            "b",
            "u1",
            "b1",
            WaitInput::Text("back".into()),
        )
        .await
        .expect("empty back");
    assert!(matches!(
        after_back,
        FlowOutcome::Waiting {
            wait_kind: WaitKind::Text,
            ..
        }
    ));
    let loaded = engine
        .load(&parent, "b", "u1")
        .await
        .expect("load")
        .expect("still waiting");
    assert_eq!(loaded.wait_timeout_at_ms, Some(21_000));

    // Complete child -> `child:enter` did NOT fire twice; `child:complete` + `child:exit` + `parent:exit` run!
    let _ = engine
        .resume(
            &parent,
            &trace,
            "b",
            "u1",
            "b2",
            WaitInput::Text("yay".into()),
        )
        .await
        .expect("complete");
    assert_eq!(
        trace.entries(),
        vec![
            "child:enter",
            "child:complete:yay",
            "child:exit",
            "parent:exit"
        ]
    );

    // 2. Child step error escalates through parent `handle_step_error` and DELETES instance on disk!
    let trace_err = Trace::default();
    let _ = engine
        .start(&parent, &trace_err, "b", "u2", String::new())
        .await
        .expect("start err");
    let err = engine
        .resume(
            &parent,
            &trace_err,
            "b",
            "u2",
            "e1",
            WaitInput::Text("boom".into()),
        )
        .await
        .expect_err("child boom");
    assert!(matches!(err, FlowError::Step(ref m) if m == "child_boom"));
    assert!(
        engine
            .load(&parent, "b", "u2")
            .await
            .expect("load")
            .is_none(),
        "child step error must delete active instance rather than bricking it on disk"
    );
    assert!(trace_err.entries().contains(&"child:exit".to_owned()));
    assert!(trace_err.entries().contains(&"parent:exit".to_owned()));

    // 3. Child TTL (`created_at_ms = 2_000`, `ttl_ms = 5_000` -> expires strictly > 7_000) honored!
    let trace_ttl = Trace::default();
    clock.set(2_000);
    let _ = engine
        .start(&parent, &trace_ttl, "b", "u3", String::new())
        .await
        .expect("start ttl");
    clock.set(7_001);
    let timed = engine
        .resume(
            &parent,
            &trace_ttl,
            "b",
            "u3",
            "t1",
            WaitInput::Text("late".into()),
        )
        .await
        .expect("child ttl");
    assert!(matches!(timed, FlowOutcome::TimedOut { .. }));
    assert!(
        engine
            .load(&parent, "b", "u3")
            .await
            .expect("load")
            .is_none()
    );
    assert!(trace_ttl.entries().contains(&"child:timeout".to_owned()));
    assert!(trace_ttl.entries().contains(&"parent:timeout".to_owned()));
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies embed_steps with conditionals, parallels, middlewares, hooks, ReturnFromSubflow, Exit, and ResetTo"
)]
async fn embed_steps_full_features_and_scoped_reset() {
    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum ChildStep {
        #[step("route")]
        Route,
        #[step("fork")]
        Fork,
        #[step("b1")]
        B1,
        #[step("b2")]
        B2,
        #[step("join")]
        Join,
        #[step("exit_path")]
        ExitPath,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct ChildState {
        use_exit: bool,
        saw_reset: bool,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct HostState {
        child: ChildState,
        mapped_out: Option<String>,
    }

    let child = Flow::<ChildStep, ChildState, Trace, String, String>::builder(
        "rich_child",
        ChildStep::Route,
    )
    .middleware(|t: &Trace, inst, next| {
        Box::pin(async move {
            t.push(format!("cmw:{}", inst.step));
            next(t, inst).await
        })
    })
    .conditional(
        ChildStep::Route,
        |inst: &FlowInstance<ChildState>| inst.data.use_exit,
        ChildStep::ExitPath,
        ChildStep::Fork,
    )
    .parallel(
        ChildStep::Fork,
        vec![ChildStep::B1, ChildStep::B2],
        ChildStep::Join,
    )
    .step(ChildStep::B1, |_t, inst| {
        Box::pin(async move {
            Ok(StepDecision::complete_parallel_step(
                inst,
                ChildStep::B1,
                json!("v1"),
            ))
        })
    })
    .on_step_enter(ChildStep::B1, |t: &Trace, inst| {
        Box::pin(async move {
            t.push("b1:enter");
            Ok(inst)
        })
    })
    .on_step_exit(ChildStep::B1, |t: &Trace, inst| {
        Box::pin(async move {
            t.push("b1:exit");
            Ok(inst)
        })
    })
    .step(ChildStep::B2, |_t, inst| {
        Box::pin(async move {
            Ok(StepDecision::complete_parallel_step(
                inst,
                ChildStep::B2,
                json!("v2"),
            ))
        })
    })
    .step(ChildStep::Join, |_t, mut inst: FlowInstance<ChildState>| {
        Box::pin(async move {
            if !inst.data.saw_reset {
                // Trigger child `ResetTo` once -> must NOT wipe parent's `intro` history!
                inst.data.saw_reset = true;
                return Ok(StepDecision::reset_to(inst, ChildStep::Fork));
            }
            let res = inst.parallel_results().expect("child parallel results");
            let combined = format!("{}+{}", res["b1"], res["b2"]);
            Ok(StepDecision::return_from_subflow(inst, json!(combined)))
        })
    })
    .step(ChildStep::ExitPath, |_t, inst| {
        Box::pin(async move { Ok(StepDecision::exit(inst, Some("exited_val".into()))) })
    })
    .build()
    .expect("rich_child");

    let host = Flow::<DynStep, HostState, Trace, String, HostState>::builder(
        "host_embed",
        DynStep::new("intro"),
    )
    .step(DynStep::new("intro"), |_t, inst| {
        Box::pin(async move { Ok(StepDecision::next(inst, DynStep::new("ch::route"))) })
    })
    .embed_steps(
        "ch",
        &child,
        DynStep::new("finish"),
        |h: &HostState| h.child.clone(),
        |h: &mut HostState, c: ChildState| h.child = c,
        |h: &mut HostState, out: String| h.mapped_out = Some(out),
    )
    .step(
        DynStep::new("finish"),
        |t: &Trace, inst: FlowInstance<HostState>| {
            Box::pin(async move {
                t.push(format!("host_hist:{:?}", inst.history));
                let out = inst.data.clone();
                Ok(StepDecision::complete(inst, out))
            })
        },
    )
    .build()
    .expect("host");

    let clock = ManualClock::new(1_000);
    let engine = FlowEngine::new(KvFlowStore::new(MemoryStore::new(clock.clone())), clock);

    // Path 1: conditional -> parallel -> ResetTo (preserves parent history `intro`!) -> ReturnFromSubflow!
    let trace1 = Trace::default();
    let FlowOutcome::Completed { result: r1, .. } = engine
        .start(&host, &trace1, "b", "u1", HostState::default())
        .await
        .expect("run path 1")
    else {
        panic!("expected completion");
    };
    assert_eq!(r1.mapped_out.as_deref(), Some("\"v1\"+\"v2\""));
    assert!(trace1.entries().contains(&"b1:enter".to_owned()));
    assert!(trace1.entries().contains(&"cmw:b1".to_owned()));
    assert!(trace1.entries().contains(&"b1:exit".to_owned()));
    assert!(
        trace1
            .entries()
            .iter()
            .any(|e| e.starts_with("host_hist:") && e.contains("\"intro\"")),
        "embedded child ResetTo must preserve parent history: {:?}",
        trace1.entries()
    );

    // Path 2: conditional -> Exit(Some("exited_val")) maps output into parent & advances to finish!
    let trace2 = Trace::default();
    let FlowOutcome::Completed { result: r2, .. } = engine
        .start(
            &host,
            &trace2,
            "b",
            "u2",
            HostState {
                child: ChildState {
                    use_exit: true,
                    saw_reset: false,
                },
                mapped_out: None,
            },
        )
        .await
        .expect("run path 2")
    else {
        panic!("expected completion");
    };
    assert_eq!(r2.mapped_out.as_deref(), Some("exited_val"));
}

#[tokio::test]
async fn parallel_conditional_join_preserves_results_and_orphan_complete_fails_fast() {
    #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum PStep {
        #[step("fork")]
        Fork,
        #[step("b1")]
        B1,
        #[step("join_cond")]
        JoinCond,
        #[step("final")]
        Final,
        #[step("orphan")]
        Orphan,
    }

    let clock = ManualClock::new(1_000);
    let engine = FlowEngine::new(KvFlowStore::new(MemoryStore::new(clock.clone())), clock);

    let flow = Flow::<PStep, (), (), String, Value>::builder("par_cond", PStep::Fork)
        .parallel(PStep::Fork, vec![PStep::B1], PStep::JoinCond)
        .step(PStep::B1, |(), inst| {
            Box::pin(async move {
                match inst.input() {
                    WaitInput::Pending => {
                        Ok(StepDecision::wait_with_timeout(inst, WaitKind::Text, 5_000))
                    }
                    WaitInput::Text(v) => {
                        let val = json!(v);
                        Ok(StepDecision::complete_parallel_step(inst, PStep::B1, val))
                    }
                    _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                }
            })
        })
        .conditional(PStep::JoinCond, |_| true, PStep::Final, PStep::Final)
        .step(PStep::Final, |(), inst| {
            Box::pin(async move {
                assert_eq!(inst.wait_kind, None);
                assert_eq!(inst.wait_timeout_at_ms, None);
                let val = inst
                    .parallel_results()
                    .and_then(|m| m.get("b1"))
                    .cloned()
                    .expect("parallel_results must survive conditional join_step");
                Ok(StepDecision::complete(inst, val))
            })
        })
        .step(PStep::Orphan, |(), inst| {
            Box::pin(async move {
                Ok(StepDecision::complete_parallel_step(
                    inst,
                    PStep::Orphan,
                    json!(1),
                ))
            })
        })
        .build()
        .expect("par_cond");

    let _ = engine
        .start(&flow, &(), "b", "u1", ())
        .await
        .expect("start");
    let FlowOutcome::Completed { result, .. } = engine
        .resume(&flow, &(), "b", "u1", "d1", WaitInput::Text("saved".into()))
        .await
        .expect("join through conditional")
    else {
        panic!("expected completion");
    };
    assert_eq!(result, json!("saved"));

    // Emitting `CompleteParallelStep` without an active `parallel_state` fails fast with Subflow error!
    let orphan_flow = Flow::<PStep, (), (), String, ()>::builder("par_orphan", PStep::Orphan)
        .step(PStep::Orphan, |(), inst| {
            Box::pin(async move {
                Ok(StepDecision::complete_parallel_step(
                    inst,
                    PStep::Orphan,
                    json!(1),
                ))
            })
        })
        .build()
        .expect("par_orphan");
    let err = engine
        .start(&orphan_flow, &(), "b", "u2", ())
        .await
        .expect_err("must fail fast");
    assert!(matches!(err, FlowError::Subflow(_)));
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies mutate_active_flow validation, fail-closed dispatch, cancel_user_flows error aggregation, and call_flow step guard"
)]
async fn registry_mutate_validation_fail_closed_cancel_aggregation_and_call_flow_guard() {
    use relega_flow::{FLOW_ENVELOPE_VERSION, FlowCodecError, FlowStore};
    use relega_storage::CodecError;

    let clock = ManualClock::new(1_000);
    let store = KvFlowStore::new(MemoryStore::new(clock.clone()));
    let engine = Arc::new(FlowEngine::new(store.clone(), clock));
    let trace = Trace::default();

    let good = make_simple_flow("good", WaitKind::Text, None);
    let failing_cancel = Arc::new(
        Flow::<SimpleStep, SimpleData, Trace, String, SimpleData>::builder(
            "bad_cancel",
            SimpleStep::Ask,
        )
        .step(SimpleStep::Ask, |_t, inst| {
            Box::pin(async move { Ok(StepDecision::wait(inst, WaitKind::Text)) })
        })
        .on_cancel(|t: &Trace, _, _| {
            Box::pin(async move {
                t.push("bad_cancel:hook_err");
                Err(String::from("cancel_hook_down"))
            })
        })
        .build()
        .expect("bad_cancel"),
    );

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    reg.register_callable(Arc::clone(&good), |_| SimpleData {
        tag: "ok".into(),
        answer: None,
    })
    .register_callable(Arc::clone(&failing_cancel), |_| SimpleData::default());

    // `try_with_reentry` / `try_with_callback_filter` reject unregistered flows cleanly.
    assert!(matches!(
        reg.try_with_reentry("missing", ReentryPolicy::RestartFresh),
        Err(FlowError::UnknownFlow(ref n)) if n == "missing"
    ));
    assert!(matches!(
        reg.try_with_callback_filter("missing", |_| true),
        Err(FlowError::UnknownFlow(ref n)) if n == "missing"
    ));

    // `mutate_active_flow`: unknown flow -> UnknownFlow.
    assert!(matches!(
        reg.mutate_active_flow("u1", "missing", |_| {}).await,
        Err(FlowError::UnknownFlow(ref n)) if n == "missing"
    ));

    // `mutate_active_flow`: invalid schema patch is rejected BEFORE persisting!
    let _ = reg
        .call_flow(&trace, "u1", "good", None)
        .await
        .expect("start good");
    let bad_patch = reg
        .mutate_active_flow("u1", "good", |data| {
            *data = json!({"tag": 12345}); // wrong type for `tag: String`
        })
        .await;
    assert!(matches!(
        bad_patch,
        Err(FlowError::Codec(FlowCodecError::DataCodec(
            CodecError::CorruptJson(_)
        )))
    ));
    // Stored record remains intact and valid!
    let intact = engine
        .load(&good, "bot1", "u1")
        .await
        .expect("load")
        .expect("still valid");
    assert_eq!(intact.data.tag, "ok");

    // `mutate_active_flow`: future `data_version` fails closed BEFORE calling patch!
    let raw = store
        .load_raw("bot1", "u1", "good")
        .await
        .expect("raw")
        .expect("exists");
    let mut future_dv: Value = serde_json::from_slice(&raw.bytes).expect("json");
    future_dv["data_version"] = json!(99);
    let _ = store
        .put_raw(
            "bot1",
            "u2",
            "good",
            &serde_json::to_vec(&future_dv).expect("vec"),
        )
        .await
        .expect("put future dv");
    let dv_err = reg
        .mutate_active_flow("u2", "good", |_| {
            panic!("patch closure must NOT run on future data_version");
        })
        .await;
    assert!(matches!(
        dv_err,
        Err(FlowError::Codec(FlowCodecError::DataCodec(
            CodecError::UnsupportedFutureVersion { found: 99, .. }
        )))
    ));

    // `dispatch_input`: fails closed on future `envelope_version` for a registered flow!
    let future_env = serde_json::to_vec(&json!({
        "envelope_version": FLOW_ENVELOPE_VERSION + 2,
        "future_shape": true
    }))
    .expect("future env");
    let _ = store
        .put_raw("bot1", "u3", "good", &future_env)
        .await
        .expect("put future env");
    let dispatch_err = reg
        .dispatch_input(&trace, "u3", "d_fut", WaitInput::Text("hi".into()))
        .await
        .expect_err("must fail closed");
    assert!(matches!(
        dispatch_err,
        FlowError::Codec(FlowCodecError::UnsupportedEnvelopeVersion { .. })
    ));

    // `cancel_user_flows`: even when `bad_cancel` fails its `on_cancel` hook, `good` IS still cancelled!
    let _ = reg
        .call_flow(&trace, "u_agg", "bad_cancel", None)
        .await
        .expect("start bad_cancel");
    let _ = reg
        .call_flow(&trace, "u_agg", "good", None)
        .await
        .expect("start good");
    let agg_err = reg
        .cancel_user_flows(&trace, "u_agg", None)
        .await
        .expect_err("surfaces failing hook error");
    assert!(matches!(agg_err, FlowError::Hook(ref m) if m == "cancel_hook_down"));
    assert!(
        engine
            .load(&good, "bot1", "u_agg")
            .await
            .expect("load good")
            .is_none(),
        "cancel_user_flows must continue cancelling remaining flows after a hook failure"
    );
    assert!(
        engine
            .load(&failing_cancel, "bot1", "u_agg")
            .await
            .expect("load bad")
            .is_none()
    );
}

#[cfg(feature = "telegram")]
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies FlowRegistryPlugin bot mention filtering, call_flow step_guard, and orphan callback allowance"
)]
async fn telegram_registry_plugin_bot_mention_call_flow_guard_and_orphan_callback() {
    use relega_core::bot::{Actor, Bot, Change, Context, Outcome, Plugin, Program};
    use relega_core::wait::wait_text;
    use relega_flow::{FlowRegistryPlugin, FlowStore, TelegramFlowCtx};
    use relega_storage::Clock;
    use relega_types::model::Update;

    type GuardedRegistry<Store, Clk> =
        FlowRegistry<Store, Clk, TelegramFlowCtx<(), Arc<Trace>>, String>;

    struct CallFlowPlugin<Store, Clk>(Arc<GuardedRegistry<Store, Clk>>);

    impl<Store, Clk> Plugin<(), FlowError<String>, Arc<Trace>, Update> for CallFlowPlugin<Store, Clk>
    where
        Store: FlowStore + 'static,
        Clk: Clock + 'static,
    {
        async fn handle(
            &self,
            ctx: Context<'_, (), Arc<Trace>, Update>,
        ) -> Result<Change<()>, FlowError<String>> {
            let flow_ctx = TelegramFlowCtx {
                session: (),
                deps: Arc::clone(ctx.deps),
                update: ctx.update.clone(),
                scope: ctx.scope(),
                wait: ctx.wait(),
                bot_key: String::from("bot1"),
                session_key: String::from("u_call"),
                chat_id: Some(5),
                user_id: Some(5),
            };
            let _ = self
                .0
                .call_flow(&flow_ctx, "u_call", "bad_callable", None)
                .await?;
            Ok(Change::Handled)
        }
    }

    let clock = ManualClock::new(100);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let trace = Arc::new(Trace::default());

    let go_flow = Arc::new(
        Flow::<SimpleStep, SimpleData, TelegramFlowCtx<(), Arc<Trace>>, String>::builder(
            "go_flow",
            SimpleStep::Ask,
        )
        .step(SimpleStep::Ask, |ctx, inst| {
            Box::pin(async move {
                ctx.deps.push("go:started");
                Ok(StepDecision::wait(inst, WaitKind::Text))
            })
        })
        .build()
        .expect("go_flow"),
    );

    let bad_callable = Arc::new(
        Flow::<SimpleStep, SimpleData, TelegramFlowCtx<(), Arc<Trace>>, String>::builder(
            "bad_callable",
            SimpleStep::Ask,
        )
        .step(SimpleStep::Ask, |ctx, inst| {
            Box::pin(async move {
                let plan = wait_text().then(|_t: String, _c: Context<'_, (), Arc<Trace>>| async {
                    Ok::<Change<()>, FlowError<String>>(Change::Handled)
                });
                assert!(ctx.wait.try_arm(plan).is_err());
                Ok(StepDecision::wait(inst, WaitKind::Text))
            })
        })
        .build()
        .expect("bad_callable"),
    );

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    reg.with_step_guard(|ctx: &TelegramFlowCtx<(), Arc<Trace>>| ctx.wait.enter_persistent_step())
        .register(Arc::clone(&go_flow), FlowTrigger::command("go"), |_| {
            SimpleData::default()
        })
        .register_callable(Arc::clone(&bad_callable), |_| SimpleData::default())
        .with_orphan_callback_handler(
            |data| data.starts_with("stale:"),
            |ctx, _id, data| {
                let data = data.to_owned();
                Box::pin(async move {
                    // Orphan callback runs OUTSIDE persistent-step guard, so arming a short wait succeeds!
                    let plan =
                        wait_text().then(|_t: String, _c: Context<'_, (), Arc<Trace>>| async {
                            Ok::<Change<()>, FlowError<String>>(Change::Handled)
                        });
                    ctx.wait
                        .try_arm(plan)
                        .expect("orphan callback must NOT trigger persistent-step guard");
                    ctx.deps.push(format!("orphan_ok:{data}"));
                    Ok(())
                })
            },
        );
    let reg = Arc::new(reg);

    let make_ctx = |ctx: &Context<'_, (), Arc<Trace>, Update>, bot_key: &str, sess_key: &str| {
        TelegramFlowCtx {
            session: (),
            deps: Arc::clone(ctx.deps),
            update: ctx.update.clone(),
            scope: ctx.scope(),
            wait: ctx.wait(),
            bot_key: bot_key.to_owned(),
            session_key: sess_key.to_owned(),
            chat_id: Some(5),
            user_id: Some(5),
        }
    };

    let bot =
        Bot::new(Arc::clone(&trace)).plugin(FlowRegistryPlugin::new(Arc::clone(&reg), make_ctx));
    let mut actor = Actor::new(());

    // 1. `/go@other_bot` MUST be ignored (not hijacked)!
    let other_bot_cmd: Update = serde_json::from_value(json!({
        "update_id": 1,
        "message": {
            "message_id": 1, "date": 1,
            "chat": {"id": 5, "type": "group"},
            "from": {"id": 5, "is_bot": false, "first_name": "Ada"},
            "text": "/go@other_bot",
            "entities": [{"type": "bot_command", "offset": 0, "length": 13}]
        }
    }))
    .expect("other_bot_cmd");
    assert_eq!(
        actor.receive(&bot, &other_bot_cmd).await.expect("pass"),
        Outcome::Unmatched
    );
    assert!(trace.entries().is_empty());

    // 2. Orphan callback runs outside step guard -> succeeds without false positive!
    let stale_cb: Update = serde_json::from_value(json!({
        "update_id": 2,
        "callback_query": {
            "id": "cb1",
            "from": {"id": 5, "is_bot": false, "first_name": "Ada"},
            "chat_instance": "ci",
            "data": "stale:btn"
        }
    }))
    .expect("stale_cb");
    assert_eq!(
        actor.receive(&bot, &stale_cb).await.expect("orphan"),
        Outcome::Handled
    );
    assert_eq!(trace.entries(), vec!["orphan_ok:stale:btn"]);
    assert!(actor.has_active_wait());

    // 3. Direct `call_flow` with `with_step_guard` diagnoses short wait with exact flow & step
    //    and leaves ZERO persisted state on disk!
    let mut actor2 = Actor::new(());
    let call_bot = Bot::new(Arc::clone(&trace)).plugin(CallFlowPlugin(Arc::clone(&reg)));
    let call_err = actor2.receive(&call_bot, &other_bot_cmd).await;
    assert!(matches!(
        call_err,
        Err(FlowError::ShortWaitInPersistentStep {
            ref flow_name,
            ref step,
        }) if flow_name == "bad_callable" && step == "ask"
    ));
    assert!(
        engine
            .load(&bad_callable, "bot1", "u_call")
            .await
            .expect("load")
            .is_none()
    );
}
