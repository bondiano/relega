//! Clickable regions and scroll targets recorded during rendering so terminal
//! mouse events map cleanly into MVU messages.

use std::ops::Range;

use ratatui::layout::{Position, Rect};

use crate::event::{MouseButton, MouseEvent, MouseEventKind};

use crate::model::{
    ActorsFocus, AgentsFocus, ChannelsFocus, ClusterFocus, DurableFocus, HubFocus, OverviewFocus,
    RoutesFocus, Screen, TapFocus,
};
use crate::msg::Msg;

/// Semantic target of a left-click inside the last rendered frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClickAction {
    /// Navigate to the fullscreen Hub menu.
    GoHub,
    /// Navigate directly to a top-level screen.
    GoScreen(Screen),
    /// Open the universal Command Palette.
    OpenPalette,
    /// Open the Add Node connection modal.
    OpenAddNode,
    /// Launch or stop the in-process Demo sandbox.
    ToggleDemo,
    /// Cycle to the next configured node.
    NextNode,
    /// Select a node by index.
    SelectNode(usize),
    /// Remove a node by its stable [`crate::model::NodeSlot::id`].
    RemoveNode(u64),
    /// Focus a pane on the Hub screen.
    FocusHub(HubFocus),
    /// Open a section directly from the Hub rail menu.
    HubOpenSection(Screen),
    /// Focus a pane on the Overview screen.
    FocusOverview(OverviewFocus),
    /// Select or jump from a Stage Funnel row on Overview.
    OverviewStage(usize),
    /// Select or jump from an Audit Log row on Overview.
    OverviewAudit(usize),
    /// Jump from an alert pill on Overview to its screen.
    OverviewAlert(Screen),
    /// Focus a pane on the Actors screen.
    FocusActors(ActorsFocus),
    /// Select an actor row by index.
    SelectActor(usize),
    /// Select a Flight Recorder row by index.
    SelectRecorder(usize),
    /// Focus a pane on the Routes screen.
    FocusRoutes(RoutesFocus),
    /// Select a static route row by index.
    SelectRoute(usize),
    /// Select a live heatmap row by index.
    SelectHeatmap(usize),
    /// Focus a pane on the Durable screen.
    FocusDurable(DurableFocus),
    /// Select an unknown outbox effect row by index.
    SelectUnknown(usize),
    /// Select an exhausted inbox row by index.
    SelectExhausted(usize),
    /// Select a subscription row by index.
    SelectSubscription(usize),
    /// Focus a pane on the Cluster screen.
    FocusCluster(ClusterFocus),
    /// Select a consensus shard row by index.
    SelectShard(usize),
    /// Select a SWIM peer row by index.
    SelectPeer(usize),
    /// Focus a pane on the Live Tap screen.
    FocusTap(TapFocus),
    /// Select a stream event row by index.
    SelectStream(usize),
    /// Focus a pane on `7:Agents`.
    FocusAgents(AgentsFocus),
    /// Select an agent run row by index.
    SelectAgentRun(usize),
    /// Select an agent `ReAct` trace step row by index.
    SelectAgentStep(usize),
    /// Select an MCP server row by index.
    SelectMcpServer(usize),
    /// Focus a pane on `8:Channels`.
    FocusChannels(ChannelsFocus),
    /// Select an Omni channel row by index.
    SelectChannel(usize),
    /// Select an active durable stream row by index.
    SelectChannelStream(usize),
    /// Select a `/link` account row by index.
    SelectLinkedAccount(usize),
    /// Choose and execute an item in the Command Palette.
    PaletteRow(usize),
    /// Choose and apply a durable reconciliation action.
    ReconcileOption(usize),
    /// Confirm the active confirmation modal.
    ConfirmYes,
    /// Cancel / close the active modal.
    CloseModal,
}

/// Scrollable pane hit target for mouse wheel events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollPane {
    /// Hub rail section menu.
    HubMenu,
    /// Hub connected nodes list.
    HubNodes,
    /// Overview stage funnel.
    OverviewStages,
    /// Overview audit log.
    OverviewAudit,
    /// Actors table.
    ActorsList,
    /// Actors redacted JSON state.
    ActorsState,
    /// Actors Flight Recorder table.
    ActorsRecorder,
    /// Routes static route tree.
    RoutesTree,
    /// Routes live heatmap.
    RoutesHeatmap,
    /// Durable unknown outbox effects.
    DurableUnknown,
    /// Durable exhausted inbox heads.
    DurableExhausted,
    /// Durable stream subscriptions.
    DurableSubscriptions,
    /// Cluster consensus shards.
    ClusterShards,
    /// Cluster SWIM peers.
    ClusterPeers,
    /// Live Tap event stream.
    TapEvents,
    /// Live Tap JSON payload inspector.
    TapPayload,
    /// `7:Agents` runs list.
    AgentsRuns,
    /// `7:Agents` `ReAct` trace table.
    AgentsTrace,
    /// `7:Agents` MCP servers table.
    AgentsMcp,
    /// `8:Channels` Omni channels table.
    ChannelsList,
    /// `8:Channels` active durable streams table.
    ChannelsStreams,
    /// `8:Channels` `/link` account bindings table.
    ChannelsLinks,
    /// Active scrollable modal (`Help`, `Reproducer`, `CommandPalette`, `StateEditor`).
    Modal,
}

/// Map of clickable and scrollable regions captured by [`crate::view::draw`].
#[derive(Clone, Debug, Default)]
pub struct MouseMap {
    clicks: Vec<(Rect, ClickAction)>,
    scrolls: Vec<(Rect, ScrollPane)>,
}

impl MouseMap {
    /// Register a clickable rectangle (later entries win on overlap, e.g. modals over body).
    pub fn click(&mut self, area: Rect, action: ClickAction) {
        if area.width > 0 && area.height > 0 {
            self.clicks.push((area, action));
        }
    }

    /// Register a scrollable pane rectangle (later entries win on overlap).
    pub fn scroll(&mut self, area: Rect, pane: ScrollPane) {
        if area.width > 0 && area.height > 0 {
            self.scrolls.push((area, pane));
        }
    }

    /// Register a horizontal text slice inside a single-line `area`.
    pub fn text(&mut self, area: Rect, columns: Range<usize>, action: ClickAction) {
        let visible = usize::from(area.width);
        let left = columns.start.min(visible);
        let right = columns.end.min(visible);
        if right <= left {
            return;
        }
        self.click(
            Rect::new(
                area.x.saturating_add(u16::try_from(left).unwrap_or(0)),
                area.y,
                u16::try_from(right - left).unwrap_or(0),
                1,
            ),
            action,
        );
    }

    /// Translate a terminal [`MouseEvent`] into an MVU [`Msg`], if it hits a registered region.
    #[must_use]
    pub fn message(&self, event: MouseEvent) -> Option<Msg> {
        let pos = Position::new(event.column, event.row);
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => self
                .clicks
                .iter()
                .rev()
                .find(|(area, _)| area.contains(pos))
                .map(|&(_, action)| Msg::Click(action)),
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let rows = if event.kind == MouseEventKind::ScrollDown {
                    3
                } else {
                    -3
                };
                self.scrolls
                    .iter()
                    .rev()
                    .find(|(area, _)| area.contains(pos))
                    .map(|&(_, pane)| Msg::Wheel { pane, rows })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;

    use super::{ClickAction, MouseMap, ScrollPane};
    use crate::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use crate::model::Screen;
    use crate::msg::Msg;

    #[test]
    fn topmost_click_and_scroll_targets_win() {
        let mut map = MouseMap::default();
        map.click(Rect::new(0, 0, 40, 10), ClickAction::GoHub);
        map.click(
            Rect::new(5, 2, 10, 3),
            ClickAction::GoScreen(Screen::Actors),
        );
        map.scroll(Rect::new(0, 0, 40, 10), ScrollPane::ActorsList);
        map.scroll(Rect::new(5, 2, 10, 3), ScrollPane::Modal);

        let click_inner = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 7,
            row: 3,
            modifiers: KeyModifiers::NONE,
        };
        assert!(matches!(
            map.message(click_inner),
            Some(Msg::Click(ClickAction::GoScreen(Screen::Actors)))
        ));

        let scroll_inner = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 7,
            row: 3,
            modifiers: KeyModifiers::NONE,
        };
        assert!(matches!(
            map.message(scroll_inner),
            Some(Msg::Wheel {
                pane: ScrollPane::Modal,
                rows: 3,
            })
        ));
    }
}
