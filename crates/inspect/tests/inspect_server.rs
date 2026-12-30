//! End-to-end integration tests for `relega-inspect`: auth, read-only guard,
//! redaction, optimistic-concurrency state patching, synthetic event injection,
//! Flight Recorder + reproducer export, SSE tap/events, durable reconciliation,
//! and Unix domain socket transport.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use relega_core::bot::{Bot, Change, Context, Program};
use relega_core::messaging::DeliveryPolicy;
use relega_core::router::{MatchContext, Matcher, Routable, Router, State};
use relega_core::wait::{WaitHandle, matching};
use relega_inspect::wire::{
    ActionResultResponse, ActorDetailResponse, ActorsListResponse, AuditEntry, InjectEventResponse,
    NodeSummaryResponse, PatchMode, PatchStateRequest, PatchStateResponse, ReconcileEffectRequest,
    RetryHeadRequest, RoutesResponse,
};
use relega_inspect::{InspectConfig, InspectHost, JsonInspectCodec};
use relega_storage::{
    AdmitRequest, DurableDiagnostics, ManualClock, MemoryDurableHost, OutboxSpec, ReconcileAction,
    TurnCommit, TurnCommitKind, TurnFailure,
};
use relega_tokio::Registry;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};
use tower::ServiceExt as _;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct DemoState {
    stage: String,
    count: u64,
    api_token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct DemoEvent {
    room: String,
    cmd: String,
    delta: u64,
}

#[derive(Debug)]
struct DemoErr(String);

impl fmt::Display for DemoErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Routable for DemoEvent {
    type Message = Self;

    fn message(&self) -> Option<&Self::Message> {
        Some(self)
    }
}

struct CatchAll;

impl Matcher<DemoEvent> for CatchAll {
    type Output = ();

    fn extract(&self, _ctx: &MatchContext<'_, DemoEvent>) -> Option<()> {
        Some(())
    }

    fn is_catch_all(&self) -> bool {
        true
    }
}

fn build_demo_program() -> impl Program<DemoState, DemoErr, (), DemoEvent, ()> {
    let catchall_group = Router::for_event()
        .on_named(
            "fallback",
            CatchAll,
            |(): ()| async move { Ok(Change::Handled) },
        )
        .on_named(
            "unreachable_after_fallback",
            |ev: &DemoEvent| (ev.cmd == "never").then_some(()),
            |(): ()| async move { Ok(Change::Handled) },
        )
        .named("catchall");

    let router = Router::for_event()
        .on_named(
            "add",
            |ev: &DemoEvent| (ev.cmd == "add").then_some(ev.delta),
            |delta: u64, State(mut next): State<DemoState>| async move {
                next.count = next.count.saturating_add(delta);
                next.stage = String::from("Active");
                Ok(Change::Set(next))
            },
        )
        .on_named(
            "wait",
            |ev: &DemoEvent| (ev.cmd == "wait").then_some(()),
            |(): (),
             State(mut next): State<DemoState>,
             wait: WaitHandle<DemoState, (), DemoEvent>| async move {
                let _ = wait.try_arm::<DemoErr>(
                    matching(|ev: &DemoEvent| Some(ev.clone()))
                        .then(
                            |_ev: DemoEvent, _ctx: Context<'_, DemoState, (), DemoEvent>| async {
                                Ok(Change::Handled)
                            },
                        )
                        .timeout(Duration::from_secs(60)),
                );
                next.stage = String::from("Waiting");
                Ok(Change::Set(next))
            },
        )
        .on_named(
            "panic",
            |ev: &DemoEvent| (ev.cmd == "panic").then_some(()),
            |(): ()| async move {
                panic!("simulated handler panic");
            },
        )
        .mount(catchall_group);
    Bot::<DemoState, DemoErr, (), DemoEvent>::new(()).plugin(router)
}

async fn request_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = token {
        builder = builder.header(AUTHORIZATION, format!("Bearer {tok}"));
    }
    let req = if let Some(val) = body {
        builder
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&val).expect("serialize")))
            .expect("req")
    } else {
        builder.body(Body::empty()).expect("req")
    };
    let resp = app.clone().oneshot(req).await.expect("oneshot");
    let status = resp.status();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .expect("collect")
        .to_bytes();
    let parsed: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, parsed)
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end integration test covering auth, read-only guard, redaction, patching, and mutations"
)]
async fn inspect_auth_readonly_guard_redaction_and_mutations() {
    let actors = Registry::keyed(
        build_demo_program(),
        || DemoState {
            stage: String::from("Init"),
            count: 0,
            api_token: String::from("super-secret-value"),
        },
        |ev: &DemoEvent| Some(ev.room.clone()),
    )
    .stage_projector(|s: &DemoState| Some(s.stage.clone()))
    .start()
    .expect("start actors");

    // Seed two actors.
    actors
        .try_dispatch(DemoEvent {
            room: String::from("alpha"),
            cmd: String::from("add"),
            delta: 5,
        })
        .expect("dispatch")
        .await
        .expect("ok");
    actors
        .try_dispatch(DemoEvent {
            room: String::from("beta"),
            cmd: String::from("wait"),
            delta: 0,
        })
        .expect("dispatch")
        .await
        .expect("ok");

    // 1. Verify read-only default + Bearer token auth.
    let ro_host = InspectHost::new(
        actors.clone(),
        JsonInspectCodec::<DemoState, DemoEvent>::new(),
        InspectConfig::default()
            .node_name("node-ro")
            .bearer_token("tok-123"),
    );
    let ro_app = ro_host.router();

    let (status, _) = request_json(&ro_app, Method::GET, "/_relega/summary", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, summary_val) = request_json(
        &ro_app,
        Method::GET,
        "/_relega/summary",
        Some("tok-123"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let summary: NodeSummaryResponse = serde_json::from_value(summary_val).expect("summary");
    assert_eq!(summary.node_name, "node-ro");
    assert!(!summary.allow_mutations);
    assert_eq!(summary.registry.active_actors, 2);

    // Mutation in read-only mode returns 403 and logs audit entry.
    let (status, _) = request_json(
        &ro_app,
        Method::POST,
        "/_relega/actors/alpha/evict",
        Some("tok-123"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, audit_val) = request_json(
        &ro_app,
        Method::GET,
        "/_relega/audit",
        Some("tok-123"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let audit: Vec<AuditEntry> = serde_json::from_value(audit_val).expect("audit");
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].outcome, "denied");

    // 2. Verify read-write host: routes, shadowed warning, detail redaction, patch, conflict, inject, cancel-wait, reset, evict.
    let writable_host = InspectHost::new(
        actors.clone(),
        JsonInspectCodec::<DemoState, DemoEvent>::new(),
        InspectConfig::default()
            .node_name("node-rw")
            .allow_mutations(true),
    );
    let app = writable_host.router();

    // Run one more turn after attaching so Flight Recorder and Heatmap capture it.
    actors
        .try_dispatch(DemoEvent {
            room: String::from("alpha"),
            cmd: String::from("add"),
            delta: 3,
        })
        .expect("dispatch")
        .await
        .expect("ok");

    let (status, routes_val) = request_json(&app, Method::GET, "/_relega/routes", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let routes: RoutesResponse = serde_json::from_value(routes_val).expect("routes");
    assert!(!routes.routes.is_empty());
    assert!(
        !routes.shadowed.is_empty(),
        "fallback should shadow unreachable_after_fallback"
    );
    assert!(
        routes
            .heatmap
            .iter()
            .any(|h| h.route == "add" && h.hits >= 1)
    );

    // List actors filtered by stage=Waiting.
    let (status, list_val) = request_json(
        &app,
        Method::GET,
        "/_relega/actors?stage=Waiting&sort=turns",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let list: ActorsListResponse = serde_json::from_value(list_val).expect("list");
    assert_eq!(list.total, 1);
    assert_eq!(list.actors[0].key, "beta");
    assert!(list.actors[0].active_wait_attempt.is_some());

    // Inspect alpha detail: secret redacted, reproducer exported, revision captured.
    let (status, detail_val) =
        request_json(&app, Method::GET, "/_relega/actors/alpha", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let detail: ActorDetailResponse = serde_json::from_value(detail_val).expect("detail");
    assert_eq!(detail.state["count"], 8);
    assert_eq!(detail.state["api_token"], "[REDACTED]");
    assert!(detail.state_editable);
    assert!(detail.event_injectable);
    assert!(!detail.flight_recorder.is_empty());
    assert!(
        detail
            .reproducer_rust
            .contains("async fn repro_actor_alpha")
    );

    // Optimistic merge patch with correct revision succeeds, preserving unredacted secret!
    let rev = detail.actor.revision;
    let (status, patch_val) = request_json(
        &app,
        Method::PATCH,
        "/_relega/actors/alpha/state",
        None,
        Some(
            serde_json::to_value(PatchStateRequest {
                expected_revision: Some(rev),
                mode: PatchMode::Merge,
                state: json!({ "count": 99 }),
            })
            .expect("req"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let patched: PatchStateResponse = serde_json::from_value(patch_val).expect("patched");
    assert_eq!(patched.revision, rev + 1);
    assert_eq!(patched.state["count"], 99);
    assert_eq!(patched.state["api_token"], "[REDACTED]");
    // Underlying in-memory secret was NOT overwritten by "[REDACTED]"!
    assert_eq!(
        actors
            .session_latest(&String::from("alpha"))
            .expect("live")
            .api_token,
        "super-secret-value"
    );

    // Stale revision returns 409 Conflict!
    let (status, _) = request_json(
        &app,
        Method::PATCH,
        "/_relega/actors/alpha/state",
        None,
        Some(
            serde_json::to_value(PatchStateRequest {
                expected_revision: Some(rev),
                mode: PatchMode::Merge,
                state: json!({ "count": 100 }),
            })
            .expect("req"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Inject synthetic event into alpha.
    let (status, inj_val) = request_json(
        &app,
        Method::POST,
        "/_relega/actors/alpha/inject",
        None,
        Some(json!({
            "event": { "room": "alpha", "cmd": "add", "delta": 1 },
            "priority": "high"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let inj: InjectEventResponse = serde_json::from_value(inj_val).expect("inj");
    assert!(inj.accepted);
    assert_eq!(
        actors
            .session_latest(&String::from("alpha"))
            .expect("live")
            .count,
        100
    );

    // Cancel active wait on beta.
    let (status, cancel_val) = request_json(
        &app,
        Method::POST,
        "/_relega/actors/beta/cancel-wait",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cancel: ActionResultResponse = serde_json::from_value(cancel_val).expect("cancel");
    assert!(cancel.ok);

    // Reset alpha state back to initial count = 0.
    let (status, reset_val) = request_json(
        &app,
        Method::POST,
        "/_relega/actors/alpha/state/reset",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reset: PatchStateResponse = serde_json::from_value(reset_val).expect("reset");
    assert_eq!(reset.state["count"], 0);

    // Evict beta.
    let (status, evict_val) =
        request_json(&app, Method::POST, "/_relega/actors/beta/evict", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let evict: ActionResultResponse = serde_json::from_value(evict_val).expect("evict");
    assert!(evict.ok);

    assert!(actors.shutdown(Duration::from_secs(2)).await);
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end integration test covering durable diagnostics, reconcile, TCP SSE tap, and UDS"
)]
async fn inspect_durable_diagnostics_reconcile_and_tcp_sse_tap() {
    let actors = Registry::keyed(
        build_demo_program(),
        || DemoState {
            stage: String::from("Idle"),
            count: 0,
            api_token: String::new(),
        },
        |ev: &DemoEvent| Some(ev.room.clone()),
    )
    .start()
    .expect("start");

    let durable = Arc::new(MemoryDurableHost::new(ManualClock::new(1_000)));
    durable.claim_owner("order:1", "w1", 1).expect("claim");
    durable
        .admit(&AdmitRequest {
            address: String::from("order:1"),
            receipt_key: String::from("rk:1"),
            codec: String::from("json"),
            payload: b"{}".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .expect("admit");
    durable
        .complete_turn(TurnCommit {
            address: String::from("order:1"),
            expected_seq: 1,
            expected_revision: 0,
            owner_id: String::from("w1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"{}".to_vec(),
                cached_reply: None,
                operation_key: None,
                facts: Vec::new(),
                effects: vec![OutboxSpec {
                    target: String::from("stripe"),
                    payload: b"charge".to_vec(),
                    idempotent: false,
                }],
            },
            receipt_ttl: None,
        })
        .expect("commit");
    let eff = durable
        .claim_next_effect("order:1", "w1", 1)
        .expect("claim eff")
        .expect("some");
    durable
        .mark_effect_unknown(&eff.id, "w1", 1, "gateway timeout")
        .expect("mark unknown");

    durable.claim_owner("order:2", "w1", 1).expect("claim2");
    durable
        .admit(&AdmitRequest {
            address: String::from("order:2"),
            receipt_key: String::from("rk:2"),
            codec: String::from("json"),
            payload: b"{}".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .expect("admit2");
    durable
        .record_turn_failure(&TurnFailure {
            address: "order:2",
            expected_seq: 1,
            owner_id: "w1",
            owner_epoch: 1,
            safe_cause: "bad payload",
            backoff: Duration::from_secs(1),
            max_attempts: 1,
        })
        .expect("exhaust");

    let host = InspectHost::new(
        actors.clone(),
        JsonInspectCodec::<DemoState, DemoEvent>::new(),
        InspectConfig::default().allow_mutations(true),
    )
    .with_durable(Arc::clone(&durable));
    let app = host.router();

    let (status, diag_val) = request_json(
        &app,
        Method::GET,
        "/_relega/durable/diagnostics",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let diag: DurableDiagnostics = serde_json::from_value(diag_val).expect("diag");
    assert_eq!(diag.unknown_effects.len(), 1);
    assert_eq!(diag.exhausted_inboxes.len(), 1);

    // Reconcile the unknown effect and retry exhausted head.
    let (status, _) = request_json(
        &app,
        Method::POST,
        "/_relega/durable/reconcile",
        None,
        Some(
            serde_json::to_value(ReconcileEffectRequest {
                address: String::from("order:1"),
                seq: 1,
                index: 0,
                action: ReconcileAction::ConfirmDelivered,
            })
            .expect("req"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = request_json(
        &app,
        Method::POST,
        "/_relega/durable/retry-head",
        None,
        Some(
            serde_json::to_value(RetryHeadRequest {
                address: String::from("order:2"),
            })
            .expect("req"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let after = durable.durable_diagnostics();
    assert!(after.unknown_effects.is_empty());
    assert!(after.exhausted_inboxes.is_empty());

    // Spawn real TCP server on ephemeral loopback port and verify live SSE tap stream.
    let handle = host
        .spawn_tcp("127.0.0.1:0".parse().expect("addr"))
        .await
        .expect("spawn tcp");
    let addr = handle.local_addr().expect("local addr");

    let mut stream = TcpStream::connect(addr).await.expect("connect");
    let req_bytes = format!(
        "GET /_relega/actors/room1/tap?ttl_secs=5&max_events=1 HTTP/1.1\r\nHost: {addr}\r\nAccept: text/event-stream\r\n\r\n"
    );
    stream.write_all(req_bytes.as_bytes()).await.expect("write");

    sleep(Duration::from_millis(40)).await;
    actors
        .try_dispatch(DemoEvent {
            room: String::from("room1"),
            cmd: String::from("add"),
            delta: 42,
        })
        .expect("dispatch")
        .await
        .expect("ok");

    let mut buf = vec![0_u8; 4096];
    let n = timeout(Duration::from_secs(2), stream.read(&mut buf))
        .await
        .expect("read timeout")
        .expect("read");
    let text = String::from_utf8_lossy(&buf[..n]).into_owned();
    assert!(text.contains("200 OK"), "unexpected SSE response: {text}");
    // May need one more read if headers and body arrived in separate TCP segments.
    let combined = if text.contains("event: tap") {
        text
    } else {
        let n2 = timeout(Duration::from_secs(2), stream.read(&mut buf))
            .await
            .expect("read2 timeout")
            .expect("read2");
        format!("{text}{}", String::from_utf8_lossy(&buf[..n2]))
    };
    assert!(
        combined.contains("event: tap") && combined.contains("\"room1\""),
        "expected tap SSE payload, got: {combined}"
    );

    handle.shutdown().await;

    #[cfg(unix)]
    {
        use tempfile::TempDir;
        use tokio::net::UnixStream;

        let dir = TempDir::new().expect("tempdir");
        let sock = dir.path().join("inspect.sock");
        let uds = host.spawn_uds(sock.clone()).expect("spawn uds");
        let mut ustream = UnixStream::connect(&sock).await.expect("connect uds");
        ustream
            .write_all(
                b"GET /_relega/summary HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            )
            .await
            .expect("write uds");
        let mut resp = Vec::new();
        ustream.read_to_end(&mut resp).await.expect("read uds");
        let body = String::from_utf8_lossy(&resp);
        assert!(
            body.contains("200 OK") && body.contains("\"health\""),
            "uds resp: {body}"
        );
        uds.shutdown().await;
    }

    assert!(actors.shutdown(Duration::from_secs(2)).await);
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies both read-only 403 rejection and mutations-enabled 200 fork_run dispatch"
)]
async fn inspect_agent_fork_respects_allow_mutations() {
    use relega_inspect::wire::{
        AgentForkRequestWire, AgentRunSummaryWire, AgentsSnapshotWire, HitlDecisionRequestWire,
    };
    use relega_inspect::{AgentInspectBackend, InspectFuture};

    struct MockAgentBackend;

    impl AgentInspectBackend for MockAgentBackend {
        fn snapshot(&self) -> InspectFuture<'_, AgentsSnapshotWire> {
            Box::pin(async {
                AgentsSnapshotWire {
                    runs: vec![AgentRunSummaryWire {
                        run_id: String::from("run-1"),
                        agent_id: String::from("support"),
                        actor_key: String::from("tg:1:1"),
                        model: String::from("mock"),
                        status: String::from("completed"),
                        steps: 2,
                        max_steps: 8,
                        input_tokens: 100,
                        output_tokens: 40,
                        max_tokens: 10_000,
                        cost_microdollars: 200,
                        max_cost_microdollars: 100_000,
                        trace_id: None,
                        pending_hitl: None,
                        trace: Vec::new(),
                        updated_at_ms: 1_000,
                    }],
                    mcp_servers: Vec::new(),
                }
            })
        }

        fn decide_hitl<'a>(
            &'a self,
            _run_id: &'a str,
            _req: HitlDecisionRequestWire,
        ) -> InspectFuture<'a, Result<ActionResultResponse, String>> {
            Box::pin(async {
                Ok(ActionResultResponse {
                    ok: true,
                    detail: String::from("ok"),
                })
            })
        }

        fn fork_run<'a>(
            &'a self,
            run_id: &'a str,
            req: AgentForkRequestWire,
        ) -> InspectFuture<'a, Result<ActionResultResponse, String>> {
            Box::pin(async move {
                Ok(ActionResultResponse {
                    ok: true,
                    detail: format!(
                        "forked `{run_id}` @ step {} -> `{run_id}-fork`",
                        req.up_to_step
                    ),
                })
            })
        }
    }

    let actors = Registry::keyed(
        build_demo_program(),
        DemoState::default,
        |ev: &DemoEvent| Some(ev.room.clone()),
    )
    .start()
    .expect("start actors");

    // Read-only host MUST reject POST /_relega/agents/{run_id}/fork with 403.
    let readonly_host = InspectHost::new(
        actors.clone(),
        JsonInspectCodec::<DemoState, DemoEvent>::new(),
        InspectConfig::default().node_name("ro-agent"),
    )
    .with_agent(Arc::new(MockAgentBackend));
    let readonly_app = readonly_host.router();
    let (status, _) = request_json(
        &readonly_app,
        Method::POST,
        "/_relega/agents/run-1/fork",
        None,
        Some(json!({ "up_to_step": 0 })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Mutations-enabled host MUST invoke AgentInspectBackend::fork_run and record audit.
    let writable_host = InspectHost::new(
        actors.clone(),
        JsonInspectCodec::<DemoState, DemoEvent>::new(),
        InspectConfig::default()
            .node_name("rw-agent")
            .allow_mutations(true),
    )
    .with_agent(Arc::new(MockAgentBackend));
    let writable_app = writable_host.router();
    let (status, body) = request_json(
        &writable_app,
        Method::POST,
        "/_relega/agents/run-1/fork",
        None,
        Some(json!({ "up_to_step": 0 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let resp: ActionResultResponse = serde_json::from_value(body).expect("action response");
    assert!(resp.ok);
    assert!(resp.detail.contains("run-1-fork"));

    assert!(actors.shutdown(Duration::from_secs(2)).await);
}
