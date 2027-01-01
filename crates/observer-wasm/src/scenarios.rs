//! Deterministic incident scenario builders for all 10 cases of the
//! `/course/observer/` mini-course plus the open `"sandbox"` Chaos Lab.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use relega_cluster::sim::Network;
use relega_core::messaging::DeliveryPolicy;
use relega_inspect_wire::wire::{
    ActiveStreamWire, ActorRowWire, AgentRunSummaryWire, AgentStepTraceWire, AgentsSnapshotWire,
    AuditEntry, ChannelsSnapshotWire, HitlApprovalWire, LinkedAccountWire, McpServerWire,
    OmniChannelWire, RouteHeatmapWire, RouteInfoWire, RoutesResponse, RuntimeEventWire,
    ShadowWarningWire, TurnRecordWire,
};
use relega_observer::model::{Model, ModelConfig, Screen};
use relega_storage::{
    AdmitRequest, FactSpec, ManualClock, MemoryDurableHost, OutboxSpec, StreamCheckpoint,
    TurnCommit, TurnCommitKind, TurnFailure,
};
use serde_json::{Value, json};

use crate::world::{SimActor, SimWorld, Tracker, commit_cluster_chat, default_virtual_targets};

const BASE_TS_MS: u64 = 1_760_000_000_000;

/// Build a fully seeded `(SimWorld, Model)` pair for `case_id`.
#[must_use]
pub fn build_case(case_id: &str) -> (SimWorld, Model) {
    let clock = ManualClock::new(BASE_TS_MS);
    let durable = MemoryDurableHost::new(clock.clone());
    let mut net = Network::for_entities([1, 2, 3], 16, 3);

    // Seed baseline shard 0 ownership across nodes 1, 2, 3 so 5:Cluster is never empty.
    commit_cluster_chat(&mut net, 0, 1, 1, 101, b"order-101");
    commit_cluster_chat(&mut net, 0, 1, 2, 102, b"order-102");
    commit_cluster_chat(&mut net, 0, 1, 3, 103, b"order-103");

    let mut world = SimWorld {
        case_id: String::from(case_id),
        clock,
        net,
        durable,
        shard_ids: vec![0],
        known_nodes: vec![1, 2, 3],
        drained_nodes: BTreeSet::new(),
        crashed_nodes: BTreeSet::new(),
        partitioned: false,
        disk_fault_armed: false,
        next_update_id: 200,
        actors: default_actors(),
        routes: default_routes(),
        agents: default_agents(),
        channels: default_channels(),
        audit: vec![AuditEntry {
            seq: 1,
            timestamp_ms: BASE_TS_MS - 30_000,
            action: String::from("bootstrap"),
            target: String::from("relega-prod-sim"),
            actor_revision: None,
            outcome: String::from("ok"),
            detail: String::from("3-node simulation cluster online"),
        }],
        tap_seed_events: default_tap_events(),
        active_stream: None,
        next_audit_seq: 2,
        next_event_seq: 10,
        tick_count: 0,
        start_ms: BASE_TS_MS - 900_000,
        tracker: Tracker::default(),
    };

    let initial_screen = match case_id {
        "02-quarantine" => {
            seed_case_02(&mut world);
            Screen::Overview
        }
        "03-state-wait-inject" => {
            seed_case_03(&mut world);
            Screen::Actors
        }
        "04-unknown-outbox" => {
            seed_case_04(&mut world);
            Screen::Overview
        }
        "05-exhausted-gap" => {
            seed_case_05(&mut world);
            Screen::Durable
        }
        "06-routes-tap" => {
            seed_case_06(&mut world);
            Screen::Routes
        }
        "07-partition-quorum" => {
            seed_case_07(&mut world);
            Screen::Cluster
        }
        "08-wal-drain-reconfig" => {
            seed_case_08(&mut world);
            Screen::Cluster
        }
        "09-agents-channels" => {
            seed_case_09(&mut world);
            Screen::Agents
        }
        "10-prod-cascade" => {
            seed_case_10(&mut world);
            Screen::Overview
        }
        "sandbox" => {
            seed_sandbox(&mut world);
            Screen::Hub
        }
        _ => {
            // Case 01: Orientation starts on 0:Hub.
            Screen::Hub
        }
    };

    let model = Model::new(
        default_virtual_targets(),
        ModelConfig {
            initial_screen,
            color: true,
            motion: true,
            first_is_demo: false,
        },
    );
    (world, model)
}

fn seed_case_02(world: &mut SimWorld) {
    let mut actor = make_actor(
        "order-bad",
        "Quarantined",
        "checkout/confirm",
        json!({
            "order_id": "order-bad",
            "amount_cents": 8900,
            "currency": "USD",
            "discount_code": "INVALID_NAN",
            "card_token": "[REDACTED]"
        }),
    );
    actor.row.errors_total = 3;
    actor.row.panics_total = 3;
    actor.row.restarts_in_window = 3;
    actor.row.quarantined_remaining_ms = Some(58_000);
    actor.row.mailbox_len = 4;
    actor.recorder.push(TurnRecordWire {
        seq: 4,
        timestamp_ms: BASE_TS_MS - 3_000,
        route_path: Some(String::from("checkout/confirm")),
        outcome: String::from("panicked"),
        wait_step: None,
        stage_before: Some(String::from("ConfirmPayment")),
        stage_after: Some(String::from("Quarantined")),
        queue_wait_us: 110,
        exec_us: 640,
        error_kind: Some(String::from("panic:RestartLimit")),
        injected: false,
        admin_edit: false,
        trace_id: Some(String::from("a1b2c3d4e5f60718293a4b5c6d7e8f90")),
    });
    world.actors.insert(String::from("order-bad"), actor);
}

fn seed_case_03(world: &mut SimWorld) {
    let mut actor = make_actor(
        "order-stuck",
        "Await3DS",
        "checkout/confirm_3ds",
        json!({
            "order_id": "order-stuck",
            "status": "corrupt",
            "amount_cents": 12900,
            "attempts": 2
        }),
    );
    actor.row.active_wait_attempt = Some(7);
    actor.row.mailbox_len = 5;
    actor.row.current_turn_elapsed_ms = Some(820);
    actor.recorder.push(TurnRecordWire {
        seq: 3,
        timestamp_ms: BASE_TS_MS - 9_000,
        route_path: Some(String::from("checkout/confirm_3ds")),
        outcome: String::from("waiting"),
        wait_step: Some(String::from("3ds_challenge_attempt_7")),
        stage_before: Some(String::from("ConfirmPayment")),
        stage_after: Some(String::from("Await3DS")),
        queue_wait_us: 90,
        exec_us: 410,
        error_kind: None,
        injected: false,
        admin_edit: false,
        trace_id: None,
    });
    world.actors.insert(String::from("order-stuck"), actor);
}

fn seed_case_04(world: &mut SimWorld) {
    seed_unknown_outbox(
        &world.durable,
        "order:1042",
        "rcpt:1042:1",
        "payment:charges",
        "TCP reset after Claimed during payment POST /v1/charges",
    );
    let actor = make_actor(
        "order:1042",
        "AwaitOutbox",
        "checkout/charge",
        json!({
            "order_id": "order:1042",
            "amount_cents": 4900,
            "payment_status": "unknown_pending_reconcile"
        }),
    );
    world.actors.insert(String::from("order:1042"), actor);
}

fn seed_case_05(world: &mut SimWorld) {
    // 1. Exhausted inbox on order:2099
    let _ = world.durable.claim_owner("order:2099", "node-1", 1);
    let _ = world.durable.admit(&AdmitRequest {
        address: String::from("order:2099"),
        receipt_key: String::from("rcpt:2099:1"),
        codec: String::from("json"),
        payload: b"{\"order\":2099,\"item\":\"pro\"}".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 16,
    });
    let _ = world.durable.admit(&AdmitRequest {
        address: String::from("order:2099"),
        receipt_key: String::from("rcpt:2099:2"),
        codec: String::from("json"),
        payload: b"{\"order\":2099,\"item\":\"addon\"}".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 16,
    });
    for _ in 0..3 {
        let _ = world.durable.record_turn_failure(&TurnFailure {
            address: "order:2099",
            expected_seq: 1,
            owner_id: "node-1",
            owner_epoch: 1,
            safe_cause: "downstream schema v2 missing currency field",
            backoff: Duration::from_secs(5),
            max_attempts: 3,
        });
    }

    // 2. Compacted stream with lagging subscription (GAP!)
    let _ = world
        .durable
        .register_subscription("analytics_projection", "orders.events", 16);
    let _ = world.durable.claim_owner("order:stream", "node-1", 1);
    for seq in 1..=4_u64 {
        let _ = world.durable.admit(&AdmitRequest {
            address: String::from("order:stream"),
            receipt_key: format!("stream:fact:{seq}"),
            codec: String::from("json"),
            payload: format!("{{\"fact\":{seq}}}").into_bytes(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        });
        let _ = world.durable.complete_turn(TurnCommit {
            address: String::from("order:stream"),
            expected_seq: seq,
            expected_revision: seq - 1,
            owner_id: String::from("node-1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: format!("{{\"seq\":{seq}}}").into_bytes(),
                cached_reply: None,
                operation_key: None,
                facts: vec![FactSpec {
                    stream_id: String::from("orders.events"),
                    schema_version: 1,
                    payload: format!("{{\"event\":\"order_paid\",\"seq\":{seq}}}").into_bytes(),
                }],
                effects: Vec::new(),
            },
            receipt_ttl: None,
        });
    }
    world.durable.compact_stream(
        "orders.events",
        4,
        StreamCheckpoint {
            position: 3,
            schema_version: 1,
            snapshot: b"{\"checkpoint\":3}".to_vec(),
        },
    );
}

fn seed_case_06(world: &mut SimWorld) {
    world.routes.shadowed = vec![ShadowWarningWire {
        earlier_index: 1,
        earlier_path: String::from("checkout/*"),
        shadowed_index: 4,
        shadowed_path: String::from("checkout/legacy_callback"),
        reason: String::from("earlier catch-all matcher shadows specific leaf"),
    }];
    world.routes.heatmap = vec![
        RouteHeatmapWire {
            route: String::from("orders/create"),
            hits: 1_842,
            errors: 2,
            total_exec_us: 405_240,
            max_exec_us: 1_420,
            avg_exec_us: 220,
        },
        RouteHeatmapWire {
            route: String::from("checkout/fail_gateway"),
            hits: 148,
            errors: 94,
            total_exec_us: 2_664_000,
            max_exec_us: 48_200,
            avg_exec_us: 18_000,
        },
        RouteHeatmapWire {
            route: String::from("orders/status"),
            hits: 3_110,
            errors: 0,
            total_exec_us: 279_900,
            max_exec_us: 510,
            avg_exec_us: 90,
        },
    ];
    world.tap_seed_events = vec![
        RuntimeEventWire {
            seq: 1,
            timestamp_ms: BASE_TS_MS - 4_000,
            kind: String::from("turn_completed"),
            summary: String::from("route=orders/create actor=order-101 exec=210us"),
        },
        RuntimeEventWire {
            seq: 2,
            timestamp_ms: BASE_TS_MS - 2_500,
            kind: String::from("turn_slow"),
            summary: String::from(
                "route=checkout/fail_gateway actor=order-402 err=GatewayTimeout exec=42100us",
            ),
        },
        RuntimeEventWire {
            seq: 3,
            timestamp_ms: BASE_TS_MS - 1_100,
            kind: String::from("admission_rejected"),
            summary: String::from(
                "route=checkout/fail_gateway actor=order-402 err=Upstream503 retryable=true",
            ),
        },
    ];
}

fn seed_case_07(world: &mut SimWorld) {
    // Isolate node-3, advance majority {1, 2}, then heal links so node-3 lags behind.
    world.net.isolate(3);
    commit_cluster_chat(&mut world.net, 0, 1, 1, 201, b"majority-tx-1");
    commit_cluster_chat(&mut world.net, 0, 1, 2, 202, b"majority-tx-2");
    world.net.heal();
}

fn seed_case_08(world: &mut SimWorld) {
    // Commit extra entries so WAL suffix is noticeable and register joining node-4.
    commit_cluster_chat(&mut world.net, 0, 1, 1, 301, b"wal-entry-1");
    commit_cluster_chat(&mut world.net, 0, 1, 2, 302, b"wal-entry-2");
    let _ = world.net.add_joining_node(0, 4, [1, 2, 3]);
    world.net.sync(0, 4);
    let _ = world.net.run(128);
    world.known_nodes = vec![1, 2, 3, 4];
}

#[expect(
    clippy::too_many_lines,
    reason = "declarative fixture seeding agent runs, HITL approval, MCP servers, and omni channels"
)]
fn seed_case_09(world: &mut SimWorld) {
    world.agents = AgentsSnapshotWire {
        runs: vec![AgentRunSummaryWire {
            run_id: String::from("run-refund-1042"),
            agent_id: String::from("billing-assistant"),
            model: String::from("gemini-2.5-pro"),
            actor_key: String::from("order-101"),
            status: String::from("awaiting_approval"),
            steps: 3,
            max_steps: 12,
            input_tokens: 4_820,
            output_tokens: 610,
            max_tokens: 32_000,
            cost_microdollars: 14_200,
            max_cost_microdollars: 250_000,
            trace_id: Some(String::from("7f8e9d0c1b2a3456789abcdef0123456")),
            pending_hitl: Some(HitlApprovalWire {
                approval_id: String::from("hitl-refund-1042"),
                step_id: String::from("tool:2:0:billing.refund_payment"),
                tool_name: String::from("billing.refund_payment"),
                revision: 4,
                target: String::from("role:billing-admin"),
                args_preview: String::from(
                    "{\"order_id\":\"order-1042\",\"amount_usd\":49.00,\"reason\":\"duplicate_charge\"}",
                ),
                expires_at_ms: BASE_TS_MS + 600_000,
            }),
            trace: vec![
                AgentStepTraceWire {
                    step_id: String::from("llm:0"),
                    kind: String::from("llm"),
                    summary: String::from("Inspect customer refund request #1042"),
                    status: String::from("completed"),
                    input_tokens: 1_900,
                    output_tokens: 210,
                    cost_microdollars: 5_100,
                    latency_ms: 820,
                },
                AgentStepTraceWire {
                    step_id: String::from("tool:1:0:orders.lookup"),
                    kind: String::from("tool"),
                    summary: String::from("orders.lookup(order-1042) -> paid $49.00"),
                    status: String::from("completed"),
                    input_tokens: 0,
                    output_tokens: 0,
                    cost_microdollars: 0,
                    latency_ms: 42,
                },
                AgentStepTraceWire {
                    step_id: String::from("tool:2:0:billing.refund_payment"),
                    kind: String::from("hitl"),
                    summary: String::from("Awaiting fail-closed HITL approval for $49.00 refund"),
                    status: String::from("pending"),
                    input_tokens: 2_920,
                    output_tokens: 400,
                    cost_microdollars: 9_100,
                    latency_ms: 1_040,
                },
            ],
            updated_at_ms: BASE_TS_MS - 1_500,
        }],
        mcp_servers: vec![
            McpServerWire {
                name: String::from("billing-mcp"),
                transport: String::from("streamable-http"),
                status: String::from("connected"),
                tools_count: 6,
                hitl_gated_tools: 2,
            },
            McpServerWire {
                name: String::from("crm-mcp"),
                transport: String::from("stdio"),
                status: String::from("connected"),
                tools_count: 9,
                hitl_gated_tools: 1,
            },
        ],
    };
    world.channels = ChannelsSnapshotWire {
        channels: vec![
            OmniChannelWire {
                channel: String::from("telegram"),
                status: String::from("degraded"),
                turns_total: 12_480,
                errors_total: 37,
                pushes_total: 840,
                stream_frames_total: 4_120,
                lag_ms: 2_850,
                rate_limit_hits: 37,
                last_activity_ms: BASE_TS_MS - 500,
            },
            OmniChannelWire {
                channel: String::from("discord"),
                status: String::from("healthy"),
                turns_total: 4_290,
                errors_total: 0,
                pushes_total: 190,
                stream_frames_total: 1_310,
                lag_ms: 45,
                rate_limit_hits: 0,
                last_activity_ms: BASE_TS_MS - 900,
            },
            OmniChannelWire {
                channel: String::from("web"),
                status: String::from("healthy"),
                turns_total: 8_910,
                errors_total: 0,
                pushes_total: 520,
                stream_frames_total: 3_420,
                lag_ms: 18,
                rate_limit_hits: 0,
                last_activity_ms: BASE_TS_MS - 200,
            },
        ],
        streams: vec![ActiveStreamWire {
            stream_id: String::from("st-tg-9812"),
            key: String::from("order-101"),
            channel: String::from("telegram"),
            last_chunk_seq: 19,
            finalized: false,
            cancelled: false,
        }],
        linked_accounts: vec![LinkedAccountWire {
            account_id: String::from("acc_90421"),
            identities: vec![String::from("tg:10049218"), String::from("web:u_49218")],
        }],
        durable_enabled: true,
        cluster_enabled: true,
    };
}

fn seed_case_10(world: &mut SimWorld) {
    // 1. Quarantined order-vip on 2:Actors
    let mut vip = make_actor(
        "order-vip",
        "Quarantined",
        "checkout/vip_upgrade",
        json!({
            "order_id": "order-vip",
            "tier": "enterprise",
            "card_token": "[REDACTED]"
        }),
    );
    vip.row.errors_total = 3;
    vip.row.panics_total = 3;
    vip.row.restarts_in_window = 3;
    vip.row.quarantined_remaining_ms = Some(59_000);
    vip.row.mailbox_len = 6;
    world.actors.insert(String::from("order-vip"), vip);

    // 2. Unknown outbox blocker on order:9001
    seed_unknown_outbox(
        &world.durable,
        "order:9001",
        "rcpt:9001:1",
        "payment:capture",
        "Connection reset after Claimed during 03:00 incident",
    );

    // 3. Lagging node-3 on 5:Cluster
    seed_case_07(world);

    // 4. Pending HITL gate on run-escalate-9001
    world.agents.runs = vec![AgentRunSummaryWire {
        run_id: String::from("run-escalate-9001"),
        agent_id: String::from("incident-responder"),
        model: String::from("gemini-2.5-pro"),
        actor_key: String::from("order-vip"),
        status: String::from("awaiting_approval"),
        steps: 2,
        max_steps: 10,
        input_tokens: 3_120,
        output_tokens: 490,
        max_tokens: 32_000,
        cost_microdollars: 9_800,
        max_cost_microdollars: 250_000,
        trace_id: Some(String::from("0300cafe1234567890abcdef12345678")),
        pending_hitl: Some(HitlApprovalWire {
            approval_id: String::from("hitl-esc-9001"),
            step_id: String::from("tool:1:0:ops.failover_region"),
            tool_name: String::from("ops.failover_region"),
            revision: 2,
            target: String::from("role:oncall"),
            args_preview: String::from("{\"region\":\"eu-central\",\"reason\":\"cascade_0300\"}"),
            expires_at_ms: BASE_TS_MS + 300_000,
        }),
        trace: vec![
            AgentStepTraceWire {
                step_id: String::from("llm:0"),
                kind: String::from("llm"),
                summary: String::from("Correlate 03:00 pager alert across shard 0 and outbox"),
                status: String::from("completed"),
                input_tokens: 1_800,
                output_tokens: 240,
                cost_microdollars: 5_200,
                latency_ms: 710,
            },
            AgentStepTraceWire {
                step_id: String::from("tool:1:0:ops.failover_region"),
                kind: String::from("hitl"),
                summary: String::from("Awaiting on-call approval for regional traffic failover"),
                status: String::from("pending"),
                input_tokens: 1_320,
                output_tokens: 250,
                cost_microdollars: 4_600,
                latency_ms: 680,
            },
        ],
        updated_at_ms: BASE_TS_MS - 1_000,
    }];
}

fn seed_sandbox(world: &mut SimWorld) {
    let chaos_actor = make_actor(
        "order-chaos",
        "Processing",
        "orders/process",
        json!({
            "order_id": "order-chaos",
            "status": "open",
            "items": 3
        }),
    );
    world
        .actors
        .insert(String::from("order-chaos"), chaos_actor);
}

fn seed_unknown_outbox(
    durable: &MemoryDurableHost<ManualClock>,
    address: &str,
    receipt_key: &str,
    target: &str,
    cause: &str,
) {
    let _ = durable.claim_owner(address, "node-1", 1);
    let _ = durable.admit(&AdmitRequest {
        address: String::from(address),
        receipt_key: String::from(receipt_key),
        codec: String::from("json"),
        payload: b"{\"action\":\"charge\"}".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 16,
    });
    let _ = durable.complete_turn(TurnCommit {
        address: String::from(address),
        expected_seq: 1,
        expected_revision: 0,
        owner_id: String::from("node-1"),
        owner_epoch: 1,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: b"{\"stage\":\"AwaitOutbox\"}".to_vec(),
            cached_reply: None,
            operation_key: None,
            facts: Vec::new(),
            effects: vec![
                OutboxSpec {
                    target: String::from(target),
                    payload: b"{\"amount\":4900}".to_vec(),
                    idempotent: false,
                },
                OutboxSpec {
                    target: String::from("email:receipt"),
                    payload: b"{\"template\":\"paid\"}".to_vec(),
                    idempotent: true,
                },
            ],
        },
        receipt_ttl: None,
    });
    if let Ok(Some(rec)) = durable.claim_next_effect(address, "node-1", 1) {
        let _ = durable.mark_effect_unknown(&rec.id, "node-1", 1, cause);
    }
}

fn default_actors() -> BTreeMap<String, SimActor> {
    let mut map = BTreeMap::new();
    for (key, stage, route, state) in [
        (
            "order-101",
            "Processing",
            "orders/create",
            json!({"order_id": "order-101", "status": "processing", "total": 4900}),
        ),
        (
            "order-102",
            "ConfirmPayment",
            "checkout/confirm",
            json!({"order_id": "order-102", "status": "confirming", "total": 12900}),
        ),
        (
            "order-103",
            "Fulfilled",
            "orders/status",
            json!({"order_id": "order-103", "status": "fulfilled", "total": 2400}),
        ),
    ] {
        map.insert(String::from(key), make_actor(key, stage, route, state));
    }
    map
}

fn make_actor(key: &str, stage: &str, route: &str, snapshot: Value) -> SimActor {
    SimActor {
        row: ActorRowWire {
            key: String::from(key),
            revision: 3,
            mailbox_len: 1,
            mailbox_capacity: 32,
            turns_total: 42,
            errors_total: 0,
            panics_total: 0,
            restarts_in_window: 0,
            quarantined_remaining_ms: None,
            current_turn_elapsed_ms: None,
            current_route: Some(String::from(route)),
            stage_name: Some(String::from(stage)),
            last_turn_us: 195,
            last_queue_wait_us: 48,
            created_at_ms: BASE_TS_MS - 600_000,
            last_active_ms: BASE_TS_MS - 1_200,
            active_wait_attempt: None,
            active_timers: 1,
        },
        initial_state: snapshot.clone(),
        state: snapshot,
        recorder: vec![
            TurnRecordWire {
                seq: 1,
                timestamp_ms: BASE_TS_MS - 12_000,
                route_path: Some(String::from(route)),
                outcome: String::from("ok"),
                wait_step: None,
                stage_before: Some(String::from("Idle")),
                stage_after: Some(String::from(stage)),
                queue_wait_us: 32,
                exec_us: 185,
                error_kind: None,
                injected: false,
                admin_edit: false,
                trace_id: None,
            },
            TurnRecordWire {
                seq: 2,
                timestamp_ms: BASE_TS_MS - 6_000,
                route_path: Some(String::from(route)),
                outcome: String::from("ok"),
                wait_step: None,
                stage_before: Some(String::from(stage)),
                stage_after: Some(String::from(stage)),
                queue_wait_us: 48,
                exec_us: 195,
                error_kind: None,
                injected: false,
                admin_edit: false,
                trace_id: None,
            },
        ],
    }
}

fn default_routes() -> RoutesResponse {
    RoutesResponse {
        routes: vec![
            RouteInfoWire {
                index: 0,
                path: String::from("orders/create"),
                group_path: vec![String::from("orders")],
                stage: Some(String::from("Idle")),
                leaf: Some(String::from("create")),
                handler: String::from("orders::create_order"),
                update_mask: 1,
                is_opaque: false,
                has_guard: false,
                has_auth: true,
                layers: 2,
                is_catch_all: false,
            },
            RouteInfoWire {
                index: 1,
                path: String::from("checkout/*"),
                group_path: vec![String::from("checkout")],
                stage: Some(String::from("ConfirmPayment")),
                leaf: Some(String::from("*")),
                handler: String::from("checkout::dispatch"),
                update_mask: u64::MAX,
                is_opaque: false,
                has_guard: true,
                has_auth: true,
                layers: 2,
                is_catch_all: true,
            },
            RouteInfoWire {
                index: 2,
                path: String::from("checkout/fail_gateway"),
                group_path: vec![String::from("checkout")],
                stage: Some(String::from("ConfirmPayment")),
                leaf: Some(String::from("fail_gateway")),
                handler: String::from("checkout::gateway_webhook"),
                update_mask: 4,
                is_opaque: false,
                has_guard: false,
                has_auth: true,
                layers: 1,
                is_catch_all: false,
            },
            RouteInfoWire {
                index: 3,
                path: String::from("orders/status"),
                group_path: vec![String::from("orders")],
                stage: None,
                leaf: Some(String::from("status")),
                handler: String::from("orders::query_status"),
                update_mask: 2,
                is_opaque: false,
                has_guard: false,
                has_auth: false,
                layers: 1,
                is_catch_all: false,
            },
            RouteInfoWire {
                index: 4,
                path: String::from("checkout/legacy_callback"),
                group_path: vec![String::from("checkout")],
                stage: Some(String::from("ConfirmPayment")),
                leaf: Some(String::from("legacy_callback")),
                handler: String::from("checkout::legacy_cb"),
                update_mask: 8,
                is_opaque: false,
                has_guard: false,
                has_auth: false,
                layers: 1,
                is_catch_all: false,
            },
        ],
        shadowed: Vec::new(),
        heatmap: vec![
            RouteHeatmapWire {
                route: String::from("orders/create"),
                hits: 1_240,
                errors: 1,
                total_exec_us: 248_000,
                max_exec_us: 980,
                avg_exec_us: 200,
            },
            RouteHeatmapWire {
                route: String::from("checkout/confirm"),
                hits: 615,
                errors: 4,
                total_exec_us: 215_250,
                max_exec_us: 2_400,
                avg_exec_us: 350,
            },
            RouteHeatmapWire {
                route: String::from("orders/status"),
                hits: 2_890,
                errors: 0,
                total_exec_us: 231_200,
                max_exec_us: 410,
                avg_exec_us: 80,
            },
        ],
    }
}

fn default_agents() -> AgentsSnapshotWire {
    AgentsSnapshotWire {
        runs: vec![AgentRunSummaryWire {
            run_id: String::from("run-support-101"),
            agent_id: String::from("support-copilot"),
            model: String::from("gemini-2.5-flash"),
            actor_key: String::from("order-101"),
            status: String::from("completed"),
            steps: 2,
            max_steps: 8,
            input_tokens: 1_450,
            output_tokens: 280,
            max_tokens: 16_000,
            cost_microdollars: 1_900,
            max_cost_microdollars: 100_000,
            trace_id: None,
            pending_hitl: None,
            trace: vec![AgentStepTraceWire {
                step_id: String::from("llm:0"),
                kind: String::from("llm"),
                summary: String::from("Answered shipping ETA for order-101"),
                status: String::from("completed"),
                input_tokens: 1_450,
                output_tokens: 280,
                cost_microdollars: 1_900,
                latency_ms: 420,
            }],
            updated_at_ms: BASE_TS_MS - 15_000,
        }],
        mcp_servers: vec![McpServerWire {
            name: String::from("orders-mcp"),
            transport: String::from("streamable-http"),
            status: String::from("connected"),
            tools_count: 5,
            hitl_gated_tools: 1,
        }],
    }
}

fn default_channels() -> ChannelsSnapshotWire {
    ChannelsSnapshotWire {
        channels: vec![
            OmniChannelWire {
                channel: String::from("telegram"),
                status: String::from("healthy"),
                turns_total: 6_120,
                errors_total: 0,
                pushes_total: 410,
                stream_frames_total: 1_980,
                lag_ms: 35,
                rate_limit_hits: 0,
                last_activity_ms: BASE_TS_MS - 800,
            },
            OmniChannelWire {
                channel: String::from("web"),
                status: String::from("healthy"),
                turns_total: 5_440,
                errors_total: 0,
                pushes_total: 320,
                stream_frames_total: 2_110,
                lag_ms: 14,
                rate_limit_hits: 0,
                last_activity_ms: BASE_TS_MS - 400,
            },
        ],
        streams: Vec::new(),
        linked_accounts: vec![LinkedAccountWire {
            account_id: String::from("acc_1001"),
            identities: vec![String::from("tg:777001"), String::from("web:u_777001")],
        }],
        durable_enabled: true,
        cluster_enabled: true,
    }
}

fn default_tap_events() -> Vec<RuntimeEventWire> {
    vec![
        RuntimeEventWire {
            seq: 1,
            timestamp_ms: BASE_TS_MS - 5_000,
            kind: String::from("turn_completed"),
            summary: String::from("route=orders/create actor=order-101 exec=185us"),
        },
        RuntimeEventWire {
            seq: 2,
            timestamp_ms: BASE_TS_MS - 2_000,
            kind: String::from("turn_completed"),
            summary: String::from("route=orders/status actor=order-103 exec=84us"),
        },
    ]
}
