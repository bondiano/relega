//! Shared stateful [`OmniActor`] runtime with persistent [`KeyValueStore`] state,
//! built-in cross-channel `/link` handoff, and channel adapters for Telegram, Discord, and Web.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

#[cfg(feature = "discord")]
use relega_discord::{InteractionEnvelope, InteractionKind};
#[cfg(feature = "discord")]
use relega_discord_types::{ChannelId, GuildId};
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
use crate::event::OmniEvent;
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
}

impl OmniReply {
    /// Render this reply into a Web JSON frame suitable for Axum WebSocket / SSE push.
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
        }
    }
}

/// Turn execution context passed to [`OmniActor::handle`], offering portable reply builders
/// plus native channel escape hatches (`as_telegram()`, `as_discord()`, `as_web()`).
#[derive(Debug)]
pub struct OmniCtx {
    peer: ChannelPeer,
    key: OmniKey,
    native: Option<Value>,
    replies: Mutex<Vec<OmniReply>>,
}

impl OmniCtx {
    fn new(peer: ChannelPeer, key: OmniKey, native: Option<Value>) -> Self {
        Self {
            peer,
            key,
            native,
            replies: Mutex::new(Vec::new()),
        }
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

    /// Queue a portable [`OmniForm`] (renders to Discord Modals V2 / Telegram prompt / Web schema).
    pub fn form(&self, form: OmniForm) {
        if let Ok(mut guard) = self.replies.lock() {
            guard.push(OmniReply::Form(form));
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
    /// Resolved actor key that handled the turn.
    pub key: OmniKey,
    /// Post-turn persisted actor state.
    pub state: St,
    /// Portable replies emitted during the turn.
    pub replies: Vec<OmniReply>,
}

/// Persistent multi-channel runtime hosting one [`OmniActor`] simultaneously across
/// Telegram, Discord, and Web over any [`KeyValueStore`].
pub struct OmniRuntime<A, S> {
    actor: A,
    store: S,
    linker: IdentityLinker<S>,
    policy: SessionSharePolicy,
    link_ttl: Duration,
    auto_handle_link_command: bool,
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

    /// Borrow the underlying [`IdentityLinker`].
    #[must_use]
    pub const fn linker(&self) -> &IdentityLinker<S> {
        &self.linker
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
        if self.auto_handle_link_command
            && let OmniEvent::Command { name, args, .. } = &event
            && name == "link"
        {
            return self.handle_builtin_link(peer, args).await;
        }

        let key = self.linker.resolve_key(&peer, self.policy).await?;
        let mut state = self.load_state(&key).await?;
        let ctx = OmniCtx::new(peer, key.clone(), native);
        self.actor.handle(&mut state, &ctx, event).await;
        let encoded = serde_json::to_vec(&state)?;
        self.store.set(&key.storage_key(), &encoded, None).await?;
        Ok(OmniTurnResult {
            key,
            state,
            replies: ctx.into_replies(),
        })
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
                    let state = self.load_state(&key).await?;
                    let ctx = OmniCtx::new(peer, key.clone(), None);
                    ctx.reply_rich(
                        OmniRichText::new()
                            .push_bold("Account linked!")
                            .push_plain(
                                " Your Telegram, Discord, and Web sessions now share state under ",
                            )
                            .push_code(account_id)
                            .push_plain("."),
                        ChannelOptions::new().with_discord(|d| d.ephemeral = true),
                    );
                    return Ok(OmniTurnResult {
                        key,
                        state,
                        replies: ctx.into_replies(),
                    });
                }
                Err(LinkError::InvalidOrExpiredCode) => {
                    let key = self.linker.resolve_key(&peer, self.policy).await?;
                    let state = self.load_state(&key).await?;
                    let ctx = OmniCtx::new(peer, key.clone(), None);
                    ctx.reply_rich(
                        OmniRichText::plain("That link code is invalid, expired, or already used."),
                        ChannelOptions::new().with_discord(|d| d.ephemeral = true),
                    );
                    return Ok(OmniTurnResult {
                        key,
                        state,
                        replies: ctx.into_replies(),
                    });
                }
                Err(other) => return Err(OmniError::Link(other)),
            }
        }

        // Migrate any existing per-channel state onto the newly issued LinkedAccount key!
        let prior_key = self.linker.resolve_key(&peer, self.policy).await?;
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
        let ctx = OmniCtx::new(peer, linked_key.clone(), None);
        ctx.reply_rich(
            OmniRichText::new()
                .push_plain("Run ")
                .push_code(format!("/link {}", tok.code))
                .push_plain(" on Telegram, Discord, or Web to share this session."),
            ChannelOptions::new().with_discord(|d| d.ephemeral = true),
        );
        Ok(OmniTurnResult {
            key: linked_key,
            state,
            replies: ctx.into_replies(),
        })
    }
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
    peer.locale.clone_from(&env.locale);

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
                    if let Some(cid) = comp.get("custom_id").and_then(Value::as_str)
                        && let Some(val) = comp.get("value")
                    {
                        let s = val.as_str().map_or_else(|| val.to_string(), str::to_owned);
                        values.insert(cid.to_owned(), s);
                    }
                } else if let Some(children) = row.get("components").and_then(Value::as_array) {
                    for comp in children {
                        if let Some(cid) = comp.get("custom_id").and_then(Value::as_str)
                            && let Some(val) = comp.get("value")
                        {
                            let s = val.as_str().map_or_else(|| val.to_string(), str::to_owned);
                            values.insert(cid.to_owned(), s);
                        }
                    }
                }
            }
            OmniEvent::FormSubmit { form_id, values }
        }
        _ => return None,
    };

    Some((peer, event, env.data.clone()))
}

/// Adapt an incoming Web JSON message (`{"type": "text"|"action"|"form", ...}`) into
/// `(ChannelPeer, OmniEvent, Value)`.
#[must_use]
pub fn web_event_from_json(
    room_id: &str,
    user_id: &str,
    msg: &Value,
) -> Option<(ChannelPeer, OmniEvent, Value)> {
    let peer = ChannelPeer::web(room_id, user_id);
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
