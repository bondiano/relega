//! Shared stateful [`OmniActor`] runtime with per-key FIFO turn serialization, persistent
//! [`KeyValueStore`] / [`relega_storage::DurableHost`] / optional `relega_cluster_net::ClusterNode`
//! execution, `TurnScope` + `Provides<T>` / `Res<T>` DI + `!Sync` [`Grant<G>`], coalesced
//! durable token streaming, proactive FIFO [`OmniRuntime::push`], [`BgMailboxTarget`] support,
//! [`FileIdCache`] integration, and live channel telemetry.

use std::collections::BTreeMap;
use std::future::Future;
use std::mem::take;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(feature = "cluster")]
use relega_cluster_net::ClusterNode;
#[cfg(feature = "cluster")]
use relega_cluster_store::{ClusterDurableHost, ShardRouter};
use relega_core::bot::Provides;
use relega_core::messaging::DeliveryPolicy;
use relega_core::router::{Grant, Res};
use relega_core::scope::TurnScope;
#[cfg(feature = "discord")]
use relega_discord::{InteractionEnvelope, InteractionKind};
#[cfg(feature = "discord")]
use relega_discord_types::{ChannelId as DiscordChannelId, GuildId};
use relega_flow::{BgDialogCommand, BgDialogResult, BgError, BgFuture, BgMailboxTarget};
#[cfg(feature = "i18n")]
use relega_i18n::Catalog;
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableError, DurableHost as _, DynDurableHost, FileIdCache,
    KeyValueStore, OutboxSpec, StorageError, TurnCommit, TurnCommitKind,
};
#[cfg(feature = "telegram")]
use relega_telegram_types::model::{MaybeInaccessibleMessage, Update};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

use crate::adapter::{ChannelCapabilities, OmniChannelAdapter, StreamingCapability};
use crate::channel::{
    ChannelId, ChannelPeer, IdentityLinker, LinkError, OmniChannel, OmniKey, PushTarget,
    SessionSharePolicy,
};
use crate::dialog::{OmniDialog, OmniDialogStep};
use crate::event::OmniEvent;
use crate::form::OmniFormSpec;
use crate::i18n::OmniI18n;
use crate::stream::{OmniStreamConfig, OmniStreamSpec};
use crate::sync::KeyMutex;
#[cfg(feature = "telegram")]
use crate::ui::OmniMediaSource;
use crate::ui::{
    ChannelOptions, OmniAttachment, OmniAttachmentKind, OmniForm, OmniRichText, OmniScreen,
};

/// Boxed `Send` future type used across async `OmniBot`, `OmniDialog`, and `OmniPushSink` hooks.
pub type OmniFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Outbound portable reply produced by an [`OmniActor`] turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply_kind", rename_all = "snake_case")]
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
    /// Portable media attachment (photo, document, voice, audio, video).
    Attachment {
        /// Attachment payload and metadata.
        attachment: OmniAttachment,
        /// Per-channel presentation overrides.
        options: ChannelOptions,
    },
    /// Coalesced durable token stream (Telegram `sendMessageDraft`, Discord throttled edit, Web WS/SSE).
    Stream(OmniStreamSpec),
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
            Self::Attachment {
                attachment,
                options,
            } => json!({
                "kind": "attachment",
                "attachment": attachment.render_web_json(),
                "web": options.web,
            }),
            Self::Stream(spec) => spec.render_web_json(),
        }
    }

    /// Encode this reply into ordered durable [`OutboxSpec`] records for `DurableHost`.
    ///
    /// - Coalesced [`Self::Stream`] draft/edit frames carry `idempotent = true` so crash
    ///   recovery resumes cleanly from the last unacknowledged `chunk_seq`.
    /// - Initial message sends and non-stream outbound replies carry `idempotent = false`
    ///   (fail-closed `Unknown` on lost responses).
    #[must_use]
    pub fn to_outbox_specs(&self, channel: &ChannelId, peer_target: &str) -> Vec<OutboxSpec> {
        let caps = ChannelCapabilities::for_channel(channel);
        self.to_outbox_specs_with_capabilities(channel, &caps, peer_target)
    }

    /// Encode this reply into ordered durable [`OutboxSpec`] records honoring target channel
    /// [`ChannelCapabilities`] (selecting draft vs edit-in-place streaming automatically).
    #[must_use]
    pub fn to_outbox_specs_with_capabilities(
        &self,
        channel: &ChannelId,
        caps: &ChannelCapabilities,
        peer_target: &str,
    ) -> Vec<OutboxSpec> {
        match self {
            Self::Stream(spec) => {
                let uses_draft = caps.streaming == StreamingCapability::NativeDraft;
                spec.to_outbox_specs(peer_target, uses_draft)
            }
            Self::Text { .. }
            | Self::Screen(_)
            | Self::Form(_)
            | Self::Notice { .. }
            | Self::Attachment { .. } => {
                let Ok(payload) = serde_json::to_vec(self) else {
                    return Vec::new();
                };
                let idempotent = matches!(self, Self::Screen(s) if s.edit_in_place && caps.supports_edit)
                    || matches!(self, Self::Notice { .. });
                vec![OutboxSpec {
                    target: format!("{channel}:{peer_target}"),
                    payload,
                    idempotent,
                }]
            }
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

#[derive(Debug)]
struct OmniCtxCore {
    peer: ChannelPeer,
    key: OmniKey,
    native: Option<Value>,
    i18n: OmniI18n,
    scope: TurnScope,
    locale: Mutex<String>,
    locale_override: Mutex<Option<String>>,
    replies: Mutex<Vec<OmniReply>>,
    directives: Mutex<Vec<BotDirective>>,
}

/// Turn execution context passed to [`OmniActor::handle`], offering typed dependency injection
/// (`Provides<T>` / `Res<T>`), [`TurnScope`], `!Sync` [`Grant<G>`] minting, portable replies
/// (text, screens, forms, attachments, durable streams), localization (`ctx.t(...)`), and
/// native channel escape hatches (`as_telegram()`, `as_discord()`, `as_web()`).
///
/// Cheaply [`Clone`]able (`Arc`-backed) so `async move` handlers can capture `ctx` freely
/// across `.await` points while sharing the exact same replies, directives, and [`TurnScope`].
#[derive(Debug)]
pub struct OmniCtx<D = ()> {
    core: Arc<OmniCtxCore>,
    deps: Arc<D>,
}

impl<D> Clone for OmniCtx<D> {
    fn clone(&self) -> Self {
        Self {
            core: Arc::clone(&self.core),
            deps: Arc::clone(&self.deps),
        }
    }
}

impl<D> OmniCtx<D> {
    fn new(
        peer: ChannelPeer,
        key: OmniKey,
        native: Option<Value>,
        i18n: OmniI18n,
        resolved_locale: String,
        scope: TurnScope,
        deps: Arc<D>,
    ) -> Self {
        Self {
            core: Arc::new(OmniCtxCore {
                peer,
                key,
                native,
                i18n,
                scope,
                locale: Mutex::new(resolved_locale),
                locale_override: Mutex::new(None),
                replies: Mutex::new(Vec::new()),
                directives: Mutex::new(Vec::new()),
            }),
            deps,
        }
    }

    /// Construct a lightweight test context for pure unit tests with dependencies `deps`.
    #[must_use]
    pub fn for_test_with_deps(peer: ChannelPeer, key: OmniKey, i18n: OmniI18n, deps: D) -> Self {
        let loc = i18n.resolve_locale(None, peer.locale.as_deref());
        Self::new(peer, key, None, i18n, loc, TurnScope::new(), Arc::new(deps))
    }

    /// Borrow a unit-typed view (`OmniCtx<()>`) sharing the exact same replies, directives,
    /// locale, and [`TurnScope`] (used by channel-agnostic helpers such as [`OmniFormSpec`]).
    #[must_use]
    pub fn untyped(&self) -> OmniCtx<()> {
        OmniCtx {
            core: Arc::clone(&self.core),
            deps: Arc::new(()),
        }
    }

    /// Shared per-turn [`TurnScope`] carrying trace context, extensions, and turn metadata.
    #[must_use]
    pub fn scope(&self) -> &TurnScope {
        &self.core.scope
    }

    /// Borrow the full application dependency bundle `D`.
    #[must_use]
    pub fn deps(&self) -> &D {
        &self.deps
    }

    /// Borrow a single service `T` provided by `D` (`D: Provides<T>`).
    #[must_use]
    pub fn provide<T>(&self) -> &T
    where
        D: Provides<T>,
    {
        <D as Provides<T>>::provide(&self.deps)
    }

    /// Project a cloned service handle `Res<T>` from `D` (`D: Provides<T>`).
    #[must_use]
    pub fn res<T: Clone>(&self) -> Res<T>
    where
        D: Provides<T>,
    {
        Res(<D as Provides<T>>::provide(&self.deps).clone())
    }

    /// Wrap an unforgeable authorization proof `G` in a turn-scoped `!Sync` [`Grant<G>`].
    #[must_use]
    pub const fn grant<G>(&self, proof: G) -> Grant<G> {
        Grant::from_proof(proof)
    }

    /// Originating channel (`Telegram`, `Discord`, or `Web`).
    #[must_use]
    pub fn channel(&self) -> OmniChannel {
        self.core.peer.channel()
    }

    /// Originating peer metadata (including optional `thread_id`).
    #[must_use]
    pub fn peer(&self) -> &ChannelPeer {
        &self.core.peer
    }

    /// Resolved canonical actor key (either per-channel or shared [`OmniKey::LinkedAccount`]).
    #[must_use]
    pub fn key(&self) -> &OmniKey {
        &self.core.key
    }

    /// Active resolved locale code for this turn (e.g. `"en"` or `"ru"`).
    #[must_use]
    pub fn locale(&self) -> String {
        self.core.locale.lock().map_or_else(
            |_| self.core.i18n.default_locale().to_owned(),
            |g| g.clone(),
        )
    }

    /// Update the active locale immediately for this turn and persist it in [`crate::bot::OmniSession`].
    pub fn set_locale(&self, locale: impl Into<String>) {
        let resolved = self.core.i18n.resolve_locale(Some(&locale.into()), None);
        if let Ok(mut guard) = self.core.locale.lock() {
            guard.clone_from(&resolved);
        }
        if let Ok(mut guard) = self.core.locale_override.lock() {
            *guard = Some(resolved);
        }
    }

    pub(crate) fn take_locale_override(&self) -> Option<String> {
        self.core
            .locale_override
            .lock()
            .ok()
            .and_then(|mut g| g.take())
    }

    pub(crate) fn set_resolved_locale_without_override(&self, locale: String) {
        if let Ok(mut guard) = self.core.locale.lock() {
            *guard = locale;
        }
    }

    pub(crate) fn i18n(&self) -> &OmniI18n {
        &self.core.i18n
    }

    /// Translate `key` using the active turn locale.
    #[must_use]
    pub fn t(&self, key: &str) -> String {
        let loc = self.locale();
        self.core.i18n.translate(&loc, key, &[])
    }

    /// Translate `key` with named interpolation arguments (`{name}`) using the active turn locale.
    #[must_use]
    pub fn t_args(&self, key: &str, args: &[(&str, &str)]) -> String {
        let loc = self.locale();
        self.core.i18n.translate(&loc, key, args)
    }

    /// Translate `key` if provided and present; otherwise return `fallback`.
    #[must_use]
    pub fn t_or(&self, key: Option<&str>, fallback: &str) -> String {
        let loc = self.locale();
        self.core.i18n.translate_or(&loc, key, fallback)
    }

    /// Native escape hatch returning the raw platform JSON payload when handling `channel`.
    #[must_use]
    pub fn as_channel(&self, channel: &ChannelId) -> Option<&Value> {
        (self.core.peer.channel_ref() == channel)
            .then_some(self.core.native.as_ref())
            .flatten()
    }

    /// Native escape hatch returning the raw Telegram JSON payload when handling a Telegram turn.
    #[must_use]
    pub fn as_telegram(&self) -> Option<&Value> {
        self.as_channel(&ChannelId::TELEGRAM)
    }

    /// Native escape hatch returning the raw Discord JSON payload when handling a Discord turn.
    #[must_use]
    pub fn as_discord(&self) -> Option<&Value> {
        self.as_channel(&ChannelId::DISCORD)
    }

    /// Native escape hatch returning the raw Web JSON payload when handling a Web turn.
    #[must_use]
    pub fn as_web(&self) -> Option<&Value> {
        self.as_channel(&ChannelId::WEB)
    }

    /// Native escape hatch returning the raw Slack JSON payload when handling a Slack turn.
    #[must_use]
    pub fn as_slack(&self) -> Option<&Value> {
        self.as_channel(&ChannelId::SLACK)
    }

    /// Queue a plain-text reply using default channel options.
    pub fn reply(&self, text: impl Into<String>) {
        self.reply_rich(OmniRichText::plain(text), ChannelOptions::new());
    }

    /// Queue a formatted rich-text reply with per-channel [`ChannelOptions`].
    pub fn reply_rich(&self, text: OmniRichText, options: ChannelOptions) {
        if let Ok(mut guard) = self.core.replies.lock() {
            guard.push(OmniReply::Text { text, options });
        }
    }

    /// Queue a portable [`OmniScreen`] (renders to `InlineKeyboard` / Components V2 / Web JSON).
    pub fn screen(&self, screen: OmniScreen) {
        if let Ok(mut guard) = self.core.replies.lock() {
            guard.push(OmniReply::Screen(screen));
        }
    }

    /// Queue a portable [`OmniForm`] (renders to Discord Modals V2 / Telegram step prompt / Web schema).
    pub fn form(&self, form: OmniForm) {
        if let Ok(mut guard) = self.core.replies.lock() {
            guard.push(OmniReply::Form(form));
        }
    }

    /// Queue a portable media attachment (photo, document, voice, audio, video).
    pub fn attachment(&self, attachment: OmniAttachment, options: ChannelOptions) {
        if let Ok(mut guard) = self.core.replies.lock() {
            guard.push(OmniReply::Attachment {
                attachment,
                options,
            });
        }
    }

    /// Queue a coalesced durable token stream (`OmniReply::Stream`).
    pub fn stream(&self, spec: OmniStreamSpec) {
        if let Ok(mut guard) = self.core.replies.lock() {
            guard.push(OmniReply::Stream(spec));
        }
    }

    /// Convenience helper building and queuing a coalesced durable stream from token chunks.
    pub fn stream_chunks(
        &self,
        stream_id: impl Into<String>,
        chunks: impl IntoIterator<Item = String>,
        config: OmniStreamConfig,
        options: ChannelOptions,
    ) {
        self.stream(OmniStreamSpec::from_chunks(
            stream_id, chunks, config, options,
        ));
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
        if let Ok(mut guard) = self.core.replies.lock() {
            guard.push(OmniReply::Notice {
                text,
                alert,
                options,
            });
        }
    }

    /// Request opening `D` at its initial window (`D::INITIAL`) inside [`crate::bot::OmniBot`].
    pub fn open_dialog<Dg: OmniDialog>(&self) {
        self.open_dialog_at::<Dg>(Dg::INITIAL);
    }

    /// Request opening `Dg` directly at `step` inside [`crate::bot::OmniBot`].
    pub fn open_dialog_at<Dg: OmniDialog>(&self, step: Dg::Step) {
        if let Ok(mut guard) = self.core.directives.lock() {
            guard.push(BotDirective::OpenDialog {
                dialog_id: Dg::ID.to_owned(),
                step_wire: step.wire_id().to_owned(),
            });
        }
    }

    /// Request re-rendering the currently active dialog (e.g. after `/lang` switches locale).
    pub fn refresh_dialog(&self) {
        if let Ok(mut guard) = self.core.directives.lock() {
            guard.push(BotDirective::RefreshDialog);
        }
    }

    /// Request closing the currently active dialog.
    pub fn close_dialog(&self) {
        if let Ok(mut guard) = self.core.directives.lock() {
            guard.push(BotDirective::CloseDialog);
        }
    }

    /// Request opening a typed [`OmniFormSpec`] form from a command or bot-level handler.
    pub fn open_form<F: OmniFormSpec>(&self) {
        let built = F::build_form(&self.untyped());
        if let Ok(mut guard) = self.core.directives.lock() {
            guard.push(BotDirective::OpenForm(built));
        }
    }

    pub(crate) fn take_directives(&self) -> Vec<BotDirective> {
        self.core
            .directives
            .lock()
            .map(|mut g| take(&mut *g))
            .unwrap_or_default()
    }

    pub(crate) fn take_replies(&self) -> Vec<OmniReply> {
        self.core
            .replies
            .lock()
            .map(|mut g| take(&mut *g))
            .unwrap_or_default()
    }

    pub(crate) fn set_replies(&self, next: Vec<OmniReply>) {
        if let Ok(mut guard) = self.core.replies.lock() {
            *guard = next;
        }
    }
}

impl OmniCtx<()> {
    /// Construct a lightweight test context with `()` dependencies for pure unit tests.
    #[must_use]
    pub fn for_test(peer: ChannelPeer, key: OmniKey, i18n: OmniI18n) -> Self {
        Self::for_test_with_deps(peer, key, i18n, ())
    }
}

/// Stateful omni-channel actor trait implemented once and hosted across Telegram, Discord, and Web.
pub trait OmniActor: Send + Sync {
    /// Durable state persisted across turns and shared across linked channels.
    type State: Default + Clone + Serialize + DeserializeOwned + Send + Sync;
    /// Application dependency bundle exposed via [`OmniCtx::deps`] / [`OmniCtx::provide`] / [`OmniCtx::res`].
    type Deps: Send + Sync + 'static;

    /// Shared dependency handle attached to every turn's [`OmniCtx`].
    fn deps(&self) -> Arc<Self::Deps>;

    /// Optional hook allowing [`OmniRuntime`] to read the user's persisted locale preference
    /// (used for built-in `/link` replies as well as turn context initialization).
    fn saved_locale(_state: &Self::State) -> Option<&str> {
        None
    }

    /// Handle one normalized [`OmniEvent`] and update `state`.
    fn handle(
        &self,
        state: &mut Self::State,
        ctx: &OmniCtx<Self::Deps>,
        event: OmniEvent,
    ) -> impl Future<Output = ()> + Send;
}

/// Per-target delivery status reported by [`OmniPushSink::deliver_push_receipt`] and
/// [`OmniRuntime::push_with_report`].
///
/// Explicitly separates missing senders, durable outbox enqueueing, confirmed platform delivery
/// (with optional authoritative remote message/thread IDs), non-ambiguous failures, and
/// ambiguous `Unknown` transport outcomes requiring reconciliation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PushDeliveryStatus {
    /// No [`OmniPushSink`] is registered for the target channel and no durable outbox queued it.
    NoSender,
    /// Outbound delivery was durably persisted into an outbox queue (not yet confirmed delivered).
    Queued {
        /// Optional outbox job identifier.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job_id: Option<String>,
    },
    /// Platform confirmed delivery. Legacy sinks that do not surface platform IDs leave
    /// `remote_message_id` and `remote_thread_id` as `None` so callers never invent fake bindings.
    Delivered {
        /// Authoritative platform message ID returned by the adapter, if available.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_message_id: Option<String>,
        /// Authoritative platform thread/topic ID returned by the adapter, if available.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_thread_id: Option<String>,
    },
    /// Platform rejected delivery before applying (safe to retry if `retryable` is `true`).
    Failed {
        /// Human-readable error detail.
        error: String,
        /// True for transient errors (for example HTTP 429 or 503); false for permanent rejects.
        retryable: bool,
    },
    /// Ambiguous transport outcome (for example disconnect after write); requires reconciliation
    /// or explicit operator decision rather than blind resend or assuming delivery.
    Unknown {
        /// Diagnostic reason explaining why delivery outcome is uncertain.
        reason: String,
    },
}

impl PushDeliveryStatus {
    /// True only when the platform confirmed delivery.
    #[must_use]
    pub const fn is_delivered(&self) -> bool {
        matches!(self, Self::Delivered { .. })
    }

    /// True when the send was durably queued into an outbox (not yet delivered).
    #[must_use]
    pub const fn is_queued(&self) -> bool {
        matches!(self, Self::Queued { .. })
    }

    /// True when no sender was registered for the target channel.
    #[must_use]
    pub const fn is_no_sender(&self) -> bool {
        matches!(self, Self::NoSender)
    }

    /// True when delivery outcome is ambiguous and needs reconciliation.
    #[must_use]
    pub const fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown { .. })
    }

    /// Authoritative remote message ID when delivered by an adapter that reports IDs.
    #[must_use]
    pub fn remote_message_id(&self) -> Option<&str> {
        match self {
            Self::Delivered {
                remote_message_id, ..
            } => remote_message_id.as_deref(),
            Self::NoSender | Self::Queued { .. } | Self::Failed { .. } | Self::Unknown { .. } => {
                None
            }
        }
    }

    /// Authoritative remote thread/topic ID when delivered by an adapter that reports threads.
    #[must_use]
    pub fn remote_thread_id(&self) -> Option<&str> {
        match self {
            Self::Delivered {
                remote_thread_id, ..
            } => remote_thread_id.as_deref(),
            Self::NoSender | Self::Queued { .. } | Self::Failed { .. } | Self::Unknown { .. } => {
                None
            }
        }
    }
}

/// Per-target delivery receipt pairing a selected [`ChannelPeer`] with its [`PushDeliveryStatus`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushCopyReceipt {
    /// Selected recipient peer.
    pub peer: ChannelPeer,
    /// Explicit send/queue/missing-sender/failure/unknown outcome for this recipient.
    pub status: PushDeliveryStatus,
}

/// Aggregate result returned by [`OmniRuntime::push_with_report`], strictly separating target
/// selection (`selected`) from independent per-recipient delivery outcomes (`receipts`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushReport {
    /// Ordered recipient peers selected before attempting delivery.
    pub selected: Vec<ChannelPeer>,
    /// One receipt per selected target; a failure on target `i` never skips target `i + 1`.
    pub receipts: Vec<PushCopyReceipt>,
}

impl PushReport {
    /// All recipients whose delivery was confirmed by a registered sink.
    #[must_use]
    pub fn delivered_peers(&self) -> Vec<ChannelPeer> {
        self.receipts
            .iter()
            .filter(|r| r.status.is_delivered())
            .map(|r| r.peer.clone())
            .collect()
    }

    /// True when at least one selected target failed or ended in [`PushDeliveryStatus::Unknown`].
    #[must_use]
    pub fn has_failures_or_unknown(&self) -> bool {
        self.receipts.iter().any(|r| {
            matches!(
                r.status,
                PushDeliveryStatus::Failed { .. } | PushDeliveryStatus::Unknown { .. }
            )
        })
    }
}

/// Object-safe outbound channel delivery sink invoked by proactive [`OmniRuntime::push`]
/// and [`BgManager`](relega_flow::BgManager) background updates.
pub trait OmniPushSink: Send + Sync {
    /// Deliver `replies` proactively to `peer` on this channel.
    fn deliver_push<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, Result<(), String>>;

    /// Deliver `replies` proactively to `peer` and return a structured [`PushDeliveryStatus`]
    /// carrying authoritative remote message/thread IDs or an explicit `Unknown` outcome.
    ///
    /// Legacy adapters that only implement [`Self::deliver_push`] inherit this default
    /// implementation, which reports `Delivered { remote_message_id: None, remote_thread_id: None }`
    /// without synthesizing fake remote bindings.
    fn deliver_push_receipt<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, PushDeliveryStatus> {
        Box::pin(async move {
            match self.deliver_push(peer, replies).await {
                Ok(()) => PushDeliveryStatus::Delivered {
                    remote_message_id: None,
                    remote_thread_id: None,
                },
                Err(error) => PushDeliveryStatus::Failed {
                    error,
                    retryable: true,
                },
            }
        })
    }
}

/// Errors produced by [`OmniRuntime`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum OmniError {
    /// Storage backend error.
    #[error("omni storage error: {0}")]
    Storage(#[from] StorageError),
    /// Durable host error.
    #[error("omni durable host error: {0}")]
    Durable(#[from] DurableError),
    /// Account linking error.
    #[error("omni identity link error: {0}")]
    Link(#[from] LinkError),
    /// State JSON codec error.
    #[error("omni state serialization error: {0}")]
    Json(#[from] serde_json::Error),
    /// Proactive push sink delivery error.
    #[error("omni push delivery error: {0}")]
    Push(String),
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

/// Per-channel runtime health and throughput snapshot (feeds `relega-inspect` / `relega-observer`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniChannelTelemetry {
    /// Channel label (`"telegram"`, `"discord"`, `"web"`).
    pub channel: String,
    /// Total turns dispatched from this channel.
    pub turns_total: u64,
    /// Total turn or push delivery errors observed on this channel.
    pub errors_total: u64,
    /// Total proactive pushes delivered to this channel.
    pub pushes_total: u64,
    /// Total coalesced durable stream frames emitted on this channel.
    pub stream_frames_total: u64,
    /// Last activity epoch milliseconds (`0` if idle since start).
    pub last_activity_ms: u64,
}

/// Summary of one recent or active coalesced durable stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveStreamSummary {
    /// Stream identifier.
    pub stream_id: String,
    /// Owning canonical [`OmniKey`] string.
    pub key: String,
    /// Channel delivering this stream.
    pub channel: String,
    /// Highest coalesced chunk sequence emitted.
    pub last_chunk_seq: u64,
    /// Whether the final frame has been committed.
    pub finalized: bool,
    /// Whether generation was cancelled by the user.
    pub cancelled: bool,
}

/// Summary of one cross-channel linked account binding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedAccountSummary {
    /// Unified account identifier (`acc_...`).
    pub account_id: String,
    /// Linked canonical user identities (`tg:...`, `dc:...`, `web:...`).
    pub identities: Vec<String>,
}

/// Full live omni-channel snapshot exposed to `relega-inspect` and `relega-observer` `8:Channels`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniChannelsSnapshot {
    /// Per-channel telemetry rows.
    pub channels: Vec<OmniChannelTelemetry>,
    /// Active and recently completed durable streams.
    pub streams: Vec<ActiveStreamSummary>,
    /// Known linked cross-channel accounts.
    pub linked_accounts: Vec<LinkedAccountSummary>,
    /// Whether a `DurableHost` outbox backend is attached.
    pub durable_enabled: bool,
    /// Whether a `ClusterNode` replication backend is attached.
    pub cluster_enabled: bool,
}

#[derive(Default)]
struct OmniTelemetryState {
    channels: RwLock<BTreeMap<OmniChannel, OmniChannelTelemetry>>,
    streams: RwLock<Vec<ActiveStreamSummary>>,
}

impl OmniTelemetryState {
    fn record_turn(&self, channel: &OmniChannel, replies: &[OmniReply], key: &OmniKey, ok: bool) {
        let now_ms = now_epoch_ms();
        let mut frame_count = 0_u64;
        let mut stream_summaries = Vec::new();
        for reply in replies {
            if let OmniReply::Stream(spec) = reply {
                frame_count = frame_count.saturating_add(spec.frames.len() as u64);
                if let Some(last) = spec.frames.last() {
                    stream_summaries.push(ActiveStreamSummary {
                        stream_id: spec.stream_id.clone(),
                        key: key.to_string(),
                        channel: channel.as_str().to_owned(),
                        last_chunk_seq: last.chunk_seq,
                        finalized: last.is_final,
                        cancelled: last.cancelled,
                    });
                }
            }
        }
        {
            let mut guard = self
                .channels
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            let row = guard
                .entry(channel.clone())
                .or_insert_with(|| OmniChannelTelemetry {
                    channel: channel.as_str().to_owned(),
                    ..OmniChannelTelemetry::default()
                });
            row.turns_total = row.turns_total.saturating_add(1);
            if !ok {
                row.errors_total = row.errors_total.saturating_add(1);
            }
            row.stream_frames_total = row.stream_frames_total.saturating_add(frame_count);
            row.last_activity_ms = now_ms;
        }
        if !stream_summaries.is_empty() {
            let mut guard = self.streams.write().unwrap_or_else(PoisonError::into_inner);
            for summary in stream_summaries {
                if let Some(existing) = guard.iter_mut().find(|s| s.stream_id == summary.stream_id)
                {
                    *existing = summary;
                } else {
                    if guard.len() >= 64 {
                        guard.remove(0);
                    }
                    guard.push(summary);
                }
            }
        }
    }

    fn record_push(&self, channel: &OmniChannel, ok: bool) {
        let now_ms = now_epoch_ms();
        let mut guard = self
            .channels
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let row = guard
            .entry(channel.clone())
            .or_insert_with(|| OmniChannelTelemetry {
                channel: channel.as_str().to_owned(),
                ..OmniChannelTelemetry::default()
            });
        row.pushes_total = row.pushes_total.saturating_add(1);
        if !ok {
            row.errors_total = row.errors_total.saturating_add(1);
        }
        row.last_activity_ms = now_ms;
    }
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

struct OmniDurableBinding {
    host: DynDurableHost,
    owner_id: String,
    owner_epoch: u64,
    receipt_ttl: Option<Duration>,
}

const OMNI_TURN_CODEC: &str = "relega.omni.turn.v2";

impl OmniDurableBinding {
    // Older versions appended a local nonce. An empty turn is only an inbox
    // reservation, so it can also be reused if its receipt predates the
    // loaded revision (e.g. a delayed admission after receipt pruning).
    async fn pending_slot(&self, addr: &str, revision: u64) -> Result<Option<u64>, DurableError> {
        let Some(head) = self.host.peek_head(addr).await? else {
            return Ok(None);
        };
        let suffix = head
            .receipt_key
            .strip_prefix(&format!("omni:{addr}:"))
            .ok_or(DurableError::Conflict)?;
        let mut parts = suffix.split(':');
        let slot_revision = parts.next().and_then(|part| part.parse::<u64>().ok());
        if head.address != addr
            || head.codec != OMNI_TURN_CODEC
            || !head.payload.is_empty()
            || head.exhausted
            || slot_revision.is_none_or(|slot| slot > revision)
            || parts
                .next()
                .is_some_and(|nonce| nonce.parse::<u64>().is_err())
            || parts.next().is_some()
        {
            return Err(DurableError::Conflict);
        }
        Ok(Some(head.seq))
    }

    async fn admit_slot(&self, addr: &str, revision: u64) -> Result<u64, DurableError> {
        let admit = self
            .host
            .admit(&AdmitRequest {
                address: addr.to_owned(),
                receipt_key: format!("omni:{addr}:{revision}"),
                codec: String::from(OMNI_TURN_CODEC),
                payload: Vec::new(),
                policy: DeliveryPolicy::AtLeastOnce,
                source_id: None,
                source_stream: None,
                // Never queue a second placeholder behind a racing admission.
                inbox_capacity: 1,
            })
            .await?;
        match admit {
            AdmitOutcome::Accepted { seq, .. } => Ok(seq),
            AdmitOutcome::Duplicate { seq, .. } => {
                if self.pending_slot(addr, revision).await? == Some(seq) {
                    Ok(seq)
                } else {
                    Err(DurableError::SequenceMismatch)
                }
            }
        }
    }
}

type TurnSubscriber = Arc<dyn Fn(&OmniTurnUpdate) + Send + Sync>;

/// Persistent multi-channel runtime hosting one [`OmniActor`] simultaneously across
/// Telegram, Discord, and Web over [`KeyValueStore`], optional [`DynDurableHost`]
/// (two-transaction durable turns + coalesced outbox streaming), optional
/// `relega_cluster_net::ClusterNode`, [`FileIdCache`], proactive FIFO [`Self::push`],
/// and [`BgMailboxTarget`] live-dialog updates.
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
    durable: Option<OmniDurableBinding>,
    #[cfg(feature = "cluster")]
    cluster: Option<Arc<ClusterNode>>,
    file_cache: Option<FileIdCache<S>>,
    push_sinks: RwLock<BTreeMap<OmniChannel, Arc<dyn OmniPushSink>>>,
    channel_capabilities: RwLock<BTreeMap<ChannelId, ChannelCapabilities>>,
    telemetry: Arc<OmniTelemetryState>,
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
            durable: None,
            #[cfg(feature = "cluster")]
            cluster: None,
            file_cache: None,
            push_sinks: RwLock::new(BTreeMap::new()),
            channel_capabilities: RwLock::new(BTreeMap::new()),
            telemetry: Arc::new(OmniTelemetryState::default()),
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

    /// Attach a transactional [`DynDurableHost`] (`MemoryDurableHost`, `SqliteDurableHost`,
    /// `PostgresDurableHost`) so every turn commits state snapshots and outbox effects
    /// (including coalesced `OmniReply::Stream` frames) atomically under owner fencing.
    /// The durable snapshot is authoritative. The KV copy is updated best-effort after commit.
    /// Concurrent turns based on a superseded snapshot fail with a durable conflict.
    /// Handlers can perform I/O, so the runtime never retries them automatically.
    #[must_use]
    pub fn with_durable_host(
        mut self,
        host: DynDurableHost,
        owner_id: impl Into<String>,
        owner_epoch: u64,
    ) -> Self {
        self.durable = Some(OmniDurableBinding {
            host,
            owner_id: owner_id.into(),
            owner_epoch,
            receipt_ttl: Some(Duration::from_secs(3_600)),
        });
        self
    }

    /// Attach a live replicated [`ClusterNode`] backed by [`ClusterDurableHost`] so every
    /// `OmniRuntime` state load, turn commit, `/link` migration, and coalesced durable stream
    /// replicates through quorum consensus and `redb` MVCC materialization.
    #[cfg(feature = "cluster")]
    #[must_use]
    pub fn with_cluster(mut self, cluster: Arc<ClusterNode>) -> Self {
        let mut shards = cluster.hosted_shards();
        if shards.is_empty() {
            shards.push(0);
        }
        let host = ClusterDurableHost::new((*cluster).clone(), ShardRouter::new(shards));
        self.cluster = Some(cluster);
        self.with_cluster_host(host)
    }

    /// Attach a pre-configured [`ClusterDurableHost`] (with explicit [`ShardRouter`], deadline,
    /// or clock) for replicated multi-node `OmniRuntime` execution.
    #[cfg(feature = "cluster")]
    #[must_use]
    pub fn with_cluster_host<C>(mut self, host: ClusterDurableHost<C>) -> Self
    where
        C: relega_storage::Clock + 'static,
    {
        let node = host.cluster_node().clone();
        let owner_id = format!("node-{}", node.node_id());
        let owner_epoch = node.worker().boot.max(1);
        if self.cluster.is_none() {
            self.cluster = Some(Arc::new(node));
        }
        if self.durable.is_none() {
            self.durable = Some(OmniDurableBinding {
                host: DynDurableHost::new(host),
                owner_id,
                owner_epoch,
                receipt_ttl: Some(Duration::from_secs(3_600)),
            });
        }
        self
    }

    /// Attach a cross-channel [`FileIdCache`] for transparent media reuse across channels.
    #[must_use]
    pub fn with_file_cache(mut self, cache: FileIdCache<S>) -> Self {
        self.file_cache = Some(cache);
        self
    }

    /// Borrow the attached [`FileIdCache`], if configured.
    #[must_use]
    pub const fn file_cache(&self) -> Option<&FileIdCache<S>> {
        self.file_cache.as_ref()
    }

    /// Borrow the attached [`DynDurableHost`], if configured.
    #[must_use]
    pub fn durable_host(&self) -> Option<&DynDurableHost> {
        self.durable.as_ref().map(|d| &d.host)
    }

    /// Register an outbound [`OmniPushSink`] for proactive [`Self::push`] and [`BgManager`](relega_flow::BgManager)
    /// updates on `channel`.
    pub fn register_push_sink(&self, channel: OmniChannel, sink: Arc<dyn OmniPushSink>) {
        self.push_sinks
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(channel, sink);
    }

    /// Register an open [`OmniChannelAdapter`], binding both its outbound push sink and its
    /// declared [`ChannelCapabilities`] for automatic UI/form/streaming adaptation.
    pub fn register_adapter(&self, adapter: Arc<dyn OmniChannelAdapter>) {
        let channel = adapter.channel_id();
        let caps = adapter.capabilities();
        self.channel_capabilities
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(channel.clone(), caps);
        let sink: Arc<dyn OmniPushSink> = adapter;
        self.register_push_sink(channel, sink);
    }

    /// Register or override [`ChannelCapabilities`] for `channel`.
    pub fn register_capabilities(&self, channel: ChannelId, caps: ChannelCapabilities) {
        self.channel_capabilities
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(channel, caps);
    }

    /// Look up effective [`ChannelCapabilities`] for `channel` (registered adapter overrides
    /// take precedence over built-in defaults).
    #[must_use]
    pub fn capabilities_for(&self, channel: &ChannelId) -> ChannelCapabilities {
        self.channel_capabilities
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(channel)
            .cloned()
            .unwrap_or_else(|| ChannelCapabilities::for_channel(channel))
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
        Ok(self.load_turn_state(key).await?.0.unwrap_or_default())
    }

    // Keep the snapshot and the revision used to compute a decision together.
    // A KV-only snapshot is a bootstrap value until the first durable commit.
    async fn load_turn_state(&self, key: &OmniKey) -> Result<(Option<A::State>, u64), OmniError> {
        let addr = key.storage_key();
        let mut revision = 0;
        if let Some(durable) = &self.durable
            && let Some(actor) = durable.host.actor(&addr).await?
        {
            revision = actor.revision;
            if !actor.snapshot.is_empty() {
                return Ok((Some(serde_json::from_slice(&actor.snapshot)?), revision));
            }
        }
        let state = self
            .store
            .get(&addr)
            .await?
            .map(|raw| serde_json::from_slice(&raw))
            .transpose()?;
        Ok((state, revision))
    }

    /// Collect a live omni-channel telemetry snapshot (channel stats, active streams, `/link` bindings).
    #[must_use]
    pub fn channels_snapshot(&self) -> OmniChannelsSnapshot {
        let channels = self
            .telemetry
            .channels
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        let streams = self
            .telemetry
            .streams
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut by_acc: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (uid, acc) in self.linker.cached_bindings() {
            by_acc.entry(acc).or_default().push(uid.canonical_id());
        }
        let linked_accounts = by_acc
            .into_iter()
            .map(|(account_id, identities)| LinkedAccountSummary {
                account_id,
                identities,
            })
            .collect();
        #[cfg(feature = "cluster")]
        let cluster_enabled = self.cluster.is_some();
        #[cfg(not(feature = "cluster"))]
        let cluster_enabled = false;
        OmniChannelsSnapshot {
            channels,
            streams,
            linked_accounts,
            durable_enabled: self.durable.is_some(),
            cluster_enabled,
        }
    }

    /// Dispatch one inbound event from Telegram, Discord, or Web through the shared [`OmniActor`].
    pub async fn dispatch(
        &self,
        peer: ChannelPeer,
        event: OmniEvent,
        native: Option<Value>,
    ) -> Result<OmniTurnResult<A::State>, OmniError> {
        self.dispatch_with_scope(peer, event, native, TurnScope::new())
            .await
    }

    /// Dispatch one inbound event carrying an explicit [`TurnScope`] (e.g. W3C trace context).
    pub async fn dispatch_with_scope(
        &self,
        peer: ChannelPeer,
        event: OmniEvent,
        native: Option<Value>,
        scope: TurnScope,
    ) -> Result<OmniTurnResult<A::State>, OmniError> {
        let source_channel = peer.channel();

        if self.auto_handle_link_command
            && let OmniEvent::Command { name, args, .. } = &event
            && name == "link"
        {
            let res = self.handle_builtin_link(peer, args, scope).await?;
            self.telemetry
                .record_turn(&source_channel, &res.replies, &res.key, true);
            self.notify_subscribers(&res, source_channel);
            return Ok(res);
        }

        let key = self.linker.resolve_key(&peer, self.policy).await?;
        let _lane = self.locks.lock(key.storage_key()).await;
        let _ = self.linker.record_peer(&key, &peer).await;

        let (state, revision) = self.load_turn_state(&key).await?;
        let mut state = state.unwrap_or_default();
        let resolved_locale = self
            .i18n
            .resolve_locale(A::saved_locale(&state), peer.locale.as_deref());
        let ctx = OmniCtx::new(
            peer.clone(),
            key.clone(),
            native,
            self.i18n.clone(),
            resolved_locale,
            scope,
            self.actor.deps(),
        );
        self.actor.handle(&mut state, &ctx, event).await;
        let replies = ctx.take_replies();
        let encoded = serde_json::to_vec(&state)?;

        self.persist_turn_state(&key, revision, &peer, &encoded, &replies)
            .await?;

        let turn_id = self.next_turn_id.fetch_add(1, Ordering::Relaxed);
        let result = OmniTurnResult {
            turn_id,
            key,
            state,
            replies,
        };
        self.telemetry
            .record_turn(&source_channel, &result.replies, &result.key, true);
        self.notify_subscribers(&result, source_channel);
        Ok(result)
    }

    /// Resolve the ordered recipient peers for `key` according to `target` without performing
    /// any network send or state mutation.
    pub async fn select_push_targets(
        &self,
        key: &OmniKey,
        target: &PushTarget,
    ) -> Result<Vec<ChannelPeer>, OmniError> {
        let peers_record = self.linker.load_peers(key).await?;
        Ok(peers_record.select(target))
    }

    /// Proactively push `replies` to `key` strictly through its FIFO actor mailbox, separating
    /// target selection from independent per-recipient delivery outcomes.
    ///
    /// Every selected recipient is attempted even if an earlier recipient fails, returns
    /// [`PushDeliveryStatus::Unknown`], or has no registered sender (`NoSender` / `Queued`).
    pub async fn push_with_report(
        &self,
        key: OmniKey,
        target: PushTarget,
        replies: Vec<OmniReply>,
    ) -> Result<PushReport, OmniError> {
        let _lane = self.locks.lock(key.storage_key()).await;
        let selected = self.select_push_targets(&key, &target).await?;
        if selected.is_empty() {
            return Ok(PushReport::default());
        }

        let (state, mut revision) = self.load_turn_state(&key).await?;
        let state = state.unwrap_or_default();
        let encoded = serde_json::to_vec(&state)?;
        let mut receipts = Vec::with_capacity(selected.len());

        for peer in &selected {
            let current_rev = revision;
            self.persist_turn_state(&key, current_rev, peer, &encoded, &replies)
                .await?;
            revision = revision.saturating_add(1);
            let sink = self
                .push_sinks
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&peer.channel())
                .cloned();
            let status = if let Some(sink) = sink {
                let status = sink.deliver_push_receipt(peer, &replies).await;
                match &status {
                    PushDeliveryStatus::Delivered { .. } => {
                        self.telemetry.record_push(peer.channel_ref(), true);
                    }
                    PushDeliveryStatus::Failed { .. } | PushDeliveryStatus::Unknown { .. } => {
                        self.telemetry.record_push(peer.channel_ref(), false);
                    }
                    PushDeliveryStatus::NoSender | PushDeliveryStatus::Queued { .. } => {}
                }
                status
            } else if self.durable.is_some() {
                PushDeliveryStatus::Queued {
                    job_id: Some(format!("{}:rev:{current_rev}", key.storage_key())),
                }
            } else {
                PushDeliveryStatus::NoSender
            };
            receipts.push(PushCopyReceipt {
                peer: peer.clone(),
                status,
            });
        }

        let turn_id = self.next_turn_id.fetch_add(1, Ordering::Relaxed);
        let source_channel = selected
            .first()
            .map_or(ChannelId::WEB, ChannelPeer::channel);
        let result = OmniTurnResult {
            turn_id,
            key,
            state,
            replies,
        };
        self.notify_subscribers(&result, source_channel);
        Ok(PushReport { selected, receipts })
    }

    /// Proactively push `replies` to `key` strictly through its FIFO actor mailbox, selecting
    /// target channel peers according to `target` (`LastActive`, `AllLinked`, `Specific`, or
    /// `PreferredOrder`).
    ///
    /// All selected recipients are attempted before surfacing the first delivery error. For full
    /// per-recipient receipts (including remote message IDs, `NoSender`, `Queued`, and `Unknown`),
    /// prefer [`Self::push_with_report`].
    pub async fn push(
        &self,
        key: OmniKey,
        target: PushTarget,
        replies: Vec<OmniReply>,
    ) -> Result<Vec<ChannelPeer>, OmniError> {
        let report = self.push_with_report(key, target, replies).await?;
        for receipt in &report.receipts {
            match &receipt.status {
                PushDeliveryStatus::Failed { error, .. } => {
                    return Err(OmniError::Push(error.clone()));
                }
                PushDeliveryStatus::Unknown { reason } => {
                    return Err(OmniError::Push(format!(
                        "unknown delivery outcome: {reason}"
                    )));
                }
                PushDeliveryStatus::Delivered { .. }
                | PushDeliveryStatus::Queued { .. }
                | PushDeliveryStatus::NoSender => {}
            }
        }
        Ok(report
            .receipts
            .into_iter()
            .filter(|r| !r.status.is_no_sender())
            .map(|r| r.peer)
            .collect())
    }

    async fn persist_turn_state(
        &self,
        key: &OmniKey,
        expected_revision: u64,
        peer: &ChannelPeer,
        encoded_state: &[u8],
        replies: &[OmniReply],
    ) -> Result<(), OmniError> {
        let addr = key.storage_key();
        if let Some(durable) = &self.durable {
            let pending = durable.pending_slot(&addr, expected_revision).await?;
            let actor = match durable.host.actor(&addr).await? {
                Some(existing) if existing.revision != expected_revision => {
                    return Err(DurableError::SequenceMismatch.into());
                }
                Some(existing) if existing.owner_id == durable.owner_id => existing,
                Some(existing) => {
                    let next_epoch = existing
                        .owner_epoch
                        .max(durable.owner_epoch)
                        .saturating_add(1);
                    durable
                        .host
                        .claim_owner(&addr, &durable.owner_id, next_epoch)
                        .await?
                }
                None => {
                    durable
                        .host
                        .claim_owner(&addr, &durable.owner_id, durable.owner_epoch)
                        .await?
                }
            };
            // The previous owner could commit between our read and claim.
            if actor.revision != expected_revision {
                return Err(DurableError::SequenceMismatch.into());
            }
            let seq = match pending {
                Some(seq) => seq,
                None => durable.admit_slot(&addr, expected_revision).await?,
            };
            let caps = self.capabilities_for(peer.channel_ref());
            let mut effects = Vec::new();
            for reply in replies {
                effects.extend(reply.to_outbox_specs_with_capabilities(
                    peer.channel_ref(),
                    &caps,
                    &peer.conversation_id,
                ));
            }
            let _ = durable
                .host
                .complete_turn(TurnCommit {
                    address: addr.clone(),
                    expected_seq: seq,
                    expected_revision,
                    owner_id: actor.owner_id,
                    owner_epoch: actor.owner_epoch,
                    kind: TurnCommitKind::Commit {
                        schema_version: 2,
                        next_snapshot: encoded_state.to_vec(),
                        cached_reply: None,
                        operation_key: None,
                        facts: Vec::new(),
                        effects,
                    },
                    receipt_ttl: durable.receipt_ttl,
                })
                .await?;
            // The durable host is authoritative. A failed mirror write cannot
            // undo a committed turn or justify re-running the handler.
            let _ = self.store.set(&addr, encoded_state, None).await;
        } else {
            self.store.set(&addr, encoded_state, None).await?;
        }
        Ok(())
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

    #[expect(
        clippy::too_many_lines,
        reason = "atomic /link begin & complete with old-key drain, state migration, and peer merge"
    )]
    async fn handle_builtin_link(
        &self,
        peer: ChannelPeer,
        args: &[(String, String)],
        scope: TurnScope,
    ) -> Result<OmniTurnResult<A::State>, OmniError> {
        let supplied_code = args
            .first()
            .map(|(_, v)| v.trim())
            .filter(|s| !s.is_empty());

        if let Some(code) = supplied_code {
            let old_key = self.linker.resolve_key(&peer, self.policy).await?;
            match self.linker.complete_link(code, &peer.user).await {
                Ok(account_id) => {
                    let key = OmniKey::LinkedAccount(account_id.clone());
                    let _old_lane = if old_key == key {
                        None
                    } else {
                        Some(self.locks.lock(old_key.storage_key()).await)
                    };
                    let _lane = self.locks.lock(key.storage_key()).await;
                    let _ = self.linker.migrate_peers(&old_key, &key).await;
                    let _ = self.linker.record_peer(&key, &peer).await;
                    let state = self.load_state(&key).await?;
                    let locale = self
                        .i18n
                        .resolve_locale(A::saved_locale(&state), peer.locale.as_deref());
                    let ctx = OmniCtx::new(
                        peer,
                        key.clone(),
                        None,
                        self.i18n.clone(),
                        locale,
                        scope,
                        self.actor.deps(),
                    );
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
                        replies: ctx.take_replies(),
                    });
                }
                Err(LinkError::InvalidOrExpiredCode) => {
                    let key = old_key;
                    let _lane = self.locks.lock(key.storage_key()).await;
                    let state = self.load_state(&key).await?;
                    let locale = self
                        .i18n
                        .resolve_locale(A::saved_locale(&state), peer.locale.as_deref());
                    let ctx = OmniCtx::new(
                        peer,
                        key.clone(),
                        None,
                        self.i18n.clone(),
                        locale,
                        scope,
                        self.actor.deps(),
                    );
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
                        replies: ctx.take_replies(),
                    });
                }
                Err(other) => return Err(OmniError::Link(other)),
            }
        }

        // Drain the old PerChannel key and atomically migrate existing state + peers onto LinkedAccount.
        let prior_key = self.linker.resolve_key(&peer, self.policy).await?;
        let _prior_lane = self.locks.lock(prior_key.storage_key()).await;
        let prior_state = self.load_state(&prior_key).await?;
        let tok = self.linker.begin_link(&peer.user, self.link_ttl).await?;
        let linked_key = OmniKey::LinkedAccount(tok.account_id.clone());
        let _linked_lane = if prior_key == linked_key {
            None
        } else {
            Some(self.locks.lock(linked_key.storage_key()).await)
        };
        let _ = self.linker.migrate_peers(&prior_key, &linked_key).await;
        let _ = self.linker.record_peer(&linked_key, &peer).await;
        if prior_key != linked_key
            && let (None, revision) = self.load_turn_state(&linked_key).await?
        {
            let encoded = serde_json::to_vec(&prior_state)?;
            self.persist_turn_state(&linked_key, revision, &peer, &encoded, &[])
                .await?;
        }
        let state = self.load_state(&linked_key).await?;
        let locale = self
            .i18n
            .resolve_locale(A::saved_locale(&state), peer.locale.as_deref());
        let ctx = OmniCtx::new(
            peer,
            linked_key.clone(),
            None,
            self.i18n.clone(),
            locale,
            scope,
            self.actor.deps(),
        );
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
            replies: ctx.take_replies(),
        })
    }
}

/// `TurnScope` extension populated by [`crate::bot::OmniBot`] when handling [`OmniEvent::BgDialog`].
#[derive(Clone, Debug)]
pub(crate) struct BgDialogTurnResult(pub(crate) BgDialogResult);

impl<A, S> BgMailboxTarget for OmniRuntime<A, S>
where
    A: OmniActor + 'static,
    S: KeyValueStore + Clone + 'static,
{
    fn enqueue_bg_command(
        &self,
        cmd: BgDialogCommand,
    ) -> BgFuture<'_, Result<BgDialogResult, BgError>> {
        Box::pin(async move {
            let key = parse_omni_key_string(&cmd.session_key);
            let _lane = self.locks.lock(key.storage_key()).await;
            let peers = self
                .linker
                .load_peers(&key)
                .await
                .map_err(|e| BgError::Dispatch(e.to_string()))?;
            let peer = peers
                .last_active
                .clone()
                .unwrap_or_else(|| ChannelPeer::web("bg", cmd.session_key.clone()));

            let (state, revision) = self
                .load_turn_state(&key)
                .await
                .map_err(|e| BgError::Codec(e.to_string()))?;
            let mut state = state.unwrap_or_default();
            let resolved_locale = self
                .i18n
                .resolve_locale(A::saved_locale(&state), peer.locale.as_deref());
            let scope = TurnScope::new();
            let ctx = OmniCtx::new(
                peer.clone(),
                key.clone(),
                None,
                self.i18n.clone(),
                resolved_locale,
                scope.clone(),
                self.actor.deps(),
            );
            self.actor
                .handle(&mut state, &ctx, OmniEvent::BgDialog(cmd))
                .await;
            let replies = ctx.take_replies();
            let encoded = serde_json::to_vec(&state).map_err(|e| BgError::Codec(e.to_string()))?;
            self.persist_turn_state(&key, revision, &peer, &encoded, &replies)
                .await
                .map_err(|e| BgError::Dispatch(e.to_string()))?;

            if !replies.is_empty() {
                let sink = self
                    .push_sinks
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&peer.channel())
                    .cloned();
                if let Some(sink) = sink {
                    let _ = sink.deliver_push(&peer, &replies).await;
                }
            }

            let turn_id = self.next_turn_id.fetch_add(1, Ordering::Relaxed);
            let turn_res = OmniTurnResult {
                turn_id,
                key,
                state,
                replies,
            };
            self.notify_subscribers(&turn_res, peer.channel());

            let outcome = scope.get::<BgDialogTurnResult>().map_or(
                BgDialogResult {
                    applied: false,
                    new_revision: None,
                    active_window: None,
                },
                |r| r.0,
            );
            Ok(outcome)
        })
    }
}

fn parse_omni_key_string(raw: &str) -> OmniKey {
    if let Some(acc) = raw.strip_prefix("account:") {
        return OmniKey::LinkedAccount(acc.to_owned());
    }
    if let Some(rest) = raw.strip_prefix("case:")
        && let Some((org_id, case_id)) = rest.split_once(':')
        && !org_id.is_empty()
        && !case_id.is_empty()
    {
        return OmniKey::SharedCase {
            org_id: org_id.to_owned(),
            case_id: case_id.to_owned(),
        };
    }
    if let Some((prefix, scope)) = raw.split_once(':')
        && !prefix.is_empty()
        && !scope.is_empty()
    {
        return OmniKey::PerChannel {
            channel: ChannelId::new(prefix),
            scope: scope.to_owned(),
        };
    }
    OmniKey::LinkedAccount(raw.to_owned())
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

/// Adapt an incoming Telegram [`Update`] into `(ChannelPeer, OmniEvent, Value)`,
/// supporting text, slash commands, callback buttons, media/voice/document attachments,
/// forum topic `message_thread_id`, and message reactions.
#[cfg(feature = "telegram")]
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "normalizes Telegram messages, media, captions, threads, callbacks, and reactions"
)]
pub fn telegram_event_from_update(update: &Update) -> Option<(ChannelPeer, OmniEvent, Value)> {
    let raw = serde_json::to_value(update).ok()?;
    if let Some(msg) = &update.message {
        let user = msg.from.as_ref()?;
        let mut peer = ChannelPeer::telegram(msg.chat.id, user.id);
        peer.display_name = Some(user.first_name.clone());
        peer.locale.clone_from(&user.language_code);
        peer.thread_id = msg.message_thread_id.map(|t| t.to_string());

        if let Some(text) = msg.text.as_deref() {
            return Some((peer, OmniEvent::from_text(text), raw));
        }
        let mut attachments = Vec::new();
        if let Some(photos) = &msg.photo
            && let Some(best) = photos.last()
        {
            attachments.push(OmniAttachment {
                kind: OmniAttachmentKind::Photo,
                source: OmniMediaSource::ChannelFileId {
                    channel: ChannelId::TELEGRAM,
                    file_id: best.file_id.clone(),
                },
                caption: msg.caption.clone(),
            });
        }
        if let Some(doc) = &msg.document {
            attachments.push(OmniAttachment {
                kind: OmniAttachmentKind::Document,
                source: OmniMediaSource::ChannelFileId {
                    channel: ChannelId::TELEGRAM,
                    file_id: doc.file_id.clone(),
                },
                caption: msg.caption.clone(),
            });
        }
        if let Some(voice) = &msg.voice {
            attachments.push(OmniAttachment {
                kind: OmniAttachmentKind::Voice,
                source: OmniMediaSource::ChannelFileId {
                    channel: ChannelId::TELEGRAM,
                    file_id: voice.file_id.clone(),
                },
                caption: msg.caption.clone(),
            });
        }
        if let Some(audio) = &msg.audio {
            attachments.push(OmniAttachment {
                kind: OmniAttachmentKind::Audio,
                source: OmniMediaSource::ChannelFileId {
                    channel: ChannelId::TELEGRAM,
                    file_id: audio.file_id.clone(),
                },
                caption: msg.caption.clone(),
            });
        }
        if !attachments.is_empty() {
            let thread_id = peer.thread_id.clone();
            return Some((
                peer,
                OmniEvent::Media {
                    attachments,
                    caption: msg.caption.clone(),
                    thread_id,
                },
                raw,
            ));
        }
    }
    if let Some(cb) = &update.callback_query {
        let data = cb.data.as_deref()?;
        let (chat_id, thread_id) = match cb.message.as_deref() {
            Some(MaybeInaccessibleMessage::Message(m)) => {
                (m.chat.id, m.message_thread_id.map(|t| t.to_string()))
            }
            Some(MaybeInaccessibleMessage::Inaccessible(m)) => (m.chat.id, None),
            _ => (cb.from.id, None),
        };
        let mut peer = ChannelPeer::telegram(chat_id, cb.from.id);
        peer.display_name = Some(cb.from.first_name.clone());
        peer.locale.clone_from(&cb.from.language_code);
        peer.thread_id = thread_id;
        return Some((peer, OmniEvent::from_action_id(data), raw));
    }
    if let Some(reaction) = &update.message_reaction
        && let Some(user) = reaction.user.as_ref()
    {
        let mut peer = ChannelPeer::telegram(reaction.chat.id, user.id);
        peer.display_name = Some(user.first_name.clone());
        let added_emoji = reaction.new_reaction.first().map(|r| format!("{r:?}"));
        let removed_emoji = reaction.old_reaction.first().map(|r| format!("{r:?}"));
        let (emoji, added) = if let Some(e) = added_emoji {
            (e, true)
        } else {
            let e = removed_emoji?;
            (e, false)
        };
        return Some((
            peer,
            OmniEvent::Reaction {
                message_id: reaction.message_id.to_string(),
                emoji,
                added,
            },
            raw,
        ));
    }
    None
}

/// Adapt an incoming Discord [`InteractionEnvelope`] into `(ChannelPeer, OmniEvent, Value)`.
#[cfg(feature = "discord")]
#[must_use]
pub fn discord_event_from_interaction(
    env: &InteractionEnvelope,
) -> Option<(ChannelPeer, OmniEvent, Value)> {
    let channel_id = env.channel_id.map_or(0, DiscordChannelId::get);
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
        let joined: Vec<String> = arr
            .iter()
            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
            .collect();
        if !joined.is_empty() {
            values.insert(cid.to_owned(), joined.join(","));
        }
    }
}

/// Adapt an incoming Discord Gateway `MESSAGE_CREATE` payload into `(ChannelPeer, OmniEvent, Value)`,
/// supporting plain text, attachments, and thread coordinates.
#[cfg(feature = "discord")]
#[must_use]
pub fn discord_event_from_message(raw: &Value) -> Option<(ChannelPeer, OmniEvent, Value)> {
    let author = raw.get("author")?;
    if author.get("bot").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    let user_id = parse_discord_id(author.get("id"))?;
    let channel_id = parse_discord_id(raw.get("channel_id"))?;
    let guild_id = parse_discord_id(raw.get("guild_id"));
    let mut peer = ChannelPeer::discord(guild_id, channel_id, user_id);
    if let Some(username) = author.get("username").and_then(Value::as_str) {
        peer.display_name = Some(username.to_owned());
    }
    if let Some(thread_id) = raw
        .get("thread")
        .and_then(|t| parse_discord_id(t.get("id")))
    {
        peer.thread_id = Some(thread_id.to_string());
    }

    let content = raw
        .get("content")
        .and_then(Value::as_str)
        .map_or("", str::trim);
    let attachments: Vec<OmniAttachment> = raw
        .get("attachments")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let url = item.get("url").and_then(Value::as_str)?.to_owned();
                    let mime = item
                        .get("content_type")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let kind = if mime.starts_with("image/") {
                        OmniAttachmentKind::Photo
                    } else if mime.starts_with("audio/") {
                        OmniAttachmentKind::Audio
                    } else if mime.starts_with("video/") {
                        OmniAttachmentKind::Video
                    } else {
                        OmniAttachmentKind::Document
                    };
                    Some(OmniAttachment::from_url(kind, url))
                })
                .collect()
        })
        .unwrap_or_default();

    if !attachments.is_empty() {
        let caption = (!content.is_empty()).then(|| content.to_owned());
        let thread_id = peer.thread_id.clone();
        return Some((
            peer,
            OmniEvent::Media {
                attachments,
                caption,
                thread_id,
            },
            raw.clone(),
        ));
    }
    if content.is_empty() {
        return None;
    }
    Some((peer, OmniEvent::from_text(content), raw.clone()))
}

/// Adapt an incoming Discord `MESSAGE_REACTION_ADD` / `MESSAGE_REACTION_REMOVE` dispatch.
#[cfg(feature = "discord")]
#[must_use]
pub fn discord_event_from_reaction(
    raw: &Value,
    added: bool,
) -> Option<(ChannelPeer, OmniEvent, Value)> {
    let user_id = parse_discord_id(raw.get("user_id"))?;
    let channel_id = parse_discord_id(raw.get("channel_id"))?;
    let guild_id = parse_discord_id(raw.get("guild_id"));
    let message_id = parse_discord_id(raw.get("message_id"))?.to_string();
    let emoji = raw
        .get("emoji")
        .and_then(|e| e.get("name"))
        .and_then(Value::as_str)?
        .to_owned();
    let peer = ChannelPeer::discord(guild_id, channel_id, user_id);
    Some((
        peer,
        OmniEvent::Reaction {
            message_id,
            emoji,
            added,
        },
        raw.clone(),
    ))
}

#[cfg(feature = "discord")]
fn parse_discord_id(val: Option<&Value>) -> Option<u64> {
    match val? {
        Value::String(s) => s.parse::<u64>().ok(),
        Value::Number(n) => n.as_u64(),
        _ => None,
    }
}

/// Adapt an incoming Web JSON message (`text`, `action`, `form`, `reaction`, `media`)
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
    if let Some(tid) = msg.get("thread_id").and_then(Value::as_str) {
        peer.thread_id = Some(tid.to_owned());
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
        "reaction" => OmniEvent::Reaction {
            message_id: msg.get("message_id").and_then(Value::as_str)?.to_owned(),
            emoji: msg.get("emoji").and_then(Value::as_str)?.to_owned(),
            added: msg.get("added").and_then(Value::as_bool).unwrap_or(true),
        },
        "media" => {
            let url = msg.get("url").and_then(Value::as_str)?;
            let caption = msg
                .get("caption")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let media_kind = match msg.get("media_kind").and_then(Value::as_str) {
                Some("photo") => OmniAttachmentKind::Photo,
                Some("voice") => OmniAttachmentKind::Voice,
                Some("audio") => OmniAttachmentKind::Audio,
                Some("video") => OmniAttachmentKind::Video,
                _ => OmniAttachmentKind::Document,
            };
            OmniEvent::Media {
                attachments: vec![OmniAttachment::from_url(media_kind, url)],
                caption,
                thread_id: peer.thread_id.clone(),
            }
        }
        _ => return None,
    };
    Some((peer, event, msg.clone()))
}
