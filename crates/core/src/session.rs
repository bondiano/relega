//! Runtime-independent session selection for a single bot.
//!
//! Use [`by_chat_and_sender`] for private conversations inside a group,
//! [`by_chat`] for shared group state or [`by_user`] for cross-chat state.
//! A session key identifies state only. It never grants permission to reply.

use alloc::borrow::ToOwned;
use alloc::string::String;

use relega_telegram_types::model::{Chat, MaybeInaccessibleMessage, Update, User};
use relega_telegram_types::update_info::UpdateEvent;

/// The principal sending an event. A message on behalf of a chat can also
/// contain a synthetic user, which must not own that chat's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sender {
    /// An individual Telegram user.
    User(i64),
    /// A channel, or the group represented by an anonymous administrator.
    Chat(i64),
}

/// The default key within one bot. Shared storage must also namespace by bot.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SessionKey {
    /// One user in one chat, in `(chat_id, user_id)` order.
    ChatSender(i64, i64),
    /// An event about a chat, without an individual sender.
    Chat(i64),
    /// An individual without an associated chat, e.g. an inline query.
    User(i64),
    /// A message or reaction sent on behalf of a chat, in `(chat_id, sender_chat_id)` order.
    SenderChat(i64, i64),
    /// Business chats with the same numeric ID are separate conversations.
    Business {
        /// Identity of the business connection.
        connection: String,
        /// Chat within the business connection.
        chat: i64,
        /// Sender, when the event identifies one.
        sender: Option<Sender>,
    },
    /// Anonymous poll results belong to the poll itself.
    Poll(String),
    /// A future event kind is isolated by its update ID.
    Unknown(i64),
}

fn sender(chat: Option<&Chat>, user: Option<&User>) -> Option<Sender> {
    chat.map(|c| Sender::Chat(c.id))
        .or_else(|| user.map(|u| Sender::User(u.id)))
}

fn in_chat(chat: i64, sender: Option<Sender>, connection: Option<&str>) -> SessionKey {
    if let Some(connection) = connection {
        return SessionKey::Business {
            connection: connection.to_owned(),
            chat,
            sender,
        };
    }
    match sender {
        Some(Sender::User(id)) => SessionKey::ChatSender(chat, id),
        Some(Sender::Chat(id)) => SessionKey::SenderChat(chat, id),
        None => SessionKey::Chat(chat),
    }
}

/// Select a session for every known event and isolate future event kinds.
/// Empty or ambiguous updates return `None`. See [`Update::event`] for the reason.
pub fn by_chat_and_sender(update: &Update) -> Option<SessionKey> {
    update
        .event()
        .ok()
        .map(|event| key_for_event(update.update_id, event))
}

pub(crate) fn key_for_event(update_id: i64, event: UpdateEvent<'_>) -> SessionKey {
    use UpdateEvent as Event;

    match event {
        Event::Message(m)
        | Event::EditedMessage(m)
        | Event::ChannelPost(m)
        | Event::EditedChannelPost(m)
        | Event::BusinessMessage(m)
        | Event::EditedBusinessMessage(m)
        | Event::GuestMessage(m) => in_chat(
            m.chat.id,
            sender(m.sender_chat.as_deref(), m.from.as_deref()),
            m.business_connection_id.as_deref(),
        ),
        Event::BusinessConnection(c) => {
            in_chat(c.user_chat_id, Some(Sender::User(c.user.id)), Some(&c.id))
        }
        Event::DeletedBusinessMessages(d) => {
            in_chat(d.chat.id, None, Some(&d.business_connection_id))
        }
        Event::MessageReaction(r) => in_chat(
            r.chat.id,
            sender(r.actor_chat.as_deref(), r.user.as_deref()),
            None,
        ),
        Event::MessageReactionCount(r) => SessionKey::Chat(r.chat.id),
        Event::InlineQuery(q) => SessionKey::User(q.from.id),
        Event::ChosenInlineResult(q) => SessionKey::User(q.from.id),
        Event::CallbackQuery(q) => match q.message.as_deref() {
            Some(MaybeInaccessibleMessage::Message(m)) => in_chat(
                m.chat.id,
                Some(Sender::User(q.from.id)),
                m.business_connection_id.as_deref(),
            ),
            Some(MaybeInaccessibleMessage::Inaccessible(m)) => {
                SessionKey::ChatSender(m.chat.id, q.from.id)
            }
            _ => SessionKey::User(q.from.id),
        },
        Event::WidgetQuery(q) => q.chat.as_ref().map_or(SessionKey::User(q.from.id), |chat| {
            SessionKey::ChatSender(chat.id, q.from.id)
        }),
        Event::SharedWidgetQuery(q) => SessionKey::User(q.from.id),
        Event::ShippingQuery(q) => SessionKey::User(q.from.id),
        Event::PreCheckoutQuery(q) => SessionKey::User(q.from.id),
        Event::PurchasedPaidMedia(p) => SessionKey::User(p.from.id),
        Event::Poll(p) => SessionKey::Poll(p.id.clone()),
        Event::PollAnswer(a) => match sender(a.voter_chat.as_deref(), a.user.as_deref()) {
            Some(Sender::Chat(id)) => SessionKey::Chat(id),
            Some(Sender::User(id)) => SessionKey::User(id),
            None => SessionKey::Poll(a.poll_id.clone()),
        },
        Event::MyChatMember(m) | Event::ChatMember(m) => {
            SessionKey::ChatSender(m.chat.id, m.from.id)
        }
        Event::ChatJoinRequest(r) => SessionKey::ChatSender(r.chat.id, r.from.id),
        Event::ChatBoost(b) => SessionKey::Chat(b.chat.id),
        Event::RemovedChatBoost(b) => SessionKey::Chat(b.chat.id),
        Event::ManagedBot(m) => SessionKey::User(m.user.id),
        Event::Subscription(s) => SessionKey::User(s.user.id),
        Event::StoppedMessageGeneration(g) => SessionKey::Chat(g.chat.id),
        // UpdateEvent is non-exhaustive. The contract test enumerates every known variant.
        _ => SessionKey::Unknown(update_id),
    }
}

/// Share state between senders in one chat. No chat means no key.
/// This numeric-only option also merges business connections with the same chat ID.
pub fn by_chat(update: &Update) -> Option<i64> {
    match by_chat_and_sender(update)? {
        SessionKey::ChatSender(chat, _)
        | SessionKey::Chat(chat)
        | SessionKey::SenderChat(chat, _)
        | SessionKey::Business { chat, .. } => Some(chat),
        _ => None,
    }
}

/// Share state across all chats of a real user. Anonymous senders have no user key.
pub fn by_user(update: &Update) -> Option<i64> {
    match by_chat_and_sender(update)? {
        SessionKey::ChatSender(_, id)
        | SessionKey::User(id)
        | SessionKey::Business {
            sender: Some(Sender::User(id)),
            ..
        } => Some(id),
        _ => None,
    }
}
