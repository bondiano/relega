//! Normalized Telegram reply, edit, and chat destinations.
//!
//! Having a sender or session key never implies permission to send a message to a
//! private chat. A [`ReplyTarget`] separates chat destinations from chatless
//! callbacks, inline queries, widget queries, and payment queries so invalid
//! outbound requests stop before any transport call.

use alloc::string::String;
use core::error::Error;
use core::fmt;

use serde::{Deserialize, Serialize};

use crate::model::{
    CallbackQuery, InaccessibleMessage, MaybeInaccessibleMessage, Message, WidgetQuery,
};
use crate::primitives::ChatId;

/// Attempted to address a chat-based Bot API call from an event without a chat destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MissingChatTarget;

impl fmt::Display for MissingChatTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("event has no chat reply target")
    }
}

impl Error for MissingChatTarget {}

/// Owned destination for sending messages to a Telegram chat.
///
/// Preserves forum topics (`is_topic_message == Some(true)`), direct-messages
/// topics, and business connections while keeping regular group reply threads out
/// of `message_thread_id`. Serializable so background jobs can persist and reuse
/// the exact destination.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ChatTarget {
    /// Target chat identifier or `@username`.
    pub chat_id: ChatId,
    /// Forum topic identifier, set only for forum topic messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Direct messages chat topic identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// Business connection identifier for replying on behalf of a business account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
}

impl ChatTarget {
    /// Create a plain chat target without topic or business routing fields.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_thread_id: None,
            direct_messages_topic_id: None,
            business_connection_id: None,
        }
    }

    /// Derive the reply destination from an accessible incoming [`Message`].
    ///
    /// Regular reply threads outside a forum leave `message_thread_id` unset.
    pub fn from_message(message: &Message) -> Self {
        Self {
            chat_id: ChatId::Id(message.chat.id),
            message_thread_id: message
                .message_thread_id
                .filter(|_| message.is_topic_message == Some(true)),
            direct_messages_topic_id: message
                .direct_messages_topic
                .as_ref()
                .map(|topic| topic.topic_id),
            business_connection_id: message.business_connection_id.clone(),
        }
    }

    /// Derive the reply destination from an [`InaccessibleMessage`].
    pub const fn from_inaccessible_message(message: &InaccessibleMessage) -> Self {
        Self {
            chat_id: ChatId::Id(message.chat.id),
            message_thread_id: None,
            direct_messages_topic_id: None,
            business_connection_id: None,
        }
    }

    /// Set the forum topic identifier.
    #[must_use]
    pub const fn message_thread_id(mut self, id: i64) -> Self {
        self.message_thread_id = Some(id);
        self
    }

    /// Set the direct-messages topic identifier.
    #[must_use]
    pub const fn direct_messages_topic_id(mut self, id: i64) -> Self {
        self.direct_messages_topic_id = Some(id);
        self
    }

    /// Set the business connection identifier.
    #[must_use]
    pub fn business_connection_id(mut self, id: impl Into<String>) -> Self {
        self.business_connection_id = Some(id.into());
        self
    }
}

/// A concrete message in a known chat, usable for edits and confirmation bindings.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MessageBinding {
    /// Destination chat (and optional topic/business metadata) containing the message.
    pub chat: ChatTarget,
    /// Unique message identifier inside [`Self::chat`].
    pub message_id: i64,
}

impl MessageBinding {
    /// Bind a specific chat target and message identifier.
    pub const fn new(chat: ChatTarget, message_id: i64) -> Self {
        Self { chat, message_id }
    }

    /// Derive a binding from an accessible [`Message`].
    pub fn from_message(message: &Message) -> Self {
        Self {
            chat: ChatTarget::from_message(message),
            message_id: message.message_id,
        }
    }

    /// Derive a binding from an [`InaccessibleMessage`].
    pub const fn from_inaccessible_message(message: &InaccessibleMessage) -> Self {
        Self {
            chat: ChatTarget::from_inaccessible_message(message),
            message_id: message.message_id,
        }
    }

    /// Returns `true` when this binding points to the given numeric chat and message IDs.
    pub const fn matches_chat_message(&self, chat_id: i64, message_id: i64) -> bool {
        matches!(self.chat.chat_id, ChatId::Id(id) if id == chat_id)
            && self.message_id == message_id
    }
}

/// Target for editing an existing chat message or an inline message.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum EditTarget {
    /// A message inside a known chat.
    ChatMessage(MessageBinding),
    /// An inline message identified only by `inline_message_id` (no `chat_id`).
    Inline {
        /// Identifier of the inline message to edit.
        inline_message_id: String,
        /// Optional business connection identifier.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        business_connection_id: Option<String>,
    },
}

impl EditTarget {
    /// Create an inline edit target without a chat destination.
    pub fn inline(inline_message_id: impl Into<String>) -> Self {
        Self::Inline {
            inline_message_id: inline_message_id.into(),
            business_connection_id: None,
        }
    }

    /// Borrow the chat target when editing a regular chat message.
    pub const fn chat(&self) -> Option<&ChatTarget> {
        match self {
            Self::ChatMessage(binding) => Some(&binding.chat),
            Self::Inline { .. } => None,
        }
    }

    /// Borrow the concrete chat/message binding, returning `None` for inline messages.
    pub const fn message_binding(&self) -> Option<&MessageBinding> {
        match self {
            Self::ChatMessage(binding) => Some(binding),
            Self::Inline { .. } => None,
        }
    }

    /// Borrow the inline message identifier when editing an inline message.
    pub fn inline_message_id(&self) -> Option<&str> {
        match self {
            Self::ChatMessage(_) => None,
            Self::Inline {
                inline_message_id, ..
            } => Some(inline_message_id),
        }
    }

    /// Borrow the business connection identifier if present.
    pub fn business_connection_id(&self) -> Option<&str> {
        match self {
            Self::ChatMessage(binding) => binding.chat.business_connection_id.as_deref(),
            Self::Inline {
                business_connection_id,
                ..
            } => business_connection_id.as_deref(),
        }
    }
}

/// Permitted response destinations for an incoming [`CallbackQuery`].
///
/// Separates answering the query, editing the source message (chat or inline),
/// optional chat delivery when the callback originated from a chat message, and
/// Bot API 10.5 ephemeral replies addressed by `callback_query_id` alone.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CallbackTarget {
    /// Callback query identifier for `answerCallbackQuery` and ephemeral replies.
    pub callback_query_id: String,
    /// Chat destination when the callback carried an accessible or inaccessible message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatTarget>,
    /// Edit destination for the message or inline message that hosted the button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<EditTarget>,
}

impl CallbackTarget {
    /// Extract allowed reply and edit targets from a [`CallbackQuery`].
    ///
    /// Never infers a private `chat_id` from `query.from.id`.
    pub fn from_query(query: &CallbackQuery) -> Self {
        let (chat, edit) = match query.message.as_deref() {
            Some(MaybeInaccessibleMessage::Message(msg)) => {
                let target = ChatTarget::from_message(msg);
                let binding = MessageBinding::new(target.clone(), msg.message_id);
                (Some(target), Some(EditTarget::ChatMessage(binding)))
            }
            Some(MaybeInaccessibleMessage::Inaccessible(msg)) => {
                let target = ChatTarget::from_inaccessible_message(msg);
                let binding = MessageBinding::new(target.clone(), msg.message_id);
                (Some(target), Some(EditTarget::ChatMessage(binding)))
            }
            _ => (
                None,
                query
                    .inline_message_id
                    .as_ref()
                    .map(|id| EditTarget::inline(id.clone())),
            ),
        };
        Self {
            callback_query_id: query.id.clone(),
            chat,
            edit,
        }
    }

    /// Borrow the chat destination if the button belonged to a chat message.
    pub const fn chat(&self) -> Option<&ChatTarget> {
        self.chat.as_ref()
    }

    /// Borrow the edit destination (chat message or inline message), if available.
    pub const fn edit(&self) -> Option<&EditTarget> {
        self.edit.as_ref()
    }

    /// Borrow the concrete chat/message binding, returning `None` for inline buttons.
    pub const fn message_binding(&self) -> Option<&MessageBinding> {
        match self.edit.as_ref() {
            Some(edit) => edit.message_binding(),
            None => None,
        }
    }

    /// Borrow the inline message identifier for inline-only callbacks.
    pub fn inline_message_id(&self) -> Option<&str> {
        self.edit.as_ref().and_then(EditTarget::inline_message_id)
    }
}

/// Permitted response destinations for an incoming [`WidgetQuery`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WidgetTarget {
    /// Widget query identifier for `answerWidgetQuery`.
    pub widget_query_id: String,
    /// Chat containing the widget message, absent when the widget is inline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatTarget>,
    /// Edit destination when a message ID or inline message ID is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<EditTarget>,
}

impl WidgetTarget {
    /// Extract allowed targets from a [`WidgetQuery`].
    pub fn from_query(query: &WidgetQuery) -> Self {
        let chat = query.chat.as_deref().map(|c| ChatTarget::new(c.id));
        let edit = match (&chat, query.message_id, query.inline_message_id.as_ref()) {
            (Some(target), Some(message_id), _) => Some(EditTarget::ChatMessage(
                MessageBinding::new(target.clone(), message_id),
            )),
            (_, _, Some(inline_id)) => Some(EditTarget::inline(inline_id.clone())),
            _ => None,
        };
        Self {
            widget_query_id: query.id.clone(),
            chat,
            edit,
        }
    }
}

/// Permitted reply destinations derived from a single Telegram [`Update`](crate::model::Update).
///
/// Chatless events never fabricate a private-chat target from the initiator's user ID.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ReplyTarget {
    /// Regular chat destination (messages, channel posts, reactions, boosts, etc.).
    Chat(ChatTarget),
    /// Callback query target (answer, optional chat/inline edit, optional chat send).
    Callback(CallbackTarget),
    /// Chatless inline message edit target (e.g. `chosen_inline_result` with `inline_message_id`).
    InlineMessage(EditTarget),
    /// Chatless inline query; respond via `answerInlineQuery`.
    InlineQuery {
        /// Identifier of the inline query.
        inline_query_id: String,
    },
    /// Chatless shipping query; respond via `answerShippingQuery`.
    ShippingQuery {
        /// Identifier of the shipping query.
        shipping_query_id: String,
    },
    /// Chatless pre-checkout query; respond via `answerPreCheckoutQuery`.
    PreCheckoutQuery {
        /// Identifier of the pre-checkout query.
        pre_checkout_query_id: String,
    },
    /// HTML widget query; respond via `answerWidgetQuery` and optional message/inline edit.
    WidgetQuery(WidgetTarget),
    /// Chatless shared widget query; respond via `answerWidgetQuery` or shared widget edit.
    SharedWidgetQuery {
        /// Identifier of the shared widget query.
        query_id: String,
        /// Unique identifier of the shared widget.
        widget_id: String,
    },
    /// No chat or query reply target is available for this update.
    None,
}

impl ReplyTarget {
    /// Borrow the allowed [`ChatTarget`], returning `None` for chatless events.
    pub const fn chat(&self) -> Option<&ChatTarget> {
        match self {
            Self::Chat(target) => Some(target),
            Self::Callback(cb) => cb.chat.as_ref(),
            Self::WidgetQuery(widget) => widget.chat.as_ref(),
            Self::InlineMessage(_)
            | Self::InlineQuery { .. }
            | Self::ShippingQuery { .. }
            | Self::PreCheckoutQuery { .. }
            | Self::SharedWidgetQuery { .. }
            | Self::None => None,
        }
    }

    /// Require a [`ChatTarget`], returning [`MissingChatTarget`] for chatless events.
    pub fn require_chat(&self) -> Result<&ChatTarget, MissingChatTarget> {
        self.chat().ok_or(MissingChatTarget)
    }

    /// Borrow the callback target when this reply target came from a `callback_query`.
    pub const fn callback(&self) -> Option<&CallbackTarget> {
        match self {
            Self::Callback(cb) => Some(cb),
            _ => None,
        }
    }

    /// Borrow the edit destination when this target carries one (callbacks, inline results, widgets).
    pub const fn edit(&self) -> Option<&EditTarget> {
        match self {
            Self::Callback(cb) => cb.edit.as_ref(),
            Self::InlineMessage(edit) => Some(edit),
            Self::WidgetQuery(widget) => widget.edit.as_ref(),
            _ => None,
        }
    }

    /// Borrow a concrete `(chat, message_id)` binding if this target carries one.
    pub const fn message_binding(&self) -> Option<&MessageBinding> {
        match self.edit() {
            Some(edit) => edit.message_binding(),
            None => None,
        }
    }

    /// Returns `true` when sending a regular chat message is not permitted.
    pub const fn is_chatless(&self) -> bool {
        self.chat().is_none()
    }
}
