//! Live invariant evaluator projecting `SimWorld` + `Model` into the JSON
//! checklist consumed by the `/course/observer/` browser workstation.

#![forbid(unsafe_code)]

use relega_observer::model::{Model, Screen};
use serde::{Deserialize, Serialize};

use crate::world::SimWorld;

/// One sub-goal status entry inside [`WorkstationState`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalStatus {
    /// Stable goal identifier matching `website/src/lib/observer-cases.ts`.
    pub id: String,
    /// `true` once the corresponding invariant/action is satisfied.
    pub done: bool,
}

/// Active chaos flags displayed in Chaos Lab mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChaosFlags {
    /// Whether the simulated cluster network is currently split.
    pub partitioned: bool,
    /// Crashed node ID, if any.
    pub crashed_node: Option<u64>,
    /// Whether a disk write failure is armed.
    pub disk_fault_armed: bool,
}

/// Serialized snapshot polled by the browser workstation sidebar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkstationState {
    /// Active case identifier (`"01-orientation"` .. `"10-prod-cascade"` or `"sandbox"`).
    pub case_id: String,
    /// Active TUI screen slug (`"hub"`, `"overview"`, `"actors"`, ...).
    pub active_screen: String,
    /// Active virtual node label (`"node-1"`, ...).
    pub active_node: String,
    /// `true` when every goal for this case is satisfied (`false` in sandbox).
    pub all_satisfied: bool,
    /// Ordered sub-goal statuses.
    pub goals: Vec<GoalStatus>,
    /// Live chaos flags.
    pub chaos_flags: ChaosFlags,
}

/// Return the lowercase slug for a [`Screen`].
#[must_use]
pub const fn screen_slug(screen: Screen) -> &'static str {
    match screen {
        Screen::Hub => "hub",
        Screen::Overview => "overview",
        Screen::Actors => "actors",
        Screen::Routes => "routes",
        Screen::Durable => "durable",
        Screen::Cluster => "cluster",
        Screen::Tap => "tap",
        Screen::Agents => "agents",
        Screen::Channels => "channels",
    }
}

/// Evaluate the current case's goals against real `SimWorld` and `Model` state.
#[must_use]
pub fn evaluate(world: &SimWorld, model: &Model) -> WorkstationState {
    let goals = evaluate_goals(world, model);
    let all_satisfied = !goals.is_empty() && goals.iter().all(|g| g.done);
    let active_node = model
        .node()
        .map_or_else(|| String::from("node-1"), |n| n.target.label.clone());

    WorkstationState {
        case_id: world.case_id.clone(),
        active_screen: String::from(screen_slug(model.screen)),
        active_node,
        all_satisfied,
        goals,
        chaos_flags: ChaosFlags {
            partitioned: world.partitioned,
            crashed_node: world.crashed_nodes.iter().next().copied(),
            disk_fault_armed: world.disk_fault_armed,
        },
    }
}

fn goal(id: &str, done: bool) -> GoalStatus {
    GoalStatus {
        id: String::from(id),
        done,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "declarative per-case invariant evaluator across all 10 incident cases"
)]
fn evaluate_goals(world: &SimWorld, model: &Model) -> Vec<GoalStatus> {
    let t = &world.tracker;
    match world.case_id.as_str() {
        "01-orientation" => vec![
            goal("switch_node", t.switched_node),
            goal("visit_overview", t.visited_screens.contains("overview")),
            goal("use_palette", t.used_palette_to_actors),
        ],
        "02-quarantine" => vec![
            goal(
                "filter_quarantined",
                t.visited_screens.contains("actors") && t.selected_order_bad,
            ),
            goal("export_reproducer", t.exported_actor_repro),
            goal(
                "unquarantine_actor",
                !world.is_actor_quarantined("order-bad")
                    && t.unquarantined_keys.contains("order-bad"),
            ),
        ],
        "03-state-wait-inject" => vec![
            goal(
                "cancel_wait",
                t.cancelled_waits.contains("order-stuck") && !world.has_active_wait("order-stuck"),
            ),
            goal("patch_state", t.patched_keys.contains("order-stuck")),
            goal("inject_event", t.injected_keys.contains("order-stuck")),
        ],
        "04-unknown-outbox" => {
            let diag = world.durable.durable_diagnostics();
            vec![
                goal("visit_durable", t.visited_screens.contains("durable")),
                goal(
                    "reconcile_unknown",
                    diag.unknown_effects.is_empty()
                        && t.reconciled_addresses.contains("order:1042"),
                ),
            ]
        }
        "05-exhausted-gap" => {
            let diag = world.durable.durable_diagnostics();
            vec![
                goal("focus_exhausted", t.focused_durable_exhausted),
                goal(
                    "retry_head",
                    diag.exhausted_inboxes.is_empty() && t.retried_heads.contains("order:2099"),
                ),
                goal("inspect_subscriptions", t.focused_durable_subs),
            ]
        }
        "06-routes-tap" => vec![
            goal("visit_routes", t.visited_screens.contains("routes")),
            goal("sort_heatmap_errors", t.sorted_heatmap_errors),
            goal(
                "filter_live_tap",
                t.visited_screens.contains("tap")
                    && model.tap_filter.to_ascii_lowercase().contains("fail"),
            ),
        ],
        "07-partition-quorum" => {
            let slot1 = world.shard_last_slot(0, 1);
            let slot3 = world.shard_last_slot(0, 3);
            vec![
                goal("inspect_cluster", t.visited_screens.contains("cluster")),
                goal("switch_lagging_node", t.visited_node_3),
                goal(
                    "sync_converged",
                    t.triggered_sync_on_node3 && slot1 > 0 && slot3 >= slot1,
                ),
            ]
        }
        "08-wal-drain-reconfig" => {
            let base0 = world.shard_base_slot(0, 1);
            let voters = world.shard_voters(0, 1);
            vec![
                goal("compact_shard", t.compacted_shard0 && base0 > 0),
                goal("drain_node", world.drained_nodes.contains(&3)),
                goal("reconfig_voters", voters == vec![1, 2, 4]),
                goal("cluster_repro", t.exported_cluster_repro),
            ]
        }
        "09-agents-channels" => {
            let settled = world
                .agents
                .runs
                .iter()
                .find(|r| r.run_id == "run-refund-1042")
                .is_some_and(|r| r.pending_hitl.is_none());
            vec![
                goal("visit_agents", t.visited_screens.contains("agents")),
                goal("decide_hitl", settled && t.decided_hitl),
                goal("visit_channels", t.visited_screens.contains("channels")),
            ]
        }
        "10-prod-cascade" => {
            let diag = world.durable.durable_diagnostics();
            let slot1 = world.shard_last_slot(0, 1);
            let slot3 = world.shard_last_slot(0, 3);
            let hitl_done = world
                .agents
                .runs
                .iter()
                .find(|r| r.run_id == "run-escalate-9001")
                .is_some_and(|r| r.pending_hitl.is_none());
            vec![
                goal(
                    "clear_quarantine",
                    !world.is_actor_quarantined("order-vip")
                        && t.unquarantined_keys.contains("order-vip"),
                ),
                goal(
                    "clear_unknown",
                    diag.unknown_effects.is_empty()
                        && t.reconciled_addresses.contains("order:9001"),
                ),
                goal(
                    "sync_cluster",
                    t.triggered_sync_on_node3 && slot1 > 0 && slot3 >= slot1,
                ),
                goal("settle_hitl", hitl_done && t.decided_hitl),
            ]
        }
        _ => Vec::new(),
    }
}
