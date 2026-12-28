//! Update-kind metadata generated from `codegen/telegram/api.json` (Bot API 10.5).
//!
//! Do not edit by hand — run `cargo relega codegen` to regenerate.

use core::fmt;

use serde::{Deserialize, Serialize};

/// Telegram Bot API version this update table was generated from.
pub const BOT_API_VERSION: &str = "Bot API 10.5";

/// Number of update kinds accepted in Telegram's `allowed_updates`.
pub const UPDATE_KIND_COUNT: usize = 29;

/// Optional field names of `Update` in spec order (valid `allowed_updates` values).
pub const UPDATE_FIELDS: &[&str] = &[
    "message",
    "edited_message",
    "channel_post",
    "edited_channel_post",
    "business_connection",
    "business_message",
    "edited_business_message",
    "deleted_business_messages",
    "guest_message",
    "message_reaction",
    "message_reaction_count",
    "inline_query",
    "chosen_inline_result",
    "callback_query",
    "widget_query",
    "shared_widget_query",
    "shipping_query",
    "pre_checkout_query",
    "purchased_paid_media",
    "poll",
    "poll_answer",
    "my_chat_member",
    "chat_member",
    "chat_join_request",
    "chat_boost",
    "removed_chat_boost",
    "managed_bot",
    "subscription",
    "stopped_message_generation",
];

/// Strongly typed representation of every Telegram `allowed_updates` kind.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateKind {
    /// Update carrying `message` (`Message`).
    Message,
    /// Update carrying `edited_message` (`Message`).
    EditedMessage,
    /// Update carrying `channel_post` (`Message`).
    ChannelPost,
    /// Update carrying `edited_channel_post` (`Message`).
    EditedChannelPost,
    /// Update carrying `business_connection` (`BusinessConnection`).
    BusinessConnection,
    /// Update carrying `business_message` (`Message`).
    BusinessMessage,
    /// Update carrying `edited_business_message` (`Message`).
    EditedBusinessMessage,
    /// Update carrying `deleted_business_messages` (`BusinessMessagesDeleted`).
    DeletedBusinessMessages,
    /// Update carrying `guest_message` (`Message`).
    GuestMessage,
    /// Update carrying `message_reaction` (`MessageReactionUpdated`).
    MessageReaction,
    /// Update carrying `message_reaction_count` (`MessageReactionCountUpdated`).
    MessageReactionCount,
    /// Update carrying `inline_query` (`InlineQuery`).
    InlineQuery,
    /// Update carrying `chosen_inline_result` (`ChosenInlineResult`).
    ChosenInlineResult,
    /// Update carrying `callback_query` (`CallbackQuery`).
    CallbackQuery,
    /// Update carrying `widget_query` (`WidgetQuery`).
    WidgetQuery,
    /// Update carrying `shared_widget_query` (`SharedWidgetQuery`).
    SharedWidgetQuery,
    /// Update carrying `shipping_query` (`ShippingQuery`).
    ShippingQuery,
    /// Update carrying `pre_checkout_query` (`PreCheckoutQuery`).
    PreCheckoutQuery,
    /// Update carrying `purchased_paid_media` (`PaidMediaPurchased`).
    PurchasedPaidMedia,
    /// Update carrying `poll` (`Poll`).
    Poll,
    /// Update carrying `poll_answer` (`PollAnswer`).
    PollAnswer,
    /// Update carrying `my_chat_member` (`ChatMemberUpdated`).
    MyChatMember,
    /// Update carrying `chat_member` (`ChatMemberUpdated`).
    ChatMember,
    /// Update carrying `chat_join_request` (`ChatJoinRequest`).
    ChatJoinRequest,
    /// Update carrying `chat_boost` (`ChatBoostUpdated`).
    ChatBoost,
    /// Update carrying `removed_chat_boost` (`ChatBoostRemoved`).
    RemovedChatBoost,
    /// Update carrying `managed_bot` (`ManagedBotUpdated`).
    ManagedBot,
    /// Update carrying `subscription` (`BotSubscriptionUpdated`).
    Subscription,
    /// Update carrying `stopped_message_generation` (`MessageGenerationStopped`).
    StoppedMessageGeneration,
}

impl UpdateKind {
    /// Returns the wire `allowed_updates` field name for this update kind.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::EditedMessage => "edited_message",
            Self::ChannelPost => "channel_post",
            Self::EditedChannelPost => "edited_channel_post",
            Self::BusinessConnection => "business_connection",
            Self::BusinessMessage => "business_message",
            Self::EditedBusinessMessage => "edited_business_message",
            Self::DeletedBusinessMessages => "deleted_business_messages",
            Self::GuestMessage => "guest_message",
            Self::MessageReaction => "message_reaction",
            Self::MessageReactionCount => "message_reaction_count",
            Self::InlineQuery => "inline_query",
            Self::ChosenInlineResult => "chosen_inline_result",
            Self::CallbackQuery => "callback_query",
            Self::WidgetQuery => "widget_query",
            Self::SharedWidgetQuery => "shared_widget_query",
            Self::ShippingQuery => "shipping_query",
            Self::PreCheckoutQuery => "pre_checkout_query",
            Self::PurchasedPaidMedia => "purchased_paid_media",
            Self::Poll => "poll",
            Self::PollAnswer => "poll_answer",
            Self::MyChatMember => "my_chat_member",
            Self::ChatMember => "chat_member",
            Self::ChatJoinRequest => "chat_join_request",
            Self::ChatBoost => "chat_boost",
            Self::RemovedChatBoost => "removed_chat_boost",
            Self::ManagedBot => "managed_bot",
            Self::Subscription => "subscription",
            Self::StoppedMessageGeneration => "stopped_message_generation",
        }
    }

    /// Returns the Bot API payload type carried by this update kind.
    pub const fn spec_type(self) -> &'static str {
        match self {
            Self::Subscription => "BotSubscriptionUpdated",
            Self::BusinessConnection => "BusinessConnection",
            Self::DeletedBusinessMessages => "BusinessMessagesDeleted",
            Self::CallbackQuery => "CallbackQuery",
            Self::RemovedChatBoost => "ChatBoostRemoved",
            Self::ChatBoost => "ChatBoostUpdated",
            Self::ChatJoinRequest => "ChatJoinRequest",
            Self::MyChatMember | Self::ChatMember => "ChatMemberUpdated",
            Self::ChosenInlineResult => "ChosenInlineResult",
            Self::InlineQuery => "InlineQuery",
            Self::ManagedBot => "ManagedBotUpdated",
            Self::Message
            | Self::EditedMessage
            | Self::ChannelPost
            | Self::EditedChannelPost
            | Self::BusinessMessage
            | Self::EditedBusinessMessage
            | Self::GuestMessage => "Message",
            Self::StoppedMessageGeneration => "MessageGenerationStopped",
            Self::MessageReactionCount => "MessageReactionCountUpdated",
            Self::MessageReaction => "MessageReactionUpdated",
            Self::PurchasedPaidMedia => "PaidMediaPurchased",
            Self::Poll => "Poll",
            Self::PollAnswer => "PollAnswer",
            Self::PreCheckoutQuery => "PreCheckoutQuery",
            Self::SharedWidgetQuery => "SharedWidgetQuery",
            Self::ShippingQuery => "ShippingQuery",
            Self::WidgetQuery => "WidgetQuery",
        }
    }

    /// Parses an `allowed_updates` field name into an [`UpdateKind`].
    pub fn from_field_name(name: &str) -> Option<Self> {
        match name {
            "message" => Some(Self::Message),
            "edited_message" => Some(Self::EditedMessage),
            "channel_post" => Some(Self::ChannelPost),
            "edited_channel_post" => Some(Self::EditedChannelPost),
            "business_connection" => Some(Self::BusinessConnection),
            "business_message" => Some(Self::BusinessMessage),
            "edited_business_message" => Some(Self::EditedBusinessMessage),
            "deleted_business_messages" => Some(Self::DeletedBusinessMessages),
            "guest_message" => Some(Self::GuestMessage),
            "message_reaction" => Some(Self::MessageReaction),
            "message_reaction_count" => Some(Self::MessageReactionCount),
            "inline_query" => Some(Self::InlineQuery),
            "chosen_inline_result" => Some(Self::ChosenInlineResult),
            "callback_query" => Some(Self::CallbackQuery),
            "widget_query" => Some(Self::WidgetQuery),
            "shared_widget_query" => Some(Self::SharedWidgetQuery),
            "shipping_query" => Some(Self::ShippingQuery),
            "pre_checkout_query" => Some(Self::PreCheckoutQuery),
            "purchased_paid_media" => Some(Self::PurchasedPaidMedia),
            "poll" => Some(Self::Poll),
            "poll_answer" => Some(Self::PollAnswer),
            "my_chat_member" => Some(Self::MyChatMember),
            "chat_member" => Some(Self::ChatMember),
            "chat_join_request" => Some(Self::ChatJoinRequest),
            "chat_boost" => Some(Self::ChatBoost),
            "removed_chat_boost" => Some(Self::RemovedChatBoost),
            "managed_bot" => Some(Self::ManagedBot),
            "subscription" => Some(Self::Subscription),
            "stopped_message_generation" => Some(Self::StoppedMessageGeneration),
            _ => None,
        }
    }
}

impl fmt::Display for UpdateKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Returns `true` if `name` is accepted by Telegram in `allowed_updates`.
pub fn is_update_field(name: &str) -> bool {
    UpdateKind::from_field_name(name).is_some()
}

/// Returns the Bot API payload type carried by `field` (e.g. `"message"` -> `Some("Message")`).
pub fn update_field_type(field: &str) -> Option<&'static str> {
    UpdateKind::from_field_name(field).map(UpdateKind::spec_type)
}

use alloc::collections::BTreeMap;
use alloc::string::String;
use core::error::Error;

use serde_json::Value;

use crate::model;

/// A borrowed view of the event in a Telegram [`model::Update`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UpdateEvent<'a> {
    /// Payload of `message`.
    Message(&'a model::Message),
    /// Payload of `edited_message`.
    EditedMessage(&'a model::Message),
    /// Payload of `channel_post`.
    ChannelPost(&'a model::Message),
    /// Payload of `edited_channel_post`.
    EditedChannelPost(&'a model::Message),
    /// Payload of `business_connection`.
    BusinessConnection(&'a model::BusinessConnection),
    /// Payload of `business_message`.
    BusinessMessage(&'a model::Message),
    /// Payload of `edited_business_message`.
    EditedBusinessMessage(&'a model::Message),
    /// Payload of `deleted_business_messages`.
    DeletedBusinessMessages(&'a model::BusinessMessagesDeleted),
    /// Payload of `guest_message`.
    GuestMessage(&'a model::Message),
    /// Payload of `message_reaction`.
    MessageReaction(&'a model::MessageReactionUpdated),
    /// Payload of `message_reaction_count`.
    MessageReactionCount(&'a model::MessageReactionCountUpdated),
    /// Payload of `inline_query`.
    InlineQuery(&'a model::InlineQuery),
    /// Payload of `chosen_inline_result`.
    ChosenInlineResult(&'a model::ChosenInlineResult),
    /// Payload of `callback_query`.
    CallbackQuery(&'a model::CallbackQuery),
    /// Payload of `widget_query`.
    WidgetQuery(&'a model::WidgetQuery),
    /// Payload of `shared_widget_query`.
    SharedWidgetQuery(&'a model::SharedWidgetQuery),
    /// Payload of `shipping_query`.
    ShippingQuery(&'a model::ShippingQuery),
    /// Payload of `pre_checkout_query`.
    PreCheckoutQuery(&'a model::PreCheckoutQuery),
    /// Payload of `purchased_paid_media`.
    PurchasedPaidMedia(&'a model::PaidMediaPurchased),
    /// Payload of `poll`.
    Poll(&'a model::Poll),
    /// Payload of `poll_answer`.
    PollAnswer(&'a model::PollAnswer),
    /// Payload of `my_chat_member`.
    MyChatMember(&'a model::ChatMemberUpdated),
    /// Payload of `chat_member`.
    ChatMember(&'a model::ChatMemberUpdated),
    /// Payload of `chat_join_request`.
    ChatJoinRequest(&'a model::ChatJoinRequest),
    /// Payload of `chat_boost`.
    ChatBoost(&'a model::ChatBoostUpdated),
    /// Payload of `removed_chat_boost`.
    RemovedChatBoost(&'a model::ChatBoostRemoved),
    /// Payload of `managed_bot`.
    ManagedBot(&'a model::ManagedBotUpdated),
    /// Payload of `subscription`.
    Subscription(&'a model::BotSubscriptionUpdated),
    /// Payload of `stopped_message_generation`.
    StoppedMessageGeneration(&'a model::MessageGenerationStopped),

    /// No known event. The map contains all unrecognized top-level fields.
    Unknown(&'a BTreeMap<String, Value>),
}

impl UpdateEvent<'_> {
    /// Returns the subscription kind, or `None` for an unknown event.
    pub const fn kind(self) -> Option<UpdateKind> {
        match self {
            Self::Message(_) => Some(UpdateKind::Message),
            Self::EditedMessage(_) => Some(UpdateKind::EditedMessage),
            Self::ChannelPost(_) => Some(UpdateKind::ChannelPost),
            Self::EditedChannelPost(_) => Some(UpdateKind::EditedChannelPost),
            Self::BusinessConnection(_) => Some(UpdateKind::BusinessConnection),
            Self::BusinessMessage(_) => Some(UpdateKind::BusinessMessage),
            Self::EditedBusinessMessage(_) => Some(UpdateKind::EditedBusinessMessage),
            Self::DeletedBusinessMessages(_) => Some(UpdateKind::DeletedBusinessMessages),
            Self::GuestMessage(_) => Some(UpdateKind::GuestMessage),
            Self::MessageReaction(_) => Some(UpdateKind::MessageReaction),
            Self::MessageReactionCount(_) => Some(UpdateKind::MessageReactionCount),
            Self::InlineQuery(_) => Some(UpdateKind::InlineQuery),
            Self::ChosenInlineResult(_) => Some(UpdateKind::ChosenInlineResult),
            Self::CallbackQuery(_) => Some(UpdateKind::CallbackQuery),
            Self::WidgetQuery(_) => Some(UpdateKind::WidgetQuery),
            Self::SharedWidgetQuery(_) => Some(UpdateKind::SharedWidgetQuery),
            Self::ShippingQuery(_) => Some(UpdateKind::ShippingQuery),
            Self::PreCheckoutQuery(_) => Some(UpdateKind::PreCheckoutQuery),
            Self::PurchasedPaidMedia(_) => Some(UpdateKind::PurchasedPaidMedia),
            Self::Poll(_) => Some(UpdateKind::Poll),
            Self::PollAnswer(_) => Some(UpdateKind::PollAnswer),
            Self::MyChatMember(_) => Some(UpdateKind::MyChatMember),
            Self::ChatMember(_) => Some(UpdateKind::ChatMember),
            Self::ChatJoinRequest(_) => Some(UpdateKind::ChatJoinRequest),
            Self::ChatBoost(_) => Some(UpdateKind::ChatBoost),
            Self::RemovedChatBoost(_) => Some(UpdateKind::RemovedChatBoost),
            Self::ManagedBot(_) => Some(UpdateKind::ManagedBot),
            Self::Subscription(_) => Some(UpdateKind::Subscription),
            Self::StoppedMessageGeneration(_) => Some(UpdateKind::StoppedMessageGeneration),

            Self::Unknown(_) => None,
        }
    }

    fn record(self, slot: &mut Option<Self>) -> Result<(), UpdateEventError> {
        if let (Some(first), Some(second)) = (slot.and_then(Self::kind), self.kind()) {
            return Err(UpdateEventError::Multiple { first, second });
        }
        *slot = Some(self);
        Ok(())
    }
}

impl model::Update {
    /// Borrows the known payload, or all extension fields if no known payload exists.
    /// Additional top-level fields are preserved in `self.extra` in both cases.
    ///
    /// # Errors
    /// Returns [`UpdateEventError::Empty`] for an update without any payload and
    /// [`UpdateEventError::Multiple`] for two or more known payloads.
    pub fn event(&self) -> Result<UpdateEvent<'_>, UpdateEventError> {
        let mut found = None;
        if let Some(value) = &self.message {
            UpdateEvent::Message(value).record(&mut found)?;
        }
        if let Some(value) = &self.edited_message {
            UpdateEvent::EditedMessage(value).record(&mut found)?;
        }
        if let Some(value) = &self.channel_post {
            UpdateEvent::ChannelPost(value).record(&mut found)?;
        }
        if let Some(value) = &self.edited_channel_post {
            UpdateEvent::EditedChannelPost(value).record(&mut found)?;
        }
        if let Some(value) = &self.business_connection {
            UpdateEvent::BusinessConnection(value).record(&mut found)?;
        }
        if let Some(value) = &self.business_message {
            UpdateEvent::BusinessMessage(value).record(&mut found)?;
        }
        if let Some(value) = &self.edited_business_message {
            UpdateEvent::EditedBusinessMessage(value).record(&mut found)?;
        }
        if let Some(value) = &self.deleted_business_messages {
            UpdateEvent::DeletedBusinessMessages(value).record(&mut found)?;
        }
        if let Some(value) = &self.guest_message {
            UpdateEvent::GuestMessage(value).record(&mut found)?;
        }
        if let Some(value) = &self.message_reaction {
            UpdateEvent::MessageReaction(value).record(&mut found)?;
        }
        if let Some(value) = &self.message_reaction_count {
            UpdateEvent::MessageReactionCount(value).record(&mut found)?;
        }
        if let Some(value) = &self.inline_query {
            UpdateEvent::InlineQuery(value).record(&mut found)?;
        }
        if let Some(value) = &self.chosen_inline_result {
            UpdateEvent::ChosenInlineResult(value).record(&mut found)?;
        }
        if let Some(value) = &self.callback_query {
            UpdateEvent::CallbackQuery(value).record(&mut found)?;
        }
        if let Some(value) = &self.widget_query {
            UpdateEvent::WidgetQuery(value).record(&mut found)?;
        }
        if let Some(value) = &self.shared_widget_query {
            UpdateEvent::SharedWidgetQuery(value).record(&mut found)?;
        }
        if let Some(value) = &self.shipping_query {
            UpdateEvent::ShippingQuery(value).record(&mut found)?;
        }
        if let Some(value) = &self.pre_checkout_query {
            UpdateEvent::PreCheckoutQuery(value).record(&mut found)?;
        }
        if let Some(value) = &self.purchased_paid_media {
            UpdateEvent::PurchasedPaidMedia(value).record(&mut found)?;
        }
        if let Some(value) = &self.poll {
            UpdateEvent::Poll(value).record(&mut found)?;
        }
        if let Some(value) = &self.poll_answer {
            UpdateEvent::PollAnswer(value).record(&mut found)?;
        }
        if let Some(value) = &self.my_chat_member {
            UpdateEvent::MyChatMember(value).record(&mut found)?;
        }
        if let Some(value) = &self.chat_member {
            UpdateEvent::ChatMember(value).record(&mut found)?;
        }
        if let Some(value) = &self.chat_join_request {
            UpdateEvent::ChatJoinRequest(value).record(&mut found)?;
        }
        if let Some(value) = &self.chat_boost {
            UpdateEvent::ChatBoost(value).record(&mut found)?;
        }
        if let Some(value) = &self.removed_chat_boost {
            UpdateEvent::RemovedChatBoost(value).record(&mut found)?;
        }
        if let Some(value) = &self.managed_bot {
            UpdateEvent::ManagedBot(value).record(&mut found)?;
        }
        if let Some(value) = &self.subscription {
            UpdateEvent::Subscription(value).record(&mut found)?;
        }
        if let Some(value) = &self.stopped_message_generation {
            UpdateEvent::StoppedMessageGeneration(value).record(&mut found)?;
        }

        match found {
            Some(event) => Ok(event),
            None if self.extra.is_empty() => Err(UpdateEventError::Empty),
            None => Ok(UpdateEvent::Unknown(&self.extra)),
        }
    }
}

/// An update that cannot be interpreted as a single event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateEventError {
    /// Only the update identifier was supplied.
    Empty,
    /// Two or more known payloads were supplied, in specification order.
    Multiple {
        /// First known field.
        first: UpdateKind,
        /// Conflicting known field.
        second: UpdateKind,
    },
}

impl fmt::Display for UpdateEventError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("update has no event payload"),
            Self::Multiple { first, second } => {
                write!(
                    f,
                    "update has conflicting event fields `{first}` and `{second}`"
                )
            }
        }
    }
}

impl Error for UpdateEventError {}
