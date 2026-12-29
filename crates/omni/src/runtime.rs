//! Shared stateful [`OmniActor`] runtime with per-key turn serialization, persistent
//! [`KeyValueStore`] state, built-in localized cross-channel `/link` handoff, live pub/sub
//! turn notifications, and channel adapters for Telegram, Discord, and Web.

use std::collections::BTreeMap;
use std::future::Future;
use std::mem::take;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(feature = "discord")]
use relega_discord::{InteractionEnvelope, InteractionKind};
#[cfg(feature = "discord")]
use relega_discord_types::{ChannelId, GuildId};
#[cfg(feature = "i18n")]
use relega_i18n::Catalog;
use relega_storage::{KeyValueStore, StorageError};
#[cfg(feature = "telegram")]
use relega_telegram_types::model::{MaybeInaccessibleMessage, Update};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use thiserror::Error;

use crate::channel::{
    ChannelPeer, IdentityLinker, LinkError, OmniChannel, OmniKey, SessionSharePolicy,
};
use crate::dialog::{OmniDialog, OmniDialogStep};
use crate::event::OmniEvent;
use crate::form::OmniFormSpec;
use crate::i18n::OmniI18n;
use crate::sync::KeyMutex;
use crate::ui::{ChannelOptions, OmniForm, OmniRichText, OmniScreen};

/// Outbound portable reply produced by an [`OmniActor`] turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OmniReply {
    /// Formatted rich text message with per-channel extra options.
    Text {
        /// Portable rich text body.
        text: OmniRichText,
        /// Per-channel presentation overrides.
        options: ChannelOptions,
    },
    /// Portable interactive screen (Telegram `InlineKeyboard` / Discord Components V2 / Web JSON).
    Screen(OmniScreen),
    /// Portable input form (Discord Modals V2 / Telegram sequential prompt / Web JSON schema).
    Form(OmniForm),
    /// Ephemeral feedback toast / alert (Telegram `answerCallbackQuery`, Discord ephemeral, Web toast).
    Notice {
        /// Short notice text.
        text: OmniRichText,
        /// Whether Telegram should render a modal alert dialog instead of a brief top toast.
        alert: bool,
        /// Per-channel presentation overrides.
        options: ChannelOptions,
    },
}

impl OmniReply {
    /// Render this reply into a Web JSON frame suitable for Axum WebSocket / HTTP responses.
    #[must_use]
    pub fn to_web_json(&self) -> Value {
        match self {
            Self::Text { text, options } => json!({
                "kind": "text",
                "html": text.to_telegram_html(),
                "plain": text.to_plain_text(),
                "web": options.web,
            }),
            Self::Screen(screen) => screen.render_web_json(),
            Self::Form(form) => form.render_web_json(),
            Self::Notice {
                text,
                alert,
                options,
            } => json!({
                "kind": "notice",
                "alert": alert,
                "html": text.to_telegram_html(),
                "plain": text.to_plain_text(),
                "toast": true,
                "web": options.web,
            }),
        }
    }
}

/// Internal directive queued via [`OmniCtx`] helpers and executed by [`crate::bot::OmniBot`].
#[derive(Clone, Debug)]
pub(crate) enum BotDirective {
    OpenDialog {
        dialog_id: String,
        step_wire: String,
    },
    RefreshDialog,
    CloseDialog,
    OpenForm(OmniForm),
}

/// Turn execution context passed to [`OmniActor::handle`], offering portable reply builders,
/// localization (`ctx.t(...)`), dialog/form helpers, and native channel escape hatches
/// (`as_telegram()`, `as_discord()`, `as_web()`).
#[derive(Debug)]
pub struct OmniCtx {
    peer: ChannelPeer,
    key: OmniKey,
    native: Option<Value>,
    i18n: OmniI18n,
    locale: Mutex<String>,
    locale_override: Mutex<Option<String>>,
    replies: Mutex<Vec<OmniReply>>,
    directives: Mutex<Vec<BotDirective>>,
}

impl OmniCtx {
    fn new(
        peer: ChannelPeer,
        key: OmniKey,
        native: Option<Value>,
        i18n: OmniI18n,
        resolved_locale: String,
    ) -> Self {
        Self {
            peer,
            key,
            native,
            i18n,
            locale: Mutex::new(resolved_locale),
            locale_override: Mutex::new(None),
            replies: Mutex::new(Vec::new()),
            directives: Mutex::new(Vec::new()),
        }
    }

    /// Construct a lightweight test context for pure unit tests.
    #[must_use]
    pub fn for_test(peer: ChannelPeer, key: OmniKey, i18n: OmniI18n) -> Self {
        let loc = i18n.resolve_locale(None, peer.locale.as_deref());
        Self::new(peer, key, None, i18n, loc)
    }

    /// Originating channel (`Telegram`, `Discord`, or `Web`).
    #[must_use]
    pub const fn channel(&self) -> OmniChannel {
        self.peer.channel()
    }

    /// Originating peer metadata.
    #[must_use]
    pub const fn peer(&self) -> &ChannelPeer {
        &self.peer
    }

    /// Resolved canonical actor key (either per-channel or shared [`OmniKey::LinkedAccount`]).
    #[must_use]
    pub const fn key(&self) -> &OmniKey {
        &self.key
    }

    /// Active resolved locale code for this turn (e.g. `"en"` or `"ru"`).
    #[must_use]
    pub fn locale(&self) -> String {
        self.locale
            .lock()
            .map_or_else(|_| self.i18n.default_locale().to_owned(), |g| g.clone())
    }

    /// Update the active locale immediately for this turn and persist it in [`crate::bot::OmniSession`].
    pub fn set_locale(&self, locale: impl Into<String>) {
        let resolved = self.i18n.resolve_locale(Some(&locale.into()), None);
        if let Ok(mut guard) = self.locale.lock() {
            guard.clone_from(&resolved);
        }
        if let Ok(mut guard) = self.locale_override.lock() {
            *guard = Some(resolved);
        }
    }

    pub(crate) fn take_locale_override(&self) -> Option<String> {
        self.locale_override.lock().ok().and_then(|mut g| g.take())
    }

    pub(crate) fn set_resolved_locale_without_override(&self, locale: String) {
        if let Ok(mut guard) = self.locale.lock() {
            *guard = locale;
        }
    }

    pub(crate) fn i18n(&self) -> &OmniI18n {
        &self.i18n
    }

    /// Translate `key` using the active turn locale.
    #[must_use]
    pub fn t(&self, key: &str) -> String {
        let loc = self.locale();
        self.i18n.translate(&loc, key, &[])
    }

    /// Translate `key` with named interpolation arguments (`{name}`) using the active turn locale.
    #[must_use]
    pub fn t_args(&self, key: &str, args: &[(&str, &str)]) -> String {
        let loc = self.locale();
        self.i18n.translate(&loc, key, args)
    }

    /// Translate `key` if provided and present; otherwise return `fallback`.
    #[must_use]
    pub fn t_or(&self, key: Option<&str>, fallback: &str) -> String {
        let loc = self.locale();
        self.i18n.translate_or(&loc, key, fallback)
    }

    /// Native escape hatch returning the raw Telegram JSON payload when handling a Telegram turn.
    #[must_use]
    pub fn as_telegram(&self) -> Option<&Value> {
        (self.peer.channel() == OmniChannel::Telegram)
            .then_some(self.native.as_ref())
            .flatten()
    }

    /// Native escape hatch returning the raw Discord JSON payload when handling a Discord turn.
    #[must_use]
    pub fn as_discord(&self) -> Option<&Value> {
        (self.peer.channel() == OmniChannel::Discord)
            .then_some(self.native.as_ref())
            .flatten()
    }

    /// Native escape hatch returning the raw Web JSON payload when handling a Web turn.
    #[must_use]
    pub fn as_web(&self) -> Option<&Value> {
        (self.peer.channel() == OmniChannel::Web)
            .then_some(self.native.as_ref())
            .flatten()
    }

    /// Queue a plain-text reply using default channel options.
    pub fn reply(&self, text: impl Into<String>) {
        self.reply_rich(OmniRichText::plain(text), ChannelOptions::new());
    }

    /// Queue a formatted rich-text reply with per-channel [`ChannelOptions`].
    pub fn reply_rich(&self, text: OmniRichText, options: ChannelOptions) {
        if let Ok(mut guard) = self.replies.lock() {
            guard.push(OmniReply::Text { text, options });
        }
    }

    /// Queue a portable [`OmniScreen`] (renders to `InlineKeyboard` / Components V2 / Web JSON).
    pub fn screen(&self, screen: OmniScreen) {
        if let Ok(mut guard) = self.replies.lock() {
            guard.push(OmniReply::Screen(screen));
        }
    }

    /// Queue a portable [`OmniForm`] (renders to Discord Modals V2 / Telegram step prompt / Web schema).
    pub fn form(&self, form: OmniForm) {
        if let Ok(mut guard) = self.replies.lock() {
            guard.push(OmniReply::Form(form));
        }
    }

    /// Queue a transient toast/ephemeral notice (Telegram callback toast / Discord ephemeral / Web toast).
    pub fn toast(&self, text: impl Into<String>) {
        self.push_notice(OmniRichText::plain(text), false);
    }

    /// Queue an emphasized alert notice (Telegram callback alert / Discord ephemeral / Web toast).
    pub fn alert(&self, text: impl Into<String>) {
        self.push_notice(OmniRichText::plain(text), true);
    }

    fn push_notice(&self, text: OmniRichText, alert: bool) {
        let options = ChannelOptions::new()
            .with_discord(|d| d.ephemeral = true)
            .with_web(|w| w.toast = true);
        if let Ok(mut guard) = self.replies.lock() {
            guard.push(OmniReply::Notice {
                text,
                alert,
                options,
            });
        }
    }

    /// Request opening `D` at its initial window (`D::INITIAL`) inside [`crate::bot::OmniBot`].
    pub fn open_dialog<D: OmniDialog>(&self) {
        self.open_dialog_at::<D>(D::INITIAL);
    }

    /// Request opening `D` directly at `step` inside [`crate::bot::OmniBot`].
    pub fn open_dialog_at<D: OmniDialog>(&self, step: D::Step) {
        if let Ok(mut guard) = self.directives.lock() {
            guard.push(BotDirective::OpenDialog {
                dialog_id: D::ID.to_owned(),
                step_wire: step.wire_id().to_owned(),
            });
        }
    }

    /// Request re-rendering the currently active dialog (e.g. after `/lang` switches locale).
    pub fn refresh_dialog(&self) {
        if let Ok(mut guard) = self.directives.lock() {
            guard.push(BotDirective::RefreshDialog);
        }
    }

    /// Request closing the currently active dialog.
    pub fn close_dialog(&self) {
        if let Ok(mut guard) = self.directives.lock() {
            guard.push(BotDirective::CloseDialog);
        }
    }

    /// Request opening a typed [`OmniFormSpec`] form from a command or bot-level handler.
    pub fn open_form<F: OmniFormSpec>(&self) {
        let built = F::build_form(self);
        if let Ok(mut guard) = self.directives.lock() {
            guard.push(BotDirective::OpenForm(built));
        }
    }

    pub(crate) fn take_directives(&self) -> Vec<BotDirective> {
        self.directives
            .lock()
            .map(|mut g| take(&mut *g))
            .unwrap_or_default()
    }

    pub(crate) fn take_replies(&self) -> Vec<OmniReply> {
        self.replies
            .lock()
            .map(|mut g| take(&mut *g))
            .unwrap_or_default()
    }

    pub(crate) fn set_replies(&self, next: Vec<OmniReply>) {
        if let Ok(mut guard) = self.replies.lock() {
            *guard = next;
        }
    }

    fn into_replies(self) -> Vec<OmniReply> {
        self.replies.into_inner().unwrap_or_default()
    }
}

/// Stateful omni-channel actor trait implemented once and hosted across Telegram, Discord, and Web.
pub trait OmniActor: Send + Sync {
    /// Durable state persisted across turns and shared across linked channels.
    type State: Default + Clone + Serialize + DeserializeOwned + Send + Sync;

    /// Optional hook allowing [`OmniRuntime`] to read the user's persisted locale preference
    /// (used for built-in `/link` replies as well as turn context initialization).
    fn saved_locale(_state: &Self::State) -> Option<&str> {
        None
    }

    /// Handle one normalized [`OmniEvent`] and update `state`.
    fn handle(
        &self,
        state: &mut Self::State,
        ctx: &OmniCtx,
        event: OmniEvent,
    ) -> impl Future<Output = ()> + Send;
}

/// Errors produced by [`OmniRuntime`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum OmniError {
    /// Storage backend error.
    #[error("omni storage error: {0}")]
    Storage(#[from] StorageError),
    /// Account linking error.
    #[error("omni identity link error: {0}")]
    Link(#[from] LinkError),
    /// State JSON codec error.
    #[error("omni state serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Result of executing one turn inside [`OmniRuntime`].
#[derive(Clone, Debug)]
pub struct OmniTurnResult<St> {
    /// Monotonic runtime-local turn sequence number (used by WebSocket subscribers to deduplicate).
    pub turn_id: u64,
    /// Resolved actor key that handled the turn.
    pub key: OmniKey,
    /// Post-turn persisted actor state.
    pub state: St,
    /// Portable replies emitted during the turn.
    pub replies: Vec<OmniReply>,
}

/// Broadcast notification emitted after every completed turn for live cross-channel sync
/// (for example pushing Telegram/Discord state updates to connected WebSocket clients).
#[derive(Clone, Debug)]
pub struct OmniTurnUpdate {
    /// Monotonic runtime-local turn sequence number matching [`OmniTurnResult::turn_id`].
    pub turn_id: u64,
    /// Canonical actor key that completed a turn.
    pub key: OmniKey,
    /// Originating platform that triggered the turn.
    pub source_channel: OmniChannel,
    /// Portable replies emitted during the turn.
    pub replies: Vec<OmniReply>,
    /// Post-turn state encoded as JSON for live Web UI inspection.
    pub state_json: Value,
}

type TurnSubscriber = Arc<dyn Fn(&OmniTurnUpdate) + Send + Sync>;

/// Persistent multi-channel runtime hosting one [`OmniActor`] simultaneously across
/// Telegram, Discord, and Web over any [`KeyValueStore`].
///
/// Guarantees per-[`OmniKey`] turn serialization, atomic `/link` account migration,
/// localized built-in `/link` replies, and live pub/sub fan-out for WebSocket clients.
pub struct OmniRuntime<A, S> {
    actor: A,
    store: S,
    linker: IdentityLinker<S>,
    policy: SessionSharePolicy,
    link_ttl: Duration,
    auto_handle_link_command: bool,
    i18n: OmniI18n,
    locks: KeyMutex,
    next_turn_id: AtomicU64,
    subscribers: Mutex<Vec<TurnSubscriber>>,
}

impl<A: OmniActor, S: KeyValueStore + Clone> OmniRuntime<A, S> {
    /// Create a new [`OmniRuntime`] sharing state automatically once accounts are linked.
    #[must_use]
    pub fn new(actor: A, store: S) -> Self {
        let linker = IdentityLinker::new(store.clone());
        Self {
            actor,
            store,
            linker,
            policy: SessionSharePolicy::ShareWhenLinked,
            link_ttl: Duration::from_secs(600),
            auto_handle_link_command: true,
            i18n: OmniI18n::default(),
            locks: KeyMutex::new(),
            next_turn_id: AtomicU64::new(1),
            subscribers: Mutex::new(Vec::new()),
        }
    }

    /// Override [`SessionSharePolicy`] (`ShareWhenLinked` vs `PerChannelOnly`).
    #[must_use]
    pub const fn with_share_policy(mut self, policy: SessionSharePolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Override the TTL of generated `/link` codes (default: 10 minutes).
    #[must_use]
    pub const fn with_link_ttl(mut self, ttl: Duration) -> Self {
        self.link_ttl = ttl;
        self
    }

    /// Enable or disable built-in `/link` and `/link <code>` command handling (enabled by default).
    #[must_use]
    pub const fn with_auto_link_command(mut self, enabled: bool) -> Self {
        self.auto_handle_link_command = enabled;
        self
    }

    /// Attach a custom [`OmniI18n`] translator to this runtime.
    #[must_use]
    pub fn with_i18n(mut self, i18n: OmniI18n) -> Self {
        self.i18n = i18n;
        self
    }

    /// Attach a [`relega_i18n::Catalog`] directly to this runtime.
    #[cfg(feature = "i18n")]
    #[must_use]
    pub fn with_catalog(mut self, catalog: Catalog) -> Self {
        self.i18n = OmniI18n::from_catalog(catalog);
        self
    }

    /// Borrow the attached [`OmniI18n`] translator.
    #[must_use]
    pub const fn i18n(&self) -> &OmniI18n {
        &self.i18n
    }

    /// Borrow the underlying [`OmniActor`].
    #[must_use]
    pub const fn actor(&self) -> &A {
        &self.actor
    }

    /// Borrow the underlying [`IdentityLinker`].
    #[must_use]
    pub const fn linker(&self) -> &IdentityLinker<S> {
        &self.linker
    }

    /// Register a callback invoked after every completed turn across all channels.
    pub fn subscribe(&self, listener: impl Fn(&OmniTurnUpdate) + Send + Sync + 'static) {
        if let Ok(mut guard) = self.subscribers.lock() {
            guard.push(Arc::new(listener));
        }
    }

    /// Resolve the current [`OmniKey`] for `peer` without mutating state.
    pub async fn resolve_key(&self, peer: &ChannelPeer) -> Result<OmniKey, OmniError> {
        Ok(self.linker.resolve_key(peer, self.policy).await?)
    }

    /// Read the current persisted state for `key`, or `A::State::default()` if absent.
    pub async fn load_state(&self, key: &OmniKey) -> Result<A::State, OmniError> {
        let Some(raw) = self.store.get(&key.storage_key()).await? else {
            return Ok(A::State::default());
        };
        Ok(serde_json::from_slice(&raw)?)
    }

    /// Dispatch one inbound event from Telegram, Discord, or Web through the shared [`OmniActor`].
    pub async fn dispatch(
        &self,
        peer: ChannelPeer,
        event: OmniEvent,
        native: Option<Value>,
    ) -> Result<OmniTurnResult<A::State>, OmniError> {
        let source_channel = peer.channel();

        if self.auto_handle_link_command
            && let OmniEvent::Command { name, args, .. } = &event
            && name == "link"
        {
            let res = self.handle_builtin_link(peer, args).await?;
            self.notify_subscribers(&res, source_channel);
            return Ok(res);
        }

        let key = self.linker.resolve_key(&peer, self.policy).await?;
        let _lane = self.locks.lock(key.storage_key()).await;

        let mut state = self.load_state(&key).await?;
        let resolved_locale = self
            .i18n
            .resolve_locale(A::saved_locale(&state), peer.locale.as_deref());
        let ctx = OmniCtx::new(
            peer,
            key.clone(),
            native,
            self.i18n.clone(),
            resolved_locale,
        );
        self.actor.handle(&mut state, &ctx, event).await;
        let encoded = serde_json::to_vec(&state)?;
        self.store.set(&key.storage_key(), &encoded, None).await?;

        let turn_id = self.next_turn_id.fetch_add(1, Ordering::Relaxed);
        let result = OmniTurnResult {
            turn_id,
            key,
            state,
            replies: ctx.into_replies(),
        };
        self.notify_subscribers(&result, source_channel);
        Ok(result)
    }

    fn notify_subscribers(&self, result: &OmniTurnResult<A::State>, source_channel: OmniChannel) {
        let listeners: Vec<TurnSubscriber> = self
            .subscribers
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        if listeners.is_empty() {
            return;
        }
        let state_json = serde_json::to_value(&result.state).unwrap_or(Value::Null);
        let update = OmniTurnUpdate {
            turn_id: result.turn_id,
            key: result.key.clone(),
            source_channel,
            replies: result.replies.clone(),
            state_json,
        };
        for listener in listeners {
            listener(&update);
        }
    }

    async fn handle_builtin_link(
        &self,
        peer: ChannelPeer,
        args: &[(String, String)],
    ) -> Result<OmniTurnResult<A::State>, OmniError> {
        let supplied_code = args
            .first()
            .map(|(_, v)| v.trim())
            .filter(|s| !s.is_empty());

        if let Some(code) = supplied_code {
            match self.linker.complete_link(code, &peer.user).await {
                Ok(account_id) => {
                    let key = OmniKey::LinkedAccount(account_id.clone());
                    let _lane = self.locks.lock(key.storage_key()).await;
                    let state = self.load_state(&key).await?;
                    let locale = self
                        .i18n
                        .resolve_locale(A::saved_locale(&state), peer.locale.as_deref());
                    let ctx = OmniCtx::new(peer, key.clone(), None, self.i18n.clone(), locale);
                    let msg = ctx.t_args("omni.link.linked", &[("account_id", &account_id)]);
                    ctx.reply_rich(
                        OmniRichText::plain(msg),
                        ChannelOptions::new().with_discord(|d| d.ephemeral = true),
                    );
                    let turn_id = self.next_turn_id.fetch_add(1, Ordering::Relaxed);
                    return Ok(OmniTurnResult {
                        turn_id,
                        key,
                        state,
                        replies: ctx.into_replies(),
                    });
                }
                Err(LinkError::InvalidOrExpiredCode) => {
                    let key = self.linker.resolve_key(&peer, self.policy).await?;
                    let _lane = self.locks.lock(key.storage_key()).await;
                    let state = self.load_state(&key).await?;
                    let locale = self
                        .i18n
                        .resolve_locale(A::saved_locale(&state), peer.locale.as_deref());
                    let ctx = OmniCtx::new(peer, key.clone(), None, self.i18n.clone(), locale);
                    let msg = ctx.t("omni.link.invalid");
                    ctx.reply_rich(
                        OmniRichText::plain(msg),
                        ChannelOptions::new().with_discord(|d| d.ephemeral = true),
                    );
                    let turn_id = self.next_turn_id.fetch_add(1, Ordering::Relaxed);
                    return Ok(OmniTurnResult {
                        turn_id,
                        key,
                        state,
                        replies: ctx.into_replies(),
                    });
                }
                Err(other) => return Err(OmniError::Link(other)),
            }
        }

        // Migrate any existing per-channel state onto the newly issued LinkedAccount key.
        let prior_key = self.linker.resolve_key(&peer, self.policy).await?;
        let _prior_lane = self.locks.lock(prior_key.storage_key()).await;
        let prior_state = self.load_state(&prior_key).await?;
        let tok = self.linker.begin_link(&peer.user, self.link_ttl).await?;
        let linked_key = OmniKey::LinkedAccount(tok.account_id.clone());
        if prior_key != linked_key && self.store.get(&linked_key.storage_key()).await?.is_none() {
            let encoded = serde_json::to_vec(&prior_state)?;
            self.store
                .set(&linked_key.storage_key(), &encoded, None)
                .await?;
        }
        let state = self.load_state(&linked_key).await?;
        let locale = self
            .i18n
            .resolve_locale(A::saved_locale(&state), peer.locale.as_deref());
        let ctx = OmniCtx::new(peer, linked_key.clone(), None, self.i18n.clone(), locale);
        let msg = ctx.t_args("omni.link.prompt", &[("code", &tok.code)]);
        ctx.reply_rich(
            OmniRichText::plain(msg),
            ChannelOptions::new().with_discord(|d| d.ephemeral = true),
        );
        let turn_id = self.next_turn_id.fetch_add(1, Ordering::Relaxed);
        Ok(OmniTurnResult {
            turn_id,
            key: linked_key,
            state,
            replies: ctx.into_replies(),
        })
    }
}

/// Telegram callback query coordinates extracted for `answerCallbackQuery` and edit-in-place.
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TelegramCallbackInfo {
    /// Unique callback query ID to answer.
    pub callback_query_id: String,
    /// Originating chat ID.
    pub chat_id: i64,
    /// Message ID carrying the inline keyboard (when accessible).
    pub message_id: Option<i64>,
}

/// Extract callback coordinates from a Telegram [`Update`], if it is a `callback_query`.
#[cfg(feature = "telegram")]
#[must_use]
pub fn telegram_callback_info(update: &Update) -> Option<TelegramCallbackInfo> {
    let cb = update.callback_query.as_ref()?;
    let (chat_id, message_id) = match cb.message.as_deref() {
        Some(MaybeInaccessibleMessage::Message(m)) => (m.chat.id, Some(m.message_id)),
        Some(MaybeInaccessibleMessage::Inaccessible(m)) => (m.chat.id, Some(m.message_id)),
        _ => (cb.from.id, None),
    };
    Some(TelegramCallbackInfo {
        callback_query_id: cb.id.clone(),
        chat_id,
        message_id,
    })
}

/// Adapt an incoming Telegram [`Update`] into `(ChannelPeer, OmniEvent, Value)`.
#[cfg(feature = "telegram")]
#[must_use]
pub fn telegram_event_from_update(update: &Update) -> Option<(ChannelPeer, OmniEvent, Value)> {
    let raw = serde_json::to_value(update).ok()?;
    if let Some(msg) = &update.message {
        let user = msg.from.as_ref()?;
        let text = msg.text.as_deref()?;
        let mut peer = ChannelPeer::telegram(msg.chat.id, user.id);
        peer.display_name = Some(user.first_name.clone());
        peer.locale.clone_from(&user.language_code);
        return Some((peer, OmniEvent::from_text(text), raw));
    }
    if let Some(cb) = &update.callback_query {
        let data = cb.data.as_deref()?;
        let chat_id = match cb.message.as_deref() {
            Some(MaybeInaccessibleMessage::Message(m)) => m.chat.id,
            Some(MaybeInaccessibleMessage::Inaccessible(m)) => m.chat.id,
            _ => cb.from.id,
        };
        let mut peer = ChannelPeer::telegram(chat_id, cb.from.id);
        peer.display_name = Some(cb.from.first_name.clone());
        peer.locale.clone_from(&cb.from.language_code);
        return Some((peer, OmniEvent::from_action_id(data), raw));
    }
    None
}

/// Adapt an incoming Discord [`InteractionEnvelope`] into `(ChannelPeer, OmniEvent, Value)`.
#[cfg(feature = "discord")]
#[must_use]
pub fn discord_event_from_interaction(
    env: &InteractionEnvelope,
) -> Option<(ChannelPeer, OmniEvent, Value)> {
    let channel_id = env.channel_id.map_or(0, ChannelId::get);
    let mut peer = ChannelPeer::discord(
        env.guild_id.map(GuildId::get),
        channel_id,
        env.user_id.get(),
    );
    if !env.username.is_empty() {
        peer.display_name = Some(env.username.clone());
    }
    peer.locale = env.locale.clone().or_else(|| env.guild_locale.clone());

    let event = match env.kind {
        InteractionKind::ApplicationCommand => {
            let name = env.command_name()?.to_ascii_lowercase();
            let args: Vec<(String, String)> = env
                .options()
                .iter()
                .filter_map(|opt| {
                    let k = opt.get("name")?.as_str()?.to_owned();
                    let v = match opt.get("value")? {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    Some((k, v))
                })
                .collect();
            let raw_text = format!("/{name}");
            OmniEvent::Command {
                name,
                args,
                raw_text,
            }
        }
        InteractionKind::MessageComponent => OmniEvent::from_action_id(env.custom_id()?),
        InteractionKind::ModalSubmit => {
            let form_id = env.custom_id()?.to_owned();
            let mut values = BTreeMap::new();
            for row in env.modal_components() {
                // Modals V2 Label (`type: 18`) wrapping `component`, or legacy ActionRow (`type: 1`)
                if let Some(comp) = row.get("component") {
                    extract_modal_component_value(comp, &mut values);
                } else if let Some(children) = row.get("components").and_then(Value::as_array) {
                    for comp in children {
                        extract_modal_component_value(comp, &mut values);
                    }
                }
            }
            OmniEvent::FormSubmit { form_id, values }
        }
        _ => return None,
    };

    Some((peer, event, env.data.clone()))
}

#[cfg(feature = "discord")]
fn extract_modal_component_value(comp: &Value, values: &mut BTreeMap<String, String>) {
    let Some(cid) = comp.get("custom_id").and_then(Value::as_str) else {
        return;
    };
    if let Some(val) = comp.get("value") {
        let s = val.as_str().map_or_else(|| val.to_string(), str::to_owned);
        values.insert(cid.to_owned(), s);
    } else if let Some(arr) = comp.get("values").and_then(Value::as_array) {
        // Discord Modals V2 `StringSelect` / `RadioGroup` / `CheckboxGroup` submit `"values": [...]`
        let joined: Vec<String> = arr
            .iter()
            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
            .collect();
        if !joined.is_empty() {
            values.insert(cid.to_owned(), joined.join(","));
        }
    }
}

/// Adapt an incoming Discord Gateway `MESSAGE_CREATE` payload into `(ChannelPeer, OmniEvent, Value)`.
///
/// Ignores bot-authored messages and empty text messages.
#[cfg(feature = "discord")]
#[must_use]
pub fn discord_event_from_message(raw: &Value) -> Option<(ChannelPeer, OmniEvent, Value)> {
    let author = raw.get("author")?;
    if author.get("bot").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    let content = raw.get("content").and_then(Value::as_str)?.trim();
    if content.is_empty() {
        return None;
    }
    let user_id = parse_discord_id(author.get("id"))?;
    let channel_id = parse_discord_id(raw.get("channel_id"))?;
    let guild_id = parse_discord_id(raw.get("guild_id"));
    let mut peer = ChannelPeer::discord(guild_id, channel_id, user_id);
    if let Some(username) = author.get("username").and_then(Value::as_str) {
        peer.display_name = Some(username.to_owned());
    }
    Some((peer, OmniEvent::from_text(content), raw.clone()))
}

#[cfg(feature = "discord")]
fn parse_discord_id(val: Option<&Value>) -> Option<u64> {
    match val? {
        Value::String(s) => s.parse::<u64>().ok(),
        Value::Number(n) => n.as_u64(),
        _ => None,
    }
}

/// Adapt an incoming Web JSON message (`{"type": "text"|"action"|"form", "locale"?: "...", ...}`)
/// into `(ChannelPeer, OmniEvent, Value)`.
#[must_use]
pub fn web_event_from_json(
    room_id: &str,
    user_id: &str,
    msg: &Value,
) -> Option<(ChannelPeer, OmniEvent, Value)> {
    let mut peer = ChannelPeer::web(room_id, user_id);
    if let Some(loc) = msg.get("locale").and_then(Value::as_str) {
        peer.locale = Some(loc.to_owned());
    }
    let kind = msg.get("type").and_then(Value::as_str).unwrap_or("text");
    let event = match kind {
        "text" => OmniEvent::from_text(msg.get("text").and_then(Value::as_str)?),
        "action" => OmniEvent::from_action_id(msg.get("action_id").and_then(Value::as_str)?),
        "form" => {
            let form_id = msg.get("form_id").and_then(Value::as_str)?.to_owned();
            let mut values = BTreeMap::new();
            if let Some(obj) = msg.get("values").and_then(Value::as_object) {
                for (k, v) in obj {
                    let s = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
                    values.insert(k.clone(), s);
                }
            }
            OmniEvent::FormSubmit { form_id, values }
        }
        _ => return None,
    };
    Some((peer, event, msg.clone()))
}
