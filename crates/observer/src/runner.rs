//! Async Tokio MVU runner connecting [`Model`], [`crate::input`],
//! [`crate::update`], [`crate::view`], [`Motion`], background [`InspectClient`]
//! tasks, SSE streams, live `DemoSandbox` lifecycle, and external `$EDITOR`.

use std::env;
use std::fs;
use std::io;
use std::process::Command as ProcessCommand;
use std::time::{Duration, Instant};

use ratatui::DefaultTerminal;
use ratatui::crossterm::event;
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use relega_inspect_wire::wire::{
    AgentForkRequestWire, CompactShardRequest, HitlDecisionRequestWire, InjectEventRequest,
    PatchStateRequest, ReconcileEffectRequest, ReconfigureVotersRequest, TriggerSyncRequest,
};
use serde_json::Value;
use tempfile::Builder;
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, yield_now};

use crate::client::{ActorsQueryParams, InspectClient, NodeTarget};
use crate::demo::DemoSandbox;
use crate::event::InputEvent;
use crate::input;
use crate::kit::{MouseGuard, copy_osc52};
use crate::model::{Model, ModelConfig};
use crate::motion::Motion;
use crate::mouse::MouseMap;
use crate::msg::{ActivePollData, Command, Msg};
use crate::update::update;
use crate::view;

/// Frame pacing while `tachyonfx` transitions are active (~60fps) vs idle polling.
const FRAME_POLL: Duration = Duration::from_millis(14);
const IDLE_POLL: Duration = Duration::from_millis(32);
const MIN_HEALTH_INTERVAL: Duration = Duration::from_secs(2);

/// Options controlling how [`run_tui`] starts and renders.
#[derive(Clone, Debug)]
pub struct RunOptions {
    /// Initial model configuration (screen, color, motion, demo flag).
    pub config: ModelConfig,
    /// Active-node refresh cadence.
    pub refresh_interval: Duration,
}

struct RuntimeHandles {
    msg_tx: mpsc::Sender<Msg>,
    demo_tx: mpsc::Sender<DemoSandbox>,
    sse_task: Option<JoinHandle<()>>,
    demo_sandbox: Option<DemoSandbox>,
}

/// Run the async MVU observer loop until the user quits (`q` / `Ctrl+C`).
#[expect(
    clippy::too_many_lines,
    reason = "single top-level MVU event loop wiring terminal frames, mouse, motion, timers, and background commands"
)]
pub async fn run_tui(
    targets: Vec<NodeTarget>,
    initial_demo: Option<DemoSandbox>,
    options: RunOptions,
) -> io::Result<()> {
    let mut model = Model::new(targets, options.config);
    let mut motion = Motion::new(model.motion_enabled);
    let mut mouse = MouseMap::default();

    let (msg_tx, mut msg_rx) = mpsc::channel::<Msg>(512);
    let (demo_tx, mut demo_rx) = mpsc::channel::<DemoSandbox>(4);

    let mut handles = RuntimeHandles {
        msg_tx,
        demo_tx,
        sse_task: None,
        demo_sandbox: initial_demo,
    };

    let mut terminal = ratatui::init();
    let mut mouse_guard = MouseGuard::enter()?;

    // Kick off initial active poll, SSE stream, and inactive health pings.
    if let Some(node) = model.node() {
        let initial_cmds = vec![
            Command::PollActive {
                node_id: node.id,
                target: node.target.clone(),
                actors_query: model.actors_query(),
                selected_actor: model.selected_actor_key(),
            },
            Command::StartStream {
                node_id: node.id,
                target: node.target.clone(),
                actor_key: None,
            },
        ];
        model.active_poll_in_flight = true;
        for cmd in initial_cmds {
            execute_command(cmd, &mut handles, &mut terminal, &mut mouse_guard).await;
        }
    }
    if model.nodes.len() > 1 {
        let health_cmds = update(&mut model, Msg::TickHealth);
        for cmd in health_cmds {
            execute_command(cmd, &mut handles, &mut terminal, &mut mouse_guard).await;
        }
    }

    let health_interval = options.refresh_interval.max(MIN_HEALTH_INTERVAL);
    let mut next_poll = Instant::now() + options.refresh_interval;
    let mut next_health = Instant::now() + health_interval;
    let mut last_frame = Instant::now();
    let mut redraw = true;

    let result = loop {
        // 1. Capture any newly spawned DemoSandbox handle for clean teardown.
        while let Ok(sandbox) = demo_rx.try_recv() {
            if let Some(prev) = handles.demo_sandbox.replace(sandbox) {
                prev.shutdown().await;
            }
        }

        // 2. Drain all completed async messages into pure `update`.
        let mut pending_cmds: Vec<Command> = Vec::new();
        while let Ok(msg) = msg_rx.try_recv() {
            motion.before(&model);
            pending_cmds.extend(update(&mut model, msg));
            redraw = true;
        }

        // 3. Periodic poll & inactive-node health ping ticks.
        let now = Instant::now();
        if now >= next_poll {
            motion.before(&model);
            pending_cmds.extend(update(&mut model, Msg::TickPoll));
            next_poll = now + options.refresh_interval;
        }
        if now >= next_health {
            pending_cmds.extend(update(&mut model, Msg::TickHealth));
            next_health = now + health_interval;
        }

        // 4. Execute any commands scheduled by async replies or ticks.
        let mut should_break = false;
        for cmd in pending_cmds.drain(..) {
            if matches!(cmd, Command::Quit) {
                should_break = true;
                break;
            }
            execute_command(cmd, &mut handles, &mut terminal, &mut mouse_guard).await;
        }
        if should_break || model.should_quit {
            break Ok(());
        }

        motion.sync_enabled(model.motion_enabled);

        // 5. Render frame + active `tachyonfx` transitions.
        if redraw || motion.running() {
            let draw_now = Instant::now();
            let elapsed = draw_now.saturating_duration_since(last_frame);
            last_frame = draw_now;
            if let Err(err) = terminal.draw(|frame| {
                let drawn = view::draw(frame, &mut model);
                motion.render(frame, &model, &drawn.areas, elapsed);
                mouse = drawn.mouse;
            }) {
                break Err(err);
            }
            redraw = false;
        }

        // 6. Poll terminal input with 60fps pacing during animations.
        let wait = if motion.running() {
            FRAME_POLL
        } else {
            IDLE_POLL
        };
        if event::poll(wait)? {
            let mut first = true;
            while first || event::poll(Duration::ZERO)? {
                first = false;
                let ev = event::read()?;
                if let Ok(input_ev) = InputEvent::try_from(&ev)
                    && let Some(msg) = input::message(&input_ev, &model, &mouse)
                {
                    motion.before(&model);
                    let cmds = update(&mut model, msg);
                    redraw = true;
                    for cmd in cmds {
                        if matches!(cmd, Command::Quit) {
                            should_break = true;
                            break;
                        }
                        execute_command(cmd, &mut handles, &mut terminal, &mut mouse_guard).await;
                    }
                    if should_break || model.should_quit {
                        break;
                    }
                }
            }
        }

        if should_break || model.should_quit {
            break Ok(());
        }
        yield_now().await;
    };

    if let Some(task) = handles.sse_task.take() {
        task.abort();
    }
    if let Some(sandbox) = handles.demo_sandbox.take() {
        sandbox.shutdown().await;
    }
    let _ = mouse_guard.restore();
    ratatui::restore();
    result
}

#[expect(
    clippy::too_many_lines,
    reason = "single command executor dispatching each MVU Command to its async Tokio task"
)]
async fn execute_command(
    cmd: Command,
    handles: &mut RuntimeHandles,
    terminal: &mut DefaultTerminal,
    mouse_guard: &mut MouseGuard,
) {
    let tx = handles.msg_tx.clone();
    match cmd {
        Command::Quit => {}
        Command::PollActive {
            node_id,
            target,
            actors_query,
            selected_actor,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let result = poll_node_snapshot(&client, &actors_query, selected_actor.as_deref())
                    .await
                    .map(Box::new);
                let _ = tx.send(Msg::ActivePollFinished { node_id, result }).await;
            });
        }
        Command::PingNodeHealth { node_id, target } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let result = client
                    .summary()
                    .await
                    .map(Box::new)
                    .map_err(|e| e.to_string());
                let _ = tx.send(Msg::HealthPingFinished { node_id, result }).await;
            });
        }
        Command::FetchActorDetail {
            node_id,
            target,
            key,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let result = client
                    .actor_detail(&key)
                    .await
                    .map(Box::new)
                    .map_err(|e| e.to_string());
                let _ = tx
                    .send(Msg::ActorDetailLoaded {
                        node_id,
                        key,
                        result,
                    })
                    .await;
            });
        }
        Command::ApplyStatePatch {
            node_id,
            target,
            key,
            expected_revision,
            mode,
            state,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let req = PatchStateRequest {
                    expected_revision,
                    mode,
                    state,
                };
                let result = client
                    .patch_state(&key, &req)
                    .await
                    .map(|resp| format!("Updated `{}` → rev {}", resp.key, resp.revision))
                    .map_err(|e| e.to_string());
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: Some(key),
                    })
                    .await;
            });
        }
        Command::OpenExternalEditor {
            node_id,
            key,
            revision,
            initial_json,
        } => {
            let _ = mouse_guard.restore();
            let edited = run_external_editor(&initial_json);
            if let Ok(next_guard) = MouseGuard::enter() {
                *mouse_guard = next_guard;
            }
            let _ = terminal.clear();
            let _ = tx
                .send(Msg::ExternalEditorFinished {
                    node_id,
                    key,
                    revision,
                    result: edited,
                })
                .await;
        }
        Command::ResetState {
            node_id,
            target,
            key,
            expected_revision,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let result = client
                    .reset_state(&key, expected_revision)
                    .await
                    .map(|resp| format!("Reset `{}` → rev {}", resp.key, resp.revision))
                    .map_err(|e| e.to_string());
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: Some(key),
                    })
                    .await;
            });
        }
        Command::InjectEvent {
            node_id,
            target,
            key,
            event,
            high_priority,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let req = InjectEventRequest {
                    event,
                    priority: Some(if high_priority {
                        String::from("high")
                    } else {
                        String::from("normal")
                    }),
                };
                let result = client
                    .inject_event(&key, &req)
                    .await
                    .map(|resp| format!("Injected into `{}` → {}", resp.key, resp.outcome))
                    .map_err(|e| e.to_string());
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: Some(key),
                    })
                    .await;
            });
        }
        Command::EvictActor {
            node_id,
            target,
            key,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let result = client
                    .evict(&key)
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|resp| {
                        if resp.ok {
                            Ok(resp.detail)
                        } else {
                            Err(resp.detail)
                        }
                    });
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: true,
                        refetch_key: None,
                    })
                    .await;
            });
        }
        Command::UnquarantineActor {
            node_id,
            target,
            key,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let result = client
                    .unquarantine(&key)
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|resp| {
                        if resp.ok {
                            Ok(resp.detail)
                        } else {
                            Err(resp.detail)
                        }
                    });
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: Some(key),
                    })
                    .await;
            });
        }
        Command::CancelWait {
            node_id,
            target,
            key,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let result = client
                    .cancel_wait(&key)
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|resp| {
                        if resp.ok {
                            Ok(resp.detail)
                        } else {
                            Err(resp.detail)
                        }
                    });
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: Some(key),
                    })
                    .await;
            });
        }
        Command::ReconcileEffect {
            node_id,
            target,
            effect,
            action,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let req = ReconcileEffectRequest {
                    address: effect.id.address,
                    seq: effect.id.seq,
                    index: effect.id.index,
                    action,
                };
                let result = client
                    .durable_reconcile(&req)
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|resp| {
                        if resp.ok {
                            Ok(resp.detail)
                        } else {
                            Err(resp.detail)
                        }
                    });
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: None,
                    })
                    .await;
            });
        }
        Command::RetryDurableHead {
            node_id,
            target,
            address,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let result = client
                    .durable_retry_head(&address)
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|resp| {
                        if resp.ok {
                            Ok(resp.detail)
                        } else {
                            Err(resp.detail)
                        }
                    });
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: None,
                    })
                    .await;
            });
        }
        Command::CompactShard {
            node_id,
            target,
            shard,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let req = CompactShardRequest {
                    shard,
                    up_to_slot: None,
                };
                let result = client
                    .cluster_compact(&req)
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|resp| {
                        if resp.ok {
                            Ok(resp.detail)
                        } else {
                            Err(resp.detail)
                        }
                    });
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: None,
                    })
                    .await;
            });
        }
        Command::DrainNode { node_id, target } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let result = client
                    .cluster_drain()
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|resp| {
                        if resp.ok {
                            Ok(resp.detail)
                        } else {
                            Err(resp.detail)
                        }
                    });
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: None,
                    })
                    .await;
            });
        }
        Command::UndrainNode { node_id, target } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let result = client
                    .cluster_undrain()
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|resp| {
                        if resp.ok {
                            Ok(resp.detail)
                        } else {
                            Err(resp.detail)
                        }
                    });
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: None,
                    })
                    .await;
            });
        }
        Command::ReconfigureVoters {
            node_id,
            target,
            shard,
            new_voters,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let req = ReconfigureVotersRequest { shard, new_voters };
                let result = client
                    .cluster_reconfigure(&req)
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|resp| {
                        if resp.ok {
                            Ok(resp.detail)
                        } else {
                            Err(resp.detail)
                        }
                    });
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: None,
                    })
                    .await;
            });
        }
        Command::TriggerShardSync {
            node_id,
            target,
            shard,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let req = TriggerSyncRequest { shard };
                let result = client
                    .cluster_sync(&req)
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|resp| {
                        if resp.ok {
                            Ok(resp.detail)
                        } else {
                            Err(resp.detail)
                        }
                    });
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: None,
                    })
                    .await;
            });
        }
        Command::FetchClusterReproducer {
            node_id,
            target,
            shard,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let result = client
                    .cluster_reproducer(Some(shard))
                    .await
                    .map_err(|e| e.to_string());
                let _ = tx
                    .send(Msg::ClusterReproducerLoaded {
                        node_id,
                        shard,
                        result,
                    })
                    .await;
            });
        }
        Command::StartStream {
            node_id,
            target,
            actor_key,
        } => {
            if let Some(prev) = handles.sse_task.take() {
                prev.abort();
            }
            let path = match actor_key {
                Some(k) => format!("/_relega/actors/{k}/tap?ttl_secs=300&max_events=500"),
                None => String::from("/_relega/events"),
            };
            let client = InspectClient::new(target);
            let (sse_tx, mut sse_rx) = mpsc::channel(256);
            let reader = client.spawn_sse(path, sse_tx);
            let forwarder = tokio::spawn(async move {
                while let Some(message) = sse_rx.recv().await {
                    if tx
                        .send(Msg::SseReceived { node_id, message })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                reader.abort();
            });
            handles.sse_task = Some(forwarder);
        }
        Command::StopStream => {
            if let Some(prev) = handles.sse_task.take() {
                prev.abort();
            }
        }
        Command::StartDemo => {
            let demo_tx = handles.demo_tx.clone();
            tokio::spawn(async move {
                match DemoSandbox::start().await {
                    Ok(sandbox) => {
                        let target = sandbox.target.clone();
                        if demo_tx.send(sandbox).await.is_ok() {
                            let _ = tx.send(Msg::DemoStarted(Ok(target))).await;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Msg::DemoStarted(Err(err))).await;
                    }
                }
            });
        }
        Command::StopDemo => {
            if let Some(sandbox) = handles.demo_sandbox.take() {
                tokio::spawn(async move {
                    sandbox.shutdown().await;
                    let _ = tx.send(Msg::DemoStopped).await;
                });
            } else {
                let _ = tx.send(Msg::DemoStopped).await;
            }
        }
        Command::CopyClipboard { label, text } => {
            let result = copy_osc52(&text).map(|()| label).map_err(|e| e.to_string());
            let _ = tx.send(Msg::ClipboardResult(result)).await;
        }
        Command::DecideHitl {
            node_id,
            target,
            run_id,
            approval_id,
            approve,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let req = HitlDecisionRequestWire {
                    approval_id,
                    approve,
                    operator_id: Some(String::from("relega-observer")),
                    note: None,
                };
                let result = client
                    .decide_hitl(&run_id, &req)
                    .await
                    .map(|resp| resp.detail)
                    .map_err(|e| e.to_string());
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: None,
                    })
                    .await;
            });
        }
        Command::ForkAgentRun {
            node_id,
            target,
            run_id,
            up_to_step,
        } => {
            tokio::spawn(async move {
                let client = InspectClient::new(target);
                let req = AgentForkRequestWire {
                    up_to_step: up_to_step as usize,
                    new_run_id: None,
                    replace_prompt: None,
                    replace_tool_output: None,
                    operator_id: Some(String::from("relega-observer")),
                };
                let result = client
                    .fork_agent_run(&run_id, &req)
                    .await
                    .map(|resp| resp.detail)
                    .map_err(|e| e.to_string());
                let _ = tx
                    .send(Msg::MutationFinished {
                        node_id,
                        result,
                        clear_detail: false,
                        refetch_key: None,
                    })
                    .await;
            });
        }
    }
}

async fn poll_node_snapshot(
    client: &InspectClient,
    actors_query: &ActorsQueryParams,
    selected_actor: Option<&str>,
) -> Result<ActivePollData, String> {
    let summary = client.summary().await.map_err(|e| e.to_string())?;
    let has_durable = summary.has_durable;
    let has_cluster = summary.has_cluster;
    let has_agents = summary.has_agents;
    let has_channels = summary.has_channels;

    let (actors_res, routes_res, audit_res) = tokio::join!(
        client.actors(actors_query),
        client.routes(),
        client.audit(50)
    );

    let durable = if has_durable {
        client.durable_diagnostics().await.ok()
    } else {
        None
    };
    let cluster = if has_cluster {
        client.cluster_topology().await.ok()
    } else {
        None
    };
    let agents = if has_agents {
        client.agents().await.ok()
    } else {
        None
    };
    let channels = if has_channels {
        client.channels().await.ok()
    } else {
        None
    };

    let actors = actors_res.ok();
    let detail_key = selected_actor.or_else(|| {
        actors
            .as_ref()
            .and_then(|list| list.actors.first())
            .map(|row| row.key.as_str())
    });
    let actor_detail = if let Some(key) = detail_key {
        client.actor_detail(key).await.ok()
    } else {
        None
    };

    Ok(ActivePollData {
        summary,
        actors,
        routes: routes_res.ok(),
        audit: audit_res.ok(),
        durable,
        cluster,
        agents,
        channels,
        actor_detail,
    })
}

fn run_external_editor(initial_json: &str) -> Result<Option<Value>, String> {
    let tmp = Builder::new()
        .prefix("relega-actor-state-")
        .suffix(".json")
        .tempfile()
        .map_err(|e| format!("failed to create temp file: {e}"))?;
    fs::write(tmp.path(), initial_json).map_err(|e| format!("failed to write temp file: {e}"))?;

    let editor = env::var("VISUAL")
        .or_else(|_| env::var("EDITOR"))
        .unwrap_or_else(|_| String::from("vi"));

    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen);

    let status = ProcessCommand::new(&editor).arg(tmp.path()).status();

    let _ = execute!(io::stdout(), EnterAlternateScreen);
    let _ = enable_raw_mode();

    let exit = status.map_err(|e| format!("failed to launch `{editor}`: {e}"))?;
    if !exit.success() {
        return Err(format!("`{editor}` exited with status {exit}"));
    }
    let updated =
        fs::read_to_string(tmp.path()).map_err(|e| format!("failed to read edited file: {e}"))?;
    if updated.trim() == initial_json.trim() {
        return Ok(None);
    }
    let parsed: Value =
        serde_json::from_str(&updated).map_err(|e| format!("edited JSON is invalid: {e}"))?;
    Ok(Some(parsed))
}
