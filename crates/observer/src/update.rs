//! Pure MVU state-transition function: [`update`] is the sole mutator of [`Model`]
//! and returns asynchronous [`Command`]s for [`crate::runner`] to execute.

#[cfg(all(feature = "native", unix))]
use std::path::PathBuf;

use relega_inspect_wire::wire::PatchMode;
use relega_inspect_wire::{
    IncidentExport, ReproducerGenerationError, generate_observer_rust_reproducer,
};
use relega_storage::{ReconcileAction, UnknownEffectInfo};
use serde_json::Value;

use crate::event::{KeyCode, KeyEvent, KeyModifiers};
use crate::kit::Tone;
use crate::model::{
    ActorFilterPreset, ActorsFocus, AddNodeField, AgentsFocus, ChannelsFocus, ClusterFocus, Cursor,
    DurableFocus, HubFocus, Modal, Model, NodeSlot, OverviewFocus, PaletteCommand, PendingAction,
    RoutesFocus, Screen, SearchTarget, TapFocus,
};
use crate::mouse::{ClickAction, ScrollPane};
use crate::msg::{ActivePollData, Command, Msg};
use crate::target::{Endpoint, NodeTarget};

/// Apply one [`Msg`] to `model`, returning zero or more [`Command`]s for the async runner.
#[expect(
    clippy::too_many_lines,
    reason = "single top-level MVU message dispatch table covering navigation, modals, and async replies"
)]
pub fn update(model: &mut Model, msg: Msg) -> Vec<Command> {
    let mut cmds = Vec::new();
    match msg {
        Msg::Quit => {
            model.should_quit = true;
            cmds.push(Command::Quit);
        }
        Msg::Resize => {}
        Msg::GoHub => {
            if model.screen != Screen::Hub {
                model.push_history();
                if let Some(idx) = model.screen.tab_index() {
                    model.hub_menu.select(idx);
                }
                model.screen = Screen::Hub;
            }
        }
        Msg::GoScreen(screen) => {
            navigate_to(model, screen, true, &mut cmds);
        }
        Msg::Back => go_back(model, &mut cmds),
        Msg::TabPane { back } => cycle_focus(model, back),
        Msg::PrevNode => {
            if model.nodes.len() > 1 {
                let next = (model.active_node + model.nodes.len() - 1) % model.nodes.len();
                switch_node(model, next, &mut cmds);
            }
        }
        Msg::NextNode => {
            if model.nodes.len() > 1 {
                let next = (model.active_node + 1) % model.nodes.len();
                switch_node(model, next, &mut cmds);
            }
        }
        Msg::SelectNode(idx) => {
            if idx < model.nodes.len() && idx != model.active_node {
                switch_node(model, idx, &mut cmds);
            }
        }
        Msg::RefreshNow => {
            model.active_poll_in_flight = false;
            schedule_active_poll(model, &mut cmds);
            model.set_toast("Refreshing active node…", Tone::Accent);
        }
        Msg::OpenPalette => {
            model.modal = Some(Modal::CommandPalette {
                query: String::new(),
                cursor: Cursor::default(),
            });
        }
        Msg::OpenHelp => {
            model.modal = Some(Modal::Help {
                scroll: Cursor::default(),
            });
        }
        Msg::OpenAddNode => {
            open_add_node_modal(model, String::new());
        }
        Msg::ToggleMotion => {
            if model.color_enabled {
                model.motion_enabled = !model.motion_enabled;
                model.set_toast(
                    if model.motion_enabled {
                        "Transitions enabled"
                    } else {
                        "Transitions disabled"
                    },
                    Tone::Accent,
                );
            } else {
                model.set_toast("Motion disabled under NO_COLOR mode", Tone::Warn);
            }
        }
        Msg::ToggleDemo => toggle_demo(model, &mut cmds),
        Msg::RemoveNode(node_id) => remove_node(model, node_id, &mut cmds),
        Msg::Move(code) => handle_move(model, code, &mut cmds),
        Msg::Enter => handle_enter(model, &mut cmds),
        Msg::Click(action) => handle_click(model, action, &mut cmds),
        Msg::Wheel { pane, rows } => handle_wheel(model, pane, rows),
        Msg::CopyCurrent => copy_current(model, &mut cmds),
        Msg::CycleActorSort => {
            model.actor_sort = model.actor_sort.next();
            model.set_toast(
                format!("Sort actors by {}", model.actor_sort.as_query()),
                Tone::Accent,
            );
            model.active_poll_in_flight = false;
            schedule_active_poll(model, &mut cmds);
        }
        Msg::CycleActorFilter => {
            model.actor_filter = model.actor_filter.next();
            model.actors_list = Cursor::default();
            model.set_toast(
                format!("Filter: {}", model.actor_filter.label()),
                Tone::Accent,
            );
            model.active_poll_in_flight = false;
            schedule_active_poll(model, &mut cmds);
        }
        Msg::OpenSearch => {
            let (target, buffer) = if model.screen == Screen::Tap {
                (SearchTarget::Tap, model.tap_filter.clone())
            } else {
                (SearchTarget::Actors, model.actor_search.clone())
            };
            model.modal = Some(Modal::Search { target, buffer });
        }
        Msg::OpenStateEditor => open_state_editor(model),
        Msg::OpenExternalEditor => open_external_editor(model, &mut cmds),
        Msg::OpenInjectEvent => {
            if let Some(key) = model.selected_actor_key() {
                model.modal = Some(Modal::InjectEvent {
                    key,
                    buffer: String::from("{}"),
                    high_priority: false,
                    validation_error: None,
                });
            } else {
                model.set_toast("Select an actor first to inject an event", Tone::Warn);
            }
        }
        Msg::TapSelectedActor => tap_selected_actor(model, &mut cmds),
        Msg::OpenReproducer => open_reproducer(model),
        Msg::PromptResetState => prompt_reset_state(model),
        Msg::PromptEvictActor => prompt_evict_actor(model),
        Msg::UnquarantineActor => unquarantine_actor(model, &mut cmds),
        Msg::CancelWait => cancel_wait(model, &mut cmds),
        Msg::CycleHeatmapSort => {
            model.heatmap_sort = model.heatmap_sort.next();
            model.set_toast(
                format!("Sort heatmap by {}", model.heatmap_sort.label()),
                Tone::Accent,
            );
        }
        Msg::OpenReconcile => open_reconcile(model),
        Msg::RetryExhaustedHead => retry_exhausted_head(model, &mut cmds),
        Msg::PromptCompactShard => prompt_compact_shard(model),
        Msg::PromptDrainToggle => prompt_drain_toggle(model),
        Msg::OpenReconfigureVoters => open_reconfigure_voters(model),
        Msg::TriggerShardSync => trigger_shard_sync(model, &mut cmds),
        Msg::OpenClusterReproducer => open_cluster_reproducer(model, &mut cmds),
        Msg::ConnectSwimPeer => connect_selected_peer(model, &mut cmds),
        Msg::ToggleTapPause => {
            model.tap_paused = !model.tap_paused;
            model.set_toast(
                if model.tap_paused {
                    "Live Tap paused"
                } else {
                    "Live Tap resumed"
                },
                Tone::Accent,
            );
        }
        Msg::SwitchGlobalEvents => {
            model.tap_target = None;
            model.stream_entries.clear();
            model.tap_events = Cursor::default();
            model.tap_follow = true;
            if let Some(node) = model.node() {
                cmds.push(Command::StartStream {
                    node_id: node.id,
                    target: node.target.clone(),
                    actor_key: None,
                });
            }
            model.set_toast("Subscribed to global /_relega/events", Tone::Accent);
        }
        Msg::ClearStream => {
            model.stream_entries.clear();
            model.tap_events = Cursor::default();
            model.tap_payload = Cursor::default();
            model.set_toast("Cleared stream buffer", Tone::Muted);
        }
        Msg::JumpTapEnd => {
            let len = model.filtered_stream().len();
            model.tap_follow = true;
            model.tap_events.jump_end(len);
        }
        Msg::PromptHitlApprove => prompt_hitl_decision(model, true),
        Msg::PromptHitlReject => prompt_hitl_decision(model, false),
        Msg::PromptForkAgentRun => prompt_fork_agent_run(model),
        Msg::ModalKey(key) => handle_modal_key(model, key, &mut cmds),
        Msg::CloseModal => {
            model.modal = None;
        }
        Msg::TickPoll => {
            if !model.active_poll_in_flight {
                schedule_active_poll(model, &mut cmds);
            }
        }
        Msg::TickHealth => {
            if !model.health_poll_in_flight && model.nodes.len() > 1 {
                let mut scheduled = false;
                for (idx, node) in model.nodes.iter().enumerate() {
                    if idx != model.active_node {
                        cmds.push(Command::PingNodeHealth {
                            node_id: node.id,
                            target: node.target.clone(),
                        });
                        scheduled = true;
                    }
                }
                model.health_poll_in_flight = scheduled;
            }
        }
        Msg::ActivePollFinished { node_id, result } => {
            handle_active_poll_finished(model, node_id, result, &mut cmds);
        }
        Msg::HealthPingFinished { node_id, result } => {
            model.health_poll_in_flight = false;
            if let Some(node) = model.node_by_id_mut(node_id) {
                node.connecting = false;
                match result {
                    Ok(summary) => {
                        node.connected = true;
                        node.last_error = None;
                        node.summary = Some(*summary);
                    }
                    Err(err) => {
                        node.connected = false;
                        node.last_error = Some(err);
                    }
                }
            }
        }
        Msg::ActorDetailLoaded {
            node_id,
            key,
            result,
        } => match result {
            Ok(detail) => {
                if let Some(node) = model.node_by_id_mut(node_id) {
                    node.actor_detail = Some(*detail);
                }
                if Some(node_id) == model.active_node_id() {
                    model.actors_state = Cursor::default();
                    model.actors_recorder = Cursor::default();
                    model.clamp_selections();
                }
            }
            Err(err) => {
                if Some(node_id) == model.active_node_id() {
                    model.set_toast(format!("Failed to load `{key}`: {err}"), Tone::Error);
                }
            }
        },
        Msg::MutationFinished {
            node_id,
            result,
            clear_detail,
            refetch_key,
        } => {
            if Some(node_id) == model.active_node_id() {
                match result {
                    Ok(msg) => {
                        model.set_toast(msg, Tone::Ok);
                        if clear_detail && let Some(node) = model.node_mut() {
                            node.actor_detail = None;
                        }
                        if let Some(key) = refetch_key
                            && let Some(node) = model.node()
                        {
                            cmds.push(Command::FetchActorDetail {
                                node_id: node.id,
                                target: node.target.clone(),
                                key,
                            });
                        }
                        model.active_poll_in_flight = false;
                        schedule_active_poll(model, &mut cmds);
                    }
                    Err(err) => model.set_toast(err, Tone::Error),
                }
            }
        }
        Msg::ExternalEditorFinished {
            node_id,
            key,
            revision,
            result,
        } => match result {
            Ok(Some(state)) => {
                if let Some(node) = model.node_by_id_mut(node_id) {
                    let target = node.target.clone();
                    cmds.push(Command::ApplyStatePatch {
                        node_id,
                        target,
                        key,
                        expected_revision: Some(revision),
                        mode: PatchMode::Replace,
                        state,
                    });
                }
            }
            Ok(None) => model.set_toast("External editor closed with no changes", Tone::Muted),
            Err(err) => model.set_toast(err, Tone::Error),
        },
        Msg::DemoStarted(result) => {
            model.demo_starting = false;
            match result {
                Ok(target) => {
                    model.demo_running = true;
                    let label = target.label.clone();
                    let id = alloc_node_id(model);
                    model.nodes.push(NodeSlot::new(id, target, true));
                    let idx = model.nodes.len() - 1;
                    switch_node(model, idx, &mut cmds);
                    model.set_toast(format!("Demo sandbox live on {label}"), Tone::Ok);
                }
                Err(err) => {
                    model.set_toast(format!("Failed to start Demo: {err}"), Tone::Error);
                }
            }
        }
        Msg::DemoStopped => {
            model.demo_running = false;
            model.demo_starting = false;
        }
        Msg::SseReceived { node_id, message } => {
            if Some(node_id) == model.active_node_id() {
                model.push_sse(message);
            }
        }
        Msg::ClusterReproducerLoaded {
            node_id,
            shard,
            result,
        } => {
            if Some(node_id) == model.active_node_id() {
                match result {
                    Ok(code) => {
                        model.modal = Some(Modal::Reproducer {
                            title: format!("Cluster Reproducer — shard {shard}"),
                            code,
                            scroll: Cursor::default(),
                        });
                    }
                    Err(err) => {
                        model.set_toast(format!("Cluster reproducer failed: {err}"), Tone::Error);
                    }
                }
            }
        }
        Msg::ClipboardResult(result) => match result {
            Ok(label) => model.set_toast(format!("Copied {label} to clipboard"), Tone::Ok),
            Err(err) => model.set_toast(format!("Clipboard error: {err}"), Tone::Error),
        },
    }
    cmds
}

fn alloc_node_id(model: &mut Model) -> u64 {
    let id = model.next_node_id;
    model.next_node_id = model.next_node_id.saturating_add(1);
    id
}

fn schedule_active_poll(model: &mut Model, cmds: &mut Vec<Command>) {
    let Some((node_id, target)) = model.node().map(|n| (n.id, n.target.clone())) else {
        return;
    };
    let actors_query = model.actors_query();
    let selected_actor = model.selected_actor_key();
    model.active_poll_in_flight = true;
    cmds.push(Command::PollActive {
        node_id,
        target,
        actors_query,
        selected_actor,
    });
}

fn navigate_to(model: &mut Model, screen: Screen, record_history: bool, cmds: &mut Vec<Command>) {
    if model.screen != screen {
        if record_history {
            model.push_history();
        }
        model.screen = screen;
        if let Some(idx) = screen.tab_index() {
            model.hub_menu.select(idx);
        }
    }
    if screen == Screen::Actors
        && let Some(key) = model.selected_actor_key()
        && let Some(node) = model.node()
    {
        let already_loaded = node
            .actor_detail
            .as_ref()
            .is_some_and(|d| d.actor.key == key);
        if !already_loaded {
            cmds.push(Command::FetchActorDetail {
                node_id: node.id,
                target: node.target.clone(),
                key,
            });
        }
    }
}

fn switch_node(model: &mut Model, idx: usize, cmds: &mut Vec<Command>) {
    if idx >= model.nodes.len() {
        return;
    }
    model.active_node = idx;
    model.hub_nodes.select(idx);
    model.active_poll_in_flight = false;
    model.tap_target = None;
    model.stream_entries.clear();
    model.tap_events = Cursor::default();
    model.tap_payload = Cursor::default();
    model.tap_follow = true;
    model.actors_state = Cursor::default();
    model.actors_recorder = Cursor::default();
    model.clamp_selections();

    let (node_id, target, display) = {
        let node = &model.nodes[idx];
        (node.id, node.target.clone(), node.display_name().to_owned())
    };
    model.set_toast(format!("Switched to node {display}"), Tone::Accent);
    schedule_active_poll(model, cmds);
    cmds.push(Command::StartStream {
        node_id,
        target,
        actor_key: None,
    });
}

fn remove_node(model: &mut Model, node_id: u64, cmds: &mut Vec<Command>) {
    let Some(pos) = model.nodes.iter().position(|n| n.id == node_id) else {
        return;
    };
    let removed = model.nodes.remove(pos);
    if removed.is_demo {
        model.demo_running = false;
        cmds.push(Command::StopDemo);
    }
    if model.nodes.is_empty() {
        model.active_node = 0;
        model.active_poll_in_flight = false;
        model.stream_entries.clear();
        cmds.push(Command::StopStream);
        model.set_toast(
            format!("Removed node {} (no active nodes)", removed.target.label),
            Tone::Warn,
        );
        return;
    }
    let was_active = pos == model.active_node;
    if model.active_node >= model.nodes.len() {
        model.active_node = model.nodes.len() - 1;
    } else if pos < model.active_node {
        model.active_node -= 1;
    }
    model.hub_nodes.clamp(model.nodes.len());
    if was_active {
        let next = model.active_node;
        switch_node(model, next, cmds);
    }
    model.set_toast(
        format!("Removed node {}", removed.target.label),
        Tone::Muted,
    );
}

fn toggle_demo(model: &mut Model, cmds: &mut Vec<Command>) {
    if model.demo_starting {
        model.set_toast("Demo sandbox is already starting…", Tone::Muted);
        return;
    }
    if model.demo_running {
        if let Some(demo_id) = model.nodes.iter().find(|n| n.is_demo).map(|n| n.id) {
            remove_node(model, demo_id, cmds);
        } else {
            model.demo_running = false;
            cmds.push(Command::StopDemo);
        }
        model.set_toast("Stopped Demo sandbox", Tone::Muted);
    } else {
        model.demo_starting = true;
        model.set_toast("Launching in-process Demo sandbox…", Tone::Accent);
        cmds.push(Command::StartDemo);
    }
}

fn go_back(model: &mut Model, cmds: &mut Vec<Command>) {
    let Some(place) = model.history.pop() else {
        if model.screen != Screen::Hub {
            model.screen = Screen::Hub;
        }
        return;
    };

    let node_changed = if let Some(idx) = model.nodes.iter().position(|n| n.id == place.node_id)
        && idx != model.active_node
    {
        model.active_node = idx;
        model.hub_nodes.select(idx);
        true
    } else {
        false
    };

    let filter_changed =
        model.actor_filter != place.actor_filter || model.actor_search != place.actor_search;

    model.screen = place.screen;
    model.actor_filter = place.actor_filter;
    model.actor_search = place.actor_search;
    model.actors_list.select(place.actor_row);
    model.actors_focus = place.actors_focus;
    model.overview_focus = place.overview_focus;
    model.routes_focus = place.routes_focus;
    model.durable_focus = place.durable_focus;
    model.cluster_focus = place.cluster_focus;
    model.tap_focus = place.tap_focus;
    model.jump_seq = model.jump_seq.saturating_add(1);
    model.clamp_selections();

    if node_changed {
        let next = model.active_node;
        switch_node(model, next, cmds);
    } else if filter_changed {
        model.active_poll_in_flight = false;
        schedule_active_poll(model, cmds);
    }
}

fn jump_to_actor(model: &mut Model, key: String, cmds: &mut Vec<Command>) {
    model.push_history();
    model.screen = Screen::Actors;
    model.actors_focus = ActorsFocus::List;
    model.actor_filter = ActorFilterPreset::All;
    model.jump_seq = model.jump_seq.saturating_add(1);

    let existing_row = model
        .node()
        .and_then(|n| n.actors.as_ref())
        .and_then(|list| list.actors.iter().position(|row| row.key == key));

    if let Some(row) = existing_row {
        model.actors_list.select(row);
        model.pending_actor_select = None;
        if let Some(node) = model.node() {
            cmds.push(Command::FetchActorDetail {
                node_id: node.id,
                target: node.target.clone(),
                key,
            });
        }
    } else {
        model.actor_search.clone_from(&key);
        model.actors_list = Cursor::default();
        model.pending_actor_select = Some(key);
        model.active_poll_in_flight = false;
        schedule_active_poll(model, cmds);
    }
}

fn jump_to_actors_search(model: &mut Model, query: String, cmds: &mut Vec<Command>) {
    model.push_history();
    model.screen = Screen::Actors;
    model.actors_focus = ActorsFocus::List;
    model.actor_filter = ActorFilterPreset::All;
    model.actor_search = query;
    model.actors_list = Cursor::default();
    model.pending_actor_select = None;
    model.jump_seq = model.jump_seq.saturating_add(1);
    model.active_poll_in_flight = false;
    schedule_active_poll(model, cmds);
}

fn cycle_focus(model: &mut Model, back: bool) {
    match model.screen {
        Screen::Hub => {
            model.hub_focus = match model.hub_focus {
                HubFocus::Menu => HubFocus::Nodes,
                HubFocus::Nodes => HubFocus::Menu,
            };
        }
        Screen::Overview => {
            model.overview_focus = match model.overview_focus {
                OverviewFocus::Stages => OverviewFocus::Audit,
                OverviewFocus::Audit => OverviewFocus::Stages,
            };
        }
        Screen::Actors => {
            model.actors_focus = model.actors_focus.step(back);
        }
        Screen::Routes => {
            model.routes_focus = match model.routes_focus {
                RoutesFocus::Tree => RoutesFocus::Heatmap,
                RoutesFocus::Heatmap => RoutesFocus::Tree,
            };
        }
        Screen::Durable => {
            model.durable_focus = model.durable_focus.step(back);
        }
        Screen::Cluster => {
            model.cluster_focus = match model.cluster_focus {
                ClusterFocus::Shards => ClusterFocus::Peers,
                ClusterFocus::Peers => ClusterFocus::Shards,
            };
        }
        Screen::Tap => {
            model.tap_focus = match model.tap_focus {
                TapFocus::Events => TapFocus::Payload,
                TapFocus::Payload => TapFocus::Events,
            };
        }
        Screen::Agents => {
            model.agents_focus = model.agents_focus.step(back);
        }
        Screen::Channels => {
            model.channels_focus = model.channels_focus.step(back);
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single movement dispatch across all screens and focused panes"
)]
fn handle_move(model: &mut Model, code: KeyCode, cmds: &mut Vec<Command>) {
    match model.screen {
        Screen::Hub => match model.hub_focus {
            HubFocus::Menu => {
                if matches!(code, KeyCode::Right | KeyCode::Char('l')) {
                    model.hub_focus = HubFocus::Nodes;
                } else {
                    model.hub_menu.move_key(code, Screen::TABS.len(), true);
                }
            }
            HubFocus::Nodes => {
                if matches!(code, KeyCode::Left | KeyCode::Char('h')) {
                    model.hub_focus = HubFocus::Menu;
                } else {
                    let len = model.nodes.len();
                    model.hub_nodes.move_key(code, len, true);
                }
            }
        },
        Screen::Overview => match model.overview_focus {
            OverviewFocus::Stages => {
                let len = model
                    .node()
                    .and_then(|n| n.summary.as_ref())
                    .map_or(0, |s| s.registry.stages.len());
                model.overview_stages.move_key(code, len, true);
            }
            OverviewFocus::Audit => {
                let len = model.node().map_or(0, |n| n.audit.len());
                model.overview_audit.move_key(code, len, true);
            }
        },
        Screen::Actors => match model.actors_focus {
            ActorsFocus::List => {
                let len = model
                    .node()
                    .and_then(|n| n.actors.as_ref())
                    .map_or(0, |a| a.actors.len());
                let prev = model.actors_list.row;
                if model.actors_list.move_key(code, len, true) && model.actors_list.row != prev {
                    fetch_selected_actor(model, cmds);
                }
            }
            ActorsFocus::State => {
                let len = selected_state_lines(model);
                model.actors_state.move_key(code, len, false);
            }
            ActorsFocus::Recorder => {
                let len = model
                    .node()
                    .and_then(|n| n.actor_detail.as_ref())
                    .map_or(0, |d| d.flight_recorder.len());
                model.actors_recorder.move_key(code, len, true);
            }
        },
        Screen::Routes => match model.routes_focus {
            RoutesFocus::Tree => {
                let len = model
                    .node()
                    .and_then(|n| n.routes.as_ref())
                    .map_or(0, |r| r.routes.len());
                model.routes_tree.move_key(code, len, true);
            }
            RoutesFocus::Heatmap => {
                let len = model
                    .node()
                    .and_then(|n| n.routes.as_ref())
                    .map_or(0, |r| r.heatmap.len());
                model.routes_heatmap.move_key(code, len, true);
            }
        },
        Screen::Durable => match model.durable_focus {
            DurableFocus::Unknown => {
                let len = model
                    .node()
                    .and_then(|n| n.durable.as_ref())
                    .map_or(0, |d| d.unknown_effects.len());
                model.durable_unknown.move_key(code, len, true);
            }
            DurableFocus::Exhausted => {
                let len = model
                    .node()
                    .and_then(|n| n.durable.as_ref())
                    .map_or(0, |d| d.exhausted_inboxes.len());
                model.durable_exhausted.move_key(code, len, true);
            }
            DurableFocus::Subscriptions => {
                let len = model
                    .node()
                    .and_then(|n| n.durable.as_ref())
                    .map_or(0, |d| d.subscriptions.len());
                model.durable_subscriptions.move_key(code, len, true);
            }
        },
        Screen::Cluster => match model.cluster_focus {
            ClusterFocus::Shards => {
                let len = model
                    .node()
                    .and_then(|n| n.cluster.as_ref())
                    .map_or(0, |c| c.shards.len());
                model.cluster_shards.move_key(code, len, true);
            }
            ClusterFocus::Peers => {
                let len = model
                    .node()
                    .and_then(|n| n.cluster.as_ref())
                    .map_or(0, |c| c.peers.len());
                model.cluster_peers.move_key(code, len, true);
            }
        },
        Screen::Tap => match model.tap_focus {
            TapFocus::Events => {
                let len = model.filtered_stream().len();
                let prev = model.tap_events.row;
                if model.tap_events.move_key(code, len, true) {
                    if model.tap_events.row != prev {
                        model.tap_payload = Cursor::default();
                    }
                    model.tap_follow = len > 0 && model.tap_events.row + 1 >= len;
                }
            }
            TapFocus::Payload => {
                let len = selected_tap_payload_lines(model);
                model.tap_payload.move_key(code, len, false);
            }
        },
        Screen::Agents => match model.agents_focus {
            AgentsFocus::Runs => {
                let len = model
                    .node()
                    .and_then(|n| n.agents.as_ref())
                    .map_or(0, |a| a.runs.len());
                let prev = model.agents_runs.row;
                if model.agents_runs.move_key(code, len, true) && model.agents_runs.row != prev {
                    model.agents_trace = Cursor::default();
                }
            }
            AgentsFocus::Trace => {
                let len = model
                    .node()
                    .and_then(|n| n.agents.as_ref())
                    .and_then(|a| a.runs.get(model.agents_runs.row))
                    .map_or(0, |r| r.trace.len());
                model.agents_trace.move_key(code, len, true);
            }
            AgentsFocus::Mcp => {
                let len = model
                    .node()
                    .and_then(|n| n.agents.as_ref())
                    .map_or(0, |a| a.mcp_servers.len());
                model.agents_mcp.move_key(code, len, true);
            }
        },
        Screen::Channels => match model.channels_focus {
            ChannelsFocus::Channels => {
                let len = model
                    .node()
                    .and_then(|n| n.channels.as_ref())
                    .map_or(0, |c| c.channels.len());
                model.channels_list.move_key(code, len, true);
            }
            ChannelsFocus::Streams => {
                let len = model
                    .node()
                    .and_then(|n| n.channels.as_ref())
                    .map_or(0, |c| c.streams.len());
                model.channels_streams.move_key(code, len, true);
            }
            ChannelsFocus::Links => {
                let len = model
                    .node()
                    .and_then(|n| n.channels.as_ref())
                    .map_or(0, |c| c.linked_accounts.len());
                model.channels_links.move_key(code, len, true);
            }
        },
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single Enter/cross-link dispatch across all screens and focused panes"
)]
fn handle_enter(model: &mut Model, cmds: &mut Vec<Command>) {
    match model.screen {
        Screen::Hub => match model.hub_focus {
            HubFocus::Menu => {
                if let Some(&screen) = Screen::TABS.get(model.hub_menu.row) {
                    navigate_to(model, screen, true, cmds);
                }
            }
            HubFocus::Nodes => {
                let idx = model.hub_nodes.row;
                if idx < model.nodes.len() {
                    if idx == model.active_node {
                        navigate_to(model, Screen::Overview, true, cmds);
                    } else {
                        switch_node(model, idx, cmds);
                    }
                }
            }
        },
        Screen::Overview => match model.overview_focus {
            OverviewFocus::Stages => {
                let stage = model
                    .node()
                    .and_then(|n| n.summary.as_ref())
                    .and_then(|s| s.registry.stages.get(model.overview_stages.row))
                    .map(|s| s.stage.clone());
                if let Some(stage) = stage {
                    jump_to_actors_search(model, stage, cmds);
                }
            }
            OverviewFocus::Audit => {
                let target = model.node().and_then(|n| {
                    let rev_idx = n
                        .audit
                        .len()
                        .checked_sub(1)?
                        .checked_sub(model.overview_audit.row)?;
                    n.audit.get(rev_idx).map(|e| e.target.clone())
                });
                if let Some(target) = target {
                    jump_to_actor(model, target, cmds);
                }
            }
        },
        Screen::Actors => match model.actors_focus {
            ActorsFocus::List => fetch_selected_actor(model, cmds),
            ActorsFocus::State => open_state_editor(model),
            ActorsFocus::Recorder => {
                let route_path = model.node().and_then(|n| {
                    let rec = &n.actor_detail.as_ref()?.flight_recorder;
                    let idx = rec
                        .len()
                        .checked_sub(1)?
                        .checked_sub(model.actors_recorder.row)?;
                    rec.get(idx)?.route_path.clone()
                });
                if let Some(path) = route_path {
                    jump_to_route(model, &path);
                }
            }
        },
        Screen::Routes => match model.routes_focus {
            RoutesFocus::Tree => {
                let path = model
                    .node()
                    .and_then(|n| n.routes.as_ref())
                    .and_then(|r| r.routes.get(model.routes_tree.row))
                    .map(|r| {
                        if r.path.is_empty() {
                            r.handler.clone()
                        } else {
                            r.path.clone()
                        }
                    });
                if let Some(path) = path {
                    jump_to_actors_search(model, path, cmds);
                }
            }
            RoutesFocus::Heatmap => {
                let path = model
                    .sorted_heatmap()
                    .get(model.routes_heatmap.row)
                    .map(|h| h.route.clone());
                if let Some(path) = path {
                    jump_to_actors_search(model, path, cmds);
                }
            }
        },
        Screen::Durable => match model.durable_focus {
            DurableFocus::Unknown => {
                let addr = model
                    .node()
                    .and_then(|n| n.durable.as_ref())
                    .and_then(|d| d.unknown_effects.get(model.durable_unknown.row))
                    .map(|u| u.id.address.clone());
                if let Some(addr) = addr {
                    jump_to_actor(model, addr, cmds);
                }
            }
            DurableFocus::Exhausted => {
                let addr = model
                    .node()
                    .and_then(|n| n.durable.as_ref())
                    .and_then(|d| d.exhausted_inboxes.get(model.durable_exhausted.row))
                    .map(|e| e.address.clone());
                if let Some(addr) = addr {
                    jump_to_actor(model, addr, cmds);
                }
            }
            DurableFocus::Subscriptions => {}
        },
        Screen::Cluster => match model.cluster_focus {
            ClusterFocus::Shards => prompt_compact_shard(model),
            ClusterFocus::Peers => connect_selected_peer(model, cmds),
        },
        Screen::Tap => {
            let actor_key = model
                .filtered_stream()
                .get(model.tap_events.row)
                .and_then(|entry| entry.actor_key.clone());
            if let Some(key) = actor_key {
                jump_to_actor(model, key, cmds);
            }
        }
        Screen::Agents => {
            let actor_key = model
                .node()
                .and_then(|n| n.agents.as_ref())
                .and_then(|a| a.runs.get(model.agents_runs.row))
                .map(|r| r.actor_key.clone());
            if let Some(key) = actor_key {
                jump_to_actor(model, key, cmds);
            }
        }
        Screen::Channels => {
            let actor_key = match model.channels_focus {
                ChannelsFocus::Streams => model
                    .node()
                    .and_then(|n| n.channels.as_ref())
                    .and_then(|c| c.streams.get(model.channels_streams.row))
                    .map(|s| s.key.clone()),
                ChannelsFocus::Links => model
                    .node()
                    .and_then(|n| n.channels.as_ref())
                    .and_then(|c| c.linked_accounts.get(model.channels_links.row))
                    .map(|l| l.account_id.clone()),
                ChannelsFocus::Channels => None,
            };
            if let Some(key) = actor_key {
                jump_to_actor(model, key, cmds);
            }
        }
    }
}

fn jump_to_route(model: &mut Model, route_path: &str) {
    model.push_history();
    model.screen = Screen::Routes;
    model.routes_focus = RoutesFocus::Tree;
    model.jump_seq = model.jump_seq.saturating_add(1);
    if let Some(row) = model.node().and_then(|n| n.routes.as_ref()).and_then(|r| {
        r.routes
            .iter()
            .position(|item| item.path == route_path || item.handler == route_path)
    }) {
        model.routes_tree.select(row);
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single click dispatch table translating MouseMap hit targets into MVU transitions"
)]
fn handle_click(model: &mut Model, action: ClickAction, cmds: &mut Vec<Command>) {
    match action {
        ClickAction::CloseModal => {
            model.modal = None;
        }
        ClickAction::ConfirmYes => {
            if let Some(Modal::Confirm { action, .. }) = model.modal.take() {
                execute_pending_action(model, action, cmds);
            }
        }
        ClickAction::PaletteRow(row) => {
            if let Some(Modal::CommandPalette { query, .. }) = &model.modal {
                let items = model.palette_items(query);
                if let Some(entry) = items.get(row).cloned() {
                    model.modal = None;
                    execute_palette_command(model, entry.command, cmds);
                }
            }
        }
        ClickAction::ReconcileOption(idx) => {
            if let Some(Modal::Reconcile { effect, .. }) = model.modal.take() {
                apply_reconcile_option(model, effect, idx, cmds);
            }
        }
        ClickAction::GoHub => {
            model.modal = None;
            if model.screen != Screen::Hub {
                model.push_history();
                model.screen = Screen::Hub;
            }
        }
        ClickAction::GoScreen(screen) => {
            model.modal = None;
            navigate_to(model, screen, true, cmds);
        }
        ClickAction::OpenPalette => {
            model.modal = Some(Modal::CommandPalette {
                query: String::new(),
                cursor: Cursor::default(),
            });
        }
        ClickAction::OpenAddNode => open_add_node_modal(model, String::new()),
        ClickAction::ToggleDemo => toggle_demo(model, cmds),
        ClickAction::NextNode => {
            if model.nodes.len() > 1 {
                let next = (model.active_node + 1) % model.nodes.len();
                switch_node(model, next, cmds);
            }
        }
        ClickAction::SelectNode(idx) => {
            model.hub_focus = HubFocus::Nodes;
            model.hub_nodes.select(idx);
            if idx < model.nodes.len() && idx != model.active_node {
                switch_node(model, idx, cmds);
            }
        }
        ClickAction::RemoveNode(node_id) => remove_node(model, node_id, cmds),
        ClickAction::FocusHub(focus) => model.hub_focus = focus,
        ClickAction::HubOpenSection(screen) => {
            model.hub_focus = HubFocus::Menu;
            if let Some(idx) = screen.tab_index() {
                model.hub_menu.select(idx);
            }
            navigate_to(model, screen, true, cmds);
        }
        ClickAction::FocusOverview(focus) => model.overview_focus = focus,
        ClickAction::OverviewStage(row) => {
            model.overview_focus = OverviewFocus::Stages;
            if model.overview_stages.row == row {
                model.overview_stages.select(row);
                handle_enter(model, cmds);
            } else {
                model.overview_stages.select(row);
            }
        }
        ClickAction::OverviewAudit(row) => {
            model.overview_focus = OverviewFocus::Audit;
            if model.overview_audit.row == row {
                model.overview_audit.select(row);
                handle_enter(model, cmds);
            } else {
                model.overview_audit.select(row);
            }
        }
        ClickAction::OverviewAlert(screen) => {
            navigate_to(model, screen, true, cmds);
            model.jump_seq = model.jump_seq.saturating_add(1);
        }
        ClickAction::FocusActors(focus) => model.actors_focus = focus,
        ClickAction::SelectActor(row) => {
            model.actors_focus = ActorsFocus::List;
            if model.actors_list.row == row {
                model.actors_list.select(row);
            } else {
                model.actors_list.select(row);
                fetch_selected_actor(model, cmds);
            }
        }
        ClickAction::SelectRecorder(row) => {
            model.actors_focus = ActorsFocus::Recorder;
            model.actors_recorder.select(row);
        }
        ClickAction::FocusRoutes(focus) => model.routes_focus = focus,
        ClickAction::SelectRoute(row) => {
            model.routes_focus = RoutesFocus::Tree;
            model.routes_tree.select(row);
        }
        ClickAction::SelectHeatmap(row) => {
            model.routes_focus = RoutesFocus::Heatmap;
            model.routes_heatmap.select(row);
        }
        ClickAction::FocusDurable(focus) => model.durable_focus = focus,
        ClickAction::SelectUnknown(row) => {
            model.durable_focus = DurableFocus::Unknown;
            model.durable_unknown.select(row);
        }
        ClickAction::SelectExhausted(row) => {
            model.durable_focus = DurableFocus::Exhausted;
            model.durable_exhausted.select(row);
        }
        ClickAction::SelectSubscription(row) => {
            model.durable_focus = DurableFocus::Subscriptions;
            model.durable_subscriptions.select(row);
        }
        ClickAction::FocusCluster(focus) => model.cluster_focus = focus,
        ClickAction::SelectShard(row) => {
            model.cluster_focus = ClusterFocus::Shards;
            model.cluster_shards.select(row);
        }
        ClickAction::SelectPeer(row) => {
            model.cluster_focus = ClusterFocus::Peers;
            model.cluster_peers.select(row);
        }
        ClickAction::FocusTap(focus) => model.tap_focus = focus,
        ClickAction::SelectStream(row) => {
            model.tap_focus = TapFocus::Events;
            model.tap_events.select(row);
            model.tap_payload = Cursor::default();
            let len = model.filtered_stream().len();
            model.tap_follow = len > 0 && row + 1 >= len;
        }
        ClickAction::FocusAgents(focus) => model.agents_focus = focus,
        ClickAction::SelectAgentRun(row) => {
            model.agents_focus = AgentsFocus::Runs;
            model.agents_runs.select(row);
            model.agents_trace = Cursor::default();
        }
        ClickAction::SelectAgentStep(row) => {
            model.agents_focus = AgentsFocus::Trace;
            model.agents_trace.select(row);
        }
        ClickAction::SelectMcpServer(row) => {
            model.agents_focus = AgentsFocus::Mcp;
            model.agents_mcp.select(row);
        }
        ClickAction::FocusChannels(focus) => model.channels_focus = focus,
        ClickAction::SelectChannel(row) => {
            model.channels_focus = ChannelsFocus::Channels;
            model.channels_list.select(row);
        }
        ClickAction::SelectChannelStream(row) => {
            model.channels_focus = ChannelsFocus::Streams;
            model.channels_streams.select(row);
        }
        ClickAction::SelectLinkedAccount(row) => {
            model.channels_focus = ChannelsFocus::Links;
            model.channels_links.select(row);
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single wheel-scroll dispatch across every scrollable pane and modal"
)]
fn handle_wheel(model: &mut Model, pane: ScrollPane, rows: isize) {
    match pane {
        ScrollPane::HubMenu => model.hub_menu.scroll(rows, Screen::TABS.len()),
        ScrollPane::HubNodes => {
            let len = model.nodes.len();
            model.hub_nodes.scroll(rows, len);
        }
        ScrollPane::OverviewStages => {
            let len = model
                .node()
                .and_then(|n| n.summary.as_ref())
                .map_or(0, |s| s.registry.stages.len());
            model.overview_stages.scroll(rows, len);
        }
        ScrollPane::OverviewAudit => {
            let len = model.node().map_or(0, |n| n.audit.len());
            model.overview_audit.scroll(rows, len);
        }
        ScrollPane::ActorsList => {
            let len = model
                .node()
                .and_then(|n| n.actors.as_ref())
                .map_or(0, |a| a.actors.len());
            model.actors_list.scroll(rows, len);
        }
        ScrollPane::ActorsState => {
            let len = selected_state_lines(model);
            model.actors_state.scroll(rows, len);
        }
        ScrollPane::ActorsRecorder => {
            let len = model
                .node()
                .and_then(|n| n.actor_detail.as_ref())
                .map_or(0, |d| d.flight_recorder.len());
            model.actors_recorder.scroll(rows, len);
        }
        ScrollPane::RoutesTree => {
            let len = model
                .node()
                .and_then(|n| n.routes.as_ref())
                .map_or(0, |r| r.routes.len());
            model.routes_tree.scroll(rows, len);
        }
        ScrollPane::RoutesHeatmap => {
            let len = model
                .node()
                .and_then(|n| n.routes.as_ref())
                .map_or(0, |r| r.heatmap.len());
            model.routes_heatmap.scroll(rows, len);
        }
        ScrollPane::DurableUnknown => {
            let len = model
                .node()
                .and_then(|n| n.durable.as_ref())
                .map_or(0, |d| d.unknown_effects.len());
            model.durable_unknown.scroll(rows, len);
        }
        ScrollPane::DurableExhausted => {
            let len = model
                .node()
                .and_then(|n| n.durable.as_ref())
                .map_or(0, |d| d.exhausted_inboxes.len());
            model.durable_exhausted.scroll(rows, len);
        }
        ScrollPane::DurableSubscriptions => {
            let len = model
                .node()
                .and_then(|n| n.durable.as_ref())
                .map_or(0, |d| d.subscriptions.len());
            model.durable_subscriptions.scroll(rows, len);
        }
        ScrollPane::ClusterShards => {
            let len = model
                .node()
                .and_then(|n| n.cluster.as_ref())
                .map_or(0, |c| c.shards.len());
            model.cluster_shards.scroll(rows, len);
        }
        ScrollPane::ClusterPeers => {
            let len = model
                .node()
                .and_then(|n| n.cluster.as_ref())
                .map_or(0, |c| c.peers.len());
            model.cluster_peers.scroll(rows, len);
        }
        ScrollPane::TapEvents => {
            let len = model.filtered_stream().len();
            if rows < 0 {
                model.tap_follow = false;
            }
            model.tap_events.scroll(rows, len);
        }
        ScrollPane::TapPayload => {
            let len = selected_tap_payload_lines(model);
            model.tap_payload.scroll(rows, len);
        }
        ScrollPane::AgentsRuns => {
            let len = model
                .node()
                .and_then(|n| n.agents.as_ref())
                .map_or(0, |a| a.runs.len());
            model.agents_runs.scroll(rows, len);
        }
        ScrollPane::AgentsTrace => {
            let len = model
                .node()
                .and_then(|n| n.agents.as_ref())
                .and_then(|a| a.runs.get(model.agents_runs.row))
                .map_or(0, |r| r.trace.len());
            model.agents_trace.scroll(rows, len);
        }
        ScrollPane::AgentsMcp => {
            let len = model
                .node()
                .and_then(|n| n.agents.as_ref())
                .map_or(0, |a| a.mcp_servers.len());
            model.agents_mcp.scroll(rows, len);
        }
        ScrollPane::ChannelsList => {
            let len = model
                .node()
                .and_then(|n| n.channels.as_ref())
                .map_or(0, |c| c.channels.len());
            model.channels_list.scroll(rows, len);
        }
        ScrollPane::ChannelsStreams => {
            let len = model
                .node()
                .and_then(|n| n.channels.as_ref())
                .map_or(0, |c| c.streams.len());
            model.channels_streams.scroll(rows, len);
        }
        ScrollPane::ChannelsLinks => {
            let len = model
                .node()
                .and_then(|n| n.channels.as_ref())
                .map_or(0, |c| c.linked_accounts.len());
            model.channels_links.scroll(rows, len);
        }
        ScrollPane::Modal => match &mut model.modal {
            Some(Modal::Help { scroll }) => scroll.scroll(rows, 40),
            Some(Modal::Reproducer { code, scroll, .. }) => {
                let len = code.lines().count();
                scroll.scroll(rows, len);
            }
            Some(Modal::CommandPalette { query, cursor }) => {
                let q = query.clone();
                let _ = cursor;
                let len = model.palette_items(&q).len();
                if let Some(Modal::CommandPalette { cursor, .. }) = &mut model.modal {
                    cursor.scroll(rows, len);
                }
            }
            Some(Modal::StateEditor {
                lines, scroll_top, ..
            }) => {
                let last = lines.len().saturating_sub(1);
                *scroll_top = scroll_top.saturating_add_signed(rows).min(last);
            }
            _ => {}
        },
    }
}

fn fetch_selected_actor(model: &Model, cmds: &mut Vec<Command>) {
    if let Some(key) = model.selected_actor_key()
        && let Some(node) = model.node()
    {
        cmds.push(Command::FetchActorDetail {
            node_id: node.id,
            target: node.target.clone(),
            key,
        });
    }
}

fn open_add_node_modal(model: &mut Model, prefill_url: String) {
    model.modal = Some(Modal::AddNode {
        url: prefill_url,
        token: String::new(),
        field: AddNodeField::Url,
        error: None,
    });
}

fn open_state_editor(model: &mut Model) {
    let Some(detail) = model.node().and_then(|n| n.actor_detail.clone()) else {
        model.set_toast("Select an actor first to edit its state", Tone::Warn);
        return;
    };
    if !detail.state_editable {
        model.set_toast(
            "Actor codec is read-only; state editing is unavailable",
            Tone::Warn,
        );
        return;
    }
    let pretty = serde_json::to_string_pretty(&detail.state).unwrap_or_else(|_| String::from("{}"));
    let lines: Vec<String> = pretty.lines().map(ToOwned::to_owned).collect();
    model.modal = Some(Modal::StateEditor {
        key: detail.actor.key,
        revision: detail.actor.revision,
        lines: if lines.is_empty() {
            vec![String::from("{}")]
        } else {
            lines
        },
        row: 0,
        col: 0,
        scroll_top: 0,
        scroll_left: 0,
        mode: PatchMode::Replace,
        validation_error: None,
    });
}

fn open_external_editor(model: &mut Model, cmds: &mut Vec<Command>) {
    let Some(node) = model.node() else {
        return;
    };
    let Some(detail) = node.actor_detail.as_ref() else {
        model.set_toast("Select an actor first to open in $EDITOR", Tone::Warn);
        return;
    };
    if !detail.state_editable {
        model.set_toast(
            "Actor codec is read-only; state editing is unavailable",
            Tone::Warn,
        );
        return;
    }
    let pretty = serde_json::to_string_pretty(&detail.state).unwrap_or_else(|_| String::from("{}"));
    cmds.push(Command::OpenExternalEditor {
        node_id: node.id,
        key: detail.actor.key.clone(),
        revision: detail.actor.revision,
        initial_json: pretty,
    });
}

fn tap_selected_actor(model: &mut Model, cmds: &mut Vec<Command>) {
    let Some(key) = model.selected_actor_key() else {
        model.set_toast("Select an actor first to start Live Tap", Tone::Warn);
        return;
    };
    let Some(node) = model.node() else {
        return;
    };
    let node_id = node.id;
    let target = node.target.clone();
    model.push_history();
    model.tap_target = Some(key.clone());
    model.stream_entries.clear();
    model.tap_events = Cursor::default();
    model.tap_payload = Cursor::default();
    model.tap_follow = true;
    model.screen = Screen::Tap;
    model.tap_focus = TapFocus::Events;
    model.jump_seq = model.jump_seq.saturating_add(1);
    cmds.push(Command::StartStream {
        node_id,
        target,
        actor_key: Some(key),
    });
}

fn open_reproducer(model: &mut Model) {
    let Some(detail) = model.node().and_then(|n| n.actor_detail.as_ref()) else {
        model.set_toast("Load an actor detail first", Tone::Warn);
        return;
    };
    model.modal = Some(Modal::Reproducer {
        title: format!("Rust Reproducer — {}", detail.actor.key),
        code: detail.reproducer_rust.clone(),
        scroll: Cursor::default(),
    });
}

/// Open an Observer modal with a generated zero-network Rust test for a versioned
/// [`IncidentExport`] (`X11`), or surface explicit missing fields/dependencies when
/// the incident record is incomplete instead of producing a misleading empty test.
pub fn open_incident_reproducer(
    model: &mut Model,
    export: &IncidentExport,
) -> Result<(), ReproducerGenerationError> {
    match generate_observer_rust_reproducer(export) {
        Ok(code) => {
            model.modal = Some(Modal::Reproducer {
                title: format!("Incident Reproducer — {}", export.incident_id),
                code,
                scroll: Cursor::default(),
            });
            Ok(())
        }
        Err(err) => {
            model.set_toast(format!("Incident reproducer refused: {err}"), Tone::Error);
            Err(err)
        }
    }
}

fn prompt_reset_state(model: &mut Model) {
    let Some(detail) = model.node().and_then(|n| n.actor_detail.as_ref()) else {
        model.set_toast("Load an actor detail first", Tone::Warn);
        return;
    };
    model.modal = Some(Modal::Confirm {
        title: String::from("Reset Actor State"),
        prompt: format!(
            "Reset `{}` (rev {}) back to initial state?",
            detail.actor.key, detail.actor.revision
        ),
        action: PendingAction::ResetState {
            key: detail.actor.key.clone(),
            expected_revision: Some(detail.actor.revision),
        },
    });
}

fn prompt_evict_actor(model: &mut Model) {
    let Some(key) = model.selected_actor_key() else {
        return;
    };
    model.modal = Some(Modal::Confirm {
        title: String::from("Evict Actor"),
        prompt: format!("Evict actor `{key}` from memory (triggers on_evict)?"),
        action: PendingAction::EvictActor(key),
    });
}

fn unquarantine_actor(model: &Model, cmds: &mut Vec<Command>) {
    let Some(node) = model.node() else {
        return;
    };
    let key = model.selected_actor_key().or_else(|| {
        node.actors
            .as_ref()
            .and_then(|a| a.quarantined.first().map(|q| q.key.clone()))
    });
    if let Some(key) = key {
        cmds.push(Command::UnquarantineActor {
            node_id: node.id,
            target: node.target.clone(),
            key,
        });
    }
}

fn cancel_wait(model: &Model, cmds: &mut Vec<Command>) {
    let Some(node) = model.node() else {
        return;
    };
    if let Some(key) = model.selected_actor_key() {
        cmds.push(Command::CancelWait {
            node_id: node.id,
            target: node.target.clone(),
            key,
        });
    }
}

fn open_reconcile(model: &mut Model) {
    let effect = model
        .node()
        .and_then(|n| n.durable.as_ref())
        .and_then(|d| d.unknown_effects.get(model.durable_unknown.row))
        .cloned();
    if let Some(effect) = effect {
        model.modal = Some(Modal::Reconcile {
            effect,
            selected: 0,
        });
    } else {
        model.set_toast("No Unknown outbox effects to reconcile", Tone::Muted);
    }
}

fn retry_exhausted_head(model: &mut Model, cmds: &mut Vec<Command>) {
    let Some(node) = model.node() else {
        return;
    };
    let addr = node
        .durable
        .as_ref()
        .and_then(|d| d.exhausted_inboxes.get(model.durable_exhausted.row))
        .map(|e| e.address.clone());
    if let Some(address) = addr {
        cmds.push(Command::RetryDurableHead {
            node_id: node.id,
            target: node.target.clone(),
            address,
        });
    } else {
        model.set_toast("No exhausted inbox heads to retry", Tone::Muted);
    }
}

fn prompt_compact_shard(model: &mut Model) {
    let shard = model
        .node()
        .and_then(|n| n.cluster.as_ref())
        .and_then(|c| c.shards.get(model.cluster_shards.row))
        .map(|s| (s.shard, s.base_slot, s.last_slot));
    if let Some((shard_id, base_slot, last_slot)) = shard {
        model.modal = Some(Modal::Confirm {
            title: String::from("Compact Shard"),
            prompt: format!(
                "Compact shard {shard_id} from base_slot {base_slot} to last_slot {last_slot}?"
            ),
            action: PendingAction::CompactShard(shard_id),
        });
    }
}

fn prompt_drain_toggle(model: &mut Model) {
    let Some(topo) = model.node().and_then(|n| n.cluster.as_ref()) else {
        model.set_toast("No ClusterNode attached to active node", Tone::Muted);
        return;
    };
    let node_id = topo.node_id;
    let is_draining = topo
        .peers
        .iter()
        .find(|p| p.node_id == node_id)
        .is_some_and(|p| p.state == "Draining");
    if is_draining {
        model.modal = Some(Modal::Confirm {
            title: String::from("Resume Node (Undrain)"),
            prompt: format!(
                "Resume node {node_id} from Draining back to Alive and restore placement capacity?"
            ),
            action: PendingAction::UndrainNode,
        });
    } else {
        model.modal = Some(Modal::Confirm {
            title: String::from("Drain Cluster Node"),
            prompt: format!(
                "Mark node {node_id} as Draining in SWIM (free_capacity=0, no new placements)?"
            ),
            action: PendingAction::DrainNode,
        });
    }
}

fn open_reconfigure_voters(model: &mut Model) {
    let Some(topo) = model.node().and_then(|n| n.cluster.as_ref()) else {
        model.set_toast("No ClusterNode attached to active node", Tone::Muted);
        return;
    };
    let Some(shard) = topo.shards.get(model.cluster_shards.row) else {
        model.set_toast("Select a consensus shard first", Tone::Warn);
        return;
    };
    let buffer = shard
        .voters
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let mut known_peers: Vec<u64> = topo.peers.iter().map(|p| p.node_id).collect();
    known_peers.sort_unstable();
    known_peers.dedup();
    model.modal = Some(Modal::ReconfigureVoters {
        shard: shard.shard,
        current_voters: shard.voters.clone(),
        known_peers,
        buffer,
        error: None,
    });
}

fn trigger_shard_sync(model: &mut Model, cmds: &mut Vec<Command>) {
    let Some(node) = model.node() else {
        return;
    };
    let Some(shard) = node
        .cluster
        .as_ref()
        .and_then(|c| c.shards.get(model.cluster_shards.row))
        .map(|s| s.shard)
    else {
        model.set_toast("Select a consensus shard first", Tone::Warn);
        return;
    };
    cmds.push(Command::TriggerShardSync {
        node_id: node.id,
        target: node.target.clone(),
        shard,
    });
}

fn open_cluster_reproducer(model: &mut Model, cmds: &mut Vec<Command>) {
    let Some(node) = model.node() else {
        return;
    };
    let Some(topo) = node.cluster.as_ref() else {
        model.set_toast("No ClusterNode attached to active node", Tone::Muted);
        return;
    };
    let shard = topo
        .shards
        .get(model.cluster_shards.row)
        .map_or(0, |s| s.shard);
    cmds.push(Command::FetchClusterReproducer {
        node_id: node.id,
        target: node.target.clone(),
        shard,
    });
}

fn connect_selected_peer(model: &mut Model, cmds: &mut Vec<Command>) {
    let peer_addr = model
        .node()
        .and_then(|n| n.cluster.as_ref())
        .and_then(|c| c.peers.get(model.cluster_peers.row))
        .map(|p| p.addr.clone());
    let Some(addr) = peer_addr else {
        return;
    };
    let host = addr.split(':').next().unwrap_or(&addr);
    if let Some(existing_idx) = model
        .nodes
        .iter()
        .position(|n| n.target.label.contains(host))
    {
        if existing_idx == model.active_node {
            model.set_toast("Already connected to this peer host", Tone::Muted);
        } else {
            switch_node(model, existing_idx, cmds);
        }
    } else {
        open_add_node_modal(model, format!("http://{host}:9091"));
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single context-aware clipboard copy resolver across all screens and panes"
)]
fn copy_current(model: &mut Model, cmds: &mut Vec<Command>) {
    let payload: Option<(String, String)> = match model.screen {
        Screen::Hub => model
            .node()
            .map(|n| (String::from("node endpoint"), n.target.label.clone())),
        Screen::Overview => match model.overview_focus {
            OverviewFocus::Stages => model
                .node()
                .and_then(|n| n.summary.as_ref())
                .and_then(|s| s.registry.stages.get(model.overview_stages.row))
                .map(|s| (String::from("stage name"), s.stage.clone())),
            OverviewFocus::Audit => model.node().and_then(|n| {
                let idx = n
                    .audit
                    .len()
                    .checked_sub(1)?
                    .checked_sub(model.overview_audit.row)?;
                let e = n.audit.get(idx)?;
                Some((
                    String::from("audit entry"),
                    format!(
                        "#{} [{}] {} {} — {}",
                        e.seq, e.outcome, e.action, e.target, e.detail
                    ),
                ))
            }),
        },
        Screen::Actors => match model.actors_focus {
            ActorsFocus::List => model
                .selected_actor_key()
                .map(|key| (String::from("actor key"), key)),
            ActorsFocus::State => model
                .node()
                .and_then(|n| n.actor_detail.as_ref())
                .and_then(|d| serde_json::to_string_pretty(&d.state).ok())
                .map(|json| (String::from("actor state JSON"), json)),
            ActorsFocus::Recorder => model.node().and_then(|n| {
                let rec = &n.actor_detail.as_ref()?.flight_recorder;
                let idx = rec
                    .len()
                    .checked_sub(1)?
                    .checked_sub(model.actors_recorder.row)?;
                let item = rec.get(idx)?;
                if let Some(tid) = &item.trace_id {
                    Some((String::from("OTel trace_id"), tid.clone()))
                } else {
                    serde_json::to_string_pretty(item)
                        .ok()
                        .map(|json| (String::from("turn record JSON"), json))
                }
            }),
        },
        Screen::Routes => match model.routes_focus {
            RoutesFocus::Tree => model
                .node()
                .and_then(|n| n.routes.as_ref())
                .and_then(|r| r.routes.get(model.routes_tree.row))
                .map(|r| {
                    let path = if r.path.is_empty() {
                        r.handler.clone()
                    } else {
                        r.path.clone()
                    };
                    (String::from("route path"), path)
                }),
            RoutesFocus::Heatmap => model
                .sorted_heatmap()
                .get(model.routes_heatmap.row)
                .map(|h| (String::from("route path"), h.route.clone())),
        },
        Screen::Durable => match model.durable_focus {
            DurableFocus::Unknown => model
                .node()
                .and_then(|n| n.durable.as_ref())
                .and_then(|d| d.unknown_effects.get(model.durable_unknown.row))
                .map(|u| {
                    let txt = u
                        .last_error
                        .clone()
                        .unwrap_or_else(|| format!("{}:{}:{}", u.id.address, u.id.seq, u.id.index));
                    (String::from("unknown effect detail"), txt)
                }),
            DurableFocus::Exhausted => model
                .node()
                .and_then(|n| n.durable.as_ref())
                .and_then(|d| d.exhausted_inboxes.get(model.durable_exhausted.row))
                .map(|e| {
                    let txt = e.last_error.clone().unwrap_or_else(|| e.address.clone());
                    (String::from("exhausted inbox detail"), txt)
                }),
            DurableFocus::Subscriptions => model
                .node()
                .and_then(|n| n.durable.as_ref())
                .and_then(|d| d.subscriptions.get(model.durable_subscriptions.row))
                .map(|s| (String::from("subscription ID"), s.subscription_id.clone())),
        },
        Screen::Cluster => match model.cluster_focus {
            ClusterFocus::Shards => model
                .node()
                .and_then(|n| n.cluster.as_ref())
                .and_then(|c| c.shards.get(model.cluster_shards.row))
                .map(|s| {
                    (
                        String::from("shard summary"),
                        format!("shard {} slots {}..{}", s.shard, s.base_slot, s.last_slot),
                    )
                }),
            ClusterFocus::Peers => model
                .node()
                .and_then(|n| n.cluster.as_ref())
                .and_then(|c| c.peers.get(model.cluster_peers.row))
                .map(|p| (String::from("peer address"), p.addr.clone())),
        },
        Screen::Tap => model
            .filtered_stream()
            .get(model.tap_events.row)
            .map(|entry| {
                if let Some(tid) = &entry.trace_id {
                    (String::from("OTel trace_id"), tid.clone())
                } else {
                    (String::from("event payload"), entry.detail.clone())
                }
            }),
        Screen::Agents => model
            .node()
            .and_then(|n| n.agents.as_ref())
            .and_then(|a| a.runs.get(model.agents_runs.row))
            .map(|run| {
                if let Some(tid) = &run.trace_id {
                    (String::from("OTel trace_id"), tid.clone())
                } else {
                    (String::from("agent run ID"), run.run_id.clone())
                }
            }),
        Screen::Channels => match model.channels_focus {
            ChannelsFocus::Channels => model
                .node()
                .and_then(|n| n.channels.as_ref())
                .and_then(|c| c.channels.get(model.channels_list.row))
                .map(|ch| (String::from("channel name"), ch.channel.clone())),
            ChannelsFocus::Streams => model
                .node()
                .and_then(|n| n.channels.as_ref())
                .and_then(|c| c.streams.get(model.channels_streams.row))
                .map(|st| (String::from("stream ID"), st.stream_id.clone())),
            ChannelsFocus::Links => model
                .node()
                .and_then(|n| n.channels.as_ref())
                .and_then(|c| c.linked_accounts.get(model.channels_links.row))
                .map(|l| (String::from("linked account"), l.account_id.clone())),
        },
    };

    if let Some((label, text)) = payload {
        cmds.push(Command::CopyClipboard { label, text });
    } else {
        model.set_toast("Nothing selected to copy", Tone::Muted);
    }
}

fn handle_active_poll_finished(
    model: &mut Model,
    node_id: u64,
    result: Result<Box<ActivePollData>, String>,
    cmds: &mut Vec<Command>,
) {
    if Some(node_id) == model.active_node_id() {
        model.active_poll_in_flight = false;
    }
    let Some(node) = model.node_by_id_mut(node_id) else {
        return;
    };
    node.connecting = false;
    match result {
        Ok(data) => {
            node.connected = true;
            node.last_error = None;
            node.summary = Some(data.summary);
            if let Some(actors) = data.actors {
                node.actors = Some(actors);
            }
            if let Some(routes) = data.routes {
                node.routes = Some(routes);
            }
            if let Some(audit) = data.audit {
                node.audit = audit;
            }
            if let Some(durable) = data.durable {
                node.durable = Some(durable);
            }
            if let Some(cluster) = data.cluster {
                node.cluster = Some(cluster);
            }
            if let Some(agents) = data.agents {
                node.agents = Some(agents);
            }
            if let Some(channels) = data.channels {
                node.channels = Some(channels);
            }
            if let Some(detail) = data.actor_detail {
                node.actor_detail = Some(detail);
            }
            node.push_metrics_sample();

            if Some(node_id) == model.active_node_id() {
                if let Some(wanted) = model.pending_actor_select.clone()
                    && let Some(row) = model
                        .node()
                        .and_then(|n| n.actors.as_ref())
                        .and_then(|list| list.actors.iter().position(|a| a.key == wanted))
                {
                    model.actors_list.select(row);
                    model.pending_actor_select = None;
                    fetch_selected_actor(model, cmds);
                }
                model.clamp_selections();
            }
        }
        Err(err) => {
            node.connected = false;
            node.last_error = Some(err);
        }
    }
}

fn execute_pending_action(model: &Model, action: PendingAction, cmds: &mut Vec<Command>) {
    let Some(node) = model.node() else {
        return;
    };
    let node_id = node.id;
    let target = node.target.clone();
    match action {
        PendingAction::EvictActor(key) => {
            cmds.push(Command::EvictActor {
                node_id,
                target,
                key,
            });
        }
        PendingAction::ResetState {
            key,
            expected_revision,
        } => {
            cmds.push(Command::ResetState {
                node_id,
                target,
                key,
                expected_revision,
            });
        }
        PendingAction::CompactShard(shard) => {
            cmds.push(Command::CompactShard {
                node_id,
                target,
                shard,
            });
        }
        PendingAction::DrainNode => {
            cmds.push(Command::DrainNode { node_id, target });
        }
        PendingAction::UndrainNode => {
            cmds.push(Command::UndrainNode { node_id, target });
        }
        PendingAction::ReconfigureVoters { shard, new_voters } => {
            cmds.push(Command::ReconfigureVoters {
                node_id,
                target,
                shard,
                new_voters,
            });
        }
        PendingAction::HitlDecision {
            run_id,
            approval_id,
            approve,
            ..
        } => {
            cmds.push(Command::DecideHitl {
                node_id,
                target,
                run_id,
                approval_id,
                approve,
            });
        }
        PendingAction::ForkAgentRun { run_id, up_to_step } => {
            cmds.push(Command::ForkAgentRun {
                node_id,
                target,
                run_id,
                up_to_step,
            });
        }
    }
}

fn prompt_hitl_decision(model: &mut Model, approve: bool) {
    let Some(node) = model.node() else {
        return;
    };
    let allow = node.summary.as_ref().is_some_and(|s| s.allow_mutations);
    if !allow {
        model.set_toast(
            "Node is read-only (allow_mutations = false); HITL decision denied",
            Tone::Warn,
        );
        return;
    }
    let pending = node
        .agents
        .as_ref()
        .and_then(|a| a.runs.get(model.agents_runs.row))
        .and_then(|r| {
            r.pending_hitl
                .as_ref()
                .map(|h| (r.run_id.clone(), h.approval_id.clone(), h.tool_name.clone()))
        });
    let Some((run_id, approval_id, tool_name)) = pending else {
        model.set_toast(
            "Selected agent run has no pending HITL approval",
            Tone::Muted,
        );
        return;
    };
    let verb = if approve { "Approve" } else { "Reject" };
    model.modal = Some(Modal::Confirm {
        title: format!("HITL {verb} Tool Call"),
        prompt: format!("{verb} tool `{tool_name}` on run `{run_id}` (approval `{approval_id}`)?"),
        action: PendingAction::HitlDecision {
            run_id,
            approval_id,
            tool_name,
            approve,
        },
    });
}

fn prompt_fork_agent_run(model: &mut Model) {
    let Some(node) = model.node() else {
        return;
    };
    let allow = node.summary.as_ref().is_some_and(|s| s.allow_mutations);
    if !allow {
        model.set_toast(
            "Node is read-only (allow_mutations = false); fork/replay denied",
            Tone::Warn,
        );
        return;
    }
    let Some(run) = node
        .agents
        .as_ref()
        .and_then(|a| a.runs.get(model.agents_runs.row))
    else {
        model.set_toast("Select an agent run first to fork/replay", Tone::Muted);
        return;
    };
    let max_step = run.steps.saturating_sub(1);
    let selected_step = u32::try_from(model.agents_trace.row)
        .unwrap_or(0)
        .min(max_step);
    let run_id = run.run_id.clone();
    model.modal = Some(Modal::Confirm {
        title: String::from("Time-Travel Fork & Replay"),
        prompt: format!(
            "Fork run `{run_id}` into a new branch preserving steps 0..={selected_step} and replay?"
        ),
        action: PendingAction::ForkAgentRun {
            run_id,
            up_to_step: selected_step,
        },
    });
}

fn apply_reconcile_option(
    model: &Model,
    effect: UnknownEffectInfo,
    selected: usize,
    cmds: &mut Vec<Command>,
) {
    let Some(node) = model.node() else {
        return;
    };
    let action = match selected {
        0 => ReconcileAction::ConfirmDelivered,
        1 => ReconcileAction::RequeuePending,
        _ => ReconcileAction::MarkFailed,
    };
    cmds.push(Command::ReconcileEffect {
        node_id: node.id,
        target: node.target.clone(),
        effect,
        action,
    });
}

fn execute_palette_command(model: &mut Model, command: PaletteCommand, cmds: &mut Vec<Command>) {
    match command {
        PaletteCommand::GoScreen(Screen::Hub) => {
            if model.screen != Screen::Hub {
                model.push_history();
                model.screen = Screen::Hub;
            }
        }
        PaletteCommand::GoScreen(screen) => navigate_to(model, screen, true, cmds),
        PaletteCommand::SelectNode(idx) => {
            if idx < model.nodes.len() && idx != model.active_node {
                switch_node(model, idx, cmds);
            }
        }
        PaletteCommand::OpenAddNode => open_add_node_modal(model, String::new()),
        PaletteCommand::ToggleDemo => toggle_demo(model, cmds),
        PaletteCommand::RefreshNow => {
            model.active_poll_in_flight = false;
            schedule_active_poll(model, cmds);
            model.set_toast("Refreshing active node…", Tone::Accent);
        }
        PaletteCommand::ToggleMotion => {
            if model.color_enabled {
                model.motion_enabled = !model.motion_enabled;
                model.set_toast(
                    if model.motion_enabled {
                        "Transitions enabled"
                    } else {
                        "Transitions disabled"
                    },
                    Tone::Accent,
                );
            } else {
                model.set_toast("Motion disabled under NO_COLOR mode", Tone::Warn);
            }
        }
        PaletteCommand::JumpActor(key) => jump_to_actor(model, key, cmds),
        PaletteCommand::JumpRoute(path) => jump_to_actors_search(model, path, cmds),
        PaletteCommand::ToggleTapPause => {
            model.tap_paused = !model.tap_paused;
            model.set_toast(
                if model.tap_paused {
                    "Live Tap paused"
                } else {
                    "Live Tap resumed"
                },
                Tone::Accent,
            );
        }
        PaletteCommand::SwitchGlobalEvents => {
            model.tap_target = None;
            model.stream_entries.clear();
            model.tap_events = Cursor::default();
            model.tap_follow = true;
            if let Some(node) = model.node() {
                cmds.push(Command::StartStream {
                    node_id: node.id,
                    target: node.target.clone(),
                    actor_key: None,
                });
            }
            model.set_toast("Subscribed to global /_relega/events", Tone::Accent);
        }
        PaletteCommand::OpenHelp => {
            model.modal = Some(Modal::Help {
                scroll: Cursor::default(),
            });
        }
        PaletteCommand::OpenStateEditor => open_state_editor(model),
        PaletteCommand::OpenExternalEditor => open_external_editor(model, cmds),
        PaletteCommand::OpenInjectEvent => {
            if let Some(key) = model.selected_actor_key() {
                model.modal = Some(Modal::InjectEvent {
                    key,
                    buffer: String::from("{}"),
                    high_priority: false,
                    validation_error: None,
                });
            }
        }
        PaletteCommand::TapSelectedActor => tap_selected_actor(model, cmds),
        PaletteCommand::OpenReproducer => open_reproducer(model),
        PaletteCommand::CopyCurrent => copy_current(model, cmds),
        PaletteCommand::PromptResetState => prompt_reset_state(model),
        PaletteCommand::PromptEvictActor => prompt_evict_actor(model),
        PaletteCommand::UnquarantineActor => unquarantine_actor(model, cmds),
        PaletteCommand::CancelWait => cancel_wait(model, cmds),
        PaletteCommand::PromptCompactShard => prompt_compact_shard(model),
        PaletteCommand::PromptDrainToggle => prompt_drain_toggle(model),
        PaletteCommand::OpenReconfigureVoters => open_reconfigure_voters(model),
        PaletteCommand::TriggerShardSync => trigger_shard_sync(model, cmds),
        PaletteCommand::OpenClusterReproducer => open_cluster_reproducer(model, cmds),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single modal keyboard state-transition dispatcher across all overlay variants"
)]
fn handle_modal_key(model: &mut Model, key: KeyEvent, cmds: &mut Vec<Command>) {
    let Some(active_modal) = model.modal.take() else {
        return;
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match active_modal {
        Modal::Help { mut scroll } => match key.code {
            KeyCode::Esc | KeyCode::Char('?' | 'q') | KeyCode::Enter => {}
            code => {
                scroll.move_key(code, 42, false);
                model.modal = Some(Modal::Help { scroll });
            }
        },
        Modal::CommandPalette {
            mut query,
            mut cursor,
        } => {
            let items = model.palette_items(&query);
            match key.code {
                KeyCode::Esc => {}
                KeyCode::Char('p') if ctrl => {}
                KeyCode::Enter => {
                    if let Some(entry) = items.get(cursor.row).cloned() {
                        execute_palette_command(model, entry.command, cmds);
                    }
                }
                KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                    cursor.move_key(key.code, items.len(), true);
                    model.modal = Some(Modal::CommandPalette { query, cursor });
                }
                KeyCode::Char('k') if ctrl => {
                    cursor.move_key(KeyCode::Up, items.len(), true);
                    model.modal = Some(Modal::CommandPalette { query, cursor });
                }
                KeyCode::Char('j') if ctrl => {
                    cursor.move_key(KeyCode::Down, items.len(), true);
                    model.modal = Some(Modal::CommandPalette { query, cursor });
                }
                KeyCode::Backspace => {
                    query.pop();
                    cursor = Cursor::default();
                    model.modal = Some(Modal::CommandPalette { query, cursor });
                }
                KeyCode::Char(c) if !ctrl => {
                    query.push(c);
                    cursor = Cursor::default();
                    model.modal = Some(Modal::CommandPalette { query, cursor });
                }
                _ => {
                    model.modal = Some(Modal::CommandPalette { query, cursor });
                }
            }
        }
        Modal::Search { target, mut buffer } => match key.code {
            KeyCode::Esc => {}
            KeyCode::Enter => match target {
                SearchTarget::Tap => {
                    model.tap_filter = buffer;
                    model.tap_events = Cursor::default();
                    model.tap_payload = Cursor::default();
                }
                SearchTarget::Actors => {
                    model.actor_search = buffer;
                    model.actors_list = Cursor::default();
                    model.active_poll_in_flight = false;
                    schedule_active_poll(model, cmds);
                }
            },
            KeyCode::Backspace => {
                buffer.pop();
                model.modal = Some(Modal::Search { target, buffer });
            }
            KeyCode::Char(c) if !ctrl => {
                buffer.push(c);
                model.modal = Some(Modal::Search { target, buffer });
            }
            _ => {
                model.modal = Some(Modal::Search { target, buffer });
            }
        },
        Modal::AddNode {
            mut url,
            mut token,
            mut field,
            mut error,
        } => match key.code {
            KeyCode::Esc => {}
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Down | KeyCode::Up => {
                field = match field {
                    AddNodeField::Url => AddNodeField::Token,
                    AddNodeField::Token => AddNodeField::Url,
                };
                model.modal = Some(Modal::AddNode {
                    url,
                    token,
                    field,
                    error,
                });
            }
            KeyCode::Enter => match parse_node_endpoint(&url) {
                Ok(endpoint) => {
                    let trimmed_token = token.trim();
                    let target = NodeTarget {
                        label: endpoint.display_label(),
                        endpoint,
                        token: (!trimmed_token.is_empty()).then(|| trimmed_token.to_owned()),
                    };
                    let id = alloc_node_id(model);
                    let label = target.label.clone();
                    model.nodes.push(NodeSlot::new(id, target, false));
                    let idx = model.nodes.len() - 1;
                    switch_node(model, idx, cmds);
                    model.set_toast(format!("Added node {label}"), Tone::Ok);
                }
                Err(msg) => {
                    error = Some(msg);
                    model.modal = Some(Modal::AddNode {
                        url,
                        token,
                        field,
                        error,
                    });
                }
            },
            KeyCode::Backspace => {
                match field {
                    AddNodeField::Url => {
                        url.pop();
                    }
                    AddNodeField::Token => {
                        token.pop();
                    }
                }
                error = None;
                model.modal = Some(Modal::AddNode {
                    url,
                    token,
                    field,
                    error,
                });
            }
            KeyCode::Char(c) if !ctrl => {
                match field {
                    AddNodeField::Url => url.push(c),
                    AddNodeField::Token => token.push(c),
                }
                error = None;
                model.modal = Some(Modal::AddNode {
                    url,
                    token,
                    field,
                    error,
                });
            }
            _ => {
                model.modal = Some(Modal::AddNode {
                    url,
                    token,
                    field,
                    error,
                });
            }
        },
        Modal::Reproducer {
            title,
            code,
            mut scroll,
        } => match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {}
            KeyCode::Char('y') => {
                cmds.push(Command::CopyClipboard {
                    label: String::from("Rust reproducer"),
                    text: code.clone(),
                });
                model.modal = Some(Modal::Reproducer {
                    title,
                    code,
                    scroll,
                });
            }
            code_key => {
                let len = code.lines().count();
                scroll.move_key(code_key, len, false);
                model.modal = Some(Modal::Reproducer {
                    title,
                    code,
                    scroll,
                });
            }
        },
        Modal::Confirm {
            title,
            prompt,
            action,
        } => match key.code {
            KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
                execute_pending_action(model, action, cmds);
            }
            KeyCode::Char('n' | 'N') | KeyCode::Esc => {}
            _ => {
                model.modal = Some(Modal::Confirm {
                    title,
                    prompt,
                    action,
                });
            }
        },
        Modal::Reconcile {
            effect,
            mut selected,
        } => match key.code {
            KeyCode::Esc => {}
            KeyCode::Down | KeyCode::Char('j') => {
                selected = (selected + 1) % 3;
                model.modal = Some(Modal::Reconcile { effect, selected });
            }
            KeyCode::Up | KeyCode::Char('k') => {
                selected = (selected + 2) % 3;
                model.modal = Some(Modal::Reconcile { effect, selected });
            }
            KeyCode::Enter => apply_reconcile_option(model, effect, selected, cmds),
            _ => {
                model.modal = Some(Modal::Reconcile { effect, selected });
            }
        },
        Modal::InjectEvent {
            key: target_key,
            mut buffer,
            mut high_priority,
            mut validation_error,
        } => match key.code {
            KeyCode::Esc => {}
            KeyCode::Tab => {
                high_priority = !high_priority;
                model.modal = Some(Modal::InjectEvent {
                    key: target_key,
                    buffer,
                    high_priority,
                    validation_error,
                });
            }
            KeyCode::Enter => match serde_json::from_str::<Value>(&buffer) {
                Ok(event) => {
                    if let Some(node) = model.node() {
                        cmds.push(Command::InjectEvent {
                            node_id: node.id,
                            target: node.target.clone(),
                            key: target_key,
                            event,
                            high_priority,
                        });
                    }
                }
                Err(err) => {
                    validation_error = Some(err.to_string());
                    model.modal = Some(Modal::InjectEvent {
                        key: target_key,
                        buffer,
                        high_priority,
                        validation_error,
                    });
                }
            },
            KeyCode::Backspace => {
                buffer.pop();
                validation_error = serde_json::from_str::<Value>(&buffer)
                    .err()
                    .map(|e| e.to_string());
                model.modal = Some(Modal::InjectEvent {
                    key: target_key,
                    buffer,
                    high_priority,
                    validation_error,
                });
            }
            KeyCode::Char(c) if !ctrl => {
                buffer.push(c);
                validation_error = serde_json::from_str::<Value>(&buffer)
                    .err()
                    .map(|e| e.to_string());
                model.modal = Some(Modal::InjectEvent {
                    key: target_key,
                    buffer,
                    high_priority,
                    validation_error,
                });
            }
            _ => {
                model.modal = Some(Modal::InjectEvent {
                    key: target_key,
                    buffer,
                    high_priority,
                    validation_error,
                });
            }
        },
        Modal::StateEditor {
            key: target_key,
            revision,
            mut lines,
            mut row,
            mut col,
            mut scroll_top,
            mut scroll_left,
            mut mode,
            mut validation_error,
        } => {
            if ctrl && key.code == KeyCode::Char('s') {
                let joined = lines.join("\n");
                match serde_json::from_str::<Value>(&joined) {
                    Ok(state) => {
                        if let Some(node) = model.node() {
                            cmds.push(Command::ApplyStatePatch {
                                node_id: node.id,
                                target: node.target.clone(),
                                key: target_key,
                                expected_revision: Some(revision),
                                mode,
                                state,
                            });
                        }
                        return;
                    }
                    Err(err) => {
                        validation_error = Some(err.to_string());
                        model.modal = Some(Modal::StateEditor {
                            key: target_key,
                            revision,
                            lines,
                            row,
                            col,
                            scroll_top,
                            scroll_left,
                            mode,
                            validation_error,
                        });
                        return;
                    }
                }
            }
            if ctrl && key.code == KeyCode::Char('m') {
                mode = match mode {
                    PatchMode::Replace => PatchMode::Merge,
                    PatchMode::Merge => PatchMode::Replace,
                };
                model.modal = Some(Modal::StateEditor {
                    key: target_key,
                    revision,
                    lines,
                    row,
                    col,
                    scroll_top,
                    scroll_left,
                    mode,
                    validation_error,
                });
                return;
            }
            if ctrl && key.code == KeyCode::Char('f') {
                let joined = lines.join("\n");
                match serde_json::from_str::<Value>(&joined) {
                    Ok(parsed) => {
                        if let Ok(pretty) = serde_json::to_string_pretty(&parsed) {
                            lines = pretty.lines().map(ToOwned::to_owned).collect();
                            if lines.is_empty() {
                                lines.push(String::from("{}"));
                            }
                            row = row.min(lines.len().saturating_sub(1));
                            col = col.min(lines[row].chars().count());
                            validation_error = None;
                        }
                    }
                    Err(err) => {
                        validation_error = Some(err.to_string());
                    }
                }
                model.modal = Some(Modal::StateEditor {
                    key: target_key,
                    revision,
                    lines,
                    row,
                    col,
                    scroll_top,
                    scroll_left,
                    mode,
                    validation_error,
                });
                return;
            }
            match key.code {
                KeyCode::Esc => return,
                KeyCode::Up => {
                    row = row.saturating_sub(1);
                    col = col.min(lines[row].chars().count());
                }
                KeyCode::Down => {
                    row = (row + 1).min(lines.len().saturating_sub(1));
                    col = col.min(lines[row].chars().count());
                }
                KeyCode::PageUp => {
                    row = row.saturating_sub(12);
                    col = col.min(lines[row].chars().count());
                }
                KeyCode::PageDown => {
                    row = (row + 12).min(lines.len().saturating_sub(1));
                    col = col.min(lines[row].chars().count());
                }
                KeyCode::Left => col = col.saturating_sub(1),
                KeyCode::Right => col = (col + 1).min(lines[row].chars().count()),
                KeyCode::Home => col = 0,
                KeyCode::End => col = lines[row].chars().count(),
                KeyCode::Tab => {
                    let idx = char_to_byte_idx(&lines[row], col);
                    lines[row].insert_str(idx, "  ");
                    col += 2;
                }
                KeyCode::Enter => {
                    let split_at = char_to_byte_idx(&lines[row], col);
                    let rest = lines[row].split_off(split_at);
                    row += 1;
                    lines.insert(row, rest);
                    col = 0;
                }
                KeyCode::Backspace => {
                    if col > 0 {
                        let start = char_to_byte_idx(&lines[row], col - 1);
                        let end = char_to_byte_idx(&lines[row], col);
                        lines[row].replace_range(start..end, "");
                        col -= 1;
                    } else if row > 0 {
                        let tail = lines.remove(row);
                        row -= 1;
                        col = lines[row].chars().count();
                        lines[row].push_str(&tail);
                    }
                }
                KeyCode::Delete => {
                    let char_len = lines[row].chars().count();
                    if col < char_len {
                        let start = char_to_byte_idx(&lines[row], col);
                        let end = char_to_byte_idx(&lines[row], col + 1);
                        lines[row].replace_range(start..end, "");
                    } else if row + 1 < lines.len() {
                        let next_line = lines.remove(row + 1);
                        lines[row].push_str(&next_line);
                    }
                }
                KeyCode::Char(c) if !ctrl => {
                    let idx = char_to_byte_idx(&lines[row], col);
                    lines[row].insert(idx, c);
                    col += 1;
                }
                _ => {}
            }
            if row < scroll_top {
                scroll_top = row;
            }
            if col < scroll_left {
                scroll_left = col;
            }
            let joined = lines.join("\n");
            validation_error = serde_json::from_str::<Value>(&joined)
                .err()
                .map(|e| e.to_string());
            model.modal = Some(Modal::StateEditor {
                key: target_key,
                revision,
                lines,
                row,
                col,
                scroll_top,
                scroll_left,
                mode,
                validation_error,
            });
        }
        Modal::ReconfigureVoters {
            shard,
            current_voters,
            known_peers,
            mut buffer,
            mut error,
        } => match key.code {
            KeyCode::Esc => {}
            KeyCode::Enter => match parse_voter_list(&buffer) {
                Ok(new_voters) => {
                    if new_voters == current_voters {
                        error = Some(String::from("Target voter set matches current voters"));
                        model.modal = Some(Modal::ReconfigureVoters {
                            shard,
                            current_voters,
                            known_peers,
                            buffer,
                            error,
                        });
                    } else {
                        let quorum_note = if new_voters.len() % 2 == 0 {
                            " (warning: even voter count reduces fault tolerance)"
                        } else {
                            ""
                        };
                        model.modal = Some(Modal::Confirm {
                            title: format!("Reconfigure Shard {shard} Voters"),
                            prompt: format!(
                                "Execute two-phase Joint Consensus on shard {shard}: {current_voters:?} -> {new_voters:?}{quorum_note}?"
                            ),
                            action: PendingAction::ReconfigureVoters { shard, new_voters },
                        });
                    }
                }
                Err(msg) => {
                    error = Some(msg);
                    model.modal = Some(Modal::ReconfigureVoters {
                        shard,
                        current_voters,
                        known_peers,
                        buffer,
                        error,
                    });
                }
            },
            KeyCode::Backspace => {
                buffer.pop();
                error = None;
                model.modal = Some(Modal::ReconfigureVoters {
                    shard,
                    current_voters,
                    known_peers,
                    buffer,
                    error,
                });
            }
            KeyCode::Char(c) if !ctrl && (c.is_ascii_digit() || c == ',' || c == ' ') => {
                buffer.push(c);
                error = None;
                model.modal = Some(Modal::ReconfigureVoters {
                    shard,
                    current_voters,
                    known_peers,
                    buffer,
                    error,
                });
            }
            _ => {
                model.modal = Some(Modal::ReconfigureVoters {
                    shard,
                    current_voters,
                    known_peers,
                    buffer,
                    error,
                });
            }
        },
    }
}

fn parse_voter_list(raw: &str) -> Result<Vec<u64>, String> {
    let mut voters = Vec::new();
    for token in raw.split([',', ' ']).filter(|s| !s.is_empty()) {
        let id = token
            .parse::<u64>()
            .map_err(|_| format!("invalid node ID `{token}` (expected positive integer)"))?;
        if id == 0 {
            return Err(String::from("voter node IDs must be >= 1"));
        }
        if voters.contains(&id) {
            return Err(format!("duplicate voter node ID `{id}`"));
        }
        voters.push(id);
    }
    if voters.is_empty() {
        return Err(String::from("voter list cannot be empty (e.g. `1, 2, 3`)"));
    }
    voters.sort_unstable();
    Ok(voters)
}

fn parse_node_endpoint(raw: &str) -> Result<Endpoint, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(String::from(
            "Enter an HTTP URL (e.g. http://127.0.0.1:9091) or UDS path",
        ));
    }
    #[cfg(all(feature = "native", unix))]
    if let Some(path) = trimmed.strip_prefix("uds://") {
        if path.is_empty() {
            return Err(String::from("Unix socket path cannot be empty"));
        }
        return Ok(Endpoint::Uds {
            path: PathBuf::from(path),
        });
    }
    #[cfg(all(feature = "native", unix))]
    if trimmed.starts_with('/') || trimmed.starts_with("./") {
        return Ok(Endpoint::Uds {
            path: PathBuf::from(trimmed),
        });
    }
    Endpoint::parse_http_url(trimmed).map_err(|e| e.to_string())
}

fn selected_state_lines(model: &Model) -> usize {
    model
        .node()
        .and_then(|n| n.actor_detail.as_ref())
        .and_then(|d| serde_json::to_string_pretty(&d.state).ok())
        .map_or(0, |json| json.lines().count())
}

fn selected_tap_payload_lines(model: &Model) -> usize {
    model
        .filtered_stream()
        .get(model.tap_events.row)
        .map_or(0, |entry| entry.detail.lines().count())
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map_or(s.len(), |(byte_idx, _)| byte_idx)
}

#[cfg(test)]
mod tests {
    use relega_inspect_wire::wire::PatchMode;

    use super::update;
    use crate::event::{KeyCode, KeyEvent, KeyModifiers};
    use crate::model::{Modal, Model, ModelConfig, Screen};
    use crate::mouse::ScrollPane;
    use crate::msg::{Command, Msg};
    use crate::target::{Endpoint, NodeTarget, SseMessage};

    fn sample_target(port: u16) -> NodeTarget {
        NodeTarget {
            label: format!("127.0.0.1:{port}"),
            endpoint: Endpoint::Tcp {
                host: String::from("127.0.0.1"),
                port,
            },
            token: None,
        }
    }

    #[test]
    fn demo_lifecycle_starts_switches_and_stops_cleanly() {
        let mut model = Model::new(vec![sample_target(9091)], ModelConfig::default());
        let start_cmds = update(&mut model, Msg::ToggleDemo);
        assert!(model.demo_starting);
        assert!(start_cmds.iter().any(|c| matches!(c, Command::StartDemo)));

        let started_cmds = update(&mut model, Msg::DemoStarted(Ok(sample_target(19091))));
        assert!(!model.demo_starting);
        assert!(model.demo_running);
        assert_eq!(model.nodes.len(), 2);
        assert_eq!(model.active_node, 1);
        assert!(
            started_cmds
                .iter()
                .any(|c| matches!(c, Command::StartStream { .. }))
        );

        let stop_cmds = update(&mut model, Msg::ToggleDemo);
        assert!(!model.demo_running);
        assert_eq!(model.nodes.len(), 1);
        assert_eq!(model.active_node, 0);
        assert!(stop_cmds.iter().any(|c| matches!(c, Command::StopDemo)));
    }

    #[test]
    fn tap_wheel_up_pauses_auto_follow_and_jump_end_resumes() {
        let mut model = Model::new(vec![sample_target(9091)], ModelConfig::default());
        model.screen = Screen::Tap;
        let node_id = model.active_node_id().expect("node");
        for i in 0..10 {
            let _ = update(
                &mut model,
                Msg::SseReceived {
                    node_id,
                    message: SseMessage::Notice(format!("event-{i}")),
                },
            );
        }
        assert!(model.tap_follow);
        assert_eq!(model.tap_events.row, 9);

        let _ = update(
            &mut model,
            Msg::Wheel {
                pane: ScrollPane::TapEvents,
                rows: -3,
            },
        );
        assert!(!model.tap_follow);

        let _ = update(&mut model, Msg::JumpTapEnd);
        assert!(model.tap_follow);
        assert_eq!(model.tap_events.row, 9);
    }

    #[test]
    fn state_editor_formats_indents_and_rejects_invalid_json() {
        let mut model = Model::new(vec![sample_target(9091)], ModelConfig::default());
        model.modal = Some(Modal::StateEditor {
            key: String::from("order-1"),
            revision: 3,
            lines: vec![String::from("{\"a\":1}")],
            row: 0,
            col: 0,
            scroll_top: 0,
            scroll_left: 0,
            mode: PatchMode::Replace,
            validation_error: None,
        });

        // Ctrl+F pretty-prints compact JSON.
        let _ = update(
            &mut model,
            Msg::ModalKey(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL)),
        );
        let Some(Modal::StateEditor { lines, .. }) = &model.modal else {
            panic!("editor should remain open");
        };
        assert!(lines.len() >= 3, "expected pretty-printed multi-line JSON");

        // Typing invalid token prevents Ctrl+S from emitting a patch command.
        let _ = update(
            &mut model,
            Msg::ModalKey(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE)),
        );
        let cmds = update(
            &mut model,
            Msg::ModalKey(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
        );
        assert!(cmds.is_empty());
        assert!(matches!(
            &model.modal,
            Some(Modal::StateEditor {
                validation_error: Some(_),
                ..
            })
        ));
    }

    #[test]
    fn add_node_rejects_empty_endpoint_inline() {
        let mut model = Model::new(vec![sample_target(9091)], ModelConfig::default());
        let _ = update(&mut model, Msg::OpenAddNode);
        let cmds = update(
            &mut model,
            Msg::ModalKey(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        assert!(cmds.is_empty());
        assert!(matches!(
            &model.modal,
            Some(Modal::AddNode { error: Some(_), .. })
        ));
    }

    #[test]
    fn agents_screen_fork_prompts_and_emits_fork_command() {
        use relega_inspect_wire::wire::{
            AgentRunSummaryWire, AgentStepTraceWire, AgentsSnapshotWire, HealthSnapshot,
            NodeSummaryResponse, RegistrySummaryWire,
        };

        let mut model = Model::new(vec![sample_target(9091)], ModelConfig::default());
        model.screen = Screen::Agents;
        let node = model.node_mut().expect("node");
        node.summary = Some(NodeSummaryResponse {
            node_name: String::from("test-node"),
            uptime_ms: 1_000,
            allow_mutations: true,
            has_durable: true,
            has_cluster: false,
            has_agents: true,
            has_channels: false,
            health: HealthSnapshot {
                status: String::from("healthy"),
                sessions: 1,
                in_flight: 0,
                limit: 32,
            },
            registry: RegistrySummaryWire {
                active_actors: 1,
                busy_actors: 0,
                quarantined_keys: 0,
                in_flight: 0,
                max_in_flight: 32,
                max_actors: 1024,
                total_queued_turns: 0,
                max_queue_depth: 0,
                active_waits: 0,
                active_timers: 0,
                stages: Vec::new(),
            },
        });
        node.agents = Some(AgentsSnapshotWire {
            runs: vec![AgentRunSummaryWire {
                run_id: String::from("run-42"),
                agent_id: String::from("support"),
                actor_key: String::from("tg:1:42"),
                model: String::from("gpt-4o-mini"),
                status: String::from("completed"),
                steps: 2,
                max_steps: 8,
                input_tokens: 120,
                output_tokens: 40,
                max_tokens: 10_000,
                cost_microdollars: 250,
                max_cost_microdollars: 100_000,
                trace_id: None,
                pending_hitl: None,
                trace: vec![
                    AgentStepTraceWire {
                        step_id: String::from("llm_0"),
                        kind: String::from("llm"),
                        summary: String::from("tool call"),
                        status: String::from("completed"),
                        input_tokens: 60,
                        output_tokens: 20,
                        cost_microdollars: 125,
                        latency_ms: 100,
                    },
                    AgentStepTraceWire {
                        step_id: String::from("llm_1"),
                        kind: String::from("llm"),
                        summary: String::from("final answer"),
                        status: String::from("completed"),
                        input_tokens: 60,
                        output_tokens: 20,
                        cost_microdollars: 125,
                        latency_ms: 90,
                    },
                ],
                updated_at_ms: 2_000,
            }],
            mcp_servers: Vec::new(),
        });
        model.agents_trace.select(1);

        let _ = update(&mut model, Msg::PromptForkAgentRun);
        assert!(matches!(&model.modal, Some(Modal::Confirm { .. })));

        let cmds = update(
            &mut model,
            Msg::ModalKey(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)),
        );
        assert!(cmds.iter().any(|c| matches!(
            c,
            Command::ForkAgentRun {
                run_id,
                up_to_step: 1,
                ..
            } if run_id == "run-42"
        )));
    }
}
