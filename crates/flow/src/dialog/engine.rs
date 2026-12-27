//! Compiled dialog execution engine (`D4`, `D5`): compiles a `CompiledDialog` into a
//! persistent `Flow<DynStep, DialogInstanceData, DialogCtx<A, D>, E, String>`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use relega_core::scope::TurnScope;
use relega_core::translate::Translator;
use serde::{Deserialize, Serialize};

use crate::dialog::render::{
    CallbackScope, RenderError, RenderOutcome, RenderStrategy, answer_callback_once, answer_toast,
    dialog_callback_prefix, parse_callback_data, remove_keyboard, render_window_with_widgets,
};
use crate::dialog::types::{
    ActionEvent, DialogAction, DialogApi, DialogButton, DialogCtx, KeyboardWidget, Labels,
    LiveMessage, MessageInput, RenderCtx, RenderedWindow, ShowMode, StashedWidgetStores,
    WidgetEventCtx, WidgetRenderCtx, WidgetResult, WidgetStore, widget_store_key,
};
use crate::dialog::widget::parse_widget_event;
use crate::engine::{Flow, FlowBuildError, FlowErrorAction, FlowFuture, StepDecision};
use crate::instance::{FlowInstance, WaitInput, WaitKind};
use crate::step::DynStep;

/// Flow name prefix preventing dialogs from colliding with hand-written flows.
pub const DIALOG_FLOW_PREFIX: &str = "__dialog:";

/// Separator between subdialog namespaces and window IDs (`outer.inner.window`).
pub const SUB_SEPARATOR: &str = ".";

/// Maximum base36 render revision fitting within the 4-byte `@zzz` headroom (`1..=46_655`).
pub const MAX_RENDER_REVISION: u64 = 36 * 36 * 36 - 1;

/// `TurnScope` marker identifying the currently running dialog (so `dialog::start` records caller).
#[derive(Clone, Debug)]
pub(crate) struct ActiveDialogMarker(pub(crate) String);

/// `TurnScope` marker stashing the caller dialog ID (survives instance deletion into `on_done`).
#[derive(Clone, Debug)]
pub(crate) struct StashedCaller(pub(crate) String);

/// `TurnScope` marker carrying a one-off [`ShowMode`] override emitted via [`DialogAction::Shown`].
#[derive(Clone, Copy, Debug)]
struct PendingShowMode(ShowMode);

/// `TurnScope` marker indicating hop 1 already loaded and rendered the target window for hop 2.
#[derive(Clone, Debug)]
struct AlreadyRenderedWindow {
    dialog_id: String,
    window_id: String,
}

/// Fatal non-API render validation error (such as >64-byte `callback_data` or reserved
/// button action ID) recorded on [`TurnScope`] when a window fails markup construction (`AC-D5.3`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FatalRenderError(pub String);

/// Take and clear any fatal render validation error recorded on `scope` during this turn.
#[must_use]
pub fn take_fatal_render_error(scope: &TurnScope) -> Option<FatalRenderError> {
    scope.remove::<FatalRenderError>()
}

/// Wait predicate parked by every open dialog: accepts its own `dlg:<id>:` callbacks and
/// non-command user messages without hijacking slash commands or foreign callbacks (`AC-D4.1`, `AC-D4.4`).
#[must_use]
pub fn dialog_wait_kind(dialog_id: &str) -> WaitKind {
    WaitKind::AnyOf(vec![
        WaitKind::callback_prefix(dialog_callback_prefix(dialog_id)),
        WaitKind::Message,
    ])
}

const fn next_render_revision(prev_rev: u64) -> u64 {
    (prev_rev % MAX_RENDER_REVISION) + 1
}

/// One active subdialog level persisted on [`DialogInstanceData::sub_stack`] (`AC-D5.4`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubFrame {
    /// Full namespaced subdialog path (e.g. `"address"` or `"outer.inner"`).
    pub sub_id: String,
    /// Parent window wire name to return to when this subdialog completes or cancels.
    pub return_window: String,
    /// Serialized parent dialog state preserved while the subdialog runs.
    pub saved_state: String,
}

/// Complete persistent form/dialog state stored inside `FlowInstance<DialogInstanceData>` (`D4`, `D5`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogInstanceData {
    /// Encoded user state for the currently active dialog or subdialog level.
    pub state: String,
    /// Currently tracked single live message (explicitly updated on replacement failures, `AC-D4.3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_message: Option<LiveMessage>,
    /// Monotonic base36 render revision (`1..=46_655`) embedded as `@<rev>` in button callbacks (`AC-D4.4`).
    #[serde(default)]
    pub render_revision: u64,
    /// Most recent render or loader error message (diagnostic only; never wipes entered fields).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_render_error: Option<String>,
    /// Scoped per-widget persistent stores keyed by `__dialog_widget:<window_id>:<widget_id>`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub widget_stores: BTreeMap<String, WidgetStore>,
    /// Arbitrary-depth stack of active nested subdialogs (top = innermost, `AC-D5.4`, `AC-D5.5`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_stack: Vec<SubFrame>,
    /// Optional calling dialog ID when launched via `dialog::start` from another dialog (`AC-D4.5`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<String>,
    /// Initiating Telegram user ID captured on initial start (guards against cross-user clicks under `by_chat`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_user_id: Option<i64>,
    /// Wire ID of the window currently rendered on Telegram (recovery/diagnostic metadata).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendered_window: Option<String>,
    /// Validation error key or message attached via [`DialogAction::Reject`], cleared on next transition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_error: Option<String>,
    /// Built-in navigation tokens rendered on the live message (`"back"`, `"to:<win>"`,
    /// `"sub:<id>"`, `"done"`), preventing forged `n:` callbacks from skipping windows.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub allowed_nav: BTreeSet<String>,
}

/// Type-erased async data loader + pure window renderer pair (`D4`).
pub type ErasedLoadAndRenderFn<A, D, E> = Arc<
    dyn for<'a> Fn(
            &'a str,
            &'a DialogCtx<A, D>,
            &'a RenderCtx<'a>,
        ) -> FlowFuture<'a, Result<RenderedWindow, E>>
        + Send
        + Sync,
>;

/// Type-erased action handler for a compiled window.
pub type ErasedActionFn<A, D, E> = Arc<
    dyn for<'a> Fn(
            String,
            ActionEvent,
            &'a DialogCtx<A, D>,
        ) -> FlowFuture<'a, Result<DialogAction<String>, E>>
        + Send
        + Sync,
>;

/// Type-erased text input handler for a compiled window.
pub type ErasedTextFn<A, D, E> = Arc<
    dyn for<'a> Fn(
            String,
            String,
            &'a DialogCtx<A, D>,
        ) -> FlowFuture<'a, Result<DialogAction<String>, E>>
        + Send
        + Sync,
>;

/// Type-erased non-text message input handler for a compiled window.
pub type ErasedMessageFn<A, D, E> = Arc<
    dyn for<'a> Fn(
            String,
            MessageInput,
            &'a DialogCtx<A, D>,
        ) -> FlowFuture<'a, Result<DialogAction<String>, E>>
        + Send
        + Sync,
>;

/// Type-erased subdialog result handler keyed by subdialog path.
pub type ErasedSubResultFn<A, D, E> = Arc<
    dyn for<'a> Fn(
            String,
            String,
            &'a DialogCtx<A, D>,
        ) -> FlowFuture<'a, Result<DialogAction<String>, E>>
        + Send
        + Sync,
>;

/// Type-erased subdialog state initializer.
pub type ErasedSubInitFn<A, D> =
    Arc<dyn Fn(&DialogCtx<A, D>, &str, &BTreeMap<String, String>) -> String + Send + Sync>;

/// Type-erased completion callback (`on_done`).
pub type ErasedDoneFn<A, D, E> =
    Arc<dyn for<'a> Fn(String, &'a DialogCtx<A, D>) -> FlowFuture<'a, Result<(), E>> + Send + Sync>;

/// Labels factory resolved per update/locale (`AC-D5.5`).
pub type LabelsFn<A, D> = Arc<dyn Fn(&DialogCtx<A, D>) -> Labels + Send + Sync>;

/// Type-erased initial state factory.
pub type InitialEncodedFn<A, D> = Arc<dyn Fn(&DialogCtx<A, D>) -> String + Send + Sync>;

/// Borrowed translator reference returned by [`CtxTranslatorFn`].
pub type DynTranslator<'a> = &'a dyn Translator;

/// Per-turn translator projection stored on [`CompiledDialog`].
pub type CtxTranslatorFn<A, D> =
    Arc<dyn for<'a> Fn(&'a DialogCtx<A, D>) -> DynTranslator<'a> + Send + Sync>;

/// Translator source attached to a [`CompiledDialog`] for `RenderCtx::t` / `WidgetRenderCtx::t`.
pub enum DialogTranslator<A, D> {
    /// Owned shared translator configured via `DialogBuilder::i18n`.
    Owned(Arc<dyn Translator>),
    /// Borrowed translator projected from `&DialogCtx<A, D>` via `DialogBuilder::i18n_from_deps`.
    FromCtx(CtxTranslatorFn<A, D>),
}

impl<A, D> Clone for DialogTranslator<A, D> {
    fn clone(&self) -> Self {
        match self {
            Self::Owned(tr) => Self::Owned(Arc::clone(tr)),
            Self::FromCtx(proj) => Self::FromCtx(Arc::clone(proj)),
        }
    }
}

impl<A, D> DialogTranslator<A, D> {
    /// Borrow the active [`Translator`] for `ctx`.
    #[must_use]
    pub fn resolve<'a>(&'a self, ctx: &'a DialogCtx<A, D>) -> &'a dyn Translator {
        match self {
            Self::Owned(tr) => tr.as_ref(),
            Self::FromCtx(proj) => (proj)(ctx),
        }
    }
}

/// Type-erased compiled window stored inside [`CompiledDialog`].
pub struct ErasedWindow<A, D, E> {
    /// Full window ID (including `<sub_path>.` prefix for subdialog windows).
    pub id: String,
    /// Async data loader + strictly pure window renderer.
    pub load_and_render: ErasedLoadAndRenderFn<A, D, E>,
    /// Inline button action handler.
    pub on_action: ErasedActionFn<A, D, E>,
    /// Optional plain-text input handler.
    pub on_text: Option<ErasedTextFn<A, D, E>>,
    /// Optional non-text message input handler (photo, video, voice, audio, location, document, etc.).
    pub on_message: Option<ErasedMessageFn<A, D, E>>,
    /// Attached managed keyboard widgets.
    pub widgets: Vec<KeyboardWidget<String, A, D, E>>,
    /// Per-subdialog result handlers keyed by full subdialog path.
    pub on_sub_result: BTreeMap<String, ErasedSubResultFn<A, D, E>>,
    /// Optional window-level display mode override.
    pub show_mode: Option<ShowMode>,
}

impl<A, D, E> Clone for ErasedWindow<A, D, E> {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            load_and_render: Arc::clone(&self.load_and_render),
            on_action: Arc::clone(&self.on_action),
            on_text: self.on_text.clone(),
            on_message: self.on_message.clone(),
            widgets: self.widgets.clone(),
            on_sub_result: self.on_sub_result.clone(),
            show_mode: self.show_mode,
        }
    }
}

/// Compiled subdialog attachment inside [`CompiledDialog`].
pub struct CompiledSub<A, D> {
    /// Full namespaced subdialog path (e.g. `"address"` or `"outer.inner"`).
    pub id: String,
    /// Full namespaced initial window ID of this subdialog.
    pub initial: String,
    /// Builds the subdialog's encoded starting state from parent's encoded state and `StartSub` args.
    pub init: ErasedSubInitFn<A, D>,
}

impl<A, D> Clone for CompiledSub<A, D> {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            initial: self.initial.clone(),
            init: Arc::clone(&self.init),
        }
    }
}

/// Validated, type-erased dialog representation ready to compile into a persistent [`Flow`]
/// or probe with `T3` `DialogGraph`.
pub struct CompiledDialog<A, D, E> {
    /// Unique dialog identifier.
    pub id: String,
    /// Own windows + all attached (and transitively nested) subdialog windows.
    pub windows: BTreeMap<String, ErasedWindow<A, D, E>>,
    /// Initial window ID.
    pub initial: String,
    /// Produces the encoded initial state for a fresh dialog instance.
    pub initial_encoded: InitialEncodedFn<A, D>,
    /// Optional completion hook invoked once when top-level `Done` executes.
    pub on_done: Option<ErasedDoneFn<A, D, E>>,
    /// Attached subdialogs (including transitive nested subdialogs) keyed by full sub path.
    pub subs: BTreeMap<String, CompiledSub<A, D>>,
    /// Optional total dialog TTL in milliseconds.
    pub ttl_ms: Option<u64>,
    /// Per-turn localized labels resolver.
    pub labels: LabelsFn<A, D>,
    /// Optional translator attached via `DialogBuilder::i18n` or `i18n_from_deps`.
    pub translator: Option<DialogTranslator<A, D>>,
    /// Dialog-level default [`ShowMode`].
    pub show_mode: ShowMode,
}

impl<A, D, E> CompiledDialog<A, D, E> {
    /// Borrow the active [`Translator`] for `ctx`, if one was configured on this dialog.
    #[must_use]
    pub fn translator_for<'a>(&'a self, ctx: &'a DialogCtx<A, D>) -> Option<&'a dyn Translator> {
        self.translator.as_ref().map(|tr| tr.resolve(ctx))
    }
}

impl<A, D, E> Clone for CompiledDialog<A, D, E> {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            windows: self.windows.clone(),
            initial: self.initial.clone(),
            initial_encoded: Arc::clone(&self.initial_encoded),
            on_done: self.on_done.clone(),
            subs: self.subs.clone(),
            ttl_ms: self.ttl_ms,
            labels: Arc::clone(&self.labels),
            translator: self.translator.clone(),
            show_mode: self.show_mode,
        }
    }
}

/// Flow name assigned to a compiled dialog (`__dialog:<id>`).
#[must_use]
pub fn dialog_flow_name(dialog_id: &str) -> String {
    format!("{DIALOG_FLOW_PREFIX}{dialog_id}")
}

/// Concrete [`Flow`] type produced when compiling a dialog.
pub type CompiledDialogFlow<A, D, E> =
    Flow<DynStep, DialogInstanceData, DialogCtx<A, D>, E, String>;

/// Compile a [`CompiledDialog`] into a persistent [`Flow`] (`D4`, `D5`).
pub fn compile<A, D, E>(
    dialog: &Arc<CompiledDialog<A, D, E>>,
) -> Result<CompiledDialogFlow<A, D, E>, FlowBuildError>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let flow_name = dialog_flow_name(&dialog.id);
    let mut builder =
        CompiledDialogFlow::<A, D, E>::builder(flow_name, DynStep::new(dialog.initial.clone()));

    for (window_id, window) in &dialog.windows {
        let dlg = Arc::clone(dialog);
        let win = window.clone();
        builder = builder.step(DynStep::new(window_id.clone()), move |ctx, inst| {
            let dlg = Arc::clone(&dlg);
            let win = win.clone();
            Box::pin(async move { run_window_step(&dlg, &win, ctx, inst).await })
        });
    }

    let dlg_done = Arc::clone(dialog);
    builder = builder.on_complete(move |ctx, inst, final_state| {
        let dlg_done = Arc::clone(&dlg_done);
        let final_state = final_state.clone();
        Box::pin(async move {
            let _guard = DialogScopeGuard::enter(ctx, &dlg_done.id, Some(&inst.step), &inst.data);
            let res = if let Some(on_done) = &dlg_done.on_done {
                (on_done)(final_state, ctx).await
            } else {
                Ok(())
            };
            // Answer callback only AFTER `on_done` finishes so `toast`/`alert` inside `on_done`
            // claims the single per-turn callback answer slot (`AC-D4.4`, `AC-D5.5`).
            let _ = answer_callback_once(ctx).await;
            res
        })
    });

    // Remove the live inline keyboard on every terminal exit (`Done`, `/cancel`, timeout, `restart`).
    builder = builder.on_exit(|ctx, inst| {
        let live_id = inst.data.live_message.as_ref().map(|m| m.message_id);
        Box::pin(async move {
            if let Some(mid) = live_id {
                let _ = remove_keyboard(ctx, mid).await;
            }
            Ok(())
        })
    });

    // Preserve entered fields and keep a live dialog waiting on handler/transition-loader errors,
    // but propagate errors on initial startup so an unrendered ghost dialog is never parked (`AC-D4.1`).
    builder = builder.on_error(|ctx, inst, _err| {
        let has_ever_rendered = inst.data.live_message.is_some() || inst.data.render_revision > 0;
        Box::pin(async move {
            if has_ever_rendered {
                let _ = answer_callback_once(ctx).await;
                Ok(FlowErrorAction::KeepWaiting)
            } else {
                Ok(FlowErrorAction::Propagate)
            }
        })
    });

    if let Some(ttl) = dialog.ttl_ms {
        builder = builder.ttl_ms(ttl);
    }

    builder.build()
}

/// RAII guard preserving and restoring per-dialog [`TurnScope`] markers across nested
/// `dialog::start`, `dialog::refresh`, and `return_to_caller` calls (`AC-D4.5`).
struct DialogScopeGuard {
    scope: TurnScope,
    dialog_id: String,
    prev_active: Option<ActiveDialogMarker>,
    prev_widgets: Option<StashedWidgetStores>,
    prev_caller: Option<StashedCaller>,
    prev_show_mode: Option<PendingShowMode>,
    prev_already_rendered: Option<AlreadyRenderedWindow>,
    handoff_active: bool,
}

impl DialogScopeGuard {
    fn enter<A, D>(
        ctx: &DialogCtx<A, D>,
        dialog_id: &str,
        current_window: Option<&str>,
        data: &DialogInstanceData,
    ) -> Self {
        let prev_active = ctx.scope.remove::<ActiveDialogMarker>();
        let prev_widgets = ctx.scope.remove::<StashedWidgetStores>();
        let prev_caller = ctx.scope.remove::<StashedCaller>();
        let prev_show_mode = ctx.scope.remove::<PendingShowMode>();
        let prev_already_rendered = match ctx.scope.get::<AlreadyRenderedWindow>() {
            Some(existing) if existing.dialog_id != dialog_id => {
                ctx.scope.remove::<AlreadyRenderedWindow>()
            }
            _ => None,
        };

        let guard = Self {
            scope: ctx.scope.clone(),
            dialog_id: dialog_id.to_owned(),
            prev_active,
            prev_widgets,
            prev_caller,
            prev_show_mode,
            prev_already_rendered,
            handoff_active: false,
        };
        guard.sync(current_window, data);
        guard
    }

    fn sync(&self, current_window: Option<&str>, data: &DialogInstanceData) {
        self.scope
            .insert(ActiveDialogMarker(self.dialog_id.clone()));
        self.scope.insert(StashedWidgetStores {
            stores: data.widget_stores.clone(),
            namespace: active_sub_id(data).map(ToOwned::to_owned),
            current_window: current_window.map(ToOwned::to_owned),
            dirty: false,
        });
        if let Some(caller) = &data.caller {
            self.scope.insert(StashedCaller(caller.clone()));
        } else {
            let _ = self.scope.remove::<StashedCaller>();
        }
    }

    fn handoff_already_rendered(&mut self, window_id: String) {
        self.scope.insert(AlreadyRenderedWindow {
            dialog_id: self.dialog_id.clone(),
            window_id,
        });
        self.handoff_active = true;
    }
}

impl Drop for DialogScopeGuard {
    fn drop(&mut self) {
        restore_scope_slot(&self.scope, self.prev_active.take());
        restore_scope_slot(&self.scope, self.prev_widgets.take());
        restore_scope_slot(&self.scope, self.prev_caller.take());
        restore_scope_slot(&self.scope, self.prev_show_mode.take());
        if !self.handoff_active {
            restore_scope_slot(&self.scope, self.prev_already_rendered.take());
        }
    }
}

fn restore_scope_slot<T: Send + Sync + 'static>(scope: &TurnScope, prev: Option<T>) {
    match prev {
        Some(val) => scope.insert(val),
        None => {
            let _ = scope.remove::<T>();
        }
    }
}

fn flush_scoped_widget_mutations<A, D>(
    ctx: &DialogCtx<A, D>,
    data: &mut DialogInstanceData,
) -> bool {
    let Some(mut stashed) = ctx.scope.get::<StashedWidgetStores>() else {
        return false;
    };
    if !stashed.dirty {
        return false;
    }
    data.widget_stores.clone_from(&stashed.stores);
    stashed.dirty = false;
    ctx.scope.insert(stashed);
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TurnKind {
    Callback,
    Message,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransitionStep {
    Next,
    Jump,
    Back,
}

enum ActionOrigin {
    Current,
    SubReturn { return_window: String },
}

struct ActionCtx<'a, A, D, E> {
    dialog: &'a CompiledDialog<A, D, E>,
    ctx: &'a DialogCtx<A, D>,
    rollback: &'a FlowInstance<DialogInstanceData>,
    turn: TurnKind,
}

impl<A, D, E> Clone for ActionCtx<'_, A, D, E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<A, D, E> Copy for ActionCtx<'_, A, D, E> {}

struct WidgetEventInvocation<'a> {
    widget_id: &'a str,
    cmd: &'a str,
    arg: Option<&'a str>,
}

async fn run_window_step<A, D, E>(
    dialog: &CompiledDialog<A, D, E>,
    window: &ErasedWindow<A, D, E>,
    ctx: &DialogCtx<A, D>,
    mut inst: FlowInstance<DialogInstanceData>,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let _ = ctx.scope.remove::<FatalRenderError>();
    if inst.data.state.is_empty() && inst.data.sub_stack.is_empty() {
        inst.data.state = (dialog.initial_encoded)(ctx);
    }
    if inst.data.owner_user_id.is_none()
        && inst.data.live_message.is_none()
        && inst.data.render_revision == 0
    {
        inst.data.owner_user_id = ctx.user_id;
    }

    let mut guard = DialogScopeGuard::enter(ctx, &dialog.id, Some(&window.id), &inst.data);
    let input = inst.input().clone();

    // Hop 2 of a pre-rendered transition (`Goto`/`Back`/`StartSub`/`finish_top_sub`):
    // the window was already loaded & rendered in hop 1, so simply answer the callback and park.
    if matches!(input, WaitInput::Pending)
        && let Some(already) = ctx.scope.get::<AlreadyRenderedWindow>()
        && already.dialog_id == dialog.id
        && already.window_id == window.id
    {
        let _ = ctx.scope.remove::<AlreadyRenderedWindow>();
        let _ = answer_callback_once(ctx).await;
        return Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id)));
    }

    match input {
        WaitInput::Pending => render_pending_and_park(dialog, window, ctx, &guard, inst).await,
        WaitInput::Callback { data, .. } => {
            handle_callback(dialog, window, ctx, &mut guard, inst, &data).await
        }
        WaitInput::Text(text) => handle_text(dialog, window, ctx, &mut guard, inst, text).await,
        other => handle_non_text_message(dialog, window, ctx, &mut guard, inst, other).await,
    }
}

async fn handle_callback<A, D, E>(
    dialog: &CompiledDialog<A, D, E>,
    window: &ErasedWindow<A, D, E>,
    ctx: &DialogCtx<A, D>,
    guard: &mut DialogScopeGuard,
    mut inst: FlowInstance<DialogInstanceData>,
    raw_data: &str,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let Some(parsed) = parse_callback_data(raw_data) else {
        if raw_data.starts_with(&dialog_callback_prefix(&dialog.id)) {
            let labels = (dialog.labels)(ctx);
            let _ = answer_toast(ctx, labels.stale).await;
        }
        return Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id)));
    };
    if parsed.dialog_id != dialog.id {
        return Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id)));
    }

    // Stale & ownership guards (`AC-D4.4`):
    // 1. Stale window ID (dialog moved to another window)
    // 2. Stale/missing/cross-chat message ID (older copy, deleted message, or wrong chat)
    // 3. Stale or forged `@0` render revision
    // 4. Wrong user clicking another user's dialog under `by_chat` sessions
    let stale_window = parsed.window_id != window.id;
    let stale_message = is_outdated_message(ctx, inst.data.live_message.as_ref());
    let stale_revision = parsed.revision == 0 || parsed.revision != inst.data.render_revision;
    let wrong_owner = is_wrong_owner(ctx, inst.data.owner_user_id);

    if stale_window || stale_message || stale_revision || wrong_owner {
        let labels = (dialog.labels)(ctx);
        let _ = answer_toast(ctx, labels.stale).await;
        return Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id)));
    }

    if parsed.event.action_id == "n" {
        return handle_nav_event(dialog, ctx, guard, inst, parsed.event.arg.as_deref()).await;
    }

    if let Some((widget_id, cmd, arg)) = parse_widget_event(&parsed.event) {
        let invocation = WidgetEventInvocation {
            widget_id: &widget_id,
            cmd: &cmd,
            arg: arg.as_deref(),
        };
        return handle_widget_event(dialog, window, ctx, guard, inst, invocation).await;
    }

    let rollback = inst.clone();
    let state = inst.data.state.clone();
    let action = (window.on_action)(state, parsed.event, ctx).await?;
    let _ = flush_scoped_widget_mutations(ctx, &mut inst.data);
    guard.sync(Some(&window.id), &inst.data);
    let ac = ActionCtx {
        dialog,
        ctx,
        rollback: &rollback,
        turn: TurnKind::Callback,
    };
    apply_action(ac, guard, inst, action, ActionOrigin::Current).await
}

async fn handle_nav_event<A, D, E>(
    dialog: &CompiledDialog<A, D, E>,
    ctx: &DialogCtx<A, D>,
    guard: &mut DialogScopeGuard,
    inst: FlowInstance<DialogInstanceData>,
    nav_token: Option<&str>,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let Some(token) = nav_token else {
        let labels = (dialog.labels)(ctx);
        let _ = answer_toast(ctx, labels.stale).await;
        return Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id)));
    };
    if !inst.data.allowed_nav.contains(token) {
        let labels = (dialog.labels)(ctx);
        let _ = answer_toast(ctx, labels.stale).await;
        return Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id)));
    }

    let state = inst.data.state.clone();
    let active_sub = active_sub_id(&inst.data);
    let action = if token == "back" {
        DialogAction::Back(state)
    } else if token == "done" {
        DialogAction::Done(state)
    } else if let Some(target) = token.strip_prefix("to:") {
        let resolved = match active_sub {
            Some(ns) => format!("{ns}{SUB_SEPARATOR}{target}"),
            None => target.to_owned(),
        };
        DialogAction::Goto {
            window_id: resolved,
            state,
        }
    } else if let Some(sub_id) = token.strip_prefix("sub:") {
        let resolved = match active_sub {
            Some(ns) => format!("{ns}{SUB_SEPARATOR}{sub_id}"),
            None => sub_id.to_owned(),
        };
        DialogAction::StartSub {
            sub_id: resolved,
            args: BTreeMap::new(),
            state,
        }
    } else {
        let labels = (dialog.labels)(ctx);
        let _ = answer_toast(ctx, labels.stale).await;
        return Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id)));
    };

    let rollback = inst.clone();
    let ac = ActionCtx {
        dialog,
        ctx,
        rollback: &rollback,
        turn: TurnKind::Callback,
    };
    apply_action(ac, guard, inst, action, ActionOrigin::Current).await
}

async fn handle_widget_event<A, D, E>(
    dialog: &CompiledDialog<A, D, E>,
    window: &ErasedWindow<A, D, E>,
    ctx: &DialogCtx<A, D>,
    guard: &mut DialogScopeGuard,
    mut inst: FlowInstance<DialogInstanceData>,
    event: WidgetEventInvocation<'_>,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let Some(widget) = window.widgets.iter().find(|w| w.id == event.widget_id) else {
        let labels = (dialog.labels)(ctx);
        let _ = answer_toast(ctx, labels.stale).await;
        return Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id)));
    };

    let rollback = inst.clone();
    let key = widget_store_key(&window.id, event.widget_id);
    let prev_store = inst
        .data
        .widget_stores
        .get(&key)
        .cloned()
        .unwrap_or_default();
    let labels = (dialog.labels)(ctx);
    let translator = dialog.translator_for(ctx);
    let wctx = WidgetEventCtx {
        state: inst.data.state.clone(),
        store: prev_store.clone(),
        labels: &labels,
        ctx,
        translator,
    };
    let widget_res = (widget.on_event)(wctx, event.cmd, event.arg).await?;
    let scoped_changed = flush_scoped_widget_mutations(ctx, &mut inst.data);
    match widget_res {
        WidgetResult::StoreUpdated(updated_store) => {
            // Avoid spurious DB reload, Telegram edit, and `@rev` bump on clamped or forged clicks.
            if updated_store == prev_store && !scoped_changed {
                let _ = answer_callback_once(ctx).await;
                return Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id)));
            }
            if updated_store.is_empty() {
                inst.data.widget_stores.remove(&key);
            } else {
                inst.data.widget_stores.insert(key, updated_store);
            }
            guard.sync(Some(&window.id), &inst.data);
            render_in_place_and_park(dialog, window, ctx, guard, inst, TurnKind::Callback).await
        }
        WidgetResult::StateUpdated(updated_state) => {
            if updated_state == inst.data.state && !scoped_changed {
                let _ = answer_callback_once(ctx).await;
                return Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id)));
            }
            inst.data.state = updated_state;
            inst.data.validation_error = None;
            guard.sync(Some(&window.id), &inst.data);
            render_in_place_and_park(dialog, window, ctx, guard, inst, TurnKind::Callback).await
        }
        WidgetResult::Emit(action) => {
            guard.sync(Some(&window.id), &inst.data);
            let ac = ActionCtx {
                dialog,
                ctx,
                rollback: &rollback,
                turn: TurnKind::Callback,
            };
            apply_action(ac, guard, inst, action, ActionOrigin::Current).await
        }
    }
}

async fn handle_text<A, D, E>(
    dialog: &CompiledDialog<A, D, E>,
    window: &ErasedWindow<A, D, E>,
    ctx: &DialogCtx<A, D>,
    guard: &mut DialogScopeGuard,
    mut inst: FlowInstance<DialogInstanceData>,
    text: String,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    if let Some(on_text) = &window.on_text {
        let rollback = inst.clone();
        let state = inst.data.state.clone();
        let action = (on_text)(state, text, ctx).await?;
        let _ = flush_scoped_widget_mutations(ctx, &mut inst.data);
        guard.sync(Some(&window.id), &inst.data);
        let ac = ActionCtx {
            dialog,
            ctx,
            rollback: &rollback,
            turn: TurnKind::Message,
        };
        apply_action(ac, guard, inst, action, ActionOrigin::Current).await
    } else {
        // Window does not accept text: swallow and re-render current window cleanly.
        render_in_place_and_park(dialog, window, ctx, guard, inst, TurnKind::Message).await
    }
}

async fn handle_non_text_message<A, D, E>(
    dialog: &CompiledDialog<A, D, E>,
    window: &ErasedWindow<A, D, E>,
    ctx: &DialogCtx<A, D>,
    guard: &mut DialogScopeGuard,
    mut inst: FlowInstance<DialogInstanceData>,
    input: WaitInput,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let classified = match input {
        WaitInput::Photo { file_id, file_ids } => Some(MessageInput::Photo { file_id, file_ids }),
        WaitInput::Video { file_id } => Some(MessageInput::Video { file_id }),
        WaitInput::Voice { file_id } => Some(MessageInput::Voice { file_id }),
        WaitInput::Audio { file_id } => Some(MessageInput::Audio { file_id }),
        WaitInput::Location {
            latitude,
            longitude,
        } => Some(MessageInput::Location {
            latitude,
            longitude,
        }),
        WaitInput::OtherMessage { kind, file_id } => match (kind.as_str(), file_id) {
            ("document", Some(file_id)) => Some(MessageInput::Document { file_id }),
            ("animation", Some(file_id)) => Some(MessageInput::Animation { file_id }),
            ("sticker", Some(file_id)) => Some(MessageInput::Sticker { file_id }),
            (_, file_id) => Some(MessageInput::Other { kind, file_id }),
        },
        _ => None,
    };

    if let (Some(on_message), Some(msg_input)) = (&window.on_message, classified) {
        let rollback = inst.clone();
        let state = inst.data.state.clone();
        let action = (on_message)(state, msg_input, ctx).await?;
        let _ = flush_scoped_widget_mutations(ctx, &mut inst.data);
        guard.sync(Some(&window.id), &inst.data);
        let ac = ActionCtx {
            dialog,
            ctx,
            rollback: &rollback,
            turn: TurnKind::Message,
        };
        apply_action(ac, guard, inst, action, ActionOrigin::Current).await
    } else {
        Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id)))
    }
}

fn is_outdated_message<A, D>(ctx: &DialogCtx<A, D>, live: Option<&LiveMessage>) -> bool {
    !matches!(
        (ctx.pressed_message_id, live),
        (Some(pressed), Some(live))
            if pressed == live.message_id
                && live
                    .chat_id
                    .as_ref()
                    .is_none_or(|chat| chat == &ctx.target.chat_id)
    )
}

fn is_wrong_owner<A, D>(ctx: &DialogCtx<A, D>, owner_user_id: Option<i64>) -> bool {
    matches!(
        (owner_user_id, ctx.user_id),
        (Some(owner), Some(actor)) if actor != owner
    )
}

/// Check whether `target_window` belongs strictly to the current namespace (`AC-D5.4`).
fn is_same_namespace(active_sub: Option<&str>, target_window: &str) -> bool {
    match active_sub {
        None => !target_window.contains(SUB_SEPARATOR),
        Some(sub_id) => {
            let prefix = format!("{sub_id}{SUB_SEPARATOR}");
            target_window
                .strip_prefix(&prefix)
                .is_some_and(|rest| !rest.is_empty() && !rest.contains(SUB_SEPARATOR))
        }
    }
}

fn active_sub_id(data: &DialogInstanceData) -> Option<&str> {
    data.sub_stack.last().map(|frame| frame.sub_id.as_str())
}

fn apply_action<'a, A, D, E>(
    ac: ActionCtx<'a, A, D, E>,
    guard: &'a mut DialogScopeGuard,
    mut inst: FlowInstance<DialogInstanceData>,
    action: DialogAction<String>,
    origin: ActionOrigin,
) -> FlowFuture<'a, Result<StepDecision<DynStep, DialogInstanceData, String>, E>>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    Box::pin(async move {
        match action {
            DialogAction::Shown { mode, action } => {
                ac.ctx.scope.insert(PendingShowMode(mode));
                apply_action(ac, guard, inst, *action, origin).await
            }
            DialogAction::Stay(state) => {
                inst.data.state = state;
                inst.data.validation_error = None;
                match origin {
                    ActionOrigin::Current => {
                        guard.sync(Some(&inst.step), &inst.data);
                        if let Some(window) = ac.dialog.windows.get(&inst.step) {
                            render_in_place_and_park(
                                ac.dialog, window, ac.ctx, guard, inst, ac.turn,
                            )
                            .await
                        } else {
                            let _ = ac.ctx.scope.remove::<PendingShowMode>();
                            finish_wait(ac.ctx, inst, &ac.dialog.id, ac.turn).await
                        }
                    }
                    ActionOrigin::SubReturn { return_window } => {
                        transition_to_window(ac, guard, inst, return_window, TransitionStep::Jump)
                            .await
                    }
                }
            }
            DialogAction::Reject { state, error } => {
                inst.data.state = state;
                inst.data.validation_error = Some(error);
                match origin {
                    ActionOrigin::Current => {
                        guard.sync(Some(&inst.step), &inst.data);
                        if let Some(window) = ac.dialog.windows.get(&inst.step) {
                            render_in_place_and_park(
                                ac.dialog, window, ac.ctx, guard, inst, ac.turn,
                            )
                            .await
                        } else {
                            let _ = ac.ctx.scope.remove::<PendingShowMode>();
                            finish_wait(ac.ctx, inst, &ac.dialog.id, ac.turn).await
                        }
                    }
                    ActionOrigin::SubReturn { return_window } => {
                        transition_to_window(ac, guard, inst, return_window, TransitionStep::Jump)
                            .await
                    }
                }
            }
            DialogAction::Goto { window_id, state } => {
                inst.data.validation_error = None;
                apply_goto_action(ac, guard, inst, window_id, state, origin).await
            }
            DialogAction::Back(state) => {
                inst.data.validation_error = None;
                apply_back_action(ac, guard, inst, state, origin).await
            }
            DialogAction::Done(state) => {
                inst.data.validation_error = None;
                if let Some(sub_id) = active_sub_id(&inst.data).map(ToOwned::to_owned) {
                    finish_top_sub(ac, guard, inst, &sub_id, state).await
                } else {
                    let _ = ac.ctx.scope.remove::<PendingShowMode>();
                    inst.data.state.clone_from(&state);
                    Ok(StepDecision::complete(inst, state))
                }
            }
            DialogAction::StartSub {
                sub_id,
                args,
                state,
            } => {
                inst.data.validation_error = None;
                let return_window = match origin {
                    ActionOrigin::Current => inst.step.clone(),
                    ActionOrigin::SubReturn { return_window } => return_window,
                };
                start_sub(ac, guard, inst, &return_window, &sub_id, &args, state).await
            }
        }
    })
}

async fn apply_goto_action<A, D, E>(
    ac: ActionCtx<'_, A, D, E>,
    guard: &mut DialogScopeGuard,
    mut inst: FlowInstance<DialogInstanceData>,
    window_id: String,
    state: String,
    origin: ActionOrigin,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let active_sub = active_sub_id(&inst.data);
    if is_same_namespace(active_sub, &window_id) && ac.dialog.windows.contains_key(&window_id) {
        inst.data.state = state;
        let step_kind = match origin {
            ActionOrigin::Current => TransitionStep::Next,
            ActionOrigin::SubReturn { return_window } => {
                inst.history.push(return_window);
                TransitionStep::Jump
            }
        };
        return transition_to_window(ac, guard, inst, window_id, step_kind).await;
    }

    // Forbidden cross-namespace jump or unknown window: discard one-off show mode safely.
    let _ = ac.ctx.scope.remove::<PendingShowMode>();
    match origin {
        ActionOrigin::Current => {
            finish_wait(ac.ctx, ac.rollback.clone(), &ac.dialog.id, ac.turn).await
        }
        ActionOrigin::SubReturn { return_window } => {
            inst.data.state = state;
            transition_to_window(ac, guard, inst, return_window, TransitionStep::Jump).await
        }
    }
}

async fn apply_back_action<A, D, E>(
    ac: ActionCtx<'_, A, D, E>,
    guard: &mut DialogScopeGuard,
    mut inst: FlowInstance<DialogInstanceData>,
    state: String,
    origin: ActionOrigin,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    inst.data.state = state;
    if let Some(sub_id) = active_sub_id(&inst.data).map(ToOwned::to_owned) {
        let prefix = format!("{sub_id}{SUB_SEPARATOR}");
        if inst
            .history
            .last()
            .is_some_and(|prev| prev.starts_with(&prefix))
        {
            return match origin {
                ActionOrigin::Current => {
                    let target = inst.history.last().cloned().unwrap_or_default();
                    transition_to_window(ac, guard, inst, target, TransitionStep::Back).await
                }
                ActionOrigin::SubReturn { return_window } => {
                    let target = inst.history.pop().unwrap_or(return_window);
                    transition_to_window(ac, guard, inst, target, TransitionStep::Jump).await
                }
            };
        }
        // `AC-D5.4`: `Back` on first window of a subdialog cancels ONLY top level without `on_sub_result`.
        return cancel_top_sub(ac, guard, inst, &sub_id).await;
    }

    match origin {
        ActionOrigin::Current => {
            if let Some(prev) = inst.history.last().cloned() {
                transition_to_window(ac, guard, inst, prev, TransitionStep::Back).await
            } else {
                // `D4` table: `Back` on first window stays cleanly without corrupting state!
                guard.sync(Some(&inst.step), &inst.data);
                if let Some(window) = ac.dialog.windows.get(&inst.step) {
                    render_in_place_and_park(ac.dialog, window, ac.ctx, guard, inst, ac.turn).await
                } else {
                    let _ = ac.ctx.scope.remove::<PendingShowMode>();
                    finish_wait(ac.ctx, inst, &ac.dialog.id, ac.turn).await
                }
            }
        }
        ActionOrigin::SubReturn { return_window } => {
            let target = inst.history.pop().unwrap_or(return_window);
            transition_to_window(ac, guard, inst, target, TransitionStep::Jump).await
        }
    }
}

async fn start_sub<A, D, E>(
    ac: ActionCtx<'_, A, D, E>,
    guard: &mut DialogScopeGuard,
    mut inst: FlowInstance<DialogInstanceData>,
    return_window: &str,
    sub_id: &str,
    args: &BTreeMap<String, String>,
    parent_state: String,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let Some(sub) = ac.dialog.subs.get(sub_id) else {
        let _ = ac.ctx.scope.remove::<PendingShowMode>();
        return finish_wait(ac.ctx, ac.rollback.clone(), &ac.dialog.id, ac.turn).await;
    };

    // Re-entering a child subdialog clears any leftover widget stores from an earlier visit (`AC-D5.2`).
    let store_prefix = format!("__dialog_widget:{sub_id}{SUB_SEPARATOR}");
    inst.data
        .widget_stores
        .retain(|key, _| !key.starts_with(&store_prefix));

    let sub_initial_state = (sub.init)(ac.ctx, &parent_state, args);
    inst.data.sub_stack.push(SubFrame {
        sub_id: sub_id.to_owned(),
        return_window: return_window.to_owned(),
        saved_state: parent_state,
    });
    inst.data.state = sub_initial_state;
    // Jump preserves parent history without pushing child steps onto it (`AC-D5.4`).
    transition_to_window(ac, guard, inst, sub.initial.clone(), TransitionStep::Jump).await
}

async fn cancel_top_sub<A, D, E>(
    ac: ActionCtx<'_, A, D, E>,
    guard: &mut DialogScopeGuard,
    mut inst: FlowInstance<DialogInstanceData>,
    sub_id: &str,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let return_window = leave_top_sub(ac.dialog, ac.ctx, &mut inst, sub_id);
    transition_to_window(ac, guard, inst, return_window, TransitionStep::Jump).await
}

async fn finish_top_sub<A, D, E>(
    ac: ActionCtx<'_, A, D, E>,
    guard: &mut DialogScopeGuard,
    mut inst: FlowInstance<DialogInstanceData>,
    sub_id: &str,
    sub_final_state: String,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let return_window = leave_top_sub(ac.dialog, ac.ctx, &mut inst, sub_id);
    let parent_state = inst.data.state.clone();
    guard.sync(Some(&return_window), &inst.data);

    let handler = ac
        .dialog
        .windows
        .get(&return_window)
        .and_then(|win| win.on_sub_result.get(sub_id));

    let Some(handler) = handler else {
        // Returning without a registered `on_sub_result` gracefully re-renders parent window (`AC-D5.5`).
        return transition_to_window(ac, guard, inst, return_window, TransitionStep::Jump).await;
    };

    let action = (handler)(parent_state, sub_final_state, ac.ctx).await?;
    let _ = flush_scoped_widget_mutations(ac.ctx, &mut inst.data);
    guard.sync(Some(&return_window), &inst.data);
    apply_action(
        ac,
        guard,
        inst,
        action,
        ActionOrigin::SubReturn { return_window },
    )
    .await
}

fn leave_top_sub<A, D, E>(
    dialog: &CompiledDialog<A, D, E>,
    ctx: &DialogCtx<A, D>,
    inst: &mut FlowInstance<DialogInstanceData>,
    sub_id: &str,
) -> String {
    let prefix = format!("{sub_id}{SUB_SEPARATOR}");
    while inst
        .history
        .last()
        .is_some_and(|step| step.starts_with(&prefix))
    {
        let _ = inst.history.pop();
    }
    if let Some(frame) = inst.data.sub_stack.pop() {
        inst.data.state = frame.saved_state;
        frame.return_window
    } else {
        inst.data.state = (dialog.initial_encoded)(ctx);
        dialog.initial.clone()
    }
}

enum RenderAttempt<E> {
    Rendered,
    LoaderFailed(E),
    ApiFailed {
        active_message: Option<LiveMessage>,
        message: String,
    },
    FatalValidation(String),
}

async fn execute_window_render<A, D, E>(
    dialog: &CompiledDialog<A, D, E>,
    window: &ErasedWindow<A, D, E>,
    ctx: &DialogCtx<A, D>,
    guard: &DialogScopeGuard,
    inst: &mut FlowInstance<DialogInstanceData>,
) -> RenderAttempt<E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    guard.sync(Some(&window.id), &inst.data);
    let labels = (dialog.labels)(ctx);
    let translator = dialog.translator_for(ctx);
    let render_ctx = RenderCtx::new(&ctx.locale, &labels, inst.data.widget_stores.clone())
        .with_namespace(active_sub_id(&inst.data).map(ToOwned::to_owned))
        .with_optional_translator(translator)
        .with_validation_error(inst.data.validation_error.as_deref());

    let rendered = match (window.load_and_render)(&inst.data.state, ctx, &render_ctx).await {
        Ok(win) => win,
        Err(err) => {
            let _ = ctx.scope.remove::<PendingShowMode>();
            return RenderAttempt::LoaderFailed(err);
        }
    };

    let allowed_nav: BTreeSet<String> = rendered
        .buttons
        .iter()
        .flatten()
        .filter_map(DialogButton::nav_token)
        .collect();

    // Keep widget-authored rows separate from window-authored buttons for strict namespace validation.
    let mut widget_rows: Vec<Vec<DialogButton>> = Vec::new();
    for widget in &window.widgets {
        let store = render_ctx.widget_store(&window.id, &widget.id);
        let wctx = WidgetRenderCtx {
            state: &inst.data.state,
            store: &store,
            labels: &labels,
            locale: &ctx.locale,
            translator,
        };
        widget_rows.extend(widget.render_rows(&wctx, ctx));
    }

    let strategy = resolve_render_strategy(dialog, window, ctx);
    let prev_rev = inst.data.render_revision;
    let candidate_rev = next_render_revision(prev_rev);
    let scope = CallbackScope::new(&dialog.id, &window.id, candidate_rev);

    match render_window_with_widgets(
        ctx,
        inst.data.live_message.clone(),
        scope,
        &rendered,
        &widget_rows,
        strategy,
    )
    .await
    {
        Ok(RenderOutcome::Updated(live)) => {
            inst.data.live_message = Some(live.with_chat_id(ctx.target.chat_id.clone()));
            inst.data.render_revision = candidate_rev;
            inst.data.rendered_window = Some(window.id.clone());
            inst.data.allowed_nav = allowed_nav;
            inst.data.last_render_error = None;
            RenderAttempt::Rendered
        }
        Ok(RenderOutcome::NotModified(live)) => {
            // Roll back candidate revision so existing live buttons remain clickable (`AC-D4.3`, `AC-D4.4`).
            inst.data.live_message = Some(live.with_chat_id(ctx.target.chat_id.clone()));
            inst.data.render_revision = prev_rev;
            inst.data.rendered_window = Some(window.id.clone());
            inst.data.allowed_nav = allowed_nav;
            inst.data.last_render_error = None;
            RenderAttempt::Rendered
        }
        Err(
            err @ (RenderError::CallbackDataTooLong { .. } | RenderError::InvalidButton { .. }),
        ) => {
            inst.data.render_revision = prev_rev;
            RenderAttempt::FatalValidation(err.to_string())
        }
        Err(err @ RenderError::Api { .. }) => {
            let message = err.to_string();
            let active_message = if let RenderError::Api { active_message, .. } = err {
                active_message
            } else {
                None
            };
            inst.data.render_revision = prev_rev;
            RenderAttempt::ApiFailed {
                active_message,
                message,
            }
        }
    }
}

async fn render_pending_and_park<A, D, E>(
    dialog: &CompiledDialog<A, D, E>,
    window: &ErasedWindow<A, D, E>,
    ctx: &DialogCtx<A, D>,
    guard: &DialogScopeGuard,
    mut inst: FlowInstance<DialogInstanceData>,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let is_initial_start = inst.data.live_message.is_none() && inst.data.render_revision == 0;
    match execute_window_render(dialog, window, ctx, guard, &mut inst).await {
        RenderAttempt::Rendered => Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id))),
        RenderAttempt::LoaderFailed(err) => {
            if is_initial_start {
                return Err(err);
            }
            // Refresh loader failure on a live dialog preserves existing state & buttons (`AC-D4.1`).
            inst.data.last_render_error = Some(String::from("window loader failed"));
            Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id)))
        }
        RenderAttempt::ApiFailed {
            active_message,
            message,
        } => {
            inst.data.live_message = active_message;
            inst.data.last_render_error = Some(message);
            if is_initial_start && inst.data.live_message.is_none() {
                // Never park an invisible ghost dialog when initial `send*` failed.
                return Ok(StepDecision::cancel(inst));
            }
            Ok(StepDecision::wait(inst, dialog_wait_kind(&dialog.id)))
        }
        RenderAttempt::FatalValidation(message) => {
            ctx.scope.insert(FatalRenderError(message.clone()));
            inst.data.last_render_error = Some(message.clone());
            Ok(StepDecision::fail(inst, message))
        }
    }
}

async fn render_in_place_and_park<A, D, E>(
    dialog: &CompiledDialog<A, D, E>,
    window: &ErasedWindow<A, D, E>,
    ctx: &DialogCtx<A, D>,
    guard: &DialogScopeGuard,
    mut inst: FlowInstance<DialogInstanceData>,
    turn: TurnKind,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    match execute_window_render(dialog, window, ctx, guard, &mut inst).await {
        RenderAttempt::Rendered => finish_wait(ctx, inst, &dialog.id, turn).await,
        RenderAttempt::LoaderFailed(_err) => {
            // Preserve fields and widget updates entered on `Stay` even when loader fails (`AC-D4.1`).
            inst.data.last_render_error = Some(String::from("window loader failed"));
            finish_wait(ctx, inst, &dialog.id, turn).await
        }
        RenderAttempt::ApiFailed {
            active_message,
            message,
        } => {
            inst.data.live_message = active_message;
            inst.data.last_render_error = Some(message);
            finish_wait(ctx, inst, &dialog.id, turn).await
        }
        RenderAttempt::FatalValidation(message) => {
            ctx.scope.insert(FatalRenderError(message.clone()));
            inst.data.last_render_error = Some(message.clone());
            if turn == TurnKind::Callback {
                let _ = answer_callback_once(ctx).await;
            }
            Ok(StepDecision::fail(inst, message))
        }
    }
}

async fn transition_to_window<A, D, E>(
    ac: ActionCtx<'_, A, D, E>,
    guard: &mut DialogScopeGuard,
    mut candidate: FlowInstance<DialogInstanceData>,
    target_window_id: String,
    step_kind: TransitionStep,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let Some(target_win) = ac.dialog.windows.get(&target_window_id) else {
        let _ = ac.ctx.scope.remove::<PendingShowMode>();
        return finish_wait(ac.ctx, ac.rollback.clone(), &ac.dialog.id, ac.turn).await;
    };

    match execute_window_render(ac.dialog, target_win, ac.ctx, guard, &mut candidate).await {
        RenderAttempt::Rendered => {
            guard.handoff_already_rendered(target_window_id.clone());
            Ok(match step_kind {
                TransitionStep::Next => {
                    StepDecision::next(candidate, DynStep::new(target_window_id))
                }
                TransitionStep::Jump => {
                    StepDecision::jump(candidate, DynStep::new(target_window_id))
                }
                TransitionStep::Back => StepDecision::back(candidate),
            })
        }
        RenderAttempt::LoaderFailed(err) => {
            // Returning `Err` rolls `FlowEngine` back to `before_step` (source window still shown on Telegram!).
            Err(err)
        }
        RenderAttempt::ApiFailed {
            active_message,
            message,
        } => {
            // Keep source window active (zero soft-lock) while accurately persisting `active_message`.
            let mut stayed = ac.rollback.clone();
            stayed.data.live_message = active_message;
            stayed.data.last_render_error = Some(message);
            finish_wait(ac.ctx, stayed, &ac.dialog.id, ac.turn).await
        }
        RenderAttempt::FatalValidation(message) => {
            ac.ctx.scope.insert(FatalRenderError(message.clone()));
            let mut stayed = ac.rollback.clone();
            stayed.data.last_render_error = Some(message.clone());
            if ac.turn == TurnKind::Callback {
                let _ = answer_callback_once(ac.ctx).await;
            }
            Ok(StepDecision::fail(stayed, message))
        }
    }
}

async fn finish_wait<A, D, E>(
    ctx: &DialogCtx<A, D>,
    inst: FlowInstance<DialogInstanceData>,
    dialog_id: &str,
    turn: TurnKind,
) -> Result<StepDecision<DynStep, DialogInstanceData, String>, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    if turn == TurnKind::Callback {
        let _ = answer_callback_once(ctx).await;
    }
    Ok(StepDecision::wait(inst, dialog_wait_kind(dialog_id)))
}

fn resolve_render_strategy<A, D, E>(
    dialog: &CompiledDialog<A, D, E>,
    window: &ErasedWindow<A, D, E>,
    ctx: &DialogCtx<A, D>,
) -> RenderStrategy {
    // Precedence: `Shown` action override > window `show_mode` > dialog `show_mode` (`D4`).
    let mode = ctx
        .scope
        .remove::<PendingShowMode>()
        .map(|m| m.0)
        .or(window.show_mode)
        .unwrap_or(dialog.show_mode);

    match mode {
        ShowMode::EditLive => RenderStrategy::EditWhenPossible,
        ShowMode::AlwaysResend => RenderStrategy::ForceResend,
        ShowMode::ResendOnUserMessage => {
            if ctx.incoming_is_user_message {
                RenderStrategy::ForceResend
            } else {
                RenderStrategy::EditWhenPossible
            }
        }
    }
}

/// Read the calling dialog ID stashed on `scope` (`AC-D4.5`).
#[must_use]
pub fn caller_from_scope(scope: &TurnScope) -> Option<String> {
    scope.get::<StashedCaller>().map(|c| c.0)
}

/// Read the currently executing dialog ID stashed on `scope` (`AC-D4.5`).
#[must_use]
pub(crate) fn active_dialog_from_scope(scope: &TurnScope) -> Option<String> {
    scope.get::<ActiveDialogMarker>().map(|m| m.0)
}
