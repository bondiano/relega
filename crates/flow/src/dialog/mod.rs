//! Declarative live-message Dialogs with managed widgets and nested subdialogs.
//!
//! External data loading (`loader`), strictly pure rendering (`render(&State, &Data, &RenderCtx)`),
//! and Bot API execution (`render_window`) are cleanly separated so every window can be
//! snapshot-tested offline without Telegram or actors.

pub mod dsl;
pub mod engine;
pub mod form;
pub mod render;
pub mod typed;
pub mod types;
pub mod widget;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::marker::PhantomData;
use std::sync::Arc;
use std::time::Duration;

use relega_core::bot::{Change, Context as BotContext, Plugin};
use relega_core::command::{BotCommands, CommandArgsError, CommandOutcome};
use relega_core::keyboard::TELEGRAM_MAX_CALLBACK_DATA_BYTES;
use relega_core::metadata::{CommandSpec, PluginMeta};
use relega_core::scope::TurnScope;
use relega_core::translate::Translator;
use relega_core::update::UpdateView;
use relega_storage::{Clock, DynClock, KeyValueStore};
use relega_telegram_types::model::Update;
use relega_telegram_types::update_info::UpdateKind;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::dialog::engine::{
    CompiledDialog, CompiledDialogFlow, CompiledSub, CtxTranslatorFn, DIALOG_FLOW_PREFIX,
    DialogInstanceData, DialogTranslator, ErasedActionFn, ErasedDoneFn, ErasedLoadAndRenderFn,
    ErasedMessageFn, ErasedSubInitFn, ErasedSubResultFn, ErasedTextFn, ErasedWindow,
    InitialEncodedFn, LabelsFn, SUB_SEPARATOR, active_dialog_from_scope, caller_from_scope,
    compile, dialog_flow_name,
};
use crate::dialog::render::{
    answer_alert, answer_toast, dialog_callback_prefix, static_budget_callback_data,
};
use crate::dialog::types::{
    ActionEvent, DialogAction, DialogApi, DialogBuildError, DialogCtx, KeyboardWidget, Labels,
    MessageInput, RenderCtx, RenderedWindow, ShowMode, WidgetCtxRenderFn, WidgetEventCtx,
    WidgetRenderCtx, WidgetResult, WindowId,
};
use crate::engine::{FlowBuildError, FlowEngine, FlowError, FlowFuture, StepGuardFactory};
use crate::instance::{WaitInput, canonical_session_key};
use crate::registry::{DispatchOutcome, FlowRegistry, FlowTrigger};
use crate::step::FlowStep;
use crate::store::{DynFlowStore, FlowStore, KvFlowStore};

pub use engine::{FatalRenderError, MAX_RENDER_REVISION, SubFrame, dialog_wait_kind};
pub use form::{FormDialog, PromptWindow};
pub use relega_core::command::CommandTrigger;
pub use relega_macros::{DialogForm, RadioChoice, dialog};
pub use relega_telegram_client::DynClient;
pub use render::{
    CallbackScope, DIALOG_CALLBACK_SCHEME, ParsedDialogCallback, REVISION_HEADROOM_TOKEN,
    RenderError, RenderOutcome, RenderStrategy, build_markup_with_widgets, decode_base36,
    encode_base36, format_callback_data, pack_widget_button_callback, parse_callback_data,
    render_window_with_widgets,
};
pub use typed::{
    ActionArg, ConfirmOutcome, ConfirmUi, CounterField, DialogEnv, DialogForm, DialogInput,
    DialogSpec, EmailInput, FieldSlot, FormDialogOf, FormReady, IntoConfirmOutcome,
    MultiSelectField, Nav, NeedsConfirmCommit, NeedsConfirmView, NoTranslator, NonEmptyText,
    PhoneInput, RadioChoice, RadioField, SpecDialog, SubDialogKey, TypedButton, WindowAction,
    WindowUi,
};
pub use types::{
    ActionEvent as DialogActionEvent, DialogAction as Action, DialogApi as Api,
    DialogApiError as ApiError, DialogBuildError as BuildError, DialogButton as Button,
    DialogCtx as Context, DialogMedia as Media, KeyboardWidget as Widget, Labels as DialogLabels,
    LiveMessage as DialogLiveMessage, MessageInput as DialogMessageInput,
    MessageKind as DialogMessageKind, RenderCtx as WindowRenderCtx, RenderedWindow as WindowFrame,
    ShowMode as DialogShowMode, WidgetEventCtx as DialogWidgetEventCtx,
    WidgetRenderCtx as DialogWidgetRenderCtx, WidgetResult as DialogWidgetResult,
    WidgetStore as DialogWidgetStore, WindowId as DialogWindowId, widget_store_key,
};

type TypedLoadAndRenderFn<State, A, D, E> = Arc<
    dyn for<'a> Fn(
            &'a State,
            &'a DialogCtx<A, D>,
            &'a RenderCtx<'a>,
        ) -> FlowFuture<'a, Result<RenderedWindow, E>>
        + Send
        + Sync,
>;

type TypedActionFn<State, A, D, E> = Arc<
    dyn for<'a> Fn(
            State,
            ActionEvent,
            &'a DialogCtx<A, D>,
        ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
        + Send
        + Sync,
>;

type TypedTextFn<State, A, D, E> = Arc<
    dyn for<'a> Fn(
            State,
            String,
            &'a DialogCtx<A, D>,
        ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
        + Send
        + Sync,
>;

type TypedMessageFn<State, A, D, E> = Arc<
    dyn for<'a> Fn(
            State,
            MessageInput,
            &'a DialogCtx<A, D>,
        ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
        + Send
        + Sync,
>;

type TypedSubResultHook<State, A, D, E> = (
    String,
    String,
    Arc<
        dyn for<'a> Fn(
                State,
                String,
                &'a DialogCtx<A, D>,
            ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
            + Send
            + Sync,
    >,
);

/// Declarative definition of one dialog window separating async data loading, strictly pure
/// rendering, button/text/media handlers, and managed widgets.
pub struct Window<State, A, D, E> {
    id: String,
    load_and_render: TypedLoadAndRenderFn<State, A, D, E>,
    on_action: TypedActionFn<State, A, D, E>,
    action_handlers: BTreeMap<String, TypedActionFn<State, A, D, E>>,
    on_text: Option<TypedTextFn<State, A, D, E>>,
    on_message: Option<TypedMessageFn<State, A, D, E>>,
    widgets: Vec<KeyboardWidget<State, A, D, E>>,
    show_mode: Option<ShowMode>,
}

fn default_stay_action<State, A, D, E>() -> TypedActionFn<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    Arc::new(|st, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }))
}

impl<State, A, D, E> Window<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    /// Construct a window with a strictly pure `render(&State, &RenderCtx)` and async `on_action`.
    pub fn new<R, H>(id: impl WindowId, render: R, on_action: H) -> Self
    where
        R: Fn(&State, &RenderCtx<'_>) -> RenderedWindow + Send + Sync + 'static,
        H: for<'a> Fn(
                State,
                ActionEvent,
                &'a DialogCtx<A, D>,
            ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
            + Send
            + Sync
            + 'static,
    {
        let render = Arc::new(render);
        Self {
            id: id.into_window_wire_name(),
            load_and_render: Arc::new(move |state, _ctx, rctx| {
                let frame = (render)(state, rctx);
                Box::pin(async move { Ok(frame) })
            }),
            on_action: Arc::new(on_action),
            action_handlers: BTreeMap::new(),
            on_text: None,
            on_message: None,
            widgets: Vec::new(),
            show_mode: None,
        }
    }

    /// Construct a window with only a pure `render(&State, &RenderCtx)` callback.
    ///
    /// Built-in navigation buttons ([`Button::back`], [`Button::goto`],
    /// [`Button::start_sub`], [`Button::done`]) and attached widgets work
    /// automatically; add custom handlers with [`Self::on_click`], [`Self::on_action_async`],
    /// or [`Self::on_text_sync`].
    pub fn view<R>(id: impl WindowId, render: R) -> Self
    where
        R: Fn(&State, &RenderCtx<'_>) -> RenderedWindow + Send + Sync + 'static,
    {
        let render = Arc::new(render);
        Self {
            id: id.into_window_wire_name(),
            load_and_render: Arc::new(move |state, _ctx, rctx| {
                let frame = (render)(state, rctx);
                Box::pin(async move { Ok(frame) })
            }),
            on_action: default_stay_action(),
            action_handlers: BTreeMap::new(),
            on_text: None,
            on_message: None,
            widgets: Vec::new(),
            show_mode: None,
        }
    }

    /// Construct a window separating a synchronous `loader(&State, &DialogCtx) -> Result<Data, E>`
    /// from a pure `render(&State, &Data, &RenderCtx)` without `Box::pin`.
    pub fn derived<Data, L, R>(id: impl WindowId, loader: L, render: R) -> Self
    where
        Data: Send + 'static,
        L: Fn(&State, &DialogCtx<A, D>) -> Result<Data, E> + Send + Sync + 'static,
        R: Fn(&State, &Data, &RenderCtx<'_>) -> RenderedWindow + Send + Sync + 'static,
    {
        let loader = Arc::new(loader);
        let render = Arc::new(render);
        Self {
            id: id.into_window_wire_name(),
            load_and_render: Arc::new(move |state, ctx, rctx| {
                let result = (loader)(state, ctx).map(|data| (render)(state, &data, rctx));
                Box::pin(async move { result })
            }),
            on_action: default_stay_action(),
            action_handlers: BTreeMap::new(),
            on_text: None,
            on_message: None,
            widgets: Vec::new(),
            show_mode: None,
        }
    }

    /// Construct a window separating an async `loader(State, DialogCtx<A, D>) -> impl Future`
    /// from a pure `render(&State, &Data, &RenderCtx)` without manual `Box::pin`.
    pub fn loaded<Data, L, LFut, R>(id: impl WindowId, loader: L, render: R) -> Self
    where
        State: Clone,
        A: Clone,
        D: Clone,
        Data: Send + 'static,
        L: Fn(State, DialogCtx<A, D>) -> LFut + Send + Sync + 'static,
        LFut: Future<Output = Result<Data, E>> + Send + 'static,
        R: Fn(&State, &Data, &RenderCtx<'_>) -> RenderedWindow + Send + Sync + 'static,
    {
        let loader = Arc::new(loader);
        let render = Arc::new(render);
        Self {
            id: id.into_window_wire_name(),
            load_and_render: Arc::new(move |state, ctx, rctx| {
                let loader = Arc::clone(&loader);
                let render = Arc::clone(&render);
                let owned_state = state.clone();
                let owned_ctx = ctx.clone();
                Box::pin(async move {
                    let data = (loader)(owned_state, owned_ctx).await?;
                    Ok((render)(state, &data, rctx))
                })
            }),
            on_action: default_stay_action(),
            action_handlers: BTreeMap::new(),
            on_text: None,
            on_message: None,
            widgets: Vec::new(),
            show_mode: None,
        }
    }

    /// Begin building a validated text-input window using translation key `prompt_key`.
    #[must_use]
    pub fn prompt(
        id: impl WindowId,
        prompt_key: impl Into<String>,
    ) -> PromptWindow<State, A, D, E> {
        PromptWindow::new(id, prompt_key)
    }

    /// Begin building a validated text-input window with a custom pure prompt renderer.
    #[must_use]
    pub fn prompt_with<F>(id: impl WindowId, render_prompt: F) -> PromptWindow<State, A, D, E>
    where
        F: Fn(&State, &RenderCtx<'_>) -> String + Send + Sync + 'static,
    {
        PromptWindow::with_prompt(id, render_prompt)
    }

    /// Construct a window separating an async external `loader(&State, &DialogCtx)` from a
    /// strictly pure `render(&State, &Data, &RenderCtx)`.
    ///
    /// If `loader` returns `Err`, the dialog keeps its existing entered fields intact.
    pub fn with_data<Data, L, R, H>(id: impl WindowId, loader: L, render: R, on_action: H) -> Self
    where
        Data: Send + 'static,
        L: for<'a> Fn(&'a State, &'a DialogCtx<A, D>) -> FlowFuture<'a, Result<Data, E>>
            + Send
            + Sync
            + 'static,
        R: Fn(&State, &Data, &RenderCtx<'_>) -> RenderedWindow + Send + Sync + 'static,
        H: for<'a> Fn(
                State,
                ActionEvent,
                &'a DialogCtx<A, D>,
            ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
            + Send
            + Sync
            + 'static,
    {
        let loader = Arc::new(loader);
        let render = Arc::new(render);
        Self {
            id: id.into_window_wire_name(),
            load_and_render: Arc::new(move |state, ctx, rctx| {
                let loader = Arc::clone(&loader);
                let render = Arc::clone(&render);
                Box::pin(async move {
                    let data = (loader)(state, ctx).await?;
                    Ok((render)(state, &data, rctx))
                })
            }),
            on_action: Arc::new(on_action),
            action_handlers: BTreeMap::new(),
            on_text: None,
            on_message: None,
            widgets: Vec::new(),
            show_mode: None,
        }
    }

    /// Set the fallback async button action handler without manual `Box::pin`.
    #[must_use]
    pub fn on_action_async<H, Fut>(mut self, handler: H) -> Self
    where
        A: Clone,
        D: Clone,
        H: Fn(State, ActionEvent, DialogCtx<A, D>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<DialogAction<State>, E>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.on_action = Arc::new(move |st, ev, ctx| {
            let handler = Arc::clone(&handler);
            let owned_ctx = ctx.clone();
            Box::pin(async move { (handler)(st, ev, owned_ctx).await })
        });
        self
    }

    /// Set the fallback synchronous button action handler without `async` or `Box::pin`.
    #[must_use]
    pub fn on_action_sync<H>(mut self, handler: H) -> Self
    where
        H: Fn(State, ActionEvent, &DialogCtx<A, D>) -> Result<DialogAction<State>, E>
            + Send
            + Sync
            + 'static,
    {
        let handler = Arc::new(handler);
        self.on_action = Arc::new(move |st, ev, ctx| {
            let res = (handler)(st, ev, ctx);
            Box::pin(async move { res })
        });
        self
    }

    /// Handle clicks on a specific `action_id` asynchronously without `match` or `Box::pin`.
    #[must_use]
    pub fn on_click<H, Fut>(mut self, action_id: impl Into<String>, handler: H) -> Self
    where
        A: Clone,
        D: Clone,
        H: Fn(State, DialogCtx<A, D>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<DialogAction<State>, E>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.action_handlers.insert(
            action_id.into(),
            Arc::new(move |st, _ev, ctx| {
                let handler = Arc::clone(&handler);
                let owned_ctx = ctx.clone();
                Box::pin(async move { (handler)(st, owned_ctx).await })
            }),
        );
        self
    }

    /// Handle clicks on a specific `action_id` (receiving its optional argument) asynchronously
    /// without `match` or `Box::pin`.
    #[must_use]
    pub fn on_click_arg<H, Fut>(mut self, action_id: impl Into<String>, handler: H) -> Self
    where
        A: Clone,
        D: Clone,
        H: Fn(State, Option<String>, DialogCtx<A, D>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<DialogAction<State>, E>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.action_handlers.insert(
            action_id.into(),
            Arc::new(move |st, ev, ctx| {
                let handler = Arc::clone(&handler);
                let owned_ctx = ctx.clone();
                Box::pin(async move { (handler)(st, ev.arg, owned_ctx).await })
            }),
        );
        self
    }

    /// Handle clicks on a specific `action_id` synchronously without `match`, `async`, or `Box::pin`.
    #[must_use]
    pub fn on_click_sync<H>(mut self, action_id: impl Into<String>, handler: H) -> Self
    where
        H: Fn(State, Option<String>) -> DialogAction<State> + Send + Sync + 'static,
    {
        let handler = Arc::new(handler);
        self.action_handlers.insert(
            action_id.into(),
            Arc::new(move |st, ev, _ctx| {
                let action = (handler)(st, ev.arg);
                Box::pin(async move { Ok(action) })
            }),
        );
        self
    }

    /// Register a raw `TypedActionFn` click handler for `action_id` (used by typed `dialog!` expansion).
    #[doc(hidden)]
    #[must_use]
    pub fn on_click_raw<H>(mut self, action_id: impl Into<String>, handler: H) -> Self
    where
        H: for<'a> Fn(
                State,
                ActionEvent,
                &'a DialogCtx<A, D>,
            ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
            + Send
            + Sync
            + 'static,
    {
        self.action_handlers
            .insert(action_id.into(), Arc::new(handler));
        self
    }

    /// Accept plain text messages on this window.
    #[must_use]
    pub fn on_text<H>(mut self, handler: H) -> Self
    where
        H: for<'a> Fn(
                State,
                String,
                &'a DialogCtx<A, D>,
            ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
            + Send
            + Sync
            + 'static,
    {
        self.on_text = Some(Arc::new(handler));
        self
    }

    /// Accept plain text messages asynchronously without manual `Box::pin`.
    #[must_use]
    pub fn on_text_async<H, Fut>(mut self, handler: H) -> Self
    where
        A: Clone,
        D: Clone,
        H: Fn(State, String, DialogCtx<A, D>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<DialogAction<State>, E>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.on_text = Some(Arc::new(move |st, text, ctx| {
            let handler = Arc::clone(&handler);
            let owned_ctx = ctx.clone();
            Box::pin(async move { (handler)(st, text, owned_ctx).await })
        }));
        self
    }

    /// Accept plain text messages synchronously without `async` or `Box::pin`.
    #[must_use]
    pub fn on_text_sync<H>(mut self, handler: H) -> Self
    where
        H: Fn(State, String) -> DialogAction<State> + Send + Sync + 'static,
    {
        let handler = Arc::new(handler);
        self.on_text = Some(Arc::new(move |st, text, _ctx| {
            let action = (handler)(st, text);
            Box::pin(async move { Ok(action) })
        }));
        self
    }

    /// Accept non-text messages (photo, video, voice, audio, location) on this window.
    #[must_use]
    pub fn on_message<H>(mut self, handler: H) -> Self
    where
        H: for<'a> Fn(
                State,
                MessageInput,
                &'a DialogCtx<A, D>,
            ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
            + Send
            + Sync
            + 'static,
    {
        self.on_message = Some(Arc::new(handler));
        self
    }

    /// Accept non-text messages asynchronously without manual `Box::pin`.
    #[must_use]
    pub fn on_message_async<H, Fut>(mut self, handler: H) -> Self
    where
        A: Clone,
        D: Clone,
        H: Fn(State, MessageInput, DialogCtx<A, D>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<DialogAction<State>, E>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.on_message = Some(Arc::new(move |st, msg, ctx| {
            let handler = Arc::clone(&handler);
            let owned_ctx = ctx.clone();
            Box::pin(async move { (handler)(st, msg, owned_ctx).await })
        }));
        self
    }

    /// Attach a managed keyboard widget whose rows render after this window's own buttons.
    #[must_use]
    pub fn widget(mut self, widget: KeyboardWidget<State, A, D, E>) -> Self {
        self.widgets.push(widget);
        self
    }

    /// Attach multiple managed keyboard widgets in declaration order.
    #[must_use]
    pub fn widgets(
        mut self,
        widgets: impl IntoIterator<Item = KeyboardWidget<State, A, D, E>>,
    ) -> Self {
        self.widgets.extend(widgets);
        self
    }

    /// Override the dialog's display mode for this window alone.
    #[must_use]
    pub const fn show_mode(mut self, mode: ShowMode) -> Self {
        self.show_mode = Some(mode);
        self
    }
}

struct SubAttachment<A, D, E> {
    id: String,
    windows: Vec<ErasedWindow<A, D, E>>,
    initial: String,
    init: ErasedSubInitFn<A, D>,
    nested: Vec<(String, CompiledSub<A, D>)>,
}

type InitStateFn<State, A, D> = Arc<dyn Fn(&DialogCtx<A, D>) -> State + Send + Sync>;
type EncodeStateFn<State> = Arc<dyn Fn(&State) -> String + Send + Sync>;
type DecodeStateFn<State> = Arc<dyn Fn(&str) -> Option<State> + Send + Sync>;
type DecodeOrInitFn<State, A, D> = Arc<dyn Fn(&DialogCtx<A, D>, &str) -> State + Send + Sync>;
type TypedDoneFn<State, A, D, E> =
    Arc<dyn for<'a> Fn(State, &'a DialogCtx<A, D>) -> FlowFuture<'a, Result<(), E>> + Send + Sync>;
type WindowSubHooksMap<A, D, E> = BTreeMap<String, BTreeMap<String, ErasedSubResultFn<A, D, E>>>;

/// Validated, immutable dialog ready to compile into a persistent flow, attach to a
/// [`FlowRegistry`], or attach as a reusable child subdialog.
pub struct Dialog<State, A, D, E> {
    compiled: Arc<CompiledDialog<A, D, E>>,
    encode_state: EncodeStateFn<State>,
    decode_or_initial: DecodeOrInitFn<State, A, D>,
}

impl<State, A, D, E> Clone for Dialog<State, A, D, E> {
    fn clone(&self) -> Self {
        Self {
            compiled: Arc::clone(&self.compiled),
            encode_state: Arc::clone(&self.encode_state),
            decode_or_initial: Arc::clone(&self.decode_or_initial),
        }
    }
}

impl<State, A, D, E> Dialog<State, A, D, E>
where
    State: Serialize + DeserializeOwned + Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    /// Begin building a dialog using serde JSON state encoding.
    pub fn builder<Init>(
        id: impl Into<String>,
        initial_state: Init,
    ) -> DialogBuilder<State, A, D, E>
    where
        Init: Fn(&DialogCtx<A, D>) -> State + Send + Sync + 'static,
    {
        DialogBuilder {
            id: id.into(),
            windows: Vec::new(),
            required_steps: Vec::new(),
            initial: None,
            initial_state: Arc::new(initial_state),
            encode_state: Arc::new(|state| {
                serde_json::to_string(state).unwrap_or_else(|_| String::from("null"))
            }),
            decode_state: Arc::new(|raw| serde_json::from_str(raw).ok()),
            on_done: None,
            subs: Vec::new(),
            sub_result_hooks: Vec::new(),
            ttl_ms: None,
            labels: None,
            translator: None,
            show_mode: ShowMode::EditLive,
        }
    }

    /// Begin building a typed dialog whose windows correspond exhaustively to a `#[derive(FlowStep)]` enum.
    pub fn typed<Step, Init>(
        id: impl Into<String>,
        initial: Step,
        initial_state: Init,
    ) -> DialogBuilder<State, A, D, E>
    where
        Step: FlowStep,
        Init: Fn(&DialogCtx<A, D>) -> State + Send + Sync + 'static,
    {
        Self::builder(id, initial_state)
            .steps::<Step>()
            .initial(initial)
    }
}

impl<State, A, D, E> Dialog<State, A, D, E> {
    /// Dialog identifier.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.compiled.id
    }

    /// Borrow the type-erased [`CompiledDialog`] (used by `DialogGraph` and `DialogDriver`).
    #[must_use]
    pub fn compiled(&self) -> &Arc<CompiledDialog<A, D, E>> {
        &self.compiled
    }

    /// Encode a typed state value using this dialog's state codec (for graph probing and tests).
    #[must_use]
    pub fn encode_state(&self, state: &State) -> String {
        (self.encode_state)(state)
    }

    /// Decode a persisted state string back into `State` (falling back to initial on mismatch).
    #[must_use]
    pub fn decode_state(&self, ctx: &DialogCtx<A, D>, raw: &str) -> State {
        (self.decode_or_initial)(ctx, raw)
    }

    /// Compile this dialog into a persistent [`crate::Flow`] ready for [`crate::FlowEngine`] or [`FlowRegistry`].
    pub fn compile(&self) -> Result<CompiledDialogFlow<A, D, E>, FlowBuildError>
    where
        A: DialogApi + 'static,
        D: Send + Sync + 'static,
        E: Send + 'static,
    {
        compile(&self.compiled)
    }
}

/// Builder configuring and validating a [`Dialog`].
pub struct DialogBuilder<State, A, D, E> {
    id: String,
    windows: Vec<Window<State, A, D, E>>,
    required_steps: Vec<String>,
    initial: Option<String>,
    initial_state: InitStateFn<State, A, D>,
    encode_state: EncodeStateFn<State>,
    decode_state: DecodeStateFn<State>,
    on_done: Option<TypedDoneFn<State, A, D, E>>,
    subs: Vec<SubAttachment<A, D, E>>,
    sub_result_hooks: Vec<TypedSubResultHook<State, A, D, E>>,
    ttl_ms: Option<u64>,
    labels: Option<LabelsFn<A, D>>,
    translator: Option<DialogTranslator<A, D>>,
    show_mode: ShowMode,
}

impl<State, A, D, E> DialogBuilder<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    /// Require that every variant of `Step: FlowStep` has a registered window at [`Self::build`].
    #[must_use]
    pub fn steps<Step: FlowStep>(mut self) -> Self {
        self.required_steps = Step::ALL_STEPS
            .iter()
            .map(|step| step.wire_name().to_owned())
            .collect();
        self
    }

    /// Add a [`Window`] (or [`PromptWindow`]) to this dialog.
    #[must_use]
    pub fn window(mut self, window: impl Into<Window<State, A, D, E>>) -> Self {
        self.windows.push(window.into());
        self
    }

    /// Set the starting window ID of this dialog.
    #[must_use]
    pub fn initial(mut self, window_id: impl WindowId) -> Self {
        self.initial = Some(window_id.into_window_wire_name());
        self
    }

    /// Set the completion hook invoked once when top-level `Done` executes.
    #[must_use]
    pub fn on_done<H>(mut self, handler: H) -> Self
    where
        H: for<'a> Fn(State, &'a DialogCtx<A, D>) -> FlowFuture<'a, Result<(), E>>
            + Send
            + Sync
            + 'static,
    {
        self.on_done = Some(Arc::new(handler));
        self
    }

    /// Set the completion hook asynchronously without manual `Box::pin`.
    #[must_use]
    pub fn on_done_async<H, Fut>(mut self, handler: H) -> Self
    where
        A: Clone,
        D: Clone,
        H: Fn(State, DialogCtx<A, D>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), E>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.on_done = Some(Arc::new(move |st, ctx| {
            let handler = Arc::clone(&handler);
            let owned_ctx = ctx.clone();
            Box::pin(async move { (handler)(st, owned_ctx).await })
        }));
        self
    }

    /// Set the total dialog TTL in milliseconds.
    #[must_use]
    pub const fn ttl_ms(mut self, ttl_ms: u64) -> Self {
        self.ttl_ms = Some(ttl_ms);
        self
    }

    /// Set the total dialog TTL as a [`Duration`].
    #[must_use]
    pub fn ttl(mut self, ttl: Duration) -> Self {
        self.ttl_ms = Some(u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX));
        self
    }

    /// Attach a [`Translator`] (such as `relega_i18n::Catalog`) directly to this dialog.
    ///
    /// Makes [`RenderCtx::t`], [`RenderCtx::t_args`], [`RenderCtx::tn`], and widget translations
    /// available on every window and automatically localizes [`Labels`] unless [`Self::labels`]
    /// overrides them.
    #[must_use]
    pub fn i18n(mut self, translator: impl Translator + 'static) -> Self {
        self.translator = Some(DialogTranslator::Owned(Arc::new(translator)));
        self
    }

    /// Project a [`Translator`] from `&D` inside `DialogCtx::deps` with zero per-turn allocation.
    ///
    /// Automatically localizes [`Labels`] from the projected translator unless [`Self::labels`]
    /// overrides them.
    #[must_use]
    pub fn i18n_from_deps<T, F>(mut self, project: F) -> Self
    where
        T: Translator + 'static,
        F: for<'a> Fn(&'a D) -> &'a T + Send + Sync + 'static,
    {
        let proj: CtxTranslatorFn<A, D> = Arc::new(move |ctx| (project)(&ctx.deps));
        self.translator = Some(DialogTranslator::FromCtx(proj));
        self
    }

    /// Set the localized [`Labels`] factory.
    #[must_use]
    pub fn labels<F>(mut self, factory: F) -> Self
    where
        F: Fn(&DialogCtx<A, D>) -> Labels + Send + Sync + 'static,
    {
        self.labels = Some(Arc::new(factory));
        self
    }

    /// Set the dialog-level default [`ShowMode`].
    #[must_use]
    pub const fn show_mode(mut self, mode: ShowMode) -> Self {
        self.show_mode = mode;
        self
    }

    /// Attach a built reusable [`Dialog`] as a child subdialog (supports arbitrary nesting depth).
    #[must_use]
    pub fn subdialog<SubState, InitFn>(
        mut self,
        sub: &Dialog<SubState, A, D, E>,
        init: InitFn,
    ) -> Self
    where
        SubState: Send + Sync + 'static,
        InitFn: Fn(&State, &BTreeMap<String, String>) -> SubState + Send + Sync + 'static,
    {
        let parent_decode = self.build_decode_or_initial();
        let sub_encode = Arc::clone(&sub.encode_state);
        let init_erased: ErasedSubInitFn<A, D> = Arc::new(move |ctx, parent_raw, args| {
            let parent_state = (parent_decode)(ctx, parent_raw);
            let sub_state = init(&parent_state, args);
            (sub_encode)(&sub_state)
        });
        self.subs.push(SubAttachment {
            id: sub.compiled.id.clone(),
            windows: sub.compiled.windows.values().cloned().collect(),
            initial: sub.compiled.initial.clone(),
            init: init_erased,
            nested: sub
                .compiled
                .subs
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        });
        self
    }

    /// Register a typed result handler for `(window_id, sub)` invoked when `sub` finishes with `Done`.
    #[must_use]
    pub fn on_sub_result<SubState, H>(
        mut self,
        window_id: impl WindowId,
        sub: &Dialog<SubState, A, D, E>,
        handler: H,
    ) -> Self
    where
        SubState: Send + Sync + 'static,
        H: for<'a> Fn(
                State,
                SubState,
                &'a DialogCtx<A, D>,
            ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
            + Send
            + Sync
            + 'static,
    {
        let decode_sub = Arc::clone(&sub.decode_or_initial);
        let handler = Arc::new(handler);
        self.sub_result_hooks.push((
            window_id.into_window_wire_name(),
            sub.compiled.id.clone(),
            Arc::new(move |parent_state, sub_raw, ctx| {
                let handler = Arc::clone(&handler);
                let sub_state = (decode_sub)(ctx, &sub_raw);
                Box::pin(async move { (handler)(parent_state, sub_state, ctx).await })
            }),
        ));
        self
    }

    /// Register an async subdialog result handler without manual `Box::pin`.
    #[must_use]
    pub fn on_sub_result_async<SubState, H, Fut>(
        self,
        window_id: impl WindowId,
        sub: &Dialog<SubState, A, D, E>,
        handler: H,
    ) -> Self
    where
        SubState: Send + Sync + 'static,
        A: Clone,
        D: Clone,
        H: Fn(State, SubState, DialogCtx<A, D>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<DialogAction<State>, E>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.on_sub_result(window_id, sub, move |parent, sub_state, ctx| {
            let handler = Arc::clone(&handler);
            let owned_ctx = ctx.clone();
            Box::pin(async move { (handler)(parent, sub_state, owned_ctx).await })
        })
    }

    /// Register a synchronous subdialog result handler without `async` or `Box::pin`.
    #[must_use]
    pub fn on_sub_result_sync<SubState, H>(
        self,
        window_id: impl WindowId,
        sub: &Dialog<SubState, A, D, E>,
        handler: H,
    ) -> Self
    where
        SubState: Send + Sync + 'static,
        H: Fn(State, SubState) -> DialogAction<State> + Send + Sync + 'static,
    {
        let handler = Arc::new(handler);
        self.on_sub_result(window_id, sub, move |parent, sub_state, _ctx| {
            let action = (handler)(parent, sub_state);
            Box::pin(async move { Ok(action) })
        })
    }

    /// Validate all IDs, targets, subdialogs, and 64-byte static callback budgets (including
    /// `@zzz` revision headroom and full nesting paths), producing an immutable [`Dialog`].
    pub fn build(self) -> Result<Dialog<State, A, D, E>, DialogBuildError> {
        let own_ids = validate_own_windows(&self.id, &self.windows)?;
        for required in &self.required_steps {
            if !own_ids.contains(required) {
                return Err(DialogBuildError::MissingWindow {
                    id: required.clone(),
                });
            }
        }
        let sub_ids = validate_subdialogs(&self.id, &self.subs)?;

        let initial = self
            .initial
            .clone()
            .ok_or_else(|| DialogBuildError::UnknownInitialWindow { id: String::new() })?;
        if !own_ids.contains(&initial) {
            return Err(DialogBuildError::UnknownInitialWindow { id: initial });
        }

        let decode_or_initial = self.build_decode_or_initial();
        let encode = Arc::clone(&self.encode_state);
        let mut hooks_by_window = collect_sub_result_hooks(
            self.sub_result_hooks,
            &own_ids,
            &sub_ids,
            &decode_or_initial,
            &encode,
        )?;

        let decode_pure = Arc::clone(&self.decode_state);
        let mut compiled_windows = BTreeMap::new();
        for win in self.windows {
            let sub_hooks = hooks_by_window.remove(&win.id).unwrap_or_default();
            let erased = erase_window(win, &encode, &decode_or_initial, &decode_pure, sub_hooks);
            compiled_windows.insert(erased.id.clone(), erased);
        }

        let mut compiled_subs = BTreeMap::new();
        for sub in self.subs {
            for win in sub.windows {
                let namespaced = namespace_window(&sub.id, win);
                compiled_windows.insert(namespaced.id.clone(), namespaced);
            }
            compiled_subs.insert(
                sub.id.clone(),
                CompiledSub {
                    id: sub.id.clone(),
                    initial: namespaced_id(&sub.id, &sub.initial),
                    init: sub.init,
                },
            );
            for (nested_key, nested_sub) in sub.nested {
                let full_key = namespaced_id(&sub.id, &nested_key);
                compiled_subs.insert(
                    full_key.clone(),
                    CompiledSub {
                        id: full_key,
                        initial: namespaced_id(&sub.id, &nested_sub.initial),
                        init: nested_sub.init,
                    },
                );
            }
        }

        let init_state = Arc::clone(&self.initial_state);
        let encode_init = Arc::clone(&encode);
        let initial_encoded: InitialEncodedFn<A, D> = Arc::new(move |ctx| {
            let s = (init_state)(ctx);
            (encode_init)(&s)
        });

        let on_done: Option<ErasedDoneFn<A, D, E>> = self.on_done.map(|done_fn| {
            let decode_done = Arc::clone(&decode_or_initial);
            let erased: ErasedDoneFn<A, D, E> = Arc::new(move |raw, ctx| {
                let done_fn = Arc::clone(&done_fn);
                let typed = (decode_done)(ctx, &raw);
                Box::pin(async move { (done_fn)(typed, ctx).await })
            });
            erased
        });

        let labels: LabelsFn<A, D> = match (self.labels, self.translator.clone()) {
            (Some(custom), _) => custom,
            (None, Some(translator)) => {
                Arc::new(move |ctx| Labels::from_translator(translator.resolve(ctx), &ctx.locale))
            }
            (None, None) => Arc::new(|_| Labels::default_labels()),
        };

        let compiled = Arc::new(CompiledDialog {
            id: self.id,
            windows: compiled_windows,
            initial,
            initial_encoded,
            on_done,
            subs: compiled_subs,
            ttl_ms: self.ttl_ms,
            labels,
            translator: self.translator,
            show_mode: self.show_mode,
        });

        Ok(Dialog {
            compiled,
            encode_state: encode,
            decode_or_initial,
        })
    }

    /// Finalize a compile-time-verified dialog produced by `#[derive(DialogForm)]` or `dialog!`.
    ///
    /// Every [`DialogBuildError`] condition has already been statically verified via proc-macro
    /// and `const` checks before this method is reached.
    #[doc(hidden)]
    #[must_use]
    pub fn build_verified(self) -> Dialog<State, A, D, E> {
        self.build()
            .expect("compile-time validated dialog must build cleanly")
    }

    fn build_decode_or_initial(&self) -> DecodeOrInitFn<State, A, D> {
        let decode = Arc::clone(&self.decode_state);
        let initial = Arc::clone(&self.initial_state);
        Arc::new(move |ctx, raw| (decode)(raw).unwrap_or_else(|| (initial)(ctx)))
    }
}

fn validate_own_windows<State, A, D, E>(
    dialog_id: &str,
    windows: &[Window<State, A, D, E>],
) -> Result<BTreeSet<String>, DialogBuildError> {
    if windows.is_empty() {
        return Err(DialogBuildError::NoWindows);
    }
    validate_identifier("dialog", dialog_id, IdentifierKind::Strict)?;

    let mut own_ids = BTreeSet::new();
    for win in windows {
        validate_identifier("window", &win.id, IdentifierKind::Strict)?;
        if !own_ids.insert(win.id.clone()) {
            return Err(DialogBuildError::DuplicateWindowId { id: win.id.clone() });
        }
        validate_static_budget(dialog_id, &win.id, "x")?;
        let mut widget_ids = BTreeSet::new();
        for widget in &win.widgets {
            validate_identifier("widget", &widget.id, IdentifierKind::Widget)?;
            if !widget_ids.insert(widget.id.clone()) {
                return Err(DialogBuildError::DuplicateWidgetId {
                    window: win.id.clone(),
                    id: widget.id.clone(),
                });
            }
            let mut seen_widget_cmds = BTreeSet::new();
            for act in &widget.static_actions {
                validate_widget_static_action(&win.id, &widget.id, act, &mut seen_widget_cmds)?;
                validate_static_budget(dialog_id, &win.id, act)?;
            }
        }
    }

    for win in windows {
        for widget in &win.widgets {
            for target in &widget.goto_targets {
                if target.contains(SUB_SEPARATOR) {
                    return Err(DialogBuildError::CrossNamespaceJump {
                        from: win.id.clone(),
                        target: target.clone(),
                    });
                }
                if !own_ids.contains(target) {
                    return Err(DialogBuildError::UnknownWindowReference {
                        from: win.id.clone(),
                        to: target.clone(),
                    });
                }
            }
        }
    }

    Ok(own_ids)
}

fn validate_subdialogs<A, D, E>(
    dialog_id: &str,
    subs: &[SubAttachment<A, D, E>],
) -> Result<BTreeSet<String>, DialogBuildError> {
    let mut sub_ids = BTreeSet::new();
    for sub in subs {
        validate_identifier("subdialog", &sub.id, IdentifierKind::Strict)?;
        if !sub_ids.insert(sub.id.clone()) {
            return Err(DialogBuildError::DuplicateSubDialogId { id: sub.id.clone() });
        }
        for win in &sub.windows {
            let full_path = namespaced_id(&sub.id, &win.id);
            validate_static_budget(dialog_id, &full_path, "x")?;
            for widget in &win.widgets {
                for act in &widget.static_actions {
                    validate_static_budget(dialog_id, &full_path, act)?;
                }
            }
        }
    }
    Ok(sub_ids)
}

fn collect_sub_result_hooks<State, A, D, E>(
    hooks: Vec<TypedSubResultHook<State, A, D, E>>,
    own_ids: &BTreeSet<String>,
    sub_ids: &BTreeSet<String>,
    decode_or_initial: &DecodeOrInitFn<State, A, D>,
    encode: &EncodeStateFn<State>,
) -> Result<WindowSubHooksMap<A, D, E>, DialogBuildError>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let mut hooks_by_window: WindowSubHooksMap<A, D, E> = BTreeMap::new();
    for (win_id, sub_id, hook) in hooks {
        if !own_ids.contains(&win_id) {
            return Err(DialogBuildError::UnknownWindowReference {
                from: String::from("on_sub_result"),
                to: win_id,
            });
        }
        if !sub_ids.contains(&sub_id) {
            return Err(DialogBuildError::UnattachedSubDialog {
                window: win_id,
                sub: sub_id,
            });
        }
        let decode_p = Arc::clone(decode_or_initial);
        let encode_p = Arc::clone(encode);
        let erased_hook: ErasedSubResultFn<A, D, E> = Arc::new(move |raw_parent, sub_raw, ctx| {
            let hook = Arc::clone(&hook);
            let encode_p = Arc::clone(&encode_p);
            let typed_parent = (decode_p)(ctx, &raw_parent);
            Box::pin(async move {
                let act = (hook)(typed_parent, sub_raw, ctx).await?;
                Ok(act.map_state(|s| (encode_p)(&s)))
            })
        });
        let window_hooks = hooks_by_window.entry(win_id.clone()).or_default();
        if window_hooks.contains_key(&sub_id) {
            return Err(DialogBuildError::DuplicateSubResultHandler {
                window: win_id,
                sub: sub_id,
            });
        }
        window_hooks.insert(sub_id, erased_hook);
    }
    Ok(hooks_by_window)
}

fn validate_widget_static_action<'a>(
    window_id: &str,
    widget_id: &str,
    static_action: &'a str,
    seen_cmds: &mut BTreeSet<&'a str>,
) -> Result<(), DialogBuildError> {
    let prefix = format!("w:{widget_id}:");
    let Some(rest) = static_action.strip_prefix(&prefix) else {
        return Err(DialogBuildError::ReservedIdCharacter {
            kind: "widget_action",
            id: static_action.to_owned(),
        });
    };
    let (cmd, sample_arg) = match rest.split_once(':') {
        Some((cmd, arg)) => (cmd, Some(arg)),
        None => (rest, None),
    };
    if cmd.is_empty()
        || cmd.contains('@')
        || sample_arg.is_some_and(|arg| arg.is_empty() || arg.contains(':') || arg.contains('@'))
    {
        return Err(DialogBuildError::ReservedIdCharacter {
            kind: "widget_action",
            id: static_action.to_owned(),
        });
    }
    if !seen_cmds.insert(cmd) {
        return Err(DialogBuildError::DuplicateWidgetActionId {
            window: window_id.to_owned(),
            widget: widget_id.to_owned(),
            action: cmd.to_owned(),
        });
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum IdentifierKind {
    Strict,
    Widget,
}

fn validate_identifier(
    kind: &'static str,
    id: &str,
    mode: IdentifierKind,
) -> Result<(), DialogBuildError> {
    let invalid = match mode {
        IdentifierKind::Strict => {
            id.is_empty() || id.contains(':') || id.contains('.') || id.contains('@')
        }
        IdentifierKind::Widget => id.is_empty() || id.contains(':') || id.contains('@'),
    };
    if invalid {
        return Err(DialogBuildError::ReservedIdCharacter {
            kind,
            id: id.to_owned(),
        });
    }
    Ok(())
}

fn validate_static_budget(
    dialog_id: &str,
    window_id: &str,
    action_id: &str,
) -> Result<(), DialogBuildError> {
    let sample = static_budget_callback_data(dialog_id, window_id, action_id);
    let bytes = sample.len();
    if bytes > TELEGRAM_MAX_CALLBACK_DATA_BYTES {
        return Err(DialogBuildError::CallbackDataTooLong {
            window: window_id.to_owned(),
            action: action_id.to_owned(),
            bytes,
        });
    }
    Ok(())
}

fn namespaced_id(prefix: &str, id: &str) -> String {
    format!("{prefix}{SUB_SEPARATOR}{id}")
}

struct CachedDialogState<S> {
    raw: String,
    value: Arc<S>,
}

impl<S> Clone for CachedDialogState<S> {
    fn clone(&self) -> Self {
        Self {
            raw: self.raw.clone(),
            value: Arc::clone(&self.value),
        }
    }
}

fn encode_and_cache_state<S, A, D>(
    encode: &EncodeStateFn<S>,
    ctx: &DialogCtx<A, D>,
    state: S,
) -> String
where
    S: Send + Sync + 'static,
{
    let raw = (encode)(&state);
    ctx.scope.insert(CachedDialogState {
        raw: raw.clone(),
        value: Arc::new(state),
    });
    raw
}

fn erase_window<State, A, D, E>(
    window: Window<State, A, D, E>,
    encode: &EncodeStateFn<State>,
    decode: &DecodeOrInitFn<State, A, D>,
    decode_pure: &DecodeStateFn<State>,
    on_sub_result: BTreeMap<String, ErasedSubResultFn<A, D, E>>,
) -> ErasedWindow<A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let decode_r = Arc::clone(decode);
    let lr = Arc::clone(&window.load_and_render);
    let load_and_render: ErasedLoadAndRenderFn<A, D, E> = Arc::new(move |raw, ctx, rctx| {
        let lr = Arc::clone(&lr);
        if let Some(cached) = ctx.scope.get::<CachedDialogState<State>>()
            && cached.raw == raw
        {
            return Box::pin(async move { (lr)(cached.value.as_ref(), ctx, rctx).await });
        }
        let state = (decode_r)(ctx, raw);
        Box::pin(async move { (lr)(&state, ctx, rctx).await })
    });

    let decode_a = Arc::clone(decode);
    let encode_a = Arc::clone(encode);
    let act_fn = Arc::clone(&window.on_action);
    let click_handlers = Arc::new(window.action_handlers);
    let on_action: ErasedActionFn<A, D, E> = Arc::new(move |raw, event, ctx| {
        let selected = click_handlers
            .get(&event.action_id)
            .cloned()
            .unwrap_or_else(|| Arc::clone(&act_fn));
        let encode_a = Arc::clone(&encode_a);
        let state = (decode_a)(ctx, &raw);
        Box::pin(async move {
            let res = (selected)(state, event, ctx).await?;
            Ok(res.map_state(|s| encode_and_cache_state(&encode_a, ctx, s)))
        })
    });

    let on_text: Option<ErasedTextFn<A, D, E>> = window.on_text.map(|txt_fn| {
        let decode_t = Arc::clone(decode);
        let encode_t = Arc::clone(encode);
        let erased: ErasedTextFn<A, D, E> = Arc::new(move |raw, text, ctx| {
            let txt_fn = Arc::clone(&txt_fn);
            let encode_t = Arc::clone(&encode_t);
            let state = (decode_t)(ctx, &raw);
            Box::pin(async move {
                let res = (txt_fn)(state, text, ctx).await?;
                Ok(res.map_state(|s| encode_and_cache_state(&encode_t, ctx, s)))
            })
        });
        erased
    });

    let on_message: Option<ErasedMessageFn<A, D, E>> = window.on_message.map(|msg_fn| {
        let decode_m = Arc::clone(decode);
        let encode_m = Arc::clone(encode);
        let erased: ErasedMessageFn<A, D, E> = Arc::new(move |raw, input, ctx| {
            let msg_fn = Arc::clone(&msg_fn);
            let encode_m = Arc::clone(&encode_m);
            let state = (decode_m)(ctx, &raw);
            Box::pin(async move {
                let res = (msg_fn)(state, input, ctx).await?;
                Ok(res.map_state(|s| (encode_m)(&s)))
            })
        });
        erased
    });

    let widgets = window
        .widgets
        .into_iter()
        .map(|w| erase_widget(w, encode, decode, decode_pure))
        .collect();

    ErasedWindow {
        id: window.id,
        load_and_render,
        on_action,
        on_text,
        on_message,
        widgets,
        on_sub_result,
        show_mode: window.show_mode,
    }
}

fn erase_widget<State, A, D, E>(
    widget: KeyboardWidget<State, A, D, E>,
    encode: &EncodeStateFn<State>,
    decode: &DecodeOrInitFn<State, A, D>,
    decode_pure: &DecodeStateFn<State>,
) -> KeyboardWidget<String, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let render_fn = Arc::clone(&widget.render);
    let render_ctx_fn = widget.render_with_ctx;
    let event_fn = Arc::clone(&widget.on_event);
    let decode_r = Arc::clone(decode_pure);
    let decode_rc = Arc::clone(decode);
    let decode_e = Arc::clone(decode);
    let encode_e = Arc::clone(encode);

    let erased_render_with_ctx: Option<WidgetCtxRenderFn<String, A, D>> =
        render_ctx_fn.map(|ctx_fn| {
            let erased: WidgetCtxRenderFn<String, A, D> =
                Arc::new(move |wctx: &WidgetRenderCtx<'_, String>, ctx| {
                    let state = (decode_rc)(ctx, wctx.state);
                    let typed = WidgetRenderCtx {
                        state: &state,
                        store: wctx.store,
                        labels: wctx.labels,
                        locale: wctx.locale,
                        translator: wctx.translator,
                    };
                    (ctx_fn)(&typed, ctx)
                });
            erased
        });

    KeyboardWidget {
        id: widget.id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, String>| {
            let Some(state) = (decode_r)(wctx.state) else {
                return Vec::new();
            };
            let typed = WidgetRenderCtx {
                state: &state,
                store: wctx.store,
                labels: wctx.labels,
                locale: wctx.locale,
                translator: wctx.translator,
            };
            (render_fn)(&typed)
        }),
        render_with_ctx: erased_render_with_ctx,
        on_event: Arc::new(move |wctx: WidgetEventCtx<'_, String, A, D>, cmd, arg| {
            let event_fn = Arc::clone(&event_fn);
            let encode_e = Arc::clone(&encode_e);
            let state = (decode_e)(wctx.ctx, &wctx.state);
            let typed = WidgetEventCtx {
                state,
                store: wctx.store,
                labels: wctx.labels,
                ctx: wctx.ctx,
                translator: wctx.translator,
            };
            Box::pin(async move {
                match (event_fn)(typed, cmd, arg).await? {
                    WidgetResult::StoreUpdated(store) => Ok(WidgetResult::StoreUpdated(store)),
                    WidgetResult::StateUpdated(state) => {
                        Ok(WidgetResult::StateUpdated((encode_e)(&state)))
                    }
                    WidgetResult::Emit(action) => {
                        Ok(WidgetResult::Emit(action.map_state(|s| (encode_e)(&s))))
                    }
                }
            })
        }),
        goto_targets: widget.goto_targets,
        static_actions: widget.static_actions,
    }
}

fn namespace_action(namespace: &str, action: DialogAction<String>) -> DialogAction<String> {
    match action {
        DialogAction::Goto { window_id, state } => DialogAction::Goto {
            window_id: namespaced_id(namespace, &window_id),
            state,
        },
        DialogAction::StartSub {
            sub_id,
            args,
            state,
        } => DialogAction::StartSub {
            sub_id: namespaced_id(namespace, &sub_id),
            args,
            state,
        },
        DialogAction::Shown { mode, action } => DialogAction::Shown {
            mode,
            action: Box::new(namespace_action(namespace, *action)),
        },
        other => other,
    }
}

fn namespace_window<A, D, E>(
    namespace: &str,
    window: ErasedWindow<A, D, E>,
) -> ErasedWindow<A, D, E>
where
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let ns_a = namespace.to_owned();
    let act_fn = window.on_action;
    let on_action: ErasedActionFn<A, D, E> = Arc::new(move |raw, ev, ctx| {
        let act_fn = Arc::clone(&act_fn);
        let ns = ns_a.clone();
        Box::pin(async move { Ok(namespace_action(&ns, (act_fn)(raw, ev, ctx).await?)) })
    });

    let on_text = window.on_text.map(|txt_fn| {
        let ns_t = namespace.to_owned();
        let mapped: ErasedTextFn<A, D, E> = Arc::new(move |raw, txt, ctx| {
            let txt_fn = Arc::clone(&txt_fn);
            let ns = ns_t.clone();
            Box::pin(async move { Ok(namespace_action(&ns, (txt_fn)(raw, txt, ctx).await?)) })
        });
        mapped
    });

    let on_message = window.on_message.map(|msg_fn| {
        let ns_m = namespace.to_owned();
        let mapped: ErasedMessageFn<A, D, E> = Arc::new(move |raw, inp, ctx| {
            let msg_fn = Arc::clone(&msg_fn);
            let ns = ns_m.clone();
            Box::pin(async move { Ok(namespace_action(&ns, (msg_fn)(raw, inp, ctx).await?)) })
        });
        mapped
    });

    let widgets = window
        .widgets
        .into_iter()
        .map(|w| {
            let ns_w = namespace.to_owned();
            let ev_fn = w.on_event;
            KeyboardWidget {
                id: w.id,
                render: w.render,
                render_with_ctx: w.render_with_ctx,
                on_event: Arc::new(move |wctx, cmd, arg| {
                    let ev_fn = Arc::clone(&ev_fn);
                    let ns = ns_w.clone();
                    Box::pin(async move {
                        match (ev_fn)(wctx, cmd, arg).await? {
                            WidgetResult::StoreUpdated(store) => {
                                Ok(WidgetResult::StoreUpdated(store))
                            }
                            WidgetResult::StateUpdated(state) => {
                                Ok(WidgetResult::StateUpdated(state))
                            }
                            WidgetResult::Emit(act) => {
                                Ok(WidgetResult::Emit(namespace_action(&ns, act)))
                            }
                        }
                    })
                }),
                goto_targets: w
                    .goto_targets
                    .into_iter()
                    .map(|t| namespaced_id(namespace, &t))
                    .collect(),
                static_actions: w.static_actions,
            }
        })
        .collect();

    let on_sub_result = window
        .on_sub_result
        .into_iter()
        .map(|(sub_id, handler)| {
            let ns_s = namespace.to_owned();
            let mapped: ErasedSubResultFn<A, D, E> = Arc::new(move |raw, sub_raw, ctx| {
                let handler = Arc::clone(&handler);
                let ns = ns_s.clone();
                Box::pin(
                    async move { Ok(namespace_action(&ns, (handler)(raw, sub_raw, ctx).await?)) },
                )
            });
            (namespaced_id(namespace, &sub_id), mapped)
        })
        .collect();

    ErasedWindow {
        id: namespaced_id(namespace, &window.id),
        load_and_render: window.load_and_render,
        on_action,
        on_text,
        on_message,
        widgets,
        on_sub_result,
        show_mode: window.show_mode,
    }
}

// ---------------------------------------------------------------------------
// Registry attachment & linked dialog lifecycle helpers
// ---------------------------------------------------------------------------

/// Attach `dialog` to `registry` as a callable dialog (started via [`start`]) and wire
/// its per-dialog callback prefix filter + closed-dialog stale-button orphan handler.
pub fn attach<Store, Clk, State, A, D, E>(
    registry: &mut FlowRegistry<Store, Clk, DialogCtx<A, D>, E>,
    dialog: &Dialog<State, A, D, E>,
) -> Result<(), DialogBuildError>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    attach_with_trigger(registry, dialog, FlowTrigger::CallableOnly)
}

/// Attach `dialog` to `registry` triggered by `command` (a typed `#[derive(BotCommands)]`
/// variant including its aliases, a [`CommandMatcher`](relega_core::router::CommandMatcher),
/// or a plain command name) and wire its callback filter + closed-dialog stale-button
/// orphan handler.
pub fn attach_on_command<Store, Clk, State, A, D, E>(
    registry: &mut FlowRegistry<Store, Clk, DialogCtx<A, D>, E>,
    command: impl CommandTrigger,
    dialog: &Dialog<State, A, D, E>,
) -> Result<(), DialogBuildError>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    attach_with_trigger(
        registry,
        dialog,
        FlowTrigger::commands(command.into_trigger_command_names()),
    )
}

fn attach_with_trigger<Store, Clk, State, A, D, E>(
    registry: &mut FlowRegistry<Store, Clk, DialogCtx<A, D>, E>,
    dialog: &Dialog<State, A, D, E>,
    trigger: FlowTrigger,
) -> Result<(), DialogBuildError>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let flow = Arc::new(dialog.compile()?);
    let flow_name = flow.name().to_owned();
    let initial_encoded = Arc::clone(&dialog.compiled.initial_encoded);
    let labels = Arc::clone(&dialog.compiled.labels);
    let prefix = dialog_callback_prefix(&dialog.compiled.id);
    let prefix_orphan = prefix.clone();

    registry
        .register(flow, trigger, move |ctx| DialogInstanceData {
            state: (initial_encoded)(ctx),
            owner_user_id: ctx.user_id,
            ..DialogInstanceData::default()
        })
        .with_callback_filter(&flow_name, move |data| data.starts_with(&prefix))
        .with_orphan_callback_handler(
            move |data| data.starts_with(&prefix_orphan),
            move |ctx, _cb_id, _data| {
                let labels = Arc::clone(&labels);
                Box::pin(async move {
                    let lbl = (labels)(ctx);
                    let _ = answer_toast(ctx, lbl.stale).await;
                    Ok(())
                })
            },
        );
    Ok(())
}

/// Start (or resume) an attached dialog by `dialog_id`.
///
/// When called from inside another dialog's handler, records the calling dialog ID so
/// the newly opened dialog can later refresh it via [`return_to_caller`], including when
/// `ReentryPolicy::ResumeExisting` resumes an already-active target dialog.
pub async fn start<Store, Clk, A, D, E>(
    registry: &FlowRegistry<Store, Clk, DialogCtx<A, D>, E>,
    ctx: &DialogCtx<A, D>,
    dialog_id: &str,
) -> Result<(), FlowError<E>>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let caller = active_dialog_from_scope(&ctx.scope);
    let flow_name = dialog_flow_name(dialog_id);
    let initial_override: Option<Value> = if caller.is_some() || ctx.user_id.is_some() {
        Some(
            serde_json::to_value(DialogInstanceData {
                caller: caller.clone(),
                owner_user_id: ctx.user_id,
                ..DialogInstanceData::default()
            })
            .unwrap_or(Value::Null),
        )
    } else {
        None
    };
    let _ = registry
        .call_flow(ctx, &ctx.session_key, &flow_name, initial_override)
        .await?;
    if let Some(caller_id) = caller {
        let caller_val = Value::String(caller_id);
        let _ = registry
            .mutate_active_flow(&ctx.session_key, &flow_name, |data| {
                if let Some(obj) = data.as_object_mut() {
                    obj.insert(String::from("caller"), caller_val);
                }
            })
            .await?;
    }
    Ok(())
}

/// Re-render an open dialog (reloading external data) without resetting its form state.
///
/// Returns `Ok(false)` if the dialog is not currently active.
pub async fn refresh<Store, Clk, A, D, E>(
    registry: &FlowRegistry<Store, Clk, DialogCtx<A, D>, E>,
    ctx: &DialogCtx<A, D>,
    dialog_id: &str,
) -> Result<bool, FlowError<E>>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let refreshed = registry
        .refresh_flow(ctx, &ctx.session_key, &dialog_flow_name(dialog_id))
        .await?;
    Ok(refreshed)
}

/// Explicitly cancel any existing instance (removing its old keyboard) and start `dialog_id`
/// from scratch with clean state and widget stores.
pub async fn restart<Store, Clk, A, D, E>(
    registry: &FlowRegistry<Store, Clk, DialogCtx<A, D>, E>,
    ctx: &DialogCtx<A, D>,
    dialog_id: &str,
) -> Result<(), FlowError<E>>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let _ = registry
        .cancel_instance(ctx, &ctx.session_key, &dialog_flow_name(dialog_id), None)
        .await?;
    start(registry, ctx, dialog_id).await
}

/// Read the ID of the dialog that opened the currently handled dialog, if any.
#[must_use]
pub fn caller<A, D>(ctx: &DialogCtx<A, D>) -> Option<String> {
    caller_from_scope(&ctx.scope)
}

/// Re-render the calling dialog when returning from a linked dialog.
///
/// Returns `Ok(true)` if a live caller dialog existed and was refreshed, `Ok(false)` otherwise.
pub async fn return_to_caller<Store, Clk, A, D, E>(
    registry: &FlowRegistry<Store, Clk, DialogCtx<A, D>, E>,
    ctx: &DialogCtx<A, D>,
) -> Result<bool, FlowError<E>>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let Some(caller_id) = caller(ctx) else {
        return Ok(false);
    };
    refresh(registry, ctx, &caller_id).await
}

/// Show a toast notification for the active button click, suppressing the engine's
/// automatic callback answer.
pub async fn toast<A, D>(ctx: &DialogCtx<A, D>, text: impl Into<String>) -> Result<bool, A::Error>
where
    A: DialogApi,
{
    answer_toast(ctx, text).await
}

/// Show a modal alert for the active button click, suppressing the engine's
/// automatic callback answer.
pub async fn alert<A, D>(ctx: &DialogCtx<A, D>, text: impl Into<String>) -> Result<bool, A::Error>
where
    A: DialogApi,
{
    answer_alert(ctx, text).await
}

/// Cancel one active dialog by `dialog_id`, running its cancel hook (removing its inline
/// keyboard) and returning `Ok(true)` if an active instance existed.
pub async fn cancel<Store, Clk, A, D, E>(
    registry: &FlowRegistry<Store, Clk, DialogCtx<A, D>, E>,
    ctx: &DialogCtx<A, D>,
    dialog_id: &str,
) -> Result<bool, FlowError<E>>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    registry
        .cancel_instance(ctx, &ctx.session_key, &dialog_flow_name(dialog_id), None)
        .await
}

/// Cancel every active dialog for `ctx.session_key`, running each dialog's cancel hook
/// (removing live message inline keyboards) and returning the number of cancelled instances.
pub async fn cancel_all<Store, Clk, A, D, E>(
    registry: &FlowRegistry<Store, Clk, DialogCtx<A, D>, E>,
    ctx: &DialogCtx<A, D>,
) -> Result<usize, FlowError<E>>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    registry
        .cancel_user_flows(ctx, &ctx.session_key, None)
        .await
}

/// Re-render every currently active dialog belonging to `ctx.session_key` in place
/// without resetting form state (for example after changing UI locale).
pub async fn refresh_all<Store, Clk, A, D, E>(
    registry: &FlowRegistry<Store, Clk, DialogCtx<A, D>, E>,
    ctx: &DialogCtx<A, D>,
) -> Result<usize, FlowError<E>>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let active = registry
        .engine()
        .store()
        .list_for_session(registry.bot_key(), &ctx.session_key)
        .await?;
    let mut refreshed = 0_usize;
    for (flow_name, _) in active {
        if !flow_name.starts_with(DIALOG_FLOW_PREFIX) {
            continue;
        }
        match registry
            .refresh_flow(ctx, &ctx.session_key, &flow_name)
            .await
        {
            Ok(true) => refreshed += 1,
            Ok(false) | Err(FlowError::UnknownFlow(_)) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(refreshed)
}

// ---------------------------------------------------------------------------
// High-level `DialogApp` / `DialogHandle` / `DialogPlugin` (hides `Arc`, `Store`, `Clk` plumbing)
// ---------------------------------------------------------------------------

/// High-level dialog application builder wiring [`FlowEngine`], [`DynFlowStore`],
/// [`DynClock`], and [`FlowRegistry`] without exposing storage/clock generics or
/// internal `Arc` wrappers to application code.
pub struct DialogApp<A, D, E> {
    registry: FlowRegistry<DynFlowStore, DynClock, DialogCtx<A, D>, E>,
}

impl<A, D, E> DialogApp<A, D, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    /// Create a dialog application backed by any [`KeyValueStore`] and [`Clock`].
    #[must_use]
    pub fn with_kv<B, Clk>(store: B, clock: Clk, bot_key: impl Into<String>) -> Self
    where
        B: KeyValueStore + 'static,
        Clk: Clock + 'static,
    {
        Self::with_store(KvFlowStore::new(store), clock, bot_key)
    }

    /// Create a dialog application backed by an explicit [`FlowStore`] and [`Clock`].
    #[must_use]
    pub fn with_store<Store, Clk>(store: Store, clock: Clk, bot_key: impl Into<String>) -> Self
    where
        Store: FlowStore + 'static,
        Clk: Clock + 'static,
    {
        let engine = Arc::new(FlowEngine::new(
            DynFlowStore::new(store),
            DynClock::new(clock),
        ));
        Self {
            registry: FlowRegistry::new(engine, bot_key),
        }
    }

    /// Register a [`Dialog`] started explicitly via [`DialogHandle::start`] (ideal when
    /// dispatching all slash commands through one `#[derive(BotCommands)]` handler).
    pub fn dialog<State>(
        mut self,
        dialog: &Dialog<State, A, D, E>,
    ) -> Result<Self, DialogBuildError> {
        attach(&mut self.registry, dialog)?;
        Ok(self)
    }

    /// Register a callable-only [`Dialog`] started via [`DialogHandle::start`].
    ///
    /// Alias for [`Self::dialog`].
    pub fn callable<State>(
        self,
        dialog: &Dialog<State, A, D, E>,
    ) -> Result<Self, DialogBuildError> {
        self.dialog(dialog)
    }

    /// Attach a command-triggered [`Dialog`].
    ///
    /// Accepts any [`CommandTrigger`]: a typed `#[derive(BotCommands)]` variant
    /// (automatically matching its aliases), a [`CommandMatcher`](relega_core::router::CommandMatcher),
    /// or a plain command name such as `"register"`.
    pub fn on_command<State>(
        mut self,
        command: impl CommandTrigger,
        dialog: &Dialog<State, A, D, E>,
    ) -> Result<Self, DialogBuildError> {
        attach_on_command(&mut self.registry, command, dialog)?;
        Ok(self)
    }

    /// Register a global slash cancel command (a typed `#[derive(BotCommands)]` variant
    /// including its aliases, a [`CommandMatcher`](relega_core::router::CommandMatcher),
    /// or a plain command name such as `"cancel"`).
    #[must_use]
    pub fn cancel_command(mut self, command: impl CommandTrigger) -> Self {
        for name in command.into_trigger_command_names() {
            self.registry.register_cancel_command(name);
        }
        self
    }

    /// Finalize into a cheaply cloneable [`DialogHandle`].
    #[must_use]
    pub fn build(self) -> DialogHandle<A, D, E> {
        DialogHandle {
            registry: Arc::new(self.registry),
        }
    }
}

/// Cheaply cloneable handle to a compiled set of dialogs (`Arc`, storage, and clock erased
/// internally).
pub struct DialogHandle<A, D, E> {
    registry: Arc<FlowRegistry<DynFlowStore, DynClock, DialogCtx<A, D>, E>>,
}

impl<A, D, E> Clone for DialogHandle<A, D, E> {
    fn clone(&self) -> Self {
        Self {
            registry: Arc::clone(&self.registry),
        }
    }
}

impl<A, D, E> DialogHandle<A, D, E>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    /// Bot namespace key configured on this dialog handle.
    #[must_use]
    pub fn bot_key(&self) -> &str {
        self.registry.bot_key()
    }

    /// Borrow the underlying [`FlowRegistry`].
    #[must_use]
    pub fn registry(&self) -> &FlowRegistry<DynFlowStore, DynClock, DialogCtx<A, D>, E> {
        &self.registry
    }

    /// Start (or resume) an attached dialog by ID.
    pub async fn start(&self, ctx: &DialogCtx<A, D>, dialog_id: &str) -> Result<(), FlowError<E>> {
        start(&self.registry, ctx, dialog_id).await
    }

    /// Start (or resume) an attached dialog identified by its compile-time [`DialogSpec`] type.
    pub async fn start_spec<S: DialogSpec>(
        &self,
        ctx: &DialogCtx<A, D>,
    ) -> Result<(), FlowError<E>> {
        start(&self.registry, ctx, S::ID).await
    }

    /// Re-render one open dialog in place.
    pub async fn refresh(
        &self,
        ctx: &DialogCtx<A, D>,
        dialog_id: &str,
    ) -> Result<bool, FlowError<E>> {
        refresh(&self.registry, ctx, dialog_id).await
    }

    /// Re-render one open dialog identified by its [`DialogSpec`] type in place.
    pub async fn refresh_spec<S: DialogSpec>(
        &self,
        ctx: &DialogCtx<A, D>,
    ) -> Result<bool, FlowError<E>> {
        refresh(&self.registry, ctx, S::ID).await
    }

    /// Re-render every active dialog for `ctx.session_key` in place.
    pub async fn refresh_all(&self, ctx: &DialogCtx<A, D>) -> Result<usize, FlowError<E>> {
        refresh_all(&self.registry, ctx).await
    }

    /// Cancel any existing instance and restart `dialog_id` cleanly.
    pub async fn restart(
        &self,
        ctx: &DialogCtx<A, D>,
        dialog_id: &str,
    ) -> Result<(), FlowError<E>> {
        restart(&self.registry, ctx, dialog_id).await
    }

    /// Cancel any existing instance and restart the dialog identified by [`DialogSpec`] cleanly.
    pub async fn restart_spec<S: DialogSpec>(
        &self,
        ctx: &DialogCtx<A, D>,
    ) -> Result<(), FlowError<E>> {
        restart(&self.registry, ctx, S::ID).await
    }

    /// Cancel one active dialog by ID, clearing its inline keyboard.
    pub async fn cancel(
        &self,
        ctx: &DialogCtx<A, D>,
        dialog_id: &str,
    ) -> Result<bool, FlowError<E>> {
        cancel(&self.registry, ctx, dialog_id).await
    }

    /// Cancel one active dialog identified by [`DialogSpec`], clearing its inline keyboard.
    pub async fn cancel_spec<S: DialogSpec>(
        &self,
        ctx: &DialogCtx<A, D>,
    ) -> Result<bool, FlowError<E>> {
        cancel(&self.registry, ctx, S::ID).await
    }

    /// Cancel every active dialog for `ctx.session_key`, clearing active inline keyboards
    /// and returning the number of cancelled instances.
    pub async fn cancel_all(&self, ctx: &DialogCtx<A, D>) -> Result<usize, FlowError<E>> {
        cancel_all(&self.registry, ctx).await
    }

    /// Wrap this handle as a Telegram [`Plugin`] resolving [`DialogCtx`] asynchronously per update.
    ///
    /// Returning `None` from `make_ctx` passes the update through untouched (`Change::Pass`),
    /// allowing chatless updates to bypass dialogs safely.
    #[must_use]
    pub fn plugin<S, BotDeps, MakeCtx, Fut>(
        &self,
        make_ctx: MakeCtx,
    ) -> DialogPlugin<S, BotDeps, A, D, E, MakeCtx>
    where
        BotDeps: Clone + Send + Sync + 'static,
        MakeCtx: Fn(BotDeps, Update, TurnScope, String, String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<DialogCtx<A, D>>> + Send + 'static,
    {
        DialogPlugin {
            registry: Arc::clone(&self.registry),
            make_ctx: Arc::new(make_ctx),
            bot_username: None,
            command_handler: None,
            command_specs: Vec::new(),
            marker: PhantomData,
        }
    }
}

type DialogCommandDispatchFn<A, D, E> = Arc<
    dyn Fn(
            &Update,
            Option<&str>,
            &DialogCtx<A, D>,
            DialogHandle<A, D, E>,
        ) -> Option<FlowFuture<'static, Result<CommandOutcome, FlowError<E>>>>
        + Send
        + Sync,
>;

/// Telegram [`Plugin`] produced by [`DialogHandle::plugin`] supporting async context construction
/// (for example loading a user's persisted locale from SQLite), typed `#[derive(BotCommands)]`
/// slash-command handling, and graceful chatless bypass.
pub struct DialogPlugin<S, BotDeps, A, D, E, MakeCtx> {
    registry: Arc<FlowRegistry<DynFlowStore, DynClock, DialogCtx<A, D>, E>>,
    make_ctx: Arc<MakeCtx>,
    bot_username: Option<String>,
    command_handler: Option<DialogCommandDispatchFn<A, D, E>>,
    command_specs: Vec<CommandSpec>,
    marker: PhantomData<fn() -> (S, BotDeps)>,
}

impl<S, BotDeps, A, D, E, MakeCtx> DialogPlugin<S, BotDeps, A, D, E, MakeCtx> {
    /// Configure the bot's Telegram username so `/cmd@username` commands are accepted while
    /// `/cmd@other_bot` commands are ignored.
    #[must_use]
    pub fn with_bot_username(mut self, username: impl Into<String>) -> Self {
        self.bot_username = Some(username.into());
        self
    }

    /// Handle typed `#[derive(BotCommands)]` slash commands using the same resolved [`DialogCtx`]
    /// and [`DialogHandle`] before falling through to dialog triggers.
    ///
    /// Returning [`CommandOutcome::Handled`] completes the update; returning
    /// [`CommandOutcome::Pass`] falls through to [`DialogApp`] command triggers and active
    /// dialogs without re-running `make_ctx`. Also registers `C::command_specs()` into
    /// [`Plugin::metadata`] for startup `setMyCommands` discovery.
    #[must_use]
    pub fn on_commands<C, H, Fut>(mut self, handler: H) -> Self
    where
        A: DialogApi + Clone + 'static,
        D: Clone + Send + Sync + 'static,
        E: Send + 'static,
        C: BotCommands,
        H: Fn(C, DialogCtx<A, D>, DialogHandle<A, D, E>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<CommandOutcome, FlowError<E>>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.command_specs = C::command_specs();
        self.command_handler = Some(Arc::new(move |update, bot_username, ctx, dialogs| {
            let Ok(cmd) = C::parse_update(update, bot_username)? else {
                return None;
            };
            let handler = Arc::clone(&handler);
            let owned_ctx = ctx.clone();
            Some(Box::pin(
                async move { (handler)(cmd, owned_ctx, dialogs).await },
            ))
        }));
        self
    }

    /// Like [`Self::on_commands`], additionally invoking `on_error` when a matched command
    /// carries missing, invalid, or extraneous arguments ([`CommandArgsError`]).
    #[must_use]
    pub fn on_commands_with_error<C, H, Fut, ErrH, ErrFut>(
        mut self,
        handler: H,
        on_error: ErrH,
    ) -> Self
    where
        A: DialogApi + Clone + 'static,
        D: Clone + Send + Sync + 'static,
        E: Send + 'static,
        C: BotCommands,
        H: Fn(C, DialogCtx<A, D>, DialogHandle<A, D, E>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<CommandOutcome, FlowError<E>>> + Send + 'static,
        ErrH: Fn(CommandArgsError, DialogCtx<A, D>, DialogHandle<A, D, E>) -> ErrFut
            + Send
            + Sync
            + 'static,
        ErrFut: Future<Output = Result<CommandOutcome, FlowError<E>>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        let on_error = Arc::new(on_error);
        self.command_specs = C::command_specs();
        self.command_handler =
            Some(Arc::new(
                move |update, bot_username, ctx, dialogs| match C::parse_update(
                    update,
                    bot_username,
                )? {
                    Ok(cmd) => {
                        let handler = Arc::clone(&handler);
                        let owned_ctx = ctx.clone();
                        Some(Box::pin(
                            async move { (handler)(cmd, owned_ctx, dialogs).await },
                        ))
                    }
                    Err(err) => {
                        let on_error = Arc::clone(&on_error);
                        let owned_ctx = ctx.clone();
                        Some(Box::pin(async move {
                            (on_error)(err, owned_ctx, dialogs).await
                        }))
                    }
                },
            ));
        self
    }
}

impl<S, BotDeps, A, D, E, MakeCtx, Fut> Plugin<S, FlowError<E>, BotDeps, Update>
    for DialogPlugin<S, BotDeps, A, D, E, MakeCtx>
where
    S: Sync + 'static,
    BotDeps: Clone + Send + Sync + 'static,
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    MakeCtx: Fn(BotDeps, Update, TurnScope, String, String) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Option<DialogCtx<A, D>>> + Send + 'static,
{
    fn metadata(&self) -> PluginMeta {
        let mut meta = PluginMeta::for_kinds([UpdateKind::Message, UpdateKind::CallbackQuery]);
        for spec in &self.command_specs {
            meta = meta.with_command(spec.clone());
        }
        meta
    }

    async fn handle(
        &self,
        ctx: BotContext<'_, S, BotDeps, Update>,
    ) -> Result<Change<S>, FlowError<E>> {
        let Ok(view) = UpdateView::parse(ctx.update) else {
            return Ok(Change::Pass);
        };
        let session_key = canonical_session_key(&view.session_key());
        let Some(input) = WaitInput::from_update_for_bot(ctx.update, self.bot_username.as_deref())
        else {
            return Ok(Change::Pass);
        };
        let delivery_id = format!("tg:{}:{}", self.registry.bot_key(), view.update_id());
        let bot_key = self.registry.bot_key().to_owned();
        let wait_handle = ctx.wait();
        let make_guard = move || wait_handle.enter_persistent_step();
        let guard: &StepGuardFactory<'_> = &make_guard;

        let Some(dialog_ctx) = (self.make_ctx)(
            ctx.deps.clone(),
            ctx.update.clone(),
            ctx.scope().clone(),
            bot_key,
            session_key.clone(),
        )
        .await
        else {
            return Ok(Change::Pass);
        };

        if let Some(cmd_handler) = &self.command_handler
            && let Some(fut) = (cmd_handler)(
                ctx.update,
                self.bot_username.as_deref(),
                &dialog_ctx,
                DialogHandle {
                    registry: Arc::clone(&self.registry),
                },
            )
        {
            match fut.await? {
                CommandOutcome::Handled => return Ok(Change::Handled),
                CommandOutcome::Pass => {}
            }
        }

        let outcome = self
            .registry
            .dispatch_input_with_guard(&dialog_ctx, &session_key, delivery_id, input, Some(guard))
            .await?;
        match outcome {
            DispatchOutcome::Ignored => Ok(Change::Pass),
            DispatchOutcome::Consumed { .. }
            | DispatchOutcome::Cancelled { .. }
            | DispatchOutcome::OrphanCallbackHandled => Ok(Change::Handled),
        }
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<DialogHandle<DynClient, (), String>>();
};
