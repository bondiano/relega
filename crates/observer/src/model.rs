//! Pure MVU application model for `relega-observer`: screens, focus states,
//! viewports/cursors, navigation history, multi-node telemetry slots, modals,
//! and Command Palette query entries. Only [`crate::update::update`] mutates it.

use std::collections::VecDeque;
use std::ops::Range;

use relega_inspect_wire::ClusterTopology;
use relega_inspect_wire::wire::{
    ActorDetailResponse, ActorsListResponse, AgentsSnapshotWire, AuditEntry, ChannelsSnapshotWire,
    NodeSummaryResponse, PatchMode, RouteHeatmapWire, RoutesResponse,
};
use relega_storage::{DurableDiagnostics, UnknownEffectInfo};

use crate::event::KeyCode;
use crate::kit::{Tone, fuzzy_score};
use crate::target::{ActorsQueryParams, NodeTarget, SseMessage};

const MAX_HISTORY_POINTS: usize = 60;
const MAX_STREAM_ENTRIES: usize = 500;
const MAX_NAV_HISTORY: usize = 64;

/// Top-level screens of `relega-observer`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Screen {
    /// Two-column launcher hub with live section counters, preview, and node manager.
    #[default]
    Hub,
    /// Fleet KPIs, capacity bars, sparklines, interactive stage funnel, and audit feed.
    Overview,
    /// Filterable/sortable actors table, redacted JSON inspector, and Flight Recorder.
    Actors,
    /// Static route tree, shadowed-route linter, and sortable live heatmap.
    Routes,
    /// Durable unknown outbox effects, exhausted inboxes, and subscription lag.
    Durable,
    /// Consensus shards, SWIM membership peers, and ownership distribution.
    Cluster,
    /// Real-time SSE stream viewer for global events or targeted actor taps.
    Tap,
    /// Durable AI Agents, HITL approvals, `ReAct` traces, budgets, and MCP servers.
    Agents,
    /// Omni-Channel transport health, lag/rate-limits, durable streams, and `/link` bindings.
    Channels,
}

impl Screen {
    /// Ordered operational tabs displayed in the header and Hub rail menu.
    pub const TABS: [Self; 8] = [
        Self::Overview,
        Self::Actors,
        Self::Routes,
        Self::Durable,
        Self::Cluster,
        Self::Tap,
        Self::Agents,
        Self::Channels,
    ];

    /// Short title displayed in the header tab strip.
    #[must_use]
    pub const fn tab_label(self) -> &'static str {
        match self {
            Self::Hub => "0:Hub",
            Self::Overview => "1:Overview",
            Self::Actors => "2:Actors",
            Self::Routes => "3:Routes",
            Self::Durable => "4:Durable",
            Self::Cluster => "5:Cluster",
            Self::Tap => "6:Live Tap",
            Self::Agents => "7:Agents",
            Self::Channels => "8:Channels",
        }
    }

    /// Clean human title without shortcut prefix.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Hub => "Hub",
            Self::Overview => "Overview",
            Self::Actors => "Actors",
            Self::Routes => "Routes",
            Self::Durable => "Durable",
            Self::Cluster => "Cluster",
            Self::Tap => "Live Tap",
            Self::Agents => "Agents",
            Self::Channels => "Channels",
        }
    }

    /// One-line description displayed in the Hub preview and Command Palette.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::Hub => "Launcher menu, live alert summary, and node connections",
            Self::Overview => "Fleet KPIs, capacity bars, sparklines, stage funnel, and audit log",
            Self::Actors => "Live actors table, syntax-highlighted JSON state, and Flight Recorder",
            Self::Routes => "Static route evaluation tree, shadow linter, and live latency heatmap",
            Self::Durable => "Unknown outbox reconciliation, exhausted inbox retry, and stream lag",
            Self::Cluster => "Multi-Paxos shards, SWIM membership peers, and ownership balance",
            Self::Tap => "Real-time SSE event stream and targeted actor turn tap",
            Self::Agents => {
                "Durable AI agent runs, HITL approval gates, ReAct traces, and MCP health"
            }
            Self::Channels => {
                "Omni-Channel status, lag/rate-limits, durable streams, and /link table"
            }
        }
    }

    /// Zero-based index inside [`Self::TABS`], or `None` for [`Self::Hub`].
    #[must_use]
    pub const fn tab_index(self) -> Option<usize> {
        match self {
            Self::Hub => None,
            Self::Overview => Some(0),
            Self::Actors => Some(1),
            Self::Routes => Some(2),
            Self::Durable => Some(3),
            Self::Cluster => Some(4),
            Self::Tap => Some(5),
            Self::Agents => Some(6),
            Self::Channels => Some(7),
        }
    }

    /// Parse a CLI `--screen` value.
    #[must_use]
    pub fn from_cli_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "hub" | "home" | "menu" => Some(Self::Hub),
            "overview" => Some(Self::Overview),
            "actors" => Some(Self::Actors),
            "routes" => Some(Self::Routes),
            "durable" => Some(Self::Durable),
            "cluster" => Some(Self::Cluster),
            "tap" | "live" | "events" => Some(Self::Tap),
            "agents" | "agent" | "hitl" | "mcp" => Some(Self::Agents),
            "channels" | "channel" | "omni" => Some(Self::Channels),
            _ => None,
        }
    }
}

/// Focused pane on the Hub screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HubFocus {
    /// Left navigation rail menu.
    #[default]
    Menu,
    /// Right node connections panel.
    Nodes,
}

/// Focused interactive pane on the Overview screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverviewFocus {
    /// Stage Funnel list.
    #[default]
    Stages,
    /// Admin Audit Log list.
    Audit,
}

/// Focused pane on the Actors screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActorsFocus {
    /// Left live actors table.
    #[default]
    List,
    /// Top-right redacted JSON state viewer.
    State,
    /// Bottom-right Flight Recorder turn log.
    Recorder,
}

impl ActorsFocus {
    /// Cycle forward or backward through the three Actors panes.
    #[must_use]
    pub const fn step(self, back: bool) -> Self {
        match (self, back) {
            (Self::List, false) | (Self::Recorder, true) => Self::State,
            (Self::State, false) | (Self::List, true) => Self::Recorder,
            (Self::Recorder, false) | (Self::State, true) => Self::List,
        }
    }
}

/// Focused pane on the Routes screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoutesFocus {
    /// Static Route Tree table.
    #[default]
    Tree,
    /// Live Route Heatmap table.
    Heatmap,
}

/// Sort order for the Live Route Heatmap table (`s` on Routes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HeatmapSort {
    /// Highest hit count first.
    #[default]
    Hits,
    /// Highest error count first.
    Errors,
    /// Highest average latency first.
    AvgLatency,
    /// Highest max latency first.
    MaxLatency,
}

impl HeatmapSort {
    /// Short label for the heatmap pane title.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hits => "hits",
            Self::Errors => "errors",
            Self::AvgLatency => "avg",
            Self::MaxLatency => "max",
        }
    }

    /// Cycle to the next sort order.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Hits => Self::Errors,
            Self::Errors => Self::AvgLatency,
            Self::AvgLatency => Self::MaxLatency,
            Self::MaxLatency => Self::Hits,
        }
    }
}

/// Focused pane on the Durable screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DurableFocus {
    /// Unknown outbox effects table.
    #[default]
    Unknown,
    /// Exhausted inbox heads table.
    Exhausted,
    /// Stream subscriptions lag table.
    Subscriptions,
}

impl DurableFocus {
    /// Cycle forward or backward through the three Durable panes.
    #[must_use]
    pub const fn step(self, back: bool) -> Self {
        match (self, back) {
            (Self::Unknown, false) | (Self::Subscriptions, true) => Self::Exhausted,
            (Self::Exhausted, false) | (Self::Unknown, true) => Self::Subscriptions,
            (Self::Subscriptions, false) | (Self::Exhausted, true) => Self::Unknown,
        }
    }
}

/// Focused pane on the Cluster screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClusterFocus {
    /// Consensus shards table.
    #[default]
    Shards,
    /// SWIM peers table.
    Peers,
}

/// Focused pane on the Live Tap screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TapFocus {
    /// Left live SSE event list.
    #[default]
    Events,
    /// Right JSON payload inspector.
    Payload,
}

/// Focused pane on the `7:Agents` screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentsFocus {
    /// Left agent runs table.
    #[default]
    Runs,
    /// Top-right `ReAct` trace & HITL detail panel.
    Trace,
    /// Bottom-right MCP servers table.
    Mcp,
}

impl AgentsFocus {
    /// Cycle forward or backward through the three Agents panes.
    #[must_use]
    pub const fn step(self, back: bool) -> Self {
        match (self, back) {
            (Self::Runs, false) | (Self::Mcp, true) => Self::Trace,
            (Self::Trace, false) | (Self::Runs, true) => Self::Mcp,
            (Self::Mcp, false) | (Self::Trace, true) => Self::Runs,
        }
    }
}

/// Focused pane on the `8:Channels` screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChannelsFocus {
    /// Top-left Omni channels health & lag table.
    #[default]
    Channels,
    /// Top-right active coalesced durable streams table.
    Streams,
    /// Bottom `/link` cross-channel bindings table.
    Links,
}

impl ChannelsFocus {
    /// Cycle forward or backward through the three Channels panes.
    #[must_use]
    pub const fn step(self, back: bool) -> Self {
        match (self, back) {
            (Self::Channels, false) | (Self::Links, true) => Self::Streams,
            (Self::Streams, false) | (Self::Channels, true) => Self::Links,
            (Self::Links, false) | (Self::Streams, true) => Self::Channels,
        }
    }
}

/// Actor table sort order cycled via `s`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActorSort {
    /// Sort alphabetically by routing key.
    Key,
    /// Highest mailbox depth first.
    #[default]
    Queue,
    /// Highest total turns first.
    Turns,
    /// Highest errors + panics first.
    Errors,
    /// Slowest last turn latency first.
    Latency,
    /// Longest currently running turn first.
    Stuck,
}

impl ActorSort {
    /// Query parameter string sent to `/_relega/actors?sort=...`.
    #[must_use]
    pub const fn as_query(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Queue => "queue",
            Self::Turns => "turns",
            Self::Errors => "errors",
            Self::Latency => "latency",
            Self::Stuck => "stuck",
        }
    }

    /// Next sort order in cycle.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Key => Self::Queue,
            Self::Queue => Self::Turns,
            Self::Turns => Self::Errors,
            Self::Errors => Self::Latency,
            Self::Latency => Self::Stuck,
            Self::Stuck => Self::Key,
        }
    }
}

/// Filter preset cycled via `f` on the Actors screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActorFilterPreset {
    /// Show all actors.
    #[default]
    All,
    /// Show only actors with non-empty mailbox queues.
    Queued,
    /// Show only actors currently executing a turn for >= 500ms.
    Stuck,
    /// Show only quarantined actors.
    Quarantined,
}

impl ActorFilterPreset {
    /// Display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Queued => "queued>0",
            Self::Stuck => "stuck>=500ms",
            Self::Quarantined => "quarantined",
        }
    }

    /// Next preset in cycle.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Queued,
            Self::Queued => Self::Stuck,
            Self::Stuck => Self::Quarantined,
            Self::Quarantined => Self::All,
        }
    }
}

/// Reusable selection + viewport scroll state modeled after `flick-lang`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    /// Selected row index (for selectable lists/tables).
    pub row: usize,
    /// Top visible row offset in the viewport.
    pub top: usize,
    /// Horizontal pan offset in columns.
    pub column: u16,
    /// Last rendered viewport height in rows.
    pub page: u16,
    /// True after wheel-scrolling so the viewport does not snap back to `row`.
    pub scrolled: bool,
}

impl Cursor {
    /// Compute the visible slice `[start..end)` for `len` total rows and viewport `height`.
    pub fn viewport(&mut self, len: usize, height: u16, follow: bool) -> Range<usize> {
        self.page = height.max(1);
        let visible = usize::from(self.page);
        let last_top = len.saturating_sub(visible);
        if follow && !self.scrolled {
            self.top = self
                .top
                .max(self.row.saturating_add(1).saturating_sub(visible))
                .min(self.row);
        }
        self.top = self.top.min(last_top);
        self.top..self.top.saturating_add(visible).min(len)
    }

    /// Select `row` and re-enable cursor following.
    pub fn select(&mut self, row: usize) {
        self.row = row;
        self.scrolled = false;
    }

    /// Scroll the viewport by signed `rows` (positive scrolls down) without moving `row`.
    pub fn scroll(&mut self, rows: isize, len: usize) {
        let last = len.saturating_sub(usize::from(self.page.max(1)));
        self.top = self.top.saturating_add_signed(rows).min(last);
        self.scrolled = true;
    }

    /// Clamp `row` and `top` after a refresh changes list length.
    pub fn clamp(&mut self, len: usize) {
        if len == 0 {
            self.row = 0;
            self.top = 0;
        } else {
            self.row = self.row.min(len - 1);
            let last_top = len.saturating_sub(usize::from(self.page.max(1)));
            self.top = self.top.min(last_top);
        }
    }

    /// Jump selection and viewport to the final item.
    pub fn jump_end(&mut self, len: usize) {
        if len == 0 {
            self.row = 0;
            self.top = 0;
        } else {
            self.row = len - 1;
            self.top = len.saturating_sub(usize::from(self.page.max(1)));
        }
        self.scrolled = false;
    }

    /// Apply a navigation [`KeyCode`] (`Up`/`Down`/`j`/`k`/`PgUp`/`PgDn`/`Home`/`End`/`Left`/`Right`).
    /// Returns `true` when selection or scroll changed.
    pub fn move_key(&mut self, key: KeyCode, len: usize, follow: bool) -> bool {
        let prev = (self.row, self.top, self.column);
        let target = if follow { &mut self.row } else { &mut self.top };
        let limit = if follow {
            1
        } else {
            usize::from(self.page.max(1))
        };
        let last = len.saturating_sub(limit);
        let page = usize::from(self.page.max(1));
        match key {
            KeyCode::Up | KeyCode::Char('k') => *target = target.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => *target = target.saturating_add(1).min(last),
            KeyCode::PageUp => *target = target.saturating_sub(page),
            KeyCode::PageDown => *target = target.saturating_add(page).min(last),
            KeyCode::Home | KeyCode::Char('g') => *target = 0,
            KeyCode::End | KeyCode::Char('G') => *target = last,
            KeyCode::Left | KeyCode::Char('h') => {
                self.column = self.column.saturating_sub(6);
                return (self.row, self.top, self.column) != prev;
            }
            KeyCode::Right | KeyCode::Char('l') => {
                self.column = self.column.saturating_add(6);
                return (self.row, self.top, self.column) != prev;
            }
            _ => return false,
        }
        self.scrolled = false;
        (self.row, self.top, self.column) != prev
    }
}

/// Saved navigation location pushed before a jump so `Backspace` returns cleanly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// Screen the user jumped from.
    pub screen: Screen,
    /// Active node ID at the time of the jump.
    pub node_id: u64,
    /// Actors filter preset.
    pub actor_filter: ActorFilterPreset,
    /// Actors search query.
    pub actor_search: String,
    /// Actors list cursor.
    pub actor_row: usize,
    /// Actors focused pane.
    pub actors_focus: ActorsFocus,
    /// Overview focused pane.
    pub overview_focus: OverviewFocus,
    /// Routes focused pane.
    pub routes_focus: RoutesFocus,
    /// Durable focused pane.
    pub durable_focus: DurableFocus,
    /// Cluster focused pane.
    pub cluster_focus: ClusterFocus,
    /// Tap focused pane.
    pub tap_focus: TapFocus,
}

/// Cached live telemetry snapshot for one configured `relega-inspect` node.
#[derive(Clone, Debug)]
pub struct NodeSlot {
    /// Stable monotonic ID preventing late async responses from updating the wrong slot.
    pub id: u64,
    /// Connection endpoint & label.
    pub target: NodeTarget,
    /// True when this node belongs to the embedded live `DemoSandbox`.
    pub is_demo: bool,
    /// True once the latest poll or health ping succeeded.
    pub connected: bool,
    /// True while waiting for the first connection response.
    pub connecting: bool,
    /// Last transport or API error string, if disconnected.
    pub last_error: Option<String>,
    /// Latest `/_relega/summary`.
    pub summary: Option<NodeSummaryResponse>,
    /// Latest `/_relega/routes`.
    pub routes: Option<RoutesResponse>,
    /// Latest `/_relega/actors`.
    pub actors: Option<ActorsListResponse>,
    /// Latest `/_relega/actors/{key}` detail for the selected actor.
    pub actor_detail: Option<ActorDetailResponse>,
    /// Latest `/_relega/durable/diagnostics`.
    pub durable: Option<DurableDiagnostics>,
    /// Latest `/_relega/cluster/topology`.
    pub cluster: Option<ClusterTopology>,
    /// Latest `/_relega/agents`.
    pub agents: Option<AgentsSnapshotWire>,
    /// Latest `/_relega/channels`.
    pub channels: Option<ChannelsSnapshotWire>,
    /// Latest `/_relega/audit`.
    pub audit: Vec<AuditEntry>,
    /// Rolling sparkline history of turns processed per poll interval.
    pub turns_history: VecDeque<u64>,
    /// Rolling sparkline history of max `last_turn_us` observed across actors.
    pub latency_history: VecDeque<u64>,
    /// Rolling sparkline history of `in_flight` turns.
    pub inflight_history: VecDeque<u64>,
    prev_total_turns: Option<u64>,
}

impl NodeSlot {
    /// Create a fresh node slot awaiting its initial poll.
    #[must_use]
    pub fn new(id: u64, target: NodeTarget, is_demo: bool) -> Self {
        Self {
            id,
            target,
            is_demo,
            connected: false,
            connecting: true,
            last_error: None,
            summary: None,
            routes: None,
            actors: None,
            actor_detail: None,
            durable: None,
            cluster: None,
            agents: None,
            channels: None,
            audit: Vec::new(),
            turns_history: VecDeque::with_capacity(MAX_HISTORY_POINTS),
            latency_history: VecDeque::with_capacity(MAX_HISTORY_POINTS),
            inflight_history: VecDeque::with_capacity(MAX_HISTORY_POINTS),
            prev_total_turns: None,
        }
    }

    /// Display name from `/summary` when connected, falling back to endpoint label.
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.summary
            .as_ref()
            .map_or(self.target.label.as_str(), |s| s.node_name.as_str())
    }

    /// Semantic health tone for status dots.
    #[must_use]
    pub fn health_tone(&self) -> Tone {
        if self.connecting && self.summary.is_none() {
            return Tone::Muted;
        }
        if !self.connected {
            return Tone::Error;
        }
        let Some(summary) = &self.summary else {
            return Tone::Muted;
        };
        match summary.health.status.as_str() {
            "healthy" => Tone::Ok,
            "draining" | "overloaded" => Tone::Warn,
            _ => Tone::Error,
        }
    }

    /// Record sparkline samples after a fresh active-node poll.
    pub fn push_metrics_sample(&mut self) {
        if let Some(summary) = &self.summary {
            push_ring(&mut self.inflight_history, summary.health.in_flight as u64);
        }
        if let Some(actors) = &self.actors {
            let total_turns: u64 = actors.actors.iter().map(|a| a.turns_total).sum();
            let delta = self
                .prev_total_turns
                .map_or(0, |prev| total_turns.saturating_sub(prev));
            self.prev_total_turns = Some(total_turns);
            push_ring(&mut self.turns_history, delta);
            let max_lat = actors
                .actors
                .iter()
                .map(|a| a.last_turn_us)
                .max()
                .unwrap_or(0);
            push_ring(&mut self.latency_history, max_lat);
        }
    }

    /// Live summary badge shown next to each screen in the Hub rail and header.
    #[must_use]
    pub fn section_badge(&self, screen: Screen) -> Option<(String, Tone)> {
        match screen {
            Screen::Hub | Screen::Tap => None,
            Screen::Overview => self.summary.as_ref().map(|s| {
                (
                    format!(
                        "{} · {}/{} in-flight",
                        s.health.status, s.health.in_flight, s.health.limit
                    ),
                    self.health_tone(),
                )
            }),
            Screen::Actors => self.summary.as_ref().map(|s| {
                let reg = &s.registry;
                let tone = if reg.quarantined_keys > 0 {
                    Tone::Error
                } else if reg.max_queue_depth > 4 {
                    Tone::Warn
                } else {
                    Tone::Ok
                };
                if reg.quarantined_keys > 0 {
                    (
                        format!(
                            "{} active · {} quar",
                            reg.active_actors, reg.quarantined_keys
                        ),
                        tone,
                    )
                } else {
                    (
                        format!("{} active · {} busy", reg.active_actors, reg.busy_actors),
                        tone,
                    )
                }
            }),
            Screen::Routes => self.routes.as_ref().map(|r| {
                if r.shadowed.is_empty() {
                    (format!("{} routes", r.routes.len()), Tone::Accent)
                } else {
                    (
                        format!("{} routes · {} shadowed", r.routes.len(), r.shadowed.len()),
                        Tone::Warn,
                    )
                }
            }),
            Screen::Durable => self.durable.as_ref().map_or_else(
                || Some((String::from("not attached"), Tone::Muted)),
                |d| {
                    let unk = d.unknown_effects.len();
                    let exh = d.exhausted_inboxes.len();
                    let gaps = d.subscriptions.iter().filter(|s| s.gap_detected).count();
                    let tone = if unk > 0 || exh > 0 || gaps > 0 {
                        Tone::Error
                    } else {
                        Tone::Ok
                    };
                    Some((format!("{unk} unk · {exh} exh"), tone))
                },
            ),
            Screen::Cluster => self.cluster.as_ref().map_or_else(
                || Some((String::from("not attached"), Tone::Muted)),
                |c| {
                    let degraded = c.peers.iter().any(|p| p.state != "Alive");
                    let tone = if degraded { Tone::Warn } else { Tone::Ok };
                    Some((
                        format!("{} shards · {} peers", c.shards.len(), c.peers.len()),
                        tone,
                    ))
                },
            ),
            Screen::Agents => self.agents.as_ref().map_or_else(
                || Some((String::from("not attached"), Tone::Muted)),
                |a| {
                    let hitl = a.runs.iter().filter(|r| r.pending_hitl.is_some()).count();
                    let tone = if hitl > 0 {
                        Tone::Warn
                    } else if a.runs.iter().any(|r| r.status == "blocked_by_unknown") {
                        Tone::Error
                    } else {
                        Tone::Ok
                    };
                    Some((format!("{} runs · {hitl} hitl", a.runs.len()), tone))
                },
            ),
            Screen::Channels => self.channels.as_ref().map_or_else(
                || Some((String::from("not attached"), Tone::Muted)),
                |c| {
                    let degraded = c.channels.iter().any(|ch| ch.errors_total > 0);
                    let tone = if degraded { Tone::Warn } else { Tone::Ok };
                    Some((
                        format!(
                            "{} ch · {} links",
                            c.channels.len(),
                            c.linked_accounts.len()
                        ),
                        tone,
                    ))
                },
            ),
        }
    }

    /// Optional compact alert dot for the top one-line header tab strip.
    #[must_use]
    pub fn header_alert_dot(&self, screen: Screen) -> Option<Tone> {
        match screen {
            Screen::Actors => self.summary.as_ref().and_then(|s| {
                if s.registry.quarantined_keys > 0 {
                    Some(Tone::Error)
                } else if s.registry.max_queue_depth > 4 {
                    Some(Tone::Warn)
                } else {
                    None
                }
            }),
            Screen::Routes => self
                .routes
                .as_ref()
                .and_then(|r| (!r.shadowed.is_empty()).then_some(Tone::Warn)),
            Screen::Durable => self.durable.as_ref().and_then(|d| {
                (!d.unknown_effects.is_empty()
                    || !d.exhausted_inboxes.is_empty()
                    || d.subscriptions.iter().any(|s| s.gap_detected))
                .then_some(Tone::Error)
            }),
            Screen::Cluster => self.cluster.as_ref().and_then(|c| {
                c.peers
                    .iter()
                    .any(|p| p.state != "Alive")
                    .then_some(Tone::Warn)
            }),
            Screen::Agents => self.agents.as_ref().and_then(|a| {
                if a.runs.iter().any(|r| r.status == "blocked_by_unknown") {
                    Some(Tone::Error)
                } else if a.runs.iter().any(|r| r.pending_hitl.is_some()) {
                    Some(Tone::Warn)
                } else {
                    None
                }
            }),
            Screen::Channels => self.channels.as_ref().and_then(|c| {
                c.channels
                    .iter()
                    .any(|ch| ch.errors_total > 0)
                    .then_some(Tone::Warn)
            }),
            Screen::Hub | Screen::Overview | Screen::Tap => None,
        }
    }
}

fn push_ring(buf: &mut VecDeque<u64>, value: u64) {
    if buf.len() >= MAX_HISTORY_POINTS {
        let _ = buf.pop_front();
    }
    buf.push_back(value);
}

/// One live entry shown in the `Live Tap` stream viewer.
#[derive(Clone, Debug)]
pub struct StreamEntry {
    /// Source tag (`"TAP"`, `"EVENT"`, or `"INFO"`).
    pub badge: &'static str,
    /// Target actor key or event kind.
    pub subject: String,
    /// Optional actor routing key for cross-entity jumping (`Enter`).
    pub actor_key: Option<String>,
    /// Human-readable one-line summary.
    pub summary: String,
    /// Pretty JSON or text payload.
    pub detail: String,
    /// Optional W3C `OTel` `trace_id` extracted from a tapped turn record.
    pub trace_id: Option<String>,
    /// True when the event indicates an error, panic, quarantine, or slow turn.
    pub is_alert: bool,
}

/// Bottom-bar notification toast with monotonic sequence number for flash animations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    /// Display message.
    pub message: String,
    /// Semantic toast tone.
    pub tone: Tone,
    /// Monotonic counter so identical messages still flash.
    pub seq: u64,
}

/// Search prompt target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchTarget {
    /// Search Actors table (`q=...`).
    Actors,
    /// Substring filter for Live Tap entries.
    Tap,
}

/// Active input field inside [`Modal::AddNode`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AddNodeField {
    /// Endpoint URL (`http://host:port`) or UDS path (`/path/to.sock`).
    #[default]
    Url,
    /// Optional Bearer authentication token.
    Token,
}

/// Destructive or mutating action awaiting explicit confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingAction {
    /// Evict an actor from memory.
    EvictActor(String),
    /// Reset an actor's state back to initial value.
    ResetState {
        /// Target key.
        key: String,
        /// Optimistic expected revision.
        expected_revision: Option<u64>,
    },
    /// Trigger consensus shard compaction.
    CompactShard(usize),
    /// Mark the local cluster node as `Draining`.
    DrainNode,
    /// Resume the local cluster node from `Draining` back to `Alive`.
    UndrainNode,
    /// Execute two-phase Joint Consensus voter reconfiguration on a shard.
    ReconfigureVoters {
        /// Target shard index.
        shard: usize,
        /// Target voter node IDs.
        new_voters: Vec<u64>,
    },
    /// Approve or reject a pending HITL agent tool call.
    HitlDecision {
        /// Target durable agent run identifier.
        run_id: String,
        /// Pending approval identifier.
        approval_id: String,
        /// Tool name shown in audit/toast.
        tool_name: String,
        /// True to approve, false to reject.
        approve: bool,
    },
    /// Time-travel fork and replay an agent run into a new branch from a chosen step.
    ForkAgentRun {
        /// Source agent run identifier.
        run_id: String,
        /// Last preserved 0-based `ReAct` step index.
        up_to_step: u32,
    },
}

/// Executable command represented inside the universal Command Palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteCommand {
    /// Navigate to a screen.
    GoScreen(Screen),
    /// Switch to a node by index.
    SelectNode(usize),
    /// Open Add Node modal.
    OpenAddNode,
    /// Launch or stop the embedded Demo sandbox.
    ToggleDemo,
    /// Force active node refresh.
    RefreshNow,
    /// Toggle `tachyonfx` transitions.
    ToggleMotion,
    /// Jump directly to an actor on the Actors screen.
    JumpActor(String),
    /// Jump to Actors filtered by a route path.
    JumpRoute(String),
    /// Toggle Live Tap pause.
    ToggleTapPause,
    /// Switch Live Tap to global events.
    SwitchGlobalEvents,
    /// Open Help modal.
    OpenHelp,
    /// Open inline state editor for selected actor.
    OpenStateEditor,
    /// Open external `$EDITOR` for selected actor.
    OpenExternalEditor,
    /// Open synthetic event injector for selected actor.
    OpenInjectEvent,
    /// Start targeted SSE tap for selected actor.
    TapSelectedActor,
    /// Preview Rust reproducer for selected actor.
    OpenReproducer,
    /// Copy selected actor's redacted JSON state via OSC 52.
    CopyCurrent,
    /// Prompt state reset for selected actor.
    PromptResetState,
    /// Prompt eviction for selected actor.
    PromptEvictActor,
    /// Unquarantine selected actor.
    UnquarantineActor,
    /// Cancel active wait on selected actor.
    CancelWait,
    /// Compact selected consensus shard.
    PromptCompactShard,
    /// Drain or resume the active cluster node.
    PromptDrainToggle,
    /// Open Joint Consensus voter reconfiguration modal for the selected shard.
    OpenReconfigureVoters,
    /// Trigger immediate catch-up sync for the selected shard.
    TriggerShardSync,
    /// Open deterministic cluster simulation reproducer modal.
    OpenClusterReproducer,
}

/// One ranked entry rendered inside the Command Palette list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteEntry {
    /// Category chip (`"Screen"`, `"Node"`, `"Actor"`, `"Route"`, `"Action"`).
    pub category: &'static str,
    /// Primary title.
    pub title: String,
    /// Secondary detail or shortcut hint.
    pub detail: String,
    /// Accent tone for the category chip.
    pub tone: Tone,
    /// Action executed on `Enter` / click.
    pub command: PaletteCommand,
}

/// Active overlay modal capturing keyboard input.
#[derive(Clone, Debug)]
pub enum Modal {
    /// Scrollable keyboard shortcut reference overlay (`?`).
    Help {
        /// Vertical scroll state.
        scroll: Cursor,
    },
    /// Universal fuzzy Command Palette (`Ctrl+P` / `:`).
    CommandPalette {
        /// Live fuzzy filter query.
        query: String,
        /// Selection & viewport cursor over matched entries.
        cursor: Cursor,
    },
    /// Substring search prompt (`/`).
    Search {
        /// Whether this edits Actors or Live Tap search.
        target: SearchTarget,
        /// Editable query text.
        buffer: String,
    },
    /// Add a new TCP or UDS inspect node on the fly.
    AddNode {
        /// Endpoint URL or UDS path input.
        url: String,
        /// Optional Bearer token input.
        token: String,
        /// Currently focused text field.
        field: AddNodeField,
        /// Inline validation error, if any.
        error: Option<String>,
    },
    /// Scrollable multi-line JSON editor with live syntax validation (`p`).
    StateEditor {
        /// Target actor key.
        key: String,
        /// Optimistic revision captured when opening the editor.
        revision: u64,
        /// Lines of editable JSON text.
        lines: Vec<String>,
        /// Cursor row index.
        row: usize,
        /// Cursor column char index.
        col: usize,
        /// Top visible row index for vertical scrolling.
        scroll_top: usize,
        /// Left visible column index for horizontal scrolling.
        scroll_left: usize,
        /// Patch mode (`Replace` or `Merge`).
        mode: PatchMode,
        /// Live JSON syntax validation error, if any.
        validation_error: Option<String>,
    },
    /// Synthetic JSON event injection modal (`i`).
    InjectEvent {
        /// Target actor key.
        key: String,
        /// Editable JSON event payload.
        buffer: String,
        /// Whether to dispatch on `Priority::High`.
        high_priority: bool,
        /// Live validation error, if any.
        validation_error: Option<String>,
    },
    /// Operator reconciliation picker for an `Unknown` durable outbox effect (`r`).
    Reconcile {
        /// Selected unknown effect.
        effect: UnknownEffectInfo,
        /// Selected option index (`0 = ConfirmDelivered`, `1 = RequeuePending`, `2 = MarkFailed`).
        selected: usize,
    },
    /// Scrollable syntax-highlighted Rust reproducer preview (`x`).
    Reproducer {
        /// Modal title.
        title: String,
        /// Generated Rust test code.
        code: String,
        /// Scroll cursor.
        scroll: Cursor,
    },
    /// Confirmation dialog for destructive mutations.
    Confirm {
        /// Modal title.
        title: String,
        /// Operator confirmation question.
        prompt: String,
        /// Action executed on confirmation.
        action: PendingAction,
    },
    /// Joint Consensus voter reconfiguration dialog (`V` on Cluster).
    ReconfigureVoters {
        /// Target shard index.
        shard: usize,
        /// Active voter IDs currently committed on the shard.
        current_voters: Vec<u64>,
        /// Known SWIM peer IDs available in the cluster.
        known_peers: Vec<u64>,
        /// Editable comma-separated target voter node IDs.
        buffer: String,
        /// Inline validation or quorum warning/error, if any.
        error: Option<String>,
    },
}

/// Startup configuration passed into [`Model::new`].
#[derive(Clone, Copy, Debug)]
pub struct ModelConfig {
    /// Initial screen to open (`Screen::Hub` by default).
    pub initial_screen: Screen,
    /// Enable color output (`false` under `NO_COLOR` / `--no-color`).
    pub color: bool,
    /// Enable `tachyonfx` transitions (`false` under `--no-motion` or no color).
    pub motion: bool,
    /// Mark the first node as an already-started embedded Demo sandbox.
    pub first_is_demo: bool,
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            initial_screen: Screen::Hub,
            color: true,
            motion: true,
            first_is_demo: false,
        }
    }
}

/// Complete MVU application state for `relega-observer`.
#[expect(
    clippy::struct_excessive_bools,
    reason = "top-level MVU application state tracks independent UI, motion, demo, and stream flags"
)]
#[derive(Debug)]
pub struct Model {
    /// Configured node slots shown in the Hub and header switcher.
    pub nodes: Vec<NodeSlot>,
    /// Index of the active node inside `nodes` (always valid when `nodes` is non-empty).
    pub active_node: usize,
    /// Monotonic counter for allocating fresh [`NodeSlot::id`]s.
    pub next_node_id: u64,
    /// Current top-level screen.
    pub screen: Screen,
    /// Whether colors are enabled.
    pub color_enabled: bool,
    /// Whether `tachyonfx` transitions are enabled.
    pub motion_enabled: bool,
    /// True when an embedded `DemoSandbox` is currently active in the runner.
    pub demo_running: bool,
    /// True while an embedded `DemoSandbox` is starting up asynchronously.
    pub demo_starting: bool,
    /// True while an active-node background poll is currently in flight.
    pub active_poll_in_flight: bool,
    /// True while inactive-node background health pings are in flight.
    pub health_poll_in_flight: bool,
    /// Focused pane on the Hub screen.
    pub hub_focus: HubFocus,
    /// Selected section index inside [`Screen::TABS`] on the Hub rail menu.
    pub hub_menu: Cursor,
    /// Selected node row on the Hub connections panel.
    pub hub_nodes: Cursor,
    /// Focused pane on the Overview screen.
    pub overview_focus: OverviewFocus,
    /// Cursor over Stage Funnel rows on Overview.
    pub overview_stages: Cursor,
    /// Cursor over Audit Log rows on Overview.
    pub overview_audit: Cursor,
    /// Focused pane on the Actors screen.
    pub actors_focus: ActorsFocus,
    /// Active sort column on Actors.
    pub actor_sort: ActorSort,
    /// Active filter preset on Actors.
    pub actor_filter: ActorFilterPreset,
    /// Active search query on Actors.
    pub actor_search: String,
    /// Cursor over live actor rows.
    pub actors_list: Cursor,
    /// Scroll cursor for redacted JSON state pane.
    pub actors_state: Cursor,
    /// Cursor over Flight Recorder rows.
    pub actors_recorder: Cursor,
    /// Optional actor key requested via cross-link jump (resolved once actors list arrives).
    pub pending_actor_select: Option<String>,
    /// Focused pane on Routes.
    pub routes_focus: RoutesFocus,
    /// Cursor over Static Route Tree rows.
    pub routes_tree: Cursor,
    /// Cursor over Live Route Heatmap rows.
    pub routes_heatmap: Cursor,
    /// Active sort order for Live Route Heatmap.
    pub heatmap_sort: HeatmapSort,
    /// Focused pane on Durable.
    pub durable_focus: DurableFocus,
    /// Cursor over Unknown Outbox Effects rows.
    pub durable_unknown: Cursor,
    /// Cursor over Exhausted Inboxes rows.
    pub durable_exhausted: Cursor,
    /// Cursor over Stream Subscriptions rows.
    pub durable_subscriptions: Cursor,
    /// Focused pane on Cluster.
    pub cluster_focus: ClusterFocus,
    /// Cursor over Consensus Shards rows.
    pub cluster_shards: Cursor,
    /// Cursor over SWIM Peers rows.
    pub cluster_peers: Cursor,
    /// Focused pane on Live Tap.
    pub tap_focus: TapFocus,
    /// Targeted actor key (`None` = global `/_relega/events`).
    pub tap_target: Option<String>,
    /// Pause SSE ingestion when `true`.
    pub tap_paused: bool,
    /// Follow the latest stream item automatically until the user scrolls up.
    pub tap_follow: bool,
    /// Substring filter for Live Tap entries.
    pub tap_filter: String,
    /// Ring buffer of collected SSE stream entries.
    pub stream_entries: VecDeque<StreamEntry>,
    /// Cursor over filtered Live Tap entries.
    pub tap_events: Cursor,
    /// Scroll cursor for Live Tap JSON payload inspector.
    pub tap_payload: Cursor,
    /// Focused pane on `7:Agents`.
    pub agents_focus: AgentsFocus,
    /// Cursor over Agent runs table.
    pub agents_runs: Cursor,
    /// Cursor over selected run's `ReAct` trace rows.
    pub agents_trace: Cursor,
    /// Cursor over attached MCP servers table.
    pub agents_mcp: Cursor,
    /// Focused pane on `8:Channels`.
    pub channels_focus: ChannelsFocus,
    /// Cursor over Omni channels table.
    pub channels_list: Cursor,
    /// Cursor over coalesced durable streams table.
    pub channels_streams: Cursor,
    /// Cursor over `/link` cross-channel account bindings table.
    pub channels_links: Cursor,
    /// Navigation history stack for `Backspace`.
    pub history: Vec<Place>,
    /// Monotonic counter incremented on cross-link / history jumps to trigger `sweep_in`.
    pub jump_seq: u64,
    /// Active overlay modal, if any.
    pub modal: Option<Modal>,
    /// Latest bottom-bar status toast.
    pub toast: Option<Toast>,
    next_toast_seq: u64,
    /// Quit flag.
    pub should_quit: bool,
}

impl Model {
    /// Initialize MVU state from one or more configured targets and [`ModelConfig`].
    #[must_use]
    pub fn new(targets: Vec<NodeTarget>, config: ModelConfig) -> Self {
        let mut next_node_id = 1_u64;
        let nodes: Vec<NodeSlot> = targets
            .into_iter()
            .enumerate()
            .map(|(idx, target)| {
                let id = next_node_id;
                next_node_id += 1;
                NodeSlot::new(id, target, config.first_is_demo && idx == 0)
            })
            .collect();

        Self {
            nodes,
            active_node: 0,
            next_node_id,
            screen: config.initial_screen,
            color_enabled: config.color,
            motion_enabled: config.color && config.motion,
            demo_running: config.first_is_demo,
            demo_starting: false,
            active_poll_in_flight: false,
            health_poll_in_flight: false,
            hub_focus: HubFocus::Menu,
            hub_menu: Cursor::default(),
            hub_nodes: Cursor::default(),
            overview_focus: OverviewFocus::Stages,
            overview_stages: Cursor::default(),
            overview_audit: Cursor::default(),
            actors_focus: ActorsFocus::List,
            actor_sort: ActorSort::Queue,
            actor_filter: ActorFilterPreset::All,
            actor_search: String::new(),
            actors_list: Cursor::default(),
            actors_state: Cursor::default(),
            actors_recorder: Cursor::default(),
            pending_actor_select: None,
            routes_focus: RoutesFocus::Tree,
            routes_tree: Cursor::default(),
            routes_heatmap: Cursor::default(),
            heatmap_sort: HeatmapSort::Hits,
            durable_focus: DurableFocus::Unknown,
            durable_unknown: Cursor::default(),
            durable_exhausted: Cursor::default(),
            durable_subscriptions: Cursor::default(),
            cluster_focus: ClusterFocus::Shards,
            cluster_shards: Cursor::default(),
            cluster_peers: Cursor::default(),
            tap_focus: TapFocus::Events,
            tap_target: None,
            tap_paused: false,
            tap_follow: true,
            tap_filter: String::new(),
            stream_entries: VecDeque::with_capacity(MAX_STREAM_ENTRIES),
            tap_events: Cursor::default(),
            tap_payload: Cursor::default(),
            agents_focus: AgentsFocus::Runs,
            agents_runs: Cursor::default(),
            agents_trace: Cursor::default(),
            agents_mcp: Cursor::default(),
            channels_focus: ChannelsFocus::Channels,
            channels_list: Cursor::default(),
            channels_streams: Cursor::default(),
            channels_links: Cursor::default(),
            history: Vec::new(),
            jump_seq: 0,
            modal: None,
            toast: None,
            next_toast_seq: 1,
            should_quit: false,
        }
    }

    /// Borrow the active [`NodeSlot`], if at least one node is configured.
    #[must_use]
    pub fn node(&self) -> Option<&NodeSlot> {
        self.nodes.get(self.active_node)
    }

    /// Mutably borrow the active [`NodeSlot`].
    pub fn node_mut(&mut self) -> Option<&mut NodeSlot> {
        self.nodes.get_mut(self.active_node)
    }

    /// Look up a node slot by its stable ID.
    pub fn node_by_id_mut(&mut self, node_id: u64) -> Option<&mut NodeSlot> {
        self.nodes.iter_mut().find(|n| n.id == node_id)
    }

    /// Return the stable ID of the active node, if any.
    #[must_use]
    pub fn active_node_id(&self) -> Option<u64> {
        self.node().map(|n| n.id)
    }

    /// Record a new bottom-bar status toast.
    pub fn set_toast(&mut self, message: impl Into<String>, tone: Tone) {
        let seq = self.next_toast_seq;
        self.next_toast_seq = self.next_toast_seq.saturating_add(1);
        self.toast = Some(Toast {
            message: message.into(),
            tone,
            seq,
        });
    }

    /// Capture the current screen/selection into the `Backspace` navigation stack.
    pub fn push_history(&mut self) {
        let Some(node_id) = self.active_node_id() else {
            return;
        };
        if self.history.len() >= MAX_NAV_HISTORY {
            let _ = self.history.remove(0);
        }
        self.history.push(Place {
            screen: self.screen,
            node_id,
            actor_filter: self.actor_filter,
            actor_search: self.actor_search.clone(),
            actor_row: self.actors_list.row,
            actors_focus: self.actors_focus,
            overview_focus: self.overview_focus,
            routes_focus: self.routes_focus,
            durable_focus: self.durable_focus,
            cluster_focus: self.cluster_focus,
            tap_focus: self.tap_focus,
        });
    }

    /// Build query parameters for `GET /_relega/actors` from current UI filters.
    #[must_use]
    pub fn actors_query(&self) -> ActorsQueryParams {
        let (stuck_ms, min_queue, quarantined) = match self.actor_filter {
            ActorFilterPreset::All => (None, None, None),
            ActorFilterPreset::Queued => (None, Some(1), None),
            ActorFilterPreset::Stuck => (Some(500), None, None),
            ActorFilterPreset::Quarantined => (None, None, Some(true)),
        };
        ActorsQueryParams {
            stuck_ms,
            min_queue,
            quarantined,
            search: self.actor_search.clone(),
            sort: self.actor_sort.as_query(),
        }
    }

    /// Return the routing key of the currently selected actor row, if any.
    #[must_use]
    pub fn selected_actor_key(&self) -> Option<String> {
        let list = self.node()?.actors.as_ref()?;
        list.actors
            .get(self.actors_list.row)
            .map(|row| row.key.clone())
    }

    /// Return Live Route Heatmap rows sorted according to [`Self::heatmap_sort`].
    #[must_use]
    pub fn sorted_heatmap(&self) -> Vec<&RouteHeatmapWire> {
        let Some(routes) = self.node().and_then(|n| n.routes.as_ref()) else {
            return Vec::new();
        };
        let mut rows: Vec<&RouteHeatmapWire> = routes.heatmap.iter().collect();
        match self.heatmap_sort {
            HeatmapSort::Hits => {
                rows.sort_by(|a, b| b.hits.cmp(&a.hits).then_with(|| a.route.cmp(&b.route)));
            }
            HeatmapSort::Errors => {
                rows.sort_by(|a, b| b.errors.cmp(&a.errors).then_with(|| b.hits.cmp(&a.hits)));
            }
            HeatmapSort::AvgLatency => {
                rows.sort_by(|a, b| {
                    b.avg_exec_us
                        .cmp(&a.avg_exec_us)
                        .then_with(|| b.hits.cmp(&a.hits))
                });
            }
            HeatmapSort::MaxLatency => {
                rows.sort_by(|a, b| {
                    b.max_exec_us
                        .cmp(&a.max_exec_us)
                        .then_with(|| b.hits.cmp(&a.hits))
                });
            }
        }
        rows
    }

    /// Return filtered Live Tap stream entries matching [`Self::tap_filter`].
    #[must_use]
    pub fn filtered_stream(&self) -> Vec<&StreamEntry> {
        let needle = self.tap_filter.trim().to_ascii_lowercase();
        self.stream_entries
            .iter()
            .filter(|entry| {
                needle.is_empty()
                    || entry.subject.to_ascii_lowercase().contains(&needle)
                    || entry.summary.to_ascii_lowercase().contains(&needle)
            })
            .collect()
    }

    /// Ingest an incoming SSE message into the Live Tap ring buffer.
    pub fn push_sse(&mut self, msg: SseMessage) {
        if self.tap_paused {
            return;
        }
        let entry = match msg {
            SseMessage::Tap(ev) => {
                let route = ev.record.route_path.as_deref().unwrap_or("<unmatched>");
                let is_alert = ev.record.error_kind.is_some();
                let trace_id = ev.record.trace_id.clone();
                let summary = if let Some(tid) = &trace_id {
                    let short: String = tid.chars().take(8).collect();
                    format!(
                        "#{} route={route} outcome={} exec={}us trace={short}",
                        ev.record.seq, ev.record.outcome, ev.record.exec_us
                    )
                } else {
                    format!(
                        "#{} route={route} outcome={} exec={}us wait={}us",
                        ev.record.seq,
                        ev.record.outcome,
                        ev.record.exec_us,
                        ev.record.queue_wait_us
                    )
                };
                let detail = serde_json::to_string_pretty(&ev).unwrap_or_else(|_| summary.clone());
                StreamEntry {
                    badge: "TAP",
                    actor_key: Some(ev.key.clone()),
                    subject: ev.key,
                    summary,
                    detail,
                    trace_id,
                    is_alert,
                }
            }
            SseMessage::Runtime(ev) => {
                let is_alert = matches!(
                    ev.kind.as_str(),
                    "actor_panicked"
                        | "actor_quarantined"
                        | "turn_slow"
                        | "commit_hook_failed"
                        | "admission_rejected"
                );
                let detail =
                    serde_json::to_string_pretty(&ev).unwrap_or_else(|_| ev.summary.clone());
                StreamEntry {
                    badge: "EVENT",
                    actor_key: None,
                    subject: ev.kind,
                    summary: ev.summary,
                    detail,
                    trace_id: None,
                    is_alert,
                }
            }
            SseMessage::Notice(text) => StreamEntry {
                badge: "INFO",
                actor_key: None,
                subject: String::from("stream"),
                summary: text.clone(),
                detail: text,
                trace_id: None,
                is_alert: false,
            },
        };
        if self.stream_entries.len() >= MAX_STREAM_ENTRIES {
            let _ = self.stream_entries.pop_front();
        }
        self.stream_entries.push_back(entry);
        let len = self.filtered_stream().len();
        if self.tap_follow {
            self.tap_events.jump_end(len);
        } else {
            self.tap_events.clamp(len);
        }
    }

    /// Clamp every list/table cursor after fresh poll data arrives.
    pub fn clamp_selections(&mut self) {
        self.hub_menu.clamp(Screen::TABS.len());
        self.hub_nodes.clamp(self.nodes.len());

        let (
            stages_len,
            audit_len,
            actors_len,
            rec_len,
            routes_len,
            heat_len,
            unk_len,
            exh_len,
            sub_len,
            shard_len,
            peer_len,
        ) = self
            .node()
            .map_or((0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0), |node| {
                let stages_len = node.summary.as_ref().map_or(0, |s| s.registry.stages.len());
                let audit_len = node.audit.len();
                let actors_len = node.actors.as_ref().map_or(0, |a| a.actors.len());
                let rec_len = node
                    .actor_detail
                    .as_ref()
                    .map_or(0, |d| d.flight_recorder.len());
                let routes_len = node.routes.as_ref().map_or(0, |r| r.routes.len());
                let heat_len = node.routes.as_ref().map_or(0, |r| r.heatmap.len());
                let (unk_len, exh_len, sub_len) = node.durable.as_ref().map_or((0, 0, 0), |d| {
                    (
                        d.unknown_effects.len(),
                        d.exhausted_inboxes.len(),
                        d.subscriptions.len(),
                    )
                });
                let (shard_len, peer_len) = node
                    .cluster
                    .as_ref()
                    .map_or((0, 0), |c| (c.shards.len(), c.peers.len()));
                (
                    stages_len, audit_len, actors_len, rec_len, routes_len, heat_len, unk_len,
                    exh_len, sub_len, shard_len, peer_len,
                )
            });

        self.overview_stages.clamp(stages_len);
        self.overview_audit.clamp(audit_len);
        self.actors_list.clamp(actors_len);

        let (runs_len, trace_len, mcp_len, ch_len, st_len, lk_len) =
            self.node().map_or((0, 0, 0, 0, 0, 0), |node| {
                let (runs_len, trace_len, mcp_len) = node.agents.as_ref().map_or((0, 0, 0), |a| {
                    let trace_len = a
                        .runs
                        .get(self.agents_runs.row)
                        .map_or(0, |r| r.trace.len());
                    (a.runs.len(), trace_len, a.mcp_servers.len())
                });
                let (ch_len, st_len, lk_len) = node.channels.as_ref().map_or((0, 0, 0), |c| {
                    (c.channels.len(), c.streams.len(), c.linked_accounts.len())
                });
                (runs_len, trace_len, mcp_len, ch_len, st_len, lk_len)
            });
        self.agents_runs.clamp(runs_len);
        self.agents_trace.clamp(trace_len);
        self.agents_mcp.clamp(mcp_len);
        self.channels_list.clamp(ch_len);
        self.channels_streams.clamp(st_len);
        self.channels_links.clamp(lk_len);
        self.actors_recorder.clamp(rec_len);
        self.routes_tree.clamp(routes_len);
        self.routes_heatmap.clamp(heat_len);
        self.durable_unknown.clamp(unk_len);
        self.durable_exhausted.clamp(exh_len);
        self.durable_subscriptions.clamp(sub_len);
        self.cluster_shards.clamp(shard_len);
        self.cluster_peers.clamp(peer_len);
        let stream_len = self.filtered_stream().len();
        self.tap_events.clamp(stream_len);
    }

    /// Build fuzzy-ranked entries for the universal Command Palette.
    #[expect(
        clippy::too_many_lines,
        reason = "single flat catalog assembling screens, nodes, global actions, actor ops, actors, and routes for fuzzy ranking"
    )]
    #[must_use]
    pub fn palette_items(&self, query: &str) -> Vec<PaletteEntry> {
        let mut candidates: Vec<PaletteEntry> = Vec::new();

        // 1. Screens
        candidates.push(PaletteEntry {
            category: "Screen",
            title: String::from("Hub"),
            detail: String::from("0 · Launcher menu & node connections"),
            tone: Tone::Accent,
            command: PaletteCommand::GoScreen(Screen::Hub),
        });
        for screen in Screen::TABS {
            let badge = self
                .node()
                .and_then(|n| n.section_badge(screen))
                .map_or_else(|| screen.description().to_owned(), |(b, _)| b);
            candidates.push(PaletteEntry {
                category: "Screen",
                title: screen.name().to_owned(),
                detail: format!("{} · {badge}", screen.tab_label()),
                tone: Tone::Accent,
                command: PaletteCommand::GoScreen(screen),
            });
        }

        // 2. Nodes & Connections
        for (idx, node) in self.nodes.iter().enumerate() {
            let active_tag = if idx == self.active_node {
                "active"
            } else if node.connected {
                "online"
            } else {
                "offline"
            };
            candidates.push(PaletteEntry {
                category: "Node",
                title: format!("Switch node: {}", node.display_name()),
                detail: format!("{} · {active_tag}", node.target.label),
                tone: node.health_tone(),
                command: PaletteCommand::SelectNode(idx),
            });
        }
        candidates.push(PaletteEntry {
            category: "Node",
            title: String::from("Add Node (URL / UDS)…"),
            detail: String::from("Connect to another HTTP or Unix socket inspect endpoint"),
            tone: Tone::Ok,
            command: PaletteCommand::OpenAddNode,
        });
        candidates.push(PaletteEntry {
            category: "Node",
            title: if self.demo_running {
                String::from("Stop Demo Sandbox")
            } else {
                String::from("Launch Demo Sandbox")
            },
            detail: String::from("In-process Relega runtime + durable host + traffic generator"),
            tone: Tone::Warn,
            command: PaletteCommand::ToggleDemo,
        });

        // 3. Global Actions
        candidates.push(PaletteEntry {
            category: "Action",
            title: String::from("Refresh Active Node"),
            detail: String::from("r · Poll telemetry immediately"),
            tone: Tone::Accent,
            command: PaletteCommand::RefreshNow,
        });
        candidates.push(PaletteEntry {
            category: "Action",
            title: if self.motion_enabled {
                String::from("Disable Motion Transitions")
            } else {
                String::from("Enable Motion Transitions")
            },
            detail: String::from("Toggle tachyonfx animations"),
            tone: Tone::Muted,
            command: PaletteCommand::ToggleMotion,
        });
        candidates.push(PaletteEntry {
            category: "Action",
            title: if self.tap_paused {
                String::from("Resume Live Tap Stream")
            } else {
                String::from("Pause Live Tap Stream")
            },
            detail: String::from("Space · Pause or resume SSE ingestion"),
            tone: Tone::Muted,
            command: PaletteCommand::ToggleTapPause,
        });
        candidates.push(PaletteEntry {
            category: "Action",
            title: String::from("Stream Global Runtime Events"),
            detail: String::from("g · Switch Live Tap to /_relega/events"),
            tone: Tone::Muted,
            command: PaletteCommand::SwitchGlobalEvents,
        });
        candidates.push(PaletteEntry {
            category: "Action",
            title: String::from("Keyboard Shortcuts"),
            detail: String::from("? · Open shortcut reference"),
            tone: Tone::Muted,
            command: PaletteCommand::OpenHelp,
        });

        // 4. Contextual actions for the currently selected actor
        if let Some(key) = self.selected_actor_key() {
            candidates.push(PaletteEntry {
                category: "Actor Op",
                title: format!("Edit State: {key}"),
                detail: String::from("p · Open inline JSON State Editor"),
                tone: Tone::Warn,
                command: PaletteCommand::OpenStateEditor,
            });
            candidates.push(PaletteEntry {
                category: "Actor Op",
                title: format!("Open in $EDITOR: {key}"),
                detail: String::from("e · Edit JSON state in external editor"),
                tone: Tone::Warn,
                command: PaletteCommand::OpenExternalEditor,
            });
            candidates.push(PaletteEntry {
                category: "Actor Op",
                title: format!("Inject Event: {key}"),
                detail: String::from("i · Send synthetic JSON event"),
                tone: Tone::Warn,
                command: PaletteCommand::OpenInjectEvent,
            });
            candidates.push(PaletteEntry {
                category: "Actor Op",
                title: format!("Tap Live SSE: {key}"),
                detail: String::from("t · Stream turns for this actor"),
                tone: Tone::Accent,
                command: PaletteCommand::TapSelectedActor,
            });
            candidates.push(PaletteEntry {
                category: "Actor Op",
                title: format!("Rust Reproducer: {key}"),
                detail: String::from("x · Preview deterministic test skeleton"),
                tone: Tone::Accent,
                command: PaletteCommand::OpenReproducer,
            });
            candidates.push(PaletteEntry {
                category: "Actor Op",
                title: format!("Copy Focused Content: {key}"),
                detail: String::from("y · Copy to clipboard via OSC 52"),
                tone: Tone::Ok,
                command: PaletteCommand::CopyCurrent,
            });
            candidates.push(PaletteEntry {
                category: "Actor Op",
                title: format!("Reset State: {key}"),
                detail: String::from("R · Reset back to initial state"),
                tone: Tone::Error,
                command: PaletteCommand::PromptResetState,
            });
            candidates.push(PaletteEntry {
                category: "Actor Op",
                title: format!("Evict Actor: {key}"),
                detail: String::from("E · Evict actor from memory"),
                tone: Tone::Error,
                command: PaletteCommand::PromptEvictActor,
            });
            candidates.push(PaletteEntry {
                category: "Actor Op",
                title: format!("Unquarantine: {key}"),
                detail: String::from("U · Clear restart quarantine"),
                tone: Tone::Warn,
                command: PaletteCommand::UnquarantineActor,
            });
            candidates.push(PaletteEntry {
                category: "Actor Op",
                title: format!("Cancel Wait: {key}"),
                detail: String::from("c · Cancel armed short wait"),
                tone: Tone::Warn,
                command: PaletteCommand::CancelWait,
            });
        }

        // 4b. Contextual cluster operations when a ClusterNode is attached
        if let Some(topo) = self.node().and_then(|n| n.cluster.as_ref()) {
            let local_draining = topo
                .peers
                .iter()
                .find(|p| p.node_id == topo.node_id)
                .is_some_and(|p| p.state == "Draining");
            candidates.push(PaletteEntry {
                category: "Cluster Op",
                title: if local_draining {
                    format!("Resume Node {} (Undrain)", topo.node_id)
                } else {
                    format!("Drain Node {}", topo.node_id)
                },
                detail: String::from("D · Toggle SWIM Draining state on active node"),
                tone: Tone::Warn,
                command: PaletteCommand::PromptDrainToggle,
            });
            if let Some(shard) = topo.shards.get(self.cluster_shards.row) {
                candidates.push(PaletteEntry {
                    category: "Cluster Op",
                    title: format!("Compact Shard {}", shard.shard),
                    detail: String::from("C · Fold committed consensus log into .snap"),
                    tone: Tone::Warn,
                    command: PaletteCommand::PromptCompactShard,
                });
                candidates.push(PaletteEntry {
                    category: "Cluster Op",
                    title: format!("Reconfigure Voters (Shard {})", shard.shard),
                    detail: String::from("V · Joint Consensus voter membership change"),
                    tone: Tone::Warn,
                    command: PaletteCommand::OpenReconfigureVoters,
                });
                candidates.push(PaletteEntry {
                    category: "Cluster Op",
                    title: format!("Trigger Sync (Shard {})", shard.shard),
                    detail: String::from("S · Request immediate catch-up sync"),
                    tone: Tone::Accent,
                    command: PaletteCommand::TriggerShardSync,
                });
                candidates.push(PaletteEntry {
                    category: "Cluster Op",
                    title: format!("Cluster Reproducer (Shard {})", shard.shard),
                    detail: String::from("x · Export deterministic Network sim test"),
                    tone: Tone::Accent,
                    command: PaletteCommand::OpenClusterReproducer,
                });
            }
        }

        // 5. Live actors on active node
        if let Some(actors) = self.node().and_then(|n| n.actors.as_ref()) {
            for actor in actors.actors.iter().take(60) {
                let stage = actor.stage_name.as_deref().unwrap_or("-");
                let tone = if actor.quarantined_remaining_ms.is_some() {
                    Tone::Error
                } else if actor.current_turn_elapsed_ms.is_some() {
                    Tone::Warn
                } else {
                    Tone::Ok
                };
                candidates.push(PaletteEntry {
                    category: "Actor",
                    title: actor.key.clone(),
                    detail: format!(
                        "stage={stage}  turns={}  q={}",
                        actor.turns_total, actor.mailbox_len
                    ),
                    tone,
                    command: PaletteCommand::JumpActor(actor.key.clone()),
                });
            }
        }

        // 6. Live routes on active node
        if let Some(routes) = self.node().and_then(|n| n.routes.as_ref()) {
            for route in routes.routes.iter().take(60) {
                let path = if route.path.is_empty() {
                    route.handler.as_str()
                } else {
                    route.path.as_str()
                };
                candidates.push(PaletteEntry {
                    category: "Route",
                    title: path.to_owned(),
                    detail: format!(
                        "#{}  stage={}",
                        route.index,
                        route.stage.as_deref().unwrap_or("*")
                    ),
                    tone: Tone::Accent,
                    command: PaletteCommand::JumpRoute(path.to_owned()),
                });
            }
        }

        if query.trim().is_empty() {
            return candidates;
        }

        let mut scored: Vec<(i32, usize, PaletteEntry)> = candidates
            .into_iter()
            .enumerate()
            .filter_map(|(idx, entry)| {
                let searchable = format!("{} {} {}", entry.category, entry.title, entry.detail);
                let score = fuzzy_score(query, &entry.title)
                    .map(|s| s + 20)
                    .or_else(|| fuzzy_score(query, &searchable))?;
                Some((score, idx, entry))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().map(|(_, _, entry)| entry).collect()
    }
}
