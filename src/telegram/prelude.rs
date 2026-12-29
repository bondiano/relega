//! Curated, self-contained prelude for everyday Relega Telegram bots.
//!
//! Import with `use relega::telegram::prelude::*;` to bring the neutral core primitives
//! together with Telegram routing matchers, keyboards, formatting, reply helpers, `Ctx`,
//! client execution primitives, and enabled `reqwest`/`tokio`/`flow`/`dialog`/`i18n`
//! integrations into scope without polluting your namespace with generated model names.

pub use crate::core::prelude::*;

pub use relega_core::extensions::{ChatExt, CommunityEvent, MessageExt, UserExt};
pub use relega_core::format::{
    MessageTextExt, StyledText, blockquote, bold, code, expandable_blockquote, italic, link, pre,
    spoiler, strikethrough, underline,
};
pub use relega_core::keyboard::{
    CallbackCodec, CallbackData, InlineKeyboard, KeyboardError, Pagination, ReplyKeyboard,
    inline_callback, inline_callback_data, inline_url, text_button,
};
pub use relega_core::metadata::CommandSyncConfig;
pub use relega_core::rich::{RichMessage, callback_button, url_button};
pub use relega_core::router::{
    Callback, ChatMemberTransitions, Command, DeepLinkStart, Photo, Text, bot_commands,
    bot_commands_for, callback, callback_codec, callback_data, callback_prefix, callback_query,
    channel, chat_member_transition, command, command_args, command_for, deep_link_start, exact,
    group, my_chat_member_transition, on_message, photo, prefix, private, supergroup, text,
    text as match_text,
};
#[cfg(feature = "regex")]
pub use relega_core::router::{RegexMatch, regex};
pub use relega_core::session::{SessionKey, by_chat, by_chat_and_sender, by_user};
pub use relega_core::text;
pub use relega_core::update::UpdateView;
pub use relega_macros::CallbackData;

#[cfg(feature = "std")]
pub use relega_telegram_client::DynClient;
pub use relega_telegram_client::chat_action::ChatAction;
#[cfg(feature = "std")]
pub use relega_telegram_client::middleware::{CallbackAnswerTracker, ClientDefaults, GetMeCache};
pub use relega_telegram_client::requests::{
    AnswerCallbackQuery, CopyMessage, DeleteMessage, EditMessageReplyMarkup, EditMessageText,
    GetMe, SendChatAction, SendDocument, SendMessage, SendMessageDraft, SendPhoto, SendRichMessage,
    SendRichMessageDraft,
};
pub use relega_telegram_client::{
    Album, Client, ClientError, Execute, FileSource, InputFile, Request,
};
#[cfg(feature = "reqwest")]
pub use relega_telegram_reqwest::{Telegram, telegram};
pub use relega_telegram_types::model::{InlineKeyboardMarkup, Message, Update, User};
pub use relega_telegram_types::target::{CallbackTarget, ChatTarget, EditTarget, ReplyTarget};
pub use relega_telegram_types::{ChatId, ParseMode, RenderedText, TelegramEnvironment};
#[cfg(feature = "tokio")]
pub use relega_tokio::{
    HandlerChatActionExt, WithChatAction, shutdown_signal, with_chat_action, with_typing,
};

#[cfg(feature = "dialog")]
pub use relega_flow::dialog::types::{DialogAction, DialogButton, DialogCtx, RenderedWindow};
#[cfg(feature = "dialog")]
pub use relega_flow::dialog::{
    Dialog, DialogApp, DialogBuilder, DialogEnv, DialogForm, DialogHandle, DialogInput,
    DialogPlugin, DialogSpec, FormDialog, Nav, RadioChoice, Window, dialog,
};
#[cfg(feature = "flow")]
pub use relega_flow::{
    Flow, FlowAction, FlowBuilder, FlowEngine, FlowError, FlowOutcome, FlowPlugin, FlowRegistry,
    FlowRegistryPlugin, FlowStep, StepId, TelegramFlowCtx,
};

#[cfg(feature = "fluent")]
pub use relega_i18n::FluentCatalog;
#[cfg(feature = "i18n")]
pub use relega_i18n::{Catalog, I18nError};

#[cfg(feature = "std")]
pub use super::business::{Business, BusinessConnections, BusinessConnectionsPlugin};
#[cfg(feature = "std")]
pub use super::command_args::{
    CommandUsageLayer, command_usage_layer, command_usage_layer_on, default_command_usage_layer,
    default_command_usage_layer_on, usage_reply,
};
#[cfg(feature = "std")]
pub use super::ctx::{BotError, BotResult, Ctx, CtxError, OutgoingText};
#[cfg(feature = "std")]
pub use super::reply::{
    AnswerOnError, AutoCallbackAnswer, AutoCallbackAnswerPlugin, CallbackAnswerLayer,
    answer_alert_scoped, answer_callback_once, answer_quietly_scoped, answer_toast_scoped,
    auto_callback_answer, auto_callback_answer_on, callback_answer_layer,
};
#[cfg(feature = "tokio")]
pub use super::runner::{HandlerActionExt, PollingApp, SessionScope, run_polling_program};
#[cfg(all(feature = "tokio", feature = "reqwest"))]
pub use super::runner::{
    polling, polling_from_env, polling_from_env_with_session, polling_with_session,
};
pub use super::text_scene::{text_scene, text_scene_with};
#[cfg(feature = "std")]
pub use super::wait_choice::ChoicePrompt;
