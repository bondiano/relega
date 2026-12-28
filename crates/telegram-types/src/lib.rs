//! Pure Telegram Bot API data types, serde codecs, and spec metadata for Relega.
//!
//! This crate has no async runtime, HTTP client, web framework, or database dependencies.
//! Model definitions, method idempotency tables, and update-kind metadata are generated from
//! the vendored specification (`codegen/telegram/api.json`) via `cargo relega codegen`.

#![no_std]

extern crate alloc;

mod codec;
mod generated;
mod primitives;
pub mod target;

pub use generated::method_info;
pub use generated::types as model;
pub use generated::update_info;
pub use primitives::{ChatId, ParseMode, RenderedText, TaggedVariant, TelegramEnvironment};
