//! Live-message edit-or-send renderer, mandatory `@<rev>` callback codec,
//! replacement failure tracking, webhook-reply bypass, and toast/alert helpers.

use std::str;

use relega_core::keyboard::{
    TELEGRAM_MAX_CALLBACK_DATA_BYTES, inline_copy_text, inline_raw_callback, inline_url,
    inline_web_app,
};
use relega_telegram_client::reply::{
    apply_edit_markup_target, apply_edit_text_target, apply_rendered_to_edit,
    apply_rendered_to_send, apply_send_message_target,
};
use relega_telegram_client::requests::{
    AnswerCallbackQuery, DeleteMessage, EditMessageMedia, EditMessageReplyMarkup, EditMessageText,
    MessageOrBoolean, ReplyMarkup, SendAnimation, SendDocument, SendMessage, SendPhoto, SendVideo,
};
use relega_telegram_types::RenderedText;
use relega_telegram_types::model::{
    InlineKeyboardButton, InlineKeyboardMarkup, InputMedia, InputMediaAnimation,
    InputMediaDocument, InputMediaPhoto, InputMediaVideo, Message, MessageEntity,
};
use relega_telegram_types::target::{ChatTarget, EditTarget, MessageBinding};
use thiserror::Error;

use crate::dialog::types::{
    ActionEvent, DialogApi, DialogApiError, DialogButton, DialogCtx, DialogMedia, LiveMessage,
    MessageKind, RenderedWindow,
};

/// Build-time headroom reserved for `@<base36_rev>` (`@zzz` = 4 bytes = up to 46,655 renders).
pub const REVISION_HEADROOM_TOKEN: &str = "@zzz";

/// Callback data prefix marking every Relega dialog button.
pub const DIALOG_CALLBACK_SCHEME: &str = "dlg:";

/// Widget action-ID prefix reserved inside dialog callbacks (`w:<widget_id>:<cmd>`).
pub const WIDGET_ACTION_PREFIX: &str = "w:";

/// Built-in navigation action-ID prefix reserved inside dialog callbacks (`n:<cmd>[:<target>]`).
pub const NAV_ACTION_PREFIX: &str = "n:";

fn encode_base36_buf(mut value: u64, buf: &mut [u8; 13]) -> &str {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if value == 0 {
        return "0";
    }
    let mut pos = buf.len();
    while value > 0 {
        pos -= 1;
        let rem = usize::try_from(value % 36).unwrap_or(0);
        buf[pos] = DIGITS[rem];
        value /= 36;
    }
    str::from_utf8(&buf[pos..]).unwrap_or("0")
}

/// Encode a positive render revision as compact lowercase base36 (`1 -> "1"`, `35 -> "z"`, `36 -> "10"`).
#[must_use]
pub fn encode_base36(value: u64) -> String {
    let mut buf = [0_u8; 13];
    encode_base36_buf(value, &mut buf).to_owned()
}

/// Decode a strictly positive, canonical lowercase base36 revision string into a `u64`.
///
/// Rejects empty strings, uppercase letters, leading `+`/`-` signs, leading zeros
/// (`"0"`, `"001"`), and `0`.
#[must_use]
pub fn decode_base36(raw: &str) -> Option<u64> {
    if raw.is_empty()
        || raw.starts_with('0')
        || !raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return None;
    }
    let rev = u64::from_str_radix(raw, 36).ok()?;
    (rev > 0).then_some(rev)
}

/// Prefix matching every callback belonging to `dialog_id` (`dlg:<dialog_id>:`).
#[must_use]
pub fn dialog_callback_prefix(dialog_id: &str) -> String {
    format!("{DIALOG_CALLBACK_SCHEME}{dialog_id}:")
}

/// Borrowed addressing scope (`dialog_id`, `window_id`, `revision`) shared across
/// callback encoding, button validation, and markup building.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallbackScope<'a> {
    /// Dialog identifier.
    pub dialog_id: &'a str,
    /// Full window identifier (including subdialog prefixes such as `outer.inner.win`).
    pub window_id: &'a str,
    /// Base36 render revision (`1..=46_655`).
    pub revision: u64,
}

impl<'a> CallbackScope<'a> {
    /// Construct a callback scope for `(dialog_id, window_id, revision)`.
    #[must_use]
    pub const fn new(dialog_id: &'a str, window_id: &'a str, revision: u64) -> Self {
        Self {
            dialog_id,
            window_id,
            revision,
        }
    }

    /// Format `dlg:<dialog_id>:<window_id>@<rev_b36>:<action_id>[:<arg>]`.
    #[must_use]
    pub fn format_data(self, action_id: &str, arg: Option<&str>) -> String {
        let mut rev_buf = [0_u8; 13];
        let rev = encode_base36_buf(self.revision, &mut rev_buf);
        let extra = arg.map_or(0, |a| 1 + a.len());
        let cap = DIALOG_CALLBACK_SCHEME.len()
            + self.dialog_id.len()
            + 1
            + self.window_id.len()
            + 1
            + rev.len()
            + 1
            + action_id.len()
            + extra;
        let mut out = String::with_capacity(cap);
        out.push_str(DIALOG_CALLBACK_SCHEME);
        out.push_str(self.dialog_id);
        out.push(':');
        out.push_str(self.window_id);
        out.push('@');
        out.push_str(rev);
        out.push(':');
        out.push_str(action_id);
        if let Some(a) = arg {
            out.push(':');
            out.push_str(a);
        }
        out
    }

    /// Validate and encode a window-authored button callback under this scope.
    pub fn pack_window_button(
        self,
        button_text: &str,
        action_id: &str,
        arg: Option<&str>,
    ) -> Result<String, RenderError> {
        pack_scoped_button(self, ButtonOrigin::Window, button_text, action_id, arg)
    }

    /// Validate and encode a widget-authored button callback under this scope.
    pub fn pack_widget_button(
        self,
        button_text: &str,
        action_id: &str,
        arg: Option<&str>,
    ) -> Result<String, RenderError> {
        pack_scoped_button(self, ButtonOrigin::Widget, button_text, action_id, arg)
    }
}

/// Raw callback payload string for `dlg:<dialog_id>:<window_id>@<rev_b36>:<action_id>[:<arg>]`.
#[must_use]
pub fn format_callback_data(
    dialog_id: &str,
    window_id: &str,
    revision: u64,
    action_id: &str,
    arg: Option<&str>,
) -> String {
    CallbackScope::new(dialog_id, window_id, revision).format_data(action_id, arg)
}

/// Worst-case static callback payload used during build-time validation,
/// reserving 4 bytes (`@zzz`) for the mandatory revision token.
#[must_use]
pub fn static_budget_callback_data(dialog_id: &str, window_id: &str, action_id: &str) -> String {
    format!("{DIALOG_CALLBACK_SCHEME}{dialog_id}:{window_id}{REVISION_HEADROOM_TOKEN}:{action_id}")
}

/// Parsed components of a `dlg:<dialog_id>:<window_id>@<rev>:<action_id>[:<arg>]` callback payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedDialogCallback {
    /// Dialog identifier.
    pub dialog_id: String,
    /// Full window identifier (including subdialog prefixes like `outer.inner.win`).
    pub window_id: String,
    /// Mandatory base36 render revision embedded in the button.
    pub revision: u64,
    /// Parsed action event (`action_id` and optional trailing `arg`).
    pub event: ActionEvent,
}

/// Parse a dialog callback payload with mandatory `@<base36_rev>`.
///
/// Returns `None` for foreign prefixes or malformed payloads (including missing `@<rev>`,
/// forged `@0`, leading zeros, uppercase base36, or signs).
#[must_use]
pub fn parse_callback_data(data: &str) -> Option<ParsedDialogCallback> {
    let rest = data.strip_prefix(DIALOG_CALLBACK_SCHEME)?;
    let mut parts = rest.splitn(4, ':');
    let dialog_id = parts.next()?;
    let window_and_rev = parts.next()?;
    let action_id = parts.next()?;
    let arg = parts.next().map(ToOwned::to_owned);

    if dialog_id.is_empty() || action_id.is_empty() {
        return None;
    }
    let (window_id, rev_raw) = window_and_rev.rsplit_once('@')?;
    if window_id.is_empty() {
        return None;
    }
    let revision = decode_base36(rev_raw)?;

    Some(ParsedDialogCallback {
        dialog_id: dialog_id.to_owned(),
        window_id: window_id.to_owned(),
        revision,
        event: ActionEvent {
            action_id: action_id.to_owned(),
            arg,
        },
    })
}

/// Errors raised while rendering a window to Telegram.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum RenderError {
    /// Button action ID violated reserved namespace or delimiter rules.
    #[error("invalid button `{button}` on window `{window}` (action `{action_id}`): {reason}")]
    InvalidButton {
        /// Window identifier.
        window: String,
        /// Visible button text.
        button: String,
        /// Offending action ID.
        action_id: String,
        /// Human-readable reason.
        reason: &'static str,
    },
    /// Encoded button callback data exceeded Telegram's 64-byte UTF-8 limit.
    #[error(
        "callback data for button `{button}` on window `{window}` (action `{action_id}`) is {bytes} bytes (max {TELEGRAM_MAX_CALLBACK_DATA_BYTES})"
    )]
    CallbackDataTooLong {
        /// Window identifier.
        window: String,
        /// Visible button text.
        button: String,
        /// Offending action ID.
        action_id: String,
        /// Actual UTF-8 byte length.
        bytes: usize,
    },
    /// Telegram Bot API call failed; `active_message` records which message remains live.
    #[error("telegram render API error on window `{window}`: {message}")]
    Api {
        /// Window identifier.
        window: String,
        /// Underlying API error message.
        message: String,
        /// Message that remains active on screen after this failure (`None` if deleted/not found).
        active_message: Option<LiveMessage>,
    },
}

/// Result of a successful [`render_window`] call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderOutcome {
    /// Live message was sent or edited with the candidate revision (`commit candidate_rev`).
    Updated(LiveMessage),
    /// Telegram returned `"message is not modified"` (callers roll back `candidate_rev`).
    NotModified(LiveMessage),
}

impl RenderOutcome {
    /// Consume this outcome and return the active [`LiveMessage`].
    #[must_use]
    pub fn live_message(self) -> LiveMessage {
        match self {
            Self::Updated(msg) | Self::NotModified(msg) => msg,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ButtonOrigin {
    Window,
    Widget,
    BuiltInNav,
}

fn validate_action_id(
    window_id: &str,
    button_text: &str,
    action_id: &str,
    origin: ButtonOrigin,
) -> Result<(), RenderError> {
    let invalid = |reason: &'static str| RenderError::InvalidButton {
        window: window_id.to_owned(),
        button: button_text.to_owned(),
        action_id: action_id.to_owned(),
        reason,
    };

    if action_id.is_empty() {
        return Err(invalid("action id must not be empty"));
    }

    match origin {
        ButtonOrigin::Window => {
            if action_id == "w" || action_id.starts_with(WIDGET_ACTION_PREFIX) {
                return Err(invalid(
                    "action id 'w' and prefix 'w:' are reserved for widgets",
                ));
            }
            if action_id == "n" || action_id.starts_with(NAV_ACTION_PREFIX) {
                return Err(invalid(
                    "action id 'n' and prefix 'n:' are reserved for built-in navigation",
                ));
            }
            if action_id.contains(':') || action_id.contains('@') {
                return Err(invalid("window action id must not contain ':' or '@'"));
            }
        }
        ButtonOrigin::Widget => {
            let Some(rest) = action_id.strip_prefix(WIDGET_ACTION_PREFIX) else {
                return Err(invalid("widget action id must start with 'w:'"));
            };
            let Some((widget_id, cmd)) = rest.split_once(':') else {
                return Err(invalid(
                    "widget action id must have the form 'w:<widget_id>:<cmd>'",
                ));
            };
            if widget_id.is_empty()
                || cmd.is_empty()
                || widget_id.contains('@')
                || cmd.contains(':')
                || cmd.contains('@')
            {
                return Err(invalid(
                    "widget id and command must be non-empty and must not contain ':' or '@'",
                ));
            }
        }
        ButtonOrigin::BuiltInNav => {
            if action_id != "n" {
                return Err(invalid("built-in navigation action id must be 'n'"));
            }
        }
    }

    Ok(())
}

fn pack_scoped_button(
    scope: CallbackScope<'_>,
    origin: ButtonOrigin,
    button_text: &str,
    action_id: &str,
    arg: Option<&str>,
) -> Result<String, RenderError> {
    validate_action_id(scope.window_id, button_text, action_id, origin)?;
    let data = scope.format_data(action_id, arg);
    let bytes = data.len();
    if bytes > TELEGRAM_MAX_CALLBACK_DATA_BYTES {
        return Err(RenderError::CallbackDataTooLong {
            window: scope.window_id.to_owned(),
            button: button_text.to_owned(),
            action_id: action_id.to_owned(),
            bytes,
        });
    }
    Ok(data)
}

/// Validate and pack one window-authored button's callback payload with `@<rev>`.
pub fn pack_button_callback(
    dialog_id: &str,
    window_id: &str,
    revision: u64,
    button_text: &str,
    action_id: &str,
    arg: Option<&str>,
) -> Result<String, RenderError> {
    CallbackScope::new(dialog_id, window_id, revision).pack_window_button(
        button_text,
        action_id,
        arg,
    )
}

/// Validate and pack one widget-authored button's callback payload with `@<rev>`.
pub fn pack_widget_button_callback(
    scope: CallbackScope<'_>,
    button_text: &str,
    action_id: &str,
    arg: Option<&str>,
) -> Result<String, RenderError> {
    scope.pack_widget_button(button_text, action_id, arg)
}

/// Build an [`InlineKeyboardMarkup`] from window-authored `buttons`, validating every button.
pub fn build_markup(
    dialog_id: &str,
    window_id: &str,
    revision: u64,
    buttons: &[Vec<DialogButton>],
) -> Result<Option<InlineKeyboardMarkup>, RenderError> {
    build_markup_with_widgets(
        CallbackScope::new(dialog_id, window_id, revision),
        buttons,
        &[],
    )
}

/// Build an [`InlineKeyboardMarkup`] keeping window-authored buttons and widget-authored rows
/// strictly separated for namespace validation.
pub fn build_markup_with_widgets(
    scope: CallbackScope<'_>,
    window_buttons: &[Vec<DialogButton>],
    widget_buttons: &[Vec<DialogButton>],
) -> Result<Option<InlineKeyboardMarkup>, RenderError> {
    if window_buttons.is_empty() && widget_buttons.is_empty() {
        return Ok(None);
    }
    let mut rows: Vec<Vec<InlineKeyboardButton>> =
        Vec::with_capacity(window_buttons.len() + widget_buttons.len());
    append_button_rows(scope, ButtonOrigin::Window, window_buttons, &mut rows)?;
    append_button_rows(scope, ButtonOrigin::Widget, widget_buttons, &mut rows)?;
    Ok(Some(InlineKeyboardMarkup::new(rows)))
}

fn append_button_rows(
    scope: CallbackScope<'_>,
    origin: ButtonOrigin,
    source: &[Vec<DialogButton>],
    out: &mut Vec<Vec<InlineKeyboardButton>>,
) -> Result<(), RenderError> {
    for row in source {
        let mut built_row = Vec::with_capacity(row.len());
        for btn in row {
            built_row.push(build_button(scope, origin, btn)?);
        }
        out.push(built_row);
    }
    Ok(())
}

fn build_button(
    scope: CallbackScope<'_>,
    origin: ButtonOrigin,
    button: &DialogButton,
) -> Result<InlineKeyboardButton, RenderError> {
    match button {
        DialogButton::Action { text, action_id } => {
            let data = pack_scoped_button(scope, origin, text, action_id, None)?;
            let bytes = data.len();
            inline_raw_callback(text.clone(), data).map_err(|_| RenderError::CallbackDataTooLong {
                window: scope.window_id.to_owned(),
                button: text.clone(),
                action_id: action_id.clone(),
                bytes,
            })
        }
        DialogButton::ActionArg {
            text,
            action_id,
            arg,
        } => {
            let data = pack_scoped_button(scope, origin, text, action_id, Some(arg))?;
            let bytes = data.len();
            inline_raw_callback(text.clone(), data).map_err(|_| RenderError::CallbackDataTooLong {
                window: scope.window_id.to_owned(),
                button: text.clone(),
                action_id: action_id.clone(),
                bytes,
            })
        }
        DialogButton::Url { text, url } => Ok(inline_url(text.clone(), url.clone())),
        DialogButton::WebApp { text, url } => Ok(inline_web_app(text.clone(), url.clone())),
        DialogButton::Noop { text } => Ok(inline_copy_text(text.clone(), text.clone())),
        DialogButton::Back { text } => build_nav_button(scope, text, "back"),
        DialogButton::Goto { text, target, .. } => {
            if target.is_empty()
                || target.contains(':')
                || target.contains('.')
                || target.contains('@')
            {
                return Err(RenderError::InvalidButton {
                    window: scope.window_id.to_owned(),
                    button: text.clone(),
                    action_id: format!("n:to:{target}"),
                    reason: "goto target must be non-empty and must not contain ':', '.', or '@'",
                });
            }
            build_nav_button(scope, text, &format!("to:{target}"))
        }
        DialogButton::StartSub { text, sub_id, .. } => {
            if sub_id.is_empty()
                || sub_id.contains(':')
                || sub_id.contains('.')
                || sub_id.contains('@')
            {
                return Err(RenderError::InvalidButton {
                    window: scope.window_id.to_owned(),
                    button: text.clone(),
                    action_id: format!("n:sub:{sub_id}"),
                    reason: "subdialog id must be non-empty and must not contain ':', '.', or '@'",
                });
            }
            build_nav_button(scope, text, &format!("sub:{sub_id}"))
        }
        DialogButton::Done { text, .. } => build_nav_button(scope, text, "done"),
    }
}

fn build_nav_button(
    scope: CallbackScope<'_>,
    text: &str,
    nav_token: &str,
) -> Result<InlineKeyboardButton, RenderError> {
    let data = pack_scoped_button(scope, ButtonOrigin::BuiltInNav, text, "n", Some(nav_token))?;
    let bytes = data.len();
    inline_raw_callback(text.to_owned(), data).map_err(|_| RenderError::CallbackDataTooLong {
        window: scope.window_id.to_owned(),
        button: text.to_owned(),
        action_id: format!("n:{nav_token}"),
        bytes,
    })
}

/// Delivery strategy for replacing vs editing a live dialog message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderStrategy {
    /// Edit in place when message kind matches.
    EditWhenPossible,
    /// Force deleting the previous message (best-effort) and sending a fresh one.
    ForceResend,
}

/// Render `window` into the dialog's single live message using the edit-or-replace
/// delivery rules.
///
/// - `webhook_reply` is bypassed on every fresh `send*` call that needs a real `message_id`.
/// - `"message is not modified"` returns `Ok(RenderOutcome::NotModified(..))`.
/// - `"not found"` and `"can't be edited"` trigger exactly one replacement send.
/// - On `ForceResend` or `text <-> media` transition, `deleteMessage` runs best-effort
///   first; if the replacement send fails, [`RenderError::Api`] explicitly records
///   `active_message: None` when the old message was deleted/missing, or `Some(old)` when
///   deletion failed and the old message remains visible.
pub async fn render_window<A, D>(
    ctx: &DialogCtx<A, D>,
    current: Option<LiveMessage>,
    dialog_id: &str,
    window_id: &str,
    revision: u64,
    window: &RenderedWindow,
    strategy: RenderStrategy,
) -> Result<RenderOutcome, RenderError>
where
    A: DialogApi,
{
    render_window_with_widgets(
        ctx,
        current,
        CallbackScope::new(dialog_id, window_id, revision),
        window,
        &[],
        strategy,
    )
    .await
}

/// Render `window` plus separate widget-authored `widget_buttons` into the dialog's single
/// live message.
pub async fn render_window_with_widgets<A, D>(
    ctx: &DialogCtx<A, D>,
    current: Option<LiveMessage>,
    scope: CallbackScope<'_>,
    window: &RenderedWindow,
    widget_buttons: &[Vec<DialogButton>],
    strategy: RenderStrategy,
) -> Result<RenderOutcome, RenderError>
where
    A: DialogApi,
{
    let markup = build_markup_with_widgets(scope, &window.buttons, widget_buttons)?;
    let rendered_text = window.text.to_rendered_parse_mode();

    if strategy == RenderStrategy::ForceResend
        && let Some(prev) = current
    {
        return replace_live_message(
            ctx,
            prev,
            scope.window_id,
            window.media.as_ref(),
            &rendered_text,
            markup,
        )
        .await;
    }

    match (current, window.media.as_ref()) {
        (None, media) => {
            send_fresh(ctx, scope.window_id, media, &rendered_text, markup, None).await
        }
        (
            Some(
                prev @ LiveMessage {
                    kind: MessageKind::Text,
                    ..
                },
            ),
            None,
        ) => {
            let edit_res =
                edit_text_window(ctx, prev.message_id, &rendered_text, markup.clone()).await;
            finish_edit_attempt(
                ctx,
                scope.window_id,
                prev,
                None,
                &rendered_text,
                markup,
                edit_res,
            )
            .await
        }
        (
            Some(
                prev @ LiveMessage {
                    kind: MessageKind::Media,
                    ..
                },
            ),
            Some(media),
        ) => {
            let edit_res =
                edit_media_window(ctx, prev.message_id, media, &rendered_text, markup.clone())
                    .await;
            finish_edit_attempt(
                ctx,
                scope.window_id,
                prev,
                Some(media),
                &rendered_text,
                markup,
                edit_res,
            )
            .await
        }
        // Kind transition `text <-> media`: best-effort delete old message first, then send new.
        (Some(prev), media) => {
            replace_live_message(ctx, prev, scope.window_id, media, &rendered_text, markup).await
        }
    }
}

async fn replace_live_message<A: DialogApi, D>(
    ctx: &DialogCtx<A, D>,
    prev: LiveMessage,
    window_id: &str,
    media: Option<&DialogMedia>,
    rendered_text: &RenderedText,
    markup: Option<InlineKeyboardMarkup>,
) -> Result<RenderOutcome, RenderError> {
    let deleted = delete_best_effort(ctx, prev.message_id).await;
    let fallback_active = if deleted { None } else { Some(prev) };
    send_fresh(
        ctx,
        window_id,
        media,
        rendered_text,
        markup,
        fallback_active,
    )
    .await
}

async fn finish_edit_attempt<A: DialogApi, D>(
    ctx: &DialogCtx<A, D>,
    window_id: &str,
    prev: LiveMessage,
    media: Option<&DialogMedia>,
    rendered_text: &RenderedText,
    markup: Option<InlineKeyboardMarkup>,
    edit_result: Result<i64, A::Error>,
) -> Result<RenderOutcome, RenderError> {
    let kind = if media.is_some() {
        MessageKind::Media
    } else {
        MessageKind::Text
    };
    match edit_result {
        Ok(new_id) => Ok(RenderOutcome::Updated(
            LiveMessage::new(new_id, kind).with_chat_id(ctx.target.chat_id.clone()),
        )),
        Err(err) if err.is_message_not_modified() => Ok(RenderOutcome::NotModified(prev)),
        Err(err) if err.is_message_not_found() => {
            send_fresh(ctx, window_id, media, rendered_text, markup, None).await
        }
        Err(err) if err.is_message_cant_be_edited() => {
            send_fresh(ctx, window_id, media, rendered_text, markup, Some(prev)).await
        }
        Err(err) => Err(RenderError::Api {
            window: window_id.to_owned(),
            message: err.to_string(),
            active_message: Some(prev),
        }),
    }
}

/// Remove the inline keyboard from `message_id` when a dialog finishes or cancels.
pub async fn remove_keyboard<A, D>(ctx: &DialogCtx<A, D>, message_id: i64) -> Result<(), A::Error>
where
    A: DialogApi,
{
    let target = EditTarget::ChatMessage(MessageBinding::new(ctx.target.clone(), message_id));
    let req = apply_edit_markup_target(EditMessageReplyMarkup::new(), &target);
    let _ = ctx.api.edit_message_reply_markup(req).await?;
    Ok(())
}

enum CallbackAnswerStyle {
    Silent,
    Toast(String),
    Alert(String),
}

async fn answer_callback_with<A: DialogApi, D>(
    ctx: &DialogCtx<A, D>,
    style: CallbackAnswerStyle,
) -> Result<bool, A::Error> {
    let Some(cb_id) = ctx.callback_query_id.as_deref() else {
        return Ok(false);
    };
    let Some(claim) = ctx.scope.try_claim_callback_answer_guard(cb_id) else {
        return Ok(false);
    };
    let req = match style {
        CallbackAnswerStyle::Silent => AnswerCallbackQuery::new(cb_id.to_owned()).show_alert(false),
        CallbackAnswerStyle::Toast(text) => AnswerCallbackQuery::new(cb_id.to_owned())
            .text(text)
            .show_alert(false),
        CallbackAnswerStyle::Alert(text) => AnswerCallbackQuery::new(cb_id.to_owned())
            .text(text)
            .show_alert(true),
    };
    match ctx.api.answer_callback_query(req).await {
        Ok(answered) => {
            claim.commit();
            Ok(answered)
        }
        Err(err) => {
            // Definite API/validation rejections roll back the claim on drop so a retry or
            // fallback handler can still answer; ambiguous transport outcomes stay committed.
            if !err.is_definite_error() {
                claim.commit();
            }
            Err(err)
        }
    }
}

/// Answer the active callback query with a short toast strip (`show_alert: false`),
/// claiming the single per-turn answer slot in [`relega_core::scope::TurnScope`].
pub async fn answer_toast<A, D>(
    ctx: &DialogCtx<A, D>,
    text: impl Into<String>,
) -> Result<bool, A::Error>
where
    A: DialogApi,
{
    answer_callback_with(ctx, CallbackAnswerStyle::Toast(text.into())).await
}

/// Answer the active callback query with a modal alert (`show_alert: true`),
/// claiming the single per-turn answer slot in [`relega_core::scope::TurnScope`].
pub async fn answer_alert<A, D>(
    ctx: &DialogCtx<A, D>,
    text: impl Into<String>,
) -> Result<bool, A::Error>
where
    A: DialogApi,
{
    answer_callback_with(ctx, CallbackAnswerStyle::Alert(text.into())).await
}

/// Automatically answer the active callback query quietly once per turn unless
/// user code (`answer_toast` / `answer_alert`) already answered it.
pub async fn answer_callback_once<A, D>(ctx: &DialogCtx<A, D>) -> Result<bool, A::Error>
where
    A: DialogApi,
{
    answer_callback_with(ctx, CallbackAnswerStyle::Silent).await
}

/// Best-effort `deleteMessage`; returns `true` when deleted OR already absent (`not found`).
async fn delete_best_effort<A: DialogApi, D>(ctx: &DialogCtx<A, D>, message_id: i64) -> bool {
    let req = DeleteMessage::new(ctx.target.chat_id.clone(), message_id);
    match ctx.api.delete_message(req).await {
        Ok(deleted) => deleted,
        Err(err) => err.is_message_not_found(),
    }
}

async fn send_fresh<A: DialogApi, D>(
    ctx: &DialogCtx<A, D>,
    window_id: &str,
    media: Option<&DialogMedia>,
    rendered_text: &RenderedText,
    markup: Option<InlineKeyboardMarkup>,
    active_on_failure: Option<LiveMessage>,
) -> Result<RenderOutcome, RenderError> {
    // Fresh sends require the real Telegram `message_id`, so bypass webhook reply.
    let _bypass = ctx.scope.bypass_webhook_reply();
    let (sent, kind) = match media {
        None => {
            let mut req = apply_send_message_target(
                SendMessage::new(ctx.target.chat_id.clone(), String::new()),
                &ctx.target,
            );
            req = apply_rendered_to_send(req, rendered_text);
            if let Some(kb) = markup {
                req = req.reply_markup(ReplyMarkup::from(kb));
            }
            let sent = ctx
                .api
                .send_message(req)
                .await
                .map_err(|err| RenderError::Api {
                    window: window_id.to_owned(),
                    message: err.to_string(),
                    active_message: active_on_failure,
                })?;
            (sent, MessageKind::Text)
        }
        Some(media) => {
            let sent = send_media_request(ctx, media, rendered_text, markup)
                .await
                .map_err(|err| RenderError::Api {
                    window: window_id.to_owned(),
                    message: err.to_string(),
                    active_message: active_on_failure,
                })?;
            (sent, MessageKind::Media)
        }
    };
    Ok(RenderOutcome::Updated(
        LiveMessage::new(sent.message_id, kind).with_chat_id(ctx.target.chat_id.clone()),
    ))
}

struct ExtractedCaption {
    caption: Option<String>,
    parse_mode: Option<String>,
    caption_entities: Option<Vec<MessageEntity>>,
}

trait MediaSendTarget {
    fn apply_media_target(
        &mut self,
        target: &ChatTarget,
        caption: ExtractedCaption,
        reply_markup: Option<ReplyMarkup>,
    );
}

macro_rules! impl_media_send_target {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl MediaSendTarget for $ty {
                fn apply_media_target(
                    &mut self,
                    target: &ChatTarget,
                    caption: ExtractedCaption,
                    reply_markup: Option<ReplyMarkup>,
                ) {
                    self.message_thread_id = target.message_thread_id;
                    self.direct_messages_topic_id = target.direct_messages_topic_id;
                    self.business_connection_id
                        .clone_from(&target.business_connection_id);
                    self.caption = caption.caption;
                    self.parse_mode = caption.parse_mode;
                    self.caption_entities = caption.caption_entities;
                    self.reply_markup = reply_markup;
                }
            }
        )+
    };
}

impl_media_send_target!(SendPhoto, SendVideo, SendAnimation, SendDocument);

async fn send_media_request<A: DialogApi, D>(
    ctx: &DialogCtx<A, D>,
    media: &DialogMedia,
    rendered_text: &RenderedText,
    markup: Option<InlineKeyboardMarkup>,
) -> Result<Message, A::Error> {
    let caption = extract_caption(rendered_text);
    let reply_markup = markup.map(ReplyMarkup::from);

    match media {
        DialogMedia::Photo { media, has_spoiler } => {
            let mut req = SendPhoto::new(ctx.target.chat_id.clone(), media.clone());
            req.apply_media_target(&ctx.target, caption, reply_markup);
            if *has_spoiler {
                req.has_spoiler = Some(true);
            }
            ctx.api.send_photo(req).await
        }
        DialogMedia::Video { media, has_spoiler } => {
            let mut req = SendVideo::new(ctx.target.chat_id.clone(), media.clone());
            req.apply_media_target(&ctx.target, caption, reply_markup);
            if *has_spoiler {
                req.has_spoiler = Some(true);
            }
            ctx.api.send_video(req).await
        }
        DialogMedia::Animation { media } => {
            let mut req = SendAnimation::new(ctx.target.chat_id.clone(), media.clone());
            req.apply_media_target(&ctx.target, caption, reply_markup);
            ctx.api.send_animation(req).await
        }
        DialogMedia::Document { media } => {
            let mut req = SendDocument::new(ctx.target.chat_id.clone(), media.clone());
            req.apply_media_target(&ctx.target, caption, reply_markup);
            ctx.api.send_document(req).await
        }
    }
}

async fn edit_text_window<A: DialogApi, D>(
    ctx: &DialogCtx<A, D>,
    message_id: i64,
    rendered_text: &RenderedText,
    markup: Option<InlineKeyboardMarkup>,
) -> Result<i64, A::Error> {
    let target = EditTarget::ChatMessage(MessageBinding::new(ctx.target.clone(), message_id));
    let mut req = apply_edit_text_target(EditMessageText::new(), &target);
    req = apply_rendered_to_edit(req, rendered_text);
    if let Some(kb) = markup {
        req = req.reply_markup(kb);
    }
    let edited = ctx.api.edit_message_text(req).await?;
    Ok(edited_message_id(edited, message_id))
}

async fn edit_media_window<A: DialogApi, D>(
    ctx: &DialogCtx<A, D>,
    message_id: i64,
    media: &DialogMedia,
    rendered_text: &RenderedText,
    markup: Option<InlineKeyboardMarkup>,
) -> Result<i64, A::Error> {
    let caption = extract_caption(rendered_text);
    let input_media = build_input_media(media, caption);
    let mut req = EditMessageMedia::new(input_media)
        .chat_id(ctx.target.chat_id.clone())
        .message_id(message_id);
    req.business_connection_id
        .clone_from(&ctx.target.business_connection_id);
    if let Some(kb) = markup {
        req = req.reply_markup(kb);
    }
    let edited = ctx.api.edit_message_media(req).await?;
    Ok(edited_message_id(edited, message_id))
}

fn edited_message_id(edited: MessageOrBoolean, fallback_id: i64) -> i64 {
    match edited {
        MessageOrBoolean::Message(msg) => msg.message_id,
        MessageOrBoolean::Boolean(_) => fallback_id,
    }
}

fn extract_caption(rendered: &RenderedText) -> ExtractedCaption {
    match rendered {
        RenderedText::ParseMode { text, parse_mode } if !text.is_empty() => ExtractedCaption {
            caption: Some(text.clone()),
            parse_mode: Some(parse_mode.as_str().to_owned()),
            caption_entities: None,
        },
        RenderedText::Entities { text, entities } if !text.is_empty() => ExtractedCaption {
            caption: Some(text.clone()),
            parse_mode: None,
            caption_entities: Some(entities.clone()),
        },
        _ => ExtractedCaption {
            caption: None,
            parse_mode: None,
            caption_entities: None,
        },
    }
}

fn build_input_media(media: &DialogMedia, caption: ExtractedCaption) -> InputMedia {
    match media {
        DialogMedia::Photo { media, has_spoiler } => {
            let mut m = InputMediaPhoto::new(media.clone());
            m.caption = caption.caption;
            m.parse_mode = caption.parse_mode;
            m.caption_entities = caption.caption_entities;
            if *has_spoiler {
                m.has_spoiler = Some(true);
            }
            InputMedia::Photo(Box::new(m))
        }
        DialogMedia::Video { media, has_spoiler } => {
            let mut m = InputMediaVideo::new(media.clone());
            m.caption = caption.caption;
            m.parse_mode = caption.parse_mode;
            m.caption_entities = caption.caption_entities;
            if *has_spoiler {
                m.has_spoiler = Some(true);
            }
            InputMedia::Video(Box::new(m))
        }
        DialogMedia::Animation { media } => {
            let mut m = InputMediaAnimation::new(media.clone());
            m.caption = caption.caption;
            m.parse_mode = caption.parse_mode;
            m.caption_entities = caption.caption_entities;
            InputMedia::Animation(Box::new(m))
        }
        DialogMedia::Document { media } => {
            let mut m = InputMediaDocument::new(media.clone());
            m.caption = caption.caption;
            m.parse_mode = caption.parse_mode;
            m.caption_entities = caption.caption_entities;
            InputMedia::Document(Box::new(m))
        }
    }
}
