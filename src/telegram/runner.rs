//! High-level polling runner facade and per-route `ChatAction` ergonomic helpers.
//!
//! Wraps [`relega_tokio::Registry`], [`relega_tokio::Polling`], and graceful signal
//! handling (`Ctrl+C` / `SIGTERM`) into a concise builder while preserving direct
//! access to the lower-level runtime primitives when needed.

use ::core::error::Error;
use ::core::fmt;
use ::core::future::Future;
use ::core::marker::PhantomData;
use alloc::boxed::Box;
#[cfg(feature = "reqwest")]
use alloc::string::String;
#[cfg(feature = "reqwest")]
use std::env;

#[cfg(feature = "reqwest")]
use relega_core::bot::Provides;
use relega_core::bot::{Bot, Plugin, Program};
use relega_core::metadata::CommandSyncConfig;
use relega_core::session::{SessionKey, by_chat, by_chat_and_sender};
use relega_telegram_client::chat_action::ChatAction;
use relega_telegram_client::middleware::{ClientDefaults, HasCallbackAnswerTracker};
use relega_telegram_client::requests::{
    AnswerCallbackQuery, DeleteMyCommands, DeleteWebhook, GetMe, GetUpdates, GetWebhookInfo,
    SetMyCommands,
};
use relega_telegram_client::{Client, ClientError, Execute, Transport};
#[cfg(feature = "reqwest")]
use relega_telegram_reqwest::{ReqwestTransport, Telegram, telegram};
use relega_telegram_types::model::{BotFullInfo, Update};
use relega_tokio::{Polling, Registry, Running, WithChatAction};

use super::ctx::{BotError, DefaultClient};
use super::reply::AutoCallbackAnswerPlugin;

/// Extension methods attaching a repeating [`ChatAction`] directly to any route handler
/// using the default client (`Telegram`).
///
/// For mock or custom client types, use [`relega_tokio::HandlerChatActionExt`]
/// (`handler.with_typing_on::<MockClient>()`).
pub trait HandlerActionExt: Sized {
    /// Keep `"typing"` active while this route handler runs (default 4-second repeat).
    #[must_use]
    fn with_typing(self) -> WithChatAction<Self, DefaultClient> {
        WithChatAction::new(self, ChatAction::Typing)
    }

    /// Keep `action` active while this route handler runs (default 4-second repeat).
    #[must_use]
    fn with_chat_action(self, action: ChatAction) -> WithChatAction<Self, DefaultClient> {
        WithChatAction::new(self, action)
    }
}

impl<H: Sized> HandlerActionExt for H {}

/// Session-key routing mode for [`PollingApp`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionScope {
    /// Isolate sessions per `(chat_id, sender_id)` (default).
    #[default]
    ByChatAndSender,
    /// Share one session per `chat_id` across all participants.
    ByChat,
}

type StartHook = Box<dyn FnOnce(&BotFullInfo) + Send + 'static>;

/// Ergonomic single-bot long-polling builder over [`Registry`] and [`Polling`].
///
/// Start a stateless echo bot in a few lines:
///
/// ```rust,ignore
/// use relega::telegram::prelude::*;
///
/// async fn echo(Text(body): Text, ctx: Ctx) -> BotResult {
///     ctx.answer(body).await?;
///     Ok(Change::Handled)
/// }
///
/// #[tokio::main]
/// async fn main() -> Result<(), BotError> {
///     let router = Router::new().on(text, echo);
///     polling_from_env(router)?.run().await
/// }
/// ```
#[must_use = "call `.run().await` or `.run_until(...).await` to start polling"]
pub struct PollingApp<P, S, Init, E, T> {
    client: Client<T>,
    plugin: P,
    init_session: Init,
    defaults: Option<ClientDefaults>,
    command_sync: Option<CommandSyncConfig>,
    auto_answer_callbacks: bool,
    drop_pending: bool,
    session_scope: SessionScope,
    on_start: Option<StartHook>,
    _marker: PhantomData<fn(S) -> E>,
}

impl<P, S, Init, E, T> fmt::Debug for PollingApp<P, S, Init, E, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PollingApp")
            .field("has_defaults", &self.defaults.is_some())
            .field("has_command_sync", &self.command_sync.is_some())
            .field("auto_answer_callbacks", &self.auto_answer_callbacks)
            .field("drop_pending", &self.drop_pending)
            .field("session_scope", &self.session_scope)
            .finish_non_exhaustive()
    }
}

impl<P, S, Init, E, T> PollingApp<P, S, Init, E, T> {
    /// Create a [`PollingApp`] from an explicit [`Client<T>`], plugin/router, and session factory.
    pub fn from_client(client: Client<T>, plugin: P, init_session: Init) -> Self {
        Self {
            client: client.with_callback_answer_tracking(),
            plugin,
            init_session,
            defaults: None,
            command_sync: None,
            auto_answer_callbacks: false,
            drop_pending: false,
            session_scope: SessionScope::ByChatAndSender,
            on_start: None,
            _marker: PhantomData,
        }
    }

    /// Apply client-wide [`ClientDefaults`] (`parse_mode`, `disable_notification`, etc.)
    /// before starting the bot.
    pub fn defaults(mut self, defaults: ClientDefaults) -> Self {
        self.defaults = Some(defaults);
        self
    }

    /// Automatically publish discovered `#[derive(BotCommands)]` descriptions via `setMyCommands`
    /// on startup using the default [`CommandSyncConfig`].
    pub fn sync_commands(mut self) -> Self {
        self.command_sync = Some(CommandSyncConfig::new());
        self
    }

    /// Publish bot commands on startup using an explicit [`CommandSyncConfig`].
    pub fn sync_commands_with(mut self, config: CommandSyncConfig) -> Self {
        self.command_sync = Some(config);
        self
    }

    /// Automatically answer handled `callback_query` updates if the handler did not answer
    /// them explicitly (neither via `ctx.answer_toast` nor via direct `AnswerCallbackQuery`).
    pub const fn auto_answer_callbacks(mut self) -> Self {
        self.auto_answer_callbacks = true;
        self
    }

    /// Discard pending Telegram updates when deleting any existing webhook on startup.
    pub const fn drop_pending_updates(mut self, drop_pending: bool) -> Self {
        self.drop_pending = drop_pending;
        self
    }

    /// Share one session per chat instead of isolating `(chat_id, sender_id)` in groups.
    pub const fn by_chat(mut self) -> Self {
        self.session_scope = SessionScope::ByChat;
        self
    }

    /// Select the session isolation scope explicitly.
    pub const fn session_scope(mut self, scope: SessionScope) -> Self {
        self.session_scope = scope;
        self
    }

    /// Register a callback invoked once startup (`getMe`, `deleteWebhook`, optional command sync)
    /// succeeds.
    pub fn on_start(mut self, hook: impl FnOnce(&BotFullInfo) + Send + 'static) -> Self {
        self.on_start = Some(Box::new(hook));
        self
    }
}

impl<P, S, Init, E, T> PollingApp<P, S, Init, E, T>
where
    T: Transport + Clone + Send + Sync + 'static,
    S: Send + Sync + 'static,
    Init: Fn() -> S + Send + Sync + 'static,
    E: Send + 'static,
    P: Plugin<S, E, Client<T>, Update> + 'static,
{
    /// Start polling and run until `shutdown` resolves, then drain in-flight actor turns cleanly.
    ///
    /// # Errors
    /// Returns any registry startup or terminal polling error boxed as [`BotError`].
    pub async fn run_until(
        self,
        shutdown: impl Future<Output = ()> + Send,
    ) -> Result<(), BotError> {
        let mut api = self.client;
        if let Some(defaults) = self.defaults {
            api = api.with_defaults(defaults);
        }
        if self.auto_answer_callbacks {
            let program = Bot::new(api.clone()).plugin(AutoCallbackAnswerPlugin::new(self.plugin));
            run_program_until(
                api,
                program,
                self.init_session,
                self.command_sync,
                self.drop_pending,
                self.session_scope,
                self.on_start,
                shutdown,
            )
            .await
        } else {
            let program = Bot::new(api.clone()).plugin(self.plugin);
            run_program_until(
                api,
                program,
                self.init_session,
                self.command_sync,
                self.drop_pending,
                self.session_scope,
                self.on_start,
                shutdown,
            )
            .await
        }
    }

    /// Start polling and run until `Ctrl+C` (or `SIGTERM` on Unix), then drain gracefully.
    ///
    /// # Errors
    /// Returns any registry startup or terminal polling error boxed as [`BotError`].
    pub async fn run(self) -> Result<(), BotError> {
        let mut api = self.client;
        if let Some(defaults) = self.defaults {
            api = api.with_defaults(defaults);
        }
        if self.auto_answer_callbacks {
            let program = Bot::new(api.clone()).plugin(AutoCallbackAnswerPlugin::new(self.plugin));
            run_program_shutdown(
                api,
                program,
                self.init_session,
                self.command_sync,
                self.drop_pending,
                self.session_scope,
                self.on_start,
            )
            .await
        } else {
            let program = Bot::new(api.clone()).plugin(self.plugin);
            run_program_shutdown(
                api,
                program,
                self.init_session,
                self.command_sync,
                self.drop_pending,
                self.session_scope,
                self.on_start,
            )
            .await
        }
    }
}

fn session_key_by_chat(update: &Update) -> Option<SessionKey> {
    by_chat(update).map(SessionKey::Chat)
}

fn start_poller<A, Te, P, S, Init, E, D>(
    api: A,
    program: P,
    init_session: Init,
    command_sync: Option<CommandSyncConfig>,
    drop_pending: bool,
    session_scope: SessionScope,
    on_start: Option<StartHook>,
) -> Result<Running<ClientError<Te>>, BotError>
where
    Te: Error + Send + Sync + 'static,
    A: Execute<GetMe, Error = ClientError<Te>>
        + Execute<DeleteWebhook, Error = ClientError<Te>>
        + Execute<GetWebhookInfo, Error = ClientError<Te>>
        + Execute<GetUpdates, Error = ClientError<Te>>
        + Execute<SetMyCommands, Error = ClientError<Te>>
        + Execute<DeleteMyCommands, Error = ClientError<Te>>
        + Execute<AnswerCallbackQuery, Error = ClientError<Te>>
        + HasCallbackAnswerTracker
        + Clone
        + Send
        + Sync
        + 'static,
    P: Program<S, E, D> + 'static,
    S: Send + Sync + 'static,
    Init: Fn() -> S + Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    let key_fn: fn(&Update) -> Option<SessionKey> = match session_scope {
        SessionScope::ByChatAndSender => by_chat_and_sender,
        SessionScope::ByChat => session_key_by_chat,
    };
    let actors = Registry::new(program, init_session)
        .session_key(key_fn)
        .start()?;
    let poller = Polling::new(api, actors).drop_pending_updates(drop_pending);
    let running = match (command_sync, on_start) {
        (Some(cfg), Some(hook)) => poller.sync_commands(cfg).on_start(hook).start()?,
        (Some(cfg), None) => poller.sync_commands(cfg).start()?,
        (None, Some(hook)) => poller.on_start(hook).start()?,
        (None, None) => poller.start()?,
    };
    Ok(running)
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper sharing polling setup between run_until and run"
)]
async fn run_program_until<A, Te, P, S, Init, E, D>(
    api: A,
    program: P,
    init_session: Init,
    command_sync: Option<CommandSyncConfig>,
    drop_pending: bool,
    session_scope: SessionScope,
    on_start: Option<StartHook>,
    shutdown: impl Future<Output = ()> + Send,
) -> Result<(), BotError>
where
    Te: Error + Send + Sync + 'static,
    A: Execute<GetMe, Error = ClientError<Te>>
        + Execute<DeleteWebhook, Error = ClientError<Te>>
        + Execute<GetWebhookInfo, Error = ClientError<Te>>
        + Execute<GetUpdates, Error = ClientError<Te>>
        + Execute<SetMyCommands, Error = ClientError<Te>>
        + Execute<DeleteMyCommands, Error = ClientError<Te>>
        + Execute<AnswerCallbackQuery, Error = ClientError<Te>>
        + HasCallbackAnswerTracker
        + Clone
        + Send
        + Sync
        + 'static,
    P: Program<S, E, D> + 'static,
    S: Send + Sync + 'static,
    Init: Fn() -> S + Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    let running = start_poller(
        api,
        program,
        init_session,
        command_sync,
        drop_pending,
        session_scope,
        on_start,
    )?;
    running.wait_until(shutdown).await?;
    Ok(())
}

async fn run_program_shutdown<A, Te, P, S, Init, E, D>(
    api: A,
    program: P,
    init_session: Init,
    command_sync: Option<CommandSyncConfig>,
    drop_pending: bool,
    session_scope: SessionScope,
    on_start: Option<StartHook>,
) -> Result<(), BotError>
where
    Te: Error + Send + Sync + 'static,
    A: Execute<GetMe, Error = ClientError<Te>>
        + Execute<DeleteWebhook, Error = ClientError<Te>>
        + Execute<GetWebhookInfo, Error = ClientError<Te>>
        + Execute<GetUpdates, Error = ClientError<Te>>
        + Execute<SetMyCommands, Error = ClientError<Te>>
        + Execute<DeleteMyCommands, Error = ClientError<Te>>
        + Execute<AnswerCallbackQuery, Error = ClientError<Te>>
        + HasCallbackAnswerTracker
        + Clone
        + Send
        + Sync
        + 'static,
    P: Program<S, E, D> + 'static,
    S: Send + Sync + 'static,
    Init: Fn() -> S + Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    let running = start_poller(
        api,
        program,
        init_session,
        command_sync,
        drop_pending,
        session_scope,
        on_start,
    )?;
    running.wait_until_shutdown().await?;
    Ok(())
}

/// Run a custom [`Program`] with custom `Deps` and `Session` until `Ctrl+C` / `SIGTERM`.
///
/// # Errors
/// Returns any registry startup or terminal polling error boxed as [`BotError`].
pub async fn run_polling_program<A, Te, P, S, Init, E, D>(
    api: A,
    program: P,
    init_session: Init,
    command_sync: Option<CommandSyncConfig>,
) -> Result<(), BotError>
where
    Te: Error + Send + Sync + 'static,
    A: Execute<GetMe, Error = ClientError<Te>>
        + Execute<DeleteWebhook, Error = ClientError<Te>>
        + Execute<GetWebhookInfo, Error = ClientError<Te>>
        + Execute<GetUpdates, Error = ClientError<Te>>
        + Execute<SetMyCommands, Error = ClientError<Te>>
        + Execute<DeleteMyCommands, Error = ClientError<Te>>
        + Execute<AnswerCallbackQuery, Error = ClientError<Te>>
        + HasCallbackAnswerTracker
        + Clone
        + Send
        + Sync
        + 'static,
    P: Program<S, E, D> + 'static,
    S: Send + Sync + 'static,
    Init: Fn() -> S + Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    run_program_shutdown(
        api,
        program,
        init_session,
        command_sync,
        false,
        SessionScope::ByChatAndSender,
        None,
    )
    .await
}

#[cfg(feature = "reqwest")]
fn unit_session() {}

/// Stateless [`PollingApp`] (`Session = ()`, `Error = BotError`, `Deps = Telegram`)
/// returned by [`polling`] and [`polling_from_env`].
#[cfg(feature = "reqwest")]
pub type StatelessPollingApp<P> = PollingApp<P, (), fn(), BotError, ReqwestTransport>;

/// Stateful [`PollingApp`] (`Error = BotError`, `Deps = Telegram`) returned by
/// [`polling_with_session`] and [`polling_from_env_with_session`].
#[cfg(feature = "reqwest")]
pub type StatefulPollingApp<P, S, Init> = PollingApp<P, S, Init, BotError, ReqwestTransport>;

/// Build a stateless [`PollingApp`] (`Session = ()`, `Error = BotError`, `Deps = Telegram`)
/// for a bot token.
///
/// Fixing the error type to [`BotError`] lets inline closure handlers omit return-type
/// annotations when building a [`Router`](relega_core::router::Router). For a custom
/// handler error type, use [`PollingApp::from_client`].
///
/// # Errors
/// Returns [`BotError`] if `token` is empty or invalid.
#[cfg(feature = "reqwest")]
pub fn polling<P>(token: impl Into<String>, plugin: P) -> Result<StatelessPollingApp<P>, BotError>
where
    P: Plugin<(), BotError, Telegram, Update> + 'static,
{
    let client = telegram(token)?;
    Ok(PollingApp::from_client(
        client,
        plugin,
        unit_session as fn(),
    ))
}

/// Build a stateless [`PollingApp`] reading the bot token from the `BOT_TOKEN` environment variable.
///
/// # Errors
/// Returns [`BotError`] if `BOT_TOKEN` is unset or invalid.
#[cfg(feature = "reqwest")]
pub fn polling_from_env<P>(plugin: P) -> Result<StatelessPollingApp<P>, BotError>
where
    P: Plugin<(), BotError, Telegram, Update> + 'static,
{
    let token = env::var("BOT_TOKEN")?;
    polling(token, plugin)
}

/// Build a stateful [`PollingApp`] (`Error = BotError`, `Deps = Telegram`) for a bot token and
/// session initializer.
///
/// For a custom handler error type, use [`PollingApp::from_client`].
///
/// # Errors
/// Returns [`BotError`] if `token` is empty or invalid.
#[cfg(feature = "reqwest")]
pub fn polling_with_session<P, S, Init>(
    token: impl Into<String>,
    plugin: P,
    init_session: Init,
) -> Result<StatefulPollingApp<P, S, Init>, BotError>
where
    S: Send + Sync + 'static,
    Init: Fn() -> S + Send + Sync + 'static,
    P: Plugin<S, BotError, Telegram, Update> + 'static,
{
    let client = telegram(token)?;
    Ok(PollingApp::from_client(client, plugin, init_session))
}

/// Build a stateful [`PollingApp`] reading `BOT_TOKEN` from the environment with a session factory.
///
/// # Errors
/// Returns [`BotError`] if `BOT_TOKEN` is unset or invalid.
#[cfg(feature = "reqwest")]
pub fn polling_from_env_with_session<P, S, Init>(
    plugin: P,
    init_session: Init,
) -> Result<StatefulPollingApp<P, S, Init>, BotError>
where
    S: Send + Sync + 'static,
    Init: Fn() -> S + Send + Sync + 'static,
    P: Plugin<S, BotError, Telegram, Update> + 'static,
{
    let token = env::var("BOT_TOKEN")?;
    polling_with_session(token, plugin, init_session)
}

/// Verify that `PollingApp` requires `Deps: Provides<A>` transitively through `Client<T>`.
#[cfg(feature = "reqwest")]
const _: () = {
    const fn assert_provides<D: Provides<T>, T>() {}
    assert_provides::<Telegram, Telegram>();
};
