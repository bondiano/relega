//! Telegram Bot API data types generated from `codegen/telegram/api.json` (Bot API 10.5).
//!
//! Do not edit by hand — run `cargo relega codegen` to regenerate.
#![allow(clippy::doc_markdown)]
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use serde_json::{Value, from_value};

use crate::codec::{
    InlineQueryDispatch, InputMessageContentDispatch, MaybeInaccessibleDispatch, RichTextDispatch,
    TaggedDispatch, deserialize_inline_query_result, deserialize_input_message_content,
    deserialize_maybe_inaccessible, deserialize_rich_text, deserialize_tagged_union,
    serialize_with_tag,
};
use crate::primitives::{ChatId, TaggedVariant};

/// This object describes the way a background is filled based on the selected colors. Currently, it can be one of - BackgroundFillSolid - BackgroundFillGradient - BackgroundFillFreeformGradient
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackgroundFill {
    /// `BackgroundFillSolid` variant (`type = "solid"`).
    Solid(BackgroundFillSolid),
    /// `BackgroundFillGradient` variant (`type = "gradient"`).
    Gradient(BackgroundFillGradient),
    /// `BackgroundFillFreeformGradient` variant (`type = "freeform_gradient"`).
    FreeformGradient(BackgroundFillFreeformGradient),
}

impl Serialize for BackgroundFill {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Solid(inner) => serialize_with_tag("type", "solid", inner, serializer),
            Self::Gradient(inner) => serialize_with_tag("type", "gradient", inner, serializer),
            Self::FreeformGradient(inner) => {
                serialize_with_tag("type", "freeform_gradient", inner, serializer)
            }
        }
    }
}

impl<'de> TaggedDispatch<'de> for BackgroundFill {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "solid" => BackgroundFillSolid::deserialize(deserializer).map(Self::Solid),
            "gradient" => BackgroundFillGradient::deserialize(deserializer).map(Self::Gradient),
            "freeform_gradient" => BackgroundFillFreeformGradient::deserialize(deserializer)
                .map(Self::FreeformGradient),
            other => Err(de::Error::custom(format!(
                "unknown BackgroundFill type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for BackgroundFill {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes the type of a background. Currently, it can be one of - BackgroundTypeFill - BackgroundTypeWallpaper - BackgroundTypePattern - BackgroundTypeChatTheme
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackgroundType {
    /// `BackgroundTypeFill` variant (`type = "fill"`).
    Fill(BackgroundTypeFill),
    /// `BackgroundTypeWallpaper` variant (`type = "wallpaper"`).
    Wallpaper(Box<BackgroundTypeWallpaper>),
    /// `BackgroundTypePattern` variant (`type = "pattern"`).
    Pattern(Box<BackgroundTypePattern>),
    /// `BackgroundTypeChatTheme` variant (`type = "chat_theme"`).
    ChatTheme(BackgroundTypeChatTheme),
}

impl Serialize for BackgroundType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Fill(inner) => serialize_with_tag("type", "fill", inner, serializer),
            Self::Wallpaper(inner) => {
                serialize_with_tag("type", "wallpaper", inner.as_ref(), serializer)
            }
            Self::Pattern(inner) => {
                serialize_with_tag("type", "pattern", inner.as_ref(), serializer)
            }
            Self::ChatTheme(inner) => serialize_with_tag("type", "chat_theme", inner, serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for BackgroundType {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "fill" => BackgroundTypeFill::deserialize(deserializer).map(Self::Fill),
            "wallpaper" => BackgroundTypeWallpaper::deserialize(deserializer)
                .map(|v| Self::Wallpaper(Box::new(v))),
            "pattern" => {
                BackgroundTypePattern::deserialize(deserializer).map(|v| Self::Pattern(Box::new(v)))
            }
            "chat_theme" => BackgroundTypeChatTheme::deserialize(deserializer).map(Self::ChatTheme),
            other => Err(de::Error::custom(format!(
                "unknown BackgroundType type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for BackgroundType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object represents the scope to which bot commands are applied. Currently, the following 7 scopes are supported: - BotCommandScopeDefault - BotCommandScopeAllPrivateChats - BotCommandScopeAllGroupChats - BotCommandScopeAllChatAdministrators - BotCommandScopeChat - BotCommandScopeChatAdministrators - BotCommandScopeChatMember
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotCommandScope {
    /// `BotCommandScopeDefault` variant (`type = "default"`).
    Default(BotCommandScopeDefault),
    /// `BotCommandScopeAllPrivateChats` variant (`type = "all_private_chats"`).
    AllPrivateChats(BotCommandScopeAllPrivateChats),
    /// `BotCommandScopeAllGroupChats` variant (`type = "all_group_chats"`).
    AllGroupChats(BotCommandScopeAllGroupChats),
    /// `BotCommandScopeAllChatAdministrators` variant (`type = "all_chat_administrators"`).
    AllChatAdministrators(BotCommandScopeAllChatAdministrators),
    /// `BotCommandScopeChat` variant (`type = "chat"`).
    Chat(BotCommandScopeChat),
    /// `BotCommandScopeChatAdministrators` variant (`type = "chat_administrators"`).
    ChatAdministrators(BotCommandScopeChatAdministrators),
    /// `BotCommandScopeChatMember` variant (`type = "chat_member"`).
    ChatMember(BotCommandScopeChatMember),
}

impl Serialize for BotCommandScope {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Default(inner) => serialize_with_tag("type", "default", inner, serializer),
            Self::AllPrivateChats(inner) => {
                serialize_with_tag("type", "all_private_chats", inner, serializer)
            }
            Self::AllGroupChats(inner) => {
                serialize_with_tag("type", "all_group_chats", inner, serializer)
            }
            Self::AllChatAdministrators(inner) => {
                serialize_with_tag("type", "all_chat_administrators", inner, serializer)
            }
            Self::Chat(inner) => serialize_with_tag("type", "chat", inner, serializer),
            Self::ChatAdministrators(inner) => {
                serialize_with_tag("type", "chat_administrators", inner, serializer)
            }
            Self::ChatMember(inner) => serialize_with_tag("type", "chat_member", inner, serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for BotCommandScope {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "default" => BotCommandScopeDefault::deserialize(deserializer).map(Self::Default),
            "all_private_chats" => {
                BotCommandScopeAllPrivateChats::deserialize(deserializer).map(Self::AllPrivateChats)
            }
            "all_group_chats" => {
                BotCommandScopeAllGroupChats::deserialize(deserializer).map(Self::AllGroupChats)
            }
            "all_chat_administrators" => {
                BotCommandScopeAllChatAdministrators::deserialize(deserializer)
                    .map(Self::AllChatAdministrators)
            }
            "chat" => BotCommandScopeChat::deserialize(deserializer).map(Self::Chat),
            "chat_administrators" => BotCommandScopeChatAdministrators::deserialize(deserializer)
                .map(Self::ChatAdministrators),
            "chat_member" => {
                BotCommandScopeChatMember::deserialize(deserializer).map(Self::ChatMember)
            }
            other => Err(de::Error::custom(format!(
                "unknown BotCommandScope type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for BotCommandScope {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes the source of a chat boost. It can be one of - ChatBoostSourcePremium - ChatBoostSourceGiftCode - ChatBoostSourceGiveaway
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatBoostSource {
    /// `ChatBoostSourcePremium` variant (`source = "premium"`).
    Premium(Box<ChatBoostSourcePremium>),
    /// `ChatBoostSourceGiftCode` variant (`source = "gift_code"`).
    GiftCode(Box<ChatBoostSourceGiftCode>),
    /// `ChatBoostSourceGiveaway` variant (`source = "giveaway"`).
    Giveaway(Box<ChatBoostSourceGiveaway>),
}

impl Serialize for ChatBoostSource {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Premium(inner) => {
                serialize_with_tag("source", "premium", inner.as_ref(), serializer)
            }
            Self::GiftCode(inner) => {
                serialize_with_tag("source", "gift_code", inner.as_ref(), serializer)
            }
            Self::Giveaway(inner) => {
                serialize_with_tag("source", "giveaway", inner.as_ref(), serializer)
            }
        }
    }
}

impl<'de> TaggedDispatch<'de> for ChatBoostSource {
    const TAG_KEY: &'static str = "source";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "premium" => ChatBoostSourcePremium::deserialize(deserializer)
                .map(|v| Self::Premium(Box::new(v))),
            "gift_code" => ChatBoostSourceGiftCode::deserialize(deserializer)
                .map(|v| Self::GiftCode(Box::new(v))),
            "giveaway" => ChatBoostSourceGiveaway::deserialize(deserializer)
                .map(|v| Self::Giveaway(Box::new(v))),
            other => Err(de::Error::custom(format!(
                "unknown ChatBoostSource source: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for ChatBoostSource {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object contains information about one member of a chat. Currently, the following 6 types of chat members are supported: - ChatMemberOwner - ChatMemberAdministrator - ChatMemberMember - ChatMemberRestricted - ChatMemberLeft - ChatMemberBanned
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatMember {
    /// `ChatMemberOwner` variant (`status = "creator"`).
    Owner(Box<ChatMemberOwner>),
    /// `ChatMemberAdministrator` variant (`status = "administrator"`).
    Administrator(Box<ChatMemberAdministrator>),
    /// `ChatMemberMember` variant (`status = "member"`).
    Member(Box<ChatMemberMember>),
    /// `ChatMemberRestricted` variant (`status = "restricted"`).
    Restricted(Box<ChatMemberRestricted>),
    /// `ChatMemberLeft` variant (`status = "left"`).
    Left(Box<ChatMemberLeft>),
    /// `ChatMemberBanned` variant (`status = "kicked"`).
    Banned(Box<ChatMemberBanned>),
}

impl Serialize for ChatMember {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Owner(inner) => {
                serialize_with_tag("status", "creator", inner.as_ref(), serializer)
            }
            Self::Administrator(inner) => {
                serialize_with_tag("status", "administrator", inner.as_ref(), serializer)
            }
            Self::Member(inner) => {
                serialize_with_tag("status", "member", inner.as_ref(), serializer)
            }
            Self::Restricted(inner) => {
                serialize_with_tag("status", "restricted", inner.as_ref(), serializer)
            }
            Self::Left(inner) => serialize_with_tag("status", "left", inner.as_ref(), serializer),
            Self::Banned(inner) => {
                serialize_with_tag("status", "kicked", inner.as_ref(), serializer)
            }
        }
    }
}

impl<'de> TaggedDispatch<'de> for ChatMember {
    const TAG_KEY: &'static str = "status";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "creator" => {
                ChatMemberOwner::deserialize(deserializer).map(|v| Self::Owner(Box::new(v)))
            }
            "administrator" => ChatMemberAdministrator::deserialize(deserializer)
                .map(|v| Self::Administrator(Box::new(v))),
            "member" => {
                ChatMemberMember::deserialize(deserializer).map(|v| Self::Member(Box::new(v)))
            }
            "restricted" => ChatMemberRestricted::deserialize(deserializer)
                .map(|v| Self::Restricted(Box::new(v))),
            "left" => ChatMemberLeft::deserialize(deserializer).map(|v| Self::Left(Box::new(v))),
            "kicked" => {
                ChatMemberBanned::deserialize(deserializer).map(|v| Self::Banned(Box::new(v)))
            }
            other => Err(de::Error::custom(format!(
                "unknown ChatMember status: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for ChatMember {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes the theme of the screen for sharing a link to a user or a chat. Currently, it can be one of - ChatShareThemeEmoji - ChatShareThemeUniqueGift
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum ChatShareTheme {
    /// `ChatShareThemeEmoji` variant (`type = "emoji"`).
    Emoji(ChatShareThemeEmoji),
    /// `ChatShareThemeUniqueGift` variant (`type = "unique_gift"`).
    UniqueGift(Box<ChatShareThemeUniqueGift>),
}

impl Serialize for ChatShareTheme {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Emoji(inner) => serialize_with_tag("type", "emoji", inner, serializer),
            Self::UniqueGift(inner) => {
                serialize_with_tag("type", "unique_gift", inner.as_ref(), serializer)
            }
        }
    }
}

impl<'de> TaggedDispatch<'de> for ChatShareTheme {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        if tag == "emoji" {
            ChatShareThemeEmoji::deserialize(deserializer).map(Self::Emoji)
        } else if tag == "unique_gift" {
            ChatShareThemeUniqueGift::deserialize(deserializer)
                .map(|v| Self::UniqueGift(Box::new(v)))
        } else {
            Err(de::Error::custom(format!(
                "unknown ChatShareTheme type: {tag}"
            )))
        }
    }
}

impl<'de> Deserialize<'de> for ChatShareTheme {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes an emoji. Currently, it can be one of - EmojiTypeEmoji - EmojiTypeCustomEmoji
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmojiType {
    /// `EmojiTypeEmoji` variant (`type = "emoji"`).
    Emoji(EmojiTypeEmoji),
    /// `EmojiTypeCustomEmoji` variant (`type = "custom_emoji"`).
    CustomEmoji(EmojiTypeCustomEmoji),
}

impl Serialize for EmojiType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Emoji(inner) => serialize_with_tag("type", "emoji", inner, serializer),
            Self::CustomEmoji(inner) => {
                serialize_with_tag("type", "custom_emoji", inner, serializer)
            }
        }
    }
}

impl<'de> TaggedDispatch<'de> for EmojiType {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        if tag == "emoji" {
            EmojiTypeEmoji::deserialize(deserializer).map(Self::Emoji)
        } else if tag == "custom_emoji" {
            EmojiTypeCustomEmoji::deserialize(deserializer).map(Self::CustomEmoji)
        } else {
            Err(de::Error::custom(format!("unknown EmojiType type: {tag}")))
        }
    }
}

impl<'de> Deserialize<'de> for EmojiType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object represents one result of an inline query. Telegram clients currently support results of the following 20 types: - InlineQueryResultCachedAudio - InlineQueryResultCachedDocument - InlineQueryResultCachedGif - InlineQueryResultCachedMpeg4Gif - InlineQueryResultCachedPhoto - InlineQueryResultCachedSticker - InlineQueryResultCachedVideo - InlineQueryResultCachedVoice - InlineQueryResultArticle - InlineQueryResultAudio - InlineQueryResultContact - InlineQueryResultGame - InlineQueryResultDocument - InlineQueryResultGif - InlineQueryResultLocation - InlineQueryResultMpeg4Gif - InlineQueryResultPhoto - InlineQueryResultVenue - InlineQueryResultVideo - InlineQueryResultVoice Note: All URLs passed in inline query results will be available to end users and therefore must be assumed to be public.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum InlineQueryResult {
    /// `InlineQueryResultCachedAudio` inline query result (`type = "audio"`).
    CachedAudio(Box<InlineQueryResultCachedAudio>),
    /// `InlineQueryResultCachedDocument` inline query result (`type = "document"`).
    CachedDocument(Box<InlineQueryResultCachedDocument>),
    /// `InlineQueryResultCachedGif` inline query result (`type = "gif"`).
    CachedGif(Box<InlineQueryResultCachedGif>),
    /// `InlineQueryResultCachedMpeg4Gif` inline query result (`type = "mpeg4_gif"`).
    CachedMpeg4Gif(Box<InlineQueryResultCachedMpeg4Gif>),
    /// `InlineQueryResultCachedPhoto` inline query result (`type = "photo"`).
    CachedPhoto(Box<InlineQueryResultCachedPhoto>),
    /// `InlineQueryResultCachedSticker` inline query result (`type = "sticker"`).
    CachedSticker(Box<InlineQueryResultCachedSticker>),
    /// `InlineQueryResultCachedVideo` inline query result (`type = "video"`).
    CachedVideo(Box<InlineQueryResultCachedVideo>),
    /// `InlineQueryResultCachedVoice` inline query result (`type = "voice"`).
    CachedVoice(Box<InlineQueryResultCachedVoice>),
    /// `InlineQueryResultArticle` inline query result (`type = "article"`).
    Article(Box<InlineQueryResultArticle>),
    /// `InlineQueryResultAudio` inline query result (`type = "audio"`).
    Audio(Box<InlineQueryResultAudio>),
    /// `InlineQueryResultContact` inline query result (`type = "contact"`).
    Contact(Box<InlineQueryResultContact>),
    /// `InlineQueryResultGame` inline query result (`type = "game"`).
    Game(Box<InlineQueryResultGame>),
    /// `InlineQueryResultDocument` inline query result (`type = "document"`).
    Document(Box<InlineQueryResultDocument>),
    /// `InlineQueryResultGif` inline query result (`type = "gif"`).
    Gif(Box<InlineQueryResultGif>),
    /// `InlineQueryResultLocation` inline query result (`type = "location"`).
    Location(Box<InlineQueryResultLocation>),
    /// `InlineQueryResultMpeg4Gif` inline query result (`type = "mpeg4_gif"`).
    Mpeg4Gif(Box<InlineQueryResultMpeg4Gif>),
    /// `InlineQueryResultPhoto` inline query result (`type = "photo"`).
    Photo(Box<InlineQueryResultPhoto>),
    /// `InlineQueryResultVenue` inline query result (`type = "venue"`).
    Venue(Box<InlineQueryResultVenue>),
    /// `InlineQueryResultVideo` inline query result (`type = "video"`).
    Video(Box<InlineQueryResultVideo>),
    /// `InlineQueryResultVoice` inline query result (`type = "voice"`).
    Voice(Box<InlineQueryResultVoice>),
}

impl Serialize for InlineQueryResult {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::CachedAudio(inner) => {
                serialize_with_tag("type", "audio", inner.as_ref(), serializer)
            }
            Self::CachedDocument(inner) => {
                serialize_with_tag("type", "document", inner.as_ref(), serializer)
            }
            Self::CachedGif(inner) => serialize_with_tag("type", "gif", inner.as_ref(), serializer),
            Self::CachedMpeg4Gif(inner) => {
                serialize_with_tag("type", "mpeg4_gif", inner.as_ref(), serializer)
            }
            Self::CachedPhoto(inner) => {
                serialize_with_tag("type", "photo", inner.as_ref(), serializer)
            }
            Self::CachedSticker(inner) => {
                serialize_with_tag("type", "sticker", inner.as_ref(), serializer)
            }
            Self::CachedVideo(inner) => {
                serialize_with_tag("type", "video", inner.as_ref(), serializer)
            }
            Self::CachedVoice(inner) => {
                serialize_with_tag("type", "voice", inner.as_ref(), serializer)
            }
            Self::Article(inner) => {
                serialize_with_tag("type", "article", inner.as_ref(), serializer)
            }
            Self::Audio(inner) => serialize_with_tag("type", "audio", inner.as_ref(), serializer),
            Self::Contact(inner) => {
                serialize_with_tag("type", "contact", inner.as_ref(), serializer)
            }
            Self::Game(inner) => serialize_with_tag("type", "game", inner.as_ref(), serializer),
            Self::Document(inner) => {
                serialize_with_tag("type", "document", inner.as_ref(), serializer)
            }
            Self::Gif(inner) => serialize_with_tag("type", "gif", inner.as_ref(), serializer),
            Self::Location(inner) => {
                serialize_with_tag("type", "location", inner.as_ref(), serializer)
            }
            Self::Mpeg4Gif(inner) => {
                serialize_with_tag("type", "mpeg4_gif", inner.as_ref(), serializer)
            }
            Self::Photo(inner) => serialize_with_tag("type", "photo", inner.as_ref(), serializer),
            Self::Venue(inner) => serialize_with_tag("type", "venue", inner.as_ref(), serializer),
            Self::Video(inner) => serialize_with_tag("type", "video", inner.as_ref(), serializer),
            Self::Voice(inner) => serialize_with_tag("type", "voice", inner.as_ref(), serializer),
        }
    }
}

impl<'de> InlineQueryDispatch<'de> for InlineQueryResult {
    fn cached_file_id_key(tag: &str) -> Option<&'static str> {
        match tag {
            "audio" => Some("audio_file_id"),
            "document" => Some("document_file_id"),
            "gif" => Some("gif_file_id"),
            "mpeg4_gif" => Some("mpeg4_file_id"),
            "photo" => Some("photo_file_id"),
            "video" => Some("video_file_id"),
            "voice" => Some("voice_file_id"),
            _ => None,
        }
    }

    fn dispatch<D: Deserializer<'de>>(
        tag: &str,
        cached: bool,
        deserializer: D,
    ) -> Result<Self, D::Error> {
        match tag {
            "article" => InlineQueryResultArticle::deserialize(deserializer)
                .map(|v| Self::Article(Box::new(v))),
            "audio" => {
                if cached {
                    InlineQueryResultCachedAudio::deserialize(deserializer)
                        .map(|v| Self::CachedAudio(Box::new(v)))
                } else {
                    InlineQueryResultAudio::deserialize(deserializer)
                        .map(|v| Self::Audio(Box::new(v)))
                }
            }
            "contact" => InlineQueryResultContact::deserialize(deserializer)
                .map(|v| Self::Contact(Box::new(v))),
            "document" => {
                if cached {
                    InlineQueryResultCachedDocument::deserialize(deserializer)
                        .map(|v| Self::CachedDocument(Box::new(v)))
                } else {
                    InlineQueryResultDocument::deserialize(deserializer)
                        .map(|v| Self::Document(Box::new(v)))
                }
            }
            "game" => {
                InlineQueryResultGame::deserialize(deserializer).map(|v| Self::Game(Box::new(v)))
            }
            "gif" => {
                if cached {
                    InlineQueryResultCachedGif::deserialize(deserializer)
                        .map(|v| Self::CachedGif(Box::new(v)))
                } else {
                    InlineQueryResultGif::deserialize(deserializer).map(|v| Self::Gif(Box::new(v)))
                }
            }
            "location" => InlineQueryResultLocation::deserialize(deserializer)
                .map(|v| Self::Location(Box::new(v))),
            "mpeg4_gif" => {
                if cached {
                    InlineQueryResultCachedMpeg4Gif::deserialize(deserializer)
                        .map(|v| Self::CachedMpeg4Gif(Box::new(v)))
                } else {
                    InlineQueryResultMpeg4Gif::deserialize(deserializer)
                        .map(|v| Self::Mpeg4Gif(Box::new(v)))
                }
            }
            "photo" => {
                if cached {
                    InlineQueryResultCachedPhoto::deserialize(deserializer)
                        .map(|v| Self::CachedPhoto(Box::new(v)))
                } else {
                    InlineQueryResultPhoto::deserialize(deserializer)
                        .map(|v| Self::Photo(Box::new(v)))
                }
            }
            "sticker" => InlineQueryResultCachedSticker::deserialize(deserializer)
                .map(|v| Self::CachedSticker(Box::new(v))),
            "venue" => {
                InlineQueryResultVenue::deserialize(deserializer).map(|v| Self::Venue(Box::new(v)))
            }
            "video" => {
                if cached {
                    InlineQueryResultCachedVideo::deserialize(deserializer)
                        .map(|v| Self::CachedVideo(Box::new(v)))
                } else {
                    InlineQueryResultVideo::deserialize(deserializer)
                        .map(|v| Self::Video(Box::new(v)))
                }
            }
            "voice" => {
                if cached {
                    InlineQueryResultCachedVoice::deserialize(deserializer)
                        .map(|v| Self::CachedVoice(Box::new(v)))
                } else {
                    InlineQueryResultVoice::deserialize(deserializer)
                        .map(|v| Self::Voice(Box::new(v)))
                }
            }
            other => Err(de::Error::custom(format!(
                "unknown InlineQueryResult type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for InlineQueryResult {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_inline_query_result(deserializer)
    }
}

/// This object represents the content of a media message to be sent. It should be one of - InputMediaAnimation - InputMediaAudio - InputMediaDocument - InputMediaLivePhoto - InputMediaPhoto - InputMediaVideo
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputMedia {
    /// `InputMediaAnimation` variant (`type = "animation"`).
    Animation(Box<InputMediaAnimation>),
    /// `InputMediaAudio` variant (`type = "audio"`).
    Audio(Box<InputMediaAudio>),
    /// `InputMediaDocument` variant (`type = "document"`).
    Document(Box<InputMediaDocument>),
    /// `InputMediaLivePhoto` variant (`type = "live_photo"`).
    LivePhoto(Box<InputMediaLivePhoto>),
    /// `InputMediaPhoto` variant (`type = "photo"`).
    Photo(Box<InputMediaPhoto>),
    /// `InputMediaVideo` variant (`type = "video"`).
    Video(Box<InputMediaVideo>),
}

impl Serialize for InputMedia {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Animation(inner) => {
                serialize_with_tag("type", "animation", inner.as_ref(), serializer)
            }
            Self::Audio(inner) => serialize_with_tag("type", "audio", inner.as_ref(), serializer),
            Self::Document(inner) => {
                serialize_with_tag("type", "document", inner.as_ref(), serializer)
            }
            Self::LivePhoto(inner) => {
                serialize_with_tag("type", "live_photo", inner.as_ref(), serializer)
            }
            Self::Photo(inner) => serialize_with_tag("type", "photo", inner.as_ref(), serializer),
            Self::Video(inner) => serialize_with_tag("type", "video", inner.as_ref(), serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for InputMedia {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "animation" => {
                InputMediaAnimation::deserialize(deserializer).map(|v| Self::Animation(Box::new(v)))
            }
            "audio" => InputMediaAudio::deserialize(deserializer).map(|v| Self::Audio(Box::new(v))),
            "document" => {
                InputMediaDocument::deserialize(deserializer).map(|v| Self::Document(Box::new(v)))
            }
            "live_photo" => {
                InputMediaLivePhoto::deserialize(deserializer).map(|v| Self::LivePhoto(Box::new(v)))
            }
            "photo" => InputMediaPhoto::deserialize(deserializer).map(|v| Self::Photo(Box::new(v))),
            "video" => InputMediaVideo::deserialize(deserializer).map(|v| Self::Video(Box::new(v))),
            other => Err(de::Error::custom(format!(
                "unknown InputMedia type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for InputMedia {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object represents the content of a message to be sent as a result of an inline query. Telegram clients currently support the following types: - InputTextMessageContent - InputRichMessageContent - InputLocationMessageContent - InputVenueMessageContent - InputContactMessageContent - InputInvoiceMessageContent - InputWidgetMessageContent - InputSharedWidgetMessageContent
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum InputMessageContent {
    /// `InputTextMessageContent` content variant.
    Text(Box<InputTextMessageContent>),
    /// `InputRichMessageContent` content variant.
    Rich(Box<InputRichMessageContent>),
    /// `InputLocationMessageContent` content variant.
    Location(Box<InputLocationMessageContent>),
    /// `InputVenueMessageContent` content variant.
    Venue(Box<InputVenueMessageContent>),
    /// `InputContactMessageContent` content variant.
    Contact(InputContactMessageContent),
    /// `InputInvoiceMessageContent` content variant.
    Invoice(Box<InputInvoiceMessageContent>),
    /// `InputWidgetMessageContent` content variant.
    Widget(Box<InputWidgetMessageContent>),
    /// `InputSharedWidgetMessageContent` content variant.
    SharedWidget(Box<InputSharedWidgetMessageContent>),
}

impl Serialize for InputMessageContent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Text(inner) => inner.serialize(serializer),
            Self::Rich(inner) => inner.serialize(serializer),
            Self::Location(inner) => inner.serialize(serializer),
            Self::Venue(inner) => inner.serialize(serializer),
            Self::Contact(inner) => inner.serialize(serializer),
            Self::Invoice(inner) => inner.serialize(serializer),
            Self::Widget(inner) => inner.serialize(serializer),
            Self::SharedWidget(inner) => inner.serialize(serializer),
        }
    }
}

impl<'de> InputMessageContentDispatch<'de> for InputMessageContent {
    fn immediate_key(key: &str) -> Option<&'static str> {
        match key {
            "message_text" => Some("message_text"),
            "rich_message" => Some("rich_message"),
            "address" => Some("address"),
            "phone_number" => Some("phone_number"),
            "currency" => Some("currency"),
            "html" => Some("html"),
            "widget_id" => Some("widget_id"),
            _ => None,
        }
    }

    fn dispatch<D: Deserializer<'de>>(key: &str, deserializer: D) -> Result<Self, D::Error> {
        match key {
            "message_text" => {
                InputTextMessageContent::deserialize(deserializer).map(|v| Self::Text(Box::new(v)))
            }
            "rich_message" => {
                InputRichMessageContent::deserialize(deserializer).map(|v| Self::Rich(Box::new(v)))
            }
            "address" => InputVenueMessageContent::deserialize(deserializer)
                .map(|v| Self::Venue(Box::new(v))),
            "latitude" => InputLocationMessageContent::deserialize(deserializer)
                .map(|v| Self::Location(Box::new(v))),
            "phone_number" => {
                InputContactMessageContent::deserialize(deserializer).map(Self::Contact)
            }
            "currency" => InputInvoiceMessageContent::deserialize(deserializer)
                .map(|v| Self::Invoice(Box::new(v))),
            "html" => InputWidgetMessageContent::deserialize(deserializer)
                .map(|v| Self::Widget(Box::new(v))),
            "widget_id" => InputSharedWidgetMessageContent::deserialize(deserializer)
                .map(|v| Self::SharedWidget(Box::new(v))),
            _ => Err(de::Error::custom(
                "unrecognized InputMessageContent object shape",
            )),
        }
    }
}

impl<'de> Deserialize<'de> for InputMessageContent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_input_message_content(deserializer)
    }
}

/// This object describes the paid media to be sent. Currently, it can be one of - InputPaidMediaLivePhoto - InputPaidMediaPhoto - InputPaidMediaVideo
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputPaidMedia {
    /// `InputPaidMediaLivePhoto` variant (`type = "live_photo"`).
    LivePhoto(InputPaidMediaLivePhoto),
    /// `InputPaidMediaPhoto` variant (`type = "photo"`).
    Photo(InputPaidMediaPhoto),
    /// `InputPaidMediaVideo` variant (`type = "video"`).
    Video(Box<InputPaidMediaVideo>),
}

impl Serialize for InputPaidMedia {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::LivePhoto(inner) => serialize_with_tag("type", "live_photo", inner, serializer),
            Self::Photo(inner) => serialize_with_tag("type", "photo", inner, serializer),
            Self::Video(inner) => serialize_with_tag("type", "video", inner.as_ref(), serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for InputPaidMedia {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "live_photo" => InputPaidMediaLivePhoto::deserialize(deserializer).map(Self::LivePhoto),
            "photo" => InputPaidMediaPhoto::deserialize(deserializer).map(Self::Photo),
            "video" => {
                InputPaidMediaVideo::deserialize(deserializer).map(|v| Self::Video(Box::new(v)))
            }
            other => Err(de::Error::custom(format!(
                "unknown InputPaidMedia type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for InputPaidMedia {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object represents the content of a poll description or a quiz explanation to be sent. It should be one of - InputMediaAnimation - InputMediaAudio - InputMediaDocument - InputMediaLivePhoto - InputMediaLocation - InputMediaPhoto - InputMediaVenue - InputMediaVideo
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum InputPollMedia {
    /// `InputMediaAnimation` variant (`type = "animation"`).
    Animation(Box<InputMediaAnimation>),
    /// `InputMediaAudio` variant (`type = "audio"`).
    Audio(Box<InputMediaAudio>),
    /// `InputMediaDocument` variant (`type = "document"`).
    Document(Box<InputMediaDocument>),
    /// `InputMediaLivePhoto` variant (`type = "live_photo"`).
    LivePhoto(Box<InputMediaLivePhoto>),
    /// `InputMediaLocation` variant (`type = "location"`).
    Location(InputMediaLocation),
    /// `InputMediaPhoto` variant (`type = "photo"`).
    Photo(Box<InputMediaPhoto>),
    /// `InputMediaVenue` variant (`type = "venue"`).
    Venue(Box<InputMediaVenue>),
    /// `InputMediaVideo` variant (`type = "video"`).
    Video(Box<InputMediaVideo>),
}

impl Serialize for InputPollMedia {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Animation(inner) => {
                serialize_with_tag("type", "animation", inner.as_ref(), serializer)
            }
            Self::Audio(inner) => serialize_with_tag("type", "audio", inner.as_ref(), serializer),
            Self::Document(inner) => {
                serialize_with_tag("type", "document", inner.as_ref(), serializer)
            }
            Self::LivePhoto(inner) => {
                serialize_with_tag("type", "live_photo", inner.as_ref(), serializer)
            }
            Self::Location(inner) => serialize_with_tag("type", "location", inner, serializer),
            Self::Photo(inner) => serialize_with_tag("type", "photo", inner.as_ref(), serializer),
            Self::Venue(inner) => serialize_with_tag("type", "venue", inner.as_ref(), serializer),
            Self::Video(inner) => serialize_with_tag("type", "video", inner.as_ref(), serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for InputPollMedia {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "animation" => {
                InputMediaAnimation::deserialize(deserializer).map(|v| Self::Animation(Box::new(v)))
            }
            "audio" => InputMediaAudio::deserialize(deserializer).map(|v| Self::Audio(Box::new(v))),
            "document" => {
                InputMediaDocument::deserialize(deserializer).map(|v| Self::Document(Box::new(v)))
            }
            "live_photo" => {
                InputMediaLivePhoto::deserialize(deserializer).map(|v| Self::LivePhoto(Box::new(v)))
            }
            "location" => InputMediaLocation::deserialize(deserializer).map(Self::Location),
            "photo" => InputMediaPhoto::deserialize(deserializer).map(|v| Self::Photo(Box::new(v))),
            "venue" => InputMediaVenue::deserialize(deserializer).map(|v| Self::Venue(Box::new(v))),
            "video" => InputMediaVideo::deserialize(deserializer).map(|v| Self::Video(Box::new(v))),
            other => Err(de::Error::custom(format!(
                "unknown InputPollMedia type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for InputPollMedia {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object represents the content of a poll option to be sent. It should be one of - InputMediaAnimation - InputMediaLink - InputMediaLivePhoto - InputMediaLocation - InputMediaPhoto - InputMediaSticker - InputMediaVenue - InputMediaVideo
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum InputPollOptionMedia {
    /// `InputMediaAnimation` variant (`type = "animation"`).
    Animation(Box<InputMediaAnimation>),
    /// `InputMediaLink` variant (`type = "link"`).
    Link(InputMediaLink),
    /// `InputMediaLivePhoto` variant (`type = "live_photo"`).
    LivePhoto(Box<InputMediaLivePhoto>),
    /// `InputMediaLocation` variant (`type = "location"`).
    Location(InputMediaLocation),
    /// `InputMediaPhoto` variant (`type = "photo"`).
    Photo(Box<InputMediaPhoto>),
    /// `InputMediaSticker` variant (`type = "sticker"`).
    Sticker(InputMediaSticker),
    /// `InputMediaVenue` variant (`type = "venue"`).
    Venue(Box<InputMediaVenue>),
    /// `InputMediaVideo` variant (`type = "video"`).
    Video(Box<InputMediaVideo>),
}

impl Serialize for InputPollOptionMedia {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Animation(inner) => {
                serialize_with_tag("type", "animation", inner.as_ref(), serializer)
            }
            Self::Link(inner) => serialize_with_tag("type", "link", inner, serializer),
            Self::LivePhoto(inner) => {
                serialize_with_tag("type", "live_photo", inner.as_ref(), serializer)
            }
            Self::Location(inner) => serialize_with_tag("type", "location", inner, serializer),
            Self::Photo(inner) => serialize_with_tag("type", "photo", inner.as_ref(), serializer),
            Self::Sticker(inner) => serialize_with_tag("type", "sticker", inner, serializer),
            Self::Venue(inner) => serialize_with_tag("type", "venue", inner.as_ref(), serializer),
            Self::Video(inner) => serialize_with_tag("type", "video", inner.as_ref(), serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for InputPollOptionMedia {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "animation" => {
                InputMediaAnimation::deserialize(deserializer).map(|v| Self::Animation(Box::new(v)))
            }
            "link" => InputMediaLink::deserialize(deserializer).map(Self::Link),
            "live_photo" => {
                InputMediaLivePhoto::deserialize(deserializer).map(|v| Self::LivePhoto(Box::new(v)))
            }
            "location" => InputMediaLocation::deserialize(deserializer).map(Self::Location),
            "photo" => InputMediaPhoto::deserialize(deserializer).map(|v| Self::Photo(Box::new(v))),
            "sticker" => InputMediaSticker::deserialize(deserializer).map(Self::Sticker),
            "venue" => InputMediaVenue::deserialize(deserializer).map(|v| Self::Venue(Box::new(v))),
            "video" => InputMediaVideo::deserialize(deserializer).map(|v| Self::Video(Box::new(v))),
            other => Err(de::Error::custom(format!(
                "unknown InputPollOptionMedia type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for InputPollOptionMedia {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes a profile photo to set. Currently, it can be one of - InputProfilePhotoStatic - InputProfilePhotoAnimated
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum InputProfilePhoto {
    /// `InputProfilePhotoStatic` variant (`type = "static"`).
    Static(InputProfilePhotoStatic),
    /// `InputProfilePhotoAnimated` variant (`type = "animated"`).
    Animated(InputProfilePhotoAnimated),
}

impl Serialize for InputProfilePhoto {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Static(inner) => serialize_with_tag("type", "static", inner, serializer),
            Self::Animated(inner) => serialize_with_tag("type", "animated", inner, serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for InputProfilePhoto {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        if tag == "static" {
            InputProfilePhotoStatic::deserialize(deserializer).map(Self::Static)
        } else if tag == "animated" {
            InputProfilePhotoAnimated::deserialize(deserializer).map(Self::Animated)
        } else {
            Err(de::Error::custom(format!(
                "unknown InputProfilePhoto type: {tag}"
            )))
        }
    }
}

impl<'de> Deserialize<'de> for InputProfilePhoto {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object represents a block in a rich formatted message to be sent. Currently, it can be any of the following types: - InputRichBlockParagraph - InputRichBlockSectionHeading - InputRichBlockPreformatted - InputRichBlockFooter - InputRichBlockDivider - InputRichBlockMathematicalExpression - InputRichBlockAnchor - InputRichBlockList - InputRichBlockBlockQuotation - InputRichBlockExpandableBlockQuotation - InputRichBlockPullQuotation - InputRichBlockCollage - InputRichBlockSlideshow - InputRichBlockTable - InputRichBlockDetails - InputRichBlockMap - InputRichBlockButtons - InputRichBlockAnimation - InputRichBlockAudio - InputRichBlockDocument - InputRichBlockPhoto - InputRichBlockVideo - InputRichBlockVoiceNote - InputRichBlockThinking
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum InputRichBlock {
    /// `InputRichBlockParagraph` variant (`type = "paragraph"`).
    Paragraph(Box<InputRichBlockParagraph>),
    /// `InputRichBlockSectionHeading` variant (`type = "heading"`).
    SectionHeading(Box<InputRichBlockSectionHeading>),
    /// `InputRichBlockPreformatted` variant (`type = "pre"`).
    Preformatted(Box<InputRichBlockPreformatted>),
    /// `InputRichBlockFooter` variant (`type = "footer"`).
    Footer(Box<InputRichBlockFooter>),
    /// `InputRichBlockDivider` variant (`type = "divider"`).
    Divider(InputRichBlockDivider),
    /// `InputRichBlockMathematicalExpression` variant (`type = "mathematical_expression"`).
    MathematicalExpression(InputRichBlockMathematicalExpression),
    /// `InputRichBlockAnchor` variant (`type = "anchor"`).
    Anchor(InputRichBlockAnchor),
    /// `InputRichBlockList` variant (`type = "list"`).
    List(InputRichBlockList),
    /// `InputRichBlockBlockQuotation` variant (`type = "blockquote"`).
    BlockQuotation(Box<InputRichBlockBlockQuotation>),
    /// `InputRichBlockExpandableBlockQuotation` variant (`type = "expandable_blockquote"`).
    ExpandableBlockQuotation(Box<InputRichBlockExpandableBlockQuotation>),
    /// `InputRichBlockPullQuotation` variant (`type = "pullquote"`).
    PullQuotation(Box<InputRichBlockPullQuotation>),
    /// `InputRichBlockCollage` variant (`type = "collage"`).
    Collage(Box<InputRichBlockCollage>),
    /// `InputRichBlockSlideshow` variant (`type = "slideshow"`).
    Slideshow(Box<InputRichBlockSlideshow>),
    /// `InputRichBlockTable` variant (`type = "table"`).
    Table(Box<InputRichBlockTable>),
    /// `InputRichBlockDetails` variant (`type = "details"`).
    Details(Box<InputRichBlockDetails>),
    /// `InputRichBlockMap` variant (`type = "map"`).
    Map(Box<InputRichBlockMap>),
    /// `InputRichBlockButtons` variant (`type = "buttons"`).
    Buttons(InputRichBlockButtons),
    /// `InputRichBlockAnimation` variant (`type = "animation"`).
    Animation(Box<InputRichBlockAnimation>),
    /// `InputRichBlockAudio` variant (`type = "audio"`).
    Audio(Box<InputRichBlockAudio>),
    /// `InputRichBlockDocument` variant (`type = "document"`).
    Document(Box<InputRichBlockDocument>),
    /// `InputRichBlockPhoto` variant (`type = "photo"`).
    Photo(Box<InputRichBlockPhoto>),
    /// `InputRichBlockVideo` variant (`type = "video"`).
    Video(Box<InputRichBlockVideo>),
    /// `InputRichBlockVoiceNote` variant (`type = "voice_note"`).
    VoiceNote(Box<InputRichBlockVoiceNote>),
    /// `InputRichBlockThinking` variant (`type = "thinking"`).
    Thinking(Box<InputRichBlockThinking>),
}

impl Serialize for InputRichBlock {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Paragraph(inner) => {
                serialize_with_tag("type", "paragraph", inner.as_ref(), serializer)
            }
            Self::SectionHeading(inner) => {
                serialize_with_tag("type", "heading", inner.as_ref(), serializer)
            }
            Self::Preformatted(inner) => {
                serialize_with_tag("type", "pre", inner.as_ref(), serializer)
            }
            Self::Footer(inner) => serialize_with_tag("type", "footer", inner.as_ref(), serializer),
            Self::Divider(inner) => serialize_with_tag("type", "divider", inner, serializer),
            Self::MathematicalExpression(inner) => {
                serialize_with_tag("type", "mathematical_expression", inner, serializer)
            }
            Self::Anchor(inner) => serialize_with_tag("type", "anchor", inner, serializer),
            Self::List(inner) => serialize_with_tag("type", "list", inner, serializer),
            Self::BlockQuotation(inner) => {
                serialize_with_tag("type", "blockquote", inner.as_ref(), serializer)
            }
            Self::ExpandableBlockQuotation(inner) => {
                serialize_with_tag("type", "expandable_blockquote", inner.as_ref(), serializer)
            }
            Self::PullQuotation(inner) => {
                serialize_with_tag("type", "pullquote", inner.as_ref(), serializer)
            }
            Self::Collage(inner) => {
                serialize_with_tag("type", "collage", inner.as_ref(), serializer)
            }
            Self::Slideshow(inner) => {
                serialize_with_tag("type", "slideshow", inner.as_ref(), serializer)
            }
            Self::Table(inner) => serialize_with_tag("type", "table", inner.as_ref(), serializer),
            Self::Details(inner) => {
                serialize_with_tag("type", "details", inner.as_ref(), serializer)
            }
            Self::Map(inner) => serialize_with_tag("type", "map", inner.as_ref(), serializer),
            Self::Buttons(inner) => serialize_with_tag("type", "buttons", inner, serializer),
            Self::Animation(inner) => {
                serialize_with_tag("type", "animation", inner.as_ref(), serializer)
            }
            Self::Audio(inner) => serialize_with_tag("type", "audio", inner.as_ref(), serializer),
            Self::Document(inner) => {
                serialize_with_tag("type", "document", inner.as_ref(), serializer)
            }
            Self::Photo(inner) => serialize_with_tag("type", "photo", inner.as_ref(), serializer),
            Self::Video(inner) => serialize_with_tag("type", "video", inner.as_ref(), serializer),
            Self::VoiceNote(inner) => {
                serialize_with_tag("type", "voice_note", inner.as_ref(), serializer)
            }
            Self::Thinking(inner) => {
                serialize_with_tag("type", "thinking", inner.as_ref(), serializer)
            }
        }
    }
}

impl<'de> TaggedDispatch<'de> for InputRichBlock {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "paragraph" => InputRichBlockParagraph::deserialize(deserializer)
                .map(|v| Self::Paragraph(Box::new(v))),
            "heading" => InputRichBlockSectionHeading::deserialize(deserializer)
                .map(|v| Self::SectionHeading(Box::new(v))),
            "pre" => InputRichBlockPreformatted::deserialize(deserializer)
                .map(|v| Self::Preformatted(Box::new(v))),
            "footer" => {
                InputRichBlockFooter::deserialize(deserializer).map(|v| Self::Footer(Box::new(v)))
            }
            "divider" => InputRichBlockDivider::deserialize(deserializer).map(Self::Divider),
            "mathematical_expression" => {
                InputRichBlockMathematicalExpression::deserialize(deserializer)
                    .map(Self::MathematicalExpression)
            }
            "anchor" => InputRichBlockAnchor::deserialize(deserializer).map(Self::Anchor),
            "list" => InputRichBlockList::deserialize(deserializer).map(Self::List),
            "blockquote" => InputRichBlockBlockQuotation::deserialize(deserializer)
                .map(|v| Self::BlockQuotation(Box::new(v))),
            "expandable_blockquote" => {
                InputRichBlockExpandableBlockQuotation::deserialize(deserializer)
                    .map(|v| Self::ExpandableBlockQuotation(Box::new(v)))
            }
            "pullquote" => InputRichBlockPullQuotation::deserialize(deserializer)
                .map(|v| Self::PullQuotation(Box::new(v))),
            "collage" => {
                InputRichBlockCollage::deserialize(deserializer).map(|v| Self::Collage(Box::new(v)))
            }
            "slideshow" => InputRichBlockSlideshow::deserialize(deserializer)
                .map(|v| Self::Slideshow(Box::new(v))),
            "table" => {
                InputRichBlockTable::deserialize(deserializer).map(|v| Self::Table(Box::new(v)))
            }
            "details" => {
                InputRichBlockDetails::deserialize(deserializer).map(|v| Self::Details(Box::new(v)))
            }
            "map" => InputRichBlockMap::deserialize(deserializer).map(|v| Self::Map(Box::new(v))),
            "buttons" => InputRichBlockButtons::deserialize(deserializer).map(Self::Buttons),
            "animation" => InputRichBlockAnimation::deserialize(deserializer)
                .map(|v| Self::Animation(Box::new(v))),
            "audio" => {
                InputRichBlockAudio::deserialize(deserializer).map(|v| Self::Audio(Box::new(v)))
            }
            "document" => InputRichBlockDocument::deserialize(deserializer)
                .map(|v| Self::Document(Box::new(v))),
            "photo" => {
                InputRichBlockPhoto::deserialize(deserializer).map(|v| Self::Photo(Box::new(v)))
            }
            "video" => {
                InputRichBlockVideo::deserialize(deserializer).map(|v| Self::Video(Box::new(v)))
            }
            "voice_note" => InputRichBlockVoiceNote::deserialize(deserializer)
                .map(|v| Self::VoiceNote(Box::new(v))),
            "thinking" => InputRichBlockThinking::deserialize(deserializer)
                .map(|v| Self::Thinking(Box::new(v))),
            other => Err(de::Error::custom(format!(
                "unknown InputRichBlock type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for InputRichBlock {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// Media item embedded in an outgoing rich message (`InputRichMessageMedia`).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputRichMessageMediaItem {
    /// `InputMediaAnimation` variant (`type = "animation"`).
    Animation(Box<InputMediaAnimation>),
    /// `InputMediaAudio` variant (`type = "audio"`).
    Audio(Box<InputMediaAudio>),
    /// `InputMediaDocument` variant (`type = "document"`).
    Document(Box<InputMediaDocument>),
    /// `InputMediaPhoto` variant (`type = "photo"`).
    Photo(Box<InputMediaPhoto>),
    /// `InputMediaVideo` variant (`type = "video"`).
    Video(Box<InputMediaVideo>),
    /// `InputMediaVoiceNote` variant (`type = "voice_note"`).
    VoiceNote(Box<InputMediaVoiceNote>),
}

impl Serialize for InputRichMessageMediaItem {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Animation(inner) => {
                serialize_with_tag("type", "animation", inner.as_ref(), serializer)
            }
            Self::Audio(inner) => serialize_with_tag("type", "audio", inner.as_ref(), serializer),
            Self::Document(inner) => {
                serialize_with_tag("type", "document", inner.as_ref(), serializer)
            }
            Self::Photo(inner) => serialize_with_tag("type", "photo", inner.as_ref(), serializer),
            Self::Video(inner) => serialize_with_tag("type", "video", inner.as_ref(), serializer),
            Self::VoiceNote(inner) => {
                serialize_with_tag("type", "voice_note", inner.as_ref(), serializer)
            }
        }
    }
}

impl<'de> TaggedDispatch<'de> for InputRichMessageMediaItem {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "animation" => {
                InputMediaAnimation::deserialize(deserializer).map(|v| Self::Animation(Box::new(v)))
            }
            "audio" => InputMediaAudio::deserialize(deserializer).map(|v| Self::Audio(Box::new(v))),
            "document" => {
                InputMediaDocument::deserialize(deserializer).map(|v| Self::Document(Box::new(v)))
            }
            "photo" => InputMediaPhoto::deserialize(deserializer).map(|v| Self::Photo(Box::new(v))),
            "video" => InputMediaVideo::deserialize(deserializer).map(|v| Self::Video(Box::new(v))),
            "voice_note" => {
                InputMediaVoiceNote::deserialize(deserializer).map(|v| Self::VoiceNote(Box::new(v)))
            }
            other => Err(de::Error::custom(format!(
                "unknown InputRichMessageMediaItem type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for InputRichMessageMediaItem {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes the content of a story to post. Currently, it can be one of - InputStoryContentPhoto - InputStoryContentVideo
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum InputStoryContent {
    /// `InputStoryContentPhoto` variant (`type = "photo"`).
    Photo(InputStoryContentPhoto),
    /// `InputStoryContentVideo` variant (`type = "video"`).
    Video(InputStoryContentVideo),
}

impl Serialize for InputStoryContent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Photo(inner) => serialize_with_tag("type", "photo", inner, serializer),
            Self::Video(inner) => serialize_with_tag("type", "video", inner, serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for InputStoryContent {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        if tag == "photo" {
            InputStoryContentPhoto::deserialize(deserializer).map(Self::Photo)
        } else if tag == "video" {
            InputStoryContentVideo::deserialize(deserializer).map(Self::Video)
        } else {
            Err(de::Error::custom(format!(
                "unknown InputStoryContent type: {tag}"
            )))
        }
    }
}

impl<'de> Deserialize<'de> for InputStoryContent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes a message that can be inaccessible to the bot. It can be one of - Message - InaccessibleMessage
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum MaybeInaccessibleMessage {
    /// Regular accessible Telegram message.
    Message(Box<Message>),
    /// Deleted or otherwise inaccessible message (`date == 0`).
    Inaccessible(InaccessibleMessage),
}

impl Serialize for MaybeInaccessibleMessage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Message(msg) => msg.serialize(serializer),
            Self::Inaccessible(msg) => msg.serialize(serializer),
        }
    }
}

impl<'de> MaybeInaccessibleDispatch<'de> for MaybeInaccessibleMessage {
    fn dispatch<D: Deserializer<'de>>(
        is_inaccessible: bool,
        deserializer: D,
    ) -> Result<Self, D::Error> {
        if is_inaccessible {
            InaccessibleMessage::deserialize(deserializer).map(Self::Inaccessible)
        } else {
            Message::deserialize(deserializer).map(|msg| Self::Message(Box::new(msg)))
        }
    }
}

impl<'de> Deserialize<'de> for MaybeInaccessibleMessage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_maybe_inaccessible(deserializer)
    }
}

/// This object describes the bot's menu button in a private chat. It should be one of - MenuButtonCommands - MenuButtonWebApp - MenuButtonDefault If a menu button other than MenuButtonDefault is set for a private chat, then it is applied in the chat. Otherwise the default menu button is applied. By default, the menu button opens the list of bot commands.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuButton {
    /// `MenuButtonCommands` variant (`type = "commands"`).
    Commands(MenuButtonCommands),
    /// `MenuButtonWebApp` variant (`type = "web_app"`).
    WebApp(MenuButtonWebApp),
    /// `MenuButtonDefault` variant (`type = "default"`).
    Default(MenuButtonDefault),
}

impl Serialize for MenuButton {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Commands(inner) => serialize_with_tag("type", "commands", inner, serializer),
            Self::WebApp(inner) => serialize_with_tag("type", "web_app", inner, serializer),
            Self::Default(inner) => serialize_with_tag("type", "default", inner, serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for MenuButton {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "commands" => MenuButtonCommands::deserialize(deserializer).map(Self::Commands),
            "web_app" => MenuButtonWebApp::deserialize(deserializer).map(Self::WebApp),
            "default" => MenuButtonDefault::deserialize(deserializer).map(Self::Default),
            other => Err(de::Error::custom(format!(
                "unknown MenuButton type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for MenuButton {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes the origin of a message. It can be one of - MessageOriginUser - MessageOriginHiddenUser - MessageOriginChat - MessageOriginChannel
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageOrigin {
    /// `MessageOriginUser` variant (`type = "user"`).
    User(Box<MessageOriginUser>),
    /// `MessageOriginHiddenUser` variant (`type = "hidden_user"`).
    HiddenUser(MessageOriginHiddenUser),
    /// `MessageOriginChat` variant (`type = "chat"`).
    Chat(Box<MessageOriginChat>),
    /// `MessageOriginChannel` variant (`type = "channel"`).
    Channel(Box<MessageOriginChannel>),
}

impl Serialize for MessageOrigin {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::User(inner) => serialize_with_tag("type", "user", inner.as_ref(), serializer),
            Self::HiddenUser(inner) => serialize_with_tag("type", "hidden_user", inner, serializer),
            Self::Chat(inner) => serialize_with_tag("type", "chat", inner.as_ref(), serializer),
            Self::Channel(inner) => {
                serialize_with_tag("type", "channel", inner.as_ref(), serializer)
            }
        }
    }
}

impl<'de> TaggedDispatch<'de> for MessageOrigin {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "user" => MessageOriginUser::deserialize(deserializer).map(|v| Self::User(Box::new(v))),
            "hidden_user" => {
                MessageOriginHiddenUser::deserialize(deserializer).map(Self::HiddenUser)
            }
            "chat" => MessageOriginChat::deserialize(deserializer).map(|v| Self::Chat(Box::new(v))),
            "channel" => {
                MessageOriginChannel::deserialize(deserializer).map(|v| Self::Channel(Box::new(v)))
            }
            other => Err(de::Error::custom(format!(
                "unknown MessageOrigin type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for MessageOrigin {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes a gift received and owned by a user or a chat. Currently, it can be one of - OwnedGiftRegular - OwnedGiftUnique
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum OwnedGift {
    /// `OwnedGiftRegular` variant (`type = "regular"`).
    Regular(Box<OwnedGiftRegular>),
    /// `OwnedGiftUnique` variant (`type = "unique"`).
    Unique(Box<OwnedGiftUnique>),
}

impl Serialize for OwnedGift {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Regular(inner) => {
                serialize_with_tag("type", "regular", inner.as_ref(), serializer)
            }
            Self::Unique(inner) => serialize_with_tag("type", "unique", inner.as_ref(), serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for OwnedGift {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        if tag == "regular" {
            OwnedGiftRegular::deserialize(deserializer).map(|v| Self::Regular(Box::new(v)))
        } else if tag == "unique" {
            OwnedGiftUnique::deserialize(deserializer).map(|v| Self::Unique(Box::new(v)))
        } else {
            Err(de::Error::custom(format!("unknown OwnedGift type: {tag}")))
        }
    }
}

impl<'de> Deserialize<'de> for OwnedGift {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes paid media. Currently, it can be one of - PaidMediaLivePhoto - PaidMediaPhoto - PaidMediaPreview - PaidMediaVideo
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaidMedia {
    /// `PaidMediaLivePhoto` variant (`type = "live_photo"`).
    LivePhoto(Box<PaidMediaLivePhoto>),
    /// `PaidMediaPhoto` variant (`type = "photo"`).
    Photo(PaidMediaPhoto),
    /// `PaidMediaPreview` variant (`type = "preview"`).
    Preview(PaidMediaPreview),
    /// `PaidMediaVideo` variant (`type = "video"`).
    Video(Box<PaidMediaVideo>),
}

impl Serialize for PaidMedia {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::LivePhoto(inner) => {
                serialize_with_tag("type", "live_photo", inner.as_ref(), serializer)
            }
            Self::Photo(inner) => serialize_with_tag("type", "photo", inner, serializer),
            Self::Preview(inner) => serialize_with_tag("type", "preview", inner, serializer),
            Self::Video(inner) => serialize_with_tag("type", "video", inner.as_ref(), serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for PaidMedia {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "live_photo" => {
                PaidMediaLivePhoto::deserialize(deserializer).map(|v| Self::LivePhoto(Box::new(v)))
            }
            "photo" => PaidMediaPhoto::deserialize(deserializer).map(Self::Photo),
            "preview" => PaidMediaPreview::deserialize(deserializer).map(Self::Preview),
            "video" => PaidMediaVideo::deserialize(deserializer).map(|v| Self::Video(Box::new(v))),
            other => Err(de::Error::custom(format!(
                "unknown PaidMedia type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for PaidMedia {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object represents an error in the Telegram Passport element which was submitted that should be resolved by the user. It should be one of: - PassportElementErrorDataField - PassportElementErrorFrontSide - PassportElementErrorReverseSide - PassportElementErrorSelfie - PassportElementErrorFile - PassportElementErrorFiles - PassportElementErrorTranslationFile - PassportElementErrorTranslationFiles - PassportElementErrorUnspecified
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PassportElementError {
    /// `PassportElementErrorDataField` variant (`source = "data"`).
    DataField(PassportElementErrorDataField),
    /// `PassportElementErrorFrontSide` variant (`source = "front_side"`).
    FrontSide(PassportElementErrorFrontSide),
    /// `PassportElementErrorReverseSide` variant (`source = "reverse_side"`).
    ReverseSide(PassportElementErrorReverseSide),
    /// `PassportElementErrorSelfie` variant (`source = "selfie"`).
    Selfie(PassportElementErrorSelfie),
    /// `PassportElementErrorFile` variant (`source = "file"`).
    File(PassportElementErrorFile),
    /// `PassportElementErrorFiles` variant (`source = "files"`).
    Files(PassportElementErrorFiles),
    /// `PassportElementErrorTranslationFile` variant (`source = "translation_file"`).
    TranslationFile(PassportElementErrorTranslationFile),
    /// `PassportElementErrorTranslationFiles` variant (`source = "translation_files"`).
    TranslationFiles(PassportElementErrorTranslationFiles),
    /// `PassportElementErrorUnspecified` variant (`source = "unspecified"`).
    Unspecified(PassportElementErrorUnspecified),
}

impl Serialize for PassportElementError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::DataField(inner) => serialize_with_tag("source", "data", inner, serializer),
            Self::FrontSide(inner) => serialize_with_tag("source", "front_side", inner, serializer),
            Self::ReverseSide(inner) => {
                serialize_with_tag("source", "reverse_side", inner, serializer)
            }
            Self::Selfie(inner) => serialize_with_tag("source", "selfie", inner, serializer),
            Self::File(inner) => serialize_with_tag("source", "file", inner, serializer),
            Self::Files(inner) => serialize_with_tag("source", "files", inner, serializer),
            Self::TranslationFile(inner) => {
                serialize_with_tag("source", "translation_file", inner, serializer)
            }
            Self::TranslationFiles(inner) => {
                serialize_with_tag("source", "translation_files", inner, serializer)
            }
            Self::Unspecified(inner) => {
                serialize_with_tag("source", "unspecified", inner, serializer)
            }
        }
    }
}

impl<'de> TaggedDispatch<'de> for PassportElementError {
    const TAG_KEY: &'static str = "source";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "data" => PassportElementErrorDataField::deserialize(deserializer).map(Self::DataField),
            "front_side" => {
                PassportElementErrorFrontSide::deserialize(deserializer).map(Self::FrontSide)
            }
            "reverse_side" => {
                PassportElementErrorReverseSide::deserialize(deserializer).map(Self::ReverseSide)
            }
            "selfie" => PassportElementErrorSelfie::deserialize(deserializer).map(Self::Selfie),
            "file" => PassportElementErrorFile::deserialize(deserializer).map(Self::File),
            "files" => PassportElementErrorFiles::deserialize(deserializer).map(Self::Files),
            "translation_file" => PassportElementErrorTranslationFile::deserialize(deserializer)
                .map(Self::TranslationFile),
            "translation_files" => PassportElementErrorTranslationFiles::deserialize(deserializer)
                .map(Self::TranslationFiles),
            "unspecified" => {
                PassportElementErrorUnspecified::deserialize(deserializer).map(Self::Unspecified)
            }
            other => Err(de::Error::custom(format!(
                "unknown PassportElementError source: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for PassportElementError {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes the type of a reaction. Currently, it can be one of - ReactionTypeEmoji - ReactionTypeCustomEmoji - ReactionTypePaid
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReactionType {
    /// `ReactionTypeEmoji` variant (`type = "emoji"`).
    Emoji(ReactionTypeEmoji),
    /// `ReactionTypeCustomEmoji` variant (`type = "custom_emoji"`).
    CustomEmoji(ReactionTypeCustomEmoji),
    /// `ReactionTypePaid` variant (`type = "paid"`).
    Paid(ReactionTypePaid),
}

impl Serialize for ReactionType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Emoji(inner) => serialize_with_tag("type", "emoji", inner, serializer),
            Self::CustomEmoji(inner) => {
                serialize_with_tag("type", "custom_emoji", inner, serializer)
            }
            Self::Paid(inner) => serialize_with_tag("type", "paid", inner, serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for ReactionType {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "emoji" => ReactionTypeEmoji::deserialize(deserializer).map(Self::Emoji),
            "custom_emoji" => {
                ReactionTypeCustomEmoji::deserialize(deserializer).map(Self::CustomEmoji)
            }
            "paid" => ReactionTypePaid::deserialize(deserializer).map(Self::Paid),
            other => Err(de::Error::custom(format!(
                "unknown ReactionType type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for ReactionType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes the state of a revenue withdrawal operation. Currently, it can be one of - RevenueWithdrawalStatePending - RevenueWithdrawalStateSucceeded - RevenueWithdrawalStateFailed
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevenueWithdrawalState {
    /// `RevenueWithdrawalStatePending` variant (`type = "pending"`).
    Pending(RevenueWithdrawalStatePending),
    /// `RevenueWithdrawalStateSucceeded` variant (`type = "succeeded"`).
    Succeeded(RevenueWithdrawalStateSucceeded),
    /// `RevenueWithdrawalStateFailed` variant (`type = "failed"`).
    Failed(RevenueWithdrawalStateFailed),
}

impl Serialize for RevenueWithdrawalState {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Pending(inner) => serialize_with_tag("type", "pending", inner, serializer),
            Self::Succeeded(inner) => serialize_with_tag("type", "succeeded", inner, serializer),
            Self::Failed(inner) => serialize_with_tag("type", "failed", inner, serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for RevenueWithdrawalState {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "pending" => {
                RevenueWithdrawalStatePending::deserialize(deserializer).map(Self::Pending)
            }
            "succeeded" => {
                RevenueWithdrawalStateSucceeded::deserialize(deserializer).map(Self::Succeeded)
            }
            "failed" => RevenueWithdrawalStateFailed::deserialize(deserializer).map(Self::Failed),
            other => Err(de::Error::custom(format!(
                "unknown RevenueWithdrawalState type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for RevenueWithdrawalState {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object represents a block in a rich formatted message. Currently, it can be any of the following types: - RichBlockParagraph - RichBlockSectionHeading - RichBlockPreformatted - RichBlockFooter - RichBlockDivider - RichBlockMathematicalExpression - RichBlockAnchor - RichBlockList - RichBlockBlockQuotation - RichBlockExpandableBlockQuotation - RichBlockPullQuotation - RichBlockCollage - RichBlockSlideshow - RichBlockTable - RichBlockDetails - RichBlockMap - RichBlockButtons - RichBlockAnimation - RichBlockAudio - RichBlockDocument - RichBlockPhoto - RichBlockVideo - RichBlockVoiceNote - RichBlockThinking
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum RichBlock {
    /// `RichBlockParagraph` variant (`type = "paragraph"`).
    Paragraph(Box<RichBlockParagraph>),
    /// `RichBlockSectionHeading` variant (`type = "heading"`).
    SectionHeading(Box<RichBlockSectionHeading>),
    /// `RichBlockPreformatted` variant (`type = "pre"`).
    Preformatted(Box<RichBlockPreformatted>),
    /// `RichBlockFooter` variant (`type = "footer"`).
    Footer(Box<RichBlockFooter>),
    /// `RichBlockDivider` variant (`type = "divider"`).
    Divider(RichBlockDivider),
    /// `RichBlockMathematicalExpression` variant (`type = "mathematical_expression"`).
    MathematicalExpression(RichBlockMathematicalExpression),
    /// `RichBlockAnchor` variant (`type = "anchor"`).
    Anchor(RichBlockAnchor),
    /// `RichBlockList` variant (`type = "list"`).
    List(RichBlockList),
    /// `RichBlockBlockQuotation` variant (`type = "blockquote"`).
    BlockQuotation(Box<RichBlockBlockQuotation>),
    /// `RichBlockExpandableBlockQuotation` variant (`type = "expandable_blockquote"`).
    ExpandableBlockQuotation(Box<RichBlockExpandableBlockQuotation>),
    /// `RichBlockPullQuotation` variant (`type = "pullquote"`).
    PullQuotation(Box<RichBlockPullQuotation>),
    /// `RichBlockCollage` variant (`type = "collage"`).
    Collage(Box<RichBlockCollage>),
    /// `RichBlockSlideshow` variant (`type = "slideshow"`).
    Slideshow(Box<RichBlockSlideshow>),
    /// `RichBlockTable` variant (`type = "table"`).
    Table(Box<RichBlockTable>),
    /// `RichBlockDetails` variant (`type = "details"`).
    Details(Box<RichBlockDetails>),
    /// `RichBlockMap` variant (`type = "map"`).
    Map(Box<RichBlockMap>),
    /// `RichBlockButtons` variant (`type = "buttons"`).
    Buttons(RichBlockButtons),
    /// `RichBlockAnimation` variant (`type = "animation"`).
    Animation(Box<RichBlockAnimation>),
    /// `RichBlockAudio` variant (`type = "audio"`).
    Audio(Box<RichBlockAudio>),
    /// `RichBlockDocument` variant (`type = "document"`).
    Document(Box<RichBlockDocument>),
    /// `RichBlockPhoto` variant (`type = "photo"`).
    Photo(Box<RichBlockPhoto>),
    /// `RichBlockVideo` variant (`type = "video"`).
    Video(Box<RichBlockVideo>),
    /// `RichBlockVoiceNote` variant (`type = "voice_note"`).
    VoiceNote(Box<RichBlockVoiceNote>),
    /// `RichBlockThinking` variant (`type = "thinking"`).
    Thinking(Box<RichBlockThinking>),
}

impl Serialize for RichBlock {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Paragraph(inner) => {
                serialize_with_tag("type", "paragraph", inner.as_ref(), serializer)
            }
            Self::SectionHeading(inner) => {
                serialize_with_tag("type", "heading", inner.as_ref(), serializer)
            }
            Self::Preformatted(inner) => {
                serialize_with_tag("type", "pre", inner.as_ref(), serializer)
            }
            Self::Footer(inner) => serialize_with_tag("type", "footer", inner.as_ref(), serializer),
            Self::Divider(inner) => serialize_with_tag("type", "divider", inner, serializer),
            Self::MathematicalExpression(inner) => {
                serialize_with_tag("type", "mathematical_expression", inner, serializer)
            }
            Self::Anchor(inner) => serialize_with_tag("type", "anchor", inner, serializer),
            Self::List(inner) => serialize_with_tag("type", "list", inner, serializer),
            Self::BlockQuotation(inner) => {
                serialize_with_tag("type", "blockquote", inner.as_ref(), serializer)
            }
            Self::ExpandableBlockQuotation(inner) => {
                serialize_with_tag("type", "expandable_blockquote", inner.as_ref(), serializer)
            }
            Self::PullQuotation(inner) => {
                serialize_with_tag("type", "pullquote", inner.as_ref(), serializer)
            }
            Self::Collage(inner) => {
                serialize_with_tag("type", "collage", inner.as_ref(), serializer)
            }
            Self::Slideshow(inner) => {
                serialize_with_tag("type", "slideshow", inner.as_ref(), serializer)
            }
            Self::Table(inner) => serialize_with_tag("type", "table", inner.as_ref(), serializer),
            Self::Details(inner) => {
                serialize_with_tag("type", "details", inner.as_ref(), serializer)
            }
            Self::Map(inner) => serialize_with_tag("type", "map", inner.as_ref(), serializer),
            Self::Buttons(inner) => serialize_with_tag("type", "buttons", inner, serializer),
            Self::Animation(inner) => {
                serialize_with_tag("type", "animation", inner.as_ref(), serializer)
            }
            Self::Audio(inner) => serialize_with_tag("type", "audio", inner.as_ref(), serializer),
            Self::Document(inner) => {
                serialize_with_tag("type", "document", inner.as_ref(), serializer)
            }
            Self::Photo(inner) => serialize_with_tag("type", "photo", inner.as_ref(), serializer),
            Self::Video(inner) => serialize_with_tag("type", "video", inner.as_ref(), serializer),
            Self::VoiceNote(inner) => {
                serialize_with_tag("type", "voice_note", inner.as_ref(), serializer)
            }
            Self::Thinking(inner) => {
                serialize_with_tag("type", "thinking", inner.as_ref(), serializer)
            }
        }
    }
}

impl<'de> TaggedDispatch<'de> for RichBlock {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "paragraph" => {
                RichBlockParagraph::deserialize(deserializer).map(|v| Self::Paragraph(Box::new(v)))
            }
            "heading" => RichBlockSectionHeading::deserialize(deserializer)
                .map(|v| Self::SectionHeading(Box::new(v))),
            "pre" => RichBlockPreformatted::deserialize(deserializer)
                .map(|v| Self::Preformatted(Box::new(v))),
            "footer" => {
                RichBlockFooter::deserialize(deserializer).map(|v| Self::Footer(Box::new(v)))
            }
            "divider" => RichBlockDivider::deserialize(deserializer).map(Self::Divider),
            "mathematical_expression" => RichBlockMathematicalExpression::deserialize(deserializer)
                .map(Self::MathematicalExpression),
            "anchor" => RichBlockAnchor::deserialize(deserializer).map(Self::Anchor),
            "list" => RichBlockList::deserialize(deserializer).map(Self::List),
            "blockquote" => RichBlockBlockQuotation::deserialize(deserializer)
                .map(|v| Self::BlockQuotation(Box::new(v))),
            "expandable_blockquote" => RichBlockExpandableBlockQuotation::deserialize(deserializer)
                .map(|v| Self::ExpandableBlockQuotation(Box::new(v))),
            "pullquote" => RichBlockPullQuotation::deserialize(deserializer)
                .map(|v| Self::PullQuotation(Box::new(v))),
            "collage" => {
                RichBlockCollage::deserialize(deserializer).map(|v| Self::Collage(Box::new(v)))
            }
            "slideshow" => {
                RichBlockSlideshow::deserialize(deserializer).map(|v| Self::Slideshow(Box::new(v)))
            }
            "table" => RichBlockTable::deserialize(deserializer).map(|v| Self::Table(Box::new(v))),
            "details" => {
                RichBlockDetails::deserialize(deserializer).map(|v| Self::Details(Box::new(v)))
            }
            "map" => RichBlockMap::deserialize(deserializer).map(|v| Self::Map(Box::new(v))),
            "buttons" => RichBlockButtons::deserialize(deserializer).map(Self::Buttons),
            "animation" => {
                RichBlockAnimation::deserialize(deserializer).map(|v| Self::Animation(Box::new(v)))
            }
            "audio" => RichBlockAudio::deserialize(deserializer).map(|v| Self::Audio(Box::new(v))),
            "document" => {
                RichBlockDocument::deserialize(deserializer).map(|v| Self::Document(Box::new(v)))
            }
            "photo" => RichBlockPhoto::deserialize(deserializer).map(|v| Self::Photo(Box::new(v))),
            "video" => RichBlockVideo::deserialize(deserializer).map(|v| Self::Video(Box::new(v))),
            "voice_note" => {
                RichBlockVoiceNote::deserialize(deserializer).map(|v| Self::VoiceNote(Box::new(v)))
            }
            "thinking" => {
                RichBlockThinking::deserialize(deserializer).map(|v| Self::Thinking(Box::new(v)))
            }
            other => Err(de::Error::custom(format!(
                "unknown RichBlock type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for RichBlock {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object represents a rich formatted text. Currently, it can be either a String for plain text, an Array of RichText, or any of the following types: - RichTextBold - RichTextItalic - RichTextUnderline - RichTextStrikethrough - RichTextSpoiler - RichTextDateTime - RichTextTextMention - RichTextSubscript - RichTextSuperscript - RichTextMarked - RichTextCode - RichTextCustomEmoji - RichTextMathematicalExpression - RichTextUrl - RichTextEmailAddress - RichTextPhoneNumber - RichTextBankCardNumber - RichTextTonAddress - RichTextMention - RichTextHashtag - RichTextCashtag - RichTextBotCommand - RichTextButton - RichTextAnchor - RichTextAnchorLink - RichTextReference - RichTextReferenceLink
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RichText {
    /// Plain unformatted text string.
    Plain(String),
    /// Sequence of rich text nodes.
    Group(Vec<Self>),
    /// `RichTextBold` rich text node (`type = "bold"`).
    Bold(Box<RichTextBold>),
    /// `RichTextItalic` rich text node (`type = "italic"`).
    Italic(Box<RichTextItalic>),
    /// `RichTextUnderline` rich text node (`type = "underline"`).
    Underline(Box<RichTextUnderline>),
    /// `RichTextStrikethrough` rich text node (`type = "strikethrough"`).
    Strikethrough(Box<RichTextStrikethrough>),
    /// `RichTextSpoiler` rich text node (`type = "spoiler"`).
    Spoiler(Box<RichTextSpoiler>),
    /// `RichTextDateTime` rich text node (`type = "date_time"`).
    DateTime(Box<RichTextDateTime>),
    /// `RichTextTextMention` rich text node (`type = "text_mention"`).
    TextMention(Box<RichTextTextMention>),
    /// `RichTextSubscript` rich text node (`type = "subscript"`).
    Subscript(Box<RichTextSubscript>),
    /// `RichTextSuperscript` rich text node (`type = "superscript"`).
    Superscript(Box<RichTextSuperscript>),
    /// `RichTextMarked` rich text node (`type = "marked"`).
    Marked(Box<RichTextMarked>),
    /// `RichTextCode` rich text node (`type = "code"`).
    Code(Box<RichTextCode>),
    /// `RichTextCustomEmoji` rich text node (`type = "custom_emoji"`).
    CustomEmoji(Box<RichTextCustomEmoji>),
    /// `RichTextMathematicalExpression` rich text node (`type = "mathematical_expression"`).
    MathematicalExpression(Box<RichTextMathematicalExpression>),
    /// `RichTextUrl` rich text node (`type = "url"`).
    Url(Box<RichTextUrl>),
    /// `RichTextEmailAddress` rich text node (`type = "email_address"`).
    EmailAddress(Box<RichTextEmailAddress>),
    /// `RichTextPhoneNumber` rich text node (`type = "phone_number"`).
    PhoneNumber(Box<RichTextPhoneNumber>),
    /// `RichTextBankCardNumber` rich text node (`type = "bank_card_number"`).
    BankCardNumber(Box<RichTextBankCardNumber>),
    /// `RichTextTonAddress` rich text node (`type = "ton_address"`).
    TonAddress(Box<RichTextTonAddress>),
    /// `RichTextMention` rich text node (`type = "mention"`).
    Mention(Box<RichTextMention>),
    /// `RichTextHashtag` rich text node (`type = "hashtag"`).
    Hashtag(Box<RichTextHashtag>),
    /// `RichTextCashtag` rich text node (`type = "cashtag"`).
    Cashtag(Box<RichTextCashtag>),
    /// `RichTextBotCommand` rich text node (`type = "bot_command"`).
    BotCommand(Box<RichTextBotCommand>),
    /// `RichTextButton` rich text node (`type = "button"`).
    Button(Box<RichTextButton>),
    /// `RichTextAnchor` rich text node (`type = "anchor"`).
    Anchor(Box<RichTextAnchor>),
    /// `RichTextAnchorLink` rich text node (`type = "anchor_link"`).
    AnchorLink(Box<RichTextAnchorLink>),
    /// `RichTextReference` rich text node (`type = "reference"`).
    Reference(Box<RichTextReference>),
    /// `RichTextReferenceLink` rich text node (`type = "reference_link"`).
    ReferenceLink(Box<RichTextReferenceLink>),
}

impl Serialize for RichText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Plain(text) => text.serialize(serializer),
            Self::Group(items) => items.serialize(serializer),
            Self::Bold(inner) => serialize_with_tag("type", "bold", inner.as_ref(), serializer),
            Self::Italic(inner) => serialize_with_tag("type", "italic", inner.as_ref(), serializer),
            Self::Underline(inner) => {
                serialize_with_tag("type", "underline", inner.as_ref(), serializer)
            }
            Self::Strikethrough(inner) => {
                serialize_with_tag("type", "strikethrough", inner.as_ref(), serializer)
            }
            Self::Spoiler(inner) => {
                serialize_with_tag("type", "spoiler", inner.as_ref(), serializer)
            }
            Self::DateTime(inner) => {
                serialize_with_tag("type", "date_time", inner.as_ref(), serializer)
            }
            Self::TextMention(inner) => {
                serialize_with_tag("type", "text_mention", inner.as_ref(), serializer)
            }
            Self::Subscript(inner) => {
                serialize_with_tag("type", "subscript", inner.as_ref(), serializer)
            }
            Self::Superscript(inner) => {
                serialize_with_tag("type", "superscript", inner.as_ref(), serializer)
            }
            Self::Marked(inner) => serialize_with_tag("type", "marked", inner.as_ref(), serializer),
            Self::Code(inner) => serialize_with_tag("type", "code", inner.as_ref(), serializer),
            Self::CustomEmoji(inner) => {
                serialize_with_tag("type", "custom_emoji", inner.as_ref(), serializer)
            }
            Self::MathematicalExpression(inner) => serialize_with_tag(
                "type",
                "mathematical_expression",
                inner.as_ref(),
                serializer,
            ),
            Self::Url(inner) => serialize_with_tag("type", "url", inner.as_ref(), serializer),
            Self::EmailAddress(inner) => {
                serialize_with_tag("type", "email_address", inner.as_ref(), serializer)
            }
            Self::PhoneNumber(inner) => {
                serialize_with_tag("type", "phone_number", inner.as_ref(), serializer)
            }
            Self::BankCardNumber(inner) => {
                serialize_with_tag("type", "bank_card_number", inner.as_ref(), serializer)
            }
            Self::TonAddress(inner) => {
                serialize_with_tag("type", "ton_address", inner.as_ref(), serializer)
            }
            Self::Mention(inner) => {
                serialize_with_tag("type", "mention", inner.as_ref(), serializer)
            }
            Self::Hashtag(inner) => {
                serialize_with_tag("type", "hashtag", inner.as_ref(), serializer)
            }
            Self::Cashtag(inner) => {
                serialize_with_tag("type", "cashtag", inner.as_ref(), serializer)
            }
            Self::BotCommand(inner) => {
                serialize_with_tag("type", "bot_command", inner.as_ref(), serializer)
            }
            Self::Button(inner) => serialize_with_tag("type", "button", inner.as_ref(), serializer),
            Self::Anchor(inner) => serialize_with_tag("type", "anchor", inner.as_ref(), serializer),
            Self::AnchorLink(inner) => {
                serialize_with_tag("type", "anchor_link", inner.as_ref(), serializer)
            }
            Self::Reference(inner) => {
                serialize_with_tag("type", "reference", inner.as_ref(), serializer)
            }
            Self::ReferenceLink(inner) => {
                serialize_with_tag("type", "reference_link", inner.as_ref(), serializer)
            }
        }
    }
}

impl<'de> RichTextDispatch<'de> for RichText {
    fn from_plain(text: String) -> Self {
        Self::Plain(text)
    }
    fn from_group(items: Vec<Self>) -> Self {
        Self::Group(items)
    }
    fn dispatch_object<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "bold" => RichTextBold::deserialize(deserializer).map(|v| Self::Bold(Box::new(v))),
            "italic" => {
                RichTextItalic::deserialize(deserializer).map(|v| Self::Italic(Box::new(v)))
            }
            "underline" => {
                RichTextUnderline::deserialize(deserializer).map(|v| Self::Underline(Box::new(v)))
            }
            "strikethrough" => RichTextStrikethrough::deserialize(deserializer)
                .map(|v| Self::Strikethrough(Box::new(v))),
            "spoiler" => {
                RichTextSpoiler::deserialize(deserializer).map(|v| Self::Spoiler(Box::new(v)))
            }
            "date_time" => {
                RichTextDateTime::deserialize(deserializer).map(|v| Self::DateTime(Box::new(v)))
            }
            "text_mention" => RichTextTextMention::deserialize(deserializer)
                .map(|v| Self::TextMention(Box::new(v))),
            "subscript" => {
                RichTextSubscript::deserialize(deserializer).map(|v| Self::Subscript(Box::new(v)))
            }
            "superscript" => RichTextSuperscript::deserialize(deserializer)
                .map(|v| Self::Superscript(Box::new(v))),
            "marked" => {
                RichTextMarked::deserialize(deserializer).map(|v| Self::Marked(Box::new(v)))
            }
            "code" => RichTextCode::deserialize(deserializer).map(|v| Self::Code(Box::new(v))),
            "custom_emoji" => RichTextCustomEmoji::deserialize(deserializer)
                .map(|v| Self::CustomEmoji(Box::new(v))),
            "mathematical_expression" => RichTextMathematicalExpression::deserialize(deserializer)
                .map(|v| Self::MathematicalExpression(Box::new(v))),
            "url" => RichTextUrl::deserialize(deserializer).map(|v| Self::Url(Box::new(v))),
            "email_address" => RichTextEmailAddress::deserialize(deserializer)
                .map(|v| Self::EmailAddress(Box::new(v))),
            "phone_number" => RichTextPhoneNumber::deserialize(deserializer)
                .map(|v| Self::PhoneNumber(Box::new(v))),
            "bank_card_number" => RichTextBankCardNumber::deserialize(deserializer)
                .map(|v| Self::BankCardNumber(Box::new(v))),
            "ton_address" => {
                RichTextTonAddress::deserialize(deserializer).map(|v| Self::TonAddress(Box::new(v)))
            }
            "mention" => {
                RichTextMention::deserialize(deserializer).map(|v| Self::Mention(Box::new(v)))
            }
            "hashtag" => {
                RichTextHashtag::deserialize(deserializer).map(|v| Self::Hashtag(Box::new(v)))
            }
            "cashtag" => {
                RichTextCashtag::deserialize(deserializer).map(|v| Self::Cashtag(Box::new(v)))
            }
            "bot_command" => {
                RichTextBotCommand::deserialize(deserializer).map(|v| Self::BotCommand(Box::new(v)))
            }
            "button" => {
                RichTextButton::deserialize(deserializer).map(|v| Self::Button(Box::new(v)))
            }
            "anchor" => {
                RichTextAnchor::deserialize(deserializer).map(|v| Self::Anchor(Box::new(v)))
            }
            "anchor_link" => {
                RichTextAnchorLink::deserialize(deserializer).map(|v| Self::AnchorLink(Box::new(v)))
            }
            "reference" => {
                RichTextReference::deserialize(deserializer).map(|v| Self::Reference(Box::new(v)))
            }
            "reference_link" => RichTextReferenceLink::deserialize(deserializer)
                .map(|v| Self::ReferenceLink(Box::new(v))),
            other => Err(de::Error::custom(format!("unknown RichText type: {other}"))),
        }
    }
}

impl<'de> Deserialize<'de> for RichText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_rich_text(deserializer)
    }
}

/// Describes the type of a clickable area on a story. Currently, it can be one of - StoryAreaTypeLocation - StoryAreaTypeSuggestedReaction - StoryAreaTypeLink - StoryAreaTypeWeather - StoryAreaTypeUniqueGift
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum StoryAreaType {
    /// `StoryAreaTypeLocation` variant (`type = "location"`).
    Location(Box<StoryAreaTypeLocation>),
    /// `StoryAreaTypeSuggestedReaction` variant (`type = "suggested_reaction"`).
    SuggestedReaction(StoryAreaTypeSuggestedReaction),
    /// `StoryAreaTypeLink` variant (`type = "link"`).
    Link(StoryAreaTypeLink),
    /// `StoryAreaTypeWeather` variant (`type = "weather"`).
    Weather(StoryAreaTypeWeather),
    /// `StoryAreaTypeUniqueGift` variant (`type = "unique_gift"`).
    UniqueGift(StoryAreaTypeUniqueGift),
}

impl Serialize for StoryAreaType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Location(inner) => {
                serialize_with_tag("type", "location", inner.as_ref(), serializer)
            }
            Self::SuggestedReaction(inner) => {
                serialize_with_tag("type", "suggested_reaction", inner, serializer)
            }
            Self::Link(inner) => serialize_with_tag("type", "link", inner, serializer),
            Self::Weather(inner) => serialize_with_tag("type", "weather", inner, serializer),
            Self::UniqueGift(inner) => serialize_with_tag("type", "unique_gift", inner, serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for StoryAreaType {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "location" => StoryAreaTypeLocation::deserialize(deserializer)
                .map(|v| Self::Location(Box::new(v))),
            "suggested_reaction" => StoryAreaTypeSuggestedReaction::deserialize(deserializer)
                .map(Self::SuggestedReaction),
            "link" => StoryAreaTypeLink::deserialize(deserializer).map(Self::Link),
            "weather" => StoryAreaTypeWeather::deserialize(deserializer).map(Self::Weather),
            "unique_gift" => {
                StoryAreaTypeUniqueGift::deserialize(deserializer).map(Self::UniqueGift)
            }
            other => Err(de::Error::custom(format!(
                "unknown StoryAreaType type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for StoryAreaType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes the source of a transaction, or its recipient for outgoing transactions. Currently, it can be one of - TransactionPartnerUser - TransactionPartnerChat - TransactionPartnerAffiliateProgram - TransactionPartnerFragment - TransactionPartnerTelegramAds - TransactionPartnerTelegramApi - TransactionPartnerOther
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum TransactionPartner {
    /// `TransactionPartnerUser` variant (`type = "user"`).
    User(Box<TransactionPartnerUser>),
    /// `TransactionPartnerChat` variant (`type = "chat"`).
    Chat(Box<TransactionPartnerChat>),
    /// `TransactionPartnerAffiliateProgram` variant (`type = "affiliate_program"`).
    AffiliateProgram(Box<TransactionPartnerAffiliateProgram>),
    /// `TransactionPartnerFragment` variant (`type = "fragment"`).
    Fragment(TransactionPartnerFragment),
    /// `TransactionPartnerTelegramAds` variant (`type = "telegram_ads"`).
    TelegramAds(TransactionPartnerTelegramAds),
    /// `TransactionPartnerTelegramApi` variant (`type = "telegram_api"`).
    TelegramApi(TransactionPartnerTelegramApi),
    /// `TransactionPartnerOther` variant (`type = "other"`).
    Other(TransactionPartnerOther),
}

impl Serialize for TransactionPartner {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::User(inner) => serialize_with_tag("type", "user", inner.as_ref(), serializer),
            Self::Chat(inner) => serialize_with_tag("type", "chat", inner.as_ref(), serializer),
            Self::AffiliateProgram(inner) => {
                serialize_with_tag("type", "affiliate_program", inner.as_ref(), serializer)
            }
            Self::Fragment(inner) => serialize_with_tag("type", "fragment", inner, serializer),
            Self::TelegramAds(inner) => {
                serialize_with_tag("type", "telegram_ads", inner, serializer)
            }
            Self::TelegramApi(inner) => {
                serialize_with_tag("type", "telegram_api", inner, serializer)
            }
            Self::Other(inner) => serialize_with_tag("type", "other", inner, serializer),
        }
    }
}

impl<'de> TaggedDispatch<'de> for TransactionPartner {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "user" => {
                TransactionPartnerUser::deserialize(deserializer).map(|v| Self::User(Box::new(v)))
            }
            "chat" => {
                TransactionPartnerChat::deserialize(deserializer).map(|v| Self::Chat(Box::new(v)))
            }
            "affiliate_program" => TransactionPartnerAffiliateProgram::deserialize(deserializer)
                .map(|v| Self::AffiliateProgram(Box::new(v))),
            "fragment" => TransactionPartnerFragment::deserialize(deserializer).map(Self::Fragment),
            "telegram_ads" => {
                TransactionPartnerTelegramAds::deserialize(deserializer).map(Self::TelegramAds)
            }
            "telegram_api" => {
                TransactionPartnerTelegramApi::deserialize(deserializer).map(Self::TelegramApi)
            }
            "other" => TransactionPartnerOther::deserialize(deserializer).map(Self::Other),
            other => Err(de::Error::custom(format!(
                "unknown TransactionPartner type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for TransactionPartner {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes the type of a query from a widget. Currently, it can be one of - WidgetQueryTypeData - WidgetQueryTypeSignData - WidgetQueryTypeSentTransaction
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum WidgetQueryType {
    /// `WidgetQueryTypeData` variant (`type = "data"`).
    Data(WidgetQueryTypeData),
    /// `WidgetQueryTypeSignData` variant (`type = "sign_data"`).
    SignData(WidgetQueryTypeSignData),
    /// `WidgetQueryTypeSentTransaction` variant (`type = "sent_transaction"`).
    SentTransaction(WidgetQueryTypeSentTransaction),
}

impl Serialize for WidgetQueryType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Data(inner) => serialize_with_tag("type", "data", inner, serializer),
            Self::SignData(inner) => serialize_with_tag("type", "sign_data", inner, serializer),
            Self::SentTransaction(inner) => {
                serialize_with_tag("type", "sent_transaction", inner, serializer)
            }
        }
    }
}

impl<'de> TaggedDispatch<'de> for WidgetQueryType {
    const TAG_KEY: &'static str = "type";
    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {
        match tag {
            "data" => WidgetQueryTypeData::deserialize(deserializer).map(Self::Data),
            "sign_data" => WidgetQueryTypeSignData::deserialize(deserializer).map(Self::SignData),
            "sent_transaction" => {
                WidgetQueryTypeSentTransaction::deserialize(deserializer).map(Self::SentTransaction)
            }
            other => Err(de::Error::custom(format!(
                "unknown WidgetQueryType type: {other}"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for WidgetQueryType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_union(deserializer)
    }
}

/// This object describes the types of gifts that can be gifted to a user or a chat.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors Telegram Bot API schema"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptedGiftTypes {
    /// True, if unlimited regular gifts are accepted
    pub unlimited_gifts: bool,
    /// True, if limited regular gifts are accepted
    pub limited_gifts: bool,
    /// True, if unique gifts or gifts that can be upgraded to unique for free are accepted
    pub unique_gifts: bool,
    /// True, if a Telegram Premium subscription is accepted
    pub premium_subscription: bool,
    /// True, if transfers of unique gifts from channels are accepted
    pub gifts_from_channels: bool,
}
impl AcceptedGiftTypes {
    /// Construct a value with only the required fields set.
    #[allow(clippy::fn_params_excessive_bools)]
    pub fn new(
        unlimited_gifts: bool,
        limited_gifts: bool,
        unique_gifts: bool,
        premium_subscription: bool,
        gifts_from_channels: bool,
    ) -> Self {
        Self {
            unlimited_gifts,
            limited_gifts,
            unique_gifts,
            premium_subscription,
            gifts_from_channels,
        }
    }
}

/// Contains information about the affiliate that received a commission via this transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AffiliateInfo {
    /// Optional. The bot or the user that received an affiliate commission if it was received by a bot or a user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affiliate_user: Option<Box<User>>,
    /// Optional. The chat that received an affiliate commission if it was received by a chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affiliate_chat: Option<Box<Chat>>,
    /// The number of Telegram Stars received by the affiliate for each 1000 Telegram Stars received by the bot from referred users
    pub commission_per_mille: i64,
    /// Integer amount of Telegram Stars received by the affiliate from the transaction, rounded to 0; can be negative for refunds
    pub amount: i64,
    /// Optional. The number of 1/1000000000 shares of Telegram Stars received by the affiliate; from -999999999 to 999999999; can be negative for refunds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nanostar_amount: Option<i64>,
}

/// This object represents an animation file (GIF or H.264/MPEG-4 AVC video without sound).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Animation {
    /// Identifier for this file, which can be used to download or reuse the file
    pub file_id: String,
    /// Unique identifier for this file, which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub file_unique_id: String,
    /// Video width as defined by the sender
    pub width: i64,
    /// Video height as defined by the sender
    pub height: i64,
    /// Duration of the video in seconds as defined by the sender
    pub duration: i64,
    /// Optional. Animation thumbnail as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<PhotoSize>,
    /// Optional. Original animation filename as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    /// Optional. MIME type of the file as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Optional. File size in bytes. It can be bigger than 2^31 and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
}

/// Describes the position of a rectangle area on a story media or a TON wallet card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AreaPosition {
    /// The abscissa of the area's center, as a percentage of the media or the card width
    pub x_percentage: f64,
    /// The ordinate of the area's center, as a percentage of the media or the card height
    pub y_percentage: f64,
    /// The width of the area's rectangle, as a percentage of the media or the card width
    pub width_percentage: f64,
    /// The height of the area's rectangle, as a percentage of the media or the card height
    pub height_percentage: f64,
    /// The clockwise rotation angle of the rectangle, in degrees; 0-360
    pub rotation_angle: f64,
    /// The radius of the rectangle corner rounding, as a percentage of the media or the card width
    pub corner_radius_percentage: f64,
}
impl AreaPosition {
    /// Construct a value with only the required fields set.
    pub fn new(
        x_percentage: f64,
        y_percentage: f64,
        width_percentage: f64,
        height_percentage: f64,
        rotation_angle: f64,
        corner_radius_percentage: f64,
    ) -> Self {
        Self {
            x_percentage,
            y_percentage,
            width_percentage,
            height_percentage,
            rotation_angle,
            corner_radius_percentage,
        }
    }
}

/// This object represents an audio file to be treated as music by the Telegram clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Audio {
    /// Identifier for this file, which can be used to download or reuse the file
    pub file_id: String,
    /// Unique identifier for this file, which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub file_unique_id: String,
    /// Duration of the audio in seconds as defined by the sender
    pub duration: i64,
    /// Optional. Performer of the audio as defined by the sender or by audio tags
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performer: Option<String>,
    /// Optional. Title of the audio as defined by the sender or by audio tags
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional. Original filename as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    /// Optional. MIME type of the file as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Optional. File size in bytes. It can be bigger than 2^31 and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
    /// Optional. Thumbnail of the album cover to which the music file belongs
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<PhotoSize>,
}

/// The background is a freeform gradient that rotates after every message in the chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundFillFreeformGradient {
    /// A list of the 3 or 4 base colors that are used to generate the freeform gradient in the RGB24 format
    pub colors: Vec<i64>,
}

impl TaggedVariant for BackgroundFillFreeformGradient {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "freeform_gradient";
}

/// The background is a gradient fill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundFillGradient {
    /// Top color of the gradient in the RGB24 format
    pub top_color: i64,
    /// Bottom color of the gradient in the RGB24 format
    pub bottom_color: i64,
    /// Clockwise rotation angle of the background fill in degrees; 0-359
    pub rotation_angle: i64,
}

impl TaggedVariant for BackgroundFillGradient {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "gradient";
}

/// The background is filled using the selected color.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundFillSolid {
    /// The color of the background fill in the RGB24 format
    pub color: i64,
}

impl TaggedVariant for BackgroundFillSolid {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "solid";
}

/// The background is taken directly from a built-in chat theme.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundTypeChatTheme {
    /// Name of the chat theme, which is usually an emoji
    pub theme_name: String,
}

impl TaggedVariant for BackgroundTypeChatTheme {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "chat_theme";
}

/// The background is automatically filled based on the selected colors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundTypeFill {
    /// The background fill
    pub fill: BackgroundFill,
    /// Dimming of the background in dark themes, as a percentage; 0-100
    pub dark_theme_dimming: i64,
}

impl TaggedVariant for BackgroundTypeFill {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "fill";
}

/// The background is a .PNG or .TGV (gzipped subset of SVG with MIME type "application/x-tgwallpattern") pattern to be combined with the background fill chosen by the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundTypePattern {
    /// Document with the pattern
    pub document: Document,
    /// The background fill that is combined with the pattern
    pub fill: BackgroundFill,
    /// Intensity of the pattern when it is shown above the filled background; 0-100
    pub intensity: i64,
    /// Optional. True, if the background fill must be applied only to the pattern itself. All other pixels are black in this case. For dark themes only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_inverted: Option<bool>,
    /// Optional. True, if the background moves slightly when the device is tilted
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_moving: Option<bool>,
}

impl TaggedVariant for BackgroundTypePattern {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "pattern";
}

/// The background is a wallpaper in the JPEG format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundTypeWallpaper {
    /// Document with the wallpaper
    pub document: Document,
    /// Dimming of the background in dark themes, as a percentage; 0-100
    pub dark_theme_dimming: i64,
    /// Optional. True, if the wallpaper is downscaled to fit in a 450x450 square and then box-blurred with radius 12
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_blurred: Option<bool>,
    /// Optional. True, if the background moves slightly when the device is tilted
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_moving: Option<bool>,
}

impl TaggedVariant for BackgroundTypeWallpaper {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "wallpaper";
}

/// Describes the birthdate of a user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Birthdate {
    /// Day of the user's birth; 1-31
    pub day: i64,
    /// Month of the user's birth; 1-12
    pub month: i64,
    /// Optional. Year of the user's birth
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<i64>,
}

/// This object describes the access settings of a bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAccessSettings {
    /// True, if only selected users can access the bot. The bot's owner can always access it.
    pub is_access_restricted: bool,
    /// Optional. The list of other users who have access to the bot if the access is restricted
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_users: Option<Vec<User>>,
}

/// This object represents a bot command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotCommand {
    /// Text of the command; 1-32 characters. Can contain only lowercase English letters, digits and underscores.
    pub command: String,
    /// Description of the command; 1-256 characters
    pub description: String,
    /// Optional. True, if the command sends an ephemeral message, which can be seen only by the sender of the message and the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_ephemeral: Option<bool>,
}
impl BotCommand {
    /// Construct a value with only the required fields set.
    pub fn new(command: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            description: description.into(),
            is_ephemeral: None,
        }
    }
    /// Set [`Self::is_ephemeral`].
    #[must_use]
    pub fn is_ephemeral(mut self, value: bool) -> Self {
        self.is_ephemeral = Some(value);
        self
    }
}

/// Represents the scope of bot commands, covering all group and supergroup chat administrators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BotCommandScopeAllChatAdministrators {}
impl BotCommandScopeAllChatAdministrators {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl TaggedVariant for BotCommandScopeAllChatAdministrators {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "all_chat_administrators";
}

/// Represents the scope of bot commands, covering all group and supergroup chats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BotCommandScopeAllGroupChats {}
impl BotCommandScopeAllGroupChats {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl TaggedVariant for BotCommandScopeAllGroupChats {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "all_group_chats";
}

/// Represents the scope of bot commands, covering all private chats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BotCommandScopeAllPrivateChats {}
impl BotCommandScopeAllPrivateChats {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl TaggedVariant for BotCommandScopeAllPrivateChats {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "all_private_chats";
}

/// Represents the scope of bot commands, covering a specific chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotCommandScopeChat {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username. Channel direct messages chats and channel chats aren't supported.
    pub chat_id: ChatId,
}
impl BotCommandScopeChat {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl TaggedVariant for BotCommandScopeChat {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "chat";
}

/// Represents the scope of bot commands, covering all administrators of a specific group or supergroup chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotCommandScopeChatAdministrators {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username. Channel direct messages chats and channel chats aren't supported.
    pub chat_id: ChatId,
}
impl BotCommandScopeChatAdministrators {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>) -> Self {
        Self {
            chat_id: chat_id.into(),
        }
    }
}

impl TaggedVariant for BotCommandScopeChatAdministrators {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "chat_administrators";
}

/// Represents the scope of bot commands, covering a specific member of a group or supergroup chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotCommandScopeChatMember {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username. Channel direct messages chats and channel chats aren't supported.
    pub chat_id: ChatId,
    /// Unique identifier of the target user
    pub user_id: i64,
}
impl BotCommandScopeChatMember {
    /// Construct a value with only the required fields set.
    pub fn new(chat_id: impl Into<ChatId>, user_id: i64) -> Self {
        Self {
            chat_id: chat_id.into(),
            user_id,
        }
    }
}

impl TaggedVariant for BotCommandScopeChatMember {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "chat_member";
}

/// Represents the default scope of bot commands. Default commands are used if no commands with a narrower scope are specified for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BotCommandScopeDefault {}
impl BotCommandScopeDefault {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl TaggedVariant for BotCommandScopeDefault {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "default";
}

/// This object represents the bot's description.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotDescription {
    /// The bot's description
    pub description: String,
}

/// This object contains full information about the bot itself.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors Telegram Bot API schema"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BotFullInfo {
    /// Unique identifier for this bot. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a 64-bit integer or double-precision float type are safe for storing this identifier.
    pub id: i64,
    /// Always True
    pub is_bot: bool,
    /// Bot's first name
    pub first_name: String,
    /// Optional. Bot's username
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Optional. If non-empty, the list of all active usernames of the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_usernames: Option<Vec<String>>,
    /// True, if the bot can be added to groups
    pub can_join_groups: bool,
    /// True, if privacy mode is disabled for the bot
    pub can_read_all_group_messages: bool,
    /// True, if the bot supports guest queries from chats it is not a member of
    pub supports_guest_queries: bool,
    /// True, if the bot supports inline queries
    pub supports_inline_queries: bool,
    /// Optional. Placeholder for inline queries, which is shown in the input field after the bot's username; omitted if the default placeholder is used
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_query_placeholder: Option<String>,
    /// True, if the bot requests the location of the user with every inline query
    pub needs_inline_query_location: bool,
    /// True, if the bot can be connected to a user account to manage it
    pub can_connect_to_business: bool,
    /// True, if the bot has a main Web App
    pub has_main_web_app: bool,
    /// True, if the bot has forum topic mode enabled in private chats
    pub has_topics_enabled: bool,
    /// True, if the bot allows users to create and delete topics in private chats
    pub allows_users_to_create_topics: bool,
    /// True, if topics in private chats with the bot are shown in a sidebar
    pub has_topic_sidebar: bool,
    /// True, if other bots can be created to be controlled by the bot
    pub can_manage_bots: bool,
    /// True, if the bot supports join request queries and can be assigned to process them
    pub supports_join_request_queries: bool,
}

impl<'de> Deserialize<'de> for BotFullInfo {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[expect(
            clippy::struct_excessive_bools,
            reason = "mirrors Telegram Bot API schema"
        )]
        #[derive(Deserialize)]
        struct Raw {
            pub id: i64,
            pub is_bot: bool,
            pub first_name: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub username: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub active_usernames: Option<Vec<String>>,
            pub can_join_groups: bool,
            pub can_read_all_group_messages: bool,
            pub supports_guest_queries: bool,
            pub supports_inline_queries: bool,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub inline_query_placeholder: Option<String>,
            pub needs_inline_query_location: bool,
            pub can_connect_to_business: bool,
            pub has_main_web_app: bool,
            pub has_topics_enabled: bool,
            pub allows_users_to_create_topics: bool,
            pub has_topic_sidebar: bool,
            pub can_manage_bots: bool,
            pub supports_join_request_queries: bool,
        }
        let value = Value::deserialize(deserializer)?;
        if let Some(map) = value.as_object()
            && map.contains_key("id")
            && map.contains_key("is_bot")
            && map.contains_key("first_name")
            && !map.contains_key("can_join_groups")
        {
            return Err(de::Error::custom(
                "Bot API 10.5 changed `getMe` from `User` to `BotFullInfo`: missing bot capability fields such as `can_join_groups`; migrate `getMe` fixtures and `on_start` handlers to `BotFullInfo`",
            ));
        }
        let raw: Raw = from_value(value).map_err(de::Error::custom)?;
        Ok(Self {
            id: raw.id,
            is_bot: raw.is_bot,
            first_name: raw.first_name,
            username: raw.username,
            active_usernames: raw.active_usernames,
            can_join_groups: raw.can_join_groups,
            can_read_all_group_messages: raw.can_read_all_group_messages,
            supports_guest_queries: raw.supports_guest_queries,
            supports_inline_queries: raw.supports_inline_queries,
            inline_query_placeholder: raw.inline_query_placeholder,
            needs_inline_query_location: raw.needs_inline_query_location,
            can_connect_to_business: raw.can_connect_to_business,
            has_main_web_app: raw.has_main_web_app,
            has_topics_enabled: raw.has_topics_enabled,
            allows_users_to_create_topics: raw.allows_users_to_create_topics,
            has_topic_sidebar: raw.has_topic_sidebar,
            can_manage_bots: raw.can_manage_bots,
            supports_join_request_queries: raw.supports_join_request_queries,
        })
    }
}

/// This object represents the bot's name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotName {
    /// The bot's name
    pub name: String,
}

/// This object represents the bot's short description.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotShortDescription {
    /// The bot's short description
    pub short_description: String,
}

/// This object contains information about changes to a user payment subscription toward the current bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSubscriptionUpdated {
    /// User who subscribed for payments toward the bot
    pub user: User,
    /// Bot-specified invoice payload
    pub invoice_payload: String,
    /// The new state of the subscription. Currently, it can be one of "canceled" if the user canceled the subscription, "active" if the user re-enabled a previously canceled subscription, or "failed" if payment for the subscription failed.
    pub state: String,
}

/// Represents the rights of a business bot.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BusinessBotRights {
    /// Optional. True, if the bot can send and edit messages in the private chats that had incoming messages in the last 24 hours
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_reply: Option<bool>,
    /// Optional. True, if the bot can mark incoming private messages as read
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_read_messages: Option<bool>,
    /// Optional. True, if the bot can delete messages sent by the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_delete_sent_messages: Option<bool>,
    /// Optional. True, if the bot can delete all private messages in managed chats
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_delete_all_messages: Option<bool>,
    /// Optional. True, if the bot can edit the first and last name of the business account
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_edit_name: Option<bool>,
    /// Optional. True, if the bot can edit the bio of the business account
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_edit_bio: Option<bool>,
    /// Optional. True, if the bot can edit the profile photo of the business account
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_edit_profile_photo: Option<bool>,
    /// Optional. True, if the bot can edit the username of the business account
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_edit_username: Option<bool>,
    /// Optional. True, if the bot can change the privacy settings pertaining to gifts for the business account
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_change_gift_settings: Option<bool>,
    /// Optional. True, if the bot can view gifts and the amount of Telegram Stars owned by the business account
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_view_gifts_and_stars: Option<bool>,
    /// Optional. True, if the bot can convert regular gifts owned by the business account to Telegram Stars
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_convert_gifts_to_stars: Option<bool>,
    /// Optional. True, if the bot can transfer and upgrade gifts owned by the business account
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_transfer_and_upgrade_gifts: Option<bool>,
    /// Optional. True, if the bot can transfer Telegram Stars received by the business account to its own account, or use them to upgrade and transfer gifts
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_transfer_stars: Option<bool>,
    /// Optional. True, if the bot can post, edit and delete stories on behalf of the business account
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_manage_stories: Option<bool>,
}

/// Describes the connection of the bot with a business account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessConnection {
    /// Unique identifier of the business connection
    pub id: String,
    /// Business account user that created the business connection
    pub user: User,
    /// Identifier of a private chat with the user who created the business connection. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a 64-bit integer or double-precision float type are safe for storing this identifier.
    pub user_chat_id: i64,
    /// Date the connection was established in Unix time
    pub date: i64,
    /// Optional. Rights of the business bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rights: Option<Box<BusinessBotRights>>,
    /// True, if the connection is active
    pub is_enabled: bool,
}

/// Contains information about the start page settings of a Telegram Business account.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BusinessIntro {
    /// Optional. Title text of the business intro
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional. Message text of the business intro
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Optional. Sticker of the business intro
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker: Option<Box<Sticker>>,
}

/// Contains information about the location of a Telegram Business account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BusinessLocation {
    /// Address of the business
    pub address: String,
    /// Optional. Location of the business
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
}

/// This object is received when messages are deleted from a connected business account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessMessagesDeleted {
    /// Unique identifier of the business connection
    pub business_connection_id: String,
    /// Information about a chat in the business account. The bot may not have access to the chat or the corresponding user.
    pub chat: Chat,
    /// The list of identifiers of deleted messages in the chat of the business account
    pub message_ids: Vec<i64>,
}

/// Describes the opening hours of a business.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessOpeningHours {
    /// Unique name of the time zone for which the opening hours are defined
    pub time_zone_name: String,
    /// List of time intervals describing business opening hours
    pub opening_hours: Vec<BusinessOpeningHoursInterval>,
}

/// Describes an interval of time during which a business is open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessOpeningHoursInterval {
    /// The minute's sequence number in a week, starting on Monday, marking the start of the time interval during which the business is open; 0 - 7 * 24 * 60
    pub opening_minute: i64,
    /// The minute's sequence number in a week, starting on Monday, marking the end of the time interval during which the business is open; 0 - 8 * 24 * 60
    pub closing_minute: i64,
}

/// A placeholder, currently holds no information. Use BotFather to set up your game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CallbackGame {}
impl CallbackGame {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

/// This object represents an incoming callback query from a callback button in an inline keyboard or in a rich message. If the button that originated the query belongs to a message sent by the bot, the field message will be present, unless the field inline_message_id is used instead as specified by the parameter callback_query_mode of the method setMySettings. If the button belongs to a message sent via the bot (in inline mode), the field inline_message_id will be present. Exactly one of the fields data or game_short_name will be present.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CallbackQuery {
    /// Unique identifier for this query
    pub id: String,
    /// Sender
    pub from: User,
    /// Optional. Message sent by the bot with the callback button that originated the query
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<Box<MaybeInaccessibleMessage>>,
    /// Optional. Identifier of the message sent via the bot in inline mode, that originated the query. Can also be present for messages sent by the bot, depending on the parameter callback_query_mode of the method setMySettings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_message_id: Option<String>,
    /// Global identifier, uniquely corresponding to the chat to which the message with the callback button was sent. Useful for high scores in games.
    pub chat_instance: String,
    /// Optional. Data associated with the callback button. Be aware that the message originated the query can contain no callback buttons with this data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    /// Optional. Short name of a Game to be returned, serves as the unique identifier for the game
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_short_name: Option<String>,
}

/// This object represents a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chat {
    /// Unique identifier for this chat. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this identifier.
    pub id: i64,
    /// Type of the chat, can be either "private", "group", "supergroup" or "channel"
    #[serde(rename = "type")]
    pub kind: String,
    /// Optional. Title, for supergroups, channels and group chats
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional. Username, for private chats, supergroups and channels if available
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Optional. First name of the other party in a private chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_name: Option<String>,
    /// Optional. Last name of the other party in a private chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_name: Option<String>,
    /// Optional. True, if the supergroup chat is a forum (has topics enabled)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_forum: Option<bool>,
    /// Optional. True, if the chat is the direct messages chat of a channel
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_direct_messages: Option<bool>,
}

/// Represents the rights of an administrator in a chat.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors Telegram Bot API schema"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatAdministratorRights {
    /// True, if the user's presence in the chat is hidden
    pub is_anonymous: bool,
    /// True, if the administrator can access the chat event log, get boost list, see hidden supergroup and channel members, report spam messages, ignore slow mode, and send messages to the chat without paying Telegram Stars. Implied by any other administrator privilege.
    pub can_manage_chat: bool,
    /// True, if the administrator can delete messages of other users
    pub can_delete_messages: bool,
    /// True, if the administrator can manage video chats
    pub can_manage_video_chats: bool,
    /// True, if the administrator can restrict, ban or unban chat members, or access supergroup statistics
    pub can_restrict_members: bool,
    /// True, if the administrator can add new administrators with a subset of their own privileges or demote administrators that they have promoted, directly or indirectly (promoted by administrators that were appointed by the user)
    pub can_promote_members: bool,
    /// True, if the user is allowed to change the chat title, photo and other settings
    pub can_change_info: bool,
    /// True, if the user is allowed to invite new users to the chat
    pub can_invite_users: bool,
    /// True, if the administrator can post stories to the chat
    pub can_post_stories: bool,
    /// True, if the administrator can edit stories posted by other users, post stories to the chat page, pin chat stories, and access the chat's story archive
    pub can_edit_stories: bool,
    /// True, if the administrator can delete stories posted by other users
    pub can_delete_stories: bool,
    /// Optional. True, if the administrator can post messages in the channel, approve suggested posts, or access channel statistics; for channels only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_post_messages: Option<bool>,
    /// Optional. True, if the administrator can edit messages of other users and can pin messages; for channels only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_edit_messages: Option<bool>,
    /// Optional. True, if the user is allowed to pin messages; for groups and supergroups only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_pin_messages: Option<bool>,
    /// Optional. True, if the user is allowed to create, rename, close, and reopen forum topics; for supergroups only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_manage_topics: Option<bool>,
    /// Optional. True, if the administrator can manage direct messages of the channel and decline suggested posts; for channels only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_manage_direct_messages: Option<bool>,
    /// Optional. True, if the administrator can edit the tags of regular members; for groups and supergroups only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_manage_tags: Option<bool>,
    /// True, if the administrator can manage chat welcome messages or directly send them in the case of bots
    pub can_send_welcome_messages: bool,
}
impl ChatAdministratorRights {
    /// Construct a value with only the required fields set.
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::fn_params_excessive_bools)]
    pub fn new(
        is_anonymous: bool,
        can_manage_chat: bool,
        can_delete_messages: bool,
        can_manage_video_chats: bool,
        can_restrict_members: bool,
        can_promote_members: bool,
        can_change_info: bool,
        can_invite_users: bool,
        can_post_stories: bool,
        can_edit_stories: bool,
        can_delete_stories: bool,
        can_send_welcome_messages: bool,
    ) -> Self {
        Self {
            is_anonymous,
            can_manage_chat,
            can_delete_messages,
            can_manage_video_chats,
            can_restrict_members,
            can_promote_members,
            can_change_info,
            can_invite_users,
            can_post_stories,
            can_edit_stories,
            can_delete_stories,
            can_post_messages: None,
            can_edit_messages: None,
            can_pin_messages: None,
            can_manage_topics: None,
            can_manage_direct_messages: None,
            can_manage_tags: None,
            can_send_welcome_messages,
        }
    }
    /// Set [`Self::can_post_messages`].
    #[must_use]
    pub fn can_post_messages(mut self, value: bool) -> Self {
        self.can_post_messages = Some(value);
        self
    }
    /// Set [`Self::can_edit_messages`].
    #[must_use]
    pub fn can_edit_messages(mut self, value: bool) -> Self {
        self.can_edit_messages = Some(value);
        self
    }
    /// Set [`Self::can_pin_messages`].
    #[must_use]
    pub fn can_pin_messages(mut self, value: bool) -> Self {
        self.can_pin_messages = Some(value);
        self
    }
    /// Set [`Self::can_manage_topics`].
    #[must_use]
    pub fn can_manage_topics(mut self, value: bool) -> Self {
        self.can_manage_topics = Some(value);
        self
    }
    /// Set [`Self::can_manage_direct_messages`].
    #[must_use]
    pub fn can_manage_direct_messages(mut self, value: bool) -> Self {
        self.can_manage_direct_messages = Some(value);
        self
    }
    /// Set [`Self::can_manage_tags`].
    #[must_use]
    pub fn can_manage_tags(mut self, value: bool) -> Self {
        self.can_manage_tags = Some(value);
        self
    }
}

/// This object represents a chat background.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatBackground {
    /// Type of the background
    #[serde(rename = "type")]
    pub kind: BackgroundType,
}

/// This object contains information about a chat boost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatBoost {
    /// Unique identifier of the boost
    pub boost_id: String,
    /// Point in time (Unix timestamp) when the chat was boosted
    pub add_date: i64,
    /// Point in time (Unix timestamp) when the boost will automatically expire, unless the booster's Telegram Premium subscription is prolonged
    pub expiration_date: i64,
    /// Source of the added boost
    pub source: ChatBoostSource,
}

/// This object represents a service message about a user boosting a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatBoostAdded {
    /// Number of boosts added by the user
    pub boost_count: i64,
}

/// This object represents a boost removed from a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatBoostRemoved {
    /// Chat which was boosted
    pub chat: Chat,
    /// Unique identifier of the boost
    pub boost_id: String,
    /// Point in time (Unix timestamp) when the boost was removed
    pub remove_date: i64,
    /// Source of the removed boost
    pub source: ChatBoostSource,
}

/// The boost was obtained by the creation of Telegram Premium gift codes to boost a chat. Each such code boosts the chat 4 times for the duration of the corresponding Telegram Premium subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatBoostSourceGiftCode {
    /// User for which the gift code was created
    pub user: User,
}

impl TaggedVariant for ChatBoostSourceGiftCode {
    const TAG_KEY: &'static str = "source";
    const TAG_VALUE: &'static str = "gift_code";
}

/// The boost was obtained by the creation of a Telegram Premium or a Telegram Star giveaway. This boosts the chat 4 times for the duration of the corresponding Telegram Premium subscription for Telegram Premium giveaways and prize_star_count / 500 times for one year for Telegram Star giveaways.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatBoostSourceGiveaway {
    /// Identifier of a message in the chat with the giveaway; the message could have been deleted already. May be 0 if the message isn't sent yet.
    pub giveaway_message_id: i64,
    /// Optional. User that won the prize in the giveaway if any; for Telegram Premium giveaways only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<Box<User>>,
    /// Optional. The number of Telegram Stars to be split between giveaway winners; for Telegram Star giveaways only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prize_star_count: Option<i64>,
    /// Optional. True, if the giveaway was completed, but there was no user to win the prize
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_unclaimed: Option<bool>,
}

impl TaggedVariant for ChatBoostSourceGiveaway {
    const TAG_KEY: &'static str = "source";
    const TAG_VALUE: &'static str = "giveaway";
}

/// The boost was obtained by subscribing to Telegram Premium or by gifting a Telegram Premium subscription to another user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatBoostSourcePremium {
    /// User that boosted the chat
    pub user: User,
}

impl TaggedVariant for ChatBoostSourcePremium {
    const TAG_KEY: &'static str = "source";
    const TAG_VALUE: &'static str = "premium";
}

/// This object represents a boost added to a chat or changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatBoostUpdated {
    /// Chat which was boosted
    pub chat: Chat,
    /// Information about the chat boost
    pub boost: ChatBoost,
}

/// This object contains full information about a chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatFullInfo {
    /// Unique identifier for this chat. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this identifier.
    pub id: i64,
    /// Type of the chat, can be either "private", "group", "supergroup" or "channel"
    #[serde(rename = "type")]
    pub kind: String,
    /// Optional. Title, for supergroups, channels and group chats
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional. Username, for private chats, supergroups and channels if available
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Optional. First name of the other party in a private chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_name: Option<String>,
    /// Optional. Last name of the other party in a private chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_name: Option<String>,
    /// Optional. True, if the supergroup chat is a forum (has topics enabled)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_forum: Option<bool>,
    /// Optional. True, if the chat is the direct messages chat of a channel
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_direct_messages: Option<bool>,
    /// Identifier of the accent color for the chat name and backgrounds of the chat photo, reply header, and link preview. See accent colors for more details.
    pub accent_color_id: i64,
    /// The maximum number of reactions that can be set on a message in the chat
    pub max_reaction_count: i64,
    /// Optional. Chat photo
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<ChatPhoto>,
    /// Optional. If non-empty, the list of all active chat usernames; for private chats, supergroups and channels
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_usernames: Option<Vec<String>>,
    /// Optional. For private chats, the date of birth of the user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub birthdate: Option<Birthdate>,
    /// Optional. For private chats with business accounts, the intro of the business
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_intro: Option<Box<BusinessIntro>>,
    /// Optional. For private chats with business accounts, the location of the business
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_location: Option<BusinessLocation>,
    /// Optional. For private chats with business accounts, the opening hours of the business
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_opening_hours: Option<BusinessOpeningHours>,
    /// Optional. For private chats, the personal channel of the user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal_chat: Option<Box<Chat>>,
    /// Optional. Information about the corresponding channel chat; for direct messages chats only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_chat: Option<Box<Chat>>,
    /// Optional. List of available reactions allowed in the chat. If omitted, then all emoji reactions are allowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_reactions: Option<Vec<ReactionType>>,
    /// Optional. Custom emoji identifier of the emoji chosen by the chat for the reply header and link preview background
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_custom_emoji_id: Option<String>,
    /// Optional. Identifier of the accent color for the chat's profile background. See profile accent colors for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_accent_color_id: Option<i64>,
    /// Optional. Custom emoji identifier of the emoji chosen by the chat for its profile background
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_background_custom_emoji_id: Option<String>,
    /// Optional. Custom emoji identifier of the emoji status of the chat or the other party in a private chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_status_custom_emoji_id: Option<String>,
    /// Optional. Expiration date of the emoji status of the chat or the other party in a private chat, in Unix time, if any
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_status_expiration_date: Option<i64>,
    /// Optional. Bio of the other party in a private chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bio: Option<String>,
    /// Optional. True, if privacy settings of the other party in the private chat allows to use `tg://user?id=<user_id>` links only in chats with the user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_private_forwards: Option<bool>,
    /// Optional. True, if the privacy settings of the other party restrict sending voice and video note messages in the private chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_restricted_voice_and_video_messages: Option<bool>,
    /// Optional. True, if users need to join the supergroup before they can send messages
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_to_send_messages: Option<bool>,
    /// Optional. True, if all users directly joining the supergroup without using an invite link need to be approved by supergroup administrators
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_by_request: Option<bool>,
    /// Optional. Description, for groups, supergroups and channel chats
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional. Primary invite link, for groups, supergroups and channel chats
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite_link: Option<String>,
    /// Optional. The most recent pinned message (by sending date)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_message: Option<Box<Message>>,
    /// Optional. Default chat member permissions, for groups and supergroups
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Box<ChatPermissions>>,
    /// Information about types of gifts that are accepted by the chat or by the corresponding user for private chats
    pub accepted_gift_types: AcceptedGiftTypes,
    /// Optional. True, if paid media messages can be sent or forwarded to the channel chat. The field is available only for channel chats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_send_paid_media: Option<bool>,
    /// Optional. For supergroups, the minimum allowed delay between consecutive messages sent by each unprivileged user; in seconds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slow_mode_delay: Option<i64>,
    /// Optional. For supergroups, the minimum number of boosts that a non-administrator user needs to add in order to ignore slow mode and chat permissions
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unrestrict_boost_count: Option<i64>,
    /// Optional. The time after which all messages sent to the chat will be automatically deleted; in seconds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_auto_delete_time: Option<i64>,
    /// Optional. True, if aggressive anti-spam checks are enabled in the supergroup. The field is only available to chat administrators.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_aggressive_anti_spam_enabled: Option<bool>,
    /// Optional. True, if non-administrators can only get the list of bots and administrators in the chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_hidden_members: Option<bool>,
    /// Optional. True, if messages from the chat can't be forwarded to other chats
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_protected_content: Option<bool>,
    /// Optional. True, if new chat members will have access to old messages; available only to chat administrators
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_visible_history: Option<bool>,
    /// Optional. For supergroups, name of the group sticker set
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker_set_name: Option<String>,
    /// Optional. True, if the bot can change the group sticker set
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_set_sticker_set: Option<bool>,
    /// Optional. For supergroups, the name of the group's custom emoji sticker set. Custom emoji from this set can be used by all users and bots in the group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_emoji_sticker_set_name: Option<String>,
    /// Optional. Unique identifier for the linked chat, i.e. the discussion group identifier for a channel and vice versa; for supergroups and channel chats. This identifier may be greater than 32 bits and some programming languages may have difficulty/silent defects in interpreting it. But it is smaller than 52 bits, so a signed 64 bit integer or double-precision float type are safe for storing this identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_chat_id: Option<i64>,
    /// Optional. For supergroups, the location to which the supergroup is connected
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<ChatLocation>,
    /// Optional. For private chats, the rating of the user if any
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<UserRating>,
    /// Optional. For private chats, the first audio added to the profile of the user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_profile_audio: Option<Box<Audio>>,
    /// Optional. The color scheme based on a unique gift that must be used for the chat's name, message replies and link previews
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_gift_colors: Option<UniqueGiftColors>,
    /// Optional. The number of Telegram Stars a general user has to pay to send a message to the chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_message_star_count: Option<i64>,
    /// Optional. The bot that processes join request queries in the chat. The field is only available to chat administrators.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard_bot: Option<Box<User>>,
    /// Optional. The Community to which the chat belongs
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub community: Option<Community>,
    /// Optional. For private chats, the TON wallet card of the user, which is shown on their profile page
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ton_wallet_card: Option<TonWalletCard>,
    /// Optional. For private chats, supergroups and channels, the theme of the screen for sharing a link to the user or the chat; omitted if the default theme is used
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_theme: Option<Box<ChatShareTheme>>,
}

/// Represents an invite link for a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatInviteLink {
    /// The invite link. If the link was created by another chat administrator, then the second part of the link will be replaced with "...".
    pub invite_link: String,
    /// Creator of the link
    pub creator: User,
    /// True, if users joining the chat via the link need to be approved by chat administrators
    pub creates_join_request: bool,
    /// True, if the link is primary
    pub is_primary: bool,
    /// True, if the link is revoked
    pub is_revoked: bool,
    /// Optional. Invite link name
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional. Point in time (Unix timestamp) when the link will expire or has been expired
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expire_date: Option<i64>,
    /// Optional. The maximum number of users that can be members of the chat simultaneously after joining the chat via this invite link; 1-99999
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_limit: Option<i64>,
    /// Optional. Number of pending join requests created using this link
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_join_request_count: Option<i64>,
    /// Optional. The number of seconds the subscription will be active for before the next payment
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_period: Option<i64>,
    /// Optional. The amount of Telegram Stars a user must pay initially and after each subsequent subscription period to be a member of the chat using the link
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_price: Option<i64>,
}

/// Represents a join request sent to a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatJoinRequest {
    /// Chat to which the request was sent
    pub chat: Chat,
    /// User that sent the join request
    pub from: User,
    /// Identifier of a private chat with the user who sent the join request. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a 64-bit integer or double-precision float type are safe for storing this identifier. The bot can use this identifier for 5 minutes to send messages until the join request is processed, assuming no other administrator contacted the user.
    pub user_chat_id: i64,
    /// Date the request was sent in Unix time
    pub date: i64,
    /// Optional. Bio of the user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bio: Option<String>,
    /// Optional. Chat invite link that was used by the user to send the join request
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite_link: Option<Box<ChatInviteLink>>,
    /// Optional. Identifier of the join request query; for bots assigned to process join requests only. If present, then the bot must call sendChatJoinRequestWebApp or directly call answerChatJoinRequestQuery within 10 seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_id: Option<String>,
}

/// Represents a location to which a chat is connected.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatLocation {
    /// The location to which the supergroup is connected. Can't be a live location.
    pub location: Location,
    /// Location address; 1-64 characters, as defined by the chat owner
    pub address: String,
}

/// Represents a chat member that has some additional privileges.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors Telegram Bot API schema"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMemberAdministrator {
    /// Information about the user
    pub user: User,
    /// True, if the bot is allowed to edit administrator privileges of that user
    pub can_be_edited: bool,
    /// True, if the user's presence in the chat is hidden
    pub is_anonymous: bool,
    /// True, if the administrator can access the chat event log, get boost list, see hidden supergroup and channel members, report spam messages, ignore slow mode, and send messages to the chat without paying Telegram Stars. Implied by any other administrator privilege.
    pub can_manage_chat: bool,
    /// True, if the administrator can delete messages of other users
    pub can_delete_messages: bool,
    /// True, if the administrator can manage video chats
    pub can_manage_video_chats: bool,
    /// True, if the administrator can restrict, ban or unban chat members, or access supergroup statistics
    pub can_restrict_members: bool,
    /// True, if the administrator can add new administrators with a subset of their own privileges or demote administrators that they have promoted, directly or indirectly (promoted by administrators that were appointed by the user)
    pub can_promote_members: bool,
    /// True, if the user is allowed to change the chat title, photo and other settings
    pub can_change_info: bool,
    /// True, if the user is allowed to invite new users to the chat
    pub can_invite_users: bool,
    /// True, if the administrator can post stories to the chat
    pub can_post_stories: bool,
    /// True, if the administrator can edit stories posted by other users, post stories to the chat page, pin chat stories, and access the chat's story archive
    pub can_edit_stories: bool,
    /// True, if the administrator can delete stories posted by other users
    pub can_delete_stories: bool,
    /// Optional. True, if the administrator can post messages in the channel, approve suggested posts, or access channel statistics; for channels only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_post_messages: Option<bool>,
    /// Optional. True, if the administrator can edit messages of other users and can pin messages; for channels only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_edit_messages: Option<bool>,
    /// Optional. True, if the user is allowed to pin messages; for groups and supergroups only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_pin_messages: Option<bool>,
    /// Optional. True, if the user is allowed to create, rename, close, and reopen forum topics; for supergroups only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_manage_topics: Option<bool>,
    /// Optional. True, if the administrator can manage direct messages of the channel and decline suggested posts; for channels only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_manage_direct_messages: Option<bool>,
    /// Optional. True, if the administrator can edit the tags of regular members; for groups and supergroups only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_manage_tags: Option<bool>,
    /// True, if the administrator can manage chat welcome messages or directly send them in the case of bots
    pub can_send_welcome_messages: bool,
    /// Optional. Custom title for this user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_title: Option<String>,
}

impl TaggedVariant for ChatMemberAdministrator {
    const TAG_KEY: &'static str = "status";
    const TAG_VALUE: &'static str = "administrator";
}

/// Represents a chat member that was banned in the chat and can't return to the chat or view chat messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMemberBanned {
    /// Information about the user
    pub user: User,
    /// Date when restrictions will be lifted for this user; Unix time. If 0, then the user is banned forever.
    pub until_date: i64,
}

impl TaggedVariant for ChatMemberBanned {
    const TAG_KEY: &'static str = "status";
    const TAG_VALUE: &'static str = "kicked";
}

/// Represents a chat member that isn't currently a member of the chat, but may join it themselves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMemberLeft {
    /// Information about the user
    pub user: User,
}

impl TaggedVariant for ChatMemberLeft {
    const TAG_KEY: &'static str = "status";
    const TAG_VALUE: &'static str = "left";
}

/// Represents a chat member that has no additional privileges or restrictions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMemberMember {
    /// Optional. Tag of the member
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Information about the user
    pub user: User,
    /// Optional. Date when the user's subscription will expire; Unix time
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_date: Option<i64>,
}

impl TaggedVariant for ChatMemberMember {
    const TAG_KEY: &'static str = "status";
    const TAG_VALUE: &'static str = "member";
}

/// Represents a chat member that owns the chat and has all administrator privileges.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMemberOwner {
    /// Information about the user
    pub user: User,
    /// True, if the user's presence in the chat is hidden
    pub is_anonymous: bool,
    /// Optional. Custom title for this user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_title: Option<String>,
}

impl TaggedVariant for ChatMemberOwner {
    const TAG_KEY: &'static str = "status";
    const TAG_VALUE: &'static str = "creator";
}

/// Represents a chat member that is under certain restrictions in the chat. Supergroups only.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors Telegram Bot API schema"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMemberRestricted {
    /// Optional. Tag of the member
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Information about the user
    pub user: User,
    /// True, if the user is a member of the chat at the moment of the request
    pub is_member: bool,
    /// True, if the user is allowed to send text messages, rich messages, contacts, giveaways, giveaway winners, invoices, locations and venues
    pub can_send_messages: bool,
    /// True, if the user is allowed to send audios
    pub can_send_audios: bool,
    /// True, if the user is allowed to send documents
    pub can_send_documents: bool,
    /// True, if the user is allowed to send photos
    pub can_send_photos: bool,
    /// True, if the user is allowed to send videos
    pub can_send_videos: bool,
    /// True, if the user is allowed to send video notes
    pub can_send_video_notes: bool,
    /// True, if the user is allowed to send voice notes
    pub can_send_voice_notes: bool,
    /// True, if the user is allowed to send polls and checklists
    pub can_send_polls: bool,
    /// True, if the user is allowed to send animations, games, stickers, widgets and use inline bots
    pub can_send_other_messages: bool,
    /// True, if the user is allowed to add web page previews to their messages
    pub can_add_web_page_previews: bool,
    /// True, if the user is allowed to react to messages
    pub can_react_to_messages: bool,
    /// True, if the user is allowed to edit their own tag
    pub can_edit_tag: bool,
    /// True, if the user is allowed to change the chat title, photo and other settings
    pub can_change_info: bool,
    /// True, if the user is allowed to invite new users to the chat
    pub can_invite_users: bool,
    /// True, if the user is allowed to pin messages
    pub can_pin_messages: bool,
    /// True, if the user is allowed to create forum topics
    pub can_manage_topics: bool,
    /// Date when restrictions will be lifted for this user; Unix time. If 0, then the user is restricted forever.
    pub until_date: i64,
}

impl TaggedVariant for ChatMemberRestricted {
    const TAG_KEY: &'static str = "status";
    const TAG_VALUE: &'static str = "restricted";
}

/// This object represents changes in the status of a chat member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMemberUpdated {
    /// Chat the user belongs to
    pub chat: Chat,
    /// Performer of the action, which resulted in the change
    pub from: User,
    /// Date the change was done in Unix time
    pub date: i64,
    /// Previous information about the chat member
    pub old_chat_member: ChatMember,
    /// New information about the chat member
    pub new_chat_member: ChatMember,
    /// Optional. Chat invite link, which was used by the user to join the chat; for joining by invite link events only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite_link: Option<Box<ChatInviteLink>>,
    /// Optional. True, if the user joined the chat after sending a direct join request without using an invite link and being approved by an administrator
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_join_request: Option<bool>,
    /// Optional. True, if the user joined the chat via a chat folder invite link
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_chat_folder_invite_link: Option<bool>,
}

/// Describes a service message about an ownership change in the chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatOwnerChanged {
    /// The new owner of the chat
    pub new_owner: User,
}

/// Describes a service message about the chat owner leaving the chat.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ChatOwnerLeft {
    /// Optional. The user who will become the new owner of the chat if the previous owner does not return to the chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_owner: Option<Box<User>>,
}

/// Describes actions that a non-administrator user is allowed to take in a chat.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ChatPermissions {
    /// Optional. True, if the user is allowed to send text messages, rich messages, contacts, giveaways, giveaway winners, invoices, locations and venues
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_send_messages: Option<bool>,
    /// Optional. True, if the user is allowed to send audios
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_send_audios: Option<bool>,
    /// Optional. True, if the user is allowed to send documents
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_send_documents: Option<bool>,
    /// Optional. True, if the user is allowed to send photos
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_send_photos: Option<bool>,
    /// Optional. True, if the user is allowed to send videos
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_send_videos: Option<bool>,
    /// Optional. True, if the user is allowed to send video notes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_send_video_notes: Option<bool>,
    /// Optional. True, if the user is allowed to send voice notes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_send_voice_notes: Option<bool>,
    /// Optional. True, if the user is allowed to send polls and checklists
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_send_polls: Option<bool>,
    /// Optional. True, if the user is allowed to send animations, games, stickers, widgets and use inline bots
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_send_other_messages: Option<bool>,
    /// Optional. True, if the user is allowed to add web page previews to their messages
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_add_web_page_previews: Option<bool>,
    /// Optional. True, if the user is allowed to react to messages. If omitted, defaults to the value of can_send_messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_react_to_messages: Option<bool>,
    /// Optional. True, if the user is allowed to edit their own tag. If omitted, defaults to the value of can_pin_messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_edit_tag: Option<bool>,
    /// Optional. True, if the user is allowed to change the chat title, photo and other settings. Ignored in public supergroups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_change_info: Option<bool>,
    /// Optional. True, if the user is allowed to invite new users to the chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_invite_users: Option<bool>,
    /// Optional. True, if the user is allowed to pin messages. Ignored in public supergroups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_pin_messages: Option<bool>,
    /// Optional. True, if the user is allowed to create forum topics. If omitted, defaults to the value of can_pin_messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_manage_topics: Option<bool>,
}
impl ChatPermissions {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            can_send_messages: None,
            can_send_audios: None,
            can_send_documents: None,
            can_send_photos: None,
            can_send_videos: None,
            can_send_video_notes: None,
            can_send_voice_notes: None,
            can_send_polls: None,
            can_send_other_messages: None,
            can_add_web_page_previews: None,
            can_react_to_messages: None,
            can_edit_tag: None,
            can_change_info: None,
            can_invite_users: None,
            can_pin_messages: None,
            can_manage_topics: None,
        }
    }
    /// Set [`Self::can_send_messages`].
    #[must_use]
    pub fn can_send_messages(mut self, value: bool) -> Self {
        self.can_send_messages = Some(value);
        self
    }
    /// Set [`Self::can_send_audios`].
    #[must_use]
    pub fn can_send_audios(mut self, value: bool) -> Self {
        self.can_send_audios = Some(value);
        self
    }
    /// Set [`Self::can_send_documents`].
    #[must_use]
    pub fn can_send_documents(mut self, value: bool) -> Self {
        self.can_send_documents = Some(value);
        self
    }
    /// Set [`Self::can_send_photos`].
    #[must_use]
    pub fn can_send_photos(mut self, value: bool) -> Self {
        self.can_send_photos = Some(value);
        self
    }
    /// Set [`Self::can_send_videos`].
    #[must_use]
    pub fn can_send_videos(mut self, value: bool) -> Self {
        self.can_send_videos = Some(value);
        self
    }
    /// Set [`Self::can_send_video_notes`].
    #[must_use]
    pub fn can_send_video_notes(mut self, value: bool) -> Self {
        self.can_send_video_notes = Some(value);
        self
    }
    /// Set [`Self::can_send_voice_notes`].
    #[must_use]
    pub fn can_send_voice_notes(mut self, value: bool) -> Self {
        self.can_send_voice_notes = Some(value);
        self
    }
    /// Set [`Self::can_send_polls`].
    #[must_use]
    pub fn can_send_polls(mut self, value: bool) -> Self {
        self.can_send_polls = Some(value);
        self
    }
    /// Set [`Self::can_send_other_messages`].
    #[must_use]
    pub fn can_send_other_messages(mut self, value: bool) -> Self {
        self.can_send_other_messages = Some(value);
        self
    }
    /// Set [`Self::can_add_web_page_previews`].
    #[must_use]
    pub fn can_add_web_page_previews(mut self, value: bool) -> Self {
        self.can_add_web_page_previews = Some(value);
        self
    }
    /// Set [`Self::can_react_to_messages`].
    #[must_use]
    pub fn can_react_to_messages(mut self, value: bool) -> Self {
        self.can_react_to_messages = Some(value);
        self
    }
    /// Set [`Self::can_edit_tag`].
    #[must_use]
    pub fn can_edit_tag(mut self, value: bool) -> Self {
        self.can_edit_tag = Some(value);
        self
    }
    /// Set [`Self::can_change_info`].
    #[must_use]
    pub fn can_change_info(mut self, value: bool) -> Self {
        self.can_change_info = Some(value);
        self
    }
    /// Set [`Self::can_invite_users`].
    #[must_use]
    pub fn can_invite_users(mut self, value: bool) -> Self {
        self.can_invite_users = Some(value);
        self
    }
    /// Set [`Self::can_pin_messages`].
    #[must_use]
    pub fn can_pin_messages(mut self, value: bool) -> Self {
        self.can_pin_messages = Some(value);
        self
    }
    /// Set [`Self::can_manage_topics`].
    #[must_use]
    pub fn can_manage_topics(mut self, value: bool) -> Self {
        self.can_manage_topics = Some(value);
        self
    }
}

/// This object represents a chat photo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatPhoto {
    /// File identifier of small (160x160) chat photo. This file_id can be used only for photo download and only for as long as the photo is not changed.
    pub small_file_id: String,
    /// Unique file identifier of small (160x160) chat photo, which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub small_file_unique_id: String,
    /// File identifier of big (640x640) chat photo. This file_id can be used only for photo download and only for as long as the photo is not changed.
    pub big_file_id: String,
    /// Unique file identifier of big (640x640) chat photo, which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub big_file_unique_id: String,
}

/// This object describes a backdrop, which can be used as the background of a theme of the screen for sharing a link to a user or a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatShareThemeBackdrop {
    /// Unique identifier of the backdrop
    pub id: i64,
    /// Name of the backdrop
    pub name: String,
    /// Colors of the backdrop
    pub colors: UniqueGiftBackdropColors,
}

/// This object contains a list of backdrops, which can be used as the background of a theme of the screen for sharing a link to a user or a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatShareThemeBackdrops {
    /// The list of backdrops
    pub backdrops: Vec<ChatShareThemeBackdrop>,
}

/// The theme with emoji placed on a background.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatShareThemeEmoji {
    /// The emoji; 0-6 regular or custom emoji
    pub emojis: Vec<EmojiType>,
    /// Optional. Identifier of the backdrop used as the background; omitted if the default background is used. Use getChatShareThemeBackdrops to get details about the backdrop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_backdrop_id: Option<i64>,
}

impl TaggedVariant for ChatShareThemeEmoji {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "emoji";
}

/// The theme based on a unique gift owned by the user or the chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatShareThemeUniqueGift {
    /// The gift
    pub gift: UniqueGift,
}

impl TaggedVariant for ChatShareThemeUniqueGift {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "unique_gift";
}

/// This object contains information about a chat that was shared with the bot using a KeyboardButtonRequestChat button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatShared {
    /// Identifier of the request
    pub request_id: i64,
    /// Identifier of the shared chat. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a 64-bit integer or double-precision float type are safe for storing this identifier. The bot may not have access to the chat and could be unable to use this identifier, unless the chat is already known to the bot by some other means.
    pub chat_id: i64,
    /// Optional. Title of the chat, if the title was requested by the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional. Username of the chat, if the username was requested by the bot and available
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Optional. Available sizes of the chat photo, if the photo was requested by the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<Vec<PhotoSize>>,
}

/// Describes a checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checklist {
    /// Title of the checklist
    pub title: String,
    /// Optional. Special entities that appear in the checklist title
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_entities: Option<Vec<MessageEntity>>,
    /// List of tasks in the checklist
    pub tasks: Vec<ChecklistTask>,
    /// Optional. True, if users other than the creator of the list can add tasks to the list
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub others_can_add_tasks: Option<bool>,
    /// Optional. True, if users other than the creator of the list can mark tasks as done or not done
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub others_can_mark_tasks_as_done: Option<bool>,
}

/// Describes a task in a checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecklistTask {
    /// Unique identifier of the task
    pub id: i64,
    /// Text of the task
    pub text: String,
    /// Optional. Special entities that appear in the task text
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_entities: Option<Vec<MessageEntity>>,
    /// Optional. User that completed the task; omitted if the task wasn't completed by a user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_by_user: Option<Box<User>>,
    /// Optional. Chat that completed the task; omitted if the task wasn't completed by a chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_by_chat: Option<Box<Chat>>,
    /// Optional. Point in time (Unix timestamp) when the task was completed; 0 if the task wasn't completed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_date: Option<i64>,
}

/// Describes a service message about tasks added to a checklist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChecklistTasksAdded {
    /// Optional. Message containing the checklist to which the tasks were added. Note that the Message object in this field will not contain the reply_to_message field even if it itself is a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist_message: Option<Box<Message>>,
    /// List of tasks added to the checklist
    pub tasks: Vec<ChecklistTask>,
}

/// Describes a service message about checklist tasks marked as done or not done.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ChecklistTasksDone {
    /// Optional. Message containing the checklist whose tasks were marked as done or not done. Note that the Message object in this field will not contain the reply_to_message field even if it itself is a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist_message: Option<Box<Message>>,
    /// Optional. Identifiers of the tasks that were marked as done
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marked_as_done_task_ids: Option<Vec<i64>>,
    /// Optional. Identifiers of the tasks that were marked as not done
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marked_as_not_done_task_ids: Option<Vec<i64>>,
}

/// Represents a result of an inline query that was chosen by the user and sent to their chat partner. Note: It is necessary to enable inline feedback via @BotFather or using the parameter inline_feedback_share_denominator of the method setMySettings in order to receive these objects in updates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChosenInlineResult {
    /// The unique identifier for the result that was chosen
    pub result_id: String,
    /// The user that chose the result
    pub from: User,
    /// Optional. Sender location, only for bots that enabled user location requests via @BotFather or using the parameter needs_inline_query_location of the method setMySettings
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    /// Optional. Identifier of the sent inline message. Available only if there is an inline keyboard attached to the message. Will be also received in callback queries and can be used to edit the message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_message_id: Option<String>,
    /// The query that was used to obtain the result
    pub query: String,
}

/// Represents a community (a group of chats).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Community {
    /// Unique identifier for this community. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this identifier.
    pub id: i64,
    /// Name of the community
    pub name: String,
}

/// Describes a service message about a chat or a bot being added to a community.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunityChatAdded {
    /// The new community to which the chat or the bot belongs
    pub community: Community,
}

/// Describes a service message about a chat being joined by a user from a community.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunityChatJoined {
    /// The community from which the chat was joined
    pub community: Community,
}

/// Describes a service message about a chat or a bot being removed from a community. Currently holds no information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommunityChatRemoved {}

/// This object represents a phone contact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contact {
    /// Contact's phone number
    pub phone_number: String,
    /// Contact's first name
    pub first_name: String,
    /// Optional. Contact's last name
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_name: Option<String>,
    /// Optional. Contact's user identifier in Telegram. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a 64-bit integer or double-precision float type are safe for storing this identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<i64>,
    /// Optional. Additional data about the contact in the form of a vCard
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vcard: Option<String>,
}

/// This object represents an inline keyboard button that copies specified text to the clipboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyTextButton {
    /// The text to be copied to the clipboard; 1-256 characters
    pub text: String,
}
impl CopyTextButton {
    /// Construct a value with only the required fields set.
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

/// This object represents an animated emoji that displays a random value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dice {
    /// Emoji on which the dice throw animation is based
    pub emoji: String,
    /// Value of the dice, 1-6 for "🎲", "🎯" and "🎳" base emoji, 1-5 for "🏀" and "⚽" base emoji, 1-64 for "🎰" base emoji
    pub value: i64,
}

/// Describes a service message about a change in the price of direct messages sent to a channel chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessagePriceChanged {
    /// True, if direct messages are enabled for the channel chat; False otherwise
    pub are_direct_messages_enabled: bool,
    /// Optional. The new number of Telegram Stars that must be paid by users for each direct message sent to the channel. Does not apply to users who have been exempted by administrators. Defaults to 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_message_star_count: Option<i64>,
}

/// Describes a topic of a direct messages chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessagesTopic {
    /// Unique identifier of the topic. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a 64-bit integer or double-precision float type are safe for storing this identifier.
    pub topic_id: i64,
    /// Optional. Information about the user that created the topic. Currently, it is always present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<Box<User>>,
}

/// This object represents a disabled button which does nothing. Currently holds no information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DisabledButton {}
impl DisabledButton {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

/// This object represents a general file (as opposed to photos, voice messages and audio files).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    /// Identifier for this file, which can be used to download or reuse the file
    pub file_id: String,
    /// Unique identifier for this file, which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub file_unique_id: String,
    /// Optional. Document thumbnail as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<PhotoSize>,
    /// Optional. Original filename as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    /// Optional. MIME type of the file as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Optional. File size in bytes. It can be bigger than 2^31 and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
}

/// A custom emoji.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiTypeCustomEmoji {
    /// Identifier of the custom emoji. Use getCustomEmojiStickers to get full information about the sticker.
    pub custom_emoji_id: String,
}

impl TaggedVariant for EmojiTypeCustomEmoji {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "custom_emoji";
}

/// A regular emoji.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiTypeEmoji {
    /// The emoji
    pub emoji: String,
}

impl TaggedVariant for EmojiTypeEmoji {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "emoji";
}

/// Describes data required for decrypting and authenticating EncryptedPassportElement. See the Telegram Passport Documentation for a complete description of the data decryption and authentication processes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedCredentials {
    /// Base64-encoded encrypted JSON-serialized data with unique user's payload, data hashes and secrets required for EncryptedPassportElement decryption and authentication
    pub data: String,
    /// Base64-encoded data hash for data authentication
    pub hash: String,
    /// Base64-encoded secret, encrypted with the bot's public RSA key, required for data decryption
    pub secret: String,
}

/// Describes documents or other Telegram Passport elements shared with the bot by the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedPassportElement {
    /// Element type. One of "personal_details", "passport", "driver_license", "identity_card", "internal_passport", "address", "utility_bill", "bank_statement", "rental_agreement", "passport_registration", "temporary_registration", "phone_number", "email".
    #[serde(rename = "type")]
    pub kind: String,
    /// Optional. Base64-encoded encrypted Telegram Passport element data provided by the user; available only for "personal_details", "passport", "driver_license", "identity_card", "internal_passport" and "address" types. Can be decrypted and verified using the accompanying EncryptedCredentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    /// Optional. User's verified phone number; available only for "phone_number" type
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_number: Option<String>,
    /// Optional. User's verified email address; available only for "email" type
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Optional. Array of encrypted files with documents provided by the user; available only for "utility_bill", "bank_statement", "rental_agreement", "passport_registration" and "temporary_registration" types. Files can be decrypted and verified using the accompanying EncryptedCredentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<PassportFile>>,
    /// Optional. Encrypted file with the front side of the document, provided by the user; available only for "passport", "driver_license", "identity_card" and "internal_passport". The file can be decrypted and verified using the accompanying EncryptedCredentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub front_side: Option<PassportFile>,
    /// Optional. Encrypted file with the reverse side of the document, provided by the user; available only for "driver_license" and "identity_card". The file can be decrypted and verified using the accompanying EncryptedCredentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverse_side: Option<PassportFile>,
    /// Optional. Encrypted file with the selfie of the user holding a document, provided by the user; available if requested for "passport", "driver_license", "identity_card" and "internal_passport". The file can be decrypted and verified using the accompanying EncryptedCredentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selfie: Option<PassportFile>,
    /// Optional. Array of encrypted files with translated versions of documents provided by the user; available if requested for "passport", "driver_license", "identity_card", "internal_passport", "utility_bill", "bank_statement", "rental_agreement", "passport_registration" and "temporary_registration" types. Files can be decrypted and verified using the accompanying EncryptedCredentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<Vec<PassportFile>>,
    /// Base64-encoded element hash for using in PassportElementErrorUnspecified
    pub hash: String,
}

/// Telegram Bot API field.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EphemeralMessageParameters {
    /// Optional. Identifier of the user who will receive the message; required unless the message is sent as an ephemeral reply to a callback query. If omitted, then the parameter chat_id of the method is ignored. If specified together with callback_query_id, then it must be the identifier of the user who pressed the button. Must be omitted for messages sent in chats where the bot isn't a member, unless the message is a reply to an ephemeral message. It is not guaranteed that the user will receive the message, especially if they are offline. See here for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_user_id: Option<i64>,
    /// Optional. Identifier of the callback query which triggered the message, if any. If specified and receiver_user_id is omitted, then the message is sent as an ephemeral reply to the callback query and will be shown only to the user who pressed the button. Ephemeral replies can't be sent to callback queries from messages in channel direct messages chats. The bot must still answer the callback query using answerCallbackQuery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_query_id: Option<String>,
    /// Optional. Pass True if the ephemeral message must be shown in place of the original message. Must be False for callback queries from ephemeral messages, which must be edited using regular editEphemeralMessage... methods.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace_callback_query_message: Option<bool>,
}
impl EphemeralMessageParameters {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            receiver_user_id: None,
            callback_query_id: None,
            replace_callback_query_message: None,
        }
    }
    /// Set [`Self::receiver_user_id`].
    #[must_use]
    pub fn receiver_user_id(mut self, value: i64) -> Self {
        self.receiver_user_id = Some(value);
        self
    }
    /// Set [`Self::callback_query_id`].
    #[must_use]
    pub fn callback_query_id(mut self, value: impl Into<String>) -> Self {
        self.callback_query_id = Some(value.into());
        self
    }
    /// Set [`Self::replace_callback_query_message`].
    #[must_use]
    pub fn replace_callback_query_message(mut self, value: bool) -> Self {
        self.replace_callback_query_message = Some(value);
        self
    }
}

/// This object contains information about a message that is being replied to, which may come from another chat or forum topic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExternalReplyInfo {
    /// Origin of the message replied to by the given message
    pub origin: MessageOrigin,
    /// Optional. Chat the original message belongs to. Available only if the chat is a supergroup or a channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<Box<Chat>>,
    /// Optional. Unique message identifier inside the original chat. Available only if the original chat is a supergroup or a channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
    /// Optional. Options used for link preview generation for the original message, if it is a text message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_preview_options: Option<LinkPreviewOptions>,
    /// Optional. Message is an animation, information about the animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<Box<Animation>>,
    /// Optional. Message is an audio file, information about the file
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<Box<Audio>>,
    /// Optional. Message is a general file, information about the file
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<Box<Document>>,
    /// Optional. Message is a live photo, information about the live photo
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_photo: Option<Box<LivePhoto>>,
    /// Optional. Message contains paid media; information about the paid media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_media: Option<PaidMediaInfo>,
    /// Optional. Message is a photo, available sizes of the photo
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<Vec<PhotoSize>>,
    /// Optional. Message is a sticker, information about the sticker
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker: Option<Box<Sticker>>,
    /// Optional. Message is a forwarded story
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<Box<Story>>,
    /// Optional. Message is a video, information about the video
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<Box<Video>>,
    /// Optional. Message is a video note, information about the video message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_note: Option<Box<VideoNote>>,
    /// Optional. Message is a voice message, information about the file
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<Voice>,
    /// Optional. Message is an HTML widget, information about the widget
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget: Option<Widget>,
    /// Optional. True, if the message media is covered by a spoiler animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_media_spoiler: Option<bool>,
    /// Optional. Message is a checklist
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist: Option<Checklist>,
    /// Optional. Message is a shared contact, information about the contact
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact: Option<Contact>,
    /// Optional. Message is a dice with random value
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dice: Option<Dice>,
    /// Optional. Message is a game, information about the game. More about games: <https://core.telegram.org/bots/api#games>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<Box<Game>>,
    /// Optional. Message is a scheduled giveaway, information about the giveaway
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub giveaway: Option<Box<Giveaway>>,
    /// Optional. A giveaway with public winners was completed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub giveaway_winners: Option<Box<GiveawayWinners>>,
    /// Optional. Message is an invoice for a payment, information about the invoice. More about payments: <https://core.telegram.org/bots/api#payments>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invoice: Option<Invoice>,
    /// Optional. Message is a shared location, information about the location
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    /// Optional. Message is a native poll, information about the poll
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<Box<Poll>>,
    /// Optional. Message is a venue, information about the venue
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue: Option<Box<Venue>>,
}

/// This object represents a file ready to be downloaded. The file can be downloaded via the link `https://api.telegram.org/file/bot<token>/<file_path>`. It is guaranteed that the link will be valid for at least 1 hour. When the link expires, a new one can be requested by calling getFile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    /// Identifier for this file, which can be used to download or reuse the file
    pub file_id: String,
    /// Unique identifier for this file, which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub file_unique_id: String,
    /// Optional. File size in bytes. It can be bigger than 2^31 and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
    /// Optional. File path. Use `https://api.telegram.org/file/bot<token>/<file_path>` to get the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
}

/// Upon receiving a message with this object, Telegram clients will display a reply interface to the user (act as if the user has selected the bot's message and tapped 'Reply'). This can be extremely useful if you want to create user-friendly step-by-step interfaces without having to sacrifice privacy mode. Not supported in channels and for messages sent on behalf of a user account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForceReply {
    /// Shows reply interface to the user, as if they had manually selected the bot's message and tapped 'Reply'
    pub force_reply: bool,
    /// Optional. The placeholder to be shown in the input field when the reply is active; 1-64 characters
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_field_placeholder: Option<String>,
    /// Optional. Use this parameter if you want to force reply from specific users only. Targets: 1) users that are @mentioned in the text of the Message object; 2) if the bot's message is a reply to a message in the same chat and forum topic, sender of the original message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selective: Option<bool>,
}
impl ForceReply {
    /// Construct a value with only the required fields set.
    pub fn new(force_reply: bool) -> Self {
        Self {
            force_reply,
            input_field_placeholder: None,
            selective: None,
        }
    }
    /// Set [`Self::input_field_placeholder`].
    #[must_use]
    pub fn input_field_placeholder(mut self, value: impl Into<String>) -> Self {
        self.input_field_placeholder = Some(value.into());
        self
    }
    /// Set [`Self::selective`].
    #[must_use]
    pub fn selective(mut self, value: bool) -> Self {
        self.selective = Some(value);
        self
    }
}

/// This object represents a forum topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForumTopic {
    /// Unique identifier of the forum topic
    pub message_thread_id: i64,
    /// Name of the topic
    pub name: String,
    /// Color of the topic icon in RGB format
    pub icon_color: i64,
    /// Optional. Unique identifier of the custom emoji shown as the topic icon
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_custom_emoji_id: Option<String>,
    /// Optional. True, if the name of the topic wasn't specified explicitly by its creator and likely needs to be changed by the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_name_implicit: Option<bool>,
}

/// This object represents a service message about a forum topic closed in the chat. Currently holds no information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ForumTopicClosed {}

/// This object represents a service message about a new forum topic created in the chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForumTopicCreated {
    /// Name of the topic
    pub name: String,
    /// Color of the topic icon in RGB format
    pub icon_color: i64,
    /// Optional. Unique identifier of the custom emoji shown as the topic icon
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_custom_emoji_id: Option<String>,
    /// Optional. True, if the name of the topic wasn't specified explicitly by its creator and likely needs to be changed by the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_name_implicit: Option<bool>,
}

/// This object represents a service message about an edited forum topic.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ForumTopicEdited {
    /// Optional. New name of the topic, if it was edited
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional. New identifier of the custom emoji shown as the topic icon, if it was edited; an empty string if the icon was removed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_custom_emoji_id: Option<String>,
}

/// This object represents a service message about a forum topic reopened in the chat. Currently holds no information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ForumTopicReopened {}

/// This object represents a game. Use BotFather to create and edit games, their short names will act as unique identifiers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Game {
    /// Title of the game
    pub title: String,
    /// Description of the game
    pub description: String,
    /// Photo that will be displayed in the game message in chats
    pub photo: Vec<PhotoSize>,
    /// Optional. Brief description of the game or high scores included in the game message. Can be automatically edited to include current high scores for the game when the bot calls setGameScore, or manually edited using editMessageText. 0-4096 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Optional. Special entities that appear in text, such as usernames, URLs, bot commands, etc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_entities: Option<Vec<MessageEntity>>,
    /// Optional. Animation that will be displayed in the game message in chats. Upload via BotFather.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<Box<Animation>>,
}

/// This object represents one row of the high scores table for a game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameHighScore {
    /// Position in high score table for the game
    pub position: i64,
    /// User
    pub user: User,
    /// Score
    pub score: i64,
}

/// This object represents a service message about General forum topic hidden in the chat. Currently holds no information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GeneralForumTopicHidden {}

/// This object represents a service message about General forum topic unhidden in the chat. Currently holds no information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GeneralForumTopicUnhidden {}

/// This object represents a gift that can be sent by the bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gift {
    /// Unique identifier of the gift
    pub id: String,
    /// The sticker that represents the gift
    pub sticker: Sticker,
    /// The number of Telegram Stars that must be paid to send the sticker
    pub star_count: i64,
    /// Optional. The number of Telegram Stars that must be paid to upgrade the gift to a unique one
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade_star_count: Option<i64>,
    /// Optional. True, if the gift can only be purchased by Telegram Premium subscribers
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_premium: Option<bool>,
    /// Optional. True, if the gift can be used (after being upgraded) to customize a user's appearance
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_colors: Option<bool>,
    /// Optional. The total number of gifts of this type that can be sent by all users; for limited gifts only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_count: Option<i64>,
    /// Optional. The number of remaining gifts of this type that can be sent by all users; for limited gifts only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_count: Option<i64>,
    /// Optional. The total number of gifts of this type that can be sent by the bot; for limited gifts only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal_total_count: Option<i64>,
    /// Optional. The number of remaining gifts of this type that can be sent by the bot; for limited gifts only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal_remaining_count: Option<i64>,
    /// Optional. Background of the gift
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<GiftBackground>,
    /// Optional. The total number of different unique gifts that can be obtained by upgrading the gift
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_gift_variant_count: Option<i64>,
    /// Optional. Information about the chat that published the gift
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher_chat: Option<Box<Chat>>,
}

/// This object describes the background of a gift.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiftBackground {
    /// Center color of the background in RGB format
    pub center_color: i64,
    /// Edge color of the background in RGB format
    pub edge_color: i64,
    /// Text color of the background in RGB format
    pub text_color: i64,
}

/// Describes a service message about a regular gift that was sent or received.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GiftInfo {
    /// Information about the gift
    pub gift: Gift,
    /// Optional. Unique identifier of the received gift for the bot; only present for gifts received on behalf of business accounts
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_gift_id: Option<String>,
    /// Optional. Number of Telegram Stars that can be claimed by the receiver by converting the gift; omitted if conversion to Telegram Stars is impossible
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub convert_star_count: Option<i64>,
    /// Optional. Number of Telegram Stars that were prepaid for the ability to upgrade the gift
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepaid_upgrade_star_count: Option<i64>,
    /// Optional. True, if the gift's upgrade was purchased after the gift was sent
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_upgrade_separate: Option<bool>,
    /// Optional. True, if the gift can be upgraded to a unique gift
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_be_upgraded: Option<bool>,
    /// Optional. Text of the message that was added to the gift
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Optional. Special entities that appear in the text
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entities: Option<Vec<MessageEntity>>,
    /// Optional. True, if the sender and gift text are shown only to the gift receiver; otherwise, everyone will be able to see them
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_private: Option<bool>,
    /// Optional. Unique number reserved for this gift when upgraded. See the number field in UniqueGift.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_gift_number: Option<i64>,
}

/// This object represent a list of gifts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gifts {
    /// The list of gifts
    pub gifts: Vec<Gift>,
}

/// This object represents a message about a scheduled giveaway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Giveaway {
    /// The list of chats which the user must join to participate in the giveaway
    pub chats: Vec<Chat>,
    /// Point in time (Unix timestamp) when winners of the giveaway will be selected
    pub winners_selection_date: i64,
    /// The number of users which are supposed to be selected as winners of the giveaway
    pub winner_count: i64,
    /// Optional. True, if only users who join the chats after the giveaway started should be eligible to win
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_new_members: Option<bool>,
    /// Optional. True, if the list of giveaway winners will be visible to everyone
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_public_winners: Option<bool>,
    /// Optional. Description of additional giveaway prize
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prize_description: Option<String>,
    /// Optional. A list of two-letter ISO 3166-1 alpha-2 country codes indicating the countries from which eligible users for the giveaway must come. If empty, then all users can participate in the giveaway. Users with a phone number that was bought on Fragment can always participate in giveaways.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country_codes: Option<Vec<String>>,
    /// Optional. The number of Telegram Stars to be split between giveaway winners; for Telegram Star giveaways only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prize_star_count: Option<i64>,
    /// Optional. The number of months the Telegram Premium subscription won from the giveaway will be active for; for Telegram Premium giveaways only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub premium_subscription_month_count: Option<i64>,
}

/// This object represents a service message about the completion of a giveaway without public winners.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GiveawayCompleted {
    /// Number of winners in the giveaway
    pub winner_count: i64,
    /// Optional. Number of undistributed prizes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unclaimed_prize_count: Option<i64>,
    /// Optional. Message with the giveaway that was completed, if it wasn't deleted
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub giveaway_message: Option<Box<Message>>,
    /// Optional. True, if the giveaway is a Telegram Star giveaway. Otherwise, currently, the giveaway is a Telegram Premium giveaway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_star_giveaway: Option<bool>,
}

/// This object represents a service message about the creation of a scheduled giveaway.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GiveawayCreated {
    /// Optional. The number of Telegram Stars to be split between giveaway winners; for Telegram Star giveaways only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prize_star_count: Option<i64>,
}

/// This object represents a message about the completion of a giveaway with public winners.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiveawayWinners {
    /// The chat that created the giveaway
    pub chat: Chat,
    /// Identifier of the message with the giveaway in the chat
    pub giveaway_message_id: i64,
    /// Point in time (Unix timestamp) when winners of the giveaway were selected
    pub winners_selection_date: i64,
    /// Total number of winners in the giveaway
    pub winner_count: i64,
    /// List of up to 100 winners of the giveaway
    pub winners: Vec<User>,
    /// Optional. The number of other chats the user had to join in order to be eligible for the giveaway
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_chat_count: Option<i64>,
    /// Optional. The number of Telegram Stars that were split between giveaway winners; for Telegram Star giveaways only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prize_star_count: Option<i64>,
    /// Optional. The number of months the Telegram Premium subscription won from the giveaway will be active for; for Telegram Premium giveaways only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub premium_subscription_month_count: Option<i64>,
    /// Optional. Number of undistributed prizes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unclaimed_prize_count: Option<i64>,
    /// Optional. True, if only users who had joined the chats after the giveaway started were eligible to win
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_new_members: Option<bool>,
    /// Optional. True, if the giveaway was canceled because the payment for it was refunded
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was_refunded: Option<bool>,
    /// Optional. Description of additional giveaway prize
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prize_description: Option<String>,
}

/// This object describes a message that was deleted or is otherwise inaccessible to the bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InaccessibleMessage {
    /// Chat the message belonged to
    pub chat: Chat,
    /// Unique message identifier inside the chat
    pub message_id: i64,
    /// Always 0. The field can be used to differentiate regular and inaccessible messages.
    pub date: i64,
}

/// This object represents one button of an inline keyboard. Exactly one of the fields other than text, icon_custom_emoji_id, and style must be used to specify the type of the button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineKeyboardButton {
    /// Label text on the button
    pub text: String,
    /// Optional. Unique identifier of the custom emoji shown before the text of the button. Can only be used by bots that purchased additional usernames on Fragment or in the messages directly sent by the bot to private, group and supergroup chats if the owner of the bot has a Telegram Premium subscription.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_custom_emoji_id: Option<String>,
    /// Optional. Style of the button. Must be one of "danger" (red), "success" (green) or "primary" (blue). If omitted, then an app-specific style is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// Optional. HTTP or `tg://` URL to be opened when the button is pressed. Links `tg://user?id=<user_id>` can be used to mention a user by their identifier without using a username, if this is allowed by their privacy settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Optional. Data to be sent in a callback query to the bot when the button is pressed, 1-64 bytes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_data: Option<String>,
    /// Optional. Description of the Web App that will be launched when the user presses the button. The Web App will be able to send an arbitrary message on behalf of the user using the method answerWebAppQuery. Available only in private chats between a user and the bot. Not supported for messages sent on behalf of a business account and ephemeral messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_app: Option<WebAppInfo>,
    /// Optional. An HTTPS URL used to automatically authorize the user. Can be used as a replacement for the Telegram Login Widget. Not supported for ephemeral messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_url: Option<LoginUrl>,
    /// Optional. If set, pressing the button will prompt the user to select one of their chats, open that chat and insert the bot's username and the specified inline query in the input field. May be empty, in which case just the bot's username will be inserted. Not supported for messages sent in channel direct messages chats and on behalf of a business account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch_inline_query: Option<String>,
    /// Optional. If set, pressing the button will insert the bot's username and the specified inline query in the current chat's input field. May be empty, in which case only the bot's username will be inserted. This offers a quick way for the user to open your bot in inline mode in the same chat - good for selecting something from multiple options. Not supported in channels and for messages sent in channel direct messages chats and on behalf of a business account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch_inline_query_current_chat: Option<String>,
    /// Optional. If set, pressing the button will prompt the user to select one of their chats of the specified type, open that chat and insert the bot's username and the specified inline query in the input field. Not supported for messages sent in channel direct messages chats and on behalf of a business account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch_inline_query_chosen_chat: Option<SwitchInlineQueryChosenChat>,
    /// Optional. Description of the button that copies the specified text to the clipboard
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_text: Option<CopyTextButton>,
    /// Optional. Description of the game that will be launched when the user presses the button. NOTE: This type of button must always be the first button in the first row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_game: Option<CallbackGame>,
    /// Optional. Specify True, to send a Pay button. Substrings "⭐" and "XTR" in the buttons's text will be replaced with a Telegram Star icon. NOTE: This type of button must always be the first button in the first row and can only be used in invoice messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pay: Option<bool>,
    /// Optional. If set, then the button is disabled and does nothing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<DisabledButton>,
}
impl InlineKeyboardButton {
    /// Construct a value with only the required fields set.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            icon_custom_emoji_id: None,
            style: None,
            url: None,
            callback_data: None,
            web_app: None,
            login_url: None,
            switch_inline_query: None,
            switch_inline_query_current_chat: None,
            switch_inline_query_chosen_chat: None,
            copy_text: None,
            callback_game: None,
            pay: None,
            disabled: None,
        }
    }
    /// Set [`Self::icon_custom_emoji_id`].
    #[must_use]
    pub fn icon_custom_emoji_id(mut self, value: impl Into<String>) -> Self {
        self.icon_custom_emoji_id = Some(value.into());
        self
    }
    /// Set [`Self::style`].
    #[must_use]
    pub fn style(mut self, value: impl Into<String>) -> Self {
        self.style = Some(value.into());
        self
    }
    /// Set [`Self::url`].
    #[must_use]
    pub fn url(mut self, value: impl Into<String>) -> Self {
        self.url = Some(value.into());
        self
    }
    /// Set [`Self::callback_data`].
    #[must_use]
    pub fn callback_data(mut self, value: impl Into<String>) -> Self {
        self.callback_data = Some(value.into());
        self
    }
    /// Set [`Self::web_app`].
    #[must_use]
    pub fn web_app(mut self, value: WebAppInfo) -> Self {
        self.web_app = Some(value);
        self
    }
    /// Set [`Self::login_url`].
    #[must_use]
    pub fn login_url(mut self, value: LoginUrl) -> Self {
        self.login_url = Some(value);
        self
    }
    /// Set [`Self::switch_inline_query`].
    #[must_use]
    pub fn switch_inline_query(mut self, value: impl Into<String>) -> Self {
        self.switch_inline_query = Some(value.into());
        self
    }
    /// Set [`Self::switch_inline_query_current_chat`].
    #[must_use]
    pub fn switch_inline_query_current_chat(mut self, value: impl Into<String>) -> Self {
        self.switch_inline_query_current_chat = Some(value.into());
        self
    }
    /// Set [`Self::switch_inline_query_chosen_chat`].
    #[must_use]
    pub fn switch_inline_query_chosen_chat(mut self, value: SwitchInlineQueryChosenChat) -> Self {
        self.switch_inline_query_chosen_chat = Some(value);
        self
    }
    /// Set [`Self::copy_text`].
    #[must_use]
    pub fn copy_text(mut self, value: CopyTextButton) -> Self {
        self.copy_text = Some(value);
        self
    }
    /// Set [`Self::callback_game`].
    #[must_use]
    pub fn callback_game(mut self, value: CallbackGame) -> Self {
        self.callback_game = Some(value);
        self
    }
    /// Set [`Self::pay`].
    #[must_use]
    pub fn pay(mut self, value: bool) -> Self {
        self.pay = Some(value);
        self
    }
    /// Set [`Self::disabled`].
    #[must_use]
    pub fn disabled(mut self, value: DisabledButton) -> Self {
        self.disabled = Some(value);
        self
    }
}

/// This object represents an inline keyboard that appears right next to the message it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineKeyboardMarkup {
    /// Array of button rows, each represented by an Array of InlineKeyboardButton objects
    pub inline_keyboard: Vec<Vec<InlineKeyboardButton>>,
    /// Optional. Pass True if the reply interface must be shown to the user, as if they had manually selected the bot's message and tapped 'Reply'. The value of the field can't be changed when the inline keyboard is edited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force_reply: Option<bool>,
}
impl InlineKeyboardMarkup {
    /// Construct a value with only the required fields set.
    pub fn new(inline_keyboard: Vec<Vec<InlineKeyboardButton>>) -> Self {
        Self {
            inline_keyboard,
            force_reply: None,
        }
    }
    /// Set [`Self::force_reply`].
    #[must_use]
    pub fn force_reply(mut self, value: bool) -> Self {
        self.force_reply = Some(value);
        self
    }
}

/// This object represents an incoming inline query. When the user sends an empty query, your bot could return some default or trending results.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQuery {
    /// Unique identifier for this query
    pub id: String,
    /// Sender
    pub from: User,
    /// Text of the query (up to 256 characters)
    pub query: String,
    /// Offset of the results to be returned, can be controlled by the bot
    pub offset: String,
    /// Optional. Type of the chat from which the inline query was sent. Can be either "sender" for a private chat with the inline query sender, "private", "group", "supergroup", or "channel". The chat type should be always known for requests sent from official clients and most third-party clients, unless the request was sent from a secret chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_type: Option<String>,
    /// Optional. Sender location, only for bots that enabled user location requests via @BotFather or using the parameter needs_inline_query_location of the method setMySettings
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
}

/// Represents a link to an article or web page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultArticle {
    /// Unique identifier for this result, 1-64 Bytes
    pub id: String,
    /// Title of the result
    pub title: String,
    /// Content of the message to be sent
    pub input_message_content: InputMessageContent,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. URL of the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Optional. Short description of the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional. Url of the thumbnail for the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    /// Optional. Thumbnail width
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_width: Option<i64>,
    /// Optional. Thumbnail height
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_height: Option<i64>,
}
impl InlineQueryResultArticle {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        input_message_content: InputMessageContent,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            input_message_content,
            reply_markup: None,
            url: None,
            description: None,
            thumbnail_url: None,
            thumbnail_width: None,
            thumbnail_height: None,
        }
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::url`].
    #[must_use]
    pub fn url(mut self, value: impl Into<String>) -> Self {
        self.url = Some(value.into());
        self
    }
    /// Set [`Self::description`].
    #[must_use]
    pub fn description(mut self, value: impl Into<String>) -> Self {
        self.description = Some(value.into());
        self
    }
    /// Set [`Self::thumbnail_url`].
    #[must_use]
    pub fn thumbnail_url(mut self, value: impl Into<String>) -> Self {
        self.thumbnail_url = Some(value.into());
        self
    }
    /// Set [`Self::thumbnail_width`].
    #[must_use]
    pub fn thumbnail_width(mut self, value: i64) -> Self {
        self.thumbnail_width = Some(value);
        self
    }
    /// Set [`Self::thumbnail_height`].
    #[must_use]
    pub fn thumbnail_height(mut self, value: i64) -> Self {
        self.thumbnail_height = Some(value);
        self
    }
}

impl TaggedVariant for InlineQueryResultArticle {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "article";
}

/// Represents a link to an MP3 audio file. By default, this audio file will be sent by the user. Alternatively, you can use input_message_content to send a message with the specified content instead of the audio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultAudio {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// A valid URL for the audio file
    pub audio_url: String,
    /// Title
    pub title: String,
    /// Optional. Caption, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the audio caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Performer
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performer: Option<String>,
    /// Optional. Audio duration in seconds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_duration: Option<i64>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the audio
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultAudio {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        audio_url: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            audio_url: audio_url.into(),
            title: title.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            performer: None,
            audio_duration: None,
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::performer`].
    #[must_use]
    pub fn performer(mut self, value: impl Into<String>) -> Self {
        self.performer = Some(value.into());
        self
    }
    /// Set [`Self::audio_duration`].
    #[must_use]
    pub fn audio_duration(mut self, value: i64) -> Self {
        self.audio_duration = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultAudio {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "audio";
}

/// Represents a link to an MP3 audio file stored on the Telegram servers. By default, this audio file will be sent by the user. Alternatively, you can use input_message_content to send a message with the specified content instead of the audio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultCachedAudio {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// A valid file identifier for the audio file
    pub audio_file_id: String,
    /// Optional. Caption, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the audio caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the audio
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultCachedAudio {
    /// Construct a value with only the required fields set.
    pub fn new(id: impl Into<String>, audio_file_id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            audio_file_id: audio_file_id.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultCachedAudio {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "audio";
}

/// Represents a link to a file stored on the Telegram servers. By default, this file will be sent by the user with an optional caption. Alternatively, you can use input_message_content to send a message with the specified content instead of the file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultCachedDocument {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// Title for the result
    pub title: String,
    /// A valid file identifier for the file
    pub document_file_id: String,
    /// Optional. Short description of the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional. Caption of the document to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the document caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the file
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultCachedDocument {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        document_file_id: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            document_file_id: document_file_id.into(),
            description: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::description`].
    #[must_use]
    pub fn description(mut self, value: impl Into<String>) -> Self {
        self.description = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultCachedDocument {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "document";
}

/// Represents a link to an animated GIF file stored on the Telegram servers. By default, this animated GIF file will be sent by the user with an optional caption. Alternatively, you can use input_message_content to send a message with specified content instead of the animation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultCachedGif {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// A valid file identifier for the GIF file
    pub gif_file_id: String,
    /// Optional. Title for the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional. Caption of the GIF file to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the message media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the GIF animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultCachedGif {
    /// Construct a value with only the required fields set.
    pub fn new(id: impl Into<String>, gif_file_id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            gif_file_id: gif_file_id.into(),
            title: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::title`].
    #[must_use]
    pub fn title(mut self, value: impl Into<String>) -> Self {
        self.title = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultCachedGif {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "gif";
}

/// Represents a link to a video animation (H.264/MPEG-4 AVC video without sound) stored on the Telegram servers. By default, this animated MPEG-4 file will be sent by the user with an optional caption. Alternatively, you can use input_message_content to send a message with the specified content instead of the animation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultCachedMpeg4Gif {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// A valid file identifier for the MPEG4 file
    pub mpeg4_file_id: String,
    /// Optional. Title for the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional. Caption of the MPEG-4 file to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the message media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the video animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultCachedMpeg4Gif {
    /// Construct a value with only the required fields set.
    pub fn new(id: impl Into<String>, mpeg4_file_id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            mpeg4_file_id: mpeg4_file_id.into(),
            title: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::title`].
    #[must_use]
    pub fn title(mut self, value: impl Into<String>) -> Self {
        self.title = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultCachedMpeg4Gif {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "mpeg4_gif";
}

/// Represents a link to a photo stored on the Telegram servers. By default, this photo will be sent by the user with an optional caption. Alternatively, you can use input_message_content to send a message with the specified content instead of the photo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultCachedPhoto {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// A valid file identifier of the photo
    pub photo_file_id: String,
    /// Optional. Title for the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional. Short description of the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional. Caption of the photo to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the photo caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the message media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the photo
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultCachedPhoto {
    /// Construct a value with only the required fields set.
    pub fn new(id: impl Into<String>, photo_file_id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            photo_file_id: photo_file_id.into(),
            title: None,
            description: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::title`].
    #[must_use]
    pub fn title(mut self, value: impl Into<String>) -> Self {
        self.title = Some(value.into());
        self
    }
    /// Set [`Self::description`].
    #[must_use]
    pub fn description(mut self, value: impl Into<String>) -> Self {
        self.description = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultCachedPhoto {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "photo";
}

/// Represents a link to a sticker stored on the Telegram servers. By default, this sticker will be sent by the user. Alternatively, you can use input_message_content to send a message with the specified content instead of the sticker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultCachedSticker {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// A valid file identifier of the sticker
    pub sticker_file_id: String,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the sticker
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultCachedSticker {
    /// Construct a value with only the required fields set.
    pub fn new(id: impl Into<String>, sticker_file_id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            sticker_file_id: sticker_file_id.into(),
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultCachedSticker {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "sticker";
}

/// Represents a link to a video file stored on the Telegram servers. By default, this video file will be sent by the user with an optional caption. Alternatively, you can use input_message_content to send a message with the specified content instead of the video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultCachedVideo {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// A valid file identifier for the video file
    pub video_file_id: String,
    /// Title for the result
    pub title: String,
    /// Optional. Short description of the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional. Caption of the video to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the video caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the message media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the video
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultCachedVideo {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        video_file_id: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            video_file_id: video_file_id.into(),
            title: title.into(),
            description: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::description`].
    #[must_use]
    pub fn description(mut self, value: impl Into<String>) -> Self {
        self.description = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultCachedVideo {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "video";
}

/// Represents a link to a voice message stored on the Telegram servers. By default, this voice message will be sent by the user. Alternatively, you can use input_message_content to send a message with the specified content instead of the voice message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultCachedVoice {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// A valid file identifier for the voice message
    pub voice_file_id: String,
    /// Voice message title
    pub title: String,
    /// Optional. Caption, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the voice message caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the voice message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultCachedVoice {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        voice_file_id: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            voice_file_id: voice_file_id.into(),
            title: title.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultCachedVoice {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "voice";
}

/// Represents a contact with a phone number. By default, this contact will be sent by the user. Alternatively, you can use input_message_content to send a message with the specified content instead of the contact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultContact {
    /// Unique identifier for this result, 1-64 Bytes
    pub id: String,
    /// Contact's phone number
    pub phone_number: String,
    /// Contact's first name
    pub first_name: String,
    /// Optional. Contact's last name
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_name: Option<String>,
    /// Optional. Additional data about the contact in the form of a vCard, 0-2048 bytes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vcard: Option<String>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the contact
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
    /// Optional. Url of the thumbnail for the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    /// Optional. Thumbnail width
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_width: Option<i64>,
    /// Optional. Thumbnail height
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_height: Option<i64>,
}
impl InlineQueryResultContact {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        phone_number: impl Into<String>,
        first_name: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            phone_number: phone_number.into(),
            first_name: first_name.into(),
            last_name: None,
            vcard: None,
            reply_markup: None,
            input_message_content: None,
            thumbnail_url: None,
            thumbnail_width: None,
            thumbnail_height: None,
        }
    }
    /// Set [`Self::last_name`].
    #[must_use]
    pub fn last_name(mut self, value: impl Into<String>) -> Self {
        self.last_name = Some(value.into());
        self
    }
    /// Set [`Self::vcard`].
    #[must_use]
    pub fn vcard(mut self, value: impl Into<String>) -> Self {
        self.vcard = Some(value.into());
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
    /// Set [`Self::thumbnail_url`].
    #[must_use]
    pub fn thumbnail_url(mut self, value: impl Into<String>) -> Self {
        self.thumbnail_url = Some(value.into());
        self
    }
    /// Set [`Self::thumbnail_width`].
    #[must_use]
    pub fn thumbnail_width(mut self, value: i64) -> Self {
        self.thumbnail_width = Some(value);
        self
    }
    /// Set [`Self::thumbnail_height`].
    #[must_use]
    pub fn thumbnail_height(mut self, value: i64) -> Self {
        self.thumbnail_height = Some(value);
        self
    }
}

impl TaggedVariant for InlineQueryResultContact {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "contact";
}

/// Represents a link to a file. By default, this file will be sent by the user with an optional caption. Alternatively, you can use input_message_content to send a message with the specified content instead of the file. Currently, only .PDF and .ZIP files can be sent using this method.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultDocument {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// Title for the result
    pub title: String,
    /// Optional. Caption of the document to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the document caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// A valid URL for the file
    pub document_url: String,
    /// MIME type of the content of the file, either "application/pdf" or "application/zip"
    pub mime_type: String,
    /// Optional. Short description of the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the file
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
    /// Optional. URL of the thumbnail (JPEG only) for the file
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    /// Optional. Thumbnail width
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_width: Option<i64>,
    /// Optional. Thumbnail height
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_height: Option<i64>,
}
impl InlineQueryResultDocument {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        document_url: impl Into<String>,
        mime_type: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            document_url: document_url.into(),
            mime_type: mime_type.into(),
            description: None,
            reply_markup: None,
            input_message_content: None,
            thumbnail_url: None,
            thumbnail_width: None,
            thumbnail_height: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::description`].
    #[must_use]
    pub fn description(mut self, value: impl Into<String>) -> Self {
        self.description = Some(value.into());
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
    /// Set [`Self::thumbnail_url`].
    #[must_use]
    pub fn thumbnail_url(mut self, value: impl Into<String>) -> Self {
        self.thumbnail_url = Some(value.into());
        self
    }
    /// Set [`Self::thumbnail_width`].
    #[must_use]
    pub fn thumbnail_width(mut self, value: i64) -> Self {
        self.thumbnail_width = Some(value);
        self
    }
    /// Set [`Self::thumbnail_height`].
    #[must_use]
    pub fn thumbnail_height(mut self, value: i64) -> Self {
        self.thumbnail_height = Some(value);
        self
    }
}

impl TaggedVariant for InlineQueryResultDocument {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "document";
}

/// Represents a Game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineQueryResultGame {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// Short name of the game
    pub game_short_name: String,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
}
impl InlineQueryResultGame {
    /// Construct a value with only the required fields set.
    pub fn new(id: impl Into<String>, game_short_name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            game_short_name: game_short_name.into(),
            reply_markup: None,
        }
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
}

impl TaggedVariant for InlineQueryResultGame {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "game";
}

/// Represents a link to an animated GIF file. By default, this animated GIF file will be sent by the user with optional caption. Alternatively, you can use input_message_content to send a message with the specified content instead of the animation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultGif {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// A valid URL for the GIF file
    pub gif_url: String,
    /// Optional. Width of the GIF
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gif_width: Option<i64>,
    /// Optional. Height of the GIF
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gif_height: Option<i64>,
    /// Optional. Duration of the GIF in seconds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gif_duration: Option<i64>,
    /// URL of the static (JPEG or GIF) or animated (MPEG4) thumbnail for the result
    pub thumbnail_url: String,
    /// Optional. MIME type of the thumbnail, must be one of "image/jpeg", "image/gif", or "video/mp4". Defaults to "image/jpeg".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_mime_type: Option<String>,
    /// Optional. Title for the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional. Caption of the GIF file to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the message media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the GIF animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultGif {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        gif_url: impl Into<String>,
        thumbnail_url: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            gif_url: gif_url.into(),
            gif_width: None,
            gif_height: None,
            gif_duration: None,
            thumbnail_url: thumbnail_url.into(),
            thumbnail_mime_type: None,
            title: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::gif_width`].
    #[must_use]
    pub fn gif_width(mut self, value: i64) -> Self {
        self.gif_width = Some(value);
        self
    }
    /// Set [`Self::gif_height`].
    #[must_use]
    pub fn gif_height(mut self, value: i64) -> Self {
        self.gif_height = Some(value);
        self
    }
    /// Set [`Self::gif_duration`].
    #[must_use]
    pub fn gif_duration(mut self, value: i64) -> Self {
        self.gif_duration = Some(value);
        self
    }
    /// Set [`Self::thumbnail_mime_type`].
    #[must_use]
    pub fn thumbnail_mime_type(mut self, value: impl Into<String>) -> Self {
        self.thumbnail_mime_type = Some(value.into());
        self
    }
    /// Set [`Self::title`].
    #[must_use]
    pub fn title(mut self, value: impl Into<String>) -> Self {
        self.title = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultGif {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "gif";
}

/// Represents a location on a map. By default, the location will be sent by the user. Alternatively, you can use input_message_content to send a message with the specified content instead of the location.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultLocation {
    /// Unique identifier for this result, 1-64 Bytes
    pub id: String,
    /// Location latitude in degrees
    pub latitude: f64,
    /// Location longitude in degrees
    pub longitude: f64,
    /// Location title
    pub title: String,
    /// Optional. The radius of uncertainty for the location, measured in meters; 0-1500
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizontal_accuracy: Option<f64>,
    /// Optional. Period in seconds during which the location can be updated, must be between 60 and 86400, or 0x7FFFFFFF for live locations that can be edited indefinitely
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_period: Option<i64>,
    /// Optional. For live locations, a direction in which the user is moving, in degrees. Must be between 1 and 360 if specified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<i64>,
    /// Optional. For live locations, a maximum distance for proximity alerts about approaching another chat member, in meters. Must be between 1 and 100000 if specified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proximity_alert_radius: Option<i64>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the location
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
    /// Optional. Url of the thumbnail for the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    /// Optional. Thumbnail width
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_width: Option<i64>,
    /// Optional. Thumbnail height
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_height: Option<i64>,
}
impl InlineQueryResultLocation {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        latitude: f64,
        longitude: f64,
        title: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            latitude,
            longitude,
            title: title.into(),
            horizontal_accuracy: None,
            live_period: None,
            heading: None,
            proximity_alert_radius: None,
            reply_markup: None,
            input_message_content: None,
            thumbnail_url: None,
            thumbnail_width: None,
            thumbnail_height: None,
        }
    }
    /// Set [`Self::horizontal_accuracy`].
    #[must_use]
    pub fn horizontal_accuracy(mut self, value: f64) -> Self {
        self.horizontal_accuracy = Some(value);
        self
    }
    /// Set [`Self::live_period`].
    #[must_use]
    pub fn live_period(mut self, value: i64) -> Self {
        self.live_period = Some(value);
        self
    }
    /// Set [`Self::heading`].
    #[must_use]
    pub fn heading(mut self, value: i64) -> Self {
        self.heading = Some(value);
        self
    }
    /// Set [`Self::proximity_alert_radius`].
    #[must_use]
    pub fn proximity_alert_radius(mut self, value: i64) -> Self {
        self.proximity_alert_radius = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
    /// Set [`Self::thumbnail_url`].
    #[must_use]
    pub fn thumbnail_url(mut self, value: impl Into<String>) -> Self {
        self.thumbnail_url = Some(value.into());
        self
    }
    /// Set [`Self::thumbnail_width`].
    #[must_use]
    pub fn thumbnail_width(mut self, value: i64) -> Self {
        self.thumbnail_width = Some(value);
        self
    }
    /// Set [`Self::thumbnail_height`].
    #[must_use]
    pub fn thumbnail_height(mut self, value: i64) -> Self {
        self.thumbnail_height = Some(value);
        self
    }
}

impl TaggedVariant for InlineQueryResultLocation {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "location";
}

/// Represents a link to a video animation (H.264/MPEG-4 AVC video without sound). By default, this animated MPEG-4 file will be sent by the user with optional caption. Alternatively, you can use input_message_content to send a message with the specified content instead of the animation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultMpeg4Gif {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// A valid URL for the MPEG4 file
    pub mpeg4_url: String,
    /// Optional. Video width
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mpeg4_width: Option<i64>,
    /// Optional. Video height
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mpeg4_height: Option<i64>,
    /// Optional. Video duration in seconds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mpeg4_duration: Option<i64>,
    /// URL of the static (JPEG or GIF) or animated (MPEG4) thumbnail for the result
    pub thumbnail_url: String,
    /// Optional. MIME type of the thumbnail, must be one of "image/jpeg", "image/gif", or "video/mp4". Defaults to "image/jpeg".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_mime_type: Option<String>,
    /// Optional. Title for the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional. Caption of the MPEG-4 file to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the message media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the video animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultMpeg4Gif {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        mpeg4_url: impl Into<String>,
        thumbnail_url: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            mpeg4_url: mpeg4_url.into(),
            mpeg4_width: None,
            mpeg4_height: None,
            mpeg4_duration: None,
            thumbnail_url: thumbnail_url.into(),
            thumbnail_mime_type: None,
            title: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::mpeg4_width`].
    #[must_use]
    pub fn mpeg4_width(mut self, value: i64) -> Self {
        self.mpeg4_width = Some(value);
        self
    }
    /// Set [`Self::mpeg4_height`].
    #[must_use]
    pub fn mpeg4_height(mut self, value: i64) -> Self {
        self.mpeg4_height = Some(value);
        self
    }
    /// Set [`Self::mpeg4_duration`].
    #[must_use]
    pub fn mpeg4_duration(mut self, value: i64) -> Self {
        self.mpeg4_duration = Some(value);
        self
    }
    /// Set [`Self::thumbnail_mime_type`].
    #[must_use]
    pub fn thumbnail_mime_type(mut self, value: impl Into<String>) -> Self {
        self.thumbnail_mime_type = Some(value.into());
        self
    }
    /// Set [`Self::title`].
    #[must_use]
    pub fn title(mut self, value: impl Into<String>) -> Self {
        self.title = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultMpeg4Gif {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "mpeg4_gif";
}

/// Represents a link to a photo. By default, this photo will be sent by the user with optional caption. Alternatively, you can use input_message_content to send a message with the specified content instead of the photo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultPhoto {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// A valid URL of the photo. Photo must be in JPEG format. Photo size must not exceed 5MB.
    pub photo_url: String,
    /// URL of the thumbnail for the photo
    pub thumbnail_url: String,
    /// Optional. Width of the photo
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo_width: Option<i64>,
    /// Optional. Height of the photo
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo_height: Option<i64>,
    /// Optional. Title for the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional. Short description of the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional. Caption of the photo to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the photo caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the message media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the photo
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultPhoto {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        photo_url: impl Into<String>,
        thumbnail_url: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            photo_url: photo_url.into(),
            thumbnail_url: thumbnail_url.into(),
            photo_width: None,
            photo_height: None,
            title: None,
            description: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::photo_width`].
    #[must_use]
    pub fn photo_width(mut self, value: i64) -> Self {
        self.photo_width = Some(value);
        self
    }
    /// Set [`Self::photo_height`].
    #[must_use]
    pub fn photo_height(mut self, value: i64) -> Self {
        self.photo_height = Some(value);
        self
    }
    /// Set [`Self::title`].
    #[must_use]
    pub fn title(mut self, value: impl Into<String>) -> Self {
        self.title = Some(value.into());
        self
    }
    /// Set [`Self::description`].
    #[must_use]
    pub fn description(mut self, value: impl Into<String>) -> Self {
        self.description = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultPhoto {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "photo";
}

/// Represents a venue. By default, the venue will be sent by the user. Alternatively, you can use input_message_content to send a message with the specified content instead of the venue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultVenue {
    /// Unique identifier for this result, 1-64 Bytes
    pub id: String,
    /// Latitude of the venue location in degrees
    pub latitude: f64,
    /// Longitude of the venue location in degrees
    pub longitude: f64,
    /// Title of the venue
    pub title: String,
    /// Address of the venue
    pub address: String,
    /// Optional. Foursquare identifier of the venue if known
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foursquare_id: Option<String>,
    /// Optional. Foursquare type of the venue, if known. (For example, "arts_entertainment/default", "arts_entertainment/aquarium" or "food/icecream".)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foursquare_type: Option<String>,
    /// Optional. Google Places identifier of the venue
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_place_id: Option<String>,
    /// Optional. Google Places type of the venue. (See supported types.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_place_type: Option<String>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the venue
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
    /// Optional. Url of the thumbnail for the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    /// Optional. Thumbnail width
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_width: Option<i64>,
    /// Optional. Thumbnail height
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_height: Option<i64>,
}
impl InlineQueryResultVenue {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        latitude: f64,
        longitude: f64,
        title: impl Into<String>,
        address: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            latitude,
            longitude,
            title: title.into(),
            address: address.into(),
            foursquare_id: None,
            foursquare_type: None,
            google_place_id: None,
            google_place_type: None,
            reply_markup: None,
            input_message_content: None,
            thumbnail_url: None,
            thumbnail_width: None,
            thumbnail_height: None,
        }
    }
    /// Set [`Self::foursquare_id`].
    #[must_use]
    pub fn foursquare_id(mut self, value: impl Into<String>) -> Self {
        self.foursquare_id = Some(value.into());
        self
    }
    /// Set [`Self::foursquare_type`].
    #[must_use]
    pub fn foursquare_type(mut self, value: impl Into<String>) -> Self {
        self.foursquare_type = Some(value.into());
        self
    }
    /// Set [`Self::google_place_id`].
    #[must_use]
    pub fn google_place_id(mut self, value: impl Into<String>) -> Self {
        self.google_place_id = Some(value.into());
        self
    }
    /// Set [`Self::google_place_type`].
    #[must_use]
    pub fn google_place_type(mut self, value: impl Into<String>) -> Self {
        self.google_place_type = Some(value.into());
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
    /// Set [`Self::thumbnail_url`].
    #[must_use]
    pub fn thumbnail_url(mut self, value: impl Into<String>) -> Self {
        self.thumbnail_url = Some(value.into());
        self
    }
    /// Set [`Self::thumbnail_width`].
    #[must_use]
    pub fn thumbnail_width(mut self, value: i64) -> Self {
        self.thumbnail_width = Some(value);
        self
    }
    /// Set [`Self::thumbnail_height`].
    #[must_use]
    pub fn thumbnail_height(mut self, value: i64) -> Self {
        self.thumbnail_height = Some(value);
        self
    }
}

impl TaggedVariant for InlineQueryResultVenue {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "venue";
}

/// Represents a link to a page containing an embedded video player or a video file. By default, this video file will be sent by the user with an optional caption. Alternatively, you can use input_message_content to send a message with the specified content instead of the video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultVideo {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// A valid URL for the embedded video player or video file
    pub video_url: String,
    /// MIME type of the content of the video URL, "text/html" or "video/mp4"
    pub mime_type: String,
    /// URL of the thumbnail (JPEG only) for the video
    pub thumbnail_url: String,
    /// Title for the result
    pub title: String,
    /// Optional. Caption of the video to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the video caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the message media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. Video width
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_width: Option<i64>,
    /// Optional. Video height
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_height: Option<i64>,
    /// Optional. Video duration in seconds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_duration: Option<i64>,
    /// Optional. Short description of the result
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the video. This field is required if InlineQueryResultVideo is used to send an HTML-page as a result (e.g., a YouTube video).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultVideo {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        video_url: impl Into<String>,
        mime_type: impl Into<String>,
        thumbnail_url: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            video_url: video_url.into(),
            mime_type: mime_type.into(),
            thumbnail_url: thumbnail_url.into(),
            title: title.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            video_width: None,
            video_height: None,
            video_duration: None,
            description: None,
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::video_width`].
    #[must_use]
    pub fn video_width(mut self, value: i64) -> Self {
        self.video_width = Some(value);
        self
    }
    /// Set [`Self::video_height`].
    #[must_use]
    pub fn video_height(mut self, value: i64) -> Self {
        self.video_height = Some(value);
        self
    }
    /// Set [`Self::video_duration`].
    #[must_use]
    pub fn video_duration(mut self, value: i64) -> Self {
        self.video_duration = Some(value);
        self
    }
    /// Set [`Self::description`].
    #[must_use]
    pub fn description(mut self, value: impl Into<String>) -> Self {
        self.description = Some(value.into());
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultVideo {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "video";
}

/// Represents a link to a voice recording in an .OGG container encoded with OPUS. By default, this voice recording will be sent by the user. Alternatively, you can use input_message_content to send a message with the specified content instead of the the voice message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineQueryResultVoice {
    /// Unique identifier for this result, 1-64 bytes
    pub id: String,
    /// A valid URL for the voice recording
    pub voice_url: String,
    /// Recording title
    pub title: String,
    /// Optional. Caption, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the voice message caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Recording duration in seconds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_duration: Option<i64>,
    /// Optional. Inline keyboard attached to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<InlineKeyboardMarkup>,
    /// Optional. Content of the message to be sent instead of the voice recording
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_message_content: Option<Box<InputMessageContent>>,
}
impl InlineQueryResultVoice {
    /// Construct a value with only the required fields set.
    pub fn new(
        id: impl Into<String>,
        voice_url: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            voice_url: voice_url.into(),
            title: title.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            voice_duration: None,
            reply_markup: None,
            input_message_content: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::voice_duration`].
    #[must_use]
    pub fn voice_duration(mut self, value: i64) -> Self {
        self.voice_duration = Some(value);
        self
    }
    /// Set [`Self::reply_markup`].
    #[must_use]
    pub fn reply_markup(mut self, value: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(value);
        self
    }
    /// Set [`Self::input_message_content`].
    #[must_use]
    pub fn input_message_content(mut self, value: impl Into<Box<InputMessageContent>>) -> Self {
        self.input_message_content = Some(value.into());
        self
    }
}

impl TaggedVariant for InlineQueryResultVoice {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "voice";
}

/// This object represents a button to be shown above inline query results. You must use exactly one of the optional fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineQueryResultsButton {
    /// Label text on the button
    pub text: String,
    /// Optional. Description of the Web App that will be launched when the user presses the button. The Web App will be able to switch back to the inline mode using the method switchInlineQuery inside the Web App.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_app: Option<WebAppInfo>,
    /// Optional. Deep-linking parameter for the /start message sent to the bot when a user presses the button. 1-64 characters, only A-Z, a-z, 0-9, _ and - are allowed. Example: An inline bot that sends YouTube videos can ask the user to connect the bot to their YouTube account to adapt search results accordingly. To do this, it displays a 'Connect your YouTube account' button above the results, or even before showing any. The user presses the button, switches to a private chat with the bot and, in doing so, passes a start parameter that instructs the bot to return an OAuth link. Once done, the bot can offer a switch_inline button so that the user can easily return to the chat where they wanted to use the bot's inline capabilities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_parameter: Option<String>,
}
impl InlineQueryResultsButton {
    /// Construct a value with only the required fields set.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            web_app: None,
            start_parameter: None,
        }
    }
    /// Set [`Self::web_app`].
    #[must_use]
    pub fn web_app(mut self, value: WebAppInfo) -> Self {
        self.web_app = Some(value);
        self
    }
    /// Set [`Self::start_parameter`].
    #[must_use]
    pub fn start_parameter(mut self, value: impl Into<String>) -> Self {
        self.start_parameter = Some(value.into());
        self
    }
}

/// Describes a checklist to create.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputChecklist {
    /// Title of the checklist; 1-255 characters after entities parsing
    pub title: String,
    /// Optional. Mode for parsing entities in the title. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the title, which can be specified instead of parse_mode. Currently, only bold, italic, underline, strikethrough, spoiler, custom_emoji, and date_time entities are allowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_entities: Option<Vec<MessageEntity>>,
    /// List of 1-30 tasks in the checklist
    pub tasks: Vec<InputChecklistTask>,
    /// Optional. Pass True if other users can add tasks to the checklist
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub others_can_add_tasks: Option<bool>,
    /// Optional. Pass True if other users can mark tasks as done or not done in the checklist
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub others_can_mark_tasks_as_done: Option<bool>,
}
impl InputChecklist {
    /// Construct a value with only the required fields set.
    pub fn new(title: impl Into<String>, tasks: Vec<InputChecklistTask>) -> Self {
        Self {
            title: title.into(),
            parse_mode: None,
            title_entities: None,
            tasks,
            others_can_add_tasks: None,
            others_can_mark_tasks_as_done: None,
        }
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::title_entities`].
    #[must_use]
    pub fn title_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.title_entities = Some(value);
        self
    }
    /// Set [`Self::others_can_add_tasks`].
    #[must_use]
    pub fn others_can_add_tasks(mut self, value: bool) -> Self {
        self.others_can_add_tasks = Some(value);
        self
    }
    /// Set [`Self::others_can_mark_tasks_as_done`].
    #[must_use]
    pub fn others_can_mark_tasks_as_done(mut self, value: bool) -> Self {
        self.others_can_mark_tasks_as_done = Some(value);
        self
    }
}

/// Describes a task to add to a checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputChecklistTask {
    /// Unique identifier of the task; must be positive and unique among all task identifiers currently present in the checklist
    pub id: i64,
    /// Text of the task; 1-100 characters after entities parsing
    pub text: String,
    /// Optional. Mode for parsing entities in the text. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the text, which can be specified instead of parse_mode. Currently, only bold, italic, underline, strikethrough, spoiler, custom_emoji, and date_time entities are allowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_entities: Option<Vec<MessageEntity>>,
}
impl InputChecklistTask {
    /// Construct a value with only the required fields set.
    pub fn new(id: i64, text: impl Into<String>) -> Self {
        Self {
            id,
            text: text.into(),
            parse_mode: None,
            text_entities: None,
        }
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::text_entities`].
    #[must_use]
    pub fn text_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.text_entities = Some(value);
        self
    }
}

/// Represents the content of a contact message to be sent as the result of an inline query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputContactMessageContent {
    /// Contact's phone number
    pub phone_number: String,
    /// Contact's first name
    pub first_name: String,
    /// Optional. Contact's last name
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_name: Option<String>,
    /// Optional. Additional data about the contact in the form of a vCard, 0-2048 bytes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vcard: Option<String>,
}
impl InputContactMessageContent {
    /// Construct a value with only the required fields set.
    pub fn new(phone_number: impl Into<String>, first_name: impl Into<String>) -> Self {
        Self {
            phone_number: phone_number.into(),
            first_name: first_name.into(),
            last_name: None,
            vcard: None,
        }
    }
    /// Set [`Self::last_name`].
    #[must_use]
    pub fn last_name(mut self, value: impl Into<String>) -> Self {
        self.last_name = Some(value.into());
        self
    }
    /// Set [`Self::vcard`].
    #[must_use]
    pub fn vcard(mut self, value: impl Into<String>) -> Self {
        self.vcard = Some(value.into());
        self
    }
}

/// Represents the content of an invoice message to be sent as the result of an inline query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputInvoiceMessageContent {
    /// Product name, 1-32 characters
    pub title: String,
    /// Product description, 1-255 characters
    pub description: String,
    /// Bot-defined invoice payload, 1-128 bytes. This will not be displayed to the user, use it for your internal processes.
    pub payload: String,
    /// Optional. Payment provider token, obtained via @BotFather. Pass an empty string for payments in Telegram Stars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_token: Option<String>,
    /// Three-letter ISO 4217 currency code, see more on currencies. Pass "XTR" for payments in Telegram Stars.
    pub currency: String,
    /// Price breakdown, a JSON-serialized list of components (e.g. product price, tax, discount, delivery cost, delivery tax, bonus, etc.). Must contain exactly one item for payments in Telegram Stars.
    pub prices: Vec<LabeledPrice>,
    /// Optional. The maximum accepted amount for tips in the smallest units of the currency (integer, not float/double). For example, for a maximum tip of US$ 1.45 pass max_tip_amount = 145. See the exp parameter in currencies.json, it shows the number of digits past the decimal point for each currency (2 for the majority of currencies). Defaults to 0. Not supported for payments in Telegram Stars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tip_amount: Option<i64>,
    /// Optional. A JSON-serialized Array of suggested amounts of tip in the smallest units of the currency (integer, not float/double). At most 4 suggested tip amounts can be specified. The suggested tip amounts must be positive, passed in a strictly increased order and must not exceed max_tip_amount.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_tip_amounts: Option<Vec<i64>>,
    /// Optional. A JSON-serialized object for data about the invoice, which will be shared with the payment provider. A detailed description of the required fields should be provided by the payment provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_data: Option<String>,
    /// Optional. URL of the product photo for the invoice. Can be a photo of the goods or a marketing image for a service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo_url: Option<String>,
    /// Optional. Photo size in bytes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo_size: Option<i64>,
    /// Optional. Photo width
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo_width: Option<i64>,
    /// Optional. Photo height
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo_height: Option<i64>,
    /// Optional. Pass True if you require the user's full name to complete the order. Ignored for payments in Telegram Stars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need_name: Option<bool>,
    /// Optional. Pass True if you require the user's phone number to complete the order. Ignored for payments in Telegram Stars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need_phone_number: Option<bool>,
    /// Optional. Pass True if you require the user's email address to complete the order. Ignored for payments in Telegram Stars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need_email: Option<bool>,
    /// Optional. Pass True if you require the user's shipping address to complete the order. Ignored for payments in Telegram Stars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need_shipping_address: Option<bool>,
    /// Optional. Pass True if the user's phone number should be sent to the provider. Ignored for payments in Telegram Stars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_phone_number_to_provider: Option<bool>,
    /// Optional. Pass True if the user's email address should be sent to the provider. Ignored for payments in Telegram Stars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_email_to_provider: Option<bool>,
    /// Optional. Pass True if the final price depends on the shipping method. Ignored for payments in Telegram Stars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_flexible: Option<bool>,
}
impl InputInvoiceMessageContent {
    /// Construct a value with only the required fields set.
    pub fn new(
        title: impl Into<String>,
        description: impl Into<String>,
        payload: impl Into<String>,
        currency: impl Into<String>,
        prices: Vec<LabeledPrice>,
    ) -> Self {
        Self {
            title: title.into(),
            description: description.into(),
            payload: payload.into(),
            provider_token: None,
            currency: currency.into(),
            prices,
            max_tip_amount: None,
            suggested_tip_amounts: None,
            provider_data: None,
            photo_url: None,
            photo_size: None,
            photo_width: None,
            photo_height: None,
            need_name: None,
            need_phone_number: None,
            need_email: None,
            need_shipping_address: None,
            send_phone_number_to_provider: None,
            send_email_to_provider: None,
            is_flexible: None,
        }
    }
    /// Set [`Self::provider_token`].
    #[must_use]
    pub fn provider_token(mut self, value: impl Into<String>) -> Self {
        self.provider_token = Some(value.into());
        self
    }
    /// Set [`Self::max_tip_amount`].
    #[must_use]
    pub fn max_tip_amount(mut self, value: i64) -> Self {
        self.max_tip_amount = Some(value);
        self
    }
    /// Set [`Self::suggested_tip_amounts`].
    #[must_use]
    pub fn suggested_tip_amounts(mut self, value: Vec<i64>) -> Self {
        self.suggested_tip_amounts = Some(value);
        self
    }
    /// Set [`Self::provider_data`].
    #[must_use]
    pub fn provider_data(mut self, value: impl Into<String>) -> Self {
        self.provider_data = Some(value.into());
        self
    }
    /// Set [`Self::photo_url`].
    #[must_use]
    pub fn photo_url(mut self, value: impl Into<String>) -> Self {
        self.photo_url = Some(value.into());
        self
    }
    /// Set [`Self::photo_size`].
    #[must_use]
    pub fn photo_size(mut self, value: i64) -> Self {
        self.photo_size = Some(value);
        self
    }
    /// Set [`Self::photo_width`].
    #[must_use]
    pub fn photo_width(mut self, value: i64) -> Self {
        self.photo_width = Some(value);
        self
    }
    /// Set [`Self::photo_height`].
    #[must_use]
    pub fn photo_height(mut self, value: i64) -> Self {
        self.photo_height = Some(value);
        self
    }
    /// Set [`Self::need_name`].
    #[must_use]
    pub fn need_name(mut self, value: bool) -> Self {
        self.need_name = Some(value);
        self
    }
    /// Set [`Self::need_phone_number`].
    #[must_use]
    pub fn need_phone_number(mut self, value: bool) -> Self {
        self.need_phone_number = Some(value);
        self
    }
    /// Set [`Self::need_email`].
    #[must_use]
    pub fn need_email(mut self, value: bool) -> Self {
        self.need_email = Some(value);
        self
    }
    /// Set [`Self::need_shipping_address`].
    #[must_use]
    pub fn need_shipping_address(mut self, value: bool) -> Self {
        self.need_shipping_address = Some(value);
        self
    }
    /// Set [`Self::send_phone_number_to_provider`].
    #[must_use]
    pub fn send_phone_number_to_provider(mut self, value: bool) -> Self {
        self.send_phone_number_to_provider = Some(value);
        self
    }
    /// Set [`Self::send_email_to_provider`].
    #[must_use]
    pub fn send_email_to_provider(mut self, value: bool) -> Self {
        self.send_email_to_provider = Some(value);
        self
    }
    /// Set [`Self::is_flexible`].
    #[must_use]
    pub fn is_flexible(mut self, value: bool) -> Self {
        self.is_flexible = Some(value);
        self
    }
}

/// Represents the content of a location message to be sent as the result of an inline query.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputLocationMessageContent {
    /// Latitude of the location in degrees
    pub latitude: f64,
    /// Longitude of the location in degrees
    pub longitude: f64,
    /// Optional. The radius of uncertainty for the location, measured in meters; 0-1500
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizontal_accuracy: Option<f64>,
    /// Optional. Period in seconds during which the location can be updated, must be between 60 and 86400, or 0x7FFFFFFF for live locations that can be edited indefinitely
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_period: Option<i64>,
    /// Optional. For live locations, a direction in which the user is moving, in degrees. Must be between 1 and 360 if specified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<i64>,
    /// Optional. For live locations, a maximum distance for proximity alerts about approaching another chat member, in meters. Must be between 1 and 100000 if specified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proximity_alert_radius: Option<i64>,
}
impl InputLocationMessageContent {
    /// Construct a value with only the required fields set.
    pub fn new(latitude: f64, longitude: f64) -> Self {
        Self {
            latitude,
            longitude,
            horizontal_accuracy: None,
            live_period: None,
            heading: None,
            proximity_alert_radius: None,
        }
    }
    /// Set [`Self::horizontal_accuracy`].
    #[must_use]
    pub fn horizontal_accuracy(mut self, value: f64) -> Self {
        self.horizontal_accuracy = Some(value);
        self
    }
    /// Set [`Self::live_period`].
    #[must_use]
    pub fn live_period(mut self, value: i64) -> Self {
        self.live_period = Some(value);
        self
    }
    /// Set [`Self::heading`].
    #[must_use]
    pub fn heading(mut self, value: i64) -> Self {
        self.heading = Some(value);
        self
    }
    /// Set [`Self::proximity_alert_radius`].
    #[must_use]
    pub fn proximity_alert_radius(mut self, value: i64) -> Self {
        self.proximity_alert_radius = Some(value);
        self
    }
}

/// Represents an animation file (GIF or H.264/MPEG-4 AVC video without sound) to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputMediaAnimation {
    /// File to send. Pass a file_id to send a file that exists on the Telegram servers (recommended), pass an HTTP URL for Telegram to get a file from the Internet, or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub media: String,
    /// Optional. Thumbnail of the file sent; can be ignored if thumbnail generation for the file is supported server-side. The thumbnail should be in JPEG format and less than 200 kB in size. A thumbnail's width and height should not exceed 320. Ignored if the file is not uploaded using multipart/form-data. Thumbnails can't be reused and can be only uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the thumbnail was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    /// Optional. Caption of the animation to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the animation caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the message media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. Animation width
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// Optional. Animation height
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    /// Optional. Animation duration in seconds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    /// Optional. Pass True if the animation needs to be covered with a spoiler animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_spoiler: Option<bool>,
}
impl InputMediaAnimation {
    /// Construct a value with only the required fields set.
    pub fn new(media: impl Into<String>) -> Self {
        Self {
            media: media.into(),
            thumbnail: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            width: None,
            height: None,
            duration: None,
            has_spoiler: None,
        }
    }
    /// Set [`Self::thumbnail`].
    #[must_use]
    pub fn thumbnail(mut self, value: impl Into<String>) -> Self {
        self.thumbnail = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::width`].
    #[must_use]
    pub fn width(mut self, value: i64) -> Self {
        self.width = Some(value);
        self
    }
    /// Set [`Self::height`].
    #[must_use]
    pub fn height(mut self, value: i64) -> Self {
        self.height = Some(value);
        self
    }
    /// Set [`Self::duration`].
    #[must_use]
    pub fn duration(mut self, value: i64) -> Self {
        self.duration = Some(value);
        self
    }
    /// Set [`Self::has_spoiler`].
    #[must_use]
    pub fn has_spoiler(mut self, value: bool) -> Self {
        self.has_spoiler = Some(value);
        self
    }
}

impl TaggedVariant for InputMediaAnimation {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "animation";
}

/// Represents an audio file to be treated as music to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputMediaAudio {
    /// File to send. Pass a file_id to send a file that exists on the Telegram servers (recommended), pass an HTTP URL for Telegram to get a file from the Internet, or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub media: String,
    /// Optional. Thumbnail of the file sent; can be ignored if thumbnail generation for the file is supported server-side. The thumbnail should be in JPEG format and less than 200 kB in size. A thumbnail's width and height should not exceed 320. Ignored if the file is not uploaded using multipart/form-data. Thumbnails can't be reused and can be only uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the thumbnail was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    /// Optional. Caption of the audio to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the audio caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Duration of the audio in seconds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    /// Optional. Performer of the audio
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performer: Option<String>,
    /// Optional. Title of the audio
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}
impl InputMediaAudio {
    /// Construct a value with only the required fields set.
    pub fn new(media: impl Into<String>) -> Self {
        Self {
            media: media.into(),
            thumbnail: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            duration: None,
            performer: None,
            title: None,
        }
    }
    /// Set [`Self::thumbnail`].
    #[must_use]
    pub fn thumbnail(mut self, value: impl Into<String>) -> Self {
        self.thumbnail = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::duration`].
    #[must_use]
    pub fn duration(mut self, value: i64) -> Self {
        self.duration = Some(value);
        self
    }
    /// Set [`Self::performer`].
    #[must_use]
    pub fn performer(mut self, value: impl Into<String>) -> Self {
        self.performer = Some(value.into());
        self
    }
    /// Set [`Self::title`].
    #[must_use]
    pub fn title(mut self, value: impl Into<String>) -> Self {
        self.title = Some(value.into());
        self
    }
}

impl TaggedVariant for InputMediaAudio {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "audio";
}

/// Represents a general file to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputMediaDocument {
    /// File to send. Pass a file_id to send a file that exists on the Telegram servers (recommended), pass an HTTP URL for Telegram to get a file from the Internet, or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub media: String,
    /// Optional. Thumbnail of the file sent; can be ignored if thumbnail generation for the file is supported server-side. The thumbnail should be in JPEG format and less than 200 kB in size. A thumbnail's width and height should not exceed 320. Ignored if the file is not uploaded using multipart/form-data. Thumbnails can't be reused and can be only uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the thumbnail was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    /// Optional. Caption of the document to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the document caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Disables automatic server-side content type detection for files uploaded using multipart/form-data. Always True, if the document is sent as part of an album.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disable_content_type_detection: Option<bool>,
}
impl InputMediaDocument {
    /// Construct a value with only the required fields set.
    pub fn new(media: impl Into<String>) -> Self {
        Self {
            media: media.into(),
            thumbnail: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            disable_content_type_detection: None,
        }
    }
    /// Set [`Self::thumbnail`].
    #[must_use]
    pub fn thumbnail(mut self, value: impl Into<String>) -> Self {
        self.thumbnail = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::disable_content_type_detection`].
    #[must_use]
    pub fn disable_content_type_detection(mut self, value: bool) -> Self {
        self.disable_content_type_detection = Some(value);
        self
    }
}

impl TaggedVariant for InputMediaDocument {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "document";
}

/// Represents an HTTP link to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputMediaLink {
    /// HTTP URL of the link
    pub url: String,
}
impl InputMediaLink {
    /// Construct a value with only the required fields set.
    pub fn new(url: impl Into<String>) -> Self {
        Self { url: url.into() }
    }
}

impl TaggedVariant for InputMediaLink {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "link";
}

/// Represents a live photo to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputMediaLivePhoto {
    /// Video of the live photo to send. Pass a file_id to send a file that exists on the Telegram servers (recommended) or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>. Sending live photos by a URL is currently unsupported.
    pub media: String,
    /// The static photo to send. Pass a file_id to send a file that exists on the Telegram servers (recommended) or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>. Sending live photos by a URL is currently unsupported.
    pub photo: String,
    /// Optional. Caption of the live photo to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the live photo caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the message media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. Pass True if the live photo needs to be covered with a spoiler animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_spoiler: Option<bool>,
}
impl InputMediaLivePhoto {
    /// Construct a value with only the required fields set.
    pub fn new(media: impl Into<String>, photo: impl Into<String>) -> Self {
        Self {
            media: media.into(),
            photo: photo.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            has_spoiler: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::has_spoiler`].
    #[must_use]
    pub fn has_spoiler(mut self, value: bool) -> Self {
        self.has_spoiler = Some(value);
        self
    }
}

impl TaggedVariant for InputMediaLivePhoto {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "live_photo";
}

/// Represents a location to be sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputMediaLocation {
    /// Latitude of the location
    pub latitude: f64,
    /// Longitude of the location
    pub longitude: f64,
    /// Optional. The radius of uncertainty for the location, measured in meters; 0-1500
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizontal_accuracy: Option<f64>,
}
impl InputMediaLocation {
    /// Construct a value with only the required fields set.
    pub fn new(latitude: f64, longitude: f64) -> Self {
        Self {
            latitude,
            longitude,
            horizontal_accuracy: None,
        }
    }
    /// Set [`Self::horizontal_accuracy`].
    #[must_use]
    pub fn horizontal_accuracy(mut self, value: f64) -> Self {
        self.horizontal_accuracy = Some(value);
        self
    }
}

impl TaggedVariant for InputMediaLocation {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "location";
}

/// Represents a photo to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputMediaPhoto {
    /// File to send. Pass a file_id to send a file that exists on the Telegram servers (recommended), pass an HTTP URL for Telegram to get a file from the Internet, or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub media: String,
    /// Optional. Caption of the photo to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the photo caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the message media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. Pass True if the photo needs to be covered with a spoiler animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_spoiler: Option<bool>,
}
impl InputMediaPhoto {
    /// Construct a value with only the required fields set.
    pub fn new(media: impl Into<String>) -> Self {
        Self {
            media: media.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            has_spoiler: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::has_spoiler`].
    #[must_use]
    pub fn has_spoiler(mut self, value: bool) -> Self {
        self.has_spoiler = Some(value);
        self
    }
}

impl TaggedVariant for InputMediaPhoto {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "photo";
}

/// Represents a sticker file to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputMediaSticker {
    /// File to send. Pass a file_id to send a file that exists on the Telegram servers (recommended), pass an HTTP URL for Telegram to get a .WEBP sticker from the Internet, or pass "attach://`<file_attach_name>`" to upload a new .WEBP, .TGS, or .WEBM sticker using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub media: String,
    /// Optional. Emoji associated with the sticker; only for just uploaded stickers
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
}
impl InputMediaSticker {
    /// Construct a value with only the required fields set.
    pub fn new(media: impl Into<String>) -> Self {
        Self {
            media: media.into(),
            emoji: None,
        }
    }
    /// Set [`Self::emoji`].
    #[must_use]
    pub fn emoji(mut self, value: impl Into<String>) -> Self {
        self.emoji = Some(value.into());
        self
    }
}

impl TaggedVariant for InputMediaSticker {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "sticker";
}

/// Represents a venue to be sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputMediaVenue {
    /// Latitude of the location
    pub latitude: f64,
    /// Longitude of the location
    pub longitude: f64,
    /// Name of the venue
    pub title: String,
    /// Address of the venue
    pub address: String,
    /// Optional. Foursquare identifier of the venue
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foursquare_id: Option<String>,
    /// Optional. Foursquare type of the venue, if known. (For example, "arts_entertainment/default", "arts_entertainment/aquarium" or "food/icecream".)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foursquare_type: Option<String>,
    /// Optional. Google Places identifier of the venue
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_place_id: Option<String>,
    /// Optional. Google Places type of the venue. (See supported types.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_place_type: Option<String>,
}
impl InputMediaVenue {
    /// Construct a value with only the required fields set.
    pub fn new(
        latitude: f64,
        longitude: f64,
        title: impl Into<String>,
        address: impl Into<String>,
    ) -> Self {
        Self {
            latitude,
            longitude,
            title: title.into(),
            address: address.into(),
            foursquare_id: None,
            foursquare_type: None,
            google_place_id: None,
            google_place_type: None,
        }
    }
    /// Set [`Self::foursquare_id`].
    #[must_use]
    pub fn foursquare_id(mut self, value: impl Into<String>) -> Self {
        self.foursquare_id = Some(value.into());
        self
    }
    /// Set [`Self::foursquare_type`].
    #[must_use]
    pub fn foursquare_type(mut self, value: impl Into<String>) -> Self {
        self.foursquare_type = Some(value.into());
        self
    }
    /// Set [`Self::google_place_id`].
    #[must_use]
    pub fn google_place_id(mut self, value: impl Into<String>) -> Self {
        self.google_place_id = Some(value.into());
        self
    }
    /// Set [`Self::google_place_type`].
    #[must_use]
    pub fn google_place_type(mut self, value: impl Into<String>) -> Self {
        self.google_place_type = Some(value.into());
        self
    }
}

impl TaggedVariant for InputMediaVenue {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "venue";
}

/// Represents a video to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputMediaVideo {
    /// File to send. Pass a file_id to send a file that exists on the Telegram servers (recommended), pass an HTTP URL for Telegram to get a file from the Internet, or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub media: String,
    /// Optional. Thumbnail of the file sent; can be ignored if thumbnail generation for the file is supported server-side. The thumbnail should be in JPEG format and less than 200 kB in size. A thumbnail's width and height should not exceed 320. Ignored if the file is not uploaded using multipart/form-data. Thumbnails can't be reused and can be only uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the thumbnail was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    /// Optional. Cover for the video in the message. Pass a file_id to send a file that exists on the Telegram servers (recommended), pass an HTTP URL for Telegram to get a file from the Internet, or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    /// Optional. Start timestamp for the video in the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_timestamp: Option<i64>,
    /// Optional. Caption of the video to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the video caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the message media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. Video width
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// Optional. Video height
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    /// Optional. Video duration in seconds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    /// Optional. Pass True if the uploaded video is suitable for streaming
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_streaming: Option<bool>,
    /// Optional. Pass True if the video needs to be covered with a spoiler animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_spoiler: Option<bool>,
}
impl InputMediaVideo {
    /// Construct a value with only the required fields set.
    pub fn new(media: impl Into<String>) -> Self {
        Self {
            media: media.into(),
            thumbnail: None,
            cover: None,
            start_timestamp: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            width: None,
            height: None,
            duration: None,
            supports_streaming: None,
            has_spoiler: None,
        }
    }
    /// Set [`Self::thumbnail`].
    #[must_use]
    pub fn thumbnail(mut self, value: impl Into<String>) -> Self {
        self.thumbnail = Some(value.into());
        self
    }
    /// Set [`Self::cover`].
    #[must_use]
    pub fn cover(mut self, value: impl Into<String>) -> Self {
        self.cover = Some(value.into());
        self
    }
    /// Set [`Self::start_timestamp`].
    #[must_use]
    pub fn start_timestamp(mut self, value: i64) -> Self {
        self.start_timestamp = Some(value);
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::width`].
    #[must_use]
    pub fn width(mut self, value: i64) -> Self {
        self.width = Some(value);
        self
    }
    /// Set [`Self::height`].
    #[must_use]
    pub fn height(mut self, value: i64) -> Self {
        self.height = Some(value);
        self
    }
    /// Set [`Self::duration`].
    #[must_use]
    pub fn duration(mut self, value: i64) -> Self {
        self.duration = Some(value);
        self
    }
    /// Set [`Self::supports_streaming`].
    #[must_use]
    pub fn supports_streaming(mut self, value: bool) -> Self {
        self.supports_streaming = Some(value);
        self
    }
    /// Set [`Self::has_spoiler`].
    #[must_use]
    pub fn has_spoiler(mut self, value: bool) -> Self {
        self.has_spoiler = Some(value);
        self
    }
}

impl TaggedVariant for InputMediaVideo {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "video";
}

/// Represents a voice message file to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputMediaVoiceNote {
    /// File to send. Pass a file_id to send a file that exists on the Telegram servers (recommended), pass an HTTP URL for Telegram to get a file from the Internet, or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub media: String,
    /// Optional. Caption of the voice message to be sent, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the voice message caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Duration of the voice message in seconds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
}
impl InputMediaVoiceNote {
    /// Construct a value with only the required fields set.
    pub fn new(media: impl Into<String>) -> Self {
        Self {
            media: media.into(),
            caption: None,
            parse_mode: None,
            caption_entities: None,
            duration: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::duration`].
    #[must_use]
    pub fn duration(mut self, value: i64) -> Self {
        self.duration = Some(value);
        self
    }
}

impl TaggedVariant for InputMediaVoiceNote {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "voice_note";
}

/// The paid media to send is a live photo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputPaidMediaLivePhoto {
    /// Video of the live photo to send. Pass a file_id to send a file that exists on the Telegram servers (recommended) or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>. Sending live photos by a URL is currently unsupported.
    pub media: String,
    /// The static photo to send. Pass a file_id to send a file that exists on the Telegram servers (recommended) or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>. Sending live photos by a URL is currently unsupported.
    pub photo: String,
}
impl InputPaidMediaLivePhoto {
    /// Construct a value with only the required fields set.
    pub fn new(media: impl Into<String>, photo: impl Into<String>) -> Self {
        Self {
            media: media.into(),
            photo: photo.into(),
        }
    }
}

impl TaggedVariant for InputPaidMediaLivePhoto {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "live_photo";
}

/// The paid media to send is a photo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputPaidMediaPhoto {
    /// File to send. Pass a file_id to send a file that exists on the Telegram servers (recommended), pass an HTTP URL for Telegram to get a file from the Internet, or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub media: String,
}
impl InputPaidMediaPhoto {
    /// Construct a value with only the required fields set.
    pub fn new(media: impl Into<String>) -> Self {
        Self {
            media: media.into(),
        }
    }
}

impl TaggedVariant for InputPaidMediaPhoto {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "photo";
}

/// The paid media to send is a video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputPaidMediaVideo {
    /// File to send. Pass a file_id to send a file that exists on the Telegram servers (recommended), pass an HTTP URL for Telegram to get a file from the Internet, or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub media: String,
    /// Optional. Thumbnail of the file sent; can be ignored if thumbnail generation for the file is supported server-side. The thumbnail should be in JPEG format and less than 200 kB in size. A thumbnail's width and height should not exceed 320. Ignored if the file is not uploaded using multipart/form-data. Thumbnails can't be reused and can be only uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the thumbnail was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    /// Optional. Cover for the video in the message. Pass a file_id to send a file that exists on the Telegram servers (recommended), pass an HTTP URL for Telegram to get a file from the Internet, or pass "attach://`<file_attach_name>`" to upload a new one using multipart/form-data under `<file_attach_name>` name. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    /// Optional. Start timestamp for the video in the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_timestamp: Option<i64>,
    /// Optional. Video width
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// Optional. Video height
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    /// Optional. Video duration in seconds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    /// Optional. Pass True if the uploaded video is suitable for streaming
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_streaming: Option<bool>,
}
impl InputPaidMediaVideo {
    /// Construct a value with only the required fields set.
    pub fn new(media: impl Into<String>) -> Self {
        Self {
            media: media.into(),
            thumbnail: None,
            cover: None,
            start_timestamp: None,
            width: None,
            height: None,
            duration: None,
            supports_streaming: None,
        }
    }
    /// Set [`Self::thumbnail`].
    #[must_use]
    pub fn thumbnail(mut self, value: impl Into<String>) -> Self {
        self.thumbnail = Some(value.into());
        self
    }
    /// Set [`Self::cover`].
    #[must_use]
    pub fn cover(mut self, value: impl Into<String>) -> Self {
        self.cover = Some(value.into());
        self
    }
    /// Set [`Self::start_timestamp`].
    #[must_use]
    pub fn start_timestamp(mut self, value: i64) -> Self {
        self.start_timestamp = Some(value);
        self
    }
    /// Set [`Self::width`].
    #[must_use]
    pub fn width(mut self, value: i64) -> Self {
        self.width = Some(value);
        self
    }
    /// Set [`Self::height`].
    #[must_use]
    pub fn height(mut self, value: i64) -> Self {
        self.height = Some(value);
        self
    }
    /// Set [`Self::duration`].
    #[must_use]
    pub fn duration(mut self, value: i64) -> Self {
        self.duration = Some(value);
        self
    }
    /// Set [`Self::supports_streaming`].
    #[must_use]
    pub fn supports_streaming(mut self, value: bool) -> Self {
        self.supports_streaming = Some(value);
        self
    }
}

impl TaggedVariant for InputPaidMediaVideo {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "video";
}

/// This object contains information about one answer option in a poll to be sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputPollOption {
    /// Option text, 1-100 characters
    pub text: String,
    /// Optional. Mode for parsing entities in the text. See formatting options for more details. Currently, only custom emoji entities are allowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_parse_mode: Option<String>,
    /// Optional. A JSON-serialized list of special entities that appear in the poll option text. It can be specified instead of text_parse_mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_entities: Option<Vec<MessageEntity>>,
    /// Optional. Media added to the poll option
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Box<InputPollOptionMedia>>,
}
impl InputPollOption {
    /// Construct a value with only the required fields set.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            text_parse_mode: None,
            text_entities: None,
            media: None,
        }
    }
    /// Set [`Self::text_parse_mode`].
    #[must_use]
    pub fn text_parse_mode(mut self, value: impl Into<String>) -> Self {
        self.text_parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::text_entities`].
    #[must_use]
    pub fn text_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.text_entities = Some(value);
        self
    }
    /// Set [`Self::media`].
    #[must_use]
    pub fn media(mut self, value: impl Into<Box<InputPollOptionMedia>>) -> Self {
        self.media = Some(value.into());
        self
    }
}

/// An animated profile photo in the MPEG4 format.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputProfilePhotoAnimated {
    /// The animated profile photo. Profile photos can't be reused and can only be uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the photo was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub animation: String,
    /// Optional. Timestamp in seconds of the frame that will be used as the static profile photo. Defaults to 0.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_frame_timestamp: Option<f64>,
}
impl InputProfilePhotoAnimated {
    /// Construct a value with only the required fields set.
    pub fn new(animation: impl Into<String>) -> Self {
        Self {
            animation: animation.into(),
            main_frame_timestamp: None,
        }
    }
    /// Set [`Self::main_frame_timestamp`].
    #[must_use]
    pub fn main_frame_timestamp(mut self, value: f64) -> Self {
        self.main_frame_timestamp = Some(value);
        self
    }
}

impl TaggedVariant for InputProfilePhotoAnimated {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "animated";
}

/// A static profile photo in the .JPG format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputProfilePhotoStatic {
    /// The static profile photo. Profile photos can't be reused and can only be uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the photo was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub photo: String,
}
impl InputProfilePhotoStatic {
    /// Construct a value with only the required fields set.
    pub fn new(photo: impl Into<String>) -> Self {
        Self {
            photo: photo.into(),
        }
    }
}

impl TaggedVariant for InputProfilePhotoStatic {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "static";
}

/// A block with an anchor, corresponding to the HTML tag `<a>` with the attribute name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockAnchor {
    /// The name of the anchor
    pub name: String,
}
impl InputRichBlockAnchor {
    /// Construct a value with only the required fields set.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl TaggedVariant for InputRichBlockAnchor {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "anchor";
}

/// A block with an animation, corresponding to the HTML tag `<video>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockAnimation {
    /// The animation. Caption is ignored.
    #[serde(with = "crate::codec::tagged")]
    pub animation: InputMediaAnimation,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}
impl InputRichBlockAnimation {
    /// Construct a value with only the required fields set.
    pub fn new(animation: InputMediaAnimation) -> Self {
        Self {
            animation,
            caption: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<Box<RichBlockCaption>>) -> Self {
        self.caption = Some(value.into());
        self
    }
}

impl TaggedVariant for InputRichBlockAnimation {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "animation";
}

/// A block with a music file, corresponding to the HTML tag `<audio>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockAudio {
    /// The audio. Caption is ignored.
    #[serde(with = "crate::codec::tagged")]
    pub audio: InputMediaAudio,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}
impl InputRichBlockAudio {
    /// Construct a value with only the required fields set.
    pub fn new(audio: InputMediaAudio) -> Self {
        Self {
            audio,
            caption: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<Box<RichBlockCaption>>) -> Self {
        self.caption = Some(value.into());
        self
    }
}

impl TaggedVariant for InputRichBlockAudio {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "audio";
}

/// A block quotation, corresponding to the HTML tag `<blockquote>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputRichBlockBlockQuotation {
    /// Content of the block
    pub blocks: Vec<InputRichBlock>,
    /// Optional. Credit of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<RichText>,
}
impl InputRichBlockBlockQuotation {
    /// Construct a value with only the required fields set.
    pub fn new(blocks: Vec<InputRichBlock>) -> Self {
        Self {
            blocks,
            credit: None,
        }
    }
    /// Set [`Self::credit`].
    #[must_use]
    pub fn credit(mut self, value: RichText) -> Self {
        self.credit = Some(value);
        self
    }
}

impl TaggedVariant for InputRichBlockBlockQuotation {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "blockquote";
}

/// A block containing a list of buttons that are shown in one row, corresponding to the custom HTML tag `<tg-button-row>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockButtons {
    /// List of 1-8 buttons to send
    pub buttons: Vec<RichMessageButton>,
    /// Optional. Horizontal alignment of the buttons. Currently, must be one of "left", "center", or "right".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
}
impl InputRichBlockButtons {
    /// Construct a value with only the required fields set.
    pub fn new(buttons: Vec<RichMessageButton>) -> Self {
        Self {
            buttons,
            align: None,
        }
    }
    /// Set [`Self::align`].
    #[must_use]
    pub fn align(mut self, value: impl Into<String>) -> Self {
        self.align = Some(value.into());
        self
    }
}

impl TaggedVariant for InputRichBlockButtons {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "buttons";
}

/// A collage, corresponding to the custom HTML tag `<tg-collage>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputRichBlockCollage {
    /// Elements of the collage
    pub blocks: Vec<InputRichBlock>,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}
impl InputRichBlockCollage {
    /// Construct a value with only the required fields set.
    pub fn new(blocks: Vec<InputRichBlock>) -> Self {
        Self {
            blocks,
            caption: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<Box<RichBlockCaption>>) -> Self {
        self.caption = Some(value.into());
        self
    }
}

impl TaggedVariant for InputRichBlockCollage {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "collage";
}

/// An expandable block for details disclosure, corresponding to the HTML tag `<details>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputRichBlockDetails {
    /// Always shown summary of the block
    pub summary: RichText,
    /// Content of the block
    pub blocks: Vec<InputRichBlock>,
    /// Optional. Pass True if the content of the block is visible by default
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_open: Option<bool>,
}
impl InputRichBlockDetails {
    /// Construct a value with only the required fields set.
    pub fn new(summary: RichText, blocks: Vec<InputRichBlock>) -> Self {
        Self {
            summary,
            blocks,
            is_open: None,
        }
    }
    /// Set [`Self::is_open`].
    #[must_use]
    pub fn is_open(mut self, value: bool) -> Self {
        self.is_open = Some(value);
        self
    }
}

impl TaggedVariant for InputRichBlockDetails {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "details";
}

/// A divider, corresponding to the HTML tag `<hr/>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct InputRichBlockDivider {}
impl InputRichBlockDivider {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl TaggedVariant for InputRichBlockDivider {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "divider";
}

/// A block with a general file, corresponding to the custom HTML tag `<tg-document>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockDocument {
    /// The document. Caption is ignored.
    #[serde(with = "crate::codec::tagged")]
    pub document: InputMediaDocument,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}
impl InputRichBlockDocument {
    /// Construct a value with only the required fields set.
    pub fn new(document: InputMediaDocument) -> Self {
        Self {
            document,
            caption: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<Box<RichBlockCaption>>) -> Self {
        self.caption = Some(value.into());
        self
    }
}

impl TaggedVariant for InputRichBlockDocument {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "document";
}

/// A block quotation, corresponding to the HTML tag `<blockquote>` with custom attribute "expandable".
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InputRichBlockExpandableBlockQuotation {
    /// Content of the block
    pub blocks: Vec<InputRichBlock>,
    /// Optional. Credit of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<RichText>,
}

impl<'de> Deserialize<'de> for InputRichBlockExpandableBlockQuotation {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            pub blocks: Vec<InputRichBlock>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub credit: Option<RichText>,
        }
        let value = Value::deserialize(deserializer)?;
        if let Some(map) = value.as_object()
            && !map.contains_key("blocks")
            && map.contains_key("text")
        {
            return Err(de::Error::custom(
                "Bot API 10.5 replaced `text` with `blocks` in InputRichBlockExpandableBlockQuotation: wrap legacy `text` into a `paragraph` block inside `blocks`",
            ));
        }
        let raw: Raw = from_value(value).map_err(de::Error::custom)?;
        Ok(Self {
            blocks: raw.blocks,
            credit: raw.credit,
        })
    }
}
impl InputRichBlockExpandableBlockQuotation {
    /// Construct a value with only the required fields set.
    pub fn new(blocks: Vec<InputRichBlock>) -> Self {
        Self {
            blocks,
            credit: None,
        }
    }
    /// Set [`Self::credit`].
    #[must_use]
    pub fn credit(mut self, value: RichText) -> Self {
        self.credit = Some(value);
        self
    }
}

impl TaggedVariant for InputRichBlockExpandableBlockQuotation {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "expandable_blockquote";
}

/// A footer, corresponding to the HTML tag `<footer>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockFooter {
    /// Text of the block
    pub text: RichText,
}
impl InputRichBlockFooter {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text }
    }
}

impl TaggedVariant for InputRichBlockFooter {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "footer";
}

/// A list of blocks, corresponding to the HTML tag `<ul>` or `<ol>` with multiple nested tags `<li>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputRichBlockList {
    /// Items of the list
    pub items: Vec<InputRichBlockListItem>,
}
impl InputRichBlockList {
    /// Construct a value with only the required fields set.
    pub fn new(items: Vec<InputRichBlockListItem>) -> Self {
        Self { items }
    }
}

impl TaggedVariant for InputRichBlockList {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "list";
}

/// An item of a list to be sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputRichBlockListItem {
    /// The content of the item
    pub blocks: Vec<InputRichBlock>,
    /// Optional. Pass True if the item has a checkbox
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_checkbox: Option<bool>,
    /// Optional. Pass True if the item has a checked checkbox
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_checked: Option<bool>,
    /// Optional. For ordered lists, the numeric value of the item label
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<i64>,
    /// Optional. For ordered lists, the type of the item label; must be one of "a" for lowercase letters, "A" for uppercase letters, "i" for lowercase Roman numerals, "I" for uppercase Roman numerals, or "1" for decimal numbers
    #[serde(rename = "type")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}
impl InputRichBlockListItem {
    /// Construct a value with only the required fields set.
    pub fn new(blocks: Vec<InputRichBlock>) -> Self {
        Self {
            blocks,
            has_checkbox: None,
            is_checked: None,
            value: None,
            kind: None,
        }
    }
    /// Set [`Self::has_checkbox`].
    #[must_use]
    pub fn has_checkbox(mut self, value: bool) -> Self {
        self.has_checkbox = Some(value);
        self
    }
    /// Set [`Self::is_checked`].
    #[must_use]
    pub fn is_checked(mut self, value: bool) -> Self {
        self.is_checked = Some(value);
        self
    }
    /// Set [`Self::value`].
    #[must_use]
    pub fn value(mut self, value: i64) -> Self {
        self.value = Some(value);
        self
    }
    /// Set [`Self::kind`].
    #[must_use]
    pub fn kind(mut self, value: impl Into<String>) -> Self {
        self.kind = Some(value.into());
        self
    }
}

/// A block with a map, corresponding to the custom HTML tag `<tg-map>`. The map's width and height must not exceed 10000 in total. The width and height ratio must be at most 20.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputRichBlockMap {
    /// Location of the center of the map
    pub location: Location,
    /// Optional. Map zoom level; 0-24
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<i64>,
    /// Optional. Map width; 0-10000
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// Optional. Map height; 0-10000
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}
impl InputRichBlockMap {
    /// Construct a value with only the required fields set.
    pub fn new(location: Location) -> Self {
        Self {
            location,
            zoom: None,
            width: None,
            height: None,
            caption: None,
        }
    }
    /// Set [`Self::zoom`].
    #[must_use]
    pub fn zoom(mut self, value: i64) -> Self {
        self.zoom = Some(value);
        self
    }
    /// Set [`Self::width`].
    #[must_use]
    pub fn width(mut self, value: i64) -> Self {
        self.width = Some(value);
        self
    }
    /// Set [`Self::height`].
    #[must_use]
    pub fn height(mut self, value: i64) -> Self {
        self.height = Some(value);
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<Box<RichBlockCaption>>) -> Self {
        self.caption = Some(value.into());
        self
    }
}

impl TaggedVariant for InputRichBlockMap {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "map";
}

/// A block with a mathematical expression in LaTeX format, corresponding to the custom HTML tag `<tg-math-block>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockMathematicalExpression {
    /// The mathematical expression in LaTeX format
    pub expression: String,
}
impl InputRichBlockMathematicalExpression {
    /// Construct a value with only the required fields set.
    pub fn new(expression: impl Into<String>) -> Self {
        Self {
            expression: expression.into(),
        }
    }
}

impl TaggedVariant for InputRichBlockMathematicalExpression {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "mathematical_expression";
}

/// A text paragraph, corresponding to the HTML tag `<p>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockParagraph {
    /// Text of the block
    pub text: RichText,
}
impl InputRichBlockParagraph {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text }
    }
}

impl TaggedVariant for InputRichBlockParagraph {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "paragraph";
}

/// A block with a photo, corresponding to the HTML tag `<img>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockPhoto {
    /// The photo. Caption is ignored.
    #[serde(with = "crate::codec::tagged")]
    pub photo: InputMediaPhoto,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}
impl InputRichBlockPhoto {
    /// Construct a value with only the required fields set.
    pub fn new(photo: InputMediaPhoto) -> Self {
        Self {
            photo,
            caption: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<Box<RichBlockCaption>>) -> Self {
        self.caption = Some(value.into());
        self
    }
}

impl TaggedVariant for InputRichBlockPhoto {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "photo";
}

/// A preformatted text block, corresponding to the nested HTML tags `<pre>` and `<code>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockPreformatted {
    /// Text of the block
    pub text: RichText,
    /// Optional. The programming language of the text
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}
impl InputRichBlockPreformatted {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self {
            text,
            language: None,
        }
    }
    /// Set [`Self::language`].
    #[must_use]
    pub fn language(mut self, value: impl Into<String>) -> Self {
        self.language = Some(value.into());
        self
    }
}

impl TaggedVariant for InputRichBlockPreformatted {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "pre";
}

/// A quotation with centered text, loosely corresponding to the HTML tag `<aside>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockPullQuotation {
    /// Text of the block
    pub text: RichText,
    /// Optional. Credit of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<RichText>,
}
impl InputRichBlockPullQuotation {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text, credit: None }
    }
    /// Set [`Self::credit`].
    #[must_use]
    pub fn credit(mut self, value: RichText) -> Self {
        self.credit = Some(value);
        self
    }
}

impl TaggedVariant for InputRichBlockPullQuotation {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "pullquote";
}

/// A section heading, corresponding to the HTML tags `<h1>`, `<h2>`, `<h3>`, `<h4>`, `<h5>`, or `<h6>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockSectionHeading {
    /// Text of the block
    pub text: RichText,
    /// Relative size of the text font; 1-6, 1 is the largest, 6 is the smallest
    pub size: i64,
}
impl InputRichBlockSectionHeading {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, size: i64) -> Self {
        Self { text, size }
    }
}

impl TaggedVariant for InputRichBlockSectionHeading {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "heading";
}

/// A slideshow, corresponding to the custom HTML tag `<tg-slideshow>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputRichBlockSlideshow {
    /// Elements of the slideshow
    pub blocks: Vec<InputRichBlock>,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}
impl InputRichBlockSlideshow {
    /// Construct a value with only the required fields set.
    pub fn new(blocks: Vec<InputRichBlock>) -> Self {
        Self {
            blocks,
            caption: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<Box<RichBlockCaption>>) -> Self {
        self.caption = Some(value.into());
        self
    }
}

impl TaggedVariant for InputRichBlockSlideshow {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "slideshow";
}

/// A table, corresponding to the HTML tag `<table>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockTable {
    /// Cells of the table
    pub cells: Vec<Vec<RichBlockTableCell>>,
    /// Optional. Pass True if the table has borders
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_bordered: Option<bool>,
    /// Optional. Pass True if the table is striped
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_striped: Option<bool>,
    /// Optional. Pass True if table cells must have smaller indents
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_compact: Option<bool>,
    /// Optional. Caption of the table
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<RichText>,
}
impl InputRichBlockTable {
    /// Construct a value with only the required fields set.
    pub fn new(cells: Vec<Vec<RichBlockTableCell>>) -> Self {
        Self {
            cells,
            is_bordered: None,
            is_striped: None,
            is_compact: None,
            caption: None,
        }
    }
    /// Set [`Self::is_bordered`].
    #[must_use]
    pub fn is_bordered(mut self, value: bool) -> Self {
        self.is_bordered = Some(value);
        self
    }
    /// Set [`Self::is_striped`].
    #[must_use]
    pub fn is_striped(mut self, value: bool) -> Self {
        self.is_striped = Some(value);
        self
    }
    /// Set [`Self::is_compact`].
    #[must_use]
    pub fn is_compact(mut self, value: bool) -> Self {
        self.is_compact = Some(value);
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: RichText) -> Self {
        self.caption = Some(value);
        self
    }
}

impl TaggedVariant for InputRichBlockTable {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "table";
}

/// A block with a "Thinking..." placeholder, corresponding to the custom HTML tag `<tg-thinking>`. The block may be used only in sendRichMessageDraft, therefore it can't be received in messages. See <https://t.me/addemoji/AIActions> for examples of custom emoji that are recommended for usage in the block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockThinking {
    /// Text of the block. See <https://t.me/addemoji/AIActions> for examples of custom emoji that are recommended for usage in the block.
    pub text: RichText,
}
impl InputRichBlockThinking {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text }
    }
}

impl TaggedVariant for InputRichBlockThinking {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "thinking";
}

/// A block with a video, corresponding to the HTML tag `<video>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockVideo {
    /// The video. Caption is ignored.
    #[serde(with = "crate::codec::tagged")]
    pub video: InputMediaVideo,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}
impl InputRichBlockVideo {
    /// Construct a value with only the required fields set.
    pub fn new(video: InputMediaVideo) -> Self {
        Self {
            video,
            caption: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<Box<RichBlockCaption>>) -> Self {
        self.caption = Some(value.into());
        self
    }
}

impl TaggedVariant for InputRichBlockVideo {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "video";
}

/// A block with a voice note, corresponding to the HTML tag `<audio>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichBlockVoiceNote {
    /// The voice note. Caption is ignored.
    #[serde(with = "crate::codec::tagged")]
    pub voice_note: InputMediaVoiceNote,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}
impl InputRichBlockVoiceNote {
    /// Construct a value with only the required fields set.
    pub fn new(voice_note: InputMediaVoiceNote) -> Self {
        Self {
            voice_note,
            caption: None,
        }
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<Box<RichBlockCaption>>) -> Self {
        self.caption = Some(value.into());
        self
    }
}

impl TaggedVariant for InputRichBlockVoiceNote {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "voice_note";
}

/// Describes a rich message to be sent. Exactly one of the fields html, markdown, or blocks must be used.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct InputRichMessage {
    /// Optional. Content of the rich message to send described as a list of blocks
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<Vec<InputRichBlock>>,
    /// Optional. Content of the rich message to send described using HTML formatting. See rich message formatting options for more details. Use media field to specify the media used in the message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    /// Optional. Content of the rich message to send described using Markdown formatting. See rich message formatting options for more details. Use media field to specify the media used in the message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    /// Optional. List of media that are specified in the markdown or html fields using `tg://photo?id=`, `tg://video?id=`, `tg://document?id=`, and `tg://audio?id=` links
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Vec<InputRichMessageMedia>>,
    /// Optional. Pass True if the rich message must be shown right-to-left
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_rtl: Option<bool>,
    /// Optional. Pass True to skip automatic detection of entities (e.g., URLs, email addresses, username mentions, hashtags, cashtags, bot commands, or phone numbers) in the text
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_entity_detection: Option<bool>,
}
impl InputRichMessage {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            blocks: None,
            html: None,
            markdown: None,
            media: None,
            is_rtl: None,
            skip_entity_detection: None,
        }
    }
    /// Set [`Self::blocks`].
    #[must_use]
    pub fn blocks(mut self, value: Vec<InputRichBlock>) -> Self {
        self.blocks = Some(value);
        self
    }
    /// Set [`Self::html`].
    #[must_use]
    pub fn html(mut self, value: impl Into<String>) -> Self {
        self.html = Some(value.into());
        self
    }
    /// Set [`Self::markdown`].
    #[must_use]
    pub fn markdown(mut self, value: impl Into<String>) -> Self {
        self.markdown = Some(value.into());
        self
    }
    /// Set [`Self::media`].
    #[must_use]
    pub fn media(mut self, value: Vec<InputRichMessageMedia>) -> Self {
        self.media = Some(value);
        self
    }
    /// Set [`Self::is_rtl`].
    #[must_use]
    pub fn is_rtl(mut self, value: bool) -> Self {
        self.is_rtl = Some(value);
        self
    }
    /// Set [`Self::skip_entity_detection`].
    #[must_use]
    pub fn skip_entity_detection(mut self, value: bool) -> Self {
        self.skip_entity_detection = Some(value);
        self
    }
}

/// Represents the content of a rich message to be sent as the result of an inline query.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputRichMessageContent {
    /// The message to be sent. Only previously uploaded files may be used in the message.
    pub rich_message: InputRichMessage,
}
impl InputRichMessageContent {
    /// Construct a value with only the required fields set.
    pub fn new(rich_message: InputRichMessage) -> Self {
        Self { rich_message }
    }
}

/// Describes a media element embedded in an outgoing rich message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRichMessageMedia {
    /// Unique identifier of the media used in a `tg://photo?id=`, `tg://video?id=`, `tg://document?id=`, or `tg://audio?id=` link. 1-64 characters, only A-Z, a-z, 0-9, _ and - are allowed.
    pub id: String,
    /// The media to be sent. Everything except the media itself and its properties is ignored.
    pub media: InputRichMessageMediaItem,
}
impl InputRichMessageMedia {
    /// Construct a value with only the required fields set.
    pub fn new(id: impl Into<String>, media: InputRichMessageMediaItem) -> Self {
        Self {
            id: id.into(),
            media,
        }
    }
}

/// Represents the content of a message with a shared widget to be sent as the result of an inline query. Currently, widgets can't be sent in response to inline queries in the production environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputSharedWidgetMessageContent {
    /// Unique identifier of the shared widget created by the bot
    pub widget_id: String,
    /// Optional. Data of the widget, which is specific to the message, 0-1024 bytes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_data: Option<String>,
    /// Optional. Widget caption, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the widget caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the widget
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
}
impl InputSharedWidgetMessageContent {
    /// Construct a value with only the required fields set.
    pub fn new(widget_id: impl Into<String>) -> Self {
        Self {
            widget_id: widget_id.into(),
            chat_data: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
        }
    }
    /// Set [`Self::chat_data`].
    #[must_use]
    pub fn chat_data(mut self, value: impl Into<String>) -> Self {
        self.chat_data = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
}

/// This object describes a sticker to be added to a sticker set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputSticker {
    /// The added sticker. Pass a file_id as a String to send a file that already exists on the Telegram servers, pass an HTTP URL as a String for Telegram to get a file from the Internet, or pass "attach://`<file_attach_name>`" to upload a new file using multipart/form-data under `<file_attach_name>` name. Animated and video stickers can't be uploaded via HTTP URL. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub sticker: String,
    /// Format of the added sticker, must be one of "static" for a .WEBP or .PNG image, "animated" for a .TGS animation, "video" for a .WEBM video
    pub format: String,
    /// List of 1-20 emoji associated with the sticker
    pub emoji_list: Vec<String>,
    /// Optional. Position where the mask should be placed on faces. For "mask" stickers only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask_position: Option<MaskPosition>,
    /// Optional. List of 0-20 search keywords for the sticker with total length of up to 64 characters. For "regular" and "custom_emoji" stickers only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keywords: Option<Vec<String>>,
}
impl InputSticker {
    /// Construct a value with only the required fields set.
    pub fn new(
        sticker: impl Into<String>,
        format: impl Into<String>,
        emoji_list: Vec<String>,
    ) -> Self {
        Self {
            sticker: sticker.into(),
            format: format.into(),
            emoji_list,
            mask_position: None,
            keywords: None,
        }
    }
    /// Set [`Self::mask_position`].
    #[must_use]
    pub fn mask_position(mut self, value: MaskPosition) -> Self {
        self.mask_position = Some(value);
        self
    }
    /// Set [`Self::keywords`].
    #[must_use]
    pub fn keywords(mut self, value: Vec<String>) -> Self {
        self.keywords = Some(value);
        self
    }
}

/// Describes a photo to post as a story.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputStoryContentPhoto {
    /// The photo to post as a story. The photo must be of the size 1080x1920 and must not exceed 10 MB. The photo can't be reused and can only be uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the photo was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub photo: String,
}
impl InputStoryContentPhoto {
    /// Construct a value with only the required fields set.
    pub fn new(photo: impl Into<String>) -> Self {
        Self {
            photo: photo.into(),
        }
    }
}

impl TaggedVariant for InputStoryContentPhoto {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "photo";
}

/// Describes a video to post as a story.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputStoryContentVideo {
    /// The video to post as a story. The video must be of the size 720x1280, streamable, encoded with H.265 codec, with key frames added each second in the MPEG4 format, and must not exceed 30 MB. The video can't be reused and can only be uploaded as a new file, so you can pass "attach://`<file_attach_name>`" if the video was uploaded using multipart/form-data under `<file_attach_name>`. More information on Sending Files: <https://core.telegram.org/bots/api#sending-files>
    pub video: String,
    /// Optional. Precise duration of the video in seconds; 0-60
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    /// Optional. Timestamp in seconds of the frame that will be used as the static cover for the story. Defaults to 0.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_frame_timestamp: Option<f64>,
    /// Optional. Pass True if the video has no sound
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_animation: Option<bool>,
}
impl InputStoryContentVideo {
    /// Construct a value with only the required fields set.
    pub fn new(video: impl Into<String>) -> Self {
        Self {
            video: video.into(),
            duration: None,
            cover_frame_timestamp: None,
            is_animation: None,
        }
    }
    /// Set [`Self::duration`].
    #[must_use]
    pub fn duration(mut self, value: f64) -> Self {
        self.duration = Some(value);
        self
    }
    /// Set [`Self::cover_frame_timestamp`].
    #[must_use]
    pub fn cover_frame_timestamp(mut self, value: f64) -> Self {
        self.cover_frame_timestamp = Some(value);
        self
    }
    /// Set [`Self::is_animation`].
    #[must_use]
    pub fn is_animation(mut self, value: bool) -> Self {
        self.is_animation = Some(value);
        self
    }
}

impl TaggedVariant for InputStoryContentVideo {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "video";
}

/// Represents the content of a text message to be sent as the result of an inline query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputTextMessageContent {
    /// Text of the message to be sent, 1-4096 characters
    pub message_text: String,
    /// Optional. Mode for parsing entities in the message text. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in message text, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entities: Option<Vec<MessageEntity>>,
    /// Optional. Link preview generation options for the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_preview_options: Option<LinkPreviewOptions>,
}
impl InputTextMessageContent {
    /// Construct a value with only the required fields set.
    pub fn new(message_text: impl Into<String>) -> Self {
        Self {
            message_text: message_text.into(),
            parse_mode: None,
            entities: None,
            link_preview_options: None,
        }
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::entities`].
    #[must_use]
    pub fn entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.entities = Some(value);
        self
    }
    /// Set [`Self::link_preview_options`].
    #[must_use]
    pub fn link_preview_options(mut self, value: LinkPreviewOptions) -> Self {
        self.link_preview_options = Some(value);
        self
    }
}

/// Represents the content of a venue message to be sent as the result of an inline query.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputVenueMessageContent {
    /// Latitude of the venue in degrees
    pub latitude: f64,
    /// Longitude of the venue in degrees
    pub longitude: f64,
    /// Name of the venue
    pub title: String,
    /// Address of the venue
    pub address: String,
    /// Optional. Foursquare identifier of the venue, if known
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foursquare_id: Option<String>,
    /// Optional. Foursquare type of the venue, if known. (For example, "arts_entertainment/default", "arts_entertainment/aquarium" or "food/icecream".)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foursquare_type: Option<String>,
    /// Optional. Google Places identifier of the venue
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_place_id: Option<String>,
    /// Optional. Google Places type of the venue. (See supported types.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_place_type: Option<String>,
}
impl InputVenueMessageContent {
    /// Construct a value with only the required fields set.
    pub fn new(
        latitude: f64,
        longitude: f64,
        title: impl Into<String>,
        address: impl Into<String>,
    ) -> Self {
        Self {
            latitude,
            longitude,
            title: title.into(),
            address: address.into(),
            foursquare_id: None,
            foursquare_type: None,
            google_place_id: None,
            google_place_type: None,
        }
    }
    /// Set [`Self::foursquare_id`].
    #[must_use]
    pub fn foursquare_id(mut self, value: impl Into<String>) -> Self {
        self.foursquare_id = Some(value.into());
        self
    }
    /// Set [`Self::foursquare_type`].
    #[must_use]
    pub fn foursquare_type(mut self, value: impl Into<String>) -> Self {
        self.foursquare_type = Some(value.into());
        self
    }
    /// Set [`Self::google_place_id`].
    #[must_use]
    pub fn google_place_id(mut self, value: impl Into<String>) -> Self {
        self.google_place_id = Some(value.into());
        self
    }
    /// Set [`Self::google_place_type`].
    #[must_use]
    pub fn google_place_type(mut self, value: impl Into<String>) -> Self {
        self.google_place_type = Some(value.into());
        self
    }
}

/// Represents the content of a message with an HTML widget to be sent as the result of an inline query. Currently, widgets can't be sent in response to inline queries in the production environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputWidgetMessageContent {
    /// HTML code of the widget, 1-32768 bytes. The code must not exceed 4096 bytes when compressed by zlib with the maximum compression level.
    pub html: String,
    /// Optional. Width of the widget in logical pixels; omit if the widget must occupy the whole width of the message bubble. The width is clamped by the app to the range from 200 to the maximum width of the message bubble.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// Optional. Height of the widget in logical pixels; omit if the height of the widget isn't fixed. The height is clamped by the app to the range 50-600.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    /// Optional. Public data of the widget, 0-1024 bytes, which will be available wherever the widget is shown. If the widget is shared, then all messages with it will have the same public data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_data: Option<String>,
    /// Optional. Data of the widget, which is specific to the message, 0-1024 bytes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_data: Option<String>,
    /// Optional. Widget caption, 0-1024 characters after entities parsing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. Mode for parsing entities in the widget caption. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Optional. List of special entities that appear in the caption, which can be specified instead of parse_mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. Pass True if the caption must be shown above the widget
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. Pass True to allow the widget to send queries to the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_queries: Option<bool>,
    /// Optional. Pass True to create a shared widget. Each message sent from the result creates a separate shared widget, whose identifier is received by the bot only in the field widget_id of queries from the widget. To send an existing shared widget in response to an inline query, use InputSharedWidgetMessageContent instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_shared: Option<bool>,
}
impl InputWidgetMessageContent {
    /// Construct a value with only the required fields set.
    pub fn new(html: impl Into<String>) -> Self {
        Self {
            html: html.into(),
            width: None,
            height: None,
            public_data: None,
            chat_data: None,
            caption: None,
            parse_mode: None,
            caption_entities: None,
            show_caption_above_media: None,
            allow_queries: None,
            is_shared: None,
        }
    }
    /// Set [`Self::width`].
    #[must_use]
    pub fn width(mut self, value: i64) -> Self {
        self.width = Some(value);
        self
    }
    /// Set [`Self::height`].
    #[must_use]
    pub fn height(mut self, value: i64) -> Self {
        self.height = Some(value);
        self
    }
    /// Set [`Self::public_data`].
    #[must_use]
    pub fn public_data(mut self, value: impl Into<String>) -> Self {
        self.public_data = Some(value.into());
        self
    }
    /// Set [`Self::chat_data`].
    #[must_use]
    pub fn chat_data(mut self, value: impl Into<String>) -> Self {
        self.chat_data = Some(value.into());
        self
    }
    /// Set [`Self::caption`].
    #[must_use]
    pub fn caption(mut self, value: impl Into<String>) -> Self {
        self.caption = Some(value.into());
        self
    }
    /// Set [`Self::parse_mode`].
    #[must_use]
    pub fn parse_mode(mut self, value: impl Into<String>) -> Self {
        self.parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::caption_entities`].
    #[must_use]
    pub fn caption_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.caption_entities = Some(value);
        self
    }
    /// Set [`Self::show_caption_above_media`].
    #[must_use]
    pub fn show_caption_above_media(mut self, value: bool) -> Self {
        self.show_caption_above_media = Some(value);
        self
    }
    /// Set [`Self::allow_queries`].
    #[must_use]
    pub fn allow_queries(mut self, value: bool) -> Self {
        self.allow_queries = Some(value);
        self
    }
    /// Set [`Self::is_shared`].
    #[must_use]
    pub fn is_shared(mut self, value: bool) -> Self {
        self.is_shared = Some(value);
        self
    }
}

/// This object contains basic information about an invoice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invoice {
    /// Product name
    pub title: String,
    /// Product description
    pub description: String,
    /// Unique bot deep-linking parameter that can be used to generate this invoice
    pub start_parameter: String,
    /// Three-letter ISO 4217 currency code, or "XTR" for payments in Telegram Stars
    pub currency: String,
    /// Total price in the smallest units of the currency (integer, not float/double). For example, for a price of US$ 1.45 pass amount = 145. See the exp parameter in currencies.json, it shows the number of digits past the decimal point for each currency (2 for the majority of currencies).
    pub total_amount: i64,
}

/// This object represents one button of the reply keyboard. At most one of the fields other than text, icon_custom_emoji_id, and style must be used to specify the type of the button. For simple text buttons, String can be used instead of this object to specify the button text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyboardButton {
    /// Text of the button. If none of the fields other than text, icon_custom_emoji_id, and style are used, it will be sent as a message when the button is pressed.
    pub text: String,
    /// Optional. Unique identifier of the custom emoji shown before the text of the button. Can only be used by bots that purchased additional usernames on Fragment or in the messages directly sent by the bot to private, group and supergroup chats if the owner of the bot has a Telegram Premium subscription.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_custom_emoji_id: Option<String>,
    /// Optional. Style of the button. Must be one of "danger" (red), "success" (green) or "primary" (blue). If omitted, then an app-specific style is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// Optional. If specified, pressing the button will open a list of suitable users. Identifiers of selected users will be sent to the bot in a "users_shared" service message. Available in private chats only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_users: Option<KeyboardButtonRequestUsers>,
    /// Optional. If specified, pressing the button will open a list of suitable chats. Tapping on a chat will send its identifier to the bot in a "chat_shared" service message. Available in private chats only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_chat: Option<Box<KeyboardButtonRequestChat>>,
    /// Optional. If specified, pressing the button will ask the user to create and share a bot that will be managed by the current bot. Available for bots that enabled management of other bots in the @BotFather Mini App or using the parameter can_manage_bots of the method setMySettings. Available in private chats only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_managed_bot: Option<KeyboardButtonRequestManagedBot>,
    /// Optional. If True, the user's phone number will be sent as a contact when the button is pressed. Available in private chats only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_contact: Option<bool>,
    /// Optional. If True, the user's current location will be sent when the button is pressed. Available in private chats only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_location: Option<bool>,
    /// Optional. If specified, the user will be asked to create a poll and send it to the bot when the button is pressed. Available in private chats only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_poll: Option<KeyboardButtonPollType>,
    /// Optional. If specified, the described Web App will be launched when the button is pressed. The Web App will be able to send a "web_app_data" service message. Available in private chats only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_app: Option<WebAppInfo>,
}
impl KeyboardButton {
    /// Construct a value with only the required fields set.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            icon_custom_emoji_id: None,
            style: None,
            request_users: None,
            request_chat: None,
            request_managed_bot: None,
            request_contact: None,
            request_location: None,
            request_poll: None,
            web_app: None,
        }
    }
    /// Set [`Self::icon_custom_emoji_id`].
    #[must_use]
    pub fn icon_custom_emoji_id(mut self, value: impl Into<String>) -> Self {
        self.icon_custom_emoji_id = Some(value.into());
        self
    }
    /// Set [`Self::style`].
    #[must_use]
    pub fn style(mut self, value: impl Into<String>) -> Self {
        self.style = Some(value.into());
        self
    }
    /// Set [`Self::request_users`].
    #[must_use]
    pub fn request_users(mut self, value: KeyboardButtonRequestUsers) -> Self {
        self.request_users = Some(value);
        self
    }
    /// Set [`Self::request_chat`].
    #[must_use]
    pub fn request_chat(mut self, value: impl Into<Box<KeyboardButtonRequestChat>>) -> Self {
        self.request_chat = Some(value.into());
        self
    }
    /// Set [`Self::request_managed_bot`].
    #[must_use]
    pub fn request_managed_bot(mut self, value: KeyboardButtonRequestManagedBot) -> Self {
        self.request_managed_bot = Some(value);
        self
    }
    /// Set [`Self::request_contact`].
    #[must_use]
    pub fn request_contact(mut self, value: bool) -> Self {
        self.request_contact = Some(value);
        self
    }
    /// Set [`Self::request_location`].
    #[must_use]
    pub fn request_location(mut self, value: bool) -> Self {
        self.request_location = Some(value);
        self
    }
    /// Set [`Self::request_poll`].
    #[must_use]
    pub fn request_poll(mut self, value: KeyboardButtonPollType) -> Self {
        self.request_poll = Some(value);
        self
    }
    /// Set [`Self::web_app`].
    #[must_use]
    pub fn web_app(mut self, value: WebAppInfo) -> Self {
        self.web_app = Some(value);
        self
    }
}

/// This object represents type of a poll, which is allowed to be created and sent when the corresponding button is pressed.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct KeyboardButtonPollType {
    /// Optional. If quiz is passed, the user will be allowed to create only polls in the quiz mode. If regular is passed, only regular polls will be allowed. Otherwise, the user will be allowed to create a poll of any type.
    #[serde(rename = "type")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}
impl KeyboardButtonPollType {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self { kind: None }
    }
    /// Set [`Self::kind`].
    #[must_use]
    pub fn kind(mut self, value: impl Into<String>) -> Self {
        self.kind = Some(value.into());
        self
    }
}

/// This object defines the criteria used to request a suitable chat. Information about the selected chat will be shared with the bot when the corresponding button is pressed. The bot will be granted requested rights in the chat if appropriate. More about requesting chats: <https://core.telegram.org/bots/features#chat-and-user-selection>.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyboardButtonRequestChat {
    /// Signed 32-bit identifier of the request, which will be received back in the ChatShared object. Must be unique within the message.
    pub request_id: i64,
    /// Pass True to request a channel chat, pass False to request a group or a supergroup chat
    pub chat_is_channel: bool,
    /// Optional. Pass True to request a forum supergroup, pass False to request a non-forum chat. If not specified, no additional restrictions are applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_is_forum: Option<bool>,
    /// Optional. Pass True to request a supergroup or a channel with a username, pass False to request a chat without a username. If not specified, no additional restrictions are applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_has_username: Option<bool>,
    /// Optional. Pass True to request a chat owned by the user. Otherwise, no additional restrictions are applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_is_created: Option<bool>,
    /// Optional. A JSON-serialized object listing the required administrator rights of the user in the chat. The rights must be a superset of bot_administrator_rights. If not specified, no additional restrictions are applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_administrator_rights: Option<Box<ChatAdministratorRights>>,
    /// Optional. A JSON-serialized object listing the required administrator rights of the bot in the chat. The rights must be a subset of user_administrator_rights. If not specified, no additional restrictions are applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_administrator_rights: Option<Box<ChatAdministratorRights>>,
    /// Optional. Pass True to request a chat with the bot as a member. Otherwise, no additional restrictions are applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_is_member: Option<bool>,
    /// Optional. Pass True to request the chat's title
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_title: Option<bool>,
    /// Optional. Pass True to request the chat's username
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_username: Option<bool>,
    /// Optional. Pass True to request the chat's photo
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_photo: Option<bool>,
}
impl KeyboardButtonRequestChat {
    /// Construct a value with only the required fields set.
    pub fn new(request_id: i64, chat_is_channel: bool) -> Self {
        Self {
            request_id,
            chat_is_channel,
            chat_is_forum: None,
            chat_has_username: None,
            chat_is_created: None,
            user_administrator_rights: None,
            bot_administrator_rights: None,
            bot_is_member: None,
            request_title: None,
            request_username: None,
            request_photo: None,
        }
    }
    /// Set [`Self::chat_is_forum`].
    #[must_use]
    pub fn chat_is_forum(mut self, value: bool) -> Self {
        self.chat_is_forum = Some(value);
        self
    }
    /// Set [`Self::chat_has_username`].
    #[must_use]
    pub fn chat_has_username(mut self, value: bool) -> Self {
        self.chat_has_username = Some(value);
        self
    }
    /// Set [`Self::chat_is_created`].
    #[must_use]
    pub fn chat_is_created(mut self, value: bool) -> Self {
        self.chat_is_created = Some(value);
        self
    }
    /// Set [`Self::user_administrator_rights`].
    #[must_use]
    pub fn user_administrator_rights(
        mut self,
        value: impl Into<Box<ChatAdministratorRights>>,
    ) -> Self {
        self.user_administrator_rights = Some(value.into());
        self
    }
    /// Set [`Self::bot_administrator_rights`].
    #[must_use]
    pub fn bot_administrator_rights(
        mut self,
        value: impl Into<Box<ChatAdministratorRights>>,
    ) -> Self {
        self.bot_administrator_rights = Some(value.into());
        self
    }
    /// Set [`Self::bot_is_member`].
    #[must_use]
    pub fn bot_is_member(mut self, value: bool) -> Self {
        self.bot_is_member = Some(value);
        self
    }
    /// Set [`Self::request_title`].
    #[must_use]
    pub fn request_title(mut self, value: bool) -> Self {
        self.request_title = Some(value);
        self
    }
    /// Set [`Self::request_username`].
    #[must_use]
    pub fn request_username(mut self, value: bool) -> Self {
        self.request_username = Some(value);
        self
    }
    /// Set [`Self::request_photo`].
    #[must_use]
    pub fn request_photo(mut self, value: bool) -> Self {
        self.request_photo = Some(value);
        self
    }
}

/// This object defines the parameters for the creation of a managed bot. Information about the created bot will be shared with the bot using the update managed_bot and a Message with the field managed_bot_created.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyboardButtonRequestManagedBot {
    /// Signed 32-bit identifier of the request. Must be unique within the message.
    pub request_id: i64,
    /// Optional. Suggested name for the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_name: Option<String>,
    /// Optional. Suggested username for the bot. The username must end with "bot". If the user creating the bot has a Telegram Premium subscription, then the username can also end with "agent", "ai", "app", "game", or "gay"; in this case, the username will be assigned to the bot as a secondary username, and a regular username ending with "bot" will be assigned to the bot automatically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_username: Option<String>,
}
impl KeyboardButtonRequestManagedBot {
    /// Construct a value with only the required fields set.
    pub fn new(request_id: i64) -> Self {
        Self {
            request_id,
            suggested_name: None,
            suggested_username: None,
        }
    }
    /// Set [`Self::suggested_name`].
    #[must_use]
    pub fn suggested_name(mut self, value: impl Into<String>) -> Self {
        self.suggested_name = Some(value.into());
        self
    }
    /// Set [`Self::suggested_username`].
    #[must_use]
    pub fn suggested_username(mut self, value: impl Into<String>) -> Self {
        self.suggested_username = Some(value.into());
        self
    }
}

/// This object defines the criteria used to request suitable users. Information about the selected users will be shared with the bot when the corresponding button is pressed. More about requesting users: <https://core.telegram.org/bots/features#chat-and-user-selection>
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyboardButtonRequestUsers {
    /// Signed 32-bit identifier of the request that will be received back in the UsersShared object. Must be unique within the message.
    pub request_id: i64,
    /// Optional. Pass True to request bots, pass False to request regular users. If not specified, no additional restrictions are applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_is_bot: Option<bool>,
    /// Optional. Pass True to request premium users, pass False to request non-premium users. If not specified, no additional restrictions are applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_is_premium: Option<bool>,
    /// Optional. The maximum number of users to be selected; 1-10. Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_quantity: Option<i64>,
    /// Optional. Pass True to request the users' first and last names
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_name: Option<bool>,
    /// Optional. Pass True to request the users' usernames
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_username: Option<bool>,
    /// Optional. Pass True to request the users' photos
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_photo: Option<bool>,
}
impl KeyboardButtonRequestUsers {
    /// Construct a value with only the required fields set.
    pub fn new(request_id: i64) -> Self {
        Self {
            request_id,
            user_is_bot: None,
            user_is_premium: None,
            max_quantity: None,
            request_name: None,
            request_username: None,
            request_photo: None,
        }
    }
    /// Set [`Self::user_is_bot`].
    #[must_use]
    pub fn user_is_bot(mut self, value: bool) -> Self {
        self.user_is_bot = Some(value);
        self
    }
    /// Set [`Self::user_is_premium`].
    #[must_use]
    pub fn user_is_premium(mut self, value: bool) -> Self {
        self.user_is_premium = Some(value);
        self
    }
    /// Set [`Self::max_quantity`].
    #[must_use]
    pub fn max_quantity(mut self, value: i64) -> Self {
        self.max_quantity = Some(value);
        self
    }
    /// Set [`Self::request_name`].
    #[must_use]
    pub fn request_name(mut self, value: bool) -> Self {
        self.request_name = Some(value);
        self
    }
    /// Set [`Self::request_username`].
    #[must_use]
    pub fn request_username(mut self, value: bool) -> Self {
        self.request_username = Some(value);
        self
    }
    /// Set [`Self::request_photo`].
    #[must_use]
    pub fn request_photo(mut self, value: bool) -> Self {
        self.request_photo = Some(value);
        self
    }
}

/// This object represents a portion of the price for goods or services.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabeledPrice {
    /// Portion label
    pub label: String,
    /// Price of the product in the smallest units of the currency (integer, not float/double). For example, for a price of US$ 1.45 pass amount = 145. See the exp parameter in currencies.json, it shows the number of digits past the decimal point for each currency (2 for the majority of currencies).
    pub amount: i64,
}
impl LabeledPrice {
    /// Construct a value with only the required fields set.
    pub fn new(label: impl Into<String>, amount: i64) -> Self {
        Self {
            label: label.into(),
            amount,
        }
    }
}

/// Represents an HTTP link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// URL of the link
    pub url: String,
}

/// Describes the options used for link preview generation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LinkPreviewOptions {
    /// Optional. True, if the link preview is disabled
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_disabled: Option<bool>,
    /// Optional. URL to use for the link preview. If empty, then the first URL found in the message text will be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Optional. True, if the media in the link preview is supposed to be shrunk; ignored if the URL isn't explicitly specified or media size change isn't supported for the preview
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefer_small_media: Option<bool>,
    /// Optional. True, if the media in the link preview is supposed to be enlarged; ignored if the URL isn't explicitly specified or media size change isn't supported for the preview
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefer_large_media: Option<bool>,
    /// Optional. True, if the link preview must be shown above the message text; otherwise, the link preview will be shown below the message text
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_above_text: Option<bool>,
}
impl LinkPreviewOptions {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            is_disabled: None,
            url: None,
            prefer_small_media: None,
            prefer_large_media: None,
            show_above_text: None,
        }
    }
    /// Set [`Self::is_disabled`].
    #[must_use]
    pub fn is_disabled(mut self, value: bool) -> Self {
        self.is_disabled = Some(value);
        self
    }
    /// Set [`Self::url`].
    #[must_use]
    pub fn url(mut self, value: impl Into<String>) -> Self {
        self.url = Some(value.into());
        self
    }
    /// Set [`Self::prefer_small_media`].
    #[must_use]
    pub fn prefer_small_media(mut self, value: bool) -> Self {
        self.prefer_small_media = Some(value);
        self
    }
    /// Set [`Self::prefer_large_media`].
    #[must_use]
    pub fn prefer_large_media(mut self, value: bool) -> Self {
        self.prefer_large_media = Some(value);
        self
    }
    /// Set [`Self::show_above_text`].
    #[must_use]
    pub fn show_above_text(mut self, value: bool) -> Self {
        self.show_above_text = Some(value);
        self
    }
}

/// This object represents a live photo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LivePhoto {
    /// Optional. Available sizes of the corresponding static photo
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<Vec<PhotoSize>>,
    /// Identifier for the video file which can be used to download or reuse the file
    pub file_id: String,
    /// Unique identifier for the video file which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub file_unique_id: String,
    /// Video width as defined by the sender
    pub width: i64,
    /// Video height as defined by the sender
    pub height: i64,
    /// Duration of the video in seconds as defined by the sender
    pub duration: i64,
    /// Optional. MIME type of the file as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Optional. File size in bytes. It can be bigger than 2^31 and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
}

/// This object represents a point on the map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Location {
    /// Latitude as defined by the sender
    pub latitude: f64,
    /// Longitude as defined by the sender
    pub longitude: f64,
    /// Optional. The radius of uncertainty for the location, measured in meters; 0-1500
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizontal_accuracy: Option<f64>,
    /// Optional. Time relative to the message sending date, during which the location can be updated; in seconds. For active live locations only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_period: Option<i64>,
    /// Optional. The direction in which user is moving, in degrees; 1-360. For active live locations only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<i64>,
    /// Optional. The maximum distance for proximity alerts about approaching another chat member, in meters. For sent live locations only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proximity_alert_radius: Option<i64>,
}
impl Location {
    /// Construct a value with only the required fields set.
    pub fn new(latitude: f64, longitude: f64) -> Self {
        Self {
            latitude,
            longitude,
            horizontal_accuracy: None,
            live_period: None,
            heading: None,
            proximity_alert_radius: None,
        }
    }
    /// Set [`Self::horizontal_accuracy`].
    #[must_use]
    pub fn horizontal_accuracy(mut self, value: f64) -> Self {
        self.horizontal_accuracy = Some(value);
        self
    }
    /// Set [`Self::live_period`].
    #[must_use]
    pub fn live_period(mut self, value: i64) -> Self {
        self.live_period = Some(value);
        self
    }
    /// Set [`Self::heading`].
    #[must_use]
    pub fn heading(mut self, value: i64) -> Self {
        self.heading = Some(value);
        self
    }
    /// Set [`Self::proximity_alert_radius`].
    #[must_use]
    pub fn proximity_alert_radius(mut self, value: i64) -> Self {
        self.proximity_alert_radius = Some(value);
        self
    }
}

/// Describes the physical address of a location.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocationAddress {
    /// The two-letter ISO 3166-1 alpha-2 country code of the country where the location is located
    pub country_code: String,
    /// Optional. State of the location
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// Optional. City of the location
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    /// Optional. Street address of the location
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub street: Option<String>,
}
impl LocationAddress {
    /// Construct a value with only the required fields set.
    pub fn new(country_code: impl Into<String>) -> Self {
        Self {
            country_code: country_code.into(),
            state: None,
            city: None,
            street: None,
        }
    }
    /// Set [`Self::state`].
    #[must_use]
    pub fn state(mut self, value: impl Into<String>) -> Self {
        self.state = Some(value.into());
        self
    }
    /// Set [`Self::city`].
    #[must_use]
    pub fn city(mut self, value: impl Into<String>) -> Self {
        self.city = Some(value.into());
        self
    }
    /// Set [`Self::street`].
    #[must_use]
    pub fn street(mut self, value: impl Into<String>) -> Self {
        self.street = Some(value.into());
        self
    }
}

/// This object represents a parameter of the inline keyboard button used to automatically authorize a user. It serves as a great replacement for the Telegram Login Widget when the user is coming from Telegram. All the user needs to do is tap/click a button and confirm that they want to log in:
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginUrl {
    /// An HTTPS URL to be opened with user authorization data added to the query string when the button is pressed. If the user refuses to provide authorization data, the original URL without information about the user will be opened. The data added is the same as described in Receiving authorization data. NOTE: You must always check the hash of the received data to verify the authentication and the integrity of the data as described in Checking authorization.
    pub url: String,
    /// Optional. New text of the button in forwarded messages
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_text: Option<String>,
    /// Optional. Username of a bot, which will be used for user authorization; not supported in RichMessageButton. See Setting up a bot for more details. If not specified, the current bot's username will be assumed. The url's domain must be the same as the domain linked with the bot. See Linking your domain to the bot for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_username: Option<String>,
    /// Optional. Pass True to request the permission for your bot to send messages to the user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_write_access: Option<bool>,
}
impl LoginUrl {
    /// Construct a value with only the required fields set.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            forward_text: None,
            bot_username: None,
            request_write_access: None,
        }
    }
    /// Set [`Self::forward_text`].
    #[must_use]
    pub fn forward_text(mut self, value: impl Into<String>) -> Self {
        self.forward_text = Some(value.into());
        self
    }
    /// Set [`Self::bot_username`].
    #[must_use]
    pub fn bot_username(mut self, value: impl Into<String>) -> Self {
        self.bot_username = Some(value.into());
        self
    }
    /// Set [`Self::request_write_access`].
    #[must_use]
    pub fn request_write_access(mut self, value: bool) -> Self {
        self.request_write_access = Some(value);
        self
    }
}

/// This object contains information about the bot that was created to be managed by the current bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedBotCreated {
    /// Information about the bot. The bot's token can be fetched using the method getManagedBotToken.
    pub bot: User,
}

/// This object contains information about the creation, token update, or owner update of a bot that is managed by the current bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedBotUpdated {
    /// User that created the bot
    pub user: User,
    /// Information about the bot. Token of the bot can be fetched using the method getManagedBotToken.
    pub bot: User,
}

/// This object describes the position on faces where a mask should be placed by default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaskPosition {
    /// The part of the face relative to which the mask should be placed. One of "forehead", "eyes", "mouth", or "chin".
    pub point: String,
    /// Shift by X-axis measured in widths of the mask scaled to the face size, from left to right. For example, choosing -1.0 will place mask just to the left of the default mask position.
    pub x_shift: f64,
    /// Shift by Y-axis measured in heights of the mask scaled to the face size, from top to bottom. For example, 1.0 will place the mask just below the default mask position.
    pub y_shift: f64,
    /// Mask scaling coefficient. For example, 2.0 means double size.
    pub scale: f64,
}
impl MaskPosition {
    /// Construct a value with only the required fields set.
    pub fn new(point: impl Into<String>, x_shift: f64, y_shift: f64, scale: f64) -> Self {
        Self {
            point: point.into(),
            x_shift,
            y_shift,
            scale,
        }
    }
}

/// Represents a menu button, which opens the bot's list of commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MenuButtonCommands {}
impl MenuButtonCommands {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl TaggedVariant for MenuButtonCommands {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "commands";
}

/// Describes that no specific value for the menu button was set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MenuButtonDefault {}
impl MenuButtonDefault {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl TaggedVariant for MenuButtonDefault {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "default";
}

/// Represents a menu button, which launches a Web App.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuButtonWebApp {
    /// Text on the button
    pub text: String,
    /// Description of the Web App that will be launched when the user presses the button. The Web App will be able to send an arbitrary message on behalf of the user using the method answerWebAppQuery. Alternatively, a t.me link to a Web App of the bot can be specified in the object instead of the Web App's URL, in which case the Web App will be opened as if the user pressed the link.
    pub web_app: WebAppInfo,
}
impl MenuButtonWebApp {
    /// Construct a value with only the required fields set.
    pub fn new(text: impl Into<String>, web_app: WebAppInfo) -> Self {
        Self {
            text: text.into(),
            web_app,
        }
    }
}

impl TaggedVariant for MenuButtonWebApp {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "web_app";
}

/// This object represents a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Unique message identifier inside this chat; 0 for ephemeral messages. In specific instances (e.g., a message containing a video sent to a big chat), the server might automatically schedule a message instead of sending it immediately. In such cases, this field will be 0 and the relevant message will be unusable until it is actually sent.
    pub message_id: i64,
    /// Optional. Unique identifier of a message thread or forum topic to which the message belongs; for supergroups and private chats only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Optional. Information about the direct messages chat topic that contains the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_messages_topic: Option<Box<DirectMessagesTopic>>,
    /// Optional. Sender of the message; may be empty for messages sent to channels. For backward compatibility, if the message was sent on behalf of a chat, the field contains a fake sender user in non-channel chats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Box<User>>,
    /// Optional. Sender of the message when sent on behalf of a chat. For example, the supergroup itself for messages sent by its anonymous administrators or a linked channel for messages automatically forwarded to the channel's discussion group. For backward compatibility, if the message was sent on behalf of a chat, the field from contains a fake sender user in non-channel chats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_chat: Option<Box<Chat>>,
    /// Optional. If the sender of the message boosted the chat, the number of boosts added by the user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_boost_count: Option<i64>,
    /// Optional. The bot that actually sent the message on behalf of the business account. Available only for outgoing messages sent on behalf of the connected business account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_business_bot: Option<Box<User>>,
    /// Optional. Tag or custom title of the sender of the message; for supergroups only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_tag: Option<String>,
    /// Optional. For ephemeral messages, the user who received the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_user: Option<Box<User>>,
    /// Optional. For ephemeral messages, identifier of the ephemeral message inside this chat. The identifier may be reused for another ephemeral message after the message is deleted or expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_id: Option<i64>,
    /// Date the message was sent in Unix time. It is always a positive number, representing a valid date.
    pub date: i64,
    /// Optional. The unique identifier for the guest query. Use this identifier with the method answerGuestQuery to send a response message. If non-empty, the message belongs to the chat where the guest bot was summoned, which may not coincide with other existing bot chats sharing the same identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest_query_id: Option<String>,
    /// Optional. Unique identifier of the business connection from which the message was received. If non-empty, the message belongs to a chat of the corresponding business account that is independent from any potential bot chat which might share the same identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_connection_id: Option<String>,
    /// Chat the message belongs to
    pub chat: Chat,
    /// Optional. Information about the original message for forwarded messages
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_origin: Option<Box<MessageOrigin>>,
    /// Optional. True, if the message is sent to a topic in a forum supergroup or a private chat with the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_topic_message: Option<bool>,
    /// Optional. True, if the message is a channel post that was automatically forwarded to the connected discussion group
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_automatic_forward: Option<bool>,
    /// Optional. For replies in the same chat and message thread, the original message. Note that the Message object in this field will not contain further reply_to_message fields even if it itself is a reply. If the message is a reply to an ephemeral message, then this field may be omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_message: Option<Box<Message>>,
    /// Optional. Information about the message that is being replied to, which may come from another chat or forum topic
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_reply: Option<Box<ExternalReplyInfo>>,
    /// Optional. For replies that quote part of the original message, the quoted part of the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<Box<TextQuote>>,
    /// Optional. For replies to a story, the original story
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_story: Option<Box<Story>>,
    /// Optional. Identifier of the specific checklist task that is being replied to
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_checklist_task_id: Option<i64>,
    /// Optional. Persistent identifier of the specific poll option that is being replied to
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_poll_option_id: Option<String>,
    /// Optional. Bot through which the message was sent
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_bot: Option<Box<User>>,
    /// Optional. For a message sent by a guest bot, this is the user whose original message triggered the bot's response
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest_bot_caller_user: Option<Box<User>>,
    /// Optional. For a message sent by a guest bot, this is the chat whose original message triggered the bot's response
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest_bot_caller_chat: Option<Box<Chat>>,
    /// Optional. Date the message was last edited in Unix time
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_date: Option<i64>,
    /// Optional. True, if the message can't be forwarded
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_protected_content: Option<bool>,
    /// Optional. True, if the message was sent by an implicit action, for example, as an away or a greeting business message, or as a scheduled message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_from_offline: Option<bool>,
    /// Optional. True, if the message is a paid post. Note that such posts must not be deleted for 24 hours to receive the payment and can't be edited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_paid_post: Option<bool>,
    /// Optional. The unique identifier inside this chat of a media message group this message belongs to
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_group_id: Option<String>,
    /// Optional. Signature of the post author for messages in channels, or the custom title of an anonymous group administrator
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_signature: Option<String>,
    /// Optional. The number of Telegram Stars that were paid by the sender of the message to send it
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_star_count: Option<i64>,
    /// Optional. For text messages, the actual UTF-8 text of the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Optional. For text messages, special entities like usernames, URLs, bot commands, etc. that appear in the text
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entities: Option<Vec<MessageEntity>>,
    /// Optional. Options used for link preview generation for the message, if it is a text message and link preview options were changed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_preview_options: Option<Box<LinkPreviewOptions>>,
    /// Optional. Information about suggested post parameters if the message is a suggested post in a channel direct messages chat. If the message is an approved or declined suggested post, then it can't be edited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_post_info: Option<Box<SuggestedPostInfo>>,
    /// Optional. Unique identifier of the message effect added to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_id: Option<String>,
    /// Optional. Message is a rich formatted message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rich_message: Option<Box<RichMessage>>,
    /// Optional. Message is an animation, information about the animation. For backward compatibility, when this field is set, the document field will also be set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<Box<Animation>>,
    /// Optional. Message is an audio file, information about the file
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<Box<Audio>>,
    /// Optional. Message is a general file, information about the file
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<Box<Document>>,
    /// Optional. Message is a live photo, information about the live photo. For backward compatibility, when this field is set, the photo field will also be set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_photo: Option<Box<LivePhoto>>,
    /// Optional. Message contains paid media; information about the paid media
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_media: Option<Box<PaidMediaInfo>>,
    /// Optional. Message is a photo, available sizes of the photo
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<Vec<PhotoSize>>,
    /// Optional. Message is a sticker, information about the sticker
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker: Option<Box<Sticker>>,
    /// Optional. Message is a forwarded story
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<Box<Story>>,
    /// Optional. Message is a video, information about the video
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<Box<Video>>,
    /// Optional. Message is a video note, information about the video message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_note: Option<Box<VideoNote>>,
    /// Optional. Message is a voice message, information about the file
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<Box<Voice>>,
    /// Optional. Message is an HTML widget, information about the widget
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget: Option<Box<Widget>>,
    /// Optional. Caption for the animation, audio, document, live photo, paid media, photo, video, voice, or widget
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Optional. For messages with a caption, special entities like usernames, URLs, bot commands, etc. that appear in the caption
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_entities: Option<Vec<MessageEntity>>,
    /// Optional. True, if the caption must be shown above the message media or the widget
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_caption_above_media: Option<bool>,
    /// Optional. True, if the message media is covered by a spoiler animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_media_spoiler: Option<bool>,
    /// Optional. Message is a checklist
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist: Option<Box<Checklist>>,
    /// Optional. Message is a shared contact, information about the contact
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact: Option<Box<Contact>>,
    /// Optional. Message is a dice with random value
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dice: Option<Box<Dice>>,
    /// Optional. Message is a game, information about the game. More about games: <https://core.telegram.org/bots/api#games>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<Box<Game>>,
    /// Optional. Message is a native poll, information about the poll
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<Box<Poll>>,
    /// Optional. Message is a venue, information about the venue. For backward compatibility, when this field is set, the location field will also be set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue: Option<Box<Venue>>,
    /// Optional. Message is a shared location, information about the location
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Box<Location>>,
    /// Optional. New members that were added to the group or supergroup and information about them (the bot itself may be one of these members)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_chat_members: Option<Vec<User>>,
    /// Optional. A member was removed from the group, information about them (this member may be the bot itself)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_chat_member: Option<Box<User>>,
    /// Optional. Service message: chat owner has left
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_owner_left: Option<Box<ChatOwnerLeft>>,
    /// Optional. Service message: chat owner has changed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_owner_changed: Option<Box<ChatOwnerChanged>>,
    /// Optional. A chat title was changed to this value
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_chat_title: Option<String>,
    /// Optional. A chat photo was change to this value
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_chat_photo: Option<Vec<PhotoSize>>,
    /// Optional. Service message: the chat photo was deleted
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_chat_photo: Option<bool>,
    /// Optional. Service message: the group has been created
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_chat_created: Option<bool>,
    /// Optional. Service message: the supergroup has been created. This field can't be received in a message coming through updates, because bot can't be a member of a supergroup when it is created. It can only be found in reply_to_message if someone replies to a very first message in a directly created supergroup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supergroup_chat_created: Option<bool>,
    /// Optional. Service message: the channel has been created. This field can't be received in a message coming through updates, because bot can't be a member of a channel when it is created. It can only be found in reply_to_message if someone replies to a very first message in a channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_chat_created: Option<bool>,
    /// Optional. Service message: auto-delete timer settings changed in the chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_auto_delete_timer_changed: Option<Box<MessageAutoDeleteTimerChanged>>,
    /// Optional. The group has been migrated to a supergroup with the specified identifier. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrate_to_chat_id: Option<i64>,
    /// Optional. The supergroup has been migrated from a group with the specified identifier. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrate_from_chat_id: Option<i64>,
    /// Optional. Specified message was pinned. Note that the Message object in this field will not contain further reply_to_message fields even if it itself is a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_message: Option<Box<MaybeInaccessibleMessage>>,
    /// Optional. Message is an invoice for a payment, information about the invoice. More about payments: <https://core.telegram.org/bots/api#payments>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invoice: Option<Box<Invoice>>,
    /// Optional. Message is a service message about a successful payment, information about the payment. More about payments: <https://core.telegram.org/bots/api#payments>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub successful_payment: Option<Box<SuccessfulPayment>>,
    /// Optional. Message is a service message about a refunded payment, information about the payment. More about payments: <https://core.telegram.org/bots/api#payments>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refunded_payment: Option<Box<RefundedPayment>>,
    /// Optional. Service message: users were shared with the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub users_shared: Option<Box<UsersShared>>,
    /// Optional. Service message: a chat was shared with the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_shared: Option<Box<ChatShared>>,
    /// Optional. Service message: a regular gift was sent or received
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gift: Option<Box<GiftInfo>>,
    /// Optional. Service message: a unique gift was sent or received
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_gift: Option<Box<UniqueGiftInfo>>,
    /// Optional. Service message: upgrade of a gift was purchased after the gift was sent
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gift_upgrade_sent: Option<Box<GiftInfo>>,
    /// Optional. The domain name of the website on which the user has logged in. More about Telegram Login: <https://core.telegram.org/widgets/login>
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected_website: Option<String>,
    /// Optional. Service message: the user allowed the bot to write messages after adding it to the attachment or side menu, launching a Web App from a link, or accepting an explicit request from a Web App sent by the method requestWriteAccess, or the user was invited to the private chat with the bot by the owner of the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_access_allowed: Option<Box<WriteAccessAllowed>>,
    /// Optional. Telegram Passport data
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passport_data: Option<Box<PassportData>>,
    /// Optional. Service message: a user in the chat triggered another user's proximity alert while sharing Live Location
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proximity_alert_triggered: Option<Box<ProximityAlertTriggered>>,
    /// Optional. Service message: user boosted the chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boost_added: Option<Box<ChatBoostAdded>>,
    /// Optional. Service message: chat background set
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_background_set: Option<Box<ChatBackground>>,
    /// Optional. Service message: some tasks in a checklist were marked as done or not done
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist_tasks_done: Option<Box<ChecklistTasksDone>>,
    /// Optional. Service message: tasks were added to a checklist
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist_tasks_added: Option<Box<ChecklistTasksAdded>>,
    /// Optional. Service message: chat or bot added to a Community
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub community_chat_added: Option<Box<CommunityChatAdded>>,
    /// Optional. Service message: chat was joined by a user from a Community
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub community_chat_joined: Option<Box<CommunityChatJoined>>,
    /// Optional. Service message: chat or bot removed from a Community
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub community_chat_removed: Option<CommunityChatRemoved>,
    /// Optional. Service message: the price for paid messages in the corresponding direct messages chat of a channel has changed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_message_price_changed: Option<Box<DirectMessagePriceChanged>>,
    /// Optional. Service message: forum topic created
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forum_topic_created: Option<Box<ForumTopicCreated>>,
    /// Optional. Service message: forum topic edited
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forum_topic_edited: Option<Box<ForumTopicEdited>>,
    /// Optional. Service message: forum topic closed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forum_topic_closed: Option<ForumTopicClosed>,
    /// Optional. Service message: forum topic reopened
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forum_topic_reopened: Option<ForumTopicReopened>,
    /// Optional. Service message: the 'General' forum topic hidden
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub general_forum_topic_hidden: Option<GeneralForumTopicHidden>,
    /// Optional. Service message: the 'General' forum topic unhidden
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub general_forum_topic_unhidden: Option<GeneralForumTopicUnhidden>,
    /// Optional. Service message: a scheduled giveaway was created
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub giveaway_created: Option<Box<GiveawayCreated>>,
    /// Optional. The message is a scheduled giveaway message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub giveaway: Option<Box<Giveaway>>,
    /// Optional. A giveaway with public winners was completed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub giveaway_winners: Option<Box<GiveawayWinners>>,
    /// Optional. Service message: a giveaway without public winners was completed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub giveaway_completed: Option<Box<GiveawayCompleted>>,
    /// Optional. Service message: user created a bot that will be managed by the current bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_bot_created: Option<Box<ManagedBotCreated>>,
    /// Optional. Service message: the price for paid messages has changed in the chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_message_price_changed: Option<Box<PaidMessagePriceChanged>>,
    /// Optional. Service message: the sender of the message used a link of the other user, which allows sending messages to the user without paying Telegram Stars
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_messages_waived: Option<PaidMessagesWaived>,
    /// Optional. Service message: answer option was added to a poll
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_option_added: Option<Box<PollOptionAdded>>,
    /// Optional. Service message: answer option was deleted from a poll
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_option_deleted: Option<Box<PollOptionDeleted>>,
    /// Optional. Service message: a suggested post was approved
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_post_approved: Option<Box<SuggestedPostApproved>>,
    /// Optional. Service message: approval of a suggested post has failed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_post_approval_failed: Option<Box<SuggestedPostApprovalFailed>>,
    /// Optional. Service message: a suggested post was declined
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_post_declined: Option<Box<SuggestedPostDeclined>>,
    /// Optional. Service message: payment for a suggested post was received
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_post_paid: Option<Box<SuggestedPostPaid>>,
    /// Optional. Service message: payment for a suggested post was refunded
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_post_refunded: Option<Box<SuggestedPostRefunded>>,
    /// Optional. Service message: a transfer with a TON wallet
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ton_wallet_transfer: Option<Box<TonWalletTransfer>>,
    /// Optional. Service message: video chat scheduled
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_chat_scheduled: Option<Box<VideoChatScheduled>>,
    /// Optional. Service message: video chat started
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_chat_started: Option<VideoChatStarted>,
    /// Optional. Service message: video chat ended
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_chat_ended: Option<Box<VideoChatEnded>>,
    /// Optional. Service message: new participants invited to a video chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_chat_participants_invited: Option<Box<VideoChatParticipantsInvited>>,
    /// Optional. Service message: data sent by a Web App
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_app_data: Option<Box<WebAppData>>,
    /// Optional. Inline keyboard attached to the message. login_url buttons are represented as ordinary url buttons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_markup: Option<Box<InlineKeyboardMarkup>>,
}

/// This object represents a service message about a change in auto-delete timer settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAutoDeleteTimerChanged {
    /// New auto-delete time for messages in the chat; in seconds
    pub message_auto_delete_time: i64,
}

/// This object represents one special entity in a text message. For example, hashtags, usernames, URLs, etc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageEntity {
    /// Type of the entity. Currently, can be "mention" (@username), "hashtag" (#hashtag or #hashtag@chatusername), "cashtag" ($USD or $USD@chatusername), "bot_command" (/start@jobs_bot), "url" (<https://telegram.org>), "email" (do-not-reply@telegram.org), "phone_number" (+1-212-555-0123), "bank_card_number" (bank card number), "ton_address" (address in the TON blockchain), "bold" (bold text), "italic" (italic text), "underline" (underlined text), "strikethrough" (strikethrough text), "spoiler" (spoiler message), "blockquote" (block quotation), "expandable_blockquote" (collapsed-by-default block quotation), "code" (monowidth string), "pre" (monowidth block), "text_link" (for clickable text URLs), "text_mention" (for users without usernames), "custom_emoji" (for inline custom emoji stickers), or "date_time" (for formatted date and time).
    #[serde(rename = "type")]
    pub kind: String,
    /// Offset in UTF-16 code units to the start of the entity
    pub offset: i64,
    /// Length of the entity in UTF-16 code units
    pub length: i64,
    /// Optional. For "text_link" only, URL that will be opened after user taps on the text
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Optional. For "text_mention" only, the mentioned user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<Box<User>>,
    /// Optional. For "pre" only, the programming language of the entity text
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Optional. For "custom_emoji" only, unique identifier of the custom emoji. Use getCustomEmojiStickers to get full information about the sticker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_emoji_id: Option<String>,
    /// Optional. For "date_time" only, the Unix time associated with the entity
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unix_time: Option<i64>,
    /// Optional. For "date_time" only, the string that defines the formatting of the date and time. See date-time entity formatting for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_time_format: Option<String>,
}
impl MessageEntity {
    /// Construct a value with only the required fields set.
    pub fn new(kind: impl Into<String>, offset: i64, length: i64) -> Self {
        Self {
            kind: kind.into(),
            offset,
            length,
            url: None,
            user: None,
            language: None,
            custom_emoji_id: None,
            unix_time: None,
            date_time_format: None,
        }
    }
    /// Set [`Self::url`].
    #[must_use]
    pub fn url(mut self, value: impl Into<String>) -> Self {
        self.url = Some(value.into());
        self
    }
    /// Set [`Self::user`].
    #[must_use]
    pub fn user(mut self, value: impl Into<Box<User>>) -> Self {
        self.user = Some(value.into());
        self
    }
    /// Set [`Self::language`].
    #[must_use]
    pub fn language(mut self, value: impl Into<String>) -> Self {
        self.language = Some(value.into());
        self
    }
    /// Set [`Self::custom_emoji_id`].
    #[must_use]
    pub fn custom_emoji_id(mut self, value: impl Into<String>) -> Self {
        self.custom_emoji_id = Some(value.into());
        self
    }
    /// Set [`Self::unix_time`].
    #[must_use]
    pub fn unix_time(mut self, value: i64) -> Self {
        self.unix_time = Some(value);
        self
    }
    /// Set [`Self::date_time_format`].
    #[must_use]
    pub fn date_time_format(mut self, value: impl Into<String>) -> Self {
        self.date_time_format = Some(value.into());
        self
    }
}

/// This object describes an update about a user stopping message generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageGenerationStopped {
    /// Chat in which the message is generated
    pub chat: Chat,
    /// Optional. Unique identifier of the message thread in which the message is generated
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    /// Unique identifier of the message draft which was stopped
    pub draft_id: i64,
}

/// This object represents a unique message identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageId {
    /// Unique message identifier. In specific instances (e.g., message containing a video sent to a big chat), the server might automatically schedule a message instead of sending it immediately. In such cases, this field will be 0 and the relevant message will be unusable until it is actually sent.
    pub message_id: i64,
}

/// The message was originally sent to a channel chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageOriginChannel {
    /// Date the message was sent originally in Unix time
    pub date: i64,
    /// Channel chat to which the message was originally sent
    pub chat: Chat,
    /// Unique message identifier inside the chat
    pub message_id: i64,
    /// Optional. Signature of the original post author
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_signature: Option<String>,
}

impl TaggedVariant for MessageOriginChannel {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "channel";
}

/// The message was originally sent on behalf of a chat to a group chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageOriginChat {
    /// Date the message was sent originally in Unix time
    pub date: i64,
    /// Chat that sent the message originally
    pub sender_chat: Chat,
    /// Optional. For messages originally sent by an anonymous chat administrator, original message author signature
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_signature: Option<String>,
}

impl TaggedVariant for MessageOriginChat {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "chat";
}

/// The message was originally sent by an unknown user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageOriginHiddenUser {
    /// Date the message was sent originally in Unix time
    pub date: i64,
    /// Name of the user that sent the message originally
    pub sender_user_name: String,
}

impl TaggedVariant for MessageOriginHiddenUser {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "hidden_user";
}

/// The message was originally sent by a known user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageOriginUser {
    /// Date the message was sent originally in Unix time
    pub date: i64,
    /// User that sent the message originally
    pub sender_user: User,
}

impl TaggedVariant for MessageOriginUser {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "user";
}

/// This object represents reaction changes on a message with anonymous reactions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageReactionCountUpdated {
    /// The chat containing the message
    pub chat: Chat,
    /// Unique message identifier inside the chat
    pub message_id: i64,
    /// Date of the change in Unix time
    pub date: i64,
    /// List of reactions that are present on the message
    pub reactions: Vec<ReactionCount>,
}

/// This object represents a change of a reaction on a message performed by a user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageReactionUpdated {
    /// The chat containing the message the user reacted to
    pub chat: Chat,
    /// Unique identifier of the message inside the chat
    pub message_id: i64,
    /// Optional. The user that changed the reaction, if the user isn't anonymous
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<Box<User>>,
    /// Optional. The chat on behalf of which the reaction was changed, if the user is anonymous
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_chat: Option<Box<Chat>>,
    /// Date of the change in Unix time
    pub date: i64,
    /// Previous list of reaction types that were set by the user
    pub old_reaction: Vec<ReactionType>,
    /// New list of reaction types that have been set by the user
    pub new_reaction: Vec<ReactionType>,
}

/// This object represents information about an order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OrderInfo {
    /// Optional. User name
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional. User's phone number
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_number: Option<String>,
    /// Optional. User email
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Optional. User shipping address
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shipping_address: Option<ShippingAddress>,
}

/// Describes a regular gift owned by a user or a chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnedGiftRegular {
    /// Information about the regular gift
    pub gift: Gift,
    /// Optional. Unique identifier of the gift for the bot; for gifts received on behalf of business accounts only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_gift_id: Option<String>,
    /// Optional. Sender of the gift if it is a known user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_user: Option<Box<User>>,
    /// Date the gift was sent in Unix time
    pub send_date: i64,
    /// Optional. Text of the message that was added to the gift
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Optional. Special entities that appear in the text
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entities: Option<Vec<MessageEntity>>,
    /// Optional. True, if the sender and gift text are shown only to the gift receiver; otherwise, everyone will be able to see them
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_private: Option<bool>,
    /// Optional. True, if the gift is displayed on the account's profile page; for gifts received on behalf of business accounts only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_saved: Option<bool>,
    /// Optional. True, if the gift can be upgraded to a unique gift; for gifts received on behalf of business accounts only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_be_upgraded: Option<bool>,
    /// Optional. True, if the gift was refunded and isn't available anymore
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was_refunded: Option<bool>,
    /// Optional. Number of Telegram Stars that can be claimed by the receiver instead of the gift; omitted if the gift cannot be converted to Telegram Stars; for gifts received on behalf of business accounts only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub convert_star_count: Option<i64>,
    /// Optional. Number of Telegram Stars that were paid for the ability to upgrade the gift
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepaid_upgrade_star_count: Option<i64>,
    /// Optional. True, if the gift's upgrade was purchased after the gift was sent; for gifts received on behalf of business accounts only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_upgrade_separate: Option<bool>,
    /// Optional. Unique number reserved for this gift when upgraded. See the number field in UniqueGift.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_gift_number: Option<i64>,
}

impl TaggedVariant for OwnedGiftRegular {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "regular";
}

/// Describes a unique gift received and owned by a user or a chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnedGiftUnique {
    /// Information about the unique gift
    pub gift: UniqueGift,
    /// Optional. Unique identifier of the received gift for the bot; for gifts received on behalf of business accounts only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_gift_id: Option<String>,
    /// Optional. Sender of the gift if it is a known user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_user: Option<Box<User>>,
    /// Date the gift was sent in Unix time
    pub send_date: i64,
    /// Optional. True, if the gift is displayed on the account's profile page; for gifts received on behalf of business accounts only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_saved: Option<bool>,
    /// Optional. True, if the gift can be transferred to another owner; for gifts received on behalf of business accounts only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_be_transferred: Option<bool>,
    /// Optional. Number of Telegram Stars that must be paid to transfer the gift; omitted if the bot cannot transfer the gift
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer_star_count: Option<i64>,
    /// Optional. Point in time (Unix timestamp) when the gift can be transferred. If it is in the past, then the gift can be transferred now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_transfer_date: Option<i64>,
}

impl TaggedVariant for OwnedGiftUnique {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "unique";
}

/// Contains the list of gifts received and owned by a user or a chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnedGifts {
    /// The total number of gifts owned by the user or the chat
    pub total_count: i64,
    /// The list of gifts
    pub gifts: Vec<OwnedGift>,
    /// Optional. Offset for the next request. If empty, then there are no more results.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<String>,
}

/// Describes the paid media added to a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaidMediaInfo {
    /// The number of Telegram Stars that must be paid to buy access to the media
    pub star_count: i64,
    /// Information about the paid media
    pub paid_media: Vec<PaidMedia>,
}

/// The paid media is a live photo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaidMediaLivePhoto {
    /// The photo
    pub live_photo: LivePhoto,
}

impl TaggedVariant for PaidMediaLivePhoto {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "live_photo";
}

/// The paid media is a photo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaidMediaPhoto {
    /// The photo
    pub photo: Vec<PhotoSize>,
}

impl TaggedVariant for PaidMediaPhoto {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "photo";
}

/// The paid media isn't available before the payment.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PaidMediaPreview {
    /// Optional. Media width as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// Optional. Media height as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    /// Optional. Duration of the media in seconds as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
}

impl TaggedVariant for PaidMediaPreview {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "preview";
}

/// This object contains information about a paid media purchase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaidMediaPurchased {
    /// User who purchased the media
    pub from: User,
    /// Bot-specified paid media payload
    pub paid_media_payload: String,
}

/// The paid media is a video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaidMediaVideo {
    /// The video
    pub video: Video,
}

impl TaggedVariant for PaidMediaVideo {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "video";
}

/// Describes a service message about a change in the price of paid messages within a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaidMessagePriceChanged {
    /// The new number of Telegram Stars that must be paid by non-administrator users of the supergroup chat for each sent message
    pub paid_message_star_count: i64,
}

/// Describes a service message about the sender of the message using a link of the other user, which allows sending messages to the user without paying Telegram Stars. Currently holds no information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PaidMessagesWaived {}

/// Describes Telegram Passport data shared with the bot by the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassportData {
    /// Array with information about documents and other Telegram Passport elements that was shared with the bot
    pub data: Vec<EncryptedPassportElement>,
    /// Encrypted credentials required to decrypt the data
    pub credentials: EncryptedCredentials,
}

/// Represents an issue in one of the data fields that was provided by the user. The error is considered resolved when the field's value changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassportElementErrorDataField {
    /// The section of the user's Telegram Passport which has the error, one of "personal_details", "passport", "driver_license", "identity_card", "internal_passport", "address"
    #[serde(rename = "type")]
    pub kind: String,
    /// Name of the data field which has the error
    pub field_name: String,
    /// Base64-encoded data hash
    pub data_hash: String,
    /// Error message
    pub message: String,
}
impl PassportElementErrorDataField {
    /// Construct a value with only the required fields set.
    pub fn new(
        kind: impl Into<String>,
        field_name: impl Into<String>,
        data_hash: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            field_name: field_name.into(),
            data_hash: data_hash.into(),
            message: message.into(),
        }
    }
}

impl TaggedVariant for PassportElementErrorDataField {
    const TAG_KEY: &'static str = "source";
    const TAG_VALUE: &'static str = "data";
}

/// Represents an issue with a document scan. The error is considered resolved when the file with the document scan changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassportElementErrorFile {
    /// The section of the user's Telegram Passport which has the issue, one of "utility_bill", "bank_statement", "rental_agreement", "passport_registration", "temporary_registration"
    #[serde(rename = "type")]
    pub kind: String,
    /// Base64-encoded file hash
    pub file_hash: String,
    /// Error message
    pub message: String,
}
impl PassportElementErrorFile {
    /// Construct a value with only the required fields set.
    pub fn new(
        kind: impl Into<String>,
        file_hash: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            file_hash: file_hash.into(),
            message: message.into(),
        }
    }
}

impl TaggedVariant for PassportElementErrorFile {
    const TAG_KEY: &'static str = "source";
    const TAG_VALUE: &'static str = "file";
}

/// Represents an issue with a list of scans. The error is considered resolved when the list of files containing the scans changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassportElementErrorFiles {
    /// The section of the user's Telegram Passport which has the issue, one of "utility_bill", "bank_statement", "rental_agreement", "passport_registration", "temporary_registration"
    #[serde(rename = "type")]
    pub kind: String,
    /// List of base64-encoded file hashes
    pub file_hashes: Vec<String>,
    /// Error message
    pub message: String,
}
impl PassportElementErrorFiles {
    /// Construct a value with only the required fields set.
    pub fn new(
        kind: impl Into<String>,
        file_hashes: Vec<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            file_hashes,
            message: message.into(),
        }
    }
}

impl TaggedVariant for PassportElementErrorFiles {
    const TAG_KEY: &'static str = "source";
    const TAG_VALUE: &'static str = "files";
}

/// Represents an issue with the front side of a document. The error is considered resolved when the file with the front side of the document changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassportElementErrorFrontSide {
    /// The section of the user's Telegram Passport which has the issue, one of "passport", "driver_license", "identity_card", "internal_passport"
    #[serde(rename = "type")]
    pub kind: String,
    /// Base64-encoded hash of the file with the front side of the document
    pub file_hash: String,
    /// Error message
    pub message: String,
}
impl PassportElementErrorFrontSide {
    /// Construct a value with only the required fields set.
    pub fn new(
        kind: impl Into<String>,
        file_hash: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            file_hash: file_hash.into(),
            message: message.into(),
        }
    }
}

impl TaggedVariant for PassportElementErrorFrontSide {
    const TAG_KEY: &'static str = "source";
    const TAG_VALUE: &'static str = "front_side";
}

/// Represents an issue with the reverse side of a document. The error is considered resolved when the file with reverse side of the document changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassportElementErrorReverseSide {
    /// The section of the user's Telegram Passport which has the issue, one of "driver_license", "identity_card"
    #[serde(rename = "type")]
    pub kind: String,
    /// Base64-encoded hash of the file with the reverse side of the document
    pub file_hash: String,
    /// Error message
    pub message: String,
}
impl PassportElementErrorReverseSide {
    /// Construct a value with only the required fields set.
    pub fn new(
        kind: impl Into<String>,
        file_hash: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            file_hash: file_hash.into(),
            message: message.into(),
        }
    }
}

impl TaggedVariant for PassportElementErrorReverseSide {
    const TAG_KEY: &'static str = "source";
    const TAG_VALUE: &'static str = "reverse_side";
}

/// Represents an issue with the selfie with a document. The error is considered resolved when the file with the selfie changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassportElementErrorSelfie {
    /// The section of the user's Telegram Passport which has the issue, one of "passport", "driver_license", "identity_card", "internal_passport"
    #[serde(rename = "type")]
    pub kind: String,
    /// Base64-encoded hash of the file with the selfie
    pub file_hash: String,
    /// Error message
    pub message: String,
}
impl PassportElementErrorSelfie {
    /// Construct a value with only the required fields set.
    pub fn new(
        kind: impl Into<String>,
        file_hash: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            file_hash: file_hash.into(),
            message: message.into(),
        }
    }
}

impl TaggedVariant for PassportElementErrorSelfie {
    const TAG_KEY: &'static str = "source";
    const TAG_VALUE: &'static str = "selfie";
}

/// Represents an issue with one of the files that constitute the translation of a document. The error is considered resolved when the file changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassportElementErrorTranslationFile {
    /// Type of element of the user's Telegram Passport which has the issue, one of "passport", "driver_license", "identity_card", "internal_passport", "utility_bill", "bank_statement", "rental_agreement", "passport_registration", "temporary_registration"
    #[serde(rename = "type")]
    pub kind: String,
    /// Base64-encoded file hash
    pub file_hash: String,
    /// Error message
    pub message: String,
}
impl PassportElementErrorTranslationFile {
    /// Construct a value with only the required fields set.
    pub fn new(
        kind: impl Into<String>,
        file_hash: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            file_hash: file_hash.into(),
            message: message.into(),
        }
    }
}

impl TaggedVariant for PassportElementErrorTranslationFile {
    const TAG_KEY: &'static str = "source";
    const TAG_VALUE: &'static str = "translation_file";
}

/// Represents an issue with the translated version of a document. The error is considered resolved when a file with the document translation change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassportElementErrorTranslationFiles {
    /// Type of element of the user's Telegram Passport which has the issue, one of "passport", "driver_license", "identity_card", "internal_passport", "utility_bill", "bank_statement", "rental_agreement", "passport_registration", "temporary_registration"
    #[serde(rename = "type")]
    pub kind: String,
    /// List of base64-encoded file hashes
    pub file_hashes: Vec<String>,
    /// Error message
    pub message: String,
}
impl PassportElementErrorTranslationFiles {
    /// Construct a value with only the required fields set.
    pub fn new(
        kind: impl Into<String>,
        file_hashes: Vec<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            file_hashes,
            message: message.into(),
        }
    }
}

impl TaggedVariant for PassportElementErrorTranslationFiles {
    const TAG_KEY: &'static str = "source";
    const TAG_VALUE: &'static str = "translation_files";
}

/// Represents an issue in an unspecified place. The error is considered resolved when new data is added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassportElementErrorUnspecified {
    /// Type of element of the user's Telegram Passport which has the issue
    #[serde(rename = "type")]
    pub kind: String,
    /// Base64-encoded element hash
    pub element_hash: String,
    /// Error message
    pub message: String,
}
impl PassportElementErrorUnspecified {
    /// Construct a value with only the required fields set.
    pub fn new(
        kind: impl Into<String>,
        element_hash: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            element_hash: element_hash.into(),
            message: message.into(),
        }
    }
}

impl TaggedVariant for PassportElementErrorUnspecified {
    const TAG_KEY: &'static str = "source";
    const TAG_VALUE: &'static str = "unspecified";
}

/// This object represents a file uploaded to Telegram Passport. Currently all Telegram Passport files are in JPEG format when decrypted and don't exceed 10MB.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassportFile {
    /// Identifier for this file, which can be used to download or reuse the file
    pub file_id: String,
    /// Unique identifier for this file, which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub file_unique_id: String,
    /// File size in bytes
    pub file_size: i64,
    /// Unix time when the file was uploaded
    pub file_date: i64,
}

/// This object represents one size of a photo or a file / sticker thumbnail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhotoSize {
    /// Identifier for this file, which can be used to download or reuse the file
    pub file_id: String,
    /// Unique identifier for this file, which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub file_unique_id: String,
    /// Photo width
    pub width: i64,
    /// Photo height
    pub height: i64,
    /// Optional. File size in bytes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
}

/// This object contains information about a poll.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors Telegram Bot API schema"
)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Poll {
    /// Unique poll identifier
    pub id: String,
    /// Poll question, 1-300 characters
    pub question: String,
    /// Optional. Special entities that appear in the question. Currently, only custom emoji entities are allowed in poll questions
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_entities: Option<Vec<MessageEntity>>,
    /// List of poll options
    pub options: Vec<PollOption>,
    /// Total number of users that voted in the poll
    pub total_voter_count: i64,
    /// True, if the poll is closed
    pub is_closed: bool,
    /// True, if the poll is anonymous
    pub is_anonymous: bool,
    /// Poll type, currently can be "regular" or "quiz"
    #[serde(rename = "type")]
    pub kind: String,
    /// True, if the poll allows multiple answers
    pub allows_multiple_answers: bool,
    /// True, if the poll allows to change the chosen answer options
    pub allows_revoting: bool,
    /// True if voting is limited to users who have been members of the chat where the poll was originally sent for more than 24 hours
    pub members_only: bool,
    /// Optional. A list of two-letter ISO 3166-1 alpha-2 country codes indicating the countries from which users can vote in the poll. The country code "FT" is used for users with anonymous numbers. If omitted, then users from any country can participate in the poll.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country_codes: Option<Vec<String>>,
    /// Optional. Array of 0-based identifiers of the correct answer options. Available only for polls in quiz mode which are closed or were sent (not forwarded) by the bot or to the private chat with the bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correct_option_ids: Option<Vec<i64>>,
    /// Optional. Text that is shown when a user chooses an incorrect answer or taps on the lamp icon in a quiz-style poll, 0-200 characters
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
    /// Optional. Special entities like usernames, URLs, bot commands, etc. that appear in the explanation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation_entities: Option<Vec<MessageEntity>>,
    /// Optional. Media added to the quiz explanation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation_media: Option<Box<PollMedia>>,
    /// Optional. Amount of time in seconds the poll will be active after creation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_period: Option<i64>,
    /// Optional. Point in time (Unix timestamp) when the poll will be automatically closed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_date: Option<i64>,
    /// Optional. Description of the poll; for polls inside the Message object only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional. Special entities like usernames, URLs, bot commands, etc. that appear in the description
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_entities: Option<Vec<MessageEntity>>,
    /// Optional. Media added to the poll description; for polls inside the Message object only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Box<PollMedia>>,
}

/// This object represents an answer of a user in a non-anonymous poll.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollAnswer {
    /// Unique poll identifier
    pub poll_id: String,
    /// Optional. The chat that changed the answer to the poll, if the voter is anonymous
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voter_chat: Option<Box<Chat>>,
    /// Optional. The user that changed the answer to the poll, if the voter isn't anonymous
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<Box<User>>,
    /// 0-based identifiers of chosen answer options. May be empty if the vote was retracted.
    pub option_ids: Vec<i64>,
    /// Persistent identifiers of the chosen answer options. May be empty if the vote was retracted.
    pub option_persistent_ids: Vec<String>,
}

/// At most one of the optional fields can be present in any given object.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PollMedia {
    /// Optional. Media is an animation, information about the animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<Box<Animation>>,
    /// Optional. Media is an audio file, information about the file; currently, can't be received in a poll option
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<Box<Audio>>,
    /// Optional. Media is a general file, information about the file; currently, can't be received in a poll option
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<Box<Document>>,
    /// Optional. The HTTP link attached to the poll option
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<Link>,
    /// Optional. Media is a live photo, information about the live photo
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_photo: Option<Box<LivePhoto>>,
    /// Optional. Media is a shared location, information about the location
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    /// Optional. Media is a photo, available sizes of the photo
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<Vec<PhotoSize>>,
    /// Optional. Media is a sticker, information about the sticker; currently, for poll options only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker: Option<Box<Sticker>>,
    /// Optional. Media is a venue, information about the venue
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue: Option<Box<Venue>>,
    /// Optional. Media is a video, information about the video
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<Box<Video>>,
}

/// This object contains information about one answer option in a poll.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PollOption {
    /// Unique identifier of the option, persistent on option addition and deletion
    pub persistent_id: String,
    /// Option text, 1-100 characters
    pub text: String,
    /// Optional. Special entities that appear in the option text. Currently, only custom emoji entities are allowed in poll option texts
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_entities: Option<Vec<MessageEntity>>,
    /// Optional. Media added to the poll option
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Box<PollMedia>>,
    /// Number of users who voted for this option; may be 0 if unknown
    pub voter_count: i64,
    /// Optional. User who added the option; omitted if the option wasn't added by a user after poll creation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by_user: Option<Box<User>>,
    /// Optional. Chat that added the option; omitted if the option wasn't added by a chat after poll creation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by_chat: Option<Box<Chat>>,
    /// Optional. Point in time (Unix timestamp) when the option was added; omitted if the option existed in the original poll
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addition_date: Option<i64>,
}

/// Describes a service message about an option added to a poll.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PollOptionAdded {
    /// Optional. Message containing the poll to which the option was added, if known. Note that the Message object in this field will not contain the reply_to_message field even if it itself is a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_message: Option<Box<MaybeInaccessibleMessage>>,
    /// Unique identifier of the added option
    pub option_persistent_id: String,
    /// Option text
    pub option_text: String,
    /// Optional. Special entities that appear in the option_text
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_text_entities: Option<Vec<MessageEntity>>,
}

/// Describes a service message about an option deleted from a poll.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PollOptionDeleted {
    /// Optional. Message containing the poll from which the option was deleted, if known. Note that the Message object in this field will not contain the reply_to_message field even if it itself is a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_message: Option<Box<MaybeInaccessibleMessage>>,
    /// Unique identifier of the deleted option
    pub option_persistent_id: String,
    /// Option text
    pub option_text: String,
    /// Optional. Special entities that appear in the option_text
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_text_entities: Option<Vec<MessageEntity>>,
}

/// This object contains information about an incoming pre-checkout query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreCheckoutQuery {
    /// Unique query identifier
    pub id: String,
    /// User who sent the query
    pub from: User,
    /// Three-letter ISO 4217 currency code, or "XTR" for payments in Telegram Stars
    pub currency: String,
    /// Total price in the smallest units of the currency (integer, not float/double). For example, for a price of US$ 1.45 pass amount = 145. See the exp parameter in currencies.json, it shows the number of digits past the decimal point for each currency (2 for the majority of currencies).
    pub total_amount: i64,
    /// Bot-specified invoice payload
    pub invoice_payload: String,
    /// Optional. Identifier of the shipping option chosen by the user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shipping_option_id: Option<String>,
    /// Optional. Order information provided by the user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_info: Option<Box<OrderInfo>>,
}

/// Describes an inline message to be sent by a user of a Mini App.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedInlineMessage {
    /// Unique identifier of the prepared message
    pub id: String,
    /// Expiration date of the prepared message, in Unix time. Expired prepared messages can no longer be used.
    pub expiration_date: i64,
}

/// Describes a keyboard button to be used by a user of a Mini App.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedKeyboardButton {
    /// Unique identifier of the keyboard button
    pub id: String,
}

/// This object represents the content of a service message, sent whenever a user in the chat triggers a proximity alert set by another user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProximityAlertTriggered {
    /// User that triggered the alert
    pub traveler: User,
    /// User that set the alert
    pub watcher: User,
    /// The distance between the users
    pub distance: i64,
}

/// Represents a reaction added to a message along with the number of times it was added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionCount {
    /// Type of the reaction
    #[serde(rename = "type")]
    pub kind: ReactionType,
    /// Number of times the reaction was added
    pub total_count: i64,
}

/// The reaction is based on a custom emoji.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionTypeCustomEmoji {
    /// Custom emoji identifier
    pub custom_emoji_id: String,
}
impl ReactionTypeCustomEmoji {
    /// Construct a value with only the required fields set.
    pub fn new(custom_emoji_id: impl Into<String>) -> Self {
        Self {
            custom_emoji_id: custom_emoji_id.into(),
        }
    }
}

impl TaggedVariant for ReactionTypeCustomEmoji {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "custom_emoji";
}

/// The reaction is based on an emoji.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionTypeEmoji {
    /// Reaction emoji. Currently, it can be one of "❤", "👍", "👎", "🔥", "🥰", "👏", "😁", "🤔", "🤯", "😱", "🤬", "😢", "🎉", "🤩", "🤮", "💩", "🙏", "👌", "🕊", "🤡", "🥱", "🥴", "😍", "🐳", "❤‍🔥", "🌚", "🌭", "💯", "🤣", "⚡", "🍌", "🏆", "💔", "🤨", "😐", "🍓", "🍾", "💋", "🖕", "😈", "😴", "😭", "🤓", "👻", "👨‍💻", "👀", "🎃", "🙈", "😇", "😨", "🤝", "✍", "🤗", "🫡", "🎅", "🎄", "☃", "💅", "🤪", "🗿", "🆒", "💘", "🙉", "🦄", "😘", "💊", "🙊", "😎", "👾", "🤷‍♂", "🤷", "🤷‍♀", "😡".
    pub emoji: String,
}
impl ReactionTypeEmoji {
    /// Construct a value with only the required fields set.
    pub fn new(emoji: impl Into<String>) -> Self {
        Self {
            emoji: emoji.into(),
        }
    }
}

impl TaggedVariant for ReactionTypeEmoji {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "emoji";
}

/// The reaction is paid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReactionTypePaid {}
impl ReactionTypePaid {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {}
    }
}

impl TaggedVariant for ReactionTypePaid {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "paid";
}

/// This object contains basic information about a refunded payment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefundedPayment {
    /// Three-letter ISO 4217 currency code, or "XTR" for payments in Telegram Stars. Currently, always "XTR".
    pub currency: String,
    /// Total refunded price in the smallest units of the currency (integer, not float/double). For example, for a price of US$ 1.45, total_amount = 145. See the exp parameter in currencies.json, it shows the number of digits past the decimal point for each currency (2 for the majority of currencies).
    pub total_amount: i64,
    /// Bot-specified invoice payload
    pub invoice_payload: String,
    /// Telegram payment identifier
    pub telegram_payment_charge_id: String,
    /// Optional. Provider payment identifier
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_payment_charge_id: Option<String>,
}

/// This object represents a custom keyboard with reply options (see Introduction to bots for details and examples). Not supported in channels and for messages sent on behalf of a business account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyKeyboardMarkup {
    /// Array of button rows, each represented by an Array of KeyboardButton objects
    pub keyboard: Vec<Vec<KeyboardButton>>,
    /// Optional. Requests clients to always show the keyboard when the regular keyboard is hidden. Defaults to False, in which case the custom keyboard can be hidden and opened with a keyboard icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_persistent: Option<bool>,
    /// Optional. Requests clients to resize the keyboard vertically for optimal fit (e.g., make the keyboard smaller if there are just two rows of buttons). Defaults to False, in which case the custom keyboard is always of the same height as the app's standard keyboard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resize_keyboard: Option<bool>,
    /// Optional. Requests clients to hide the keyboard as soon as it's been used. The keyboard will still be available, but clients will automatically display the usual letter-keyboard in the chat - the user can press a special button in the input field to see the custom keyboard again. Defaults to False.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub one_time_keyboard: Option<bool>,
    /// Optional. The placeholder to be shown in the input field when the keyboard is active; 1-64 characters
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_field_placeholder: Option<String>,
    /// Optional. Use this parameter if you want to show the keyboard to specific users only. Targets: 1) users that are @mentioned in the text of the Message object; 2) if the bot's message is a reply to a message in the same chat and forum topic, sender of the original message. Example: A user requests to change the bot's language, bot replies to the request with a keyboard to select the new language. Other users in the group don't see the keyboard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selective: Option<bool>,
    /// Optional. Pass True if the reply interface must be shown to the user, as if they had manually selected the bot's message and tapped 'Reply'
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force_reply: Option<bool>,
}
impl ReplyKeyboardMarkup {
    /// Construct a value with only the required fields set.
    pub fn new(keyboard: Vec<Vec<KeyboardButton>>) -> Self {
        Self {
            keyboard,
            is_persistent: None,
            resize_keyboard: None,
            one_time_keyboard: None,
            input_field_placeholder: None,
            selective: None,
            force_reply: None,
        }
    }
    /// Set [`Self::is_persistent`].
    #[must_use]
    pub fn is_persistent(mut self, value: bool) -> Self {
        self.is_persistent = Some(value);
        self
    }
    /// Set [`Self::resize_keyboard`].
    #[must_use]
    pub fn resize_keyboard(mut self, value: bool) -> Self {
        self.resize_keyboard = Some(value);
        self
    }
    /// Set [`Self::one_time_keyboard`].
    #[must_use]
    pub fn one_time_keyboard(mut self, value: bool) -> Self {
        self.one_time_keyboard = Some(value);
        self
    }
    /// Set [`Self::input_field_placeholder`].
    #[must_use]
    pub fn input_field_placeholder(mut self, value: impl Into<String>) -> Self {
        self.input_field_placeholder = Some(value.into());
        self
    }
    /// Set [`Self::selective`].
    #[must_use]
    pub fn selective(mut self, value: bool) -> Self {
        self.selective = Some(value);
        self
    }
    /// Set [`Self::force_reply`].
    #[must_use]
    pub fn force_reply(mut self, value: bool) -> Self {
        self.force_reply = Some(value);
        self
    }
}

/// Upon receiving a message with this object, Telegram clients will remove the current custom keyboard and display the default letter-keyboard. By default, custom keyboards are displayed until a new keyboard is sent by a bot. An exception is made for one-time keyboards that are hidden immediately after the user presses a button (see ReplyKeyboardMarkup). Not supported in channels and for messages sent on behalf of a business account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyKeyboardRemove {
    /// Requests clients to remove the custom keyboard (user will not be able to summon this keyboard; if you want to hide the keyboard from sight but keep it accessible, use one_time_keyboard in ReplyKeyboardMarkup)
    pub remove_keyboard: bool,
    /// Optional. Use this parameter if you want to remove the keyboard for specific users only. Targets: 1) users that are @mentioned in the text of the Message object; 2) if the bot's message is a reply to a message in the same chat and forum topic, sender of the original message. Example: A user votes in a poll, bot returns confirmation message in reply to the vote and removes the keyboard for that user, while still showing the keyboard with poll options to users who haven't voted yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selective: Option<bool>,
}
impl ReplyKeyboardRemove {
    /// Construct a value with only the required fields set.
    pub fn new(remove_keyboard: bool) -> Self {
        Self {
            remove_keyboard,
            selective: None,
        }
    }
    /// Set [`Self::selective`].
    #[must_use]
    pub fn selective(mut self, value: bool) -> Self {
        self.selective = Some(value);
        self
    }
}

/// Describes reply parameters for the message that is being sent.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReplyParameters {
    /// Optional. Identifier of the message that will be replied to in the current chat, or in the chat chat_id if it is specified. Required if ephemeral_message_id isn't specified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
    /// Optional. If the message to be replied to is from a different chat, unique identifier for the chat or username of the bot, supergroup, or channel in the format @username. Not supported for messages sent on behalf of a business account, messages from channel direct messages chats and ephemeral messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// Optional. Identifier of the incoming ephemeral message that will be replied to in the current chat. A reply to an ephemeral message must itself be an ephemeral message. An ephemeral message may only be replied to within 15 seconds of being sent. Required if message_id isn't specified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ephemeral_message_id: Option<i64>,
    /// Optional. Pass True if the message should be sent even if the specified message to be replied to is not found. Always False for replies in another chat or forum topic, and sent ephemeral messages. Always True for messages sent on behalf of a business account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_sending_without_reply: Option<bool>,
    /// Optional. Quoted part of the message to be replied to; 0-1024 characters after entities parsing. The quote must be an exact substring of the message to be replied to, including bold, italic, underline, strikethrough, spoiler, custom_emoji, and date_time entities. The message will fail to send if the quote isn't found in the original message. Ignored for ephemeral messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    /// Optional. Mode for parsing entities in the quote. See formatting options for more details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_parse_mode: Option<String>,
    /// Optional. A JSON-serialized list of special entities that appear in the quote. It can be specified instead of quote_parse_mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_entities: Option<Vec<MessageEntity>>,
    /// Optional. A JSON-serialized list of quoted parts of the rich message to be replied to. Must contain one element for each quoted text of the message in the order of their appearance. Each of the following is a separate quoted text: the text of a paragraph, a heading, a preformatted block, a footer, or a mathematical expression; the text and the credit of a block quotation or a pull quotation; the summary of a details block; the caption and each cell of a table; the text and the credit of a caption of a media block, a collage, a slideshow, or a map. Texts of blocks nested in lists, block quotations, details, collages, and slideshows are separate quoted texts too. The first and the last elements can contain only a part of the corresponding text; all other elements must contain the whole text. Formatting of the quoted parts must be kept, and rich texts must be nested in the same way as in the message received from the server. Mathematical expressions must be quoted entirely. Buttons in RichBlockButtons, anchors and dividers can't be quoted. Up to 32 quoted texts with total length up to 1024 characters can be specified. Only plain text, RichTextBold, RichTextItalic, RichTextUnderline, RichTextStrikethrough, RichTextSpoiler, RichTextSubscript, RichTextSuperscript, RichTextDateTime, RichTextCustomEmoji, RichTextMathematicalExpression, and arrays of them are kept in the quote; other rich text types are replaced with their text. If non-empty, then quote, quote_parse_mode and quote_entities are ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_rich_texts: Option<Vec<RichText>>,
    /// Optional. Position of the quote in the original message in UTF-16 code units. For quotes from rich messages, it is the position in the text formed by joining plain texts of all quotable texts of the message, separated by line feeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_position: Option<i64>,
    /// Optional. Identifier of the specific checklist task to be replied to
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist_task_id: Option<i64>,
    /// Optional. Persistent identifier of the specific poll option to be replied to
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_option_id: Option<String>,
}
impl ReplyParameters {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            message_id: None,
            chat_id: None,
            ephemeral_message_id: None,
            allow_sending_without_reply: None,
            quote: None,
            quote_parse_mode: None,
            quote_entities: None,
            quote_rich_texts: None,
            quote_position: None,
            checklist_task_id: None,
            poll_option_id: None,
        }
    }
    /// Set [`Self::message_id`].
    #[must_use]
    pub fn message_id(mut self, value: i64) -> Self {
        self.message_id = Some(value);
        self
    }
    /// Set [`Self::chat_id`].
    #[must_use]
    pub fn chat_id(mut self, value: impl Into<ChatId>) -> Self {
        self.chat_id = Some(value.into());
        self
    }
    /// Set [`Self::ephemeral_message_id`].
    #[must_use]
    pub fn ephemeral_message_id(mut self, value: i64) -> Self {
        self.ephemeral_message_id = Some(value);
        self
    }
    /// Set [`Self::allow_sending_without_reply`].
    #[must_use]
    pub fn allow_sending_without_reply(mut self, value: bool) -> Self {
        self.allow_sending_without_reply = Some(value);
        self
    }
    /// Set [`Self::quote`].
    #[must_use]
    pub fn quote(mut self, value: impl Into<String>) -> Self {
        self.quote = Some(value.into());
        self
    }
    /// Set [`Self::quote_parse_mode`].
    #[must_use]
    pub fn quote_parse_mode(mut self, value: impl Into<String>) -> Self {
        self.quote_parse_mode = Some(value.into());
        self
    }
    /// Set [`Self::quote_entities`].
    #[must_use]
    pub fn quote_entities(mut self, value: Vec<MessageEntity>) -> Self {
        self.quote_entities = Some(value);
        self
    }
    /// Set [`Self::quote_rich_texts`].
    #[must_use]
    pub fn quote_rich_texts(mut self, value: Vec<RichText>) -> Self {
        self.quote_rich_texts = Some(value);
        self
    }
    /// Set [`Self::quote_position`].
    #[must_use]
    pub fn quote_position(mut self, value: i64) -> Self {
        self.quote_position = Some(value);
        self
    }
    /// Set [`Self::checklist_task_id`].
    #[must_use]
    pub fn checklist_task_id(mut self, value: i64) -> Self {
        self.checklist_task_id = Some(value);
        self
    }
    /// Set [`Self::poll_option_id`].
    #[must_use]
    pub fn poll_option_id(mut self, value: impl Into<String>) -> Self {
        self.poll_option_id = Some(value.into());
        self
    }
}

/// Describes why a request was unsuccessful.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ResponseParameters {
    /// Optional. The group has been migrated to a supergroup with the specified identifier. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrate_to_chat_id: Option<i64>,
    /// Optional. In case of exceeding flood control, the number of seconds left to wait before the request can be repeated
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<i64>,
}

/// The withdrawal failed and the transaction was refunded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RevenueWithdrawalStateFailed {}

impl TaggedVariant for RevenueWithdrawalStateFailed {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "failed";
}

/// The withdrawal is in progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RevenueWithdrawalStatePending {}

impl TaggedVariant for RevenueWithdrawalStatePending {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "pending";
}

/// The withdrawal succeeded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevenueWithdrawalStateSucceeded {
    /// Date the withdrawal was completed in Unix time
    pub date: i64,
    /// An HTTPS URL that can be used to see transaction details
    pub url: String,
}

impl TaggedVariant for RevenueWithdrawalStateSucceeded {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "succeeded";
}

/// A block with an anchor, corresponding to the HTML tag `<a>` with the attribute name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockAnchor {
    /// The name of the anchor
    pub name: String,
}

impl TaggedVariant for RichBlockAnchor {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "anchor";
}

/// A block with an animation, corresponding to the HTML tag `<video>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockAnimation {
    /// The animation
    pub animation: Animation,
    /// Optional. True, if the media preview is covered by a spoiler animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_spoiler: Option<bool>,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}

impl TaggedVariant for RichBlockAnimation {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "animation";
}

/// A block with a music file, corresponding to the HTML tag `<audio>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockAudio {
    /// The audio
    pub audio: Audio,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}

impl TaggedVariant for RichBlockAudio {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "audio";
}

/// A block quotation, corresponding to the HTML tag `<blockquote>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichBlockBlockQuotation {
    /// Content of the block
    pub blocks: Vec<RichBlock>,
    /// Optional. Credit of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<RichText>,
}

impl TaggedVariant for RichBlockBlockQuotation {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "blockquote";
}

/// A block containing a list of buttons that are shown in one row, corresponding to the custom HTML tag `<tg-button-row>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockButtons {
    /// The buttons
    pub buttons: Vec<RichMessageButton>,
    /// Optional. Horizontal alignment of the buttons. Currently, must be one of "left", "center", or "right".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
}

impl TaggedVariant for RichBlockButtons {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "buttons";
}

/// Caption of a rich formatted block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockCaption {
    /// Block caption
    pub text: RichText,
    /// Optional. Block credit which corresponds to the HTML tag `<cite>`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<RichText>,
}
impl RichBlockCaption {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text, credit: None }
    }
    /// Set [`Self::credit`].
    #[must_use]
    pub fn credit(mut self, value: RichText) -> Self {
        self.credit = Some(value);
        self
    }
}

/// A collage, corresponding to the custom HTML tag `<tg-collage>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichBlockCollage {
    /// Elements of the collage
    pub blocks: Vec<RichBlock>,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}

impl TaggedVariant for RichBlockCollage {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "collage";
}

/// An expandable block for details disclosure, corresponding to the HTML tag `<details>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichBlockDetails {
    /// Always shown summary of the block
    pub summary: RichText,
    /// Content of the block
    pub blocks: Vec<RichBlock>,
    /// Optional. True, if the content of the block is visible by default
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_open: Option<bool>,
}

impl TaggedVariant for RichBlockDetails {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "details";
}

/// A divider, corresponding to the HTML tag `<hr/>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RichBlockDivider {}

impl TaggedVariant for RichBlockDivider {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "divider";
}

/// A block with a general file, corresponding to the custom HTML tag `<tg-document>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockDocument {
    /// The document
    pub document: Document,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}

impl TaggedVariant for RichBlockDocument {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "document";
}

/// A block quotation, corresponding to the HTML tag `<blockquote>` with custom attribute "expandable".
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RichBlockExpandableBlockQuotation {
    /// Content of the block
    pub blocks: Vec<RichBlock>,
    /// Optional. Credit of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<RichText>,
}

impl<'de> Deserialize<'de> for RichBlockExpandableBlockQuotation {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            pub blocks: Vec<RichBlock>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub credit: Option<RichText>,
        }
        let value = Value::deserialize(deserializer)?;
        if let Some(map) = value.as_object()
            && !map.contains_key("blocks")
            && map.contains_key("text")
        {
            return Err(de::Error::custom(
                "Bot API 10.5 replaced `text` with `blocks` in RichBlockExpandableBlockQuotation: wrap legacy `text` into a `paragraph` block inside `blocks`",
            ));
        }
        let raw: Raw = from_value(value).map_err(de::Error::custom)?;
        Ok(Self {
            blocks: raw.blocks,
            credit: raw.credit,
        })
    }
}

impl TaggedVariant for RichBlockExpandableBlockQuotation {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "expandable_blockquote";
}

/// A footer, corresponding to the HTML tag `<footer>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockFooter {
    /// Text of the block
    pub text: RichText,
}

impl TaggedVariant for RichBlockFooter {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "footer";
}

/// A list of blocks, corresponding to the HTML tag `<ul>` or `<ol>` with multiple nested tags `<li>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichBlockList {
    /// Items of the list
    pub items: Vec<RichBlockListItem>,
}

impl TaggedVariant for RichBlockList {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "list";
}

/// An item of a list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichBlockListItem {
    /// Label of the item
    pub label: String,
    /// The content of the item
    pub blocks: Vec<RichBlock>,
    /// Optional. True, if the item has a checkbox
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_checkbox: Option<bool>,
    /// Optional. True, if the item has a checked checkbox
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_checked: Option<bool>,
    /// Optional. For ordered lists, the numeric value of the item label
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<i64>,
    /// Optional. For ordered lists, the type of the item label; must be one of "a" for lowercase letters, "A" for uppercase letters, "i" for lowercase Roman numerals, "I" for uppercase Roman numerals, or "1" for decimal numbers
    #[serde(rename = "type")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// A block with a map, corresponding to the custom HTML tag `<tg-map>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichBlockMap {
    /// Location of the center of the map
    pub location: Location,
    /// Map zoom level
    pub zoom: i64,
    /// Expected width of the map
    pub width: i64,
    /// Expected height of the map
    pub height: i64,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}

impl TaggedVariant for RichBlockMap {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "map";
}

/// A block with a mathematical expression in LaTeX format, corresponding to the custom HTML tag `<tg-math-block>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockMathematicalExpression {
    /// The mathematical expression in LaTeX format
    pub expression: String,
}

impl TaggedVariant for RichBlockMathematicalExpression {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "mathematical_expression";
}

/// A text paragraph, corresponding to the HTML tag `<p>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockParagraph {
    /// Text of the block
    pub text: RichText,
}

impl TaggedVariant for RichBlockParagraph {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "paragraph";
}

/// A block with a photo, corresponding to the HTML tag `<img>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockPhoto {
    /// Available sizes of the photo
    pub photo: Vec<PhotoSize>,
    /// Optional. True, if the media preview is covered by a spoiler animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_spoiler: Option<bool>,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}

impl TaggedVariant for RichBlockPhoto {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "photo";
}

/// A preformatted text block, corresponding to the nested HTML tags `<pre>` and `<code>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockPreformatted {
    /// Text of the block
    pub text: RichText,
    /// Optional. The programming language of the text
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

impl TaggedVariant for RichBlockPreformatted {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "pre";
}

/// A quotation with centered text, loosely corresponding to the HTML tag `<aside>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockPullQuotation {
    /// Text of the block
    pub text: RichText,
    /// Optional. Credit of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<RichText>,
}

impl TaggedVariant for RichBlockPullQuotation {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "pullquote";
}

/// A section heading, corresponding to the HTML tags `<h1>`, `<h2>`, `<h3>`, `<h4>`, `<h5>`, or `<h6>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockSectionHeading {
    /// Text of the block
    pub text: RichText,
    /// Relative size of the text font; 1-6, 1 is the largest, 6 is the smallest
    pub size: i64,
}

impl TaggedVariant for RichBlockSectionHeading {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "heading";
}

/// A slideshow, corresponding to the custom HTML tag `<tg-slideshow>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichBlockSlideshow {
    /// Elements of the slideshow
    pub blocks: Vec<RichBlock>,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}

impl TaggedVariant for RichBlockSlideshow {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "slideshow";
}

/// A table, corresponding to the HTML tag `<table>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockTable {
    /// Cells of the table
    pub cells: Vec<Vec<RichBlockTableCell>>,
    /// Optional. True, if the table has borders
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_bordered: Option<bool>,
    /// Optional. True, if the table is striped
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_striped: Option<bool>,
    /// Optional. True, if table cells have smaller indents
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_compact: Option<bool>,
    /// Optional. Caption of the table
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<RichText>,
}

impl TaggedVariant for RichBlockTable {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "table";
}

/// Cell in a table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockTableCell {
    /// Optional. Text in the cell. If omitted, then the cell is invisible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<RichText>,
    /// Optional. True, if the cell is a header cell
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_header: Option<bool>,
    /// Optional. The number of columns the cell spans if it is bigger than 1
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colspan: Option<i64>,
    /// Optional. The number of rows the cell spans if it is bigger than 1
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rowspan: Option<i64>,
    /// Horizontal cell content alignment. Currently, must be one of "left", "center", or "right".
    pub align: String,
    /// Vertical cell content alignment. Currently, must be one of "top", "middle", or "bottom".
    pub valign: String,
}
impl RichBlockTableCell {
    /// Construct a value with only the required fields set.
    pub fn new(align: impl Into<String>, valign: impl Into<String>) -> Self {
        Self {
            text: None,
            is_header: None,
            colspan: None,
            rowspan: None,
            align: align.into(),
            valign: valign.into(),
        }
    }
    /// Set [`Self::text`].
    #[must_use]
    pub fn text(mut self, value: RichText) -> Self {
        self.text = Some(value);
        self
    }
    /// Set [`Self::is_header`].
    #[must_use]
    pub fn is_header(mut self, value: bool) -> Self {
        self.is_header = Some(value);
        self
    }
    /// Set [`Self::colspan`].
    #[must_use]
    pub fn colspan(mut self, value: i64) -> Self {
        self.colspan = Some(value);
        self
    }
    /// Set [`Self::rowspan`].
    #[must_use]
    pub fn rowspan(mut self, value: i64) -> Self {
        self.rowspan = Some(value);
        self
    }
}

/// A block with a "Thinking..." placeholder, corresponding to the custom HTML tag `<tg-thinking>`. The block may be used only in sendRichMessageDraft, therefore it can't be received in messages. See <https://t.me/addemoji/AIActions> for examples of custom emoji that are recommended for usage in the block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockThinking {
    /// Text of the block. See <https://t.me/addemoji/AIActions> for examples of custom emoji that are recommended for usage in the block.
    pub text: RichText,
}

impl TaggedVariant for RichBlockThinking {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "thinking";
}

/// A block with a video, corresponding to the HTML tag `<video>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockVideo {
    /// The video
    pub video: Video,
    /// Optional. True, if the media preview is covered by a spoiler animation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_spoiler: Option<bool>,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}

impl TaggedVariant for RichBlockVideo {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "video";
}

/// A block with a voice note, corresponding to the HTML tag `<audio>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichBlockVoiceNote {
    /// The voice note
    pub voice_note: Voice,
    /// Optional. Caption of the block
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<Box<RichBlockCaption>>,
}

impl TaggedVariant for RichBlockVoiceNote {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "voice_note";
}

/// Rich formatted message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichMessage {
    /// Content of the message
    pub blocks: Vec<RichBlock>,
    /// Optional. True, if the rich message must be shown right-to-left
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_rtl: Option<bool>,
}

/// This object represents a button in a RichMessage. Exactly one of the fields other than text and style must be used to specify the type of the button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichMessageButton {
    /// Text of the button. May contain only plain text, RichTextCustomEmoji and RichTextDateTime entities.
    pub text: RichText,
    /// Optional. Style of the button. Must be one of "danger", "success", "primary", or "link" (the button is shown as a regular link without borders). Apps may use theme-specific colors for the button background and text based on the style. The style "link" is allowed only for callback buttons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// Optional. HTTP or `tg://` URL to be opened when the button is pressed. Links `tg://user?id=<user_id>` can be used to mention a user by their identifier without using a username, if this is allowed by their privacy settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Optional. Data to be sent in a callback query to the bot when the button is pressed, 1-64 bytes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_data: Option<String>,
    /// Optional. Description of the Web App that will be launched when the user presses the button. The Web App will be able to send an arbitrary message on behalf of the user using the method answerWebAppQuery. Available only in private chats between a user and the bot. Not supported for messages sent on behalf of a business account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_app: Option<WebAppInfo>,
    /// Optional. An HTTPS URL used to automatically authorize the user. Can be used as a replacement for the Telegram Login Widget. Not supported for ephemeral messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_url: Option<LoginUrl>,
    /// Optional. If set, pressing the button will prompt the user to select one of their chats, open that chat and insert the bot's username and the specified inline query in the input field. May be empty, in which case just the bot's username will be inserted. Not supported for messages sent in channel direct messages chats and on behalf of a business account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch_inline_query: Option<String>,
    /// Optional. If set, pressing the button will insert the bot's username and the specified inline query in the current chat's input field. May be empty, in which case only the bot's username will be inserted. Not supported in channels and for messages sent in channel direct messages chats and on behalf of a business account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch_inline_query_current_chat: Option<String>,
    /// Optional. If set, pressing the button will prompt the user to select one of their chats of the specified type, open that chat and insert the bot's username and the specified inline query in the input field. Not supported for messages sent in channel direct messages chats and on behalf of a business account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch_inline_query_chosen_chat: Option<SwitchInlineQueryChosenChat>,
    /// Optional. A button that copies the specified text to the clipboard
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_text: Option<CopyTextButton>,
    /// Optional. If set, then the button is disabled and does nothing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<DisabledButton>,
}
impl RichMessageButton {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self {
            text,
            style: None,
            url: None,
            callback_data: None,
            web_app: None,
            login_url: None,
            switch_inline_query: None,
            switch_inline_query_current_chat: None,
            switch_inline_query_chosen_chat: None,
            copy_text: None,
            disabled: None,
        }
    }
    /// Set [`Self::style`].
    #[must_use]
    pub fn style(mut self, value: impl Into<String>) -> Self {
        self.style = Some(value.into());
        self
    }
    /// Set [`Self::url`].
    #[must_use]
    pub fn url(mut self, value: impl Into<String>) -> Self {
        self.url = Some(value.into());
        self
    }
    /// Set [`Self::callback_data`].
    #[must_use]
    pub fn callback_data(mut self, value: impl Into<String>) -> Self {
        self.callback_data = Some(value.into());
        self
    }
    /// Set [`Self::web_app`].
    #[must_use]
    pub fn web_app(mut self, value: WebAppInfo) -> Self {
        self.web_app = Some(value);
        self
    }
    /// Set [`Self::login_url`].
    #[must_use]
    pub fn login_url(mut self, value: LoginUrl) -> Self {
        self.login_url = Some(value);
        self
    }
    /// Set [`Self::switch_inline_query`].
    #[must_use]
    pub fn switch_inline_query(mut self, value: impl Into<String>) -> Self {
        self.switch_inline_query = Some(value.into());
        self
    }
    /// Set [`Self::switch_inline_query_current_chat`].
    #[must_use]
    pub fn switch_inline_query_current_chat(mut self, value: impl Into<String>) -> Self {
        self.switch_inline_query_current_chat = Some(value.into());
        self
    }
    /// Set [`Self::switch_inline_query_chosen_chat`].
    #[must_use]
    pub fn switch_inline_query_chosen_chat(mut self, value: SwitchInlineQueryChosenChat) -> Self {
        self.switch_inline_query_chosen_chat = Some(value);
        self
    }
    /// Set [`Self::copy_text`].
    #[must_use]
    pub fn copy_text(mut self, value: CopyTextButton) -> Self {
        self.copy_text = Some(value);
        self
    }
    /// Set [`Self::disabled`].
    #[must_use]
    pub fn disabled(mut self, value: DisabledButton) -> Self {
        self.disabled = Some(value);
        self
    }
}

/// An anchor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextAnchor {
    /// The name of the anchor
    pub name: String,
}
impl RichTextAnchor {
    /// Construct a value with only the required fields set.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl TaggedVariant for RichTextAnchor {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "anchor";
}

/// A link to an anchor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextAnchorLink {
    /// The link text
    pub text: RichText,
    /// The name of the anchor. If the name is empty, then the link brings back to the top of the message.
    pub anchor_name: String,
}
impl RichTextAnchorLink {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, anchor_name: impl Into<String>) -> Self {
        Self {
            text,
            anchor_name: anchor_name.into(),
        }
    }
}

impl TaggedVariant for RichTextAnchorLink {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "anchor_link";
}

/// A text with a bank card number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextBankCardNumber {
    /// The text
    pub text: RichText,
    /// The bank card number
    pub bank_card_number: String,
}
impl RichTextBankCardNumber {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, bank_card_number: impl Into<String>) -> Self {
        Self {
            text,
            bank_card_number: bank_card_number.into(),
        }
    }
}

impl TaggedVariant for RichTextBankCardNumber {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "bank_card_number";
}

/// A bold text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextBold {
    /// The text
    pub text: RichText,
}
impl RichTextBold {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text }
    }
}

impl TaggedVariant for RichTextBold {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "bold";
}

/// A bot command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextBotCommand {
    /// The text
    pub text: RichText,
    /// The bot command
    pub bot_command: String,
}
impl RichTextBotCommand {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, bot_command: impl Into<String>) -> Self {
        Self {
            text,
            bot_command: bot_command.into(),
        }
    }
}

impl TaggedVariant for RichTextBotCommand {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "bot_command";
}

/// A button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextButton {
    /// The button
    pub button: RichMessageButton,
}
impl RichTextButton {
    /// Construct a value with only the required fields set.
    pub fn new(button: RichMessageButton) -> Self {
        Self { button }
    }
}

impl TaggedVariant for RichTextButton {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "button";
}

/// A cashtag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextCashtag {
    /// The text
    pub text: RichText,
    /// The cashtag
    pub cashtag: String,
}
impl RichTextCashtag {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, cashtag: impl Into<String>) -> Self {
        Self {
            text,
            cashtag: cashtag.into(),
        }
    }
}

impl TaggedVariant for RichTextCashtag {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "cashtag";
}

/// A monowidth text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextCode {
    /// The text
    pub text: RichText,
}
impl RichTextCode {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text }
    }
}

impl TaggedVariant for RichTextCode {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "code";
}

/// A custom emoji.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextCustomEmoji {
    /// Unique identifier of the custom emoji. Use getCustomEmojiStickers to get full information about the sticker.
    pub custom_emoji_id: String,
    /// Alternative emoji for the custom emoji
    pub alternative_text: String,
}
impl RichTextCustomEmoji {
    /// Construct a value with only the required fields set.
    pub fn new(custom_emoji_id: impl Into<String>, alternative_text: impl Into<String>) -> Self {
        Self {
            custom_emoji_id: custom_emoji_id.into(),
            alternative_text: alternative_text.into(),
        }
    }
}

impl TaggedVariant for RichTextCustomEmoji {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "custom_emoji";
}

/// Formatted date and time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextDateTime {
    /// The text
    pub text: RichText,
    /// The Unix time associated with the entity
    pub unix_time: i64,
    /// The string that defines the formatting of the date and time. See date-time entity formatting for more details.
    pub date_time_format: String,
}
impl RichTextDateTime {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, unix_time: i64, date_time_format: impl Into<String>) -> Self {
        Self {
            text,
            unix_time,
            date_time_format: date_time_format.into(),
        }
    }
}

impl TaggedVariant for RichTextDateTime {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "date_time";
}

/// A text with an email address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextEmailAddress {
    /// The text
    pub text: RichText,
    /// The email address
    pub email_address: String,
}
impl RichTextEmailAddress {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, email_address: impl Into<String>) -> Self {
        Self {
            text,
            email_address: email_address.into(),
        }
    }
}

impl TaggedVariant for RichTextEmailAddress {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "email_address";
}

/// A hashtag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextHashtag {
    /// The text
    pub text: RichText,
    /// The hashtag
    pub hashtag: String,
}
impl RichTextHashtag {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, hashtag: impl Into<String>) -> Self {
        Self {
            text,
            hashtag: hashtag.into(),
        }
    }
}

impl TaggedVariant for RichTextHashtag {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "hashtag";
}

/// An italicized text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextItalic {
    /// The text
    pub text: RichText,
}
impl RichTextItalic {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text }
    }
}

impl TaggedVariant for RichTextItalic {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "italic";
}

/// A marked text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextMarked {
    /// The text
    pub text: RichText,
}
impl RichTextMarked {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text }
    }
}

impl TaggedVariant for RichTextMarked {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "marked";
}

/// A mathematical expression.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextMathematicalExpression {
    /// The expression in LaTeX format
    pub expression: String,
}
impl RichTextMathematicalExpression {
    /// Construct a value with only the required fields set.
    pub fn new(expression: impl Into<String>) -> Self {
        Self {
            expression: expression.into(),
        }
    }
}

impl TaggedVariant for RichTextMathematicalExpression {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "mathematical_expression";
}

/// A mention by a username.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextMention {
    /// The text
    pub text: RichText,
    /// The username
    pub username: String,
}
impl RichTextMention {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, username: impl Into<String>) -> Self {
        Self {
            text,
            username: username.into(),
        }
    }
}

impl TaggedVariant for RichTextMention {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "mention";
}

/// A text with a phone number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextPhoneNumber {
    /// The text
    pub text: RichText,
    /// The phone number
    pub phone_number: String,
}
impl RichTextPhoneNumber {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, phone_number: impl Into<String>) -> Self {
        Self {
            text,
            phone_number: phone_number.into(),
        }
    }
}

impl TaggedVariant for RichTextPhoneNumber {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "phone_number";
}

/// A reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextReference {
    /// Text of the reference
    pub text: RichText,
    /// The name of the reference
    pub name: String,
}
impl RichTextReference {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, name: impl Into<String>) -> Self {
        Self {
            text,
            name: name.into(),
        }
    }
}

impl TaggedVariant for RichTextReference {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "reference";
}

/// A link to a reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextReferenceLink {
    /// The link text
    pub text: RichText,
    /// The name of the reference
    pub reference_name: String,
}
impl RichTextReferenceLink {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, reference_name: impl Into<String>) -> Self {
        Self {
            text,
            reference_name: reference_name.into(),
        }
    }
}

impl TaggedVariant for RichTextReferenceLink {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "reference_link";
}

/// A text covered by a spoiler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextSpoiler {
    /// The text
    pub text: RichText,
}
impl RichTextSpoiler {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text }
    }
}

impl TaggedVariant for RichTextSpoiler {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "spoiler";
}

/// A strikethrough text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextStrikethrough {
    /// The text
    pub text: RichText,
}
impl RichTextStrikethrough {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text }
    }
}

impl TaggedVariant for RichTextStrikethrough {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "strikethrough";
}

/// A subscript text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextSubscript {
    /// The text
    pub text: RichText,
}
impl RichTextSubscript {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text }
    }
}

impl TaggedVariant for RichTextSubscript {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "subscript";
}

/// A superscript text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextSuperscript {
    /// The text
    pub text: RichText,
}
impl RichTextSuperscript {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text }
    }
}

impl TaggedVariant for RichTextSuperscript {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "superscript";
}

/// A mention of a Telegram user by their identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextTextMention {
    /// The text
    pub text: RichText,
    /// The mentioned user
    pub user: User,
}
impl RichTextTextMention {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, user: User) -> Self {
        Self { text, user }
    }
}

impl TaggedVariant for RichTextTextMention {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "text_mention";
}

/// An address in the TON blockchain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextTonAddress {
    /// Text of the address
    pub text: RichText,
    /// The address
    pub address: String,
}
impl RichTextTonAddress {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, address: impl Into<String>) -> Self {
        Self {
            text,
            address: address.into(),
        }
    }
}

impl TaggedVariant for RichTextTonAddress {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "ton_address";
}

/// An underlined text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextUnderline {
    /// The text
    pub text: RichText,
}
impl RichTextUnderline {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText) -> Self {
        Self { text }
    }
}

impl TaggedVariant for RichTextUnderline {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "underline";
}

/// A text with a link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextUrl {
    /// The text
    pub text: RichText,
    /// URL of the link
    pub url: String,
}
impl RichTextUrl {
    /// Construct a value with only the required fields set.
    pub fn new(text: RichText, url: impl Into<String>) -> Self {
        Self {
            text,
            url: url.into(),
        }
    }
}

impl TaggedVariant for RichTextUrl {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "url";
}

/// Describes an inline message sent by a guest bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentGuestMessage {
    /// Identifier of the sent inline message
    pub inline_message_id: String,
}

/// Describes an inline message sent by a Web App on behalf of a user.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SentWebAppMessage {
    /// Optional. Identifier of the sent inline message. Available only if there is an inline keyboard attached to the message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_message_id: Option<String>,
}

/// This object contains information about a user that was shared with the bot using a KeyboardButtonRequestUsers button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedUser {
    /// Identifier of the shared user. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so 64-bit integers or double-precision float types are safe for storing these identifiers. The bot may not have access to the user and could be unable to use this identifier, unless the user is already known to the bot by some other means.
    pub user_id: i64,
    /// Optional. First name of the user, if the name was requested by the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_name: Option<String>,
    /// Optional. Last name of the user, if the name was requested by the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_name: Option<String>,
    /// Optional. Username of the user, if the username was requested by the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Optional. Available sizes of the chat photo, if the photo was requested by the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<Vec<PhotoSize>>,
}

/// This object represents an incoming query from a forwarded message with a shared widget created by the bot. Use answerWidgetQuery to answer the query. Each user can send at most 5 queries per 5 seconds to the bot from all its widgets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SharedWidgetQuery {
    /// Unique identifier for this query
    pub id: String,
    /// Sender
    pub from: User,
    /// Type of the query
    #[serde(rename = "type")]
    pub kind: WidgetQueryType,
    /// Data of the query, 1-64 bytes
    pub data: String,
    /// Unique identifier of the shared widget, which sent the query
    pub widget_id: String,
}

/// This object represents a shipping address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShippingAddress {
    /// Two-letter ISO 3166-1 alpha-2 country code
    pub country_code: String,
    /// State, if applicable
    pub state: String,
    /// City
    pub city: String,
    /// First line for the address
    pub street_line1: String,
    /// Second line for the address
    pub street_line2: String,
    /// Address post code
    pub post_code: String,
}

/// This object represents one shipping option.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShippingOption {
    /// Shipping option identifier
    pub id: String,
    /// Option title
    pub title: String,
    /// List of price portions
    pub prices: Vec<LabeledPrice>,
}
impl ShippingOption {
    /// Construct a value with only the required fields set.
    pub fn new(id: impl Into<String>, title: impl Into<String>, prices: Vec<LabeledPrice>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            prices,
        }
    }
}

/// This object contains information about an incoming shipping query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShippingQuery {
    /// Unique query identifier
    pub id: String,
    /// User who sent the query
    pub from: User,
    /// Bot-specified invoice payload
    pub invoice_payload: String,
    /// User specified shipping address
    pub shipping_address: ShippingAddress,
}

/// Describes an amount of Telegram Stars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarAmount {
    /// Integer amount of Telegram Stars, rounded to 0; can be negative
    pub amount: i64,
    /// Optional. The number of 1/1000000000 shares of Telegram Stars; from -999999999 to 999999999; can be negative if and only if amount is non-positive
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nanostar_amount: Option<i64>,
}

/// Describes a Telegram Star transaction. Note that if the buyer initiates a chargeback with the payment provider from whom they acquired Stars (e.g., Apple, Google) following this transaction, the refunded Stars will be deducted from the bot's balance. This is outside of Telegram's control.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StarTransaction {
    /// Unique identifier of the transaction. Coincides with the identifier of the original transaction for refund transactions. Coincides with SuccessfulPayment.telegram_payment_charge_id for successful incoming payments from users.
    pub id: String,
    /// Integer amount of Telegram Stars transferred by the transaction
    pub amount: i64,
    /// Optional. The number of 1/1000000000 shares of Telegram Stars transferred by the transaction; from 0 to 999999999
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nanostar_amount: Option<i64>,
    /// Date the transaction was created in Unix time
    pub date: i64,
    /// Optional. Source of an incoming transaction (e.g., a user purchasing goods or services, Fragment refunding a failed withdrawal). Only for incoming transactions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Box<TransactionPartner>>,
    /// Optional. Receiver of an outgoing transaction (e.g., a user for a purchase refund, Fragment for a withdrawal). Only for outgoing transactions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver: Option<Box<TransactionPartner>>,
}

/// Contains a list of Telegram Star transactions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StarTransactions {
    /// The list of transactions
    pub transactions: Vec<StarTransaction>,
}

/// This object represents a sticker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sticker {
    /// Identifier for this file, which can be used to download or reuse the file
    pub file_id: String,
    /// Unique identifier for this file, which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub file_unique_id: String,
    /// Type of the sticker, currently one of "regular", "mask", "custom_emoji". The type of the sticker is independent from its format, which is determined by the fields is_animated and is_video.
    #[serde(rename = "type")]
    pub kind: String,
    /// Sticker width
    pub width: i64,
    /// Sticker height
    pub height: i64,
    /// True, if the sticker is animated
    pub is_animated: bool,
    /// True, if the sticker is a video sticker
    pub is_video: bool,
    /// Optional. Sticker thumbnail in the .WEBP or .JPG format
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<PhotoSize>,
    /// Optional. Emoji associated with the sticker
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    /// Optional. Name of the sticker set to which the sticker belongs
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_name: Option<String>,
    /// Optional. For premium regular stickers, premium animation for the sticker
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub premium_animation: Option<File>,
    /// Optional. For mask stickers, the position where the mask should be placed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask_position: Option<MaskPosition>,
    /// Optional. For custom emoji stickers, unique identifier of the custom emoji
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_emoji_id: Option<String>,
    /// Optional. True, if the sticker must be repainted to a text color in messages, the color of the Telegram Premium badge in emoji status, white color on chat photos, or another appropriate color in other places
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_repainting: Option<bool>,
    /// Optional. File size in bytes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
}

/// This object represents a sticker set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StickerSet {
    /// Sticker set name
    pub name: String,
    /// Sticker set title
    pub title: String,
    /// Type of stickers in the set, currently one of "regular", "mask", "custom_emoji"
    pub sticker_type: String,
    /// List of all set stickers
    pub stickers: Vec<Sticker>,
    /// Optional. Sticker set thumbnail in the .WEBP, .TGS, or .WEBM format
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<PhotoSize>,
}

/// This object represents a story.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Story {
    /// Chat that posted the story
    pub chat: Chat,
    /// Unique identifier for the story in the chat
    pub id: i64,
}

/// Describes a clickable area on a story media.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoryArea {
    /// Position of the area
    pub position: AreaPosition,
    /// Type of the area
    #[serde(rename = "type")]
    pub kind: StoryAreaType,
}
impl StoryArea {
    /// Construct a value with only the required fields set.
    pub fn new(position: AreaPosition, kind: StoryAreaType) -> Self {
        Self { position, kind }
    }
}

/// Describes a story area pointing to an HTTP or `tg://` link. Currently, a story can have up to 3 link areas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryAreaTypeLink {
    /// HTTP or `tg://` URL to be opened when the area is clicked
    pub url: String,
}
impl StoryAreaTypeLink {
    /// Construct a value with only the required fields set.
    pub fn new(url: impl Into<String>) -> Self {
        Self { url: url.into() }
    }
}

impl TaggedVariant for StoryAreaTypeLink {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "link";
}

/// Describes a story area pointing to a location. Currently, a story can have up to 10 location areas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoryAreaTypeLocation {
    /// Location latitude in degrees
    pub latitude: f64,
    /// Location longitude in degrees
    pub longitude: f64,
    /// Optional. Address of the location
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<LocationAddress>,
}
impl StoryAreaTypeLocation {
    /// Construct a value with only the required fields set.
    pub fn new(latitude: f64, longitude: f64) -> Self {
        Self {
            latitude,
            longitude,
            address: None,
        }
    }
    /// Set [`Self::address`].
    #[must_use]
    pub fn address(mut self, value: LocationAddress) -> Self {
        self.address = Some(value);
        self
    }
}

impl TaggedVariant for StoryAreaTypeLocation {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "location";
}

/// Describes a story area pointing to a suggested reaction. Currently, a story can have up to 5 suggested reaction areas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryAreaTypeSuggestedReaction {
    /// Type of the reaction
    pub reaction_type: ReactionType,
    /// Optional. Pass True if the reaction area has a dark background
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_dark: Option<bool>,
    /// Optional. Pass True if reaction area corner is flipped
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_flipped: Option<bool>,
}
impl StoryAreaTypeSuggestedReaction {
    /// Construct a value with only the required fields set.
    pub fn new(reaction_type: ReactionType) -> Self {
        Self {
            reaction_type,
            is_dark: None,
            is_flipped: None,
        }
    }
    /// Set [`Self::is_dark`].
    #[must_use]
    pub fn is_dark(mut self, value: bool) -> Self {
        self.is_dark = Some(value);
        self
    }
    /// Set [`Self::is_flipped`].
    #[must_use]
    pub fn is_flipped(mut self, value: bool) -> Self {
        self.is_flipped = Some(value);
        self
    }
}

impl TaggedVariant for StoryAreaTypeSuggestedReaction {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "suggested_reaction";
}

/// Describes a story area pointing to a unique gift. Currently, a story can have at most 1 unique gift area.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryAreaTypeUniqueGift {
    /// Unique name of the gift
    pub name: String,
}
impl StoryAreaTypeUniqueGift {
    /// Construct a value with only the required fields set.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl TaggedVariant for StoryAreaTypeUniqueGift {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "unique_gift";
}

/// Describes a story area containing weather information. Currently, a story can have up to 3 weather areas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoryAreaTypeWeather {
    /// Temperature, in degree Celsius
    pub temperature: f64,
    /// Emoji representing the weather
    pub emoji: String,
    /// A color of the area background in the ARGB format
    pub background_color: i64,
}
impl StoryAreaTypeWeather {
    /// Construct a value with only the required fields set.
    pub fn new(temperature: f64, emoji: impl Into<String>, background_color: i64) -> Self {
        Self {
            temperature,
            emoji: emoji.into(),
            background_color,
        }
    }
}

impl TaggedVariant for StoryAreaTypeWeather {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "weather";
}

/// This object contains basic information about a successful payment. Note that if the buyer initiates a chargeback with the relevant payment provider following this transaction, the funds may be debited from your balance. This is outside of Telegram's control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuccessfulPayment {
    /// Three-letter ISO 4217 currency code, or "XTR" for payments in Telegram Stars
    pub currency: String,
    /// Total price in the smallest units of the currency (integer, not float/double). For example, for a price of US$ 1.45 pass amount = 145. See the exp parameter in currencies.json, it shows the number of digits past the decimal point for each currency (2 for the majority of currencies).
    pub total_amount: i64,
    /// Bot-specified invoice payload
    pub invoice_payload: String,
    /// Optional. Expiration date of the subscription, in Unix time; for recurring payments only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_expiration_date: Option<i64>,
    /// Optional. True, if the payment is a recurring payment for a subscription
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_recurring: Option<bool>,
    /// Optional. True, if the payment is the first payment for a subscription
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_first_recurring: Option<bool>,
    /// Optional. Identifier of the shipping option chosen by the user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shipping_option_id: Option<String>,
    /// Optional. Order information provided by the user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_info: Option<Box<OrderInfo>>,
    /// Telegram payment identifier
    pub telegram_payment_charge_id: String,
    /// Provider payment identifier
    pub provider_payment_charge_id: String,
}

/// Describes a service message about the failed approval of a suggested post. Currently, only caused by insufficient user funds at the time of approval.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SuggestedPostApprovalFailed {
    /// Optional. Message containing the suggested post whose approval has failed. Note that the Message object in this field will not contain the reply_to_message field even if it itself is a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_post_message: Option<Box<Message>>,
    /// Expected price of the post
    pub price: SuggestedPostPrice,
}

/// Describes a service message about the approval of a suggested post.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SuggestedPostApproved {
    /// Optional. Message containing the suggested post. Note that the Message object in this field will not contain the reply_to_message field even if it itself is a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_post_message: Option<Box<Message>>,
    /// Optional. Amount paid for the post
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<SuggestedPostPrice>,
    /// Date when the post will be published
    pub send_date: i64,
}

/// Describes a service message about the rejection of a suggested post.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SuggestedPostDeclined {
    /// Optional. Message containing the suggested post. Note that the Message object in this field will not contain the reply_to_message field even if it itself is a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_post_message: Option<Box<Message>>,
    /// Optional. Comment with which the post was declined
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

/// Contains information about a suggested post.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedPostInfo {
    /// State of the suggested post. Currently, it can be one of "pending", "approved", "declined".
    pub state: String,
    /// Optional. Proposed price of the post. If the field is omitted, then the post is unpaid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<SuggestedPostPrice>,
    /// Optional. Proposed send date of the post. If the field is omitted, then the post can be published at any time within 30 days at the sole discretion of the user or administrator who approves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_date: Option<i64>,
}

/// Describes a service message about a successful payment for a suggested post.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SuggestedPostPaid {
    /// Optional. Message containing the suggested post. Note that the Message object in this field will not contain the reply_to_message field even if it itself is a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_post_message: Option<Box<Message>>,
    /// Currency in which the payment was made. Currently, one of "XTR" for Telegram Stars or "TON" for TON grams.
    pub currency: String,
    /// Optional. The amount of the currency that was received by the channel in nanograms; for payments in TON grams only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<i64>,
    /// Optional. The amount of Telegram Stars that was received by the channel; for payments in Telegram Stars only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub star_amount: Option<StarAmount>,
}

/// Contains parameters of a post that is being suggested by the bot.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SuggestedPostParameters {
    /// Optional. Proposed price for the post. If the field is omitted, then the post is unpaid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<SuggestedPostPrice>,
    /// Optional. Proposed send date of the post. If specified, then the date must be between 300 second and 2678400 seconds (30 days) in the future. If the field is omitted, then the post can be published at any time within 30 days at the sole discretion of the user who approves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_date: Option<i64>,
}
impl SuggestedPostParameters {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            price: None,
            send_date: None,
        }
    }
    /// Set [`Self::price`].
    #[must_use]
    pub fn price(mut self, value: SuggestedPostPrice) -> Self {
        self.price = Some(value);
        self
    }
    /// Set [`Self::send_date`].
    #[must_use]
    pub fn send_date(mut self, value: i64) -> Self {
        self.send_date = Some(value);
        self
    }
}

/// Describes the price of a suggested post.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedPostPrice {
    /// Currency in which the post will be paid. Currently, must be one of "XTR" for Telegram Stars or "TON" for TON grams.
    pub currency: String,
    /// The amount of the currency that will be paid for the post in the smallest units of the currency, i.e. Telegram Stars or nanograms. Currently, price in Telegram Stars must be between 5 and 100000, and price in nanograms must be between 10000000 and 10000000000000.
    pub amount: i64,
}
impl SuggestedPostPrice {
    /// Construct a value with only the required fields set.
    pub fn new(currency: impl Into<String>, amount: i64) -> Self {
        Self {
            currency: currency.into(),
            amount,
        }
    }
}

/// Describes a service message about a payment refund for a suggested post.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SuggestedPostRefunded {
    /// Optional. Message containing the suggested post. Note that the Message object in this field will not contain the reply_to_message field even if it itself is a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_post_message: Option<Box<Message>>,
    /// Reason for the refund. Currently, one of "post_deleted" if the post was deleted within 24 hours of being posted or removed from scheduled messages without being posted, or "payment_refunded" if the payer refunded their payment.
    pub reason: String,
}

/// This object represents an inline button that switches the current user to inline mode in a chosen chat, with an optional default inline query.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SwitchInlineQueryChosenChat {
    /// Optional. The default inline query to be inserted in the input field. If left empty, only the bot's username will be inserted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Optional. True, if private chats with users can be chosen
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_user_chats: Option<bool>,
    /// Optional. True, if private chats with bots can be chosen
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_bot_chats: Option<bool>,
    /// Optional. True, if group and supergroup chats can be chosen
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_group_chats: Option<bool>,
    /// Optional. True, if channel chats can be chosen
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_channel_chats: Option<bool>,
}
impl SwitchInlineQueryChosenChat {
    /// Construct a value with only the required fields set.
    pub fn new() -> Self {
        Self {
            query: None,
            allow_user_chats: None,
            allow_bot_chats: None,
            allow_group_chats: None,
            allow_channel_chats: None,
        }
    }
    /// Set [`Self::query`].
    #[must_use]
    pub fn query(mut self, value: impl Into<String>) -> Self {
        self.query = Some(value.into());
        self
    }
    /// Set [`Self::allow_user_chats`].
    #[must_use]
    pub fn allow_user_chats(mut self, value: bool) -> Self {
        self.allow_user_chats = Some(value);
        self
    }
    /// Set [`Self::allow_bot_chats`].
    #[must_use]
    pub fn allow_bot_chats(mut self, value: bool) -> Self {
        self.allow_bot_chats = Some(value);
        self
    }
    /// Set [`Self::allow_group_chats`].
    #[must_use]
    pub fn allow_group_chats(mut self, value: bool) -> Self {
        self.allow_group_chats = Some(value);
        self
    }
    /// Set [`Self::allow_channel_chats`].
    #[must_use]
    pub fn allow_channel_chats(mut self, value: bool) -> Self {
        self.allow_channel_chats = Some(value);
        self
    }
}

/// This object contains information about the quoted part of a message that is replied to by the given message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextQuote {
    /// Text of the quoted part of a message that is replied to by the given message; may be empty if the quote was chosen from a rich message
    pub text: String,
    /// Optional. Special entities that appear in the quote. Currently, only bold, italic, underline, strikethrough, spoiler, custom_emoji, and date_time entities are kept in quotes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entities: Option<Vec<MessageEntity>>,
    /// Optional. Rich text of the quote if it was chosen from a rich message. May contain only plain text, RichTextBold, RichTextItalic, RichTextUnderline, RichTextStrikethrough, RichTextSpoiler, RichTextSubscript, RichTextSuperscript, RichTextDateTime, RichTextCustomEmoji, RichTextMathematicalExpression, and arrays of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rich_texts: Option<Vec<RichText>>,
    /// Approximate quote position in the original message in UTF-16 code units as specified by the sender. For quotes from rich messages, it is the position in the text formed by joining plain texts of all quotable texts of the message, separated by line feeds.
    pub position: i64,
    /// Optional. True, if the quote was chosen manually by the message sender. Otherwise, the quote was added automatically by the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_manual: Option<bool>,
}

/// This object represents an NFT in the TON blockchain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TonNft {
    /// Address of the NFT
    pub address: String,
    /// Optional. Address of the collection to which the NFT belongs; omitted if unknown
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_address: Option<String>,
    /// Index of the NFT among all NFTs from the collection as a decimal number
    pub index: String,
    /// Name of the NFT
    pub name: String,
    /// Description of the NFT
    pub description: String,
    /// Optional. Attributes of the NFT
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attributes: Option<Vec<TonNftAttribute>>,
    /// Optional. The unique gift corresponding to the NFT
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gift: Option<Box<UniqueGift>>,
}

/// This object represents an attribute of an NFT in the TON blockchain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TonNftAttribute {
    /// Trait type of the attribute
    pub trait_type: String,
    /// Value of the attribute
    pub value: String,
}

/// This object describes a TON wallet card, which is shown on the profile page of a user to everyone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TonWalletCard {
    /// Address of the wallet
    pub address: String,
    /// Balance of the wallet, in the smallest units of the cryptocurrency, as a decimal number
    pub amount: String,
    /// Stickers placed on the card
    pub stickers: Vec<TonWalletCardSticker>,
    /// Optional. Address of the NFT of one of the stickers, whose colors must be used for the card background; omitted if the default background must be used
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_nft_address: Option<String>,
}

/// This object describes a sticker on a TON wallet card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TonWalletCardSticker {
    /// Position of the sticker on the card
    pub position: AreaPosition,
    /// The NFT shown as the sticker
    pub nft: TonNft,
}

/// Describes a service message about a transfer with a TON wallet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TonWalletTransfer {
    /// Unique identifier of the transaction; may be empty if the transfer hasn't been sent yet
    pub transaction_id: String,
    /// Address of the transfer peer in the TON blockchain
    pub peer_address: String,
    /// The amount of transferred cryptocurrency, in the smallest units of the cryptocurrency, as a decimal number; negative for outgoing transfers
    pub amount: String,
    /// Optional. Comment added to the transfer; omitted if the comment is encrypted
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

/// Describes the affiliate program that issued the affiliate commission received via this transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransactionPartnerAffiliateProgram {
    /// Optional. Information about the bot that sponsored the affiliate program
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sponsor_user: Option<Box<User>>,
    /// The number of Telegram Stars received by the bot for each 1000 Telegram Stars received by the affiliate program sponsor from referred users
    pub commission_per_mille: i64,
}

impl TaggedVariant for TransactionPartnerAffiliateProgram {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "affiliate_program";
}

/// Describes a transaction with a chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransactionPartnerChat {
    /// Information about the chat
    pub chat: Chat,
    /// Optional. The gift sent to the chat by the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gift: Option<Box<Gift>>,
}

impl TaggedVariant for TransactionPartnerChat {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "chat";
}

/// Describes a withdrawal transaction with Fragment.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TransactionPartnerFragment {
    /// Optional. State of the transaction if the transaction is outgoing
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawal_state: Option<RevenueWithdrawalState>,
}

impl TaggedVariant for TransactionPartnerFragment {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "fragment";
}

/// Describes a transaction with an unknown source or recipient.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TransactionPartnerOther {}

impl TaggedVariant for TransactionPartnerOther {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "other";
}

/// Describes a withdrawal transaction to the Telegram Ads platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TransactionPartnerTelegramAds {}

impl TaggedVariant for TransactionPartnerTelegramAds {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "telegram_ads";
}

/// Describes a transaction with payment for paid broadcasting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransactionPartnerTelegramApi {
    /// The number of successful requests that exceeded regular limits and were therefore billed
    pub request_count: i64,
}

impl TaggedVariant for TransactionPartnerTelegramApi {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "telegram_api";
}

/// Describes a transaction with a user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransactionPartnerUser {
    /// Type of the transaction, currently one of "invoice_payment" for payments via invoices, "paid_media_payment" for payments for paid media, "gift_purchase" for gifts sent by the bot, "premium_purchase" for Telegram Premium subscriptions gifted by the bot, "business_account_transfer" for direct transfers from managed business accounts
    pub transaction_type: String,
    /// Information about the user
    pub user: User,
    /// Optional. Information about the affiliate that received a commission via this transaction. Can be available only for "invoice_payment" and "paid_media_payment" transactions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affiliate: Option<Box<AffiliateInfo>>,
    /// Optional. Bot-specified invoice payload. Can be available only for "invoice_payment" transactions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invoice_payload: Option<String>,
    /// Optional. The duration of the paid subscription. Can be available only for "invoice_payment" transactions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_period: Option<i64>,
    /// Optional. Information about the paid media bought by the user; for "paid_media_payment" transactions only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_media: Option<Vec<PaidMedia>>,
    /// Optional. Bot-specified paid media payload. Can be available only for "paid_media_payment" transactions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_media_payload: Option<String>,
    /// Optional. The gift sent to the user by the bot; for "gift_purchase" transactions only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gift: Option<Box<Gift>>,
    /// Optional. Number of months the gifted Telegram Premium subscription will be active for; for "premium_purchase" transactions only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub premium_subscription_duration: Option<i64>,
}

impl TaggedVariant for TransactionPartnerUser {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "user";
}

/// This object describes a unique gift that was upgraded from a regular gift.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UniqueGift {
    /// Identifier of the regular gift from which the gift was upgraded
    pub gift_id: String,
    /// Human-readable name of the regular gift from which this unique gift was upgraded
    pub base_name: String,
    /// Unique name of the gift. This name can be used in <https://t.me/nft/>... links and story areas.
    pub name: String,
    /// Unique number of the upgraded gift among gifts upgraded from the same regular gift
    pub number: i64,
    /// Model of the gift
    pub model: UniqueGiftModel,
    /// Symbol of the gift
    pub symbol: UniqueGiftSymbol,
    /// Backdrop of the gift
    pub backdrop: UniqueGiftBackdrop,
    /// Optional. True, if the original regular gift was exclusively purchaseable by Telegram Premium subscribers
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_premium: Option<bool>,
    /// Optional. True, if the gift was used to craft another gift and isn't available anymore
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_burned: Option<bool>,
    /// Optional. True, if the gift is assigned from the TON blockchain and can't be resold or transferred in Telegram
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_from_blockchain: Option<bool>,
    /// Optional. The color scheme that can be used by the gift's owner for the chat's name, replies to messages and link previews; for business account gifts and gifts that are currently on sale only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colors: Option<UniqueGiftColors>,
    /// Optional. Information about the chat that published the gift
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher_chat: Option<Box<Chat>>,
}

/// This object describes the backdrop of a unique gift.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UniqueGiftBackdrop {
    /// Name of the backdrop
    pub name: String,
    /// Colors of the backdrop
    pub colors: UniqueGiftBackdropColors,
    /// The number of unique gifts that receive this backdrop for every 1000 gifts upgraded
    pub rarity_per_mille: i64,
}

/// This object describes the colors of the backdrop of a unique gift.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UniqueGiftBackdropColors {
    /// The color in the center of the backdrop in RGB format
    pub center_color: i64,
    /// The color on the edges of the backdrop in RGB format
    pub edge_color: i64,
    /// The color to be applied to the symbol in RGB format
    pub symbol_color: i64,
    /// The color for the text on the backdrop in RGB format
    pub text_color: i64,
}

/// This object contains information about the color scheme for a user's name, message replies and link previews based on a unique gift.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UniqueGiftColors {
    /// Custom emoji identifier of the unique gift's model
    pub model_custom_emoji_id: String,
    /// Custom emoji identifier of the unique gift's symbol
    pub symbol_custom_emoji_id: String,
    /// Main color used in light themes; RGB format
    pub light_theme_main_color: i64,
    /// List of 1-3 additional colors used in light themes; RGB format
    pub light_theme_other_colors: Vec<i64>,
    /// Main color used in dark themes; RGB format
    pub dark_theme_main_color: i64,
    /// List of 1-3 additional colors used in dark themes; RGB format
    pub dark_theme_other_colors: Vec<i64>,
}

/// Describes a service message about a unique gift that was sent or received.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UniqueGiftInfo {
    /// Information about the gift
    pub gift: UniqueGift,
    /// Origin of the gift. Currently, either "upgrade" for gifts upgraded from regular gifts, "transfer" for gifts transferred from other users or channels, "resale" for gifts bought from other users, "gifted_upgrade" for upgrades purchased after the gift was sent, or "offer" for gifts bought or sold through gift purchase offers.
    pub origin: String,
    /// Optional. Text of the message that was added to the gift
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Optional. Special entities that appear in the text
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entities: Option<Vec<MessageEntity>>,
    /// Optional. True, if the sender and gift text are shown only to the gift receiver; otherwise, everyone will be able to see them
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_private: Option<bool>,
    /// Optional. For gifts bought from other users, the currency in which the payment for the gift was done. Currently, one of "XTR" for Telegram Stars or "TON" for TON grams.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_resale_currency: Option<String>,
    /// Optional. For gifts bought from other users, the price paid for the gift in either Telegram Stars or nanograms
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_resale_amount: Option<i64>,
    /// Optional. Unique identifier of the received gift for the bot; only present for gifts received on behalf of business accounts
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_gift_id: Option<String>,
    /// Optional. Number of Telegram Stars that must be paid to transfer the gift; omitted if the bot cannot transfer the gift
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer_star_count: Option<i64>,
    /// Optional. Point in time (Unix timestamp) when the gift can be transferred. If it is in the past, then the gift can be transferred now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_transfer_date: Option<i64>,
}

/// This object describes the model of a unique gift.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UniqueGiftModel {
    /// Name of the model
    pub name: String,
    /// The sticker that represents the unique gift
    pub sticker: Sticker,
    /// The number of unique gifts that receive this model for every 1000 gift upgrades. Always 0 for crafted gifts.
    pub rarity_per_mille: i64,
    /// Optional. Rarity of the model if it is a crafted model. Currently, can be "uncommon", "rare", "epic", or "legendary".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rarity: Option<String>,
}

/// This object describes the symbol shown on the pattern of a unique gift.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UniqueGiftSymbol {
    /// Name of the symbol
    pub name: String,
    /// The sticker that represents the unique gift
    pub sticker: Sticker,
    /// The number of unique gifts that receive this model for every 1000 gifts upgraded
    pub rarity_per_mille: i64,
}

/// This object represents an incoming update. At most one of the optional fields can be present in any given update.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Update {
    /// The update's unique identifier. Update identifiers start from a certain positive number and increase sequentially. This identifier becomes especially handy if you're using webhooks, since it allows you to ignore repeated updates or to restore the correct update sequence, should they get out of order. If there are no new updates for at least a week, then identifier of the next update will be chosen randomly instead of sequentially.
    pub update_id: i64,
    /// Optional. New incoming message of any kind - text, photo, sticker, etc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<Box<Message>>,
    /// Optional. New version of a message that is known to the bot and was edited. This update may at times be triggered by changes to message fields that are either unavailable or not actively used by your bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_message: Option<Box<Message>>,
    /// Optional. New incoming channel post of any kind - text, photo, sticker, etc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_post: Option<Box<Message>>,
    /// Optional. New version of a channel post that is known to the bot and was edited. This update may at times be triggered by changes to message fields that are either unavailable or not actively used by your bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_channel_post: Option<Box<Message>>,
    /// Optional. The bot was connected to or disconnected from a business account, or a user edited an existing connection with the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_connection: Option<Box<BusinessConnection>>,
    /// Optional. New message from a connected business account
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_message: Option<Box<Message>>,
    /// Optional. New version of a message from a connected business account
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_business_message: Option<Box<Message>>,
    /// Optional. Messages were deleted from a connected business account
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_business_messages: Option<Box<BusinessMessagesDeleted>>,
    /// Optional. New guest message. The bot can use the field Message.guest_query_id and the method answerGuestQuery to send a message in response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest_message: Option<Box<Message>>,
    /// Optional. A reaction to a message was changed by a user. The bot must be an administrator in the chat and must explicitly specify "message_reaction" in the list of allowed_updates to receive these updates. The update isn't received for reactions set by bots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_reaction: Option<Box<MessageReactionUpdated>>,
    /// Optional. Reactions to a message with anonymous reactions were changed. The bot must be an administrator in the chat and must explicitly specify "message_reaction_count" in the list of allowed_updates to receive these updates. The updates are grouped and can be sent with delay up to a few minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_reaction_count: Option<Box<MessageReactionCountUpdated>>,
    /// Optional. New incoming inline query
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_query: Option<Box<InlineQuery>>,
    /// Optional. The result of an inline query that was chosen by a user and sent to their chat partner. Please see our documentation on the feedback collecting for details on how to enable these updates for your bot. The updates can also be enabled using the parameter inline_feedback_share_denominator of the method setMySettings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_inline_result: Option<Box<ChosenInlineResult>>,
    /// Optional. New incoming callback query
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_query: Option<Box<CallbackQuery>>,
    /// Optional. New incoming query from a widget in a message sent by the bot or via the bot
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget_query: Option<Box<WidgetQuery>>,
    /// Optional. New incoming query from a forwarded message with a shared widget
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_widget_query: Option<Box<SharedWidgetQuery>>,
    /// Optional. New incoming shipping query. Only for invoices with flexible price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shipping_query: Option<Box<ShippingQuery>>,
    /// Optional. New incoming pre-checkout query. Contains full information about checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_checkout_query: Option<Box<PreCheckoutQuery>>,
    /// Optional. A user purchased paid media with a non-empty payload sent by the bot in a non-channel chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchased_paid_media: Option<Box<PaidMediaPurchased>>,
    /// Optional. New poll state. Bots receive only updates about manually stopped polls and polls, which are sent by the bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<Box<Poll>>,
    /// Optional. A user changed their answer in a non-anonymous poll. Bots receive new votes only in polls that were sent by the bot itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_answer: Option<Box<PollAnswer>>,
    /// Optional. The bot's chat member status was updated in a chat. For private chats, this update is received only when the bot is blocked or unblocked by the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub my_chat_member: Option<Box<ChatMemberUpdated>>,
    /// Optional. A chat member's status was updated in a chat. The bot must be an administrator in the chat and must explicitly specify "chat_member" in the list of allowed_updates to receive these updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_member: Option<Box<ChatMemberUpdated>>,
    /// Optional. A request to join the chat has been sent. The bot must have the can_invite_users administrator right in the chat to receive these updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_join_request: Option<Box<ChatJoinRequest>>,
    /// Optional. A chat boost was added or changed. The bot must be an administrator in the chat to receive these updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_boost: Option<Box<ChatBoostUpdated>>,
    /// Optional. A boost was removed from a chat. The bot must be an administrator in the chat to receive these updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_chat_boost: Option<Box<ChatBoostRemoved>>,
    /// Optional. A new bot was created to be managed by the bot, or token or owner of a managed bot was changed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_bot: Option<Box<ManagedBotUpdated>>,
    /// Optional. User payment subscription has changed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription: Option<Box<BotSubscriptionUpdated>>,
    /// Optional. A user asked the bot to stop the generation of a message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_message_generation: Option<Box<MessageGenerationStopped>>,
    /// Unknown top-level fields, including future update kinds.
    #[serde(flatten, default)]
    pub extra: BTreeMap<String, Value>,
}

/// This object represents a Telegram user or bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    /// Unique identifier for this user or bot. This number may have more than 32 significant bits and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a 64-bit integer or double-precision float type are safe for storing this identifier.
    pub id: i64,
    /// True, if this user is a bot
    pub is_bot: bool,
    /// User's or bot's first name
    pub first_name: String,
    /// Optional. User's or bot's last name
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_name: Option<String>,
    /// Optional. User's or bot's username
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Optional. IETF language tag of the user's language
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String>,
    /// Optional. True, if this user is a Telegram Premium user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_premium: Option<bool>,
    /// Optional. True, if this user added the bot to the attachment menu
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_to_attachment_menu: Option<bool>,
}
impl User {
    /// Construct a value with only the required fields set.
    pub fn new(id: i64, is_bot: bool, first_name: impl Into<String>) -> Self {
        Self {
            id,
            is_bot,
            first_name: first_name.into(),
            last_name: None,
            username: None,
            language_code: None,
            is_premium: None,
            added_to_attachment_menu: None,
        }
    }
    /// Set [`Self::last_name`].
    #[must_use]
    pub fn last_name(mut self, value: impl Into<String>) -> Self {
        self.last_name = Some(value.into());
        self
    }
    /// Set [`Self::username`].
    #[must_use]
    pub fn username(mut self, value: impl Into<String>) -> Self {
        self.username = Some(value.into());
        self
    }
    /// Set [`Self::language_code`].
    #[must_use]
    pub fn language_code(mut self, value: impl Into<String>) -> Self {
        self.language_code = Some(value.into());
        self
    }
    /// Set [`Self::is_premium`].
    #[must_use]
    pub fn is_premium(mut self, value: bool) -> Self {
        self.is_premium = Some(value);
        self
    }
    /// Set [`Self::added_to_attachment_menu`].
    #[must_use]
    pub fn added_to_attachment_menu(mut self, value: bool) -> Self {
        self.added_to_attachment_menu = Some(value);
        self
    }
}

/// This object represents a list of boosts added to a chat by a user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserChatBoosts {
    /// The list of boosts added to the chat by the user
    pub boosts: Vec<ChatBoost>,
}

/// This object represents the audios displayed on a user's profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserProfileAudios {
    /// Total number of profile audios for the target user
    pub total_count: i64,
    /// Requested profile audios
    pub audios: Vec<Audio>,
}

/// This object represent a user's profile pictures.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserProfilePhotos {
    /// Total number of profile pictures the target user has
    pub total_count: i64,
    /// Requested profile pictures (in up to 4 sizes each)
    pub photos: Vec<Vec<PhotoSize>>,
}

/// This object describes the rating of a user based on their Telegram Star spendings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserRating {
    /// Current level of the user, indicating their reliability when purchasing digital goods and services. A higher level suggests a more trustworthy customer; a negative level is likely reason for concern.
    pub level: i64,
    /// Numerical value of the user's rating; the higher the rating, the better
    pub rating: i64,
    /// The rating value required to get the current level
    pub current_level_rating: i64,
    /// Optional. The rating value required to get to the next level; omitted if the maximum level was reached
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_level_rating: Option<i64>,
}

/// This object contains information about the users whose identifiers were shared with the bot using a KeyboardButtonRequestUsers button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsersShared {
    /// Identifier of the request
    pub request_id: i64,
    /// Information about users shared with the bot
    pub users: Vec<SharedUser>,
}

/// This object represents a venue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Venue {
    /// Venue location. Can't be a live location.
    pub location: Location,
    /// Name of the venue
    pub title: String,
    /// Address of the venue
    pub address: String,
    /// Optional. Foursquare identifier of the venue
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foursquare_id: Option<String>,
    /// Optional. Foursquare type of the venue. (For example, "arts_entertainment/default", "arts_entertainment/aquarium" or "food/icecream".)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foursquare_type: Option<String>,
    /// Optional. Google Places identifier of the venue
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_place_id: Option<String>,
    /// Optional. Google Places type of the venue. (See supported types.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_place_type: Option<String>,
}

/// This object represents a video file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Video {
    /// Identifier for this file, which can be used to download or reuse the file
    pub file_id: String,
    /// Unique identifier for this file, which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub file_unique_id: String,
    /// Video width as defined by the sender
    pub width: i64,
    /// Video height as defined by the sender
    pub height: i64,
    /// Duration of the video in seconds as defined by the sender
    pub duration: i64,
    /// Optional. Video thumbnail
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<PhotoSize>,
    /// Optional. Available sizes of the cover of the video in the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<Vec<PhotoSize>>,
    /// Optional. Timestamp in seconds from which the video will play in the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_timestamp: Option<i64>,
    /// Optional. List of available qualities of the video
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qualities: Option<Vec<VideoQuality>>,
    /// Optional. Original filename as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    /// Optional. MIME type of the file as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Optional. File size in bytes. It can be bigger than 2^31 and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
}

/// This object represents a service message about a video chat ended in the chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoChatEnded {
    /// Video chat duration in seconds
    pub duration: i64,
}

/// This object represents a service message about new members invited to a video chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoChatParticipantsInvited {
    /// New members that were invited to the video chat
    pub users: Vec<User>,
}

/// This object represents a service message about a video chat scheduled in the chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoChatScheduled {
    /// Point in time (Unix timestamp) when the video chat is supposed to be started by a chat administrator
    pub start_date: i64,
}

/// This object represents a service message about a video chat started in the chat. Currently holds no information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VideoChatStarted {}

/// This object represents a video message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoNote {
    /// Identifier for this file, which can be used to download or reuse the file
    pub file_id: String,
    /// Unique identifier for this file, which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub file_unique_id: String,
    /// Video width and height (diameter of the video message) as defined by the sender
    pub length: i64,
    /// Duration of the video in seconds as defined by the sender
    pub duration: i64,
    /// Optional. Video thumbnail
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<PhotoSize>,
    /// Optional. File size in bytes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
}

/// This object represents a video file of a specific quality.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoQuality {
    /// Identifier for this file, which can be used to download or reuse the file
    pub file_id: String,
    /// Unique identifier for this file, which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub file_unique_id: String,
    /// Video width
    pub width: i64,
    /// Video height
    pub height: i64,
    /// Codec that was used to encode the video, for example, "h264", "h265", or "av01"
    pub codec: String,
    /// Optional. File size in bytes. It can be bigger than 2^31 and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
}

/// This object represents a voice note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Voice {
    /// Identifier for this file, which can be used to download or reuse the file
    pub file_id: String,
    /// Unique identifier for this file, which is supposed to be the same over time and for different bots. Can't be used to download or reuse the file.
    pub file_unique_id: String,
    /// Duration of the audio in seconds as defined by the sender
    pub duration: i64,
    /// Optional. MIME type of the file as defined by the sender
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Optional. File size in bytes. It can be bigger than 2^31 and some programming languages may have difficulty/silent defects in interpreting it. But it has at most 52 significant bits, so a signed 64-bit integer or double-precision float type are safe for storing this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
}

/// Describes data sent from a Web App to the bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebAppData {
    /// The data. Be aware that a bad client can send arbitrary data in this field.
    pub data: String,
    /// Text of the web_app keyboard button from which the Web App was opened. Be aware that a bad client can send arbitrary data in this field.
    pub button_text: String,
}

/// Describes a Web App.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebAppInfo {
    /// An HTTPS URL of a Web App to be opened with additional data as specified in Initializing Web Apps
    pub url: String,
}
impl WebAppInfo {
    /// Construct a value with only the required fields set.
    pub fn new(url: impl Into<String>) -> Self {
        Self { url: url.into() }
    }
}

/// Describes the current status of a webhook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookInfo {
    /// Webhook URL, may be empty if webhook is not set up
    pub url: String,
    /// True, if a custom certificate was provided for webhook certificate checks
    pub has_custom_certificate: bool,
    /// Number of updates awaiting delivery
    pub pending_update_count: i64,
    /// Optional. Currently used webhook IP address
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip_address: Option<String>,
    /// Optional. Unix time for the most recent error that happened when trying to deliver an update via webhook
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_date: Option<i64>,
    /// Optional. Error message in human-readable format for the most recent error that happened when trying to deliver an update via webhook
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_message: Option<String>,
    /// Optional. Unix time of the most recent error that happened when trying to synchronize available updates with Telegram datacenters
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synchronization_error_date: Option<i64>,
    /// Optional. The maximum allowed number of simultaneous HTTPS connections to the webhook for update delivery
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_connections: Option<i64>,
    /// Optional. A list of update types the bot is subscribed to. Defaults to all update types except chat_member, message_reaction, and message_reaction_count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_updates: Option<Vec<String>>,
}

/// This object describes an HTML widget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Widget {
    /// Optional. Unique identifier of the shared widget, which can be used to send the widget again using the method sendSharedWidget; omitted if the widget isn't shared
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Optional. Width of the widget in logical pixels; omitted if the widget must occupy the whole width of the message bubble
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// Optional. Height of the widget in logical pixels; omitted if the height of the widget isn't fixed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    /// HTML code of the widget
    pub html: String,
    /// Optional. Public data of the widget, which is available wherever the widget is shown. All messages with a shared widget have the same public data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_data: Option<String>,
    /// Optional. Data of the widget, which is specific to the message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_data: Option<String>,
}

/// This object represents an incoming query from a widget in a message sent by the bot or via the bot. Use answerWidgetQuery to answer the query. Each user can send at most 5 queries per 5 seconds to the bot from all its widgets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WidgetQuery {
    /// Unique identifier for this query
    pub id: String,
    /// Sender
    pub from: User,
    /// Optional. Chat with the message containing the widget; omitted if the widget is in an inline message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<Box<Chat>>,
    /// Optional. Identifier of the message containing the widget; omitted if the widget is in an inline message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<i64>,
    /// Optional. Identifier of the inline message containing the widget
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_message_id: Option<String>,
    /// Global identifier, uniquely corresponding to the chat to which the message with the widget was sent
    pub chat_instance: String,
    /// Optional. For widgets in inline messages, type of the chat to which the message was sent. Can be either "sender" for a private chat with the inline query sender, "private", "group", "supergroup", or "channel".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_type: Option<String>,
    /// Type of the query
    #[serde(rename = "type")]
    pub kind: WidgetQueryType,
    /// Data of the query, 1-64 bytes
    pub data: String,
    /// Optional. Unique identifier of the shared widget, which sent the query; omitted if the widget isn't shared
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget_id: Option<String>,
}

/// The query contains data for the bot.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WidgetQueryTypeData {
    /// Optional. TON wallet card of the user who sent the query, if it was sent to the bot along with the query
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallet_card: Option<TonWalletCard>,
}

impl TaggedVariant for WidgetQueryTypeData {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "data";
}

/// The query notifies the bot about a transaction sent from a TON wallet of the user who sent the query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetQueryTypeSentTransaction {
    /// The wallet from which the transaction was sent
    pub wallet: WidgetQueryWallet,
    /// Value of msg_hash of the transaction
    pub msg_hash: String,
}

impl TaggedVariant for WidgetQueryTypeSentTransaction {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "sent_transaction";
}

/// The query contains data signed by a TON wallet of the user who sent the query. The data is signed for the domain bot`<bot_id>`, where `<bot_id>` is the identifier of the bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetQueryTypeSignData {
    /// The wallet that signed the data
    pub wallet: WidgetQueryWallet,
    /// JSON-serialized signed data
    pub sign_data: String,
}

impl TaggedVariant for WidgetQueryTypeSignData {
    const TAG_KEY: &'static str = "type";
    const TAG_VALUE: &'static str = "sign_data";
}

/// This object describes a TON wallet of the user, which is used in a query from a widget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetQueryWallet {
    /// Address of the wallet
    pub address: String,
    /// Balance of the wallet, in the smallest units of the cryptocurrency, as a decimal number
    pub amount: String,
    /// Optional. Hex-encoded public key of the wallet; omitted if unknown
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    /// Optional. Base64-encoded serialized StateInit of the wallet contract; omitted if and only if public_key is omitted
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_init: Option<String>,
}

/// This object represents a service message about a user allowing a bot to write messages after adding it to the attachment menu, launching a Web App from a link, or accepting an explicit request from a Web App sent by the method requestWriteAccess, or about a user being invited to the private chat with the bot by the owner of the bot.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WriteAccessAllowed {
    /// Optional. True, if the access was granted after the user accepted an explicit request from a Web App sent by the method requestWriteAccess
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_request: Option<bool>,
    /// Optional. Name of the Web App, if the access was granted when the Web App was launched from a link
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_app_name: Option<String>,
    /// Optional. True, if the access was granted when the bot was added to the attachment or side menu
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_attachment_menu: Option<bool>,
    /// Optional. The owner of the bot, if the access was granted when the owner invited the user to the private chat with the bot. Bot owners can invite up to 10 users at once by pressing the link `https://t.me/botinvite/<bot_username>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inviter: Option<Box<User>>,
}
