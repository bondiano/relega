//! Hand-written domain primitives shared across generated Telegram Bot API types.

use alloc::borrow::ToOwned;
use alloc::string::String;
use core::fmt;

use serde::{Deserialize, Serialize};

/// Target Telegram chat identifier or public channel username (`@channelusername`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ChatId {
    /// Numeric Telegram chat identifier (positive for private chats, negative for groups/channels).
    Id(i64),
    /// Public channel username such as `"@relega_news"`.
    Username(String),
}

impl From<i64> for ChatId {
    fn from(id: i64) -> Self {
        Self::Id(id)
    }
}

impl From<String> for ChatId {
    fn from(username: String) -> Self {
        Self::Username(username)
    }
}

impl From<&str> for ChatId {
    fn from(username: &str) -> Self {
        Self::Username(username.to_owned())
    }
}

impl fmt::Display for ChatId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Id(id) => write!(f, "{id}"),
            Self::Username(username) => f.write_str(username),
        }
    }
}

/// Constant discriminator metadata for Bot API union subtype structs.
///
/// Implemented by generated subtype structs whose wire JSON representation includes a fixed
/// tag field (such as `type = "photo"` or `status = "creator"`).
pub trait TaggedVariant {
    /// JSON field name carrying the discriminator tag (`"type"`, `"status"`, or `"source"`).
    const TAG_KEY: &'static str;

    /// Constant wire string value expected for this variant.
    const TAG_VALUE: &'static str;
}
