//! Multi-channel state-machine dialog engine backing `omni_dialog!`.
//!
//! Provides scoped navigation (`OmniNav`), dynamic screen building (`OmniView`),
//! persisted dialog history + `@<rev>` stale-button fencing (`DialogSessionState`),
//! and object-safe registration inside [`crate::bot::OmniBot`].

use std::collections::BTreeMap;
use std::fmt::Debug;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::form::OmniFormSpec;
use crate::runtime::OmniCtx;
use crate::ui::{ChannelOptions, OmniButton, OmniButtonStyle, OmniForm, OmniRichText, OmniScreen};

/// Trait implemented by generated `<Dialog>Step` enums.
pub trait OmniDialogStep:
    Copy + Clone + Debug + Eq + Serialize + DeserializeOwned + Send + Sync + 'static
{
    /// Stable short wire identifier for persistence and action prefixes.
    fn wire_id(self) -> &'static str;

    /// Restore a step from its persisted wire identifier.
    fn from_wire_id(wire: &str) -> Option<Self>;
}

/// Trait implemented by generated `<Dialog>Action` enums for `@<rev>`-fenced button IDs.
pub trait OmniDialogAction {
    /// Encode this typed action with a monotonic screen revision fence (`@<rev>`).
    fn encode_fenced(self, rev: u64) -> String;
}

/// Navigation outcome returned by `omni_dialog!` `on action`, `on text`, and `on form` handlers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OmniNav<Step> {
    /// Push the current step onto the `back` stack and navigate to `Step`.
    Goto(Step),
    /// Move to `Step` without pushing the current step onto the `back` stack.
    Replace(Step),
    /// Pop the previous step from the `back` stack (or stay if empty).
    Back,
    /// Re-render the current step with a bumped `@<rev>` revision.
    Stay,
    /// Emit a short notice/toast and re-render the current step.
    StayWithNotice(String),
    /// Open a portable [`OmniForm`] bound to this dialog (Modals V2 / Web modal / TG step runner).
    Form(OmniForm),
    /// Close the dialog cleanly.
    Done,
    /// Close the dialog and send a final formatted reply.
    DoneWithText(OmniRichText),
}

impl<Step> OmniNav<Step> {
    /// Push current step to history and move to `step`.
    #[must_use]
    pub const fn goto(step: Step) -> Self {
        Self::Goto(step)
    }

    /// Replace current step without modifying the `back` stack.
    #[must_use]
    pub const fn replace(step: Step) -> Self {
        Self::Replace(step)
    }

    /// Pop the previous step from the `back` stack.
    #[must_use]
    pub const fn back() -> Self {
        Self::Back
    }

    /// Stay on the current step and re-render its view.
    #[must_use]
    pub const fn stay() -> Self {
        Self::Stay
    }

    /// Show a toast/notice and re-render the current step.
    #[must_use]
    pub fn stay_with_notice(message: impl Into<String>) -> Self {
        Self::StayWithNotice(message.into())
    }

    /// Open a typed [`OmniFormSpec`] form bound to this dialog.
    #[must_use]
    pub fn form<F: OmniFormSpec>(ctx: &OmniCtx) -> Self {
        Self::Form(F::build_form(ctx))
    }

    /// Open an explicit [`OmniForm`] bound to this dialog.
    #[must_use]
    pub const fn raw_form(form: OmniForm) -> Self {
        Self::Form(form)
    }

    /// Finish and close the dialog.
    #[must_use]
    pub const fn done() -> Self {
        Self::Done
    }

    /// Finish the dialog and emit a final rich-text message.
    #[must_use]
    pub const fn done_with_text(text: OmniRichText) -> Self {
        Self::DoneWithText(text)
    }
}

/// Outcome of dispatching an interactive button click to an [`OmniDialog`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogActionOutcome<Step> {
    /// Action matched the current step and revision, producing an [`OmniNav`].
    Nav(OmniNav<Step>),
    /// Action belonged to this dialog but came from an older screen revision.
    StaleRevision {
        /// Current live revision.
        expected: u64,
        /// Revision embedded on the clicked button.
        got: u64,
    },
    /// Action did not belong to this dialog.
    Unhandled,
}

/// Outcome of dispatching a submitted form to an [`OmniDialog`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogFormOutcome<Step> {
    /// Form matched and validated, producing an [`OmniNav`].
    Nav(OmniNav<Step>),
    /// Form matched this step's `on form` handler but failed validation.
    ValidationError(String),
    /// Form was not handled by the current step.
    Unhandled,
}

/// Parse a built-in dialog Back button wire ID (`<dialog_id>:__back@<rev>`).
#[must_use]
pub fn parse_back_action(dialog_id: &str, action_id: &str) -> Option<u64> {
    let (head, rev_str) = action_id.rsplit_once('@')?;
    let expected_head = format!("{dialog_id}:__back");
    if head != expected_head {
        return None;
    }
    rev_str.parse::<u64>().ok()
}

/// Encode the built-in Back button wire ID for `dialog_id` at `rev`.
#[must_use]
pub fn encode_back_action(dialog_id: &str, rev: u64) -> String {
    format!("{dialog_id}:__back@{rev}")
}

/// Builder for one row of `@<rev>`-fenced buttons passed to [`OmniView::buttons`].
#[derive(Clone, Debug)]
pub struct OmniButtonRow {
    rev: u64,
    buttons: Vec<OmniButton>,
}

impl OmniButtonRow {
    /// Append a primary `@<rev>`-fenced action button.
    pub fn primary(
        &mut self,
        action: impl OmniDialogAction,
        label: impl Into<String>,
    ) -> &mut Self {
        self.buttons
            .push(OmniButton::primary(action.encode_fenced(self.rev), label));
        self
    }

    /// Append a styled `@<rev>`-fenced action button.
    pub fn styled(
        &mut self,
        style: OmniButtonStyle,
        action: impl OmniDialogAction,
        label: impl Into<String>,
    ) -> &mut Self {
        self.buttons.push(OmniButton::styled(
            style,
            action.encode_fenced(self.rev),
            label,
        ));
        self
    }

    /// Append an external URL link button.
    pub fn link(&mut self, url: impl Into<String>, label: impl Into<String>) -> &mut Self {
        self.buttons.push(OmniButton::link(url, label));
        self
    }
}

/// Ergonomic screen builder passed into every `omni_dialog!` window's `view` closure.
#[derive(Clone, Debug)]
pub struct OmniView {
    rev: u64,
    title: String,
    body: OmniRichText,
    rows: Vec<Vec<OmniButton>>,
    options: ChannelOptions,
}

impl OmniView {
    /// Create a fresh view builder bound to screen revision `rev`.
    #[must_use]
    pub fn new(rev: u64) -> Self {
        Self {
            rev,
            title: String::new(),
            body: OmniRichText::new(),
            rows: Vec::new(),
            options: ChannelOptions::new(),
        }
    }

    /// Current screen revision embedded automatically into action buttons.
    #[must_use]
    pub const fn rev(&self) -> u64 {
        self.rev
    }

    /// Set the screen heading title.
    pub fn title(&mut self, title: impl Into<String>) -> &mut Self {
        self.title = title.into();
        self
    }

    /// Set the formatted [`OmniRichText`] body.
    pub fn body(&mut self, body: OmniRichText) -> &mut Self {
        self.body = body;
        self
    }

    /// Set a plain-text body.
    pub fn text(&mut self, text: impl Into<String>) -> &mut Self {
        self.body = OmniRichText::plain(text);
        self
    }

    /// Build a primary `@<rev>`-fenced button for a typed dialog action.
    #[must_use]
    pub fn action(&self, action: impl OmniDialogAction, label: impl Into<String>) -> OmniButton {
        OmniButton::primary(action.encode_fenced(self.rev), label)
    }

    /// Build a styled `@<rev>`-fenced button for a typed dialog action.
    #[must_use]
    pub fn styled_action(
        &self,
        style: OmniButtonStyle,
        action: impl OmniDialogAction,
        label: impl Into<String>,
    ) -> OmniButton {
        OmniButton::styled(style, action.encode_fenced(self.rev), label)
    }

    /// Build and append a row of `@<rev>`-fenced buttons using an [`OmniButtonRow`] closure.
    pub fn buttons(&mut self, f: impl FnOnce(&mut OmniButtonRow)) -> &mut Self {
        let mut row = OmniButtonRow {
            rev: self.rev,
            buttons: Vec::new(),
        };
        f(&mut row);
        if !row.buttons.is_empty() {
            self.rows.push(row.buttons);
        }
        self
    }

    /// Append a row of buttons to the screen.
    pub fn row(&mut self, buttons: Vec<OmniButton>) -> &mut Self {
        if !buttons.is_empty() {
            self.rows.push(buttons);
        }
        self
    }

    /// Attach per-channel presentation options (Telegram / Discord / Web overrides).
    pub fn options(&mut self, options: ChannelOptions) -> &mut Self {
        self.options = options;
        self
    }

    /// Append the built-in localized Back button row (called automatically by `omni_dialog!`).
    pub fn add_back_button(&mut self, dialog_id: &str, label: impl Into<String>) {
        self.rows.push(vec![OmniButton::styled(
            OmniButtonStyle::Secondary,
            encode_back_action(dialog_id, self.rev),
            label,
        )]);
    }

    /// Finalize this view into a portable [`OmniScreen`].
    #[must_use]
    pub fn finish(self) -> OmniScreen {
        OmniScreen {
            title: self.title,
            body: self.body,
            rows: self.rows,
            options: self.options,
            edit_in_place: true,
        }
    }
}

/// Persisted state of an active [`OmniDialog`] inside [`crate::bot::OmniSession`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogSessionState {
    /// Active dialog identifier (`OmniDialog::ID`).
    pub dialog_id: String,
    /// Current step wire identifier (`OmniDialogStep::wire_id`).
    pub step_wire: String,
    /// Back-navigation history stack of previous step wire IDs.
    #[serde(default)]
    pub history: Vec<String>,
    /// Monotonic UI revision for `@<rev>` stale-button protection.
    pub revision: u64,
}

impl DialogSessionState {
    /// Start a new dialog session at `step_wire` with revision `1`.
    #[must_use]
    pub fn start(dialog_id: impl Into<String>, step_wire: impl Into<String>) -> Self {
        Self {
            dialog_id: dialog_id.into(),
            step_wire: step_wire.into(),
            history: Vec::new(),
            revision: 1,
        }
    }
}

/// Typed multi-channel state-machine dialog implemented by `omni_dialog!`.
pub trait OmniDialog: Send + Sync + 'static {
    /// Shared user state type owned by [`crate::bot::OmniBot`].
    type State: Send + Sync + 'static;
    /// Step enum generated by `omni_dialog!`.
    type Step: OmniDialogStep;

    /// Stable dialog identifier prefix.
    const ID: &'static str;
    /// Initial window step when opening the dialog.
    const INITIAL: Self::Step;

    /// Render the screen for `step` at `rev`.
    fn render(
        &self,
        step: Self::Step,
        state: &Self::State,
        ctx: &OmniCtx,
        rev: u64,
        can_back: bool,
    ) -> OmniScreen;

    /// Handle an interactive action button click.
    fn on_action(
        &self,
        step: Self::Step,
        state: &mut Self::State,
        ctx: &OmniCtx,
        action_id: &str,
        current_rev: u64,
    ) -> DialogActionOutcome<Self::Step>;

    /// Handle an ordinary text message on `step`, if the window declared `on text`.
    fn on_text(
        &self,
        step: Self::Step,
        state: &mut Self::State,
        ctx: &OmniCtx,
        text: &str,
    ) -> Option<OmniNav<Self::Step>>;

    /// Handle a submitted form on `step`, if the window declared `on form`.
    fn on_form(
        &self,
        step: Self::Step,
        state: &mut Self::State,
        ctx: &OmniCtx,
        form_id: &str,
        values: &BTreeMap<String, String>,
    ) -> DialogFormOutcome<Self::Step>;

    /// Validate one field of any form declared inside this dialog (used by Telegram step runner).
    fn validate_form_field(
        &self,
        form_id: &str,
        field_id: &str,
        raw: Option<&str>,
        ctx: &OmniCtx,
    ) -> Option<Result<(), String>>;

    /// Mermaid `stateDiagram-v2` representation of this dialog.
    fn mermaid(&self) -> &'static str;
}

/// Type-erased navigation outcome used internally by [`crate::bot::OmniBot`].
pub(crate) enum DynNav {
    Goto(String),
    Replace(String),
    Back,
    Stay,
    StayWithNotice(String),
    Form(OmniForm),
    Done,
    DoneWithText(OmniRichText),
}

fn erase_nav<S: OmniDialogStep>(nav: OmniNav<S>) -> DynNav {
    match nav {
        OmniNav::Goto(s) => DynNav::Goto(s.wire_id().to_owned()),
        OmniNav::Replace(s) => DynNav::Replace(s.wire_id().to_owned()),
        OmniNav::Back => DynNav::Back,
        OmniNav::Stay => DynNav::Stay,
        OmniNav::StayWithNotice(msg) => DynNav::StayWithNotice(msg),
        OmniNav::Form(form) => DynNav::Form(form),
        OmniNav::Done => DynNav::Done,
        OmniNav::DoneWithText(text) => DynNav::DoneWithText(text),
    }
}

pub(crate) enum DynActionOutcome {
    Nav(DynNav),
    StaleRevision,
    Unhandled,
}

pub(crate) enum DynFormOutcome {
    Nav(DynNav),
    ValidationError(String),
    Unhandled,
}

pub(crate) trait ErasedDialog<St>: Send + Sync {
    fn id(&self) -> &'static str;
    fn initial_wire(&self) -> &'static str;
    fn owns_action(&self, action_id: &str) -> bool {
        action_id
            .strip_prefix(self.id())
            .is_some_and(|rest| rest.starts_with(':'))
    }
    fn render(
        &self,
        step_wire: &str,
        state: &St,
        ctx: &OmniCtx,
        rev: u64,
        can_back: bool,
    ) -> Option<OmniScreen>;
    fn on_action(
        &self,
        step_wire: &str,
        state: &mut St,
        ctx: &OmniCtx,
        action_id: &str,
        current_rev: u64,
    ) -> DynActionOutcome;
    fn on_text(&self, step_wire: &str, state: &mut St, ctx: &OmniCtx, text: &str)
    -> Option<DynNav>;
    fn on_form(
        &self,
        step_wire: &str,
        state: &mut St,
        ctx: &OmniCtx,
        form_id: &str,
        values: &BTreeMap<String, String>,
    ) -> DynFormOutcome;
    fn validate_form_field(
        &self,
        form_id: &str,
        field_id: &str,
        raw: Option<&str>,
        ctx: &OmniCtx,
    ) -> Option<Result<(), String>>;
}

pub(crate) struct DialogAdapter<D>(pub(crate) D);

impl<D: OmniDialog> ErasedDialog<D::State> for DialogAdapter<D> {
    fn id(&self) -> &'static str {
        D::ID
    }

    fn initial_wire(&self) -> &'static str {
        D::INITIAL.wire_id()
    }

    fn render(
        &self,
        step_wire: &str,
        state: &D::State,
        ctx: &OmniCtx,
        rev: u64,
        can_back: bool,
    ) -> Option<OmniScreen> {
        let step = D::Step::from_wire_id(step_wire)?;
        Some(self.0.render(step, state, ctx, rev, can_back))
    }

    fn on_action(
        &self,
        step_wire: &str,
        state: &mut D::State,
        ctx: &OmniCtx,
        action_id: &str,
        current_rev: u64,
    ) -> DynActionOutcome {
        let Some(step) = D::Step::from_wire_id(step_wire) else {
            return DynActionOutcome::Unhandled;
        };
        match self.0.on_action(step, state, ctx, action_id, current_rev) {
            DialogActionOutcome::Nav(nav) => DynActionOutcome::Nav(erase_nav(nav)),
            DialogActionOutcome::StaleRevision { .. } => DynActionOutcome::StaleRevision,
            DialogActionOutcome::Unhandled => DynActionOutcome::Unhandled,
        }
    }

    fn on_text(
        &self,
        step_wire: &str,
        state: &mut D::State,
        ctx: &OmniCtx,
        text: &str,
    ) -> Option<DynNav> {
        let step = D::Step::from_wire_id(step_wire)?;
        self.0.on_text(step, state, ctx, text).map(erase_nav)
    }

    fn on_form(
        &self,
        step_wire: &str,
        state: &mut D::State,
        ctx: &OmniCtx,
        form_id: &str,
        values: &BTreeMap<String, String>,
    ) -> DynFormOutcome {
        let Some(step) = D::Step::from_wire_id(step_wire) else {
            return DynFormOutcome::Unhandled;
        };
        match self.0.on_form(step, state, ctx, form_id, values) {
            DialogFormOutcome::Nav(nav) => DynFormOutcome::Nav(erase_nav(nav)),
            DialogFormOutcome::ValidationError(msg) => DynFormOutcome::ValidationError(msg),
            DialogFormOutcome::Unhandled => DynFormOutcome::Unhandled,
        }
    }

    fn validate_form_field(
        &self,
        form_id: &str,
        field_id: &str,
        raw: Option<&str>,
        ctx: &OmniCtx,
    ) -> Option<Result<(), String>> {
        self.0.validate_form_field(form_id, field_id, raw, ctx)
    }
}
