//! Telegram Bot API 10.5 channel facade.
//!
//! Import `use relega::telegram::prelude::*;` when building multi-channel bots
//! that combine Telegram with Discord or Web adapters in the same crate.

#[cfg(feature = "std")]
pub use crate::business;
#[cfg(feature = "std")]
pub use crate::command_args;
#[cfg(feature = "std")]
pub use crate::ctx::{self, BotError, BotResult, Ctx, CtxError, OutgoingText};
#[cfg(feature = "std")]
pub use crate::deep_link_api;
pub use crate::prelude;
#[cfg(feature = "std")]
pub use crate::reply;
#[cfg(feature = "tokio")]
pub use crate::runner::{self, HandlerActionExt, PollingApp, SessionScope, run_polling_program};
#[cfg(all(feature = "tokio", feature = "reqwest"))]
pub use crate::runner::{
    polling, polling_from_env, polling_from_env_with_session, polling_with_session,
};
pub use crate::text_scene::{text_scene, text_scene_with};
#[cfg(feature = "std")]
pub use crate::wait_choice::ChoicePrompt;

pub use relega_core::{
    Error, album, deep_link, extensions, format, keyboard, parse_allowed_updates, reactions, rich,
    roles, session, text, update,
};
pub use relega_telegram_client as client;
#[cfg(feature = "std")]
pub use relega_telegram_client::DynClient;
#[cfg(feature = "reqwest")]
pub use relega_telegram_reqwest::{
    ReqwestTransport, Telegram, TransportError as ReqwestError, telegram as client_from_token,
};
pub use relega_telegram_types as types;
pub use relega_telegram_types::method_info::BOT_API_VERSION;
pub use relega_telegram_types::{
    ChatId, ParseMode, RenderedText, TaggedVariant, TelegramEnvironment, method_info, model,
    target, update_info,
};
#[cfg(feature = "ureq")]
pub use relega_telegram_ureq::{
    Telegram as SyncTelegram, TransportError as UreqError, UreqTransport, telegram as sync_client,
};
#[cfg(feature = "webapp")]
pub use relega_telegram_webapp as webapp;
