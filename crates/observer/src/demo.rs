//! Built-in live `--demo` node spawning a multi-stage Relega actor registry,
//! a `MemoryDurableHost` with realistic unknown/exhausted/lagging states,
//! an embedded `InspectHost`, and a gentle background traffic generator.

use std::fmt;
use std::future::ready;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_core::bot::{Bot, Change, Context, Program};
use relega_core::messaging::DeliveryPolicy;
use relega_core::router::{MatchContext, Matcher, Routable, Router, State};
use relega_core::wait::{WaitHandle, matching};
use relega_inspect::wire::{
    ActionResultResponse, ActiveStreamWire, AgentRunSummaryWire, AgentStepTraceWire,
    AgentsSnapshotWire, ChannelsSnapshotWire, HitlApprovalWire, HitlDecisionRequestWire,
    LinkedAccountWire, McpServerWire, OmniChannelWire,
};
use relega_inspect::{
    AgentInspectBackend, ChannelsInspectBackend, InspectConfig, InspectFuture, InspectHandle,
    InspectHost, JsonInspectCodec,
};
use relega_storage::{
    AdmitRequest, FactSpec, MemoryDurableHost, OutboxSpec, ScheduleSpec, SystemClock, TurnCommit,
    TurnCommitKind, TurnFailure,
};
use relega_tokio::{Priority, Registry};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::sleep;

use crate::client::{Endpoint, NodeTarget};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct OrderState {
    stage: String,
    items: u32,
    total_cents: u64,
    notes: String,
    payment_token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct OrderEvent {
    order_id: String,
    action: String,
    amount_cents: u64,
}

impl Routable for OrderEvent {
    type Message = Self;

    fn message(&self) -> Option<&Self::Message> {
        Some(self)
    }
}

#[derive(Debug)]
struct DemoErr(String);

impl fmt::Display for DemoErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

struct CatchAll;

impl Matcher<OrderEvent> for CatchAll {
    type Output = ();

    fn extract(&self, _ctx: &MatchContext<'_, OrderEvent>) -> Option<()> {
        Some(())
    }

    fn is_catch_all(&self) -> bool {
        true
    }
}

fn demo_program() -> impl Program<OrderState, DemoErr, (), OrderEvent, ()> {
    let checkout_group = Router::for_event()
        .on_named(
            "add_item",
            |ev: &OrderEvent| (ev.action == "add_item").then_some(ev.amount_cents),
            |cents: u64, State(mut s): State<OrderState>| async move {
                s.items = s.items.saturating_add(1);
                s.total_cents = s.total_cents.saturating_add(cents);
                s.stage = String::from("Browsing");
                Ok(Change::Set(s))
            },
        )
        .on_named(
            "confirm_payment",
            |ev: &OrderEvent| (ev.action == "confirm").then_some(()),
            |(): (),
             State(mut s): State<OrderState>,
             wait: WaitHandle<OrderState, (), OrderEvent>| async move {
                let _ = wait.try_arm::<DemoErr>(
                    matching(|ev: &OrderEvent| (ev.action == "3ds_ok").then_some(()))
                        .then(|(): (), ctx: Context<'_, OrderState, (), OrderEvent>| {
                            let mut next = ctx.session.clone();
                            next.stage = String::from("Fulfilling");
                            ready(Ok(Change::Set(next)))
                        })
                        .timeout(Duration::from_secs(120)),
                );
                s.stage = String::from("ConfirmPayment");
                Ok(Change::Set(s))
            },
        )
        .on_named(
            "fulfill",
            |ev: &OrderEvent| (ev.action == "fulfill").then_some(()),
            |(): (), State(mut s): State<OrderState>| async move {
                s.stage = String::from("Fulfilling");
                Ok(Change::Set(s))
            },
        )
        .on_named(
            "fail_gateway",
            |ev: &OrderEvent| (ev.action == "fail").then_some(()),
            |(): ()| async move { Err(DemoErr(String::from("upstream_502"))) },
        )
        .on_named(
            "crash",
            |ev: &OrderEvent| (ev.action == "crash").then_some(()),
            |(): ()| async move {
                panic!("demo intentional panic");
            },
        )
        .named("checkout");

    let fallback_group = Router::for_event()
        .on_named("catch_all", CatchAll, |(): ()| async move {
            Ok(Change::Handled)
        })
        .on_named(
            "legacy_shadowed_route",
            |ev: &OrderEvent| (ev.action == "legacy").then_some(()),
            |(): ()| async move { Ok(Change::Handled) },
        )
        .named("fallback");

    Bot::<OrderState, DemoErr, (), OrderEvent>::new(()).plugin(
        Router::for_event()
            .mount(checkout_group)
            .mount(fallback_group),
    )
}

/// Running handle for the self-contained `--demo` sandbox.
pub struct DemoSandbox {
    /// Connected [`NodeTarget`] ready to pass to the observer TUI.
    pub target: NodeTarget,
    inspect: Option<InspectHandle>,
    stop_tx: Option<oneshot::Sender<()>>,
    traffic: Option<JoinHandle<()>>,
}

impl DemoSandbox {
    /// Spawn a live in-process demo node on an ephemeral loopback port.
    #[expect(
        clippy::too_many_lines,
        reason = "demo sandbox seeds actors, durable diagnostics fixtures, inspect server, and traffic generator"
    )]
    pub async fn start() -> Result<Self, String> {
        let actors = Registry::keyed(
            demo_program(),
            || OrderState {
                stage: String::from("Idle"),
                items: 0,
                total_cents: 0,
                notes: String::from("demo order"),
                payment_token: String::from("tok_live_secret_demo_999"),
            },
            |ev: &OrderEvent| Some(ev.order_id.clone()),
        )
        .stage_projector(|s: &OrderState| Some(s.stage.clone()))
        .restart_budget(2, Duration::from_secs(300))
        .slow_turn_threshold(Duration::from_millis(250))
        .start()
        .map_err(|e| e.to_string())?;

        // Seed durable host with realistic diagnostics items.
        let durable = Arc::new(MemoryDurableHost::new(SystemClock));
        let _ = durable.claim_owner("order:1042", "worker-1", 1);
        let _ = durable.admit(&AdmitRequest {
            address: String::from("order:1042"),
            receipt_key: String::from("rcpt:1042:1"),
            codec: String::from("json"),
            payload: b"{\"action\":\"charge\"}".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        });
        let _ = durable.complete_turn(TurnCommit {
            address: String::from("order:1042"),
            expected_seq: 1,
            expected_revision: 0,
            owner_id: String::from("worker-1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"{}".to_vec(),
                cached_reply: None,
                operation_key: None,
                facts: vec![
                    FactSpec {
                        stream_id: String::from("es:orders"),
                        schema_version: 1,
                        payload: b"order_created".to_vec(),
                    },
                    FactSpec {
                        stream_id: String::from("es:orders"),
                        schema_version: 1,
                        payload: b"payment_initiated".to_vec(),
                    },
                ],
                effects: vec![
                    OutboxSpec {
                        target: String::from("payment_api"),
                        payload: b"charge:4900".to_vec(),
                        idempotent: false,
                    },
                    OutboxSpec {
                        target: String::from("email_receipt"),
                        payload: b"send_receipt".to_vec(),
                        idempotent: true,
                    },
                ],
            },
            receipt_ttl: None,
        });
        if let Ok(Some(eff)) = durable.claim_next_effect("order:1042", "worker-1", 1) {
            let _ = durable.mark_effect_unknown(
                &eff.id,
                "worker-1",
                1,
                "TCP reset waiting for payment gateway response",
            );
        }

        let _ = durable.claim_owner("order:2099", "worker-1", 1);
        let _ = durable.admit(&AdmitRequest {
            address: String::from("order:2099"),
            receipt_key: String::from("rcpt:2099:1"),
            codec: String::from("json"),
            payload: b"{\"action\":\"corrupt\"}".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        });
        let _ = durable.record_turn_failure(&TurnFailure {
            address: "order:2099",
            expected_seq: 1,
            owner_id: "worker-1",
            owner_epoch: 1,
            safe_cause: "schema mismatch: missing currency field",
            backoff: Duration::from_secs(5),
            max_attempts: 1,
        });
        let _ = durable.register_subscription("analytics_projection", "es:orders", 8);
        let _ = durable.upsert_schedule(&ScheduleSpec::one_shot(
            "expire:order:1042",
            "order:1042",
            "expire_checkout",
            b"{}".to_vec(),
            u64::MAX / 2,
        ));

        let host = InspectHost::new(
            actors.clone(),
            JsonInspectCodec::<OrderState, OrderEvent>::new(),
            InspectConfig::default()
                .node_name("demo-node-1")
                .allow_mutations(true),
        )
        .with_durable(durable)
        .with_agent(Arc::new(DemoAgentBackend::seeded()))
        .with_channels(Arc::new(DemoChannelsBackend));

        let inspect = host
            .spawn_tcp("127.0.0.1:0".parse().expect("loopback"))
            .await
            .map_err(|e| e.to_string())?;
        let addr = inspect.local_addr().expect("bound tcp addr");

        // Seed a realistic mix of actors across stages.
        for i in 1..=8_u64 {
            let id = format!("order-{i:03}");
            let _ = actors.try_tell(OrderEvent {
                order_id: id.clone(),
                action: String::from("add_item"),
                amount_cents: 1_250 * i,
            });
            if i % 3 == 0 {
                let _ = actors.try_tell(OrderEvent {
                    order_id: id,
                    action: String::from("confirm"),
                    amount_cents: 0,
                });
            } else if i % 4 == 0 {
                let _ = actors.try_tell(OrderEvent {
                    order_id: id,
                    action: String::from("fulfill"),
                    amount_cents: 0,
                });
            }
        }
        // Quarantine one noisy actor to showcase quarantine controls.
        for _ in 0..3 {
            if let Ok(ticket) = actors.try_dispatch(OrderEvent {
                order_id: String::from("order-bad"),
                action: String::from("crash"),
                amount_cents: 0,
            }) {
                let _ = ticket.await;
            }
        }

        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
        let traffic_actors = actors.clone();
        let traffic = tokio::spawn(async move {
            let mut tick = 0_u64;
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    () = sleep(Duration::from_millis(650)) => {
                        tick = tick.saturating_add(1);
                        let key_idx = (tick % 8) + 1;
                        let order_id = format!("order-{key_idx:03}");
                        let action = match tick % 5 {
                            0 | 2 => "add_item",
                            1 => "fulfill",
                            3 => "fail",
                            _ => "noop_fallback",
                        };
                        let _ = traffic_actors.try_tell_with_priority(
                            OrderEvent {
                                order_id,
                                action: action.to_owned(),
                                amount_cents: 500,
                            },
                            Priority::Normal,
                        );
                    }
                }
            }
            let _ = traffic_actors.shutdown(Duration::from_secs(1)).await;
        });

        Ok(Self {
            target: NodeTarget {
                label: String::from("demo-node-1"),
                endpoint: Endpoint::Tcp {
                    host: addr.ip().to_string(),
                    port: addr.port(),
                },
                token: None,
            },
            inspect: Some(inspect),
            stop_tx: Some(stop_tx),
            traffic: Some(traffic),
        })
    }

    /// Gracefully stop the background traffic generator and inspect server.
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.traffic.take() {
            let _ = t.await;
        }
        if let Some(handle) = self.inspect.take() {
            handle.shutdown().await;
        }
    }
}

struct DemoAgentBackend {
    snapshot: Mutex<AgentsSnapshotWire>,
}

impl DemoAgentBackend {
    #[expect(
        clippy::too_many_lines,
        reason = "demo sandbox fixture data for 7:Agents screen"
    )]
    fn seeded() -> Self {
        Self {
            snapshot: Mutex::new(AgentsSnapshotWire {
                runs: vec![
                    AgentRunSummaryWire {
                        run_id: String::from("run-refund-1042"),
                        agent_id: String::from("billing-agent"),
                        model: String::from("gpt-4o-mini"),
                        actor_key: String::from("order-001"),
                        status: String::from("awaiting_approval"),
                        steps: 2,
                        max_steps: 12,
                        input_tokens: 420,
                        output_tokens: 95,
                        max_tokens: 16_000,
                        cost_microdollars: 180,
                        max_cost_microdollars: 50_000,
                        trace_id: Some(String::from("4bf92f3577b34da6a3ce929d0e0e4736")),
                        pending_hitl: Some(HitlApprovalWire {
                            approval_id: String::from("appr-refund-1042"),
                            step_id: String::from("tool:1:0:refund_payment"),
                            tool_name: String::from("billing.refund_payment"),
                            revision: 1,
                            target: String::from("role:finance_admin"),
                            args_preview: String::from(
                                "{\"invoice\":\"INV-1042\",\"amount_cents\":4900}",
                            ),
                            expires_at_ms: u64::MAX / 2,
                        }),
                        trace: vec![
                            AgentStepTraceWire {
                                step_id: String::from("llm:0"),
                                kind: String::from("llm"),
                                summary: String::from(
                                    "gpt-4o-mini -> 1 tool_call (lookup_invoice)",
                                ),
                                status: String::from("completed"),
                                input_tokens: 180,
                                output_tokens: 45,
                                cost_microdollars: 80,
                                latency_ms: 210,
                            },
                            AgentStepTraceWire {
                                step_id: String::from("tool:0:0:lookup_invoice"),
                                kind: String::from("tool"),
                                summary: String::from("lookup_invoice -> ok ($49.00 paid)"),
                                status: String::from("completed"),
                                input_tokens: 0,
                                output_tokens: 0,
                                cost_microdollars: 0,
                                latency_ms: 18,
                            },
                            AgentStepTraceWire {
                                step_id: String::from("llm:1"),
                                kind: String::from("llm"),
                                summary: String::from(
                                    "gpt-4o-mini -> 1 tool_call (refund_payment)",
                                ),
                                status: String::from("completed"),
                                input_tokens: 240,
                                output_tokens: 50,
                                cost_microdollars: 100,
                                latency_ms: 240,
                            },
                        ],
                        updated_at_ms: 1_700_000_000_000,
                    },
                    AgentRunSummaryWire {
                        run_id: String::from("run-support-2099"),
                        agent_id: String::from("support-calm"),
                        model: String::from("ollama/qwen2.5"),
                        actor_key: String::from("order-002"),
                        status: String::from("completed"),
                        steps: 1,
                        max_steps: 12,
                        input_tokens: 110,
                        output_tokens: 40,
                        max_tokens: 16_000,
                        cost_microdollars: 0,
                        max_cost_microdollars: 50_000,
                        trace_id: Some(String::from("99aa11bb22cc33dd44ee55ff66778899")),
                        pending_hitl: None,
                        trace: vec![AgentStepTraceWire {
                            step_id: String::from("llm:0"),
                            kind: String::from("llm"),
                            summary: String::from("CALM answer stream -> completed"),
                            status: String::from("completed"),
                            input_tokens: 110,
                            output_tokens: 40,
                            cost_microdollars: 0,
                            latency_ms: 95,
                        }],
                        updated_at_ms: 1_700_000_001_000,
                    },
                ],
                mcp_servers: vec![
                    McpServerWire {
                        name: String::from("billing-mcp"),
                        transport: String::from("streamable-http"),
                        status: String::from("connected"),
                        tools_count: 5,
                        hitl_gated_tools: 3,
                    },
                    McpServerWire {
                        name: String::from("crm-local"),
                        transport: String::from("stdio"),
                        status: String::from("connected"),
                        tools_count: 3,
                        hitl_gated_tools: 1,
                    },
                ],
            }),
        }
    }
}

impl AgentInspectBackend for DemoAgentBackend {
    fn snapshot(&self) -> InspectFuture<'_, AgentsSnapshotWire> {
        let snap = self
            .snapshot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Box::pin(async move { snap })
    }

    fn decide_hitl<'a>(
        &'a self,
        run_id: &'a str,
        req: HitlDecisionRequestWire,
    ) -> InspectFuture<'a, Result<ActionResultResponse, String>> {
        let mut guard = self.snapshot.lock().unwrap_or_else(PoisonError::into_inner);
        let res = if let Some(run) = guard.runs.iter_mut().find(|r| r.run_id == run_id) {
            if let Some(hitl) = run.pending_hitl.take() {
                if hitl.approval_id == req.approval_id {
                    let decision = if req.approve { "approved" } else { "rejected" };
                    run.status = String::from("completed");
                    run.trace.push(AgentStepTraceWire {
                        step_id: hitl.step_id,
                        kind: String::from("hitl"),
                        summary: format!("{} -> {decision} by operator", hitl.tool_name),
                        status: decision.to_owned(),
                        input_tokens: 0,
                        output_tokens: 0,
                        cost_microdollars: 0,
                        latency_ms: 0,
                    });
                    Ok(ActionResultResponse {
                        ok: true,
                        detail: format!("HITL `{}` -> {decision}", hitl.tool_name),
                    })
                } else {
                    run.pending_hitl = Some(hitl);
                    Err(format!("approval `{}` not found", req.approval_id))
                }
            } else {
                Err(format!("run `{run_id}` has no pending HITL approval"))
            }
        } else {
            Err(format!("agent run `{run_id}` not found"))
        };
        Box::pin(async move { res })
    }
}

struct DemoChannelsBackend;

impl ChannelsInspectBackend for DemoChannelsBackend {
    fn snapshot(&self) -> InspectFuture<'_, ChannelsSnapshotWire> {
        Box::pin(async {
            ChannelsSnapshotWire {
                channels: vec![
                    OmniChannelWire {
                        channel: String::from("telegram"),
                        status: String::from("healthy"),
                        turns_total: 142,
                        errors_total: 0,
                        pushes_total: 18,
                        stream_frames_total: 84,
                        lag_ms: 14,
                        rate_limit_hits: 0,
                        last_activity_ms: 1_700_000_002_000,
                    },
                    OmniChannelWire {
                        channel: String::from("discord"),
                        status: String::from("healthy"),
                        turns_total: 67,
                        errors_total: 0,
                        pushes_total: 9,
                        stream_frames_total: 41,
                        lag_ms: 28,
                        rate_limit_hits: 1,
                        last_activity_ms: 1_700_000_001_500,
                    },
                    OmniChannelWire {
                        channel: String::from("web"),
                        status: String::from("healthy"),
                        turns_total: 95,
                        errors_total: 0,
                        pushes_total: 12,
                        stream_frames_total: 112,
                        lag_ms: 4,
                        rate_limit_hits: 0,
                        last_activity_ms: 1_700_000_002_500,
                    },
                ],
                streams: vec![ActiveStreamWire {
                    stream_id: String::from("str-demo-01"),
                    key: String::from("order-001"),
                    channel: String::from("telegram"),
                    last_chunk_seq: 14,
                    finalized: false,
                    cancelled: false,
                }],
                linked_accounts: vec![LinkedAccountWire {
                    account_id: String::from("acc_demo_alice"),
                    identities: vec![
                        String::from("tg:10042"),
                        String::from("dc:987654321"),
                        String::from("web:alice"),
                    ],
                }],
                durable_enabled: true,
                cluster_enabled: false,
            }
        })
    }
}
