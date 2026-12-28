//! Telegram group bot combining personal (`VersionedSessionStore`), per-group,
//! and global (`SharedStore`) counters with persisted `/remind` background jobs
//! (`KvScheduleStore` + `Scheduler`) over one file-backed SQLite store.

use std::collections::BTreeSet;
use std::fmt;
use std::future::{Future, ready};
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use relega_client::Execute;
use relega_client::model::{
    BotCommandScope, BotCommandScopeAllGroupChats, BotCommandScopeAllPrivateChats, Message, Update,
};
use relega_client::requests::SendMessage;
use relega_core::bot::{Bot, Change, Context, Plugin, Program, Provides};
use relega_core::command::{BotCommands as _, CommandArgsError};
use relega_core::metadata::{CommandScopeConfig, CommandSyncConfig};
use relega_core::router::{FromContext, Res, Router, State, Text, bot_commands, text};
use relega_core::session::{SessionKey, by_chat_and_sender};
use relega_macros::BotCommands;
use relega_sqlite::SqliteStore;
use relega_storage::{
    Clock, CodecError, KeyValueStore, KvScheduleStore, Recurrence, ScheduleSpec, SessionCodec,
    SessionError, SessionScope, SharedStore, StorageError, StoreKey, SystemClock,
    VersionedSessionStore,
};
use relega_tokio::{
    BackgroundContextFactory, ContextRetryPolicy, JobError, JobRunner, OwnerDispatchFn,
    ScheduleBackend, ScheduledJob, Scheduler,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// Global `SharedStore` counter name shared across every chat.
pub const GLOBAL_MESSAGES_KEY: &str = "messages";

/// Registered background job handler name for persisted `/remind` deliveries.
pub const REMINDER_HANDLER_NAME: &str = "reminder";

/// Per-user, per-chat session recording how many plain text messages that member sent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupSession {
    /// Count of non-command messages sent by this user in this chat.
    pub sent: u64,
}

/// Versioned session codec (`v1`) supporting transparent migration from legacy unversioned `v0`.
#[derive(Clone, Copy, Debug, Default)]
pub struct GroupSessionCodec;

impl SessionCodec<GroupSession> for GroupSessionCodec {
    const CURRENT_VERSION: u32 = 1;

    fn encode(&self, state: &GroupSession) -> Result<Value, CodecError> {
        serde_json::to_value(state).map_err(|err| CodecError::Encode(err.to_string()))
    }

    fn decode_version(&self, version: u32, raw: Value) -> Result<GroupSession, CodecError> {
        match version {
            0 | 1 => {
                serde_json::from_value(raw).map_err(|err| CodecError::CorruptJson(err.to_string()))
            }
            other => Err(CodecError::UnsupportedFutureVersion {
                found: other,
                max_supported: Self::CURRENT_VERSION,
            }),
        }
    }
}

/// Serialized payload persisted alongside a scheduled `/remind` job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReminderPayload {
    /// Chat receiving the reminder reply.
    pub chat_id: i64,
    /// User who scheduled the reminder.
    pub user_id: i64,
    /// Reminder message body.
    pub text: String,
}

/// Application error returned by group-bot handlers.
#[derive(Debug, Error)]
pub enum GroupBotError<E> {
    /// Telegram client or transport error.
    #[error("telegram send failed: {0}")]
    Client(E),
    /// Key-value or schedule storage error.
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    /// Versioned session load/save/decode error.
    #[error("session error: {0}")]
    Session(#[from] SessionError),
    /// JSON serialization error for reminder payloads.
    #[error("payload encoding failed: {0}")]
    Codec(String),
}

/// Shared services wired into the group bot, backed by one key-value store.
pub struct GroupDeps<A, S, C = SystemClock> {
    /// Telegram API client (`MockClient` in tests, `relega::Telegram` in production).
    pub api: A,
    /// Versioned personal session store (`{chat_id}:{user_id}`).
    pub sessions: VersionedSessionStore<S, GroupSessionCodec>,
    /// Atomic shared store backing per-chat and global counters.
    pub shared: SharedStore<S>,
    /// Persistent schedule store backing `/remind` jobs.
    pub schedules: KvScheduleStore<S, C>,
    /// Clock controlling reminder due timestamps.
    pub clock: C,
}

impl<A: Clone, S: Clone, C: Clone> Clone for GroupDeps<A, S, C> {
    fn clone(&self) -> Self {
        Self {
            api: self.api.clone(),
            sessions: self.sessions.clone(),
            shared: self.shared.clone(),
            schedules: self.schedules.clone(),
            clock: self.clock.clone(),
        }
    }
}

impl<A, S, C> fmt::Debug for GroupDeps<A, S, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupDeps").finish_non_exhaustive()
    }
}

impl<A, S: KeyValueStore + Clone, C: Clock + Clone> GroupDeps<A, S, C> {
    /// Construct shared dependencies over a single `KeyValueStore` (such as [`SqliteStore`]).
    pub fn new(api: A, store: S, clock: C) -> Self {
        let sessions = VersionedSessionStore::new(
            store.clone(),
            SessionScope::new("group-bot", "session"),
            GroupSessionCodec,
        );
        let shared = SharedStore::new(store.clone());
        let schedules = KvScheduleStore::with_clock(store, clock.clone());
        Self {
            api,
            sessions,
            shared,
            schedules,
            clock,
        }
    }
}

impl<A, S, C> Provides<Self> for GroupDeps<A, S, C> {
    fn provide(&self) -> &Self {
        self
    }
}

/// Parse `/remind <minutes> <what>` arguments (positive minutes and non-empty text).
#[must_use]
pub fn parse_reminder_args(args: &str) -> Option<(u64, String)> {
    let trimmed = args.trim();
    let (minutes_raw, text_raw) = trimmed.split_once(char::is_whitespace)?;
    let minutes: u64 = minutes_raw.parse().ok()?;
    if minutes == 0 {
        return None;
    }
    let text = text_raw.trim();
    if text.is_empty() {
        return None;
    }
    Some((minutes, text.to_owned()))
}

/// Parsed arguments for `/remind <minutes> <what>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReminderArgs {
    /// Positive reminder delay in minutes.
    pub minutes: u64,
    /// Non-empty reminder text.
    pub text: String,
}

/// Error returned when `/remind` arguments are missing or invalid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("usage: /remind <minutes> <what>")]
pub struct ParseReminderArgsError;

impl FromStr for ReminderArgs {
    type Err = ParseReminderArgsError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let (minutes, text) = parse_reminder_args(raw).ok_or(ParseReminderArgsError)?;
        Ok(Self { minutes, text })
    }
}

/// Typed slash commands supported by the group bot.
#[derive(BotCommands, Clone, Debug, PartialEq, Eq)]
#[command(crate = relega_core)]
pub enum GroupCommand {
    /// Messages here, and everywhere
    Stats,
    /// Remind me later: `/remind <minutes> <what>`.
    #[command(description = "Remind me later: /remind <minutes> <what>", rest)]
    Remind(ReminderArgs),
}

/// Format the canonical storage key for a `(chat_id, user_id)` session.
#[must_use]
pub fn session_storage_key(key: &SessionKey) -> String {
    match key {
        SessionKey::ChatSender(chat, user) => format!("{chat}:{user}"),
        SessionKey::SenderChat(chat, sender_chat) => format!("{chat}:chat:{sender_chat}"),
        SessionKey::Chat(chat) => format!("chat:{chat}"),
        SessionKey::User(user) => format!("user:{user}"),
        SessionKey::Business {
            connection,
            chat,
            sender,
        } => format!("biz:{connection}:{chat}:{sender:?}"),
        SessionKey::Poll(id) => format!("poll:{id}"),
        SessionKey::Unknown(id) => format!("unknown:{id}"),
        other => format!("other:{other:?}"),
    }
}

struct IncomingMeta {
    message: Option<Message>,
    session_key: Option<String>,
}

impl<A, S, C> FromContext<GroupSession, GroupDeps<A, S, C>, Update> for IncomingMeta
where
    A: Sync,
    S: Sync,
    C: Sync,
{
    fn from_context(
        _ctx: &Context<'_, GroupSession, GroupDeps<A, S, C>, Update>,
        update: &Update,
    ) -> Self {
        let session_key = by_chat_and_sender(update).map(|k| session_storage_key(&k));
        Self {
            message: update.message.as_deref().cloned(),
            session_key,
        }
    }
}

async fn handle_stats<A, S, C>(
    session: GroupSession,
    deps: GroupDeps<A, S, C>,
    meta: IncomingMeta,
) -> Result<Change<GroupSession>, GroupBotError<A::Error>>
where
    A: Execute<SendMessage> + Send + Sync + 'static,
    S: KeyValueStore + Clone + Send + Sync + 'static,
    C: Clock + Clone + Send + Sync + 'static,
{
    let Some(msg) = meta.message else {
        return Ok(Change::Pass);
    };
    let here = deps
        .shared
        .get_or_default::<u64>(&StoreKey::Chat(msg.chat.id))
        .await?;
    let everywhere = deps
        .shared
        .get_or_default::<u64>(&StoreKey::Global(String::from(GLOBAL_MESSAGES_KEY)))
        .await?;
    let body = format!(
        "you: {}\nthis chat: {here}\neverywhere: {everywhere}",
        session.sent
    );
    deps.api
        .execute(SendMessage::in_context(&msg, body))
        .await
        .map_err(GroupBotError::Client)?;
    Ok(Change::Handled)
}

async fn handle_remind<A, S, C>(
    args: ReminderArgs,
    deps: GroupDeps<A, S, C>,
    meta: IncomingMeta,
) -> Result<Change<GroupSession>, GroupBotError<A::Error>>
where
    A: Execute<SendMessage> + Send + Sync + 'static,
    S: KeyValueStore + Clone + Send + Sync + 'static,
    C: Clock + Clone + Send + Sync + 'static,
{
    let Some(msg) = meta.message else {
        return Ok(Change::Pass);
    };
    let user_id = msg.from.as_ref().map_or(msg.chat.id, |u| u.id);
    let key = meta
        .session_key
        .unwrap_or_else(|| format!("{}:{user_id}", msg.chat.id));
    let job_id = format!("reminder:{key}");
    let payload = ReminderPayload {
        chat_id: msg.chat.id,
        user_id,
        text: args.text,
    };
    let bytes =
        serde_json::to_vec(&payload).map_err(|err| GroupBotError::Codec(err.to_string()))?;
    let delay_ms = args.minutes.saturating_mul(60_000);
    let due_at_ms = deps.clock.now_ms().saturating_add(delay_ms);
    let spec = ScheduleSpec::one_shot(job_id, key, REMINDER_HANDLER_NAME, bytes, due_at_ms);
    deps.schedules.upsert_schedule(&spec).await?;
    deps.api
        .execute(SendMessage::in_context(
            &msg,
            format!("ok, in {} min", args.minutes),
        ))
        .await
        .map_err(GroupBotError::Client)?;
    Ok(Change::Handled)
}

async fn handle_command<A, S, C>(
    cmd: GroupCommand,
    State(session): State<GroupSession>,
    Res(deps): Res<GroupDeps<A, S, C>>,
    meta: IncomingMeta,
) -> Result<Change<GroupSession>, GroupBotError<A::Error>>
where
    A: Execute<SendMessage> + Send + Sync + 'static,
    S: KeyValueStore + Clone + Send + Sync + 'static,
    C: Clock + Clone + Send + Sync + 'static,
{
    match cmd {
        GroupCommand::Stats => handle_stats(session, deps, meta).await,
        GroupCommand::Remind(args) => handle_remind(args, deps, meta).await,
    }
}

async fn handle_command_error<A, S, C>(
    err: CommandArgsError,
    Res(deps): Res<GroupDeps<A, S, C>>,
    meta: IncomingMeta,
) -> Result<Change<GroupSession>, GroupBotError<A::Error>>
where
    A: Execute<SendMessage> + Send + Sync + 'static,
    S: KeyValueStore + Clone + Send + Sync + 'static,
    C: Clock + Clone + Send + Sync + 'static,
{
    let Some(msg) = meta.message else {
        return Ok(Change::Pass);
    };
    let reply = match &err {
        CommandArgsError::MissingArgument { command }
        | CommandArgsError::InvalidArgument { command, .. }
        | CommandArgsError::UnexpectedExtraArgs { command, .. }
            if command == "remind" =>
        {
            String::from("usage: /remind <minutes> <what>")
        }
        _ => err.to_string(),
    };
    deps.api
        .execute(SendMessage::in_context(&msg, reply))
        .await
        .map_err(GroupBotError::Client)?;
    Ok(Change::Handled)
}

async fn handle_count_text<A, S, C>(
    session: GroupSession,
    deps: GroupDeps<A, S, C>,
    meta: IncomingMeta,
) -> Result<Change<GroupSession>, GroupBotError<A::Error>>
where
    A: Execute<SendMessage> + Send + Sync + 'static,
    S: KeyValueStore + Clone + Send + Sync + 'static,
    C: Clock + Clone + Send + Sync + 'static,
{
    let Some(msg) = meta.message else {
        return Ok(Change::Pass);
    };
    deps.shared
        .update::<u64>(&StoreKey::Chat(msg.chat.id), None, |n| n.saturating_add(1))
        .await?;
    deps.shared
        .update::<u64>(
            &StoreKey::Global(String::from(GLOBAL_MESSAGES_KEY)),
            None,
            |n| n.saturating_add(1),
        )
        .await?;
    let next = GroupSession {
        sent: session.sent.saturating_add(1),
    };
    if let Some(key) = meta.session_key {
        let mut handle = deps
            .sessions
            .load(&key, None, GroupSession::default)
            .await?;
        handle.apply_change(next.clone(), next.sent);
        deps.sessions.save(&mut handle).await?;
    }
    Ok(Change::Set(next))
}

/// Build the group bot router handling [`GroupCommand`] (`/stats`, `/remind`) and plain text counters.
///
/// `/stats` reads counters without mutating them; non-command text messages
/// atomically increment personal, per-chat, and global counters.
pub fn build_group_router<A, S, C>()
-> impl Plugin<GroupSession, GroupBotError<A::Error>, GroupDeps<A, S, C>, Update>
where
    A: Execute<SendMessage> + Clone + Send + Sync + 'static,
    A::Error: Send + 'static,
    S: KeyValueStore + Clone + Send + Sync + 'static,
    C: Clock + Clone + Send + Sync + 'static,
{
    Router::new()
        .named("group_bot")
        .on_result(
            bot_commands::<GroupCommand>(),
            handle_command,
            handle_command_error,
        )
        .on(
            text,
            |_text: Text,
             State(session): State<GroupSession>,
             Res(deps): Res<GroupDeps<A, S, C>>,
             meta: IncomingMeta| handle_count_text(session, deps, meta),
        )
}

/// Assemble the complete group bot [`Program`] backed by `deps`.
pub fn build_group_bot<A, S, C>(
    deps: GroupDeps<A, S, C>,
) -> impl Program<GroupSession, GroupBotError<A::Error>, GroupDeps<A, S, C>, Update>
where
    A: Execute<SendMessage> + Clone + Send + Sync + 'static,
    A::Error: Send + 'static,
    S: KeyValueStore + Clone + Send + Sync + 'static,
    C: Clock + Clone + Send + Sync + 'static,
{
    Bot::new(deps).plugin(build_group_router())
}

/// Scoped command menu synchronization policy: private chats expose `/remind`
/// and `/stats`, while group chats expose only `/stats`.
#[must_use]
pub fn group_command_sync_config() -> CommandSyncConfig {
    CommandSyncConfig::new().scopes([
        CommandScopeConfig::for_scope(BotCommandScope::AllPrivateChats(
            BotCommandScopeAllPrivateChats::new(),
        ))
        .only(GroupCommand::DESCRIPTIONS.iter().map(|(name, _)| *name)),
        CommandScopeConfig::for_scope(BotCommandScope::AllGroupChats(
            BotCommandScopeAllGroupChats::new(),
        ))
        .only([GroupCommand::Stats.command_name()]),
    ])
}

/// Boxed future returned by [`group_session_loader`].
pub type GroupSessionLoadFuture<E> =
    Pin<Box<dyn Future<Output = Result<GroupSession, GroupBotError<E>>> + Send>>;

/// Return a loader closure for [`relega_tokio::Registry::keyed_with_loader`] that restores each
/// member's versioned [`GroupSession`] from `sessions` on demand.
pub fn group_session_loader<S, E>(
    sessions: VersionedSessionStore<S, GroupSessionCodec>,
) -> impl Fn(SessionKey) -> GroupSessionLoadFuture<E> + Send + Sync + 'static
where
    S: KeyValueStore + Clone + Send + Sync + 'static,
    E: Send + 'static,
{
    move |key: SessionKey| {
        let sessions = sessions.clone();
        Box::pin(async move {
            let raw_key = session_storage_key(&key);
            let handle = sessions.load(&raw_key, None, GroupSession::default).await?;
            Ok(handle.state().clone())
        })
    }
}

/// [`ScheduleBackend`] adapter bridging [`KvScheduleStore`] into [`Scheduler`].
#[derive(Clone)]
pub struct KvScheduleBackend<S, C = SystemClock> {
    store: KvScheduleStore<S, C>,
}

impl<S, C> fmt::Debug for KvScheduleBackend<S, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KvScheduleBackend").finish_non_exhaustive()
    }
}

impl<S: KeyValueStore, C: Clock> KvScheduleBackend<S, C> {
    /// Wrap a [`KvScheduleStore`] for use with [`Scheduler`].
    pub const fn new(store: KvScheduleStore<S, C>) -> Self {
        Self { store }
    }
}

impl<S: KeyValueStore + Send + Sync + 'static, C: Clock + Send + Sync + 'static> ScheduleBackend
    for KvScheduleBackend<S, C>
{
    fn now_ms(&self) -> u64 {
        self.store.clock().now_ms()
    }

    async fn upsert_job(
        &self,
        job_id: &str,
        target_key: &str,
        handler_name: &str,
        payload: &[u8],
        due_at_ms: u64,
        interval_ms: Option<u64>,
    ) -> Result<u64, String> {
        let spec = match interval_ms {
            Some(ms) => ScheduleSpec::recurring(
                job_id,
                target_key,
                handler_name,
                payload.to_vec(),
                due_at_ms,
                ms,
            ),
            None => ScheduleSpec::one_shot(
                job_id,
                target_key,
                handler_name,
                payload.to_vec(),
                due_at_ms,
            ),
        };
        self.store
            .upsert_schedule(&spec)
            .await
            .map(|rec| rec.generation)
            .map_err(|err| err.to_string())
    }

    async fn cancel_job(&self, job_id: &str) -> Result<bool, String> {
        self.store
            .cancel_schedule(job_id)
            .await
            .map_err(|err| err.to_string())
    }

    async fn list_pending(&self) -> Result<Vec<ScheduledJob>, String> {
        self.store
            .list_pending_schedules()
            .await
            .map_err(|err| err.to_string())
            .map(|records| {
                records
                    .into_iter()
                    .map(|rec| ScheduledJob {
                        job_id: rec.schedule_id,
                        generation: rec.generation,
                        target_key: rec.target_address,
                        handler_name: rec.handler_name,
                        payload: rec.payload,
                        next_run_ms: rec.next_run_ms,
                        interval_ms: match rec.recurrence {
                            Recurrence::OneShot => None,
                            Recurrence::Every { interval_ms } => Some(interval_ms),
                        },
                    })
                    .collect()
            })
    }

    async fn claim_due(
        &self,
        job_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
        known_handlers: &BTreeSet<String>,
    ) -> Result<Vec<ScheduledJob>, String> {
        self.store
            .claim_due(
                job_id,
                expected_generation,
                expected_next_run_ms,
                known_handlers,
            )
            .await
            .map_err(|err| err.to_string())
            .map(|occurrences| {
                occurrences
                    .into_iter()
                    .map(|occ| ScheduledJob {
                        job_id: occ.schedule_id,
                        generation: occ.generation,
                        target_key: occ.target_address,
                        handler_name: occ.handler_name,
                        payload: occ.payload,
                        next_run_ms: occ.scheduled_for_ms,
                        interval_ms: None,
                    })
                    .collect()
            })
    }
}

/// Context factory supplying the Telegram client to background reminder jobs.
pub struct ReminderContextFactory<A> {
    api: A,
}

impl<A: Clone + Send + Sync + 'static> BackgroundContextFactory<A, ()>
    for ReminderContextFactory<A>
{
    fn create(
        &self,
        _job_id: &str,
        _target_key: &str,
    ) -> Pin<Box<dyn Future<Output = Result<(A, ()), String>> + Send + '_>> {
        let api = self.api.clone();
        Box::pin(ready(Ok((api, ()))))
    }
}

/// Type alias for the group bot's SQLite-backed [`Scheduler`].
pub type GroupScheduler<A, C = SystemClock> =
    Scheduler<A, (), ReminderContextFactory<A>, KvScheduleBackend<SqliteStore<C>, C>>;

/// Build a persistent [`Scheduler`] wired with the `"reminder"` and `"noop"` background handlers.
///
/// Due jobs are claimed via compare-and-swap on generation and schedule time so
/// competing workers sharing one SQLite database never execute the same reminder twice.
pub fn build_group_scheduler<A, C>(api: A, store: SqliteStore<C>, clock: C) -> GroupScheduler<A, C>
where
    A: Execute<SendMessage> + Clone + Send + Sync + 'static,
    A::Error: fmt::Display + Send + 'static,
    C: Clock + Clone + Send + Sync + 'static,
{
    let noop_dispatch: OwnerDispatchFn = Arc::new(|_k, _p| Box::pin(ready(Ok(()))));
    let runner = JobRunner::new(
        ReminderContextFactory { api },
        ContextRetryPolicy {
            max_attempts: 5,
            delay: Duration::from_secs(60),
        },
        noop_dispatch,
    );
    let backend = KvScheduleBackend::new(KvScheduleStore::with_clock(store, clock));
    let scheduler = Scheduler::new(runner, backend);
    scheduler.register_handler(REMINDER_HANDLER_NAME, |ctx| async move {
        let payload: ReminderPayload = serde_json::from_slice(ctx.payload())
            .map_err(|err| JobError::HandlerFailed(err.to_string()))?;
        let text = format!("⏰ {}", payload.text);
        ctx.services()
            .execute(SendMessage::new(payload.chat_id, text))
            .await
            .map_err(|err| JobError::HandlerFailed(err.to_string()))?;
        Ok(())
    });
    scheduler.register_handler("noop", |_ctx| ready(Ok(())));
    scheduler
}
