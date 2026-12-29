//! Unified per-turn Telegram handler context (`Ctx`), ergonomic `IntoFuture` request
//! builders, `OutgoingText` (accepting plain strings, `StyledText`, and `RenderedText`),
//! and application-level `BotError` / `BotResult` aliases.

use ::core::error::Error;
use ::core::fmt;
use ::core::future::{Future, IntoFuture};
use ::core::pin::Pin;
use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use relega_core::bot::{Change, Context, Provides};
use relega_core::format::StyledText;
use relega_core::router::FromContext;
use relega_core::scope::TurnScope;
use relega_core::update::{Initiator, UpdateView};
#[cfg(not(feature = "reqwest"))]
use relega_telegram_client::DynClient;
use relega_telegram_client::chat_action::ChatAction;
use relega_telegram_client::reply::{apply_rendered_to_edit, apply_rendered_to_send};
use relega_telegram_client::requests::{
    AnswerCallbackQuery, CopyMessage, DeleteMessage, EditMessageReplyMarkup, EditMessageText,
    MessageOrBoolean, ReplyMarkup, SendChatAction, SendDocument, SendMessage, SendPhoto,
};
use relega_telegram_client::{Execute, FileSource, Request};
use relega_telegram_types::model::{
    InlineKeyboardMarkup, LinkPreviewOptions, MaybeInaccessibleMessage, Message, MessageEntity,
    MessageId, ReplyParameters, Update,
};
use relega_telegram_types::target::{
    CallbackTarget, ChatTarget, EditTarget, MessageBinding, ReplyTarget,
};
use relega_telegram_types::update_info::UpdateEvent;
use relega_telegram_types::{ChatId, ParseMode, RenderedText};

/// Standard boxed error type for ergonomic `?` propagation across Telegram bot handlers.
///
/// Any `std::error::Error + Send + Sync + 'static` (including [`relega_telegram_client::ClientError`],
/// [`CtxError`], [`relega_core::keyboard::KeyboardError`], [`relega_core::command::CommandArgsError`],
/// `std::io::Error`, and custom `thiserror` errors) converts via `?` without `.map_err(...)`.
pub type BotError = Box<dyn Error + Send + Sync + 'static>;

/// Standard handler return type for ergonomic Relega bots (defaults session `S` to `()`).
pub type BotResult<S = ()> = Result<Change<S>, BotError>;

/// Default client type parameter for [`Ctx`] (`Telegram` when `reqwest` is enabled,
/// otherwise [`relega_telegram_client::DynClient`]).
#[cfg(feature = "reqwest")]
pub type DefaultClient = relega_telegram_reqwest::Telegram;

/// Default client type parameter for [`Ctx`] when the `reqwest` feature is disabled.
#[cfg(not(feature = "reqwest"))]
pub type DefaultClient = DynClient;

/// Errors returned by [`Ctx`] lazy request calls.
#[derive(Debug)]
#[non_exhaustive]
pub enum CtxError<E> {
    /// The incoming update does not identify a destination chat (for example an inline query).
    MissingChatTarget,
    /// The incoming update does not carry a message ID to reply to, copy, or delete.
    MissingMessage,
    /// The incoming update has neither an editable chat message nor an `inline_message_id`.
    MissingEditTarget,
    /// The incoming update is not a `callback_query`.
    MissingCallbackQuery,
    /// Underlying Bot API client error.
    Api(E),
}

impl<E: fmt::Display> fmt::Display for CtxError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingChatTarget => f.write_str("incoming update does not carry a target chat"),
            Self::MissingMessage => f.write_str("incoming update does not carry a message id"),
            Self::MissingEditTarget => {
                f.write_str("incoming update has no editable message or inline_message_id")
            }
            Self::MissingCallbackQuery => f.write_str("incoming update is not a callback query"),
            Self::Api(err) => fmt::Display::fmt(err, f),
        }
    }
}

impl<E: Error + 'static> Error for CtxError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Api(err) => Some(err),
            Self::MissingChatTarget
            | Self::MissingMessage
            | Self::MissingEditTarget
            | Self::MissingCallbackQuery => None,
        }
    }
}

/// Text payload accepted by [`Ctx`] send, reply, edit, and caption methods.
///
/// - Plain strings (`&str`, `String`, `Cow<str>`) leave `parse_mode` and `entities` unset so
///   client-wide [`relega_telegram_client::middleware::ClientDefaults`] still applies.
/// - [`StyledText`] (including `text![...]`) renders as escape-free UTF-16 `entities` so user
///   text containing `<`, `&`, or `*` is never corrupted by a default parse mode.
/// - [`RenderedText`] preserves whichever representation (`ParseMode` or `Entities`) was chosen.
#[derive(Clone, Debug, PartialEq)]
pub enum OutgoingText {
    /// Unformatted string inheriting any client-wide default `parse_mode`.
    Plain(String),
    /// Pre-rendered text with mutually exclusive `parse_mode` or UTF-16 `entities`.
    Rendered(RenderedText),
}

impl OutgoingText {
    fn apply_to_send(self, mut req: SendMessage) -> SendMessage {
        match self {
            Self::Plain(text) => {
                req.text = text;
                req
            }
            Self::Rendered(rendered) => apply_rendered_to_send(req, &rendered),
        }
    }

    fn apply_to_edit(self, mut req: EditMessageText) -> EditMessageText {
        match self {
            Self::Plain(text) => {
                req.text = Some(text);
                req
            }
            Self::Rendered(rendered) => apply_rendered_to_edit(req, &rendered),
        }
    }

    fn apply_to_caption(
        self,
        caption: &mut Option<String>,
        parse_mode: &mut Option<String>,
        entities: &mut Option<Vec<MessageEntity>>,
    ) {
        match self {
            Self::Plain(text) => {
                *caption = Some(text);
            }
            Self::Rendered(RenderedText::ParseMode {
                text,
                parse_mode: mode,
            }) => {
                *caption = Some(text);
                *parse_mode = Some(String::from(mode.as_str()));
                *entities = None;
            }
            Self::Rendered(RenderedText::Entities {
                text,
                entities: spans,
            }) => {
                *caption = Some(text);
                *parse_mode = None;
                *entities = Some(spans);
            }
        }
    }
}

impl From<&str> for OutgoingText {
    fn from(value: &str) -> Self {
        Self::Plain(String::from(value))
    }
}

impl From<String> for OutgoingText {
    fn from(value: String) -> Self {
        Self::Plain(value)
    }
}

impl From<&String> for OutgoingText {
    fn from(value: &String) -> Self {
        Self::Plain(value.clone())
    }
}

impl From<Cow<'_, str>> for OutgoingText {
    fn from(value: Cow<'_, str>) -> Self {
        Self::Plain(value.into_owned())
    }
}

impl From<StyledText> for OutgoingText {
    fn from(value: StyledText) -> Self {
        Self::Rendered(value.to_rendered_entities())
    }
}

impl From<&StyledText> for OutgoingText {
    fn from(value: &StyledText) -> Self {
        Self::Rendered(value.to_rendered_entities())
    }
}

impl From<RenderedText> for OutgoingText {
    fn from(value: RenderedText) -> Self {
        Self::Rendered(value)
    }
}

impl From<&RenderedText> for OutgoingText {
    fn from(value: &RenderedText) -> Self {
        Self::Rendered(value.clone())
    }
}

/// Unified per-turn Telegram handler context extracted from `Deps: Provides<A>`.
///
/// Combines the Bot API client `A`, normalized [`ReplyTarget`] (preserving forum topics and
/// business connections), [`CallbackTarget`] (for chat and inline edits), incoming `message_id`,
/// and [`TurnScope`] into lazy `IntoFuture` reply/edit/callback helpers.
///
/// ```rust,ignore
/// use relega::telegram::prelude::*;
///
/// async fn greet(Text(name): Text, ctx: Ctx) -> BotResult {
///     ctx.answer(text!["Hello, ", bold(name), "!"]).await?;
///     Ok(Change::Handled)
/// }
/// ```
#[derive(Clone, Debug)]
pub struct Ctx<A = DefaultClient> {
    api: A,
    reply_target: ReplyTarget,
    message_id: Option<i64>,
    callback: Option<CallbackTarget>,
    sender_id: Option<i64>,
    scope: TurnScope,
}

fn incoming_message_id(update: &Update) -> Option<i64> {
    let view = UpdateView::parse(update).ok()?;
    match view.event() {
        UpdateEvent::Message(msg)
        | UpdateEvent::EditedMessage(msg)
        | UpdateEvent::ChannelPost(msg)
        | UpdateEvent::EditedChannelPost(msg)
        | UpdateEvent::BusinessMessage(msg)
        | UpdateEvent::EditedBusinessMessage(msg)
        | UpdateEvent::GuestMessage(msg) => Some(msg.message_id),
        UpdateEvent::CallbackQuery(query) => match query.message.as_deref() {
            Some(MaybeInaccessibleMessage::Message(msg)) => Some(msg.message_id),
            Some(MaybeInaccessibleMessage::Inaccessible(msg)) => Some(msg.message_id),
            _ => None,
        },
        _ => None,
    }
}

impl<S, D, A> FromContext<S, D, Update> for Ctx<A>
where
    D: Provides<A>,
    A: Clone + Send,
{
    fn from_context(ctx: &Context<'_, S, D, Update>, update: &Update) -> Self {
        let view = UpdateView::parse(update).ok();
        let reply_target = view
            .as_ref()
            .map_or(ReplyTarget::None, UpdateView::reply_target);
        let sender_id = view.as_ref().and_then(|v| match v.initiator() {
            Some(Initiator::User(id) | Initiator::Chat(id)) => Some(id),
            None => None,
        });
        let callback = update
            .callback_query
            .as_deref()
            .map(CallbackTarget::from_query);
        Self {
            api: ctx.deps.provide().clone(),
            reply_target,
            message_id: incoming_message_id(update),
            callback,
            sender_id,
            scope: ctx.scope(),
        }
    }
}

impl<A> Ctx<A> {
    /// Borrow the underlying Bot API client.
    #[must_use]
    pub const fn api(&self) -> &A {
        &self.api
    }

    /// Borrow the normalized [`ReplyTarget`] for this update.
    #[must_use]
    pub const fn reply_target(&self) -> &ReplyTarget {
        &self.reply_target
    }

    /// Borrow the normalized destination [`ChatTarget`], if this update has a chat.
    #[must_use]
    pub const fn target(&self) -> Option<&ChatTarget> {
        self.reply_target.chat()
    }

    /// Borrow the destination [`ChatId`], if this update has a chat.
    #[must_use]
    pub const fn chat_id(&self) -> Option<&ChatId> {
        match self.reply_target.chat() {
            Some(target) => Some(&target.chat_id),
            None => None,
        }
    }

    /// Incoming message identifier (or callback message identifier), if available.
    #[must_use]
    pub const fn message_id(&self) -> Option<i64> {
        self.message_id
    }

    /// Callback query identifier when handling a `callback_query`.
    #[must_use]
    pub fn callback_id(&self) -> Option<&str> {
        self.callback
            .as_ref()
            .map(|cb| cb.callback_query_id.as_str())
    }

    /// Initiating user or sender-chat ID, if present.
    #[must_use]
    pub const fn sender_id(&self) -> Option<i64> {
        self.sender_id
    }

    /// Borrow this turn's [`TurnScope`].
    #[must_use]
    pub const fn scope(&self) -> &TurnScope {
        &self.scope
    }

    fn resolve_edit_target(&self) -> Option<EditTarget> {
        if let Some(target) = self.callback.as_ref().and_then(CallbackTarget::edit) {
            return Some(target.clone());
        }
        let chat = self.reply_target.chat()?.clone();
        let message_id = self.message_id?;
        Some(EditTarget::ChatMessage(MessageBinding::new(
            chat, message_id,
        )))
    }
}

impl<A: Clone> Ctx<A> {
    /// Build a lazy `sendMessage` request addressed to this turn's chat/topic/business context.
    ///
    /// Accepts plain strings (`&str`, `String`), [`StyledText`] (`text![...]`), or [`RenderedText`].
    #[must_use = "futures do nothing unless awaited"]
    pub fn answer(&self, text: impl Into<OutgoingText>) -> SendCall<A> {
        let request = self.reply_target.chat().map(|target| {
            let req = SendMessage::to_target(target, String::new());
            text.into().apply_to_send(req)
        });
        SendCall {
            api: self.api.clone(),
            request,
        }
    }

    /// Build a lazy `sendMessage` replying directly to the incoming message (`reply_parameters`).
    ///
    /// Degrades to a normal message send when no incoming `message_id` is available.
    #[must_use = "futures do nothing unless awaited"]
    pub fn reply(&self, text: impl Into<OutgoingText>) -> SendCall<A> {
        let mut call = self.answer(text);
        if let Some(mid) = self.message_id {
            call = call.reply_to(mid);
        }
        call
    }

    /// Build a lazy `editMessageText` targeting either a callback's message / `inline_message_id`
    /// or the incoming chat message.
    ///
    /// Accepts plain strings, [`StyledText`] (`text![...]`), or [`RenderedText`].
    #[must_use = "futures do nothing unless awaited"]
    pub fn edit_text(&self, text: impl Into<OutgoingText>) -> EditTextCall<A> {
        let request = self.resolve_edit_target().map(|target| {
            let req = EditMessageText::for_target(&target, String::new());
            text.into().apply_to_edit(req)
        });
        EditTextCall {
            api: self.api.clone(),
            request,
        }
    }

    /// Build a lazy `editMessageReplyMarkup` replacing or clearing the inline keyboard.
    #[must_use = "futures do nothing unless awaited"]
    pub fn edit_markup(&self, markup: Option<InlineKeyboardMarkup>) -> EditMarkupCall<A> {
        let request = self.resolve_edit_target().map(|target| {
            let mut req = EditMessageReplyMarkup::for_target(&target);
            if let Some(kb) = markup {
                req = req.reply_markup(kb);
            }
            req
        });
        EditMarkupCall {
            api: self.api.clone(),
            request,
        }
    }

    /// Build a lazy `deleteMessage` deleting the incoming message (or callback's message).
    #[must_use = "futures do nothing unless awaited"]
    pub fn delete(&self) -> DeleteCall<A> {
        let request = match (self.reply_target.chat(), self.message_id) {
            (Some(target), Some(mid)) => Some(DeleteMessage::new(target.chat_id.clone(), mid)),
            _ => None,
        };
        DeleteCall {
            api: self.api.clone(),
            request,
        }
    }

    /// Build a lazy `copyMessage` copying the incoming message to `destination_chat`.
    #[must_use = "futures do nothing unless awaited"]
    pub fn copy_to(&self, destination_chat: impl Into<ChatId>) -> CopyCall<A> {
        let request = match (self.reply_target.chat(), self.message_id) {
            (Some(target), Some(mid)) => Some(CopyMessage::new(
                destination_chat.into(),
                target.chat_id.clone(),
                mid,
            )),
            _ => None,
        };
        CopyCall {
            api: self.api.clone(),
            request,
        }
    }

    /// Build a lazy `copyMessage` echoing the incoming message back into its own chat/topic.
    #[must_use = "futures do nothing unless awaited"]
    pub fn copy_here(&self) -> CopyCall<A> {
        let request = match (self.reply_target.chat(), self.message_id) {
            (Some(target), Some(mid)) => {
                let mut req = CopyMessage::new(target.chat_id.clone(), target.chat_id.clone(), mid);
                req.message_thread_id = target.message_thread_id;
                req.direct_messages_topic_id = target.direct_messages_topic_id;
                Some(req)
            }
            _ => None,
        };
        CopyCall {
            api: self.api.clone(),
            request,
        }
    }

    /// Build a lazy `sendPhoto` addressed to this turn's chat/topic/business context.
    #[must_use = "futures do nothing unless awaited"]
    pub fn answer_photo(&self, photo: impl Into<FileSource>) -> PhotoCall<A> {
        let request = self
            .reply_target
            .chat()
            .map(|target| SendPhoto::to_target(target, photo));
        PhotoCall {
            api: self.api.clone(),
            request,
        }
    }

    /// Build a lazy `sendPhoto` replying to the incoming message.
    #[must_use = "futures do nothing unless awaited"]
    pub fn reply_photo(&self, photo: impl Into<FileSource>) -> PhotoCall<A> {
        let mut call = self.answer_photo(photo);
        if let Some(mid) = self.message_id {
            call = call.reply_to(mid);
        }
        call
    }

    /// Build a lazy `sendDocument` addressed to this turn's chat/topic/business context.
    #[must_use = "futures do nothing unless awaited"]
    pub fn answer_document(&self, document: impl Into<FileSource>) -> DocumentCall<A> {
        let request = self.reply_target.chat().map(|target| {
            let mut req = SendDocument::new(target.chat_id.clone(), document);
            req.message_thread_id = target.message_thread_id;
            req.direct_messages_topic_id = target.direct_messages_topic_id;
            req.business_connection_id
                .clone_from(&target.business_connection_id);
            req
        });
        DocumentCall {
            api: self.api.clone(),
            request,
        }
    }

    /// Build a lazy `sendDocument` replying to the incoming message.
    #[must_use = "futures do nothing unless awaited"]
    pub fn reply_document(&self, document: impl Into<FileSource>) -> DocumentCall<A> {
        let mut call = self.answer_document(document);
        if let Some(mid) = self.message_id {
            call = call.reply_to(mid);
        }
        call
    }

    /// Build a lazy `answerCallbackQuery` coordinated with [`TurnScope`] so automatic
    /// callback-answer middleware never duplicates explicit answers.
    #[must_use = "futures do nothing unless awaited"]
    pub fn answer_callback(&self) -> CallbackAnswerCall<A> {
        let request = self
            .callback
            .as_ref()
            .map(|cb| AnswerCallbackQuery::new(cb.callback_query_id.clone()));
        CallbackAnswerCall {
            api: self.api.clone(),
            scope: self.scope.clone(),
            request,
        }
    }

    /// Build a lazy toast `answerCallbackQuery` (`show_alert = false`).
    #[must_use = "futures do nothing unless awaited"]
    pub fn answer_toast(&self, text: impl Into<String>) -> CallbackAnswerCall<A> {
        self.answer_callback().text(text).show_alert(false)
    }

    /// Build a lazy modal alert `answerCallbackQuery` (`show_alert = true`).
    #[must_use = "futures do nothing unless awaited"]
    pub fn answer_alert(&self, text: impl Into<String>) -> CallbackAnswerCall<A> {
        self.answer_callback().text(text).alert()
    }

    /// Build a lazy `sendChatAction` targeting this turn's chat/topic/business context.
    #[must_use = "futures do nothing unless awaited"]
    pub fn send_chat_action(&self, action: ChatAction) -> ChatActionCall<A> {
        let request = self
            .reply_target
            .chat()
            .map(|target| action.request_for(target));
        ChatActionCall {
            api: self.api.clone(),
            request,
        }
    }

    /// Wrap any typed Bot API [`Request`] as a lazy `IntoFuture` call on this turn's client.
    #[must_use = "futures do nothing unless awaited"]
    pub fn execute<R: Request>(&self, request: R) -> RequestCall<A, R> {
        RequestCall {
            api: self.api.clone(),
            request,
        }
    }
}

// ---------------------------------------------------------------------------
// Lazy `IntoFuture` call builders
// ---------------------------------------------------------------------------

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// Lazy `IntoFuture` builder for `sendMessage` returned by [`Ctx::answer`] / [`Ctx::reply`].
#[must_use = "futures do nothing unless awaited"]
pub struct SendCall<A> {
    api: A,
    request: Option<SendMessage>,
}

impl<A> SendCall<A> {
    /// Attach an [`InlineKeyboardMarkup`] (or [`relega_core::keyboard::InlineKeyboard`]).
    pub fn keyboard(mut self, keyboard: impl Into<InlineKeyboardMarkup>) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.keyboard(keyboard.into()));
        }
        self
    }

    /// Attach any [`ReplyMarkup`] (inline, reply, remove, or force-reply).
    pub fn reply_markup(mut self, markup: impl Into<ReplyMarkup>) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.reply_markup(markup.into()));
        }
        self
    }

    /// Override `parse_mode` on the underlying `sendMessage` request.
    pub fn parse_mode(mut self, mode: ParseMode) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.parse_mode(mode.as_str()));
        }
        self
    }

    /// Deliver the message silently (`disable_notification`).
    pub fn disable_notification(mut self, disabled: bool) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.disable_notification(disabled));
        }
        self
    }

    /// Protect message contents from forwarding and saving (`protect_content`).
    pub fn protect_content(mut self, protected: bool) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.protect_content(protected));
        }
        self
    }

    /// Configure link preview behavior (`link_preview_options`).
    pub fn link_preview_options(mut self, options: LinkPreviewOptions) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.link_preview_options(options));
        }
        self
    }

    /// Opt into Telegram's paid broadcast tier (`allow_paid_broadcast`).
    pub fn allow_paid_broadcast(mut self, allowed: bool) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.allow_paid_broadcast(allowed));
        }
        self
    }

    /// Attach `reply_parameters` pointing to `message_id`.
    pub fn reply_to(mut self, message_id: i64) -> Self {
        if let Some(req) = self.request.take() {
            self.request =
                Some(req.reply_parameters(ReplyParameters::new().message_id(message_id)));
        }
        self
    }

    /// Mutate or replace any field on the underlying [`SendMessage`] request before awaiting.
    pub fn with_request(mut self, map: impl FnOnce(SendMessage) -> SendMessage) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(map(req));
        }
        self
    }
}

impl<A> IntoFuture for SendCall<A>
where
    A: Execute<SendMessage> + Send + 'static,
    A::Error: Send + 'static,
{
    type Output = Result<Message, CtxError<A::Error>>;
    type IntoFuture = BoxFuture<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let Some(req) = self.request else {
                return Err(CtxError::MissingChatTarget);
            };
            self.api.execute(req).await.map_err(CtxError::Api)
        })
    }
}

/// Lazy `IntoFuture` builder for `editMessageText` returned by [`Ctx::edit_text`].
#[must_use = "futures do nothing unless awaited"]
pub struct EditTextCall<A> {
    api: A,
    request: Option<EditMessageText>,
}

impl<A> EditTextCall<A> {
    /// Attach an [`InlineKeyboardMarkup`] (or [`relega_core::keyboard::InlineKeyboard`]).
    pub fn keyboard(mut self, keyboard: impl Into<InlineKeyboardMarkup>) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.reply_markup(keyboard.into()));
        }
        self
    }

    /// Attach an [`InlineKeyboardMarkup`] (alias for [`Self::keyboard`]).
    pub fn reply_markup(self, markup: impl Into<InlineKeyboardMarkup>) -> Self {
        self.keyboard(markup)
    }

    /// Override `parse_mode` on the underlying `editMessageText` request.
    pub fn parse_mode(mut self, mode: ParseMode) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.parse_mode(mode.as_str()));
        }
        self
    }

    /// Configure link preview behavior (`link_preview_options`).
    pub fn link_preview_options(mut self, options: LinkPreviewOptions) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.link_preview_options(options));
        }
        self
    }

    /// Mutate any field on the underlying [`EditMessageText`] request before awaiting.
    pub fn with_request(mut self, map: impl FnOnce(EditMessageText) -> EditMessageText) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(map(req));
        }
        self
    }
}

impl<A> IntoFuture for EditTextCall<A>
where
    A: Execute<EditMessageText> + Send + 'static,
    A::Error: Send + 'static,
{
    type Output = Result<MessageOrBoolean, CtxError<A::Error>>;
    type IntoFuture = BoxFuture<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let Some(req) = self.request else {
                return Err(CtxError::MissingEditTarget);
            };
            self.api.execute(req).await.map_err(CtxError::Api)
        })
    }
}

/// Lazy `IntoFuture` builder for `editMessageReplyMarkup` returned by [`Ctx::edit_markup`].
#[must_use = "futures do nothing unless awaited"]
pub struct EditMarkupCall<A> {
    api: A,
    request: Option<EditMessageReplyMarkup>,
}

impl<A> IntoFuture for EditMarkupCall<A>
where
    A: Execute<EditMessageReplyMarkup> + Send + 'static,
    A::Error: Send + 'static,
{
    type Output = Result<MessageOrBoolean, CtxError<A::Error>>;
    type IntoFuture = BoxFuture<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let Some(req) = self.request else {
                return Err(CtxError::MissingEditTarget);
            };
            self.api.execute(req).await.map_err(CtxError::Api)
        })
    }
}

/// Lazy `IntoFuture` builder for `deleteMessage` returned by [`Ctx::delete`].
#[must_use = "futures do nothing unless awaited"]
pub struct DeleteCall<A> {
    api: A,
    request: Option<DeleteMessage>,
}

impl<A> IntoFuture for DeleteCall<A>
where
    A: Execute<DeleteMessage> + Send + 'static,
    A::Error: Send + 'static,
{
    type Output = Result<bool, CtxError<A::Error>>;
    type IntoFuture = BoxFuture<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let Some(req) = self.request else {
                return Err(CtxError::MissingMessage);
            };
            self.api.execute(req).await.map_err(CtxError::Api)
        })
    }
}

/// Lazy `IntoFuture` builder for `copyMessage` returned by [`Ctx::copy_to`] / [`Ctx::copy_here`].
#[must_use = "futures do nothing unless awaited"]
pub struct CopyCall<A> {
    api: A,
    request: Option<CopyMessage>,
}

impl<A> CopyCall<A> {
    /// Attach a [`ReplyMarkup`] to the copied message.
    pub fn reply_markup(mut self, markup: impl Into<ReplyMarkup>) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.reply_markup(markup.into()));
        }
        self
    }

    /// Mutate any field on the underlying [`CopyMessage`] request before awaiting.
    pub fn with_request(mut self, map: impl FnOnce(CopyMessage) -> CopyMessage) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(map(req));
        }
        self
    }
}

impl<A> IntoFuture for CopyCall<A>
where
    A: Execute<CopyMessage> + Send + 'static,
    A::Error: Send + 'static,
{
    type Output = Result<MessageId, CtxError<A::Error>>;
    type IntoFuture = BoxFuture<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let Some(req) = self.request else {
                return Err(CtxError::MissingMessage);
            };
            self.api.execute(req).await.map_err(CtxError::Api)
        })
    }
}

/// Lazy `IntoFuture` builder for `sendPhoto` returned by [`Ctx::answer_photo`] / [`Ctx::reply_photo`].
#[must_use = "futures do nothing unless awaited"]
pub struct PhotoCall<A> {
    api: A,
    request: Option<SendPhoto>,
}

impl<A> PhotoCall<A> {
    /// Set the photo caption (accepts plain strings, [`StyledText`], or [`RenderedText`]).
    pub fn caption(mut self, text: impl Into<OutgoingText>) -> Self {
        if let Some(mut req) = self.request.take() {
            text.into().apply_to_caption(
                &mut req.caption,
                &mut req.parse_mode,
                &mut req.caption_entities,
            );
            self.request = Some(req);
        }
        self
    }

    /// Attach an [`InlineKeyboardMarkup`].
    pub fn keyboard(mut self, keyboard: impl Into<InlineKeyboardMarkup>) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.reply_markup(ReplyMarkup::from(keyboard.into())));
        }
        self
    }

    /// Attach any [`ReplyMarkup`].
    pub fn reply_markup(mut self, markup: impl Into<ReplyMarkup>) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.reply_markup(markup.into()));
        }
        self
    }

    /// Attach `reply_parameters` pointing to `message_id`.
    pub fn reply_to(mut self, message_id: i64) -> Self {
        if let Some(req) = self.request.take() {
            self.request =
                Some(req.reply_parameters(ReplyParameters::new().message_id(message_id)));
        }
        self
    }

    /// Deliver silently (`disable_notification`).
    pub fn disable_notification(mut self, disabled: bool) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.disable_notification(disabled));
        }
        self
    }

    /// Mutate any field on the underlying [`SendPhoto`] request before awaiting.
    pub fn with_request(mut self, map: impl FnOnce(SendPhoto) -> SendPhoto) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(map(req));
        }
        self
    }
}

impl<A> IntoFuture for PhotoCall<A>
where
    A: Execute<SendPhoto> + Send + 'static,
    A::Error: Send + 'static,
{
    type Output = Result<Message, CtxError<A::Error>>;
    type IntoFuture = BoxFuture<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let Some(req) = self.request else {
                return Err(CtxError::MissingChatTarget);
            };
            self.api.execute(req).await.map_err(CtxError::Api)
        })
    }
}

/// Lazy `IntoFuture` builder for `sendDocument` returned by [`Ctx::answer_document`] / [`Ctx::reply_document`].
#[must_use = "futures do nothing unless awaited"]
pub struct DocumentCall<A> {
    api: A,
    request: Option<SendDocument>,
}

impl<A> DocumentCall<A> {
    /// Set the document caption (accepts plain strings, [`StyledText`], or [`RenderedText`]).
    pub fn caption(mut self, text: impl Into<OutgoingText>) -> Self {
        if let Some(mut req) = self.request.take() {
            text.into().apply_to_caption(
                &mut req.caption,
                &mut req.parse_mode,
                &mut req.caption_entities,
            );
            self.request = Some(req);
        }
        self
    }

    /// Attach an [`InlineKeyboardMarkup`].
    pub fn keyboard(mut self, keyboard: impl Into<InlineKeyboardMarkup>) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.reply_markup(ReplyMarkup::from(keyboard.into())));
        }
        self
    }

    /// Attach any [`ReplyMarkup`].
    pub fn reply_markup(mut self, markup: impl Into<ReplyMarkup>) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.reply_markup(markup.into()));
        }
        self
    }

    /// Attach `reply_parameters` pointing to `message_id`.
    pub fn reply_to(mut self, message_id: i64) -> Self {
        if let Some(req) = self.request.take() {
            self.request =
                Some(req.reply_parameters(ReplyParameters::new().message_id(message_id)));
        }
        self
    }

    /// Mutate any field on the underlying [`SendDocument`] request before awaiting.
    pub fn with_request(mut self, map: impl FnOnce(SendDocument) -> SendDocument) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(map(req));
        }
        self
    }
}

impl<A> IntoFuture for DocumentCall<A>
where
    A: Execute<SendDocument> + Send + 'static,
    A::Error: Send + 'static,
{
    type Output = Result<Message, CtxError<A::Error>>;
    type IntoFuture = BoxFuture<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let Some(req) = self.request else {
                return Err(CtxError::MissingChatTarget);
            };
            self.api.execute(req).await.map_err(CtxError::Api)
        })
    }
}

/// Lazy `IntoFuture` builder for `answerCallbackQuery` coordinated with [`TurnScope`].
#[must_use = "futures do nothing unless awaited"]
pub struct CallbackAnswerCall<A> {
    api: A,
    scope: TurnScope,
    request: Option<AnswerCallbackQuery>,
}

impl<A> CallbackAnswerCall<A> {
    /// Set notification text shown to the user.
    pub fn text(mut self, text: impl Into<String>) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.text(text));
        }
        self
    }

    /// Display the notification as a modal alert dialog (`show_alert = true`).
    pub fn alert(self) -> Self {
        self.show_alert(true)
    }

    /// Explicitly configure `show_alert`.
    pub fn show_alert(mut self, show: bool) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.show_alert(show));
        }
        self
    }

    /// Set the URL opened by the user's client.
    pub fn url(mut self, url: impl Into<String>) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.url(url));
        }
        self
    }

    /// Set Telegram's client-side `cache_time` in seconds.
    pub fn cache_time(mut self, seconds: i64) -> Self {
        if let Some(req) = self.request.take() {
            self.request = Some(req.cache_time(seconds));
        }
        self
    }
}

impl<A> IntoFuture for CallbackAnswerCall<A>
where
    A: Execute<AnswerCallbackQuery> + Send + 'static,
    A::Error: Send + 'static,
{
    type Output = Result<bool, CtxError<A::Error>>;
    type IntoFuture = BoxFuture<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let Some(req) = self.request else {
                return Err(CtxError::MissingCallbackQuery);
            };
            let Some(claim) = self
                .scope
                .try_claim_callback_answer_guard(&req.callback_query_id)
            else {
                return Ok(false);
            };
            let ok = self.api.execute(req).await.map_err(CtxError::Api)?;
            if ok {
                claim.commit();
            }
            Ok(ok)
        })
    }
}

/// Lazy `IntoFuture` builder for `sendChatAction` returned by [`Ctx::send_chat_action`].
#[must_use = "futures do nothing unless awaited"]
pub struct ChatActionCall<A> {
    api: A,
    request: Option<SendChatAction>,
}

impl<A> IntoFuture for ChatActionCall<A>
where
    A: Execute<SendChatAction> + Send + 'static,
    A::Error: Send + 'static,
{
    type Output = Result<bool, CtxError<A::Error>>;
    type IntoFuture = BoxFuture<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let Some(req) = self.request else {
                return Err(CtxError::MissingChatTarget);
            };
            self.api.execute(req).await.map_err(CtxError::Api)
        })
    }
}

/// Lazy `IntoFuture` wrapper around any typed Bot API [`Request`] returned by [`Ctx::execute`].
#[must_use = "futures do nothing unless awaited"]
pub struct RequestCall<A, R> {
    api: A,
    request: R,
}

impl<A, R> IntoFuture for RequestCall<A, R>
where
    A: Execute<R> + Send + 'static,
    R: Request + 'static,
    A::Error: Send + 'static,
{
    type Output = Result<R::Output, A::Error>;
    type IntoFuture = BoxFuture<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move { self.api.execute(self.request).await })
    }
}
