//! Ergonomic Bot API reply, edit, quote, forward, ephemeral, and callback-answer helpers (`P5`, `P6`).

use alloc::string::String;
use alloc::vec::Vec;

use relega_types::model::{
    EphemeralMessageParameters, InlineKeyboardMarkup, InputPollOption, Message, MessageEntity,
    ReplyParameters,
};
use relega_types::target::{
    ChatTarget, EditTarget, MessageBinding, MissingChatTarget, ReplyTarget,
};
use relega_types::{ChatId, RenderedText};

use crate::requests::{
    AnswerCallbackQuery, EditMessageReplyMarkup, EditMessageText, ForwardMessage, MessageOrBoolean,
    ReplyMarkup, SendDice, SendDocument, SendInvoice, SendMediaGroup, SendMessage, SendPaidMedia,
    SendPhoto, SendPoll, SendSticker,
};
use crate::{Album, AlbumError, Execute, FileSource, InputFile};

/// Apply [`ChatTarget`] destination fields (`chat_id`, forum topic, DM topic, business connection)
/// to a [`SendMessage`] without fabricating reply threads on regular replies (`P1`, `AC-P5.1`).
#[must_use]
pub fn apply_send_message_target(mut req: SendMessage, target: &ChatTarget) -> SendMessage {
    req.chat_id = Some(target.chat_id.clone());
    req.message_thread_id = target.message_thread_id;
    req.direct_messages_topic_id = target.direct_messages_topic_id;
    req.business_connection_id
        .clone_from(&target.business_connection_id);
    req
}

/// Apply [`RenderedText`] onto a [`SendMessage`], guaranteeing `parse_mode` and `entities`
/// are never sent together (`AC-P5.2`).
///
/// For [`RenderedText::Entities`], `entities` is always set to `Some(...)` (even when empty)
/// so a `DefaultParseMode` transformer never injects `parse_mode` onto raw unescaped text.
#[must_use]
pub fn apply_rendered_to_send(mut req: SendMessage, rendered: &RenderedText) -> SendMessage {
    match rendered {
        RenderedText::ParseMode { text, parse_mode } => {
            req.text.clone_from(text);
            req.parse_mode = Some(String::from(parse_mode.as_str()));
            req.entities = None;
        }
        RenderedText::Entities { text, entities } => {
            req.text.clone_from(text);
            req.parse_mode = None;
            req.entities = Some(entities.clone());
        }
    }
    req
}

/// Apply [`RenderedText`] onto an [`EditMessageText`], guaranteeing `parse_mode` and `entities`
/// are never sent together (`AC-P5.2`).
///
/// For [`RenderedText::Entities`], `entities` is always set to `Some(...)` (even when empty)
/// so a `DefaultParseMode` transformer never injects `parse_mode` onto raw unescaped text.
#[must_use]
pub fn apply_rendered_to_edit(
    mut req: EditMessageText,
    rendered: &RenderedText,
) -> EditMessageText {
    match rendered {
        RenderedText::ParseMode { text, parse_mode } => {
            req.text = Some(text.clone());
            req.parse_mode = Some(String::from(parse_mode.as_str()));
            req.entities = None;
        }
        RenderedText::Entities { text, entities } => {
            req.text = Some(text.clone());
            req.parse_mode = None;
            req.entities = Some(entities.clone());
        }
    }
    req
}

/// Apply [`EditTarget`] onto an [`EditMessageText`], clearing any conflicting destination fields.
#[must_use]
pub fn apply_edit_text_target(mut req: EditMessageText, target: &EditTarget) -> EditMessageText {
    if let EditTarget::ChatMessage(binding) = target {
        req.chat_id = Some(binding.chat.chat_id.clone());
        req.message_id = Some(binding.message_id);
        req.inline_message_id = None;
        req.business_connection_id
            .clone_from(&binding.chat.business_connection_id);
    } else if let EditTarget::Inline {
        inline_message_id,
        business_connection_id,
    } = target
    {
        req.chat_id = None;
        req.message_id = None;
        req.inline_message_id = Some(inline_message_id.clone());
        req.business_connection_id
            .clone_from(business_connection_id);
    }
    req
}

/// Apply [`EditTarget`] onto an [`EditMessageReplyMarkup`], clearing any conflicting destination fields.
#[must_use]
pub fn apply_edit_markup_target(
    mut req: EditMessageReplyMarkup,
    target: &EditTarget,
) -> EditMessageReplyMarkup {
    if let EditTarget::ChatMessage(binding) = target {
        req.chat_id = Some(binding.chat.chat_id.clone());
        req.message_id = Some(binding.message_id);
        req.inline_message_id = None;
        req.business_connection_id
            .clone_from(&binding.chat.business_connection_id);
    } else if let EditTarget::Inline {
        inline_message_id,
        business_connection_id,
    } = target
    {
        req.chat_id = None;
        req.message_id = None;
        req.inline_message_id = Some(inline_message_id.clone());
        req.business_connection_id
            .clone_from(business_connection_id);
    }
    req
}

/// Scoped reply helper bound to a concrete [`ChatTarget`] and Bot API executor `A` (`AC-P5.1`).
///
/// Every method is lazy (`async fn`): dropping a future without awaiting it sends zero requests.
#[derive(Debug, Clone)]
pub struct Reply<'a, A> {
    api: &'a A,
    target: ChatTarget,
}

impl<'a, A> Reply<'a, A> {
    /// Bind `api` to `target`.
    #[must_use]
    pub const fn new(api: &'a A, target: ChatTarget) -> Self {
        Self { api, target }
    }

    /// Bind `api` to the chat, topic, and business connection of `message`.
    #[must_use]
    pub fn in_context(api: &'a A, message: &Message) -> Self {
        Self::new(api, ChatTarget::from_message(message))
    }

    /// Bind `api` to a [`ReplyTarget`] only if it carries a valid [`ChatTarget`].
    ///
    /// Returns [`MissingChatTarget`] for chatless events (such as inline-only callbacks or
    /// inline queries), where callers should use [`ephemeral_text_for_callback`],
    /// [`ephemeral_photo_for_callback`], or `answerCallbackQuery` instead.
    pub fn try_from_reply_target(
        api: &'a A,
        target: &ReplyTarget,
    ) -> Result<Self, MissingChatTarget> {
        Ok(Self::new(api, target.require_chat()?.clone()))
    }

    /// Borrow the underlying [`ChatTarget`].
    #[must_use]
    pub const fn target(&self) -> &ChatTarget {
        &self.target
    }

    /// Send a plain text message (`sendMessage`).
    pub async fn text(&self, text: impl Into<String>) -> Result<Message, A::Error>
    where
        A: Execute<SendMessage>,
    {
        self.api
            .execute(SendMessage::to_target(&self.target, text))
            .await
    }

    /// Send a plain text message with an attached [`ReplyMarkup`] (inline, reply, remove, or force-reply).
    pub async fn text_with_markup(
        &self,
        text: impl Into<String>,
        markup: impl Into<ReplyMarkup>,
    ) -> Result<Message, A::Error>
    where
        A: Execute<SendMessage>,
    {
        let req = SendMessage::to_target(&self.target, text).reply_markup(markup.into());
        self.api.execute(req).await
    }

    /// Send a [`RenderedText`] document (either `parse_mode` or `entities`, never both, `AC-P5.2`).
    pub async fn rendered(&self, content: &RenderedText) -> Result<Message, A::Error>
    where
        A: Execute<SendMessage>,
    {
        let base = SendMessage::to_target(&self.target, String::new());
        self.api
            .execute(apply_rendered_to_send(base, content))
            .await
    }

    /// Send a [`RenderedText`] document together with a [`ReplyMarkup`].
    pub async fn rendered_with_markup(
        &self,
        content: &RenderedText,
        markup: impl Into<ReplyMarkup>,
    ) -> Result<Message, A::Error>
    where
        A: Execute<SendMessage>,
    {
        let base = SendMessage::to_target(&self.target, String::new()).reply_markup(markup.into());
        self.api
            .execute(apply_rendered_to_send(base, content))
            .await
    }

    /// Send pre-split plain text chunks in order (`AC-P5.3`).
    pub async fn long_text(
        &self,
        chunks: impl IntoIterator<Item = String>,
    ) -> Result<Vec<Message>, A::Error>
    where
        A: Execute<SendMessage>,
    {
        let mut sent = Vec::new();
        for chunk in chunks {
            sent.push(self.text(chunk).await?);
        }
        Ok(sent)
    }

    /// Send pre-split `(text, entities)` chunks in order (`AC-P5.3`).
    pub async fn long_entities(
        &self,
        chunks: impl IntoIterator<Item = (String, Vec<MessageEntity>)>,
    ) -> Result<Vec<Message>, A::Error>
    where
        A: Execute<SendMessage>,
    {
        let mut sent = Vec::new();
        for (text, entities) in chunks {
            let rendered = RenderedText::Entities { text, entities };
            sent.push(self.rendered(&rendered).await?);
        }
        Ok(sent)
    }

    /// Send a Telegram invoice (`SendInvoice`) addressed to this reply target (`AC-P5.1`, `AC-E2.1`).
    pub async fn invoice(&self, mut request: SendInvoice) -> Result<Message, A::Error>
    where
        A: Execute<SendInvoice>,
    {
        request.chat_id = self.target.chat_id.clone();
        request.message_thread_id = self.target.message_thread_id;
        request.direct_messages_topic_id = self.target.direct_messages_topic_id;
        self.api.execute(request).await
    }

    /// Send paid media (`SendPaidMedia`) addressed to this reply target (`AC-P5.1`, `AC-E2.5`).
    pub async fn paid_media(&self, mut request: SendPaidMedia) -> Result<Message, A::Error>
    where
        A: Execute<SendPaidMedia>,
    {
        request.chat_id = self.target.chat_id.clone();
        request.message_thread_id = self.target.message_thread_id;
        request.direct_messages_topic_id = self.target.direct_messages_topic_id;
        request.business_connection_id = self.target.business_connection_id.clone();
        self.api.execute(request).await
    }

    /// Quote `source_message_id` when present, or degrade cleanly to a regular send when `None` (`AC-P5.1`).
    pub async fn quote(
        &self,
        source_message_id: Option<i64>,
        text: impl Into<String>,
    ) -> Result<Message, A::Error>
    where
        A: Execute<SendMessage>,
    {
        let mut req = SendMessage::to_target(&self.target, text);
        if let Some(mid) = source_message_id {
            req = req.reply_parameters(ReplyParameters::new().message_id(mid));
        }
        self.api.execute(req).await
    }

    /// Forward `message_id` from `from_chat_id` into this target chat (`AC-P5.1`).
    pub async fn forward(
        &self,
        from_chat_id: impl Into<ChatId>,
        message_id: i64,
    ) -> Result<Message, A::Error>
    where
        A: Execute<ForwardMessage>,
    {
        let mut req = ForwardMessage::new(self.target.chat_id.clone(), from_chat_id, message_id);
        req.message_thread_id = self.target.message_thread_id;
        req.direct_messages_topic_id = self.target.direct_messages_topic_id;
        self.api.execute(req).await
    }

    /// Edit plain text (and optional inline keyboard) on `message_id` (`AC-P5.1`).
    pub async fn edit_text(
        &self,
        message_id: i64,
        text: impl Into<String>,
        markup: Option<InlineKeyboardMarkup>,
    ) -> Result<MessageOrBoolean, A::Error>
    where
        A: Execute<EditMessageText>,
    {
        let edit_target =
            EditTarget::ChatMessage(MessageBinding::new(self.target.clone(), message_id));
        let mut req = EditMessageText::for_target(&edit_target, text);
        if let Some(kb) = markup {
            req = req.reply_markup(kb);
        }
        self.api.execute(req).await
    }

    /// Edit message with a [`RenderedText`] document (either `parse_mode` or `entities`, never both).
    pub async fn edit_rendered(
        &self,
        message_id: i64,
        content: &RenderedText,
        markup: Option<InlineKeyboardMarkup>,
    ) -> Result<MessageOrBoolean, A::Error>
    where
        A: Execute<EditMessageText>,
    {
        let edit_target =
            EditTarget::ChatMessage(MessageBinding::new(self.target.clone(), message_id));
        let mut req = apply_rendered_to_edit(
            EditMessageText::for_target(&edit_target, String::new()),
            content,
        );
        if let Some(kb) = markup {
            req = req.reply_markup(kb);
        }
        self.api.execute(req).await
    }

    /// Replace or clear the inline keyboard on `message_id` without resending text (`AC-P5.1`, `AC-P6.3`).
    pub async fn edit_markup(
        &self,
        message_id: i64,
        markup: Option<InlineKeyboardMarkup>,
    ) -> Result<MessageOrBoolean, A::Error>
    where
        A: Execute<EditMessageReplyMarkup>,
    {
        let edit_target =
            EditTarget::ChatMessage(MessageBinding::new(self.target.clone(), message_id));
        let mut req = EditMessageReplyMarkup::for_target(&edit_target);
        if let Some(kb) = markup {
            req = req.reply_markup(kb);
        }
        self.api.execute(req).await
    }

    /// Send an animated dice (`sendDice`, `AC-P5.1`).
    pub async fn dice(&self, emoji: Option<&str>) -> Result<Message, A::Error>
    where
        A: Execute<SendDice>,
    {
        let mut req = SendDice::new(self.target.chat_id.clone());
        req.message_thread_id = self.target.message_thread_id;
        req.direct_messages_topic_id = self.target.direct_messages_topic_id;
        req.business_connection_id
            .clone_from(&self.target.business_connection_id);
        if let Some(e) = emoji {
            req = req.emoji(e);
        }
        self.api.execute(req).await
    }

    /// Send a poll (`sendPoll`, `AC-P5.1`).
    pub async fn poll(
        &self,
        question: impl Into<String>,
        options: impl IntoIterator<Item = impl Into<String>>,
    ) -> Result<Message, A::Error>
    where
        A: Execute<SendPoll>,
    {
        let opts: Vec<InputPollOption> = options.into_iter().map(InputPollOption::new).collect();
        let mut req = SendPoll::new(self.target.chat_id.clone(), question, opts);
        req.message_thread_id = self.target.message_thread_id;
        req.business_connection_id
            .clone_from(&self.target.business_connection_id);
        self.api.execute(req).await
    }

    /// Send a sticker by file ID, URL, or raw upload (`sendSticker`, `AC-P5.1`).
    pub async fn sticker(&self, sticker: impl Into<FileSource>) -> Result<Message, A::Error>
    where
        A: Execute<SendSticker>,
    {
        let mut req = SendSticker::new(self.target.chat_id.clone(), sticker);
        req.message_thread_id = self.target.message_thread_id;
        req.direct_messages_topic_id = self.target.direct_messages_topic_id;
        req.business_connection_id
            .clone_from(&self.target.business_connection_id);
        self.api.execute(req).await
    }

    /// Send a photo by file ID, URL, or [`InputFile`] with an optional caption (`AC-P5.1`).
    pub async fn photo(
        &self,
        photo: impl Into<FileSource>,
        caption: Option<&str>,
    ) -> Result<Message, A::Error>
    where
        A: Execute<SendPhoto>,
    {
        let mut req = SendPhoto::to_target(&self.target, photo);
        if let Some(cap) = caption {
            req = req.caption(cap);
        }
        self.api.execute(req).await
    }

    /// Send a photo uploaded from raw in-memory bytes (`AC-P5.1`).
    pub async fn photo_bytes(
        &self,
        filename: impl Into<String>,
        bytes: impl Into<Vec<u8>>,
        caption: Option<&str>,
    ) -> Result<Message, A::Error>
    where
        A: Execute<SendPhoto>,
    {
        self.photo(InputFile::bytes(filename, bytes), caption).await
    }

    /// Send a document by file URL, file ID, or [`InputFile`] (`AC-P5.1`).
    pub async fn document(
        &self,
        document: impl Into<FileSource>,
        caption: Option<&str>,
    ) -> Result<Message, A::Error>
    where
        A: Execute<SendDocument>,
    {
        let mut req = SendDocument::new(self.target.chat_id.clone(), document);
        req.message_thread_id = self.target.message_thread_id;
        req.direct_messages_topic_id = self.target.direct_messages_topic_id;
        req.business_connection_id
            .clone_from(&self.target.business_connection_id);
        if let Some(cap) = caption {
            req = req.caption(cap);
        }
        self.api.execute(req).await
    }

    /// Validate and send a media album (`sendMediaGroup`, `AC-P5.1`).
    pub async fn album(&self, album: Album) -> Result<Result<Vec<Message>, A::Error>, AlbumError>
    where
        A: Execute<SendMediaGroup>,
    {
        let built = album.build()?;
        let req = SendMediaGroup::to_target(&self.target, built);
        Ok(self.api.execute(req).await)
    }

    /// Send an ephemeral text message visible only to `receiver_user_id` (`AC-P6.4`).
    pub async fn ephemeral_text_to_user(
        &self,
        receiver_user_id: i64,
        text: impl Into<String>,
    ) -> Result<Message, A::Error>
    where
        A: Execute<SendMessage>,
    {
        let req = SendMessage::to_target(&self.target, text).ephemeral_message_parameters(
            EphemeralMessageParameters::new().receiver_user_id(receiver_user_id),
        );
        self.api.execute(req).await
    }

    /// Send an ephemeral text reply to a callback query (`AC-P6.4`).
    pub async fn ephemeral_text_for_callback(
        &self,
        callback_query_id: impl Into<String>,
        text: impl Into<String>,
    ) -> Result<Message, A::Error>
    where
        A: Execute<SendMessage>,
    {
        ephemeral_text_for_callback(self.api, callback_query_id, text).await
    }

    /// Send an ephemeral photo visible only to `receiver_user_id` (`AC-P6.4`).
    pub async fn ephemeral_photo_to_user(
        &self,
        receiver_user_id: i64,
        photo: impl Into<FileSource>,
        caption: Option<&str>,
    ) -> Result<Message, A::Error>
    where
        A: Execute<SendPhoto>,
    {
        let mut req = SendPhoto::to_target(&self.target, photo).ephemeral_message_parameters(
            EphemeralMessageParameters::new().receiver_user_id(receiver_user_id),
        );
        if let Some(cap) = caption {
            req = req.caption(cap);
        }
        self.api.execute(req).await
    }

    /// Send an ephemeral photo reply to a callback query (`AC-P6.4`).
    pub async fn ephemeral_photo_for_callback(
        &self,
        callback_query_id: impl Into<String>,
        photo: impl Into<FileSource>,
        caption: Option<&str>,
    ) -> Result<Message, A::Error>
    where
        A: Execute<SendPhoto>,
    {
        ephemeral_photo_for_callback(self.api, callback_query_id, photo, caption).await
    }
}

/// Send an ephemeral text reply to a callback query without requiring a [`ChatTarget`] (`AC-P6.4`).
pub async fn ephemeral_text_for_callback<A>(
    api: &A,
    callback_query_id: impl Into<String>,
    text: impl Into<String>,
) -> Result<Message, A::Error>
where
    A: Execute<SendMessage>,
{
    api.execute(SendMessage::for_callback(callback_query_id, text))
        .await
}

/// Send an ephemeral photo reply to a callback query without requiring a [`ChatTarget`] (`AC-P6.4`).
pub async fn ephemeral_photo_for_callback<A>(
    api: &A,
    callback_query_id: impl Into<String>,
    photo: impl Into<FileSource>,
    caption: Option<&str>,
) -> Result<Message, A::Error>
where
    A: Execute<SendPhoto>,
{
    let mut req = SendPhoto::for_callback(callback_query_id, photo);
    if let Some(cap) = caption {
        req = req.caption(cap);
    }
    api.execute(req).await
}

/// Answer a callback query with a short toast strip (`show_alert: false`, `AC-P6.3`).
pub async fn answer_toast<A>(
    api: &A,
    callback_query_id: impl Into<String>,
    text: impl Into<String>,
) -> Result<bool, A::Error>
where
    A: Execute<AnswerCallbackQuery>,
{
    api.execute(
        AnswerCallbackQuery::new(callback_query_id)
            .text(text)
            .show_alert(false),
    )
    .await
}

/// Answer a callback query with a modal alert dialog (`show_alert: true`, `AC-P6.3`).
pub async fn answer_alert<A>(
    api: &A,
    callback_query_id: impl Into<String>,
    text: impl Into<String>,
) -> Result<bool, A::Error>
where
    A: Execute<AnswerCallbackQuery>,
{
    api.execute(
        AnswerCallbackQuery::new(callback_query_id)
            .text(text)
            .show_alert(true),
    )
    .await
}

/// Answer a callback query quietly (stops button spinner without text, `AC-P6.3`).
pub async fn answer_quietly<A>(
    api: &A,
    callback_query_id: impl Into<String>,
) -> Result<bool, A::Error>
where
    A: Execute<AnswerCallbackQuery>,
{
    api.execute(AnswerCallbackQuery::new(callback_query_id).show_alert(false))
        .await
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec::Vec;

    use relega_types::target::{
        ChatTarget, EditTarget, MessageBinding, MissingChatTarget, ReplyTarget,
    };
    use relega_types::{ChatId, RenderedText};

    use super::{
        Reply, apply_edit_markup_target, apply_edit_text_target, apply_rendered_to_edit,
        apply_rendered_to_send,
    };
    use crate::requests::{EditMessageReplyMarkup, EditMessageText, SendMessage};

    #[test]
    fn empty_rendered_entities_preserve_some_empty_list_on_send_and_edit() {
        let rendered = RenderedText::Entities {
            text: String::from("raw <text>"),
            entities: Vec::new(),
        };
        let send = apply_rendered_to_send(SendMessage::new(1, ""), &rendered);
        assert_eq!(send.parse_mode, None);
        assert_eq!(send.entities, Some(Vec::new()));

        let edit = apply_rendered_to_edit(EditMessageText::new(), &rendered);
        assert_eq!(edit.parse_mode, None);
        assert_eq!(edit.entities, Some(Vec::new()));
    }

    #[test]
    fn edit_target_application_clears_conflicting_chat_and_inline_fields() {
        let chat_target = EditTarget::ChatMessage(MessageBinding::new(ChatTarget::new(42), 7));
        let inline_target = EditTarget::inline("inline_1");

        let req = apply_edit_text_target(
            EditMessageText::new().inline_message_id("old_inline"),
            &chat_target,
        );
        assert_eq!(req.chat_id, Some(ChatId::Id(42)));
        assert_eq!(req.message_id, Some(7));
        assert_eq!(req.inline_message_id, None);

        let req = apply_edit_text_target(req, &inline_target);
        assert_eq!(req.chat_id, None);
        assert_eq!(req.message_id, None);
        assert_eq!(req.inline_message_id.as_deref(), Some("inline_1"));

        let mk = apply_edit_markup_target(
            EditMessageReplyMarkup::new().inline_message_id("old_inline"),
            &chat_target,
        );
        assert_eq!(mk.chat_id, Some(ChatId::Id(42)));
        assert_eq!(mk.message_id, Some(7));
        assert_eq!(mk.inline_message_id, None);

        let mk = apply_edit_markup_target(mk, &inline_target);
        assert_eq!(mk.chat_id, None);
        assert_eq!(mk.message_id, None);
        assert_eq!(mk.inline_message_id.as_deref(), Some("inline_1"));
    }

    #[test]
    fn try_from_reply_target_rejects_chatless_targets() {
        let dummy = ();
        let err = Reply::try_from_reply_target(&dummy, &ReplyTarget::None)
            .expect_err("chatless target must fail");
        assert_eq!(err, MissingChatTarget);
    }
}
