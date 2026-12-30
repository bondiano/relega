//! A single cancellable intake loop with an admission cursor.

use std::{
    collections::{HashSet, VecDeque},
    future::{Future, pending, ready},
    hash::Hash,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use parking_lot::Mutex;
use relega_core::bot::Program;
use relega_core::metadata::{
    CommandCatalog, CommandLocalizer, CommandSyncConfig, PluginMeta, UpdateInterest,
    is_telegram_opt_in_update,
};
use relega_core::scope::TurnScope;
use relega_telegram_client::{
    ClientError, Execute,
    model::{BotFullInfo, Update},
    requests::{DeleteMyCommands, DeleteWebhook, GetMe, GetUpdates, GetWebhookInfo, SetMyCommands},
    update_info::{UPDATE_FIELDS, UpdateKind},
};
use thiserror::Error;
use tokio::{
    pin,
    runtime::Handle,
    select,
    sync::{Notify, OwnedSemaphorePermit, Semaphore, watch},
    task::{JoinHandle, JoinSet},
    time::sleep,
};

use crate::commands::{CommandSyncError, publish_commands};
use crate::lifecycle::ActorLifecycle;
use crate::webhook::IngressFuture;
use crate::{Actors, ConfigError, Initialize, Registry, RejectReason, TurnError};

/// Bounded exponential backoff schedule used while an ingress-only polling batch waits
/// for cluster inbox capacity or quorum recovery (resets on any progress).
const INGRESS_BACKOFF_STEPS: &[Duration] = &[
    Duration::from_millis(25),
    Duration::from_millis(50),
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(400),
    Duration::from_millis(1000),
];

/// Lifecycle of a single intake loop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    /// Preparing the Telegram endpoint and the bot.
    Starting,
    /// Polling or waiting for capacity.
    Running,
    /// Intake closed and all admitted turns finished.
    Stopped,
    /// A terminal error or drain timeout ended the loop.
    Failed,
}

/// Acknowledgment and pipelining mode governing Telegram `getUpdates` offset advancement.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum PollingAckMode {
    /// Safe default: wait for all admitted actor [`crate::Ticket`]s of the current batch to
    /// finish before advancing `offset` and requesting the next `getUpdates`.
    ///
    /// In ingress-only mode ([`Polling::cluster_ingress`]), where no local actor turns execute,
    /// preserves the contiguous durable-ingress admission barrier.
    #[default]
    OnCompleteBarrier,
    /// Crash-safe pipelined long polling backed by [`DurableIngress`].
    ///
    /// Requires [`Polling::durable_ingress`] or [`Polling::cluster_ingress`]. Persists each
    /// update via [`DurableIngress::admit`], confirms and advances Telegram's `offset`
    /// immediately across the contiguous admitted prefix, bounds concurrent in-flight updates
    /// across overlapping batches to `max_in_flight`, and tracks a contiguous completed-prefix
    /// watermark in [`Progress::completed_offset`].
    DurablePipelined {
        /// Maximum concurrent in-flight updates allowed across overlapping batches (`>= 1`).
        max_in_flight: usize,
    },
    /// High-throughput in-memory pipelined long polling without durable ingress.
    ///
    /// Bounds concurrent in-flight turns across overlapping batches to `max_in_flight`,
    /// advances Telegram's `offset` immediately after actor mailbox admission while preserving
    /// per-key FIFO backpressure, tracks contiguous completion in [`Progress::completed_offset`],
    /// and drains all in-flight turns on graceful shutdown.
    InMemoryPipelined {
        /// Maximum concurrent in-flight turns allowed across overlapping batches (`>= 1`).
        max_in_flight: usize,
    },
}

impl PollingAckMode {
    const fn is_pipelined(self) -> bool {
        matches!(
            self,
            Self::DurablePipelined { .. } | Self::InMemoryPipelined { .. }
        )
    }

    const fn max_in_flight(self) -> Option<usize> {
        match self {
            Self::OnCompleteBarrier => None,
            Self::DurablePipelined { max_in_flight }
            | Self::InMemoryPipelined { max_in_flight } => Some(max_in_flight),
        }
    }
}

/// Live polling state.
///
/// `offset` is the next update identifier to request from Telegram (not a durable checkpoint on
/// its own), `completed_offset` is the highest contiguous completed prefix watermark, and
/// `in_flight` is the number of admitted updates currently executing or queued in actors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Progress {
    /// Current lifecycle phase.
    pub status: Status,
    /// First update not yet acknowledged by the local admission cursor.
    pub offset: i64,
    /// Highest contiguous completed prefix watermark.
    pub completed_offset: i64,
    /// Number of admitted updates currently in flight.
    pub in_flight: usize,
}

/// Decision after a failed Telegram exchange.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retry {
    /// Propagate this failure to the application.
    Stop,
    /// Wait an exponentially increasing delay, from one to sixty seconds.
    Backoff,
    /// Respect an explicit retry delay.
    After(Duration),
    /// Check for an active webhook once before trying the same offset again.
    Conflict,
}

/// Result of durably admitting one Telegram update before confirming ingress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IngressAdmission {
    /// Newly recorded on disk; dispatch to the actor registry.
    Accepted,
    /// Matched an already persisted receipt; skip running a duplicate turn.
    Duplicate,
    /// Matched an already persisted receipt with its original per-address sequence number.
    DuplicateSeq(u64),
    /// Durable inbox (or live admission capacity for a new event) is full.
    Full,
    /// Write outcome could not be established; treat as unconfirmed (`503` on webhook).
    Unknown,
}

/// Optional durable intake bridge for logged-mode and cluster-backed Telegram polling.
pub trait DurableIngress: Send + Sync + 'static {
    /// Atomically persist `update` and its `(bot_id, update_id)` receipt before confirming ingress.
    fn admit<'a>(
        &'a self,
        update: &'a Update,
    ) -> IngressFuture<'a, Result<IngressAdmission, String>>;

    /// Persist or observe the confirmed contiguous next Telegram `offset`.
    fn confirm_offset(&self, next_offset: i64) -> IngressFuture<'_, Result<(), String>>;

    /// Canonical per-key head-of-line blocking identifier for `update`.
    ///
    /// When `Some(key)` is returned, [`Polling`] tracks per-key backpressure using
    /// that canonical ingress key instead of the local actor registry's key closure,
    /// and in [`Polling::cluster_ingress`] mode skips the local registry's key selector
    /// so ingress routing never diverges from the cluster.
    fn blocking_key(&self, _update: &Update) -> Option<String> {
        None
    }
}

/// Terminal failures returned by [`Polling::start`] or delivered once by [`Running::wait`].
#[derive(Debug, Error)]
pub enum PollError<X> {
    /// Configuration or registry-claim validation failed before contacting Telegram.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// Opt-in startup command synchronization (`setMyCommands` / `deleteMyCommands`) failed.
    #[error(transparent)]
    Commands(#[from] CommandSyncError<X>),
    /// An API call failed permanently.
    #[error("Telegram polling failed: {0}")]
    Api(X),
    /// Dropping pending updates is never retried after an ambiguous failure.
    #[error("deleteWebhook with drop_pending_updates failed: {0}")]
    DropPending(X),
    /// Telegram declined to clear the webhook.
    #[error("deleteWebhook returned false")]
    Webhook,
    /// The batch cannot be acknowledged safely. The index is zero-based.
    #[error("getUpdates result[{index}], update {id}: {reason}")]
    Update {
        /// Position in the batch returned by Telegram.
        index: usize,
        /// Update identifier.
        id: i64,
        /// Reason processing stopped.
        reason: RejectReason,
    },
    /// A higher offset cannot be represented.
    #[error("getUpdates result[{index}] has an overflowing update_id")]
    Overflow {
        /// Position in the batch returned by Telegram.
        index: usize,
    },
    /// Durable intake failed before the polling offset could safely advance.
    #[error("durable ingress failed for getUpdates result[{index}], update {id}: {detail}")]
    DurableIngress {
        /// Position in the batch returned by Telegram.
        index: usize,
        /// Update identifier.
        id: i64,
        /// Categorized storage failure detail.
        detail: String,
    },
    /// Input was closed independently while the poller was active.
    #[error("registry is closed")]
    Closed,
    /// At least one task had to be aborted after intake stopped.
    #[error("actor shutdown deadline exceeded")]
    DrainTimeout,
    /// The polling task panicked or was aborted by the runtime.
    #[error("polling task stopped unexpectedly")]
    TaskStopped,
}

/// A handle to a running poller. Dropping the handle signals graceful shutdown.
pub struct Running<X> {
    stop: watch::Sender<()>,
    progress: watch::Receiver<Progress>,
    task: JoinHandle<Result<(), PollError<X>>>,
}

impl<X> Running<X> {
    /// Stop immediately, including while waiting for the server, slots or backoff.
    /// Use [`Self::wait`] to wait for accepted work to drain.
    pub fn stop(&self) {
        self.stop.send_replace(());
    }

    /// The current lifecycle status.
    pub fn status(&self) -> Status {
        self.progress.borrow().status
    }

    /// The next offset the poller may send.
    pub fn offset(&self) -> i64 {
        self.progress.borrow().offset
    }

    /// The highest contiguous completed prefix watermark.
    pub fn completed_offset(&self) -> i64 {
        self.progress.borrow().completed_offset
    }

    /// Number of admitted updates currently in flight.
    pub fn in_flight(&self) -> usize {
        self.progress.borrow().in_flight
    }

    /// Observe lifecycle and cursor changes without busy polling.
    pub fn subscribe(&self) -> watch::Receiver<Progress> {
        self.progress.clone()
    }

    /// Join the poller once. This can be used as a branch of `tokio::select!`.
    pub async fn wait(&mut self) -> Result<(), PollError<X>> {
        (&mut self.task).await.map_err(|_| PollError::TaskStopped)?
    }

    /// Run until the poller finishes on its own or `shutdown` resolves, then stop
    /// intake and drain in-flight actor turns gracefully.
    pub async fn wait_until(
        mut self,
        shutdown: impl Future<Output = ()> + Send,
    ) -> Result<(), PollError<X>> {
        tokio::select! {
            result = self.wait() => result,
            () = shutdown => {
                self.stop();
                self.wait().await
            }
        }
    }

    /// Run until the poller finishes or the process receives `Ctrl+C` (or `SIGTERM` on Unix),
    /// then stop intake and drain in-flight actor turns gracefully.
    pub async fn wait_until_shutdown(self) -> Result<(), PollError<X>> {
        self.wait_until(async {
            if let Err(err) = crate::shutdown_signal().await {
                tracing::warn!(error = %err, "failed to install shutdown signal listener");
                pending::<()>().await;
            }
        })
        .await
    }
}

struct Settings {
    offset: i64,
    limit: u8,
    timeout: u32,
    interval: Option<Duration>,
    allowed: Option<Vec<String>>,
    extra_allowed: Vec<UpdateKind>,
    drop_pending: bool,
    grace: Duration,
    ack_mode: PollingAckMode,
    durable: Option<Arc<dyn DurableIngress>>,
    ingress_only: bool,
    retry_unknown: bool,
    command_sync: Option<CommandSyncConfig>,
    command_localizer: Option<Arc<dyn CommandLocalizer>>,
}

/// Resolve effective `allowed_updates` for polling or webhook startup.
///
/// - Explicit override always wins verbatim.
/// - Statically known `Kinds(set)` unions `extra` and narrows the subscription.
/// - `Opaque` disables narrowing:
///   - When no opt-in Telegram update kinds (`chat_member`, `message_reaction`,
///     `message_reaction_count`) were requested anywhere in the program or `extra`, emits
///     `Some(vec![])` so Telegram resets any previously narrow subscription to its default set.
///   - When any opt-in kind was requested, emits every default Telegram update field plus
///     those requested opt-in kinds so narrowing stays disabled **without** silently dropping
///     opt-in updates.
/// - `Empty` emits `Some(extra)` when `extra` is non-empty, or `None` when empty.
pub(crate) fn resolve_allowed_updates(
    explicit_override: Option<Vec<String>>,
    meta: &PluginMeta,
    extra: &[UpdateKind],
) -> Option<Vec<String>> {
    if let Some(override_list) = explicit_override {
        return Some(override_list);
    }
    let mut opt_in = meta.opt_in_updates.clone();
    for &kind in extra {
        if is_telegram_opt_in_update(kind) {
            opt_in.insert(kind);
        }
    }
    match meta
        .update_interest
        .clone()
        .with_extra(extra.iter().copied())
    {
        UpdateInterest::Empty => None,
        UpdateInterest::Kinds(set) => {
            let mut names: Vec<String> = set
                .into_iter()
                .map(|kind| kind.as_str().to_owned())
                .collect();
            names.sort();
            names.dedup();
            Some(names)
        }
        UpdateInterest::Opaque => {
            if opt_in.is_empty() {
                Some(Vec::new())
            } else {
                let mut names: Vec<String> = UPDATE_FIELDS
                    .iter()
                    .filter(|&&field| {
                        UpdateKind::from_field_name(field).is_none_or(|kind| {
                            !is_telegram_opt_in_update(kind) || opt_in.contains(&kind)
                        })
                    })
                    .map(|&field| field.to_owned())
                    .collect();
                names.sort();
                names.dedup();
                Some(names)
            }
        }
    }
}

/// A typed source of Telegram updates. The managed client and a custom
/// `Execute<GetUpdates>` are supported by [`Polling::new`] and [`Polling::from_updates`].
pub trait Source: Send + Sync + 'static {
    /// The HTTP-independent client or application's error.
    type Error: Send + 'static;

    /// Read the bot identity and configure the endpoint before opening intake.
    fn prepare(
        &self,
        drop_pending: bool,
    ) -> impl Future<Output = Result<Option<BotFullInfo>, PollError<Self::Error>>> + Send;

    /// Execute opt-in startup command synchronization before `on_start`.
    fn sync_commands(
        &self,
        _catalog: &CommandCatalog,
        _config: &CommandSyncConfig,
        _localizer: Option<&dyn CommandLocalizer>,
    ) -> impl Future<Output = Result<(), PollError<Self::Error>>> + Send {
        ready(Ok(()))
    }

    /// Fetch one batch with an already computed offset and capacity.
    fn fetch(
        &self,
        request: GetUpdates,
    ) -> impl Future<Output = Result<Vec<Update>, Self::Error>> + Send;

    /// Decide whether to retry a failed exchange.
    fn retry(&self, error: &Self::Error) -> Retry;

    /// Resolve a webhook conflict once. False leaves the original failure visible.
    fn recover(&self) -> impl Future<Output = Result<bool, Self::Error>> + Send;
}

/// The Bot API operations needed for managed startup and webhook recovery (without opt-in command sync).
#[doc(hidden)]
pub struct Managed<A>(A);

/// Managed Bot API source with opt-in startup command-menu synchronization enabled.
#[doc(hidden)]
pub struct SyncManaged<A>(A);

/// An application-managed feed that only needs the generated `GetUpdates` request.
#[doc(hidden)]
pub struct Feed<A, F>(A, F);

/// Application-managed feed with opt-in startup command-menu synchronization enabled.
#[doc(hidden)]
pub struct SyncFeed<A, F>(A, F);

impl<A, X> Source for Managed<A>
where
    A: Execute<GetMe, Error = ClientError<X>>
        + Execute<DeleteWebhook, Error = ClientError<X>>
        + Execute<GetWebhookInfo, Error = ClientError<X>>
        + Execute<GetUpdates, Error = ClientError<X>>
        + Send
        + 'static,
    X: Send + 'static,
{
    type Error = ClientError<X>;

    async fn prepare(
        &self,
        drop_pending: bool,
    ) -> Result<Option<BotFullInfo>, PollError<Self::Error>> {
        prepare_managed(&self.0, drop_pending).await
    }

    fn fetch(
        &self,
        request: GetUpdates,
    ) -> impl Future<Output = Result<Vec<Update>, Self::Error>> + Send {
        self.0.execute(request)
    }

    fn retry(&self, error: &Self::Error) -> Retry {
        retry_client_error(error)
    }

    async fn recover(&self) -> Result<bool, Self::Error> {
        recover_managed(&self.0).await
    }
}

impl<A, X> Source for SyncManaged<A>
where
    A: Execute<GetMe, Error = ClientError<X>>
        + Execute<DeleteWebhook, Error = ClientError<X>>
        + Execute<GetWebhookInfo, Error = ClientError<X>>
        + Execute<GetUpdates, Error = ClientError<X>>
        + Execute<SetMyCommands, Error = ClientError<X>>
        + Execute<DeleteMyCommands, Error = ClientError<X>>
        + Send
        + 'static,
    X: Send + 'static,
{
    type Error = ClientError<X>;

    async fn prepare(
        &self,
        drop_pending: bool,
    ) -> Result<Option<BotFullInfo>, PollError<Self::Error>> {
        prepare_managed(&self.0, drop_pending).await
    }

    async fn sync_commands(
        &self,
        catalog: &CommandCatalog,
        config: &CommandSyncConfig,
        localizer: Option<&dyn CommandLocalizer>,
    ) -> Result<(), PollError<Self::Error>> {
        let _ = publish_commands(&self.0, catalog, config, localizer)
            .await
            .map_err(PollError::Commands)?;
        Ok(())
    }

    fn fetch(
        &self,
        request: GetUpdates,
    ) -> impl Future<Output = Result<Vec<Update>, Self::Error>> + Send {
        self.0.execute(request)
    }

    fn retry(&self, error: &Self::Error) -> Retry {
        retry_client_error(error)
    }

    async fn recover(&self) -> Result<bool, Self::Error> {
        recover_managed(&self.0).await
    }
}

async fn prepare_managed<A, X>(
    api: &A,
    drop_pending: bool,
) -> Result<Option<BotFullInfo>, PollError<ClientError<X>>>
where
    A: Execute<GetMe, Error = ClientError<X>> + Execute<DeleteWebhook, Error = ClientError<X>>,
{
    let me = api.execute(GetMe::new()).await.map_err(PollError::Api)?;
    let mut delete = DeleteWebhook::new();
    if drop_pending {
        delete = delete.drop_pending_updates(true);
    }
    let deleted = api.execute(delete).await.map_err(|error| {
        if drop_pending {
            PollError::DropPending(error)
        } else {
            PollError::Api(error)
        }
    })?;
    if !deleted {
        return Err(PollError::Webhook);
    }
    Ok(Some(me))
}

fn retry_client_error<X>(error: &ClientError<X>) -> Retry {
    match error {
        ClientError::Telegram { code: 409, .. } => Retry::Conflict,
        ClientError::Telegram {
            code: 429,
            parameters,
            ..
        } => parameters
            .as_ref()
            .and_then(|p| p.retry_after)
            .and_then(|s| u64::try_from(s).ok())
            .map_or(Retry::Backoff, |s| {
                Retry::After(Duration::from_secs(s.max(1)))
            }),
        ClientError::Transport {
            transient: true, ..
        }
        | ClientError::Telegram {
            code: 500..=599, ..
        } => Retry::Backoff,
        _ => Retry::Stop,
    }
}

async fn recover_managed<A, X>(api: &A) -> Result<bool, ClientError<X>>
where
    A: Execute<GetWebhookInfo, Error = ClientError<X>>
        + Execute<DeleteWebhook, Error = ClientError<X>>,
{
    let webhook = api.execute(GetWebhookInfo::new()).await?;
    if webhook.url.is_empty() {
        return Ok(false);
    }
    api.execute(DeleteWebhook::new()).await
}

impl<A, F> Source for Feed<A, F>
where
    A: Execute<GetUpdates> + Send + 'static,
    A::Error: Send + 'static,
    F: Fn(&A::Error) -> Retry + Send + Sync + 'static,
{
    type Error = A::Error;

    fn prepare(
        &self,
        _: bool,
    ) -> impl Future<Output = Result<Option<BotFullInfo>, PollError<Self::Error>>> + Send {
        ready(Ok(None))
    }

    fn fetch(
        &self,
        request: GetUpdates,
    ) -> impl Future<Output = Result<Vec<Update>, Self::Error>> + Send {
        self.0.execute(request)
    }

    fn retry(&self, error: &Self::Error) -> Retry {
        (self.1)(error)
    }

    fn recover(&self) -> impl Future<Output = Result<bool, Self::Error>> + Send {
        ready(Ok(false))
    }
}

impl<A, F> Source for SyncFeed<A, F>
where
    A: Execute<GetUpdates>
        + Execute<SetMyCommands, Error = <A as Execute<GetUpdates>>::Error>
        + Execute<DeleteMyCommands, Error = <A as Execute<GetUpdates>>::Error>
        + Send
        + 'static,
    <A as Execute<GetUpdates>>::Error: Send + 'static,
    F: Fn(&<A as Execute<GetUpdates>>::Error) -> Retry + Send + Sync + 'static,
{
    type Error = <A as Execute<GetUpdates>>::Error;

    fn prepare(
        &self,
        _: bool,
    ) -> impl Future<Output = Result<Option<BotFullInfo>, PollError<Self::Error>>> + Send {
        ready(Ok(None))
    }

    async fn sync_commands(
        &self,
        catalog: &CommandCatalog,
        config: &CommandSyncConfig,
        localizer: Option<&dyn CommandLocalizer>,
    ) -> Result<(), PollError<Self::Error>> {
        let _ = publish_commands(&self.0, catalog, config, localizer)
            .await
            .map_err(PollError::Commands)?;
        Ok(())
    }

    fn fetch(
        &self,
        request: GetUpdates,
    ) -> impl Future<Output = Result<Vec<Update>, Self::Error>> + Send {
        self.0.execute(request)
    }

    fn retry(&self, error: &Self::Error) -> Retry {
        (self.1)(error)
    }

    fn recover(&self) -> impl Future<Output = Result<bool, Self::Error>> + Send {
        ready(Ok(false))
    }
}

/// Configure polling. The source and actor registry are concrete types.
/// The loop owns intake and drains the shared registry on exit.
#[must_use]
pub struct Polling<A, B, Start = fn(&BotFullInfo), Stop = fn(Status)> {
    api: A,
    actors: B,
    settings: Settings,
    start_hook: Start,
    stop_hook: Stop,
}

impl<A, B> Polling<Managed<A>, B> {
    /// Fetch the bot identity and remove an existing webhook, preserving queued updates.
    pub fn new(api: A, actors: B) -> Self {
        Self::with_source(Managed(api), actors)
    }

    /// Discard pending updates on the initial webhook deletion only. Disabled by default.
    pub const fn drop_pending_updates(mut self, drop_pending: bool) -> Self {
        self.settings.drop_pending = drop_pending;
        self
    }
}

impl<A, B, F> Polling<Feed<A, F>, B>
where
    A: Execute<GetUpdates>,
    F: Fn(&A::Error) -> Retry,
{
    /// Use an already prepared endpoint. No getMe, webhook calls or startup hook.
    /// The application supplies the retry policy for its own error type.
    pub fn from_updates(api: A, actors: B, retry: F) -> Self {
        Self::with_source(Feed(api, retry), actors)
    }
}

impl<A, B> Polling<A, B> {
    /// Supply a custom source including its preparation and recovery strategy.
    pub fn with_source(api: A, actors: B) -> Self {
        Self {
            api,
            actors,
            settings: Settings {
                offset: 0,
                limit: 100,
                timeout: 30,
                interval: None,
                allowed: None,
                extra_allowed: Vec::new(),
                drop_pending: false,
                grace: Duration::from_secs(5),
                ack_mode: PollingAckMode::OnCompleteBarrier,
                durable: None,
                ingress_only: false,
                retry_unknown: false,
                command_sync: None,
                command_localizer: None,
            },
            start_hook: |_| {},
            stop_hook: |_| {},
        }
    }
}

impl<A, B, Start, Stop> Polling<A, B, Start, Stop> {
    /// Initial nonnegative cursor, default zero.
    pub const fn offset(mut self, offset: i64) -> Self {
        self.settings.offset = offset;
        self
    }

    /// Maximum batch size (1–100). The free admission budget also limits the request.
    pub const fn limit(mut self, limit: u8) -> Self {
        self.settings.limit = limit;
        self
    }

    /// Telegram long poll timeout in seconds. Zero enables short polling.
    pub const fn timeout(mut self, seconds: u32) -> Self {
        self.settings.timeout = seconds;
        self
    }

    /// Pause after each successful batch. Defaults to 10 ms for long polling,
    /// one second for short polling.
    pub const fn interval(mut self, duration: Duration) -> Self {
        self.settings.interval = Some(duration);
        self
    }

    /// Send an explicit `allowed_updates` override, bypassing static inference.
    /// An empty list resets Telegram's previous filter.
    pub fn allowed_updates(mut self, kinds: impl IntoIterator<Item = UpdateKind>) -> Self {
        let mut names: Vec<String> = kinds.into_iter().map(|k| k.as_str().to_owned()).collect();
        names.sort();
        names.dedup();
        self.settings.allowed = Some(names);
        self
    }

    /// Alias for [`Self::allowed_updates`] explicitly highlighting override intent.
    pub fn allowed_updates_override(self, kinds: impl IntoIterator<Item = UpdateKind>) -> Self {
        self.allowed_updates(kinds)
    }

    /// Add extra [`UpdateKind`]s to the statically inferred subscription.
    ///
    /// Has no effect on narrowing if an opaque/fallback/filtered/unknown branch already disabled
    /// automatic narrowing, while preserving explicitly requested opt-in Telegram update kinds.
    pub fn extra_allowed_updates(mut self, kinds: impl IntoIterator<Item = UpdateKind>) -> Self {
        self.settings.extra_allowed.extend(kinds);
        self
    }

    /// Attach a [`CommandLocalizer`] (for example `relega_i18n::Catalog`) for localized command menus.
    pub fn command_localizer(mut self, localizer: impl CommandLocalizer + 'static) -> Self {
        self.settings.command_localizer = Some(Arc::new(localizer));
        self
    }

    /// Attach an opt-in durable ingress store so polling advances `offset`
    /// only after durable admission and deduplicates redelivered updates across restarts.
    pub fn durable_ingress(mut self, ingress: impl DurableIngress) -> Self {
        self.settings.durable = Some(Arc::new(ingress));
        self.settings.ingress_only = false;
        self.settings.retry_unknown = false;
        self
    }

    /// Attach an opt-in cluster durable ingress: the single poller owns only
    /// the bot cursor, never dispatches into local actors or claims chat ownership, waits
    /// with backoff when a chat's cluster inbox is full, and retries transient `Unknown`
    /// quorum outcomes idempotently by original `update_id`.
    pub fn cluster_ingress(mut self, ingress: impl DurableIngress) -> Self {
        self.settings.durable = Some(Arc::new(ingress));
        self.settings.ingress_only = true;
        self.settings.retry_unknown = true;
        self
    }

    /// Time to finish admitted turns after polling stops. Default five seconds.
    pub const fn shutdown_timeout(mut self, grace: Duration) -> Self {
        self.settings.grace = grace;
        self
    }

    /// Choose the acknowledgment and pipelining mode for `getUpdates` batches.
    ///
    /// Defaults to [`PollingAckMode::OnCompleteBarrier`].
    pub const fn ack_mode(mut self, mode: PollingAckMode) -> Self {
        self.settings.ack_mode = mode;
        self
    }

    /// Run a synchronous hook after successful managed startup and before intake.
    pub fn on_start<F: FnOnce(&BotFullInfo)>(self, hook: F) -> Polling<A, B, F, Stop> {
        Polling {
            api: self.api,
            actors: self.actors,
            settings: self.settings,
            start_hook: hook,
            stop_hook: self.stop_hook,
        }
    }

    /// Run once after actor shutdown, including terminal polling errors.
    pub fn on_stop<F: FnOnce(Status)>(self, hook: F) -> Polling<A, B, Start, F> {
        Polling {
            api: self.api,
            actors: self.actors,
            settings: self.settings,
            start_hook: self.start_hook,
            stop_hook: hook,
        }
    }
}

impl<A, B, Start, Stop> Polling<Managed<A>, B, Start, Stop> {
    /// Enable opt-in startup command publication via `setMyCommands` before `on_start`.
    ///
    /// Only bots that opt into command synchronization need `Execute<SetMyCommands>` and
    /// `Execute<DeleteMyCommands>` on `api`.
    pub fn sync_commands(
        mut self,
        config: CommandSyncConfig,
    ) -> Polling<SyncManaged<A>, B, Start, Stop> {
        self.settings.command_sync = Some(config);
        Polling {
            api: SyncManaged(self.api.0),
            actors: self.actors,
            settings: self.settings,
            start_hook: self.start_hook,
            stop_hook: self.stop_hook,
        }
    }
}

impl<A, B, Start, Stop> Polling<SyncManaged<A>, B, Start, Stop> {
    /// Update the opt-in startup command publication configuration.
    pub fn sync_commands(mut self, config: CommandSyncConfig) -> Self {
        self.settings.command_sync = Some(config);
        self
    }
}

impl<A, F, B, Start, Stop> Polling<Feed<A, F>, B, Start, Stop> {
    /// Enable opt-in startup command publication on a custom `from_updates` feed.
    pub fn sync_commands(
        mut self,
        config: CommandSyncConfig,
    ) -> Polling<SyncFeed<A, F>, B, Start, Stop> {
        self.settings.command_sync = Some(config);
        Polling {
            api: SyncFeed(self.api.0, self.api.1),
            actors: self.actors,
            settings: self.settings,
            start_hook: self.start_hook,
            stop_hook: self.stop_hook,
        }
    }
}

impl<A, F, B, Start, Stop> Polling<SyncFeed<A, F>, B, Start, Stop> {
    /// Update the opt-in startup command publication configuration.
    pub fn sync_commands(mut self, config: CommandSyncConfig) -> Self {
        self.settings.command_sync = Some(config);
        self
    }
}

impl<A, P, I, R, L, K, S, E, D, Out, Start, Stop>
    Polling<A, Actors<Registry<P, I, R, Update, Out, L>, K, S, E, D, Update, Out>, Start, Stop>
where
    A: Source,
    P: Program<S, E, D, Update, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    Out: Send + 'static,
    Start: FnOnce(&BotFullInfo) + Send + 'static,
    Stop: FnOnce(Status) + Send + 'static,
{
    /// Start one polling loop on the caller's runtime.
    ///
    /// Configuration errors return synchronously. Managed startup (`getMe`, `deleteWebhook`,
    /// opt-in `setMyCommands`, `on_start`) runs in [`Status::Starting`]; any terminal startup
    /// error aborts before `on_start`, shuts down `actors`, transitions to [`Status::Failed`],
    /// invokes `on_stop(Status::Failed)`, and surfaces from [`Running::wait`].
    pub fn start(self) -> Result<Running<A::Error>, ConfigError> {
        let Self {
            api,
            actors,
            mut settings,
            start_hook,
            stop_hook,
        } = self;
        if !(1..=100).contains(&settings.limit) {
            return Err(ConfigError::BatchSize);
        }
        if settings.offset < 0 {
            return Err(ConfigError::Offset);
        }
        match settings.ack_mode {
            PollingAckMode::OnCompleteBarrier => {}
            PollingAckMode::DurablePipelined { max_in_flight } => {
                if settings.durable.is_none() {
                    return Err(ConfigError::DurablePipelinedRequiresIngress);
                }
                if !(1..=Semaphore::MAX_PERMITS).contains(&max_in_flight) {
                    return Err(ConfigError::Capacity("max_in_flight"));
                }
            }
            PollingAckMode::InMemoryPipelined { max_in_flight } => {
                if !(1..=Semaphore::MAX_PERMITS).contains(&max_in_flight) {
                    return Err(ConfigError::Capacity("max_in_flight"));
                }
            }
        }
        let runtime = Handle::try_current().map_err(|_| ConfigError::MissingRuntime)?;
        actors.claim_poller()?;

        let meta = actors.program_metadata();
        settings.allowed =
            resolve_allowed_updates(settings.allowed.take(), &meta, &settings.extra_allowed);

        let (stop, mut shutdown) = watch::channel(());
        let (state, progress) = watch::channel(Progress {
            status: Status::Starting,
            offset: settings.offset,
            completed_offset: settings.offset,
            in_flight: 0,
        });
        let tracker = Arc::new(SharedTracker::new(settings.offset, state.clone()));
        let task = runtime.spawn(async move {
            let mut completion_tasks = JoinSet::new();
            let result = select! {
                biased;
                _ = shutdown.changed() => Ok(()),
                () = actors.closing() => Ok(()),
                result = actors.poll(
                    &api,
                    &settings,
                    &meta,
                    start_hook,
                    &state,
                    &tracker,
                    &mut completion_tasks,
                ) => result,
            };
            let drained = actors.shutdown(settings.grace).await;
            while completion_tasks.join_next().await.is_some() {}
            let result = result.and(if drained {
                Ok(())
            } else {
                Err(PollError::DrainTimeout)
            });
            let status = if result.is_ok() {
                Status::Stopped
            } else {
                Status::Failed
            };
            state.send_modify(|p| p.status = status);
            stop_hook(status);
            result
        });
        Ok(Running {
            stop,
            progress,
            task,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TrackedState {
    Pending,
    InFlight,
    Completed,
    Aborted,
}

#[derive(Clone, Copy, Debug)]
struct TrackedEntry {
    next_offset: i64,
    state: TrackedState,
}

/// Tracks out-of-order completions and advances `completed_offset` strictly across the
/// highest contiguous completed prefix in batch arrival order.
#[derive(Debug)]
pub(crate) struct CompletedPrefixTracker {
    completed_offset: i64,
    base_seq: u64,
    next_seq: u64,
    entries: VecDeque<TrackedEntry>,
    in_flight: usize,
}

impl CompletedPrefixTracker {
    pub(crate) const fn new(initial_offset: i64) -> Self {
        Self {
            completed_offset: initial_offset,
            base_seq: 0,
            next_seq: 0,
            entries: VecDeque::new(),
            in_flight: 0,
        }
    }

    pub(crate) fn register(&mut self, next_offset: i64) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.entries.push_back(TrackedEntry {
            next_offset,
            state: TrackedState::Pending,
        });
        seq
    }

    pub(crate) fn register_batch(&mut self, next_offsets: impl IntoIterator<Item = i64>) -> u64 {
        let start = self.next_seq;
        for next_offset in next_offsets {
            let _ = self.register(next_offset);
        }
        start
    }

    fn entry_mut(&mut self, seq: u64) -> Option<&mut TrackedEntry> {
        let delta = seq.checked_sub(self.base_seq)?;
        let idx = usize::try_from(delta).ok()?;
        self.entries.get_mut(idx)
    }

    pub(crate) fn mark_in_flight(&mut self, seq: u64) {
        if let Some(entry) = self.entry_mut(seq)
            && entry.state == TrackedState::Pending
        {
            entry.state = TrackedState::InFlight;
            self.in_flight += 1;
        }
    }

    pub(crate) fn mark_completed(&mut self, seq: u64) -> i64 {
        if let Some(entry) = self.entry_mut(seq) {
            match entry.state {
                TrackedState::Pending => {
                    entry.state = TrackedState::Completed;
                }
                TrackedState::InFlight => {
                    entry.state = TrackedState::Completed;
                    self.in_flight = self.in_flight.saturating_sub(1);
                }
                TrackedState::Completed | TrackedState::Aborted => {}
            }
            while let Some(front) = self.entries.front() {
                if front.state != TrackedState::Completed {
                    break;
                }
                self.completed_offset = front.next_offset;
                self.entries.pop_front();
                self.base_seq += 1;
            }
        }
        self.completed_offset
    }

    pub(crate) fn mark_aborted(&mut self, seq: u64) {
        if let Some(entry) = self.entry_mut(seq) {
            match entry.state {
                TrackedState::InFlight => {
                    entry.state = TrackedState::Aborted;
                    self.in_flight = self.in_flight.saturating_sub(1);
                }
                TrackedState::Pending => {
                    entry.state = TrackedState::Aborted;
                }
                TrackedState::Completed | TrackedState::Aborted => {}
            }
        }
    }

    pub(crate) const fn completed_offset(&self) -> i64 {
        self.completed_offset
    }

    pub(crate) const fn in_flight(&self) -> usize {
        self.in_flight
    }
}

struct SharedTracker {
    inner: Mutex<CompletedPrefixTracker>,
    state: watch::Sender<Progress>,
}

impl SharedTracker {
    const fn new(initial_offset: i64, state: watch::Sender<Progress>) -> Self {
        Self {
            inner: Mutex::new(CompletedPrefixTracker::new(initial_offset)),
            state,
        }
    }

    fn register_batch(&self, next_offsets: impl IntoIterator<Item = i64>) -> u64 {
        self.inner.lock().register_batch(next_offsets)
    }

    fn mark_in_flight(&self, seq: u64) {
        let mut guard = self.inner.lock();
        guard.mark_in_flight(seq);
        let completed_offset = guard.completed_offset();
        let in_flight = guard.in_flight();
        self.state.send_modify(|p| {
            p.completed_offset = completed_offset;
            p.in_flight = in_flight;
        });
    }

    fn mark_completed(&self, seq: u64) {
        let mut guard = self.inner.lock();
        let completed_offset = guard.mark_completed(seq);
        let in_flight = guard.in_flight();
        self.state.send_modify(|p| {
            p.completed_offset = completed_offset;
            p.in_flight = in_flight;
        });
    }

    fn mark_aborted(&self, seq: u64) {
        let mut guard = self.inner.lock();
        guard.mark_aborted(seq);
        let completed_offset = guard.completed_offset();
        let in_flight = guard.in_flight();
        self.state.send_modify(|p| {
            p.completed_offset = completed_offset;
            p.in_flight = in_flight;
        });
    }
}

struct BatchBarrier {
    remaining: AtomicUsize,
    done: Notify,
}

impl BatchBarrier {
    fn new() -> Self {
        Self {
            remaining: AtomicUsize::new(0),
            done: Notify::new(),
        }
    }

    fn add_one(&self) {
        self.remaining.fetch_add(1, Ordering::AcqRel);
    }

    fn finish_one(&self) {
        if self.remaining.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.done.notify_waiters();
        }
    }

    async fn wait(&self) {
        loop {
            let notified = self.done.notified();
            pin!(notified);
            notified.as_mut().enable();
            if self.remaining.load(Ordering::Acquire) == 0 {
                return;
            }
            notified.await;
        }
    }
}

struct BarrierGuard(Arc<BatchBarrier>);

impl Drop for BarrierGuard {
    fn drop(&mut self) {
        self.0.finish_one();
    }
}

enum PendingItem<K> {
    Skipped,
    IngressOnly {
        blocking_key: String,
        update: Box<Update>,
    },
    Actor {
        actor_key: K,
        ingress_key: Option<String>,
        update: Box<Update>,
        scope: TurnScope,
        durably_admitted: bool,
    },
}

impl<K: Eq + Hash> PendingItem<K> {
    fn update(&self) -> Option<&Update> {
        match self {
            Self::Skipped => None,
            Self::IngressOnly { update, .. } | Self::Actor { update, .. } => Some(update),
        }
    }

    const fn is_durably_admitted(&self) -> bool {
        match self {
            Self::Skipped | Self::IngressOnly { .. } => false,
            Self::Actor {
                durably_admitted, ..
            } => *durably_admitted,
        }
    }

    const fn mark_durably_admitted(&mut self) {
        if let Self::Actor {
            durably_admitted, ..
        } = self
        {
            *durably_admitted = true;
        }
    }

    fn is_blocked(&self, blocked_keys: &HashSet<String>, blocked_actors: &HashSet<K>) -> bool {
        match self {
            Self::Skipped => false,
            Self::IngressOnly { blocking_key, .. } => blocked_keys.contains(blocking_key),
            Self::Actor {
                actor_key,
                ingress_key,
                ..
            } => {
                ingress_key
                    .as_ref()
                    .is_some_and(|key| blocked_keys.contains(key))
                    || blocked_actors.contains(actor_key)
            }
        }
    }

    fn mark_blocked(&self, blocked_keys: &mut HashSet<String>, blocked_actors: &mut HashSet<K>)
    where
        K: Clone,
    {
        match self {
            Self::Skipped => {}
            Self::IngressOnly { blocking_key, .. } => {
                blocked_keys.insert(blocking_key.clone());
            }
            Self::Actor {
                actor_key,
                ingress_key,
                ..
            } => {
                if let Some(key) = ingress_key {
                    blocked_keys.insert(key.clone());
                } else {
                    blocked_actors.insert(actor_key.clone());
                }
            }
        }
    }
}

struct PendingEntry<K> {
    next_offset: i64,
    seq: u64,
    item: Option<PendingItem<K>>,
}

#[derive(Default)]
struct Backoff(u32);

impl Backoff {
    async fn pause(&mut self, policy: Retry) {
        let delay = match policy {
            Retry::After(delay) => delay,
            Retry::Stop | Retry::Backoff | Retry::Conflict => {
                Duration::from_secs((1_u64 << self.0.min(6)).min(60))
            }
        };
        self.0 = self.0.saturating_add(1);
        tracing::warn!(attempt = self.0, ?delay, "retrying Telegram polling");
        sleep(delay).await;
    }
}

impl<P, I, R, L, K, S, E, D, Out> Actors<Registry<P, I, R, Update, Out, L>, K, S, E, D, Update, Out>
where
    P: Program<S, E, D, Update, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    Out: Send + 'static,
{
    async fn prepare_source<A: Source>(
        &self,
        api: &A,
        options: &Settings,
        meta: &PluginMeta,
        start: impl FnOnce(&BotFullInfo) + Send,
    ) -> Result<(), PollError<A::Error>> {
        let mut delays = Backoff::default();
        let bot_info = loop {
            match api.prepare(options.drop_pending).await {
                Ok(me) => break me,
                Err(PollError::Api(error)) => match api.retry(&error) {
                    Retry::Stop | Retry::Conflict => return Err(PollError::Api(error)),
                    policy => delays.pause(policy).await,
                },
                Err(fatal) => return Err(fatal),
            }
        };

        if let Some(sync_cfg) = &options.command_sync {
            let catalog = meta.command_catalog();
            api.sync_commands(&catalog, sync_cfg, options.command_localizer.as_deref())
                .await?;
        }

        if let Some(me) = &bot_info {
            self.set_bot_info(me.clone());
            start(me);
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal polling loop receives runtime-owned handles, tracker, and completion join set"
    )]
    async fn poll<A: Source>(
        &self,
        api: &A,
        options: &Settings,
        meta: &PluginMeta,
        start: impl FnOnce(&BotFullInfo) + Send,
        state: &watch::Sender<Progress>,
        tracker: &Arc<SharedTracker>,
        completion_tasks: &mut JoinSet<()>,
    ) -> Result<(), PollError<A::Error>> {
        self.prepare_source(api, options, meta, start).await?;
        state.send_modify(|p| p.status = Status::Running);
        let default_interval = if options.timeout == 0 {
            Duration::from_secs(1)
        } else {
            Duration::from_millis(10)
        };
        let effective_interval = options.interval.unwrap_or(default_interval);
        let is_pipelined = options.ack_mode.is_pipelined();
        let pipeline_sem = options
            .ack_mode
            .max_in_flight()
            .map(|cap| Arc::new(Semaphore::new(cap)));
        let mut capacity = self.changes();
        let mut recovered = false;
        let mut delays = Backoff::default();
        loop {
            if self.is_closed() {
                return Err(PollError::Closed);
            }
            let _ = capacity.borrow_and_update();
            if let Some(sem) = &pipeline_sem
                && !options.ingress_only
                && sem.available_permits() == 0
            {
                let permit = select! {
                    biased;
                    () = self.closing() => return Err(PollError::Closed),
                    acquired = sem.acquire() => acquired.map_err(|_| PollError::Closed)?,
                };
                drop(permit);
                continue;
            }
            let sem_avail = pipeline_sem
                .as_ref()
                .map_or(usize::MAX, |sem| sem.available_permits());
            let limit = if options.ingress_only {
                sem_avail.min(usize::from(options.limit))
            } else {
                self.available()
                    .min(sem_avail)
                    .min(usize::from(options.limit))
            };
            if limit == 0 {
                capacity.changed().await.map_err(|_| PollError::Closed)?;
                continue;
            }
            let mut request = GetUpdates::new()
                .offset(state.borrow().offset)
                .limit(i64::try_from(limit).unwrap_or(100))
                .timeout(i64::from(options.timeout));
            if let Some(allowed) = &options.allowed {
                request = request.allowed_updates(allowed.clone());
            }
            match api.fetch(request).await {
                Ok(batch) => {
                    let batch_empty = batch.is_empty();
                    self.admit_batch(
                        batch,
                        state,
                        options,
                        tracker,
                        pipeline_sem.as_ref(),
                        completion_tasks,
                    )
                    .await?;
                    delays = Backoff::default();
                    recovered = false;
                    if !is_pipelined || batch_empty || options.interval.is_some() {
                        sleep(effective_interval).await;
                    }
                }
                Err(error) => match api.retry(&error) {
                    Retry::Conflict if !recovered => {
                        recovered = true;
                        loop {
                            match api.recover().await {
                                Ok(true) => break,
                                Ok(false) => return Err(PollError::Api(error)),
                                Err(failure) => match api.retry(&failure) {
                                    Retry::Stop | Retry::Conflict => {
                                        return Err(PollError::Api(failure));
                                    }
                                    policy => delays.pause(policy).await,
                                },
                            }
                        }
                    }
                    Retry::Conflict | Retry::Stop => return Err(PollError::Api(error)),
                    policy => delays.pause(policy).await,
                },
            }
        }
    }

    fn prepare_batch<X>(
        &self,
        updates: Vec<Update>,
        options: &Settings,
        tracker: &SharedTracker,
    ) -> Result<Vec<PendingEntry<K>>, PollError<X>> {
        let durable = options.durable.as_deref();
        let mut prepared = Vec::with_capacity(updates.len());
        for (index, update) in updates.into_iter().enumerate() {
            let id = update.update_id;
            let next = id.checked_add(1).ok_or(PollError::Overflow { index })?;
            let Some(scope) = self.run_early_filters(&update) else {
                prepared.push((next, PendingItem::Skipped));
                continue;
            };
            let ingress_key = durable.and_then(|ingress| ingress.blocking_key(&update));
            let item = if options.ingress_only
                && let Some(blocking_key) = ingress_key
            {
                PendingItem::IngressOnly {
                    blocking_key,
                    update: Box::new(update),
                }
            } else {
                let actor_key = self.key(&update).ok_or(PollError::Update {
                    index,
                    id,
                    reason: RejectReason::NoKey,
                })?;
                PendingItem::Actor {
                    actor_key,
                    ingress_key,
                    update: Box::new(update),
                    scope,
                    durably_admitted: false,
                }
            };
            prepared.push((next, item));
        }

        let start_seq = tracker.register_batch(prepared.iter().map(|(next, _)| *next));
        let entries = (start_seq..)
            .zip(prepared)
            .map(|(seq, (next_offset, item))| PendingEntry {
                next_offset,
                seq,
                item: Some(item),
            })
            .collect();
        Ok(entries)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "ordered batch admission loop preserving per-key FIFO order, semaphore bounds, durable ingress, and barrier/pipelined cursor semantics"
    )]
    async fn admit_batch<X>(
        &self,
        updates: Vec<Update>,
        state: &watch::Sender<Progress>,
        options: &Settings,
        tracker: &Arc<SharedTracker>,
        pipeline_sem: Option<&Arc<Semaphore>>,
        completion_tasks: &mut JoinSet<()>,
    ) -> Result<(), PollError<X>> {
        while completion_tasks.try_join_next().is_some() {}
        if updates.is_empty() {
            return Ok(());
        }

        let durable = options.durable.as_deref();
        let barrier_mode =
            matches!(options.ack_mode, PollingAckMode::OnCompleteBarrier) && !options.ingress_only;
        let batch_barrier = barrier_mode.then(|| Arc::new(BatchBarrier::new()));

        // Keep only this batch. Never fetch the tail again while another chat's
        // earlier turn is waiting. The cursor moves through the accepted prefix.
        let mut pending = self.prepare_batch(updates, options, tracker)?;
        let mut changed = self.changes();
        let mut first = 0;
        let mut backoff_step = 0usize;
        while first < pending.len() {
            let _ = changed.borrow_and_update();
            let mut blocked_keys: HashSet<String> = HashSet::new();
            let mut blocked_actors: HashSet<K> = HashSet::new();
            let mut advanced = false;
            let mut blocked_on_sem = false;
            let mut durable_full_or_unknown = false;
            for (index, entry) in pending.iter_mut().enumerate().skip(first) {
                let Some(mut item) = entry.item.take() else {
                    continue;
                };
                if matches!(item, PendingItem::Skipped) {
                    tracker.mark_completed(entry.seq);
                    advanced = true;
                    continue;
                }
                if item.is_blocked(&blocked_keys, &blocked_actors) {
                    entry.item = Some(item);
                    continue;
                }
                let permit: Option<OwnedSemaphorePermit> = if let Some(sem) = pipeline_sem {
                    let Ok(acquired) = Arc::clone(sem).try_acquire_owned() else {
                        entry.item = Some(item);
                        blocked_on_sem = true;
                        break;
                    };
                    Some(acquired)
                } else {
                    None
                };

                if let Some(ingress) = durable
                    && !item.is_durably_admitted()
                    && let Some(update_ref) = item.update()
                {
                    if !options.ingress_only {
                        if self.available() == 0 {
                            drop(permit);
                            entry.item = Some(item);
                            break;
                        }
                        if let PendingItem::Actor {
                            actor_key,
                            ingress_key,
                            ..
                        } = &item
                            && self.mailbox_is_full(actor_key)
                        {
                            drop(permit);
                            if let Some(key) = ingress_key {
                                blocked_keys.insert(key.clone());
                            }
                            blocked_actors.insert(actor_key.clone());
                            entry.item = Some(item);
                            continue;
                        }
                    }
                    let id = update_ref.update_id;
                    match ingress.admit(update_ref).await {
                        Ok(IngressAdmission::Accepted) => {
                            if options.ingress_only {
                                drop(permit);
                                tracker.mark_completed(entry.seq);
                                advanced = true;
                                continue;
                            }
                            item.mark_durably_admitted();
                        }
                        Ok(IngressAdmission::Duplicate | IngressAdmission::DuplicateSeq(_)) => {
                            // Already durably admitted earlier: do not launch a second turn.
                            drop(permit);
                            tracker.mark_completed(entry.seq);
                            advanced = true;
                            continue;
                        }
                        Ok(IngressAdmission::Full) => {
                            drop(permit);
                            item.mark_blocked(&mut blocked_keys, &mut blocked_actors);
                            entry.item = Some(item);
                            durable_full_or_unknown = true;
                            continue;
                        }
                        Ok(IngressAdmission::Unknown) if options.retry_unknown => {
                            // Break the pass early so shard-wide quorum loss does not serially
                            // stall on deadline for every remaining update in the batch.
                            drop(permit);
                            item.mark_blocked(&mut blocked_keys, &mut blocked_actors);
                            entry.item = Some(item);
                            durable_full_or_unknown = true;
                            break;
                        }
                        Ok(IngressAdmission::Unknown) => {
                            drop(permit);
                            return Err(PollError::DurableIngress {
                                index,
                                id,
                                detail: String::from("ambiguous durable ingress write outcome"),
                            });
                        }
                        Err(detail) => {
                            drop(permit);
                            return Err(PollError::DurableIngress { index, id, detail });
                        }
                    }
                }
                match item {
                    PendingItem::Skipped | PendingItem::IngressOnly { .. } => {
                        drop(permit);
                        tracker.mark_completed(entry.seq);
                        advanced = true;
                    }
                    PendingItem::Actor {
                        actor_key,
                        ingress_key,
                        update,
                        scope,
                        durably_admitted,
                    } => match self.admit_with_scope(actor_key.clone(), update, scope.clone()) {
                        Ok(ticket) => {
                            tracker.mark_in_flight(entry.seq);
                            let seq = entry.seq;
                            let tracker_ref = Arc::clone(tracker);
                            let barrier_guard = batch_barrier.as_ref().map(|barrier| {
                                barrier.add_one();
                                BarrierGuard(Arc::clone(barrier))
                            });
                            completion_tasks.spawn(async move {
                                let outcome = ticket.await;
                                if matches!(outcome, Err(TurnError::ActorStopped)) {
                                    tracker_ref.mark_aborted(seq);
                                } else {
                                    tracker_ref.mark_completed(seq);
                                }
                                drop(barrier_guard);
                                drop(permit);
                            });
                            advanced = true;
                        }
                        Err(rejected) => {
                            drop(permit);
                            match rejected.reason {
                                RejectReason::Full => {
                                    if let Some(key) = &ingress_key {
                                        blocked_keys.insert(key.clone());
                                    }
                                    blocked_actors.insert(actor_key.clone());
                                }
                                RejectReason::Capacity => {
                                    entry.item = Some(PendingItem::Actor {
                                        actor_key,
                                        ingress_key,
                                        update: rejected.update,
                                        scope,
                                        durably_admitted,
                                    });
                                    break;
                                }
                                reason => {
                                    return Err(PollError::Update {
                                        index,
                                        id: rejected.update.update_id,
                                        reason,
                                    });
                                }
                            }
                            entry.item = Some(PendingItem::Actor {
                                actor_key,
                                ingress_key,
                                update: rejected.update,
                                scope,
                                durably_admitted,
                            });
                        }
                    },
                }
            }
            let before = first;
            while first < pending.len() && pending[first].item.is_none() {
                first += 1;
            }
            if first > before {
                advanced = true;
                if !barrier_mode {
                    let next_offset = pending[first - 1].next_offset;
                    if let Some(ingress) = durable
                        && let Err(detail) = ingress.confirm_offset(next_offset).await
                    {
                        return Err(PollError::DurableIngress {
                            index: first - 1,
                            id: next_offset - 1,
                            detail,
                        });
                    }
                    state.send_modify(|p| p.offset = next_offset);
                }
            }
            if advanced {
                backoff_step = 0;
            }
            if first < pending.len() {
                if options.ingress_only {
                    let delay = INGRESS_BACKOFF_STEPS[backoff_step];
                    backoff_step = (backoff_step + 1).min(INGRESS_BACKOFF_STEPS.len() - 1);
                    sleep(delay).await;
                } else if blocked_on_sem {
                    if let Some(sem) = pipeline_sem {
                        let probe = select! {
                            biased;
                            () = self.closing() => return Err(PollError::Closed),
                            acquired = sem.acquire() => acquired.map_err(|_| PollError::Closed)?,
                        };
                        drop(probe);
                    }
                } else if durable_full_or_unknown {
                    let delay = INGRESS_BACKOFF_STEPS[backoff_step];
                    backoff_step = (backoff_step + 1).min(INGRESS_BACKOFF_STEPS.len() - 1);
                    select! {
                        biased;
                        res = changed.changed() => {
                            res.map_err(|_| PollError::Closed)?;
                        }
                        () = sleep(delay) => {}
                    }
                } else {
                    changed.changed().await.map_err(|_| PollError::Closed)?;
                }
            }
        }
        if let Some(barrier) = batch_barrier {
            barrier.wait().await;
            if let Some(last) = pending.last() {
                let next_offset = last.next_offset;
                if let Some(ingress) = durable
                    && let Err(detail) = ingress.confirm_offset(next_offset).await
                {
                    return Err(PollError::DurableIngress {
                        index: pending.len() - 1,
                        id: next_offset - 1,
                        detail,
                    });
                }
                state.send_modify(|p| p.offset = next_offset);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use relega_core::bot::Bot;
    use relega_core::session::by_chat;
    use serde_json::json;
    use tokio::task::yield_now;
    use tokio::time::{Instant, advance};

    use super::*;

    struct OneBatchFeed {
        batch: Mutex<Option<Vec<Update>>>,
        next_offsets: Arc<Mutex<Vec<i64>>>,
    }

    impl Execute<GetUpdates> for OneBatchFeed {
        type Error = &'static str;

        fn execute(
            &self,
            request: GetUpdates,
        ) -> impl Future<Output = Result<Vec<Update>, Self::Error>> + Send {
            let offset = request.offset.unwrap_or(0);
            self.next_offsets.lock().expect("offsets").push(offset);
            let batch = self.batch.lock().expect("batch").take().unwrap_or_default();
            ready(Ok(batch))
        }
    }

    struct StubClusterIngress {
        unknown_gate: Arc<AtomicBool>,
        admit_calls: Arc<Mutex<Vec<i64>>>,
        call_times: Arc<Mutex<Vec<Instant>>>,
        confirmed: Arc<AtomicUsize>,
    }

    impl DurableIngress for StubClusterIngress {
        fn blocking_key(&self, update: &Update) -> Option<String> {
            Some(format!("canonical:{}", update.update_id % 100))
        }

        fn admit<'a>(
            &'a self,
            update: &'a Update,
        ) -> IngressFuture<'a, Result<IngressAdmission, String>> {
            let id = update.update_id;
            self.admit_calls.lock().expect("calls").push(id);
            self.call_times.lock().expect("times").push(Instant::now());
            let unknown = self.unknown_gate.load(Ordering::SeqCst);
            Box::pin(async move {
                if unknown {
                    Ok(IngressAdmission::Unknown)
                } else {
                    Ok(IngressAdmission::Accepted)
                }
            })
        }

        fn confirm_offset(&self, next_offset: i64) -> IngressFuture<'_, Result<(), String>> {
            self.confirmed
                .store(usize::try_from(next_offset).unwrap_or(0), Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        }
    }

    #[tokio::test(start_paused = true)]
    async fn cluster_ingress_uses_blocking_key_skips_actor_key_and_breaks_early_on_unknown() {
        // InlineQuery and Poll have NO `by_chat` key, so `Actors` using `by_chat` would
        // abort with `RejectReason::NoKey` unless `blocking_key` bypasses `self.key`.
        let inline_query: Update = serde_json::from_value(json!({
            "update_id": 10,
            "inline_query": {
                "id": "iq1",
                "from": {"id": 7, "is_bot": false, "first_name": "Ada"},
                "query": "rust",
                "offset": ""
            }
        }))
        .expect("inline_query");
        let poll_upd: Update = serde_json::from_value(json!({
            "update_id": 11,
            "poll": {
                "id": "p1",
                "question": "?",
                "options": [],
                "total_voter_count": 0,
                "is_closed": false,
                "is_anonymous": true,
                "type": "regular",
                "allows_multiple_answers": false,
                "allows_revoting": false,
                "members_only": false
            }
        }))
        .expect("poll");
        let pre_checkout: Update = serde_json::from_value(json!({
            "update_id": 12,
            "pre_checkout_query": {
                "id": "pcq1",
                "from": {"id": 8, "is_bot": false, "first_name": "Bob"},
                "currency": "EUR",
                "total_amount": 100,
                "invoice_payload": "inv"
            }
        }))
        .expect("pre_checkout");

        let actors = Registry::new(Bot::<(), (), _>::new(()), || ())
            .session_key(by_chat)
            .start()
            .expect("actors");
        let offsets = Arc::new(Mutex::new(Vec::new()));
        let feed = OneBatchFeed {
            batch: Mutex::new(Some(vec![inline_query, poll_upd, pre_checkout])),
            next_offsets: Arc::clone(&offsets),
        };
        let unknown_gate = Arc::new(AtomicBool::new(true));
        let admit_calls = Arc::new(Mutex::new(Vec::new()));
        let call_times = Arc::new(Mutex::new(Vec::new()));
        let confirmed = Arc::new(AtomicUsize::new(0));
        let ingress = StubClusterIngress {
            unknown_gate: Arc::clone(&unknown_gate),
            admit_calls: Arc::clone(&admit_calls),
            call_times: Arc::clone(&call_times),
            confirmed: Arc::clone(&confirmed),
        };

        let mut poller = Polling::from_updates(feed, actors, |_| Retry::Stop)
            .timeout(0)
            .interval(Duration::from_millis(10))
            .cluster_ingress(ingress)
            .start()
            .expect("start poller");

        // Advance through multiple Unknown retries: each pass MUST stop at update 10 (early break!)
        // and back off exponentially: 25ms, 50ms, 100ms, 200ms, 400ms, 1000ms.
        yield_now().await;
        for step_ms in [25, 50, 100, 200, 400, 1000] {
            advance(Duration::from_millis(step_ms)).await;
            yield_now().await;
        }
        {
            let calls = admit_calls.lock().expect("calls");
            assert!(calls.len() >= 6, "expected >= 6 retries, got {calls:?}");
            assert!(
                calls.iter().all(|&id| id == 10),
                "Unknown on update 10 must break pass early without probing 11/12: {calls:?}"
            );
            let times = call_times.lock().expect("times");
            let deltas: Vec<u128> = times
                .windows(2)
                .map(|w| w[1].duration_since(w[0]).as_millis())
                .collect();
            assert_eq!(
                &deltas[..6],
                &[25, 50, 100, 200, 400, 1000],
                "exponential backoff steps mismatch: {deltas:?}"
            );
        }

        // Heal Unknown -> all 3 chatless updates (10, 11, 12) admit without NoKey abort!
        unknown_gate.store(false, Ordering::SeqCst);
        advance(Duration::from_secs(2)).await;
        yield_now().await;
        assert_eq!(poller.offset(), 13);
        assert_eq!(confirmed.load(Ordering::SeqCst), 13);

        poller.stop();
        poller.wait().await.expect("poller stopped cleanly");
    }

    #[test]
    fn completed_prefix_tracker_advances_strictly_across_contiguous_prefix() {
        let mut tracker = CompletedPrefixTracker::new(40);
        assert_eq!(tracker.completed_offset(), 40);
        assert_eq!(tracker.in_flight(), 0);

        // Register updates 41, 43, 44 (with gap 42).
        let s0 = tracker.register(42);
        let s1 = tracker.register(44);
        let s2 = tracker.register(45);
        tracker.mark_in_flight(s0);
        tracker.mark_in_flight(s1);
        tracker.mark_in_flight(s2);
        assert_eq!(tracker.in_flight(), 3);
        assert_eq!(tracker.completed_offset(), 40);

        // Out-of-order completion: last item finishes first -> watermark MUST stay at 40.
        assert_eq!(tracker.mark_completed(s2), 40);
        assert_eq!(tracker.in_flight(), 2);

        // Middle item finishes second -> watermark MUST still stay at 40.
        assert_eq!(tracker.mark_completed(s1), 40);
        assert_eq!(tracker.in_flight(), 1);

        // First item finishes -> contiguous prefix collapses straight to 45!
        assert_eq!(tracker.mark_completed(s0), 45);
        assert_eq!(tracker.in_flight(), 0);

        // Duplicate/idempotent completion on already popped sequence is a safe no-op.
        assert_eq!(tracker.mark_completed(s0), 45);
        assert_eq!(tracker.in_flight(), 0);
    }

    #[test]
    fn completed_prefix_tracker_respects_pending_unadmitted_holes_and_aborts() {
        let mut tracker = CompletedPrefixTracker::new(10);
        // Simulate head-of-line blocked batch: [10 (admitted), 11 (pending/full), 12 (admitted)].
        let base = tracker.register_batch([11, 12, 13]);
        tracker.mark_in_flight(base);
        tracker.mark_in_flight(base + 2);
        assert_eq!(tracker.in_flight(), 2);

        // 12 finishes first, then 10 finishes -> watermark stops at 11 because 11 is still Pending!
        assert_eq!(tracker.mark_completed(base + 2), 10);
        assert_eq!(tracker.mark_completed(base), 11);
        assert_eq!(tracker.in_flight(), 0);

        // Once 11 is admitted and completes, watermark collapses across 11 and 12 -> 13!
        tracker.mark_in_flight(base + 1);
        assert_eq!(tracker.in_flight(), 1);
        assert_eq!(tracker.mark_completed(base + 1), 13);
        assert_eq!(tracker.in_flight(), 0);

        // Skipped/duplicate entries complete directly from Pending without affecting in_flight.
        let s_skip = tracker.register(14);
        assert_eq!(tracker.mark_completed(s_skip), 14);
        assert_eq!(tracker.in_flight(), 0);

        // Aborted turn decrements in_flight but MUST NOT advance completed_offset past itself.
        let s_abort = tracker.register(15);
        let s_after = tracker.register(16);
        tracker.mark_in_flight(s_abort);
        tracker.mark_in_flight(s_after);
        assert_eq!(tracker.mark_completed(s_after), 14);
        tracker.mark_aborted(s_abort);
        assert_eq!(tracker.in_flight(), 0);
        assert_eq!(tracker.completed_offset(), 14);
    }

    #[test]
    fn completed_prefix_tracker_handles_lower_update_id_after_idle_reset() {
        let mut tracker = CompletedPrefixTracker::new(50);
        let s0 = tracker.register(51);
        let s1 = tracker.register(52);
        tracker.mark_in_flight(s0);
        tracker.mark_in_flight(s1);
        assert_eq!(tracker.mark_completed(s1), 50);
        assert_eq!(tracker.mark_completed(s0), 52);

        // Telegram resets update_id to 10 after long idle window.
        let s2 = tracker.register(11);
        tracker.mark_in_flight(s2);
        assert_eq!(tracker.mark_completed(s2), 11);
        assert_eq!(tracker.in_flight(), 0);
    }
}
