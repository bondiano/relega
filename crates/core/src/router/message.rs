//! Telegram update matchers and predicates.
//!
//! Only a successful match clones or owns its payload. Built-in matchers declare exact
//! [`UpdateKind`] requirements for static `allowed_updates` inference.
//! Zero-argument matchers and predicates (`text`, `photo`, `album`, `private`, ...) are
//! exported as zero-arg `pub fn()` constructors that also implement `Matcher` / `Predicate`
//! directly, so both `.on(text, ...)` and `.on(text(), ...)` work without shadowing local
//! variables like `let text = ...`.

use alloc::borrow::ToOwned;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;
use core::ops::{BitAnd, BitOr, BitOrAssign, Deref, Not};
use core::str::FromStr;

#[cfg(feature = "regex")]
use regex::{Error as RegexError, Regex};
#[cfg(feature = "std")]
use relega_telegram_types::model::BotFullInfo;
use relega_telegram_types::model::{
    Animation, Audio, BotSubscriptionUpdated, BusinessConnection, BusinessMessagesDeleted,
    CallbackQuery, Chat, ChatBoostRemoved, ChatBoostUpdated, ChatJoinRequest, ChatMember,
    ChatMemberUpdated, ChosenInlineResult, Contact, Dice, Document, InlineQuery, Location,
    ManagedBotUpdated, MaybeInaccessibleMessage, Message, MessageEntity, MessageGenerationStopped,
    MessageReactionCountUpdated, MessageReactionUpdated, PaidMediaPurchased, Poll, PollAnswer,
    PreCheckoutQuery, SharedWidgetQuery, ShippingQuery, Sticker, SuccessfulPayment, Update, Venue,
    Video, VideoNote, Voice, WebAppData, WidgetQuery,
};
use relega_telegram_types::update_info::{UpdateEvent, UpdateKind};

#[cfg(feature = "std")]
use crate::album::IncomingAlbum;
pub use crate::command::CommandArgsError;
use crate::command::{BotCommands, parse_command_arg};
use crate::deep_link::extract_start_payload;
use crate::keyboard::{CallbackCodec, CallbackData};
use crate::metadata::{CommandSpec, PluginMeta};
use crate::reactions::ReactionDiff;
use crate::router::{
    AndPredicate, GuardedMatcher, MatchContext, Matcher, MatcherExt, NotPredicate, OrMatcher,
    OrPredicate, Predicate, and, not, or,
};
use crate::update::{Initiator, UpdateView, parse_command};

macro_rules! impl_matcher_ops {
    ($($ty:ident $(<$($gen:ident),+>)?),* $(,)?) => {
        $(
            impl<$($($gen,)+)? Rhs> BitAnd<Rhs> for $ty $(<$($gen),+>)?
            where
                Self: Matcher<Update>,
                Rhs: Predicate<Update>,
            {
                type Output = GuardedMatcher<Self, Rhs>;

                fn bitand(self, rhs: Rhs) -> Self::Output {
                    self.when(rhs)
                }
            }

            impl<$($($gen,)+)? Rhs> BitOr<Rhs> for $ty $(<$($gen),+>)?
            where
                Self: Matcher<Update>,
                Rhs: Matcher<Update, Output = <Self as Matcher<Update>>::Output>,
            {
                type Output = OrMatcher<Self, Rhs>;

                fn bitor(self, rhs: Rhs) -> Self::Output {
                    self.or_else_match(rhs)
                }
            }
        )*
    };
}

macro_rules! impl_predicate_ops {
    ($($ty:ident),* $(,)?) => {
        $(
            impl<Rhs> BitAnd<Rhs> for $ty
            where
                Rhs: Predicate<Update>,
            {
                type Output = AndPredicate<Self, Rhs, Update>;

                fn bitand(self, rhs: Rhs) -> Self::Output {
                    and(self, rhs)
                }
            }

            impl<Rhs> BitOr<Rhs> for $ty
            where
                Rhs: Predicate<Update>,
            {
                type Output = OrPredicate<Self, Rhs, Update>;

                fn bitor(self, rhs: Rhs) -> Self::Output {
                    or(self, rhs)
                }
            }

            impl Not for $ty {
                type Output = NotPredicate<Self, Update>;

                fn not(self) -> Self::Output {
                    not(self)
                }
            }
        )*
    };
}

// ---------------------------------------------------------------------------
// Core payload types
// ---------------------------------------------------------------------------

/// A leading Telegram command matched by name and optional bot address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// Everything after the command, with the separating whitespace removed.
    pub args: String,
}

/// A text message without a leading command entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text(pub String);

/// A media caption and its caption entities, separate from message text.
#[derive(Debug, Clone, PartialEq)]
pub struct Caption {
    /// Raw UTF-8 caption text.
    pub text: String,
    /// Entities belonging to this caption.
    pub entities: Vec<MessageEntity>,
}

/// The last size supplied in a Telegram photo message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Photo {
    /// Telegram file identifier for downloading or reusing this photo.
    pub file_id: String,
}

/// A validated deep-link payload extracted from `/start` or `/start@bot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeepLinkStart(pub String);

/// A matched callback query carrying both the raw [`CallbackQuery`] and its decoded typed payload.
#[derive(Debug, Clone, PartialEq)]
pub struct Callback<T> {
    /// Original Telegram callback query (`id`, `from`, `message`, `inline_message_id`, `data`).
    pub query: CallbackQuery,
    /// Decoded application payload.
    pub data: T,
}

impl<T> Deref for Callback<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

/// Result of a regex text match (requires `feature = "regex"`).
#[cfg(feature = "regex")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegexMatch {
    /// Full matched message text.
    pub text: String,
    /// Capture groups (`captures[0]` is the full regex match).
    pub captures: Vec<Option<String>>,
}

// ---------------------------------------------------------------------------
// Internal message helpers
// ---------------------------------------------------------------------------

fn message_of(update: &Update) -> Option<&Message> {
    update.message.as_deref()
}

fn has_command_entity(message: &Message) -> bool {
    message.entities.as_ref().is_some_and(|entities| {
        entities
            .iter()
            .any(|e| e.offset == 0 && e.kind == "bot_command")
    })
}

fn plain_text(message: &Message) -> Option<&str> {
    if has_command_entity(message) {
        return None;
    }
    message.text.as_deref()
}

fn update_chat(update: &Update) -> Option<&Chat> {
    let view = UpdateView::parse(update).ok()?;
    match view.event() {
        UpdateEvent::Message(m)
        | UpdateEvent::EditedMessage(m)
        | UpdateEvent::ChannelPost(m)
        | UpdateEvent::EditedChannelPost(m)
        | UpdateEvent::BusinessMessage(m)
        | UpdateEvent::EditedBusinessMessage(m)
        | UpdateEvent::GuestMessage(m) => Some(&m.chat),
        UpdateEvent::CallbackQuery(q) => match q.message.as_deref() {
            Some(MaybeInaccessibleMessage::Message(m)) => Some(&m.chat),
            Some(MaybeInaccessibleMessage::Inaccessible(m)) => Some(&m.chat),
            _ => None,
        },
        UpdateEvent::MessageReaction(r) => Some(&r.chat),
        UpdateEvent::MessageReactionCount(r) => Some(&r.chat),
        UpdateEvent::MyChatMember(m) | UpdateEvent::ChatMember(m) => Some(&m.chat),
        UpdateEvent::ChatJoinRequest(r) => Some(&r.chat),
        UpdateEvent::ChatBoost(b) => Some(&b.chat),
        UpdateEvent::RemovedChatBoost(b) => Some(&b.chat),
        UpdateEvent::DeletedBusinessMessages(d) => Some(&d.chat),
        UpdateEvent::WidgetQuery(q) => q.chat.as_deref(),
        UpdateEvent::StoppedMessageGeneration(g) => Some(&g.chat),
        _ => None,
    }
}

pub(super) fn matches_scoped_bot(
    parsed_bot: Option<&str>,
    explicit_username: Option<&str>,
    ctx: &MatchContext<'_, Update>,
) -> bool {
    let Some(target) = parsed_bot else {
        return true;
    };
    if let Some(expected) = explicit_username {
        let expected = expected.strip_prefix('@').unwrap_or(expected);
        return !expected.is_empty() && target.eq_ignore_ascii_case(expected);
    }
    #[cfg(feature = "std")]
    if let Some(info) = ctx.scope.get::<BotFullInfo>() {
        if info
            .username
            .as_deref()
            .is_some_and(|u| !u.is_empty() && target.eq_ignore_ascii_case(u))
        {
            return true;
        }
        if info.active_usernames.as_deref().is_some_and(|names| {
            names
                .iter()
                .any(|u| !u.is_empty() && target.eq_ignore_ascii_case(u))
        }) {
            return true;
        }
        return false;
    }
    #[cfg(not(feature = "std"))]
    let _ = ctx;
    false
}

// ---------------------------------------------------------------------------
// Command matchers
// ---------------------------------------------------------------------------

/// Matcher for one or more command names (aliases) with optional `@bot` targeting and description.
#[derive(Debug, Clone)]
pub struct CommandMatcher {
    names: Vec<String>,
    bot_username: Option<String>,
    description: Option<String>,
}

impl CommandMatcher {
    /// Command names (primary followed by aliases, without leading `/`) matched by this matcher.
    #[must_use]
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Attach a menu description collected at assembly time for `setMyCommands`.
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Match this command against a single [`Message`] directly.
    #[must_use]
    pub fn match_message(&self, message: &Message) -> Option<Command> {
        let parsed = parse_command(message)?;
        let name_ok = self.names.iter().any(|name| parsed.matches_name(name));
        let bot_ok = parsed.matches_bot(self.bot_username.as_deref());
        (name_ok && bot_ok).then(|| Command {
            args: parsed.args.to_owned(),
        })
    }
}

impl Matcher<Update> for CommandMatcher {
    type Output = Command;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Command> {
        let parsed = ctx.parsed_command()?;
        let name_ok = self.names.iter().any(|name| parsed.matches_name(name));
        let bot_ok = matches_scoped_bot(parsed.bot_username, self.bot_username.as_deref(), ctx);
        (name_ok && bot_ok).then(|| Command {
            args: parsed.args.to_owned(),
        })
    }

    fn label(&self) -> Option<String> {
        self.names.first().cloned()
    }

    fn metadata(&self) -> PluginMeta {
        let mut meta = PluginMeta::for_kind(UpdateKind::Message);
        if let Some(desc) = &self.description
            && let Some(primary) = self.names.first()
        {
            meta = meta.with_command(CommandSpec::from_raw(primary, desc));
        }
        meta
    }
}

/// Match a bare command such as `/media`. The leading slash in `name` is optional.
#[must_use]
pub fn command(name: &str) -> CommandMatcher {
    CommandMatcher {
        names: vec![name.strip_prefix('/').unwrap_or(name).to_owned()],
        bot_username: None,
        description: None,
    }
}

/// Match `/name` and `/name@username` ignoring ASCII case.
#[must_use]
pub fn command_for(name: &str, username: &str) -> CommandMatcher {
    CommandMatcher {
        names: vec![name.strip_prefix('/').unwrap_or(name).to_owned()],
        bot_username: Some(username.strip_prefix('@').unwrap_or(username).to_owned()),
        description: None,
    }
}

/// Match any of the supplied command aliases (for example `["help", "h"]`).
#[must_use]
pub fn commands<'a>(aliases: impl IntoIterator<Item = &'a str>) -> CommandMatcher {
    CommandMatcher {
        names: aliases
            .into_iter()
            .map(|name| name.strip_prefix('/').unwrap_or(name).to_owned())
            .collect(),
        bot_username: None,
        description: None,
    }
}

/// Match any of the supplied command aliases addressed optionally to `@username`.
#[must_use]
pub fn commands_for<'a>(
    aliases: impl IntoIterator<Item = &'a str>,
    username: &str,
) -> CommandMatcher {
    CommandMatcher {
        names: aliases
            .into_iter()
            .map(|name| name.strip_prefix('/').unwrap_or(name).to_owned())
            .collect(),
        bot_username: Some(username.strip_prefix('@').unwrap_or(username).to_owned()),
        description: None,
    }
}

/// Typed `FromStr` command argument matcher.
///
/// Produces `None` when the command does not match or targets another bot (`/limit@other_bot 5`).
/// Produces `Some(Ok(T))` for a single valid argument, and `Some(Err(CommandArgsError))` for
/// missing, invalid, or extra arguments.
#[derive(Debug, Clone)]
pub struct CommandArgsMatcher<T> {
    name: String,
    bot_username: Option<String>,
    description: Option<String>,
    _ty: PhantomData<fn() -> T>,
}

impl<T> CommandArgsMatcher<T> {
    /// Attach a menu description collected at assembly time for `setMyCommands`.
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

impl<T> Matcher<Update> for CommandArgsMatcher<T>
where
    T: FromStr + Send + 'static,
    T::Err: ToString,
{
    type Output = Result<T, CommandArgsError>;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Self::Output> {
        let parsed = ctx.parsed_command()?;
        if !parsed.matches_name(&self.name)
            || !matches_scoped_bot(parsed.bot_username, self.bot_username.as_deref(), ctx)
        {
            return None;
        }
        Some(parse_command_arg::<T>(&self.name, parsed.args))
    }

    fn label(&self) -> Option<String> {
        Some(self.name.clone())
    }

    fn metadata(&self) -> PluginMeta {
        let mut meta = PluginMeta::for_kind(UpdateKind::Message);
        if let Some(desc) = &self.description {
            meta = meta.with_command(CommandSpec::from_raw(&self.name, desc));
        }
        meta
    }
}

/// Match `/name <arg>` and parse `<arg>` with `FromStr`.
#[must_use]
pub fn command_args<T: FromStr + Send + 'static>(name: &str) -> CommandArgsMatcher<T>
where
    T::Err: ToString,
{
    CommandArgsMatcher {
        name: name.strip_prefix('/').unwrap_or(name).to_owned(),
        bot_username: None,
        description: None,
        _ty: PhantomData,
    }
}

/// Match `/name <arg>` or `/name@username <arg>` and parse `<arg>` with `FromStr`.
#[must_use]
pub fn command_args_for<T: FromStr + Send + 'static>(
    name: &str,
    username: &str,
) -> CommandArgsMatcher<T>
where
    T::Err: ToString,
{
    CommandArgsMatcher {
        name: name.strip_prefix('/').unwrap_or(name).to_owned(),
        bot_username: Some(username.strip_prefix('@').unwrap_or(username).to_owned()),
        description: None,
        _ty: PhantomData,
    }
}

/// Statically typed matcher dispatching any command in a [`BotCommands`] enum.
///
/// Produces `None` when the update is not a command, does not match any variant of `C`,
/// or targets a different `@bot`. Produces `Some(Ok(C))` for valid commands and
/// `Some(Err(CommandArgsError))` when a known command has invalid arguments, pairing
/// directly with [`crate::router::Router::on_result`].
///
/// Automatically exports [`BotCommands::command_specs`] into [`PluginMeta`] for startup
/// `setMyCommands` discovery and narrows `allowed_updates` to [`UpdateKind::Message`].
#[derive(Debug, Clone)]
pub struct BotCommandsMatcher<C> {
    bot_username: Option<String>,
    _cmd: PhantomData<fn() -> C>,
}

impl<C: BotCommands> Matcher<Update> for BotCommandsMatcher<C> {
    type Output = Result<C, CommandArgsError>;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Self::Output> {
        let parsed = ctx.parsed_command()?;
        if !matches_scoped_bot(parsed.bot_username, self.bot_username.as_deref(), ctx) {
            return None;
        }
        C::parse_command(parsed.name, parsed.args)
    }

    fn label(&self) -> Option<String> {
        Some("bot_commands".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        let mut meta = PluginMeta::for_kind(UpdateKind::Message);
        for spec in C::command_specs() {
            meta = meta.with_command(spec);
        }
        meta
    }
}

/// Match any slash command defined by `C: BotCommands`.
#[must_use]
pub const fn bot_commands<C: BotCommands>() -> BotCommandsMatcher<C> {
    BotCommandsMatcher {
        bot_username: None,
        _cmd: PhantomData,
    }
}

/// Match any slash command defined by `C: BotCommands`, also accepting `/cmd@username`.
#[must_use]
pub fn bot_commands_for<C: BotCommands>(username: impl AsRef<str>) -> BotCommandsMatcher<C> {
    let raw = username.as_ref();
    BotCommandsMatcher {
        bot_username: Some(raw.strip_prefix('@').unwrap_or(raw).to_owned()),
        _cmd: PhantomData,
    }
}

/// Matcher extracting a validated `/start <payload>` deep link.
#[derive(Debug, Clone)]
pub struct DeepLinkStartMatcher {
    bot_username: Option<String>,
    description: Option<String>,
}

impl DeepLinkStartMatcher {
    /// Attach a menu description for `/start`.
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

impl Matcher<Update> for DeepLinkStartMatcher {
    type Output = DeepLinkStart;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<DeepLinkStart> {
        let message = message_of(ctx.message)?;
        let parsed = ctx.parsed_command()?;
        if !matches_scoped_bot(parsed.bot_username, self.bot_username.as_deref(), ctx) {
            return None;
        }
        let payload = extract_start_payload(message, parsed.bot_username)?;
        Some(DeepLinkStart(payload.to_owned()))
    }

    fn label(&self) -> Option<String> {
        Some("deep_link:start".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        let mut meta = PluginMeta::for_kind(UpdateKind::Message);
        if let Some(desc) = &self.description {
            meta = meta.with_command(CommandSpec::from_raw("start", desc));
        }
        meta
    }
}

/// Match `/start <payload>` carrying a validated deep-link payload.
#[must_use]
pub const fn deep_link_start() -> DeepLinkStartMatcher {
    DeepLinkStartMatcher {
        bot_username: None,
        description: None,
    }
}

/// Match `/start <payload>` or `/start@username <payload>` carrying a validated deep-link payload.
#[must_use]
pub fn deep_link_start_for(username: &str) -> DeepLinkStartMatcher {
    DeepLinkStartMatcher {
        bot_username: Some(username.strip_prefix('@').unwrap_or(username).to_owned()),
        description: None,
    }
}

// ---------------------------------------------------------------------------
// Text, caption, regex, and custom `&Message` matchers
// ---------------------------------------------------------------------------

/// Matcher for plain text messages without a leading `bot_command` entity.
#[derive(Debug, Clone, Copy, Default)]
pub struct TextMatcher;

impl TextMatcher {
    /// Match plain text directly against a [`Message`].
    #[must_use]
    pub fn match_message(self, message: &Message) -> Option<Text> {
        plain_text(message).map(|value| Text(value.to_owned()))
    }
}

impl Matcher<Update> for TextMatcher {
    type Output = Text;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Text> {
        self.match_message(message_of(ctx.message)?)
    }

    fn label(&self) -> Option<String> {
        Some("text".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::Message)
    }
}

/// Match text without a leading command, preserving all original whitespace.
pub const fn text() -> TextMatcher {
    TextMatcher
}

/// Case-sensitive exact plain-text matcher.
#[derive(Debug, Clone)]
pub struct ExactMatcher(String);

impl ExactMatcher {
    /// Match directly against a [`Message`].
    #[must_use]
    pub fn match_message(&self, message: &Message) -> Option<Text> {
        (plain_text(message)? == self.0).then(|| Text(self.0.clone()))
    }
}

impl Matcher<Update> for ExactMatcher {
    type Output = Text;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Text> {
        self.match_message(message_of(ctx.message)?)
    }

    fn label(&self) -> Option<String> {
        Some(self.0.clone())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::Message)
    }
}

/// Match a case-sensitive literal without a leading command entity.
#[must_use]
pub fn exact(value: &str) -> ExactMatcher {
    ExactMatcher(value.to_owned())
}

/// Plain-text prefix matcher.
#[derive(Debug, Clone)]
pub struct PrefixMatcher(String);

impl Matcher<Update> for PrefixMatcher {
    type Output = Text;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Text> {
        let body = plain_text(message_of(ctx.message)?)?;
        body.starts_with(&self.0).then(|| Text(body.to_owned()))
    }

    fn label(&self) -> Option<String> {
        Some("prefix".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::Message)
    }
}

/// Match plain text starting with `value`.
#[must_use]
pub fn prefix(value: &str) -> PrefixMatcher {
    PrefixMatcher(value.to_owned())
}

/// Plain-text suffix matcher.
#[derive(Debug, Clone)]
pub struct SuffixMatcher(String);

impl Matcher<Update> for SuffixMatcher {
    type Output = Text;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Text> {
        let body = plain_text(message_of(ctx.message)?)?;
        body.ends_with(&self.0).then(|| Text(body.to_owned()))
    }

    fn label(&self) -> Option<String> {
        Some("suffix".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::Message)
    }
}

/// Match plain text ending with `value`.
#[must_use]
pub fn suffix(value: &str) -> SuffixMatcher {
    SuffixMatcher(value.to_owned())
}

/// Plain-text substring matcher.
#[derive(Debug, Clone)]
pub struct SubstringMatcher(String);

impl Matcher<Update> for SubstringMatcher {
    type Output = Text;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Text> {
        let body = plain_text(message_of(ctx.message)?)?;
        body.contains(&self.0).then(|| Text(body.to_owned()))
    }

    fn label(&self) -> Option<String> {
        Some("substring".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::Message)
    }
}

/// Match plain text containing `value`.
#[must_use]
pub fn substring(value: &str) -> SubstringMatcher {
    SubstringMatcher(value.to_owned())
}

/// Compiled regular-expression matcher over plain text (requires `feature = "regex"`).
#[cfg(feature = "regex")]
#[derive(Debug, Clone)]
pub struct RegexMatcher {
    regex: Regex,
}

#[cfg(feature = "regex")]
impl RegexMatcher {
    /// Compile a regular expression pattern.
    pub fn try_new(pattern: &str) -> Result<Self, RegexError> {
        Ok(Self {
            regex: Regex::new(pattern)?,
        })
    }

    /// Wrap an already-compiled [`Regex`].
    #[must_use]
    pub const fn from_regex(regex: Regex) -> Self {
        Self { regex }
    }
}

#[cfg(feature = "regex")]
impl Matcher<Update> for RegexMatcher {
    type Output = RegexMatch;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<RegexMatch> {
        let body = plain_text(message_of(ctx.message)?)?;
        let caps = self.regex.captures(body)?;
        let captures = caps
            .iter()
            .map(|cap| cap.map(|m| m.as_str().to_owned()))
            .collect();
        Some(RegexMatch {
            text: body.to_owned(),
            captures,
        })
    }

    fn label(&self) -> Option<String> {
        Some("regex".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::Message)
    }
}

/// Compile a regular expression matcher over plain message text.
#[cfg(feature = "regex")]
pub fn regex(pattern: &str) -> Result<RegexMatcher, RegexError> {
    RegexMatcher::try_new(pattern)
}

/// Matcher for media captions and caption entities, separate from message text.
#[derive(Debug, Clone, Copy, Default)]
pub struct CaptionMatcher;

impl CaptionMatcher {
    /// Match a media caption and its caption entities against a single [`Message`] directly.
    #[must_use]
    pub fn match_message(self, message: &Message) -> Option<Caption> {
        let body = message.caption.as_deref()?;
        Some(Caption {
            text: body.to_owned(),
            entities: message.caption_entities.clone().unwrap_or_default(),
        })
    }
}

impl Matcher<Update> for CaptionMatcher {
    type Output = Caption;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Caption> {
        self.match_message(message_of(ctx.message)?)
    }

    fn label(&self) -> Option<String> {
        Some("caption".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::Message)
    }
}

/// Match a media caption together with its caption entities, never falling back to `text`.
pub const fn caption() -> CaptionMatcher {
    CaptionMatcher
}

/// Custom closure matcher inspecting `&Message`.
///
/// Marks `UpdateInterest::Opaque` by default because opaque custom matchers
/// disable automatic `allowed_updates` narrowing. Call [`Self::narrow_to_message`]
/// if you explicitly want to opt back into `UpdateKind::Message` narrowing.
#[derive(Debug, Clone, Copy)]
pub struct MessageFnMatcher<F> {
    extract: F,
    narrow: bool,
}

impl<F> MessageFnMatcher<F> {
    /// Explicitly opt this `&Message` matcher into narrowing to `UpdateKind::Message`.
    #[must_use]
    pub const fn narrow_to_message(mut self) -> Self {
        self.narrow = true;
        self
    }
}

impl<I: Send, F: Fn(&Message) -> Option<I> + Send + Sync> Matcher<Update> for MessageFnMatcher<F> {
    type Output = I;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<I> {
        (self.extract)(message_of(ctx.message)?)
    }

    fn label(&self) -> Option<String> {
        Some("custom_message".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        if self.narrow {
            PluginMeta::for_kind(UpdateKind::Message)
        } else {
            PluginMeta::opaque()
        }
    }
}

/// Ergonomic adapter wrapping a custom closure `|msg: &Message| -> Option<I>`.
///
/// Marks `UpdateInterest::Opaque` by default; call [`MessageFnMatcher::narrow_to_message`]
/// to opt back into `UpdateKind::Message` narrowing.
pub const fn on_message<I: Send, F: Fn(&Message) -> Option<I> + Send + Sync>(
    extract: F,
) -> MessageFnMatcher<F> {
    MessageFnMatcher {
        extract,
        narrow: false,
    }
}

// ---------------------------------------------------------------------------
// Media, WebAppData, SuccessfulPayment, and Assembled Album matchers
// ---------------------------------------------------------------------------

/// Matcher extracting the largest photo size from a message.
#[derive(Debug, Clone, Copy, Default)]
pub struct PhotoMatcher;

impl PhotoMatcher {
    /// Match directly against a [`Message`].
    #[must_use]
    pub fn match_message(self, message: &Message) -> Option<Photo> {
        Some(Photo {
            file_id: message.photo.as_ref()?.last()?.file_id.clone(),
        })
    }
}

impl Matcher<Update> for PhotoMatcher {
    type Output = Photo;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Photo> {
        self.match_message(message_of(ctx.message)?)
    }

    fn label(&self) -> Option<String> {
        Some("photo".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::Message)
    }
}

/// Match a photo with at least one size. Only the final file identifier is cloned.
pub const fn photo() -> PhotoMatcher {
    PhotoMatcher
}

macro_rules! message_field_matcher {
    (boxed, $struct_name:ident, $fn_name:ident, $field:ident, $out:ty, $label:literal, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, Copy, Default)]
        pub struct $struct_name;

        impl Matcher<Update> for $struct_name {
            type Output = $out;

            fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<$out> {
                message_of(ctx.message)?.$field.as_deref().cloned()
            }

            fn label(&self) -> Option<String> {
                Some($label.to_owned())
            }

            fn metadata(&self) -> PluginMeta {
                PluginMeta::for_kind(UpdateKind::Message)
            }
        }

        impl_matcher_ops!($struct_name);

        #[doc = $doc]
        pub const fn $fn_name() -> $struct_name {
            $struct_name
        }
    };
    (direct, $struct_name:ident, $fn_name:ident, $field:ident, $out:ty, $label:literal, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, Copy, Default)]
        pub struct $struct_name;

        impl Matcher<Update> for $struct_name {
            type Output = $out;

            fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<$out> {
                message_of(ctx.message)?.$field.clone()
            }

            fn label(&self) -> Option<String> {
                Some($label.to_owned())
            }

            fn metadata(&self) -> PluginMeta {
                PluginMeta::for_kind(UpdateKind::Message)
            }
        }

        impl_matcher_ops!($struct_name);

        #[doc = $doc]
        pub const fn $fn_name() -> $struct_name {
            $struct_name
        }
    };
}

message_field_matcher!(
    boxed,
    VideoMatcher,
    video,
    video,
    Video,
    "video",
    "Match a video message."
);
message_field_matcher!(
    boxed,
    AudioMatcher,
    audio,
    audio,
    Audio,
    "audio",
    "Match an audio message."
);
message_field_matcher!(
    boxed,
    VoiceMatcher,
    voice,
    voice,
    Voice,
    "voice",
    "Match a voice note message."
);
message_field_matcher!(
    boxed,
    DocumentMatcher,
    document,
    document,
    Document,
    "document",
    "Match a document message."
);
message_field_matcher!(
    boxed,
    AnimationMatcher,
    animation,
    animation,
    Animation,
    "animation",
    "Match an animation (GIF) message."
);
message_field_matcher!(
    boxed,
    StickerMatcher,
    sticker,
    sticker,
    Sticker,
    "sticker",
    "Match a sticker message."
);
message_field_matcher!(
    boxed,
    VideoNoteMatcher,
    video_note,
    video_note,
    VideoNote,
    "video_note",
    "Match a video note message."
);
message_field_matcher!(
    boxed,
    ContactMatcher,
    contact,
    contact,
    Contact,
    "contact",
    "Match a contact message."
);
message_field_matcher!(
    boxed,
    LocationMatcher,
    location,
    location,
    Location,
    "location",
    "Match a location message."
);
message_field_matcher!(
    boxed,
    VenueMatcher,
    venue,
    venue,
    Venue,
    "venue",
    "Match a venue message."
);
message_field_matcher!(
    boxed,
    DiceMatcher,
    dice,
    dice,
    Dice,
    "dice",
    "Match a dice message."
);
message_field_matcher!(
    boxed,
    PollMessageMatcher,
    poll_message,
    poll,
    Poll,
    "poll_message",
    "Match a message carrying a poll."
);
message_field_matcher!(
    boxed,
    WebAppDataMatcher,
    web_app_data,
    web_app_data,
    WebAppData,
    "web_app_data",
    "Match `message.web_app_data` sent by a Telegram Mini App."
);
message_field_matcher!(
    boxed,
    SuccessfulPaymentMatcher,
    successful_payment,
    successful_payment,
    SuccessfulPayment,
    "successful_payment",
    "Match `message.successful_payment` receipts."
);

/// Matcher extracting an assembled [`IncomingAlbum`] attached to [`crate::scope::TurnScope`].
#[cfg(feature = "std")]
#[derive(Debug, Clone, Copy, Default)]
pub struct AlbumMatcher;

#[cfg(feature = "std")]
impl Matcher<Update> for AlbumMatcher {
    type Output = IncomingAlbum;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<IncomingAlbum> {
        ctx.scope.get::<IncomingAlbum>()
    }

    fn label(&self) -> Option<String> {
        Some("album".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::Message)
    }
}

/// Match an assembled incoming media group stored in [`crate::scope::TurnScope`].
#[cfg(feature = "std")]
pub const fn album() -> AlbumMatcher {
    AlbumMatcher
}

// ---------------------------------------------------------------------------
// Callback query matchers
// ---------------------------------------------------------------------------

/// Matcher for any `callback_query` update.
#[derive(Debug, Clone, Copy, Default)]
pub struct CallbackQueryMatcher;

impl Matcher<Update> for CallbackQueryMatcher {
    type Output = CallbackQuery;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<CallbackQuery> {
        ctx.message.callback_query.as_deref().cloned()
    }

    fn label(&self) -> Option<String> {
        Some("callback_query".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::CallbackQuery)
    }

    fn is_catch_all(&self) -> bool {
        true
    }
}

/// Match any incoming `callback_query`.
pub const fn callback_query() -> CallbackQueryMatcher {
    CallbackQueryMatcher
}

/// Matcher for `callback_query.data` starting with a given prefix.
#[derive(Debug, Clone)]
pub struct CallbackPrefixMatcher(String);

impl Matcher<Update> for CallbackPrefixMatcher {
    type Output = CallbackQuery;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<CallbackQuery> {
        let query = ctx.message.callback_query.as_deref()?;
        let data = query.data.as_deref()?;
        data.starts_with(&self.0).then(|| query.clone())
    }

    fn label(&self) -> Option<String> {
        Some(self.0.clone())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::CallbackQuery)
    }

    fn is_catch_all(&self) -> bool {
        true
    }
}

/// Match callback queries whose `data` starts with `prefix`.
#[must_use]
pub fn callback_prefix(prefix: &str) -> CallbackPrefixMatcher {
    CallbackPrefixMatcher(prefix.to_owned())
}

/// Typed callback matcher decoding `callback_query.data` with a function `Fn(&str) -> Option<T>`.
#[derive(Debug, Clone, Copy)]
pub struct CallbackDecodeMatcher<F, T> {
    decode: F,
    _ty: PhantomData<fn() -> T>,
}

impl<T: Send, F: Fn(&str) -> Option<T> + Send + Sync> Matcher<Update>
    for CallbackDecodeMatcher<F, T>
{
    type Output = Callback<T>;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Callback<T>> {
        let query = ctx.message.callback_query.as_deref()?;
        let raw = query.data.as_deref()?;
        let data = (self.decode)(raw)?;
        Some(Callback {
            query: query.clone(),
            data,
        })
    }

    fn label(&self) -> Option<String> {
        Some("callback".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::CallbackQuery)
    }

    fn is_catch_all(&self) -> bool {
        true
    }
}

/// Match and decode a callback query using `decode(&str) -> Option<T>`.
pub const fn callback<T: Send, F: Fn(&str) -> Option<T> + Send + Sync>(
    decode: F,
) -> CallbackDecodeMatcher<F, T> {
    CallbackDecodeMatcher {
        decode,
        _ty: PhantomData,
    }
}

/// Typed callback matcher backed by a [`CallbackCodec<T>`].
#[derive(Clone)]
pub struct CallbackCodecMatcher<T> {
    codec: CallbackCodec<T>,
}

impl<T: Send + Sync + 'static> Matcher<Update> for CallbackCodecMatcher<T> {
    type Output = Callback<T>;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Callback<T>> {
        let query = ctx.message.callback_query.as_deref()?;
        let raw = query.data.as_deref()?;
        let data = self.codec.unpack(raw).ok()?;
        Some(Callback {
            query: query.clone(),
            data,
        })
    }

    fn label(&self) -> Option<String> {
        Some(self.codec.prefix())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::CallbackQuery)
    }

    fn is_catch_all(&self) -> bool {
        true
    }
}

/// Match and decode a callback query using a validated [`CallbackCodec<T>`].
#[must_use]
pub const fn callback_codec<T: Send + Sync + 'static>(
    codec: CallbackCodec<T>,
) -> CallbackCodecMatcher<T> {
    CallbackCodecMatcher { codec }
}

/// Typed callback matcher decoding `callback_query.data` via [`CallbackData`].
///
/// Foreign prefixes return `None` so subsequent routes can inspect the callback.
pub struct CallbackDataMatcher<T>(PhantomData<fn() -> T>);

impl<T> fmt::Debug for CallbackDataMatcher<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallbackDataMatcher").finish()
    }
}

impl<T> Clone for CallbackDataMatcher<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for CallbackDataMatcher<T> {}

impl<T> Default for CallbackDataMatcher<T> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

impl<T: CallbackData> Matcher<Update> for CallbackDataMatcher<T> {
    type Output = Callback<T>;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Callback<T>> {
        let query = ctx.message.callback_query.as_deref()?;
        let raw = query.data.as_deref()?;
        let data = T::unpack(raw).ok().flatten()?;
        Some(Callback {
            query: query.clone(),
            data,
        })
    }

    fn label(&self) -> Option<String> {
        Some(format!("{}{}", T::PREFIX, T::SEPARATOR))
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::CallbackQuery)
    }

    fn is_catch_all(&self) -> bool {
        true
    }
}

/// Match and decode a callback query using a [`CallbackData`] type (for example `#[derive(CallbackData)]`).
#[must_use]
pub const fn callback_data<T: CallbackData>() -> CallbackDataMatcher<T> {
    CallbackDataMatcher(PhantomData)
}

// ---------------------------------------------------------------------------
// All 29 Telegram Update family matchers
// ---------------------------------------------------------------------------

macro_rules! update_field_matcher {
    ($struct_name:ident, $fn_name:ident, $field:ident, $kind:ident, $out:ty, $label:literal, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, Copy, Default)]
        pub struct $struct_name;

        impl Matcher<Update> for $struct_name {
            type Output = $out;

            fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<$out> {
                ctx.message.$field.as_deref().cloned()
            }

            fn label(&self) -> Option<String> {
                Some($label.to_owned())
            }

            fn metadata(&self) -> PluginMeta {
                PluginMeta::for_kind(UpdateKind::$kind)
            }
        }

        impl_matcher_ops!($struct_name);

        #[doc = $doc]
        pub const fn $fn_name() -> $struct_name {
            $struct_name
        }
    };
}

update_field_matcher!(
    EditedMessageMatcher,
    edited_message,
    edited_message,
    EditedMessage,
    Message,
    "edited_message",
    "Match an `edited_message` update."
);
update_field_matcher!(
    ChannelPostMatcher,
    channel_post,
    channel_post,
    ChannelPost,
    Message,
    "channel_post",
    "Match a `channel_post` update."
);
update_field_matcher!(
    EditedChannelPostMatcher,
    edited_channel_post,
    edited_channel_post,
    EditedChannelPost,
    Message,
    "edited_channel_post",
    "Match an `edited_channel_post` update."
);
update_field_matcher!(
    BusinessConnectionMatcher,
    business_connection,
    business_connection,
    BusinessConnection,
    BusinessConnection,
    "business_connection",
    "Match a `business_connection` update."
);
update_field_matcher!(
    BusinessMessageMatcher,
    business_message,
    business_message,
    BusinessMessage,
    Message,
    "business_message",
    "Match a `business_message` update."
);
update_field_matcher!(
    EditedBusinessMessageMatcher,
    edited_business_message,
    edited_business_message,
    EditedBusinessMessage,
    Message,
    "edited_business_message",
    "Match an `edited_business_message` update."
);
update_field_matcher!(
    DeletedBusinessMessagesMatcher,
    deleted_business_messages,
    deleted_business_messages,
    DeletedBusinessMessages,
    BusinessMessagesDeleted,
    "deleted_business_messages",
    "Match a `deleted_business_messages` update."
);
update_field_matcher!(
    GuestMessageMatcher,
    guest_message,
    guest_message,
    GuestMessage,
    Message,
    "guest_message",
    "Match a `guest_message` update."
);
update_field_matcher!(
    MessageReactionMatcher,
    message_reaction,
    message_reaction,
    MessageReaction,
    MessageReactionUpdated,
    "message_reaction",
    "Match a `message_reaction` update."
);
update_field_matcher!(
    MessageReactionCountMatcher,
    message_reaction_count,
    message_reaction_count,
    MessageReactionCount,
    MessageReactionCountUpdated,
    "message_reaction_count",
    "Match a `message_reaction_count` update."
);
update_field_matcher!(
    InlineQueryMatcher,
    inline_query,
    inline_query,
    InlineQuery,
    InlineQuery,
    "inline_query",
    "Match an `inline_query` update."
);
update_field_matcher!(
    ChosenInlineResultMatcher,
    chosen_inline_result,
    chosen_inline_result,
    ChosenInlineResult,
    ChosenInlineResult,
    "chosen_inline_result",
    "Match a `chosen_inline_result` update."
);
update_field_matcher!(
    WidgetQueryMatcher,
    widget_query,
    widget_query,
    WidgetQuery,
    WidgetQuery,
    "widget_query",
    "Match a `widget_query` update."
);
update_field_matcher!(
    SharedWidgetQueryMatcher,
    shared_widget_query,
    shared_widget_query,
    SharedWidgetQuery,
    SharedWidgetQuery,
    "shared_widget_query",
    "Match a `shared_widget_query` update."
);
update_field_matcher!(
    ShippingQueryMatcher,
    shipping_query,
    shipping_query,
    ShippingQuery,
    ShippingQuery,
    "shipping_query",
    "Match a `shipping_query` update."
);
update_field_matcher!(
    PreCheckoutQueryMatcher,
    pre_checkout_query,
    pre_checkout_query,
    PreCheckoutQuery,
    PreCheckoutQuery,
    "pre_checkout_query",
    "Match a `pre_checkout_query` update."
);
update_field_matcher!(
    PurchasedPaidMediaMatcher,
    purchased_paid_media,
    purchased_paid_media,
    PurchasedPaidMedia,
    PaidMediaPurchased,
    "purchased_paid_media",
    "Match a `purchased_paid_media` update."
);
update_field_matcher!(
    PollMatcher,
    poll,
    poll,
    Poll,
    Poll,
    "poll",
    "Match a `poll` update."
);
update_field_matcher!(
    PollAnswerMatcher,
    poll_answer,
    poll_answer,
    PollAnswer,
    PollAnswer,
    "poll_answer",
    "Match a `poll_answer` update."
);
update_field_matcher!(
    MyChatMemberMatcher,
    my_chat_member,
    my_chat_member,
    MyChatMember,
    ChatMemberUpdated,
    "my_chat_member",
    "Match a `my_chat_member` update."
);
update_field_matcher!(
    ChatMemberMatcher,
    chat_member,
    chat_member,
    ChatMember,
    ChatMemberUpdated,
    "chat_member",
    "Match a `chat_member` update."
);

/// Bitmask of [`ChatMemberUpdated`] membership transitions combined via `|`.
///
/// ```
/// use relega_core::router::ChatMemberTransitions;
///
/// let mask = ChatMemberTransitions::JOIN | ChatMemberTransitions::PROMOTED;
/// assert!(mask.contains(ChatMemberTransitions::JOIN));
/// assert!(!mask.contains(ChatMemberTransitions::LEAVE));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChatMemberTransitions(u8);

impl ChatMemberTransitions {
    /// User transitioned from non-member (`left`, `kicked`, or non-member `restricted`) into the chat.
    pub const JOIN: Self = Self(1 << 0);
    /// User transitioned from active member/admin/owner to `left`, `kicked`, or non-member `restricted`.
    pub const LEAVE: Self = Self(1 << 1);
    /// User transitioned from non-admin into `administrator` or `creator`.
    pub const PROMOTED: Self = Self(1 << 2);
    /// User transitioned from `administrator` or `creator` into a non-admin status.
    pub const DEMOTED: Self = Self(1 << 3);
    /// User transitioned from a non-restricted status into `restricted`.
    pub const RESTRICTED: Self = Self(1 << 4);
    /// User transitioned from a non-banned status into `kicked` (banned).
    pub const BANNED: Self = Self(1 << 5);
    /// User transitioned from `kicked` (banned) to any non-banned status.
    pub const UNBANNED: Self = Self(1 << 6);

    /// Returns `true` if every bit in `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Returns `true` if `self` shares at least one transition bit with `other`.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    /// Classify all transitions represented by `update`.
    #[must_use]
    pub fn classify(update: &ChatMemberUpdated) -> Self {
        let mut bits = 0_u8;
        let was_member = is_chat_member(&update.old_chat_member);
        let now_member = is_chat_member(&update.new_chat_member);
        let was_admin = is_chat_admin(&update.old_chat_member);
        let now_admin = is_chat_admin(&update.new_chat_member);
        let was_restricted = matches!(update.old_chat_member, ChatMember::Restricted(_));
        let now_restricted = matches!(update.new_chat_member, ChatMember::Restricted(_));
        let was_banned = matches!(update.old_chat_member, ChatMember::Banned(_));
        let now_banned = matches!(update.new_chat_member, ChatMember::Banned(_));

        if !was_member && now_member {
            bits |= Self::JOIN.0;
        }
        if was_member && !now_member {
            bits |= Self::LEAVE.0;
        }
        if !was_admin && now_admin {
            bits |= Self::PROMOTED.0;
        }
        if was_admin && !now_admin {
            bits |= Self::DEMOTED.0;
        }
        if !was_restricted && now_restricted {
            bits |= Self::RESTRICTED.0;
        }
        if !was_banned && now_banned {
            bits |= Self::BANNED.0;
        }
        if was_banned && !now_banned {
            bits |= Self::UNBANNED.0;
        }
        Self(bits)
    }

    /// Returns `true` if `update` triggers any transition selected by this mask.
    #[must_use]
    pub fn matches_update(self, update: &ChatMemberUpdated) -> bool {
        self.intersects(Self::classify(update))
    }
}

impl BitOr for ChatMemberTransitions {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for ChatMemberTransitions {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

const fn is_chat_member(member: &ChatMember) -> bool {
    match member {
        ChatMember::Owner(_) | ChatMember::Administrator(_) | ChatMember::Member(_) => true,
        ChatMember::Restricted(r) => r.is_member,
        ChatMember::Left(_) | ChatMember::Banned(_) | _ => false,
    }
}

const fn is_chat_admin(member: &ChatMember) -> bool {
    matches!(member, ChatMember::Owner(_) | ChatMember::Administrator(_))
}

/// Matcher filtering `chat_member` updates by [`ChatMemberTransitions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatMemberTransitionMatcher {
    mask: ChatMemberTransitions,
}

impl Matcher<Update> for ChatMemberTransitionMatcher {
    type Output = ChatMemberUpdated;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<ChatMemberUpdated> {
        let update = ctx.message.chat_member.as_deref()?;
        self.mask.matches_update(update).then(|| update.clone())
    }

    fn label(&self) -> Option<String> {
        Some("chat_member_transition".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::ChatMember)
    }
}

/// Match `chat_member` updates triggering any transition in `mask`
/// (for example `ChatMemberTransitions::JOIN | ChatMemberTransitions::PROMOTED`).
#[must_use]
pub const fn chat_member_transition(mask: ChatMemberTransitions) -> ChatMemberTransitionMatcher {
    ChatMemberTransitionMatcher { mask }
}

/// Matcher filtering `my_chat_member` updates (the bot's own status changes) by [`ChatMemberTransitions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MyChatMemberTransitionMatcher {
    mask: ChatMemberTransitions,
}

impl Matcher<Update> for MyChatMemberTransitionMatcher {
    type Output = ChatMemberUpdated;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<ChatMemberUpdated> {
        let update = ctx.message.my_chat_member.as_deref()?;
        self.mask.matches_update(update).then(|| update.clone())
    }

    fn label(&self) -> Option<String> {
        Some("my_chat_member_transition".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::MyChatMember)
    }
}

/// Match `my_chat_member` updates triggering any transition in `mask`.
#[must_use]
pub const fn my_chat_member_transition(
    mask: ChatMemberTransitions,
) -> MyChatMemberTransitionMatcher {
    MyChatMemberTransitionMatcher { mask }
}
update_field_matcher!(
    ChatJoinRequestMatcher,
    chat_join_request,
    chat_join_request,
    ChatJoinRequest,
    ChatJoinRequest,
    "chat_join_request",
    "Match a `chat_join_request` update."
);
update_field_matcher!(
    ChatBoostMatcher,
    chat_boost,
    chat_boost,
    ChatBoost,
    ChatBoostUpdated,
    "chat_boost",
    "Match a `chat_boost` update."
);
update_field_matcher!(
    RemovedChatBoostMatcher,
    removed_chat_boost,
    removed_chat_boost,
    RemovedChatBoost,
    ChatBoostRemoved,
    "removed_chat_boost",
    "Match a `removed_chat_boost` update."
);
update_field_matcher!(
    ManagedBotMatcher,
    managed_bot,
    managed_bot,
    ManagedBot,
    ManagedBotUpdated,
    "managed_bot",
    "Match a `managed_bot` update."
);
update_field_matcher!(
    SubscriptionMatcher,
    subscription,
    subscription,
    Subscription,
    BotSubscriptionUpdated,
    "subscription",
    "Match a `subscription` update."
);
update_field_matcher!(
    StoppedMessageGenerationMatcher,
    stopped_message_generation,
    stopped_message_generation,
    StoppedMessageGeneration,
    MessageGenerationStopped,
    "stopped_message_generation",
    "Match a `stopped_message_generation` update."
);

/// Match a `message_reaction` update that newly added `emoji`.
#[derive(Debug, Clone)]
pub struct ReactionEmojiMatcher(String);

impl Matcher<Update> for ReactionEmojiMatcher {
    type Output = MessageReactionUpdated;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<MessageReactionUpdated> {
        let reaction = ctx.message.message_reaction.as_deref()?;
        ReactionDiff::from_update(reaction)
            .added_emoji(&self.0)
            .then(|| reaction.clone())
    }

    fn label(&self) -> Option<String> {
        Some("reaction_emoji".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::MessageReaction)
    }
}

/// Match a `message_reaction` update that newly added `emoji` (for example `"👍"`).
#[must_use]
pub fn reaction_emoji(emoji: &str) -> ReactionEmojiMatcher {
    ReactionEmojiMatcher(emoji.to_owned())
}

/// Match a `message_reaction` update that newly added `custom_emoji_id`.
#[derive(Debug, Clone)]
pub struct ReactionCustomEmojiMatcher(String);

impl Matcher<Update> for ReactionCustomEmojiMatcher {
    type Output = MessageReactionUpdated;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<MessageReactionUpdated> {
        let reaction = ctx.message.message_reaction.as_deref()?;
        ReactionDiff::from_update(reaction)
            .added_custom_emoji(&self.0)
            .then(|| reaction.clone())
    }

    fn label(&self) -> Option<String> {
        Some("reaction_custom_emoji".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::MessageReaction)
    }
}

/// Match a `message_reaction` update that newly added `custom_emoji_id`.
#[must_use]
pub fn reaction_custom_emoji(custom_emoji_id: &str) -> ReactionCustomEmojiMatcher {
    ReactionCustomEmojiMatcher(custom_emoji_id.to_owned())
}

// ---------------------------------------------------------------------------
// Opaque catch-all matchers
// ---------------------------------------------------------------------------

/// Catch-all matcher matching any Telegram [`Update`]. Disables automatic `allowed_updates` narrowing.
#[derive(Debug, Clone, Copy, Default)]
pub struct FallbackMatcher;

impl Matcher<Update> for FallbackMatcher {
    type Output = Update;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Update> {
        Some(ctx.message.clone())
    }

    fn label(&self) -> Option<String> {
        Some("fallback".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::opaque()
    }

    fn is_catch_all(&self) -> bool {
        true
    }
}

/// Catch-all fallback matcher accepting any update (disables `allowed_updates` narrowing).
pub const fn fallback() -> FallbackMatcher {
    FallbackMatcher
}

/// Opaque predicate-based matcher disabling automatic `allowed_updates` narrowing.
#[derive(Debug, Clone, Copy)]
pub struct FilteredMatcher<P, PM = ()>(P, PhantomData<fn(PM)>);

impl<PM, P: Predicate<Update, PM>> Matcher<Update> for FilteredMatcher<P, PM> {
    type Output = Update;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Update> {
        self.0.matches(ctx).then(|| ctx.message.clone())
    }

    fn label(&self) -> Option<String> {
        Some("filtered".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::opaque()
    }

    fn is_catch_all(&self) -> bool {
        true
    }
}

/// Match any update satisfying `predicate` (disables `allowed_updates` narrowing).
pub const fn filtered<PM, P: Predicate<Update, PM>>(predicate: P) -> FilteredMatcher<P, PM> {
    FilteredMatcher(predicate, PhantomData)
}

/// Matcher matching future unrecognized wire update variants (`UpdateEvent::Unknown`).
/// Disables automatic `allowed_updates` narrowing.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnknownUpdateMatcher;

impl Matcher<Update> for UnknownUpdateMatcher {
    type Output = Update;

    fn extract(&self, ctx: &MatchContext<'_, Update>) -> Option<Update> {
        matches!(ctx.message.event(), Ok(UpdateEvent::Unknown(_))).then(|| ctx.message.clone())
    }

    fn label(&self) -> Option<String> {
        Some("unknown".to_owned())
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::opaque()
    }

    fn is_catch_all(&self) -> bool {
        true
    }
}

/// Match unknown/future Telegram update variants (disables `allowed_updates` narrowing).
pub const fn unknown() -> UnknownUpdateMatcher {
    UnknownUpdateMatcher
}

// ---------------------------------------------------------------------------
// Composable Predicates
// ---------------------------------------------------------------------------

/// Predicate matching updates originating from a chat of a specific Telegram `type`.
#[derive(Debug, Clone)]
pub struct ChatTypePredicate(String);

impl Predicate<Update> for ChatTypePredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        update_chat(ctx.message).is_some_and(|chat| chat.kind == self.0)
    }
}

/// Match updates whose chat has `chat.kind == kind` (`"private"`, `"group"`, `"supergroup"`, `"channel"`).
#[must_use]
pub fn chat_type(kind: &str) -> ChatTypePredicate {
    ChatTypePredicate(kind.to_owned())
}

/// Unit predicate matching private-chat updates (messages, callbacks, reactions, etc.).
#[derive(Debug, Clone, Copy, Default)]
pub struct PrivatePredicate;

impl Predicate<Update> for PrivatePredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        update_chat(ctx.message).is_some_and(|chat| chat.kind == "private")
    }
}

/// Accept only updates from a private chat.
pub const fn private() -> PrivatePredicate {
    PrivatePredicate
}

/// Unit predicate matching `"group"` chats.
#[derive(Debug, Clone, Copy, Default)]
pub struct GroupPredicate;

impl Predicate<Update> for GroupPredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        update_chat(ctx.message).is_some_and(|chat| chat.kind == "group")
    }
}

/// Accept only updates from a basic group chat.
pub const fn group() -> GroupPredicate {
    GroupPredicate
}

/// Unit predicate matching `"supergroup"` chats.
#[derive(Debug, Clone, Copy, Default)]
pub struct SupergroupPredicate;

impl Predicate<Update> for SupergroupPredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        update_chat(ctx.message).is_some_and(|chat| chat.kind == "supergroup")
    }
}

/// Accept only updates from a supergroup chat.
pub const fn supergroup() -> SupergroupPredicate {
    SupergroupPredicate
}

/// Unit predicate matching `"channel"` chats.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChannelPredicate;

impl Predicate<Update> for ChannelPredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        update_chat(ctx.message).is_some_and(|chat| chat.kind == "channel")
    }
}

/// Accept only updates from a channel.
pub const fn channel() -> ChannelPredicate {
    ChannelPredicate
}

/// Predicate matching updates whose chat ID is in an allowlist.
#[derive(Debug, Clone)]
pub struct ChatAllowlist(BTreeSet<i64>);

impl Predicate<Update> for ChatAllowlist {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        update_chat(ctx.message).is_some_and(|chat| self.0.contains(&chat.id))
    }
}

/// Accept only updates belonging to one of the listed chat IDs.
#[must_use]
pub fn allow_chats(ids: impl IntoIterator<Item = i64>) -> ChatAllowlist {
    ChatAllowlist(ids.into_iter().collect())
}

/// Predicate matching updates initiated by a user ID in an allowlist.
#[derive(Debug, Clone)]
pub struct UserAllowlist(BTreeSet<i64>);

impl Predicate<Update> for UserAllowlist {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        UpdateView::parse(ctx.message)
            .ok()
            .and_then(|view| view.initiator())
            .and_then(Initiator::user_id)
            .is_some_and(|uid| self.0.contains(&uid))
    }
}

/// Accept only updates initiated by one of the listed user IDs.
#[must_use]
pub fn allow_users(ids: impl IntoIterator<Item = i64>) -> UserAllowlist {
    UserAllowlist(ids.into_iter().collect())
}

fn any_message_of(update: &Update) -> Option<&Message> {
    update
        .message
        .as_deref()
        .or(update.edited_message.as_deref())
        .or(update.channel_post.as_deref())
        .or(update.edited_channel_post.as_deref())
        .or(update.business_message.as_deref())
        .or(update.edited_business_message.as_deref())
        .or(update.guest_message.as_deref())
}

/// Predicate matching forum topic messages (optionally for a specific `message_thread_id`).
#[derive(Debug, Clone, Copy)]
pub struct TopicPredicate(Option<i64>);

impl Predicate<Update> for TopicPredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        let Some(msg) = any_message_of(ctx.message) else {
            return false;
        };
        if msg.is_topic_message != Some(true) {
            return false;
        }
        match self.0 {
            Some(expected) => msg.message_thread_id == Some(expected),
            None => msg.message_thread_id.is_some(),
        }
    }
}

/// Accept only forum topic messages in `thread_id`.
#[must_use]
pub const fn in_topic(thread_id: i64) -> TopicPredicate {
    TopicPredicate(Some(thread_id))
}

/// Accept any forum topic message (`is_topic_message == Some(true)` and `message_thread_id.is_some()`).
pub const fn is_topic() -> TopicPredicate {
    TopicPredicate(None)
}

/// Predicate matching reply messages (`reply_to_message` or `external_reply`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ReplyPredicate;

impl Predicate<Update> for ReplyPredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        any_message_of(ctx.message)
            .is_some_and(|m| m.reply_to_message.is_some() || m.external_reply.is_some())
    }
}

/// Accept only messages replying to another message.
pub const fn is_reply() -> ReplyPredicate {
    ReplyPredicate
}

/// Predicate matching forwarded messages (`forward_origin.is_some()`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ForwardPredicate;

impl Predicate<Update> for ForwardPredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        any_message_of(ctx.message).is_some_and(|m| m.forward_origin.is_some())
    }
}

/// Accept only forwarded messages.
pub const fn is_forward() -> ForwardPredicate {
    ForwardPredicate
}

/// Predicate matching channel posts automatically forwarded into a linked discussion group.
#[derive(Debug, Clone, Copy, Default)]
pub struct AutoForwardPredicate;

impl Predicate<Update> for AutoForwardPredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        any_message_of(ctx.message).is_some_and(|m| m.is_automatic_forward == Some(true))
    }
}

/// Accept only automatically forwarded messages.
pub const fn is_auto_forward() -> AutoForwardPredicate {
    AutoForwardPredicate
}

/// Predicate matching messages with media spoilers or spoiler text/caption entities.
#[derive(Debug, Clone, Copy, Default)]
pub struct SpoilerPredicate;

impl Predicate<Update> for SpoilerPredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        let Some(msg) = any_message_of(ctx.message) else {
            return false;
        };
        if msg.has_media_spoiler == Some(true) {
            return true;
        }
        let text_spoiler = msg
            .entities
            .as_deref()
            .is_some_and(|es| es.iter().any(|e| e.kind == "spoiler"));
        let caption_spoiler = msg
            .caption_entities
            .as_deref()
            .is_some_and(|es| es.iter().any(|e| e.kind == "spoiler"));
        text_spoiler || caption_spoiler
    }
}

/// Accept messages carrying a media spoiler or spoiler entity.
pub const fn has_spoiler() -> SpoilerPredicate {
    SpoilerPredicate
}

/// Predicate matching messages sent via an inline bot (optionally filtered by bot user ID).
#[derive(Debug, Clone, Copy)]
pub struct ViaBotPredicate(Option<i64>);

impl Predicate<Update> for ViaBotPredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        let Some(bot) = any_message_of(ctx.message).and_then(|m| m.via_bot.as_deref()) else {
            return false;
        };
        self.0.is_none_or(|expected| bot.id == expected)
    }
}

/// Accept messages sent via the inline bot with user ID `bot_id`.
#[must_use]
pub const fn via_bot(bot_id: i64) -> ViaBotPredicate {
    ViaBotPredicate(Some(bot_id))
}

/// Accept messages sent via any inline bot.
pub const fn is_via_bot() -> ViaBotPredicate {
    ViaBotPredicate(None)
}

/// Predicate matching messages containing any media payload.
#[derive(Debug, Clone, Copy, Default)]
pub struct HasMediaPredicate;

impl Predicate<Update> for HasMediaPredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        any_message_of(ctx.message).is_some_and(|m| {
            m.photo.is_some()
                || m.video.is_some()
                || m.audio.is_some()
                || m.voice.is_some()
                || m.document.is_some()
                || m.animation.is_some()
                || m.sticker.is_some()
                || m.video_note.is_some()
                || m.paid_media.is_some()
        })
    }
}

/// Accept messages carrying any Telegram media attachment.
pub const fn has_media() -> HasMediaPredicate {
    HasMediaPredicate
}

/// Predicate matching messages whose text entities include a specific entity type.
#[derive(Debug, Clone)]
pub struct TextEntityPredicate(String);

impl Predicate<Update> for TextEntityPredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        any_message_of(ctx.message)
            .and_then(|m| m.entities.as_deref())
            .is_some_and(|entities| entities.iter().any(|e| e.kind == self.0))
    }
}

/// Accept messages containing a text `MessageEntity` of `kind` (never inspects `caption_entities`).
#[must_use]
pub fn has_entity(kind: &str) -> TextEntityPredicate {
    TextEntityPredicate(kind.to_owned())
}

/// Predicate matching messages whose caption entities include a specific entity type.
#[derive(Debug, Clone)]
pub struct CaptionEntityPredicate(String);

impl Predicate<Update> for CaptionEntityPredicate {
    fn matches(&self, ctx: &MatchContext<'_, Update>) -> bool {
        any_message_of(ctx.message)
            .and_then(|m| m.caption_entities.as_deref())
            .is_some_and(|entities| entities.iter().any(|e| e.kind == self.0))
    }
}

/// Accept messages containing a caption `MessageEntity` of `kind` (never inspects `entities`).
#[must_use]
pub fn has_caption_entity(kind: &str) -> CaptionEntityPredicate {
    CaptionEntityPredicate(kind.to_owned())
}

impl_matcher_ops!(
    CommandMatcher,
    CommandArgsMatcher<T>,
    BotCommandsMatcher<C>,
    DeepLinkStartMatcher,
    TextMatcher,
    ExactMatcher,
    PrefixMatcher,
    SuffixMatcher,
    SubstringMatcher,
    CaptionMatcher,
    MessageFnMatcher<F>,
    PhotoMatcher,
    CallbackQueryMatcher,
    CallbackPrefixMatcher,
    CallbackDecodeMatcher<F, T>,
    CallbackCodecMatcher<T>,
    CallbackDataMatcher<T>,
    ChatMemberTransitionMatcher,
    MyChatMemberTransitionMatcher,
    ReactionEmojiMatcher,
    ReactionCustomEmojiMatcher,
    FallbackMatcher,
    FilteredMatcher<P, PM>,
    UnknownUpdateMatcher,
);

#[cfg(feature = "regex")]
impl_matcher_ops!(RegexMatcher);

#[cfg(feature = "std")]
impl_matcher_ops!(AlbumMatcher);

impl_predicate_ops!(
    ChatTypePredicate,
    PrivatePredicate,
    GroupPredicate,
    SupergroupPredicate,
    ChannelPredicate,
    ChatAllowlist,
    UserAllowlist,
    TopicPredicate,
    ReplyPredicate,
    ForwardPredicate,
    AutoForwardPredicate,
    SpoilerPredicate,
    ViaBotPredicate,
    HasMediaPredicate,
    TextEntityPredicate,
    CaptionEntityPredicate,
);
