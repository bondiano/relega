//! Web-framework-agnostic Telegram webhook intake, `setWebhook` registration,
//! atomic webhook-reply capture, and durable/logged acknowledgment boundaries.
//!
//! This module contains zero HTTP server or web-framework dependencies. Concrete
//! adapters (such as `relega-axum`) validate the secret header before reading the
//! request body stream, enforce streaming body caps without `Content-Length`, and
//! delegate parsed bodies and `/healthz` probes to [`WebhookHandle`].

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;
use std::future::Future;
use std::hash::Hash;
use std::hint::black_box;
use std::mem;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_core::bot::Program;
use relega_core::metadata::{CommandLocalizer, CommandSyncConfig};
use relega_core::scope::TurnScope;
use relega_telegram_client::model::{BotFullInfo, Message, Update};
use relega_telegram_client::requests::{
    AnswerCallbackQuery, DeleteMessage, DeleteMyCommands, GetMe, SendChatAction, SendMessage,
    SetMessageReaction, SetMyCommands, SetWebhook,
};
use relega_telegram_client::update_info::UpdateKind;
use relega_telegram_client::{ClientError, Execute, InputFile, Request};
use serde::Serialize;
use serde_json::{Value, json};
use thiserror::Error;
use tokio::select;
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep, timeout};
use tracing::warn;

use crate::commands::{CommandSyncError, publish_commands};
use crate::lifecycle::{ActorLifecycle, NoopLifecycle};
use crate::polling::resolve_allowed_updates;
use crate::registry::IntakeCapacity;
use crate::{
    Actors, ConfigError, HealthStatus, IngressAdmission, Initialize, Registry, RejectReason,
    RuntimeEvent,
};

/// Object-safe boxed future returned by async ingress hooks ([`WebhookIngress`], [`crate::DurableIngress`]).
pub type IngressFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Durable intake bridge dedicated to logged-mode Telegram webhooks.
///
/// Unlike polling [`crate::DurableIngress`], webhooks do not maintain an `offset` cursor
/// and MUST make a capacity-aware, duplicate-first admission decision:
/// - Confirmed duplicates MUST return `Duplicate` or `DuplicateSeq` even when `has_ram_capacity` is `false`.
/// - New events MUST return `Full` without committing when `has_ram_capacity` is `false`.
pub trait WebhookIngress: Send + Sync + 'static {
    /// Atomically persist a new `update` (only when `has_ram_capacity` is `true`) or
    /// confirm an existing receipt duplicate regardless of RAM queue pressure.
    ///
    /// Implementations execute on the async HTTP runtime and MUST be non-blocking
    /// (offload blocking storage or disk I/O to a dedicated thread pool or
    /// `tokio::task::spawn_blocking`).
    fn admit_webhook<'a>(
        &'a self,
        update: &'a Update,
        has_ram_capacity: bool,
    ) -> IngressFuture<'a, Result<IngressAdmission, String>>;

    /// Probe whether the backing durable or cluster ingress is currently healthy.
    ///
    /// Invoked by [`WebhookHandle::health`] in [`AckBoundary::ClusterLogged`] mode
    /// (bounded by [`WebhookConfig::health_probe_timeout`]) so halted or unreachable
    /// cluster nodes report HTTP `503` (`unavailable`). Defaults to `true`.
    fn is_healthy(&self) -> IngressFuture<'_, bool> {
        Box::pin(async { true })
    }
}

/// Durable outbound intent-log sink used in logged webhook mode.
///
/// In logged mode, every outbound Bot API call is recorded exclusively through
/// this sink (into `durable_outbox`) instead of using webhook reply or direct
/// unlogged client execution during the turn.
pub trait OutboundIntentSink: Send + Sync + 'static {
    /// Record an intended Bot API call for `update_id` in the durable intent log.
    fn record_intent(
        &self,
        update_id: i64,
        method: &'static str,
        payload_json: Vec<u8>,
    ) -> Result<(), String>;
}

/// HTTP header name carrying Telegram's webhook secret token.
pub const WEBHOOK_SECRET_HEADER: &str = "x-telegram-bot-api-secret-token";

/// Default webhook body byte cap matching the Mist reference example (4,000,000 bytes).
pub const DEFAULT_MAX_BODY_BYTES: usize = 4_000_000;

/// Default maximum time to wait for a single webhook-reply capture before returning empty `200`.
pub const DEFAULT_REPLY_TIMEOUT: Duration = Duration::from_secs(5);

/// Default health probe timeout (1 s).
pub const DEFAULT_HEALTH_PROBE_TIMEOUT: Duration = Duration::from_secs(1);

/// Validated Telegram webhook secret token (`[A-Za-z0-9_-]{1..=256}`) redacted from logs.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretToken(String);

impl SecretToken {
    /// Validate an explicit secret token per Telegram `setWebhook` rules.
    pub fn try_new(token: impl Into<String>) -> Result<Self, ConfigError> {
        let token = token.into();
        if token.is_empty()
            || token.len() > 256
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(ConfigError::InvalidWebhook(
                "secret_token must be 1..=256 ASCII [A-Za-z0-9_-] characters",
            ));
        }
        Ok(Self(token))
    }

    /// Generate a cryptographically random 64-character hex secret token using OS CSPRNG.
    pub fn generate() -> Result<Self, ConfigError> {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw)
            .map_err(|_| ConfigError::InvalidWebhook("CSPRNG failed to generate secret token"))?;
        let mut out = String::with_capacity(64);
        for byte in raw {
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0F)]));
        }
        Ok(Self(out))
    }

    /// Borrow the raw secret token (for configuring `setWebhook` or HTTP test headers).
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Compare `candidate` against this secret in constant time.
    pub fn verify_constant_time(&self, candidate: &str) -> bool {
        constant_time_eq(self.0.as_bytes(), candidate.as_bytes())
    }
}

fn constant_time_eq(expected: &[u8], candidate: &[u8]) -> bool {
    if expected.len() != candidate.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&a, &b) in expected.iter().zip(candidate.iter()) {
        diff |= black_box(a ^ b);
    }
    black_box(diff) == 0
}

impl fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretToken([REDACTED])")
    }
}

impl fmt::Display for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Explicit acknowledgment boundary governing webhook HTTP `200` semantics.
#[derive(Clone)]
pub enum AckBoundary {
    /// Local volatile actor queue (`200` means enqueued in RAM).
    ///
    /// Webhook reply optimization is opt-in and permitted ONLY in this mode.
    InMemory {
        /// Whether one eligible JSON POST API call may be returned in the HTTP `200` body.
        allow_webhook_reply: bool,
    },
    /// Logged durable ingress with local actor dispatch (`200` is impossible before durable
    /// commit; webhook reply is forbidden).
    Logged(Arc<dyn WebhookIngress>),
    /// Ingress-only cluster mode: commits directly into the replicated cluster
    /// log without dispatching into local in-memory actors (cluster workers own and execute
    /// chats asynchronously). Webhook reply is forbidden.
    ClusterLogged(Arc<dyn WebhookIngress>),
}

impl fmt::Debug for AckBoundary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InMemory {
                allow_webhook_reply,
            } => f
                .debug_struct("AckBoundary::InMemory")
                .field("allow_webhook_reply", allow_webhook_reply)
                .finish(),
            Self::Logged(_) => f.write_str("AckBoundary::Logged(..)"),
            Self::ClusterLogged(_) => f.write_str("AckBoundary::ClusterLogged(..)"),
        }
    }
}

/// Configuration for registering and serving a Telegram webhook.
pub struct WebhookConfig {
    /// Public base URL (for example `"https://bot.example.com"`).
    pub public_url: String,
    /// Mount path for incoming Telegram updates (for example `"/telegram/webhook"`).
    pub path: String,
    /// Mount path for the health check endpoint (default `"/healthz"`).
    pub health_path: String,
    /// Explicit secret token (`None` generates a random CSPRNG secret on setup/build).
    pub secret_token: Option<SecretToken>,
    /// Optional fixed IP address sent to `setWebhook`.
    pub ip_address: Option<String>,
    /// Optional self-signed public certificate uploaded to `setWebhook`.
    pub certificate: Option<InputFile>,
    /// Optional maximum simultaneous HTTPS connections (`1..=100`).
    pub max_connections: Option<i64>,
    /// Explicit `allowed_updates` override bypassing static inference.
    pub allowed_updates: Option<Vec<UpdateKind>>,
    /// Extra update kinds unioned with statically inferred `allowed_updates`.
    pub extra_allowed_updates: Vec<UpdateKind>,
    /// Opt-in startup command synchronization via `setMyCommands` / `deleteMyCommands`.
    pub command_sync: Option<CommandSyncConfig>,
    /// Optional command localizer (for example `relega_i18n::Catalog`) for localized command menus.
    pub command_localizer: Option<Arc<dyn CommandLocalizer>>,
    /// Explicit opt-in to drop pending updates during `setWebhook` (default `false`).
    pub drop_pending_updates: bool,
    /// Maximum accepted HTTP request body size in bytes (default `4_000_000`).
    pub max_body_bytes: usize,
    /// Timeout for `GET /healthz` registry probes (default `1s`).
    pub health_probe_timeout: Duration,
    /// Deadline for capturing a webhook reply before returning empty `200` (default `5s`).
    pub reply_timeout: Duration,
    /// Explicit acknowledgment boundary (`None` defaults to safe `InMemory { allow_webhook_reply: false }`).
    ///
    /// Enabling webhook reply requires explicitly passing `AckBoundary::InMemory { allow_webhook_reply: true }`.
    pub ack_boundary: Option<AckBoundary>,
    /// Optional pre-constructed [`WebhookReplyHub`] shared with handlers before `Registry::start()`.
    reply_hub: Option<WebhookReplyHub>,
    /// Tracks whether an explicit `allow_webhook_reply: true` boundary was ever requested so
    /// combining it with [`Self::durable_ingress`] or [`Self::cluster_ingress`] always fails
    /// with [`ConfigError::WebhookReplyRequiresInMemory`] regardless of builder call order.
    webhook_reply_requested: bool,
    /// Tracks whether any durable/logged ingress boundary was ever requested so calling
    /// [`Self::ack_boundary`] with `allow_webhook_reply: true` afterwards cannot silently
    /// bypass [`ConfigError::WebhookReplyRequiresInMemory`].
    durable_ingress_requested: bool,
}

impl fmt::Debug for WebhookConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookConfig")
            .field("public_url", &self.public_url)
            .field("path", &self.path)
            .field("health_path", &self.health_path)
            .field("secret_token", &"[REDACTED]")
            .field("ip_address", &self.ip_address)
            .field("has_certificate", &self.certificate.is_some())
            .field("max_connections", &self.max_connections)
            .field("allowed_updates", &self.allowed_updates)
            .field("extra_allowed_updates", &self.extra_allowed_updates)
            .field("has_command_sync", &self.command_sync.is_some())
            .field("has_command_localizer", &self.command_localizer.is_some())
            .field("drop_pending_updates", &self.drop_pending_updates)
            .field("max_body_bytes", &self.max_body_bytes)
            .field("health_probe_timeout", &self.health_probe_timeout)
            .field("reply_timeout", &self.reply_timeout)
            .field("ack_boundary", &self.ack_boundary)
            .field("has_reply_hub", &self.reply_hub.is_some())
            .field("webhook_reply_requested", &self.webhook_reply_requested)
            .field("durable_ingress_requested", &self.durable_ingress_requested)
            .finish_non_exhaustive()
    }
}

impl WebhookConfig {
    /// Start configuring a webhook for `public_url` and `path`.
    ///
    /// Webhook reply is disabled by default; enabling it requires explicitly choosing
    /// [`AckBoundary::InMemory`] via [`Self::ack_boundary`].
    pub fn new(public_url: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            public_url: public_url.into(),
            path: path.into(),
            health_path: String::from("/healthz"),
            secret_token: None,
            ip_address: None,
            certificate: None,
            max_connections: None,
            allowed_updates: None,
            extra_allowed_updates: Vec::new(),
            command_sync: None,
            command_localizer: None,
            drop_pending_updates: false,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            health_probe_timeout: DEFAULT_HEALTH_PROBE_TIMEOUT,
            reply_timeout: DEFAULT_REPLY_TIMEOUT,
            ack_boundary: None,
            reply_hub: None,
            webhook_reply_requested: false,
            durable_ingress_requested: false,
        }
    }

    /// Set a custom health probe path (default `"/healthz"`).
    #[must_use]
    pub fn health_path(mut self, path: impl Into<String>) -> Self {
        self.health_path = path.into();
        self
    }

    /// Supply an explicit validated [`SecretToken`].
    #[must_use]
    pub fn secret_token(mut self, secret: SecretToken) -> Self {
        self.secret_token = Some(secret);
        self
    }

    /// Set the fixed IP address passed to `setWebhook`.
    #[must_use]
    pub fn ip_address(mut self, ip: impl Into<String>) -> Self {
        self.ip_address = Some(ip.into());
        self
    }

    /// Attach a self-signed certificate uploaded to `setWebhook`.
    #[must_use]
    pub fn certificate(mut self, cert: InputFile) -> Self {
        self.certificate = Some(cert);
        self
    }

    /// Set `max_connections` (`1..=100`) passed to `setWebhook`.
    #[must_use]
    pub const fn max_connections(mut self, max: i64) -> Self {
        self.max_connections = Some(max);
        self
    }

    /// Restrict delivered update kinds identically to [`crate::Polling::allowed_updates`].
    #[must_use]
    pub fn allowed_updates(mut self, kinds: impl IntoIterator<Item = UpdateKind>) -> Self {
        self.allowed_updates = Some(kinds.into_iter().collect());
        self
    }

    /// Alias for [`Self::allowed_updates`] explicitly highlighting override intent.
    #[must_use]
    pub fn allowed_updates_override(self, kinds: impl IntoIterator<Item = UpdateKind>) -> Self {
        self.allowed_updates(kinds)
    }

    /// Add extra [`UpdateKind`]s to the statically inferred subscription.
    ///
    /// Has no effect if an opaque/fallback/filtered/unknown branch already disabled narrowing.
    #[must_use]
    pub fn extra_allowed_updates(mut self, kinds: impl IntoIterator<Item = UpdateKind>) -> Self {
        self.extra_allowed_updates.extend(kinds);
        self
    }

    /// Enable opt-in startup command publication via `setMyCommands` before `on_start`.
    #[must_use]
    pub fn sync_commands(mut self, config: CommandSyncConfig) -> Self {
        self.command_sync = Some(config);
        self
    }

    /// Attach a [`CommandLocalizer`] (for example `relega_i18n::Catalog`) for localized command menus.
    #[must_use]
    pub fn command_localizer(mut self, localizer: impl CommandLocalizer + 'static) -> Self {
        self.command_localizer = Some(Arc::new(localizer));
        self
    }

    /// Explicitly opt into dropping pending updates on `setWebhook`.
    #[must_use]
    pub const fn drop_pending_updates(mut self, drop: bool) -> Self {
        self.drop_pending_updates = drop;
        self
    }

    /// Override the maximum accepted webhook body size in bytes.
    #[must_use]
    pub const fn max_body_bytes(mut self, bytes: usize) -> Self {
        self.max_body_bytes = bytes;
        self
    }

    /// Override the health probe deadline.
    #[must_use]
    pub const fn health_probe_timeout(mut self, timeout: Duration) -> Self {
        self.health_probe_timeout = timeout;
        self
    }

    /// Override the webhook reply capture deadline.
    #[must_use]
    pub const fn reply_timeout(mut self, timeout: Duration) -> Self {
        self.reply_timeout = timeout;
        self
    }

    /// Attach a pre-constructed [`WebhookReplyHub`] so plugins can be wired cleanly before `Registry::start()`.
    #[must_use]
    pub fn reply_hub(mut self, hub: WebhookReplyHub) -> Self {
        self.reply_hub = Some(hub);
        self
    }

    /// Explicitly select the acknowledgment boundary.
    ///
    /// Enabling webhook reply requires explicitly passing
    /// `AckBoundary::InMemory { allow_webhook_reply: true }`.
    #[must_use]
    pub fn ack_boundary(mut self, boundary: AckBoundary) -> Self {
        match boundary {
            AckBoundary::InMemory {
                allow_webhook_reply: true,
            } => {
                self.webhook_reply_requested = true;
            }
            AckBoundary::Logged(_) | AckBoundary::ClusterLogged(_) => {
                self.durable_ingress_requested = true;
            }
            AckBoundary::InMemory {
                allow_webhook_reply: false,
            } => {}
        }
        self.ack_boundary = Some(boundary);
        self
    }

    /// Enable logged durable ingress (`200` only after commit; webhook reply forbidden).
    #[must_use]
    pub fn durable_ingress(mut self, ingress: impl WebhookIngress) -> Self {
        self.durable_ingress_requested = true;
        self.ack_boundary = Some(AckBoundary::Logged(Arc::new(ingress)));
        self
    }

    /// Enable ingress-only cluster durable ingress: commits into the cluster log
    /// without local actor dispatch (`200` only after quorum commit or confirmed duplicate;
    /// webhook reply forbidden).
    #[must_use]
    pub fn cluster_ingress(mut self, ingress: impl WebhookIngress) -> Self {
        self.durable_ingress_requested = true;
        self.ack_boundary = Some(AckBoundary::ClusterLogged(Arc::new(ingress)));
        self
    }

    fn validate_and_resolve(self) -> Result<ResolvedWebhookConfig, ConfigError> {
        if self.max_body_bytes == 0 {
            return Err(ConfigError::InvalidWebhook(
                "max_body_bytes must be positive",
            ));
        }
        if self.health_probe_timeout.is_zero() {
            return Err(ConfigError::Timeout("health_probe_timeout"));
        }
        if self.reply_timeout.is_zero() {
            return Err(ConfigError::Timeout("reply_timeout"));
        }
        if let Some(max) = self.max_connections
            && !(1..=100).contains(&max)
        {
            return Err(ConfigError::InvalidWebhook(
                "max_connections must be in 1..=100",
            ));
        }
        let ack_boundary = self.ack_boundary.unwrap_or(AckBoundary::InMemory {
            allow_webhook_reply: false,
        });
        let durable_requested = self.durable_ingress_requested
            || matches!(
                ack_boundary,
                AckBoundary::Logged(_) | AckBoundary::ClusterLogged(_)
            );
        let webhook_reply_requested = self.webhook_reply_requested
            || matches!(
                ack_boundary,
                AckBoundary::InMemory {
                    allow_webhook_reply: true
                }
            );
        if webhook_reply_requested && durable_requested {
            return Err(ConfigError::WebhookReplyRequiresInMemory);
        }
        let path = normalize_route_path(&self.path)?;
        let health_path = normalize_route_path(&self.health_path)?;
        if path == health_path {
            return Err(ConfigError::InvalidWebhook(
                "webhook path and health_path must be distinct",
            ));
        }
        let webhook_url = join_public_url(&self.public_url, &path)?;
        let secret_token = match self.secret_token {
            Some(secret) => secret,
            None => SecretToken::generate()?,
        };
        let allowed_updates = self.allowed_updates.map(|kinds| {
            let mut names: Vec<String> = kinds
                .into_iter()
                .map(|k| String::from(k.as_str()))
                .collect();
            names.sort();
            names.dedup();
            names
        });
        Ok(ResolvedWebhookConfig {
            webhook_url,
            path,
            health_path,
            secret_token,
            ip_address: self.ip_address,
            certificate: self.certificate,
            max_connections: self.max_connections,
            allowed_updates,
            extra_allowed_updates: self.extra_allowed_updates,
            command_sync: self.command_sync,
            command_localizer: self.command_localizer,
            drop_pending_updates: self.drop_pending_updates,
            max_body_bytes: self.max_body_bytes,
            health_probe_timeout: self.health_probe_timeout,
            reply_timeout: self.reply_timeout,
            ack_boundary,
            reply_hub: self.reply_hub.unwrap_or_default(),
        })
    }
}

struct ResolvedWebhookConfig {
    webhook_url: String,
    path: String,
    health_path: String,
    secret_token: SecretToken,
    ip_address: Option<String>,
    certificate: Option<InputFile>,
    max_connections: Option<i64>,
    allowed_updates: Option<Vec<String>>,
    extra_allowed_updates: Vec<UpdateKind>,
    command_sync: Option<CommandSyncConfig>,
    command_localizer: Option<Arc<dyn CommandLocalizer>>,
    drop_pending_updates: bool,
    max_body_bytes: usize,
    health_probe_timeout: Duration,
    reply_timeout: Duration,
    ack_boundary: AckBoundary,
    reply_hub: WebhookReplyHub,
}

/// Errors returned while registering and opening Telegram webhook intake.
#[derive(Debug, Error)]
pub enum WebhookSetupError<X> {
    /// Configuration or registry-claim failure before calling Telegram.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// Telegram `getMe` or `setWebhook` API call failed.
    #[error("Telegram webhook setup failed: {0}")]
    Api(ClientError<X>),
    /// Opt-in startup command synchronization (`setMyCommands` / `deleteMyCommands`) failed.
    #[error(transparent)]
    Commands(#[from] CommandSyncError<ClientError<X>>),
    /// Telegram `setWebhook` returned `false`.
    #[error("setWebhook returned false")]
    Rejected,
}

/// Framework-agnostic HTTP response produced by [`WebhookHandle`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebhookResponse {
    /// HTTP status code (`200`, `400`, `401`, `413`, `503`).
    pub status: u16,
    /// Optional `Content-Type` header (`Some("application/json")` for JSON responses).
    pub content_type: Option<&'static str>,
    /// Raw HTTP response body bytes.
    pub body: Vec<u8>,
}

impl WebhookResponse {
    /// Build an empty HTTP response with `status`.
    pub const fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: None,
            body: Vec::new(),
        }
    }

    /// Build a JSON HTTP response with `status` and serialized `body`.
    pub const fn json(status: u16, body: Vec<u8>) -> Self {
        Self {
            status,
            content_type: Some("application/json"),
            body,
        }
    }
}

/// Explicit outcome of a webhook-reply-eligible call.
///
/// Fire-and-forget webhook replies return [`Self::UnconfirmedInResponse`] rather
/// than fabricating a fake `Message` with `message_id = -1`, making it impossible
/// for an unconfirmed send to become a dialog window address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebhookSendOutcome<T> {
    /// Captured atomically into the webhook HTTP `200` JSON response body.
    /// No Bot API HTTP call was made and no Telegram confirmation (or `message_id`) exists.
    UnconfirmedInResponse,
    /// Executed through the regular Bot API client with a confirmed Telegram response.
    Confirmed(T),
}

enum SlotState {
    Open(oneshot::Sender<Vec<u8>>),
    Captured,
    Closed,
}

struct WebhookReplySlot {
    state: Mutex<SlotState>,
}

impl WebhookReplySlot {
    fn new() -> (Arc<Self>, oneshot::Receiver<Vec<u8>>) {
        let (tx, rx) = oneshot::channel();
        (
            Arc::new(Self {
                state: Mutex::new(SlotState::Open(tx)),
            }),
            rx,
        )
    }

    /// Attempt to capture this slot atomically. Returns `true` iff this caller won the race.
    fn try_capture(&self, payload: Vec<u8>) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let current = mem::replace(&mut *guard, SlotState::Captured);
        match current {
            SlotState::Open(tx) => {
                if tx.send(payload).is_ok() {
                    true
                } else {
                    *guard = SlotState::Closed;
                    false
                }
            }
            SlotState::Captured => {
                *guard = SlotState::Captured;
                false
            }
            SlotState::Closed => {
                *guard = SlotState::Closed;
                false
            }
        }
    }

    /// Close the slot on turn completion or deadline timeout.
    /// Returns `true` iff this call closed an still-open slot (meaning no reply was captured).
    fn close(&self) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match &*guard {
            SlotState::Open(_) => {
                *guard = SlotState::Closed;
                true
            }
            SlotState::Captured | SlotState::Closed => false,
        }
    }
}

/// Shared per-update table of open single-use webhook-reply capture slots.
#[derive(Clone, Default)]
pub struct WebhookReplyHub {
    slots: Arc<Mutex<HashMap<i64, Arc<WebhookReplySlot>>>>,
}

impl fmt::Debug for WebhookReplyHub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookReplyHub").finish_non_exhaustive()
    }
}

impl WebhookReplyHub {
    /// Construct a new empty reply hub (can be passed into [`WebhookConfig::reply_hub`]
    /// before `Registry::start()` to avoid cyclic initialization).
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a single-use reply slot for `update_id` only if no slot is already
    /// open for `update_id` (prevents concurrent duplicate HTTP POSTs from overwriting
    /// and stealing an active request's response slot).
    fn try_register(
        &self,
        update_id: i64,
    ) -> Option<(Arc<WebhookReplySlot>, oneshot::Receiver<Vec<u8>>)> {
        let mut map = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        match map.entry(update_id) {
            Entry::Vacant(vacant) => {
                let (slot, rx) = WebhookReplySlot::new();
                vacant.insert(Arc::clone(&slot));
                Some((slot, rx))
            }
            Entry::Occupied(_) => None,
        }
    }

    fn remove_if_same(&self, update_id: i64, slot: &Arc<WebhookReplySlot>) {
        let mut map = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = map.get(&update_id)
            && Arc::ptr_eq(existing, slot)
        {
            map.remove(&update_id);
        }
    }

    fn try_capture(&self, update_id: i64, json_body: Vec<u8>) -> bool {
        let slot = {
            let map = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
            map.get(&update_id).cloned()
        };
        let Some(slot) = slot else {
            return false;
        };
        let captured = slot.try_capture(json_body);
        if captured {
            self.remove_if_same(update_id, &slot);
        }
        captured
    }
}

/// Logged-mode outbound responder that routes **every** Bot API call exclusively
/// through an [`OutboundIntentSink`], making direct unlogged HTTP calls
/// and webhook-reply capture impossible during turn execution.
#[derive(Clone)]
pub struct LoggedWebhookResponder {
    sink: Arc<dyn OutboundIntentSink>,
}

impl fmt::Debug for LoggedWebhookResponder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoggedWebhookResponder")
            .finish_non_exhaustive()
    }
}

impl LoggedWebhookResponder {
    /// Wrap a durable [`OutboundIntentSink`] (for example backed by `SqliteDurableHost`).
    pub fn new(sink: impl OutboundIntentSink) -> Self {
        Self {
            sink: Arc::new(sink),
        }
    }

    /// Record any typed Bot API request strictly into the durable intent log (`durable_outbox`).
    pub fn record_request<R: Request + Serialize>(
        &self,
        update_id: i64,
        request: &R,
    ) -> Result<(), String> {
        let payload = serialize_webhook_reply(request)
            .ok_or_else(|| String::from("failed to serialize outbound Bot API intent"))?;
        self.sink.record_intent(update_id, R::METHOD, payload)
    }
}

struct SlotCleanupGuard {
    hub: WebhookReplyHub,
    update_id: i64,
    slot: Arc<WebhookReplySlot>,
}

impl Drop for SlotCleanupGuard {
    fn drop(&mut self) {
        self.slot.close();
        self.hub.remove_if_same(self.update_id, &self.slot);
    }
}

/// Typed outbound client wrapper supporting opt-in single-call webhook reply.
///
/// Regular [`Self::execute`] calls (including `SendMessage`, file uploads, and any call needing
/// a confirmed result) ALWAYS go through the underlying Bot API client. Only the five explicit
/// webhook-reply-eligible methods may capture the single HTTP `200` response slot.
#[derive(Clone, Debug)]
pub struct WebhookResponder<A> {
    api: A,
    hub: WebhookReplyHub,
}

impl<A> WebhookResponder<A> {
    /// Pair a Bot API client `api` with the webhook's [`WebhookReplyHub`].
    pub const fn new(api: A, hub: WebhookReplyHub) -> Self {
        Self { api, hub }
    }

    /// Borrow the underlying Bot API client directly.
    pub const fn client(&self) -> &A {
        &self.api
    }

    /// Execute any Bot API request directly through the regular client (never uses webhook reply).
    pub async fn execute<R: Request>(&self, request: R) -> Result<R::Output, A::Error>
    where
        A: Execute<R>,
    {
        self.api.execute(request).await
    }

    /// Eligible webhook-reply helper for `answerCallbackQuery`.
    pub async fn answer_callback_query(
        &self,
        update_id: i64,
        request: AnswerCallbackQuery,
    ) -> Result<WebhookSendOutcome<bool>, A::Error>
    where
        A: Execute<AnswerCallbackQuery>,
    {
        self.try_webhook_or_client(update_id, request).await
    }

    /// Eligible webhook-reply helper for `deleteMessage`.
    pub async fn delete_message(
        &self,
        update_id: i64,
        request: DeleteMessage,
    ) -> Result<WebhookSendOutcome<bool>, A::Error>
    where
        A: Execute<DeleteMessage>,
    {
        self.try_webhook_or_client(update_id, request).await
    }

    /// Eligible webhook-reply helper for `setMessageReaction`.
    pub async fn set_message_reaction(
        &self,
        update_id: i64,
        request: SetMessageReaction,
    ) -> Result<WebhookSendOutcome<bool>, A::Error>
    where
        A: Execute<SetMessageReaction>,
    {
        self.try_webhook_or_client(update_id, request).await
    }

    /// Eligible webhook-reply helper for `sendChatAction`.
    pub async fn send_chat_action(
        &self,
        update_id: i64,
        request: SendChatAction,
    ) -> Result<WebhookSendOutcome<bool>, A::Error>
    where
        A: Execute<SendChatAction>,
    {
        self.try_webhook_or_client(update_id, request).await
    }

    /// Explicit fire-and-forget text send eligible for webhook reply.
    ///
    /// Returns [`WebhookSendOutcome::UnconfirmedInResponse`] when captured into the
    /// HTTP `200` body (never fabricating a fake `Message { message_id: -1 }`), or
    /// [`WebhookSendOutcome::Confirmed`] if sent through the regular Bot API client.
    pub async fn send_text_fire_and_forget(
        &self,
        update_id: i64,
        request: SendMessage,
    ) -> Result<WebhookSendOutcome<Message>, A::Error>
    where
        A: Execute<SendMessage>,
    {
        self.try_webhook_or_client(update_id, request).await
    }

    /// Eligible webhook-reply helper for `answerCallbackQuery` honoring
    /// [`TurnScope::bypass_webhook_reply`] and recording `request.callback_query_id`
    /// as answered in `scope` upon successful capture or confirmed `true` response
    /// so later middleware or dialog auto-answer skips a duplicate call.
    pub async fn answer_callback_query_in(
        &self,
        scope: &TurnScope,
        update_id: i64,
        request: AnswerCallbackQuery,
    ) -> Result<WebhookSendOutcome<bool>, A::Error>
    where
        A: Execute<AnswerCallbackQuery>,
    {
        let callback_query_id = request.callback_query_id.clone();
        let outcome = self
            .try_webhook_or_client_in(Some(scope), update_id, request)
            .await?;
        if matches!(
            outcome,
            WebhookSendOutcome::UnconfirmedInResponse | WebhookSendOutcome::Confirmed(true)
        ) {
            scope.mark_callback_answered(&callback_query_id);
        }
        Ok(outcome)
    }

    /// Eligible webhook-reply helper for `deleteMessage` honoring [`TurnScope::bypass_webhook_reply`].
    pub async fn delete_message_in(
        &self,
        scope: &TurnScope,
        update_id: i64,
        request: DeleteMessage,
    ) -> Result<WebhookSendOutcome<bool>, A::Error>
    where
        A: Execute<DeleteMessage>,
    {
        self.try_webhook_or_client_in(Some(scope), update_id, request)
            .await
    }

    /// Eligible webhook-reply helper for `setMessageReaction` honoring [`TurnScope::bypass_webhook_reply`].
    pub async fn set_message_reaction_in(
        &self,
        scope: &TurnScope,
        update_id: i64,
        request: SetMessageReaction,
    ) -> Result<WebhookSendOutcome<bool>, A::Error>
    where
        A: Execute<SetMessageReaction>,
    {
        self.try_webhook_or_client_in(Some(scope), update_id, request)
            .await
    }

    /// Eligible webhook-reply helper for `sendChatAction` honoring [`TurnScope::bypass_webhook_reply`].
    pub async fn send_chat_action_in(
        &self,
        scope: &TurnScope,
        update_id: i64,
        request: SendChatAction,
    ) -> Result<WebhookSendOutcome<bool>, A::Error>
    where
        A: Execute<SendChatAction>,
    {
        self.try_webhook_or_client_in(Some(scope), update_id, request)
            .await
    }

    /// Explicit fire-and-forget text send honoring [`TurnScope::bypass_webhook_reply`].
    pub async fn send_text_fire_and_forget_in(
        &self,
        scope: &TurnScope,
        update_id: i64,
        request: SendMessage,
    ) -> Result<WebhookSendOutcome<Message>, A::Error>
    where
        A: Execute<SendMessage>,
    {
        self.try_webhook_or_client_in(Some(scope), update_id, request)
            .await
    }

    async fn try_webhook_or_client<R>(
        &self,
        update_id: i64,
        request: R,
    ) -> Result<WebhookSendOutcome<R::Output>, A::Error>
    where
        R: Request + Serialize,
        A: Execute<R>,
    {
        self.try_webhook_or_client_in(None, update_id, request)
            .await
    }

    async fn try_webhook_or_client_in<R>(
        &self,
        scope: Option<&TurnScope>,
        update_id: i64,
        request: R,
    ) -> Result<WebhookSendOutcome<R::Output>, A::Error>
    where
        R: Request + Serialize,
        A: Execute<R>,
    {
        let bypassed = scope.is_some_and(TurnScope::is_webhook_reply_bypassed);
        if !bypassed
            && R::FILE_FIELDS.is_empty()
            && request.validate().is_ok()
            && let Some(json_body) = serialize_webhook_reply(&request)
            && self.hub.try_capture(update_id, json_body)
        {
            return Ok(WebhookSendOutcome::UnconfirmedInResponse);
        }
        self.api
            .execute(request)
            .await
            .map(WebhookSendOutcome::Confirmed)
    }
}

impl<R, A> Execute<R> for WebhookResponder<A>
where
    R: Request,
    A: Execute<R>,
{
    type Error = A::Error;

    async fn execute(&self, request: R) -> Result<R::Output, Self::Error> {
        // Operations needing typed results (such as `message_id`) always bypass webhook reply.
        self.api.execute(request).await
    }
}

fn serialize_webhook_reply<R: Request + Serialize>(request: &R) -> Option<Vec<u8>> {
    let mut val = serde_json::to_value(request).ok()?;
    let obj = val.as_object_mut()?;
    obj.insert(
        String::from("method"),
        Value::String(String::from(R::METHOD)),
    );
    serde_json::to_vec(&val).ok()
}

/// Convenience alias for a Telegram `Update` actor registry handle.
pub type TelegramActors<P, I, R, K, S, E, D, L = NoopLifecycle> =
    Actors<Registry<P, I, R, Update, (), L>, K, S, E, D, Update, ()>;

/// Framework-agnostic handle serving Telegram webhook intake and `/healthz` probes.
pub struct WebhookHandle<P, I, R, K, S, E, D, L = NoopLifecycle>
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    #[expect(
        clippy::type_complexity,
        reason = "generic webhook parameters forwarded from TelegramActors"
    )]
    inner: Arc<WebhookInner<P, I, R, K, S, E, D, L>>,
}

impl<P, I, R, K, S, E, D, L> Clone for WebhookHandle<P, I, R, K, S, E, D, L>
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<P, I, R, K, S, E, D, L> fmt::Debug for WebhookHandle<P, I, R, K, S, E, D, L>
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookHandle")
            .field("webhook_url", &self.inner.webhook_url)
            .field("path", &self.inner.path)
            .field("health_path", &self.inner.health_path)
            .field("secret_token", &"[REDACTED]")
            .field("max_body_bytes", &self.inner.max_body_bytes)
            .field("ack_boundary", &self.inner.ack_boundary)
            .finish_non_exhaustive()
    }
}

struct WebhookInner<P, I, R, K, S, E, D, L = NoopLifecycle>
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    actors: TelegramActors<P, I, R, K, S, E, D, L>,
    webhook_url: String,
    path: String,
    health_path: String,
    secret_token: SecretToken,
    max_body_bytes: usize,
    health_probe_timeout: Duration,
    reply_timeout: Duration,
    ack_boundary: AckBoundary,
    reply_hub: WebhookReplyHub,
    bot_info: Option<BotFullInfo>,
}

impl<P, I, R, K, S, E, D, L> Drop for WebhookInner<P, I, R, K, S, E, D, L>
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    fn drop(&mut self) {
        self.actors.release_webhook();
    }
}

fn build_set_webhook_request(
    resolved: &ResolvedWebhookConfig,
    effective_allowed: Option<Vec<String>>,
) -> SetWebhook {
    let mut req = SetWebhook::new(resolved.webhook_url.clone())
        .secret_token(resolved.secret_token.as_str())
        .drop_pending_updates(resolved.drop_pending_updates);
    if let Some(ip) = &resolved.ip_address {
        req = req.ip_address(ip.clone());
    }
    if let Some(cert) = &resolved.certificate {
        req = req.certificate(cert.clone());
    }
    if let Some(max) = resolved.max_connections {
        req = req.max_connections(max);
    }
    if let Some(allowed) = effective_allowed {
        req = req.allowed_updates(allowed);
    }
    req
}

struct WebhookClaimGuard<P, I, R, K, S, E, D, L = NoopLifecycle>
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    #[expect(
        clippy::type_complexity,
        reason = "generic webhook parameters forwarded from TelegramActors"
    )]
    actors: Option<TelegramActors<P, I, R, K, S, E, D, L>>,
}

impl<P, I, R, K, S, E, D, L> WebhookClaimGuard<P, I, R, K, S, E, D, L>
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    fn disarm(mut self) -> TelegramActors<P, I, R, K, S, E, D, L> {
        self.actors
            .take()
            .expect("WebhookClaimGuard disarmed exactly once")
    }
}

impl<P, I, R, K, S, E, D, L> Drop for WebhookClaimGuard<P, I, R, K, S, E, D, L>
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    fn drop(&mut self) {
        if let Some(actors) = self.actors.take() {
            actors.release_webhook();
        }
    }
}

impl<P, I, R, K, S, E, D, L> WebhookHandle<P, I, R, K, S, E, D, L>
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    /// Open unmanaged webhook intake on `actors` without calling Telegram `setWebhook`.
    ///
    /// Useful for tests, offline deployments, or externally registered webhooks.
    /// Still validates config, claims exclusive intake on `actors`, and enforces all webhook rules.
    pub fn new(
        actors: TelegramActors<P, I, R, K, S, E, D, L>,
        config: WebhookConfig,
    ) -> Result<Self, ConfigError> {
        let resolved = config.validate_and_resolve()?;
        actors.claim_webhook()?;
        Ok(Self::from_resolved(actors, resolved, None))
    }

    /// Validate config, claim exclusive intake on `actors`, fetch bot info (`getMe`),
    /// register `setWebhook` with Telegram, invoke `on_start`, and open webhook intake.
    ///
    /// Requires only `Execute<GetMe> + Execute<SetWebhook>`. For opt-in startup command
    /// publication (`setMyCommands`), use [`Self::setup_with_commands`].
    ///
    /// Releases the intake claim automatically if any startup stage fails OR if the
    /// returned future is dropped/cancelled mid-await.
    pub async fn setup<A, X, OnStart, StartFut>(
        api: &A,
        actors: TelegramActors<P, I, R, K, S, E, D, L>,
        config: WebhookConfig,
        on_start: OnStart,
    ) -> Result<Self, WebhookSetupError<X>>
    where
        A: Execute<GetMe, Error = ClientError<X>>
            + Execute<SetWebhook, Error = ClientError<X>>
            + Sync,
        OnStart: FnOnce(&BotFullInfo) -> StartFut,
        StartFut: Future<Output = ()>,
    {
        let resolved = config.validate_and_resolve()?;
        actors.claim_webhook()?;
        let guard = WebhookClaimGuard {
            actors: Some(actors),
        };

        let meta = guard
            .actors
            .as_ref()
            .expect("guard holds actors")
            .program_metadata();
        let effective_allowed = resolve_allowed_updates(
            resolved.allowed_updates.clone(),
            &meta,
            &resolved.extra_allowed_updates,
        );

        let me = api
            .execute(GetMe::new())
            .await
            .map_err(WebhookSetupError::Api)?;
        let req = build_set_webhook_request(&resolved, effective_allowed);
        let ok = api.execute(req).await.map_err(WebhookSetupError::Api)?;
        if !ok {
            return Err(WebhookSetupError::Rejected);
        }
        on_start(&me).await;

        let actors = guard.disarm();
        Ok(Self::from_resolved(actors, resolved, Some(me)))
    }

    /// Validate config, claim exclusive intake on `actors`, fetch bot info (`getMe`),
    /// publish opt-in command menus (`setMyCommands` before `on_start`), register `setWebhook`,
    /// invoke `on_start`, and open webhook intake.
    ///
    /// Releases the intake claim automatically if any startup stage fails OR if the
    /// returned future is dropped/cancelled mid-await.
    pub async fn setup_with_commands<A, X, OnStart, StartFut>(
        api: &A,
        actors: TelegramActors<P, I, R, K, S, E, D, L>,
        config: WebhookConfig,
        on_start: OnStart,
    ) -> Result<Self, WebhookSetupError<X>>
    where
        A: Execute<GetMe, Error = ClientError<X>>
            + Execute<SetWebhook, Error = ClientError<X>>
            + Execute<SetMyCommands, Error = ClientError<X>>
            + Execute<DeleteMyCommands, Error = ClientError<X>>
            + Sync,
        OnStart: FnOnce(&BotFullInfo) -> StartFut,
        StartFut: Future<Output = ()>,
    {
        let resolved = config.validate_and_resolve()?;
        actors.claim_webhook()?;
        let guard = WebhookClaimGuard {
            actors: Some(actors),
        };

        let meta = guard
            .actors
            .as_ref()
            .expect("guard holds actors")
            .program_metadata();
        let effective_allowed = resolve_allowed_updates(
            resolved.allowed_updates.clone(),
            &meta,
            &resolved.extra_allowed_updates,
        );

        let me = api
            .execute(GetMe::new())
            .await
            .map_err(WebhookSetupError::Api)?;
        let sync_cfg = resolved.command_sync.clone().unwrap_or_default();
        let catalog = meta.command_catalog();
        let _ = publish_commands(
            api,
            &catalog,
            &sync_cfg,
            resolved.command_localizer.as_deref(),
        )
        .await?;
        let req = build_set_webhook_request(&resolved, effective_allowed);
        let ok = api.execute(req).await.map_err(WebhookSetupError::Api)?;
        if !ok {
            return Err(WebhookSetupError::Rejected);
        }
        on_start(&me).await;

        let actors = guard.disarm();
        Ok(Self::from_resolved(actors, resolved, Some(me)))
    }

    fn from_resolved(
        actors: TelegramActors<P, I, R, K, S, E, D, L>,
        resolved: ResolvedWebhookConfig,
        bot_info: Option<BotFullInfo>,
    ) -> Self {
        if let Some(me) = &bot_info {
            actors.set_bot_info(me.clone());
        }
        Self {
            inner: Arc::new(WebhookInner {
                actors,
                webhook_url: resolved.webhook_url,
                path: resolved.path,
                health_path: resolved.health_path,
                secret_token: resolved.secret_token,
                max_body_bytes: resolved.max_body_bytes,
                health_probe_timeout: resolved.health_probe_timeout,
                reply_timeout: resolved.reply_timeout,
                ack_boundary: resolved.ack_boundary,
                reply_hub: resolved.reply_hub,
                bot_info,
            }),
        }
    }

    /// Configured mount path for incoming webhook `POST` requests.
    pub fn path(&self) -> &str {
        &self.inner.path
    }

    /// Configured mount path for `GET` health probes.
    pub fn health_path(&self) -> &str {
        &self.inner.health_path
    }

    /// Fully joined public webhook URL passed to `setWebhook`.
    pub fn webhook_url(&self) -> &str {
        &self.inner.webhook_url
    }

    /// Maximum accepted HTTP request body size in bytes.
    pub fn max_body_bytes(&self) -> usize {
        self.inner.max_body_bytes
    }

    /// Active secret token (redacted from `Debug` and `Display`).
    pub fn secret_token(&self) -> &SecretToken {
        &self.inner.secret_token
    }

    /// Shared reply hub paired with [`WebhookResponder`] for opt-in webhook replies.
    pub fn reply_hub(&self) -> WebhookReplyHub {
        self.inner.reply_hub.clone()
    }

    /// Bot identity fetched by [`Self::setup`], if managed setup was used.
    pub fn bot_info(&self) -> Option<&BotFullInfo> {
        self.inner.bot_info.as_ref()
    }

    /// Underlying [`Actors`] registry handle.
    pub fn actors(&self) -> &TelegramActors<P, I, R, K, S, E, D, L> {
        &self.inner.actors
    }

    /// Verify Telegram's `X-Telegram-Bot-Api-Secret-Token` header in constant time
    /// **before** reading any bytes from the request body stream.
    pub fn verify_secret(&self, header_value: Option<&str>) -> bool {
        header_value
            .is_some_and(|candidate| self.inner.secret_token.verify_constant_time(candidate))
    }

    /// Produce the health check HTTP status code and JSON body.
    pub async fn health(&self) -> WebhookResponse {
        let started = Instant::now();
        let mut report = self
            .inner
            .actors
            .health(self.inner.health_probe_timeout)
            .await;
        if let AckBoundary::ClusterLogged(ingress) = &self.inner.ack_boundary
            && report.status.is_healthy()
        {
            let remaining = self
                .inner
                .health_probe_timeout
                .saturating_sub(started.elapsed());
            let ingress_healthy = !remaining.is_zero()
                && timeout(remaining, ingress.is_healthy())
                    .await
                    .unwrap_or(false);
            if !ingress_healthy {
                report.status = HealthStatus::Unavailable;
            }
        }
        let status_label = match report.status {
            HealthStatus::Healthy => "healthy",
            HealthStatus::Draining => "draining",
            HealthStatus::Overloaded => "overloaded",
            HealthStatus::Unavailable => "unavailable",
        };
        let payload = json!({
            "status": status_label,
            "sessions": report.sessions,
            "in_flight": report.in_flight,
            "limit": report.limit,
        });
        let body = serde_json::to_vec(&payload).unwrap_or_default();
        WebhookResponse::json(report.http_status_code(), body)
    }

    /// Emit a low-cardinality [`RuntimeEvent::WebhookOutcome`] for early adapter
    /// rejections (such as `401` invalid secret or `413` streaming body limit).
    pub fn record_http_rejection(&self, status_code: u16) {
        self.inner
            .actors
            .emit_telemetry(&RuntimeEvent::WebhookOutcome {
                status_code,
                duplicate: false,
                used_reply: false,
            });
    }

    /// Validate, normalize, admit, and produce the HTTP response for one webhook body.
    ///
    /// Callers MUST verify [`Self::verify_secret`] before reading the request body stream,
    /// and enforce [`Self::max_body_bytes`] while streaming frames (`413`).
    pub async fn handle_body(&self, raw_body: &[u8]) -> WebhookResponse {
        if raw_body.len() > self.inner.max_body_bytes {
            self.record_http_rejection(413);
            return WebhookResponse::empty(413);
        }
        let Ok(update) = serde_json::from_slice::<Update>(raw_body) else {
            self.record_http_rejection(400);
            return WebhookResponse::empty(400);
        };
        // Apply identical update normalization to polling: reject empty/ambiguous updates,
        // accept all 29 known update kinds and unknown future event payloads.
        if update.event().is_err() {
            self.record_http_rejection(400);
            return WebhookResponse::empty(400);
        }
        if self.inner.actors.is_closed() {
            self.record_http_rejection(503);
            return WebhookResponse::empty(503);
        }

        let (resp, duplicate) = match &self.inner.ack_boundary {
            AckBoundary::Logged(ingress) => self.handle_logged(Arc::clone(ingress), update).await,
            AckBoundary::ClusterLogged(ingress) => {
                Self::handle_cluster_logged(Arc::clone(ingress), update).await
            }
            AckBoundary::InMemory {
                allow_webhook_reply,
            } => (
                self.handle_in_memory(update, *allow_webhook_reply).await,
                false,
            ),
        };
        self.inner
            .actors
            .emit_telemetry(&RuntimeEvent::WebhookOutcome {
                status_code: resp.status,
                duplicate,
                used_reply: resp.status == 200 && !resp.body.is_empty(),
            });
        resp
    }

    async fn handle_logged(
        &self,
        ingress: Arc<dyn WebhookIngress>,
        update: Update,
    ) -> (WebhookResponse, bool) {
        let cap = self.inner.actors.intake_capacity_for(&update);
        match cap {
            IntakeCapacity::NoKey => return (WebhookResponse::empty(200), false),
            IntakeCapacity::Closed => return (WebhookResponse::empty(503), false),
            IntakeCapacity::Ready | IntakeCapacity::Full | IntakeCapacity::Quarantined => {}
        }
        let has_ram_capacity = matches!(cap, IntakeCapacity::Ready);
        let outcome = ingress.admit_webhook(&update, has_ram_capacity).await;

        match outcome {
            Ok(IngressAdmission::Duplicate | IngressAdmission::DuplicateSeq(_)) => {
                // Confirmed duplicate while queue may be full: return 200 without starting a new turn.
                (WebhookResponse::empty(200), true)
            }
            Ok(IngressAdmission::Accepted) => {
                // Durably committed: dispatch into actors (log a warning if RAM filled concurrently
                // after disk commit so recovery/draining visibility is preserved).
                if let Err(rejected) = self.inner.actors.try_dispatch(update) {
                    warn!(
                        reason = %rejected.reason,
                        "durably admitted webhook update deferred for recovery because actor dispatch failed"
                    );
                }
                (WebhookResponse::empty(200), false)
            }
            Ok(IngressAdmission::Full | IngressAdmission::Unknown) => {
                (WebhookResponse::empty(503), false)
            }
            Err(err) => {
                warn!(
                    update_id = update.update_id,
                    error = %err,
                    "durable webhook ingress failed; returning HTTP 503"
                );
                (WebhookResponse::empty(503), false)
            }
        }
    }

    async fn handle_cluster_logged(
        ingress: Arc<dyn WebhookIngress>,
        update: Update,
    ) -> (WebhookResponse, bool) {
        match ingress.admit_webhook(&update, true).await {
            Ok(IngressAdmission::Accepted) => (WebhookResponse::empty(200), false),
            Ok(IngressAdmission::Duplicate | IngressAdmission::DuplicateSeq(_)) => {
                (WebhookResponse::empty(200), true)
            }
            Ok(IngressAdmission::Full | IngressAdmission::Unknown) => {
                (WebhookResponse::empty(503), false)
            }
            Err(err) => {
                warn!(
                    update_id = update.update_id,
                    error = %err,
                    "cluster webhook ingress failed; returning HTTP 503"
                );
                (WebhookResponse::empty(503), false)
            }
        }
    }

    async fn handle_in_memory(&self, update: Update, allow_webhook_reply: bool) -> WebhookResponse {
        if !allow_webhook_reply {
            return match self.inner.actors.try_dispatch(update) {
                Ok(ticket) => {
                    drop(ticket);
                    WebhookResponse::empty(200)
                }
                Err(rejected) => match rejected.reason {
                    RejectReason::NoKey => WebhookResponse::empty(200),
                    RejectReason::Full
                    | RejectReason::Capacity
                    | RejectReason::ActorLimit
                    | RejectReason::RestartLimit
                    | RejectReason::HopLimit
                    | RejectReason::Closed => WebhookResponse::empty(503),
                },
            };
        }

        let update_id = update.update_id;
        let Some((slot, mut rx)) = self.inner.reply_hub.try_register(update_id) else {
            // Another HTTP request for the exact same `update_id` already owns the reply slot;
            // dispatch without clobbering the active slot and return empty 200 / 503.
            return match self.inner.actors.try_dispatch(update) {
                Ok(ticket) => {
                    drop(ticket);
                    WebhookResponse::empty(200)
                }
                Err(rejected) => match rejected.reason {
                    RejectReason::NoKey => WebhookResponse::empty(200),
                    RejectReason::Full
                    | RejectReason::Capacity
                    | RejectReason::ActorLimit
                    | RejectReason::RestartLimit
                    | RejectReason::HopLimit
                    | RejectReason::Closed => WebhookResponse::empty(503),
                },
            };
        };
        let _guard = SlotCleanupGuard {
            hub: self.inner.reply_hub.clone(),
            update_id,
            slot: Arc::clone(&slot),
        };

        let mut ticket = match self.inner.actors.try_dispatch(update) {
            Ok(ticket) => ticket,
            Err(rejected) => {
                return match rejected.reason {
                    RejectReason::NoKey => WebhookResponse::empty(200),
                    RejectReason::Full
                    | RejectReason::Capacity
                    | RejectReason::ActorLimit
                    | RejectReason::RestartLimit
                    | RejectReason::HopLimit
                    | RejectReason::Closed => WebhookResponse::empty(503),
                };
            }
        };

        select! {
            res = &mut rx => {
                match res {
                    Ok(json_body) => WebhookResponse::json(200, json_body),
                    Err(_) => WebhookResponse::empty(200),
                }
            }
            _ = &mut ticket => {
                if slot.close() {
                    WebhookResponse::empty(200)
                } else if let Ok(json_body) = rx.try_recv() {
                    WebhookResponse::json(200, json_body)
                } else {
                    WebhookResponse::empty(200)
                }
            }
            () = sleep(self.inner.reply_timeout) => {
                if slot.close() {
                    WebhookResponse::empty(200)
                } else if let Ok(json_body) = rx.try_recv() {
                    WebhookResponse::json(200, json_body)
                } else {
                    WebhookResponse::empty(200)
                }
            }
        }
    }
}

fn normalize_route_path(raw: &str) -> Result<String, ConfigError> {
    if raw.is_empty()
        || !raw.starts_with('/')
        || raw.contains('?')
        || raw.contains('#')
        || raw.chars().any(char::is_whitespace)
    {
        return Err(ConfigError::InvalidWebhook(
            "route path must start with '/' and contain no query, fragment, or whitespace",
        ));
    }
    Ok(raw.to_owned())
}

fn join_public_url(base: &str, path: &str) -> Result<String, ConfigError> {
    let trimmed = base.trim_end_matches('/');
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.chars().any(char::is_whitespace)
    {
        return Err(ConfigError::InvalidWebhook(
            "public_url must be a valid http(s) origin without query or whitespace",
        ));
    }
    Ok(format!("{trimmed}{path}"))
}

#[cfg(test)]
mod tests {
    use std::future::{pending, ready};
    use std::sync::atomic::{AtomicBool, Ordering};

    use relega_core::bot::Bot;

    use super::*;

    struct ProbeIngress {
        healthy: Arc<AtomicBool>,
        hang: bool,
    }

    impl WebhookIngress for ProbeIngress {
        fn admit_webhook<'a>(
            &'a self,
            _update: &'a Update,
            _has_ram_capacity: bool,
        ) -> IngressFuture<'a, Result<IngressAdmission, String>> {
            Box::pin(async { Ok(IngressAdmission::Accepted) })
        }

        fn is_healthy(&self) -> IngressFuture<'_, bool> {
            if self.hang {
                Box::pin(async {
                    pending::<()>().await;
                    true
                })
            } else {
                let ok = self.healthy.load(Ordering::SeqCst);
                Box::pin(async move { ok })
            }
        }
    }

    fn dummy_ingress() -> ProbeIngress {
        ProbeIngress {
            healthy: Arc::new(AtomicBool::new(true)),
            hang: false,
        }
    }

    #[test]
    fn webhook_reply_and_durable_ingress_rejected_in_every_builder_order() {
        // Order 1: ack_boundary(InMemory { allow_webhook_reply: true }) then durable/cluster_ingress.
        let cfg1 = WebhookConfig::new("https://bot.example.com", "/wh")
            .ack_boundary(AckBoundary::InMemory {
                allow_webhook_reply: true,
            })
            .durable_ingress(dummy_ingress());
        assert!(matches!(
            cfg1.validate_and_resolve(),
            Err(ConfigError::WebhookReplyRequiresInMemory)
        ));

        let cfg2 = WebhookConfig::new("https://bot.example.com", "/wh")
            .ack_boundary(AckBoundary::InMemory {
                allow_webhook_reply: true,
            })
            .cluster_ingress(dummy_ingress());
        assert!(matches!(
            cfg2.validate_and_resolve(),
            Err(ConfigError::WebhookReplyRequiresInMemory)
        ));

        // Order 2: durable/cluster_ingress then ack_boundary(InMemory { allow_webhook_reply: true }).
        let cfg3 = WebhookConfig::new("https://bot.example.com", "/wh")
            .durable_ingress(dummy_ingress())
            .ack_boundary(AckBoundary::InMemory {
                allow_webhook_reply: true,
            });
        assert!(matches!(
            cfg3.validate_and_resolve(),
            Err(ConfigError::WebhookReplyRequiresInMemory)
        ));

        let cfg4 = WebhookConfig::new("https://bot.example.com", "/wh")
            .cluster_ingress(dummy_ingress())
            .ack_boundary(AckBoundary::InMemory {
                allow_webhook_reply: true,
            });
        assert!(matches!(
            cfg4.validate_and_resolve(),
            Err(ConfigError::WebhookReplyRequiresInMemory)
        ));

        // Order 3: ack_boundary(ClusterLogged) then ack_boundary(InMemory { true }) and vice versa.
        let cfg5 = WebhookConfig::new("https://bot.example.com", "/wh")
            .ack_boundary(AckBoundary::ClusterLogged(Arc::new(dummy_ingress())))
            .ack_boundary(AckBoundary::InMemory {
                allow_webhook_reply: true,
            });
        assert!(matches!(
            cfg5.validate_and_resolve(),
            Err(ConfigError::WebhookReplyRequiresInMemory)
        ));

        // Direct field mutation bypass after builder call is still caught.
        let mut cfg6 =
            WebhookConfig::new("https://bot.example.com", "/wh").cluster_ingress(dummy_ingress());
        cfg6.ack_boundary = Some(AckBoundary::InMemory {
            allow_webhook_reply: true,
        });
        assert!(matches!(
            cfg6.validate_and_resolve(),
            Err(ConfigError::WebhookReplyRequiresInMemory)
        ));
    }

    #[tokio::test]
    async fn cluster_logged_health_probes_backing_ingress_and_respects_timeout() {
        let healthy = Arc::new(AtomicBool::new(true));
        let actors = Registry::new(Bot::<(), (), _>::new(()), || ())
            .start()
            .expect("actors");
        let handle = WebhookHandle::new(
            actors.clone(),
            WebhookConfig::new("https://bot.example.com", "/wh")
                .health_probe_timeout(Duration::from_millis(50))
                .cluster_ingress(ProbeIngress {
                    healthy: Arc::clone(&healthy),
                    hang: false,
                }),
        )
        .expect("handle");

        let ok = handle.health().await;
        assert_eq!(ok.status, 200);
        let ok_json: Value = serde_json::from_slice(&ok.body).expect("json");
        assert_eq!(ok_json["status"], "healthy");

        healthy.store(false, Ordering::SeqCst);
        let unavail = handle.health().await;
        assert_eq!(unavail.status, 503);
        let unavail_json: Value = serde_json::from_slice(&unavail.body).expect("json");
        assert_eq!(unavail_json["status"], "unavailable");
        drop(handle);
        let _ = actors.shutdown(Duration::from_secs(1)).await;

        // Hung ingress probe must time out bounded by health_probe_timeout and return 503.
        let actors_hang = Registry::new(Bot::<(), (), _>::new(()), || ())
            .start()
            .expect("actors");
        let hang_handle = WebhookHandle::new(
            actors_hang.clone(),
            WebhookConfig::new("https://bot.example.com", "/wh")
                .health_probe_timeout(Duration::from_millis(40))
                .cluster_ingress(ProbeIngress {
                    healthy: Arc::new(AtomicBool::new(true)),
                    hang: true,
                }),
        )
        .expect("hang handle");
        let started = Instant::now();
        let timed_out = hang_handle.health().await;
        assert_eq!(timed_out.status, 503);
        assert!(started.elapsed() < Duration::from_millis(500));
        let body: Value = serde_json::from_slice(&timed_out.body).expect("json");
        assert_eq!(body["status"], "unavailable");
        drop(hang_handle);
        let _ = actors_hang.shutdown(Duration::from_secs(1)).await;
    }

    #[derive(Clone, Default)]
    struct MockApi {
        calls: Arc<Mutex<Vec<&'static str>>>,
        bool_result: bool,
        fail: bool,
    }

    impl MockApi {
        fn ok() -> Self {
            Self {
                calls: Arc::new(Mutex::new(Vec::new())),
                bool_result: true,
                fail: false,
            }
        }

        fn calls(&self) -> Vec<&'static str> {
            self.calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    impl Execute<AnswerCallbackQuery> for MockApi {
        type Error = &'static str;

        fn execute(
            &self,
            _request: AnswerCallbackQuery,
        ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
            self.calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(AnswerCallbackQuery::METHOD);
            ready(if self.fail {
                Err("api_fail")
            } else {
                Ok(self.bool_result)
            })
        }
    }

    impl Execute<DeleteMessage> for MockApi {
        type Error = &'static str;

        fn execute(
            &self,
            _request: DeleteMessage,
        ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
            self.calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(DeleteMessage::METHOD);
            ready(Ok(self.bool_result))
        }
    }

    impl Execute<SetMessageReaction> for MockApi {
        type Error = &'static str;

        fn execute(
            &self,
            _request: SetMessageReaction,
        ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
            self.calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(SetMessageReaction::METHOD);
            ready(Ok(self.bool_result))
        }
    }

    impl Execute<SendChatAction> for MockApi {
        type Error = &'static str;

        fn execute(
            &self,
            _request: SendChatAction,
        ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
            self.calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(SendChatAction::METHOD);
            ready(Ok(self.bool_result))
        }
    }

    impl Execute<SendMessage> for MockApi {
        type Error = &'static str;

        fn execute(
            &self,
            _request: SendMessage,
        ) -> impl Future<Output = Result<Message, Self::Error>> + Send {
            self.calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(SendMessage::METHOD);
            let msg = serde_json::from_value(json!({
                "message_id": 77,
                "date": 0,
                "chat": { "id": 1, "type": "private" }
            }))
            .expect("valid message json");
            ready(Ok(msg))
        }
    }

    #[tokio::test]
    async fn webhook_responder_scoped_methods_capture_when_not_bypassed() {
        let hub = WebhookReplyHub::new();
        let api = MockApi::ok();
        let responder = WebhookResponder::new(api.clone(), hub.clone());
        let scope = TurnScope::new();

        let (_s1, rx1) = hub.try_register(101).expect("slot 101");
        let res = responder
            .answer_callback_query_in(&scope, 101, AnswerCallbackQuery::new("cb-101"))
            .await
            .expect("answer ok");
        assert_eq!(res, WebhookSendOutcome::UnconfirmedInResponse);
        assert!(scope.is_callback_answered("cb-101"));
        assert!(!scope.try_claim_callback_answer("cb-101"));
        let body1: Value = serde_json::from_slice(&rx1.await.expect("captured")).expect("json");
        assert_eq!(body1["method"], AnswerCallbackQuery::METHOD);

        let (_s2, rx2) = hub.try_register(102).expect("slot 102");
        assert_eq!(
            responder
                .send_text_fire_and_forget_in(&scope, 102, SendMessage::new(1_i64, "hi"))
                .await
                .expect("send ok"),
            WebhookSendOutcome::UnconfirmedInResponse
        );
        let body2: Value = serde_json::from_slice(&rx2.await.expect("captured")).expect("json");
        assert_eq!(body2["method"], SendMessage::METHOD);

        let (_s3, rx3) = hub.try_register(103).expect("slot 103");
        assert_eq!(
            responder
                .delete_message_in(&scope, 103, DeleteMessage::new(1_i64, 5))
                .await
                .expect("delete ok"),
            WebhookSendOutcome::UnconfirmedInResponse
        );
        let body3: Value = serde_json::from_slice(&rx3.await.expect("captured")).expect("json");
        assert_eq!(body3["method"], DeleteMessage::METHOD);

        let (_s4, rx4) = hub.try_register(104).expect("slot 104");
        assert_eq!(
            responder
                .set_message_reaction_in(&scope, 104, SetMessageReaction::new(1_i64, 5))
                .await
                .expect("react ok"),
            WebhookSendOutcome::UnconfirmedInResponse
        );
        let body4: Value = serde_json::from_slice(&rx4.await.expect("captured")).expect("json");
        assert_eq!(body4["method"], SetMessageReaction::METHOD);

        let (_s5, rx5) = hub.try_register(105).expect("slot 105");
        assert_eq!(
            responder
                .send_chat_action_in(&scope, 105, SendChatAction::new(1_i64, "typing"))
                .await
                .expect("action ok"),
            WebhookSendOutcome::UnconfirmedInResponse
        );
        let body5: Value = serde_json::from_slice(&rx5.await.expect("captured")).expect("json");
        assert_eq!(body5["method"], SendChatAction::METHOD);
        assert!(api.calls().is_empty());
    }

    #[tokio::test]
    async fn webhook_responder_scoped_methods_bypass_when_guard_active() {
        let hub = WebhookReplyHub::new();
        let api = MockApi::ok();
        let responder = WebhookResponder::new(api.clone(), hub.clone());
        let bypass_scope = TurnScope::new();
        let _bypass = bypass_scope.bypass_webhook_reply();

        let (b1, mut brx1) = hub.try_register(201).expect("slot 201");
        assert_eq!(
            responder
                .answer_callback_query_in(&bypass_scope, 201, AnswerCallbackQuery::new("cb-201"))
                .await
                .expect("answer bypassed"),
            WebhookSendOutcome::Confirmed(true)
        );
        assert!(bypass_scope.is_callback_answered("cb-201"));
        assert!(b1.close(), "bypassed call must leave webhook slot open");
        assert!(brx1.try_recv().is_err());

        let (b2, _brx2) = hub.try_register(202).expect("slot 202");
        let sent = responder
            .send_text_fire_and_forget_in(&bypass_scope, 202, SendMessage::new(1_i64, "real"))
            .await
            .expect("send bypassed");
        assert!(matches!(sent, WebhookSendOutcome::Confirmed(msg) if msg.message_id == 77));
        assert!(b2.close());

        let (b3, _brx3) = hub.try_register(203).expect("slot 203");
        assert_eq!(
            responder
                .delete_message_in(&bypass_scope, 203, DeleteMessage::new(1_i64, 9))
                .await
                .expect("delete bypassed"),
            WebhookSendOutcome::Confirmed(true)
        );
        assert!(b3.close());

        let (b4, _brx4) = hub.try_register(204).expect("slot 204");
        assert_eq!(
            responder
                .set_message_reaction_in(&bypass_scope, 204, SetMessageReaction::new(1_i64, 9))
                .await
                .expect("react bypassed"),
            WebhookSendOutcome::Confirmed(true)
        );
        assert!(b4.close());

        let (b5, _brx5) = hub.try_register(205).expect("slot 205");
        assert_eq!(
            responder
                .send_chat_action_in(&bypass_scope, 205, SendChatAction::new(1_i64, "typing"))
                .await
                .expect("action bypassed"),
            WebhookSendOutcome::Confirmed(true)
        );
        assert!(b5.close());

        assert_eq!(
            api.calls(),
            vec![
                AnswerCallbackQuery::METHOD,
                SendMessage::METHOD,
                DeleteMessage::METHOD,
                SetMessageReaction::METHOD,
                SendChatAction::METHOD,
            ]
        );
    }

    #[tokio::test]
    async fn webhook_responder_execute_always_bypasses_and_failed_answer_does_not_mark_scope() {
        let hub = WebhookReplyHub::new();
        let api = MockApi::ok();
        let responder = WebhookResponder::new(api.clone(), hub.clone());

        // `Execute` trait implementation ALWAYS bypasses webhook reply even with open slot & no bypass guard.
        let (slot, mut rx) = hub.try_register(301).expect("slot 301");
        let msg = Execute::execute(&responder, SendMessage::new(1_i64, "direct"))
            .await
            .expect("direct execute");
        assert_eq!(msg.message_id, 77);
        assert!(
            slot.close(),
            "Execute must never capture webhook reply slot"
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(api.calls(), vec![SendMessage::METHOD]);

        // Unsuccessful or false `answerCallbackQuery` does not mark `scope` answered.
        let false_api = MockApi {
            calls: Arc::new(Mutex::new(Vec::new())),
            bool_result: false,
            fail: false,
        };
        let false_responder = WebhookResponder::new(false_api, hub.clone());
        let scope = TurnScope::new();
        let _bypass = scope.bypass_webhook_reply();
        assert_eq!(
            false_responder
                .answer_callback_query_in(&scope, 302, AnswerCallbackQuery::new("cb-false"))
                .await
                .expect("false ok"),
            WebhookSendOutcome::Confirmed(false)
        );
        assert!(!scope.is_callback_answered("cb-false"));

        let err_api = MockApi {
            calls: Arc::new(Mutex::new(Vec::new())),
            bool_result: true,
            fail: true,
        };
        let err_responder = WebhookResponder::new(err_api, hub);
        assert_eq!(
            err_responder
                .answer_callback_query_in(&scope, 303, AnswerCallbackQuery::new("cb-err"))
                .await,
            Err("api_fail")
        );
        assert!(!scope.is_callback_answered("cb-err"));
    }
}
