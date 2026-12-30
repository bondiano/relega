//! MVU messages ([`Msg`]) and asynchronous side-effect commands ([`Command`]).

use relega_inspect_wire::ClusterTopology;
use relega_inspect_wire::wire::{
    ActorDetailResponse, ActorsListResponse, AgentsSnapshotWire, AuditEntry, ChannelsSnapshotWire,
    NodeSummaryResponse, PatchMode, RoutesResponse,
};
use relega_storage::{DurableDiagnostics, ReconcileAction, UnknownEffectInfo};
use serde_json::Value;

use crate::event::{KeyCode, KeyEvent};
use crate::model::Screen;
use crate::mouse::{ClickAction, ScrollPane};
use crate::target::{ActorsQueryParams, NodeTarget, SseMessage};

/// Snapshot bundle returned by one background active-node poll.
#[derive(Clone, Debug)]
pub struct ActivePollData {
    /// Latest `/_relega/summary`.
    pub summary: NodeSummaryResponse,
    /// Latest `/_relega/actors` if fetched.
    pub actors: Option<ActorsListResponse>,
    /// Latest `/_relega/routes` if fetched.
    pub routes: Option<RoutesResponse>,
    /// Latest `/_relega/audit` if fetched.
    pub audit: Option<Vec<AuditEntry>>,
    /// Latest `/_relega/durable/diagnostics` if attached and fetched.
    pub durable: Option<DurableDiagnostics>,
    /// Latest `/_relega/cluster/topology` if attached and fetched.
    pub cluster: Option<ClusterTopology>,
    /// Latest `/_relega/agents` if attached and fetched.
    pub agents: Option<AgentsSnapshotWire>,
    /// Latest `/_relega/channels` if attached and fetched.
    pub channels: Option<ChannelsSnapshotWire>,
    /// Latest `/_relega/actors/{key}` for the selected actor if fetched.
    pub actor_detail: Option<ActorDetailResponse>,
}

/// Every event entering [`crate::update::update`]: terminal input, mouse actions,
/// timers, and async background task replies.
#[derive(Clone, Debug)]
pub enum Msg {
    /// Quit the observer cleanly.
    Quit,
    /// Terminal resized; re-layout on next frame.
    Resize,
    /// Open the fullscreen Hub screen.
    GoHub,
    /// Navigate to a specific screen.
    GoScreen(Screen),
    /// Return to the previous entry in the navigation history stack (`Backspace`).
    Back,
    /// Cycle pane focus inside the active screen (`Tab` / `Shift+Tab`).
    TabPane {
        /// Cycle in reverse order when `true`.
        back: bool,
    },
    /// Switch to the previous configured node (`[`).
    PrevNode,
    /// Switch to the next configured node (`]`).
    NextNode,
    /// Select a specific node slot by index.
    SelectNode(usize),
    /// Force an immediate refresh of the active node (`r`).
    RefreshNow,
    /// Open the universal Command Palette (`Ctrl+P` / `:`).
    OpenPalette,
    /// Open the keyboard shortcut help modal (`?`).
    OpenHelp,
    /// Open the Add Node modal (`+` / `a` in Hub).
    OpenAddNode,
    /// Toggle `tachyonfx` transitions on or off.
    ToggleMotion,
    /// Launch or stop the embedded live `DemoSandbox`.
    ToggleDemo,
    /// Remove a configured node by its stable ID.
    RemoveNode(u64),
    /// Cursor navigation key for the focused pane (`Up`/`Down`/`j`/`k`/`PgUp`/`PgDn`/`Home`/`End`/`Left`/`Right`).
    Move(KeyCode),
    /// Primary contextual action on the highlighted item (`Enter`).
    Enter,
    /// Mouse click mapped by [`crate::mouse::MouseMap`].
    Click(ClickAction),
    /// Mouse wheel scroll over a pane.
    Wheel {
        /// Target scrollable pane.
        pane: ScrollPane,
        /// Signed row delta (positive scrolls down).
        rows: isize,
    },
    /// Copy the current focused entity (state JSON, payload, reproducer, key, or error) via OSC 52.
    CopyCurrent,
    /// Cycle actor table sort order (`s` on Actors).
    CycleActorSort,
    /// Cycle actor filter preset (`f` on Actors).
    CycleActorFilter,
    /// Open search prompt (`/` on Actors or Live Tap).
    OpenSearch,
    /// Open inline JSON state editor (`p` on Actors).
    OpenStateEditor,
    /// Suspend TUI and edit selected actor state in `$EDITOR` (`e` on Actors).
    OpenExternalEditor,
    /// Open synthetic event injection modal (`i` on Actors).
    OpenInjectEvent,
    /// Start targeted live SSE tap for the selected actor (`t` on Actors).
    TapSelectedActor,
    /// Preview generated Rust reproducer test (`x` on Actors).
    OpenReproducer,
    /// Prompt confirmation before resetting actor state (`R` on Actors).
    PromptResetState,
    /// Prompt confirmation before evicting an actor (`E` on Actors).
    PromptEvictActor,
    /// Unquarantine the selected (or first quarantined) actor (`U` on Actors).
    UnquarantineActor,
    /// Cancel an armed short wait (`c` on Actors).
    CancelWait,
    /// Cycle live heatmap sort column (`s` on Routes).
    CycleHeatmapSort,
    /// Open reconciliation picker for the selected unknown effect (`r` on Durable).
    OpenReconcile,
    /// Retry the selected exhausted durable inbox head (`y` on Durable).
    RetryExhaustedHead,
    /// Prompt confirmation before compacting the selected shard (`C` on Cluster).
    PromptCompactShard,
    /// Prompt confirmation before draining or resuming the local cluster node (`D` on Cluster).
    PromptDrainToggle,
    /// Open the Joint Consensus voter reconfiguration modal for the selected shard (`V` on Cluster).
    OpenReconfigureVoters,
    /// Trigger immediate catch-up sync for the selected shard (`S` on Cluster).
    TriggerShardSync,
    /// Fetch and preview a deterministic cluster simulation reproducer (`x` on Cluster).
    OpenClusterReproducer,
    /// Add or switch to the selected SWIM peer as an inspect target (`a` on Cluster).
    ConnectSwimPeer,
    /// Pause or resume live SSE stream ingestion (`Space` on Live Tap).
    ToggleTapPause,
    /// Switch Live Tap back to global `/_relega/events` (`g` on Live Tap).
    SwitchGlobalEvents,
    /// Clear collected SSE stream entries (`x` on Live Tap).
    ClearStream,
    /// Jump to the tail of Live Tap and re-enable auto-follow (`G` / `End` on Live Tap).
    JumpTapEnd,
    /// Prompt HITL approval confirmation for the selected paused agent run (`a` on `7:Agents`).
    PromptHitlApprove,
    /// Prompt HITL rejection confirmation for the selected paused agent run (`x` on `7:Agents`).
    PromptHitlReject,
    /// Prompt Time-Travel Fork/Replay confirmation from the selected `ReAct` step (`f` on `7:Agents`).
    PromptForkAgentRun,
    /// Key event routed to the currently open modal overlay.
    ModalKey(KeyEvent),
    /// Close the active modal overlay.
    CloseModal,
    /// Periodic active-node refresh tick.
    TickPoll,
    /// Periodic background health-ping tick for inactive nodes.
    TickHealth,
    /// Result of a background active-node poll.
    ActivePollFinished {
        /// Stable ID of the node polled.
        node_id: u64,
        /// Fresh snapshot or transport error.
        result: Result<Box<ActivePollData>, String>,
    },
    /// Result of a background `/summary` health ping for an inactive node.
    HealthPingFinished {
        /// Stable ID of the node pinged.
        node_id: u64,
        /// Fresh summary or transport error.
        result: Result<Box<NodeSummaryResponse>, String>,
    },
    /// Result of a targeted `/_relega/actors/{key}` fetch.
    ActorDetailLoaded {
        /// Stable ID of the queried node.
        node_id: u64,
        /// Requested actor routing key.
        key: String,
        /// Fresh detail or error message.
        result: Result<Box<ActorDetailResponse>, String>,
    },
    /// Result of an async admin mutation (patch, reset, inject, evict, reconcile, compact, etc.).
    MutationFinished {
        /// Stable ID of the mutated node.
        node_id: u64,
        /// Outcome summary string or error message.
        result: Result<String, String>,
        /// Clear cached actor detail after eviction.
        clear_detail: bool,
        /// Optional actor key to refetch immediately after mutation.
        refetch_key: Option<String>,
    },
    /// Result of editing actor JSON state in an external `$EDITOR`.
    ExternalEditorFinished {
        /// Stable ID of the target node.
        node_id: u64,
        /// Target actor key.
        key: String,
        /// Optimistic revision captured before launching `$EDITOR`.
        revision: u64,
        /// `Ok(Some(json))` if changed, `Ok(None)` if unchanged, `Err(msg)` on failure.
        result: Result<Option<Value>, String>,
    },
    /// Outcome of spawning the embedded live `DemoSandbox`.
    DemoStarted(Result<NodeTarget, String>),
    /// Notification that the embedded `DemoSandbox` has shut down.
    DemoStopped,
    /// Incoming live SSE message from the active node's stream.
    SseReceived {
        /// Stable ID of the node emitting this SSE event.
        node_id: u64,
        /// Decoded SSE payload.
        message: SseMessage,
    },
    /// Result of fetching a cluster shard reproducer (`GET /_relega/cluster/reproducer`).
    ClusterReproducerLoaded {
        /// Stable ID of the queried node.
        node_id: u64,
        /// Shard index requested.
        shard: usize,
        /// Rendered Rust test skeleton or error message.
        result: Result<String, String>,
    },
    /// Outcome of an OSC 52 clipboard write.
    ClipboardResult(Result<String, String>),
}

/// Asynchronous side-effect commands emitted by [`crate::update::update`] for
/// [`crate::runner`] to execute outside the pure MVU state machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Exit the TUI cleanly.
    Quit,
    /// Poll the active node in the background.
    PollActive {
        /// Stable ID of the node to poll.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Current Actors tab query parameters.
        actors_query: ActorsQueryParams,
        /// Currently selected actor key to refresh detail for, if any.
        selected_actor: Option<String>,
    },
    /// Perform a lightweight `/_relega/summary` health ping on an inactive node.
    PingNodeHealth {
        /// Stable ID of the inactive node.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
    },
    /// Fetch `/_relega/actors/{key}` immediately in the background.
    FetchActorDetail {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Actor routing key.
        key: String,
    },
    /// Commit a JSON state patch via `PATCH /_relega/actors/{key}/state`.
    ApplyStatePatch {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Actor routing key.
        key: String,
        /// Optimistic revision.
        expected_revision: Option<u64>,
        /// Replace or RFC 7396 merge mode.
        mode: PatchMode,
        /// Parsed JSON value.
        state: Value,
    },
    /// Suspend terminal raw mode + mouse capture, run `$EDITOR`, then return [`Msg::ExternalEditorFinished`].
    OpenExternalEditor {
        /// Stable node ID.
        node_id: u64,
        /// Target actor key.
        key: String,
        /// Optimistic revision.
        revision: u64,
        /// Pretty initial JSON state snapshot.
        initial_json: String,
    },
    /// Reset actor state via `POST /_relega/actors/{key}/state/reset`.
    ResetState {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Actor routing key.
        key: String,
        /// Optimistic revision.
        expected_revision: Option<u64>,
    },
    /// Inject a synthetic JSON event via `POST /_relega/actors/{key}/inject`.
    InjectEvent {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Actor routing key.
        key: String,
        /// Parsed event payload.
        event: Value,
        /// Dispatch on high-priority lane.
        high_priority: bool,
    },
    /// Evict an actor from memory.
    EvictActor {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Actor routing key.
        key: String,
    },
    /// Unquarantine a routing key.
    UnquarantineActor {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Actor routing key.
        key: String,
    },
    /// Cancel an armed short wait on an actor.
    CancelWait {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Actor routing key.
        key: String,
    },
    /// Submit an operator HITL Approve/Reject decision via `POST /_relega/agents/{run_id}/hitl`.
    DecideHitl {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Agent run identifier.
        run_id: String,
        /// Pending approval identifier.
        approval_id: String,
        /// True to approve, false to reject.
        approve: bool,
    },
    /// Fork and replay an agent run from step `0..=up_to_step` via `POST /_relega/agents/{run_id}/fork`.
    ForkAgentRun {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Source agent run identifier.
        run_id: String,
        /// Last preserved 0-based `ReAct` step index.
        up_to_step: u32,
    },
    /// Reconcile an unknown durable outbox effect.
    ReconcileEffect {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Effect descriptor.
        effect: UnknownEffectInfo,
        /// Chosen reconciliation decision.
        action: ReconcileAction,
    },
    /// Re-enable an exhausted durable inbox head.
    RetryDurableHead {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Actor address.
        address: String,
    },
    /// Trigger shard consensus compaction.
    CompactShard {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Shard index.
        shard: usize,
    },
    /// Mark the local cluster node as `Draining` via `POST /_relega/cluster/drain`.
    DrainNode {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
    },
    /// Resume the local cluster node from `Draining` via `POST /_relega/cluster/undrain`.
    UndrainNode {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
    },
    /// Reconfigure a shard's voters via Joint Consensus (`POST /_relega/cluster/reconfigure`).
    ReconfigureVoters {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Shard index.
        shard: usize,
        /// Target voter node IDs.
        new_voters: Vec<u64>,
    },
    /// Trigger immediate catch-up sync on a shard (`POST /_relega/cluster/sync`).
    TriggerShardSync {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Shard index.
        shard: usize,
    },
    /// Fetch a deterministic cluster simulation reproducer (`GET /_relega/cluster/reproducer`).
    FetchClusterReproducer {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Shard index.
        shard: usize,
    },
    /// Start or switch the active SSE subscription (`None` = global events, `Some(key)` = actor tap).
    StartStream {
        /// Stable node ID.
        node_id: u64,
        /// Connection descriptor.
        target: NodeTarget,
        /// Optional actor key for targeted tap.
        actor_key: Option<String>,
    },
    /// Abort any active SSE subscription.
    StopStream,
    /// Spawn an embedded live `DemoSandbox` in the background.
    StartDemo,
    /// Shut down the embedded `DemoSandbox`.
    StopDemo,
    /// Copy text to the host clipboard via OSC 52.
    CopyClipboard {
        /// Short label describing what was copied (for toast feedback).
        label: String,
        /// UTF-8 clipboard payload.
        text: String,
    },
}
