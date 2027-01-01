//! Deterministic multi-node Relega simulation world bridging pure
//! `relega-observer` MVU commands onto real `relega-cluster::sim::Network`,
//! `relega-storage::MemoryDurableHost`, and virtual actor/route/agent/channel state.

#![forbid(unsafe_code)]

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use relega_cluster::sim::Network;
use relega_cluster::{ChatKey, Command as ClusterCommand, Replica, Worker};
use relega_core::messaging::DeliveryPolicy;
use relega_inspect_wire::reproducer::{export_actor_reproducer, export_cluster_reproducer};
use relega_inspect_wire::wire::{
    ActorDetailResponse, ActorRowWire, ActorsListResponse, AgentStepTraceWire, AgentsSnapshotWire,
    AuditEntry, ChannelsSnapshotWire, HealthSnapshot, NodeSummaryResponse, PatchMode,
    QuarantinedWire, RegistrySummaryWire, RoutesResponse, RuntimeEventWire, StageCountWire,
    TapEventWire, TurnRecordWire,
};
use relega_inspect_wire::{ClusterTopology, PeerTopologyView, ShardTopology};
use relega_observer::model::{DurableFocus, HeatmapSort, Modal, Model, Screen};
use relega_observer::msg::{ActivePollData, Command, Msg};
use relega_observer::target::{ActorsQueryParams, Endpoint, NodeTarget, SseMessage};
use relega_observer::update::update;
use relega_storage::{
    AdmitRequest, Clock as _, ManualClock, MemoryDurableHost, OutboxSpec, TurnCommit,
    TurnCommitKind,
};
use serde_json::{Value, json};

use crate::evaluator::screen_slug;
use crate::scenarios;
#[cfg(target_arch = "wasm32")]
use crate::wasm::copy_browser_clipboard;

const MAX_COMMAND_STEPS: usize = 64;

/// Simulated actor record backing `2:Actors` inside the browser workstation.
#[derive(Clone, Debug)]
pub struct SimActor {
    /// Wire actor inspection row.
    pub row: ActorRowWire,
    /// Current JSON state snapshot.
    pub state: Value,
    /// Initial JSON state used by `ResetState`.
    pub initial_state: Value,
    /// Recent Flight Recorder turn entries.
    pub recorder: Vec<TurnRecordWire>,
}

/// Progress tracker inspected by [`crate::evaluator::evaluate`] to verify
/// incident goals against real operator interactions.
#[expect(
    clippy::struct_excessive_bools,
    reason = "flat checklist milestone flags tracked independently across 10 incident scenarios"
)]
#[derive(Clone, Debug, Default)]
pub struct Tracker {
    /// True once the user switches away from the initial active node.
    pub switched_node: bool,
    /// Lowercase screen slugs visited during this session.
    pub visited_screens: BTreeSet<String>,
    /// True once the user navigated to `2:Actors` via Command Palette.
    pub used_palette_to_actors: bool,
    /// True once `order-bad` was selected on `2:Actors`.
    pub selected_order_bad: bool,
    /// True once the actor Rust Reproducer modal opened for `order-bad`.
    pub exported_actor_repro: bool,
    /// True once the Cluster Reproducer modal opened on `5:Cluster`.
    pub exported_cluster_repro: bool,
    /// True once Exhausted Inboxes was focused on `4:Durable`.
    pub focused_durable_exhausted: bool,
    /// True once Stream Subscriptions was focused on `4:Durable`.
    pub focused_durable_subs: bool,
    /// True once Live Route Heatmap was sorted by errors on `3:Routes`.
    pub sorted_heatmap_errors: bool,
    /// True once the active node was switched to `node-3`.
    pub visited_node_3: bool,
    /// True once `TriggerShardSync` ran on `node-3`.
    pub triggered_sync_on_node3: bool,
    /// True once `CompactShard` compacted shard 0.
    pub compacted_shard0: bool,
    /// True once a pending HITL approval was settled on `7:Agents`.
    pub decided_hitl: bool,
    /// Actor keys unquarantined by operator action.
    pub unquarantined_keys: BTreeSet<String>,
    /// Actor keys whose short wait was cancelled by operator action.
    pub cancelled_waits: BTreeSet<String>,
    /// Actor keys patched via `StateEditor`.
    pub patched_keys: BTreeSet<String>,
    /// Actor keys that received a synthetic injected event.
    pub injected_keys: BTreeSet<String>,
    /// Durable addresses reconciled via `ReconcileEffect`.
    pub reconciled_addresses: BTreeSet<String>,
    /// Durable addresses retried via `RetryDurableHead`.
    pub retried_heads: BTreeSet<String>,
    prev_modal_was_palette: bool,
}

/// Complete deterministic multi-node simulation backing `relega-observer-wasm`.
pub struct SimWorld {
    /// Active incident case ID (`"01-orientation"` .. `"10-prod-cascade"` or `"sandbox"`).
    pub case_id: String,
    /// Deterministic virtual clock shared with `MemoryDurableHost`.
    pub clock: ManualClock,
    /// Real Multi-Paxos deterministic cluster network simulator.
    pub net: Network,
    /// Real in-memory durable host (two-tx turns, outbox, exhausted inbox, streams).
    pub durable: MemoryDurableHost<ManualClock>,
    /// Configured shard indices present in `net`.
    pub shard_ids: Vec<usize>,
    /// Known cluster node IDs (voters + optional joining node).
    pub known_nodes: Vec<u64>,
    /// Nodes currently marked `Draining`.
    pub drained_nodes: BTreeSet<u64>,
    /// Nodes currently crashed in Chaos Lab.
    pub crashed_nodes: BTreeSet<u64>,
    /// Whether Chaos Lab network split `{1, 2} | {3}` is active.
    pub partitioned: bool,
    /// Whether a disk write fault is armed for the next cluster write.
    pub disk_fault_armed: bool,
    /// Monotonic cluster update ID counter for Chaos Lab proposals.
    pub next_update_id: i64,
    /// Simulated actor registry keyed by canonical routing key.
    pub actors: BTreeMap<String, SimActor>,
    /// Static routes, shadow warnings, and live heatmap snapshot.
    pub routes: RoutesResponse,
    /// Durable AI agents & MCP servers snapshot.
    pub agents: AgentsSnapshotWire,
    /// Omni-channel health, streams, and `/link` snapshot.
    pub channels: ChannelsSnapshotWire,
    /// Admin mutation audit log entries.
    pub audit: Vec<AuditEntry>,
    /// Pre-seeded live stream events replayed into `6:Live Tap`.
    pub tap_seed_events: Vec<RuntimeEventWire>,
    /// Active SSE stream subscription `(node_id, actor_key)`.
    pub active_stream: Option<(u64, Option<String>)>,
    /// Monotonic sequence counters.
    pub next_audit_seq: u64,
    /// Monotonic runtime event sequence counter.
    pub next_event_seq: u64,
    /// Simulation tick counter.
    pub tick_count: u64,
    /// Start timestamp in milliseconds.
    pub start_ms: u64,
    /// Live interaction tracker for goal verification.
    pub tracker: Tracker,
}

impl SimWorld {
    /// Construct a fully seeded `(SimWorld, Model)` pair for `case_id`.
    #[must_use]
    pub fn for_case(case_id: &str) -> (Self, Model) {
        scenarios::build_case(case_id)
    }

    /// Populate all node slots and initial SSE stream synchronously right after mount.
    pub fn initial_sync(&mut self, model: &mut Model) {
        let mut cmds = Vec::new();
        if let Some(node) = model.node() {
            cmds.push(Command::PollActive {
                node_id: node.id,
                target: node.target.clone(),
                actors_query: model.actors_query(),
                selected_actor: model.selected_actor_key(),
            });
            cmds.push(Command::StartStream {
                node_id: node.id,
                target: node.target.clone(),
                actor_key: None,
            });
        }
        for (idx, node) in model.nodes.iter().enumerate() {
            if idx != model.active_node {
                cmds.push(Command::PingNodeHealth {
                    node_id: node.id,
                    target: node.target.clone(),
                });
            }
        }
        self.execute_commands(model, cmds);
        self.observe_model(model);
    }

    /// Execute MVU [`Command`]s synchronously against `SimWorld` and feed all
    /// resulting [`Msg`]s back through `relega_observer::update::update`.
    pub fn execute_commands(&mut self, model: &mut Model, initial_cmds: Vec<Command>) {
        let mut queue: VecDeque<Command> = initial_cmds.into();
        let mut steps = 0usize;
        while let Some(cmd) = queue.pop_front() {
            if steps >= MAX_COMMAND_STEPS {
                break;
            }
            steps += 1;
            let replies = self.run_single_command(cmd);
            for msg in replies {
                let next_cmds = update(model, msg);
                queue.extend(next_cmds);
            }
        }
    }

    /// Advance simulated clock, background cluster traffic, and live SSE telemetry.
    pub fn tick(&mut self, model: &mut Model) {
        self.tick_count = self.tick_count.saturating_add(1);
        self.clock.advance(Duration::from_millis(450));
        let now = self.clock.now_ms();

        // Advance gentle organic activity on non-quarantined healthy actors.
        for actor in self.actors.values_mut() {
            if actor.row.quarantined_remaining_ms.is_none()
                && actor.row.active_wait_attempt.is_none()
            {
                actor.row.turns_total = actor.row.turns_total.saturating_add(1);
                actor.row.last_active_ms = now;
                let jitter = (self.tick_count.wrapping_mul(37) % 180) + 120;
                actor.row.last_turn_us = jitter;
            } else if let Some(rem) = actor.row.quarantined_remaining_ms.as_mut() {
                *rem = rem.saturating_sub(450).max(15_000);
            }
        }

        // Advance any queued cluster simulation steps without blocking.
        let _ = self.net.run(16);

        // Emit periodic live tap heartbeat event when viewing or subscribed to Live Tap.
        if let Some((node_id, ref actor_key)) = self.active_stream
            && self.tick_count.is_multiple_of(3)
        {
            let msg = if let Some(key) = actor_key {
                self.actors.get(key).map(|a| {
                    let rec = a
                        .recorder
                        .last()
                        .cloned()
                        .unwrap_or_else(|| TurnRecordWire {
                            seq: a.row.turns_total,
                            timestamp_ms: now,
                            route_path: a.row.current_route.clone(),
                            outcome: String::from("ok"),
                            wait_step: None,
                            stage_before: a.row.stage_name.clone(),
                            stage_after: a.row.stage_name.clone(),
                            queue_wait_us: 45,
                            exec_us: a.row.last_turn_us,
                            error_kind: None,
                            injected: false,
                            admin_edit: false,
                            trace_id: Some(format!("4bf92f3577b34da6{:016x}", self.tick_count)),
                        });
                    SseMessage::Tap(TapEventWire {
                        key: key.clone(),
                        record: rec,
                    })
                })
            } else {
                let seq = self.alloc_event_seq();
                let (kind, summary) = if self.case_id == "06-routes-tap" {
                    (
                        String::from("turn_error"),
                        format!(
                            "route=checkout/fail_gateway actor=order-402 err=GatewayTimeout tick={}",
                            self.tick_count
                        ),
                    )
                } else {
                    (
                        String::from("turn_completed"),
                        format!(
                            "node=node-{} active_actors={} slot={}",
                            Self::active_cluster_node_for(model),
                            self.actors.len(),
                            self.shard_last_slot(0, 1)
                        ),
                    )
                };
                Some(SseMessage::Runtime(RuntimeEventWire {
                    seq,
                    timestamp_ms: now,
                    kind,
                    summary,
                }))
            };
            if let Some(message) = msg {
                let cmds = update(model, Msg::SseReceived { node_id, message });
                self.execute_commands(model, cmds);
            }
        }

        // Refresh active node telemetry every 2 ticks so sparklines & cluster stats stay live.
        if self.tick_count.is_multiple_of(2) {
            let cmds = update(model, Msg::TickPoll);
            self.execute_commands(model, cmds);
        }
        if self.tick_count.is_multiple_of(4) {
            let cmds = update(model, Msg::TickHealth);
            self.execute_commands(model, cmds);
        }
    }

    /// Observe UI navigation and modal transitions after every input or tick so
    /// [`crate::evaluator::evaluate`] stays strictly accurate.
    pub fn observe_model(&mut self, model: &Model) {
        let slug = screen_slug(model.screen);
        self.tracker.visited_screens.insert(String::from(slug));

        if model.active_node != 0 {
            self.tracker.switched_node = true;
        }
        if let Some(node) = model.node()
            && node.target.label == "node-3"
        {
            self.tracker.visited_node_3 = true;
        }

        if self.tracker.prev_modal_was_palette
            && model.modal.is_none()
            && model.screen == Screen::Actors
        {
            self.tracker.used_palette_to_actors = true;
        }
        self.tracker.prev_modal_was_palette =
            matches!(model.modal, Some(Modal::CommandPalette { .. }));

        if model.screen == Screen::Actors
            && model.selected_actor_key().as_deref() == Some("order-bad")
        {
            self.tracker.selected_order_bad = true;
        }
        if model.screen == Screen::Durable && model.durable_focus == DurableFocus::Exhausted {
            self.tracker.focused_durable_exhausted = true;
        }
        if model.screen == Screen::Durable && model.durable_focus == DurableFocus::Subscriptions {
            self.tracker.focused_durable_subs = true;
        }
        if model.screen == Screen::Routes && model.heatmap_sort == HeatmapSort::Errors {
            self.tracker.sorted_heatmap_errors = true;
        }
        if let Some(Modal::Reproducer { title, .. }) = &model.modal {
            if title.contains("order-bad") {
                self.tracker.exported_actor_repro = true;
            }
            if title.contains("Cluster Reproducer") {
                self.tracker.exported_cluster_repro = true;
            }
        }
    }

    /// Trigger a Chaos Lab fault action from the browser toolbar and refresh the TUI.
    #[expect(
        clippy::too_many_lines,
        reason = "single dispatch table for all 10 Chaos Lab fault injectors"
    )]
    pub fn trigger_chaos(&mut self, action: &str, model: &mut Model) -> String {
        let now = self.clock.now_ms();
        let message = match action {
            "split" => {
                self.net.split(&[1, 2]);
                self.partitioned = true;
                self.propose_synthetic_commit(1, "chaos:split");
                self.record_audit("chaos_split", "cluster", None, "ok", "split {1,2} | {3}");
                String::from("Network split active: {node-1, node-2} | {node-3}")
            }
            "heal" => {
                self.net.heal();
                self.partitioned = false;
                self.record_audit("chaos_heal", "cluster", None, "ok", "all links healed");
                String::from("All network partitions healed (run S on lagging node to sync)")
            }
            "crash_node" => {
                if self.crashed_nodes.contains(&2) {
                    String::from("node-2 is already crashed")
                } else {
                    self.net.crash(2);
                    self.crashed_nodes.insert(2);
                    self.record_audit("chaos_crash", "node-2", None, "ok", "voter process killed");
                    String::from("Crashed node-2 (voter process halted; durable disk intact)")
                }
            }
            "restart_node" => {
                if self.crashed_nodes.remove(&2) {
                    let w = self.net.restart(2);
                    self.net.sync(0, 2);
                    let _ = self.net.run(128);
                    self.record_audit(
                        "chaos_restart",
                        "node-2",
                        None,
                        "ok",
                        &format!("restarted boot={}", w.boot),
                    );
                    format!("Restarted node-2 with boot={} and synced shard 0", w.boot)
                } else {
                    String::from("node-2 is already running")
                }
            }
            "drop_packet" => {
                self.propose_synthetic_commit(1, "chaos:drop");
                let dropped = self.net.drop_next(|_, from, to, _| from != to);
                let _ = self.net.run(128);
                self.record_audit(
                    "chaos_drop",
                    "shard-0",
                    None,
                    "ok",
                    "dropped in-flight packet",
                );
                if dropped {
                    String::from("Dropped 1 in-flight Paxos packet; protocol recovered via retry")
                } else {
                    String::from("Proposed slot with packet drop probe; quorum converged")
                }
            }
            "delay_packet" => {
                let id = self.next_update_id;
                self.next_update_id += 1;
                self.net.propose(
                    0,
                    1,
                    ClusterCommand::Admit {
                        key: ChatKey::entity(1, id),
                        update_id: id,
                        payload: b"delay".to_vec(),
                    },
                );
                let _ = self.net.run(4);
                let delayed = self.net.delay_next(8, |_, from, to, _| from != to);
                let _ = self.net.run(128);
                self.record_audit(
                    "chaos_delay",
                    "shard-0",
                    None,
                    "ok",
                    "delayed packet by 8 ticks",
                );
                if delayed {
                    String::from("Delayed 1 Paxos packet by 8 ticks; majority quorum progressed")
                } else {
                    String::from("Reordered proposal traffic across ticks; state machine safe")
                }
            }
            "fail_disk" => {
                self.disk_fault_armed = true;
                let id = self.next_update_id;
                self.next_update_id += 1;
                self.net.propose(
                    0,
                    1,
                    ClusterCommand::Admit {
                        key: ChatKey::entity(1, id),
                        update_id: id,
                        payload: b"disk-fault".to_vec(),
                    },
                );
                let _ = self.net.run(2);
                let failed = self.net.fail_next_write(0, 3);
                let _ = self.net.run(64);
                self.disk_fault_armed = false;
                self.record_audit(
                    "chaos_disk_fault",
                    "node-3/shard-0",
                    None,
                    "ok",
                    "injected StorageFailed on voter 3",
                );
                if failed {
                    String::from(
                        "Injected StorageFailed on node-3 shard 0; majority {1,2} committed",
                    )
                } else {
                    String::from("Disk fault probe fired on shard 0; quorum stayed consistent")
                }
            }
            "actor_panic" => {
                let target_key = if self.actors.contains_key("order-chaos") {
                    Some(String::from("order-chaos"))
                } else {
                    self.actors.keys().next().cloned()
                };
                if let Some(key) = target_key
                    && let Some(actor) = self.actors.get_mut(&key)
                {
                    actor.row.panics_total = actor.row.panics_total.saturating_add(3);
                    actor.row.errors_total = actor.row.errors_total.saturating_add(3);
                    actor.row.restarts_in_window = 3;
                    actor.row.quarantined_remaining_ms = Some(60_000);
                    actor.row.stage_name = Some(String::from("Quarantined"));
                    let rev = actor.row.revision;
                    let seq = actor.recorder.last().map_or(1, |r| r.seq + 1);
                    actor.recorder.push(TurnRecordWire {
                        seq,
                        timestamp_ms: now,
                        route_path: Some(String::from("orders/process")),
                        outcome: String::from("panicked"),
                        wait_step: None,
                        stage_before: Some(String::from("Processing")),
                        stage_after: Some(String::from("Quarantined")),
                        queue_wait_us: 140,
                        exec_us: 890,
                        error_kind: Some(String::from("panic:RestartLimit")),
                        injected: false,
                        admin_edit: false,
                        trace_id: None,
                    });
                    self.record_audit(
                        "chaos_panic",
                        &key,
                        Some(rev),
                        "ok",
                        "3 crashes -> Quarantine",
                    );
                    format!(
                        "Actor `{key}` panicked 3x and entered Quarantine (inspect on 2:Actors)"
                    )
                } else {
                    String::from("No actor available for panic burst")
                }
            }
            "mailbox_burst" => {
                for actor in self.actors.values_mut() {
                    if actor.row.quarantined_remaining_ms.is_none() {
                        actor.row.mailbox_len =
                            (actor.row.mailbox_len + 12).min(actor.row.mailbox_capacity);
                    }
                }
                self.record_audit("chaos_burst", "actors", None, "ok", "+12 queued turns");
                String::from(
                    "Injected mailbox burst across active actors (check queue depth on 2:Actors)",
                )
            }
            "inject_unknown" => {
                let idx = self.next_event_seq;
                self.next_event_seq = self.next_event_seq.saturating_add(1);
                let addr = format!("order:chaos-{idx}");
                let _ = self.durable.claim_owner(&addr, "node-1", 1);
                let _ = self.durable.admit(&AdmitRequest {
                    address: addr.clone(),
                    receipt_key: format!("chaos:{idx}"),
                    codec: String::from("json"),
                    payload: b"{\"charge\":1999}".to_vec(),
                    policy: DeliveryPolicy::EffectivelyOnce,
                    source_id: None,
                    source_stream: None,
                    inbox_capacity: 16,
                });
                let _ = self.durable.complete_turn(TurnCommit {
                    address: addr.clone(),
                    expected_seq: 1,
                    expected_revision: 0,
                    owner_id: String::from("node-1"),
                    owner_epoch: 1,
                    kind: TurnCommitKind::Commit {
                        schema_version: 1,
                        next_snapshot: b"{\"status\":\"charging\"}".to_vec(),
                        cached_reply: None,
                        operation_key: None,
                        facts: Vec::new(),
                        effects: vec![OutboxSpec {
                            target: String::from("payment:charge"),
                            payload: b"{\"amount\":1999}".to_vec(),
                            idempotent: false,
                        }],
                    },
                    receipt_ttl: None,
                });
                if let Ok(Some(rec)) = self.durable.claim_next_effect(&addr, "node-1", 1) {
                    let _ = self.durable.mark_effect_unknown(
                        &rec.id,
                        "node-1",
                        1,
                        "Chaos Lab: TCP reset after Claimed",
                    );
                }
                self.record_audit(
                    "chaos_unknown",
                    &addr,
                    None,
                    "ok",
                    "injected Unknown outbox blocker",
                );
                format!("Injected Unknown outbox effect on `{addr}` (reconcile on 4:Durable)")
            }
            _ => String::from("Unknown chaos action"),
        };

        let cmds = update(model, Msg::RefreshNow);
        self.execute_commands(model, cmds);
        message
    }

    /// Return `true` when actor `key` is currently quarantined.
    #[must_use]
    pub fn is_actor_quarantined(&self, key: &str) -> bool {
        self.actors
            .get(key)
            .is_some_and(|a| a.row.quarantined_remaining_ms.is_some())
    }

    /// Return `true` when actor `key` currently has an armed short wait.
    #[must_use]
    pub fn has_active_wait(&self, key: &str) -> bool {
        self.actors
            .get(key)
            .is_some_and(|a| a.row.active_wait_attempt.is_some())
    }

    /// Highest committed slot on `(shard, node)` inside real `relega-cluster::sim::Network`.
    #[must_use]
    pub fn shard_last_slot(&self, shard: usize, node: u64) -> u64 {
        self.net.replica(shard, node).map_or(0, Replica::last_slot)
    }

    /// Compacted `base_slot` on `(shard, node)` inside real `relega-cluster::sim::Network`.
    #[must_use]
    pub fn shard_base_slot(&self, shard: usize, node: u64) -> u64 {
        self.net.replica(shard, node).map_or(0, Replica::base_slot)
    }

    /// Active primary voter list on `(shard, node)`.
    #[must_use]
    pub fn shard_voters(&self, shard: usize, node: u64) -> Vec<u64> {
        self.net
            .replica(shard, node)
            .map_or_else(Vec::new, |r| r.config().primary_voters().to_vec())
    }

    fn propose_synthetic_commit(&mut self, proposer: u64, tag: &str) {
        if self.crashed_nodes.contains(&proposer) {
            return;
        }
        let id = self.next_update_id;
        self.next_update_id += 1;
        self.net.propose(
            0,
            proposer,
            ClusterCommand::Admit {
                key: ChatKey::entity(1, id),
                update_id: id,
                payload: tag.as_bytes().to_vec(),
            },
        );
        let _ = self.net.run(128);
    }

    fn active_cluster_node_for(model: &Model) -> u64 {
        model
            .node()
            .map_or(1, |n| resolve_cluster_node_id(&n.target, n.id))
    }

    fn alloc_audit_seq(&mut self) -> u64 {
        let seq = self.next_audit_seq;
        self.next_audit_seq = self.next_audit_seq.saturating_add(1);
        seq
    }

    fn alloc_event_seq(&mut self) -> u64 {
        let seq = self.next_event_seq;
        self.next_event_seq = self.next_event_seq.saturating_add(1);
        seq
    }

    fn record_audit(
        &mut self,
        action: &str,
        target: &str,
        actor_revision: Option<u64>,
        outcome: &str,
        detail: &str,
    ) {
        let seq = self.alloc_audit_seq();
        let timestamp_ms = self.clock.now_ms();
        self.audit.insert(
            0,
            AuditEntry {
                seq,
                timestamp_ms,
                action: String::from(action),
                target: String::from(target),
                actor_revision,
                outcome: String::from(outcome),
                detail: String::from(detail),
            },
        );
        if self.audit.len() > 80 {
            self.audit.truncate(80);
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "synchronous in-process command executor mirroring every relega-observer Command"
    )]
    fn run_single_command(&mut self, cmd: Command) -> Vec<Msg> {
        match cmd {
            Command::Quit => Vec::new(),
            Command::PollActive {
                node_id,
                target,
                actors_query,
                selected_actor,
            } => {
                let cluster_node = resolve_cluster_node_id(&target, node_id);
                let result = if self.crashed_nodes.contains(&cluster_node) {
                    Err(format!("connection refused: {} is crashed", target.label))
                } else {
                    Ok(Box::new(self.build_active_poll(
                        cluster_node,
                        &actors_query,
                        selected_actor.as_deref(),
                    )))
                };
                vec![Msg::ActivePollFinished { node_id, result }]
            }
            Command::PingNodeHealth { node_id, target } => {
                let cluster_node = resolve_cluster_node_id(&target, node_id);
                let result = if self.crashed_nodes.contains(&cluster_node) {
                    Err(format!("{} unreachable (crashed)", target.label))
                } else {
                    Ok(Box::new(self.build_summary(cluster_node)))
                };
                vec![Msg::HealthPingFinished { node_id, result }]
            }
            Command::FetchActorDetail { node_id, key, .. } => {
                let result = self
                    .build_actor_detail(&key)
                    .map(Box::new)
                    .ok_or_else(|| format!("actor `{key}` not found"));
                vec![Msg::ActorDetailLoaded {
                    node_id,
                    key,
                    result,
                }]
            }
            Command::ApplyStatePatch {
                node_id,
                key,
                expected_revision,
                mode,
                state,
                ..
            } => {
                let res = self.apply_state_patch(&key, expected_revision, mode, state);
                vec![Msg::MutationFinished {
                    node_id,
                    result: res,
                    clear_detail: false,
                    refetch_key: Some(key),
                }]
            }
            Command::OpenExternalEditor {
                node_id,
                key,
                revision,
                ..
            } => vec![Msg::ExternalEditorFinished {
                node_id,
                key,
                revision,
                result: Err(String::from(
                    "External $EDITOR is unavailable in browser; use inline StateEditor (p)",
                )),
            }],
            Command::ResetState {
                node_id,
                key,
                expected_revision,
                ..
            } => {
                let res = self.reset_actor_state(&key, expected_revision);
                vec![Msg::MutationFinished {
                    node_id,
                    result: res,
                    clear_detail: false,
                    refetch_key: Some(key),
                }]
            }
            Command::InjectEvent {
                node_id,
                key,
                event,
                high_priority,
                ..
            } => {
                let res = self.inject_actor_event(&key, &event, high_priority);
                vec![Msg::MutationFinished {
                    node_id,
                    result: res,
                    clear_detail: false,
                    refetch_key: Some(key),
                }]
            }
            Command::EvictActor { node_id, key, .. } => {
                let res = if self.actors.remove(&key).is_some() {
                    self.record_audit("evict", &key, None, "ok", "actor evicted from registry");
                    Ok(format!("Evicted `{key}`"))
                } else {
                    Err(format!("actor `{key}` not found"))
                };
                vec![Msg::MutationFinished {
                    node_id,
                    result: res,
                    clear_detail: true,
                    refetch_key: None,
                }]
            }
            Command::UnquarantineActor { node_id, key, .. } => {
                let res = self.unquarantine_actor(&key);
                vec![Msg::MutationFinished {
                    node_id,
                    result: res,
                    clear_detail: false,
                    refetch_key: Some(key),
                }]
            }
            Command::CancelWait { node_id, key, .. } => {
                let res = self.cancel_actor_wait(&key);
                vec![Msg::MutationFinished {
                    node_id,
                    result: res,
                    clear_detail: false,
                    refetch_key: Some(key),
                }]
            }
            Command::DecideHitl {
                node_id,
                run_id,
                approval_id,
                approve,
                ..
            } => {
                let res = self.decide_hitl(&run_id, &approval_id, approve);
                vec![Msg::MutationFinished {
                    node_id,
                    result: res,
                    clear_detail: false,
                    refetch_key: None,
                }]
            }
            Command::ForkAgentRun {
                node_id,
                run_id,
                up_to_step,
                ..
            } => {
                let res = self.fork_agent_run(&run_id, up_to_step);
                vec![Msg::MutationFinished {
                    node_id,
                    result: res,
                    clear_detail: false,
                    refetch_key: None,
                }]
            }
            Command::ReconcileEffect {
                node_id,
                effect,
                action,
                ..
            } => {
                let addr = effect.id.address.clone();
                let res = match self.durable.reconcile_unknown(&effect.id, action, true) {
                    Ok(status) => {
                        self.tracker.reconciled_addresses.insert(addr.clone());
                        self.record_audit(
                            "durable_reconcile",
                            &addr,
                            None,
                            "ok",
                            &format!("{action:?} -> {status:?}"),
                        );
                        Ok(format!("Reconciled `{addr}` -> {status:?}"))
                    }
                    Err(err) => Err(err.to_string()),
                };
                vec![Msg::MutationFinished {
                    node_id,
                    result: res,
                    clear_detail: false,
                    refetch_key: None,
                }]
            }
            Command::RetryDurableHead {
                node_id, address, ..
            } => {
                let res = match self.durable.manual_retry_head(&address, true) {
                    Ok(entry) => {
                        self.tracker.retried_heads.insert(address.clone());
                        self.record_audit(
                            "durable_retry_head",
                            &address,
                            None,
                            "ok",
                            &format!("seq={} re-enabled", entry.seq),
                        );
                        Ok(format!(
                            "Re-enabled exhausted inbox head `{address}` (seq={})",
                            entry.seq
                        ))
                    }
                    Err(err) => Err(err.to_string()),
                };
                vec![Msg::MutationFinished {
                    node_id,
                    result: res,
                    clear_detail: false,
                    refetch_key: None,
                }]
            }
            Command::CompactShard {
                node_id,
                target,
                shard,
            } => {
                let cluster_node = resolve_cluster_node_id(&target, node_id);
                let res = self.compact_shard(cluster_node, shard);
                vec![Msg::MutationFinished {
                    node_id,
                    result: res,
                    clear_detail: false,
                    refetch_key: None,
                }]
            }
            Command::DrainNode { node_id, target } => {
                let cluster_node = resolve_cluster_node_id(&target, node_id);
                self.drained_nodes.insert(cluster_node);
                self.record_audit(
                    "cluster_drain",
                    &format!("node-{cluster_node}"),
                    None,
                    "ok",
                    "SWIM state -> Draining",
                );
                vec![Msg::MutationFinished {
                    node_id,
                    result: Ok(format!("Node node-{cluster_node} marked Draining")),
                    clear_detail: false,
                    refetch_key: None,
                }]
            }
            Command::UndrainNode { node_id, target } => {
                let cluster_node = resolve_cluster_node_id(&target, node_id);
                self.drained_nodes.remove(&cluster_node);
                self.record_audit(
                    "cluster_undrain",
                    &format!("node-{cluster_node}"),
                    None,
                    "ok",
                    "SWIM state -> Alive",
                );
                vec![Msg::MutationFinished {
                    node_id,
                    result: Ok(format!("Node node-{cluster_node} resumed Alive")),
                    clear_detail: false,
                    refetch_key: None,
                }]
            }
            Command::ReconfigureVoters {
                node_id,
                target,
                shard,
                new_voters,
            } => {
                let cluster_node = resolve_cluster_node_id(&target, node_id);
                let res = self.reconfigure_voters(cluster_node, shard, &new_voters);
                vec![Msg::MutationFinished {
                    node_id,
                    result: res,
                    clear_detail: false,
                    refetch_key: None,
                }]
            }
            Command::TriggerShardSync {
                node_id,
                target,
                shard,
            } => {
                let cluster_node = resolve_cluster_node_id(&target, node_id);
                let res = self.trigger_shard_sync(cluster_node, shard);
                vec![Msg::MutationFinished {
                    node_id,
                    result: res,
                    clear_detail: false,
                    refetch_key: None,
                }]
            }
            Command::FetchClusterReproducer {
                node_id,
                target,
                shard,
            } => {
                let cluster_node = resolve_cluster_node_id(&target, node_id);
                let topo = self.build_topology(cluster_node);
                let code = export_cluster_reproducer(&topo, Some(shard));
                vec![Msg::ClusterReproducerLoaded {
                    node_id,
                    shard,
                    result: Ok(code),
                }]
            }
            Command::StartStream {
                node_id, actor_key, ..
            } => {
                self.active_stream = Some((node_id, actor_key.clone()));
                self.build_stream_seed(node_id, actor_key.as_deref())
            }
            Command::StopStream => {
                self.active_stream = None;
                Vec::new()
            }
            Command::StartDemo => vec![Msg::DemoStarted(Err(String::from(
                "Browser workstation already runs the live deterministic cluster simulation",
            )))],
            Command::StopDemo => vec![Msg::DemoStopped],
            Command::CopyClipboard { label, text } => {
                #[cfg(target_arch = "wasm32")]
                copy_browser_clipboard(&text);
                #[cfg(not(target_arch = "wasm32"))]
                let _ = text;
                vec![Msg::ClipboardResult(Ok(label))]
            }
        }
    }

    fn build_stream_seed(&self, node_id: u64, actor_key: Option<&str>) -> Vec<Msg> {
        let mut out = Vec::new();
        if let Some(key) = actor_key {
            out.push(Msg::SseReceived {
                node_id,
                message: SseMessage::Notice(format!("Subscribed to live actor tap `{key}`")),
            });
            if let Some(actor) = self.actors.get(key) {
                for rec in &actor.recorder {
                    out.push(Msg::SseReceived {
                        node_id,
                        message: SseMessage::Tap(TapEventWire {
                            key: key.to_owned(),
                            record: rec.clone(),
                        }),
                    });
                }
            }
        } else {
            out.push(Msg::SseReceived {
                node_id,
                message: SseMessage::Notice(String::from(
                    "Connected to simulated /_relega/events SSE stream",
                )),
            });
            for ev in &self.tap_seed_events {
                out.push(Msg::SseReceived {
                    node_id,
                    message: SseMessage::Runtime(ev.clone()),
                });
            }
        }
        out
    }

    fn apply_state_patch(
        &mut self,
        key: &str,
        expected_revision: Option<u64>,
        mode: PatchMode,
        state: Value,
    ) -> Result<String, String> {
        let now = self.clock.now_ms();
        let Some(actor) = self.actors.get_mut(key) else {
            return Err(format!("actor `{key}` not found"));
        };
        if let Some(exp) = expected_revision
            && exp != actor.row.revision
        {
            return Err(format!(
                "409 Conflict: expected rev {exp}, actual rev {}",
                actor.row.revision
            ));
        }
        match mode {
            PatchMode::Replace => actor.state = state,
            PatchMode::Merge => merge_json(&mut actor.state, state),
        }
        actor.row.revision = actor.row.revision.saturating_add(1);
        actor.row.last_active_ms = now;
        if actor.state.get("status").and_then(Value::as_str) == Some("ready") {
            actor.row.stage_name = Some(String::from("Ready"));
        }
        let rev = actor.row.revision;
        let seq = actor.recorder.last().map_or(1, |r| r.seq + 1);
        actor.recorder.push(TurnRecordWire {
            seq,
            timestamp_ms: now,
            route_path: Some(String::from("admin/state_patch")),
            outcome: String::from("ok"),
            wait_step: None,
            stage_before: actor.row.stage_name.clone(),
            stage_after: actor.row.stage_name.clone(),
            queue_wait_us: 0,
            exec_us: 25,
            error_kind: None,
            injected: false,
            admin_edit: true,
            trace_id: None,
        });
        self.tracker.patched_keys.insert(key.to_owned());
        self.record_audit("state_patch", key, Some(rev), "ok", "state patched inline");
        Ok(format!("Updated `{key}` -> rev {rev}"))
    }

    fn reset_actor_state(
        &mut self,
        key: &str,
        expected_revision: Option<u64>,
    ) -> Result<String, String> {
        let now = self.clock.now_ms();
        let Some(actor) = self.actors.get_mut(key) else {
            return Err(format!("actor `{key}` not found"));
        };
        if let Some(exp) = expected_revision
            && exp != actor.row.revision
        {
            return Err(format!(
                "409 Conflict: expected rev {exp}, actual rev {}",
                actor.row.revision
            ));
        }
        actor.state = actor.initial_state.clone();
        actor.row.revision = actor.row.revision.saturating_add(1);
        actor.row.last_active_ms = now;
        let rev = actor.row.revision;
        self.record_audit("state_reset", key, Some(rev), "ok", "state reset");
        Ok(format!("Reset `{key}` -> rev {rev}"))
    }

    fn inject_actor_event(
        &mut self,
        key: &str,
        event: &Value,
        high_priority: bool,
    ) -> Result<String, String> {
        let now = self.clock.now_ms();
        let Some(actor) = self.actors.get_mut(key) else {
            return Err(format!("actor `{key}` not found"));
        };
        if actor.row.quarantined_remaining_ms.is_some() {
            return Err(format!(
                "RejectReason::RestartLimit — `{key}` is quarantined (unquarantine with U first)"
            ));
        }
        actor.row.turns_total = actor.row.turns_total.saturating_add(1);
        actor.row.last_active_ms = now;
        let prev_stage = actor.row.stage_name.clone();
        if let Some(obj) = actor.state.as_object_mut() {
            obj.insert(String::from("last_injected_event"), event.clone());
            if obj.get("status").and_then(Value::as_str) == Some("ready") {
                obj.insert(String::from("status"), json!("fulfilled"));
                actor.row.stage_name = Some(String::from("Fulfilled"));
            }
        }
        actor.row.revision = actor.row.revision.saturating_add(1);
        let rev = actor.row.revision;
        let seq = actor.recorder.last().map_or(1, |r| r.seq + 1);
        let prio = if high_priority { "high" } else { "normal" };
        actor.recorder.push(TurnRecordWire {
            seq,
            timestamp_ms: now,
            route_path: Some(format!("inject/{prio}")),
            outcome: String::from("ok"),
            wait_step: None,
            stage_before: prev_stage,
            stage_after: actor.row.stage_name.clone(),
            queue_wait_us: 15,
            exec_us: 110,
            error_kind: None,
            injected: true,
            admin_edit: false,
            trace_id: None,
        });
        self.tracker.injected_keys.insert(key.to_owned());
        self.record_audit("inject", key, Some(rev), "ok", &format!("priority={prio}"));
        Ok(format!("Injected event into `{key}` ({prio}) -> ok"))
    }

    fn unquarantine_actor(&mut self, key: &str) -> Result<String, String> {
        let Some(actor) = self.actors.get_mut(key) else {
            return Err(format!("actor `{key}` not found"));
        };
        actor.row.quarantined_remaining_ms = None;
        actor.row.restarts_in_window = 0;
        actor.row.stage_name = Some(String::from("Ready"));
        let rev = actor.row.revision;
        self.tracker.unquarantined_keys.insert(key.to_owned());
        self.record_audit("unquarantine", key, Some(rev), "ok", "quarantine cleared");
        Ok(format!("Cleared quarantine for `{key}`"))
    }

    fn cancel_actor_wait(&mut self, key: &str) -> Result<String, String> {
        let Some(actor) = self.actors.get_mut(key) else {
            return Err(format!("actor `{key}` not found"));
        };
        let Some(attempt) = actor.row.active_wait_attempt.take() else {
            return Err(format!("actor `{key}` has no active wait"));
        };
        actor.row.stage_name = Some(String::from("AwaitPatch"));
        let rev = actor.row.revision;
        self.tracker.cancelled_waits.insert(key.to_owned());
        self.record_audit(
            "cancel_wait",
            key,
            Some(rev),
            "ok",
            &format!("cancelled attempt #{attempt}"),
        );
        Ok(format!("Cancelled active wait #{attempt} on `{key}`"))
    }

    fn decide_hitl(
        &mut self,
        run_id: &str,
        approval_id: &str,
        approve: bool,
    ) -> Result<String, String> {
        let now = self.clock.now_ms();
        let Some(run) = self.agents.runs.iter_mut().find(|r| r.run_id == run_id) else {
            return Err(format!("agent run `{run_id}` not found"));
        };
        let Some(pending) = run.pending_hitl.as_ref() else {
            return Err(format!("agent run `{run_id}` has no pending HITL gate"));
        };
        if pending.approval_id != approval_id {
            return Err(String::from("HITL approval_id mismatch"));
        }
        let tool = pending.tool_name.clone();
        let step_id = pending.step_id.clone();
        run.pending_hitl = None;
        run.status = if approve {
            String::from("completed")
        } else {
            String::from("failed")
        };
        run.updated_at_ms = now;
        run.trace.push(AgentStepTraceWire {
            step_id,
            kind: String::from("hitl"),
            summary: format!(
                "{} {tool} via relega-observer",
                if approve { "APPROVED" } else { "REJECTED" }
            ),
            status: if approve {
                String::from("approved")
            } else {
                String::from("rejected")
            },
            input_tokens: 0,
            output_tokens: 0,
            cost_microdollars: 0,
            latency_ms: 12,
        });
        self.tracker.decided_hitl = true;
        let decision = if approve { "approved" } else { "rejected" };
        self.record_audit(
            "hitl_decision",
            run_id,
            None,
            "ok",
            &format!("{decision} {tool}"),
        );
        Ok(format!("HITL {decision} for `{run_id}` ({tool})"))
    }

    fn fork_agent_run(&mut self, run_id: &str, up_to_step: u32) -> Result<String, String> {
        let now = self.clock.now_ms();
        let Some(source) = self
            .agents
            .runs
            .iter()
            .find(|r| r.run_id == run_id)
            .cloned()
        else {
            return Err(format!("agent run `{run_id}` not found"));
        };
        let mut branch = source;
        let suffix = self.agents.runs.len() + 1;
        let new_run_id = format!("{run_id}-fork-{suffix}");
        let keep_len = usize::try_from(up_to_step)
            .unwrap_or(0)
            .saturating_add(1)
            .min(branch.trace.len());
        branch.run_id.clone_from(&new_run_id);
        branch.pending_hitl = None;
        branch.status = String::from("completed");
        branch.trace.truncate(keep_len);
        branch.trace.push(AgentStepTraceWire {
            step_id: format!("fork_replay_{}", up_to_step.saturating_add(1)),
            kind: String::from("llm"),
            summary: format!("Forked from `{run_id}` @ step {up_to_step} and replayed"),
            status: String::from("completed"),
            input_tokens: 96,
            output_tokens: 48,
            cost_microdollars: 150,
            latency_ms: 42,
        });
        branch.steps = u32::try_from(branch.trace.len()).unwrap_or(branch.steps);
        branch.input_tokens = branch.input_tokens.saturating_add(96);
        branch.output_tokens = branch.output_tokens.saturating_add(48);
        branch.cost_microdollars = branch.cost_microdollars.saturating_add(150);
        branch.updated_at_ms = now;
        self.agents.runs.push(branch);
        self.record_audit(
            "agent_fork",
            run_id,
            None,
            "ok",
            &format!("forked into {new_run_id} @ step {up_to_step}"),
        );
        Ok(format!(
            "Forked `{run_id}` at step {up_to_step} -> `{new_run_id}`"
        ))
    }

    fn compact_shard(&mut self, cluster_node: u64, shard: usize) -> Result<String, String> {
        let last = self.shard_last_slot(shard, cluster_node);
        if last == 0 {
            return Err(format!("shard {shard} has no committed slots to compact"));
        }
        self.net.compact(shard, cluster_node, last);
        let _ = self.net.run(128);
        if shard == 0 {
            self.tracker.compacted_shard0 = true;
        }
        let base = self.shard_base_slot(shard, cluster_node);
        self.record_audit(
            "cluster_compact",
            &format!("node-{cluster_node}/shard-{shard}"),
            None,
            "ok",
            &format!("base_slot={base}"),
        );
        Ok(format!(
            "Compacted shard {shard} on node-{cluster_node} -> base_slot={base}"
        ))
    }

    fn reconfigure_voters(
        &mut self,
        cluster_node: u64,
        shard: usize,
        new_voters: &[u64],
    ) -> Result<String, String> {
        if new_voters.is_empty() {
            return Err(String::from("voter list cannot be empty"));
        }
        let current_voters = self.shard_voters(shard, cluster_node);
        if current_voters.is_empty() {
            return Err(format!(
                "node-{cluster_node} has no active replica for shard {shard}"
            ));
        }

        for &voter in new_voters {
            if !self.known_nodes.contains(&voter) {
                self.known_nodes.push(voter);
            }
            if self.net.replica(shard, voter).is_none() {
                let _ = self
                    .net
                    .add_joining_node(shard, voter, current_voters.clone());
                self.net.sync(shard, voter);
                let _ = self.net.run(128);
            }
        }

        // Phase 1: Joint Consensus `Joint { old, new }`.
        self.net.propose(
            shard,
            cluster_node,
            ClusterCommand::ReconfigureJoint {
                new_voters: new_voters.to_vec(),
            },
        );
        let _ = self.net.run(256);

        // Phase 2: Finalize into `Single(new)`.
        self.net
            .propose(shard, cluster_node, ClusterCommand::ReconfigureFinalize);
        let _ = self.net.run(256);

        // Catch up every voter in `new_voters` so snapshots & configs converge.
        for &voter in new_voters {
            if !self.crashed_nodes.contains(&voter) && self.net.replica(shard, voter).is_some() {
                self.net.sync(shard, voter);
            }
        }
        let _ = self.net.run(256);

        let updated = self.shard_voters(shard, cluster_node);
        self.record_audit(
            "cluster_reconfigure",
            &format!("shard-{shard}"),
            None,
            "ok",
            &format!("voters={updated:?}"),
        );
        Ok(format!(
            "Joint Consensus finalized on shard {shard}: voters={updated:?}"
        ))
    }

    fn trigger_shard_sync(&mut self, cluster_node: u64, shard: usize) -> Result<String, String> {
        if self.crashed_nodes.contains(&cluster_node) {
            return Err(format!("node-{cluster_node} is crashed"));
        }
        if self.net.replica(shard, cluster_node).is_none() {
            return Err(format!("node-{cluster_node} does not host shard {shard}"));
        }
        self.net.sync(shard, cluster_node);
        let _ = self.net.run(256);
        let slot = self.shard_last_slot(shard, cluster_node);
        if cluster_node == 3 {
            self.tracker.triggered_sync_on_node3 = true;
        }
        self.record_audit(
            "cluster_sync",
            &format!("node-{cluster_node}/shard-{shard}"),
            None,
            "ok",
            &format!("last_slot={slot}"),
        );
        Ok(format!(
            "Synced shard {shard} on node-{cluster_node} -> last_slot={slot}"
        ))
    }

    fn build_active_poll(
        &self,
        cluster_node: u64,
        query: &ActorsQueryParams,
        selected_actor: Option<&str>,
    ) -> ActivePollData {
        let summary = self.build_summary(cluster_node);
        let actors = self.build_actors_list(query);
        let detail_key = selected_actor
            .filter(|k| actors.actors.iter().any(|r| r.key == *k))
            .or_else(|| actors.actors.first().map(|r| r.key.as_str()));
        let actor_detail = detail_key.and_then(|k| self.build_actor_detail(k));
        ActivePollData {
            summary,
            actors: Some(actors),
            routes: Some(self.routes.clone()),
            audit: Some(self.audit.clone()),
            durable: Some(self.durable.durable_diagnostics()),
            cluster: Some(self.build_topology(cluster_node)),
            agents: Some(self.agents.clone()),
            channels: Some(self.channels.clone()),
            actor_detail,
        }
    }

    fn build_summary(&self, cluster_node: u64) -> NodeSummaryResponse {
        let mut stages_map: BTreeMap<String, usize> = BTreeMap::new();
        let mut busy = 0usize;
        let mut quarantined = 0usize;
        let mut total_queued = 0usize;
        let mut max_queue = 0usize;
        let mut active_waits = 0usize;
        let mut active_timers = 0usize;

        for actor in self.actors.values() {
            if actor.row.current_turn_elapsed_ms.is_some() {
                busy += 1;
            }
            if actor.row.quarantined_remaining_ms.is_some() {
                quarantined += 1;
            }
            total_queued += actor.row.mailbox_len;
            max_queue = max_queue.max(actor.row.mailbox_len);
            if actor.row.active_wait_attempt.is_some() {
                active_waits += 1;
            }
            active_timers += actor.row.active_timers;
            let stage = actor
                .row
                .stage_name
                .clone()
                .unwrap_or_else(|| String::from("<none>"));
            *stages_map.entry(stage).or_insert(0) += 1;
        }

        let stages: Vec<StageCountWire> = stages_map
            .into_iter()
            .map(|(stage, count)| StageCountWire { stage, count })
            .collect();

        let status = if self.drained_nodes.contains(&cluster_node) {
            String::from("draining")
        } else if max_queue >= 12 {
            String::from("overloaded")
        } else {
            String::from("healthy")
        };

        NodeSummaryResponse {
            node_name: format!("node-{cluster_node}"),
            allow_mutations: true,
            uptime_ms: self.clock.now_ms().saturating_sub(self.start_ms),
            health: HealthSnapshot {
                status,
                sessions: self.actors.len(),
                in_flight: busy.max(1),
                limit: 64,
            },
            registry: RegistrySummaryWire {
                active_actors: self.actors.len(),
                busy_actors: busy,
                quarantined_keys: quarantined,
                in_flight: busy.max(1),
                max_in_flight: 64,
                max_actors: 256,
                total_queued_turns: total_queued,
                max_queue_depth: max_queue,
                active_waits,
                active_timers,
                stages,
            },
            has_durable: true,
            has_cluster: true,
            has_agents: true,
            has_channels: true,
        }
    }

    fn build_actors_list(&self, query: &ActorsQueryParams) -> ActorsListResponse {
        let needle = query.search.trim().to_ascii_lowercase();
        let mut rows: Vec<ActorRowWire> = self
            .actors
            .values()
            .map(|a| a.row.clone())
            .filter(|r| {
                if let Some(min_q) = query.min_queue
                    && r.mailbox_len < min_q
                {
                    return false;
                }
                if let Some(stuck_ms) = query.stuck_ms
                    && r.current_turn_elapsed_ms.unwrap_or(0) < stuck_ms
                {
                    return false;
                }
                if let Some(want_q) = query.quarantined
                    && r.quarantined_remaining_ms.is_some() != want_q
                {
                    return false;
                }
                if !needle.is_empty() {
                    let hay = format!(
                        "{} {} {}",
                        r.key,
                        r.stage_name.as_deref().unwrap_or(""),
                        r.current_route.as_deref().unwrap_or("")
                    )
                    .to_ascii_lowercase();
                    if !hay.contains(&needle) {
                        return false;
                    }
                }
                true
            })
            .collect();

        match query.sort {
            "key" => rows.sort_by(|a, b| a.key.cmp(&b.key)),
            "turns" => rows.sort_by_key(|a| Reverse(a.turns_total)),
            "errors" => rows.sort_by(|a, b| {
                (b.errors_total + b.panics_total).cmp(&(a.errors_total + a.panics_total))
            }),
            "latency" => rows.sort_by_key(|a| Reverse(a.last_turn_us)),
            "stuck" => rows.sort_by(|a, b| {
                b.current_turn_elapsed_ms
                    .unwrap_or(0)
                    .cmp(&a.current_turn_elapsed_ms.unwrap_or(0))
            }),
            _ => rows.sort_by(|a, b| {
                b.mailbox_len
                    .cmp(&a.mailbox_len)
                    .then_with(|| {
                        b.quarantined_remaining_ms
                            .is_some()
                            .cmp(&a.quarantined_remaining_ms.is_some())
                    })
                    .then_with(|| a.key.cmp(&b.key))
            }),
        }

        let quarantined: Vec<QuarantinedWire> = self
            .actors
            .values()
            .filter_map(|a| {
                a.row.quarantined_remaining_ms.map(|rem| QuarantinedWire {
                    key: a.row.key.clone(),
                    remaining_ms: Some(rem),
                    restarts_in_window: a.row.restarts_in_window,
                })
            })
            .collect();

        ActorsListResponse {
            total: rows.len(),
            actors: rows,
            quarantined,
        }
    }

    fn build_actor_detail(&self, key: &str) -> Option<ActorDetailResponse> {
        let actor = self.actors.get(key)?;
        let reproducer_rust = export_actor_reproducer(key, &actor.state, &actor.recorder);
        Some(ActorDetailResponse {
            actor: actor.row.clone(),
            state: actor.state.clone(),
            state_editable: true,
            event_injectable: true,
            flight_recorder: actor.recorder.clone(),
            reproducer_rust,
        })
    }

    fn build_topology(&self, cluster_node: u64) -> ClusterTopology {
        let boot_id = self
            .net
            .replica(0, cluster_node)
            .map_or(1, |r| r.worker().boot);
        let mut shards = Vec::new();
        for &shard in &self.shard_ids {
            let Some(replica) = self.net.replica(shard, cluster_node) else {
                continue;
            };
            let machine = replica.machine();
            let mut ownership_by_node: BTreeMap<u64, usize> = BTreeMap::new();
            let mut chats_count = 0usize;
            let mut draining_chats = 0usize;
            let mut total_inbox = 0usize;
            let mut total_outbox = 0usize;

            for (_, chat) in machine.chats() {
                chats_count += 1;
                if let Some(owner) = chat.owner {
                    *ownership_by_node.entry(owner.worker.node).or_insert(0) += 1;
                }
                if chat.draining_to.is_some() {
                    draining_chats += 1;
                }
                total_inbox += chat.inbox.len();
                total_outbox += chat.outbox.len();
            }

            let log_len = replica.log().len();
            let disk_bytes = 2048_u64
                .saturating_add((log_len as u64).saturating_mul(384))
                .saturating_add((chats_count as u64).saturating_mul(192));

            shards.push(ShardTopology {
                shard,
                base_slot: replica.base_slot(),
                last_slot: replica.last_slot(),
                log_len,
                config_version: replica.config_version(),
                is_joint_config: replica.config().is_joint(),
                voters: replica.config().primary_voters().to_vec(),
                steady_leader: replica.steady_leader().map(|b| (b.counter, b.node)),
                control_queue_len: 0,
                admit_queue_len: 0,
                has_active_proposal: false,
                chats_count,
                ownership_by_node,
                draining_chats,
                total_inbox,
                total_outbox,
                receipt_count: machine.receipt_count(),
                disk_bytes,
            });
        }

        let peers: Vec<PeerTopologyView> = self
            .known_nodes
            .iter()
            .map(|&nid| {
                let peer_boot = self.net.replica(0, nid).map_or(1, |r| r.worker().boot);
                let state = if self.crashed_nodes.contains(&nid) {
                    String::from("Dead")
                } else if self.drained_nodes.contains(&nid) {
                    String::from("Draining")
                } else if self.partitioned && ((cluster_node == 3) != (nid == 3)) {
                    String::from("Suspect")
                } else {
                    String::from("Alive")
                };
                let free_capacity = if state == "Alive" { 100 } else { 0 };
                let incarnation = if self.drained_nodes.contains(&nid) {
                    2
                } else {
                    1
                };
                PeerTopologyView {
                    node_id: nid,
                    boot_id: peer_boot,
                    addr: format!("10.0.0.{nid}:700{nid}"),
                    role: String::from("Voter"),
                    state,
                    incarnation,
                    free_capacity,
                }
            })
            .collect();

        ClusterTopology {
            cluster_id: String::from("relega-prod-sim"),
            node_id: cluster_node,
            boot_id,
            role: String::from("Voter"),
            listen_addr: format!("10.0.0.{cluster_node}:700{cluster_node}"),
            peers,
            shards,
        }
    }
}

/// Build the 3 standard virtual node targets (`node-1`, `node-2`, `node-3`).
#[must_use]
pub fn default_virtual_targets() -> Vec<NodeTarget> {
    ["node-1", "node-2", "node-3"]
        .into_iter()
        .map(|name| NodeTarget {
            label: String::from(name),
            endpoint: Endpoint::Virtual {
                name: String::from(name),
            },
            token: None,
        })
        .collect()
}

/// Helper for seeding committed commands onto `net` during scenario construction.
pub(crate) fn commit_cluster_chat(
    net: &mut Network,
    shard: usize,
    proposer: u64,
    owner_node: u64,
    chat_id: i64,
    payload: &[u8],
) {
    let key = ChatKey::entity(1, chat_id);
    net.propose(
        shard,
        proposer,
        ClusterCommand::Admit {
            key: key.clone(),
            update_id: chat_id,
            payload: payload.to_vec(),
        },
    );
    let _ = net.run(128);
    net.propose(
        shard,
        proposer,
        ClusterCommand::Claim {
            key,
            worker: Worker {
                node: owner_node,
                boot: 1,
            },
        },
    );
    let _ = net.run(128);
}

fn resolve_cluster_node_id(target: &NodeTarget, fallback_id: u64) -> u64 {
    if let Endpoint::Virtual { name } = &target.endpoint
        && let Some(num) = name
            .strip_prefix("node-")
            .and_then(|s| s.parse::<u64>().ok())
    {
        return num;
    }
    if let Some(num) = target
        .label
        .strip_prefix("node-")
        .and_then(|s| s.parse::<u64>().ok())
    {
        return num;
    }
    fallback_id.clamp(1, 9)
}

fn merge_json(target: &mut Value, patch: Value) {
    match (target, patch) {
        (Value::Object(dst), Value::Object(src)) => {
            for (k, v) in src {
                if v.is_null() {
                    dst.remove(&k);
                } else {
                    merge_json(dst.entry(k).or_insert(Value::Null), v);
                }
            }
        }
        (dst, src) => *dst = src,
    }
}
