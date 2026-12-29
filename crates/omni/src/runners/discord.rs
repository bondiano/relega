//! Live Discord Gateway v10 runner for [`OmniRuntime`].
//!
//! Features:
//! - Zero privileged intents by default (`GUILDS | DIRECT_MESSAGES` — Slash Commands,
//!   Components V2, Modals V2 with `StringSelect`/`TextInput`, and DMs work out of the box)
//! - Opt-in `MESSAGE_CONTENT` intent (`with_message_content(true)`) for plain text in guild channels
//! - Automatic `GetMyApplication` discovery + localized `sync_commands` (instant in `guild_id`
//!   if provided, otherwise global)
//! - Edit-in-place (`UPDATE_MESSAGE`) for button clicks, native Modals V2 for `OmniForm`,
//!   and 3-second auto-defer watchdog via [`relega_discord::Ctx`]

use std::fmt::Display;
use std::future::Future;
use std::sync::Arc;

use relega_discord::cache::{CacheConfig, InMemoryCache};
use relega_discord::ctx::DEFAULT_AUTO_DEFER_AFTER;
use relega_discord::{
    Ctx as DiscordCtx, CtxError, InteractionEnvelope, InteractionKind, ReplyOptions, sync_commands,
};
use relega_discord_client::requests::{CreateMessage, GetMyApplication};
use relega_discord_client::{Client, ClientError, Transport};
use relega_discord_gateway::{
    DEFAULT_GATEWAY_URL, GatewayEvent, ShardConfig, ShardGroup, ShardGroupConfig, ShardPlan,
};
use relega_discord_reqwest::{TransportError as ReqwestError, discord as reqwest_discord};
use relega_discord_types::models::MessageCreateRequest;
use relega_discord_types::{
    ApplicationId, ChannelId, GatewayDispatchKind, GatewayIntents, GuildId, MessageFlags,
};
use relega_storage::KeyValueStore;
use serde_json::Value;
use thiserror::Error;
use tokio::pin;
use tokio::select;
use tracing::{info, warn};

use crate::event::OmniCommandSpec;
use crate::i18n::OmniI18n;
use crate::runtime::{
    OmniActor, OmniReply, OmniRuntime, discord_event_from_interaction, discord_event_from_message,
};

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
/// via `client` (Components V2, Modals V2, `UPDATE_MESSAGE`, ephemeral notices, and 3s watchdog).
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
    }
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

    let ch = ChannelId::new(channel_id);
    for reply in &turn.replies {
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
                // Plain text messages cannot directly open modals; prompt user to invoke slash command.
                let body = MessageCreateRequest {
                    content: Some(format!(
                        "**{}** — use the slash command or button to open this form.",
                        form.title
                    )),
                    ..MessageCreateRequest::default()
                };
                let _ = client.execute(CreateMessage::new(ch, body)).await?;
            }
        }
    }
    Ok(())
}

/// Run a live Discord Gateway shard loop feeding interactions & messages into `runtime`
/// until `shutdown` resolves.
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

    let mut intents = GatewayIntents::GUILDS | GatewayIntents::DIRECT_MESSAGES;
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
                match ev {
                    GatewayEvent::Ready(ready) => {
                        info!(user = %ready.user.username, "Discord omni shard ready");
                    }
                    GatewayEvent::Dispatch { kind, data, .. } => {
                        if kind == GatewayDispatchKind::InteractionCreate {
                            if let Some(env) = InteractionEnvelope::from_json(&data) {
                                let rt = Arc::clone(&runtime);
                                let api = Arc::clone(&client);
                                let c = Arc::clone(&cache);
                                tokio::spawn(async move {
                                    if let Err(err) = handle_discord_interaction(&rt, api, c, env).await {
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
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    let _ = group.shutdown().await;
    Ok(())
}
