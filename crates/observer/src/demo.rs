//! Built-in live `--demo` node spawning a multi-stage Relega actor registry,
//! a `MemoryDurableHost` with realistic unknown/exhausted/lagging states,
//! an embedded `InspectHost`, and a gentle background traffic generator.

use std::fmt;
use std::future::ready;
use std::sync::Arc;
use std::time::Duration;

use relega_core::bot::{Bot, Change, Context, Program};
use relega_core::messaging::DeliveryPolicy;
use relega_core::router::{MatchContext, Matcher, Routable, Router, State};
use relega_core::wait::{WaitHandle, matching};
use relega_inspect::{InspectConfig, InspectHandle, InspectHost, JsonInspectCodec};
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
                        target: String::from("stripe_api"),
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
                "TCP reset waiting for Stripe response",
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
        .with_durable(durable);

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
