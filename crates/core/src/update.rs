//! Normalized Telegram update view separating initiator, session owner, and reply target.
//!
//! This module applies only to Telegram builds (`feature = "telegram"`). Application
//! events outside Telegram never depend on these types.

use relega_telegram_types::model::{CallbackQuery, Message, MessageEntity, Update};
use relega_telegram_types::update_info::{UpdateEvent, UpdateEventError, UpdateKind};

pub use relega_telegram_types::target::{
    CallbackTarget, ChatTarget, EditTarget, MessageBinding, MissingChatTarget, ReplyTarget,
    WidgetTarget,
};

use crate::bot::Context;
use crate::router::FromContext;
use crate::session::{Sender, SessionKey, key_for_event};

/// Who initiated an incoming Telegram update.
///
/// Separate from [`SessionKey`] (which actor owns state) and [`ReplyTarget`]
/// (where replies may be sent). For message variants, precedence is
/// `sender_chat -> from -> chat`. For callback queries, the initiator is the
/// user who pressed the button. Anonymous polls and aggregate counts yield `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Initiator {
    /// An individual Telegram user (`User.id`).
    User(i64),
    /// A channel or anonymous chat administrator (`sender_chat`, `actor_chat`, `voter_chat`, or `chat`).
    Chat(i64),
}

impl Initiator {
    /// Returns the numeric user ID when initiated by an individual user.
    pub const fn user_id(self) -> Option<i64> {
        match self {
            Self::User(id) => Some(id),
            Self::Chat(_) => None,
        }
    }

    /// Returns the numeric chat ID when initiated on behalf of a chat or channel.
    pub const fn chat_id(self) -> Option<i64> {
        match self {
            Self::User(_) => None,
            Self::Chat(id) => Some(id),
        }
    }
}

impl From<Sender> for Initiator {
    fn from(sender: Sender) -> Self {
        match sender {
            Sender::User(id) => Self::User(id),
            Sender::Chat(id) => Self::Chat(id),
        }
    }
}

/// Borrowed message text together with its formatting/command entities.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextContent<'a> {
    /// Raw UTF-8 message text.
    pub text: &'a str,
    /// Entities attached to [`Self::text`] (never caption entities).
    pub entities: &'a [MessageEntity],
}

/// Borrowed media caption together with its caption entities, distinct from message text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaptionContent<'a> {
    /// Raw UTF-8 media caption.
    pub text: &'a str,
    /// Entities attached to [`Self::text`] (never text entities).
    pub entities: &'a [MessageEntity],
}

/// A leading Telegram command extracted via its `bot_command` entity at UTF-16 offset 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedCommand<'a> {
    /// Command name without the leading `/` or `@username`, preserving original ASCII case.
    pub name: &'a str,
    /// Optional target bot username without `@`, preserving original ASCII case.
    pub bot_username: Option<&'a str>,
    /// Everything after the command token with leading whitespace trimmed.
    pub args: &'a str,
    /// Everything after the command token verbatim, including separating whitespace.
    pub raw_args: &'a str,
}

impl ParsedCommand<'_> {
    /// Compare [`Self::name`] against `expected` (with optional leading `/`), ignoring ASCII case.
    pub fn matches_name(&self, expected: &str) -> bool {
        let expected = expected.strip_prefix('/').unwrap_or(expected);
        !expected.is_empty() && self.name.eq_ignore_ascii_case(expected)
    }

    /// Returns `true` when the command has no `@bot` suffix or targets `username`
    /// (with optional leading `@`), ignoring ASCII case.
    pub fn matches_bot(&self, username: Option<&str>) -> bool {
        match (self.bot_username, username) {
            (None, _) => true,
            (Some(target), Some(expected)) => {
                let expected = expected.strip_prefix('@').unwrap_or(expected);
                !expected.is_empty() && target.eq_ignore_ascii_case(expected)
            }
            (Some(_), None) => false,
        }
    }
}

/// Slice a UTF-8 string using Telegram UTF-16 `(offset, length)` units.
///
/// Returns `None` if `offset` or `length` is negative, overflows, falls out of
/// bounds, or splits inside a UTF-16 surrogate pair (for example, half of an emoji).
pub fn slice_utf16(text: &str, offset: i64, length: i64) -> Option<&str> {
    let start_u16 = usize::try_from(offset).ok()?;
    let len_u16 = usize::try_from(length).ok()?;
    let end_u16 = start_u16.checked_add(len_u16)?;
    let mut units = 0_usize;
    let mut start_byte = (start_u16 == 0).then_some(0);
    let mut end_byte = (end_u16 == 0).then_some(0);
    for (byte_idx, ch) in text.char_indices() {
        units = units.checked_add(ch.len_utf16())?;
        let next_byte = byte_idx + ch.len_utf8();
        if start_byte.is_none() {
            if units == start_u16 {
                start_byte = Some(next_byte);
            } else if units > start_u16 {
                return None;
            }
        }
        if end_byte.is_none() {
            if units == end_u16 {
                end_byte = Some(next_byte);
                break;
            } else if units > end_u16 {
                return None;
            }
        }
    }
    text.get(start_byte?..end_byte?)
}

/// Extract a leading `bot_command` entity at offset 0 from a [`Message`]'s text.
///
/// Recognizes the entity even when another entity (such as `bold`) precedes it in
/// `message.entities`. Rejects non-ASCII command tokens, invalid UTF-16 boundaries,
/// empty `@` targets, and tokens not followed by end-of-text or whitespace.
/// Media captions are never parsed as text commands.
pub fn parse_command(message: &Message) -> Option<ParsedCommand<'_>> {
    let entity = message
        .entities
        .as_ref()?
        .iter()
        .find(|entity| entity.offset == 0 && entity.kind == "bot_command")?;
    let text = message.text.as_deref()?;
    let token = slice_utf16(text, 0, entity.length)?;
    let rest = text.get(token.len()..)?;
    if !token.is_ascii() || !(rest.is_empty() || rest.starts_with(char::is_whitespace)) {
        return None;
    }
    let body = token.strip_prefix('/')?;
    let (name, bot_username) = match body.split_once('@') {
        Some((cmd, bot)) if !bot.is_empty() && !bot.contains('@') => (cmd, Some(bot)),
        Some(_) => return None,
        None => (body, None),
    };
    if name.is_empty() {
        return None;
    }
    Some(ParsedCommand {
        name,
        bot_username,
        args: rest.trim_start(),
        raw_args: rest,
    })
}

/// Normalized view over a raw Telegram [`Update`].
///
/// Preserves direct access to [`Self::raw`] and [`Self::event`] while separating
/// [`Self::initiator`], [`Self::session_key`], and [`Self::reply_target`].
#[derive(Debug, Clone, Copy)]
pub struct UpdateView<'a> {
    raw: &'a Update,
    event: UpdateEvent<'a>,
}

impl<'a> UpdateView<'a> {
    /// Normalize a raw [`Update`].
    ///
    /// # Errors
    /// Returns [`UpdateEventError::Empty`] if the update carries no payload or
    /// [`UpdateEventError::Multiple`] if two or more known event fields are present.
    pub fn parse(update: &'a Update) -> Result<Self, UpdateEventError> {
        let event = update.event()?;
        Ok(Self { raw: update, event })
    }

    /// Delivery identifier (`update.update_id`).
    pub const fn update_id(&self) -> i64 {
        self.raw.update_id
    }

    /// Borrow the underlying raw [`Update`].
    pub const fn raw(&self) -> &'a Update {
        self.raw
    }

    /// Borrow the discriminated [`UpdateEvent`] payload.
    pub const fn event(&self) -> UpdateEvent<'a> {
        self.event
    }

    /// Subscription kind, or `None` for unrecognized future update variants.
    pub const fn kind(&self) -> Option<UpdateKind> {
        self.event.kind()
    }

    /// Default session owner key matching [`crate::session::by_chat_and_sender`].
    pub fn session_key(&self) -> SessionKey {
        key_for_event(self.raw.update_id, self.event)
    }

    /// Who triggered this update, independent of session key and reply destination.
    pub fn initiator(&self) -> Option<Initiator> {
        use UpdateEvent as Event;

        match self.event {
            Event::Message(m)
            | Event::EditedMessage(m)
            | Event::ChannelPost(m)
            | Event::EditedChannelPost(m)
            | Event::BusinessMessage(m)
            | Event::EditedBusinessMessage(m)
            | Event::GuestMessage(m) => Some(message_initiator(m)),
            Event::BusinessConnection(c) => Some(Initiator::User(c.user.id)),
            Event::DeletedBusinessMessages(d) => Some(Initiator::Chat(d.chat.id)),
            Event::MessageReaction(r) => r
                .actor_chat
                .as_deref()
                .map(|c| Initiator::Chat(c.id))
                .or_else(|| r.user.as_deref().map(|u| Initiator::User(u.id))),
            Event::InlineQuery(q) => Some(Initiator::User(q.from.id)),
            Event::ChosenInlineResult(q) => Some(Initiator::User(q.from.id)),
            Event::CallbackQuery(q) => Some(Initiator::User(q.from.id)),
            Event::WidgetQuery(q) => Some(Initiator::User(q.from.id)),
            Event::SharedWidgetQuery(q) => Some(Initiator::User(q.from.id)),
            Event::ShippingQuery(q) => Some(Initiator::User(q.from.id)),
            Event::PreCheckoutQuery(q) => Some(Initiator::User(q.from.id)),
            Event::PurchasedPaidMedia(p) => Some(Initiator::User(p.from.id)),
            Event::PollAnswer(a) => a
                .voter_chat
                .as_deref()
                .map(|c| Initiator::Chat(c.id))
                .or_else(|| a.user.as_deref().map(|u| Initiator::User(u.id))),
            Event::MyChatMember(m) | Event::ChatMember(m) => Some(Initiator::User(m.from.id)),
            Event::ChatJoinRequest(r) => Some(Initiator::User(r.from.id)),
            Event::ManagedBot(m) => Some(Initiator::User(m.user.id)),
            Event::Subscription(s) => Some(Initiator::User(s.user.id)),
            Event::MessageReactionCount(_)
            | Event::Poll(_)
            | Event::ChatBoost(_)
            | Event::RemovedChatBoost(_)
            | Event::StoppedMessageGeneration(_)
            | _ => None,
        }
    }

    /// Allowed reply destinations for this event.
    ///
    /// Chatless events never fabricate a private-chat target from [`Self::initiator`].
    pub fn reply_target(&self) -> ReplyTarget {
        use UpdateEvent as Event;

        match self.event {
            Event::Message(m)
            | Event::EditedMessage(m)
            | Event::ChannelPost(m)
            | Event::EditedChannelPost(m)
            | Event::BusinessMessage(m)
            | Event::EditedBusinessMessage(m)
            | Event::GuestMessage(m) => ReplyTarget::Chat(ChatTarget::from_message(m)),
            Event::BusinessConnection(c) => ReplyTarget::Chat(ChatTarget::new(c.user_chat_id)),
            Event::DeletedBusinessMessages(d) => ReplyTarget::Chat(
                ChatTarget::new(d.chat.id).business_connection_id(d.business_connection_id.clone()),
            ),
            Event::MessageReaction(r) => ReplyTarget::Chat(ChatTarget::new(r.chat.id)),
            Event::MessageReactionCount(r) => ReplyTarget::Chat(ChatTarget::new(r.chat.id)),
            Event::InlineQuery(q) => ReplyTarget::InlineQuery {
                inline_query_id: q.id.clone(),
            },
            Event::ChosenInlineResult(q) => q
                .inline_message_id
                .as_ref()
                .map_or(ReplyTarget::None, |id| {
                    ReplyTarget::InlineMessage(EditTarget::inline(id.clone()))
                }),
            Event::CallbackQuery(q) => ReplyTarget::Callback(CallbackTarget::from_query(q)),
            Event::WidgetQuery(q) => ReplyTarget::WidgetQuery(WidgetTarget::from_query(q)),
            Event::SharedWidgetQuery(q) => ReplyTarget::SharedWidgetQuery {
                query_id: q.id.clone(),
                widget_id: q.widget_id.clone(),
            },
            Event::ShippingQuery(q) => ReplyTarget::ShippingQuery {
                shipping_query_id: q.id.clone(),
            },
            Event::PreCheckoutQuery(q) => ReplyTarget::PreCheckoutQuery {
                pre_checkout_query_id: q.id.clone(),
            },
            Event::MyChatMember(m) | Event::ChatMember(m) => {
                ReplyTarget::Chat(ChatTarget::new(m.chat.id))
            }
            Event::ChatJoinRequest(r) => ReplyTarget::Chat(ChatTarget::new(r.chat.id)),
            Event::ChatBoost(b) => ReplyTarget::Chat(ChatTarget::new(b.chat.id)),
            Event::RemovedChatBoost(b) => ReplyTarget::Chat(ChatTarget::new(b.chat.id)),
            Event::StoppedMessageGeneration(g) => ReplyTarget::Chat(ChatTarget::new(g.chat.id)),
            Event::PurchasedPaidMedia(_)
            | Event::Poll(_)
            | Event::PollAnswer(_)
            | Event::ManagedBot(_)
            | Event::Subscription(_)
            | _ => ReplyTarget::None,
        }
    }

    /// Owned [`ChatTarget`] when this event permits sending to a chat.
    pub fn chat_target(&self) -> Option<ChatTarget> {
        self.reply_target().chat().cloned()
    }

    /// Require an owned [`ChatTarget`], returning [`MissingChatTarget`] for chatless events.
    pub fn require_chat_target(&self) -> Result<ChatTarget, MissingChatTarget> {
        self.chat_target().ok_or(MissingChatTarget)
    }

    /// Edit target for message events, callbacks, widget queries, and inline results.
    pub fn edit_target(&self) -> Option<EditTarget> {
        if let Some(msg) = self.message() {
            return Some(EditTarget::ChatMessage(MessageBinding::from_message(msg)));
        }
        self.reply_target().edit().cloned()
    }

    /// Concrete `(chat, message_id)` binding when the event refers to a chat message.
    ///
    /// Returns `None` for inline-only callbacks and other chatless events so
    /// chat-bound confirmations reject unbound triggers before performing mutations.
    pub fn message_binding(&self) -> Option<MessageBinding> {
        match self.edit_target()? {
            EditTarget::ChatMessage(binding) => Some(binding),
            _ => None,
        }
    }

    /// Borrow the [`Message`] payload for the seven message-bearing update kinds.
    pub const fn message(&self) -> Option<&'a Message> {
        use UpdateEvent as Event;

        match self.event {
            Event::Message(m)
            | Event::EditedMessage(m)
            | Event::ChannelPost(m)
            | Event::EditedChannelPost(m)
            | Event::BusinessMessage(m)
            | Event::EditedBusinessMessage(m)
            | Event::GuestMessage(m) => Some(m),
            _ => None,
        }
    }

    /// Borrow the [`CallbackQuery`] payload when this update is a callback query.
    pub const fn callback_query(&self) -> Option<&'a CallbackQuery> {
        match self.event {
            UpdateEvent::CallbackQuery(q) => Some(q),
            _ => None,
        }
    }

    /// Borrow message text and text entities for message-bearing updates.
    pub fn text(&self) -> Option<TextContent<'a>> {
        let msg = self.message()?;
        let text = msg.text.as_deref()?;
        let entities = msg.entities.as_deref().unwrap_or(&[]);
        Some(TextContent { text, entities })
    }

    /// Borrow media caption and caption entities separately from [`Self::text`].
    pub fn caption(&self) -> Option<CaptionContent<'a>> {
        let msg = self.message()?;
        let text = msg.caption.as_deref()?;
        let entities = msg.caption_entities.as_deref().unwrap_or(&[]);
        Some(CaptionContent { text, entities })
    }

    /// Parse a leading `bot_command` entity at offset 0 on a message-bearing update.
    pub fn command(&self) -> Option<ParsedCommand<'a>> {
        parse_command(self.message()?)
    }
}

fn message_initiator(message: &Message) -> Initiator {
    message
        .sender_chat
        .as_deref()
        .map(|chat| Initiator::Chat(chat.id))
        .or_else(|| message.from.as_deref().map(|user| Initiator::User(user.id)))
        .unwrap_or(Initiator::Chat(message.chat.id))
}

impl<S, D> FromContext<S, D, Update> for ReplyTarget {
    fn from_context(ctx: &Context<'_, S, D, Update>, _: &Update) -> Self {
        UpdateView::parse(ctx.update).map_or(Self::None, |view| view.reply_target())
    }
}

impl<S, D> FromContext<S, D, Update> for Option<ChatTarget> {
    fn from_context(ctx: &Context<'_, S, D, Update>, _: &Update) -> Self {
        UpdateView::parse(ctx.update)
            .ok()
            .and_then(|view| view.chat_target())
    }
}

impl<S, D> FromContext<S, D, Update> for Option<Initiator> {
    fn from_context(ctx: &Context<'_, S, D, Update>, _: &Update) -> Self {
        UpdateView::parse(ctx.update)
            .ok()
            .and_then(|view| view.initiator())
    }
}
