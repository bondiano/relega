//! Live Discord Gateway v10 & HTTP Interactions Webhook runners for [`OmniRuntime`].
//!
//! Features:
//! - Zero privileged intents by default (`GUILDS | DIRECT_MESSAGES | GUILD_MESSAGE_REACTIONS | DIRECT_MESSAGE_REACTIONS` — Slash Commands,
//!   Components V2, Modals V2 with `StringSelect`/`TextInput`, Reactions, and DMs work out of the box)
//! - Opt-in `MESSAGE_CONTENT` intent (`with_message_content(true)`) for plain text in guild channels
//! - Automatic `GetMyApplication` discovery + localized `sync_commands` (instant in `guild_id`
//!   if provided, otherwise global)
//! - Edit-in-place (`UPDATE_MESSAGE`) for button clicks, native Modals V2 for `OmniForm`,
//!   coalesced throttled [`OmniReply::Stream`] delivery, [`OmniReply::Attachment`] file uploads,
//!   and 3-second auto-defer watchdog via [`relega_discord::Ctx`]
//! - Proactive [`DiscordPushSink`] implementing [`OmniPushSink`] for [`OmniRuntime::push`]
//! - Opt-in Axum 0.8 HTTP Interactions webhook router (`feature = "discord-webhook"`) over
//!   `relega_axum::discord_interactions_router` with Ed25519 signature verification

use std::fmt::{Display, Write as _};
use std::future::Future;
use std::slice;
use std::sync::Arc;

#[cfg(feature = "discord-webhook")]
use axum::Router;
#[cfg(feature = "discord-webhook")]
use relega_axum::{DiscordEndpointConfig, discord_interactions_router};
use relega_discord::cache::{CacheConfig, InMemoryCache};
use relega_discord::ctx::DEFAULT_AUTO_DEFER_AFTER;
use relega_discord::{
    Ctx as DiscordCtx, CtxError, InteractionEnvelope, InteractionKind, ReplyOptions, sync_commands,
};
use relega_discord_client::requests::{
    CreateMessage, GetMyApplication, UpdateMessage, UpdateOriginalWebhookMessage,
};
use relega_discord_client::{Client, ClientError, DiscordFile, Transport};
use relega_discord_gateway::{
    DEFAULT_GATEWAY_URL, GatewayEvent, ShardConfig, ShardGroup, ShardGroupConfig, ShardPlan,
};
use relega_discord_reqwest::{TransportError as ReqwestError, discord as reqwest_discord};
use relega_discord_types::models::{
    IncomingWebhookUpdateRequestPartial, MessageCreateRequest, MessageEditRequestPartial,
};
use relega_discord_types::{
    ApplicationId, ChannelId, GatewayDispatchKind, GatewayIntents, GuildId, MessageFlags, Patch,
};
use relega_storage::KeyValueStore;
use serde_json::Value;
#[cfg(feature = "discord-webhook")]
use serde_json::json;
use thiserror::Error;
use tokio::pin;
use tokio::select;
use tracing::{info, warn};

use crate::channel::{ChannelPeer, OmniChannel};
use crate::event::OmniCommandSpec;
use crate::i18n::OmniI18n;
use crate::runtime::{
    OmniActor, OmniFuture, OmniPushSink, OmniReply, OmniRuntime, PushDeliveryStatus,
    discord_event_from_interaction, discord_event_from_message, discord_event_from_reaction,
};
use crate::stream::OmniStreamSpec;
use crate::ui::{OmniAttachment, OmniMediaSource};

/// Configuration for [`run_discord_gateway`].
#[derive(Clone, Debug)]
pub struct DiscordRunnerConfig {
    /// Discord Bot token (`DISCORD_BOT_TOKEN`).
    pub token: String,
    /// Optional guild ID (`DISCORD_GUILD_ID`) for instant slash-command registration.
    pub guild_id: Option<u64>,
    /// Opt in to privileged `MESSAGE_CONTENT` + `GUILD_MESSAGES` intents for guild text messages.
    pub message_content_intent: bool,
    /// Commands synced automatically at startup.
    pub commands: Vec<OmniCommandSpec>,
}

impl DiscordRunnerConfig {
    /// Create a zero-privileged-intent Discord Gateway config.
    #[must_use]
    pub fn new(token: impl Into<String>, commands: Vec<OmniCommandSpec>) -> Self {
        Self {
            token: token.into(),
            guild_id: None,
            message_content_intent: false,
            commands,
        }
    }

    /// Sync slash commands into a single guild for instant propagation during development.
    #[must_use]
    pub const fn with_guild_id(mut self, guild_id: Option<u64>) -> Self {
        self.guild_id = guild_id;
        self
    }

    /// Opt in to privileged `MESSAGE_CONTENT` + `GUILD_MESSAGES` intents.
    #[must_use]
    pub const fn with_message_content(mut self, enabled: bool) -> Self {
        self.message_content_intent = enabled;
        self
    }
}

/// Errors produced by [`run_discord_gateway`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DiscordRunnerError {
    /// Failed to construct the Discord HTTP client.
    #[error("failed to initialize Discord HTTP client: {0}")]
    Transport(#[from] ReqwestError),
}

/// Sync [`OmniCommandSpec`] entries to Discord (with `description_localizations` when
/// `feature = "i18n"` is enabled and a catalog is configured).
pub async fn sync_discord_commands<T: Transport>(
    client: &Client<T>,
    application_id: ApplicationId,
    guild_id: Option<GuildId>,
    commands: &[OmniCommandSpec],
    i18n: &OmniI18n,
) -> Result<usize, ClientError<T::Error>> {
    if commands.is_empty() {
        return Ok(0);
    }
    #[cfg(feature = "i18n")]
    let specs: Vec<_> = if let Some(catalog) = i18n.catalog() {
        commands
            .iter()
            .map(|spec| spec.to_discord_slash_spec_localized(catalog))
            .collect()
    } else {
        commands
            .iter()
            .map(|spec| spec.to_discord_slash_spec())
            .collect()
    };
    #[cfg(not(feature = "i18n"))]
    let specs: Vec<_> = {
        let _ = i18n;
        commands
            .iter()
            .map(|spec| spec.to_discord_slash_spec())
            .collect()
    };
    sync_commands(client, application_id, guild_id, &specs).await
}

/// Dispatch one Discord [`InteractionEnvelope`] through `runtime` and deliver all replies
/// via `client` (Components V2, Modals V2, `UPDATE_MESSAGE`, ephemeral notices, attachments,
/// coalesced streams, and 3s watchdog).
///
/// Generic over any [`Transport`] so integration tests can verify exact Discord REST calls offline.
pub async fn handle_discord_interaction<A, S, T>(
    runtime: &OmniRuntime<A, S>,
    client: Arc<Client<T>>,
    cache: Arc<InMemoryCache>,
    env: InteractionEnvelope,
) -> Result<(), CtxError<T::Error>>
where
    A: OmniActor,
    S: KeyValueStore + Clone,
    T: Transport + 'static,
    T::Error: Display,
{
    let Some((peer, event, raw)) = discord_event_from_interaction(&env) else {
        return Ok(());
    };

    let kind = env.kind;
    let ctx = DiscordCtx::new(client, cache, env);
    ctx.arm_auto_defer(DEFAULT_AUTO_DEFER_AFTER, false);
    let dispatched = runtime.dispatch(peer, event, Some(raw)).await;
    ctx.disarm_auto_defer().await;

    let turn = match dispatched {
        Ok(turn) => turn,
        Err(err) => {
            warn!(error = %err, "Discord omni dispatch failed");
            return Ok(());
        }
    };

    deliver_discord_interaction_replies(&ctx, kind, &turn.replies).await
}

/// Deliver [`OmniReply`] items through an already-constructed [`relega_discord::Ctx`].
pub async fn deliver_discord_interaction_replies<T>(
    ctx: &DiscordCtx<T>,
    kind: InteractionKind,
    replies: &[OmniReply],
) -> Result<(), CtxError<T::Error>>
where
    T: Transport + 'static,
    T::Error: Display,
{
    // 1. Modals V2 MUST be the initial un-deferred response; prioritize any OmniReply::Form.
    for reply in replies {
        if let OmniReply::Form(form) = reply {
            return ctx.show_modal(form.render_discord_modal_request()).await;
        }
    }

    // 2. For component button clicks, perform edit-in-place (`UPDATE_MESSAGE`) for the primary screen
    //    first, then send any notice/toast or extra messages as follow-ups.
    if kind == InteractionKind::MessageComponent
        && let Some(screen_idx) = replies
            .iter()
            .position(|r| matches!(r, OmniReply::Screen(s) if s.edit_in_place))
    {
        if let OmniReply::Screen(screen) = &replies[screen_idx] {
            ctx.update_v2(screen.render_discord_v2(), screen.options.discord.ephemeral)
                .await?;
        }
        for (idx, reply) in replies.iter().enumerate() {
            if idx == screen_idx {
                continue;
            }
            send_discord_followup(ctx, reply).await?;
        }
        return Ok(());
    }

    // 3. Standard sequential delivery for slash commands and modal submissions.
    for reply in replies {
        send_discord_followup(ctx, reply).await?;
    }
    Ok(())
}

async fn send_discord_followup<T>(
    ctx: &DiscordCtx<T>,
    reply: &OmniReply,
) -> Result<(), CtxError<T::Error>>
where
    T: Transport + 'static,
    T::Error: Display,
{
    match reply {
        OmniReply::Screen(screen) => {
            ctx.reply_v2(screen.render_discord_v2(), screen.options.discord.ephemeral)
                .await
        }
        OmniReply::Text { text, options } => {
            ctx.reply_with(
                text.to_discord_markdown(),
                ReplyOptions {
                    ephemeral: options.discord.ephemeral,
                    ..ReplyOptions::default()
                },
            )
            .await
        }
        OmniReply::Notice { text, .. } => ctx.reply_ephemeral(text.to_discord_markdown()).await,
        OmniReply::Form(form) => ctx.show_modal(form.render_discord_modal_request()).await,
        OmniReply::Attachment {
            attachment,
            options,
        } => {
            let (content, files) = build_discord_attachment_payload(attachment);
            ctx.reply_with(
                content,
                ReplyOptions {
                    ephemeral: options.discord.ephemeral,
                    files,
                    ..ReplyOptions::default()
                },
            )
            .await
        }
        OmniReply::Stream(spec) => deliver_discord_interaction_stream(ctx, spec).await,
    }
}

async fn deliver_discord_interaction_stream<T>(
    ctx: &DiscordCtx<T>,
    spec: &OmniStreamSpec,
) -> Result<(), CtxError<T::Error>>
where
    T: Transport + 'static,
    T::Error: Display,
{
    if spec.frames.is_empty() {
        return Ok(());
    }
    let first = &spec.frames[0];
    ctx.reply_with(
        first.accumulated.clone(),
        ReplyOptions {
            ephemeral: spec.options.discord.ephemeral,
            ..ReplyOptions::default()
        },
    )
    .await?;

    let env = ctx.interaction();
    for frame in spec.frames.iter().skip(1) {
        let req = UpdateOriginalWebhookMessage::new(
            env.application_id,
            env.token.clone(),
            IncomingWebhookUpdateRequestPartial {
                content: Patch::Set(frame.accumulated.clone()),
                ..Default::default()
            },
        );
        let _ = ctx.client().execute(req).await?;
    }
    Ok(())
}

fn build_discord_attachment_payload(attachment: &OmniAttachment) -> (String, Vec<DiscordFile>) {
    let mut content = attachment.caption.clone().unwrap_or_default();
    let mut files = Vec::new();
    match &attachment.source {
        OmniMediaSource::Bytes {
            data,
            filename,
            mime_type,
            ..
        } => {
            let mut file = DiscordFile::new(filename.clone(), data.clone());
            if let Some(mime) = mime_type {
                file = file.with_content_type(mime.clone());
            }
            files.push(file);
        }
        OmniMediaSource::Url { url, .. } => {
            if !content.is_empty() {
                content.push('\n');
            }
            content.push_str(url);
        }
        OmniMediaSource::ChannelFileId { file_id, .. } => {
            if !content.is_empty() {
                content.push('\n');
            }
            let _ = write!(content, "[attachment: {file_id}]");
        }
    }
    (content, files)
}

async fn deliver_discord_channel_replies<T>(
    client: &Client<T>,
    ch: ChannelId,
    replies: &[OmniReply],
) -> Result<(), ClientError<T::Error>>
where
    T: Transport,
    T::Error: Display,
{
    for reply in replies {
        match reply {
            OmniReply::Screen(screen) => {
                let body = MessageCreateRequest {
                    components: Some(screen.render_discord_v2()),
                    flags: Some(i64::from(MessageFlags::IS_COMPONENTS_V2.bits())),
                    ..MessageCreateRequest::default()
                };
                let _ = client.execute(CreateMessage::new(ch, body)).await?;
            }
            OmniReply::Text { text, .. } | OmniReply::Notice { text, .. } => {
                let body = MessageCreateRequest {
                    content: Some(text.to_discord_markdown()),
                    ..MessageCreateRequest::default()
                };
                let _ = client.execute(CreateMessage::new(ch, body)).await?;
            }
            OmniReply::Form(form) => {
                let body = MessageCreateRequest {
                    content: Some(format!(
                        "**{}** — use the slash command or button to open this form.",
                        form.title
                    )),
                    ..MessageCreateRequest::default()
                };
                let _ = client.execute(CreateMessage::new(ch, body)).await?;
            }
            OmniReply::Attachment { attachment, .. } => {
                let (content, files) = build_discord_attachment_payload(attachment);
                let body = MessageCreateRequest {
                    content: (!content.is_empty()).then_some(content),
                    ..MessageCreateRequest::default()
                };
                let _ = client
                    .execute(CreateMessage::new(ch, body).files(files))
                    .await?;
            }
            OmniReply::Stream(spec) => {
                if let Some(first) = spec.frames.first() {
                    let body = MessageCreateRequest {
                        content: Some(first.accumulated.clone()),
                        ..MessageCreateRequest::default()
                    };
                    let created = client.execute(CreateMessage::new(ch, body)).await?;
                    let msg_id = created.0.id;
                    for frame in spec.frames.iter().skip(1) {
                        let edit = UpdateMessage::new(
                            ch,
                            msg_id,
                            MessageEditRequestPartial {
                                content: Patch::Set(frame.accumulated.clone()),
                                ..MessageEditRequestPartial::default()
                            },
                        );
                        let _ = client.execute(edit).await?;
                    }
                }
            }
        }
    }
    Ok(())
}

/// Dispatch a Discord Gateway `MESSAGE_CREATE` payload (DM or opt-in `MESSAGE_CONTENT`)
/// and deliver replies into the originating channel.
pub async fn handle_discord_message<A, S, T>(
    runtime: &OmniRuntime<A, S>,
    client: &Client<T>,
    raw: &Value,
) -> Result<(), ClientError<T::Error>>
where
    A: OmniActor,
    S: KeyValueStore + Clone,
    T: Transport,
    T::Error: Display,
{
    let Some((peer, event, native)) = discord_event_from_message(raw) else {
        return Ok(());
    };
    let Ok(channel_id) = peer.conversation_id.parse::<u64>() else {
        return Ok(());
    };
    let turn = match runtime.dispatch(peer, event, Some(native)).await {
        Ok(turn) => turn,
        Err(err) => {
            warn!(error = %err, "Discord message omni dispatch failed");
            return Ok(());
        }
    };

    deliver_discord_channel_replies(client, ChannelId::new(channel_id), &turn.replies).await
}

/// Dispatch a Discord Gateway `MESSAGE_REACTION_ADD` / `MESSAGE_REACTION_REMOVE` payload.
pub async fn handle_discord_reaction<A, S, T>(
    runtime: &OmniRuntime<A, S>,
    client: &Client<T>,
    raw: &Value,
    added: bool,
) -> Result<(), ClientError<T::Error>>
where
    A: OmniActor,
    S: KeyValueStore + Clone,
    T: Transport,
    T::Error: Display,
{
    let Some((peer, event, native)) = discord_event_from_reaction(raw, added) else {
        return Ok(());
    };
    let Ok(channel_id) = peer.conversation_id.parse::<u64>() else {
        return Ok(());
    };
    let turn = match runtime.dispatch(peer, event, Some(native)).await {
        Ok(turn) => turn,
        Err(err) => {
            warn!(error = %err, "Discord reaction omni dispatch failed");
            return Ok(());
        }
    };

    deliver_discord_channel_replies(client, ChannelId::new(channel_id), &turn.replies).await
}

/// Proactive push sink implementing [`OmniPushSink`] for Discord channels via any [`Transport`].
pub struct DiscordPushSink<T: Transport> {
    client: Arc<Client<T>>,
}

impl<T: Transport> DiscordPushSink<T> {
    /// Construct a Discord proactive push sink.
    #[must_use]
    pub const fn new(client: Arc<Client<T>>) -> Self {
        Self { client }
    }
}

impl<T> OmniPushSink for DiscordPushSink<T>
where
    T: Transport + 'static,
    T::Error: Display,
{
    fn deliver_push<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let channel_id: u64 = peer
                .thread_id
                .as_deref()
                .unwrap_or(&peer.conversation_id)
                .parse()
                .map_err(|err| {
                    format!(
                        "invalid Discord channel_id `{}`: {err}",
                        peer.conversation_id
                    )
                })?;
            deliver_discord_channel_replies(&self.client, ChannelId::new(channel_id), replies)
                .await
                .map_err(|err| err.to_string())
        })
    }

    fn deliver_push_receipt<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, PushDeliveryStatus> {
        Box::pin(async move {
            // Strictly target `peer.thread_id` when bound to a thread; NEVER fall back to a
            // parent/general channel if the thread is deleted or archived (M10).
            let target_raw = peer.thread_id.as_deref().unwrap_or(&peer.conversation_id);
            let channel_id: u64 = match target_raw.parse() {
                Ok(id) => id,
                Err(err) => {
                    return PushDeliveryStatus::Failed {
                        error: format!("invalid Discord target `{target_raw}`: {err}"),
                        retryable: false,
                    };
                }
            };
            let target = ChannelId::new(channel_id);
            let mut last_msg_id: Option<String> = None;
            for reply in replies {
                let res = match reply {
                    OmniReply::Text { text, .. } | OmniReply::Notice { text, .. } => {
                        let req = MessageCreateRequest {
                            content: Some(text.to_discord_markdown()),
                            ..MessageCreateRequest::default()
                        };
                        self.client
                            .execute(CreateMessage::new(target, req))
                            .await
                            .map(|msg| Some(msg.0.id.to_string()))
                    }
                    OmniReply::Screen(screen) => {
                        let req = MessageCreateRequest {
                            components: Some(screen.render_discord_v2()),
                            flags: Some(i64::from(MessageFlags::IS_COMPONENTS_V2.bits())),
                            ..MessageCreateRequest::default()
                        };
                        self.client
                            .execute(CreateMessage::new(target, req))
                            .await
                            .map(|msg| Some(msg.0.id.to_string()))
                    }
                    OmniReply::Form(_) | OmniReply::Attachment { .. } | OmniReply::Stream(_) => {
                        deliver_discord_channel_replies(
                            &self.client,
                            target,
                            slice::from_ref(reply),
                        )
                        .await
                        .map(|()| None)
                    }
                };
                match res {
                    Ok(Some(id)) => last_msg_id = Some(id),
                    Ok(None) => {}
                    Err(err) => {
                        let msg = err.to_string();
                        let permanent = matches!(
                            err,
                            ClientError::Api(ref api)
                                if matches!(api.code, Some(10003 | 50001 | 50013 | 50083))
                                    || api.status == 404
                                    || api.status == 403
                        );
                        return PushDeliveryStatus::Failed {
                            error: msg,
                            retryable: !permanent,
                        };
                    }
                }
            }
            PushDeliveryStatus::Delivered {
                remote_message_id: last_msg_id,
                remote_thread_id: peer.thread_id.clone(),
            }
        })
    }
}

/// Run a live Discord Gateway shard loop feeding interactions, messages, and reactions into
/// `runtime` until `shutdown` resolves.
#[expect(
    clippy::too_many_lines,
    reason = "Discord Gateway shard event loop wiring startup sync, intents, and dispatch tasks"
)]
pub async fn run_discord_gateway<A, S, F>(
    runtime: Arc<OmniRuntime<A, S>>,
    config: DiscordRunnerConfig,
    shutdown: F,
) -> Result<(), DiscordRunnerError>
where
    A: OmniActor + 'static,
    S: KeyValueStore + Clone + 'static,
    F: Future<Output = ()> + Send,
{
    let client = Arc::new(reqwest_discord(config.token.clone())?);
    let cache = Arc::new(InMemoryCache::new(CacheConfig::default()));
    runtime.register_push_sink(
        OmniChannel::DISCORD,
        Arc::new(DiscordPushSink::new(Arc::clone(&client))),
    );

    if !config.commands.is_empty() {
        match client.execute(GetMyApplication::new()).await {
            Ok(app) => {
                let app_id = ApplicationId::from(app.0.id);
                let guild_id = config.guild_id.map(GuildId::new);
                match sync_discord_commands(
                    &client,
                    app_id,
                    guild_id,
                    &config.commands,
                    runtime.i18n(),
                )
                .await
                {
                    Ok(count) => info!(count, ?guild_id, "synced Discord slash commands"),
                    Err(err) => warn!(error = %err, "failed to sync Discord slash commands"),
                }
            }
            Err(err) => {
                warn!(error = %err, "failed to fetch Discord application info for command sync");
            }
        }
    }

    let mut intents = GatewayIntents::GUILDS
        | GatewayIntents::DIRECT_MESSAGES
        | GatewayIntents::GUILD_MESSAGE_REACTIONS
        | GatewayIntents::DIRECT_MESSAGE_REACTIONS;
    if config.message_content_intent {
        intents = intents | GatewayIntents::GUILD_MESSAGES | GatewayIntents::MESSAGE_CONTENT;
    }

    let plan = ShardPlan {
        url: DEFAULT_GATEWAY_URL.to_owned(),
        total_shards: 1,
        max_concurrency: 1,
    };
    let mut group = ShardGroup::spawn(&ShardGroupConfig::new(
        ShardConfig::new(config.token, intents),
        plan,
    ));

    pin!(shutdown);
    info!(
        message_content = config.message_content_intent,
        "Discord omni Gateway runner started"
    );

    loop {
        select! {
            biased;
            () = &mut shutdown => {
                info!("Discord omni Gateway runner stopping");
                break;
            }
            item = group.events.recv() => {
                let Some((_shard, ev)) = item else {
                    break;
                };
                if let GatewayEvent::Ready(ready) = ev {
                    info!(user = %ready.user.username, "Discord omni shard ready");
                } else if let GatewayEvent::Dispatch { kind, data, .. } = ev {
                    if kind == GatewayDispatchKind::InteractionCreate {
                        if let Some(env) = InteractionEnvelope::from_json(&data) {
                            let rt = Arc::clone(&runtime);
                            let api = Arc::clone(&client);
                            let c = Arc::clone(&cache);
                            tokio::spawn(async move {
                                if let Err(err) =
                                    handle_discord_interaction(&rt, api, c, env).await
                                {
                                    warn!(error = %err, "Discord interaction delivery failed");
                                }
                            });
                        }
                    } else if kind == GatewayDispatchKind::MessageCreate {
                        let rt = Arc::clone(&runtime);
                        let api = Arc::clone(&client);
                        tokio::spawn(async move {
                            if let Err(err) = handle_discord_message(&rt, &api, &data).await {
                                warn!(error = %err, "Discord message delivery failed");
                            }
                        });
                    } else if kind == GatewayDispatchKind::MessageReactionAdd
                        || kind == GatewayDispatchKind::MessageReactionRemove
                    {
                        let added = kind == GatewayDispatchKind::MessageReactionAdd;
                        let rt = Arc::clone(&runtime);
                        let api = Arc::clone(&client);
                        tokio::spawn(async move {
                            if let Err(err) =
                                handle_discord_reaction(&rt, &api, &data, added).await
                            {
                                warn!(error = %err, "Discord reaction delivery failed");
                            }
                        });
                    }
                }
            }
        }
    }

    let _ = group.shutdown().await;
    Ok(())
}

/// Build an Axum 0.8 [`Router`] serving Discord HTTP Interactions webhooks at `path` for
/// [`OmniRuntime`], verifying Ed25519 signatures via [`relega_axum::discord_interactions_router`].
///
/// - Answers Discord `PING` probes automatically with `{"type": 1}`.
/// - Immediately returns inline Modals V2 (`type: 9`), Components V2 (`type: 4` / `type: 7`),
///   or text responses when the turn produces a single non-streaming reply, and seamlessly
///   delivers extra follow-ups / attachments / streams via the Discord REST webhook client.
#[cfg(feature = "discord-webhook")]
pub fn omni_discord_interactions_router<A, S, T>(
    path: &str,
    config: DiscordEndpointConfig,
    runtime: Arc<OmniRuntime<A, S>>,
    client: Arc<Client<T>>,
) -> Router
where
    A: OmniActor + 'static,
    S: KeyValueStore + Clone + 'static,
    T: Transport + 'static,
    T::Error: Display,
{
    runtime.register_push_sink(
        OmniChannel::DISCORD,
        Arc::new(DiscordPushSink::new(Arc::clone(&client))),
    );
    let cache = Arc::new(InMemoryCache::new(CacheConfig::default()));

    discord_interactions_router(path, config, move |verified| {
        let runtime = Arc::clone(&runtime);
        let client = Arc::clone(&client);
        let cache = Arc::clone(&cache);
        async move {
            let Some(env) = InteractionEnvelope::from_json(&verified.payload) else {
                return json!({ "type": 1 });
            };
            let Some((peer, event, raw)) = discord_event_from_interaction(&env) else {
                return json!({ "type": 1 });
            };
            let kind = env.kind;
            let turn = match runtime.dispatch(peer, event, Some(raw)).await {
                Ok(turn) => turn,
                Err(err) => {
                    warn!(error = %err, "Discord HTTP webhook omni dispatch failed");
                    return json!({
                        "type": 4,
                        "data": {
                            "content": "Internal error processing interaction.",
                            "flags": MessageFlags::EPHEMERAL.bits()
                        }
                    });
                }
            };

            // Fast inline HTTP response for single modal, screen, text, or notice reply.
            if let Some(OmniReply::Form(form)) = turn
                .replies
                .iter()
                .find(|r| matches!(r, OmniReply::Form(_)))
            {
                let modal = form.render_discord_modal_request();
                return serde_json::to_value(modal).unwrap_or_else(|_| json!({ "type": 1 }));
            }

            if turn.replies.len() == 1 {
                match &turn.replies[0] {
                    OmniReply::Screen(screen) => {
                        let resp_type =
                            if kind == InteractionKind::MessageComponent && screen.edit_in_place {
                                7
                            } else {
                                4
                            };
                        let flags = if screen.options.discord.ephemeral {
                            MessageFlags::IS_COMPONENTS_V2.union(MessageFlags::EPHEMERAL)
                        } else {
                            MessageFlags::IS_COMPONENTS_V2
                        };
                        return json!({
                            "type": resp_type,
                            "data": {
                                "components": screen.render_discord_v2(),
                                "flags": flags.bits(),
                            }
                        });
                    }
                    OmniReply::Text { text, options } => {
                        let mut data = json!({ "content": text.to_discord_markdown() });
                        if options.discord.ephemeral
                            && let Some(obj) = data.as_object_mut()
                        {
                            obj.insert(
                                String::from("flags"),
                                json!(MessageFlags::EPHEMERAL.bits()),
                            );
                        }
                        return json!({ "type": 4, "data": data });
                    }
                    OmniReply::Notice { text, .. } => {
                        return json!({
                            "type": 4,
                            "data": {
                                "content": text.to_discord_markdown(),
                                "flags": MessageFlags::EPHEMERAL.bits(),
                            }
                        });
                    }
                    OmniReply::Form(_) | OmniReply::Attachment { .. } | OmniReply::Stream(_) => {}
                }
            }

            // Multi-reply, attachment, or streaming turn: return deferred ACK and deliver via REST.
            let defer_type = if kind == InteractionKind::MessageComponent {
                6
            } else {
                5
            };
            let ctx = DiscordCtx::new(client, cache, env);
            tokio::spawn(async move {
                if let Err(err) =
                    deliver_discord_interaction_replies(&ctx, kind, &turn.replies).await
                {
                    warn!(error = %err, "Discord HTTP webhook follow-up delivery failed");
                }
            });
            json!({ "type": defer_type })
        }
    })
}
