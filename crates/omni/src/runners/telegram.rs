//! Live Telegram Bot API Long Polling runner for [`OmniRuntime`].
//!
//! Features:
//! - Automatic localized `setMyCommands` synchronization (`OmniCommandSpec` + optional `relega-i18n`)
//! - Automatic `answerCallbackQuery` (with toast/alert text for [`OmniReply::Notice`])
//! - Edit-in-place for interactive [`OmniScreen`] updates on inline button clicks
//! - Automatic fallback to `sendMessage` if edit fails
//! - Per-channel [`TelegramOptions`](crate::TelegramOptions) delivery flags

use std::fmt::Display;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use relega_storage::KeyValueStore;
use relega_telegram_client::requests::{
    AnswerCallbackQuery, EditMessageText, GetUpdates, ReplyMarkup, SendMessage, SetMyCommands,
};
use relega_telegram_client::{Client, ClientError, Execute, Transport};
use relega_telegram_reqwest::{TransportError as ReqwestError, telegram as reqwest_telegram};
use relega_telegram_types::model::{LinkPreviewOptions, Update};
use thiserror::Error;
use tokio::pin;
use tokio::select;
use tokio::time::sleep;
use tracing::{info, warn};

use crate::event::OmniCommandSpec;
use crate::i18n::OmniI18n;
use crate::runtime::{
    OmniActor, OmniReply, OmniRuntime, OmniTurnResult, telegram_callback_info,
    telegram_event_from_update,
};
use crate::ui::TelegramOptions;

/// Configuration for [`run_telegram_polling`].
#[derive(Clone, Debug)]
pub struct TelegramRunnerConfig {
    /// Telegram Bot API token (`TELEGRAM_BOT_TOKEN`).
    pub token: String,
    /// Commands registered via `setMyCommands` at startup.
    pub commands: Vec<OmniCommandSpec>,
    /// Long-polling timeout in seconds (default: `25`).
    pub poll_timeout_secs: i64,
    /// Drop stale pending updates on startup (default: `false`).
    pub drop_pending_updates: bool,
}

impl TelegramRunnerConfig {
    /// Construct a config with sensible polling defaults.
    #[must_use]
    pub fn new(token: impl Into<String>, commands: Vec<OmniCommandSpec>) -> Self {
        Self {
            token: token.into(),
            commands,
            poll_timeout_secs: 25,
            drop_pending_updates: false,
        }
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
}

/// Errors produced by [`run_telegram_polling`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum TelegramRunnerError {
    /// Failed to build the Telegram HTTP transport client.
    #[error("failed to initialize Telegram HTTP client: {0}")]
    Transport(#[from] ReqwestError),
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
    let cb_info = telegram_callback_info(update);
    let chat_id = cb_info
        .as_ref()
        .map(|c| c.chat_id)
        .or_else(|| update.message.as_ref().map(|m| m.chat.id));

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

    // 2. Deliver screens and messages (editing in place on callback clicks when requested).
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
                let mut send = build_send_message(chat_id, html, &screen.options.telegram);
                send.reply_markup = Some(ReplyMarkup::InlineKeyboardMarkup(kb));
                let _ = client.execute(send).await?;
            }
            OmniReply::Text { text, options } => {
                let send = build_send_message(chat_id, text.to_telegram_html(), &options.telegram);
                let _ = client.execute(send).await?;
            }
            OmniReply::Notice { text, options, .. } => {
                // Already delivered as callback toast if this turn came from a callback query.
                if cb_info.is_none() {
                    let send =
                        build_send_message(chat_id, text.to_telegram_html(), &options.telegram);
                    let _ = client.execute(send).await?;
                }
            }
            OmniReply::Form(form) => {
                // Fallback if a raw OmniActor emitted OmniReply::Form outside OmniBot.
                if let Some(prompt) = form.render_telegram_prompt(0) {
                    let send = build_send_message(chat_id, prompt, &TelegramOptions::default());
                    let _ = client.execute(send).await?;
                }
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

/// Run a live Telegram long-polling loop feeding updates into `runtime` until `shutdown` resolves.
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
                    let Some((peer, event, raw)) = telegram_event_from_update(&update) else {
                        continue;
                    };
                    let rt = Arc::clone(&runtime);
                    let api = Arc::clone(&client);
                    tokio::spawn(async move {
                        match rt.dispatch(peer, event, Some(raw)).await {
                            Ok(turn) => {
                                if let Err(err) = deliver_telegram_turn(&api, &update, &turn).await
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
