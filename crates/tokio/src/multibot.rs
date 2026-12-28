//! Multi-bot runtime hosting N Telegram bots inside one shared [`Registry`] with
//! composite `(BotId, K)` session isolation, typed [`ActiveBot<A>`] extraction,
//! dynamic add/remove via [`MultiBotPolling`] and [`MultiBotWebhook`], and shared
//! admission limits.

use std::collections::HashMap;
use std::fmt;
use std::hash::Hash;
use std::ops::Deref;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use relega_core::bot::{Context, Program};
use relega_core::router::{FromContext, Routable};
use relega_core::scope::TurnScope;
use relega_telegram_client::model::{BotFullInfo, Update};
use relega_telegram_client::requests::{DeleteWebhook, GetMe, GetUpdates};
use relega_telegram_client::{Execute, Request};
use serde_json::json;
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::sleep;
use tracing::warn;

use crate::lifecycle::{ActorLifecycle, NoopLifecycle};
use crate::registry::{Fresh, Loader};
use crate::webhook::{
    DEFAULT_HEALTH_PROBE_TIMEOUT, DEFAULT_MAX_BODY_BYTES, SecretToken, WebhookResponse,
};
use crate::{Actors, ConfigError, HealthStatus, Initialize, Registry, RejectReason, RuntimeEvent};

/// Strongly typed numeric Telegram bot identifier isolating actors across bots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BotId(pub i64);

impl BotId {
    /// Raw numeric Telegram bot user ID.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }
}

impl From<i64> for BotId {
    fn from(id: i64) -> Self {
        Self(id)
    }
}

impl From<BotId> for i64 {
    fn from(id: BotId) -> Self {
        id.0
    }
}

impl fmt::Display for BotId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Active bot client seeded into [`TurnScope`] per turn by [`MultiBotPolling`] and
/// [`MultiBotWebhook`].
///
/// Implements [`Execute<R>`] directly with static dispatch (no dynamic dispatch overhead)
/// and [`FromContext`] so handlers extract `bot: ActiveBot<A>` alongside normal matchers.
pub struct ActiveBot<A> {
    bot_id: BotId,
    client: A,
}

impl<A: Clone> Clone for ActiveBot<A> {
    fn clone(&self) -> Self {
        Self {
            bot_id: self.bot_id,
            client: self.client.clone(),
        }
    }
}

impl<A> fmt::Debug for ActiveBot<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActiveBot")
            .field("bot_id", &self.bot_id)
            .finish_non_exhaustive()
    }
}

impl<A> ActiveBot<A> {
    /// Wrap a concrete bot client with its [`BotId`].
    #[must_use]
    pub const fn new(bot_id: BotId, client: A) -> Self {
        Self { bot_id, client }
    }

    /// Identifier of the bot that received the current update.
    #[must_use]
    pub const fn bot_id(&self) -> BotId {
        self.bot_id
    }

    /// Borrow the underlying concrete bot client.
    #[must_use]
    pub const fn client(&self) -> &A {
        &self.client
    }

    /// Consume into the underlying client.
    #[must_use]
    pub fn into_client(self) -> A {
        self.client
    }

    /// Read an [`ActiveBot<A>`] from `scope` without panicking.
    #[must_use]
    pub fn from_scope(scope: &TurnScope) -> Option<Self>
    where
        A: Clone + Send + Sync + 'static,
    {
        scope.get::<Self>()
    }
}

impl<A> Deref for ActiveBot<A> {
    type Target = A;

    fn deref(&self) -> &Self::Target {
        &self.client
    }
}

impl<A, R> Execute<R> for ActiveBot<A>
where
    R: Request,
    A: Execute<R>,
{
    type Error = A::Error;

    fn execute(&self, request: R) -> impl Future<Output = Result<R::Output, Self::Error>> + Send {
        self.client.execute(request)
    }
}

impl<S, D, U, A> FromContext<S, D, U> for ActiveBot<A>
where
    U: Routable,
    A: Clone + Send + Sync + 'static,
{
    fn from_context(ctx: &Context<'_, S, D, U>, _: &U::Message) -> Self {
        ctx.scope()
            .get::<Self>()
            .expect("ActiveBot<A> was not seeded in TurnScope; dispatch via MultiBotPolling or MultiBotWebhook")
    }
}

/// Non-panicking [`FromContext`] extractor returning `None` outside a multi-bot turn.
#[derive(Clone, Debug)]
pub struct MaybeActiveBot<A>(pub Option<ActiveBot<A>>);

impl<S, D, U, A> FromContext<S, D, U> for MaybeActiveBot<A>
where
    U: Routable,
    A: Clone + Send + Sync + 'static,
{
    fn from_context(ctx: &Context<'_, S, D, U>, _: &U::Message) -> Self {
        Self(ctx.scope().get::<ActiveBot<A>>())
    }
}

/// Type alias for a single shared multi-bot [`Registry`] route placeholder.
pub type MultiBotRoute<K> = fn(&Update) -> Option<(BotId, K)>;

fn multi_bot_no_default_key<K>(_: &Update) -> Option<(BotId, K)> {
    None
}

/// Construct a single shared [`Registry`] whose actors are isolated by `(BotId, K)`.
///
/// Configure limits (`max_in_flight`, `max_actors`, `mailbox_capacity`, `early_filter`,
/// `with_draft_registry`, etc.) once on the returned [`Registry`], call `.start()?`, and
/// attach it to [`MultiBotPolling`] or [`MultiBotWebhook`].
pub fn multi_bot_registry<P, I, K>(
    program: P,
    create: I,
) -> Registry<P, Fresh<I>, MultiBotRoute<K>, Update> {
    Registry::keyed(program, create, multi_bot_no_default_key::<K>)
}

/// Construct a single shared multi-bot [`Registry`] with an async session loader taking `(BotId, K)`.
pub fn multi_bot_registry_with_loader<P, I, K>(
    program: P,
    load: I,
) -> Registry<P, Loader<I>, MultiBotRoute<K>, Update> {
    Registry::keyed_with_loader(program, load, multi_bot_no_default_key::<K>)
}

/// Shared bot roster storing active clients and cached [`BotFullInfo`] by [`BotId`].
pub struct BotManager<A> {
    entries: Arc<RwLock<HashMap<BotId, BotEntry<A>>>>,
}

struct BotEntry<A> {
    client: A,
    info: Option<BotFullInfo>,
}

impl<A> Clone for BotManager<A> {
    fn clone(&self) -> Self {
        Self {
            entries: Arc::clone(&self.entries),
        }
    }
}

impl<A> Default for BotManager<A> {
    fn default() -> Self {
        Self {
            entries: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

impl<A> fmt::Debug for BotManager<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self
            .entries
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        f.debug_struct("BotManager").field("count", &count).finish()
    }
}

impl<A: Clone> BotManager<A> {
    /// Create an empty [`BotManager`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register or replace a bot client and optional [`BotFullInfo`].
    pub fn add(&self, bot_id: BotId, client: A, info: Option<BotFullInfo>) {
        self.entries
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(bot_id, BotEntry { client, info });
    }

    /// Remove a registered bot. Returns `true` if it was present.
    pub fn remove(&self, bot_id: BotId) -> bool {
        self.entries
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&bot_id)
            .is_some()
    }

    /// Look up an [`ActiveBot<A>`] handle by [`BotId`].
    #[must_use]
    pub fn get(&self, bot_id: BotId) -> Option<ActiveBot<A>> {
        self.entries
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&bot_id)
            .map(|entry| ActiveBot::new(bot_id, entry.client.clone()))
    }

    /// Look up cached [`BotFullInfo`] for `bot_id`.
    #[must_use]
    pub fn bot_info(&self, bot_id: BotId) -> Option<BotFullInfo> {
        self.entries
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&bot_id)
            .and_then(|entry| entry.info.clone())
    }

    /// List all currently registered [`BotId`]s.
    #[must_use]
    pub fn bot_ids(&self) -> Vec<BotId> {
        self.entries
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .copied()
            .collect()
    }

    /// Number of currently registered bots.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Whether zero bots are registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

// ---------------------------------------------------------------------------
// Multi-bot Polling
// ---------------------------------------------------------------------------

/// Configuration shared across pollers managed by [`MultiBotPolling`].
#[derive(Clone, Debug)]
pub struct MultiBotPollingConfig {
    /// Long-polling timeout in seconds (`getUpdates.timeout`, default `30`).
    pub timeout_secs: u16,
    /// Maximum updates per `getUpdates` call (`1..=100`, default `100`).
    pub limit: u8,
    /// Pause between successful polling cycles (default `10 ms`).
    pub interval: Duration,
    /// Call `deleteWebhook` on each added bot before starting its polling loop (default `true`).
    pub delete_webhook_on_start: bool,
}

impl Default for MultiBotPollingConfig {
    fn default() -> Self {
        Self {
            timeout_secs: 30,
            limit: 100,
            interval: Duration::from_millis(10),
            delete_webhook_on_start: true,
        }
    }
}

struct PollerSlot {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

type MultiActors<P, I, R, K, S, E, D, L = NoopLifecycle> =
    Actors<Registry<P, I, R, Update, (), L>, (BotId, K), S, E, D, Update, ()>;

/// Dynamic multi-bot long-polling supervisor sharing one [`Actors`] registry.
///
/// Each added bot runs an independent `getUpdates` task; all bots share the registry's
/// `max_in_flight`, `max_actors`, and `mailbox_capacity` while isolating actors under
/// `(BotId, K)` and seeding [`ActiveBot<A>`] + [`BotFullInfo`] into [`TurnScope`].
pub struct MultiBotPolling<A, P, I, R, K, S, E, D, FK, L = NoopLifecycle> {
    actors: MultiActors<P, I, R, K, S, E, D, L>,
    key_fn: Arc<FK>,
    config: MultiBotPollingConfig,
    runtime: Handle,
    manager: BotManager<A>,
    pollers: Arc<Mutex<HashMap<BotId, PollerSlot>>>,
}

impl<A, P, I, R, K, S, E, D, FK, L> Clone for MultiBotPolling<A, P, I, R, K, S, E, D, FK, L> {
    fn clone(&self) -> Self {
        Self {
            actors: self.actors.clone(),
            key_fn: Arc::clone(&self.key_fn),
            config: self.config.clone(),
            runtime: self.runtime.clone(),
            manager: self.manager.clone(),
            pollers: Arc::clone(&self.pollers),
        }
    }
}

impl<A, P, I, R, K, S, E, D, FK, L> fmt::Debug for MultiBotPolling<A, P, I, R, K, S, E, D, FK, L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let active_bots = self
            .pollers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        f.debug_struct("MultiBotPolling")
            .field("active_bots", &active_bots)
            .finish_non_exhaustive()
    }
}

impl<A, P, I, R, K, S, E, D, FK, L> MultiBotPolling<A, P, I, R, K, S, E, D, FK, L>
where
    A: Execute<GetUpdates>
        + Execute<GetMe, Error = <A as Execute<GetUpdates>>::Error>
        + Execute<DeleteWebhook, Error = <A as Execute<GetUpdates>>::Error>
        + Clone
        + Send
        + Sync
        + 'static,
    <A as Execute<GetUpdates>>::Error: fmt::Display + Send + 'static,
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<(BotId, K), S, E> + 'static,
    R: Fn(&Update) -> Option<(BotId, K)> + Send + Sync + 'static,
    L: ActorLifecycle<(BotId, K), S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    FK: Fn(&Update) -> Option<K> + Send + Sync + 'static,
{
    /// Create a multi-bot polling supervisor attached to a shared `(BotId, K)` registry.
    pub fn new(
        actors: MultiActors<P, I, R, K, S, E, D, L>,
        key_fn: FK,
        config: MultiBotPollingConfig,
    ) -> Result<Self, ConfigError> {
        let runtime = Handle::try_current().map_err(|_| ConfigError::MissingRuntime)?;
        Ok(Self {
            actors,
            key_fn: Arc::new(key_fn),
            config,
            runtime,
            manager: BotManager::new(),
            pollers: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Borrow the underlying [`BotManager`].
    #[must_use]
    pub const fn manager(&self) -> &BotManager<A> {
        &self.manager
    }

    /// List [`BotId`]s with currently running pollers.
    #[must_use]
    pub fn bot_ids(&self) -> Vec<BotId> {
        self.pollers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .copied()
            .collect()
    }

    /// Dynamically add (or replace) a bot and immediately start its polling loop.
    pub fn add_bot(&self, bot_id: BotId, client: A, initial_info: Option<BotFullInfo>) {
        self.manager
            .add(bot_id, client.clone(), initial_info.clone());

        let (stop_tx, stop_rx) = watch::channel(false);
        let task = self.runtime.spawn(Self::run_bot_loop(
            bot_id,
            client,
            initial_info,
            self.actors.clone(),
            Arc::clone(&self.key_fn),
            self.config.clone(),
            self.manager.clone(),
            stop_rx,
        ));

        let previous = self
            .pollers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                bot_id,
                PollerSlot {
                    stop: stop_tx,
                    task,
                },
            );
        if let Some(prev) = previous {
            let _ = prev.stop.send(true);
            prev.task.abort();
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "spawns independent per-bot polling task with owned handles"
    )]
    async fn run_bot_loop(
        bot_id: BotId,
        client: A,
        initial_info: Option<BotFullInfo>,
        actors: MultiActors<P, I, R, K, S, E, D, L>,
        key_fn: Arc<FK>,
        config: MultiBotPollingConfig,
        manager: BotManager<A>,
        mut stop_rx: watch::Receiver<bool>,
    ) {
        let bot_info = match initial_info {
            Some(info) => Some(info),
            None => match client.execute(GetMe::new()).await {
                Ok(info) => {
                    manager.add(bot_id, client.clone(), Some(info.clone()));
                    Some(info)
                }
                Err(err) => {
                    warn!(bot_id = bot_id.0, error = %err, "multi-bot getMe failed");
                    None
                }
            },
        };
        if config.delete_webhook_on_start
            && let Err(err) = client.execute(DeleteWebhook::new()).await
        {
            warn!(bot_id = bot_id.0, error = %err, "multi-bot deleteWebhook failed");
        }

        let mut offset = 0_i64;
        let limit = i64::from(config.limit.clamp(1, 100));
        let timeout = i64::from(config.timeout_secs);
        loop {
            if *stop_rx.borrow() || actors.is_closed() {
                break;
            }
            let req = GetUpdates::new()
                .offset(offset)
                .limit(limit)
                .timeout(timeout);
            let batch = tokio::select! {
                biased;
                _ = stop_rx.changed() => break,
                res = client.execute(req) => res,
            };
            let updates = match batch {
                Ok(list) => list,
                Err(err) => {
                    warn!(bot_id = bot_id.0, error = %err, "multi-bot getUpdates failed");
                    tokio::select! {
                        biased;
                        _ = stop_rx.changed() => break,
                        () = sleep(Duration::from_secs(1)) => continue,
                    }
                }
            };
            for update in updates {
                let next_offset = update.update_id.saturating_add(1);
                if !Self::dispatch_update(
                    bot_id,
                    &client,
                    bot_info.as_ref(),
                    &actors,
                    &*key_fn,
                    update,
                    &mut stop_rx,
                )
                .await
                {
                    return;
                }
                if next_offset > offset {
                    offset = next_offset;
                }
            }
            if !config.interval.is_zero() {
                tokio::select! {
                    biased;
                    _ = stop_rx.changed() => break,
                    () = sleep(config.interval) => {}
                }
            }
        }
    }

    async fn dispatch_update(
        bot_id: BotId,
        client: &A,
        bot_info: Option<&BotFullInfo>,
        actors: &MultiActors<P, I, R, K, S, E, D, L>,
        key_fn: &FK,
        update: Update,
        stop_rx: &mut watch::Receiver<bool>,
    ) -> bool {
        let Some(scope) = actors.run_early_filters(&update) else {
            return true;
        };
        scope.insert(ActiveBot::new(bot_id, client.clone()));
        if let Some(info) = bot_info {
            scope.insert(info.clone());
        }
        let Some(inner_key) = (key_fn)(&update) else {
            return true;
        };
        let mut pending = Box::new(update);
        loop {
            match actors.admit_with_scope((bot_id, inner_key.clone()), pending, scope.clone()) {
                Ok(ticket) => {
                    drop(ticket);
                    return true;
                }
                Err(rejected)
                    if matches!(rejected.reason, RejectReason::Full | RejectReason::Capacity) =>
                {
                    pending = rejected.update;
                    tokio::select! {
                        biased;
                        _ = stop_rx.changed() => return false,
                        () = sleep(Duration::from_millis(10)) => {}
                    }
                }
                Err(_) => return true,
            }
        }
    }

    /// Dynamically stop and remove a running bot poller. Returns `true` if removed.
    pub fn remove_bot(&self, bot_id: BotId) -> bool {
        let _ = self.manager.remove(bot_id);
        let removed = self
            .pollers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&bot_id);
        if let Some(slot) = removed {
            let _ = slot.stop.send(true);
            slot.task.abort();
            true
        } else {
            false
        }
    }

    /// Stop all running bot pollers and gracefully drain the shared [`Actors`] registry.
    pub async fn shutdown(&self, grace: Duration) -> bool {
        let drained: Vec<PollerSlot> = {
            let mut guard = self.pollers.lock().unwrap_or_else(PoisonError::into_inner);
            guard.drain().map(|(_, slot)| slot).collect()
        };
        for slot in &drained {
            let _ = slot.stop.send(true);
            slot.task.abort();
        }
        for slot in drained {
            let _ = slot.task.await;
        }
        self.actors.shutdown(grace).await
    }
}

// ---------------------------------------------------------------------------
// Multi-bot Webhook
// ---------------------------------------------------------------------------

/// Configuration for [`MultiBotWebhook`].
#[derive(Clone, Debug)]
pub struct MultiBotWebhookConfig {
    /// Base HTTP mount path (for example `"/telegram/webhook"`, serving `POST {base_path}/{bot_id}`).
    pub base_path: String,
    /// Health probe HTTP mount path (default `"/healthz"`).
    pub health_path: String,
    /// Optional shared fallback secret token used for bots added without a dedicated secret.
    pub shared_secret: Option<SecretToken>,
    /// Maximum accepted HTTP request body size in bytes (default `4_000_000`).
    pub max_body_bytes: usize,
    /// Timeout for `GET /healthz` registry probes (default `1s`).
    pub health_probe_timeout: Duration,
}

impl Default for MultiBotWebhookConfig {
    fn default() -> Self {
        Self {
            base_path: String::from("/telegram/webhook"),
            health_path: String::from("/healthz"),
            shared_secret: None,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            health_probe_timeout: DEFAULT_HEALTH_PROBE_TIMEOUT,
        }
    }
}

impl MultiBotWebhookConfig {
    /// Create a multi-bot webhook config rooted at `base_path`.
    #[must_use]
    pub fn new(base_path: impl Into<String>) -> Self {
        Self {
            base_path: base_path.into(),
            ..Self::default()
        }
    }

    /// Set an optional shared fallback secret token.
    #[must_use]
    pub fn shared_secret(mut self, secret: SecretToken) -> Self {
        self.shared_secret = Some(secret);
        self
    }

    /// Override the health probe path.
    #[must_use]
    pub fn health_path(mut self, path: impl Into<String>) -> Self {
        self.health_path = path.into();
        self
    }

    /// Override maximum request body bytes.
    #[must_use]
    pub const fn max_body_bytes(mut self, bytes: usize) -> Self {
        self.max_body_bytes = bytes;
        self
    }
}

struct WebhookBotEntry<A> {
    client: A,
    secret: Option<SecretToken>,
    info: Option<BotFullInfo>,
}

struct MultiBotWebhookInner<A, P, I, R, K, S, E, D, FK, L = NoopLifecycle> {
    actors: MultiActors<P, I, R, K, S, E, D, L>,
    key_fn: FK,
    base_path: String,
    health_path: String,
    shared_secret: Option<SecretToken>,
    max_body_bytes: usize,
    health_probe_timeout: Duration,
    bots: RwLock<HashMap<BotId, WebhookBotEntry<A>>>,
}

/// Framework-agnostic multi-bot webhook dispatcher routing `POST {base_path}/{bot_id}` into
/// one shared `(BotId, K)` [`Actors`] registry with per-bot constant-time secret verification.
pub struct MultiBotWebhook<A, P, I, R, K, S, E, D, FK, L = NoopLifecycle> {
    #[expect(
        clippy::type_complexity,
        reason = "mirrors concrete Registry/Actors type parameters for zero-overhead static dispatch"
    )]
    inner: Arc<MultiBotWebhookInner<A, P, I, R, K, S, E, D, FK, L>>,
}

impl<A, P, I, R, K, S, E, D, FK, L> Clone for MultiBotWebhook<A, P, I, R, K, S, E, D, FK, L> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<A, P, I, R, K, S, E, D, FK, L> fmt::Debug for MultiBotWebhook<A, P, I, R, K, S, E, D, FK, L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MultiBotWebhook")
            .field("base_path", &self.inner.base_path)
            .field("health_path", &self.inner.health_path)
            .finish_non_exhaustive()
    }
}

impl<A, P, I, R, K, S, E, D, FK, L> MultiBotWebhook<A, P, I, R, K, S, E, D, FK, L>
where
    A: Clone + Send + Sync + 'static,
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<(BotId, K), S, E> + 'static,
    R: Fn(&Update) -> Option<(BotId, K)> + Send + Sync + 'static,
    L: ActorLifecycle<(BotId, K), S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    FK: Fn(&Update) -> Option<K> + Send + Sync + 'static,
{
    /// Open a multi-bot webhook dispatcher sharing `actors`.
    pub fn new(
        actors: MultiActors<P, I, R, K, S, E, D, L>,
        key_fn: FK,
        config: MultiBotWebhookConfig,
    ) -> Result<Self, ConfigError> {
        if config.base_path.is_empty() || !config.base_path.starts_with('/') {
            return Err(ConfigError::InvalidWebhook(
                "multi-bot base_path must start with '/'",
            ));
        }
        if config.health_path.is_empty() || !config.health_path.starts_with('/') {
            return Err(ConfigError::InvalidWebhook(
                "health_path must start with '/'",
            ));
        }
        if config.max_body_bytes == 0 {
            return Err(ConfigError::InvalidWebhook(
                "max_body_bytes must be positive",
            ));
        }
        let base_path = config.base_path.trim_end_matches('/').to_owned();
        Ok(Self {
            inner: Arc::new(MultiBotWebhookInner {
                actors,
                key_fn,
                base_path,
                health_path: config.health_path,
                shared_secret: config.shared_secret,
                max_body_bytes: config.max_body_bytes,
                health_probe_timeout: config.health_probe_timeout,
                bots: RwLock::new(HashMap::new()),
            }),
        })
    }

    /// Configured base path (without trailing slash) for `POST {base_path}/{bot_id}`.
    #[must_use]
    pub fn base_path(&self) -> &str {
        &self.inner.base_path
    }

    /// Configured health probe path (`GET`).
    #[must_use]
    pub fn health_path(&self) -> &str {
        &self.inner.health_path
    }

    /// Configured maximum accepted body size in bytes.
    #[must_use]
    pub fn max_body_bytes(&self) -> usize {
        self.inner.max_body_bytes
    }

    /// Dynamically register (or update) a bot with its dedicated [`SecretToken`].
    pub fn add_bot(
        &self,
        bot_id: BotId,
        client: A,
        secret_token: SecretToken,
        bot_info: Option<BotFullInfo>,
    ) {
        self.inner
            .bots
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                bot_id,
                WebhookBotEntry {
                    client,
                    secret: Some(secret_token),
                    info: bot_info,
                },
            );
    }

    /// Dynamically register a bot relying on the configured `shared_secret` fallback.
    ///
    /// # Errors
    /// Returns [`ConfigError::InvalidWebhook`] if no `shared_secret` was configured.
    pub fn add_bot_with_shared_secret(
        &self,
        bot_id: BotId,
        client: A,
        bot_info: Option<BotFullInfo>,
    ) -> Result<(), ConfigError> {
        if self.inner.shared_secret.is_none() {
            return Err(ConfigError::InvalidWebhook(
                "shared_secret must be configured to register a bot without a per-bot secret",
            ));
        }
        self.inner
            .bots
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                bot_id,
                WebhookBotEntry {
                    client,
                    secret: None,
                    info: bot_info,
                },
            );
        Ok(())
    }

    /// Dynamically remove a registered bot. Returns `true` if it was present.
    pub fn remove_bot(&self, bot_id: BotId) -> bool {
        self.inner
            .bots
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&bot_id)
            .is_some()
    }

    /// List all currently registered [`BotId`]s.
    #[must_use]
    pub fn bot_ids(&self) -> Vec<BotId> {
        self.inner
            .bots
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .copied()
            .collect()
    }

    /// Verify `X-Telegram-Bot-Api-Secret-Token` for `bot_id` in constant time **before**
    /// reading request body bytes.
    ///
    /// Returns:
    /// - `None` if `bot_id` is unknown (adapter should respond `404 Not Found`),
    /// - `Some(true)` if the secret matched,
    /// - `Some(false)` if missing or invalid (adapter should respond `401 Unauthorized`).
    #[must_use]
    pub fn verify_secret(&self, bot_id: BotId, header_value: Option<&str>) -> Option<bool> {
        let bots = self
            .inner
            .bots
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = bots.get(&bot_id)?;
        let expected = entry
            .secret
            .as_ref()
            .or(self.inner.shared_secret.as_ref())?;
        Some(header_value.is_some_and(|candidate| expected.verify_constant_time(candidate)))
    }

    /// Record an HTTP-layer rejection (`401`, `403`, `404`, `413`, `400`) in runtime telemetry.
    pub fn record_http_rejection(&self, status_code: u16) {
        self.inner
            .actors
            .emit_telemetry(&RuntimeEvent::WebhookOutcome {
                status_code,
                duplicate: false,
                used_reply: false,
            });
    }

    /// Serve `GET {health_path}` reflecting the shared registry's health and bot count.
    pub async fn health(&self) -> WebhookResponse {
        let report = self
            .inner
            .actors
            .health(self.inner.health_probe_timeout)
            .await;
        let status_label = match report.status {
            HealthStatus::Healthy => "healthy",
            HealthStatus::Draining => "draining",
            HealthStatus::Overloaded => "overloaded",
            HealthStatus::Unavailable => "unavailable",
        };
        let bots = self
            .inner
            .bots
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        let payload = json!({
            "status": status_label,
            "bots": bots,
            "sessions": report.sessions,
            "in_flight": report.in_flight,
            "limit": report.limit,
        });
        let body = serde_json::to_vec(&payload).unwrap_or_default();
        WebhookResponse::json(report.http_status_code(), body)
    }

    /// Parse, validate, and dispatch one webhook body addressed to `bot_id`.
    pub fn handle_body(&self, bot_id: BotId, raw_body: &[u8]) -> WebhookResponse {
        if raw_body.len() > self.inner.max_body_bytes {
            self.record_http_rejection(413);
            return WebhookResponse::empty(413);
        }
        let bot_snapshot = {
            let bots = self
                .inner
                .bots
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            bots.get(&bot_id)
                .map(|entry| (entry.client.clone(), entry.info.clone()))
        };
        let Some((client, info)) = bot_snapshot else {
            self.record_http_rejection(404);
            return WebhookResponse::empty(404);
        };
        let Ok(update) = serde_json::from_slice::<Update>(raw_body) else {
            self.record_http_rejection(400);
            return WebhookResponse::empty(400);
        };
        if update.event().is_err() {
            self.record_http_rejection(400);
            return WebhookResponse::empty(400);
        }
        if self.inner.actors.is_closed() {
            self.record_http_rejection(503);
            return WebhookResponse::empty(503);
        }

        let Some(scope) = self.inner.actors.run_early_filters(&update) else {
            self.inner
                .actors
                .emit_telemetry(&RuntimeEvent::WebhookOutcome {
                    status_code: 200,
                    duplicate: false,
                    used_reply: false,
                });
            return WebhookResponse::empty(200);
        };
        scope.insert(ActiveBot::new(bot_id, client));
        if let Some(bot_info) = info {
            scope.insert(bot_info);
        }

        let Some(inner_key) = (self.inner.key_fn)(&update) else {
            self.inner
                .actors
                .emit_telemetry(&RuntimeEvent::WebhookOutcome {
                    status_code: 200,
                    duplicate: false,
                    used_reply: false,
                });
            return WebhookResponse::empty(200);
        };

        let status =
            match self
                .inner
                .actors
                .admit_with_scope((bot_id, inner_key), Box::new(update), scope)
            {
                Ok(ticket) => {
                    drop(ticket);
                    200
                }
                Err(rejected)
                    if matches!(
                        rejected.reason,
                        RejectReason::Full
                            | RejectReason::Capacity
                            | RejectReason::ActorLimit
                            | RejectReason::RestartLimit
                            | RejectReason::HopLimit
                            | RejectReason::Closed
                    ) =>
                {
                    503
                }
                Err(_) => 200,
            };
        self.inner
            .actors
            .emit_telemetry(&RuntimeEvent::WebhookOutcome {
                status_code: status,
                duplicate: false,
                used_reply: false,
            });
        WebhookResponse::empty(status)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use relega_core::bot::{Bot, Change, Program};
    use relega_core::router::{Router, State, Text, text};
    use relega_core::session::by_chat;
    use relega_telegram_client::requests::SendMessage;
    use relega_testing::factory::Factory;
    use relega_testing::mock::{self, MockClient};

    use super::*;

    #[tokio::test]
    async fn multi_bot_webhook_isolates_actors_by_bot_id_and_seeds_active_bot() {
        let (client_a, calls_a) = mock::interactive_client();
        let (client_b, calls_b) = mock::interactive_client();
        let turns = Arc::new(AtomicUsize::new(0));
        let turns_hook = Arc::clone(&turns);

        let router = Router::<usize, String, ()>::new().on(
            text(),
            move |msg: Text, bot: ActiveBot<MockClient>, State(count): State<usize>| {
                let turns = Arc::clone(&turns_hook);
                async move {
                    let next = count + 1;
                    let _ = bot
                        .execute(SendMessage::new(
                            42,
                            format!("bot={}:count={next}:{}", bot.bot_id(), msg.0),
                        ))
                        .await
                        .map_err(|e| e.to_string())?;
                    turns.fetch_add(1, Ordering::SeqCst);
                    Ok(Change::Set(next))
                }
            },
        );
        let program = Bot::new(()).plugin(router);
        let actors = multi_bot_registry(program, || 0_usize)
            .start()
            .expect("start shared multi-bot registry");
        let webhook =
            MultiBotWebhook::new(actors.clone(), by_chat, MultiBotWebhookConfig::default())
                .expect("webhook");

        let sec_a = SecretToken::try_new("secret_a").expect("sec a");
        let sec_b = SecretToken::try_new("secret_b").expect("sec b");
        webhook.add_bot(BotId(101), client_a, sec_a, None);
        webhook.add_bot(BotId(202), client_b, sec_b, None);

        assert_eq!(webhook.verify_secret(BotId(999), Some("secret_a")), None);
        assert_eq!(
            webhook.verify_secret(BotId(101), Some("wrong")),
            Some(false)
        );
        assert_eq!(
            webhook.verify_secret(BotId(101), Some("secret_a")),
            Some(true)
        );

        let factory = Factory {
            chat_id: 42,
            ..Factory::default()
        };
        let u1 = serde_json::to_vec(&factory.text(1, "hello")).expect("json");
        let u2 = serde_json::to_vec(&factory.text(2, "world")).expect("json");

        // Same chat_id=42 on Bot 101 and Bot 202 must maintain independent session counts!
        assert_eq!(webhook.handle_body(BotId(101), &u1).status, 200);
        assert_eq!(webhook.handle_body(BotId(202), &u1).status, 200);
        assert_eq!(webhook.handle_body(BotId(101), &u2).status, 200);

        assert!(actors.shutdown(Duration::from_secs(2)).await);
        assert_eq!(turns.load(Ordering::SeqCst), 3);

        let msgs_a: Vec<String> = calls_a
            .snapshot()
            .into_iter()
            .map(|c| c.body["text"].as_str().unwrap_or("").to_owned())
            .collect();
        let msgs_b: Vec<String> = calls_b
            .snapshot()
            .into_iter()
            .map(|c| c.body["text"].as_str().unwrap_or("").to_owned())
            .collect();
        assert_eq!(msgs_a, ["bot=101:count=1:hello", "bot=101:count=2:world"]);
        assert_eq!(msgs_b, ["bot=202:count=1:hello"]);
    }
}
