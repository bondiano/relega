//! Cluster Telegram webhook and long-polling ingress bridge over
//! [`relega_cluster_net::ClusterNode`].
//!
//! Keeps `relega-cluster-net` completely free of Telegram dependencies while giving
//! Telegram bots:
//! - Lossless canonical mapping from `(bot_id, SessionKey)` (with optional forum topic
//!   isolation and configurable [`KeyMode`]) to versioned [`ChatKey`] and deterministic
//!   shard routing via [`relega_cluster_net::shard_for_key`].
//! - Multi-node cluster Webhook ingress (`AckBoundary::ClusterLogged`) on a bot-wide
//!   `ReceiptScope::Bot` partition (`NodeConfig::entity_scope = false`): confirmed
//!   duplicates return HTTP `200` even when the chat inbox is full or after the turn
//!   finishes; new events return `503` on lost quorum, full inbox, or uncertain write
//!   outcome; `/healthz` probes the backing cluster node; outbound Bot API calls go
//!   strictly through the replicated intent log (`Command::Finish` + [`ExternalDeliveryWorker`]).
//! - Single-receiver cluster Polling ingress (`Polling::cluster_ingress`) that owns
//!   only the bot `offset` cursor, never emits [`Command::Claim`] on chats, aligns
//!   per-key backpressure via [`DurableIngress::blocking_key`], tolerates per-chat
//!   backpressure without advancing past blocked updates, and recovers cleanly after
//!   restart without a saved `offset` by matching existing cluster receipts.
//! - Real Bot API [`TelegramBotApiReceiver`] (`supports_dedup() == false` for non-idempotent
//!   `sendMessage`), explicit operator reconciliation via
//!   [`ClusterTelegramWorker::reconcile_unknown_effect`], and pure transition collection
//!   helpers ([`TelegramTurnEffects`], [`collect_turn_intents`]).

use std::fmt::{self, Write as _};
use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io::{self, Write as _};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::Duration;

use relega_cluster::{ChatKey, Command, Outcome, Owner, Rejection, Ticket};
use relega_cluster_net::{
    ClusterError, ClusterNode, DeliveryError, DeliveryId, DeliveryOutcome, EffectReceiver,
    ExternalDeliveryWorker, PeerState, ReconcileRequest, Reconciliation, ReconciliationAuth,
    shard_for_key,
};
use relega_core::middleware::CatchUnwind;
use relega_core::scene::Transition;
use relega_core::session::{Sender, SessionKey, by_chat, by_chat_and_sender, by_user};
use relega_core::update::UpdateView;
use relega_telegram_client::model::Update;
use relega_telegram_client::requests::{
    AnswerCallbackQuery, AnswerInlineQuery, AnswerPreCheckoutQuery, AnswerShippingQuery,
    AnswerWebAppQuery, ApproveChatJoinRequest, BanChatMember, BanChatSenderChat, CloseForumTopic,
    CloseGeneralForumTopic, CopyMessage, CopyMessages, CreateForumTopic, DeclineChatJoinRequest,
    DeleteBusinessMessages, DeleteForumTopic, DeleteMessage, DeleteMessages, EditForumTopic,
    EditGeneralForumTopic, EditMessageCaption, EditMessageLiveLocation, EditMessageMedia,
    EditMessageReplyMarkup, EditMessageText, ForwardMessage, ForwardMessages, LeaveChat,
    PinChatMessage, PromoteChatMember, ReopenForumTopic, ReopenGeneralForumTopic,
    RestrictChatMember, SendAnimation, SendAudio, SendChatAction, SendContact, SendDice,
    SendDocument, SendGame, SendInvoice, SendLocation, SendMediaGroup, SendMessage, SendPaidMedia,
    SendPhoto, SendPoll, SendSticker, SendVenue, SendVideo, SendVideoNote, SendVoice,
    SetChatAdministratorCustomTitle, SetChatDescription, SetChatPermissions, SetChatTitle,
    SetMessageReaction, StopMessageLiveLocation, StopPoll, UnbanChatMember, UnbanChatSenderChat,
    UnpinAllChatMessages, UnpinChatMessage,
};
use relega_telegram_client::{Client, Request, Transport, TransportErrorKind};
use relega_tokio::{DurableIngress, IngressAdmission, IngressFuture, WebhookIngress};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Canonical lossless mapping from `(bot_id, SessionKey)` to a versioned [`ChatKey`].
///
/// Preserves exact chat/user/business/poll/unknown identity without collapsing distinct
/// conversations that share a numeric chat ID. Returns `None` for any unrecognized future
/// [`SessionKey`] variant rather than persisting unstable Rust `Debug` formatting.
#[must_use]
pub fn session_key_to_chat_key(bot_id: u64, session: &SessionKey) -> Option<ChatKey> {
    match session {
        SessionKey::ChatSender(chat, user) => {
            Some(ChatKey::canonical(bot_id, *chat, format!("v1:cs:{user}")))
        }
        SessionKey::Chat(chat) => Some(ChatKey::canonical(bot_id, *chat, "v1:c")),
        SessionKey::User(user) => Some(ChatKey::canonical(bot_id, *user, "v1:u")),
        SessionKey::SenderChat(chat, sender_chat) => Some(ChatKey::canonical(
            bot_id,
            *chat,
            format!("v1:sc:{sender_chat}"),
        )),
        SessionKey::Business {
            connection,
            chat,
            sender,
        } => {
            let mut scope = String::from("v1:biz:");
            match sender {
                Some(Sender::User(id)) => {
                    let _ = write!(scope, "u:{id}:");
                }
                Some(Sender::Chat(id)) => {
                    let _ = write!(scope, "c:{id}:");
                }
                None => scope.push_str("n:"),
            }
            scope.push_str(connection);
            Some(ChatKey::canonical(bot_id, *chat, scope))
        }
        SessionKey::Poll(poll_id) => {
            Some(ChatKey::canonical(bot_id, 0, format!("v1:poll:{poll_id}")))
        }
        SessionKey::Unknown(update_id) => Some(ChatKey::canonical(bot_id, *update_id, "v1:unk")),
        _ => None,
    }
}

/// Format a cluster [`ChatKey`] as its canonical deterministic placement and blocking key
/// string `"{bot}/{chat}/{scope}"`.
#[must_use]
pub fn canonical_chat_key_string(key: &ChatKey) -> String {
    format!("{}/{}/{}", key.bot, key.chat, key.scope)
}

/// Compute the cluster partition shard index for `key`.
///
/// When `shard_count <= 1`, always returns `default_shard`. When `shard_count > 1`,
/// routes deterministically via [`shard_for_key`] over [`canonical_chat_key_string`].
#[must_use]
pub fn shard_for_chat_key(key: &ChatKey, default_shard: usize, shard_count: usize) -> usize {
    if shard_count <= 1 {
        default_shard
    } else {
        usize::from(shard_for_key(&canonical_chat_key_string(key))) % shard_count
    }
}

/// Type-erased custom Telegram [`SessionKey`] extractor shared across cluster ingress bridges.
pub type KeySelectorFn = Arc<dyn Fn(&Update) -> Option<SessionKey> + Send + Sync>;

/// Strategy for deriving a canonical cluster [`ChatKey`] from an incoming Telegram [`Update`].
///
/// Every ingress node in a cluster MUST use the exact same key-extraction rule across the
/// redelivery window so retries of the same `update_id` always map to the same partition
/// and canonical key.
#[derive(Clone)]
#[non_exhaustive]
pub enum KeyMode {
    /// Default: isolate by `(chat, sender)` (plus business connection, poll, and user events)
    /// using [`by_chat_and_sender`].
    ChatAndSender,
    /// Share state across all senders in one chat using [`by_chat`].
    Chat,
    /// Share state across all chats of one individual user using [`by_user`].
    User,
    /// Isolate by `(chat, forum_topic_id, sender)` — identical to [`Self::ChatAndSender`]
    /// with forum topic isolation (`message_thread_id` when `is_topic_message == Some(true)`).
    ChatTopicAndSender,
    /// Custom application-provided [`SessionKey`] selector.
    Custom(KeySelectorFn),
}

impl fmt::Debug for KeyMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChatAndSender => f.write_str("KeyMode::ChatAndSender"),
            Self::Chat => f.write_str("KeyMode::Chat"),
            Self::User => f.write_str("KeyMode::User"),
            Self::ChatTopicAndSender => f.write_str("KeyMode::ChatTopicAndSender"),
            Self::Custom(_) => f.write_str("KeyMode::Custom(..)"),
        }
    }
}

impl KeyMode {
    /// Derive the canonical [`ChatKey`] for `(bot_id, update)` under this mode.
    ///
    /// When `include_topic` is `true` (or when `self` is [`Self::ChatTopicAndSender`]),
    /// forum topic updates (`is_topic_message == Some(true)`) are isolated under
    /// `v1:topic:{thread_id}:{base_scope}`, while ordinary reply threads outside a forum
    /// keep their base scope unchanged.
    #[must_use]
    pub fn chat_key(&self, bot_id: u64, update: &Update, include_topic: bool) -> Option<ChatKey> {
        let session = match self {
            Self::ChatAndSender | Self::ChatTopicAndSender => by_chat_and_sender(update)?,
            Self::Chat => SessionKey::Chat(by_chat(update)?),
            Self::User => SessionKey::User(by_user(update)?),
            Self::Custom(selector) => selector(update)?,
        };
        let base = session_key_to_chat_key(bot_id, &session)?;
        let topic_active = include_topic || matches!(self, Self::ChatTopicAndSender);
        if topic_active && let Some(thread_id) = forum_topic_id(update) {
            Some(ChatKey::canonical(
                base.bot,
                base.chat,
                format!("v1:topic:{thread_id}:{}", base.scope),
            ))
        } else {
            Some(base)
        }
    }
}

fn forum_topic_id(update: &Update) -> Option<i64> {
    let view = UpdateView::parse(update).ok()?;
    view.chat_target()
        .and_then(|target| target.message_thread_id)
}

/// Derive the canonical [`ChatKey`] for one Telegram [`Update`] using `by_chat_and_sender`.
#[must_use]
pub fn chat_key_for_update(bot_id: u64, update: &Update) -> Option<ChatKey> {
    KeyMode::ChatAndSender.chat_key(bot_id, update, false)
}

/// Derive the canonical [`ChatKey`] for one Telegram [`Update`] using an explicit [`KeyMode`]
/// and optional forum topic isolation.
#[must_use]
pub fn chat_key_for_update_with_mode(
    bot_id: u64,
    update: &Update,
    mode: &KeyMode,
    include_topic: bool,
) -> Option<ChatKey> {
    mode.chat_key(bot_id, update, include_topic)
}

/// Cluster-backed [`WebhookIngress`] for multi-node Telegram webhook intake.
///
/// Proposes [`Command::Admit`] directly onto a `ReceiptScope::Bot` partition shard so
/// any cluster node can receive webhook retries:
/// - New committed update -> [`IngressAdmission::Accepted`] (`200`)
/// - Confirmed duplicate (even when the chat's inbox is full or after the turn finished)
///   -> [`IngressAdmission::DuplicateSeq`] (`200`)
/// - Full inbox on a new update -> [`IngressAdmission::Full`] (`503`)
/// - Lost quorum / timeout / backpressure -> [`IngressAdmission::Unknown`] (`503`)
/// - Halted node / conflicting update payload -> `Err(...)` (logged `503`)
///
/// # Cluster partition requirement
///
/// The backing [`ClusterNode`] MUST be configured with `NodeConfig::entity_scope = false`
/// (`ReceiptScope::Bot`) so Telegram `(bot_id, update_id)` receipts are deduplicated across
/// the bot's partition rather than isolated per entity.
#[derive(Clone, Debug)]
pub struct ClusterWebhookIngress {
    node: ClusterNode,
    shard: usize,
    shard_count: usize,
    bot_id: u64,
    deadline: Duration,
    key_mode: KeyMode,
    topic_keying: bool,
}

impl ClusterWebhookIngress {
    /// Create a webhook ingress bridge targeting `(shard, bot_id)` on `node`.
    ///
    /// # Cluster configuration precondition
    ///
    /// `node` MUST be started with `NodeConfig::entity_scope = false` (`ReceiptScope::Bot`).
    /// Setting `entity_scope = true` isolates receipts per chat entity instead of per bot and
    /// breaks bot-wide Telegram `update_id` deduplication.
    #[must_use]
    pub const fn new(node: ClusterNode, shard: usize, bot_id: u64, deadline: Duration) -> Self {
        Self {
            node,
            shard,
            shard_count: 1,
            bot_id,
            deadline,
            key_mode: KeyMode::ChatAndSender,
            topic_keying: false,
        }
    }

    /// Select a built-in or custom [`KeyMode`] for deriving canonical cluster [`ChatKey`]s.
    #[must_use]
    pub fn with_key_mode(mut self, mode: KeyMode) -> Self {
        self.key_mode = mode;
        self
    }

    /// Install a custom Telegram [`SessionKey`] selector closure.
    #[must_use]
    pub fn with_key_selector<F>(mut self, selector: F) -> Self
    where
        F: Fn(&Update) -> Option<SessionKey> + Send + Sync + 'static,
    {
        self.key_mode = KeyMode::Custom(Arc::new(selector));
        self
    }

    /// Enable forum topic isolation (`v1:topic:{thread_id}:...`) on top of the active [`KeyMode`].
    #[must_use]
    pub const fn with_topic_keying(mut self) -> Self {
        self.topic_keying = true;
        self
    }

    /// Enable deterministic multi-shard partition routing over `0..shard_count` using
    /// [`shard_for_key`]. Passing `1` (or `0`, clamped to `1`) keeps single-shard routing
    /// on the `shard` passed to [`Self::new`].
    #[must_use]
    pub const fn with_shard_count(mut self, shard_count: usize) -> Self {
        self.shard_count = if shard_count == 0 { 1 } else { shard_count };
        self
    }

    /// Derive the exact canonical [`ChatKey`] this ingress assigns to `update`.
    #[must_use]
    pub fn chat_key(&self, update: &Update) -> Option<ChatKey> {
        self.key_mode
            .chat_key(self.bot_id, update, self.topic_keying)
    }

    /// Compute the target cluster shard for `key`.
    #[must_use]
    pub fn shard_for(&self, key: &ChatKey) -> usize {
        shard_for_chat_key(key, self.shard, self.shard_count)
    }
}

impl WebhookIngress for ClusterWebhookIngress {
    fn admit_webhook<'a>(
        &'a self,
        update: &'a Update,
        _has_ram_capacity: bool,
    ) -> IngressFuture<'a, Result<IngressAdmission, String>> {
        Box::pin(async move {
            let Some(key) = self.chat_key(update) else {
                return Err(String::from("update has no routable Telegram session key"));
            };
            let shard = self.shard_for(&key);
            admit_keyed_update_to_cluster(&self.node, shard, key, self.deadline, update).await
        })
    }

    fn is_healthy(&self) -> IngressFuture<'_, bool> {
        Box::pin(async move {
            if matches!(
                self.node.self_record().state,
                PeerState::Draining | PeerState::Dead
            ) {
                return false;
            }
            if self.shard_count <= 1 {
                return self.node.is_shard_healthy(self.shard, self.deadline).await;
            }
            for shard in 0..self.shard_count {
                if !self.node.is_shard_healthy(shard, self.deadline).await {
                    return false;
                }
            }
            true
        })
    }
}

/// Cluster-backed [`DurableIngress`] for single-receiver Telegram long polling.
///
/// Owns ONLY the bot's admission cursor (`offset`) and strictly NEVER proposes
/// [`Command::Claim`] on chats; chat ownership and turn execution belong solely to
/// cluster workers. Confirmed offsets are observed locally without eagerly pruning
/// cluster receipts, because Telegram only confirms an offset on the *subsequent*
/// `getUpdates(offset)` request.
///
/// # Cluster partition requirement
///
/// The backing [`ClusterNode`] MUST be configured with `NodeConfig::entity_scope = false`
/// (`ReceiptScope::Bot`) so Telegram `(bot_id, update_id)` receipts are deduplicated across
/// the bot's partition.
#[derive(Clone, Debug)]
pub struct ClusterPollingIngress {
    node: ClusterNode,
    shard: usize,
    shard_count: usize,
    bot_id: u64,
    deadline: Duration,
    key_mode: KeyMode,
    topic_keying: bool,
    offset_path: Option<PathBuf>,
    confirmed_offset: Arc<AtomicI64>,
    admitted_count: Arc<AtomicU64>,
    duplicate_count: Arc<AtomicU64>,
}

impl ClusterPollingIngress {
    /// Create a single-receiver polling ingress bridge targeting `(shard, bot_id)` on `node`.
    ///
    /// # Cluster configuration precondition
    ///
    /// `node` MUST be started with `NodeConfig::entity_scope = false` (`ReceiptScope::Bot`).
    #[must_use]
    pub fn new(node: ClusterNode, shard: usize, bot_id: u64, deadline: Duration) -> Self {
        Self {
            node,
            shard,
            shard_count: 1,
            bot_id,
            deadline,
            key_mode: KeyMode::ChatAndSender,
            topic_keying: false,
            offset_path: None,
            confirmed_offset: Arc::new(AtomicI64::new(0)),
            admitted_count: Arc::new(AtomicU64::new(0)),
            duplicate_count: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Persist confirmed polling offsets atomically to `path` and load any previously saved
    /// offset immediately so restarts resume without re-fetching older updates.
    #[must_use]
    pub fn with_offset_path(mut self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        if let Ok(raw) = fs::read_to_string(&path)
            && let Ok(saved) = raw.trim().parse::<i64>()
        {
            self.confirmed_offset.store(saved, Ordering::SeqCst);
        }
        self.offset_path = Some(path);
        self
    }

    /// Select a built-in or custom [`KeyMode`] for deriving canonical cluster [`ChatKey`]s.
    #[must_use]
    pub fn with_key_mode(mut self, mode: KeyMode) -> Self {
        self.key_mode = mode;
        self
    }

    /// Install a custom Telegram [`SessionKey`] selector closure.
    #[must_use]
    pub fn with_key_selector<F>(mut self, selector: F) -> Self
    where
        F: Fn(&Update) -> Option<SessionKey> + Send + Sync + 'static,
    {
        self.key_mode = KeyMode::Custom(Arc::new(selector));
        self
    }

    /// Enable forum topic isolation (`v1:topic:{thread_id}:...`) on top of the active [`KeyMode`].
    #[must_use]
    pub const fn with_topic_keying(mut self) -> Self {
        self.topic_keying = true;
        self
    }

    /// Enable deterministic multi-shard partition routing over `0..shard_count` using
    /// [`shard_for_key`]. Passing `1` (or `0`, clamped to `1`) keeps single-shard routing
    /// on the `shard` passed to [`Self::new`].
    #[must_use]
    pub const fn with_shard_count(mut self, shard_count: usize) -> Self {
        self.shard_count = if shard_count == 0 { 1 } else { shard_count };
        self
    }

    /// Derive the exact canonical [`ChatKey`] this ingress assigns to `update`.
    #[must_use]
    pub fn chat_key(&self, update: &Update) -> Option<ChatKey> {
        self.key_mode
            .chat_key(self.bot_id, update, self.topic_keying)
    }

    /// Compute the target cluster shard for `key`.
    #[must_use]
    pub fn shard_for(&self, key: &ChatKey) -> usize {
        shard_for_chat_key(key, self.shard, self.shard_count)
    }

    /// Latest contiguous offset confirmed by the polling loop.
    #[must_use]
    pub fn confirmed_offset(&self) -> i64 {
        self.confirmed_offset.load(Ordering::SeqCst)
    }

    /// Total updates recognized as already-admitted cluster tickets during catch-up or restart.
    #[must_use]
    pub fn duplicate_count(&self) -> u64 {
        self.duplicate_count.load(Ordering::SeqCst)
    }

    /// Total freshly admitted updates issued by this receiver instance.
    #[must_use]
    pub fn admitted_count(&self) -> u64 {
        self.admitted_count.load(Ordering::SeqCst)
    }
}

impl DurableIngress for ClusterPollingIngress {
    fn blocking_key(&self, update: &Update) -> Option<String> {
        self.chat_key(update)
            .map(|key| canonical_chat_key_string(&key))
    }

    fn admit<'a>(
        &'a self,
        update: &'a Update,
    ) -> IngressFuture<'a, Result<IngressAdmission, String>> {
        Box::pin(async move {
            let Some(key) = self.chat_key(update) else {
                return Err(String::from("update has no routable Telegram session key"));
            };
            let shard = self.shard_for(&key);
            let outcome =
                admit_keyed_update_to_cluster(&self.node, shard, key, self.deadline, update)
                    .await?;
            match outcome {
                IngressAdmission::Accepted => {
                    self.admitted_count.fetch_add(1, Ordering::SeqCst);
                }
                IngressAdmission::Duplicate | IngressAdmission::DuplicateSeq(_) => {
                    self.duplicate_count.fetch_add(1, Ordering::SeqCst);
                }
                IngressAdmission::Full | IngressAdmission::Unknown => {}
            }
            Ok(outcome)
        })
    }

    fn confirm_offset(&self, next_offset: i64) -> IngressFuture<'_, Result<(), String>> {
        Box::pin(async move {
            // Only observe/persist the contiguous cursor locally; never prune cluster receipts
            // here because Telegram acknowledges `next_offset` only on the next `getUpdates` call.
            self.confirmed_offset.store(next_offset, Ordering::SeqCst);
            if let Some(path) = &self.offset_path {
                persist_offset_atomic(path, next_offset).map_err(|e| e.to_string())?;
            }
            Ok(())
        })
    }
}

fn persist_offset_atomic(path: &Path, offset: i64) -> io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("offset"),
        process::id()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)?;
    file.write_all(format!("{offset}\n").as_bytes())?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    if let Ok(dir_handle) = File::open(dir) {
        let _ = dir_handle.sync_all();
    }
    Ok(())
}

async fn admit_keyed_update_to_cluster(
    node: &ClusterNode,
    shard: usize,
    key: ChatKey,
    deadline: Duration,
    update: &Update,
) -> Result<IngressAdmission, String> {
    let payload = serde_json::to_vec(update).map_err(|e| e.to_string())?;
    let cmd = Command::Admit {
        key,
        update_id: update.update_id,
        payload,
    };
    match node.propose(shard, cmd, deadline).await {
        Ok(Outcome::Admitted(_)) => Ok(IngressAdmission::Accepted),
        Ok(Outcome::Duplicate(seq)) => Ok(IngressAdmission::DuplicateSeq(seq)),
        Ok(Outcome::Rejected(Rejection::Full)) => Ok(IngressAdmission::Full),
        Ok(Outcome::Rejected(Rejection::ConflictingUpdate)) => Err(format!(
            "conflicting payload for Telegram update_id {}",
            update.update_id
        )),
        Ok(other) => Err(format!("unexpected cluster Admit outcome: {other:?}")),
        Err(ClusterError::Unknown | ClusterError::AdmissionBackpressure) => {
            Ok(IngressAdmission::Unknown)
        }
        Err(err) => Err(err.to_string()),
    }
}

/// Outbound Telegram Bot API call recorded strictly inside the replicated intent log (`Finish`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramOutboundIntent {
    /// Bot API method name (for example `"sendMessage"`).
    pub method: String,
    /// Serialized JSON request payload.
    pub payload_json: Vec<u8>,
}

impl TelegramOutboundIntent {
    /// Validate and encode any typed JSON Telegram Bot API [`Request`] as an outbound intent.
    pub fn from_request<R: Request + Serialize>(request: &R) -> Result<Self, ClusterTelegramError> {
        if !R::FILE_FIELDS.is_empty() {
            return Err(ClusterTelegramError::InvalidIntent(format!(
                "{}: multipart file uploads cannot be encoded as JSON-only intents",
                R::METHOD
            )));
        }
        request.validate().map_err(|reason| {
            ClusterTelegramError::InvalidIntent(format!("{}: {reason}", R::METHOD))
        })?;
        let payload_json = serde_json::to_vec(request)?;
        Ok(Self {
            method: String::from(R::METHOD),
            payload_json,
        })
    }
}

/// Accumulator collecting typed Telegram Bot API requests produced during one pure cluster
/// turn into replicated [`TelegramOutboundIntent`] entries (`distributed-chats.md#effects`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TelegramTurnEffects {
    intents: Vec<TelegramOutboundIntent>,
}

impl TelegramTurnEffects {
    /// Start an empty effect collector for one cluster turn.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            intents: Vec::new(),
        }
    }

    /// Validate and append a typed JSON Telegram Bot API [`Request`] to this turn's outbox.
    pub fn push_request<R: Request + Serialize>(
        &mut self,
        request: &R,
    ) -> Result<&mut Self, ClusterTelegramError> {
        self.intents
            .push(TelegramOutboundIntent::from_request(request)?);
        Ok(self)
    }

    /// Append a pre-encoded [`TelegramOutboundIntent`].
    pub fn push_intent(&mut self, intent: TelegramOutboundIntent) -> &mut Self {
        self.intents.push(intent);
        self
    }

    /// Number of collected outbound intents.
    #[must_use]
    pub fn len(&self) -> usize {
        self.intents.len()
    }

    /// Returns `true` when no outbound intents have been collected.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.intents.is_empty()
    }

    /// Consume this collector and return the ordered outbound intents for [`Command::Finish`].
    #[must_use]
    pub fn into_intents(self) -> Vec<TelegramOutboundIntent> {
        self.intents
    }
}

/// Apply a pure [`Transition`] to `current` state and collect outbound
/// [`TelegramOutboundIntent`] entries for atomic [`Command::Finish`] commit
/// (`distributed-chats.md#effects`).
///
/// - [`Transition::Pass`] keeps `current` unchanged and produces zero intents.
/// - [`Transition::Stay`] keeps `current` unchanged and collects intents from `encode_effect`.
/// - [`Transition::Go`] advances to the new state and collects intents from `encode_effect`.
pub fn collect_turn_intents<S, F, E>(
    current: S,
    transition: Transition<S, F>,
    encode_effect: impl FnOnce(F, &mut TelegramTurnEffects) -> Result<(), E>,
) -> Result<(S, Vec<TelegramOutboundIntent>), E> {
    let mut effects = TelegramTurnEffects::new();
    match transition {
        Transition::Pass => Ok((current, Vec::new())),
        Transition::Stay(effect) => {
            encode_effect(effect, &mut effects)?;
            Ok((current, effects.into_intents()))
        }
        Transition::Go(next, effect) => {
            encode_effect(effect, &mut effects)?;
            Ok((next, effects.into_intents()))
        }
    }
}

/// Real Telegram Bot API [`EffectReceiver`] backed by any [`Transport`].
///
/// Always reports [`EffectReceiver::supports_dedup`] == `false` because Telegram's
/// `sendMessage` and other mutating Bot API methods have no general idempotency key
/// (`distributed-chats.md#effects`). On an ambiguous network, 5xx, or response-decode
/// failure after transmission, [`deliver`](EffectReceiver::deliver) returns
/// [`DeliveryOutcome::ResponseLost`] so [`ExternalDeliveryWorker`] persists
/// `ClaimState::Unknown` and blocks automatic replay until explicit operator
/// reconciliation via [`ClusterTelegramWorker::reconcile_unknown_effect`].
#[derive(Clone, Debug)]
pub struct TelegramBotApiReceiver<T> {
    transport: T,
}

impl<T> TelegramBotApiReceiver<T> {
    /// Wrap a Bot API [`Transport`] as a non-deduplicating [`EffectReceiver`].
    #[must_use]
    pub const fn new(transport: T) -> Self {
        Self { transport }
    }

    /// Borrow the underlying [`Transport`].
    #[must_use]
    pub const fn transport(&self) -> &T {
        &self.transport
    }
}

impl<T: Clone> TelegramBotApiReceiver<T> {
    /// Construct a Bot API effect receiver by cloning the transport out of a [`Client`].
    #[must_use]
    pub fn from_client(client: &Client<T>) -> Self {
        Self {
            transport: client.transport().clone(),
        }
    }
}

#[derive(Deserialize)]
struct BotApiEnvelope {
    ok: bool,
    error_code: Option<i64>,
    description: Option<String>,
}

const SUPPORTED_BOT_API_METHODS: &[&str] = &[
    AnswerCallbackQuery::METHOD,
    AnswerInlineQuery::METHOD,
    AnswerPreCheckoutQuery::METHOD,
    AnswerShippingQuery::METHOD,
    AnswerWebAppQuery::METHOD,
    ApproveChatJoinRequest::METHOD,
    BanChatMember::METHOD,
    BanChatSenderChat::METHOD,
    CloseForumTopic::METHOD,
    CloseGeneralForumTopic::METHOD,
    CopyMessage::METHOD,
    CopyMessages::METHOD,
    CreateForumTopic::METHOD,
    DeclineChatJoinRequest::METHOD,
    DeleteBusinessMessages::METHOD,
    DeleteForumTopic::METHOD,
    DeleteMessage::METHOD,
    DeleteMessages::METHOD,
    EditForumTopic::METHOD,
    EditGeneralForumTopic::METHOD,
    EditMessageCaption::METHOD,
    EditMessageLiveLocation::METHOD,
    EditMessageMedia::METHOD,
    EditMessageReplyMarkup::METHOD,
    EditMessageText::METHOD,
    ForwardMessage::METHOD,
    ForwardMessages::METHOD,
    LeaveChat::METHOD,
    PinChatMessage::METHOD,
    PromoteChatMember::METHOD,
    ReopenForumTopic::METHOD,
    ReopenGeneralForumTopic::METHOD,
    RestrictChatMember::METHOD,
    SendAnimation::METHOD,
    SendAudio::METHOD,
    SendChatAction::METHOD,
    SendContact::METHOD,
    SendDice::METHOD,
    SendDocument::METHOD,
    SendGame::METHOD,
    SendInvoice::METHOD,
    SendLocation::METHOD,
    SendMediaGroup::METHOD,
    SendMessage::METHOD,
    SendPaidMedia::METHOD,
    SendPhoto::METHOD,
    SendPoll::METHOD,
    SendSticker::METHOD,
    SendVenue::METHOD,
    SendVideo::METHOD,
    SendVideoNote::METHOD,
    SendVoice::METHOD,
    SetChatAdministratorCustomTitle::METHOD,
    SetChatDescription::METHOD,
    SetChatPermissions::METHOD,
    SetChatTitle::METHOD,
    SetMessageReaction::METHOD,
    StopMessageLiveLocation::METHOD,
    StopPoll::METHOD,
    UnbanChatMember::METHOD,
    UnbanChatSenderChat::METHOD,
    UnpinAllChatMessages::METHOD,
    UnpinChatMessage::METHOD,
];

fn resolve_static_bot_api_method(name: &str) -> Option<&'static str> {
    SUPPORTED_BOT_API_METHODS
        .iter()
        .copied()
        .find(|&candidate| candidate == name)
}

impl<T: Transport + Send + Sync> EffectReceiver for TelegramBotApiReceiver<T> {
    fn supports_dedup(&self) -> bool {
        false
    }

    fn deliver(
        &self,
        _id: DeliveryId,
        payload: &[u8],
    ) -> impl Future<Output = DeliveryOutcome> + Send {
        let parsed = serde_json::from_slice::<TelegramOutboundIntent>(payload);
        async move {
            let intent = match parsed {
                Ok(intent) => intent,
                Err(err) => {
                    return DeliveryOutcome::Rejected(format!(
                        "invalid outbound intent JSON: {err}"
                    ));
                }
            };
            let Some(method) = resolve_static_bot_api_method(&intent.method) else {
                return DeliveryOutcome::Rejected(format!(
                    "unsupported Telegram Bot API outbound method: {}",
                    intent.method
                ));
            };
            match self.transport.post_json(method, intent.payload_json).await {
                Ok(bytes) => match serde_json::from_slice::<BotApiEnvelope>(&bytes) {
                    Ok(env) if env.ok => DeliveryOutcome::Confirmed,
                    Ok(env) => {
                        let code = env.error_code.unwrap_or(0);
                        let desc = env.description.unwrap_or_default();
                        if (500..=599).contains(&code) {
                            DeliveryOutcome::ResponseLost(format!(
                                "{method}: Telegram server error {code}: {desc}"
                            ))
                        } else {
                            DeliveryOutcome::Rejected(format!(
                                "{method}: Telegram error {code}: {desc}"
                            ))
                        }
                    }
                    Err(err) => DeliveryOutcome::ResponseLost(format!(
                        "{method}: invalid Telegram response envelope: {err}"
                    )),
                },
                Err(err) => {
                    let msg = T::error_message(&err);
                    match T::error_kind(&err) {
                        TransportErrorKind::RateLimited | TransportErrorKind::Permanent => {
                            DeliveryOutcome::Rejected(format!("{method}: {msg}"))
                        }
                        _ => DeliveryOutcome::ResponseLost(format!("{method}: {msg}")),
                    }
                }
            }
        }
    }
}

/// Errors produced by [`ClusterTelegramWorker`] and outbound intent helpers.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ClusterTelegramError {
    /// Cluster proposal or quorum read failed.
    #[error("cluster error: {0}")]
    Cluster(#[from] ClusterError),
    /// External intent delivery failed or hit `Unknown`.
    #[error("external delivery error: {0}")]
    Delivery(#[from] DeliveryError),
    /// Failed to decode a queued Telegram update or encode an outbound intent.
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    /// Outbound request failed validation or cannot be encoded as a JSON intent.
    #[error("invalid outbound intent: {0}")]
    InvalidIntent(String),
    /// Application turn handler returned an error (the turn was revoked with `Command::Fail`).
    #[error("turn handler failed: {0}")]
    HandlerFailed(String),
    /// Retry budget for the head inbox item is exhausted (`Rejection::Exhausted`).
    #[error("turn retry budget exhausted for {key:?} at seq {seq}")]
    TurnExhausted {
        /// Chat key whose head turn exhausted its retry budget.
        key: ChatKey,
        /// Sequence number (`done + 1`) that could not be begun.
        seq: u64,
    },
}

/// Compatibility alias for [`ClusterTelegramError`].
pub type WorkerError = ClusterTelegramError;

/// Result of executing one replicated Telegram turn on a cluster worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutedTurn {
    /// Owner authority that executed the turn.
    pub owner: Owner,
    /// Completed turn sequence number.
    pub seq: u64,
    /// Telegram `update_id` processed in this turn.
    pub update_id: i64,
    /// Number of outbound Bot API intents committed atomically in [`Command::Finish`].
    pub committed_intents: usize,
}

/// Cluster worker executing replicated Telegram turns and delivering outbound calls
/// strictly through the replicated outbox intent log and [`Command::Ack`].
#[derive(Clone, Debug)]
pub struct ClusterTelegramWorker {
    node: ClusterNode,
    shard: usize,
    deadline: Duration,
}

impl ClusterTelegramWorker {
    /// Bind a worker executor to `node` and `shard`.
    #[must_use]
    pub const fn new(node: ClusterNode, shard: usize, deadline: Duration) -> Self {
        Self {
            node,
            shard,
            deadline,
        }
    }

    /// Bind a worker executor to the deterministic shard hosting `key` across `shard_count`.
    #[must_use]
    pub fn for_key(
        node: ClusterNode,
        key: &ChatKey,
        default_shard: usize,
        shard_count: usize,
        deadline: Duration,
    ) -> Self {
        Self {
            node,
            shard: shard_for_chat_key(key, default_shard, shard_count),
            deadline,
        }
    }

    /// Partition shard index targeted by this worker.
    #[must_use]
    pub const fn shard(&self) -> usize {
        self.shard
    }

    async fn resolve_owner(
        &self,
        key: &ChatKey,
        existing_owner: Option<(u64, u64, u64)>,
    ) -> Result<Option<Owner>, ClusterTelegramError> {
        match existing_owner {
            Some((node_id, boot, epoch))
                if node_id == self.node.worker().node && boot == self.node.worker().boot =>
            {
                Ok(Some(Owner {
                    worker: self.node.worker(),
                    epoch,
                }))
            }
            Some(_) => Ok(None),
            None => match self
                .node
                .propose(
                    self.shard,
                    Command::Claim {
                        key: key.clone(),
                        worker: self.node.worker(),
                    },
                    self.deadline,
                )
                .await?
            {
                Outcome::Owned(owner) => Ok(Some(owner)),
                _ => Ok(None),
            },
        }
    }

    async fn revoke_turn(
        &self,
        ticket: Ticket,
        reason: Vec<u8>,
    ) -> Result<(), ClusterTelegramError> {
        self.node
            .propose(self.shard, Command::Fail { ticket, reason }, self.deadline)
            .await?;
        Ok(())
    }

    /// Claim ownership of `key` if unowned, decode the head queued [`Update`] BEFORE
    /// proposing [`Command::Begin`], run a fallible `handler`, and atomically commit the
    /// updated snapshot + outbound intents via [`Command::Finish`].
    ///
    /// If `handler` returns `Err(reason)` or outbound intent serialization fails AFTER
    /// [`Command::Begin`] commits, this method proposes [`Command::Fail`] before returning
    /// `Err` so `chat.running` is never left permanently wedged.
    ///
    /// Returns `Ok(None)` if the chat has no queued work or is owned by another worker, or
    /// `Err(ClusterTelegramError::TurnExhausted { .. })` when [`Command::Begin`] is rejected
    /// with [`Rejection::Exhausted`].
    pub async fn run_next_turn_fallible<F>(
        &self,
        key: &ChatKey,
        mut handler: F,
    ) -> Result<Option<ExecutedTurn>, ClusterTelegramError>
    where
        F: FnMut(&[u8], &Update) -> Result<(Vec<u8>, Vec<TelegramOutboundIntent>), String>,
    {
        let Some(view) = self
            .node
            .read_chat_quorum(self.shard, key.clone(), self.deadline)
            .await?
        else {
            return Ok(None);
        };
        let Some((update_id, raw_update)) = view.inbox.first() else {
            return Ok(None);
        };
        let update_id = *update_id;

        if let Some((node_id, boot, _)) = view.owner
            && (node_id != self.node.worker().node || boot != self.node.worker().boot)
        {
            return Ok(None);
        }

        // Decode the queued Telegram update BEFORE proposing `Command::Begin` so corrupt
        // payloads can never leave `chat.running` wedged with an unrevoked permit.
        let update: Update = serde_json::from_slice(raw_update)?;

        let Some(owner) = self.resolve_owner(key, view.owner).await? else {
            return Ok(None);
        };
        let seq = view.done + 1;
        let ticket = match self
            .node
            .propose(
                self.shard,
                Command::Begin {
                    key: key.clone(),
                    owner,
                    seq,
                },
                self.deadline,
            )
            .await?
        {
            Outcome::Begun(ticket) => ticket,
            Outcome::Rejected(Rejection::Exhausted) => {
                return Err(ClusterTelegramError::TurnExhausted {
                    key: key.clone(),
                    seq,
                });
            }
            _ => return Ok(None),
        };

        let outcome = catch_unwind(AssertUnwindSafe(|| handler(&view.snapshot, &update)));
        let (next_snapshot, outbound) = match outcome {
            Ok(Ok(result)) => result,
            Ok(Err(reason)) => {
                self.revoke_turn(ticket, reason.as_bytes().to_vec()).await?;
                return Err(ClusterTelegramError::HandlerFailed(reason));
            }
            Err(_) => {
                self.revoke_turn(ticket, b"handler_panic".to_vec()).await?;
                return Err(ClusterTelegramError::HandlerFailed(String::from(
                    "handler panicked",
                )));
            }
        };

        let mut encoded_intents = Vec::with_capacity(outbound.len());
        for intent in &outbound {
            match serde_json::to_vec(intent) {
                Ok(bytes) => encoded_intents.push(bytes),
                Err(err) => {
                    self.revoke_turn(
                        ticket,
                        format!("outbound intent serialization failed: {err}").into_bytes(),
                    )
                    .await?;
                    return Err(ClusterTelegramError::Json(err));
                }
            }
        }

        let finished = self
            .node
            .propose(
                self.shard,
                Command::Finish {
                    ticket,
                    snapshot: next_snapshot,
                    intents: encoded_intents,
                },
                self.deadline,
            )
            .await?;
        if finished != Outcome::Finished {
            return Ok(None);
        }
        Ok(Some(ExecutedTurn {
            owner,
            seq,
            update_id,
            committed_intents: outbound.len(),
        }))
    }

    /// Async fallible turn runner with [`CatchUnwind`] panic isolation and automatic
    /// `Command::Fail` revocation on error or panic.
    pub async fn run_next_turn_async<F, Fut>(
        &self,
        key: &ChatKey,
        handler: F,
    ) -> Result<Option<ExecutedTurn>, ClusterTelegramError>
    where
        F: FnOnce(Vec<u8>, Update) -> Fut,
        Fut: Future<Output = Result<(Vec<u8>, Vec<TelegramOutboundIntent>), String>>,
    {
        let Some(view) = self
            .node
            .read_chat_quorum(self.shard, key.clone(), self.deadline)
            .await?
        else {
            return Ok(None);
        };
        let Some((update_id, raw_update)) = view.inbox.first() else {
            return Ok(None);
        };
        let update_id = *update_id;
        if let Some((node_id, boot, _)) = view.owner
            && (node_id != self.node.worker().node || boot != self.node.worker().boot)
        {
            return Ok(None);
        }
        let update: Update = serde_json::from_slice(raw_update)?;
        let Some(owner) = self.resolve_owner(key, view.owner).await? else {
            return Ok(None);
        };
        let seq = view.done + 1;
        let ticket = match self
            .node
            .propose(
                self.shard,
                Command::Begin {
                    key: key.clone(),
                    owner,
                    seq,
                },
                self.deadline,
            )
            .await?
        {
            Outcome::Begun(ticket) => ticket,
            Outcome::Rejected(Rejection::Exhausted) => {
                return Err(ClusterTelegramError::TurnExhausted {
                    key: key.clone(),
                    seq,
                });
            }
            _ => return Ok(None),
        };

        let fut = handler(view.snapshot, update);
        let pinned = pin!(fut);
        let (next_snapshot, outbound) = match CatchUnwind::new(pinned).await {
            Ok(Ok(result)) => result,
            Ok(Err(reason)) => {
                self.revoke_turn(ticket, reason.as_bytes().to_vec()).await?;
                return Err(ClusterTelegramError::HandlerFailed(reason));
            }
            Err(_) => {
                self.revoke_turn(ticket, b"handler_panic".to_vec()).await?;
                return Err(ClusterTelegramError::HandlerFailed(String::from(
                    "async handler panicked",
                )));
            }
        };

        let mut encoded_intents = Vec::with_capacity(outbound.len());
        for intent in &outbound {
            match serde_json::to_vec(intent) {
                Ok(bytes) => encoded_intents.push(bytes),
                Err(err) => {
                    self.revoke_turn(
                        ticket,
                        format!("outbound intent serialization failed: {err}").into_bytes(),
                    )
                    .await?;
                    return Err(ClusterTelegramError::Json(err));
                }
            }
        }
        let finished = self
            .node
            .propose(
                self.shard,
                Command::Finish {
                    ticket,
                    snapshot: next_snapshot,
                    intents: encoded_intents,
                },
                self.deadline,
            )
            .await?;
        if finished != Outcome::Finished {
            return Ok(None);
        }
        Ok(Some(ExecutedTurn {
            owner,
            seq,
            update_id,
            committed_intents: outbound.len(),
        }))
    }

    /// Convenience wrapper over [`Self::run_next_turn_fallible`] for infallible handlers.
    pub async fn run_next_turn<F>(
        &self,
        key: &ChatKey,
        mut handler: F,
    ) -> Result<Option<ExecutedTurn>, ClusterTelegramError>
    where
        F: FnMut(&[u8], &Update) -> (Vec<u8>, Vec<TelegramOutboundIntent>),
    {
        self.run_next_turn_fallible(key, |snap, upd| Ok(handler(snap, upd)))
            .await
    }

    /// Deliver all pending outbox intents for `key` strictly through `delivery`
    /// and acknowledge each confirmed delivery via [`Command::Ack`].
    pub async fn drain_outbox<R: EffectReceiver>(
        &self,
        key: &ChatKey,
        owner: Owner,
        delivery: &ExternalDeliveryWorker,
        receiver: &R,
    ) -> Result<Vec<DeliveryId>, ClusterTelegramError> {
        let mut acked = Vec::new();
        while let Some(id) = delivery
            .dispatch_head(
                &self.node,
                self.shard,
                key.clone(),
                owner,
                receiver,
                self.deadline,
            )
            .await?
        {
            acked.push(id);
        }
        Ok(acked)
    }

    /// Explicitly reconcile an `Unknown` non-idempotent Telegram delivery after operator
    /// verification (`distributed-chats.md#effects`).
    pub async fn reconcile_unknown_effect(
        &self,
        delivery: &ExternalDeliveryWorker,
        id: DeliveryId,
        owner: Owner,
        decision: Reconciliation,
        auth: ReconciliationAuth,
    ) -> Result<(), ClusterTelegramError> {
        delivery
            .reconcile_unknown(
                &self.node,
                ReconcileRequest {
                    shard: self.shard,
                    id,
                    owner,
                    decision,
                    auth,
                },
                self.deadline,
            )
            .await?;
        Ok(())
    }
}
