//! Multi-channel state-machine dialog engine backing `omni_dialog!`.
//!
//! Provides scoped navigation (`OmniNav`), dynamic screen building (`OmniView`),
//! persisted dialog history + `@<rev>` stale-button fencing (`DialogSessionState`),
//! and object-safe registration inside [`crate::bot::OmniBot`].

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::marker::PhantomData;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::form::OmniFormSpec;
use crate::runtime::{OmniCtx, OmniFuture};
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

/// Helper conversion allowing [`OmniNav::form`] to accept `&OmniCtx<D>` for any dependency type `D`
/// while preserving single-type-parameter turbofish (`OmniNav::form::<MyForm>(ctx)`).
pub trait AsUntypedOmniCtx {
    /// Produce a unit-typed [`OmniCtx<()>`] view sharing the same turn core.
    fn as_untyped_omni_ctx(&self) -> OmniCtx<()>;
}

impl<D> AsUntypedOmniCtx for OmniCtx<D> {
    fn as_untyped_omni_ctx(&self) -> OmniCtx<()> {
        self.untyped()
    }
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
    pub fn form<F: OmniFormSpec>(ctx: &impl AsUntypedOmniCtx) -> Self {
        Self::Form(F::build_form(&ctx.as_untyped_omni_ctx()))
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

    /// Append buttons rendered from a [`relega_flow::PortableWidgetSet`] (all 9 widgets:
    /// `counter`, `radio`, `multiselect`, `select`, `paged_select`, `pager`, `list_group`,
    /// `calendar`, `custom`) using this screen's `@<rev>` fence.
    pub fn widgets(
        &mut self,
        dialog_id: &str,
        widgets: &relega_flow::PortableWidgetSet,
        store: &relega_flow::PortableWidgetStore,
        labels: &relega_flow::PortableWidgetLabels,
    ) -> &mut Self {
        let view = widgets.render(dialog_id, self.rev, store, labels);
        let mut noop_idx = 0_u32;
        for row in view.rows {
            let mut btns = Vec::with_capacity(row.len());
            for btn in row {
                match btn {
                    relega_flow::PortableWidgetButton::Action {
                        action_id,
                        label,
                        style,
                    } => {
                        let mapped = match style {
                            relega_flow::PortableButtonStyle::Primary => OmniButtonStyle::Primary,
                            relega_flow::PortableButtonStyle::Secondary => {
                                OmniButtonStyle::Secondary
                            }
                            relega_flow::PortableButtonStyle::Success => OmniButtonStyle::Success,
                        };
                        btns.push(OmniButton::styled(mapped, action_id, label));
                    }
                    relega_flow::PortableWidgetButton::Noop { label } => {
                        noop_idx = noop_idx.saturating_add(1);
                        btns.push(OmniButton::styled(
                            OmniButtonStyle::Secondary,
                            format!("{dialog_id}:__noop:{noop_idx}@{}", self.rev),
                            label,
                        ));
                    }
                }
            }
            if !btns.is_empty() {
                self.rows.push(btns);
            }
        }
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
    /// Application dependency container (`()` for pure dialogs, or bot `D` for DI dialogs).
    type Deps: Send + Sync + 'static;

    /// Stable dialog identifier prefix.
    const ID: &'static str;
    /// Initial window step when opening the dialog.
    const INITIAL: Self::Step;

    /// Render the screen for `step` at `rev`.
    fn render(
        &self,
        step: Self::Step,
        state: &Self::State,
        ctx: &OmniCtx<Self::Deps>,
        rev: u64,
        can_back: bool,
    ) -> OmniScreen;

    /// Optional async loader + renderer hook (defaults to delegating to [`Self::render`]).
    fn render_async<'a>(
        &'a self,
        step: Self::Step,
        state: &'a Self::State,
        ctx: &'a OmniCtx<Self::Deps>,
        rev: u64,
        can_back: bool,
    ) -> OmniFuture<'a, OmniScreen> {
        let screen = self.render(step, state, ctx, rev, can_back);
        Box::pin(async move { screen })
    }

    /// Handle an interactive action button click.
    fn on_action(
        &self,
        step: Self::Step,
        state: &mut Self::State,
        ctx: &OmniCtx<Self::Deps>,
        action_id: &str,
        current_rev: u64,
    ) -> DialogActionOutcome<Self::Step>;

    /// Optional async action handler (defaults to delegating to [`Self::on_action`]).
    fn on_action_async<'a>(
        &'a self,
        step: Self::Step,
        state: &'a mut Self::State,
        ctx: &'a OmniCtx<Self::Deps>,
        action_id: &'a str,
        current_rev: u64,
    ) -> OmniFuture<'a, DialogActionOutcome<Self::Step>> {
        let outcome = self.on_action(step, state, ctx, action_id, current_rev);
        Box::pin(async move { outcome })
    }

    /// Handle an ordinary text message on `step`, if the window declared `on text`.
    fn on_text(
        &self,
        step: Self::Step,
        state: &mut Self::State,
        ctx: &OmniCtx<Self::Deps>,
        text: &str,
    ) -> Option<OmniNav<Self::Step>>;

    /// Optional async text handler (defaults to delegating to [`Self::on_text`]).
    fn on_text_async<'a>(
        &'a self,
        step: Self::Step,
        state: &'a mut Self::State,
        ctx: &'a OmniCtx<Self::Deps>,
        text: &'a str,
    ) -> OmniFuture<'a, Option<OmniNav<Self::Step>>> {
        let outcome = self.on_text(step, state, ctx, text);
        Box::pin(async move { outcome })
    }

    /// Handle a submitted form on `step`, if the window declared `on form`.
    fn on_form(
        &self,
        step: Self::Step,
        state: &mut Self::State,
        ctx: &OmniCtx<Self::Deps>,
        form_id: &str,
        values: &BTreeMap<String, String>,
    ) -> DialogFormOutcome<Self::Step>;

    /// Optional async form handler (defaults to delegating to [`Self::on_form`]).
    fn on_form_async<'a>(
        &'a self,
        step: Self::Step,
        state: &'a mut Self::State,
        ctx: &'a OmniCtx<Self::Deps>,
        form_id: &'a str,
        values: &'a BTreeMap<String, String>,
    ) -> OmniFuture<'a, DialogFormOutcome<Self::Step>> {
        let outcome = self.on_form(step, state, ctx, form_id, values);
        Box::pin(async move { outcome })
    }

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

pub(crate) trait ErasedDialog<St, D>: Send + Sync {
    fn id(&self) -> &'static str;
    fn initial_wire(&self) -> &'static str;
    fn owns_action(&self, action_id: &str) -> bool {
        action_id
            .strip_prefix(self.id())
            .is_some_and(|rest| rest.starts_with(':'))
    }
    fn render<'a>(
        &'a self,
        step_wire: &'a str,
        state: &'a St,
        ctx: &'a OmniCtx<D>,
        rev: u64,
        can_back: bool,
    ) -> OmniFuture<'a, Option<OmniScreen>>;
    fn on_action<'a>(
        &'a self,
        step_wire: &'a str,
        state: &'a mut St,
        ctx: &'a OmniCtx<D>,
        action_id: &'a str,
        current_rev: u64,
    ) -> OmniFuture<'a, DynActionOutcome>;
    fn on_text<'a>(
        &'a self,
        step_wire: &'a str,
        state: &'a mut St,
        ctx: &'a OmniCtx<D>,
        text: &'a str,
    ) -> OmniFuture<'a, Option<DynNav>>;
    fn on_form<'a>(
        &'a self,
        step_wire: &'a str,
        state: &'a mut St,
        ctx: &'a OmniCtx<D>,
        form_id: &'a str,
        values: &'a BTreeMap<String, String>,
    ) -> OmniFuture<'a, DynFormOutcome>;
    fn validate_form_field(
        &self,
        form_id: &str,
        field_id: &str,
        raw: Option<&str>,
        ctx: &OmniCtx,
    ) -> Option<Result<(), String>>;
}

pub(crate) struct DialogAdapter<Dg, D> {
    dialog: Dg,
    _deps: PhantomData<fn() -> D>,
}

impl<Dg, D> DialogAdapter<Dg, D> {
    pub(crate) const fn new(dialog: Dg) -> Self {
        Self {
            dialog,
            _deps: PhantomData,
        }
    }
}

impl<Dg: OmniDialog<Deps = ()>, D: Send + Sync + 'static> ErasedDialog<Dg::State, D>
    for DialogAdapter<Dg, D>
{
    fn id(&self) -> &'static str {
        Dg::ID
    }

    fn initial_wire(&self) -> &'static str {
        Dg::INITIAL.wire_id()
    }

    fn render<'a>(
        &'a self,
        step_wire: &'a str,
        state: &'a Dg::State,
        ctx: &'a OmniCtx<D>,
        rev: u64,
        can_back: bool,
    ) -> OmniFuture<'a, Option<OmniScreen>> {
        Box::pin(async move {
            let step = Dg::Step::from_wire_id(step_wire)?;
            let untyped = ctx.untyped();
            Some(
                self.dialog
                    .render_async(step, state, &untyped, rev, can_back)
                    .await,
            )
        })
    }

    fn on_action<'a>(
        &'a self,
        step_wire: &'a str,
        state: &'a mut Dg::State,
        ctx: &'a OmniCtx<D>,
        action_id: &'a str,
        current_rev: u64,
    ) -> OmniFuture<'a, DynActionOutcome> {
        Box::pin(async move {
            let Some(step) = Dg::Step::from_wire_id(step_wire) else {
                return DynActionOutcome::Unhandled;
            };
            let untyped = ctx.untyped();
            match self
                .dialog
                .on_action_async(step, state, &untyped, action_id, current_rev)
                .await
            {
                DialogActionOutcome::Nav(nav) => DynActionOutcome::Nav(erase_nav(nav)),
                DialogActionOutcome::StaleRevision { .. } => DynActionOutcome::StaleRevision,
                DialogActionOutcome::Unhandled => DynActionOutcome::Unhandled,
            }
        })
    }

    fn on_text<'a>(
        &'a self,
        step_wire: &'a str,
        state: &'a mut Dg::State,
        ctx: &'a OmniCtx<D>,
        text: &'a str,
    ) -> OmniFuture<'a, Option<DynNav>> {
        Box::pin(async move {
            let step = Dg::Step::from_wire_id(step_wire)?;
            let untyped = ctx.untyped();
            self.dialog
                .on_text_async(step, state, &untyped, text)
                .await
                .map(erase_nav)
        })
    }

    fn on_form<'a>(
        &'a self,
        step_wire: &'a str,
        state: &'a mut Dg::State,
        ctx: &'a OmniCtx<D>,
        form_id: &'a str,
        values: &'a BTreeMap<String, String>,
    ) -> OmniFuture<'a, DynFormOutcome> {
        Box::pin(async move {
            let Some(step) = Dg::Step::from_wire_id(step_wire) else {
                return DynFormOutcome::Unhandled;
            };
            let untyped = ctx.untyped();
            match self
                .dialog
                .on_form_async(step, state, &untyped, form_id, values)
                .await
            {
                DialogFormOutcome::Nav(nav) => DynFormOutcome::Nav(erase_nav(nav)),
                DialogFormOutcome::ValidationError(msg) => DynFormOutcome::ValidationError(msg),
                DialogFormOutcome::Unhandled => DynFormOutcome::Unhandled,
            }
        })
    }

    fn validate_form_field(
        &self,
        form_id: &str,
        field_id: &str,
        raw: Option<&str>,
        ctx: &OmniCtx,
    ) -> Option<Result<(), String>> {
        self.dialog.validate_form_field(form_id, field_id, raw, ctx)
    }
}

pub(crate) struct TypedDialogAdapter<Dg> {
    dialog: Dg,
}

impl<Dg> TypedDialogAdapter<Dg> {
    pub(crate) const fn new(dialog: Dg) -> Self {
        Self { dialog }
    }
}

impl<Dg: OmniDialog> ErasedDialog<Dg::State, Dg::Deps> for TypedDialogAdapter<Dg> {
    fn id(&self) -> &'static str {
        Dg::ID
    }

    fn initial_wire(&self) -> &'static str {
        Dg::INITIAL.wire_id()
    }

    fn render<'a>(
        &'a self,
        step_wire: &'a str,
        state: &'a Dg::State,
        ctx: &'a OmniCtx<Dg::Deps>,
        rev: u64,
        can_back: bool,
    ) -> OmniFuture<'a, Option<OmniScreen>> {
        Box::pin(async move {
            let step = Dg::Step::from_wire_id(step_wire)?;
            Some(
                self.dialog
                    .render_async(step, state, ctx, rev, can_back)
                    .await,
            )
        })
    }

    fn on_action<'a>(
        &'a self,
        step_wire: &'a str,
        state: &'a mut Dg::State,
        ctx: &'a OmniCtx<Dg::Deps>,
        action_id: &'a str,
        current_rev: u64,
    ) -> OmniFuture<'a, DynActionOutcome> {
        Box::pin(async move {
            let Some(step) = Dg::Step::from_wire_id(step_wire) else {
                return DynActionOutcome::Unhandled;
            };
            match self
                .dialog
                .on_action_async(step, state, ctx, action_id, current_rev)
                .await
            {
                DialogActionOutcome::Nav(nav) => DynActionOutcome::Nav(erase_nav(nav)),
                DialogActionOutcome::StaleRevision { .. } => DynActionOutcome::StaleRevision,
                DialogActionOutcome::Unhandled => DynActionOutcome::Unhandled,
            }
        })
    }

    fn on_text<'a>(
        &'a self,
        step_wire: &'a str,
        state: &'a mut Dg::State,
        ctx: &'a OmniCtx<Dg::Deps>,
        text: &'a str,
    ) -> OmniFuture<'a, Option<DynNav>> {
        Box::pin(async move {
            let step = Dg::Step::from_wire_id(step_wire)?;
            self.dialog
                .on_text_async(step, state, ctx, text)
                .await
                .map(erase_nav)
        })
    }

    fn on_form<'a>(
        &'a self,
        step_wire: &'a str,
        state: &'a mut Dg::State,
        ctx: &'a OmniCtx<Dg::Deps>,
        form_id: &'a str,
        values: &'a BTreeMap<String, String>,
    ) -> OmniFuture<'a, DynFormOutcome> {
        Box::pin(async move {
            let Some(step) = Dg::Step::from_wire_id(step_wire) else {
                return DynFormOutcome::Unhandled;
            };
            match self
                .dialog
                .on_form_async(step, state, ctx, form_id, values)
                .await
            {
                DialogFormOutcome::Nav(nav) => DynFormOutcome::Nav(erase_nav(nav)),
                DialogFormOutcome::ValidationError(msg) => DynFormOutcome::ValidationError(msg),
                DialogFormOutcome::Unhandled => DynFormOutcome::Unhandled,
            }
        })
    }

    fn validate_form_field(
        &self,
        form_id: &str,
        field_id: &str,
        raw: Option<&str>,
        ctx: &OmniCtx,
    ) -> Option<Result<(), String>> {
        self.dialog.validate_form_field(form_id, field_id, raw, ctx)
    }
}
