//! Matchers for Telegram messages. Only a successful match owns a payload.

use alloc::borrow::ToOwned;
use alloc::string::String;

use relega_types::model::{Message, MessageEntity};

/// A leading Telegram command matched by name and optional bot address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// Everything after the command, with the separating whitespace removed.
    pub args: String,
}

/// A text message without a leading command entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text(pub String);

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

fn command_entity(message: &Message) -> Option<&MessageEntity> {
    message
        .entities
        .as_ref()?
        .iter()
        .find(|entity| entity.offset == 0 && entity.kind == "bot_command")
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
        let entity = command_entity(message)?;
        let text = message.text.as_deref()?;
        // Telegram counts UTF-16 units. For an ASCII command beginning at offset
        // zero these equal byte offsets, even if the arguments contain emoji.
        let (token, rest) = text.split_at_checked(usize::try_from(entity.length).ok()?)?;
        if !token.is_ascii() || !(rest.is_empty() || rest.starts_with(char::is_whitespace)) {
            return None;
        }
        let token = token.strip_prefix('/')?;
        let command = match token.split_once('@') {
            Some((cmd, bot)) if !bot.is_empty() && bot.eq_ignore_ascii_case(username?) => cmd,
            Some(_) => return None,
            None => token,
        };
        (!command.is_empty() && command.eq_ignore_ascii_case(name)).then(|| Command {
            args: rest.trim_start().to_owned(),
        })
    }
}

fn plain_text(message: &Message) -> Option<&str> {
    if command_entity(message).is_some() {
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

/// Match a photo with at least one size. Only the final file identifier is cloned.
pub fn photo(message: &Message) -> Option<Photo> {
    Some(Photo {
        file_id: message.photo.as_ref()?.last()?.file_id.clone(),
    })
}
