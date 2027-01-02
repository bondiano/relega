//! Live Telegram Bot API Long Polling & Webhook runners for [`OmniRuntime`].
//!
//! Features:
//! - Automatic localized `setMyCommands` synchronization (`OmniCommandSpec` + optional `relega-i18n`)
//! - Automatic `answerCallbackQuery` (with toast/alert text for [`OmniReply::Notice`])
//! - Edit-in-place for interactive [`OmniScreen`](crate::OmniScreen) updates on inline button clicks
//! - Coalesced durable [`OmniReply::Stream`] delivery via Bot API `sendMessageDraft` with
//!   pre-mailbox [`DraftRegistry`] cancellation on `stopped_message_generation`
//! - Cross-channel [`OmniReply::Attachment`] uploads backed by [`FileIdCache`] (with automatic
//!   stale-`file_id` invalidation and re-upload)
//! - Proactive [`TelegramPushSink`] implementing [`OmniPushSink`] for [`OmniRuntime::push`]
//! - Opt-in Axum 0.8 webhook router (`feature = "telegram-webhook"`) with constant-time
//!   `X-Telegram-Bot-Api-Secret-Token` validation (zero-byte `401` before reading body) and
//!   streaming `413 Payload Too Large` protection

use std::fmt::Display;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "telegram-webhook")]
use axum::Router;
#[cfg(feature = "telegram-webhook")]
use axum::body::Body;
#[cfg(feature = "telegram-webhook")]
use axum::extract::Request;
#[cfg(feature = "telegram-webhook")]
use axum::response::Response;
#[cfg(feature = "telegram-webhook")]
use axum::routing::{get, post};
#[cfg(feature = "telegram-webhook")]
use http::StatusCode;
#[cfg(feature = "telegram-webhook")]
use http_body_util::{BodyExt as _, Limited};
use relega_storage::{FileIdCache, KeyValueStore};
use relega_telegram_client::requests::{
    AnswerCallbackQuery, EditMessageText, GetUpdates, ReplyMarkup, SendAudio, SendDocument,
    SendMessage, SendMessageDraft, SendPhoto, SendVideo, SendVoice, SetMyCommands,
};
use relega_telegram_client::stream::DraftTarget;
use relega_telegram_client::{Client, ClientError, Execute, FileSource, InputFile, Transport};
use relega_telegram_reqwest::{TransportError as ReqwestError, telegram as reqwest_telegram};
use relega_telegram_types::model::{LinkPreviewOptions, Message, ReplyParameters, Update};
use relega_tokio::DraftRegistry;
#[cfg(feature = "telegram-webhook")]
use subtle::ConstantTimeEq as _;
use thiserror::Error;
use tokio::pin;
use tokio::select;
use tokio::time::sleep;
use tracing::{info, warn};

use crate::channel::{ChannelPeer, OmniChannel};
use crate::event::OmniCommandSpec;
use crate::i18n::OmniI18n;
use crate::runtime::{
    OmniActor, OmniFuture, OmniPushSink, OmniReply, OmniRuntime, OmniTurnResult,
    PushDeliveryStatus, telegram_callback_info, telegram_event_from_update,
};
use crate::stream::OmniStreamSpec;
use crate::ui::{
    OmniAttachment, OmniAttachmentKind, OmniMediaSource, OmniRichText, TelegramOptions,
};

/// Default Telegram bot identifier namespace used for [`FileIdCache`] keys when unspecified.
pub const DEFAULT_TELEGRAM_BOT_KEY: &str = "default";

/// Configuration for [`run_telegram_polling`].
#[derive(Clone, Debug)]
pub struct TelegramRunnerConfig {
    /// Telegram Bot API token (`TELEGRAM_BOT_TOKEN`).
    pub token: String,
    /// Stable bot namespace used for [`FileIdCache`] keys (never store raw tokens here).
    pub bot_key: String,
    /// Commands registered via `setMyCommands` at startup.
    pub commands: Vec<OmniCommandSpec>,
    /// Long-polling timeout in seconds (default: `25`).
    pub poll_timeout_secs: i64,
    /// Drop stale pending updates on startup (default: `false`).
    pub drop_pending_updates: bool,
    /// Shared [`DraftRegistry`] for out-of-band `stopped_message_generation` cancellation.
    pub drafts: DraftRegistry,
}

impl TelegramRunnerConfig {
    /// Construct a config with sensible polling defaults.
    #[must_use]
    pub fn new(token: impl Into<String>, commands: Vec<OmniCommandSpec>) -> Self {
        Self {
            token: token.into(),
            bot_key: String::from(DEFAULT_TELEGRAM_BOT_KEY),
            commands,
            poll_timeout_secs: 25,
            drop_pending_updates: false,
            drafts: DraftRegistry::new(),
        }
    }

    /// Set a stable bot namespace key for [`FileIdCache`] partitioning.
    #[must_use]
    pub fn with_bot_key(mut self, bot_key: impl Into<String>) -> Self {
        self.bot_key = bot_key.into();
        self
    }

    /// Set the `getUpdates` long-polling timeout in seconds.
    #[must_use]
    pub const fn with_poll_timeout(mut self, secs: i64) -> Self {
        self.poll_timeout_secs = secs;
        self
    }

    /// Drop pending updates accumulated before startup.
    #[must_use]
    pub const fn drop_pending_updates(mut self, drop: bool) -> Self {
        self.drop_pending_updates = drop;
        self
    }

    /// Supply a shared [`DraftRegistry`] for `stopped_message_generation` cancellation.
    #[must_use]
    pub fn with_draft_registry(mut self, drafts: DraftRegistry) -> Self {
        self.drafts = drafts;
        self
    }
}

/// Errors produced by [`run_telegram_polling`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum TelegramRunnerError {
    /// Failed to build the Telegram HTTP transport client.
    #[error("failed to initialize Telegram HTTP client: {0}")]
    Transport(#[from] ReqwestError),
}

/// Options governing Telegram reply delivery (draft streaming, file caching, bot namespace).
#[derive(Clone)]
pub struct TelegramDeliveryContext<S: KeyValueStore + Clone> {
    /// Stable bot namespace key used for [`FileIdCache`] partitioning.
    pub bot_key: String,
    /// Shared [`DraftRegistry`] coordinating `sendMessageDraft` cancellation.
    pub drafts: DraftRegistry,
    /// Optional [`FileIdCache`] enabling transparent `file_id` reuse and stale-ID retry.
    pub file_cache: Option<FileIdCache<S>>,
}

impl<S: KeyValueStore + Clone> TelegramDeliveryContext<S> {
    /// Construct a delivery context with default bot key and no file cache.
    #[must_use]
    pub fn new(drafts: DraftRegistry) -> Self {
        Self {
            bot_key: String::from(DEFAULT_TELEGRAM_BOT_KEY),
            drafts,
            file_cache: None,
        }
    }

    /// Override the bot namespace key used in [`FileIdCache`] keys.
    #[must_use]
    pub fn with_bot_key(mut self, bot_key: impl Into<String>) -> Self {
        self.bot_key = bot_key.into();
        self
    }

    /// Attach a [`FileIdCache`] for media uploads.
    #[must_use]
    pub fn with_file_cache(mut self, cache: Option<FileIdCache<S>>) -> Self {
        self.file_cache = cache;
        self
    }
}

/// Synchronize [`OmniCommandSpec`] entries with Telegram's `setMyCommands` (default plus every
/// locale present in `i18n` when `feature = "i18n"` is enabled).
pub async fn sync_telegram_commands<T: Transport>(
    client: &Client<T>,
    commands: &[OmniCommandSpec],
    i18n: &OmniI18n,
) -> Result<(), ClientError<T::Error>> {
    if commands.is_empty() {
        return Ok(());
    }
    let default_cmds = commands
        .iter()
        .map(|spec| spec.to_telegram_bot_command())
        .collect();
    let _ = client.execute(SetMyCommands::new(default_cmds)).await?;

    #[cfg(feature = "i18n")]
    if let Some(catalog) = i18n.catalog() {
        for locale in catalog.locales() {
            let localized = commands
                .iter()
                .map(|spec| spec.to_telegram_bot_command_localized(locale, catalog))
                .collect();
            let _ = client
                .execute(SetMyCommands::new(localized).language_code(locale))
                .await?;
        }
    }
    #[cfg(not(feature = "i18n"))]
    let _ = i18n;

    Ok(())
}

/// Deliver all [`OmniReply`] items produced by one turn back to Telegram via `client`.
///
/// Generic over any [`Transport`] so integration tests can verify exact wire calls offline.
pub async fn deliver_telegram_turn<T, St>(
    client: &Client<T>,
    update: &Update,
    turn: &OmniTurnResult<St>,
) -> Result<(), ClientError<T::Error>>
where
    T: Transport,
    T::Error: Display,
{
    let ctx = TelegramDeliveryContext::<relega_storage::MemoryStore>::new(DraftRegistry::new());
    deliver_telegram_turn_with(client, update, turn, &ctx).await
}

/// Deliver all [`OmniReply`] items produced by one turn with explicit [`TelegramDeliveryContext`]
/// (supporting [`DraftRegistry`] cancellation and [`FileIdCache`] reuse).
#[expect(
    clippy::too_many_lines,
    reason = "sequential Telegram delivery handling callbacks, edit-in-place screens, streams, and media"
)]
pub async fn deliver_telegram_turn_with<T, St, S>(
    client: &Client<T>,
    update: &Update,
    turn: &OmniTurnResult<St>,
    delivery: &TelegramDeliveryContext<S>,
) -> Result<(), ClientError<T::Error>>
where
    T: Transport,
    T::Error: Display,
    S: KeyValueStore + Clone,
{
    let cb_info = telegram_callback_info(update);
    let chat_id = cb_info
        .as_ref()
        .map(|c| c.chat_id)
        .or_else(|| update.message.as_ref().map(|m| m.chat.id));
    let thread_id = update.message.as_ref().and_then(|m| m.message_thread_id);

    let mut answered_callback = false;
    let mut edited_in_place = false;

    // 1. If triggered by an inline button callback, deliver the first Notice via answerCallbackQuery.
    if let Some(cb) = &cb_info {
        for reply in &turn.replies {
            if let OmniReply::Notice { text, alert, .. } = reply {
                let msg = truncate_chars(&text.to_plain_text(), 200);
                let req = AnswerCallbackQuery::new(cb.callback_query_id.clone())
                    .text(msg)
                    .show_alert(*alert);
                let _ = client.execute(req).await;
                answered_callback = true;
                break;
            }
        }
    }

    let Some(chat_id) = chat_id else {
        if let Some(cb) = cb_info
            && !answered_callback
        {
            let _ = client
                .execute(AnswerCallbackQuery::new(cb.callback_query_id))
                .await;
        }
        return Ok(());
    };

    // 2. Deliver screens, text, notices, forms, attachments, and coalesced durable streams.
    for reply in &turn.replies {
        match reply {
            OmniReply::Screen(screen) => {
                let (html, kb) = screen.render_telegram();
                if !edited_in_place
                    && screen.edit_in_place
                    && let Some(cb) = &cb_info
                    && let Some(message_id) = cb.message_id
                {
                    let mut edit = EditMessageText::new();
                    edit.chat_id = Some(chat_id.into());
                    edit.message_id = Some(message_id);
                    edit.text = Some(html.clone());
                    edit.parse_mode = Some(String::from("HTML"));
                    edit.reply_markup = Some(kb.clone());
                    if screen.options.telegram.disable_web_page_preview {
                        let mut lp = LinkPreviewOptions::new();
                        lp.is_disabled = Some(true);
                        edit.link_preview_options = Some(lp);
                    }
                    match client.execute(edit).await {
                        Ok(_) => {
                            edited_in_place = true;
                            continue;
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            if msg.contains("message is not modified") {
                                edited_in_place = true;
                                continue;
                            }
                            warn!(error = %err, "telegram editMessageText failed; falling back to sendMessage");
                        }
                    }
                }
                let mut opts = screen.options.telegram.clone();
                if opts.message_thread_id.is_none() {
                    opts.message_thread_id = thread_id;
                }
                let mut send = build_send_message(chat_id, html, &opts);
                send.reply_markup = Some(ReplyMarkup::InlineKeyboardMarkup(kb));
                let _ = client.execute(send).await?;
            }
            OmniReply::Text { text, options } => {
                let mut opts = options.telegram.clone();
                if opts.message_thread_id.is_none() {
                    opts.message_thread_id = thread_id;
                }
                let send = build_send_message(chat_id, text.to_telegram_html(), &opts);
                let _ = client.execute(send).await?;
            }
            OmniReply::Notice { text, options, .. } => {
                if cb_info.is_none() {
                    let mut opts = options.telegram.clone();
                    if opts.message_thread_id.is_none() {
                        opts.message_thread_id = thread_id;
                    }
                    let send = build_send_message(chat_id, text.to_telegram_html(), &opts);
                    let _ = client.execute(send).await?;
                }
            }
            OmniReply::Form(form) => {
                if let Some(prompt) = form.render_telegram_prompt(0) {
                    let opts = TelegramOptions {
                        message_thread_id: thread_id,
                        ..TelegramOptions::default()
                    };
                    let send = build_send_message(chat_id, prompt, &opts);
                    let _ = client.execute(send).await?;
                }
            }
            OmniReply::Attachment {
                attachment,
                options,
            } => {
                let mut opts = options.telegram.clone();
                if opts.message_thread_id.is_none() {
                    opts.message_thread_id = thread_id;
                }
                deliver_telegram_attachment(client, chat_id, attachment, &opts, delivery).await?;
            }
            OmniReply::Stream(spec) => {
                deliver_telegram_stream(client, chat_id, thread_id, spec, delivery).await?;
            }
        }
    }

    if let Some(cb) = cb_info
        && !answered_callback
    {
        let _ = client
            .execute(AnswerCallbackQuery::new(cb.callback_query_id))
            .await;
    }

    Ok(())
}

/// Deliver a coalesced [`OmniStreamSpec`] via Bot API `sendMessageDraft` with [`DraftRegistry`]
/// cancellation, committing the final accumulated message with `sendMessage`.
pub async fn deliver_telegram_stream<T, S>(
    client: &Client<T>,
    chat_id: i64,
    thread_id: Option<i64>,
    spec: &OmniStreamSpec,
    delivery: &TelegramDeliveryContext<S>,
) -> Result<(), ClientError<T::Error>>
where
    T: Transport,
    T::Error: Display,
    S: KeyValueStore + Clone,
{
    if spec.frames.is_empty() {
        return Ok(());
    }
    let effective_thread = spec.options.telegram.message_thread_id.or(thread_id);
    let target = DraftTarget {
        chat_id,
        message_thread_id: effective_thread,
    };
    let active = delivery.drafts.start(target);
    let draft_id = active.draft_id();

    let mut final_text = String::new();
    for frame in &spec.frames {
        final_text.clone_from(&frame.accumulated);
        if active.is_cancelled() || frame.cancelled {
            break;
        }
        if !frame.is_final {
            let mut draft = SendMessageDraft::new(chat_id, draft_id).text(&frame.accumulated);
            draft.can_stop = Some(true);
            draft.keep_on_stop = Some(true);
            if let Some(tid) = effective_thread {
                draft.message_thread_id = Some(tid);
            }
            if let Err(err) = client.execute(draft).await {
                warn!(
                    error = %err,
                    stream_id = %spec.stream_id,
                    chunk_seq = frame.chunk_seq,
                    "telegram sendMessageDraft failed; continuing to final sendMessage"
                );
            }
        }
    }

    if !final_text.is_empty() {
        let mut opts = spec.options.telegram.clone();
        opts.message_thread_id = effective_thread;
        let mut send = SendMessage::new(chat_id, final_text);
        if opts.disable_notification {
            send.disable_notification = Some(true);
        }
        if opts.protect_content {
            send.protect_content = Some(true);
        }
        if let Some(tid) = opts.message_thread_id {
            send.message_thread_id = Some(tid);
        }
        let _ = client.execute(send).await?;
    }
    Ok(())
}

/// Deliver an [`OmniAttachment`] to Telegram, consulting [`FileIdCache`] when configured and
/// transparently invalidating + re-uploading when Telegram rejects a stale cached `file_id`.
pub async fn deliver_telegram_attachment<T, S>(
    client: &Client<T>,
    chat_id: i64,
    attachment: &OmniAttachment,
    opts: &TelegramOptions,
    delivery: &TelegramDeliveryContext<S>,
) -> Result<(), ClientError<T::Error>>
where
    T: Transport,
    T::Error: Display,
    S: KeyValueStore + Clone,
{
    if let Some(cache) = &delivery.file_cache
        && let Some(cache_key) = attachment.cache_key(&OmniChannel::TELEGRAM, &delivery.bot_key)
        && matches!(
            attachment.source,
            OmniMediaSource::Bytes { .. } | OmniMediaSource::Url { .. }
        )
    {
        let content_type = match &attachment.source {
            OmniMediaSource::Bytes { mime_type, .. } => mime_type.clone(),
            _ => None,
        };
        let _ = cache
            .send_or_upload(
                &cache_key,
                content_type,
                |cached_id| async move {
                    send_telegram_media_source(
                        client,
                        chat_id,
                        attachment,
                        FileSource::Reference(cached_id),
                        opts,
                    )
                    .await
                },
                || async move {
                    let source = attachment_to_file_source(attachment);
                    let msg = send_telegram_media_source(client, chat_id, attachment, source, opts)
                        .await?;
                    let extracted = extract_telegram_file_id(&msg, attachment.kind);
                    Ok((msg, extracted))
                },
                is_stale_telegram_file_id_error,
            )
            .await?;
        return Ok(());
    }

    let source = attachment_to_file_source(attachment);
    let _ = send_telegram_media_source(client, chat_id, attachment, source, opts).await?;
    Ok(())
}

fn attachment_to_file_source(attachment: &OmniAttachment) -> FileSource {
    match &attachment.source {
        OmniMediaSource::ChannelFileId { file_id, .. } => InputFile::id(file_id.clone()),
        OmniMediaSource::Url { url, .. } => InputFile::url(url.clone()),
        OmniMediaSource::Bytes {
            data,
            filename,
            mime_type,
            ..
        } => {
            let mut upload = InputFile::bytes(filename.clone(), data.clone());
            upload.mime_type.clone_from(mime_type);
            FileSource::Upload(upload)
        }
    }
}

fn is_stale_telegram_file_id_error<E: Display>(err: &ClientError<E>) -> bool {
    let lower = err.to_string().to_ascii_lowercase();
    lower.contains("wrong file identifier")
        || lower.contains("file_id")
        || lower.contains("file reference")
        || lower.contains("bad request")
}

fn extract_telegram_file_id(msg: &Message, kind: OmniAttachmentKind) -> Option<String> {
    match kind {
        OmniAttachmentKind::Photo => msg
            .photo
            .as_ref()
            .and_then(|sizes| sizes.last())
            .map(|p| p.file_id.clone()),
        OmniAttachmentKind::Document => msg.document.as_ref().map(|d| d.file_id.clone()),
        OmniAttachmentKind::Audio => msg.audio.as_ref().map(|a| a.file_id.clone()),
        OmniAttachmentKind::Voice => msg.voice.as_ref().map(|v| v.file_id.clone()),
        OmniAttachmentKind::Video => msg.video.as_ref().map(|v| v.file_id.clone()),
    }
}

async fn send_telegram_media_source<T: Transport>(
    client: &Client<T>,
    chat_id: i64,
    attachment: &OmniAttachment,
    source: FileSource,
    opts: &TelegramOptions,
) -> Result<Message, ClientError<T::Error>> {
    let caption = attachment
        .caption
        .as_deref()
        .map(|raw| OmniRichText::plain(raw).to_telegram_html());
    match attachment.kind {
        OmniAttachmentKind::Photo => {
            let mut req = SendPhoto::new(chat_id, source);
            req.caption = caption;
            if req.caption.is_some() {
                req.parse_mode = Some(String::from("HTML"));
            }
            req.message_thread_id = opts.message_thread_id;
            if opts.disable_notification {
                req.disable_notification = Some(true);
            }
            if opts.protect_content {
                req.protect_content = Some(true);
            }
            client.execute(req).await
        }
        OmniAttachmentKind::Document => {
            let mut req = SendDocument::new(chat_id, source);
            req.caption = caption;
            if req.caption.is_some() {
                req.parse_mode = Some(String::from("HTML"));
            }
            req.message_thread_id = opts.message_thread_id;
            if opts.disable_notification {
                req.disable_notification = Some(true);
            }
            if opts.protect_content {
                req.protect_content = Some(true);
            }
            client.execute(req).await
        }
        OmniAttachmentKind::Audio => {
            let mut req = SendAudio::new(chat_id, source);
            req.caption = caption;
            if req.caption.is_some() {
                req.parse_mode = Some(String::from("HTML"));
            }
            req.message_thread_id = opts.message_thread_id;
            if opts.disable_notification {
                req.disable_notification = Some(true);
            }
            if opts.protect_content {
                req.protect_content = Some(true);
            }
            client.execute(req).await
        }
        OmniAttachmentKind::Voice => {
            let mut req = SendVoice::new(chat_id, source);
            req.caption = caption;
            if req.caption.is_some() {
                req.parse_mode = Some(String::from("HTML"));
            }
            req.message_thread_id = opts.message_thread_id;
            if opts.disable_notification {
                req.disable_notification = Some(true);
            }
            if opts.protect_content {
                req.protect_content = Some(true);
            }
            client.execute(req).await
        }
        OmniAttachmentKind::Video => {
            let mut req = SendVideo::new(chat_id, source);
            req.caption = caption;
            if req.caption.is_some() {
                req.parse_mode = Some(String::from("HTML"));
            }
            req.message_thread_id = opts.message_thread_id;
            if opts.disable_notification {
                req.disable_notification = Some(true);
            }
            if opts.protect_content {
                req.protect_content = Some(true);
            }
            client.execute(req).await
        }
    }
}

fn build_send_message(chat_id: i64, html: String, opts: &TelegramOptions) -> SendMessage {
    let mut req = SendMessage::new(chat_id, html);
    req.parse_mode = Some(String::from("HTML"));
    if opts.disable_notification {
        req.disable_notification = Some(true);
    }
    if opts.protect_content {
        req.protect_content = Some(true);
    }
    if let Some(tid) = opts.message_thread_id {
        req.message_thread_id = Some(tid);
    }
    if let Some(reply_id) = opts.reply_to_message_id {
        let mut rp = ReplyParameters::new();
        rp.message_id = Some(reply_id);
        req.reply_parameters = Some(rp);
    }
    if opts.disable_web_page_preview {
        let mut lp = LinkPreviewOptions::new();
        lp.is_disabled = Some(true);
        req.link_preview_options = Some(lp);
    }
    req
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Proactive push sink implementing [`OmniPushSink`] for Telegram chats via any [`Transport`].
pub struct TelegramPushSink<T: Transport, S: KeyValueStore + Clone> {
    client: Arc<Client<T>>,
    delivery: TelegramDeliveryContext<S>,
}

impl<T: Transport, S: KeyValueStore + Clone> TelegramPushSink<T, S> {
    /// Construct a Telegram proactive push sink.
    #[must_use]
    pub const fn new(client: Arc<Client<T>>, delivery: TelegramDeliveryContext<S>) -> Self {
        Self { client, delivery }
    }
}

impl<T, S> OmniPushSink for TelegramPushSink<T, S>
where
    T: Transport + Send + Sync + 'static,
    T::Error: Display,
    S: KeyValueStore + Clone + 'static,
{
    fn deliver_push<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let chat_id: i64 = peer.conversation_id.parse().map_err(|err| {
                format!("invalid Telegram chat_id `{}`: {err}", peer.conversation_id)
            })?;
            let thread_id = peer
                .thread_id
                .as_deref()
                .and_then(|raw| raw.parse::<i64>().ok());
            for reply in replies {
                match reply {
                    OmniReply::Screen(screen) => {
                        let (html, kb) = screen.render_telegram();
                        let mut opts = screen.options.telegram.clone();
                        if opts.message_thread_id.is_none() {
                            opts.message_thread_id = thread_id;
                        }
                        let mut send = build_send_message(chat_id, html, &opts);
                        send.reply_markup = Some(ReplyMarkup::InlineKeyboardMarkup(kb));
                        let _ = self
                            .client
                            .execute(send)
                            .await
                            .map_err(|err| err.to_string())?;
                    }
                    OmniReply::Text { text, options } | OmniReply::Notice { text, options, .. } => {
                        let mut opts = options.telegram.clone();
                        if opts.message_thread_id.is_none() {
                            opts.message_thread_id = thread_id;
                        }
                        let send = build_send_message(chat_id, text.to_telegram_html(), &opts);
                        let _ = self
                            .client
                            .execute(send)
                            .await
                            .map_err(|err| err.to_string())?;
                    }
                    OmniReply::Form(form) => {
                        if let Some(prompt) = form.render_telegram_prompt(0) {
                            let opts = TelegramOptions {
                                message_thread_id: thread_id,
                                ..TelegramOptions::default()
                            };
                            let send = build_send_message(chat_id, prompt, &opts);
                            let _ = self
                                .client
                                .execute(send)
                                .await
                                .map_err(|err| err.to_string())?;
                        }
                    }
                    OmniReply::Attachment {
                        attachment,
                        options,
                    } => {
                        let mut opts = options.telegram.clone();
                        if opts.message_thread_id.is_none() {
                            opts.message_thread_id = thread_id;
                        }
                        deliver_telegram_attachment(
                            &self.client,
                            chat_id,
                            attachment,
                            &opts,
                            &self.delivery,
                        )
                        .await
                        .map_err(|err| err.to_string())?;
                    }
                    OmniReply::Stream(spec) => {
                        deliver_telegram_stream(
                            &self.client,
                            chat_id,
                            thread_id,
                            spec,
                            &self.delivery,
                        )
                        .await
                        .map_err(|err| err.to_string())?;
                    }
                }
            }
            Ok(())
        })
    }

    fn deliver_push_receipt<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, PushDeliveryStatus> {
        Box::pin(async move {
            let chat_id: i64 = match peer.conversation_id.parse() {
                Ok(id) => id,
                Err(err) => {
                    return PushDeliveryStatus::Failed {
                        error: format!(
                            "invalid Telegram chat_id `{}`: {err}",
                            peer.conversation_id
                        ),
                        retryable: false,
                    };
                }
            };
            let thread_id = peer
                .thread_id
                .as_deref()
                .and_then(|raw| raw.parse::<i64>().ok());
            let mut last_message_id: Option<String> = None;
            let mut last_thread_id: Option<String> = thread_id.map(|t| t.to_string());
            for reply in replies {
                match self.deliver_one_receipt(chat_id, thread_id, reply).await {
                    Ok((msg_id, tid)) => {
                        if msg_id.is_some() {
                            last_message_id = msg_id;
                        }
                        if tid.is_some() {
                            last_thread_id = tid;
                        }
                    }
                    Err(error) => {
                        return PushDeliveryStatus::Failed {
                            error,
                            retryable: true,
                        };
                    }
                }
            }
            PushDeliveryStatus::Delivered {
                remote_message_id: last_message_id,
                remote_thread_id: last_thread_id,
            }
        })
    }
}

impl<T, S> TelegramPushSink<T, S>
where
    T: Transport + Send + Sync + 'static,
    T::Error: Display,
    S: KeyValueStore + Clone + 'static,
{
    async fn deliver_one_receipt(
        &self,
        chat_id: i64,
        thread_id: Option<i64>,
        reply: &OmniReply,
    ) -> Result<(Option<String>, Option<String>), String> {
        match reply {
            OmniReply::Screen(screen) => {
                let (html, kb) = screen.render_telegram();
                let mut opts = screen.options.telegram.clone();
                if opts.message_thread_id.is_none() {
                    opts.message_thread_id = thread_id;
                }
                let mut send = build_send_message(chat_id, html, &opts);
                send.reply_markup = Some(ReplyMarkup::InlineKeyboardMarkup(kb));
                let msg = self
                    .client
                    .execute(send)
                    .await
                    .map_err(|err| err.to_string())?;
                Ok((
                    Some(msg.message_id.to_string()),
                    msg.message_thread_id.map(|t| t.to_string()),
                ))
            }
            OmniReply::Text { text, options } | OmniReply::Notice { text, options, .. } => {
                let mut opts = options.telegram.clone();
                if opts.message_thread_id.is_none() {
                    opts.message_thread_id = thread_id;
                }
                let send = build_send_message(chat_id, text.to_telegram_html(), &opts);
                let msg = self
                    .client
                    .execute(send)
                    .await
                    .map_err(|err| err.to_string())?;
                Ok((
                    Some(msg.message_id.to_string()),
                    msg.message_thread_id.map(|t| t.to_string()),
                ))
            }
            OmniReply::Form(form) => {
                if let Some(prompt) = form.render_telegram_prompt(0) {
                    let opts = TelegramOptions {
                        message_thread_id: thread_id,
                        ..TelegramOptions::default()
                    };
                    let send = build_send_message(chat_id, prompt, &opts);
                    let msg = self
                        .client
                        .execute(send)
                        .await
                        .map_err(|err| err.to_string())?;
                    return Ok((Some(msg.message_id.to_string()), None));
                }
                Ok((None, None))
            }
            OmniReply::Attachment {
                attachment,
                options,
            } => {
                let mut opts = options.telegram.clone();
                if opts.message_thread_id.is_none() {
                    opts.message_thread_id = thread_id;
                }
                deliver_telegram_attachment(
                    &self.client,
                    chat_id,
                    attachment,
                    &opts,
                    &self.delivery,
                )
                .await
                .map_err(|err| err.to_string())?;
                Ok((None, None))
            }
            OmniReply::Stream(spec) => {
                deliver_telegram_stream(&self.client, chat_id, thread_id, spec, &self.delivery)
                    .await
                    .map_err(|err| err.to_string())?;
                Ok((None, None))
            }
        }
    }
}

/// Run a live Telegram long-polling loop feeding updates into `runtime` until `shutdown` resolves.
///
/// Automatically intercepts `stopped_message_generation` updates before actor dispatch to
/// cancel matching [`DraftRegistry`] streams without deadlocking the chat's FIFO mailbox.
pub async fn run_telegram_polling<A, S, F>(
    runtime: Arc<OmniRuntime<A, S>>,
    config: TelegramRunnerConfig,
    shutdown: F,
) -> Result<(), TelegramRunnerError>
where
    A: OmniActor + 'static,
    S: KeyValueStore + Clone + 'static,
    F: Future<Output = ()> + Send,
{
    let client = Arc::new(reqwest_telegram(config.token)?);
    let delivery = TelegramDeliveryContext {
        bot_key: config.bot_key.clone(),
        drafts: config.drafts.clone(),
        file_cache: runtime.file_cache().cloned(),
    };
    runtime.register_push_sink(
        OmniChannel::TELEGRAM,
        Arc::new(TelegramPushSink::new(Arc::clone(&client), delivery.clone())),
    );

    if let Err(err) = sync_telegram_commands(&client, &config.commands, runtime.i18n()).await {
        warn!(error = %err, "failed to sync Telegram bot commands (continuing)");
    } else if !config.commands.is_empty() {
        info!(
            count = config.commands.len(),
            "synced Telegram bot commands"
        );
    }

    let mut offset: Option<i64> = None;
    if config.drop_pending_updates
        && let Ok(updates) = client
            .execute(GetUpdates::new().offset(-1).timeout(0))
            .await
        && let Some(last) = updates.last()
    {
        offset = Some(last.update_id + 1);
    }

    let mut backoff = Duration::from_secs(1);
    pin!(shutdown);
    info!("Telegram omni long-polling runner started");

    loop {
        let mut req = GetUpdates::new().timeout(config.poll_timeout_secs);
        if let Some(off) = offset {
            req = req.offset(off);
        }

        let updates = select! {
            biased;
            () = &mut shutdown => {
                info!("Telegram omni long-polling runner stopping");
                break;
            }
            res = client.execute(req) => res,
        };

        match updates {
            Ok(batch) => {
                backoff = Duration::from_secs(1);
                for update in batch {
                    offset = Some(update.update_id + 1);
                    if let Some(stopped) = &update.stopped_message_generation
                        && delivery.drafts.stop(stopped)
                    {
                        continue;
                    }
                    let Some((peer, event, raw)) = telegram_event_from_update(&update) else {
                        continue;
                    };
                    let rt = Arc::clone(&runtime);
                    let api = Arc::clone(&client);
                    let del = delivery.clone();
                    tokio::spawn(async move {
                        match rt.dispatch(peer, event, Some(raw)).await {
                            Ok(turn) => {
                                if let Err(err) =
                                    deliver_telegram_turn_with(&api, &update, &turn, &del).await
                                {
                                    warn!(error = %err, "failed to deliver Telegram omni replies");
                                }
                            }
                            Err(err) => {
                                warn!(error = %err, "Telegram omni dispatch failed");
                            }
                        }
                    });
                }
            }
            Err(err) => {
                warn!(error = %err, delay_secs = backoff.as_secs(), "Telegram getUpdates error; backing off");
                select! {
                    biased;
                    () = &mut shutdown => break,
                    () = sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    }

    Ok(())
}

/// Telegram Bot API webhook secret header name.
#[cfg(feature = "telegram-webhook")]
pub const TELEGRAM_WEBHOOK_SECRET_HEADER: &str = "x-telegram-bot-api-secret-token";

/// Configuration for [`omni_telegram_webhook_router`].
#[cfg(feature = "telegram-webhook")]
#[derive(Clone, Debug)]
pub struct TelegramWebhookConfig {
    /// Webhook `POST` route path (default: `"/telegram/webhook"`).
    pub path: String,
    /// Health probe `GET` route path (default: `"/healthz"`).
    pub health_path: String,
    /// Expected `X-Telegram-Bot-Api-Secret-Token` header value (verified in constant time).
    pub secret_token: String,
    /// Maximum incoming webhook payload size in bytes (default: 1 MiB).
    pub max_body_bytes: usize,
    /// Stable bot namespace key used for [`FileIdCache`] keys.
    pub bot_key: String,
    /// Shared [`DraftRegistry`] cancelling live `sendMessageDraft` streams out-of-band.
    pub drafts: DraftRegistry,
}

#[cfg(feature = "telegram-webhook")]
impl TelegramWebhookConfig {
    /// Construct a secure webhook configuration requiring `secret_token`.
    #[must_use]
    pub fn new(secret_token: impl Into<String>) -> Self {
        Self {
            path: String::from("/telegram/webhook"),
            health_path: String::from("/healthz"),
            secret_token: secret_token.into(),
            max_body_bytes: 1024 * 1024,
            bot_key: String::from(DEFAULT_TELEGRAM_BOT_KEY),
            drafts: DraftRegistry::new(),
        }
    }

    /// Override the webhook `POST` route path.
    #[must_use]
    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = path.into();
        self
    }

    /// Override the maximum accepted webhook body size in bytes.
    #[must_use]
    pub const fn with_max_body_bytes(mut self, max_body_bytes: usize) -> Self {
        self.max_body_bytes = max_body_bytes;
        self
    }

    /// Supply a shared [`DraftRegistry`] for out-of-band draft cancellation.
    #[must_use]
    pub fn with_draft_registry(mut self, drafts: DraftRegistry) -> Self {
        self.drafts = drafts;
        self
    }
}

/// Build an Axum 0.8 [`Router`] receiving Telegram Bot API webhooks for [`OmniRuntime`].
///
/// Security guarantees:
/// - Verifies `X-Telegram-Bot-Api-Secret-Token` in constant time **before** reading any bytes
///   from the request body stream, returning HTTP `401 Unauthorized` with an empty body on mismatch.
/// - Streams up to `config.max_body_bytes` and rejects oversized bodies with `413 Payload Too Large`.
/// - Cancels active `sendMessageDraft` streams immediately on `stopped_message_generation` before
///   entering any actor mailbox.
#[cfg(feature = "telegram-webhook")]
pub fn omni_telegram_webhook_router<A, S, T>(
    runtime: Arc<OmniRuntime<A, S>>,
    client: Arc<Client<T>>,
    config: TelegramWebhookConfig,
) -> Router
where
    A: OmniActor + 'static,
    S: KeyValueStore + Clone + 'static,
    T: Transport + Send + Sync + 'static,
    T::Error: Display,
{
    let delivery = TelegramDeliveryContext {
        bot_key: config.bot_key.clone(),
        drafts: config.drafts.clone(),
        file_cache: runtime.file_cache().cloned(),
    };
    runtime.register_push_sink(
        OmniChannel::TELEGRAM,
        Arc::new(TelegramPushSink::new(Arc::clone(&client), delivery.clone())),
    );
    let secret = Arc::new(config.secret_token.into_bytes());
    let max_body = config.max_body_bytes;
    let path = config.path;
    let health_path = config.health_path;

    Router::new()
        .route(&health_path, get(|| async { "ok" }))
        .route(
            &path,
            post(move |req: Request| {
                let runtime = Arc::clone(&runtime);
                let client = Arc::clone(&client);
                let delivery = delivery.clone();
                let secret = Arc::clone(&secret);
                async move {
                    handle_omni_telegram_webhook(req, runtime, client, delivery, &secret, max_body)
                        .await
                }
            }),
        )
}

#[cfg(feature = "telegram-webhook")]
fn empty_response(status: StatusCode) -> Response {
    Response::builder()
        .status(status)
        .body(Body::empty())
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

#[cfg(feature = "telegram-webhook")]
async fn handle_omni_telegram_webhook<A, S, T>(
    req: Request,
    runtime: Arc<OmniRuntime<A, S>>,
    client: Arc<Client<T>>,
    delivery: TelegramDeliveryContext<S>,
    expected_secret: &[u8],
    max_body_bytes: usize,
) -> Response
where
    A: OmniActor + 'static,
    S: KeyValueStore + Clone + 'static,
    T: Transport + 'static,
    T::Error: Display,
{
    let (parts, body) = req.into_parts();
    let header_ok = parts
        .headers
        .get(TELEGRAM_WEBHOOK_SECRET_HEADER)
        .is_some_and(|v| bool::from(v.as_bytes().ct_eq(expected_secret)));
    if !header_ok {
        return empty_response(StatusCode::UNAUTHORIZED);
    }

    let Ok(collected) = Limited::new(body, max_body_bytes).collect().await else {
        return empty_response(StatusCode::PAYLOAD_TOO_LARGE);
    };
    let bytes = collected.to_bytes();
    let Ok(update) = serde_json::from_slice::<Update>(&bytes) else {
        return empty_response(StatusCode::BAD_REQUEST);
    };

    if let Some(stopped) = &update.stopped_message_generation
        && delivery.drafts.stop(stopped)
    {
        return empty_response(StatusCode::OK);
    }

    let Some((peer, event, raw)) = telegram_event_from_update(&update) else {
        return empty_response(StatusCode::OK);
    };

    match runtime.dispatch(peer, event, Some(raw)).await {
        Ok(turn) => {
            if let Err(err) = deliver_telegram_turn_with(&client, &update, &turn, &delivery).await {
                warn!(error = %err, "Telegram omni webhook delivery failed");
            }
            empty_response(StatusCode::OK)
        }
        Err(err) => {
            warn!(error = %err, "Telegram omni webhook dispatch failed");
            empty_response(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}
