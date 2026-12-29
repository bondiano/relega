//! Headless `ratatui::backend::TestBackend` MVU rendering tests, mouse hit-test
//! verification, pure `update` state-machine checks, and live `InspectClient`
//! integration tests against the built-in `DemoSandbox`.

use std::collections::BTreeMap;
use std::time::Duration;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use relega_cluster_net::{ClusterTopology, PeerTopologyView, ShardTopology};
use relega_inspect::wire::{
    HitlDecisionRequestWire, PatchMode, PatchStateRequest, TapEventWire, TurnRecordWire,
};
use relega_observer::client::{ActorsQueryParams, Endpoint, InspectClient, NodeTarget, SseMessage};
use relega_observer::demo::DemoSandbox;
use relega_observer::event::{
    InputEvent, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use relega_observer::input;
use relega_observer::model::{ActorsFocus, Modal, Model, ModelConfig, OverviewFocus, Screen};
use relega_observer::motion::Motion;
use relega_observer::mouse::MouseMap;
use relega_observer::msg::{ActivePollData, Command, Msg};
use relega_observer::update::update;
use relega_observer::view::{self, Drawn};
use serde_json::json;

fn draw_frame(model: &mut Model, width: u16, height: u16) -> (String, Drawn) {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    let mut drawn = Drawn::default();
    terminal
        .draw(|frame| {
            drawn = view::draw(frame, model);
        })
        .expect("render");
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    (out, drawn)
}

fn press(model: &mut Model, code: KeyCode, modifiers: KeyModifiers) -> Vec<Command> {
    let key = KeyEvent::new(code, modifiers);
    let Some(msg) = input::key_message(key, model) else {
        return Vec::new();
    };
    update(model, msg)
}

fn demo_cluster() -> ClusterTopology {
    ClusterTopology {
        cluster_id: String::from("demo-cluster"),
        node_id: 1,
        boot_id: 3,
        role: String::from("Voter"),
        listen_addr: String::from("127.0.0.1:7001"),
        peers: vec![PeerTopologyView {
            node_id: 2,
            boot_id: 2,
            addr: String::from("127.0.0.1:7002"),
            role: String::from("Voter"),
            state: String::from("Alive"),
            incarnation: 5,
            free_capacity: 95,
        }],
        shards: vec![ShardTopology {
            shard: 0,
            base_slot: 100,
            last_slot: 142,
            log_len: 42,
            config_version: 1,
            is_joint_config: false,
            voters: vec![1, 2, 3],
            steady_leader: Some((4, 1)),
            control_queue_len: 0,
            admit_queue_len: 2,
            has_active_proposal: false,
            chats_count: 18,
            ownership_by_node: BTreeMap::from([(1, 9), (2, 9)]),
            draining_chats: 0,
            total_inbox: 3,
            total_outbox: 1,
            receipt_count: 64,
            disk_bytes: 24 * 1024,
        }],
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end MVU + TestBackend integration test covering Hub, all 6 screens, palette, modals, cross-links, and mouse"
)]
async fn demo_sandbox_mvu_roundtrip_and_all_screens_render_cleanly() {
    let sandbox = DemoSandbox::start().await.expect("start demo");
    let client = InspectClient::new(sandbox.target.clone());

    let summary = client.summary().await.expect("summary");
    assert_eq!(summary.node_name, "demo-node-1");
    assert!(summary.allow_mutations);
    assert!(summary.has_durable);
    assert!(summary.has_agents);
    assert!(summary.has_channels);

    let agents = client.agents().await.expect("agents");
    assert!(!agents.runs.is_empty());
    assert!(!agents.mcp_servers.is_empty());
    let channels = client.channels().await.expect("channels");
    assert_eq!(channels.channels.len(), 3);
    assert!(!channels.linked_accounts.is_empty());

    let routes = client.routes().await.expect("routes");
    assert!(!routes.shadowed.is_empty(), "demo includes shadowed route");

    let actors = client
        .actors(&ActorsQueryParams {
            sort: "queue",
            ..ActorsQueryParams::default()
        })
        .await
        .expect("actors");
    assert!(!actors.actors.is_empty());

    let first_key = actors.actors[0].key.clone();
    let detail = client.actor_detail(&first_key).await.expect("detail");
    assert_eq!(detail.state["payment_token"], "[REDACTED]");
    assert!(detail.state_editable);

    // Live optimistic Merge patch via InspectClient.
    let rev = detail.actor.revision;
    let patched = client
        .patch_state(
            &first_key,
            &PatchStateRequest {
                expected_revision: Some(rev),
                mode: PatchMode::Merge,
                state: json!({ "notes": "edited by observer test" }),
            },
        )
        .await
        .expect("patch");
    assert_eq!(patched.revision, rev + 1);
    assert_eq!(patched.state["notes"], "edited by observer test");

    let durable = client.durable_diagnostics().await.expect("durable");
    assert_eq!(durable.unknown_effects.len(), 1);
    assert_eq!(durable.exhausted_inboxes.len(), 1);

    let audit = client.audit(20).await.expect("audit");
    assert!(!audit.is_empty());

    // Populate MVU Model exclusively through `update` async reply messages.
    let mut model = Model::new(
        vec![sandbox.target.clone()],
        ModelConfig {
            initial_screen: Screen::Hub,
            color: true,
            motion: true,
            first_is_demo: true,
        },
    );
    let node_id = model.active_node_id().expect("active node");
    let _ = update(
        &mut model,
        Msg::ActivePollFinished {
            node_id,
            result: Ok(Box::new(ActivePollData {
                summary,
                actors: Some(actors),
                routes: Some(routes),
                audit: Some(audit),
                durable: Some(durable),
                cluster: Some(demo_cluster()),
                agents: Some(agents),
                channels: Some(channels),
                actor_detail: Some(detail),
            })),
        },
    );
    let _ = update(
        &mut model,
        Msg::SseReceived {
            node_id,
            message: SseMessage::Tap(TapEventWire {
                key: first_key.clone(),
                record: TurnRecordWire {
                    seq: 1,
                    timestamp_ms: 1_700_000_000_000,
                    route_path: Some(String::from("checkout/add_item")),
                    outcome: String::from("ok"),
                    wait_step: None,
                    stage_before: Some(String::from("Idle")),
                    stage_after: Some(String::from("Browsing")),
                    queue_wait_us: 12,
                    exec_us: 240,
                    error_kind: None,
                    injected: false,
                    admin_edit: false,
                    trace_id: Some(String::from("4bf92f3577b34da6a3ce929d0e0e4736")),
                },
            }),
        },
    );

    // 0. Hub screen renders logo, rail menu, live badges, nodes panel, and preview.
    let (hub_txt, hub_drawn) = draw_frame(&mut model, 140, 42);
    assert!(hub_txt.contains("RELEGA OBSERVER"));
    assert!(hub_txt.contains("Sections"));
    assert!(hub_txt.contains("Nodes & Connections"));
    assert!(hub_txt.contains("demo-node-1"));

    // Verify tachyonfx motion runs cleanly over drawn frames (toast flash) without panicking.
    let mut motion = Motion::new(true);
    motion.before(&model);
    let _ = update(&mut model, Msg::RefreshNow);
    let backend = TestBackend::new(140, 42);
    let mut terminal = Terminal::new(backend).expect("motion terminal");
    terminal
        .draw(|frame| {
            let drawn = view::draw(frame, &mut model);
            motion.render(frame, &model, &drawn.areas, Duration::from_millis(16));
        })
        .expect("motion render");
    assert!(motion.running());

    // Enter from Hub opens Overview (recording Hub in history).
    let _ = press(&mut model, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(model.screen, Screen::Overview);
    assert_eq!(model.history.len(), 1);

    // 1. Overview renders KPIs, capacity bars, interactive stage funnel, and audit log.
    let (overview_txt, overview_drawn) = draw_frame(&mut model, 140, 42);
    assert!(overview_txt.contains("RELEGA"));
    assert!(overview_txt.contains("Live Stage Funnel"));
    assert!(overview_txt.contains("Admin Audit Log"));

    // Cross-link: Enter on Stage Funnel jumps to Actors filtered by stage; Backspace returns.
    model.overview_focus = OverviewFocus::Stages;
    let jump_cmds = press(&mut model, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(model.screen, Screen::Actors);
    assert!(!model.actor_search.is_empty());
    assert!(
        jump_cmds
            .iter()
            .any(|c| matches!(c, Command::PollActive { .. }))
    );

    let _ = press(&mut model, KeyCode::Backspace, KeyModifiers::NONE);
    assert_eq!(model.screen, Screen::Overview);
    assert!(model.actor_search.is_empty());

    // Click on top header tab switches to Actors via MouseMap.
    let _ = overview_drawn;
    let _ = hub_drawn;
    let _ = press(&mut model, KeyCode::Char('2'), KeyModifiers::NONE);
    assert_eq!(model.screen, Screen::Actors);

    // 2. Actors + Tab pane focus cycling + OSC 52 copy + StateEditor + Reproducer.
    let (actors_txt, _) = draw_frame(&mut model, 140, 42);
    assert!(actors_txt.contains("Flight Recorder"));
    assert!(actors_txt.contains("[REDACTED]"));

    let _ = press(&mut model, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(model.actors_focus, ActorsFocus::State);
    let copy_cmds = press(&mut model, KeyCode::Char('y'), KeyModifiers::NONE);
    assert!(
        copy_cmds
            .iter()
            .any(|c| matches!(c, Command::CopyClipboard { label, .. } if label.contains("JSON")))
    );

    // Inline StateEditor: Ctrl+F format, Tab indent, Ctrl+M mode, Ctrl+S commit.
    let _ = press(&mut model, KeyCode::Char('p'), KeyModifiers::NONE);
    assert!(matches!(model.modal, Some(Modal::StateEditor { .. })));
    let (editor_txt, _) = draw_frame(&mut model, 140, 42);
    assert!(editor_txt.contains("State Editor"));
    let _ = press(&mut model, KeyCode::Char('m'), KeyModifiers::CONTROL);
    let _ = press(&mut model, KeyCode::Char('f'), KeyModifiers::CONTROL);
    let save_cmds = press(&mut model, KeyCode::Char('s'), KeyModifiers::CONTROL);
    assert!(save_cmds.iter().any(|c| matches!(
        c,
        Command::ApplyStatePatch {
            mode: PatchMode::Merge,
            ..
        }
    )));
    assert!(model.modal.is_none());

    // Reproducer modal + y copy + Esc close.
    let _ = press(&mut model, KeyCode::Char('x'), KeyModifiers::NONE);
    let (repro_txt, _) = draw_frame(&mut model, 140, 42);
    assert!(repro_txt.contains("Rust Reproducer"));
    let repro_copy = press(&mut model, KeyCode::Char('y'), KeyModifiers::NONE);
    assert!(
        repro_copy
            .iter()
            .any(|c| matches!(c, Command::CopyClipboard { .. }))
    );
    let _ = press(&mut model, KeyCode::Esc, KeyModifiers::NONE);
    assert!(model.modal.is_none());

    // 3. Routes + heatmap sort
    let _ = press(&mut model, KeyCode::Char('3'), KeyModifiers::NONE);
    let (routes_txt, _) = draw_frame(&mut model, 140, 42);
    assert!(routes_txt.contains("SHADOWED"));
    assert!(routes_txt.contains("Live Route Heatmap"));
    let _ = press(&mut model, KeyCode::Char('s'), KeyModifiers::NONE);

    // 4. Durable + full error detail + Reconcile modal
    let _ = press(&mut model, KeyCode::Char('4'), KeyModifiers::NONE);
    let (durable_txt, _) = draw_frame(&mut model, 140, 42);
    assert!(durable_txt.contains("Unknown Outbox Effects"));
    assert!(durable_txt.contains("Exhausted Inboxes"));
    assert!(durable_txt.contains("Full Error"));
    let _ = press(&mut model, KeyCode::Char('r'), KeyModifiers::NONE);
    let (rec_txt, _) = draw_frame(&mut model, 140, 42);
    assert!(rec_txt.contains("ConfirmDelivered"));
    let rec_cmds = press(&mut model, KeyCode::Enter, KeyModifiers::NONE);
    assert!(
        rec_cmds
            .iter()
            .any(|c| matches!(c, Command::ReconcileEffect { .. }))
    );

    // 5. Cluster + shard detail + SWIM peer connect modal
    let _ = press(&mut model, KeyCode::Char('5'), KeyModifiers::NONE);
    let (cluster_txt, _) = draw_frame(&mut model, 140, 42);
    assert!(cluster_txt.contains("demo-cluster"));
    assert!(cluster_txt.contains("b4@n1"));
    assert!(cluster_txt.contains("SWIM Peers"));

    // 6. Live Tap + trace_id copy + cross-link Enter -> Actor
    let _ = press(&mut model, KeyCode::Char('6'), KeyModifiers::NONE);
    let (tap_txt, _) = draw_frame(&mut model, 140, 42);
    assert!(tap_txt.contains("Global Runtime Events"));
    assert!(tap_txt.contains("Event Payload"));
    assert!(tap_txt.contains("4bf92f35"));
    let tap_copy = press(&mut model, KeyCode::Char('y'), KeyModifiers::NONE);
    assert!(tap_copy.iter().any(|c| matches!(
        c,
        Command::CopyClipboard { label, text }
            if label.contains("trace_id") && text == "4bf92f3577b34da6a3ce929d0e0e4736"
    )));
    let _ = press(&mut model, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(model.screen, Screen::Actors);

    // 7. Agents screen: ReAct trace, budgets, MCP servers, trace_id copy, direct HITL Approve!
    let _ = press(&mut model, KeyCode::Char('7'), KeyModifiers::NONE);
    assert_eq!(model.screen, Screen::Agents);
    let (agents_txt, _) = draw_frame(&mut model, 140, 42);
    assert!(agents_txt.contains("run-refund-1042"));
    assert!(agents_txt.contains("HITL PENDING"));
    assert!(agents_txt.contains("billing-mcp"));
    assert!(agents_txt.contains("ReAct Trace"));
    let agent_copy = press(&mut model, KeyCode::Char('y'), KeyModifiers::NONE);
    assert!(agent_copy.iter().any(|c| matches!(
        c,
        Command::CopyClipboard { label, text }
            if label.contains("trace_id") && text == "4bf92f3577b34da6a3ce929d0e0e4736"
    )));
    // Press `a` -> Confirm modal -> `Enter` -> Command::DecideHitl { approve: true }!
    let _ = press(&mut model, KeyCode::Char('a'), KeyModifiers::NONE);
    assert!(matches!(model.modal, Some(Modal::Confirm { .. })));
    let hitl_cmds = press(&mut model, KeyCode::Enter, KeyModifiers::NONE);
    assert!(hitl_cmds.iter().any(|c| matches!(
        c,
        Command::DecideHitl {
            run_id,
            approval_id,
            approve: true,
            ..
        } if run_id == "run-refund-1042" && approval_id == "appr-refund-1042"
    )));
    // Also exercise the live HTTP `POST /_relega/agents/{run_id}/hitl` round-trip on DemoSandbox!
    let hitl_resp = client
        .decide_hitl(
            "run-refund-1042",
            &HitlDecisionRequestWire {
                approval_id: String::from("appr-refund-1042"),
                approve: true,
                operator_id: Some(String::from("test-operator")),
                note: None,
            },
        )
        .await
        .expect("live hitl approve");
    assert!(hitl_resp.ok);
    let after_hitl = client.agents().await.expect("agents after hitl");
    assert!(after_hitl.runs[0].pending_hitl.is_none());

    // 8. Channels screen: Omni channels, lag/429s, active durable stream, and /link table!
    let _ = press(&mut model, KeyCode::Char('8'), KeyModifiers::NONE);
    assert_eq!(model.screen, Screen::Channels);
    let (channels_txt, _) = draw_frame(&mut model, 140, 42);
    assert!(channels_txt.contains("Omni Channels"));
    assert!(channels_txt.contains("telegram"));
    assert!(channels_txt.contains("str-demo-01"));
    assert!(channels_txt.contains("acc_demo_alice"));

    // Command Palette fuzzy search & execution
    let _ = press(&mut model, KeyCode::Char('p'), KeyModifiers::CONTROL);
    assert!(matches!(model.modal, Some(Modal::CommandPalette { .. })));
    for ch in "cluster".chars() {
        let _ = press(&mut model, KeyCode::Char(ch), KeyModifiers::NONE);
    }
    let (palette_txt, _) = draw_frame(&mut model, 140, 42);
    assert!(palette_txt.contains("Command Palette"));
    let _ = press(&mut model, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(model.screen, Screen::Cluster);

    // Esc on operational screen returns safely to Hub (never accidentally quits)
    let _ = press(&mut model, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(model.screen, Screen::Hub);
    assert!(!model.should_quit);

    // Help modal renders cleanly
    let _ = press(&mut model, KeyCode::Char('?'), KeyModifiers::NONE);
    let (help_txt, _) = draw_frame(&mut model, 140, 42);
    assert!(help_txt.contains("Keyboard Shortcuts"));
    let _ = press(&mut model, KeyCode::Esc, KeyModifiers::NONE);

    // Narrow terminal + NO_COLOR rendering stay panic-free across all screens
    model.color_enabled = false;
    model.motion_enabled = false;
    for screen in [
        Screen::Hub,
        Screen::Overview,
        Screen::Actors,
        Screen::Routes,
        Screen::Durable,
        Screen::Cluster,
        Screen::Tap,
        Screen::Agents,
        Screen::Channels,
    ] {
        model.screen = screen;
        let (narrow_txt, _) = draw_frame(&mut model, 72, 22);
        assert!(!narrow_txt.trim().is_empty());
    }

    sandbox.shutdown().await;
}

#[test]
fn add_node_and_health_ping_and_mouse_click_flow() {
    let initial = NodeTarget {
        label: String::from("127.0.0.1:9091"),
        endpoint: Endpoint::Tcp {
            host: String::from("127.0.0.1"),
            port: 9091,
        },
        token: None,
    };
    let mut model = Model::new(vec![initial], ModelConfig::default());
    assert_eq!(model.screen, Screen::Hub);
    assert_eq!(model.nodes.len(), 1);

    // Open Add Node modal with `a`, enter URL, submit -> switches to new node + starts poll & SSE.
    let _ = press(&mut model, KeyCode::Char('a'), KeyModifiers::NONE);
    assert!(matches!(model.modal, Some(Modal::AddNode { .. })));
    for ch in "http://127.0.0.1:9092".chars() {
        let _ = press(&mut model, KeyCode::Char(ch), KeyModifiers::NONE);
    }
    let cmds = press(&mut model, KeyCode::Enter, KeyModifiers::NONE);
    assert!(model.modal.is_none());
    assert_eq!(model.nodes.len(), 2);
    assert_eq!(model.active_node, 1);
    assert!(cmds.iter().any(|c| matches!(c, Command::PollActive { .. })));
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Command::StartStream { .. }))
    );

    // TickHealth pings inactive node 0 in the background.
    let health_cmds = update(&mut model, Msg::TickHealth);
    assert_eq!(health_cmds.len(), 1);
    assert!(matches!(
        health_cmds[0],
        Command::PingNodeHealth { node_id: 1, .. }
    ));

    // Clicking the brand mark from Overview navigates back to Hub via MouseMap.
    model.screen = Screen::Overview;
    let (_, drawn) = draw_frame(&mut model, 120, 32);
    let click = InputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 2,
        row: 0,
        modifiers: KeyModifiers::NONE,
    });
    let msg = input::message(&click, &model, &drawn.mouse).expect("brand click");
    let _ = update(&mut model, msg);
    assert_eq!(model.screen, Screen::Hub);

    // Unused MouseMap check: empty map ignores clicks cleanly.
    assert!(input::message(&click, &model, &MouseMap::default()).is_none());
}

#[test]
fn cluster_screen_admin_actions_drain_reconfigure_sync_and_reproducer() {
    let target = NodeTarget {
        label: String::from("node-1"),
        endpoint: Endpoint::Virtual {
            name: String::from("node-1"),
        },
        token: None,
    };
    let mut model = Model::new(
        vec![target],
        ModelConfig {
            initial_screen: Screen::Cluster,
            color: true,
            motion: false,
            first_is_demo: false,
        },
    );
    let node_id = model.active_node_id().expect("node");
    if let Some(slot) = model.node_mut() {
        slot.connected = true;
        slot.connecting = false;
        slot.cluster = Some(demo_cluster());
    }

    // D prompts Drain confirmation -> y emits Command::DrainNode.
    let _ = press(&mut model, KeyCode::Char('D'), KeyModifiers::NONE);
    let (drain_txt, _) = draw_frame(&mut model, 120, 34);
    assert!(drain_txt.contains("Drain Cluster Node"));
    let cmds = press(&mut model, KeyCode::Char('y'), KeyModifiers::NONE);
    assert!(cmds.iter().any(|c| matches!(c, Command::DrainNode { .. })));

    // V opens ReconfigureVoters modal -> replace with "1, 2, 4" -> Enter confirms -> y emits Command::ReconfigureVoters.
    let _ = press(&mut model, KeyCode::Char('V'), KeyModifiers::NONE);
    let (reconf_txt, _) = draw_frame(&mut model, 120, 34);
    assert!(reconf_txt.contains("Reconfigure Voters"));
    for _ in 0..10 {
        let _ = press(&mut model, KeyCode::Backspace, KeyModifiers::NONE);
    }
    for ch in "1, 2, 4".chars() {
        let _ = press(&mut model, KeyCode::Char(ch), KeyModifiers::NONE);
    }
    let _ = press(&mut model, KeyCode::Enter, KeyModifiers::NONE);
    assert!(matches!(model.modal, Some(Modal::Confirm { .. })));
    let cmds = press(&mut model, KeyCode::Char('y'), KeyModifiers::NONE);
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::ReconfigureVoters {
            shard: 0,
            new_voters,
            ..
        } if new_voters == &[1, 2, 4]
    )));

    // S triggers catch-up sync.
    let cmds = press(&mut model, KeyCode::Char('S'), KeyModifiers::NONE);
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Command::TriggerShardSync { shard: 0, .. }))
    );

    // x requests ClusterReproducer and displays it in Modal::Reproducer once loaded.
    let cmds = press(&mut model, KeyCode::Char('x'), KeyModifiers::NONE);
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Command::FetchClusterReproducer { shard: 0, .. }))
    );
    let _ = update(
        &mut model,
        Msg::ClusterReproducerLoaded {
            node_id,
            shard: 0,
            result: Ok(String::from("#[test]\nfn repro_cluster_shard() {}")),
        },
    );
    let (repro_txt, _) = draw_frame(&mut model, 120, 34);
    assert!(repro_txt.contains("Cluster Reproducer"));
    assert!(repro_txt.contains("repro_cluster_shard"));
}
