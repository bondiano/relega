//! Matchers for Telegram messages. Only a successful match owns a payload.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

use relega_types::model::{Message, MessageEntity};

use crate::update::parse_command;

/// A leading Telegram command matched by name and optional bot address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// Everything after the command, with the separating whitespace removed.
    pub args: String,
}

/// A text message without a leading command entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text(pub String);

/// A media caption and its caption entities, separate from message text.
#[derive(Debug, Clone, PartialEq)]
pub struct Caption {
    /// Raw UTF-8 caption text.
    pub text: String,
    /// Entities belonging to this caption.
    pub entities: Vec<MessageEntity>,
}

/// The last size supplied in a Telegram photo message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Photo {
    /// Telegram file identifier for downloading or reusing this photo.
    pub file_id: String,
}

/// Accept only messages sent in a private chat.
pub fn private(message: &Message) -> bool {
    message.chat.kind == "private"
}

fn has_command_entity(message: &Message) -> bool {
    message.entities.as_ref().is_some_and(|entities| {
        entities
            .iter()
            .any(|e| e.offset == 0 && e.kind == "bot_command")
    })
}

/// Match a bare command such as `/media`. The slash in `name` is optional.
/// Use [`command_for`] to also accept a command addressed to a specific bot.
pub fn command(name: &str) -> impl Fn(&Message) -> Option<Command> {
    command_matcher(name, None)
}

/// Match `/name` and `/name@username` ignoring ASCII case.
/// The leading slash in `name` and the at sign in `username` are optional.
pub fn command_for<'a>(
    name: &'a str,
    username: &'a str,
) -> impl Fn(&Message) -> Option<Command> + 'a {
    command_matcher(name, Some(username.strip_prefix('@').unwrap_or(username)))
}

fn command_matcher<'a>(
    name: &'a str,
    username: Option<&'a str>,
) -> impl Fn(&Message) -> Option<Command> + 'a {
    let name = name.strip_prefix('/').unwrap_or(name);
    move |message| {
        let parsed = parse_command(message)?;
        (parsed.matches_name(name) && parsed.matches_bot(username)).then(|| Command {
            args: parsed.args.to_owned(),
        })
    }
}

fn plain_text(message: &Message) -> Option<&str> {
    if has_command_entity(message) {
        return None;
    }
    message.text.as_deref()
}

/// Match text without a leading command, preserving all original whitespace.
pub fn text(message: &Message) -> Option<Text> {
    plain_text(message).map(|value| Text(value.to_owned()))
}

/// Match a case-sensitive literal without a leading command entity.
pub fn exact(value: &str) -> impl Fn(&Message) -> Option<Text> {
    move |message| (plain_text(message)? == value).then(|| Text(value.to_owned()))
}

/// Match a media caption together with its caption entities, never falling back to `text`.
pub fn caption(message: &Message) -> Option<Caption> {
    let text = message.caption.as_deref()?;
    Some(Caption {
        text: text.to_owned(),
        entities: message.caption_entities.clone().unwrap_or_default(),
    })
}

/// Match a photo with at least one size. Only the final file identifier is cloned.
pub fn photo(message: &Message) -> Option<Photo> {
    Some(Photo {
        file_id: message.photo.as_ref()?.last()?.file_id.clone(),
    })
}
