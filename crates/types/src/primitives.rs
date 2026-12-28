//! Hand-written domain primitives shared across generated Telegram Bot API types.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use serde::{Deserialize, Serialize};

use crate::model::MessageEntity;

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

/// Telegram Bot API environment (production vs test DC servers).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelegramEnvironment {
    /// Production Telegram servers (`https://api.telegram.org/bot<token>/<method>`).
    #[default]
    Production,
    /// Telegram test DC servers (`https://api.telegram.org/bot<token>/test/<method>`).
    Test,
}

impl TelegramEnvironment {
    /// Wire label for diagnostics and serialization (`"production"` or `"test"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Production => "production",
            Self::Test => "test",
        }
    }

    /// Returns `true` when targeting Telegram's test DC environment.
    #[must_use]
    pub const fn is_test(self) -> bool {
        matches!(self, Self::Test)
    }
}

impl fmt::Display for TelegramEnvironment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Telegram Bot API text parse mode (`"HTML"`, `"MarkdownV2"`, `"Markdown"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ParseMode {
    /// Telegram HTML formatting (`"HTML"`).
    #[serde(rename = "HTML")]
    Html,
    /// Telegram `MarkdownV2` formatting (`"MarkdownV2"`).
    #[serde(rename = "MarkdownV2")]
    MarkdownV2,
    /// Legacy Telegram Markdown formatting (`"Markdown"`).
    #[serde(rename = "Markdown")]
    Markdown,
}

impl ParseMode {
    /// Exact Bot API wire string for this parse mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Html => "HTML",
            Self::MarkdownV2 => "MarkdownV2",
            Self::Markdown => "Markdown",
        }
    }
}

impl fmt::Display for ParseMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Output of rendering structured text, enforcing at the type level that Bot API
/// `parse_mode` markup and positional `entities` are mutually exclusive.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RenderedText {
    /// Escaped/formatted wire text paired with a Bot API `parse_mode` (zero `entities`).
    ParseMode {
        /// Encoded text string.
        text: String,
        /// Matching Bot API parse mode.
        parse_mode: ParseMode,
    },
    /// Raw unescaped text paired with exact UTF-16 [`MessageEntity`] spans (zero `parse_mode`).
    Entities {
        /// Plain unescaped text.
        text: String,
        /// Positional entities measured in UTF-16 code units.
        entities: Vec<MessageEntity>,
    },
}

impl RenderedText {
    /// Borrow the rendered text payload.
    #[must_use]
    pub fn text(&self) -> &str {
        match self {
            Self::ParseMode { text, .. } | Self::Entities { text, .. } => text.as_str(),
        }
    }

    /// Borrow the `parse_mode`, if this rendering uses parse-mode markup.
    #[must_use]
    pub const fn parse_mode(&self) -> Option<ParseMode> {
        match self {
            Self::ParseMode { parse_mode, .. } => Some(*parse_mode),
            Self::Entities { .. } => None,
        }
    }

    /// Borrow the entity list, if this rendering uses positional entities.
    #[must_use]
    pub fn entities(&self) -> Option<&[MessageEntity]> {
        match self {
            Self::Entities { entities, .. } => Some(entities.as_slice()),
            Self::ParseMode { .. } => None,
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

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec;

    use pretty_assertions::assert_eq;
    use serde_json::{from_str, to_string};

    use super::{MessageEntity, ParseMode, RenderedText};

    #[test]
    fn rendered_text_round_trips_through_serde_json() {
        let parse_mode = RenderedText::ParseMode {
            text: String::from("<b>Hello</b>"),
            parse_mode: ParseMode::Html,
        };
        let encoded_pm = to_string(&parse_mode).expect("serialize parse_mode");
        let decoded_pm: RenderedText = from_str(&encoded_pm).expect("deserialize parse_mode");
        assert_eq!(decoded_pm, parse_mode);

        let entities = RenderedText::Entities {
            text: String::from("Hello"),
            entities: vec![MessageEntity::new("bold", 0, 5)],
        };
        let encoded_ent = to_string(&entities).expect("serialize entities");
        let decoded_ent: RenderedText = from_str(&encoded_ent).expect("deserialize entities");
        assert_eq!(decoded_ent, entities);
    }
}
