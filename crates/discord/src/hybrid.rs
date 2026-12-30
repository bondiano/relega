//! Hybrid Discord commands supporting both native Slash Commands (`/cmd`) and
//! classic text prefix commands (`!cmd`) from a single `#[derive(SlashCommands)]`
//! definition and a single [`HybridCtx`] handler.

use std::sync::Arc;

use relega_discord_cache::{DiscordCache as _, InMemoryCache};
use relega_discord_client::requests::{CreateMessage, TriggerTypingIndicator};
use relega_discord_client::{Client, Transport};
use relega_discord_types::components::{MessageComponent, validate_v2_tree};
use relega_discord_types::models::{
    BaseCreateMessageCreateRequestComponentsItemUnion, MessageCreateRequest,
    MessageReferenceRequest,
};
use relega_discord_types::{
    ChannelId, GuildId, MessageFlags, MessageId, Permissions, RoleId, Snowflake, UserId,
};
use serde_json::{Value, json};

use crate::command::{
    CommandKind, CommandParseError, SlashCommandSpec, SlashCommands, SlashOptionSpec,
    SlashOptionType,
};
use crate::ctx::{Ctx, CtxError, ReplyOptions};
use crate::entitlements::{Entitled, EntitlementCache, MissingEntitlement, Sku, check_entitlement};
use crate::interaction::{Grant, MissingPermission};

/// Configuration for hybrid prefix + slash command matching on [`crate::DiscordRouter`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HybridConfig {
    /// Accepted text prefixes checked in order (for example `["!", "."]`).
    pub prefixes: Vec<String>,
    /// Optional bot user ID allowing `@Bot cmd ...` mention prefixes alongside text prefixes.
    pub mention_bot_id: Option<UserId>,
    /// Whether prefix replies attach a Discord `message_reference` to the invoking message.
    pub reply_reference: bool,
}

impl HybridConfig {
    /// Create a hybrid command config with a single text prefix (for example `"!"`).
    #[must_use]
    pub fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefixes: vec![prefix.into()],
            mention_bot_id: None,
            reply_reference: true,
        }
    }

    /// Add an additional fallback text prefix (for example `"."` or `"?"`).
    #[must_use]
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefixes.push(prefix.into());
        self
    }

    /// Also treat `<@bot_id>` / `<@!bot_id>` mentions at the start of a message as a prefix.
    #[must_use]
    pub const fn with_mention_prefix(mut self, bot_id: UserId) -> Self {
        self.mention_bot_id = Some(bot_id);
        self
    }

    /// Control whether prefix replies include a Discord `message_reference` to the command message.
    #[must_use]
    pub const fn with_reply_reference(mut self, enabled: bool) -> Self {
        self.reply_reference = enabled;
        self
    }

    /// Strip a configured prefix (or bot mention) from `content`, returning `(matched_prefix, remainder)`.
    #[must_use]
    pub fn strip_prefix<'a>(&self, content: &'a str) -> Option<(String, &'a str)> {
        let trimmed = content.trim_start();
        for p in &self.prefixes {
            if !p.is_empty()
                && let Some(rest) = trimmed.strip_prefix(p.as_str())
            {
                return Some((p.clone(), rest.trim_start()));
            }
        }
        if let Some(bot_id) = self.mention_bot_id {
            let plain = format!("<@{}>", bot_id.get());
            if let Some(rest) = trimmed.strip_prefix(&plain) {
                return Some((plain, rest.trim_start()));
            }
            let nick = format!("<@!{}>", bot_id.get());
            if let Some(rest) = trimmed.strip_prefix(&nick) {
                return Some((nick, rest.trim_start()));
            }
        }
        None
    }
}

/// Normalized metadata from a Discord `MESSAGE_CREATE` event that triggered a prefix command.
#[derive(Clone, Debug, PartialEq)]
pub struct PrefixInvocation {
    /// Invoking Discord message ID.
    pub message_id: MessageId,
    /// Channel where the message was sent.
    pub channel_id: ChannelId,
    /// Guild where the message was sent (`None` in DMs).
    pub guild_id: Option<GuildId>,
    /// Author user ID.
    pub user_id: UserId,
    /// Author username.
    pub username: String,
    /// Whether the author is a bot account.
    pub user_is_bot: bool,
    /// Full message text content.
    pub content: String,
    /// Matched prefix string (for example `"!"` or `"<@123>"`).
    pub prefix: String,
    /// Effective member permissions when supplied by Gateway or resolved from cache.
    pub member_permissions: Permissions,
    /// Guild member roles when present on the `MESSAGE_CREATE` payload.
    pub member_roles: Vec<RoleId>,
    /// Raw Gateway `MESSAGE_CREATE` JSON object.
    pub raw: Value,
}

impl PrefixInvocation {
    /// Parse a Gateway `MESSAGE_CREATE` payload into a [`PrefixInvocation`].
    #[must_use]
    pub fn from_message_json(
        raw: &Value,
        prefix: impl Into<String>,
        cache: Option<&InMemoryCache>,
    ) -> Option<Self> {
        let message_id = MessageId::from(parse_sf(raw.get("id"))?);
        let channel_id = ChannelId::from(parse_sf(raw.get("channel_id"))?);
        let guild_id = parse_sf(raw.get("guild_id")).map(GuildId::from);
        let author = raw.get("author")?;
        let user_id = UserId::from(parse_sf(author.get("id"))?);
        let username = author
            .get("username")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let user_is_bot = author.get("bot").and_then(Value::as_bool).unwrap_or(false);
        let content = raw
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let member_roles: Vec<RoleId> = raw
            .get("member")
            .and_then(|m| m.get("roles"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| parse_sf(Some(v)).map(RoleId::from))
                    .collect()
            })
            .unwrap_or_default();
        let mut member_permissions = raw
            .get("member")
            .and_then(|m| parse_u64(m.get("permissions")))
            .map_or(Permissions::EMPTY, Permissions::from_bits_retain);
        if member_permissions.is_empty()
            && let Some(c) = cache
            && let Some(computed) = c.effective_channel_permissions(channel_id, user_id)
        {
            member_permissions = computed;
        }
        Some(Self {
            message_id,
            channel_id,
            guild_id,
            user_id,
            username,
            user_is_bot,
            content,
            prefix: prefix.into(),
            member_permissions,
            member_roles,
            raw: raw.clone(),
        })
    }
}

/// Prefix-command execution context backing the [`HybridOrigin::Prefix`] variant.
pub struct PrefixContext<T: Transport> {
    client: Arc<Client<T>>,
    cache: Arc<InMemoryCache>,
    entitlements: Arc<EntitlementCache>,
    invocation: PrefixInvocation,
    reply_reference: bool,
}

impl<T: Transport> PrefixContext<T> {
    /// Borrow the normalized [`PrefixInvocation`].
    #[must_use]
    pub const fn invocation(&self) -> &PrefixInvocation {
        &self.invocation
    }
}

/// Origin of a [`HybridCtx`] invocation: native Slash Command or text Prefix Command.
pub enum HybridOrigin<T: Transport> {
    /// Invoked via Discord Slash Command (`INTERACTION_CREATE`).
    Slash(Arc<Ctx<T>>),
    /// Invoked via Discord text prefix command (`MESSAGE_CREATE`).
    Prefix(Box<PrefixContext<T>>),
}

/// Unified handler context shared between Discord Slash Commands (`/cmd`) and
/// classic text Prefix Commands (`!cmd`).
pub struct HybridCtx<T: Transport> {
    origin: HybridOrigin<T>,
}

impl<T: Transport + 'static> HybridCtx<T> {
    /// Wrap an existing slash [`Ctx<T>`] as a [`HybridCtx<T>`].
    #[must_use]
    pub const fn from_slash(ctx: Arc<Ctx<T>>) -> Self {
        Self {
            origin: HybridOrigin::Slash(ctx),
        }
    }

    /// Construct a prefix-backed [`HybridCtx<T>`].
    #[must_use]
    pub fn from_prefix(
        client: Arc<Client<T>>,
        cache: Arc<InMemoryCache>,
        entitlements: Arc<EntitlementCache>,
        invocation: PrefixInvocation,
        reply_reference: bool,
    ) -> Self {
        Self {
            origin: HybridOrigin::Prefix(Box::new(PrefixContext {
                client,
                cache,
                entitlements,
                invocation,
                reply_reference,
            })),
        }
    }

    /// Inspect whether this command was invoked via Slash or Prefix.
    #[must_use]
    pub const fn origin(&self) -> &HybridOrigin<T> {
        &self.origin
    }

    /// Return `true` when invoked via a native Discord Slash Command.
    #[must_use]
    pub const fn is_slash(&self) -> bool {
        matches!(self.origin, HybridOrigin::Slash(_))
    }

    /// Return `true` when invoked via a text Prefix Command (`MESSAGE_CREATE`).
    #[must_use]
    pub const fn is_prefix(&self) -> bool {
        matches!(self.origin, HybridOrigin::Prefix(_))
    }

    /// Borrow the underlying [`Ctx<T>`] when invoked via Slash.
    #[must_use]
    pub const fn slash_ctx(&self) -> Option<&Arc<Ctx<T>>> {
        match &self.origin {
            HybridOrigin::Slash(ctx) => Some(ctx),
            HybridOrigin::Prefix(_) => None,
        }
    }

    /// Borrow the underlying [`PrefixInvocation`] when invoked via Prefix.
    #[must_use]
    pub const fn prefix_invocation(&self) -> Option<&PrefixInvocation> {
        match &self.origin {
            HybridOrigin::Slash(_) => None,
            HybridOrigin::Prefix(p) => Some(&p.invocation),
        }
    }

    /// Return the matched prefix string (`Some("!")` for prefix commands, `None` for slash).
    #[must_use]
    pub fn prefix(&self) -> Option<&str> {
        match &self.origin {
            HybridOrigin::Slash(_) => None,
            HybridOrigin::Prefix(p) => Some(&p.invocation.prefix),
        }
    }

    /// Borrow the pooled [`Client<T>`].
    #[must_use]
    pub fn client(&self) -> &Client<T> {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.client(),
            HybridOrigin::Prefix(p) => &p.client,
        }
    }

    /// Borrow the shared [`InMemoryCache`].
    #[must_use]
    pub fn cache(&self) -> &InMemoryCache {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.cache(),
            HybridOrigin::Prefix(p) => &p.cache,
        }
    }

    /// Borrow the shared [`EntitlementCache`].
    #[must_use]
    pub fn entitlements(&self) -> &EntitlementCache {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.entitlements(),
            HybridOrigin::Prefix(p) => &p.entitlements,
        }
    }

    /// Invoking user's [`UserId`].
    #[must_use]
    pub fn user_id(&self) -> UserId {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.interaction().user_id,
            HybridOrigin::Prefix(p) => p.invocation.user_id,
        }
    }

    /// Invoking user's username.
    #[must_use]
    pub fn username(&self) -> &str {
        match &self.origin {
            HybridOrigin::Slash(ctx) => &ctx.interaction().username,
            HybridOrigin::Prefix(p) => &p.invocation.username,
        }
    }

    /// Originating [`ChannelId`].
    #[must_use]
    pub fn channel_id(&self) -> Option<ChannelId> {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.interaction().channel_id,
            HybridOrigin::Prefix(p) => Some(p.invocation.channel_id),
        }
    }

    /// Originating [`GuildId`] (`None` in DMs).
    #[must_use]
    pub fn guild_id(&self) -> Option<GuildId> {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.interaction().guild_id,
            HybridOrigin::Prefix(p) => p.invocation.guild_id,
        }
    }

    /// Originating [`MessageId`] (always `Some` for prefix commands).
    #[must_use]
    pub fn message_id(&self) -> Option<MessageId> {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.interaction().message_id,
            HybridOrigin::Prefix(p) => Some(p.invocation.message_id),
        }
    }

    /// Invoking user's Discord locale (`Some` on slash interactions, `None` on prefix messages).
    #[must_use]
    pub fn locale(&self) -> Option<&str> {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.locale(),
            HybridOrigin::Prefix(_) => None,
        }
    }

    /// Verify that the invoking member holds `required` Discord [`Permissions`], returning a
    /// `!Sync` [`Grant`] proof token.
    pub fn require_perm(&self, required: Permissions) -> Result<Grant, MissingPermission> {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.require_perm(required),
            HybridOrigin::Prefix(p) => Grant::check(p.invocation.member_permissions, required),
        }
    }

    /// Verify an active Discord monetization SKU entitlement (`Grant<Entitled<S>>`).
    pub fn require_entitlement<S: Sku>(&self) -> Result<Grant<Entitled<S>>, MissingEntitlement> {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.require_entitlement::<S>(),
            HybridOrigin::Prefix(p) => check_entitlement(
                &[],
                &p.entitlements,
                p.invocation.user_id,
                p.invocation.guild_id,
            ),
        }
    }

    /// Signal work-in-progress: sends an interaction defer on Slash, or triggers a typing
    /// indicator in the channel on Prefix.
    pub async fn defer(&self) -> Result<(), CtxError<T::Error>> {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.defer(false).await,
            HybridOrigin::Prefix(p) => {
                let req = TriggerTypingIndicator::new(p.invocation.channel_id);
                let _ = p.client.execute(req).await?;
                Ok(())
            }
        }
    }

    /// Signal ephemeral work-in-progress (ephemeral defer on Slash; typing indicator on Prefix).
    pub async fn defer_ephemeral(&self) -> Result<(), CtxError<T::Error>> {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.defer(true).await,
            HybridOrigin::Prefix(p) => {
                let req = TriggerTypingIndicator::new(p.invocation.channel_id);
                let _ = p.client.execute(req).await?;
                Ok(())
            }
        }
    }

    /// Send a public text reply (interaction callback/edit/follow-up on Slash; channel reply on Prefix).
    pub async fn reply(&self, content: impl Into<String>) -> Result<(), CtxError<T::Error>> {
        self.reply_with(content, ReplyOptions::default()).await
    }

    /// Send an ephemeral text reply on Slash, or a normal channel reply on Prefix (where Discord
    /// does not support ephemeral messages).
    pub async fn reply_ephemeral(
        &self,
        content: impl Into<String>,
    ) -> Result<(), CtxError<T::Error>> {
        self.reply_with(
            content,
            ReplyOptions {
                ephemeral: true,
                ..ReplyOptions::default()
            },
        )
        .await
    }

    /// Send a reply with explicit [`ReplyOptions`] (`ephemeral`, `embeds`, `files`).
    pub async fn reply_with(
        &self,
        content: impl Into<String>,
        options: ReplyOptions,
    ) -> Result<(), CtxError<T::Error>> {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.reply_with(content, options).await,
            HybridOrigin::Prefix(p) => {
                let embeds = if options.embeds.is_empty() {
                    None
                } else {
                    Some(options.embeds)
                };
                let body = MessageCreateRequest {
                    content: Some(content.into()),
                    embeds,
                    message_reference: p.reply_reference.then_some(MessageReferenceRequest {
                        channel_id: Some(p.invocation.channel_id.into()),
                        fail_if_not_exists: Some(false),
                        guild_id: p.invocation.guild_id.map(Into::into),
                        message_id: p.invocation.message_id.into(),
                        r#type: None,
                    }),
                    ..Default::default()
                };
                let mut req = CreateMessage::new(p.invocation.channel_id, body);
                req.files = options.files;
                let _ = p.client.execute(req).await?;
                Ok(())
            }
        }
    }

    /// Send a Components V2 message (`IS_COMPONENTS_V2`), validating tree limits first.
    pub async fn reply_v2(
        &self,
        components: Vec<MessageComponent>,
        ephemeral: bool,
    ) -> Result<(), CtxError<T::Error>> {
        match &self.origin {
            HybridOrigin::Slash(ctx) => ctx.reply_v2(components, ephemeral).await,
            HybridOrigin::Prefix(p) => {
                let _ = validate_v2_tree(&components).map_err(|_| CtxError::InvalidComponents)?;
                let mut converted = Vec::with_capacity(components.len());
                for comp in components {
                    let val =
                        serde_json::to_value(&comp).map_err(|_| CtxError::InvalidComponents)?;
                    converted.push(BaseCreateMessageCreateRequestComponentsItemUnion::Unknown(
                        val,
                    ));
                }
                let body = MessageCreateRequest {
                    components: Some(converted),
                    flags: Some(i64::from(MessageFlags::IS_COMPONENTS_V2.bits())),
                    message_reference: p.reply_reference.then_some(MessageReferenceRequest {
                        channel_id: Some(p.invocation.channel_id.into()),
                        fail_if_not_exists: Some(false),
                        guild_id: p.invocation.guild_id.map(Into::into),
                        message_id: p.invocation.message_id.into(),
                        r#type: None,
                    }),
                    ..Default::default()
                };
                let req = CreateMessage::new(p.invocation.channel_id, body);
                let _ = p.client.execute(req).await?;
                Ok(())
            }
        }
    }
}

/// Token extracted from a prefix command string, recording whether it was explicitly quoted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrefixToken {
    /// Decoded token text (quotes and escape backslashes removed).
    pub text: String,
    /// `true` when the token was surrounded by `'...'` or `"..."`.
    pub quoted: bool,
}

/// Split prefix command arguments into shell-like tokens supporting single/double quotes and
/// backslash escapes (`\"`, `\'`, `\\`).
#[must_use]
pub fn tokenize_prefix_args(input: &str) -> Vec<PrefixToken> {
    let mut tokens = Vec::new();
    let mut chars = input.chars().peekable();

    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            let _ = chars.next();
            continue;
        }
        if ch == '"' || ch == '\'' {
            let quote = ch;
            let _ = chars.next();
            let mut buf = String::new();
            while let Some(c) = chars.next() {
                if c == '\\'
                    && let Some(&next) = chars.peek()
                    && (next == quote || next == '\\')
                {
                    buf.push(next);
                    let _ = chars.next();
                } else if c == quote {
                    break;
                } else {
                    buf.push(c);
                }
            }
            tokens.push(PrefixToken {
                text: buf,
                quoted: true,
            });
        } else {
            let mut buf = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                buf.push(c);
                let _ = chars.next();
            }
            tokens.push(PrefixToken {
                text: buf,
                quoted: false,
            });
        }
    }
    tokens
}

/// Parse a prefix command remainder (after stripping the prefix, e.g. `"deploy prod v2.0"`)
/// into any `#[derive(SlashCommands)]` enum `C`.
///
/// Returns `Ok(None)` if the command name does not match any `ChatInput` variant of `C`,
/// `Ok(Some(cmd))` on match, or `Err(CommandParseError)` when the command name matched
/// but arguments were missing or invalid.
pub fn parse_prefix_command<C: SlashCommands>(
    after_prefix: &str,
) -> Result<Option<C>, CommandParseError> {
    let tokens = tokenize_prefix_args(after_prefix);
    let Some((cmd_tok, arg_tokens)) = tokens.split_first() else {
        return Ok(None);
    };
    let cmd_lower = cmd_tok.text.to_ascii_lowercase();
    let specs = C::command_specs();
    let Some(spec) = specs
        .iter()
        .find(|s| s.kind == CommandKind::ChatInput && s.name.eq_ignore_ascii_case(&cmd_lower))
    else {
        return Ok(None);
    };
    let options = build_options_from_tokens(&spec.options, arg_tokens)?;
    C::parse_interaction(&spec.name, &options, None).map(Some)
}

fn build_options_from_tokens(
    specs: &[SlashOptionSpec],
    tokens: &[PrefixToken],
) -> Result<Vec<Value>, CommandParseError> {
    let has_subcommands = specs.iter().any(|s| {
        matches!(
            s.kind,
            SlashOptionType::SubCommand | SlashOptionType::SubCommandGroup
        )
    });
    if has_subcommands {
        let Some((sub_tok, rest)) = tokens.split_first() else {
            return Err(CommandParseError::MissingOption("subcommand".to_owned()));
        };
        let sub_lower = sub_tok.text.to_ascii_lowercase();
        let Some(sub_spec) = specs.iter().find(|s| {
            matches!(
                s.kind,
                SlashOptionType::SubCommand | SlashOptionType::SubCommandGroup
            ) && s.name.eq_ignore_ascii_case(&sub_lower)
        }) else {
            return Err(CommandParseError::UnknownCommand(sub_tok.text.clone()));
        };
        let nested = build_options_from_tokens(&sub_spec.options, rest)?;
        return Ok(vec![json!({
            "name": sub_spec.name,
            "type": sub_spec.kind as u8,
            "options": nested,
        })]);
    }

    let mut out = Vec::with_capacity(specs.len());
    let mut cursor = 0_usize;
    for (idx, opt) in specs.iter().enumerate() {
        let is_last = idx + 1 == specs.len();
        if cursor >= tokens.len() {
            if opt.required {
                return Err(CommandParseError::MissingOption(opt.name.clone()));
            }
            continue;
        }
        let val = if is_last
            && opt.kind == SlashOptionType::String
            && opt.choices.is_empty()
            && !tokens[cursor].quoted
            && cursor + 1 < tokens.len()
        {
            // Capture trailing unquoted words into the final free-text string option.
            let joined: Vec<&str> = tokens[cursor..].iter().map(|t| t.text.as_str()).collect();
            cursor = tokens.len();
            Value::String(joined.join(" "))
        } else {
            let tok = &tokens[cursor];
            cursor += 1;
            parse_token_for_option(opt, &tok.text)?
        };
        out.push(json!({
            "name": opt.name,
            "type": opt.kind as u8,
            "value": val,
        }));
    }
    Ok(out)
}

fn parse_token_for_option(opt: &SlashOptionSpec, raw: &str) -> Result<Value, CommandParseError> {
    if !opt.choices.is_empty() {
        for choice in &opt.choices {
            if choice.name.eq_ignore_ascii_case(raw) {
                return Ok(choice.value.clone());
            }
            if let Some(s) = choice.value.as_str()
                && s.eq_ignore_ascii_case(raw)
            {
                return Ok(choice.value.clone());
            }
            if let Some(n) = choice.value.as_i64()
                && raw.parse::<i64>().ok() == Some(n)
            {
                return Ok(choice.value.clone());
            }
        }
        return Err(CommandParseError::InvalidChoice(raw.to_owned()));
    }

    match opt.kind {
        SlashOptionType::String => Ok(Value::String(raw.to_owned())),
        SlashOptionType::Integer => {
            raw.parse::<i64>()
                .map(|n| json!(n))
                .map_err(|_| CommandParseError::InvalidOption {
                    name: opt.name.clone(),
                    reason: format!("expected integer, got `{raw}`"),
                })
        }
        SlashOptionType::Number => raw
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| json!(n))
            .ok_or_else(|| CommandParseError::InvalidOption {
                name: opt.name.clone(),
                reason: format!("expected number, got `{raw}`"),
            }),
        SlashOptionType::Boolean => {
            parse_bool_token(raw)
                .map(Value::Bool)
                .ok_or_else(|| CommandParseError::InvalidOption {
                    name: opt.name.clone(),
                    reason: format!("expected boolean (`true`/`false`), got `{raw}`"),
                })
        }
        SlashOptionType::User => parse_mention_snowflake(raw, MentionKind::User)
            .map(|sf| Value::String(sf.to_string()))
            .ok_or_else(|| CommandParseError::InvalidOption {
                name: opt.name.clone(),
                reason: format!("expected user mention or ID, got `{raw}`"),
            }),
        SlashOptionType::Channel => parse_mention_snowflake(raw, MentionKind::Channel)
            .map(|sf| Value::String(sf.to_string()))
            .ok_or_else(|| CommandParseError::InvalidOption {
                name: opt.name.clone(),
                reason: format!("expected channel mention or ID, got `{raw}`"),
            }),
        SlashOptionType::Role => parse_mention_snowflake(raw, MentionKind::Role)
            .map(|sf| Value::String(sf.to_string()))
            .ok_or_else(|| CommandParseError::InvalidOption {
                name: opt.name.clone(),
                reason: format!("expected role mention or ID, got `{raw}`"),
            }),
        SlashOptionType::Mentionable | SlashOptionType::Attachment => {
            parse_mention_snowflake(raw, MentionKind::Any)
                .map(|sf| Value::String(sf.to_string()))
                .ok_or_else(|| CommandParseError::InvalidOption {
                    name: opt.name.clone(),
                    reason: format!("expected mention or Snowflake ID, got `{raw}`"),
                })
        }
        SlashOptionType::SubCommand | SlashOptionType::SubCommandGroup => {
            Err(CommandParseError::InvalidOption {
                name: opt.name.clone(),
                reason: String::from("unexpected nested subcommand option"),
            })
        }
    }
}

#[derive(Clone, Copy)]
enum MentionKind {
    User,
    Channel,
    Role,
    Any,
}

fn parse_mention_snowflake(raw: &str, kind: MentionKind) -> Option<Snowflake> {
    let inner = match kind {
        MentionKind::User => raw
            .strip_prefix("<@!")
            .or_else(|| raw.strip_prefix("<@"))
            .and_then(|s| s.strip_suffix('>'))
            .unwrap_or(raw),
        MentionKind::Channel => raw
            .strip_prefix("<#")
            .and_then(|s| s.strip_suffix('>'))
            .unwrap_or(raw),
        MentionKind::Role => raw
            .strip_prefix("<@&")
            .and_then(|s| s.strip_suffix('>'))
            .unwrap_or(raw),
        MentionKind::Any => raw
            .strip_prefix("<@!")
            .or_else(|| raw.strip_prefix("<@&"))
            .or_else(|| raw.strip_prefix("<@"))
            .or_else(|| raw.strip_prefix("<#"))
            .and_then(|s| s.strip_suffix('>'))
            .unwrap_or(raw),
    };
    inner.parse::<Snowflake>().ok()
}

fn parse_bool_token(raw: &str) -> Option<bool> {
    if raw.eq_ignore_ascii_case("true")
        || raw.eq_ignore_ascii_case("yes")
        || raw.eq_ignore_ascii_case("on")
        || raw == "1"
    {
        Some(true)
    } else if raw.eq_ignore_ascii_case("false")
        || raw.eq_ignore_ascii_case("no")
        || raw.eq_ignore_ascii_case("off")
        || raw == "0"
    {
        Some(false)
    } else {
        None
    }
}

fn parse_sf(val: Option<&Value>) -> Option<Snowflake> {
    let v = val?;
    if let Some(s) = v.as_str() {
        return s.parse::<Snowflake>().ok();
    }
    v.as_u64().map(Snowflake::new)
}

fn parse_u64(val: Option<&Value>) -> Option<u64> {
    let v = val?;
    if let Some(s) = v.as_str() {
        return s.parse::<u64>().ok();
    }
    v.as_u64()
}

/// Format a concise usage hint for a parsed command error on prefix invocations.
#[must_use]
pub fn format_command_usage(prefix: &str, specs: &[SlashCommandSpec], name: &str) -> String {
    let Some(spec) = specs
        .iter()
        .find(|s| s.kind == CommandKind::ChatInput && s.name.eq_ignore_ascii_case(name))
    else {
        return format!("Usage: `{prefix}{name}`");
    };
    let mut parts = vec![format!("{prefix}{}", spec.name)];
    for opt in &spec.options {
        if matches!(
            opt.kind,
            SlashOptionType::SubCommand | SlashOptionType::SubCommandGroup
        ) {
            parts.push(format!("<{}>", opt.name));
            break;
        }
        if opt.required {
            parts.push(format!("<{}>", opt.name));
        } else {
            parts.push(format!("[{}]", opt.name));
        }
    }
    format!("Usage: `{}`", parts.join(" "))
}
