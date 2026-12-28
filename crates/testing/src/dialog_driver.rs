//! High-level offline [`DialogDriver`] for testing live-message dialogs end to end.
//!
//! Tracks every rendered message's current and historical keyboard buttons alongside
//! their original `message_id` and `callback_data`, supports pressing by visible label
//! (with duplicate-label disambiguation), action ID, raw payload, or an older message
//! snapshot across both `ShowMode::EditLive` and `ShowMode::AlwaysResend`, and drives
//! real Telegram [`Update`]s through [`Bot`] + [`FlowRegistryPlugin`] + [`ChatActor`]
//! with optional outer middleware/authorization plugins and per-session isolation.

use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use relega_core::bot::{Bot, Change, ChatActor, Context, Outcome, Plugin, Program};
use relega_core::command::CommandTrigger;
use relega_core::scope::TurnScope;
use relega_core::session::by_chat;
use relega_core::update::UpdateView;
use relega_flow::dialog::engine::{DialogInstanceData, dialog_flow_name};
use relega_flow::dialog::render::{format_callback_data, parse_callback_data};
use relega_flow::dialog::types::{DialogApi, DialogBuildError, DialogCtx};
use relega_flow::dialog::widget::parse_widget_event;
use relega_flow::dialog::{Dialog, attach_on_command, refresh, restart, start};
use relega_flow::{
    FlowEngine, FlowError, FlowFuture, FlowRegistry, FlowRegistryPlugin, FlowStore, KvFlowStore,
    canonical_session_key,
};
use relega_storage::{Clock, ManualClock, MemoryStore};
use relega_telegram_client::Client;
use relega_telegram_types::model::{MaybeInaccessibleMessage, Update};
use relega_telegram_types::target::ChatTarget;
use serde_json::Value;

use crate::conversation::{
    ButtonHandle, extract_inline_buttons_from_body, is_keyboard_bearing_method,
};
use crate::factory::{self, Factory};
use crate::mock::{Call, Calls, Mock, interactive_client};
use crate::render::calls_transcript;

/// Create a recording interactive mock client supporting all dialog text, media, edit,
/// delete, and callback Bot API methods.
///
/// Semantic alias for [`interactive_client`] for text-dialog tests.
#[must_use]
pub fn text_client() -> (Client<Mock>, Calls) {
    interactive_client()
}

/// Create a recording interactive mock client supporting all dialog media, text, edit,
/// delete, and callback Bot API methods.
///
/// Semantic alias for [`interactive_client`] for media-dialog tests.
#[must_use]
pub fn media_client() -> (Client<Mock>, Calls) {
    interactive_client()
}

/// Captured button on a rendered message keyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedButton {
    /// Visible button label.
    pub label: String,
    /// Raw Telegram `callback_data` encoded on the button.
    pub callback_data: String,
}

/// Dependencies exposed to outer plugins installed on a [`DialogDriver`] via
/// [`DialogDriver::with_plugin`].
#[derive(Clone, Debug)]
pub struct DriverDeps<A, D> {
    /// Bot API client configured on the driver.
    pub api: A,
    /// Application dependencies configured on the driver.
    pub deps: D,
    /// Active locale configured on the driver for the current turn.
    pub locale: String,
}

/// Errors returned by [`DialogDriver`] operations, including dialog build/flow failures,
/// missing or ambiguous inline buttons, and persisted state decode failures.
#[derive(Debug)]
#[non_exhaustive]
pub enum DriverError<E> {
    /// Dialog build or attachment failed.
    Build(DialogBuildError),
    /// Flow engine/registry execution failed.
    Flow(FlowError<E>),
    /// No active live message exists for this driver yet.
    NoLiveMessage {
        /// Dialog identifier.
        dialog_id: String,
    },
    /// No rendered keyboard was recorded for `message_id`.
    NoRecordedKeyboard {
        /// Telegram message ID.
        message_id: i64,
    },
    /// Requested button label was not found on the message keyboard.
    ButtonNotFound {
        /// Requested label.
        label: String,
        /// Target message ID.
        message_id: i64,
        /// Available labels on that message.
        available: Vec<String>,
    },
    /// Multiple buttons share `label`; disambiguate with [`DialogDriver::press_label_nth`]
    /// or [`DialogDriver::press_action`].
    AmbiguousLabel {
        /// Duplicate visible label.
        label: String,
        /// Number of matching buttons.
        count: usize,
        /// Target message ID.
        message_id: i64,
        /// All available labels on that message.
        available: Vec<String>,
    },
    /// Requested action ID (and optional arg) was not found on the message keyboard.
    ActionNotFound {
        /// Action identifier.
        action_id: String,
        /// Optional action argument.
        arg: Option<String>,
        /// Target message ID.
        message_id: i64,
    },
    /// Persisted flow instance failed to decode.
    Decode(String),
}

impl<E: fmt::Display> fmt::Display for DriverError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Build(err) => write!(f, "dialog build error: {err}"),
            Self::Flow(err) => write!(f, "flow execution error: {err}"),
            Self::NoLiveMessage { dialog_id } => {
                write!(f, "dialog `{dialog_id}` has no live message yet")
            }
            Self::NoRecordedKeyboard { message_id } => {
                write!(
                    f,
                    "no rendered keyboard recorded for message_id {message_id}"
                )
            }
            Self::ButtonNotFound {
                label,
                message_id,
                available,
            } => write!(
                f,
                "button `{label}` not found on message {message_id}; available: {available:?}"
            ),
            Self::AmbiguousLabel {
                label,
                count,
                message_id,
                available,
            } => write!(
                f,
                "ambiguous button label `{label}` ({count} matches on message {message_id}); disambiguate with press_label_nth or press_action; available: {available:?}"
            ),
            Self::ActionNotFound {
                action_id,
                arg,
                message_id,
            } => write!(
                f,
                "action `{action_id}` (arg={arg:?}) not found on message {message_id}"
            ),
            Self::Decode(msg) => write!(f, "failed to decode persisted dialog instance: {msg}"),
        }
    }
}

impl<E: StdError + 'static> StdError for DriverError<E> {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Build(err) => Some(err),
            Self::Flow(err) => Some(err),
            _ => None,
        }
    }
}

impl<E> From<DialogBuildError> for DriverError<E> {
    fn from(err: DialogBuildError) -> Self {
        Self::Build(err)
    }
}

impl<E> From<FlowError<E>> for DriverError<E> {
    fn from(err: FlowError<E>) -> Self {
        Self::Flow(err)
    }
}

trait ErasedDriverPlugin<A, D, E>: Send + Sync {
    fn handle<'a>(
        &'a self,
        ctx: Context<'a, (), DriverDeps<A, D>, Update>,
    ) -> FlowFuture<'a, Result<Change<()>, FlowError<E>>>;
}

struct TypedDriverPlugin<P>(P);

impl<A, D, E, P> ErasedDriverPlugin<A, D, E> for TypedDriverPlugin<P>
where
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    P: Plugin<(), FlowError<E>, DriverDeps<A, D>, Update> + 'static,
{
    fn handle<'a>(
        &'a self,
        ctx: Context<'a, (), DriverDeps<A, D>, Update>,
    ) -> FlowFuture<'a, Result<Change<()>, FlowError<E>>> {
        Box::pin(self.0.handle(ctx))
    }
}

struct DriverPluginStack<A, D, E> {
    plugins: Vec<Arc<dyn ErasedDriverPlugin<A, D, E>>>,
}

impl<A, D, E> Plugin<(), FlowError<E>, DriverDeps<A, D>, Update> for DriverPluginStack<A, D, E>
where
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    async fn handle(
        &self,
        ctx: Context<'_, (), DriverDeps<A, D>, Update>,
    ) -> Result<Change<()>, FlowError<E>> {
        let Some((last, prefix)) = self.plugins.split_last() else {
            return Ok(Change::Pass);
        };
        for plugin in prefix {
            let branch = Context::with_scope(ctx.session, ctx.deps, ctx.update, ctx.scope());
            match plugin.handle(branch).await? {
                Change::Pass => {}
                claimed => return Ok(claimed),
            }
        }
        last.handle(ctx).await
    }
}

fn update_has_dialog_chat(update: &Update) -> bool {
    let Ok(view) = UpdateView::parse(update) else {
        return false;
    };
    if let Some(cb) = view.callback_query() {
        return matches!(
            cb.message.as_deref(),
            Some(MaybeInaccessibleMessage::Message(_) | MaybeInaccessibleMessage::Inaccessible(_))
        );
    }
    view.message().is_some()
}

type MakeDialogCtxFn<A, D> =
    fn(&Context<'_, (), DriverDeps<A, D>, Update>, &str, &str) -> DialogCtx<A, D>;

fn build_dialog_ctx<A: Clone, D: Clone>(
    ctx: &Context<'_, (), DriverDeps<A, D>, Update>,
    bot_key: &str,
    session_key: &str,
) -> DialogCtx<A, D> {
    DialogCtx::from_update(
        ctx.deps.api.clone(),
        ctx.deps.deps.clone(),
        ctx.update,
        ctx.scope(),
        ctx.deps.locale.clone(),
        bot_key,
    )
    .unwrap_or_else(|| {
        DialogCtx::background(
            ctx.deps.api.clone(),
            ctx.deps.deps.clone(),
            ChatTarget::new(0),
            ctx.deps.locale.clone(),
            bot_key,
            session_key,
        )
    })
}

type DriverFlowPlugin<Store, Clk, A, D, E> =
    FlowRegistryPlugin<Store, Clk, (), DriverDeps<A, D>, DialogCtx<A, D>, E, MakeDialogCtxFn<A, D>>;

struct ChatScopedFlowPlugin<Store, Clk, A, D, E>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    A: DialogApi + Clone + 'static,
    D: Clone + Send + Sync + 'static,
    E: Send + 'static,
{
    inner: DriverFlowPlugin<Store, Clk, A, D, E>,
}

impl<Store, Clk, A, D, E> Plugin<(), FlowError<E>, DriverDeps<A, D>, Update>
    for ChatScopedFlowPlugin<Store, Clk, A, D, E>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    A: DialogApi + Clone + 'static,
    D: Clone + Send + Sync + 'static,
    E: Send + 'static,
{
    async fn handle(
        &self,
        ctx: Context<'_, (), DriverDeps<A, D>, Update>,
    ) -> Result<Change<()>, FlowError<E>> {
        if !update_has_dialog_chat(ctx.update) {
            return Ok(Change::Pass);
        }
        self.inner.handle(ctx).await
    }
}

trait DriverRunner<E>: Send {
    fn dispatch<'a>(
        &'a mut self,
        session_key: &'a str,
        update: &'a Update,
    ) -> FlowFuture<'a, Result<Outcome, FlowError<E>>>;
}

struct ProgramRunner<S, BotDeps, E, P, Init> {
    program: P,
    init: Init,
    actors: BTreeMap<String, ChatActor<S>>,
    marker: PhantomData<fn() -> (BotDeps, E)>,
}

impl<S, BotDeps, E, P, Init> DriverRunner<E> for ProgramRunner<S, BotDeps, E, P, Init>
where
    S: Send + Sync + 'static,
    BotDeps: Send + Sync + 'static,
    E: Send + 'static,
    P: Program<S, FlowError<E>, BotDeps, Update> + 'static,
    Init: Fn() -> S + Send + Sync + 'static,
{
    fn dispatch<'a>(
        &'a mut self,
        session_key: &'a str,
        update: &'a Update,
    ) -> FlowFuture<'a, Result<Outcome, FlowError<E>>> {
        let actor = self
            .actors
            .entry(session_key.to_owned())
            .or_insert_with(|| ChatActor::new((self.init)()));
        let program = &self.program;
        Box::pin(async move { actor.receive(program, update).await })
    }
}

/// Offline test driver executing a live-message [`Dialog`] through real Telegram
/// [`Update`]s, [`FlowRegistryPlugin`], and [`ChatActor`].
///
/// Records current and historical rendered keyboards per `message_id`, isolates
/// state and live message IDs per `(chat_id, user_id)` session, and supports
/// restart-recovery tests by sharing a persistent [`FlowStore`] across driver instances.
pub struct DialogDriver<
    State,
    A,
    D,
    E,
    Store = KvFlowStore<MemoryStore<ManualClock>>,
    Clk = ManualClock,
> where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    A: DialogApi + Clone + 'static,
    D: Clone + Send + Sync + 'static,
    E: Send + 'static,
{
    dialog: Dialog<State, A, D, E>,
    engine: Arc<FlowEngine<Store, Clk>>,
    registry: Arc<FlowRegistry<Store, Clk, DialogCtx<A, D>, E>>,
    api: A,
    calls: Calls,
    deps: D,
    bot_key: String,
    chat_id: i64,
    user_id: i64,
    locale: String,
    next_update_id: u64,
    last_turn_call_offset: usize,
    current_keyboard_by_message: BTreeMap<i64, Vec<ButtonHandle>>,
    historical_keyboards_by_message: BTreeMap<i64, Vec<Vec<ButtonHandle>>>,
    last_message_by_session: BTreeMap<(i64, String), i64>,
    actors: BTreeMap<String, ChatActor<()>>,
    plugins: Vec<Arc<dyn ErasedDriverPlugin<A, D, E>>>,
    custom_runner: Option<Box<dyn DriverRunner<E>>>,
}

impl<State, A, D, E>
    DialogDriver<State, A, D, E, KvFlowStore<MemoryStore<ManualClock>>, ManualClock>
where
    State: Send + Sync + 'static,
    A: DialogApi + Clone + From<Client<Mock>> + 'static,
    D: Clone + Send + Sync + 'static,
    E: fmt::Debug + Send + 'static,
{
    /// Construct a fresh offline driver backed by [`interactive_client`], [`MemoryStore`], and [`ManualClock`].
    ///
    /// Works directly with both `Dialog<State, Client<Mock>, D, E>` and type-erased
    /// `Dialog<State, DynClient, D, E>`.
    pub fn new(dialog: Dialog<State, A, D, E>, deps: D) -> Result<Self, DriverError<E>> {
        let (client, calls) = interactive_client();
        let clock = ManualClock::new(1_000);
        let store = KvFlowStore::new(MemoryStore::new(clock.clone()));
        Self::with_store_and_client(dialog, deps, A::from(client), calls, store, clock)
    }
}

impl<State, A, D, E, Store, Clk> DialogDriver<State, A, D, E, Store, Clk>
where
    State: Send + Sync + 'static,
    A: DialogApi + Clone + 'static,
    D: Clone + Send + Sync + 'static,
    E: fmt::Debug + Send + 'static,
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
{
    /// Construct a driver backed by caller-provided `api`, `calls`, `store`, and `clock`
    /// (ideal for custom error stubs and restart-recovery tests sharing a persistent `store`).
    pub fn with_store_and_client(
        dialog: Dialog<State, A, D, E>,
        deps: D,
        api: impl Into<A>,
        calls: Calls,
        store: Store,
        clock: Clk,
    ) -> Result<Self, DriverError<E>> {
        let bot_key = String::from("test-bot");
        let engine = Arc::new(FlowEngine::new(store, clock));
        let mut registry = FlowRegistry::new(Arc::clone(&engine), bot_key.clone());
        let command = dialog.id().to_owned();
        attach_on_command(&mut registry, command, &dialog)?;

        let starting_update_id = u64::try_from(calls.len()).unwrap_or(0).saturating_add(1);
        let mut driver = Self {
            dialog,
            engine,
            registry: Arc::new(registry),
            api: api.into(),
            calls,
            deps,
            bot_key,
            chat_id: 1,
            user_id: 1,
            locale: String::from("en"),
            next_update_id: starting_update_id,
            last_turn_call_offset: 0,
            current_keyboard_by_message: BTreeMap::new(),
            historical_keyboards_by_message: BTreeMap::new(),
            last_message_by_session: BTreeMap::new(),
            actors: BTreeMap::new(),
            plugins: Vec::new(),
            custom_runner: None,
        };
        driver.sync_keyboards_from(0, None);
        Ok(driver)
    }

    /// Construct a driver backed by a caller-assembled [`Program`] and shared [`FlowRegistry`]
    /// so full production middleware, authorization guards, and custom session types execute
    /// verbatim through [`ChatActor::receive`].
    pub fn for_program<S, BotDeps, P, Init>(
        dialog: Dialog<State, A, D, E>,
        deps: D,
        api: A,
        calls: Calls,
        registry: Arc<FlowRegistry<Store, Clk, DialogCtx<A, D>, E>>,
        program: P,
        init_session: Init,
    ) -> Self
    where
        S: Send + Sync + 'static,
        BotDeps: Send + Sync + 'static,
        P: Program<S, FlowError<E>, BotDeps, Update> + 'static,
        Init: Fn() -> S + Send + Sync + 'static,
    {
        let engine = Arc::clone(registry.engine());
        let bot_key = registry.bot_key().to_owned();
        let starting_update_id = u64::try_from(calls.len()).unwrap_or(0).saturating_add(1);
        let runner = ProgramRunner {
            program,
            init: init_session,
            actors: BTreeMap::new(),
            marker: PhantomData,
        };
        let mut driver = Self {
            dialog,
            engine,
            registry,
            api,
            calls,
            deps,
            bot_key,
            chat_id: 1,
            user_id: 1,
            locale: String::from("en"),
            next_update_id: starting_update_id,
            last_turn_call_offset: 0,
            current_keyboard_by_message: BTreeMap::new(),
            historical_keyboards_by_message: BTreeMap::new(),
            last_message_by_session: BTreeMap::new(),
            actors: BTreeMap::new(),
            plugins: Vec::new(),
            custom_runner: Some(Box::new(runner)),
        };
        driver.sync_keyboards_from(0, None);
        driver
    }

    /// Register a slash cancel command (a typed `#[derive(BotCommands)]` variant including
    /// its aliases, a [`CommandMatcher`](relega_core::router::CommandMatcher), or a plain
    /// command name such as `"cancel"`) on the driver's [`FlowRegistry`] so
    /// [`Self::send_command`] cancels active dialogs.
    ///
    /// When constructed via [`Self::for_program`], register cancel commands on the
    /// [`FlowRegistry`] before sharing it inside the [`Program`].
    #[must_use]
    pub fn with_cancel_command(mut self, command: impl CommandTrigger) -> Self {
        if let Some(reg) = Arc::get_mut(&mut self.registry) {
            for name in command.into_trigger_command_names() {
                reg.register_cancel_command(name);
            }
        }
        self
    }

    /// Install an outer middleware or authorization [`Plugin`] that runs before
    /// [`FlowRegistryPlugin`] inside the driver's [`Bot`] pipeline.
    ///
    /// Plugins run in registration order; returning a claim (`Change::Handled` or
    /// `Change::Set`) intercepts the update before it reaches the dialog engine.
    #[must_use]
    pub fn with_plugin<P>(mut self, plugin: P) -> Self
    where
        P: Plugin<(), FlowError<E>, DriverDeps<A, D>, Update> + 'static,
    {
        self.plugins.push(Arc::new(TypedDriverPlugin(plugin)));
        self
    }

    /// Set the starting monotonic update ID (useful after restarting with a fresh mock call log).
    #[must_use]
    pub const fn with_starting_update_id(mut self, next_update_id: u64) -> Self {
        self.next_update_id = next_update_id;
        self
    }

    /// Switch the acting Telegram `user_id` for subsequent turns and state queries.
    #[must_use]
    pub const fn as_user(mut self, user_id: i64) -> Self {
        self.user_id = user_id;
        self
    }

    /// Switch the acting Telegram `chat_id` for subsequent turns and state queries.
    #[must_use]
    pub const fn in_chat(mut self, chat_id: i64) -> Self {
        self.chat_id = chat_id;
        self
    }

    /// Switch the active locale string (BCP-47 or application key) passed in [`DialogCtx`].
    #[must_use]
    pub fn with_locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = locale.into();
        self
    }

    /// Mutate the acting user in place.
    pub const fn set_user(&mut self, user_id: i64) {
        self.user_id = user_id;
    }

    /// Mutate the acting chat in place.
    pub const fn set_chat(&mut self, chat_id: i64) {
        self.chat_id = chat_id;
    }

    /// Mutate the active locale in place.
    pub fn set_locale(&mut self, locale: impl Into<String>) {
        self.locale = locale.into();
    }

    /// Borrow the underlying shared [`Calls`] log.
    #[must_use]
    pub const fn calls(&self) -> &Calls {
        &self.calls
    }

    /// Render the full recorded Bot API transcript with canonically sorted JSON bodies
    /// via [`calls_transcript`].
    #[must_use]
    pub fn transcript(&self) -> String {
        calls_transcript(&self.calls.snapshot())
    }

    /// Calls recorded during the most recent driver turn.
    #[must_use]
    pub fn last_turn_calls(&self) -> Vec<Call> {
        self.calls.since(self.last_turn_call_offset)
    }

    /// Return the `text` field from the latest `answerCallbackQuery` call in the most
    /// recent driver turn, if any.
    #[must_use]
    pub fn last_callback_answer_text(&self) -> Option<String> {
        self.last_turn_calls()
            .into_iter()
            .rev()
            .find(|call| call.method == "answerCallbackQuery")
            .and_then(|call| {
                call.body
                    .get("text")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
            })
    }

    /// Canonical session key `(chat_id, user_id)` used by this driver.
    #[must_use]
    pub fn session_key(&self) -> String {
        format!("cs:{}:{}", self.chat_id, self.user_id)
    }

    /// Compiled flow name (`__dialog:<id>`).
    #[must_use]
    pub fn flow_name(&self) -> String {
        dialog_flow_name(self.dialog.id())
    }

    /// Borrow the underlying [`FlowEngine`].
    #[must_use]
    pub const fn engine(&self) -> &Arc<FlowEngine<Store, Clk>> {
        &self.engine
    }

    /// Borrow the underlying [`FlowRegistry`].
    #[must_use]
    pub fn registry(&self) -> &FlowRegistry<Store, Clk, DialogCtx<A, D>, E> {
        &self.registry
    }

    /// Current persisted `instance_id` for the active session, or `None` if no dialog instance is open.
    pub async fn instance_id(&self) -> Result<Option<String>, DriverError<E>> {
        let Some(raw) = self.load_raw_json().await? else {
            return Ok(None);
        };
        Ok(raw
            .get("instance_id")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned))
    }

    /// Current persisted [`DialogInstanceData`] for the active session, or `None` once closed.
    pub async fn instance_data(&self) -> Result<Option<DialogInstanceData>, DriverError<E>> {
        let Some(raw) = self.load_raw_json().await? else {
            return Ok(None);
        };
        let data = serde_json::from_value::<DialogInstanceData>(raw["data"].clone())
            .map_err(|err| DriverError::Decode(err.to_string()))?;
        Ok(Some(data))
    }

    /// Current decoded typed dialog `State` for the active session, or `None` once closed.
    pub async fn state(&self) -> Result<Option<State>, DriverError<E>> {
        let Some(data) = self.instance_data().await? else {
            return Ok(None);
        };
        let ctx = self.make_ctx(false);
        Ok(Some(self.dialog.decode_state(&ctx, &data.state)))
    }

    /// Current persisted step history for the active session (empty when no dialog is open).
    pub async fn history(&self) -> Result<Vec<String>, DriverError<E>> {
        let Some(raw) = self.load_raw_json().await? else {
            return Ok(Vec::new());
        };
        Ok(raw
            .get("history")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect())
    }

    /// Current active window ID (e.g. `"menu"` or `"address.street"`), or `None` once closed.
    pub async fn active_window(&self) -> Result<Option<String>, DriverError<E>> {
        let Some(raw) = self.load_raw_json().await? else {
            return Ok(None);
        };
        Ok(raw
            .get("step")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned))
    }

    /// Active live Telegram `message_id` for the current `(chat_id, session_key)`, or `None`
    /// if no dialog instance is open for this session.
    ///
    /// Never leaks a live message ID belonging to another user or chat.
    pub async fn message_id(&self) -> Result<Option<i64>, DriverError<E>> {
        let Some(data) = self.instance_data().await? else {
            return Ok(None);
        };
        if let Some(live) = data.live_message {
            return Ok(Some(live.message_id));
        }
        Ok(self
            .last_message_by_session
            .get(&(self.chat_id, self.session_key()))
            .copied())
    }

    /// Start (or resume) the dialog directly via [`start`] for the current `(chat_id, user_id)`.
    pub async fn start(&mut self) -> Result<(), DriverError<E>> {
        self.begin_turn();
        let ctx = self.make_ctx(true);
        let owner = (self.chat_id, ctx.session_key.clone());
        start(&self.registry, &ctx, self.dialog.id()).await?;
        self.sync_keyboards_from(self.last_turn_call_offset, Some(&owner));
        Ok(())
    }

    /// Dispatch a real Telegram [`Update`] through the driver's [`Program`] and [`ChatActor`],
    /// honoring outer middleware/guards, [`FlowRegistryPlugin`], and persistent-step wait guards.
    pub async fn dispatch_update(&mut self, update: Update) -> Result<Outcome, DriverError<E>> {
        self.begin_turn();
        let session_key = UpdateView::parse(&update).map_or_else(
            |_| self.session_key(),
            |view| canonical_session_key(&view.session_key()),
        );
        let target_chat_id = by_chat(&update).unwrap_or(self.chat_id);

        let outcome = if let Some(runner) = self.custom_runner.as_mut() {
            runner.dispatch(&session_key, &update).await?
        } else {
            let driver_deps = DriverDeps {
                api: self.api.clone(),
                deps: self.deps.clone(),
                locale: self.locale.clone(),
            };
            let flow_plugin = ChatScopedFlowPlugin {
                inner: FlowRegistryPlugin::new(
                    Arc::clone(&self.registry),
                    build_dialog_ctx as MakeDialogCtxFn<A, D>,
                ),
            };
            let program = Bot::<(), FlowError<E>, DriverDeps<A, D>>::new(driver_deps)
                .plugin(DriverPluginStack {
                    plugins: self.plugins.clone(),
                })
                .plugin(flow_plugin);
            let actor = self
                .actors
                .entry(session_key.clone())
                .or_insert_with(|| ChatActor::new(()));
            actor.receive(&program, &update).await?
        };

        let owner = (target_chat_id, session_key);
        self.sync_keyboards_from(self.last_turn_call_offset, Some(&owner));
        Ok(outcome)
    }

    /// Send a real slash command (for example `"/cancel"` or `"/settings"`) through
    /// [`Update`] / [`UpdateView`] / [`FlowRegistryPlugin`].
    pub async fn send_command(&mut self, command: impl Into<String>) -> Result<(), DriverError<E>> {
        let id = self.next_update_id_i64();
        let update = self.factory().command(id, command);
        let _ = self.dispatch_update(update).await?;
        Ok(())
    }

    /// Start (or resume) the dialog by dispatching `/command` through the driver pipeline.
    pub async fn start_command(&mut self, command: &str) -> Result<(), DriverError<E>> {
        self.send_command(command).await
    }

    /// Refresh the open dialog in place without resetting state, returning `false` when no
    /// instance is active for the current session.
    pub async fn refresh(&mut self) -> Result<bool, DriverError<E>> {
        self.begin_turn();
        let ctx = self.make_ctx(false);
        let owner = (self.chat_id, ctx.session_key.clone());
        let ok = refresh(&self.registry, &ctx, self.dialog.id()).await?;
        self.sync_keyboards_from(self.last_turn_call_offset, Some(&owner));
        Ok(ok)
    }

    /// Cancel any existing instance for the current session and restart cleanly from scratch.
    pub async fn restart(&mut self) -> Result<(), DriverError<E>> {
        self.begin_turn();
        let ctx = self.make_ctx(true);
        let owner = (self.chat_id, ctx.session_key.clone());
        restart(&self.registry, &ctx, self.dialog.id()).await?;
        self.sync_keyboards_from(self.last_turn_call_offset, Some(&owner));
        Ok(())
    }

    /// Cancel the active dialog instance (removing its inline keyboard).
    pub async fn cancel(&mut self) -> Result<bool, DriverError<E>> {
        self.begin_turn();
        let ctx = self.make_ctx(true);
        let owner = (self.chat_id, ctx.session_key.clone());
        let cancelled = self
            .registry
            .cancel_instance(&ctx, &ctx.session_key, &self.flow_name(), None)
            .await?;
        self.sync_keyboards_from(self.last_turn_call_offset, Some(&owner));
        if cancelled {
            self.last_message_by_session.remove(&owner);
        }
        Ok(cancelled)
    }

    /// Send a user text message to the active dialog through the full update pipeline.
    pub async fn send_text(&mut self, text: impl Into<String>) -> Result<(), DriverError<E>> {
        let id = self.next_update_id_i64();
        let update = self.factory().text(id, text);
        let _ = self.dispatch_update(update).await?;
        Ok(())
    }

    /// Send a user photo message carrying `file_ids` (ordered smallest to largest) to the active dialog.
    pub async fn send_photo(&mut self, file_ids: Vec<String>) -> Result<(), DriverError<E>> {
        let id = self.next_update_id_i64();
        let photos = file_ids.into_iter().map(factory::photo_size).collect();
        let update = self.factory().photo(id, photos);
        let _ = self.dispatch_update(update).await?;
        Ok(())
    }

    /// Press a button by its exact visible `label` on the current live message.
    ///
    /// Fails with [`DriverError::NoLiveMessage`] if no dialog is open,
    /// [`DriverError::AmbiguousLabel`] if two or more buttons share `label`, and
    /// [`DriverError::ButtonNotFound`] if the button is not present on the current keyboard.
    pub async fn press(&mut self, label: &str) -> Result<(), DriverError<E>> {
        let msg_id = self.require_live_message_id().await?;
        let data = self.resolve_label_current(msg_id, label, None)?;
        self.press_data_on_message(msg_id, data).await
    }

    /// Disambiguated label press selecting the zero-based `occurrence` of `label` on the
    /// current live message.
    pub async fn press_label_nth(
        &mut self,
        label: &str,
        occurrence: usize,
    ) -> Result<(), DriverError<E>> {
        let msg_id = self.require_live_message_id().await?;
        let data = self.resolve_label_current(msg_id, label, Some(occurrence))?;
        self.press_data_on_message(msg_id, data).await
    }

    /// Press a button by `(action_id, arg)` on the current live message.
    ///
    /// Parses recorded buttons via [`parse_callback_data`] and [`parse_widget_event`], matching
    /// window actions (`action_id`), navigation tokens (`"n:<token>"`, `"<token>"`, or `"<target>"`),
    /// and widget actions (`"w:<widget>:<cmd>"` or `"<widget>:<cmd>"`) without substring false-matches.
    /// Fails with [`DriverError::ActionNotFound`] if no button matches.
    pub async fn press_action(
        &mut self,
        action_id: &str,
        arg: Option<&str>,
    ) -> Result<(), DriverError<E>> {
        let msg_id = self.require_live_message_id().await?;
        let matched = self
            .current_keyboard_by_message
            .get(&msg_id)
            .and_then(|buttons| {
                buttons
                    .iter()
                    .find(|btn| button_matches_action(&btn.callback_data, action_id, arg))
                    .map(|btn| btn.callback_data.clone())
            });
        match matched {
            Some(data) => self.press_data_on_message(msg_id, data).await,
            None => Err(DriverError::ActionNotFound {
                action_id: action_id.to_owned(),
                arg: arg.map(ToOwned::to_owned),
                message_id: msg_id,
            }),
        }
    }

    /// Press a button by exact visible `label` as it was rendered on `message_id`.
    ///
    /// Searches the latest keyboard rendered on `message_id` first, then falls back to earlier
    /// keyboards rendered on that same `message_id` (supporting stale-button tests under
    /// `ShowMode::EditLive` as well as `ShowMode::AlwaysResend`).
    pub async fn press_on_message(
        &mut self,
        message_id: i64,
        label: &str,
    ) -> Result<(), DriverError<E>> {
        let data = self.resolve_label_with_history(message_id, label)?;
        self.press_data_on_message(message_id, data).await
    }

    /// Capture a button handle `(message_id, callback_data)` from the current live message so
    /// it can be replayed later after an in-place edit, message replacement, or user switch.
    pub async fn capture_button(&self, label: &str) -> Result<ButtonHandle, DriverError<E>> {
        let msg_id = self.require_live_message_id().await?;
        let data = self.resolve_label_current(msg_id, label, None)?;
        Ok(ButtonHandle {
            label: label.to_owned(),
            chat_id: self.chat_id,
            message_id: msg_id,
            callback_data: data,
        })
    }

    /// Replay a captured [`ButtonHandle`] with a fresh callback query ID under the driver's
    /// current `(chat_id, user_id)` context.
    pub async fn press_handle(&mut self, handle: &ButtonHandle) -> Result<(), DriverError<E>> {
        self.press_data_on_message(handle.message_id, handle.callback_data.clone())
            .await
    }

    /// Deliver a raw `callback_data` payload targeting the current live message (or `0` if closed).
    pub async fn press_data(&mut self, data: impl Into<String>) -> Result<(), DriverError<E>> {
        let msg_id = self.message_id().await?.unwrap_or(0);
        self.press_data_on_message(msg_id, data).await
    }

    /// Deliver a raw `callback_data` payload originating from a specific `message_id`.
    pub async fn press_data_on_message(
        &mut self,
        message_id: i64,
        data: impl Into<String>,
    ) -> Result<(), DriverError<E>> {
        let id = self.next_update_id_i64();
        let update = self.factory().callback_on_message(id, message_id, data);
        let _ = self.dispatch_update(update).await?;
        Ok(())
    }

    /// Build a callback payload for `(window_id, revision, action_id, arg)` belonging to this dialog.
    #[must_use]
    pub fn encode_callback(
        &self,
        window_id: &str,
        revision: u64,
        action_id: &str,
        arg: Option<&str>,
    ) -> String {
        format_callback_data(self.dialog.id(), window_id, revision, action_id, arg)
    }

    /// Assert that the previous driver turn was rejected as stale: exactly one
    /// `answerCallbackQuery` with non-empty `text`, and zero message sends, edits, or deletions.
    #[track_caller]
    pub fn expect_stale(&self) {
        let calls = self.last_turn_calls();
        let answers: Vec<&Call> = calls
            .iter()
            .filter(|c| c.method == "answerCallbackQuery")
            .collect();
        let edits_or_sends: Vec<&Call> = calls
            .iter()
            .filter(|c| is_keyboard_bearing_method(c.method) || c.method == "deleteMessage")
            .collect();
        assert!(
            edits_or_sends.is_empty(),
            "expected stale rejection without UI mutation, but saw: {edits_or_sends:?}"
        );
        assert_eq!(
            answers.len(),
            1,
            "expected exactly one stale answerCallbackQuery, got: {calls:?}"
        );
        let text = answers[0]
            .body
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("");
        assert!(
            !text.is_empty(),
            "expected non-empty stale toast text in answerCallbackQuery, got: {:?}",
            answers[0]
        );
    }

    async fn require_live_message_id(&self) -> Result<i64, DriverError<E>> {
        self.message_id()
            .await?
            .ok_or_else(|| DriverError::NoLiveMessage {
                dialog_id: self.dialog.id().to_owned(),
            })
    }

    fn resolve_label_current(
        &self,
        message_id: i64,
        label: &str,
        occurrence: Option<usize>,
    ) -> Result<String, DriverError<E>> {
        let Some(buttons) = self.current_keyboard_by_message.get(&message_id) else {
            return Err(DriverError::NoRecordedKeyboard { message_id });
        };
        resolve_label_in_buttons(buttons, message_id, label, occurrence)
    }

    fn resolve_label_with_history(
        &self,
        message_id: i64,
        label: &str,
    ) -> Result<String, DriverError<E>> {
        let mut fallback_available: Option<Vec<String>> = None;
        if let Some(current) = self.current_keyboard_by_message.get(&message_id) {
            match resolve_label_in_buttons(current, message_id, label, None) {
                Ok(data) => return Ok(data),
                Err(err @ DriverError::AmbiguousLabel { .. }) => return Err(err),
                Err(DriverError::ButtonNotFound { available, .. }) => {
                    fallback_available = Some(available);
                }
                Err(other) => return Err(other),
            }
        }
        if let Some(history) = self.historical_keyboards_by_message.get(&message_id) {
            for snapshot in history.iter().rev() {
                match resolve_label_in_buttons(snapshot, message_id, label, None) {
                    Ok(data) => return Ok(data),
                    Err(err @ DriverError::AmbiguousLabel { .. }) => return Err(err),
                    Err(DriverError::ButtonNotFound { available, .. }) => {
                        fallback_available.get_or_insert(available);
                    }
                    Err(other) => return Err(other),
                }
            }
        }
        match fallback_available {
            Some(available) => Err(DriverError::ButtonNotFound {
                label: label.to_owned(),
                message_id,
                available,
            }),
            None => Err(DriverError::NoRecordedKeyboard { message_id }),
        }
    }

    fn begin_turn(&mut self) {
        self.last_turn_call_offset = self.calls.len();
    }

    fn sync_keyboards_from(&mut self, offset: usize, session_owner: Option<&(i64, String)>) {
        for recorded in self.calls.since_with_outcomes(offset) {
            if !recorded.succeeded() {
                continue;
            }
            let call = &recorded.call;
            if call.method == "deleteMessage" {
                if let Some(mid) = call.body.get("message_id").and_then(Value::as_i64) {
                    self.current_keyboard_by_message.remove(&mid);
                    if let Some(owner) = session_owner
                        && self.last_message_by_session.get(owner) == Some(&mid)
                    {
                        self.last_message_by_session.remove(owner);
                    }
                }
                continue;
            }
            if !is_keyboard_bearing_method(call.method) {
                continue;
            }
            let msg_id = recorded
                .response_message_id
                .or_else(|| call.body.get("message_id").and_then(Value::as_i64));
            let Some(mid) = msg_id else {
                continue;
            };
            if let Some(owner) = session_owner {
                self.last_message_by_session.insert(owner.clone(), mid);
            }
            let chat_id = call
                .body
                .get("chat_id")
                .and_then(Value::as_i64)
                .unwrap_or(self.chat_id);
            if let Some(buttons) = extract_inline_buttons_from_body(&call.body, chat_id, mid) {
                self.current_keyboard_by_message
                    .insert(mid, buttons.clone());
                let history = self.historical_keyboards_by_message.entry(mid).or_default();
                if history.last() != Some(&buttons) {
                    history.push(buttons);
                }
            } else {
                self.current_keyboard_by_message.remove(&mid);
            }
        }
    }

    fn factory(&self) -> Factory {
        Factory {
            user_id: self.user_id,
            chat_id: self.chat_id,
            chat_type: if self.chat_id < 0 {
                String::from("supergroup")
            } else {
                String::from("private")
            },
            ..Factory::default()
        }
    }

    fn next_update_id_i64(&mut self) -> i64 {
        let id = self.next_update_id;
        self.next_update_id = self.next_update_id.saturating_add(1);
        i64::try_from(id).unwrap_or(i64::MAX)
    }

    fn make_ctx(&self, incoming_is_user_message: bool) -> DialogCtx<A, D> {
        DialogCtx {
            api: self.api.clone(),
            deps: self.deps.clone(),
            scope: TurnScope::new(),
            target: ChatTarget::new(self.chat_id),
            user_id: Some(self.user_id),
            callback_query_id: None,
            pressed_message_id: None,
            incoming_is_user_message,
            locale: self.locale.clone(),
            bot_key: self.bot_key.clone(),
            session_key: self.session_key(),
        }
    }

    async fn load_raw_json(&self) -> Result<Option<Value>, DriverError<E>> {
        let raw = self
            .engine
            .store()
            .load_raw(&self.bot_key, &self.session_key(), &self.flow_name())
            .await
            .map_err(FlowError::<E>::Store)?;
        let Some(rec) = raw else {
            return Ok(None);
        };
        let value = serde_json::from_slice(&rec.bytes)
            .map_err(|err| DriverError::Decode(err.to_string()))?;
        Ok(Some(value))
    }
}

fn resolve_label_in_buttons<E>(
    buttons: &[ButtonHandle],
    message_id: i64,
    label: &str,
    occurrence: Option<usize>,
) -> Result<String, DriverError<E>> {
    let matches: Vec<&ButtonHandle> = buttons.iter().filter(|b| b.label == label).collect();
    let available: Vec<String> = buttons.iter().map(|b| b.label.clone()).collect();
    match occurrence {
        Some(idx) => matches
            .get(idx)
            .map(|b| b.callback_data.clone())
            .ok_or_else(|| DriverError::ButtonNotFound {
                label: label.to_owned(),
                message_id,
                available,
            }),
        None => match matches.len() {
            0 => Err(DriverError::ButtonNotFound {
                label: label.to_owned(),
                message_id,
                available,
            }),
            1 => Ok(matches[0].callback_data.clone()),
            count => Err(DriverError::AmbiguousLabel {
                label: label.to_owned(),
                count,
                message_id,
                available,
            }),
        },
    }
}

fn button_matches_action(callback_data: &str, action_id: &str, arg: Option<&str>) -> bool {
    let Some(parsed) = parse_callback_data(callback_data) else {
        return false;
    };
    if let Some((widget_id, cmd, widget_arg)) = parse_widget_event(&parsed.event) {
        let full_widget_action = format!("w:{widget_id}:{cmd}");
        let short_widget_action = format!("{widget_id}:{cmd}");
        return (action_id == full_widget_action || action_id == short_widget_action)
            && widget_arg.as_deref() == arg;
    }
    if parsed.event.action_id == "n"
        && let Some(nav_token) = parsed.event.arg.as_deref()
    {
        let full_nav = format!("n:{nav_token}");
        if arg.is_none() && (action_id == full_nav || action_id == nav_token) {
            return true;
        }
        if let Some(target) = nav_token.strip_prefix("to:")
            && arg.is_none()
            && action_id == target
        {
            return true;
        }
    }
    parsed.event.action_id == action_id && parsed.event.arg.as_deref() == arg
}
