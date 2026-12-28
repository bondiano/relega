//! Typed requests generated from `codegen/api.json` (Bot API 10.5).
//! Do not edit by hand. Run `cargo relega codegen` to regenerate.
#![allow(clippy::doc_markdown)]

use crate::{FileSource, InputFile, Request, validate};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use relega_types::{ChatId, model};
use serde::Serialize;

/// Telegram Bot API version used to generate the client bindings.
pub const BOT_API_VERSION: &str = "Bot API 10.5";

pub(crate) const NESTED_FILE_KEYS: &[&str] = &[
    "animation",
    "cover",
    "media",
    "photo",
    "sticker",
    "thumbnail",
    "video",
];

/// `(method, parse_mode_field, entities_field)` tuples derived from the Bot API contract.
#[allow(dead_code)]
pub(crate) const PARSE_MODE_FIELDS: &[(&str, &str, &str)] = &[
    ("copyMessage", "parse_mode", "caption_entities"),
    (
        "editEphemeralMessageCaption",
        "parse_mode",
        "caption_entities",
    ),
    ("editEphemeralMessageText", "parse_mode", "entities"),
    ("editMessageCaption", "parse_mode", "caption_entities"),
    ("editMessageText", "parse_mode", "entities"),
    ("editStory", "parse_mode", "caption_entities"),
    (
        "giftPremiumSubscription",
        "text_parse_mode",
        "text_entities",
    ),
    ("postStory", "parse_mode", "caption_entities"),
    ("sendAnimation", "parse_mode", "caption_entities"),
    ("sendAudio", "parse_mode", "caption_entities"),
    ("sendDocument", "parse_mode", "caption_entities"),
    ("sendGift", "text_parse_mode", "text_entities"),
    ("sendLivePhoto", "parse_mode", "caption_entities"),
    ("sendMessage", "parse_mode", "entities"),
    ("sendMessageDraft", "parse_mode", "entities"),
    ("sendPaidMedia", "parse_mode", "caption_entities"),
    ("sendPhoto", "parse_mode", "caption_entities"),
    ("sendPoll", "question_parse_mode", "question_entities"),
    ("sendPoll", "explanation_parse_mode", "explanation_entities"),
    ("sendPoll", "description_parse_mode", "description_entities"),
    ("sendSharedWidget", "parse_mode", "caption_entities"),
    ("sendVideo", "parse_mode", "caption_entities"),
    ("sendVoice", "parse_mode", "caption_entities"),
    ("sendWidget", "parse_mode", "caption_entities"),
    (
        "verifyChat",
        "custom_description_parse_mode",
        "custom_description_entities",
    ),
    (
        "verifyUser",
        "custom_description_parse_mode",
        "custom_description_entities",
    ),
];

#[allow(dead_code)]
pub(crate) const LINK_PREVIEW_METHODS: &[&str] =
    &["editEphemeralMessageText", "editMessageText", "sendMessage"];
#[allow(dead_code)]
pub(crate) const PROTECT_CONTENT_METHODS: &[&str] = &[
    "copyMessage",
    "copyMessages",
    "forwardMessage",
    "forwardMessages",
    "postStory",
    "repostStory",
    "sendAnimation",
    "sendAudio",
    "sendChecklist",
    "sendContact",
    "sendDice",
    "sendDocument",
    "sendGame",
    "sendInvoice",
    "sendLivePhoto",
    "sendLocation",
    "sendMediaGroup",
    "sendMessage",
    "sendPaidMedia",
    "sendPhoto",
    "sendPoll",
    "sendRichMessage",
    "sendSharedWidget",
    "sendSticker",
    "sendVenue",
    "sendVideo",
    "sendVideoNote",
    "sendVoice",
    "sendWidget",
];
#[allow(dead_code)]
pub(crate) const DISABLE_NOTIFICATION_METHODS: &[&str] = &[
    "copyMessage",
    "copyMessages",
    "forwardMessage",
    "forwardMessages",
    "pinChatMessage",
    "sendAnimation",
    "sendAudio",
    "sendChecklist",
    "sendContact",
    "sendDice",
    "sendDocument",
    "sendGame",
    "sendInvoice",
    "sendLivePhoto",
    "sendLocation",
    "sendMediaGroup",
    "sendMessage",
    "sendPaidMedia",
    "sendPhoto",
    "sendPoll",
    "sendRichMessage",
    "sendSharedWidget",
    "sendSticker",
    "sendVenue",
    "sendVideo",
    "sendVideoNote",
    "sendVoice",
    "sendWidget",
];
#[allow(dead_code)]
pub(crate) const ALLOW_PAID_BROADCAST_METHODS: &[&str] = &[
    "copyMessage",
    "sendAnimation",
    "sendAudio",
    "sendContact",
    "sendDice",
    "sendDocument",
    "sendGame",
    "sendInvoice",
    "sendLivePhoto",
    "sendLocation",
    "sendMediaGroup",
    "sendMessage",
    "sendPaidMedia",
    "sendPhoto",
    "sendPoll",
    "sendRichMessage",
    "sendSharedWidget",
    "sendSticker",
    "sendVenue",
    "sendVideo",
    "sendVideoNote",
    "sendVoice",
    "sendWidget",
];

/// [`addStickerToSet`](https://core.telegram.org/bots/api#addstickertoset).
///
/// Use this method to add a new sticker to a set created by the bot. Emoji sticker sets can have up to 200 stickers. Other sticker sets can have up to 120 stickers. Returns True on success.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct AddStickerToSet {
    /// User identifier of sticker set owner
    pub user_id: i64,
    /// Sticker set name
    pub name: String,
    /// A JSON-serialized object with information about the added sticker. If exactly the same sticker had already been added to the set, then the set isn't changed.
    pub sticker: model::InputSticker,
}

impl AddStickerToSet {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64, name: impl Into<String>, sticker: model::InputSticker) -> Self {
        Self {
            user_id,
            name: name.into(),
            sticker,
        }
    }
}

impl Request for AddStickerToSet {
    const METHOD: &'static str = "addStickerToSet";
    type Output = bool;
}

/// [`answerCallbackQuery`](https://core.telegram.org/bots/api#answercallbackquery).
///
/// Use this method to send answers to callback queries sent from inline keyboards or rich messages. The answer will be displayed to the user as a notification at the top of the chat screen or as an alert. On success, True is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct AnswerCallbackQuery {
    /// Unique identifier for the query to be answered
    pub callback_query_id: String,
    /// Text of the notification. If not specified, nothing will be shown to the user, 0-200 characters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// If True, an alert will be shown by the client instead of a notification at the top of the chat screen. Defaults to False.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_alert: Option<bool>,
    /// URL that will be opened by the user's client. If you have created a Game and accepted the conditions via @BotFather, specify the URL that opens your game - note that this will only work if the query comes from a callback_game button. Otherwise, you may use links like t.me/your_bot?start=XXXX that open your bot with a parameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The maximum amount of time in seconds that the result of the callback query may be cached client-side. Defaults to 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_time: Option<i64>,
}

impl AnswerCallbackQuery {
    /// Construct a value with only the required fields set.
    pub fn new(callback_query_id: impl Into<String>) -> Self {
        Self {
            callback_query_id: callback_query_id.into(),
            text: None,
            show_alert: None,
            url: None,
            cache_time: None,
        }
    }
    /// Set [`Self::text`].
    #[must_use]
    pub fn text(mut self, value: impl Into<String>) -> Self {
        self.text = Some(value.into());
        self
    }
    /// Set [`Self::show_alert`].
    #[must_use]
    pub fn show_alert(mut self, value: bool) -> Self {
        self.show_alert = Some(value);
        self
    }
    /// Set [`Self::url`].
    #[must_use]
    pub fn url(mut self, value: impl Into<String>) -> Self {
        self.url = Some(value.into());
        self
    }
    /// Set [`Self::cache_time`].
    #[must_use]
    pub fn cache_time(mut self, value: i64) -> Self {
        self.cache_time = Some(value);
        self
    }
}

impl Request for AnswerCallbackQuery {
    const METHOD: &'static str = "answerCallbackQuery";
    type Output = bool;
}

/// [`answerChatJoinRequestQuery`](https://core.telegram.org/bots/api#answerchatjoinrequestquery).
///
/// Use this method to process a received chat join request query. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct AnswerChatJoinRequestQuery {
    /// Unique identifier of the join request query
    pub chat_join_request_query_id: String,
    /// Result of the query. Must be either "approve" to allow the user to join the chat, "decline" to disallow the user to join the chat, or "queue" to leave the decision to other administrators.
    pub result: String,
}

impl AnswerChatJoinRequestQuery {
    /// Construct a value with only the required fields set.
    pub fn new(chat_join_request_query_id: impl Into<String>, result: impl Into<String>) -> Self {
        Self {
            chat_join_request_query_id: chat_join_request_query_id.into(),
            result: result.into(),
        }
    }
}

impl Request for AnswerChatJoinRequestQuery {
    const METHOD: &'static str = "answerChatJoinRequestQuery";
    type Output = bool;
}

/// [`answerGuestQuery`](https://core.telegram.org/bots/api#answerguestquery).
///
/// Use this method to reply to a received guest message. On success, a SentGuestMessage object is returned.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct AnswerGuestQuery {
    /// Unique identifier for the query to be answered
    pub guest_query_id: String,
    /// A JSON-serialized object describing the message to be sent
    pub result: model::InlineQueryResult,
}

impl AnswerGuestQuery {
    /// Construct a value with only the required fields set.
    pub fn new(guest_query_id: impl Into<String>, result: model::InlineQueryResult) -> Self {
        Self {
            guest_query_id: guest_query_id.into(),
            result,
        }
    }
}

impl Request for AnswerGuestQuery {
    const METHOD: &'static str = "answerGuestQuery";
    type Output = model::SentGuestMessage;
}

/// [`answerInlineQuery`](https://core.telegram.org/bots/api#answerinlinequery).
///
/// Use this method to send answers to an inline query. On success, True is returned.
///
/// No more than 50 results per query are allowed.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct AnswerInlineQuery {
    /// Unique identifier for the answered query
    pub inline_query_id: String,
    /// A JSON-serialized Array of results for the inline query
    pub results: Vec<model::InlineQueryResult>,
    /// The maximum amount of time in seconds that the result of the inline query may be cached on the server. Defaults to 300.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_time: Option<i64>,
    /// Pass True if results may be cached on the server side only for the user that sent the query. By default, results may be returned to any user who sends the same query.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_personal: Option<bool>,
    /// Pass the offset that a client should send in the next query with the same text to receive more results. Pass an empty string if there are no more results or if you don't support pagination. Offset length can't exceed 64 bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<String>,
    /// A JSON-serialized object describing a button to be shown above inline query results
    #[serde(skip_serializing_if = "Option::is_none")]
    pub button: Option<model::InlineQueryResultsButton>,
}

impl AnswerInlineQuery {
    /// Construct a value with only the required fields set.
    pub fn new(inline_query_id: impl Into<String>, results: Vec<model::InlineQueryResult>) -> Self {
        Self {
            inline_query_id: inline_query_id.into(),
            results,
            cache_time: None,
            is_personal: None,
            next_offset: None,
            button: None,
        }
    }
    /// Set [`Self::cache_time`].
    #[must_use]
    pub fn cache_time(mut self, value: i64) -> Self {
        self.cache_time = Some(value);
        self
    }
    /// Set [`Self::is_personal`].
    #[must_use]
    pub fn is_personal(mut self, value: bool) -> Self {
        self.is_personal = Some(value);
        self
    }
    /// Set [`Self::next_offset`].
    #[must_use]
    pub fn next_offset(mut self, value: impl Into<String>) -> Self {
        self.next_offset = Some(value.into());
        self
    }
    /// Set [`Self::button`].
    #[must_use]
    pub fn button(mut self, value: model::InlineQueryResultsButton) -> Self {
        self.button = Some(value);
        self
    }
}

impl Request for AnswerInlineQuery {
    const METHOD: &'static str = "answerInlineQuery";
    type Output = bool;
    fn validate(&self) -> Result<(), &'static str> {
        validate::inline_query(&self.results)
    }
}

/// [`answerPreCheckoutQuery`](https://core.telegram.org/bots/api#answerprecheckoutquery).
///
/// Once the user has confirmed their payment and shipping details, the Bot API sends the final confirmation in the form of an Update with the field pre_checkout_query. Use this method to respond to such pre-checkout queries. On success, True is returned. Note: The Bot API must receive an answer within 10 seconds after the pre-checkout query was sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct AnswerPreCheckoutQuery {
    /// Unique identifier for the query to be answered
    pub pre_checkout_query_id: String,
    /// Specify True if everything is alright (goods are available, etc.) and the bot is ready to proceed with the order. Use False if there are any problems.
    pub ok: bool,
    /// Required if ok is False. Error message in human readable form that explains the reason for failure to proceed with the checkout (e.g. "Sorry, somebody just bought the last of our amazing black T-shirts while you were busy filling out your payment details. Please choose a different color or garment!"). Telegram will display this message to the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

impl AnswerPreCheckoutQuery {
    /// Construct a value with only the required fields set.
    pub fn new(pre_checkout_query_id: impl Into<String>, ok: bool) -> Self {
        Self {
            pre_checkout_query_id: pre_checkout_query_id.into(),
            ok,
            error_message: None,
        }
    }
    /// Set [`Self::error_message`].
    #[must_use]
    pub fn error_message(mut self, value: impl Into<String>) -> Self {
        self.error_message = Some(value.into());
        self
    }
}

impl Request for AnswerPreCheckoutQuery {
    const METHOD: &'static str = "answerPreCheckoutQuery";
    type Output = bool;
    fn validate(&self) -> Result<(), &'static str> {
        validate::pre_checkout_query(self.ok, self.error_message.as_deref())
    }
}

/// [`answerShippingQuery`](https://core.telegram.org/bots/api#answershippingquery).
///
/// If you sent an invoice requesting a shipping address and the parameter is_flexible was specified, the Bot API will send an Update with a shipping_query field to the bot. Use this method to reply to shipping queries. On success, True is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct AnswerShippingQuery {
    /// Unique identifier for the query to be answered
    pub shipping_query_id: String,
    /// Pass True if delivery to the specified address is possible and False if there are any problems (for example, if delivery to the specified address is not possible)
    pub ok: bool,
    /// Required if ok is True. A JSON-serialized Array of available shipping options.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shipping_options: Option<Vec<model::ShippingOption>>,
    /// Required if ok is False. Error message in human readable form that explains why it is impossible to complete the order (e.g. "Sorry, delivery to your desired address is unavailable"). Telegram will display this message to the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

impl AnswerShippingQuery {
    /// Construct a value with only the required fields set.
    pub fn new(shipping_query_id: impl Into<String>, ok: bool) -> Self {
        Self {
            shipping_query_id: shipping_query_id.into(),
            ok,
            shipping_options: None,
            error_message: None,
        }
    }
    /// Set [`Self::shipping_options`].
    #[must_use]
    pub fn shipping_options(mut self, value: Vec<model::ShippingOption>) -> Self {
        self.shipping_options = Some(value);
        self
    }
    /// Set [`Self::error_message`].
    #[must_use]
    pub fn error_message(mut self, value: impl Into<String>) -> Self {
        self.error_message = Some(value.into());
        self
    }
}

impl Request for AnswerShippingQuery {
    const METHOD: &'static str = "answerShippingQuery";
    type Output = bool;
    fn validate(&self) -> Result<(), &'static str> {
        validate::shipping_query(
            self.ok,
            self.shipping_options.as_deref(),
            self.error_message.as_deref(),
        )
    }
}

/// [`answerWebAppQuery`](https://core.telegram.org/bots/api#answerwebappquery).
///
/// Use this method to set the result of an interaction with a Web App and send a corresponding message on behalf of the user to the chat from which the query originated. On success, a SentWebAppMessage object is returned.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct AnswerWebAppQuery {
    /// Unique identifier for the query to be answered
    pub web_app_query_id: String,
    /// A JSON-serialized object describing the message to be sent
    pub result: model::InlineQueryResult,
}

impl AnswerWebAppQuery {
    /// Construct a value with only the required fields set.
    pub fn new(web_app_query_id: impl Into<String>, result: model::InlineQueryResult) -> Self {
        Self {
            web_app_query_id: web_app_query_id.into(),
            result,
        }
    }
}

impl Request for AnswerWebAppQuery {
    const METHOD: &'static str = "answerWebAppQuery";
    type Output = model::SentWebAppMessage;
}

/// [`answerWidgetQuery`](https://core.telegram.org/bots/api#answerwidgetquery).
///
/// Use this method to send an answer to a query from a widget. The query must be answered within 15 seconds. The answer is received only by the widget that sent the query and doesn't change data of the widget; use editMessageWidgetData or editSharedWidgetData to change it. On success, True is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct AnswerWidgetQuery {
    /// Unique identifier for the query to be answered
    pub widget_query_id: String,
    /// Data to be returned to the widget, 0-1024 bytes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}

impl AnswerWidgetQuery {
    /// Construct a value with only the required fields set.
    pub fn new(widget_query_id: impl Into<String>) -> Self {
        Self {
            widget_query_id: widget_query_id.into(),
            data: None,
        }
    }
    /// Set [`Self::data`].
    #[must_use]
    pub fn data(mut self, value: impl Into<String>) -> Self {
        self.data = Some(value.into());
        self
    }
}

impl Request for AnswerWidgetQuery {
    const METHOD: &'static str = "answerWidgetQuery";
    type Output = bool;
}

/// [`approveChatJoinRequest`](https://core.telegram.org/bots/api#approvechatjoinrequest).
///
/// Use this method to approve a chat join request. The bot must be an administrator in the chat for this to work and must have the can_invite_users administrator right. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct ApproveChatJoinRequest {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier of the target user
    pub user_id: i64,
}

impl ApproveChatJoinRequest {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, user_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            user_id,
        }
    }
}

impl Request for ApproveChatJoinRequest {
    const METHOD: &'static str = "approveChatJoinRequest";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`approveSuggestedPost`](https://core.telegram.org/bots/api#approvesuggestedpost).
///
/// Use this method to approve a suggested post in a direct messages chat. The bot must have the 'can_post_messages' administrator right in the corresponding channel chat. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct ApproveSuggestedPost {
    /// Unique identifier for the target direct messages chat
    pub chat_id: i64,
    /// Identifier of a suggested post message to approve
    pub message_id: i64,
    /// Point in time (Unix timestamp) when the post is expected to be published; omit if the date has already been specified when the suggested post was created. If specified, then the date must be not more than 2678400 seconds (30 days) in the future.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_date: Option<i64>,
}

impl ApproveSuggestedPost {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: i64, message_id: i64) -> Self {
        Self {
            chat_id,
            message_id,
            send_date: None,
        }
    }
    /// Set [`Self::send_date`].
    #[must_use]
    pub fn send_date(mut self, value: i64) -> Self {
        self.send_date = Some(value);
        self
    }
}

impl Request for ApproveSuggestedPost {
    const METHOD: &'static str = "approveSuggestedPost";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        Some(self.chat_id)
    }
}

/// [`banChatMember`](https://core.telegram.org/bots/api#banchatmember).
///
/// Use this method to ban a user in a group, a supergroup or a channel. In the case of supergroups and channels, the user will not be able to return to the chat on their own using invite links, etc., unless unbanned first. The bot must be an administrator in the chat for this to work and must have the appropriate administrator rights. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct BanChatMember {
    /// Unique identifier for the target group or username of the target supergroup or channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier of the target user
    pub user_id: i64,
    /// Date when the user will be unbanned; Unix time. If user is banned for more than 366 days or less than 30 seconds from the current time they are considered to be banned forever. Applied for supergroups and channels only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until_date: Option<i64>,
    /// Pass True to delete all messages from the chat for the user that is being removed. If False, the user will be able to see messages in the group that were sent before the user was removed. Always True for supergroups and channels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revoke_messages: Option<bool>,
}

impl BanChatMember {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, user_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            user_id,
            until_date: None,
            revoke_messages: None,
        }
    }
    /// Set [`Self::until_date`].
    #[must_use]
    pub fn until_date(mut self, value: i64) -> Self {
        self.until_date = Some(value);
        self
    }
    /// Set [`Self::revoke_messages`].
    #[must_use]
    pub fn revoke_messages(mut self, value: bool) -> Self {
        self.revoke_messages = Some(value);
        self
    }
}

impl Request for BanChatMember {
    const METHOD: &'static str = "banChatMember";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`banChatSenderChat`](https://core.telegram.org/bots/api#banchatsenderchat).
///
/// Use this method to ban a channel chat in a supergroup or a channel. Until the chat is unbanned, the owner of the banned chat won't be able to send messages on behalf of any of their channels. The bot must be an administrator in the supergroup or channel for this to work and must have the appropriate administrator rights. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct BanChatSenderChat {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier of the target sender chat
    pub sender_chat_id: i64,
}

impl BanChatSenderChat {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, sender_chat_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            sender_chat_id,
        }
    }
}

impl Request for BanChatSenderChat {
    const METHOD: &'static str = "banChatSenderChat";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`close`](https://core.telegram.org/bots/api#close).
///
/// Use this method to close the bot instance before moving it from one local server to another. You need to delete the webhook before calling this method to ensure that the bot isn't launched again after server restart. The method will return error 429 in the first 10 minutes after the bot is launched. Returns True on success. Requires no parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct Close {}

impl Close {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl Request for Close {
    const METHOD: &'static str = "close";
    type Output = bool;
}

/// [`closeForumTopic`](https://core.telegram.org/bots/api#closeforumtopic).
///
/// Use this method to close an open topic in a forum supergroup chat. The bot must be an administrator in the chat for this to work and must have the can_manage_topics administrator rights, unless it is the creator of the topic. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct CloseForumTopic {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread of the forum topic
    pub message_thread_id: i64,
}

impl CloseForumTopic {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, message_thread_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_thread_id,
        }
    }
}

impl Request for CloseForumTopic {
    const METHOD: &'static str = "closeForumTopic";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`closeGeneralForumTopic`](https://core.telegram.org/bots/api#closegeneralforumtopic).
///
/// Use this method to close an open 'General' topic in a forum supergroup chat. The bot must be an administrator in the chat for this to work and must have the can_manage_topics administrator rights. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct CloseGeneralForumTopic {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
}

impl CloseGeneralForumTopic {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl Request for CloseGeneralForumTopic {
    const METHOD: &'static str = "closeGeneralForumTopic";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`convertGiftToStars`](https://core.telegram.org/bots/api#convertgifttostars).
///
/// Converts a given regular gift to Telegram Stars. Requires the can_convert_gifts_to_stars business bot right. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct ConvertGiftToStars {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// Unique identifier of the regular gift that should be converted to Telegram Stars
    pub owned_gift_id: String,
}

impl ConvertGiftToStars {
    /// Construct a value with only the required fields set.
    pub fn new(
        business_connection_id: impl Into<String>,
        owned_gift_id: impl Into<String>,
    ) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            owned_gift_id: owned_gift_id.into(),
        }
    }
}

impl Request for ConvertGiftToStars {
    const METHOD: &'static str = "convertGiftToStars";
    type Output = bool;
}

/// One of the Bot API alternatives for `reply_markup`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[serde(untagged)]
pub enum ReplyMarkup {
    /// A [`model::InlineKeyboardMarkup`].
    InlineKeyboardMarkup(model::InlineKeyboardMarkup),
    /// A [`model::ReplyKeyboardMarkup`].
    ReplyKeyboardMarkup(model::ReplyKeyboardMarkup),
    /// A [`model::ReplyKeyboardRemove`].
    ReplyKeyboardRemove(model::ReplyKeyboardRemove),
    /// A [`model::ForceReply`].
    ForceReply(model::ForceReply),
}
impl From<model::InlineKeyboardMarkup> for ReplyMarkup {
    fn from(value: model::InlineKeyboardMarkup) -> Self {
        Self::InlineKeyboardMarkup(value)
    }
}
impl From<model::ReplyKeyboardMarkup> for ReplyMarkup {
    fn from(value: model::ReplyKeyboardMarkup) -> Self {
        Self::ReplyKeyboardMarkup(value)
    }
}
impl From<model::ReplyKeyboardRemove> for ReplyMarkup {
    fn from(value: model::ReplyKeyboardRemove) -> Self {
        Self::ReplyKeyboardRemove(value)
    }
}
impl From<model::ForceReply> for ReplyMarkup {
    fn from(value: model::ForceReply) -> Self {
        Self::ForceReply(value)
    }
}

/// [`copyMessage`](https://core.telegram.org/bots/api#copymessage).
///
/// Use this method to copy messages of any kind. Service messages, paid media messages, giveaway messages, giveaway winners messages, invoice messages, and widget messages can't be copied. A quiz poll can be copied only if the value of the field correct_option_ids is known to the bot. The method is analogous to the method forwardMessage, but the copied message doesn't have a link to the original message. Returns the MessageId of the sent message on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct CopyMessage {
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// Unique identifier for the chat where the original message was sent (or username of the target bot, supergroup, or channel in the format @username)
    pub from_chat_id: ChatId,
    /// Message identifier in the chat specified in from_chat_id
    pub message_id: i64,
    /// New start timestamp for the copied video in the message
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_start_timestamp: Option<i64>,
    /// New caption for media, 0-1024 characters after entities parsing. If not specified, the original caption is kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the new caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the new caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// Pass True if the caption must be shown above the message media. Ignored if a new caption isn't specified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; only available when copying to private chats
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl CopyMessage {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        from_chat_id: impl Into<ChatId>,
        message_id: i64,
    ) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_thread_id: None,
            direct_messages_topic_id: None,
            from_chat_id: from_chat_id.into(),
            message_id,
            video_start_timestamp: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::video_start_timestamp`].
    #[must_use]
    pub fn video_start_timestamp(mut self, value: i64) -> Self {
        self.video_start_timestamp = Some(value);
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for CopyMessage {
    const METHOD: &'static str = "copyMessage";
    type Output = model::MessageId;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
}

/// [`copyMessages`](https://core.telegram.org/bots/api#copymessages).
///
/// Use this method to copy messages of any kind. If some of the specified messages can't be found or copied, they are skipped. Service messages, paid media messages, giveaway messages, giveaway winners messages, invoice messages, and widget messages can't be copied. A quiz poll can be copied only if the value of the field correct_option_ids is known to the bot. The method is analogous to the method forwardMessages, but the copied messages don't have a link to the original message. Album grouping is kept for copied messages. On success, an Array of MessageId of the sent messages is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct CopyMessages {
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the messages will be sent; required if the messages are sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// Unique identifier for the chat where the original messages were sent (or username of the target bot, supergroup, or channel in the format @username)
    pub from_chat_id: ChatId,
    /// A JSON-serialized list of 1-100 identifiers of messages in the chat from_chat_id to copy. The identifiers must be specified in a strictly increasing order.
    pub message_ids: Vec<i64>,
    /// Sends the messages silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent messages from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to copy the messages without their captions
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remove_caption: Option<bool>,
}

impl CopyMessages {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        from_chat_id: impl Into<ChatId>,
        message_ids: Vec<i64>,
    ) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_thread_id: None,
            direct_messages_topic_id: None,
            from_chat_id: from_chat_id.into(),
            message_ids,
            disable_notification: None,
            protect_content: None,
            remove_caption: None,
        }
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::remove_caption`].
    #[must_use]
    pub fn remove_caption(mut self, value: bool) -> Self {
        self.remove_caption = Some(value);
        self
    }
}

impl Request for CopyMessages {
    const METHOD: &'static str = "copyMessages";
    type Output = Vec<model::MessageId>;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`createChatInviteLink`](https://core.telegram.org/bots/api#createchatinvitelink).
///
/// Use this method to create an additional invite link for a chat. The bot must be an administrator in the chat for this to work and must have the appropriate administrator rights. The link can be revoked using the method revokeChatInviteLink. Returns the new invite link as ChatInviteLink object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct CreateChatInviteLink {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// Invite link name; 0-32 characters
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Point in time (Unix timestamp) when the link will expire
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expire_date: Option<i64>,
    /// The maximum number of users that can be members of the chat simultaneously after joining the chat via this invite link; 1-99999
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member_limit: Option<i64>,
    /// True, if users joining the chat via the link need to be approved by chat administrators. If True, member_limit can't be specified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creates_join_request: Option<bool>,
}

impl CreateChatInviteLink {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
            name: None,
            expire_date: None,
            member_limit: None,
            creates_join_request: None,
        }
    }
    /// Set [`Self::name`].
    #[must_use]
    pub fn name(mut self, value: impl Into<String>) -> Self {
        self.name = Some(value.into());
        self
    }
    /// Set [`Self::expire_date`].
    #[must_use]
    pub fn expire_date(mut self, value: i64) -> Self {
        self.expire_date = Some(value);
        self
    }
    /// Set [`Self::member_limit`].
    #[must_use]
    pub fn member_limit(mut self, value: i64) -> Self {
        self.member_limit = Some(value);
        self
    }
    /// Set [`Self::creates_join_request`].
    #[must_use]
    pub fn creates_join_request(mut self, value: bool) -> Self {
        self.creates_join_request = Some(value);
        self
    }
}

impl Request for CreateChatInviteLink {
    const METHOD: &'static str = "createChatInviteLink";
    type Output = model::ChatInviteLink;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`createChatSubscriptionInviteLink`](https://core.telegram.org/bots/api#createchatsubscriptioninvitelink).
///
/// Use this method to create a subscription invite link for a channel chat. The bot must have the can_invite_users administrator rights. The link can be edited using the method editChatSubscriptionInviteLink or revoked using the method revokeChatInviteLink. Returns the new invite link as a ChatInviteLink object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct CreateChatSubscriptionInviteLink {
    /// Unique identifier for the target channel chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// Invite link name; 0-32 characters
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The number of seconds the subscription will be active for before the next payment. Currently, it must always be 2592000 (30 days).
    pub subscription_period: i64,
    /// The amount of Telegram Stars a user must pay initially and after each subsequent subscription period to be a member of the chat; 1-10000
    pub subscription_price: i64,
}

impl CreateChatSubscriptionInviteLink {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        subscription_period: i64,
        subscription_price: i64,
    ) -> Self {
        Self {
            chat_id: chat_id.into(),
            name: None,
            subscription_period,
            subscription_price,
        }
    }
    /// Set [`Self::name`].
    #[must_use]
    pub fn name(mut self, value: impl Into<String>) -> Self {
        self.name = Some(value.into());
        self
    }
}

impl Request for CreateChatSubscriptionInviteLink {
    const METHOD: &'static str = "createChatSubscriptionInviteLink";
    type Output = model::ChatInviteLink;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`createForumTopic`](https://core.telegram.org/bots/api#createforumtopic).
///
/// Use this method to create a topic in a forum supergroup chat or a private chat with a user. In the case of a supergroup chat the bot must be an administrator in the chat for this to work and must have the can_manage_topics administrator right. In the case of a private chat, a link to the topic can be created in the format `https://t.me/<bot_username>/<message_thread_id>`; the link opens the topic only for the user. Returns information about the created topic as a ForumTopic object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct CreateForumTopic {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Topic name, 1-128 characters
    pub name: String,
    /// Color of the topic icon in RGB format. Currently, must be one of 7322096 (0x6FB9F0), 16766590 (0xFFD67E), 13338331 (0xCB86DB), 9367192 (0x8EEE98), 16749490 (0xFF93B2), or 16478047 (0xFB6F5F).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_color: Option<i64>,
    /// Unique identifier of the custom emoji shown as the topic icon. Use getForumTopicIconStickers to get all allowed custom emoji identifiers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_custom_emoji_id: Option<String>,
}

impl CreateForumTopic {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, name: impl Into<String>) -> Self {
        Self {
            chat_id: chat_id.into(),
            name: name.into(),
            icon_color: None,
            icon_custom_emoji_id: None,
        }
    }
    /// Set [`Self::icon_color`].
    #[must_use]
    pub fn icon_color(mut self, value: i64) -> Self {
        self.icon_color = Some(value);
        self
    }
    /// Set [`Self::icon_custom_emoji_id`].
    #[must_use]
    pub fn icon_custom_emoji_id(mut self, value: impl Into<String>) -> Self {
        self.icon_custom_emoji_id = Some(value.into());
        self
    }
}

impl Request for CreateForumTopic {
    const METHOD: &'static str = "createForumTopic";
    type Output = model::ForumTopic;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`createInvoiceLink`](https://core.telegram.org/bots/api#createinvoicelink).
///
/// Use this method to create a link for an invoice. Returns the created invoice link as String on success.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct CreateInvoiceLink {
    /// Unique identifier of the business connection on behalf of which the link will be created. For payments in Telegram Stars only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Product name, 1-32 characters
    pub title: String,
    /// Product description, 1-255 characters
    pub description: String,
    /// Bot-defined invoice payload, 1-128 bytes. This will not be displayed to the user, use it for your internal processes.
    pub payload: String,
    /// Payment provider token, obtained via @BotFather. Pass an empty string for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_token: Option<String>,
    /// Three-letter ISO 4217 currency code, see more on currencies. Pass "XTR" for payments in Telegram Stars.
    pub currency: String,
    /// Price breakdown, a JSON-serialized list of components (e.g. product price, tax, discount, delivery cost, delivery tax, bonus, etc.). Must contain exactly one item for payments in Telegram Stars.
    pub prices: Vec<model::LabeledPrice>,
    /// The number of seconds the subscription will be active for before the next payment. The currency must be set to "XTR" (Telegram Stars) if the parameter is used. Currently, it must always be 2592000 (30 days) if specified. Any number of subscriptions can be active for a given bot at the same time, including multiple concurrent subscriptions from the same user. Subscription price must no exceed 10000 Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_period: Option<i64>,
    /// The maximum accepted amount for tips in the smallest units of the currency (integer, not float/double). For example, for a maximum tip of US$ 1.45 pass max_tip_amount = 145. See the exp parameter in currencies.json, it shows the number of digits past the decimal point for each currency (2 for the majority of currencies). Defaults to 0. Not supported for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tip_amount: Option<i64>,
    /// A JSON-serialized Array of suggested amounts of tips in the smallest units of the currency (integer, not float/double). At most 4 suggested tip amounts can be specified. The suggested tip amounts must be positive, passed in a strictly increased order and must not exceed max_tip_amount.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_tip_amounts: Option<Vec<i64>>,
    /// JSON-serialized data about the invoice, which will be shared with the payment provider. A detailed description of required fields should be provided by the payment provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_data: Option<String>,
    /// URL of the product photo for the invoice. Can be a photo of the goods or a marketing image for a service.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub photo_url: Option<String>,
    /// Photo size in bytes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub photo_size: Option<i64>,
    /// Photo width
    #[serde(skip_serializing_if = "Option::is_none")]
    pub photo_width: Option<i64>,
    /// Photo height
    #[serde(skip_serializing_if = "Option::is_none")]
    pub photo_height: Option<i64>,
    /// Pass True if you require the user's full name to complete the order. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_name: Option<bool>,
    /// Pass True if you require the user's phone number to complete the order. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_phone_number: Option<bool>,
    /// Pass True if you require the user's email address to complete the order. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_email: Option<bool>,
    /// Pass True if you require the user's shipping address to complete the order. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_shipping_address: Option<bool>,
    /// Pass True if the user's phone number should be sent to the provider. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_phone_number_to_provider: Option<bool>,
    /// Pass True if the user's email address should be sent to the provider. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_email_to_provider: Option<bool>,
    /// Pass True if the final price depends on the shipping method. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_flexible: Option<bool>,
}

impl fmt::Debug for CreateInvoiceLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateInvoiceLink").finish_non_exhaustive()
    }
}
impl CreateInvoiceLink {
    /// Construct a value with only the required fields set.
    pub fn new(
        title: impl Into<String>,
        description: impl Into<String>,
        payload: impl Into<String>,
        currency: impl Into<String>,
        prices: Vec<model::LabeledPrice>,
    ) -> Self {
        Self {
            business_connection_id: None,
            title: title.into(),
            description: description.into(),
            payload: payload.into(),
            provider_token: None,
            currency: currency.into(),
            prices,
            subscription_period: None,
            max_tip_amount: None,
            suggested_tip_amounts: None,
            provider_data: None,
            photo_url: None,
            photo_size: None,
            photo_width: None,
            photo_height: None,
            need_name: None,
            need_phone_number: None,
            need_email: None,
            need_shipping_address: None,
            send_phone_number_to_provider: None,
            send_email_to_provider: None,
            is_flexible: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::provider_token`].
    #[must_use]
    pub fn provider_token(mut self, value: impl Into<String>) -> Self {
        self.provider_token = Some(value.into());
        self
    }
    /// Set [`Self::subscription_period`].
    #[must_use]
    pub fn subscription_period(mut self, value: i64) -> Self {
        self.subscription_period = Some(value);
        self
    }
    /// Set [`Self::max_tip_amount`].
    #[must_use]
    pub fn max_tip_amount(mut self, value: i64) -> Self {
        self.max_tip_amount = Some(value);
        self
    }
    /// Set [`Self::suggested_tip_amounts`].
    #[must_use]
    pub fn suggested_tip_amounts(mut self, value: Vec<i64>) -> Self {
        self.suggested_tip_amounts = Some(value);
        self
    }
    /// Set [`Self::provider_data`].
    #[must_use]
    pub fn provider_data(mut self, value: impl Into<String>) -> Self {
        self.provider_data = Some(value.into());
        self
    }
    /// Set [`Self::photo_url`].
    #[must_use]
    pub fn photo_url(mut self, value: impl Into<String>) -> Self {
        self.photo_url = Some(value.into());
        self
    }
    /// Set [`Self::photo_size`].
    #[must_use]
    pub fn photo_size(mut self, value: i64) -> Self {
        self.photo_size = Some(value);
        self
    }
    /// Set [`Self::photo_width`].
    #[must_use]
    pub fn photo_width(mut self, value: i64) -> Self {
        self.photo_width = Some(value);
        self
    }
    /// Set [`Self::photo_height`].
    #[must_use]
    pub fn photo_height(mut self, value: i64) -> Self {
        self.photo_height = Some(value);
        self
    }
    /// Set [`Self::need_name`].
    #[must_use]
    pub fn need_name(mut self, value: bool) -> Self {
        self.need_name = Some(value);
        self
    }
    /// Set [`Self::need_phone_number`].
    #[must_use]
    pub fn need_phone_number(mut self, value: bool) -> Self {
        self.need_phone_number = Some(value);
        self
    }
    /// Set [`Self::need_email`].
    #[must_use]
    pub fn need_email(mut self, value: bool) -> Self {
        self.need_email = Some(value);
        self
    }
    /// Set [`Self::need_shipping_address`].
    #[must_use]
    pub fn need_shipping_address(mut self, value: bool) -> Self {
        self.need_shipping_address = Some(value);
        self
    }
    /// Set [`Self::send_phone_number_to_provider`].
    #[must_use]
    pub fn send_phone_number_to_provider(mut self, value: bool) -> Self {
        self.send_phone_number_to_provider = Some(value);
        self
    }
    /// Set [`Self::send_email_to_provider`].
    #[must_use]
    pub fn send_email_to_provider(mut self, value: bool) -> Self {
        self.send_email_to_provider = Some(value);
        self
    }
    /// Set [`Self::is_flexible`].
    #[must_use]
    pub fn is_flexible(mut self, value: bool) -> Self {
        self.is_flexible = Some(value);
        self
    }
}

impl Request for CreateInvoiceLink {
    const METHOD: &'static str = "createInvoiceLink";
    type Output = String;
    fn validate(&self) -> Result<(), &'static str> {
        validate::invoice(&self.currency, self.provider_token.as_deref(), &self.prices)
    }
}

/// [`createNewStickerSet`](https://core.telegram.org/bots/api#createnewstickerset).
///
/// Use this method to create a new sticker set owned by a user. The bot will be able to edit the sticker set thus created. Returns True on success.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct CreateNewStickerSet {
    /// User identifier of created sticker set owner
    pub user_id: i64,
    /// Short name of sticker set, to be used in t.me/addstickers/ URLs (e.g., animals). Can contain only English letters, digits and underscores. Must begin with a letter, can't contain consecutive underscores and must end in "_by_`<bot_username>`". `<bot_username>` is case insensitive. 1-64 characters.
    pub name: String,
    /// Sticker set title, 1-64 characters
    pub title: String,
    /// A JSON-serialized list of 1-50 initial stickers to be added to the sticker set
    pub stickers: Vec<model::InputSticker>,
    /// Type of stickers in the set, pass "regular", "mask", or "custom_emoji". By default, a regular sticker set is created.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sticker_type: Option<String>,
    /// Pass True if stickers in the sticker set must be repainted to the color of text when used in messages, the accent color if used as emoji status, white on chat photos, or another appropriate color based on context; for custom emoji sticker sets only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs_repainting: Option<bool>,
}

impl CreateNewStickerSet {
    /// Construct a value with only the required fields set.
    pub fn new(
        user_id: i64,
        name: impl Into<String>,
        title: impl Into<String>,
        stickers: Vec<model::InputSticker>,
    ) -> Self {
        Self {
            user_id,
            name: name.into(),
            title: title.into(),
            stickers,
            sticker_type: None,
            needs_repainting: None,
        }
    }
    /// Set [`Self::sticker_type`].
    #[must_use]
    pub fn sticker_type(mut self, value: impl Into<String>) -> Self {
        self.sticker_type = Some(value.into());
        self
    }
    /// Set [`Self::needs_repainting`].
    #[must_use]
    pub fn needs_repainting(mut self, value: bool) -> Self {
        self.needs_repainting = Some(value);
        self
    }
}

impl Request for CreateNewStickerSet {
    const METHOD: &'static str = "createNewStickerSet";
    type Output = bool;
}

/// [`declineChatJoinRequest`](https://core.telegram.org/bots/api#declinechatjoinrequest).
///
/// Use this method to decline a chat join request. The bot must be an administrator in the chat for this to work and must have the can_invite_users administrator right. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeclineChatJoinRequest {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier of the target user
    pub user_id: i64,
}

impl DeclineChatJoinRequest {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, user_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            user_id,
        }
    }
}

impl Request for DeclineChatJoinRequest {
    const METHOD: &'static str = "declineChatJoinRequest";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`declineSuggestedPost`](https://core.telegram.org/bots/api#declinesuggestedpost).
///
/// Use this method to decline a suggested post in a direct messages chat. The bot must have the 'can_manage_direct_messages' administrator right in the corresponding channel chat. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeclineSuggestedPost {
    /// Unique identifier for the target direct messages chat
    pub chat_id: i64,
    /// Identifier of a suggested post message to decline
    pub message_id: i64,
    /// Comment for the creator of the suggested post; 0-128 characters
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

impl DeclineSuggestedPost {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: i64, message_id: i64) -> Self {
        Self {
            chat_id,
            message_id,
            comment: None,
        }
    }
    /// Set [`Self::comment`].
    #[must_use]
    pub fn comment(mut self, value: impl Into<String>) -> Self {
        self.comment = Some(value.into());
        self
    }
}

impl Request for DeclineSuggestedPost {
    const METHOD: &'static str = "declineSuggestedPost";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        Some(self.chat_id)
    }
}

/// [`deleteAllMessageReactions`](https://core.telegram.org/bots/api#deleteallmessagereactions).
///
/// Use this method to remove up to 10000 recent reactions in a group or a supergroup chat added by a given user or chat. The bot must have the 'can_delete_messages' administrator right in the chat. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteAllMessageReactions {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Identifier of the user whose reactions will be removed, if the reactions were added by a user
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<i64>,
    /// Identifier of the chat whose reactions will be removed, if the reactions were added by a chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor_chat_id: Option<i64>,
}

impl DeleteAllMessageReactions {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
            user_id: None,
            actor_chat_id: None,
        }
    }
    /// Set [`Self::user_id`].
    #[must_use]
    pub fn user_id(mut self, value: i64) -> Self {
        self.user_id = Some(value);
        self
    }
    /// Set [`Self::actor_chat_id`].
    #[must_use]
    pub fn actor_chat_id(mut self, value: i64) -> Self {
        self.actor_chat_id = Some(value);
        self
    }
}

impl Request for DeleteAllMessageReactions {
    const METHOD: &'static str = "deleteAllMessageReactions";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`deleteBusinessAccountGift`](https://core.telegram.org/bots/api#deletebusinessaccountgift).
///
/// Deletes a regular gift owned by a managed business account without receiving Telegram Stars for it. Requires the can_convert_gifts_to_stars business bot right. The gift can be deleted only if it isn't limited (the field total_count of the Gift is omitted) and wasn't refunded. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteBusinessAccountGift {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// Unique identifier of the regular gift that should be deleted
    pub owned_gift_id: String,
}

impl DeleteBusinessAccountGift {
    /// Construct a value with only the required fields set.
    pub fn new(
        business_connection_id: impl Into<String>,
        owned_gift_id: impl Into<String>,
    ) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            owned_gift_id: owned_gift_id.into(),
        }
    }
}

impl Request for DeleteBusinessAccountGift {
    const METHOD: &'static str = "deleteBusinessAccountGift";
    type Output = bool;
}

/// [`deleteBusinessMessages`](https://core.telegram.org/bots/api#deletebusinessmessages).
///
/// Delete messages on behalf of a business account. Requires the can_delete_sent_messages business bot right to delete messages sent by the bot itself, or the can_delete_all_messages business bot right to delete any message. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteBusinessMessages {
    /// Unique identifier of the business connection on behalf of which to delete the messages
    pub business_connection_id: String,
    /// A JSON-serialized list of 1-100 identifiers of messages to delete. All messages must be from the same chat. See deleteMessage for limitations on which messages can be deleted.
    pub message_ids: Vec<i64>,
}

impl DeleteBusinessMessages {
    /// Construct a value with only the required fields set.
    pub fn new(business_connection_id: impl Into<String>, message_ids: Vec<i64>) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            message_ids,
        }
    }
}

impl Request for DeleteBusinessMessages {
    const METHOD: &'static str = "deleteBusinessMessages";
    type Output = bool;
}

/// [`deleteChatPhoto`](https://core.telegram.org/bots/api#deletechatphoto).
///
/// Use this method to delete a chat photo. Photos can't be changed for private chats. The bot must be an administrator in the chat for this to work and must have the appropriate administrator rights. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteChatPhoto {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
}

impl DeleteChatPhoto {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl Request for DeleteChatPhoto {
    const METHOD: &'static str = "deleteChatPhoto";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`deleteChatStickerSet`](https://core.telegram.org/bots/api#deletechatstickerset).
///
/// Use this method to delete a group sticker set from a supergroup. The bot must be an administrator in the chat for this to work and must have the appropriate administrator rights. Use the field can_set_sticker_set optionally returned in getChat requests to check if the bot can use this method. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteChatStickerSet {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
}

impl DeleteChatStickerSet {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl Request for DeleteChatStickerSet {
    const METHOD: &'static str = "deleteChatStickerSet";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`deleteEphemeralMessage`](https://core.telegram.org/bots/api#deleteephemeralmessage).
///
/// Use this method to delete an ephemeral message. Note that it is not guaranteed that the user will receive the message deletion event, especially if they are offline. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteEphemeralMessage {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Identifier of the user who received the message
    pub receiver_user_id: i64,
    /// Identifier of the ephemeral message to delete
    pub ephemeral_message_id: i64,
}

impl DeleteEphemeralMessage {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        receiver_user_id: i64,
        ephemeral_message_id: i64,
    ) -> Self {
        Self {
            chat_id: chat_id.into(),
            receiver_user_id,
            ephemeral_message_id,
        }
    }
}

impl Request for DeleteEphemeralMessage {
    const METHOD: &'static str = "deleteEphemeralMessage";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`deleteForumTopic`](https://core.telegram.org/bots/api#deleteforumtopic).
///
/// Use this method to delete a forum topic along with all its messages in a forum supergroup chat or a private chat with a user. In the case of a supergroup chat the bot must be an administrator in the chat for this to work and must have the can_delete_messages administrator rights. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteForumTopic {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread of the forum topic
    pub message_thread_id: i64,
}

impl DeleteForumTopic {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, message_thread_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_thread_id,
        }
    }
}

impl Request for DeleteForumTopic {
    const METHOD: &'static str = "deleteForumTopic";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`deleteMessage`](https://core.telegram.org/bots/api#deletemessage).
///
/// Use this method to delete a message, including service messages, with the following limitations:
///
/// - A message can only be deleted if it was sent less than 48 hours ago.
///
/// - Service messages about a supergroup, channel, or forum topic creation can't be deleted.
///
/// - A dice message in a private chat can only be deleted if it was sent more than 24 hours ago.
///
/// - Bots can delete outgoing messages in private chats, groups, and supergroups.
///
/// - Bots can delete incoming messages in private chats.
///
/// - Bots granted can_post_messages permissions can delete outgoing messages in channels.
///
/// - If the bot is an administrator of a group, it can delete any message there.
///
/// - If the bot has can_delete_messages administrator right in a supergroup or a channel, it can delete any message there.
///
/// - If the bot has can_manage_direct_messages administrator right in a channel, it can delete any message in the corresponding direct messages chat.
///
/// Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteMessage {
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username
    pub chat_id: ChatId,
    /// Identifier of the message to delete
    pub message_id: i64,
}

impl DeleteMessage {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, message_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_id,
        }
    }
}

impl Request for DeleteMessage {
    const METHOD: &'static str = "deleteMessage";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`deleteMessageReaction`](https://core.telegram.org/bots/api#deletemessagereaction).
///
/// Use this method to remove a reaction from a message in a group or a supergroup chat. The bot must have the 'can_delete_messages' administrator right in the chat. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteMessageReaction {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Identifier of the target message
    pub message_id: i64,
    /// Identifier of the user whose reaction will be removed, if the reaction was added by a user
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<i64>,
    /// Identifier of the chat whose reaction will be removed, if the reaction was added by a chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor_chat_id: Option<i64>,
}

impl DeleteMessageReaction {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, message_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_id,
            user_id: None,
            actor_chat_id: None,
        }
    }
    /// Set [`Self::user_id`].
    #[must_use]
    pub fn user_id(mut self, value: i64) -> Self {
        self.user_id = Some(value);
        self
    }
    /// Set [`Self::actor_chat_id`].
    #[must_use]
    pub fn actor_chat_id(mut self, value: i64) -> Self {
        self.actor_chat_id = Some(value);
        self
    }
}

impl Request for DeleteMessageReaction {
    const METHOD: &'static str = "deleteMessageReaction";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`deleteMessages`](https://core.telegram.org/bots/api#deletemessages).
///
/// Use this method to delete multiple messages simultaneously. If some of the specified messages can't be found, they are skipped. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteMessages {
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username
    pub chat_id: ChatId,
    /// A JSON-serialized list of 1-100 identifiers of messages to delete. See deleteMessage for limitations on which messages can be deleted.
    pub message_ids: Vec<i64>,
}

impl DeleteMessages {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, message_ids: Vec<i64>) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_ids,
        }
    }
}

impl Request for DeleteMessages {
    const METHOD: &'static str = "deleteMessages";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`deleteMyCommands`](https://core.telegram.org/bots/api#deletemycommands).
///
/// Use this method to delete the list of the bot's commands for the given scope and user language. After deletion, higher level commands will be shown to affected users. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteMyCommands {
    /// A JSON-serialized object, describing scope of users for which the commands are relevant. Defaults to BotCommandScopeDefault.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<model::BotCommandScope>,
    /// A two-letter ISO 639-1 language code. If empty, commands will be applied to all users from the given scope, for whose language there are no dedicated commands.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String>,
}

impl DeleteMyCommands {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            scope: None,
            language_code: None,
        }
    }
    /// Set [`Self::scope`].
    #[must_use]
    pub fn scope(mut self, value: model::BotCommandScope) -> Self {
        self.scope = Some(value);
        self
    }
    /// Set [`Self::language_code`].
    #[must_use]
    pub fn language_code(mut self, value: impl Into<String>) -> Self {
        self.language_code = Some(value.into());
        self
    }
}

impl Request for DeleteMyCommands {
    const METHOD: &'static str = "deleteMyCommands";
    type Output = bool;
}

/// [`deleteStickerFromSet`](https://core.telegram.org/bots/api#deletestickerfromset).
///
/// Use this method to delete a sticker from a set created by the bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteStickerFromSet {
    /// File identifier of the sticker
    pub sticker: String,
}

impl DeleteStickerFromSet {
    /// Construct a value with only the required fields set.
    pub fn new(sticker: impl Into<String>) -> Self {
        Self {
            sticker: sticker.into(),
        }
    }
}

impl Request for DeleteStickerFromSet {
    const METHOD: &'static str = "deleteStickerFromSet";
    type Output = bool;
}

/// [`deleteStickerSet`](https://core.telegram.org/bots/api#deletestickerset).
///
/// Use this method to delete a sticker set that was created by the bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteStickerSet {
    /// Sticker set name
    pub name: String,
}

impl DeleteStickerSet {
    /// Construct a value with only the required fields set.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl Request for DeleteStickerSet {
    const METHOD: &'static str = "deleteStickerSet";
    type Output = bool;
}

/// [`deleteStory`](https://core.telegram.org/bots/api#deletestory).
///
/// Deletes a story previously posted by the bot on behalf of a managed business account. Requires the can_manage_stories business bot right. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteStory {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// Unique identifier of the story to delete
    pub story_id: i64,
}

impl DeleteStory {
    /// Construct a value with only the required fields set.
    pub fn new(business_connection_id: impl Into<String>, story_id: i64) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            story_id,
        }
    }
}

impl Request for DeleteStory {
    const METHOD: &'static str = "deleteStory";
    type Output = bool;
}

/// [`deleteWebhook`](https://core.telegram.org/bots/api#deletewebhook).
///
/// Use this method to remove webhook integration if you decide to switch back to getUpdates. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct DeleteWebhook {
    /// Pass True to drop all pending updates
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drop_pending_updates: Option<bool>,
}

impl DeleteWebhook {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            drop_pending_updates: None,
        }
    }
    /// Set [`Self::drop_pending_updates`].
    #[must_use]
    pub fn drop_pending_updates(mut self, value: bool) -> Self {
        self.drop_pending_updates = Some(value);
        self
    }
}

impl Request for DeleteWebhook {
    const METHOD: &'static str = "deleteWebhook";
    type Output = bool;
}

/// [`editChatInviteLink`](https://core.telegram.org/bots/api#editchatinvitelink).
///
/// Use this method to edit a non-primary invite link created by the bot. The bot must be an administrator in the chat for this to work and must have the appropriate administrator rights. Returns the edited invite link as a ChatInviteLink object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditChatInviteLink {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// The invite link to edit
    pub invite_link: String,
    /// Invite link name; 0-32 characters
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Point in time (Unix timestamp) when the link will expire
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expire_date: Option<i64>,
    /// The maximum number of users that can be members of the chat simultaneously after joining the chat via this invite link; 1-99999
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member_limit: Option<i64>,
    /// True, if users joining the chat via the link need to be approved by chat administrators. If True, member_limit can't be specified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creates_join_request: Option<bool>,
}

impl EditChatInviteLink {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, invite_link: impl Into<String>) -> Self {
        Self {
            chat_id: chat_id.into(),
            invite_link: invite_link.into(),
            name: None,
            expire_date: None,
            member_limit: None,
            creates_join_request: None,
        }
    }
    /// Set [`Self::name`].
    #[must_use]
    pub fn name(mut self, value: impl Into<String>) -> Self {
        self.name = Some(value.into());
        self
    }
    /// Set [`Self::expire_date`].
    #[must_use]
    pub fn expire_date(mut self, value: i64) -> Self {
        self.expire_date = Some(value);
        self
    }
    /// Set [`Self::member_limit`].
    #[must_use]
    pub fn member_limit(mut self, value: i64) -> Self {
        self.member_limit = Some(value);
        self
    }
    /// Set [`Self::creates_join_request`].
    #[must_use]
    pub fn creates_join_request(mut self, value: bool) -> Self {
        self.creates_join_request = Some(value);
        self
    }
}

impl Request for EditChatInviteLink {
    const METHOD: &'static str = "editChatInviteLink";
    type Output = model::ChatInviteLink;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`editChatSubscriptionInviteLink`](https://core.telegram.org/bots/api#editchatsubscriptioninvitelink).
///
/// Use this method to edit a subscription invite link created by the bot. The bot must have the can_invite_users administrator rights. Returns the edited invite link as a ChatInviteLink object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditChatSubscriptionInviteLink {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// The invite link to edit
    pub invite_link: String,
    /// Invite link name; 0-32 characters
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl EditChatSubscriptionInviteLink {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, invite_link: impl Into<String>) -> Self {
        Self {
            chat_id: chat_id.into(),
            invite_link: invite_link.into(),
            name: None,
        }
    }
    /// Set [`Self::name`].
    #[must_use]
    pub fn name(mut self, value: impl Into<String>) -> Self {
        self.name = Some(value.into());
        self
    }
}

impl Request for EditChatSubscriptionInviteLink {
    const METHOD: &'static str = "editChatSubscriptionInviteLink";
    type Output = model::ChatInviteLink;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`editEphemeralMessageCaption`](https://core.telegram.org/bots/api#editephemeralmessagecaption).
///
/// Use this method to edit the caption of an ephemeral message. Note that it is not guaranteed that the user will receive the message edit event, especially if they are offline. On success, True is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditEphemeralMessageCaption {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Identifier of the user who received the message
    pub receiver_user_id: i64,
    /// Identifier of the ephemeral message to edit
    pub ephemeral_message_id: i64,
    /// New caption of the message, 0-1024 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the message caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// Pass True if the caption must be shown above the message media. Supported only for animation, photo and video messages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// A JSON-serialized object for an inline keyboard
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl EditEphemeralMessageCaption {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        receiver_user_id: i64,
        ephemeral_message_id: i64,
    ) -> Self {
        Self {
            chat_id: chat_id.into(),
            receiver_user_id,
            ephemeral_message_id,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for EditEphemeralMessageCaption {
    const METHOD: &'static str = "editEphemeralMessageCaption";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`editEphemeralMessageMedia`](https://core.telegram.org/bots/api#editephemeralmessagemedia).
///
/// Use this method to edit the media of an ephemeral message. Note that it is not guaranteed that the user will receive the message edit event, especially if they are offline. On success, True is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditEphemeralMessageMedia {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Identifier of the user who received the message
    pub receiver_user_id: i64,
    /// Identifier of the ephemeral message to edit
    pub ephemeral_message_id: i64,
    /// A JSON-serialized object for the new media content of the message
    pub media: model::InputMedia,
    /// A JSON-serialized object for an inline keyboard
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl EditEphemeralMessageMedia {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        receiver_user_id: i64,
        ephemeral_message_id: i64,
        media: model::InputMedia,
    ) -> Self {
        Self {
            chat_id: chat_id.into(),
            receiver_user_id,
            ephemeral_message_id,
            media,
            reply_markup: None,
        }
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for EditEphemeralMessageMedia {
    const METHOD: &'static str = "editEphemeralMessageMedia";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`editEphemeralMessageReplyMarkup`](https://core.telegram.org/bots/api#editephemeralmessagereplymarkup).
///
/// Use this method to edit only the reply markup of an ephemeral message. Note that it is not guaranteed that the user will receive the message edit event, especially if they are offline. On success, True is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditEphemeralMessageReplyMarkup {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Identifier of the user who received the message
    pub receiver_user_id: i64,
    /// Identifier of the ephemeral message to edit
    pub ephemeral_message_id: i64,
    /// A JSON-serialized object for an inline keyboard
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl EditEphemeralMessageReplyMarkup {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        receiver_user_id: i64,
        ephemeral_message_id: i64,
    ) -> Self {
        Self {
            chat_id: chat_id.into(),
            receiver_user_id,
            ephemeral_message_id,
            reply_markup: None,
        }
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for EditEphemeralMessageReplyMarkup {
    const METHOD: &'static str = "editEphemeralMessageReplyMarkup";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`editEphemeralMessageText`](https://core.telegram.org/bots/api#editephemeralmessagetext).
///
/// Use this method to edit an ephemeral text or rich message. Note that it is not guaranteed that the user will receive the message edit event, especially if they are offline. On success, True is returned.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditEphemeralMessageText {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Identifier of the user who received the message
    pub receiver_user_id: i64,
    /// Identifier of the ephemeral message to edit
    pub ephemeral_message_id: i64,
    /// New text of the message, 1-4096 characters after entity parsing; required if rich_message isn't specified
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Mode for parsing entities in the message text. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in message text, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entities: Option<Vec<model::MessageEntity>>,
    /// New rich content of the message; required if text isn't specified
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rich_message: Option<model::InputRichMessage>,
    /// Link preview generation options for the message
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_preview_options: Option<model::LinkPreviewOptions>,
    /// A JSON-serialized object for an inline keyboard
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl EditEphemeralMessageText {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        receiver_user_id: i64,
        ephemeral_message_id: i64,
    ) -> Self {
        Self {
            chat_id: chat_id.into(),
            receiver_user_id,
            ephemeral_message_id,
            text: None,
            parse_mode: None,
            entities: None,
            rich_message: None,
            link_preview_options: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::text`].
    #[must_use]
    pub fn text(mut self, value: impl Into<String>) -> Self {
        self.text = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::entities`].
    #[must_use]
    pub fn entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.entities = Some(value);
        self
    }
    /// Set [`Self::rich_message`].
    #[must_use]
    pub fn rich_message(mut self, value: model::InputRichMessage) -> Self {
        self.rich_message = Some(value);
        self
    }
    /// Set [`Self::link_preview_options`].
    #[must_use]
    pub fn link_preview_options(mut self, value: model::LinkPreviewOptions) -> Self {
        self.link_preview_options = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for EditEphemeralMessageText {
    const METHOD: &'static str = "editEphemeralMessageText";
    type Output = bool;
    fn validate(&self) -> Result<(), &'static str> {
        validate::text(self.text.is_some(), self.rich_message.is_some())
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`editForumTopic`](https://core.telegram.org/bots/api#editforumtopic).
///
/// Use this method to edit name and icon of a topic in a forum supergroup chat or a private chat with a user. In the case of a supergroup chat the bot must be an administrator in the chat for this to work and must have the can_manage_topics administrator rights, unless it is the creator of the topic. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditForumTopic {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread of the forum topic
    pub message_thread_id: i64,
    /// New topic name, 0-128 characters. If not specified or empty, the current name of the topic will be kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// New unique identifier of the custom emoji shown as the topic icon. Use getForumTopicIconStickers to get all allowed custom emoji identifiers. Pass an empty string to remove the icon. If not specified, the current icon will be kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_custom_emoji_id: Option<String>,
}

impl EditForumTopic {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, message_thread_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_thread_id,
            name: None,
            icon_custom_emoji_id: None,
        }
    }
    /// Set [`Self::name`].
    #[must_use]
    pub fn name(mut self, value: impl Into<String>) -> Self {
        self.name = Some(value.into());
        self
    }
    /// Set [`Self::icon_custom_emoji_id`].
    #[must_use]
    pub fn icon_custom_emoji_id(mut self, value: impl Into<String>) -> Self {
        self.icon_custom_emoji_id = Some(value.into());
        self
    }
}

impl Request for EditForumTopic {
    const METHOD: &'static str = "editForumTopic";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`editGeneralForumTopic`](https://core.telegram.org/bots/api#editgeneralforumtopic).
///
/// Use this method to edit the name of the 'General' topic in a forum supergroup chat. The bot must be an administrator in the chat for this to work and must have the can_manage_topics administrator rights. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditGeneralForumTopic {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// New topic name, 1-128 characters
    pub name: String,
}

impl EditGeneralForumTopic {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, name: impl Into<String>) -> Self {
        Self {
            chat_id: chat_id.into(),
            name: name.into(),
        }
    }
}

impl Request for EditGeneralForumTopic {
    const METHOD: &'static str = "editGeneralForumTopic";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// An edited message or the acknowledgement of an inline edit.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, Serialize)]
#[serde(untagged)]
pub enum MessageOrBoolean {
    /// The message returned by Telegram.
    Message(Box<model::Message>),
    /// Telegram returned a boolean for an inline message.
    Boolean(bool),
}

/// [`editMessageCaption`](https://core.telegram.org/bots/api#editmessagecaption).
///
/// Use this method to edit captions of messages. On success, if the edited message is not an inline message, the edited Message is returned, otherwise True is returned. Note that business messages that were not sent by the bot and do not contain an inline keyboard can only be edited within 48 hours from the time they were sent.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditMessageCaption {
    /// Unique identifier of the business connection on behalf of which the message to be edited was sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Required if inline_message_id is not specified. Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Required if inline_message_id is not specified. Identifier of the message to edit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
    /// Required if chat_id and message_id are not specified. Identifier of the inline message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline_message_id: Option<String>,
    /// New caption of the message, 0-1024 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the message caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// Pass True if the caption must be shown above the message media. Supported only for animation, photo and video messages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// A JSON-serialized object for an inline keyboard
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl EditMessageCaption {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_id: None,
            inline_message_id: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_id`].
    #[must_use]
    pub fn message_id(mut self, value: i64) -> Self {
        self.message_id = Some(value);
        self
    }
    /// Set [`Self::inline_message_id`].
    #[must_use]
    pub fn inline_message_id(mut self, value: impl Into<String>) -> Self {
        self.inline_message_id = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for EditMessageCaption {
    const METHOD: &'static str = "editMessageCaption";
    type Output = MessageOrBoolean;
    fn validate(&self) -> Result<(), &'static str> {
        validate::message(
            self.chat_id.is_some(),
            self.message_id.is_some(),
            self.inline_message_id.as_deref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
}

/// [`editMessageChecklist`](https://core.telegram.org/bots/api#editmessagechecklist).
///
/// Use this method to edit a checklist on behalf of a connected business account. On success, the edited Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditMessageChecklist {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    pub business_connection_id: String,
    /// Unique identifier for the target chat or username of the target bot in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message
    pub message_id: i64,
    /// A JSON-serialized object for the new checklist
    pub checklist: model::InputChecklist,
    /// A JSON-serialized object for the new inline keyboard for the message
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl EditMessageChecklist {
    /// Construct a value with only the required fields set.
    pub fn new(
        business_connection_id: impl Into<String>,
        chat_id: impl Into<ChatId>,
        message_id: i64,
        checklist: model::InputChecklist,
    ) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            chat_id: chat_id.into(),
            message_id,
            checklist,
            reply_markup: None,
        }
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for EditMessageChecklist {
    const METHOD: &'static str = "editMessageChecklist";
    type Output = model::Message;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`editMessageLiveLocation`](https://core.telegram.org/bots/api#editmessagelivelocation).
///
/// Use this method to edit live location messages. A location can be edited until its live_period expires or editing is explicitly disabled by a call to stopMessageLiveLocation. On success, if the edited message is not an inline message, the edited Message is returned, otherwise True is returned.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditMessageLiveLocation {
    /// Unique identifier of the business connection on behalf of which the message to be edited was sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Required if inline_message_id is not specified. Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Required if inline_message_id is not specified. Identifier of the message to edit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
    /// Required if chat_id and message_id are not specified. Identifier of the inline message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline_message_id: Option<String>,
    /// Latitude of new location
    pub latitude: f64,
    /// Longitude of new location
    pub longitude: f64,
    /// New period in seconds during which the location can be updated, starting from the message send date. If 0x7FFFFFFF is specified, then the location can be updated forever. Otherwise, the new value must not exceed the current live_period by more than a day, and the live location expiration date must remain within the next 90 days. If not specified, then live_period remains unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_period: Option<i64>,
    /// The radius of uncertainty for the location, measured in meters; 0-1500
    #[serde(skip_serializing_if = "Option::is_none")]
    pub horizontal_accuracy: Option<f64>,
    /// Direction in which the user is moving, in degrees. Must be between 1 and 360 if specified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading: Option<i64>,
    /// The maximum distance for proximity alerts about approaching another chat member, in meters. Must be between 1 and 100000 if specified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proximity_alert_radius: Option<i64>,
    /// A JSON-serialized object for a new inline keyboard
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl EditMessageLiveLocation {
    /// Construct a value with only the required fields set.
    pub fn new(latitude: f64, longitude: f64) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_id: None,
            inline_message_id: None,
            latitude,
            longitude,
            live_period: None,
            horizontal_accuracy: None,
            heading: None,
            proximity_alert_radius: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_id`].
    #[must_use]
    pub fn message_id(mut self, value: i64) -> Self {
        self.message_id = Some(value);
        self
    }
    /// Set [`Self::inline_message_id`].
    #[must_use]
    pub fn inline_message_id(mut self, value: impl Into<String>) -> Self {
        self.inline_message_id = Some(value.into());
        self
    }
    /// Set [`Self::live_period`].
    #[must_use]
    pub fn live_period(mut self, value: i64) -> Self {
        self.live_period = Some(value);
        self
    }
    /// Set [`Self::horizontal_accuracy`].
    #[must_use]
    pub fn horizontal_accuracy(mut self, value: f64) -> Self {
        self.horizontal_accuracy = Some(value);
        self
    }
    /// Set [`Self::heading`].
    #[must_use]
    pub fn heading(mut self, value: i64) -> Self {
        self.heading = Some(value);
        self
    }
    /// Set [`Self::proximity_alert_radius`].
    #[must_use]
    pub fn proximity_alert_radius(mut self, value: i64) -> Self {
        self.proximity_alert_radius = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for EditMessageLiveLocation {
    const METHOD: &'static str = "editMessageLiveLocation";
    type Output = MessageOrBoolean;
    fn validate(&self) -> Result<(), &'static str> {
        validate::message(
            self.chat_id.is_some(),
            self.message_id.is_some(),
            self.inline_message_id.as_deref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
}

/// [`editMessageMedia`](https://core.telegram.org/bots/api#editmessagemedia).
///
/// Use this method to edit animation, audio, document, live photo, photo, or video messages, or to replace a text or a rich message with a media. If a message is part of a message album, then it can be edited only to an audio for audio albums, only to a document for document albums and to a photo, a live photo, or a video otherwise. When an inline message is edited, a new file can't be uploaded; use a previously uploaded file via its file_id or specify a URL. On success, if the edited message is not an inline message, the edited Message is returned, otherwise True is returned. Note that business messages that were not sent by the bot and do not contain an inline keyboard can only be edited within 48 hours from the time they were sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditMessageMedia {
    /// Unique identifier of the business connection on behalf of which the message to be edited was sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Required if inline_message_id is not specified. Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Required if inline_message_id is not specified. Identifier of the message to edit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
    /// Required if chat_id and message_id are not specified. Identifier of the inline message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline_message_id: Option<String>,
    /// A JSON-serialized object for the new media content of the message
    pub media: model::InputMedia,
    /// A JSON-serialized object for a new inline keyboard
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl EditMessageMedia {
    /// Construct a value with only the required fields set.
    pub fn new(media: model::InputMedia) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_id: None,
            inline_message_id: None,
            media,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_id`].
    #[must_use]
    pub fn message_id(mut self, value: i64) -> Self {
        self.message_id = Some(value);
        self
    }
    /// Set [`Self::inline_message_id`].
    #[must_use]
    pub fn inline_message_id(mut self, value: impl Into<String>) -> Self {
        self.inline_message_id = Some(value.into());
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for EditMessageMedia {
    const METHOD: &'static str = "editMessageMedia";
    type Output = MessageOrBoolean;
    fn validate(&self) -> Result<(), &'static str> {
        validate::message(
            self.chat_id.is_some(),
            self.message_id.is_some(),
            self.inline_message_id.as_deref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
}

/// [`editMessageReplyMarkup`](https://core.telegram.org/bots/api#editmessagereplymarkup).
///
/// Use this method to edit only the reply markup of messages. On success, if the edited message is not an inline message, the edited Message is returned, otherwise True is returned. Note that business messages that were not sent by the bot and do not contain an inline keyboard can only be edited within 48 hours from the time they were sent.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditMessageReplyMarkup {
    /// Unique identifier of the business connection on behalf of which the message to be edited was sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Required if inline_message_id is not specified. Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Required if inline_message_id is not specified. Identifier of the message to edit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
    /// Required if chat_id and message_id are not specified. Identifier of the inline message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline_message_id: Option<String>,
    /// A JSON-serialized object for an inline keyboard
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl EditMessageReplyMarkup {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_id: None,
            inline_message_id: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_id`].
    #[must_use]
    pub fn message_id(mut self, value: i64) -> Self {
        self.message_id = Some(value);
        self
    }
    /// Set [`Self::inline_message_id`].
    #[must_use]
    pub fn inline_message_id(mut self, value: impl Into<String>) -> Self {
        self.inline_message_id = Some(value.into());
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for EditMessageReplyMarkup {
    const METHOD: &'static str = "editMessageReplyMarkup";
    type Output = MessageOrBoolean;
    fn validate(&self) -> Result<(), &'static str> {
        validate::message(
            self.chat_id.is_some(),
            self.message_id.is_some(),
            self.inline_message_id.as_deref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
}

/// [`editMessageText`](https://core.telegram.org/bots/api#editmessagetext).
///
/// Use this method to edit text, rich and game messages. On success, if the edited message is not an inline message, the edited Message is returned, otherwise True is returned. Note that business messages that were not sent by the bot and do not contain an inline keyboard can only be edited within 48 hours from the time they were sent.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditMessageText {
    /// Unique identifier of the business connection on behalf of which the message to be edited was sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Required if inline_message_id is not specified. Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Required if inline_message_id is not specified. Identifier of the message to edit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
    /// Required if chat_id and message_id are not specified. Identifier of the inline message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline_message_id: Option<String>,
    /// New text of the message, 1-4096 characters after entity parsing; required if rich_message isn't specified
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Mode for parsing entities in the message text. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in message text, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entities: Option<Vec<model::MessageEntity>>,
    /// Link preview generation options for the message
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_preview_options: Option<model::LinkPreviewOptions>,
    /// New rich content of the message; required if text isn't specified. Direct upload of new files and explicit upload of files by a URL isn't supported when an inline message is edited.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rich_message: Option<model::InputRichMessage>,
    /// A JSON-serialized object for an inline keyboard
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl EditMessageText {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_id: None,
            inline_message_id: None,
            text: None,
            parse_mode: None,
            entities: None,
            link_preview_options: None,
            rich_message: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_id`].
    #[must_use]
    pub fn message_id(mut self, value: i64) -> Self {
        self.message_id = Some(value);
        self
    }
    /// Set [`Self::inline_message_id`].
    #[must_use]
    pub fn inline_message_id(mut self, value: impl Into<String>) -> Self {
        self.inline_message_id = Some(value.into());
        self
    }
    /// Set [`Self::text`].
    #[must_use]
    pub fn text(mut self, value: impl Into<String>) -> Self {
        self.text = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::entities`].
    #[must_use]
    pub fn entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.entities = Some(value);
        self
    }
    /// Set [`Self::link_preview_options`].
    #[must_use]
    pub fn link_preview_options(mut self, value: model::LinkPreviewOptions) -> Self {
        self.link_preview_options = Some(value);
        self
    }
    /// Set [`Self::rich_message`].
    #[must_use]
    pub fn rich_message(mut self, value: model::InputRichMessage) -> Self {
        self.rich_message = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for EditMessageText {
    const METHOD: &'static str = "editMessageText";
    type Output = MessageOrBoolean;
    fn validate(&self) -> Result<(), &'static str> {
        validate::message(
            self.chat_id.is_some(),
            self.message_id.is_some(),
            self.inline_message_id.as_deref(),
        )?;
        validate::text(self.text.is_some(), self.rich_message.is_some())
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
}

/// [`editMessageWidgetData`](https://core.telegram.org/bots/api#editmessagewidgetdata).
///
/// Use this method to edit data of a widget in a message sent by the bot or via the bot (for inline bots). Public data of a shared widget can be changed at most once per second. On success, True is returned.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditMessageWidgetData {
    /// Required if inline_message_id is not specified. Unique identifier for the target chat or username of the target supergroup in the format @username.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Required if inline_message_id is not specified. Identifier of the message with the widget.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
    /// Required if chat_id and message_id are not specified. Identifier of the inline message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline_message_id: Option<String>,
    /// New public data of the widget, 0-1024 bytes; pass an empty string to remove the public data. If omitted, then the public data isn't changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_data: Option<String>,
    /// New data of the widget, which is specific to the message, 0-1024 bytes; pass an empty string to remove the data. If omitted, then the data isn't changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_data: Option<String>,
}

impl EditMessageWidgetData {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            chat_id: None,
            message_id: None,
            inline_message_id: None,
            public_data: None,
            chat_data: None,
        }
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_id`].
    #[must_use]
    pub fn message_id(mut self, value: i64) -> Self {
        self.message_id = Some(value);
        self
    }
    /// Set [`Self::inline_message_id`].
    #[must_use]
    pub fn inline_message_id(mut self, value: impl Into<String>) -> Self {
        self.inline_message_id = Some(value.into());
        self
    }
    /// Set [`Self::public_data`].
    #[must_use]
    pub fn public_data(mut self, value: impl Into<String>) -> Self {
        self.public_data = Some(value.into());
        self
    }
    /// Set [`Self::chat_data`].
    #[must_use]
    pub fn chat_data(mut self, value: impl Into<String>) -> Self {
        self.chat_data = Some(value.into());
        self
    }
}

impl Request for EditMessageWidgetData {
    const METHOD: &'static str = "editMessageWidgetData";
    type Output = bool;
    fn validate(&self) -> Result<(), &'static str> {
        validate::message(
            self.chat_id.is_some(),
            self.message_id.is_some(),
            self.inline_message_id.as_deref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
}

/// [`editSharedWidgetData`](https://core.telegram.org/bots/api#editsharedwidgetdata).
///
/// Use this method to edit public data of a shared widget created by the bot. A shared widget can be edited at most once per second. On success, True is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditSharedWidgetData {
    /// Unique identifier of the shared widget
    pub widget_id: String,
    /// New public data of the widget, 0-1024 bytes; pass an empty string to remove the public data
    pub public_data: String,
    /// The maximum amount of time in seconds that the public data of the widget may be cached client-side; 5-3600. If omitted, then the current value is kept, which is 30 by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_time: Option<i64>,
}

impl EditSharedWidgetData {
    /// Construct a value with only the required fields set.
    pub fn new(widget_id: impl Into<String>, public_data: impl Into<String>) -> Self {
        Self {
            widget_id: widget_id.into(),
            public_data: public_data.into(),
            cache_time: None,
        }
    }
    /// Set [`Self::cache_time`].
    #[must_use]
    pub fn cache_time(mut self, value: i64) -> Self {
        self.cache_time = Some(value);
        self
    }
}

impl Request for EditSharedWidgetData {
    const METHOD: &'static str = "editSharedWidgetData";
    type Output = bool;
}

/// [`editStory`](https://core.telegram.org/bots/api#editstory).
///
/// Edits a story previously posted by the bot on behalf of a managed business account. Requires the can_manage_stories business bot right. Returns Story on success.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditStory {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// Unique identifier of the story to edit
    pub story_id: i64,
    /// Content of the story
    pub content: model::InputStoryContent,
    /// Caption of the story, 0-2048 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the story caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// A JSON-serialized list of clickable areas to be shown on the story
    #[serde(skip_serializing_if = "Option::is_none")]
    pub areas: Option<Vec<model::StoryArea>>,
}

impl EditStory {
    /// Construct a value with only the required fields set.
    pub fn new(
        business_connection_id: impl Into<String>,
        story_id: i64,
        content: model::InputStoryContent,
    ) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            story_id,
            content,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            areas: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::areas`].
    #[must_use]
    pub fn areas(mut self, value: Vec<model::StoryArea>) -> Self {
        self.areas = Some(value);
        self
    }
}

impl Request for EditStory {
    const METHOD: &'static str = "editStory";
    type Output = model::Story;
}

/// [`editUserStarSubscription`](https://core.telegram.org/bots/api#edituserstarsubscription).
///
/// Allows the bot to cancel or re-enable extension of a subscription paid in Telegram Stars. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct EditUserStarSubscription {
    /// Identifier of the user whose subscription will be edited
    pub user_id: i64,
    /// Telegram payment identifier for the subscription
    pub telegram_payment_charge_id: String,
    /// Pass True to cancel extension of the user subscription; the subscription must be active up to the end of the current subscription period. Pass False to allow the user to re-enable a subscription that was previously canceled by the bot.
    pub is_canceled: bool,
}

impl EditUserStarSubscription {
    /// Construct a value with only the required fields set.
    pub fn new(
        user_id: i64,
        telegram_payment_charge_id: impl Into<String>,
        is_canceled: bool,
    ) -> Self {
        Self {
            user_id,
            telegram_payment_charge_id: telegram_payment_charge_id.into(),
            is_canceled,
        }
    }
}

impl Request for EditUserStarSubscription {
    const METHOD: &'static str = "editUserStarSubscription";
    type Output = bool;
}

/// [`exportChatInviteLink`](https://core.telegram.org/bots/api#exportchatinvitelink).
///
/// Use this method to generate a new primary invite link for a chat; any previously generated primary link is revoked. The bot must be an administrator in the chat for this to work and must have the appropriate administrator rights. Returns the new invite link as String on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct ExportChatInviteLink {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
}

impl ExportChatInviteLink {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl Request for ExportChatInviteLink {
    const METHOD: &'static str = "exportChatInviteLink";
    type Output = String;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`forwardMessage`](https://core.telegram.org/bots/api#forwardmessage).
///
/// Use this method to forward messages of any kind. Service messages and messages with protected content can't be forwarded. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct ForwardMessage {
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be forwarded; required if the message is forwarded to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// Unique identifier for the chat where the original message was sent (or username of the target bot, supergroup, or channel in the format @username)
    pub from_chat_id: ChatId,
    /// New start timestamp for the forwarded video in the message
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_start_timestamp: Option<i64>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the forwarded message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; only available when forwarding to private chats
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Message identifier in the chat specified in from_chat_id
    pub message_id: i64,
}

impl ForwardMessage {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        from_chat_id: impl Into<ChatId>,
        message_id: i64,
    ) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_thread_id: None,
            direct_messages_topic_id: None,
            from_chat_id: from_chat_id.into(),
            video_start_timestamp: None,
            disable_notification: None,
            protect_content: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            message_id,
        }
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::video_start_timestamp`].
    #[must_use]
    pub fn video_start_timestamp(mut self, value: i64) -> Self {
        self.video_start_timestamp = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
}

impl Request for ForwardMessage {
    const METHOD: &'static str = "forwardMessage";
    type Output = model::Message;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`forwardMessages`](https://core.telegram.org/bots/api#forwardmessages).
///
/// Use this method to forward multiple messages of any kind. If some of the specified messages can't be found or forwarded, they are skipped. Service messages and messages with protected content can't be forwarded. Album grouping is kept for forwarded messages. On success, an Array of MessageId of the sent messages is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct ForwardMessages {
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the messages will be forwarded; required if the messages are forwarded to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// Unique identifier for the chat where the original messages were sent (or username of the target bot, supergroup, or channel in the format @username)
    pub from_chat_id: ChatId,
    /// A JSON-serialized list of 1-100 identifiers of messages in the chat from_chat_id to forward. The identifiers must be specified in a strictly increasing order.
    pub message_ids: Vec<i64>,
    /// Sends the messages silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the forwarded messages from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
}

impl ForwardMessages {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        from_chat_id: impl Into<ChatId>,
        message_ids: Vec<i64>,
    ) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_thread_id: None,
            direct_messages_topic_id: None,
            from_chat_id: from_chat_id.into(),
            message_ids,
            disable_notification: None,
            protect_content: None,
        }
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
}

impl Request for ForwardMessages {
    const METHOD: &'static str = "forwardMessages";
    type Output = Vec<model::MessageId>;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`getAvailableGifts`](https://core.telegram.org/bots/api#getavailablegifts).
///
/// Returns the list of gifts that can be sent by the bot to users and channel chats. Requires no parameters. Returns a Gifts object.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetAvailableGifts {}

impl GetAvailableGifts {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl Request for GetAvailableGifts {
    const METHOD: &'static str = "getAvailableGifts";
    type Output = model::Gifts;
}

/// [`getBusinessAccountGifts`](https://core.telegram.org/bots/api#getbusinessaccountgifts).
///
/// Returns the gifts received and owned by a managed business account. Requires the can_view_gifts_and_stars business bot right. Returns OwnedGifts on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetBusinessAccountGifts {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// Pass True to exclude gifts that aren't saved to the account's profile page
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_unsaved: Option<bool>,
    /// Pass True to exclude gifts that are saved to the account's profile page
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_saved: Option<bool>,
    /// Pass True to exclude gifts that can be purchased an unlimited number of times
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_unlimited: Option<bool>,
    /// Pass True to exclude gifts that can be purchased a limited number of times and can be upgraded to unique
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_limited_upgradable: Option<bool>,
    /// Pass True to exclude gifts that can be purchased a limited number of times and can't be upgraded to unique
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_limited_non_upgradable: Option<bool>,
    /// Pass True to exclude unique gifts
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_unique: Option<bool>,
    /// Pass True to exclude gifts that were assigned from the TON blockchain and can't be resold or transferred in Telegram
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_from_blockchain: Option<bool>,
    /// Pass True to sort results by gift price instead of send date. Sorting is applied before pagination.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort_by_price: Option<bool>,
    /// Offset of the first entry to return as received from the previous request; use empty string to get the first chunk of results
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<String>,
    /// The maximum number of gifts to be returned; 1-100. Defaults to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
}

impl GetBusinessAccountGifts {
    /// Construct a value with only the required fields set.
    pub fn new(business_connection_id: impl Into<String>) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            exclude_unsaved: None,
            exclude_saved: None,
            exclude_unlimited: None,
            exclude_limited_upgradable: None,
            exclude_limited_non_upgradable: None,
            exclude_unique: None,
            exclude_from_blockchain: None,
            sort_by_price: None,
            offset: None,
            limit: None,
        }
    }
    /// Set [`Self::exclude_unsaved`].
    #[must_use]
    pub fn exclude_unsaved(mut self, value: bool) -> Self {
        self.exclude_unsaved = Some(value);
        self
    }
    /// Set [`Self::exclude_saved`].
    #[must_use]
    pub fn exclude_saved(mut self, value: bool) -> Self {
        self.exclude_saved = Some(value);
        self
    }
    /// Set [`Self::exclude_unlimited`].
    #[must_use]
    pub fn exclude_unlimited(mut self, value: bool) -> Self {
        self.exclude_unlimited = Some(value);
        self
    }
    /// Set [`Self::exclude_limited_upgradable`].
    #[must_use]
    pub fn exclude_limited_upgradable(mut self, value: bool) -> Self {
        self.exclude_limited_upgradable = Some(value);
        self
    }
    /// Set [`Self::exclude_limited_non_upgradable`].
    #[must_use]
    pub fn exclude_limited_non_upgradable(mut self, value: bool) -> Self {
        self.exclude_limited_non_upgradable = Some(value);
        self
    }
    /// Set [`Self::exclude_unique`].
    #[must_use]
    pub fn exclude_unique(mut self, value: bool) -> Self {
        self.exclude_unique = Some(value);
        self
    }
    /// Set [`Self::exclude_from_blockchain`].
    #[must_use]
    pub fn exclude_from_blockchain(mut self, value: bool) -> Self {
        self.exclude_from_blockchain = Some(value);
        self
    }
    /// Set [`Self::sort_by_price`].
    #[must_use]
    pub fn sort_by_price(mut self, value: bool) -> Self {
        self.sort_by_price = Some(value);
        self
    }
    /// Set [`Self::offset`].
    #[must_use]
    pub fn offset(mut self, value: impl Into<String>) -> Self {
        self.offset = Some(value.into());
        self
    }
    /// Set [`Self::limit`].
    #[must_use]
    pub fn limit(mut self, value: i64) -> Self {
        self.limit = Some(value);
        self
    }
}

impl Request for GetBusinessAccountGifts {
    const METHOD: &'static str = "getBusinessAccountGifts";
    type Output = model::OwnedGifts;
}

/// [`getBusinessAccountStarBalance`](https://core.telegram.org/bots/api#getbusinessaccountstarbalance).
///
/// Returns the amount of Telegram Stars owned by a managed business account. Requires the can_view_gifts_and_stars business bot right. Returns StarAmount on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetBusinessAccountStarBalance {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
}

impl GetBusinessAccountStarBalance {
    /// Construct a value with only the required fields set.
    pub fn new(business_connection_id: impl Into<String>) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
        }
    }
}

impl Request for GetBusinessAccountStarBalance {
    const METHOD: &'static str = "getBusinessAccountStarBalance";
    type Output = model::StarAmount;
}

/// [`getBusinessConnection`](https://core.telegram.org/bots/api#getbusinessconnection).
///
/// Use this method to get information about the connection of the bot with a business account. Returns a BusinessConnection object on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetBusinessConnection {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
}

impl GetBusinessConnection {
    /// Construct a value with only the required fields set.
    pub fn new(business_connection_id: impl Into<String>) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
        }
    }
}

impl Request for GetBusinessConnection {
    const METHOD: &'static str = "getBusinessConnection";
    type Output = model::BusinessConnection;
}

/// [`getChat`](https://core.telegram.org/bots/api#getchat).
///
/// Use this method to get up-to-date information about the chat. Returns a ChatFullInfo object on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetChat {
    /// Unique identifier for the target chat or username of the target supergroup or channel in the format @username
    pub chat_id: ChatId,
}

impl GetChat {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl Request for GetChat {
    const METHOD: &'static str = "getChat";
    type Output = model::ChatFullInfo;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`getChatAdministrators`](https://core.telegram.org/bots/api#getchatadministrators).
///
/// Use this method to get a list of administrators in a chat. Returns an Array of ChatMember objects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetChatAdministrators {
    /// Unique identifier for the target chat or username of the target supergroup or channel in the format @username
    pub chat_id: ChatId,
    /// Pass True to additionally receive all bots that are administrators of the chat. By default, bots other than the current bot are omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub return_bots: Option<bool>,
}

impl GetChatAdministrators {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
            return_bots: None,
        }
    }
    /// Set [`Self::return_bots`].
    #[must_use]
    pub fn return_bots(mut self, value: bool) -> Self {
        self.return_bots = Some(value);
        self
    }
}

impl Request for GetChatAdministrators {
    const METHOD: &'static str = "getChatAdministrators";
    type Output = Vec<model::ChatMember>;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`getChatGifts`](https://core.telegram.org/bots/api#getchatgifts).
///
/// Returns the gifts owned by a chat. Returns OwnedGifts on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetChatGifts {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// Pass True to exclude gifts that aren't saved to the chat's profile page. Always True, unless the bot has the can_post_messages administrator right in the channel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_unsaved: Option<bool>,
    /// Pass True to exclude gifts that are saved to the chat's profile page. Always False, unless the bot has the can_post_messages administrator right in the channel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_saved: Option<bool>,
    /// Pass True to exclude gifts that can be purchased an unlimited number of times
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_unlimited: Option<bool>,
    /// Pass True to exclude gifts that can be purchased a limited number of times and can be upgraded to unique
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_limited_upgradable: Option<bool>,
    /// Pass True to exclude gifts that can be purchased a limited number of times and can't be upgraded to unique
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_limited_non_upgradable: Option<bool>,
    /// Pass True to exclude gifts that were assigned from the TON blockchain and can't be resold or transferred in Telegram
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_from_blockchain: Option<bool>,
    /// Pass True to exclude unique gifts
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_unique: Option<bool>,
    /// Pass True to sort results by gift price instead of send date. Sorting is applied before pagination.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort_by_price: Option<bool>,
    /// Offset of the first entry to return as received from the previous request; use an empty string to get the first chunk of results
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<String>,
    /// The maximum number of gifts to be returned; 1-100. Defaults to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
}

impl GetChatGifts {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
            exclude_unsaved: None,
            exclude_saved: None,
            exclude_unlimited: None,
            exclude_limited_upgradable: None,
            exclude_limited_non_upgradable: None,
            exclude_from_blockchain: None,
            exclude_unique: None,
            sort_by_price: None,
            offset: None,
            limit: None,
        }
    }
    /// Set [`Self::exclude_unsaved`].
    #[must_use]
    pub fn exclude_unsaved(mut self, value: bool) -> Self {
        self.exclude_unsaved = Some(value);
        self
    }
    /// Set [`Self::exclude_saved`].
    #[must_use]
    pub fn exclude_saved(mut self, value: bool) -> Self {
        self.exclude_saved = Some(value);
        self
    }
    /// Set [`Self::exclude_unlimited`].
    #[must_use]
    pub fn exclude_unlimited(mut self, value: bool) -> Self {
        self.exclude_unlimited = Some(value);
        self
    }
    /// Set [`Self::exclude_limited_upgradable`].
    #[must_use]
    pub fn exclude_limited_upgradable(mut self, value: bool) -> Self {
        self.exclude_limited_upgradable = Some(value);
        self
    }
    /// Set [`Self::exclude_limited_non_upgradable`].
    #[must_use]
    pub fn exclude_limited_non_upgradable(mut self, value: bool) -> Self {
        self.exclude_limited_non_upgradable = Some(value);
        self
    }
    /// Set [`Self::exclude_from_blockchain`].
    #[must_use]
    pub fn exclude_from_blockchain(mut self, value: bool) -> Self {
        self.exclude_from_blockchain = Some(value);
        self
    }
    /// Set [`Self::exclude_unique`].
    #[must_use]
    pub fn exclude_unique(mut self, value: bool) -> Self {
        self.exclude_unique = Some(value);
        self
    }
    /// Set [`Self::sort_by_price`].
    #[must_use]
    pub fn sort_by_price(mut self, value: bool) -> Self {
        self.sort_by_price = Some(value);
        self
    }
    /// Set [`Self::offset`].
    #[must_use]
    pub fn offset(mut self, value: impl Into<String>) -> Self {
        self.offset = Some(value.into());
        self
    }
    /// Set [`Self::limit`].
    #[must_use]
    pub fn limit(mut self, value: i64) -> Self {
        self.limit = Some(value);
        self
    }
}

impl Request for GetChatGifts {
    const METHOD: &'static str = "getChatGifts";
    type Output = model::OwnedGifts;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`getChatMember`](https://core.telegram.org/bots/api#getchatmember).
///
/// Use this method to get information about a member of a chat. The method is only guaranteed to work for other users if the bot is an administrator in the chat. Returns a ChatMember object on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetChatMember {
    /// Unique identifier for the target chat or username of the target supergroup or channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier of the target user
    pub user_id: i64,
}

impl GetChatMember {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, user_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            user_id,
        }
    }
}

impl Request for GetChatMember {
    const METHOD: &'static str = "getChatMember";
    type Output = model::ChatMember;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`getChatMemberCount`](https://core.telegram.org/bots/api#getchatmembercount).
///
/// Use this method to get the number of members in a chat. Returns Integer on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetChatMemberCount {
    /// Unique identifier for the target chat or username of the target supergroup or channel in the format @username
    pub chat_id: ChatId,
}

impl GetChatMemberCount {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl Request for GetChatMemberCount {
    const METHOD: &'static str = "getChatMemberCount";
    type Output = i64;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`getChatMenuButton`](https://core.telegram.org/bots/api#getchatmenubutton).
///
/// Use this method to get the current value of the bot's menu button in a private chat, or the default menu button. Returns MenuButton on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetChatMenuButton {
    /// Unique identifier for the target private chat. If not specified, the bot's default menu button will be returned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<i64>,
}

impl GetChatMenuButton {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self { chat_id: None }
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: i64) -> Self {
        self.chat_id = Some(value);
        self
    }
}

impl Request for GetChatMenuButton {
    const METHOD: &'static str = "getChatMenuButton";
    type Output = model::MenuButton;
    fn target_chat_id(&self) -> Option<i64> {
        self.chat_id
    }
}

/// [`getChatShareThemeBackdrops`](https://core.telegram.org/bots/api#getchatsharethemebackdrops).
///
/// Use this method to get the list of backdrops, which can be used as the background of a theme of the screen for sharing a link to a user or a chat. Requires no parameters. Returns a ChatShareThemeBackdrops object.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetChatShareThemeBackdrops {}

impl GetChatShareThemeBackdrops {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl Request for GetChatShareThemeBackdrops {
    const METHOD: &'static str = "getChatShareThemeBackdrops";
    type Output = model::ChatShareThemeBackdrops;
}

/// [`getCustomEmojiStickers`](https://core.telegram.org/bots/api#getcustomemojistickers).
///
/// Use this method to get information about custom emoji stickers by their identifiers. Returns an Array of Sticker objects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetCustomEmojiStickers {
    /// A JSON-serialized list of custom emoji identifiers. At most 200 custom emoji identifiers can be specified.
    pub custom_emoji_ids: Vec<String>,
}

impl GetCustomEmojiStickers {
    /// Construct a value with only the required fields set.
    pub fn new(custom_emoji_ids: Vec<String>) -> Self {
        Self { custom_emoji_ids }
    }
}

impl Request for GetCustomEmojiStickers {
    const METHOD: &'static str = "getCustomEmojiStickers";
    type Output = Vec<model::Sticker>;
}

/// [`getFile`](https://core.telegram.org/bots/api#getfile).
///
/// Use this method to get basic information about a file and prepare it for downloading. For the moment, bots can download files of up to 20MB in size. On success, a File object is returned. The file can then be downloaded via the link `https://api.telegram.org/file/bot<token>/<file_path>`, where `<file_path>` is taken from the response. It is guaranteed that the link will be valid for at least 1 hour. When the link expires, a new one can be requested by calling getFile again.
///
/// Note: This function may not preserve the original file name and MIME type. You should save the file's MIME type and name (if available) when the File object is received.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetFile {
    /// File identifier to get information about
    pub file_id: String,
}

impl GetFile {
    /// Construct a value with only the required fields set.
    pub fn new(file_id: impl Into<String>) -> Self {
        Self {
            file_id: file_id.into(),
        }
    }
}

impl Request for GetFile {
    const METHOD: &'static str = "getFile";
    type Output = model::File;
}

/// [`getForumTopicIconStickers`](https://core.telegram.org/bots/api#getforumtopiciconstickers).
///
/// Use this method to get custom emoji stickers, which can be used as a forum topic icon by any user. Requires no parameters. Returns an Array of Sticker objects.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetForumTopicIconStickers {}

impl GetForumTopicIconStickers {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl Request for GetForumTopicIconStickers {
    const METHOD: &'static str = "getForumTopicIconStickers";
    type Output = Vec<model::Sticker>;
}

/// [`getGameHighScores`](https://core.telegram.org/bots/api#getgamehighscores).
///
/// Use this method to get data for high score tables. Will return the score of the specified user and several of their neighbors in a game. Returns an Array of GameHighScore objects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetGameHighScores {
    /// Target user id
    pub user_id: i64,
    /// Required if inline_message_id is not specified. Unique identifier for the target chat.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<i64>,
    /// Required if inline_message_id is not specified. Identifier of the sent message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
    /// Required if chat_id and message_id are not specified. Identifier of the inline message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline_message_id: Option<String>,
}

impl GetGameHighScores {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64) -> Self {
        Self {
            user_id,
            chat_id: None,
            message_id: None,
            inline_message_id: None,
        }
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: i64) -> Self {
        self.chat_id = Some(value);
        self
    }
    /// Set [`Self::message_id`].
    #[must_use]
    pub fn message_id(mut self, value: i64) -> Self {
        self.message_id = Some(value);
        self
    }
    /// Set [`Self::inline_message_id`].
    #[must_use]
    pub fn inline_message_id(mut self, value: impl Into<String>) -> Self {
        self.inline_message_id = Some(value.into());
        self
    }
}

impl Request for GetGameHighScores {
    const METHOD: &'static str = "getGameHighScores";
    type Output = Vec<model::GameHighScore>;
    fn validate(&self) -> Result<(), &'static str> {
        validate::message(
            self.chat_id.is_some(),
            self.message_id.is_some(),
            self.inline_message_id.as_deref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        self.chat_id
    }
}

/// [`getManagedBotAccessSettings`](https://core.telegram.org/bots/api#getmanagedbotaccesssettings).
///
/// Use this method to get the access settings of a managed bot. Returns a BotAccessSettings object on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetManagedBotAccessSettings {
    /// User identifier of the managed bot whose access settings will be returned
    pub user_id: i64,
}

impl GetManagedBotAccessSettings {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64) -> Self {
        Self { user_id }
    }
}

impl Request for GetManagedBotAccessSettings {
    const METHOD: &'static str = "getManagedBotAccessSettings";
    type Output = model::BotAccessSettings;
}

/// [`getManagedBotToken`](https://core.telegram.org/bots/api#getmanagedbottoken).
///
/// Use this method to get the token of a managed bot. Returns the token as String on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetManagedBotToken {
    /// User identifier of the managed bot whose token will be returned
    pub user_id: i64,
}

impl GetManagedBotToken {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64) -> Self {
        Self { user_id }
    }
}

impl Request for GetManagedBotToken {
    const METHOD: &'static str = "getManagedBotToken";
    type Output = String;
}

/// [`getMe`](https://core.telegram.org/bots/api#getme).
///
/// A simple method for testing your bot's authentication token. Requires no parameters. Returns information about the bot in form of a BotFullInfo object.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetMe {}

impl GetMe {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl Request for GetMe {
    const METHOD: &'static str = "getMe";
    type Output = model::BotFullInfo;
}

/// [`getMyCommands`](https://core.telegram.org/bots/api#getmycommands).
///
/// Use this method to get the current list of the bot's commands for the given scope and user language. Returns an Array of BotCommand objects. If commands aren't set, an empty list is returned.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetMyCommands {
    /// A JSON-serialized object, describing scope of users. Defaults to BotCommandScopeDefault.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<model::BotCommandScope>,
    /// A two-letter ISO 639-1 language code or an empty string
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String>,
}

impl GetMyCommands {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            scope: None,
            language_code: None,
        }
    }
    /// Set [`Self::scope`].
    #[must_use]
    pub fn scope(mut self, value: model::BotCommandScope) -> Self {
        self.scope = Some(value);
        self
    }
    /// Set [`Self::language_code`].
    #[must_use]
    pub fn language_code(mut self, value: impl Into<String>) -> Self {
        self.language_code = Some(value.into());
        self
    }
}

impl Request for GetMyCommands {
    const METHOD: &'static str = "getMyCommands";
    type Output = Vec<model::BotCommand>;
}

/// [`getMyDefaultAdministratorRights`](https://core.telegram.org/bots/api#getmydefaultadministratorrights).
///
/// Use this method to get the current default administrator rights of the bot. Returns ChatAdministratorRights on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetMyDefaultAdministratorRights {
    /// Pass True to get default administrator rights of the bot in channels. Otherwise, default administrator rights of the bot for groups and supergroups will be returned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub for_channels: Option<bool>,
}

impl GetMyDefaultAdministratorRights {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self { for_channels: None }
    }
    /// Set [`Self::for_channels`].
    #[must_use]
    pub fn for_channels(mut self, value: bool) -> Self {
        self.for_channels = Some(value);
        self
    }
}

impl Request for GetMyDefaultAdministratorRights {
    const METHOD: &'static str = "getMyDefaultAdministratorRights";
    type Output = model::ChatAdministratorRights;
}

/// [`getMyDescription`](https://core.telegram.org/bots/api#getmydescription).
///
/// Use this method to get the current bot description for the given user language. Returns BotDescription on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetMyDescription {
    /// A two-letter ISO 639-1 language code or an empty string
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String>,
}

impl GetMyDescription {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            language_code: None,
        }
    }
    /// Set [`Self::language_code`].
    #[must_use]
    pub fn language_code(mut self, value: impl Into<String>) -> Self {
        self.language_code = Some(value.into());
        self
    }
}

impl Request for GetMyDescription {
    const METHOD: &'static str = "getMyDescription";
    type Output = model::BotDescription;
}

/// [`getMyName`](https://core.telegram.org/bots/api#getmyname).
///
/// Use this method to get the current bot name for the given user language. Returns BotName on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetMyName {
    /// A two-letter ISO 639-1 language code or an empty string
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String>,
}

impl GetMyName {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            language_code: None,
        }
    }
    /// Set [`Self::language_code`].
    #[must_use]
    pub fn language_code(mut self, value: impl Into<String>) -> Self {
        self.language_code = Some(value.into());
        self
    }
}

impl Request for GetMyName {
    const METHOD: &'static str = "getMyName";
    type Output = model::BotName;
}

/// [`getMyShortDescription`](https://core.telegram.org/bots/api#getmyshortdescription).
///
/// Use this method to get the current bot short description for the given user language. Returns BotShortDescription on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetMyShortDescription {
    /// A two-letter ISO 639-1 language code or an empty string
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String>,
}

impl GetMyShortDescription {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            language_code: None,
        }
    }
    /// Set [`Self::language_code`].
    #[must_use]
    pub fn language_code(mut self, value: impl Into<String>) -> Self {
        self.language_code = Some(value.into());
        self
    }
}

impl Request for GetMyShortDescription {
    const METHOD: &'static str = "getMyShortDescription";
    type Output = model::BotShortDescription;
}

/// [`getMyStarBalance`](https://core.telegram.org/bots/api#getmystarbalance).
///
/// A method to get the current Telegram Stars balance of the bot. Requires no parameters. On success, returns a StarAmount object.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetMyStarBalance {}

impl GetMyStarBalance {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl Request for GetMyStarBalance {
    const METHOD: &'static str = "getMyStarBalance";
    type Output = model::StarAmount;
}

/// [`getStarTransactions`](https://core.telegram.org/bots/api#getstartransactions).
///
/// Returns the bot's Telegram Star transactions in chronological order. On success, returns a StarTransactions object.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetStarTransactions {
    /// Number of transactions to skip in the response
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<i64>,
    /// The maximum number of transactions to be retrieved. Values between 1-100 are accepted. Defaults to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
}

impl GetStarTransactions {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            offset: None,
            limit: None,
        }
    }
    /// Set [`Self::offset`].
    #[must_use]
    pub fn offset(mut self, value: i64) -> Self {
        self.offset = Some(value);
        self
    }
    /// Set [`Self::limit`].
    #[must_use]
    pub fn limit(mut self, value: i64) -> Self {
        self.limit = Some(value);
        self
    }
}

impl Request for GetStarTransactions {
    const METHOD: &'static str = "getStarTransactions";
    type Output = model::StarTransactions;
}

/// [`getStickerSet`](https://core.telegram.org/bots/api#getstickerset).
///
/// Use this method to get a sticker set. On success, a StickerSet object is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetStickerSet {
    /// Name of the sticker set
    pub name: String,
}

impl GetStickerSet {
    /// Construct a value with only the required fields set.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl Request for GetStickerSet {
    const METHOD: &'static str = "getStickerSet";
    type Output = model::StickerSet;
}

/// [`getUniqueGift`](https://core.telegram.org/bots/api#getuniquegift).
///
/// Use this method to get information about a unique gift by its name. Returns a UniqueGift object on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetUniqueGift {
    /// Unique name of the gift
    pub name: String,
}

impl GetUniqueGift {
    /// Construct a value with only the required fields set.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl Request for GetUniqueGift {
    const METHOD: &'static str = "getUniqueGift";
    type Output = model::UniqueGift;
}

/// [`getUpdates`](https://core.telegram.org/bots/api#getupdates).
///
/// Use this method to receive incoming updates using long polling (wiki). Returns an Array of Update objects.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetUpdates {
    /// Identifier of the first update to be returned. Must be greater by one than the highest among the identifiers of previously received updates. By default, updates starting with the earliest unconfirmed update are returned. An update is considered confirmed as soon as getUpdates is called with an offset higher than its update_id. The negative offset can be specified to retrieve updates starting from -offset update from the end of the updates queue. All previous updates will be forgotten.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<i64>,
    /// Limits the number of updates to be retrieved. Values between 1-100 are accepted. Defaults to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
    /// Timeout in seconds for long polling. Defaults to 0, i.e. usual short polling. Should be positive, short polling should be used for testing purposes only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<i64>,
    /// A JSON-serialized list of the update types you want your bot to receive. For example, specify \["message", "edited_channel_post", "callback_query"\] to only receive updates of these types. See Update for a complete list of available update types. Specify an empty list to receive all update types except chat_member, message_reaction, and message_reaction_count (default). If not specified, the previous setting will be used. Please note that this parameter doesn't affect updates created before the call to getUpdates, so unwanted updates may be received for a short period of time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_updates: Option<Vec<String>>,
}

impl GetUpdates {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            offset: None,
            limit: None,
            timeout: None,
            allowed_updates: None,
        }
    }
    /// Set [`Self::offset`].
    #[must_use]
    pub fn offset(mut self, value: i64) -> Self {
        self.offset = Some(value);
        self
    }
    /// Set [`Self::limit`].
    #[must_use]
    pub fn limit(mut self, value: i64) -> Self {
        self.limit = Some(value);
        self
    }
    /// Set [`Self::timeout`].
    #[must_use]
    pub fn timeout(mut self, value: i64) -> Self {
        self.timeout = Some(value);
        self
    }
    /// Set [`Self::allowed_updates`].
    #[must_use]
    pub fn allowed_updates(mut self, value: Vec<String>) -> Self {
        self.allowed_updates = Some(value);
        self
    }
}

impl Request for GetUpdates {
    const METHOD: &'static str = "getUpdates";
    type Output = Vec<model::Update>;
}

/// [`getUserChatBoosts`](https://core.telegram.org/bots/api#getuserchatboosts).
///
/// Use this method to get the list of boosts added to a chat by a user. Requires administrator rights in the chat. Returns a UserChatBoosts object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetUserChatBoosts {
    /// Unique identifier for the chat or username of the channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier of the target user
    pub user_id: i64,
}

impl GetUserChatBoosts {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, user_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            user_id,
        }
    }
}

impl Request for GetUserChatBoosts {
    const METHOD: &'static str = "getUserChatBoosts";
    type Output = model::UserChatBoosts;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`getUserGifts`](https://core.telegram.org/bots/api#getusergifts).
///
/// Returns the gifts owned and hosted by a user. Returns OwnedGifts on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetUserGifts {
    /// Unique identifier of the user
    pub user_id: i64,
    /// Pass True to exclude gifts that can be purchased an unlimited number of times
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_unlimited: Option<bool>,
    /// Pass True to exclude gifts that can be purchased a limited number of times and can be upgraded to unique
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_limited_upgradable: Option<bool>,
    /// Pass True to exclude gifts that can be purchased a limited number of times and can't be upgraded to unique
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_limited_non_upgradable: Option<bool>,
    /// Pass True to exclude gifts that were assigned from the TON blockchain and can't be resold or transferred in Telegram
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_from_blockchain: Option<bool>,
    /// Pass True to exclude unique gifts
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_unique: Option<bool>,
    /// Pass True to sort results by gift price instead of send date. Sorting is applied before pagination.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort_by_price: Option<bool>,
    /// Offset of the first entry to return as received from the previous request; use an empty string to get the first chunk of results
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<String>,
    /// The maximum number of gifts to be returned; 1-100. Defaults to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
}

impl GetUserGifts {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64) -> Self {
        Self {
            user_id,
            exclude_unlimited: None,
            exclude_limited_upgradable: None,
            exclude_limited_non_upgradable: None,
            exclude_from_blockchain: None,
            exclude_unique: None,
            sort_by_price: None,
            offset: None,
            limit: None,
        }
    }
    /// Set [`Self::exclude_unlimited`].
    #[must_use]
    pub fn exclude_unlimited(mut self, value: bool) -> Self {
        self.exclude_unlimited = Some(value);
        self
    }
    /// Set [`Self::exclude_limited_upgradable`].
    #[must_use]
    pub fn exclude_limited_upgradable(mut self, value: bool) -> Self {
        self.exclude_limited_upgradable = Some(value);
        self
    }
    /// Set [`Self::exclude_limited_non_upgradable`].
    #[must_use]
    pub fn exclude_limited_non_upgradable(mut self, value: bool) -> Self {
        self.exclude_limited_non_upgradable = Some(value);
        self
    }
    /// Set [`Self::exclude_from_blockchain`].
    #[must_use]
    pub fn exclude_from_blockchain(mut self, value: bool) -> Self {
        self.exclude_from_blockchain = Some(value);
        self
    }
    /// Set [`Self::exclude_unique`].
    #[must_use]
    pub fn exclude_unique(mut self, value: bool) -> Self {
        self.exclude_unique = Some(value);
        self
    }
    /// Set [`Self::sort_by_price`].
    #[must_use]
    pub fn sort_by_price(mut self, value: bool) -> Self {
        self.sort_by_price = Some(value);
        self
    }
    /// Set [`Self::offset`].
    #[must_use]
    pub fn offset(mut self, value: impl Into<String>) -> Self {
        self.offset = Some(value.into());
        self
    }
    /// Set [`Self::limit`].
    #[must_use]
    pub fn limit(mut self, value: i64) -> Self {
        self.limit = Some(value);
        self
    }
}

impl Request for GetUserGifts {
    const METHOD: &'static str = "getUserGifts";
    type Output = model::OwnedGifts;
}

/// [`getUserPersonalChatMessages`](https://core.telegram.org/bots/api#getuserpersonalchatmessages).
///
/// Use this method to get the last messages from the personal chat (i.e., the chat currently added to their profile) of a given user. On success, an Array of Message objects is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetUserPersonalChatMessages {
    /// Unique identifier for the target user
    pub user_id: i64,
    /// The maximum number of messages to return; 1-20
    pub limit: i64,
}

impl GetUserPersonalChatMessages {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64, limit: i64) -> Self {
        Self { user_id, limit }
    }
}

impl Request for GetUserPersonalChatMessages {
    const METHOD: &'static str = "getUserPersonalChatMessages";
    type Output = Vec<model::Message>;
}

/// [`getUserProfileAudios`](https://core.telegram.org/bots/api#getuserprofileaudios).
///
/// Use this method to get a list of profile audios for a user. Returns a UserProfileAudios object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetUserProfileAudios {
    /// Unique identifier of the target user
    pub user_id: i64,
    /// Sequential number of the first audio to be returned. By default, all audios are returned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<i64>,
    /// Limits the number of audios to be retrieved. Values between 1-100 are accepted. Defaults to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
}

impl GetUserProfileAudios {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64) -> Self {
        Self {
            user_id,
            offset: None,
            limit: None,
        }
    }
    /// Set [`Self::offset`].
    #[must_use]
    pub fn offset(mut self, value: i64) -> Self {
        self.offset = Some(value);
        self
    }
    /// Set [`Self::limit`].
    #[must_use]
    pub fn limit(mut self, value: i64) -> Self {
        self.limit = Some(value);
        self
    }
}

impl Request for GetUserProfileAudios {
    const METHOD: &'static str = "getUserProfileAudios";
    type Output = model::UserProfileAudios;
}

/// [`getUserProfilePhotos`](https://core.telegram.org/bots/api#getuserprofilephotos).
///
/// Use this method to get a list of profile pictures for a user. Returns a UserProfilePhotos object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetUserProfilePhotos {
    /// Unique identifier of the target user
    pub user_id: i64,
    /// Sequential number of the first photo to be returned. By default, all photos are returned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<i64>,
    /// Limits the number of photos to be retrieved. Values between 1-100 are accepted. Defaults to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
}

impl GetUserProfilePhotos {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64) -> Self {
        Self {
            user_id,
            offset: None,
            limit: None,
        }
    }
    /// Set [`Self::offset`].
    #[must_use]
    pub fn offset(mut self, value: i64) -> Self {
        self.offset = Some(value);
        self
    }
    /// Set [`Self::limit`].
    #[must_use]
    pub fn limit(mut self, value: i64) -> Self {
        self.limit = Some(value);
        self
    }
}

impl Request for GetUserProfilePhotos {
    const METHOD: &'static str = "getUserProfilePhotos";
    type Output = model::UserProfilePhotos;
}

/// [`getWebhookInfo`](https://core.telegram.org/bots/api#getwebhookinfo).
///
/// Use this method to get current webhook status. Requires no parameters. On success, returns a WebhookInfo object. If the bot is using getUpdates, will return an object with the url field empty.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GetWebhookInfo {}

impl GetWebhookInfo {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl Request for GetWebhookInfo {
    const METHOD: &'static str = "getWebhookInfo";
    type Output = model::WebhookInfo;
}

/// [`giftPremiumSubscription`](https://core.telegram.org/bots/api#giftpremiumsubscription).
///
/// Gifts a Telegram Premium subscription to the given user. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct GiftPremiumSubscription {
    /// Unique identifier of the target user who will receive a Telegram Premium subscription
    pub user_id: i64,
    /// Number of months the Telegram Premium subscription will be active for the user; must be one of 3, 6, or 12
    pub month_count: i64,
    /// Number of Telegram Stars to pay for the Telegram Premium subscription; must be 1000 for 3 months, 1500 for 6 months, and 2500 for 12 months
    pub star_count: i64,
    /// Text that will be shown along with the service message about the subscription; 0-128 characters
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Mode for parsing entities in the text. See formatting options for more details. Entities other than "bold", "italic", "underline", "strikethrough", "spoiler", "custom_emoji", and "date_time" are ignored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the gift text. It can be specified instead of text_parse_mode. Entities other than "bold", "italic", "underline", "strikethrough", "spoiler", "custom_emoji", and "date_time" are ignored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_entities: Option<Vec<model::MessageEntity>>,
}

impl GiftPremiumSubscription {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64, month_count: i64, star_count: i64) -> Self {
        Self {
            user_id,
            month_count,
            star_count,
            text: None,
            text_parse_mode: None,
            text_entities: None,
        }
    }
    /// Set [`Self::text`].
    #[must_use]
    pub fn text(mut self, value: impl Into<String>) -> Self {
        self.text = Some(value.into());
        self
    }
    /// Set [`Self::text_parse_mode`].
    #[must_use]
    pub fn text_parse_mode(mut self, value: impl Into<String>) -> Self {
        self.text_parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::text_entities`].
    #[must_use]
    pub fn text_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.text_entities = Some(value);
        self
    }
}

impl Request for GiftPremiumSubscription {
    const METHOD: &'static str = "giftPremiumSubscription";
    type Output = bool;
}

/// [`hideGeneralForumTopic`](https://core.telegram.org/bots/api#hidegeneralforumtopic).
///
/// Use this method to hide the 'General' topic in a forum supergroup chat. The bot must be an administrator in the chat for this to work and must have the can_manage_topics administrator rights. The topic will be automatically closed if it was open. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct HideGeneralForumTopic {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
}

impl HideGeneralForumTopic {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl Request for HideGeneralForumTopic {
    const METHOD: &'static str = "hideGeneralForumTopic";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`leaveChat`](https://core.telegram.org/bots/api#leavechat).
///
/// Use this method for your bot to leave a group, supergroup or channel. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct LeaveChat {
    /// Unique identifier for the target chat or username of the target supergroup or channel in the format @username. Channel direct messages chats aren't supported; leave the corresponding channel instead.
    pub chat_id: ChatId,
}

impl LeaveChat {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl Request for LeaveChat {
    const METHOD: &'static str = "leaveChat";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`logOut`](https://core.telegram.org/bots/api#logout).
///
/// Use this method to log out from the cloud Bot API server before launching the bot locally. You must log out the bot before running it locally, otherwise there is no guarantee that the bot will receive updates. After a successful call, you can immediately log in on a local server, but will not be able to log in back to the cloud Bot API server for 10 minutes. Returns True on success. Requires no parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct LogOut {}

impl LogOut {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl Request for LogOut {
    const METHOD: &'static str = "logOut";
    type Output = bool;
}

/// [`pinChatMessage`](https://core.telegram.org/bots/api#pinchatmessage).
///
/// Use this method to add a message to the list of pinned messages in a chat. In private chats and channel direct messages chats, all non-service messages can be pinned. Conversely, the bot must be an administrator with the 'can_pin_messages' right or the 'can_edit_messages' right to pin messages in groups and channels respectively. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct PinChatMessage {
    /// Unique identifier of the business connection on behalf of which the message will be pinned
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// Identifier of a message to pin
    pub message_id: i64,
    /// Pass True if it is not necessary to send a notification to all chat members about the new pinned message. Notifications are always disabled in channels and private chats.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
}

impl PinChatMessage {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, message_id: i64) -> Self {
        Self {
            business_connection_id: None,
            chat_id: chat_id.into(),
            message_id,
            disable_notification: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
}

impl Request for PinChatMessage {
    const METHOD: &'static str = "pinChatMessage";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`postStory`](https://core.telegram.org/bots/api#poststory).
///
/// Posts a story on behalf of a managed business account. Requires the can_manage_stories business bot right. Returns Story on success.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct PostStory {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// Content of the story
    pub content: model::InputStoryContent,
    /// Period after which the story is moved to the archive, in seconds; must be one of 6 * 3600, 12 * 3600, 86400, or 2 * 86400
    pub active_period: i64,
    /// Caption of the story, 0-2048 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the story caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// A JSON-serialized list of clickable areas to be shown on the story
    #[serde(skip_serializing_if = "Option::is_none")]
    pub areas: Option<Vec<model::StoryArea>>,
    /// Pass True to keep the story accessible after it expires
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post_to_chat_page: Option<bool>,
    /// Pass True if the content of the story must be protected from forwarding and screenshotting
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
}

impl PostStory {
    /// Construct a value with only the required fields set.
    pub fn new(
        business_connection_id: impl Into<String>,
        content: model::InputStoryContent,
        active_period: i64,
    ) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            content,
            active_period,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            areas: None,
            post_to_chat_page: None,
            protect_content: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::areas`].
    #[must_use]
    pub fn areas(mut self, value: Vec<model::StoryArea>) -> Self {
        self.areas = Some(value);
        self
    }
    /// Set [`Self::post_to_chat_page`].
    #[must_use]
    pub fn post_to_chat_page(mut self, value: bool) -> Self {
        self.post_to_chat_page = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
}

impl Request for PostStory {
    const METHOD: &'static str = "postStory";
    type Output = model::Story;
}

/// [`promoteChatMember`](https://core.telegram.org/bots/api#promotechatmember).
///
/// Use this method to promote or demote a user in a supergroup or a channel. The bot must be an administrator in the chat for this to work and must have the appropriate administrator rights. Pass False for all boolean parameters to demote a user. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct PromoteChatMember {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier of the target user
    pub user_id: i64,
    /// Pass True if the administrator's presence in the chat is hidden
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_anonymous: Option<bool>,
    /// Pass True if the administrator can access the chat event log, get boost list, see hidden supergroup and channel members, report spam messages, ignore slow mode, and send messages to the chat without paying Telegram Stars. Implied by any other administrator privilege.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_manage_chat: Option<bool>,
    /// Pass True if the administrator can delete messages of other users
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_delete_messages: Option<bool>,
    /// Pass True if the administrator can manage video chats
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_manage_video_chats: Option<bool>,
    /// Pass True if the administrator can restrict, ban or unban chat members, or access supergroup statistics. For backward compatibility, defaults to True for promotions of channel administrators.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_restrict_members: Option<bool>,
    /// Pass True if the administrator can add new administrators with a subset of their own privileges or demote administrators that they have promoted, directly or indirectly (promoted by administrators that were appointed by him)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_promote_members: Option<bool>,
    /// Pass True if the administrator can change chat title, photo and other settings
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_change_info: Option<bool>,
    /// Pass True if the administrator can invite new users to the chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_invite_users: Option<bool>,
    /// Pass True if the administrator can post stories to the chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_post_stories: Option<bool>,
    /// Pass True if the administrator can edit stories posted by other users, post stories to the chat page, pin chat stories, and access the chat's story archive
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_edit_stories: Option<bool>,
    /// Pass True if the administrator can delete stories posted by other users
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_delete_stories: Option<bool>,
    /// Pass True if the administrator can post messages in the channel, approve suggested posts, or access channel statistics; for channels only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_post_messages: Option<bool>,
    /// Pass True if the administrator can edit messages of other users and can pin messages; for channels only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_edit_messages: Option<bool>,
    /// Pass True if the administrator can pin messages; for supergroups only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_pin_messages: Option<bool>,
    /// Pass True if the user is allowed to create, rename, close, and reopen forum topics; for supergroups only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_manage_topics: Option<bool>,
    /// Pass True if the administrator can manage direct messages within the channel and decline suggested posts; for channels only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_manage_direct_messages: Option<bool>,
    /// Pass True if the administrator can edit the tags of regular members; for groups and supergroups only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_manage_tags: Option<bool>,
    /// Pass True if the administrator can manage chat welcome messages or directly send them in the case of bots
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_send_welcome_messages: Option<bool>,
}

impl PromoteChatMember {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, user_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            user_id,
            is_anonymous: None,
            can_manage_chat: None,
            can_delete_messages: None,
            can_manage_video_chats: None,
            can_restrict_members: None,
            can_promote_members: None,
            can_change_info: None,
            can_invite_users: None,
            can_post_stories: None,
            can_edit_stories: None,
            can_delete_stories: None,
            can_post_messages: None,
            can_edit_messages: None,
            can_pin_messages: None,
            can_manage_topics: None,
            can_manage_direct_messages: None,
            can_manage_tags: None,
            can_send_welcome_messages: None,
        }
    }
    /// Set [`Self::is_anonymous`].
    #[must_use]
    pub fn is_anonymous(mut self, value: bool) -> Self {
        self.is_anonymous = Some(value);
        self
    }
    /// Set [`Self::can_manage_chat`].
    #[must_use]
    pub fn can_manage_chat(mut self, value: bool) -> Self {
        self.can_manage_chat = Some(value);
        self
    }
    /// Set [`Self::can_delete_messages`].
    #[must_use]
    pub fn can_delete_messages(mut self, value: bool) -> Self {
        self.can_delete_messages = Some(value);
        self
    }
    /// Set [`Self::can_manage_video_chats`].
    #[must_use]
    pub fn can_manage_video_chats(mut self, value: bool) -> Self {
        self.can_manage_video_chats = Some(value);
        self
    }
    /// Set [`Self::can_restrict_members`].
    #[must_use]
    pub fn can_restrict_members(mut self, value: bool) -> Self {
        self.can_restrict_members = Some(value);
        self
    }
    /// Set [`Self::can_promote_members`].
    #[must_use]
    pub fn can_promote_members(mut self, value: bool) -> Self {
        self.can_promote_members = Some(value);
        self
    }
    /// Set [`Self::can_change_info`].
    #[must_use]
    pub fn can_change_info(mut self, value: bool) -> Self {
        self.can_change_info = Some(value);
        self
    }
    /// Set [`Self::can_invite_users`].
    #[must_use]
    pub fn can_invite_users(mut self, value: bool) -> Self {
        self.can_invite_users = Some(value);
        self
    }
    /// Set [`Self::can_post_stories`].
    #[must_use]
    pub fn can_post_stories(mut self, value: bool) -> Self {
        self.can_post_stories = Some(value);
        self
    }
    /// Set [`Self::can_edit_stories`].
    #[must_use]
    pub fn can_edit_stories(mut self, value: bool) -> Self {
        self.can_edit_stories = Some(value);
        self
    }
    /// Set [`Self::can_delete_stories`].
    #[must_use]
    pub fn can_delete_stories(mut self, value: bool) -> Self {
        self.can_delete_stories = Some(value);
        self
    }
    /// Set [`Self::can_post_messages`].
    #[must_use]
    pub fn can_post_messages(mut self, value: bool) -> Self {
        self.can_post_messages = Some(value);
        self
    }
    /// Set [`Self::can_edit_messages`].
    #[must_use]
    pub fn can_edit_messages(mut self, value: bool) -> Self {
        self.can_edit_messages = Some(value);
        self
    }
    /// Set [`Self::can_pin_messages`].
    #[must_use]
    pub fn can_pin_messages(mut self, value: bool) -> Self {
        self.can_pin_messages = Some(value);
        self
    }
    /// Set [`Self::can_manage_topics`].
    #[must_use]
    pub fn can_manage_topics(mut self, value: bool) -> Self {
        self.can_manage_topics = Some(value);
        self
    }
    /// Set [`Self::can_manage_direct_messages`].
    #[must_use]
    pub fn can_manage_direct_messages(mut self, value: bool) -> Self {
        self.can_manage_direct_messages = Some(value);
        self
    }
    /// Set [`Self::can_manage_tags`].
    #[must_use]
    pub fn can_manage_tags(mut self, value: bool) -> Self {
        self.can_manage_tags = Some(value);
        self
    }
    /// Set [`Self::can_send_welcome_messages`].
    #[must_use]
    pub fn can_send_welcome_messages(mut self, value: bool) -> Self {
        self.can_send_welcome_messages = Some(value);
        self
    }
}

impl Request for PromoteChatMember {
    const METHOD: &'static str = "promoteChatMember";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`readBusinessMessage`](https://core.telegram.org/bots/api#readbusinessmessage).
///
/// Marks incoming message as read on behalf of a business account. Requires the can_read_messages business bot right. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct ReadBusinessMessage {
    /// Unique identifier of the business connection on behalf of which to read the message
    pub business_connection_id: String,
    /// Unique identifier of the chat in which the message was received. The chat must have been active in the last 24 hours.
    pub chat_id: i64,
    /// Unique identifier of the message to mark as read
    pub message_id: i64,
}

impl ReadBusinessMessage {
    /// Construct a value with only the required fields set.
    pub fn new(business_connection_id: impl Into<String>, chat_id: i64, message_id: i64) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            chat_id,
            message_id,
        }
    }
}

impl Request for ReadBusinessMessage {
    const METHOD: &'static str = "readBusinessMessage";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        Some(self.chat_id)
    }
}

/// [`refundStarPayment`](https://core.telegram.org/bots/api#refundstarpayment).
///
/// Refunds a successful payment in Telegram Stars. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct RefundStarPayment {
    /// Identifier of the user whose payment will be refunded
    pub user_id: i64,
    /// Telegram payment identifier
    pub telegram_payment_charge_id: String,
}

impl RefundStarPayment {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64, telegram_payment_charge_id: impl Into<String>) -> Self {
        Self {
            user_id,
            telegram_payment_charge_id: telegram_payment_charge_id.into(),
        }
    }
}

impl Request for RefundStarPayment {
    const METHOD: &'static str = "refundStarPayment";
    type Output = bool;
}

/// [`removeBusinessAccountProfilePhoto`](https://core.telegram.org/bots/api#removebusinessaccountprofilephoto).
///
/// Removes the current profile photo of a managed business account. Requires the can_edit_profile_photo business bot right. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct RemoveBusinessAccountProfilePhoto {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// Pass True to remove the public photo, which is visible even if the main photo is hidden by the business account's privacy settings. After the main photo is removed, the previous profile photo (if present) becomes the main photo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_public: Option<bool>,
}

impl RemoveBusinessAccountProfilePhoto {
    /// Construct a value with only the required fields set.
    pub fn new(business_connection_id: impl Into<String>) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            is_public: None,
        }
    }
    /// Set [`Self::is_public`].
    #[must_use]
    pub fn is_public(mut self, value: bool) -> Self {
        self.is_public = Some(value);
        self
    }
}

impl Request for RemoveBusinessAccountProfilePhoto {
    const METHOD: &'static str = "removeBusinessAccountProfilePhoto";
    type Output = bool;
}

/// [`removeChatVerification`](https://core.telegram.org/bots/api#removechatverification).
///
/// Removes verification from a chat that is currently verified on behalf of the organization represented by the bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct RemoveChatVerification {
    /// Unique identifier for the target chat or username of the target bot or channel in the format @username
    pub chat_id: ChatId,
}

impl RemoveChatVerification {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl Request for RemoveChatVerification {
    const METHOD: &'static str = "removeChatVerification";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`removeMyProfilePhoto`](https://core.telegram.org/bots/api#removemyprofilephoto).
///
/// Removes the profile photo of the bot. Requires no parameters. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct RemoveMyProfilePhoto {}

impl RemoveMyProfilePhoto {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl Request for RemoveMyProfilePhoto {
    const METHOD: &'static str = "removeMyProfilePhoto";
    type Output = bool;
}

/// [`removeUserVerification`](https://core.telegram.org/bots/api#removeuserverification).
///
/// Removes verification from a user who is currently verified on behalf of the organization represented by the bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct RemoveUserVerification {
    /// Unique identifier of the target user
    pub user_id: i64,
}

impl RemoveUserVerification {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64) -> Self {
        Self { user_id }
    }
}

impl Request for RemoveUserVerification {
    const METHOD: &'static str = "removeUserVerification";
    type Output = bool;
}

/// [`reopenForumTopic`](https://core.telegram.org/bots/api#reopenforumtopic).
///
/// Use this method to reopen a closed topic in a forum supergroup chat. The bot must be an administrator in the chat for this to work and must have the can_manage_topics administrator rights, unless it is the creator of the topic. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct ReopenForumTopic {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread of the forum topic
    pub message_thread_id: i64,
}

impl ReopenForumTopic {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, message_thread_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_thread_id,
        }
    }
}

impl Request for ReopenForumTopic {
    const METHOD: &'static str = "reopenForumTopic";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`reopenGeneralForumTopic`](https://core.telegram.org/bots/api#reopengeneralforumtopic).
///
/// Use this method to reopen a closed 'General' topic in a forum supergroup chat. The bot must be an administrator in the chat for this to work and must have the can_manage_topics administrator rights. The topic will be automatically unhidden if it was hidden. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct ReopenGeneralForumTopic {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
}

impl ReopenGeneralForumTopic {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl Request for ReopenGeneralForumTopic {
    const METHOD: &'static str = "reopenGeneralForumTopic";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`replaceManagedBotToken`](https://core.telegram.org/bots/api#replacemanagedbottoken).
///
/// Use this method to revoke the current token of a managed bot and generate a new one. Returns the new token as String on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct ReplaceManagedBotToken {
    /// User identifier of the managed bot whose token will be replaced
    pub user_id: i64,
}

impl ReplaceManagedBotToken {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64) -> Self {
        Self { user_id }
    }
}

impl Request for ReplaceManagedBotToken {
    const METHOD: &'static str = "replaceManagedBotToken";
    type Output = String;
}

/// [`replaceStickerInSet`](https://core.telegram.org/bots/api#replacestickerinset).
///
/// Use this method to replace an existing sticker in a sticker set with a new one. The method is equivalent to calling deleteStickerFromSet, then addStickerToSet, then setStickerPositionInSet. Returns True on success.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct ReplaceStickerInSet {
    /// User identifier of the sticker set owner
    pub user_id: i64,
    /// Sticker set name
    pub name: String,
    /// File identifier of the replaced sticker
    pub old_sticker: String,
    /// A JSON-serialized object with information about the added sticker. If exactly the same sticker had already been added to the set, then the set remains unchanged.
    pub sticker: model::InputSticker,
}

impl ReplaceStickerInSet {
    /// Construct a value with only the required fields set.
    pub fn new(
        user_id: i64,
        name: impl Into<String>,
        old_sticker: impl Into<String>,
        sticker: model::InputSticker,
    ) -> Self {
        Self {
            user_id,
            name: name.into(),
            old_sticker: old_sticker.into(),
            sticker,
        }
    }
}

impl Request for ReplaceStickerInSet {
    const METHOD: &'static str = "replaceStickerInSet";
    type Output = bool;
}

/// [`repostStory`](https://core.telegram.org/bots/api#repoststory).
///
/// Reposts a story on behalf of a business account from another business account. Both business accounts must be managed by the same bot, and the story on the source account must have been posted (or reposted) by the bot. Requires the can_manage_stories business bot right for both business accounts. Returns Story on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct RepostStory {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// Unique identifier of the chat which posted the story that should be reposted
    pub from_chat_id: i64,
    /// Unique identifier of the story that should be reposted
    pub from_story_id: i64,
    /// Period after which the story is moved to the archive, in seconds; must be one of 6 * 3600, 12 * 3600, 86400, or 2 * 86400
    pub active_period: i64,
    /// Pass True to keep the story accessible after it expires
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post_to_chat_page: Option<bool>,
    /// Pass True if the content of the story must be protected from forwarding and screenshotting
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
}

impl RepostStory {
    /// Construct a value with only the required fields set.
    pub fn new(
        business_connection_id: impl Into<String>,
        from_chat_id: i64,
        from_story_id: i64,
        active_period: i64,
    ) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            from_chat_id,
            from_story_id,
            active_period,
            post_to_chat_page: None,
            protect_content: None,
        }
    }
    /// Set [`Self::post_to_chat_page`].
    #[must_use]
    pub fn post_to_chat_page(mut self, value: bool) -> Self {
        self.post_to_chat_page = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
}

impl Request for RepostStory {
    const METHOD: &'static str = "repostStory";
    type Output = model::Story;
}

/// [`restrictChatMember`](https://core.telegram.org/bots/api#restrictchatmember).
///
/// Use this method to restrict a user in a supergroup. The bot must be an administrator in the supergroup for this to work and must have the appropriate administrator rights. Pass True for all permissions to lift restrictions from a user. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct RestrictChatMember {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Unique identifier of the target user
    pub user_id: i64,
    /// A JSON-serialized object for new user permissions
    pub permissions: model::ChatPermissions,
    /// Pass True if chat permissions are set independently. Otherwise, the can_send_other_messages and can_add_web_page_previews permissions will imply the can_send_messages, can_send_audios, can_send_documents, can_send_photos, can_send_videos, can_send_video_notes, and can_send_voice_notes permissions; the can_send_polls permission will imply the can_send_messages permission.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_independent_chat_permissions: Option<bool>,
    /// Date when restrictions will be lifted for the user; Unix time. If user is restricted for more than 366 days or less than 30 seconds from the current time, they are considered to be restricted forever.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until_date: Option<i64>,
}

impl RestrictChatMember {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        user_id: i64,
        permissions: model::ChatPermissions,
    ) -> Self {
        Self {
            chat_id: chat_id.into(),
            user_id,
            permissions,
            use_independent_chat_permissions: None,
            until_date: None,
        }
    }
    /// Set [`Self::use_independent_chat_permissions`].
    #[must_use]
    pub fn use_independent_chat_permissions(mut self, value: bool) -> Self {
        self.use_independent_chat_permissions = Some(value);
        self
    }
    /// Set [`Self::until_date`].
    #[must_use]
    pub fn until_date(mut self, value: i64) -> Self {
        self.until_date = Some(value);
        self
    }
}

impl Request for RestrictChatMember {
    const METHOD: &'static str = "restrictChatMember";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`revokeChatInviteLink`](https://core.telegram.org/bots/api#revokechatinvitelink).
///
/// Use this method to revoke an invite link created by the bot. If the primary link is revoked, a new link is automatically generated. The bot must be an administrator in the chat for this to work and must have the appropriate administrator rights. Returns the revoked invite link as ChatInviteLink object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct RevokeChatInviteLink {
    /// Unique identifier of the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// The invite link to revoke
    pub invite_link: String,
}

impl RevokeChatInviteLink {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, invite_link: impl Into<String>) -> Self {
        Self {
            chat_id: chat_id.into(),
            invite_link: invite_link.into(),
        }
    }
}

impl Request for RevokeChatInviteLink {
    const METHOD: &'static str = "revokeChatInviteLink";
    type Output = model::ChatInviteLink;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`savePreparedInlineMessage`](https://core.telegram.org/bots/api#savepreparedinlinemessage).
///
/// Stores a message that can be sent by a user of a Mini App. Returns a PreparedInlineMessage object.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SavePreparedInlineMessage {
    /// Unique identifier of the target user that can use the prepared message
    pub user_id: i64,
    /// A JSON-serialized object describing the message to be sent
    pub result: model::InlineQueryResult,
    /// Pass True if the message can be sent to private chats with users
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_user_chats: Option<bool>,
    /// Pass True if the message can be sent to private chats with bots
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_bot_chats: Option<bool>,
    /// Pass True if the message can be sent to group and supergroup chats
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_group_chats: Option<bool>,
    /// Pass True if the message can be sent to channel chats
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_channel_chats: Option<bool>,
}

impl SavePreparedInlineMessage {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64, result: model::InlineQueryResult) -> Self {
        Self {
            user_id,
            result,
            allow_user_chats: None,
            allow_bot_chats: None,
            allow_group_chats: None,
            allow_channel_chats: None,
        }
    }
    /// Set [`Self::allow_user_chats`].
    #[must_use]
    pub fn allow_user_chats(mut self, value: bool) -> Self {
        self.allow_user_chats = Some(value);
        self
    }
    /// Set [`Self::allow_bot_chats`].
    #[must_use]
    pub fn allow_bot_chats(mut self, value: bool) -> Self {
        self.allow_bot_chats = Some(value);
        self
    }
    /// Set [`Self::allow_group_chats`].
    #[must_use]
    pub fn allow_group_chats(mut self, value: bool) -> Self {
        self.allow_group_chats = Some(value);
        self
    }
    /// Set [`Self::allow_channel_chats`].
    #[must_use]
    pub fn allow_channel_chats(mut self, value: bool) -> Self {
        self.allow_channel_chats = Some(value);
        self
    }
}

impl Request for SavePreparedInlineMessage {
    const METHOD: &'static str = "savePreparedInlineMessage";
    type Output = model::PreparedInlineMessage;
}

/// [`savePreparedKeyboardButton`](https://core.telegram.org/bots/api#savepreparedkeyboardbutton).
///
/// Stores a keyboard button that can be used by a user within a Mini App. Returns a PreparedKeyboardButton object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SavePreparedKeyboardButton {
    /// Unique identifier of the target user that can use the button
    pub user_id: i64,
    /// A JSON-serialized object describing the button to be saved. The button must be of the type request_users, request_chat, or request_managed_bot.
    pub button: model::KeyboardButton,
}

impl SavePreparedKeyboardButton {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64, button: model::KeyboardButton) -> Self {
        Self { user_id, button }
    }
}

impl Request for SavePreparedKeyboardButton {
    const METHOD: &'static str = "savePreparedKeyboardButton";
    type Output = model::PreparedKeyboardButton;
}

/// [`sendAnimation`](https://core.telegram.org/bots/api#sendanimation).
///
/// Use this method to send animation files (GIF or H.264/MPEG-4 AVC video without sound). On success, the sent Message is returned. Bots can currently send animation files of up to 50 MB in size, this limit may be changed in the future.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendAnimation {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// Animation to send. Pass a file_id as String to send an animation that exists on the Telegram servers (recommended), pass an HTTP URL as a String for Telegram to get an animation from the Internet, or upload a new animation using multipart/form-data. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(skip_serializing_if = "FileSource::is_upload")]
    pub animation: FileSource,
    /// Duration of sent animation in seconds
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    /// Animation width
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// Animation height
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    /// Thumbnail of the file sent; can be ignored if thumbnail generation for the file is supported server-side. The thumbnail should be in JPEG format and less than 200 kB in size. A thumbnail's width and height should not exceed 320. Ignored if the file is not uploaded using multipart/form-data. Thumbnails can't be reused and can be only uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the thumbnail was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(skip_serializing_if = "FileSource::omit_from_json")]
    pub thumbnail: Option<FileSource>,
    /// Animation caption (may also be used when resending animation by file_id), 0-1024 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the animation caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// Pass True if the caption must be shown above the message media
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Pass True if the animation needs to be covered with a spoiler animation
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_spoiler: Option<bool>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendAnimation {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, animation: impl Into<FileSource>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            animation: animation.into(),
            duration: None,
            width: None,
            height: None,
            thumbnail: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            has_spoiler: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(
        callback_query_id: impl Into<String>,
        animation: impl Into<FileSource>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            animation: animation.into(),
            duration: None,
            width: None,
            height: None,
            thumbnail: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            has_spoiler: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::duration`].
    #[must_use]
    pub fn duration(mut self, value: i64) -> Self {
        self.duration = Some(value);
        self
    }
    /// Set [`Self::width`].
    #[must_use]
    pub fn width(mut self, value: i64) -> Self {
        self.width = Some(value);
        self
    }
    /// Set [`Self::height`].
    #[must_use]
    pub fn height(mut self, value: i64) -> Self {
        self.height = Some(value);
        self
    }
    /// Set [`Self::thumbnail`].
    #[must_use]
    pub fn thumbnail(mut self, value: impl Into<FileSource>) -> Self {
        self.thumbnail = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::has_spoiler`].
    #[must_use]
    pub fn has_spoiler(mut self, value: bool) -> Self {
        self.has_spoiler = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendAnimation {
    const METHOD: &'static str = "sendAnimation";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
    const FILE_FIELDS: &'static [&'static str] = &["animation", "thumbnail"];
    fn into_files(self) -> Vec<(String, InputFile)> {
        [
            self.animation
                .into_upload()
                .map(|file| ("animation".to_owned(), file)),
            self.thumbnail
                .and_then(FileSource::into_upload)
                .map(|file| ("thumbnail".to_owned(), file)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// [`sendAudio`](https://core.telegram.org/bots/api#sendaudio).
///
/// Use this method to send audio files, if you want Telegram clients to display them in the music player. Your audio must be in the .MP3 or .M4A format. On success, the sent Message is returned. Bots can currently send audio files of up to 50 MB in size, this limit may be changed in the future.
///
/// For sending voice messages, use the sendVoice method instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendAudio {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// Audio file to send. Pass a file_id as String to send an audio file that exists on the Telegram servers (recommended), pass an HTTP URL as a String for Telegram to get an audio file from the Internet, or upload a new one using multipart/form-data. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(skip_serializing_if = "FileSource::is_upload")]
    pub audio: FileSource,
    /// Audio caption, 0-1024 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the audio caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// Duration of the audio in seconds
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    /// Performer
    #[serde(skip_serializing_if = "Option::is_none")]
    pub performer: Option<String>,
    /// Track name
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Thumbnail of the file sent; can be ignored if thumbnail generation for the file is supported server-side. The thumbnail should be in JPEG format and less than 200 kB in size. A thumbnail's width and height should not exceed 320. Ignored if the file is not uploaded using multipart/form-data. Thumbnails can't be reused and can be only uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the thumbnail was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(skip_serializing_if = "FileSource::omit_from_json")]
    pub thumbnail: Option<FileSource>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendAudio {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, audio: impl Into<FileSource>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            audio: audio.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            duration: None,
            performer: None,
            title: None,
            thumbnail: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(
        callback_query_id: impl Into<String>,
        audio: impl Into<FileSource>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            audio: audio.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            duration: None,
            performer: None,
            title: None,
            thumbnail: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::duration`].
    #[must_use]
    pub fn duration(mut self, value: i64) -> Self {
        self.duration = Some(value);
        self
    }
    /// Set [`Self::performer`].
    #[must_use]
    pub fn performer(mut self, value: impl Into<String>) -> Self {
        self.performer = Some(value.into());
        self
    }
    /// Set [`Self::title`].
    #[must_use]
    pub fn title(mut self, value: impl Into<String>) -> Self {
        self.title = Some(value.into());
        self
    }
    /// Set [`Self::thumbnail`].
    #[must_use]
    pub fn thumbnail(mut self, value: impl Into<FileSource>) -> Self {
        self.thumbnail = Some(value.into());
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendAudio {
    const METHOD: &'static str = "sendAudio";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
    const FILE_FIELDS: &'static [&'static str] = &["audio", "thumbnail"];
    fn into_files(self) -> Vec<(String, InputFile)> {
        [
            self.audio
                .into_upload()
                .map(|file| ("audio".to_owned(), file)),
            self.thumbnail
                .and_then(FileSource::into_upload)
                .map(|file| ("thumbnail".to_owned(), file)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// [`sendChatAction`](https://core.telegram.org/bots/api#sendchataction).
///
/// Use this method when you need to tell the user that something is happening on the bot's side. The status is set for 5 seconds or less (when a message arrives from your bot, Telegram clients clear its typing status). Returns True on success.
///
/// We only recommend using this method when a response from the bot will take a noticeable amount of time to arrive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendChatAction {
    /// Unique identifier of the business connection on behalf of which the action will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot or supergroup in the format @username. Channel chats and channel direct messages chats aren't supported.
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread or topic of a forum; for supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Type of action to broadcast. Choose one, depending on what the user is about to receive: typing for text messages, upload_photo for photos, record_video or upload_video for videos, record_voice or upload_voice for voice notes, upload_document for general files, choose_sticker for stickers, find_location for location data, record_video_note or upload_video_note for video notes.
    pub action: String,
}

impl SendChatAction {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, action: impl Into<String>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: chat_id.into(),
            message_thread_id: None,
            action: action.into(),
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
}

impl Request for SendChatAction {
    const METHOD: &'static str = "sendChatAction";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`sendChatJoinRequestWebApp`](https://core.telegram.org/bots/api#sendchatjoinrequestwebapp).
///
/// Use this method to process a received chat join request query by showing a Mini App to the user before deciding the outcome. Call answerChatJoinRequestQuery to resolve the join request query based on the user interaction with the Mini App. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendChatJoinRequestWebApp {
    /// Unique identifier of the join request query
    pub chat_join_request_query_id: String,
    /// An HTTPS URL of a Web App to be opened with additional data as specified in Initializing Web Apps
    pub web_app_url: String,
}

impl SendChatJoinRequestWebApp {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_join_request_query_id: impl Into<String>,
        web_app_url: impl Into<String>,
    ) -> Self {
        Self {
            chat_join_request_query_id: chat_join_request_query_id.into(),
            web_app_url: web_app_url.into(),
        }
    }
}

impl Request for SendChatJoinRequestWebApp {
    const METHOD: &'static str = "sendChatJoinRequestWebApp";
    type Output = bool;
}

/// [`sendChecklist`](https://core.telegram.org/bots/api#sendchecklist).
///
/// Use this method to send a checklist on behalf of a connected business account. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendChecklist {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    pub business_connection_id: String,
    /// Unique identifier for the target chat or username of the target bot in the format @username
    pub chat_id: ChatId,
    /// A JSON-serialized object for the checklist to send
    pub checklist: model::InputChecklist,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Unique identifier of the message effect to be added to the message
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object for description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// A JSON-serialized object for an inline keyboard
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl SendChecklist {
    /// Construct a value with only the required fields set.
    pub fn new(
        business_connection_id: impl Into<String>,
        chat_id: impl Into<ChatId>,
        checklist: model::InputChecklist,
    ) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            chat_id: chat_id.into(),
            checklist,
            disable_notification: None,
            protect_content: None,
            message_effect_id: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for SendChecklist {
    const METHOD: &'static str = "sendChecklist";
    type Output = model::Message;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`sendContact`](https://core.telegram.org/bots/api#sendcontact).
///
/// Use this method to send phone contacts. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendContact {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// Contact's phone number
    pub phone_number: String,
    /// Contact's first name
    pub first_name: String,
    /// Contact's last name
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_name: Option<String>,
    /// Additional data about the contact in the form of a vCard, 0-2048 bytes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vcard: Option<String>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendContact {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        phone_number: impl Into<String>,
        first_name: impl Into<String>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            phone_number: phone_number.into(),
            first_name: first_name.into(),
            last_name: None,
            vcard: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(
        callback_query_id: impl Into<String>,
        phone_number: impl Into<String>,
        first_name: impl Into<String>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            phone_number: phone_number.into(),
            first_name: first_name.into(),
            last_name: None,
            vcard: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::last_name`].
    #[must_use]
    pub fn last_name(mut self, value: impl Into<String>) -> Self {
        self.last_name = Some(value.into());
        self
    }
    /// Set [`Self::vcard`].
    #[must_use]
    pub fn vcard(mut self, value: impl Into<String>) -> Self {
        self.vcard = Some(value.into());
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendContact {
    const METHOD: &'static str = "sendContact";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
}

/// [`sendDice`](https://core.telegram.org/bots/api#senddice).
///
/// Use this method to send an animated emoji that will display a random value. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendDice {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// Emoji on which the dice throw animation is based. Currently, must be one of "🎲", "🎯", "🏀", "⚽", "🎳", or "🎰". Dice can have values 1-6 for "🎲", "🎯" and "🎳", values 1-5 for "🏀" and "⚽", and values 1-64 for "🎰". Defaults to "🎲".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendDice {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: chat_id.into(),
            message_thread_id: None,
            direct_messages_topic_id: None,
            emoji: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::emoji`].
    #[must_use]
    pub fn emoji(mut self, value: impl Into<String>) -> Self {
        self.emoji = Some(value.into());
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendDice {
    const METHOD: &'static str = "sendDice";
    type Output = model::Message;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
}

/// [`sendDocument`](https://core.telegram.org/bots/api#senddocument).
///
/// Use this method to send general files. On success, the sent Message is returned. Bots can currently send files of any type of up to 50 MB in size, this limit may be changed in the future.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendDocument {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// File to send. Pass a file_id as String to send a file that exists on the Telegram servers (recommended), pass an HTTP URL as a String for Telegram to get a file from the Internet, or upload a new one using multipart/form-data. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(skip_serializing_if = "FileSource::is_upload")]
    pub document: FileSource,
    /// Thumbnail of the file sent; can be ignored if thumbnail generation for the file is supported server-side. The thumbnail should be in JPEG format and less than 200 kB in size. A thumbnail's width and height should not exceed 320. Ignored if the file is not uploaded using multipart/form-data. Thumbnails can't be reused and can be only uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the thumbnail was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(skip_serializing_if = "FileSource::omit_from_json")]
    pub thumbnail: Option<FileSource>,
    /// Document caption (may also be used when resending documents by file_id), 0-1024 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the document caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// Disables automatic server-side content type detection for files uploaded using multipart/form-data
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_content_type_detection: Option<bool>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendDocument {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, document: impl Into<FileSource>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            document: document.into(),
            thumbnail: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            disable_content_type_detection: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(
        callback_query_id: impl Into<String>,
        document: impl Into<FileSource>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            document: document.into(),
            thumbnail: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            disable_content_type_detection: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::thumbnail`].
    #[must_use]
    pub fn thumbnail(mut self, value: impl Into<FileSource>) -> Self {
        self.thumbnail = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::disable_content_type_detection`].
    #[must_use]
    pub fn disable_content_type_detection(mut self, value: bool) -> Self {
        self.disable_content_type_detection = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendDocument {
    const METHOD: &'static str = "sendDocument";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
    const FILE_FIELDS: &'static [&'static str] = &["document", "thumbnail"];
    fn into_files(self) -> Vec<(String, InputFile)> {
        [
            self.document
                .into_upload()
                .map(|file| ("document".to_owned(), file)),
            self.thumbnail
                .and_then(FileSource::into_upload)
                .map(|file| ("thumbnail".to_owned(), file)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// [`sendGame`](https://core.telegram.org/bots/api#sendgame).
///
/// Use this method to send a game. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendGame {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot in the format @username. Games can't be sent to channel direct messages chats and channel chats.
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Short name of the game, serves as the unique identifier for the game. Set up your games via @BotFather.
    pub game_short_name: String,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// A JSON-serialized object for an inline keyboard. If empty, one 'Play game_title' button will be shown. If not empty, the first button must launch the game.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl SendGame {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, game_short_name: impl Into<String>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: chat_id.into(),
            message_thread_id: None,
            game_short_name: game_short_name.into(),
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for SendGame {
    const METHOD: &'static str = "sendGame";
    type Output = model::Message;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
}

/// [`sendGift`](https://core.telegram.org/bots/api#sendgift).
///
/// Sends a gift to the given user or channel chat. The gift can't be converted to Telegram Stars by the receiver. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendGift {
    /// Required if chat_id is not specified. Unique identifier of the target user who will receive the gift.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<i64>,
    /// Required if user_id is not specified. Unique identifier for the chat that will receive the gift or username of the channel in the format @username.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Identifier of the gift; limited gifts can't be sent to channel chats
    pub gift_id: String,
    /// Pass True to pay for the gift upgrade from the bot's balance, thereby making the upgrade free for the receiver
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pay_for_upgrade: Option<bool>,
    /// Text that will be shown along with the gift; 0-128 characters
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Mode for parsing entities in the text. See formatting options for more details. Entities other than "bold", "italic", "underline", "strikethrough", "spoiler", "custom_emoji", and "date_time" are ignored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the gift text. It can be specified instead of text_parse_mode. Entities other than "bold", "italic", "underline", "strikethrough", "spoiler", "custom_emoji", and "date_time" are ignored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_entities: Option<Vec<model::MessageEntity>>,
}

impl SendGift {
    /// Construct a value with only the required fields set.
    pub fn new(gift_id: impl Into<String>) -> Self {
        Self {
            user_id: None,
            chat_id: None,
            gift_id: gift_id.into(),
            pay_for_upgrade: None,
            text: None,
            text_parse_mode: None,
            text_entities: None,
        }
    }
    /// Set [`Self::user_id`].
    #[must_use]
    pub fn user_id(mut self, value: i64) -> Self {
        self.user_id = Some(value);
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::pay_for_upgrade`].
    #[must_use]
    pub fn pay_for_upgrade(mut self, value: bool) -> Self {
        self.pay_for_upgrade = Some(value);
        self
    }
    /// Set [`Self::text`].
    #[must_use]
    pub fn text(mut self, value: impl Into<String>) -> Self {
        self.text = Some(value.into());
        self
    }
    /// Set [`Self::text_parse_mode`].
    #[must_use]
    pub fn text_parse_mode(mut self, value: impl Into<String>) -> Self {
        self.text_parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::text_entities`].
    #[must_use]
    pub fn text_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.text_entities = Some(value);
        self
    }
}

impl Request for SendGift {
    const METHOD: &'static str = "sendGift";
    type Output = bool;
    fn validate(&self) -> Result<(), &'static str> {
        validate::gift(self.chat_id.is_some(), self.user_id.is_some())
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
}

/// [`sendInvoice`](https://core.telegram.org/bots/api#sendinvoice).
///
/// Use this method to send invoices. On success, the sent Message is returned.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendInvoice {
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// Product name, 1-32 characters
    pub title: String,
    /// Product description, 1-255 characters
    pub description: String,
    /// Bot-defined invoice payload, 1-128 bytes. This will not be displayed to the user, use it for your internal processes.
    pub payload: String,
    /// Payment provider token, obtained via @BotFather. Pass an empty string for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_token: Option<String>,
    /// Three-letter ISO 4217 currency code, see more on currencies. Pass "XTR" for payments in Telegram Stars.
    pub currency: String,
    /// Price breakdown, a JSON-serialized list of components (e.g. product price, tax, discount, delivery cost, delivery tax, bonus, etc.). Must contain exactly one item for payments in Telegram Stars.
    pub prices: Vec<model::LabeledPrice>,
    /// The maximum accepted amount for tips in the smallest units of the currency (integer, not float/double). For example, for a maximum tip of US$ 1.45 pass max_tip_amount = 145. See the exp parameter in currencies.json, it shows the number of digits past the decimal point for each currency (2 for the majority of currencies). Defaults to 0. Not supported for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tip_amount: Option<i64>,
    /// A JSON-serialized Array of suggested amounts of tips in the smallest units of the currency (integer, not float/double). At most 4 suggested tip amounts can be specified. The suggested tip amounts must be positive, passed in a strictly increased order and must not exceed max_tip_amount.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_tip_amounts: Option<Vec<i64>>,
    /// Unique deep-linking parameter. If left empty, forwarded copies of the sent message will have a Pay button, allowing multiple users to pay directly from the forwarded message, using the same invoice. If non-empty, forwarded copies of the sent message will have a URL button with a deep link to the bot (instead of a Pay button), with the value used as the start parameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_parameter: Option<String>,
    /// JSON-serialized data about the invoice, which will be shared with the payment provider. A detailed description of required fields should be provided by the payment provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_data: Option<String>,
    /// URL of the product photo for the invoice. Can be a photo of the goods or a marketing image for a service. People like it better when they see what they are paying for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub photo_url: Option<String>,
    /// Photo size in bytes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub photo_size: Option<i64>,
    /// Photo width
    #[serde(skip_serializing_if = "Option::is_none")]
    pub photo_width: Option<i64>,
    /// Photo height
    #[serde(skip_serializing_if = "Option::is_none")]
    pub photo_height: Option<i64>,
    /// Pass True if you require the user's full name to complete the order. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_name: Option<bool>,
    /// Pass True if you require the user's phone number to complete the order. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_phone_number: Option<bool>,
    /// Pass True if you require the user's email address to complete the order. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_email: Option<bool>,
    /// Pass True if you require the user's shipping address to complete the order. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_shipping_address: Option<bool>,
    /// Pass True if the user's phone number should be sent to the provider. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_phone_number_to_provider: Option<bool>,
    /// Pass True if the user's email address should be sent to the provider. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_email_to_provider: Option<bool>,
    /// Pass True if the final price depends on the shipping method. Ignored for payments in Telegram Stars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_flexible: Option<bool>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// A JSON-serialized object for an inline keyboard. If empty, one 'Pay total price' button will be shown. If not empty, the first button must be a Pay button.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl fmt::Debug for SendInvoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SendInvoice").finish_non_exhaustive()
    }
}
impl SendInvoice {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        title: impl Into<String>,
        description: impl Into<String>,
        payload: impl Into<String>,
        currency: impl Into<String>,
        prices: Vec<model::LabeledPrice>,
    ) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_thread_id: None,
            direct_messages_topic_id: None,
            title: title.into(),
            description: description.into(),
            payload: payload.into(),
            provider_token: None,
            currency: currency.into(),
            prices,
            max_tip_amount: None,
            suggested_tip_amounts: None,
            start_parameter: None,
            provider_data: None,
            photo_url: None,
            photo_size: None,
            photo_width: None,
            photo_height: None,
            need_name: None,
            need_phone_number: None,
            need_email: None,
            need_shipping_address: None,
            send_phone_number_to_provider: None,
            send_email_to_provider: None,
            is_flexible: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::provider_token`].
    #[must_use]
    pub fn provider_token(mut self, value: impl Into<String>) -> Self {
        self.provider_token = Some(value.into());
        self
    }
    /// Set [`Self::max_tip_amount`].
    #[must_use]
    pub fn max_tip_amount(mut self, value: i64) -> Self {
        self.max_tip_amount = Some(value);
        self
    }
    /// Set [`Self::suggested_tip_amounts`].
    #[must_use]
    pub fn suggested_tip_amounts(mut self, value: Vec<i64>) -> Self {
        self.suggested_tip_amounts = Some(value);
        self
    }
    /// Set [`Self::start_parameter`].
    #[must_use]
    pub fn start_parameter(mut self, value: impl Into<String>) -> Self {
        self.start_parameter = Some(value.into());
        self
    }
    /// Set [`Self::provider_data`].
    #[must_use]
    pub fn provider_data(mut self, value: impl Into<String>) -> Self {
        self.provider_data = Some(value.into());
        self
    }
    /// Set [`Self::photo_url`].
    #[must_use]
    pub fn photo_url(mut self, value: impl Into<String>) -> Self {
        self.photo_url = Some(value.into());
        self
    }
    /// Set [`Self::photo_size`].
    #[must_use]
    pub fn photo_size(mut self, value: i64) -> Self {
        self.photo_size = Some(value);
        self
    }
    /// Set [`Self::photo_width`].
    #[must_use]
    pub fn photo_width(mut self, value: i64) -> Self {
        self.photo_width = Some(value);
        self
    }
    /// Set [`Self::photo_height`].
    #[must_use]
    pub fn photo_height(mut self, value: i64) -> Self {
        self.photo_height = Some(value);
        self
    }
    /// Set [`Self::need_name`].
    #[must_use]
    pub fn need_name(mut self, value: bool) -> Self {
        self.need_name = Some(value);
        self
    }
    /// Set [`Self::need_phone_number`].
    #[must_use]
    pub fn need_phone_number(mut self, value: bool) -> Self {
        self.need_phone_number = Some(value);
        self
    }
    /// Set [`Self::need_email`].
    #[must_use]
    pub fn need_email(mut self, value: bool) -> Self {
        self.need_email = Some(value);
        self
    }
    /// Set [`Self::need_shipping_address`].
    #[must_use]
    pub fn need_shipping_address(mut self, value: bool) -> Self {
        self.need_shipping_address = Some(value);
        self
    }
    /// Set [`Self::send_phone_number_to_provider`].
    #[must_use]
    pub fn send_phone_number_to_provider(mut self, value: bool) -> Self {
        self.send_phone_number_to_provider = Some(value);
        self
    }
    /// Set [`Self::send_email_to_provider`].
    #[must_use]
    pub fn send_email_to_provider(mut self, value: bool) -> Self {
        self.send_email_to_provider = Some(value);
        self
    }
    /// Set [`Self::is_flexible`].
    #[must_use]
    pub fn is_flexible(mut self, value: bool) -> Self {
        self.is_flexible = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for SendInvoice {
    const METHOD: &'static str = "sendInvoice";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::invoice(&self.currency, self.provider_token.as_deref(), &self.prices)
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
}

/// [`sendLivePhoto`](https://core.telegram.org/bots/api#sendlivephoto).
///
/// Use this method to send live photos. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendLivePhoto {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// Live photo video to send. The video must be no longer than 10 seconds and must not exceed 10 MB in size. Pass a file_id as String to send a video that exists on the Telegram servers (recommended) or upload a new video using multipart/form-data. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>. Sending live photos by a URL is currently unsupported.
    #[serde(skip_serializing_if = "FileSource::is_upload")]
    pub live_photo: FileSource,
    /// The static photo to send. Pass a file_id as String to send a photo that exists on the Telegram servers (recommended) or upload a new video using multipart/form-data. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>. Sending live photos by a URL is currently unsupported.
    #[serde(skip_serializing_if = "FileSource::is_upload")]
    pub photo: FileSource,
    /// Video caption (may also be used when resending videos by file_id), 0-1024 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the video caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// Pass True if the caption must be shown above the message media
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Pass True if the video needs to be covered with a spoiler animation
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_spoiler: Option<bool>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendLivePhoto {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        live_photo: impl Into<FileSource>,
        photo: impl Into<FileSource>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            live_photo: live_photo.into(),
            photo: photo.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            has_spoiler: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(
        callback_query_id: impl Into<String>,
        live_photo: impl Into<FileSource>,
        photo: impl Into<FileSource>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            live_photo: live_photo.into(),
            photo: photo.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            has_spoiler: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::has_spoiler`].
    #[must_use]
    pub fn has_spoiler(mut self, value: bool) -> Self {
        self.has_spoiler = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendLivePhoto {
    const METHOD: &'static str = "sendLivePhoto";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
    const FILE_FIELDS: &'static [&'static str] = &["live_photo", "photo"];
    fn into_files(self) -> Vec<(String, InputFile)> {
        [
            self.live_photo
                .into_upload()
                .map(|file| ("live_photo".to_owned(), file)),
            self.photo
                .into_upload()
                .map(|file| ("photo".to_owned(), file)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// [`sendLocation`](https://core.telegram.org/bots/api#sendlocation).
///
/// Use this method to send point on the map. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendLocation {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// Latitude of the location
    pub latitude: f64,
    /// Longitude of the location
    pub longitude: f64,
    /// The radius of uncertainty for the location, measured in meters; 0-1500
    #[serde(skip_serializing_if = "Option::is_none")]
    pub horizontal_accuracy: Option<f64>,
    /// Period in seconds during which the location will be updated (see Live Locations), must be between 60 and 86400, or 0x7FFFFFFF for live locations that can be edited indefinitely. Must be 0 for ephemeral messages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_period: Option<i64>,
    /// For live locations, a direction in which the user is moving, in degrees. Must be between 1 and 360 if specified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading: Option<i64>,
    /// For live locations, a maximum distance for proximity alerts about approaching another chat member, in meters. Must be between 1 and 100000 if specified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proximity_alert_radius: Option<i64>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendLocation {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, latitude: f64, longitude: f64) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            latitude,
            longitude,
            horizontal_accuracy: None,
            live_period: None,
            heading: None,
            proximity_alert_radius: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(
        callback_query_id: impl Into<String>,
        latitude: f64,
        longitude: f64,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            latitude,
            longitude,
            horizontal_accuracy: None,
            live_period: None,
            heading: None,
            proximity_alert_radius: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::horizontal_accuracy`].
    #[must_use]
    pub fn horizontal_accuracy(mut self, value: f64) -> Self {
        self.horizontal_accuracy = Some(value);
        self
    }
    /// Set [`Self::live_period`].
    #[must_use]
    pub fn live_period(mut self, value: i64) -> Self {
        self.live_period = Some(value);
        self
    }
    /// Set [`Self::heading`].
    #[must_use]
    pub fn heading(mut self, value: i64) -> Self {
        self.heading = Some(value);
        self
    }
    /// Set [`Self::proximity_alert_radius`].
    #[must_use]
    pub fn proximity_alert_radius(mut self, value: i64) -> Self {
        self.proximity_alert_radius = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendLocation {
    const METHOD: &'static str = "sendLocation";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
}

/// One of the Bot API alternatives for `media`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[serde(tag = "type")]
pub enum AlbumItem {
    /// A [`model::InputMediaAudio`].
    #[serde(rename = "audio")]
    Audio(model::InputMediaAudio),
    /// A [`model::InputMediaDocument`].
    #[serde(rename = "document")]
    Document(model::InputMediaDocument),
    /// A [`model::InputMediaLivePhoto`].
    #[serde(rename = "live_photo")]
    LivePhoto(model::InputMediaLivePhoto),
    /// A [`model::InputMediaPhoto`].
    #[serde(rename = "photo")]
    Photo(model::InputMediaPhoto),
    /// A [`model::InputMediaVideo`].
    #[serde(rename = "video")]
    Video(model::InputMediaVideo),
}
impl From<model::InputMediaAudio> for AlbumItem {
    fn from(value: model::InputMediaAudio) -> Self {
        Self::Audio(value)
    }
}
impl From<model::InputMediaDocument> for AlbumItem {
    fn from(value: model::InputMediaDocument) -> Self {
        Self::Document(value)
    }
}
impl From<model::InputMediaLivePhoto> for AlbumItem {
    fn from(value: model::InputMediaLivePhoto) -> Self {
        Self::LivePhoto(value)
    }
}
impl From<model::InputMediaPhoto> for AlbumItem {
    fn from(value: model::InputMediaPhoto) -> Self {
        Self::Photo(value)
    }
}
impl From<model::InputMediaVideo> for AlbumItem {
    fn from(value: model::InputMediaVideo) -> Self {
        Self::Video(value)
    }
}

/// [`sendMediaGroup`](https://core.telegram.org/bots/api#sendmediagroup).
///
/// Use this method to send a group of photos, live photos, videos, documents or audios as an album. Documents and audio files can be only grouped in an album with messages of the same type. On success, an Array of Message objects that were sent is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendMediaGroup {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the messages will be sent; required if the messages are sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized Array describing messages to be sent, must include 2-10 items
    pub media: Vec<AlbumItem>,
    /// Sends messages silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent messages from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    #[serde(skip)]
    pub(crate) attachments: Vec<(String, InputFile)>,
}

impl SendMediaGroup {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, media: impl Into<crate::AlbumInput>) -> Self {
        let album: crate::AlbumInput = media.into();
        Self {
            business_connection_id: None,
            chat_id: chat_id.into(),
            message_thread_id: None,
            direct_messages_topic_id: None,
            media: album.media,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            reply_parameters: None,
            attachments: album.attachments,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
}

impl Request for SendMediaGroup {
    const METHOD: &'static str = "sendMediaGroup";
    type Output = Vec<model::Message>;
    fn validate(&self) -> Result<(), &'static str> {
        validate::send_media_group(&self.media)
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
    fn into_files(self) -> Vec<(String, InputFile)> {
        self.attachments
    }
}

/// [`sendMessage`](https://core.telegram.org/bots/api#sendmessage).
///
/// Use this method to send text messages. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendMessage {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// Text of the message to be sent, 1-4096 characters after entities parsing
    pub text: String,
    /// Mode for parsing entities in the message text. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in message text, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entities: Option<Vec<model::MessageEntity>>,
    /// Link preview generation options for the message
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_preview_options: Option<model::LinkPreviewOptions>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendMessage {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, text: impl Into<String>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            text: text.into(),
            parse_mode: None,
            entities: None,
            link_preview_options: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(callback_query_id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            text: text.into(),
            parse_mode: None,
            entities: None,
            link_preview_options: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::entities`].
    #[must_use]
    pub fn entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.entities = Some(value);
        self
    }
    /// Set [`Self::link_preview_options`].
    #[must_use]
    pub fn link_preview_options(mut self, value: model::LinkPreviewOptions) -> Self {
        self.link_preview_options = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendMessage {
    const METHOD: &'static str = "sendMessage";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
}

/// [`sendMessageDraft`](https://core.telegram.org/bots/api#sendmessagedraft).
///
/// Use this method to stream a partial message to a user while the message is being generated. Note that the streamed draft is ephemeral and acts as a temporary 30-second preview - once the output is finalized, you must call sendMessage with the complete message to persist it in the user's chat. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendMessageDraft {
    /// Unique identifier for the target private chat
    pub chat_id: i64,
    /// Unique identifier for the target message thread
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Unique identifier of the message draft; must be non-zero. Changes to drafts with the same identifier are animated. Otherwise, the draft is replaced without animation.
    pub draft_id: i64,
    /// Text of the message to be sent, 0-4096 characters after entities parsing. Pass an empty text to show a "Thinking..." placeholder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Mode for parsing entities in the message text. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in message text, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entities: Option<Vec<model::MessageEntity>>,
    /// Pass True to show the user a button to stop further drafts. The bot will receive an Update "stopped_message_generation" if the user presses the button.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_stop: Option<bool>,
    /// Pass True to keep the draft in the chat when the button is pressed. The draft will still disappear after a short time or if the bot sends a message. To fully preserve the partial draft, the bot should send it as a new message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep_on_stop: Option<bool>,
}

impl SendMessageDraft {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: i64, draft_id: i64) -> Self {
        Self {
            chat_id,
            message_thread_id: None,
            draft_id,
            text: None,
            parse_mode: None,
            entities: None,
            can_stop: None,
            keep_on_stop: None,
        }
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::text`].
    #[must_use]
    pub fn text(mut self, value: impl Into<String>) -> Self {
        self.text = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::entities`].
    #[must_use]
    pub fn entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.entities = Some(value);
        self
    }
    /// Set [`Self::can_stop`].
    #[must_use]
    pub fn can_stop(mut self, value: bool) -> Self {
        self.can_stop = Some(value);
        self
    }
    /// Set [`Self::keep_on_stop`].
    #[must_use]
    pub fn keep_on_stop(mut self, value: bool) -> Self {
        self.keep_on_stop = Some(value);
        self
    }
}

impl Request for SendMessageDraft {
    const METHOD: &'static str = "sendMessageDraft";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        Some(self.chat_id)
    }
}

/// [`sendPaidMedia`](https://core.telegram.org/bots/api#sendpaidmedia).
///
/// Use this method to send paid media. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendPaidMedia {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username. If the chat is a channel, all Telegram Star proceeds from this media will be credited to the chat's balance. Otherwise, they will be credited to the bot's balance.
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// The number of Telegram Stars that must be paid to buy access to the media; 1-25000
    pub star_count: i64,
    /// A JSON-serialized Array describing the media to be sent; up to 10 items
    pub media: Vec<model::InputPaidMedia>,
    /// Bot-defined paid media payload, 0-128 bytes. This will not be displayed to the user, use it for your internal processes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<String>,
    /// Media caption, 0-1024 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the media caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// Pass True if the caption must be shown above the message media
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendPaidMedia {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        star_count: i64,
        media: Vec<model::InputPaidMedia>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: chat_id.into(),
            message_thread_id: None,
            direct_messages_topic_id: None,
            star_count,
            media,
            payload: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::payload`].
    #[must_use]
    pub fn payload(mut self, value: impl Into<String>) -> Self {
        self.payload = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendPaidMedia {
    const METHOD: &'static str = "sendPaidMedia";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::send_paid_media(self.star_count, &self.media)
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
}

/// [`sendPhoto`](https://core.telegram.org/bots/api#sendphoto).
///
/// Use this method to send photos. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendPhoto {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// Photo to send. Pass a file_id as String to send a photo that exists on the Telegram servers (recommended), pass an HTTP URL as a String for Telegram to get a photo from the Internet, or upload a new photo using multipart/form-data. The photo must be at most 10 MB in size. The photo's width and height must not exceed 10000 in total. Width and height ratio must be at most 20. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(skip_serializing_if = "FileSource::is_upload")]
    pub photo: FileSource,
    /// Photo caption (may also be used when resending photos by file_id), 0-1024 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the photo caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// Pass True if the caption must be shown above the message media
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Pass True if the photo needs to be covered with a spoiler animation
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_spoiler: Option<bool>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendPhoto {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, photo: impl Into<FileSource>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            photo: photo.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            has_spoiler: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(
        callback_query_id: impl Into<String>,
        photo: impl Into<FileSource>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            photo: photo.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            has_spoiler: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::has_spoiler`].
    #[must_use]
    pub fn has_spoiler(mut self, value: bool) -> Self {
        self.has_spoiler = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendPhoto {
    const METHOD: &'static str = "sendPhoto";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
    const FILE_FIELDS: &'static [&'static str] = &["photo"];
    fn into_files(self) -> Vec<(String, InputFile)> {
        [self
            .photo
            .into_upload()
            .map(|file| ("photo".to_owned(), file))]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// [`sendPoll`](https://core.telegram.org/bots/api#sendpoll).
///
/// Use this method to send a native poll. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendPoll {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username. Polls can't be sent to channel direct messages chats.
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Poll question, 1-300 characters
    pub question: String,
    /// Mode for parsing entities in the question. See formatting options for more details. Currently, only custom emoji entities are allowed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question_parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the poll question. It can be specified instead of question_parse_mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question_entities: Option<Vec<model::MessageEntity>>,
    /// A JSON-serialized list of 1-12 answer options
    pub options: Vec<model::InputPollOption>,
    /// True, if the poll needs to be anonymous, defaults to True
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_anonymous: Option<bool>,
    /// Poll type, "quiz" or "regular", defaults to "regular"
    #[serde(rename = "type")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Pass True if the poll allows multiple answers, defaults to False
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allows_multiple_answers: Option<bool>,
    /// Pass True if the poll allows to change chosen answer options, defaults to False for quizzes and to True for regular polls
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allows_revoting: Option<bool>,
    /// Pass True if the poll options must be shown in random order
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shuffle_options: Option<bool>,
    /// Pass True if answer options can be added to the poll after creation; not supported for anonymous polls and quizzes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_adding_options: Option<bool>,
    /// Pass True if poll results must be shown only after the poll closes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hide_results_until_closes: Option<bool>,
    /// Pass True if voting is limited to users who have been members of the chat where the poll is being sent for more than 24 hours; for channel chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub members_only: Option<bool>,
    /// A JSON-serialized list of 0-12 two-letter ISO 3166-1 alpha-2 country codes indicating the countries from which users can vote in the poll; for channel chats only. Use "FT" as a country code to allow users with anonymous numbers to vote. If omitted or empty, then users from any country can participate in the poll.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country_codes: Option<Vec<String>>,
    /// A JSON-serialized list of monotonically increasing 0-based identifiers of the correct answer options, required for polls in quiz mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub correct_option_ids: Option<Vec<i64>>,
    /// Text that is shown when a user chooses an incorrect answer or taps on the lamp icon in a quiz-style poll, 0-200 characters with at most 2 line feeds after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
    /// Mode for parsing entities in the explanation. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explanation_parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the poll explanation. It can be specified instead of explanation_parse_mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explanation_entities: Option<Vec<model::MessageEntity>>,
    /// Media added to the quiz explanation
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explanation_media: Option<model::InputPollMedia>,
    /// Amount of time in seconds the poll will be active after creation, 5-2628000. Can't be used together with close_date.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_period: Option<i64>,
    /// Point in time (Unix timestamp) when the poll will be automatically closed. Must be at least 5 and no more than 2628000 seconds in the future. Can't be used together with open_period.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub close_date: Option<i64>,
    /// Pass True if the poll needs to be immediately closed. This can be useful for poll preview.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_closed: Option<bool>,
    /// Description of the poll to be sent, 0-1024 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Mode for parsing entities in the poll description. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description_parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the poll description, which can be specified instead of description_parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description_entities: Option<Vec<model::MessageEntity>>,
    /// Media added to the poll description
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media: Option<model::InputPollMedia>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendPoll {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        question: impl Into<String>,
        options: Vec<model::InputPollOption>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: chat_id.into(),
            message_thread_id: None,
            question: question.into(),
            question_parse_mode: None,
            question_entities: None,
            options,
            is_anonymous: None,
            kind: None,
            allows_multiple_answers: None,
            allows_revoting: None,
            shuffle_options: None,
            allow_adding_options: None,
            hide_results_until_closes: None,
            members_only: None,
            country_codes: None,
            correct_option_ids: None,
            explanation: None,
            explanation_parse_mode: None,
            explanation_entities: None,
            explanation_media: None,
            open_period: None,
            close_date: None,
            is_closed: None,
            description: None,
            description_parse_mode: None,
            description_entities: None,
            media: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::question_parse_mode`].
    #[must_use]
    pub fn question_parse_mode(mut self, value: impl Into<String>) -> Self {
        self.question_parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::question_entities`].
    #[must_use]
    pub fn question_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.question_entities = Some(value);
        self
    }
    /// Set [`Self::is_anonymous`].
    #[must_use]
    pub fn is_anonymous(mut self, value: bool) -> Self {
        self.is_anonymous = Some(value);
        self
    }
    /// Set [`Self::kind`].
    #[must_use]
    pub fn kind(mut self, value: impl Into<String>) -> Self {
        self.kind = Some(value.into());
        self
    }
    /// Set [`Self::allows_multiple_answers`].
    #[must_use]
    pub fn allows_multiple_answers(mut self, value: bool) -> Self {
        self.allows_multiple_answers = Some(value);
        self
    }
    /// Set [`Self::allows_revoting`].
    #[must_use]
    pub fn allows_revoting(mut self, value: bool) -> Self {
        self.allows_revoting = Some(value);
        self
    }
    /// Set [`Self::shuffle_options`].
    #[must_use]
    pub fn shuffle_options(mut self, value: bool) -> Self {
        self.shuffle_options = Some(value);
        self
    }
    /// Set [`Self::allow_adding_options`].
    #[must_use]
    pub fn allow_adding_options(mut self, value: bool) -> Self {
        self.allow_adding_options = Some(value);
        self
    }
    /// Set [`Self::hide_results_until_closes`].
    #[must_use]
    pub fn hide_results_until_closes(mut self, value: bool) -> Self {
        self.hide_results_until_closes = Some(value);
        self
    }
    /// Set [`Self::members_only`].
    #[must_use]
    pub fn members_only(mut self, value: bool) -> Self {
        self.members_only = Some(value);
        self
    }
    /// Set [`Self::country_codes`].
    #[must_use]
    pub fn country_codes(mut self, value: Vec<String>) -> Self {
        self.country_codes = Some(value);
        self
    }
    /// Set [`Self::correct_option_ids`].
    #[must_use]
    pub fn correct_option_ids(mut self, value: Vec<i64>) -> Self {
        self.correct_option_ids = Some(value);
        self
    }
    /// Set [`Self::explanation`].
    #[must_use]
    pub fn explanation(mut self, value: impl Into<String>) -> Self {
        self.explanation = Some(value.into());
        self
    }
    /// Set [`Self::explanation_parse_mode`].
    #[must_use]
    pub fn explanation_parse_mode(mut self, value: impl Into<String>) -> Self {
        self.explanation_parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::explanation_entities`].
    #[must_use]
    pub fn explanation_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.explanation_entities = Some(value);
        self
    }
    /// Set [`Self::explanation_media`].
    #[must_use]
    pub fn explanation_media(mut self, value: model::InputPollMedia) -> Self {
        self.explanation_media = Some(value);
        self
    }
    /// Set [`Self::open_period`].
    #[must_use]
    pub fn open_period(mut self, value: i64) -> Self {
        self.open_period = Some(value);
        self
    }
    /// Set [`Self::close_date`].
    #[must_use]
    pub fn close_date(mut self, value: i64) -> Self {
        self.close_date = Some(value);
        self
    }
    /// Set [`Self::is_closed`].
    #[must_use]
    pub fn is_closed(mut self, value: bool) -> Self {
        self.is_closed = Some(value);
        self
    }
    /// Set [`Self::description`].
    #[must_use]
    pub fn description(mut self, value: impl Into<String>) -> Self {
        self.description = Some(value.into());
        self
    }
    /// Set [`Self::description_parse_mode`].
    #[must_use]
    pub fn description_parse_mode(mut self, value: impl Into<String>) -> Self {
        self.description_parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::description_entities`].
    #[must_use]
    pub fn description_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.description_entities = Some(value);
        self
    }
    /// Set [`Self::media`].
    #[must_use]
    pub fn media(mut self, value: model::InputPollMedia) -> Self {
        self.media = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendPoll {
    const METHOD: &'static str = "sendPoll";
    type Output = model::Message;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
}

/// [`sendRichMessage`](https://core.telegram.org/bots/api#sendrichmessage).
///
/// Use this method to send rich messages. If the message contains a block with a media element, then the bot must have the right to send the media to the chat. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendRichMessage {
    /// Unique identifier of the business connection on behalf of which the message will be sent. Bot can send rich messages on behalf of a business account only if the corresponding user can send rich messages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// The message to be sent
    pub rich_message: model::InputRichMessage,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendRichMessage {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, rich_message: model::InputRichMessage) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            rich_message,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(
        callback_query_id: impl Into<String>,
        rich_message: model::InputRichMessage,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            rich_message,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendRichMessage {
    const METHOD: &'static str = "sendRichMessage";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
}

/// [`sendRichMessageDraft`](https://core.telegram.org/bots/api#sendrichmessagedraft).
///
/// Use this method to stream a partial rich message to a user while the message is being generated. Note that the streamed draft is ephemeral and acts as a temporary 30-second preview - once the output is finalized, you must call sendRichMessage with the complete message to persist it in the user's chat. Returns True on success.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendRichMessageDraft {
    /// Unique identifier for the target private chat
    pub chat_id: i64,
    /// Unique identifier for the target message thread
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Unique identifier of the message draft; must be non-zero. Changes to drafts with the same identifier are animated. Otherwise, the draft is replaced without animation.
    pub draft_id: i64,
    /// The partial message to be streamed. Direct upload of new files and explicit upload of files by a URL isn't supported.
    pub rich_message: model::InputRichMessage,
    /// Pass True to show the user a button to stop further drafts. The bot will receive an Update "stopped_message_generation" if the user presses the button.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_stop: Option<bool>,
    /// Pass True to keep the draft in the chat when the button is pressed. The draft will still disappear after a short time or if the bot sends a message. To fully preserve the partial draft, the bot should send it as a new message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep_on_stop: Option<bool>,
}

impl SendRichMessageDraft {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: i64, draft_id: i64, rich_message: model::InputRichMessage) -> Self {
        Self {
            chat_id,
            message_thread_id: None,
            draft_id,
            rich_message,
            can_stop: None,
            keep_on_stop: None,
        }
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::can_stop`].
    #[must_use]
    pub fn can_stop(mut self, value: bool) -> Self {
        self.can_stop = Some(value);
        self
    }
    /// Set [`Self::keep_on_stop`].
    #[must_use]
    pub fn keep_on_stop(mut self, value: bool) -> Self {
        self.keep_on_stop = Some(value);
        self
    }
}

impl Request for SendRichMessageDraft {
    const METHOD: &'static str = "sendRichMessageDraft";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        Some(self.chat_id)
    }
}

/// [`sendSharedWidget`](https://core.telegram.org/bots/api#sendsharedwidget).
///
/// Use this method to send again a shared widget created by the bot. Currently, in the production environment, widgets can be sent only to private chats, and sent widgets automatically have protected content and therefore can't be forwarded. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendSharedWidget {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Unique identifier of the shared widget
    pub widget_id: String,
    /// Data of the widget, which is specific to the message, 0-1024 bytes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_data: Option<String>,
    /// Widget caption, 0-1024 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the widget caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// Pass True if the caption must be shown above the widget
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendSharedWidget {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, widget_id: impl Into<String>) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_thread_id: None,
            widget_id: widget_id.into(),
            chat_data: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::chat_data`].
    #[must_use]
    pub fn chat_data(mut self, value: impl Into<String>) -> Self {
        self.chat_data = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendSharedWidget {
    const METHOD: &'static str = "sendSharedWidget";
    type Output = model::Message;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
}

/// [`sendSticker`](https://core.telegram.org/bots/api#sendsticker).
///
/// Use this method to send static .WEBP, animated .TGS, or video .WEBM stickers. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendSticker {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// Sticker to send. Pass a file_id as String to send a file that exists on the Telegram servers (recommended), pass an HTTP URL as a String for Telegram to get a .WEBP sticker from the Internet, or upload a new .WEBP, .TGS, or .WEBM sticker using multipart/form-data. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>. Video and animated stickers can't be sent via an HTTP URL.
    #[serde(skip_serializing_if = "FileSource::is_upload")]
    pub sticker: FileSource,
    /// Emoji associated with the sticker; only for just uploaded stickers
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendSticker {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, sticker: impl Into<FileSource>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            sticker: sticker.into(),
            emoji: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(
        callback_query_id: impl Into<String>,
        sticker: impl Into<FileSource>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            sticker: sticker.into(),
            emoji: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::emoji`].
    #[must_use]
    pub fn emoji(mut self, value: impl Into<String>) -> Self {
        self.emoji = Some(value.into());
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendSticker {
    const METHOD: &'static str = "sendSticker";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
    const FILE_FIELDS: &'static [&'static str] = &["sticker"];
    fn into_files(self) -> Vec<(String, InputFile)> {
        [self
            .sticker
            .into_upload()
            .map(|file| ("sticker".to_owned(), file))]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// [`sendVenue`](https://core.telegram.org/bots/api#sendvenue).
///
/// Use this method to send information about a venue. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendVenue {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// Latitude of the venue
    pub latitude: f64,
    /// Longitude of the venue
    pub longitude: f64,
    /// Name of the venue
    pub title: String,
    /// Address of the venue
    pub address: String,
    /// Foursquare identifier of the venue
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foursquare_id: Option<String>,
    /// Foursquare type of the venue, if known. (For example, "arts_entertainment/default", "arts_entertainment/aquarium" or "food/icecream".)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foursquare_type: Option<String>,
    /// Google Places identifier of the venue
    #[serde(skip_serializing_if = "Option::is_none")]
    pub google_place_id: Option<String>,
    /// Google Places type of the venue. (See supported types.)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub google_place_type: Option<String>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendVenue {
    /// Construct a value with only the required fields set.
    pub fn new(
        chat_id: impl Into<ChatId>,
        latitude: f64,
        longitude: f64,
        title: impl Into<String>,
        address: impl Into<String>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            latitude,
            longitude,
            title: title.into(),
            address: address.into(),
            foursquare_id: None,
            foursquare_type: None,
            google_place_id: None,
            google_place_type: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(
        callback_query_id: impl Into<String>,
        latitude: f64,
        longitude: f64,
        title: impl Into<String>,
        address: impl Into<String>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            latitude,
            longitude,
            title: title.into(),
            address: address.into(),
            foursquare_id: None,
            foursquare_type: None,
            google_place_id: None,
            google_place_type: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::foursquare_id`].
    #[must_use]
    pub fn foursquare_id(mut self, value: impl Into<String>) -> Self {
        self.foursquare_id = Some(value.into());
        self
    }
    /// Set [`Self::foursquare_type`].
    #[must_use]
    pub fn foursquare_type(mut self, value: impl Into<String>) -> Self {
        self.foursquare_type = Some(value.into());
        self
    }
    /// Set [`Self::google_place_id`].
    #[must_use]
    pub fn google_place_id(mut self, value: impl Into<String>) -> Self {
        self.google_place_id = Some(value.into());
        self
    }
    /// Set [`Self::google_place_type`].
    #[must_use]
    pub fn google_place_type(mut self, value: impl Into<String>) -> Self {
        self.google_place_type = Some(value.into());
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendVenue {
    const METHOD: &'static str = "sendVenue";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
}

/// [`sendVideo`](https://core.telegram.org/bots/api#sendvideo).
///
/// Use this method to send video files, Telegram clients support MPEG4 videos (other formats may be sent as Document). On success, the sent Message is returned. Bots can currently send video files of up to 50 MB in size, this limit may be changed in the future.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendVideo {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// Video to send. Pass a file_id as String to send a video that exists on the Telegram servers (recommended), pass an HTTP URL as a String for Telegram to get a video from the Internet, or upload a new video using multipart/form-data. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(skip_serializing_if = "FileSource::is_upload")]
    pub video: FileSource,
    /// Duration of sent video in seconds
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    /// Video width
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// Video height
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    /// Thumbnail of the file sent; can be ignored if thumbnail generation for the file is supported server-side. The thumbnail should be in JPEG format and less than 200 kB in size. A thumbnail's width and height should not exceed 320. Ignored if the file is not uploaded using multipart/form-data. Thumbnails can't be reused and can be only uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the thumbnail was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(skip_serializing_if = "FileSource::omit_from_json")]
    pub thumbnail: Option<FileSource>,
    /// Cover for the video in the message. Pass a file_id to send a file that exists on the Telegram servers (recommended), pass an HTTP URL for Telegram to get a file from the Internet, or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(skip_serializing_if = "FileSource::omit_from_json")]
    pub cover: Option<FileSource>,
    /// Start timestamp for the video in the message
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_timestamp: Option<i64>,
    /// Video caption (may also be used when resending videos by file_id), 0-1024 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the video caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// Pass True if the caption must be shown above the message media
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Pass True if the video needs to be covered with a spoiler animation
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_spoiler: Option<bool>,
    /// Pass True if the uploaded video is suitable for streaming
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_streaming: Option<bool>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendVideo {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, video: impl Into<FileSource>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            video: video.into(),
            duration: None,
            width: None,
            height: None,
            thumbnail: None,
            cover: None,
            start_timestamp: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            has_spoiler: None,
            supports_streaming: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(
        callback_query_id: impl Into<String>,
        video: impl Into<FileSource>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            video: video.into(),
            duration: None,
            width: None,
            height: None,
            thumbnail: None,
            cover: None,
            start_timestamp: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            has_spoiler: None,
            supports_streaming: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::duration`].
    #[must_use]
    pub fn duration(mut self, value: i64) -> Self {
        self.duration = Some(value);
        self
    }
    /// Set [`Self::width`].
    #[must_use]
    pub fn width(mut self, value: i64) -> Self {
        self.width = Some(value);
        self
    }
    /// Set [`Self::height`].
    #[must_use]
    pub fn height(mut self, value: i64) -> Self {
        self.height = Some(value);
        self
    }
    /// Set [`Self::thumbnail`].
    #[must_use]
    pub fn thumbnail(mut self, value: impl Into<FileSource>) -> Self {
        self.thumbnail = Some(value.into());
        self
    }
    /// Set [`Self::cover`].
    #[must_use]
    pub fn cover(mut self, value: impl Into<FileSource>) -> Self {
        self.cover = Some(value.into());
        self
    }
    /// Set [`Self::start_timestamp`].
    #[must_use]
    pub fn start_timestamp(mut self, value: i64) -> Self {
        self.start_timestamp = Some(value);
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::has_spoiler`].
    #[must_use]
    pub fn has_spoiler(mut self, value: bool) -> Self {
        self.has_spoiler = Some(value);
        self
    }
    /// Set [`Self::supports_streaming`].
    #[must_use]
    pub fn supports_streaming(mut self, value: bool) -> Self {
        self.supports_streaming = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendVideo {
    const METHOD: &'static str = "sendVideo";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
    const FILE_FIELDS: &'static [&'static str] = &["video", "thumbnail", "cover"];
    fn into_files(self) -> Vec<(String, InputFile)> {
        [
            self.video
                .into_upload()
                .map(|file| ("video".to_owned(), file)),
            self.thumbnail
                .and_then(FileSource::into_upload)
                .map(|file| ("thumbnail".to_owned(), file)),
            self.cover
                .and_then(FileSource::into_upload)
                .map(|file| ("cover".to_owned(), file)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// [`sendVideoNote`](https://core.telegram.org/bots/api#sendvideonote).
///
/// Use this method to send a rounded square MPEG4 video of up to 1 minute long. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendVideoNote {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// Video note to send. Pass a file_id as String to send a video note that exists on the Telegram servers (recommended) or upload a new video using multipart/form-data. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>. Sending video notes by a URL is currently unsupported.
    #[serde(skip_serializing_if = "FileSource::is_upload")]
    pub video_note: FileSource,
    /// Duration of sent video in seconds
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    /// Video width and height, i.e. diameter of the video message
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length: Option<i64>,
    /// Thumbnail of the file sent; can be ignored if thumbnail generation for the file is supported server-side. The thumbnail should be in JPEG format and less than 200 kB in size. A thumbnail's width and height should not exceed 320. Ignored if the file is not uploaded using multipart/form-data. Thumbnails can't be reused and can be only uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the thumbnail was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(skip_serializing_if = "FileSource::omit_from_json")]
    pub thumbnail: Option<FileSource>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendVideoNote {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, video_note: impl Into<FileSource>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            video_note: video_note.into(),
            duration: None,
            length: None,
            thumbnail: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(
        callback_query_id: impl Into<String>,
        video_note: impl Into<FileSource>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            video_note: video_note.into(),
            duration: None,
            length: None,
            thumbnail: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::duration`].
    #[must_use]
    pub fn duration(mut self, value: i64) -> Self {
        self.duration = Some(value);
        self
    }
    /// Set [`Self::length`].
    #[must_use]
    pub fn length(mut self, value: i64) -> Self {
        self.length = Some(value);
        self
    }
    /// Set [`Self::thumbnail`].
    #[must_use]
    pub fn thumbnail(mut self, value: impl Into<FileSource>) -> Self {
        self.thumbnail = Some(value.into());
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendVideoNote {
    const METHOD: &'static str = "sendVideoNote";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
    const FILE_FIELDS: &'static [&'static str] = &["video_note", "thumbnail"];
    fn into_files(self) -> Vec<(String, InputFile)> {
        [
            self.video_note
                .into_upload()
                .map(|file| ("video_note".to_owned(), file)),
            self.thumbnail
                .and_then(FileSource::into_upload)
                .map(|file| ("thumbnail".to_owned(), file)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// [`sendVoice`](https://core.telegram.org/bots/api#sendvoice).
///
/// Use this method to send audio files, if you want Telegram clients to display the file as a playable voice message. For this to work, your audio must be in an .OGG file encoded with OPUS, or in .MP3 format, or in .M4A format (other formats may be sent as Audio or Document). On success, the sent Message is returned. Bots can currently send voice messages of up to 50 MB in size, this limit may be changed in the future.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendVoice {
    /// Unique identifier of the business connection on behalf of which the message will be sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username; required unless the message is sent as an ephemeral reply to a callback query
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Identifier of the direct messages topic to which the message will be sent; required if the message is sent to a direct messages chat
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic_id: Option<i64>,
    /// A JSON-serialized object containing the parameters of the ephemeral message to send
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_parameters: Option<model::EphemeralMessageParameters>,
    /// Audio file to send. Pass a file_id as String to send a file that exists on the Telegram servers (recommended), pass an HTTP URL as a String for Telegram to get a file from the Internet, or upload a new one using multipart/form-data. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(skip_serializing_if = "FileSource::is_upload")]
    pub voice: FileSource,
    /// Voice message caption, 0-1024 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the voice message caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// Duration of the voice message in seconds
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// A JSON-serialized object containing the parameters of the suggested post to send; for direct messages chats only. If the message is sent as a reply to another suggested post, then that suggested post is automatically declined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_post_parameters: Option<model::SuggestedPostParameters>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendVoice {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, voice: impl Into<FileSource>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: Some(chat_id.into()),
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: None,
            voice: voice.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            duration: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Prepare an ephemeral reply to a callback without a chat ID.
    pub fn for_callback(
        callback_query_id: impl Into<String>,
        voice: impl Into<FileSource>,
    ) -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_thread_id: None,
            direct_messages_topic_id: None,
            ephemeral_message_parameters: Some(model::EphemeralMessageParameters {
                callback_query_id: Some(callback_query_id.into()),
                ..Default::default()
            }),
            voice: voice.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            duration: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            suggested_post_parameters: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::direct_messages_topic_id`].
    #[must_use]
    pub fn direct_messages_topic_id(mut self, value: i64) -> Self {
        self.direct_messages_topic_id = Some(value);
        self
    }
    /// Set [`Self::ephemeral_message_parameters`].
    #[must_use]
    pub fn ephemeral_message_parameters(
        mut self,
        value: model::EphemeralMessageParameters,
    ) -> Self {
        self.ephemeral_message_parameters = Some(value);
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::duration`].
    #[must_use]
    pub fn duration(mut self, value: i64) -> Self {
        self.duration = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::suggested_post_parameters`].
    #[must_use]
    pub fn suggested_post_parameters(mut self, value: model::SuggestedPostParameters) -> Self {
        self.suggested_post_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendVoice {
    const METHOD: &'static str = "sendVoice";
    type Output = model::Message;
    fn validate(&self) -> Result<(), &'static str> {
        validate::destination(
            self.chat_id.is_some(),
            self.ephemeral_message_parameters.as_ref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
    const FILE_FIELDS: &'static [&'static str] = &["voice"];
    fn into_files(self) -> Vec<(String, InputFile)> {
        [self
            .voice
            .into_upload()
            .map(|file| ("voice".to_owned(), file))]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// [`sendWidget`](https://core.telegram.org/bots/api#sendwidget).
///
/// Use this method to send a message with an HTML widget. Currently, in the production environment, widgets can be sent only to private chats, and sent widgets automatically have protected content and therefore can't be forwarded. On success, the sent Message is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SendWidget {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread (topic) of a forum; for forum supergroups and private chats of bots with forum topic mode enabled only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// HTML code of the widget, 1-32768 bytes. The code must not exceed 4096 bytes when compressed by zlib with the maximum compression level.
    pub html: String,
    /// Width of the widget in logical pixels; omit if the widget must occupy the whole width of the message bubble. The width is clamped by the app to the range from 200 to the maximum width of the message bubble.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// Height of the widget in logical pixels; omit if the height of the widget isn't fixed. The height is clamped by the app to the range 50-600.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    /// Public data of the widget, 0-1024 bytes, which will be available wherever the widget is shown. If the widget is shared, then all messages with it will have the same public data.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_data: Option<String>,
    /// Data of the widget, which is specific to the message, 0-1024 bytes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_data: Option<String>,
    /// Widget caption, 0-1024 characters after entities parsing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Mode for parsing entities in the widget caption. See formatting options for more details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<model::MessageEntity>>,
    /// Pass True if the caption must be shown above the widget
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Pass True to allow the widget to send queries to the bot
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_queries: Option<bool>,
    /// Pass True to create a shared widget, which can be sent again using the method sendSharedWidget
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_shared: Option<bool>,
    /// Sends the message silently. Users will receive a notification with no sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
    /// Protects the contents of the sent message from forwarding and saving
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protect_content: Option<bool>,
    /// Pass True to allow up to 1000 messages per second, ignoring broadcasting limits for a fee of 0.1 Telegram Stars per message. The relevant Stars will be withdrawn from the bot's balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_paid_broadcast: Option<bool>,
    /// Unique identifier of the message effect to be added to the message; for private chats only
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_effect_id: Option<String>,
    /// Description of the message to reply to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_parameters: Option<model::ReplyParameters>,
    /// Additional interface options. A JSON-serialized object for an inline keyboard, custom reply keyboard, instructions to remove a reply keyboard or to force a reply from the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<ReplyMarkup>,
}

impl SendWidget {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, html: impl Into<String>) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_thread_id: None,
            html: html.into(),
            width: None,
            height: None,
            public_data: None,
            chat_data: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            allow_queries: None,
            is_shared: None,
            disable_notification: None,
            protect_content: None,
            allow_paid_broadcast: None,
            message_effect_id: None,
            reply_parameters: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::message_thread_id`].
    #[must_use]
    pub fn message_thread_id(mut self, value: i64) -> Self {
        self.message_thread_id = Some(value);
        self
    }
    /// Set [`Self::width`].
    #[must_use]
    pub fn width(mut self, value: i64) -> Self {
        self.width = Some(value);
        self
    }
    /// Set [`Self::height`].
    #[must_use]
    pub fn height(mut self, value: i64) -> Self {
        self.height = Some(value);
        self
    }
    /// Set [`Self::public_data`].
    #[must_use]
    pub fn public_data(mut self, value: impl Into<String>) -> Self {
        self.public_data = Some(value.into());
        self
    }
    /// Set [`Self::chat_data`].
    #[must_use]
    pub fn chat_data(mut self, value: impl Into<String>) -> Self {
        self.chat_data = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::allow_queries`].
    #[must_use]
    pub fn allow_queries(mut self, value: bool) -> Self {
        self.allow_queries = Some(value);
        self
    }
    /// Set [`Self::is_shared`].
    #[must_use]
    pub fn is_shared(mut self, value: bool) -> Self {
        self.is_shared = Some(value);
        self
    }
    /// Set [`Self::disable_notification`].
    #[must_use]
    pub fn disable_notification(mut self, value: bool) -> Self {
        self.disable_notification = Some(value);
        self
    }
    /// Set [`Self::protect_content`].
    #[must_use]
    pub fn protect_content(mut self, value: bool) -> Self {
        self.protect_content = Some(value);
        self
    }
    /// Set [`Self::allow_paid_broadcast`].
    #[must_use]
    pub fn allow_paid_broadcast(mut self, value: bool) -> Self {
        self.allow_paid_broadcast = Some(value);
        self
    }
    /// Set [`Self::message_effect_id`].
    #[must_use]
    pub fn message_effect_id(mut self, value: impl Into<String>) -> Self {
        self.message_effect_id = Some(value.into());
        self
    }
    /// Set [`Self::reply_parameters`].
    #[must_use]
    pub fn reply_parameters(mut self, value: model::ReplyParameters) -> Self {
        self.reply_parameters = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: impl Into<ReplyMarkup>) -> Self {
        self.reply_markup = Some(value.into());
        self
    }
}

impl Request for SendWidget {
    const METHOD: &'static str = "sendWidget";
    type Output = model::Message;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
    fn is_paid_broadcast(&self) -> bool {
        self.allow_paid_broadcast.unwrap_or(false)
    }
}

/// [`setBusinessAccountBio`](https://core.telegram.org/bots/api#setbusinessaccountbio).
///
/// Changes the bio of a managed business account. Requires the can_change_bio business bot right. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetBusinessAccountBio {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// The new value of the bio for the business account; 0-140 characters
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bio: Option<String>,
}

impl SetBusinessAccountBio {
    /// Construct a value with only the required fields set.
    pub fn new(business_connection_id: impl Into<String>) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            bio: None,
        }
    }
    /// Set [`Self::bio`].
    #[must_use]
    pub fn bio(mut self, value: impl Into<String>) -> Self {
        self.bio = Some(value.into());
        self
    }
}

impl Request for SetBusinessAccountBio {
    const METHOD: &'static str = "setBusinessAccountBio";
    type Output = bool;
}

/// [`setBusinessAccountGiftSettings`](https://core.telegram.org/bots/api#setbusinessaccountgiftsettings).
///
/// Changes the privacy settings pertaining to incoming gifts in a managed business account. Requires the can_change_gift_settings business bot right. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetBusinessAccountGiftSettings {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// Pass True if a button for sending a gift to the user or by the business account must always be shown in the input field
    pub show_gift_button: bool,
    /// Types of gifts accepted by the business account
    pub accepted_gift_types: model::AcceptedGiftTypes,
}

impl SetBusinessAccountGiftSettings {
    /// Construct a value with only the required fields set.
    pub fn new(
        business_connection_id: impl Into<String>,
        show_gift_button: bool,
        accepted_gift_types: model::AcceptedGiftTypes,
    ) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            show_gift_button,
            accepted_gift_types,
        }
    }
}

impl Request for SetBusinessAccountGiftSettings {
    const METHOD: &'static str = "setBusinessAccountGiftSettings";
    type Output = bool;
}

/// [`setBusinessAccountName`](https://core.telegram.org/bots/api#setbusinessaccountname).
///
/// Changes the first and last name of a managed business account. Requires the can_change_name business bot right. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetBusinessAccountName {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// The new value of the first name for the business account; 1-64 characters
    pub first_name: String,
    /// The new value of the last name for the business account; 0-64 characters
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_name: Option<String>,
}

impl SetBusinessAccountName {
    /// Construct a value with only the required fields set.
    pub fn new(business_connection_id: impl Into<String>, first_name: impl Into<String>) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            first_name: first_name.into(),
            last_name: None,
        }
    }
    /// Set [`Self::last_name`].
    #[must_use]
    pub fn last_name(mut self, value: impl Into<String>) -> Self {
        self.last_name = Some(value.into());
        self
    }
}

impl Request for SetBusinessAccountName {
    const METHOD: &'static str = "setBusinessAccountName";
    type Output = bool;
}

/// [`setBusinessAccountProfilePhoto`](https://core.telegram.org/bots/api#setbusinessaccountprofilephoto).
///
/// Changes the profile photo of a managed business account. Requires the can_edit_profile_photo business bot right. Returns True on success.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetBusinessAccountProfilePhoto {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// The new profile photo to set
    pub photo: model::InputProfilePhoto,
    /// Pass True to set the public photo, which will be visible even if the main photo is hidden by the business account's privacy settings. An account can have only one public photo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_public: Option<bool>,
}

impl SetBusinessAccountProfilePhoto {
    /// Construct a value with only the required fields set.
    pub fn new(business_connection_id: impl Into<String>, photo: model::InputProfilePhoto) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            photo,
            is_public: None,
        }
    }
    /// Set [`Self::is_public`].
    #[must_use]
    pub fn is_public(mut self, value: bool) -> Self {
        self.is_public = Some(value);
        self
    }
}

impl Request for SetBusinessAccountProfilePhoto {
    const METHOD: &'static str = "setBusinessAccountProfilePhoto";
    type Output = bool;
}

/// [`setBusinessAccountUsername`](https://core.telegram.org/bots/api#setbusinessaccountusername).
///
/// Changes the username of a managed business account. Requires the can_change_username business bot right. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetBusinessAccountUsername {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// The new value of the username for the business account; 0-32 characters
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

impl SetBusinessAccountUsername {
    /// Construct a value with only the required fields set.
    pub fn new(business_connection_id: impl Into<String>) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            username: None,
        }
    }
    /// Set [`Self::username`].
    #[must_use]
    pub fn username(mut self, value: impl Into<String>) -> Self {
        self.username = Some(value.into());
        self
    }
}

impl Request for SetBusinessAccountUsername {
    const METHOD: &'static str = "setBusinessAccountUsername";
    type Output = bool;
}

/// [`setChatAdministratorCustomTitle`](https://core.telegram.org/bots/api#setchatadministratorcustomtitle).
///
/// Use this method to set a custom title for an administrator in a supergroup promoted by the bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetChatAdministratorCustomTitle {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Unique identifier of the target user
    pub user_id: i64,
    /// New custom title for the administrator; 0-16 characters, emoji are not allowed
    pub custom_title: String,
}

impl SetChatAdministratorCustomTitle {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, user_id: i64, custom_title: impl Into<String>) -> Self {
        Self {
            chat_id: chat_id.into(),
            user_id,
            custom_title: custom_title.into(),
        }
    }
}

impl Request for SetChatAdministratorCustomTitle {
    const METHOD: &'static str = "setChatAdministratorCustomTitle";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`setChatDescription`](https://core.telegram.org/bots/api#setchatdescription).
///
/// Use this method to change the description of a group, a supergroup or a channel. The bot must be an administrator in the chat for this to work and must have the appropriate administrator rights. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetChatDescription {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// New chat description, 0-255 characters
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl SetChatDescription {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
            description: None,
        }
    }
    /// Set [`Self::description`].
    #[must_use]
    pub fn description(mut self, value: impl Into<String>) -> Self {
        self.description = Some(value.into());
        self
    }
}

impl Request for SetChatDescription {
    const METHOD: &'static str = "setChatDescription";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`setChatMemberTag`](https://core.telegram.org/bots/api#setchatmembertag).
///
/// Use this method to set a tag for a regular member in a group or a supergroup. The bot must be an administrator in the chat for this to work and must have the can_manage_tags administrator right. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetChatMemberTag {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Unique identifier of the target user
    pub user_id: i64,
    /// New tag for the member; 0-16 characters, emoji are not allowed
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

impl SetChatMemberTag {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, user_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            user_id,
            tag: None,
        }
    }
    /// Set [`Self::tag`].
    #[must_use]
    pub fn tag(mut self, value: impl Into<String>) -> Self {
        self.tag = Some(value.into());
        self
    }
}

impl Request for SetChatMemberTag {
    const METHOD: &'static str = "setChatMemberTag";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`setChatMenuButton`](https://core.telegram.org/bots/api#setchatmenubutton).
///
/// Use this method to change the bot's menu button in a private chat, or the default menu button. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetChatMenuButton {
    /// Unique identifier for the target private chat. If not specified, the bot's default menu button will be changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<i64>,
    /// A JSON-serialized object for the bot's new menu button. Defaults to MenuButtonDefault.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub menu_button: Option<model::MenuButton>,
}

impl SetChatMenuButton {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            chat_id: None,
            menu_button: None,
        }
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: i64) -> Self {
        self.chat_id = Some(value);
        self
    }
    /// Set [`Self::menu_button`].
    #[must_use]
    pub fn menu_button(mut self, value: model::MenuButton) -> Self {
        self.menu_button = Some(value);
        self
    }
}

impl Request for SetChatMenuButton {
    const METHOD: &'static str = "setChatMenuButton";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        self.chat_id
    }
}

/// [`setChatPermissions`](https://core.telegram.org/bots/api#setchatpermissions).
///
/// Use this method to set default chat permissions for all members. The bot must be an administrator in the group or a supergroup for this to work and must have the can_restrict_members administrator rights. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetChatPermissions {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// A JSON-serialized object for new default chat permissions
    pub permissions: model::ChatPermissions,
    /// Pass True if chat permissions are set independently. Otherwise, the can_send_other_messages and can_add_web_page_previews permissions will imply the can_send_messages, can_send_audios, can_send_documents, can_send_photos, can_send_videos, can_send_video_notes, and can_send_voice_notes permissions; the can_send_polls permission will imply the can_send_messages permission.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_independent_chat_permissions: Option<bool>,
}

impl SetChatPermissions {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, permissions: model::ChatPermissions) -> Self {
        Self {
            chat_id: chat_id.into(),
            permissions,
            use_independent_chat_permissions: None,
        }
    }
    /// Set [`Self::use_independent_chat_permissions`].
    #[must_use]
    pub fn use_independent_chat_permissions(mut self, value: bool) -> Self {
        self.use_independent_chat_permissions = Some(value);
        self
    }
}

impl Request for SetChatPermissions {
    const METHOD: &'static str = "setChatPermissions";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`setChatPhoto`](https://core.telegram.org/bots/api#setchatphoto).
///
/// Use this method to set a new profile photo for the chat. Photos can't be changed for private chats. The bot must be an administrator in the chat for this to work and must have the appropriate administrator rights. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetChatPhoto {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// New chat photo, uploaded using multipart/form-data
    #[serde(skip_serializing)]
    pub photo: InputFile,
}

impl SetChatPhoto {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, photo: InputFile) -> Self {
        Self {
            chat_id: chat_id.into(),
            photo,
        }
    }
}

impl Request for SetChatPhoto {
    const METHOD: &'static str = "setChatPhoto";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
    const FILE_FIELDS: &'static [&'static str] = &["photo"];
    fn into_files(self) -> Vec<(String, InputFile)> {
        [Some(self.photo).map(|file| ("photo".to_owned(), file))]
            .into_iter()
            .flatten()
            .collect()
    }
}

/// [`setChatStickerSet`](https://core.telegram.org/bots/api#setchatstickerset).
///
/// Use this method to set a new group sticker set for a supergroup. The bot must be an administrator in the chat for this to work and must have the appropriate administrator rights. Use the field can_set_sticker_set optionally returned in getChat requests to check if the bot can use this method. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetChatStickerSet {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Name of the sticker set to be set as the group sticker set
    pub sticker_set_name: String,
}

impl SetChatStickerSet {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, sticker_set_name: impl Into<String>) -> Self {
        Self {
            chat_id: chat_id.into(),
            sticker_set_name: sticker_set_name.into(),
        }
    }
}

impl Request for SetChatStickerSet {
    const METHOD: &'static str = "setChatStickerSet";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`setChatTitle`](https://core.telegram.org/bots/api#setchattitle).
///
/// Use this method to change the title of a chat. Titles can't be changed for private chats. The bot must be an administrator in the chat for this to work and must have the appropriate administrator rights. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetChatTitle {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// New chat title, 1-128 characters
    pub title: String,
}

impl SetChatTitle {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, title: impl Into<String>) -> Self {
        Self {
            chat_id: chat_id.into(),
            title: title.into(),
        }
    }
}

impl Request for SetChatTitle {
    const METHOD: &'static str = "setChatTitle";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`setCustomEmojiStickerSetThumbnail`](https://core.telegram.org/bots/api#setcustomemojistickersetthumbnail).
///
/// Use this method to set the thumbnail of a custom emoji sticker set. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetCustomEmojiStickerSetThumbnail {
    /// Sticker set name
    pub name: String,
    /// Custom emoji identifier of a sticker from the sticker set; pass an empty string to drop the thumbnail and use the first sticker as the thumbnail
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_emoji_id: Option<String>,
}

impl SetCustomEmojiStickerSetThumbnail {
    /// Construct a value with only the required fields set.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            custom_emoji_id: None,
        }
    }
    /// Set [`Self::custom_emoji_id`].
    #[must_use]
    pub fn custom_emoji_id(mut self, value: impl Into<String>) -> Self {
        self.custom_emoji_id = Some(value.into());
        self
    }
}

impl Request for SetCustomEmojiStickerSetThumbnail {
    const METHOD: &'static str = "setCustomEmojiStickerSetThumbnail";
    type Output = bool;
}

/// [`setGameScore`](https://core.telegram.org/bots/api#setgamescore).
///
/// Use this method to set the score of the specified user in a game message. On success, if the message is not an inline message, the Message is returned, otherwise True is returned. Returns an error, if the new score is not greater than the user's current score in the chat and force is False.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetGameScore {
    /// User identifier
    pub user_id: i64,
    /// New score, must be non-negative
    pub score: i64,
    /// Pass True if the high score is allowed to decrease. This can be useful when fixing mistakes or banning cheaters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
    /// Pass True if the game message should not be automatically edited to include the current scoreboard
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_edit_message: Option<bool>,
    /// Required if inline_message_id is not specified. Unique identifier for the target chat.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<i64>,
    /// Required if inline_message_id is not specified. Identifier of the sent message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
    /// Required if chat_id and message_id are not specified. Identifier of the inline message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline_message_id: Option<String>,
}

impl SetGameScore {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64, score: i64) -> Self {
        Self {
            user_id,
            score,
            force: None,
            disable_edit_message: None,
            chat_id: None,
            message_id: None,
            inline_message_id: None,
        }
    }
    /// Set [`Self::force`].
    #[must_use]
    pub fn force(mut self, value: bool) -> Self {
        self.force = Some(value);
        self
    }
    /// Set [`Self::disable_edit_message`].
    #[must_use]
    pub fn disable_edit_message(mut self, value: bool) -> Self {
        self.disable_edit_message = Some(value);
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: i64) -> Self {
        self.chat_id = Some(value);
        self
    }
    /// Set [`Self::message_id`].
    #[must_use]
    pub fn message_id(mut self, value: i64) -> Self {
        self.message_id = Some(value);
        self
    }
    /// Set [`Self::inline_message_id`].
    #[must_use]
    pub fn inline_message_id(mut self, value: impl Into<String>) -> Self {
        self.inline_message_id = Some(value.into());
        self
    }
}

impl Request for SetGameScore {
    const METHOD: &'static str = "setGameScore";
    type Output = MessageOrBoolean;
    fn validate(&self) -> Result<(), &'static str> {
        validate::message(
            self.chat_id.is_some(),
            self.message_id.is_some(),
            self.inline_message_id.as_deref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        self.chat_id
    }
}

/// [`setManagedBotAccessSettings`](https://core.telegram.org/bots/api#setmanagedbotaccesssettings).
///
/// Use this method to change the access settings of a managed bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetManagedBotAccessSettings {
    /// User identifier of the managed bot whose access settings will be changed
    pub user_id: i64,
    /// Pass True if only selected users can access the bot. The bot's owner can always access it.
    pub is_access_restricted: bool,
    /// A JSON-serialized list of up to 10 identifiers of users who will have access to the bot in addition to its owner. Ignored if is_access_restricted is False.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added_user_ids: Option<Vec<i64>>,
}

impl SetManagedBotAccessSettings {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64, is_access_restricted: bool) -> Self {
        Self {
            user_id,
            is_access_restricted,
            added_user_ids: None,
        }
    }
    /// Set [`Self::added_user_ids`].
    #[must_use]
    pub fn added_user_ids(mut self, value: Vec<i64>) -> Self {
        self.added_user_ids = Some(value);
        self
    }
}

impl Request for SetManagedBotAccessSettings {
    const METHOD: &'static str = "setManagedBotAccessSettings";
    type Output = bool;
}

/// [`setMessageReaction`](https://core.telegram.org/bots/api#setmessagereaction).
///
/// Use this method to change the chosen reactions on a message. Service messages of some types can't be reacted to. Automatically forwarded messages from a channel to its discussion group have the same available reactions as messages in the channel. Bots can't use paid reactions. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetMessageReaction {
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username
    pub chat_id: ChatId,
    /// Identifier of the target message. If the message belongs to a media group, the reaction is set to the first non-deleted message in the group instead.
    pub message_id: i64,
    /// A JSON-serialized list of reaction types to set on the message. Currently, as non-premium users, bots can set up to one reaction per message. A custom emoji reaction can be used if it is either already present on the message or explicitly allowed by chat administrators. Paid reactions can't be used by bots.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reaction: Option<Vec<model::ReactionType>>,
    /// Pass True to set the reaction with a big animation
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_big: Option<bool>,
}

impl SetMessageReaction {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, message_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_id,
            reaction: None,
            is_big: None,
        }
    }
    /// Set [`Self::reaction`].
    #[must_use]
    pub fn reaction(mut self, value: Vec<model::ReactionType>) -> Self {
        self.reaction = Some(value);
        self
    }
    /// Set [`Self::is_big`].
    #[must_use]
    pub fn is_big(mut self, value: bool) -> Self {
        self.is_big = Some(value);
        self
    }
}

impl Request for SetMessageReaction {
    const METHOD: &'static str = "setMessageReaction";
    type Output = bool;
    fn validate(&self) -> Result<(), &'static str> {
        validate::set_message_reaction(self.reaction.as_deref())
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`setMyCommands`](https://core.telegram.org/bots/api#setmycommands).
///
/// Use this method to change the list of the bot's commands. See this manual for more details about bot commands. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetMyCommands {
    /// A JSON-serialized list of bot commands to be set as the list of the bot's commands. At most 100 commands can be specified.
    pub commands: Vec<model::BotCommand>,
    /// A JSON-serialized object, describing scope of users for which the commands are relevant. Defaults to BotCommandScopeDefault.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<model::BotCommandScope>,
    /// A two-letter ISO 639-1 language code. If empty, commands will be applied to all users from the given scope, for whose language there are no dedicated commands.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String>,
}

impl SetMyCommands {
    /// Construct a value with only the required fields set.
    pub fn new(commands: Vec<model::BotCommand>) -> Self {
        Self {
            commands,
            scope: None,
            language_code: None,
        }
    }
    /// Set [`Self::scope`].
    #[must_use]
    pub fn scope(mut self, value: model::BotCommandScope) -> Self {
        self.scope = Some(value);
        self
    }
    /// Set [`Self::language_code`].
    #[must_use]
    pub fn language_code(mut self, value: impl Into<String>) -> Self {
        self.language_code = Some(value.into());
        self
    }
}

impl Request for SetMyCommands {
    const METHOD: &'static str = "setMyCommands";
    type Output = bool;
}

/// [`setMyDefaultAdministratorRights`](https://core.telegram.org/bots/api#setmydefaultadministratorrights).
///
/// Use this method to change the default administrator rights requested by the bot when it's added as an administrator to groups or channels. These rights will be suggested to users, but they are free to modify the list before adding the bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetMyDefaultAdministratorRights {
    /// A JSON-serialized object describing new default administrator rights. If not specified, the default administrator rights will be cleared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rights: Option<model::ChatAdministratorRights>,
    /// Pass True to change the default administrator rights of the bot in channels. Otherwise, the default administrator rights of the bot for groups and supergroups will be changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub for_channels: Option<bool>,
}

impl SetMyDefaultAdministratorRights {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            rights: None,
            for_channels: None,
        }
    }
    /// Set [`Self::rights`].
    #[must_use]
    pub fn rights(mut self, value: model::ChatAdministratorRights) -> Self {
        self.rights = Some(value);
        self
    }
    /// Set [`Self::for_channels`].
    #[must_use]
    pub fn for_channels(mut self, value: bool) -> Self {
        self.for_channels = Some(value);
        self
    }
}

impl Request for SetMyDefaultAdministratorRights {
    const METHOD: &'static str = "setMyDefaultAdministratorRights";
    type Output = bool;
}

/// [`setMyDescription`](https://core.telegram.org/bots/api#setmydescription).
///
/// Use this method to change the bot's description, which is shown in the chat with the bot if the chat is empty. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetMyDescription {
    /// New bot description; 0-512 characters. Pass an empty string to remove the dedicated description for the given language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// A two-letter ISO 639-1 language code. If empty, the description will be applied to all users for whose language there is no dedicated description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String>,
}

impl SetMyDescription {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            description: None,
            language_code: None,
        }
    }
    /// Set [`Self::description`].
    #[must_use]
    pub fn description(mut self, value: impl Into<String>) -> Self {
        self.description = Some(value.into());
        self
    }
    /// Set [`Self::language_code`].
    #[must_use]
    pub fn language_code(mut self, value: impl Into<String>) -> Self {
        self.language_code = Some(value.into());
        self
    }
}

impl Request for SetMyDescription {
    const METHOD: &'static str = "setMyDescription";
    type Output = bool;
}

/// [`setMyName`](https://core.telegram.org/bots/api#setmyname).
///
/// Use this method to change the bot's name. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetMyName {
    /// New bot name; 0-64 characters. Pass an empty string to remove the dedicated name for the given language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A two-letter ISO 639-1 language code. If empty, the name will be shown to all users for whose language there is no dedicated name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String>,
}

impl SetMyName {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            name: None,
            language_code: None,
        }
    }
    /// Set [`Self::name`].
    #[must_use]
    pub fn name(mut self, value: impl Into<String>) -> Self {
        self.name = Some(value.into());
        self
    }
    /// Set [`Self::language_code`].
    #[must_use]
    pub fn language_code(mut self, value: impl Into<String>) -> Self {
        self.language_code = Some(value.into());
        self
    }
}

impl Request for SetMyName {
    const METHOD: &'static str = "setMyName";
    type Output = bool;
}

/// [`setMyProfilePhoto`](https://core.telegram.org/bots/api#setmyprofilephoto).
///
/// Changes the profile photo of the bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetMyProfilePhoto {
    /// The new profile photo to set
    pub photo: model::InputProfilePhoto,
}

impl SetMyProfilePhoto {
    /// Construct a value with only the required fields set.
    pub fn new(photo: model::InputProfilePhoto) -> Self {
        Self { photo }
    }
}

impl Request for SetMyProfilePhoto {
    const METHOD: &'static str = "setMyProfilePhoto";
    type Output = bool;
}

/// [`setMySettings`](https://core.telegram.org/bots/api#setmysettings).
///
/// Use this method to change settings of the bot. Settings that aren't specified remain unchanged. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetMySettings {
    /// Pass True to enable inline mode for the bot or False to disable it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_inline_queries: Option<bool>,
    /// New placeholder for inline queries, which is shown in the input field after the bot's username. Pass an empty string to use the default placeholder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline_query_placeholder: Option<String>,
    /// Pass True to request the location of the user with every inline query to the bot or False to stop requesting it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs_inline_query_location: Option<bool>,
    /// Denominator of the share of chosen inline results received by the bot; the bot receives 1 out of inline_feedback_share_denominator chosen results. Must be one of 1, 10, 100, or 1000. Pass 0 to stop receiving chosen inline results.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline_feedback_share_denominator: Option<i64>,
    /// Pass True to allow adding the bot to groups or False to disallow it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_join_groups: Option<bool>,
    /// Pass True to disable privacy mode for the bot or False to enable it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_read_all_group_messages: Option<bool>,
    /// Pass True to allow connecting the bot to user accounts to manage them or False to disallow it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_connect_to_business: Option<bool>,
    /// Pass True to allow creating other bots that will be controlled by the bot or False to disallow it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_manage_bots: Option<bool>,
    /// Pass True to allow guest queries to the bot from chats it isn't a member of or False to disallow them
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_guest_queries: Option<bool>,
    /// Pass True to allow assigning the bot to process join request queries or False to disallow it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_join_request_queries: Option<bool>,
    /// Pass True to enable forum topic mode in private chats with the bot or False to disable it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_topics_enabled: Option<bool>,
    /// Pass True to allow users to create and delete topics in private chats with the bot or False to disallow it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allows_users_to_create_topics: Option<bool>,
    /// Pass True to show topics in private chats with the bot in a sidebar or False to stop showing them in a sidebar
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_topic_sidebar: Option<bool>,
    /// Pass True to allow the bot to communicate with other bots in groups, private chats, and through business accounts or False to disallow it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_communicate_with_bots: Option<bool>,
    /// Mode in which the bot receives callback queries from buttons in messages sent by the bot. Must be one of "default" (the field message is always used and contains an InaccessibleMessage if the message is inaccessible to the bot), "auto" (the field inline_message_id is used instead of the field message if the message is inaccessible to the bot; the field message can still contain an inaccessible message if the message has just been deleted), or "inline" (the field inline_message_id is always used instead of the field message).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callback_query_mode: Option<String>,
}

impl SetMySettings {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            supports_inline_queries: None,
            inline_query_placeholder: None,
            needs_inline_query_location: None,
            inline_feedback_share_denominator: None,
            can_join_groups: None,
            can_read_all_group_messages: None,
            can_connect_to_business: None,
            can_manage_bots: None,
            supports_guest_queries: None,
            supports_join_request_queries: None,
            has_topics_enabled: None,
            allows_users_to_create_topics: None,
            has_topic_sidebar: None,
            can_communicate_with_bots: None,
            callback_query_mode: None,
        }
    }
    /// Set [`Self::supports_inline_queries`].
    #[must_use]
    pub fn supports_inline_queries(mut self, value: bool) -> Self {
        self.supports_inline_queries = Some(value);
        self
    }
    /// Set [`Self::inline_query_placeholder`].
    #[must_use]
    pub fn inline_query_placeholder(mut self, value: impl Into<String>) -> Self {
        self.inline_query_placeholder = Some(value.into());
        self
    }
    /// Set [`Self::needs_inline_query_location`].
    #[must_use]
    pub fn needs_inline_query_location(mut self, value: bool) -> Self {
        self.needs_inline_query_location = Some(value);
        self
    }
    /// Set [`Self::inline_feedback_share_denominator`].
    #[must_use]
    pub fn inline_feedback_share_denominator(mut self, value: i64) -> Self {
        self.inline_feedback_share_denominator = Some(value);
        self
    }
    /// Set [`Self::can_join_groups`].
    #[must_use]
    pub fn can_join_groups(mut self, value: bool) -> Self {
        self.can_join_groups = Some(value);
        self
    }
    /// Set [`Self::can_read_all_group_messages`].
    #[must_use]
    pub fn can_read_all_group_messages(mut self, value: bool) -> Self {
        self.can_read_all_group_messages = Some(value);
        self
    }
    /// Set [`Self::can_connect_to_business`].
    #[must_use]
    pub fn can_connect_to_business(mut self, value: bool) -> Self {
        self.can_connect_to_business = Some(value);
        self
    }
    /// Set [`Self::can_manage_bots`].
    #[must_use]
    pub fn can_manage_bots(mut self, value: bool) -> Self {
        self.can_manage_bots = Some(value);
        self
    }
    /// Set [`Self::supports_guest_queries`].
    #[must_use]
    pub fn supports_guest_queries(mut self, value: bool) -> Self {
        self.supports_guest_queries = Some(value);
        self
    }
    /// Set [`Self::supports_join_request_queries`].
    #[must_use]
    pub fn supports_join_request_queries(mut self, value: bool) -> Self {
        self.supports_join_request_queries = Some(value);
        self
    }
    /// Set [`Self::has_topics_enabled`].
    #[must_use]
    pub fn has_topics_enabled(mut self, value: bool) -> Self {
        self.has_topics_enabled = Some(value);
        self
    }
    /// Set [`Self::allows_users_to_create_topics`].
    #[must_use]
    pub fn allows_users_to_create_topics(mut self, value: bool) -> Self {
        self.allows_users_to_create_topics = Some(value);
        self
    }
    /// Set [`Self::has_topic_sidebar`].
    #[must_use]
    pub fn has_topic_sidebar(mut self, value: bool) -> Self {
        self.has_topic_sidebar = Some(value);
        self
    }
    /// Set [`Self::can_communicate_with_bots`].
    #[must_use]
    pub fn can_communicate_with_bots(mut self, value: bool) -> Self {
        self.can_communicate_with_bots = Some(value);
        self
    }
    /// Set [`Self::callback_query_mode`].
    #[must_use]
    pub fn callback_query_mode(mut self, value: impl Into<String>) -> Self {
        self.callback_query_mode = Some(value.into());
        self
    }
}

impl Request for SetMySettings {
    const METHOD: &'static str = "setMySettings";
    type Output = bool;
}

/// [`setMyShortDescription`](https://core.telegram.org/bots/api#setmyshortdescription).
///
/// Use this method to change the bot's short description, which is shown on the bot's profile page and is sent together with the link when users share the bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetMyShortDescription {
    /// New short description for the bot; 0-120 characters. Pass an empty string to remove the dedicated short description for the given language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short_description: Option<String>,
    /// A two-letter ISO 639-1 language code. If empty, the short description will be applied to all users for whose language there is no dedicated short description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String>,
}

impl SetMyShortDescription {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            short_description: None,
            language_code: None,
        }
    }
    /// Set [`Self::short_description`].
    #[must_use]
    pub fn short_description(mut self, value: impl Into<String>) -> Self {
        self.short_description = Some(value.into());
        self
    }
    /// Set [`Self::language_code`].
    #[must_use]
    pub fn language_code(mut self, value: impl Into<String>) -> Self {
        self.language_code = Some(value.into());
        self
    }
}

impl Request for SetMyShortDescription {
    const METHOD: &'static str = "setMyShortDescription";
    type Output = bool;
}

/// [`setPassportDataErrors`](https://core.telegram.org/bots/api#setpassportdataerrors).
///
/// Informs a user that some of the Telegram Passport elements they provided contains errors. The user will not be able to re-submit their Passport to you until the errors are fixed (the contents of the field for which you returned the error must change). Returns True on success.
///
/// Use this if the data submitted by the user doesn't satisfy the standards your service requires for any reason. For example, if a birthday date seems invalid, a submitted document is blurry, a scan shows evidence of tampering, etc. Supply some details in the error message to make sure the user knows how to correct the issues.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetPassportDataErrors {
    /// User identifier
    pub user_id: i64,
    /// A JSON-serialized Array describing the errors
    pub errors: Vec<model::PassportElementError>,
}

impl SetPassportDataErrors {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64, errors: Vec<model::PassportElementError>) -> Self {
        Self { user_id, errors }
    }
}

impl Request for SetPassportDataErrors {
    const METHOD: &'static str = "setPassportDataErrors";
    type Output = bool;
}

/// [`setStickerEmojiList`](https://core.telegram.org/bots/api#setstickeremojilist).
///
/// Use this method to change the list of emoji assigned to a regular or custom emoji sticker. The sticker must belong to a sticker set created by the bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetStickerEmojiList {
    /// File identifier of the sticker
    pub sticker: String,
    /// A JSON-serialized list of 1-20 emoji associated with the sticker
    pub emoji_list: Vec<String>,
}

impl SetStickerEmojiList {
    /// Construct a value with only the required fields set.
    pub fn new(sticker: impl Into<String>, emoji_list: Vec<String>) -> Self {
        Self {
            sticker: sticker.into(),
            emoji_list,
        }
    }
}

impl Request for SetStickerEmojiList {
    const METHOD: &'static str = "setStickerEmojiList";
    type Output = bool;
}

/// [`setStickerKeywords`](https://core.telegram.org/bots/api#setstickerkeywords).
///
/// Use this method to change search keywords assigned to a regular or custom emoji sticker. The sticker must belong to a sticker set created by the bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetStickerKeywords {
    /// File identifier of the sticker
    pub sticker: String,
    /// A JSON-serialized list of 0-20 search keywords for the sticker with total length of up to 64 characters
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keywords: Option<Vec<String>>,
}

impl SetStickerKeywords {
    /// Construct a value with only the required fields set.
    pub fn new(sticker: impl Into<String>) -> Self {
        Self {
            sticker: sticker.into(),
            keywords: None,
        }
    }
    /// Set [`Self::keywords`].
    #[must_use]
    pub fn keywords(mut self, value: Vec<String>) -> Self {
        self.keywords = Some(value);
        self
    }
}

impl Request for SetStickerKeywords {
    const METHOD: &'static str = "setStickerKeywords";
    type Output = bool;
}

/// [`setStickerMaskPosition`](https://core.telegram.org/bots/api#setstickermaskposition).
///
/// Use this method to change the mask position of a mask sticker. The sticker must belong to a sticker set that was created by the bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetStickerMaskPosition {
    /// File identifier of the sticker
    pub sticker: String,
    /// A JSON-serialized object with the position where the mask should be placed on faces. Omit the parameter to remove the mask position.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask_position: Option<model::MaskPosition>,
}

impl SetStickerMaskPosition {
    /// Construct a value with only the required fields set.
    pub fn new(sticker: impl Into<String>) -> Self {
        Self {
            sticker: sticker.into(),
            mask_position: None,
        }
    }
    /// Set [`Self::mask_position`].
    #[must_use]
    pub fn mask_position(mut self, value: model::MaskPosition) -> Self {
        self.mask_position = Some(value);
        self
    }
}

impl Request for SetStickerMaskPosition {
    const METHOD: &'static str = "setStickerMaskPosition";
    type Output = bool;
}

/// [`setStickerPositionInSet`](https://core.telegram.org/bots/api#setstickerpositioninset).
///
/// Use this method to move a sticker in a set created by the bot to a specific position. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetStickerPositionInSet {
    /// File identifier of the sticker
    pub sticker: String,
    /// New sticker position in the set, zero-based
    pub position: i64,
}

impl SetStickerPositionInSet {
    /// Construct a value with only the required fields set.
    pub fn new(sticker: impl Into<String>, position: i64) -> Self {
        Self {
            sticker: sticker.into(),
            position,
        }
    }
}

impl Request for SetStickerPositionInSet {
    const METHOD: &'static str = "setStickerPositionInSet";
    type Output = bool;
}

/// [`setStickerSetThumbnail`](https://core.telegram.org/bots/api#setstickersetthumbnail).
///
/// Use this method to set the thumbnail of a regular or mask sticker set. The format of the thumbnail file must match the format of the stickers in the set. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetStickerSetThumbnail {
    /// Sticker set name
    pub name: String,
    /// User identifier of the sticker set owner
    pub user_id: i64,
    /// A .WEBP or .PNG image with the thumbnail, must be up to 128 kilobytes in size and have a width and height of exactly 100px, or a .TGS animation with a thumbnail up to 32 kilobytes in size (see <https://core.telegram.org/stickers#animation-requirements> for animated sticker technical requirements), or a .WEBM video with the thumbnail up to 32 kilobytes in size; see <https://core.telegram.org/stickers#video-requirements> for video sticker technical requirements. Pass a file_id as a String to send a file that already exists on the Telegram servers, pass an HTTP URL as a String for Telegram to get a file from the Internet, or upload a new one using multipart/form-data. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>. Animated and video sticker set thumbnails can't be uploaded via HTTP URL. If omitted, then the thumbnail is dropped and the first sticker is used as the thumbnail.
    #[serde(skip_serializing_if = "FileSource::omit_from_json")]
    pub thumbnail: Option<FileSource>,
    /// Format of the thumbnail, must be one of "static" for a .WEBP or .PNG image, "animated" for a .TGS animation, or "video" for a .WEBM video
    pub format: String,
}

impl SetStickerSetThumbnail {
    /// Construct a value with only the required fields set.
    pub fn new(name: impl Into<String>, user_id: i64, format: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            user_id,
            thumbnail: None,
            format: format.into(),
        }
    }
    /// Set [`Self::thumbnail`].
    #[must_use]
    pub fn thumbnail(mut self, value: impl Into<FileSource>) -> Self {
        self.thumbnail = Some(value.into());
        self
    }
}

impl Request for SetStickerSetThumbnail {
    const METHOD: &'static str = "setStickerSetThumbnail";
    type Output = bool;
    const FILE_FIELDS: &'static [&'static str] = &["thumbnail"];
    fn into_files(self) -> Vec<(String, InputFile)> {
        [self
            .thumbnail
            .and_then(FileSource::into_upload)
            .map(|file| ("thumbnail".to_owned(), file))]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// [`setStickerSetTitle`](https://core.telegram.org/bots/api#setstickersettitle).
///
/// Use this method to set the title of a created sticker set. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetStickerSetTitle {
    /// Sticker set name
    pub name: String,
    /// Sticker set title, 1-64 characters
    pub title: String,
}

impl SetStickerSetTitle {
    /// Construct a value with only the required fields set.
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
        }
    }
}

impl Request for SetStickerSetTitle {
    const METHOD: &'static str = "setStickerSetTitle";
    type Output = bool;
}

/// [`setUserEmojiStatus`](https://core.telegram.org/bots/api#setuseremojistatus).
///
/// Changes the emoji status for a given user that previously allowed the bot to manage their emoji status via the Mini App method requestEmojiStatusAccess. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetUserEmojiStatus {
    /// Unique identifier of the target user
    pub user_id: i64,
    /// Custom emoji identifier of the emoji status to set. Pass an empty string to remove the status.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emoji_status_custom_emoji_id: Option<String>,
    /// Expiration date of the emoji status, if any
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emoji_status_expiration_date: Option<i64>,
}

impl SetUserEmojiStatus {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64) -> Self {
        Self {
            user_id,
            emoji_status_custom_emoji_id: None,
            emoji_status_expiration_date: None,
        }
    }
    /// Set [`Self::emoji_status_custom_emoji_id`].
    #[must_use]
    pub fn emoji_status_custom_emoji_id(mut self, value: impl Into<String>) -> Self {
        self.emoji_status_custom_emoji_id = Some(value.into());
        self
    }
    /// Set [`Self::emoji_status_expiration_date`].
    #[must_use]
    pub fn emoji_status_expiration_date(mut self, value: i64) -> Self {
        self.emoji_status_expiration_date = Some(value);
        self
    }
}

impl Request for SetUserEmojiStatus {
    const METHOD: &'static str = "setUserEmojiStatus";
    type Output = bool;
}

/// [`setWebhook`](https://core.telegram.org/bots/api#setwebhook).
///
/// Use this method to specify a URL and receive incoming updates via an outgoing webhook. Whenever there is an update for the bot, we will send an HTTPS POST request to the specified URL, containing a JSON-serialized Update. In case of an unsuccessful request (a request with response HTTP status code different from 2XY), we will repeat the request and give up after a reasonable amount of attempts. Returns True on success.
///
/// If you'd like to make sure that the webhook was set by you, you can specify secret data in the parameter secret_token. If specified, the request will contain a header "X-Telegram-Bot-Api-Secret-Token" with the secret token as content.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct SetWebhook {
    /// HTTPS URL to send updates to. Use an empty string to remove webhook integration.
    pub url: String,
    /// Upload your public key certificate so that the root certificate in use can be checked. See our self-signed guide for details.
    #[serde(skip_serializing)]
    pub certificate: Option<InputFile>,
    /// The fixed IP address which will be used to send webhook requests instead of the IP address resolved through DNS
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip_address: Option<String>,
    /// The maximum allowed number of simultaneous HTTPS connections to the webhook for update delivery, 1-100. Defaults to 40. Use lower values to limit the load on your bot's server, and higher values to increase your bot's throughput.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_connections: Option<i64>,
    /// A JSON-serialized list of the update types you want your bot to receive. For example, specify \["message", "edited_channel_post", "callback_query"\] to only receive updates of these types. See Update for a complete list of available update types. Specify an empty list to receive all update types except chat_member, message_reaction, and message_reaction_count (default). If not specified, the previous setting will be used. Please note that this parameter doesn't affect updates created before the call to the setWebhook, so unwanted updates may be received for a short period of time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_updates: Option<Vec<String>>,
    /// Pass True to drop all pending updates
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drop_pending_updates: Option<bool>,
    /// A secret token to be sent in a header "X-Telegram-Bot-Api-Secret-Token" in every webhook request, 1-256 characters. Only characters A-Z, a-z, 0-9, _ and - are allowed. The header is useful to ensure that the request comes from a webhook set by you.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret_token: Option<String>,
}

impl fmt::Debug for SetWebhook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SetWebhook").finish_non_exhaustive()
    }
}
impl SetWebhook {
    /// Construct a value with only the required fields set.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            certificate: None,
            ip_address: None,
            max_connections: None,
            allowed_updates: None,
            drop_pending_updates: None,
            secret_token: None,
        }
    }
    /// Set [`Self::certificate`].
    #[must_use]
    pub fn certificate(mut self, value: InputFile) -> Self {
        self.certificate = Some(value);
        self
    }
    /// Set [`Self::ip_address`].
    #[must_use]
    pub fn ip_address(mut self, value: impl Into<String>) -> Self {
        self.ip_address = Some(value.into());
        self
    }
    /// Set [`Self::max_connections`].
    #[must_use]
    pub fn max_connections(mut self, value: i64) -> Self {
        self.max_connections = Some(value);
        self
    }
    /// Set [`Self::allowed_updates`].
    #[must_use]
    pub fn allowed_updates(mut self, value: Vec<String>) -> Self {
        self.allowed_updates = Some(value);
        self
    }
    /// Set [`Self::drop_pending_updates`].
    #[must_use]
    pub fn drop_pending_updates(mut self, value: bool) -> Self {
        self.drop_pending_updates = Some(value);
        self
    }
    /// Set [`Self::secret_token`].
    #[must_use]
    pub fn secret_token(mut self, value: impl Into<String>) -> Self {
        self.secret_token = Some(value.into());
        self
    }
}

impl Request for SetWebhook {
    const METHOD: &'static str = "setWebhook";
    type Output = bool;
    const FILE_FIELDS: &'static [&'static str] = &["certificate"];
    fn into_files(self) -> Vec<(String, InputFile)> {
        [self
            .certificate
            .map(|file| ("certificate".to_owned(), file))]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// [`stopMessageLiveLocation`](https://core.telegram.org/bots/api#stopmessagelivelocation).
///
/// Use this method to stop updating a live location message before live_period expires. On success, if the message is not an inline message, the edited Message is returned, otherwise True is returned.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct StopMessageLiveLocation {
    /// Unique identifier of the business connection on behalf of which the message to be edited was sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Required if inline_message_id is not specified. Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Required if inline_message_id is not specified. Identifier of the message with live location to stop.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
    /// Required if chat_id and message_id are not specified. Identifier of the inline message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline_message_id: Option<String>,
    /// A JSON-serialized object for a new inline keyboard
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl StopMessageLiveLocation {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            business_connection_id: None,
            chat_id: None,
            message_id: None,
            inline_message_id: None,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::message_id`].
    #[must_use]
    pub fn message_id(mut self, value: i64) -> Self {
        self.message_id = Some(value);
        self
    }
    /// Set [`Self::inline_message_id`].
    #[must_use]
    pub fn inline_message_id(mut self, value: impl Into<String>) -> Self {
        self.inline_message_id = Some(value.into());
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for StopMessageLiveLocation {
    const METHOD: &'static str = "stopMessageLiveLocation";
    type Output = MessageOrBoolean;
    fn validate(&self) -> Result<(), &'static str> {
        validate::message(
            self.chat_id.is_some(),
            self.message_id.is_some(),
            self.inline_message_id.as_deref(),
        )
    }
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            Some(ChatId::Id(id)) => Some(id),
            _ => None,
        }
    }
}

/// [`stopPoll`](https://core.telegram.org/bots/api#stoppoll).
///
/// Use this method to stop a poll which was sent by the bot. On success, the stopped Poll is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct StopPoll {
    /// Unique identifier of the business connection on behalf of which the message to be edited was sent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username
    pub chat_id: ChatId,
    /// Identifier of the original message with the poll
    pub message_id: i64,
    /// A JSON-serialized object for a new message inline keyboard
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<model::InlineKeyboardMarkup>,
}

impl StopPoll {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, message_id: i64) -> Self {
        Self {
            business_connection_id: None,
            chat_id: chat_id.into(),
            message_id,
            reply_markup: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: model::InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl Request for StopPoll {
    const METHOD: &'static str = "stopPoll";
    type Output = model::Poll;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`transferBusinessAccountStars`](https://core.telegram.org/bots/api#transferbusinessaccountstars).
///
/// Transfers Telegram Stars from the business account balance to the bot's balance. Requires the can_transfer_stars business bot right. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct TransferBusinessAccountStars {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// Number of Telegram Stars to transfer; 1-10000
    pub star_count: i64,
}

impl TransferBusinessAccountStars {
    /// Construct a value with only the required fields set.
    pub fn new(business_connection_id: impl Into<String>, star_count: i64) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            star_count,
        }
    }
}

impl Request for TransferBusinessAccountStars {
    const METHOD: &'static str = "transferBusinessAccountStars";
    type Output = bool;
}

/// [`transferGift`](https://core.telegram.org/bots/api#transfergift).
///
/// Transfers an owned unique gift to another user. Requires the can_transfer_and_upgrade_gifts business bot right. Requires can_transfer_stars business bot right if the transfer is paid. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct TransferGift {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// Unique identifier of the regular gift that should be transferred
    pub owned_gift_id: String,
    /// Unique identifier of the chat which will own the gift. The chat must be active in the last 24 hours.
    pub new_owner_chat_id: i64,
    /// The amount of Telegram Stars that will be paid for the transfer from the business account balance. If positive, then the can_transfer_stars business bot right is required.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub star_count: Option<i64>,
}

impl TransferGift {
    /// Construct a value with only the required fields set.
    pub fn new(
        business_connection_id: impl Into<String>,
        owned_gift_id: impl Into<String>,
        new_owner_chat_id: i64,
    ) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            owned_gift_id: owned_gift_id.into(),
            new_owner_chat_id,
            star_count: None,
        }
    }
    /// Set [`Self::star_count`].
    #[must_use]
    pub fn star_count(mut self, value: i64) -> Self {
        self.star_count = Some(value);
        self
    }
}

impl Request for TransferGift {
    const METHOD: &'static str = "transferGift";
    type Output = bool;
}

/// [`unbanChatMember`](https://core.telegram.org/bots/api#unbanchatmember).
///
/// Use this method to unban a previously banned user in a supergroup or channel. The user will not return to the group or channel automatically, but will be able to join via link, etc. The bot must be an administrator for this to work. By default, this method guarantees that after the call the user is not a member of the chat, but will be able to join it. So if the user is a member of the chat they will also be removed from the chat. If you don't want this, use the parameter only_if_banned. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct UnbanChatMember {
    /// Unique identifier for the target group or username of the target supergroup or channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier of the target user
    pub user_id: i64,
    /// Do nothing if the user is not banned
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only_if_banned: Option<bool>,
}

impl UnbanChatMember {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, user_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            user_id,
            only_if_banned: None,
        }
    }
    /// Set [`Self::only_if_banned`].
    #[must_use]
    pub fn only_if_banned(mut self, value: bool) -> Self {
        self.only_if_banned = Some(value);
        self
    }
}

impl Request for UnbanChatMember {
    const METHOD: &'static str = "unbanChatMember";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`unbanChatSenderChat`](https://core.telegram.org/bots/api#unbanchatsenderchat).
///
/// Use this method to unban a previously banned channel chat in a supergroup or channel. The bot must be an administrator for this to work and must have the appropriate administrator rights. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct UnbanChatSenderChat {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// Unique identifier of the target sender chat
    pub sender_chat_id: i64,
}

impl UnbanChatSenderChat {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, sender_chat_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            sender_chat_id,
        }
    }
}

impl Request for UnbanChatSenderChat {
    const METHOD: &'static str = "unbanChatSenderChat";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`unhideGeneralForumTopic`](https://core.telegram.org/bots/api#unhidegeneralforumtopic).
///
/// Use this method to unhide the 'General' topic in a forum supergroup chat. The bot must be an administrator in the chat for this to work and must have the can_manage_topics administrator rights. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct UnhideGeneralForumTopic {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
}

impl UnhideGeneralForumTopic {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl Request for UnhideGeneralForumTopic {
    const METHOD: &'static str = "unhideGeneralForumTopic";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`unpinAllChatMessages`](https://core.telegram.org/bots/api#unpinallchatmessages).
///
/// Use this method to clear the list of pinned messages in a chat. In private chats and channel direct messages chats, no additional rights are required to unpin all pinned messages. Conversely, the bot must be an administrator with the 'can_pin_messages' right or the 'can_edit_messages' right to unpin all pinned messages in groups and channels respectively. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct UnpinAllChatMessages {
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
}

impl UnpinAllChatMessages {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl Request for UnpinAllChatMessages {
    const METHOD: &'static str = "unpinAllChatMessages";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`unpinAllForumTopicMessages`](https://core.telegram.org/bots/api#unpinallforumtopicmessages).
///
/// Use this method to clear the list of pinned messages in a forum topic in a forum supergroup chat or a private chat with a user. In the case of a supergroup chat the bot must be an administrator in the chat for this to work and must have the can_pin_messages administrator right in the supergroup. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct UnpinAllForumTopicMessages {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
    /// Unique identifier for the target message thread of the forum topic
    pub message_thread_id: i64,
}

impl UnpinAllForumTopicMessages {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, message_thread_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            message_thread_id,
        }
    }
}

impl Request for UnpinAllForumTopicMessages {
    const METHOD: &'static str = "unpinAllForumTopicMessages";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`unpinAllGeneralForumTopicMessages`](https://core.telegram.org/bots/api#unpinallgeneralforumtopicmessages).
///
/// Use this method to clear the list of pinned messages in a General forum topic. The bot must be an administrator in the chat for this to work and must have the can_pin_messages administrator right in the supergroup. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct UnpinAllGeneralForumTopicMessages {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: ChatId,
}

impl UnpinAllGeneralForumTopicMessages {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl Request for UnpinAllGeneralForumTopicMessages {
    const METHOD: &'static str = "unpinAllGeneralForumTopicMessages";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`unpinChatMessage`](https://core.telegram.org/bots/api#unpinchatmessage).
///
/// Use this method to remove a message from the list of pinned messages in a chat. In private chats and channel direct messages chats, all messages can be unpinned. Conversely, the bot must be an administrator with the 'can_pin_messages' right or the 'can_edit_messages' right to unpin messages in groups and channels respectively. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct UnpinChatMessage {
    /// Unique identifier of the business connection on behalf of which the message will be unpinned
    #[serde(skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Unique identifier for the target chat or username of the target channel in the format @username
    pub chat_id: ChatId,
    /// Identifier of the message to unpin. Required if business_connection_id is specified. If not specified, the most recent pinned message (by sending date) will be unpinned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
}

impl UnpinChatMessage {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            business_connection_id: None,
            chat_id: chat_id.into(),
            message_id: None,
        }
    }
    /// Set [`Self::business_connection_id`].
    #[must_use]
    pub fn business_connection_id(mut self, value: impl Into<String>) -> Self {
        self.business_connection_id = Some(value.into());
        self
    }
    /// Set [`Self::message_id`].
    #[must_use]
    pub fn message_id(mut self, value: i64) -> Self {
        self.message_id = Some(value);
        self
    }
}

impl Request for UnpinChatMessage {
    const METHOD: &'static str = "unpinChatMessage";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`upgradeGift`](https://core.telegram.org/bots/api#upgradegift).
///
/// Upgrades a given regular gift to a unique gift. Requires the can_transfer_and_upgrade_gifts business bot right. Additionally requires the can_transfer_stars business bot right if the upgrade is paid. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct UpgradeGift {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// Unique identifier of the regular gift that should be upgraded to a unique one
    pub owned_gift_id: String,
    /// Pass True to keep the original gift text, sender and receiver in the upgraded gift
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep_original_details: Option<bool>,
    /// The amount of Telegram Stars that will be paid for the upgrade from the business account balance. If gift.prepaid_upgrade_star_count &gt; 0, then pass 0, otherwise, the can_transfer_stars business bot right is required and gift.upgrade_star_count must be passed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub star_count: Option<i64>,
}

impl UpgradeGift {
    /// Construct a value with only the required fields set.
    pub fn new(
        business_connection_id: impl Into<String>,
        owned_gift_id: impl Into<String>,
    ) -> Self {
        Self {
            business_connection_id: business_connection_id.into(),
            owned_gift_id: owned_gift_id.into(),
            keep_original_details: None,
            star_count: None,
        }
    }
    /// Set [`Self::keep_original_details`].
    #[must_use]
    pub fn keep_original_details(mut self, value: bool) -> Self {
        self.keep_original_details = Some(value);
        self
    }
    /// Set [`Self::star_count`].
    #[must_use]
    pub fn star_count(mut self, value: i64) -> Self {
        self.star_count = Some(value);
        self
    }
}

impl Request for UpgradeGift {
    const METHOD: &'static str = "upgradeGift";
    type Output = bool;
}

/// [`uploadStickerFile`](https://core.telegram.org/bots/api#uploadstickerfile).
///
/// Use this method to upload a file with a sticker for later use in the createNewStickerSet, addStickerToSet, or replaceStickerInSet methods (the file can be used multiple times). Returns the uploaded File on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct UploadStickerFile {
    /// User identifier of sticker file owner
    pub user_id: i64,
    /// A file with the sticker in .WEBP, .PNG, .TGS, or .WEBM format. See <https://core.telegram.org/stickers> for technical requirements. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(skip_serializing)]
    pub sticker: InputFile,
    /// Format of the sticker, must be one of "static", "animated", "video"
    pub sticker_format: String,
}

impl UploadStickerFile {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64, sticker: InputFile, sticker_format: impl Into<String>) -> Self {
        Self {
            user_id,
            sticker,
            sticker_format: sticker_format.into(),
        }
    }
}

impl Request for UploadStickerFile {
    const METHOD: &'static str = "uploadStickerFile";
    type Output = model::File;
    const FILE_FIELDS: &'static [&'static str] = &["sticker"];
    fn into_files(self) -> Vec<(String, InputFile)> {
        [Some(self.sticker).map(|file| ("sticker".to_owned(), file))]
            .into_iter()
            .flatten()
            .collect()
    }
}

/// [`verifyChat`](https://core.telegram.org/bots/api#verifychat).
///
/// Verifies a chat on behalf of the organization which is represented by the bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct VerifyChat {
    /// Unique identifier for the target chat or username of the target bot, supergroup, or channel in the format @username. Channel direct messages chats can't be verified.
    pub chat_id: ChatId,
    /// Custom description for the verification; 0-70 characters. Must be empty if the organization isn't allowed to provide a custom verification description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_description: Option<String>,
    /// Mode for parsing entities in the custom description. See formatting options for more details. Only "text_link" entities are supported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_description_parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the custom description, which can be specified instead of custom_description_parse_mode. Only "text_link" entities are supported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_description_entities: Option<Vec<model::MessageEntity>>,
}

impl VerifyChat {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
            custom_description: None,
            custom_description_parse_mode: None,
            custom_description_entities: None,
        }
    }
    /// Set [`Self::custom_description`].
    #[must_use]
    pub fn custom_description(mut self, value: impl Into<String>) -> Self {
        self.custom_description = Some(value.into());
        self
    }
    /// Set [`Self::custom_description_parse_mode`].
    #[must_use]
    pub fn custom_description_parse_mode(mut self, value: impl Into<String>) -> Self {
        self.custom_description_parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::custom_description_entities`].
    #[must_use]
    pub fn custom_description_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.custom_description_entities = Some(value);
        self
    }
}

impl Request for VerifyChat {
    const METHOD: &'static str = "verifyChat";
    type Output = bool;
    fn target_chat_id(&self) -> Option<i64> {
        match self.chat_id {
            ChatId::Id(id) => Some(id),
            ChatId::Username(_) => None,
        }
    }
}

/// [`verifyUser`](https://core.telegram.org/bots/api#verifyuser).
///
/// Verifies a user on behalf of the organization which is represented by the bot. Returns True on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[non_exhaustive]
pub struct VerifyUser {
    /// Unique identifier of the target user
    pub user_id: i64,
    /// Custom description for the verification; 0-70 characters. Must be empty if the organization isn't allowed to provide a custom verification description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_description: Option<String>,
    /// Mode for parsing entities in the custom description. See formatting options for more details. Only "text_link" entities are supported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_description_parse_mode: Option<String>,
    /// A JSON-serialized list of special entities that appear in the custom description, which can be specified instead of custom_description_parse_mode. Only "text_link" entities are supported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_description_entities: Option<Vec<model::MessageEntity>>,
}

impl VerifyUser {
    /// Construct a value with only the required fields set.
    pub fn new(user_id: i64) -> Self {
        Self {
            user_id,
            custom_description: None,
            custom_description_parse_mode: None,
            custom_description_entities: None,
        }
    }
    /// Set [`Self::custom_description`].
    #[must_use]
    pub fn custom_description(mut self, value: impl Into<String>) -> Self {
        self.custom_description = Some(value.into());
        self
    }
    /// Set [`Self::custom_description_parse_mode`].
    #[must_use]
    pub fn custom_description_parse_mode(mut self, value: impl Into<String>) -> Self {
        self.custom_description_parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::custom_description_entities`].
    #[must_use]
    pub fn custom_description_entities(mut self, value: Vec<model::MessageEntity>) -> Self {
        self.custom_description_entities = Some(value);
        self
    }
}

impl Request for VerifyUser {
    const METHOD: &'static str = "verifyUser";
    type Output = bool;
}

#[cfg(test)]
#[test]
#[allow(clippy::too_many_lines)]
fn every_request_matches_the_wire_contract() {
    use crate::contract::Contract;
    let mut spec = Contract::load();
    spec.check::<AddStickerToSet>();
    spec.check::<AnswerCallbackQuery>();
    spec.check::<AnswerChatJoinRequestQuery>();
    spec.check::<AnswerGuestQuery>();
    spec.check::<AnswerInlineQuery>();
    spec.check::<AnswerPreCheckoutQuery>();
    spec.check::<AnswerShippingQuery>();
    spec.check::<AnswerWebAppQuery>();
    spec.check::<AnswerWidgetQuery>();
    spec.check::<ApproveChatJoinRequest>();
    spec.check::<ApproveSuggestedPost>();
    spec.check::<BanChatMember>();
    spec.check::<BanChatSenderChat>();
    spec.check::<Close>();
    spec.check::<CloseForumTopic>();
    spec.check::<CloseGeneralForumTopic>();
    spec.check::<ConvertGiftToStars>();
    spec.check::<CopyMessage>();
    spec.check::<CopyMessages>();
    spec.check::<CreateChatInviteLink>();
    spec.check::<CreateChatSubscriptionInviteLink>();
    spec.check::<CreateForumTopic>();
    spec.check::<CreateInvoiceLink>();
    spec.check::<CreateNewStickerSet>();
    spec.check::<DeclineChatJoinRequest>();
    spec.check::<DeclineSuggestedPost>();
    spec.check::<DeleteAllMessageReactions>();
    spec.check::<DeleteBusinessAccountGift>();
    spec.check::<DeleteBusinessMessages>();
    spec.check::<DeleteChatPhoto>();
    spec.check::<DeleteChatStickerSet>();
    spec.check::<DeleteEphemeralMessage>();
    spec.check::<DeleteForumTopic>();
    spec.check::<DeleteMessage>();
    spec.check::<DeleteMessageReaction>();
    spec.check::<DeleteMessages>();
    spec.check::<DeleteMyCommands>();
    spec.check::<DeleteStickerFromSet>();
    spec.check::<DeleteStickerSet>();
    spec.check::<DeleteStory>();
    spec.check::<DeleteWebhook>();
    spec.check::<EditChatInviteLink>();
    spec.check::<EditChatSubscriptionInviteLink>();
    spec.check::<EditEphemeralMessageCaption>();
    spec.check::<EditEphemeralMessageMedia>();
    spec.check::<EditEphemeralMessageReplyMarkup>();
    spec.check::<EditEphemeralMessageText>();
    spec.check::<EditForumTopic>();
    spec.check::<EditGeneralForumTopic>();
    spec.check::<EditMessageCaption>();
    spec.check::<EditMessageChecklist>();
    spec.check::<EditMessageLiveLocation>();
    spec.check::<EditMessageMedia>();
    spec.check::<EditMessageReplyMarkup>();
    spec.check::<EditMessageText>();
    spec.check::<EditMessageWidgetData>();
    spec.check::<EditSharedWidgetData>();
    spec.check::<EditStory>();
    spec.check::<EditUserStarSubscription>();
    spec.check::<ExportChatInviteLink>();
    spec.check::<ForwardMessage>();
    spec.check::<ForwardMessages>();
    spec.check::<GetAvailableGifts>();
    spec.check::<GetBusinessAccountGifts>();
    spec.check::<GetBusinessAccountStarBalance>();
    spec.check::<GetBusinessConnection>();
    spec.check::<GetChat>();
    spec.check::<GetChatAdministrators>();
    spec.check::<GetChatGifts>();
    spec.check::<GetChatMember>();
    spec.check::<GetChatMemberCount>();
    spec.check::<GetChatMenuButton>();
    spec.check::<GetChatShareThemeBackdrops>();
    spec.check::<GetCustomEmojiStickers>();
    spec.check::<GetFile>();
    spec.check::<GetForumTopicIconStickers>();
    spec.check::<GetGameHighScores>();
    spec.check::<GetManagedBotAccessSettings>();
    spec.check::<GetManagedBotToken>();
    spec.check::<GetMe>();
    spec.check::<GetMyCommands>();
    spec.check::<GetMyDefaultAdministratorRights>();
    spec.check::<GetMyDescription>();
    spec.check::<GetMyName>();
    spec.check::<GetMyShortDescription>();
    spec.check::<GetMyStarBalance>();
    spec.check::<GetStarTransactions>();
    spec.check::<GetStickerSet>();
    spec.check::<GetUniqueGift>();
    spec.check::<GetUpdates>();
    spec.check::<GetUserChatBoosts>();
    spec.check::<GetUserGifts>();
    spec.check::<GetUserPersonalChatMessages>();
    spec.check::<GetUserProfileAudios>();
    spec.check::<GetUserProfilePhotos>();
    spec.check::<GetWebhookInfo>();
    spec.check::<GiftPremiumSubscription>();
    spec.check::<HideGeneralForumTopic>();
    spec.check::<LeaveChat>();
    spec.check::<LogOut>();
    spec.check::<PinChatMessage>();
    spec.check::<PostStory>();
    spec.check::<PromoteChatMember>();
    spec.check::<ReadBusinessMessage>();
    spec.check::<RefundStarPayment>();
    spec.check::<RemoveBusinessAccountProfilePhoto>();
    spec.check::<RemoveChatVerification>();
    spec.check::<RemoveMyProfilePhoto>();
    spec.check::<RemoveUserVerification>();
    spec.check::<ReopenForumTopic>();
    spec.check::<ReopenGeneralForumTopic>();
    spec.check::<ReplaceManagedBotToken>();
    spec.check::<ReplaceStickerInSet>();
    spec.check::<RepostStory>();
    spec.check::<RestrictChatMember>();
    spec.check::<RevokeChatInviteLink>();
    spec.check::<SavePreparedInlineMessage>();
    spec.check::<SavePreparedKeyboardButton>();
    spec.check::<SendAnimation>();
    spec.check::<SendAudio>();
    spec.check::<SendChatAction>();
    spec.check::<SendChatJoinRequestWebApp>();
    spec.check::<SendChecklist>();
    spec.check::<SendContact>();
    spec.check::<SendDice>();
    spec.check::<SendDocument>();
    spec.check::<SendGame>();
    spec.check::<SendGift>();
    spec.check::<SendInvoice>();
    spec.check::<SendLivePhoto>();
    spec.check::<SendLocation>();
    spec.check::<SendMediaGroup>();
    spec.check::<SendMessage>();
    spec.check::<SendMessageDraft>();
    spec.check::<SendPaidMedia>();
    spec.check::<SendPhoto>();
    spec.check::<SendPoll>();
    spec.check::<SendRichMessage>();
    spec.check::<SendRichMessageDraft>();
    spec.check::<SendSharedWidget>();
    spec.check::<SendSticker>();
    spec.check::<SendVenue>();
    spec.check::<SendVideo>();
    spec.check::<SendVideoNote>();
    spec.check::<SendVoice>();
    spec.check::<SendWidget>();
    spec.check::<SetBusinessAccountBio>();
    spec.check::<SetBusinessAccountGiftSettings>();
    spec.check::<SetBusinessAccountName>();
    spec.check::<SetBusinessAccountProfilePhoto>();
    spec.check::<SetBusinessAccountUsername>();
    spec.check::<SetChatAdministratorCustomTitle>();
    spec.check::<SetChatDescription>();
    spec.check::<SetChatMemberTag>();
    spec.check::<SetChatMenuButton>();
    spec.check::<SetChatPermissions>();
    spec.check::<SetChatPhoto>();
    spec.check::<SetChatStickerSet>();
    spec.check::<SetChatTitle>();
    spec.check::<SetCustomEmojiStickerSetThumbnail>();
    spec.check::<SetGameScore>();
    spec.check::<SetManagedBotAccessSettings>();
    spec.check::<SetMessageReaction>();
    spec.check::<SetMyCommands>();
    spec.check::<SetMyDefaultAdministratorRights>();
    spec.check::<SetMyDescription>();
    spec.check::<SetMyName>();
    spec.check::<SetMyProfilePhoto>();
    spec.check::<SetMySettings>();
    spec.check::<SetMyShortDescription>();
    spec.check::<SetPassportDataErrors>();
    spec.check::<SetStickerEmojiList>();
    spec.check::<SetStickerKeywords>();
    spec.check::<SetStickerMaskPosition>();
    spec.check::<SetStickerPositionInSet>();
    spec.check::<SetStickerSetThumbnail>();
    spec.check::<SetStickerSetTitle>();
    spec.check::<SetUserEmojiStatus>();
    spec.check::<SetWebhook>();
    spec.check::<StopMessageLiveLocation>();
    spec.check::<StopPoll>();
    spec.check::<TransferBusinessAccountStars>();
    spec.check::<TransferGift>();
    spec.check::<UnbanChatMember>();
    spec.check::<UnbanChatSenderChat>();
    spec.check::<UnhideGeneralForumTopic>();
    spec.check::<UnpinAllChatMessages>();
    spec.check::<UnpinAllForumTopicMessages>();
    spec.check::<UnpinAllGeneralForumTopicMessages>();
    spec.check::<UnpinChatMessage>();
    spec.check::<UpgradeGift>();
    spec.check::<UploadStickerFile>();
    spec.check::<VerifyChat>();
    spec.check::<VerifyUser>();
    spec.finish();
}
