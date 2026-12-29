//! Transition choreography in the `flick-lang` style: captures a lightweight
//! visible-state glance before each update and triggers short `tachyonfx` effects over
//! the drawn areas when screens, nodes, details, jumps, modals, or toasts change.

use std::time::Duration;

use ratatui::Frame;

use crate::kit::{Tone, Transitions, fade_colored, flash, flash_alert, sweep};
use crate::model::{Modal, Model, Screen};
use crate::view::Areas;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Slot {
    #[default]
    Detail,
    Target,
    Modal,
    Toast,
}

#[derive(Clone, PartialEq, Eq)]
struct Glance {
    screen: Screen,
    node_id: Option<u64>,
    hub_row: usize,
    actor_key: Option<String>,
    jump_seq: u64,
    modal_tag: Option<u8>,
    toast: Option<(u64, Tone)>,
}

impl Glance {
    fn of(model: &Model) -> Self {
        Self {
            screen: model.screen,
            node_id: model.active_node_id(),
            hub_row: model.hub_menu.row,
            actor_key: model.selected_actor_key(),
            jump_seq: model.jump_seq,
            modal_tag: model.modal.as_ref().map(modal_discriminant),
            toast: model.toast.as_ref().map(|t| (t.seq, t.tone)),
        }
    }
}

const fn modal_discriminant(modal: &Modal) -> u8 {
    match modal {
        Modal::Help { .. } => 1,
        Modal::CommandPalette { .. } => 2,
        Modal::Search { .. } => 3,
        Modal::AddNode { .. } => 4,
        Modal::StateEditor { .. } => 5,
        Modal::InjectEvent { .. } => 6,
        Modal::Reconcile { .. } => 7,
        Modal::Reproducer { .. } => 8,
        Modal::Confirm { .. } => 9,
        Modal::ReconfigureVoters { .. } => 10,
    }
}

/// Manages keyed `tachyonfx` frame transitions driven by MVU model diffs.
pub struct Motion {
    transitions: Transitions<Slot>,
    before: Option<Glance>,
}

impl Motion {
    /// Create a transition controller (`enabled = false` under `--no-motion` or `NO_COLOR`).
    #[must_use]
    pub fn new(enabled: bool) -> Self {
        Self {
            transitions: Transitions::new(enabled),
            before: None,
        }
    }

    /// Synchronize runtime toggle from [`Model::motion_enabled`].
    pub fn sync_enabled(&mut self, enabled: bool) {
        if self.transitions.enabled() != enabled {
            self.transitions.set_enabled(enabled);
            if !enabled {
                self.before = None;
            }
        }
    }

    /// Return `true` while any transition is queued or still animating.
    #[must_use]
    pub fn running(&self) -> bool {
        self.transitions.running() || (self.transitions.enabled() && self.before.is_some())
    }

    /// Snapshot the visible parts of `model` prior to calling [`crate::update::update`].
    pub fn before(&mut self, model: &Model) {
        if self.transitions.enabled() && self.before.is_none() {
            self.before = Some(Glance::of(model));
        }
    }

    /// Render the active slice of all transitions over the freshly drawn `frame`,
    /// advancing active animations by `elapsed`.
    pub fn render(
        &mut self,
        frame: &mut Frame<'_>,
        model: &Model,
        areas: &Areas,
        elapsed: Duration,
    ) {
        if !self.transitions.enabled() {
            return;
        }
        if let Some(before) = self.before.take() {
            let after = Glance::of(model);
            self.react(&before, &after, areas);
        }
        self.transitions.render(frame, elapsed);
    }

    fn react(&mut self, before: &Glance, after: &Glance, areas: &Areas) {
        if before.screen == after.screen && before.node_id == after.node_id {
            if after.screen == Screen::Hub && before.hub_row != after.hub_row {
                self.transitions
                    .play(Slot::Detail, fade_colored(150), areas.detail);
            } else if after.screen == Screen::Actors && before.actor_key != after.actor_key {
                self.transitions
                    .play(Slot::Detail, fade_colored(160), areas.detail);
            }
        }

        if before.jump_seq != after.jump_seq
            && let Some(row) = areas.selected
        {
            self.transitions.play(Slot::Target, sweep(240), row);
        }

        if after.modal_tag.is_some()
            && before.modal_tag != after.modal_tag
            && let Some(popup) = areas.modal
        {
            self.transitions.play(Slot::Modal, fade_colored(140), popup);
        }

        if let Some((_, tone)) = after.toast
            && before.toast != after.toast
        {
            let effect = if tone == Tone::Error {
                flash_alert(280)
            } else {
                flash(280)
            };
            self.transitions.play(Slot::Toast, effect, areas.toast);
        }
    }
}
