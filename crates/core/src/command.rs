//! Typed slash commands (`BotCommands`) and argument parsing helpers.
//!
//! Pair [`BotCommands`] with `#[derive(BotCommands)]` (from `relega-macros`, re-exported
//! by `relega` and `relega-flow`) to unify command parsing, argument validation, and
//! command descriptors in a single enum across Telegram, WebSocket, Discord, CLI, and
//! `no_std` device transports.

use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
use core::str::{self, FromStr, SplitWhitespace};

#[cfg(feature = "telegram")]
use relega_telegram_types::model::{Message, Update};

#[cfg(feature = "telegram")]
use crate::metadata::CommandSpec;
#[cfg(feature = "telegram")]
use crate::router::CommandMatcher;
#[cfg(feature = "telegram")]
use crate::update::parse_command;

/// Split a plain text line starting with `/command` (optionally `/command@target`)
/// into `(name, args)`.
///
/// Works on any transport (WebSocket, Discord, CLI, UART) without Telegram types.
#[must_use]
pub fn split_text_command(input: &str) -> Option<(&str, &str)> {
    let trimmed = input.trim();
    let rest = trimmed.strip_prefix('/')?;
    let (head, args) = match rest.find(char::is_whitespace) {
        Some(idx) => (&rest[..idx], rest[idx..].trim()),
        None => (rest, ""),
    };
    let name = head.split('@').next().unwrap_or(head);
    if name.is_empty() {
        return None;
    }
    Some((name, args))
}

/// Errors produced when parsing typed command arguments (missing, malformed, or trailing tokens).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommandArgsError {
    /// Command was invoked without the required argument (for example `/limit`).
    MissingArgument {
        /// Normalized command name.
        command: String,
    },
    /// Argument failed `FromStr` parsing (for example `/limit abc`).
    InvalidArgument {
        /// Normalized command name.
        command: String,
        /// Raw argument token supplied by the user.
        raw: String,
        /// Error text returned by `T::from_str`.
        reason: String,
    },
    /// Additional unexpected tokens followed the argument (for example `/limit 5 extra`).
    UnexpectedExtraArgs {
        /// Normalized command name.
        command: String,
        /// First unexpected trailing token.
        extra: String,
    },
}

impl fmt::Display for CommandArgsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingArgument { command } => {
                write!(f, "missing required argument for `/{command}`")
            }
            Self::InvalidArgument {
                command,
                raw,
                reason,
            } => write!(f, "invalid argument `{raw}` for `/{command}`: {reason}"),
            Self::UnexpectedExtraArgs { command, extra } => {
                write!(f, "unexpected extra argument `{extra}` for `/{command}`")
            }
        }
    }
}

impl Error for CommandArgsError {}

impl From<CommandArgsError> for String {
    fn from(err: CommandArgsError) -> Self {
        err.to_string()
    }
}

/// Control-flow outcome returned by a typed command handler when composed with fallback
/// dispatch (such as `DialogPlugin::on_commands`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandOutcome {
    /// Command was handled; stop further dispatch for this update.
    Handled,
    /// Command was not consumed here; continue dispatch (for example to dialog triggers).
    Pass,
}

/// Typed enum of Telegram slash commands, typically derived via `#[derive(BotCommands)]`.
///
/// Unifies command matching, typed argument parsing, and `setMyCommands` menu metadata
/// in a single enum so handlers never write manual `if cmd.matches_name(...)` branches
/// or maintain duplicate command descriptor tables.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `BotCommands`",
    label = "command enum must derive `BotCommands`",
    note = "add `#[derive(BotCommands)]` to `{Self}` or pass a `BotCommands` enum as the handler's first parameter"
)]
pub trait BotCommands: Sized + Send + 'static {
    /// Static `(name, description)` entries in declaration order for `setMyCommands`.
    ///
    /// Hidden or undescribed variants are omitted so every entry is directly usable with
    /// Telegram's `setMyCommands` API and `relega-i18n` localization helpers.
    const DESCRIPTIONS: &'static [(&'static str, &'static str)];

    /// Primary normalized slash-command name (without leading `/`, ASCII-lowercase)
    /// for this command variant.
    fn command_name(&self) -> &'static str;

    /// Primary normalized slash-command name followed by any configured aliases
    /// for this command variant.
    fn command_names(&self) -> &'static [&'static str];

    /// Parse a leading Telegram command (`name` with or without `/`, trimmed `args`).
    ///
    /// Returns `None` when `name` does not match any command or alias in this enum.
    /// Returns `Some(Ok(cmd))` on a valid match and `Some(Err(err))` when a known
    /// command received missing, invalid, or extraneous arguments.
    fn parse_command(name: &str, args: &str) -> Option<Result<Self, CommandArgsError>>;

    /// Parse a plain text message starting with `/command` (for WebSocket, Discord,
    /// CLI, or `no_std` device transports).
    ///
    /// Returns `None` if `input` does not start with a recognized command or alias.
    #[must_use]
    fn parse_text(input: &str) -> Option<Result<Self, CommandArgsError>> {
        let (name, args) = split_text_command(input)?;
        Self::parse_command(name, args)
    }

    /// Build [`CommandSpec`] descriptors from [`Self::DESCRIPTIONS`] for [`crate::metadata::PluginMeta`].
    #[cfg(feature = "telegram")]
    #[must_use]
    fn command_specs() -> Vec<CommandSpec> {
        Self::DESCRIPTIONS
            .iter()
            .filter(|(_, desc)| !desc.trim().is_empty())
            .map(|(name, desc)| CommandSpec::from_raw(name, desc))
            .collect()
    }

    /// Parse directly from a Telegram [`Message`], verifying optional `@bot` targeting.
    #[cfg(feature = "telegram")]
    #[must_use]
    fn parse_message(
        message: &Message,
        bot_username: Option<&str>,
    ) -> Option<Result<Self, CommandArgsError>> {
        let parsed = parse_command(message)?;
        if !parsed.matches_bot(bot_username) {
            return None;
        }
        Self::parse_command(parsed.name, parsed.args)
    }

    /// Parse directly from a Telegram [`Update`] (`message` updates only), verifying `@bot` targeting.
    #[cfg(feature = "telegram")]
    #[must_use]
    fn parse_update(
        update: &Update,
        bot_username: Option<&str>,
    ) -> Option<Result<Self, CommandArgsError>> {
        Self::parse_message(update.message.as_deref()?, bot_username)
    }
}

/// Slash-command trigger accepted by dialog and flow command-binding APIs.
///
/// Implemented for every typed `#[derive(BotCommands)]` variant (automatically including
/// its `#[command(alias = "...")]` aliases), `CommandMatcher` (`command(...)`,
/// `commands([...])`, `command_for(...)`), and plain command strings (`&str`, `String`).
pub trait CommandTrigger: Sized {
    /// Normalized command names (without leading `/`, ASCII-lowercase) matched by this trigger.
    fn trigger_command_names(&self) -> Vec<String>;

    /// Consume this trigger into normalized command names without unnecessary copies.
    fn into_trigger_command_names(self) -> Vec<String> {
        self.trigger_command_names()
    }
}

impl<C: BotCommands> CommandTrigger for C {
    fn trigger_command_names(&self) -> Vec<String> {
        self.command_names()
            .iter()
            .map(|name| (*name).to_owned())
            .collect()
    }
}

impl CommandTrigger for &str {
    fn trigger_command_names(&self) -> Vec<String> {
        vec![self.trim_start_matches('/').to_ascii_lowercase()]
    }
}

impl CommandTrigger for String {
    fn trigger_command_names(&self) -> Vec<String> {
        vec![self.trim_start_matches('/').to_ascii_lowercase()]
    }
}

impl CommandTrigger for &String {
    fn trigger_command_names(&self) -> Vec<String> {
        vec![self.trim_start_matches('/').to_ascii_lowercase()]
    }
}

#[cfg(feature = "telegram")]
impl CommandTrigger for CommandMatcher {
    fn trigger_command_names(&self) -> Vec<String> {
        self.names()
            .iter()
            .map(|name| name.trim_start_matches('/').to_ascii_lowercase())
            .collect()
    }
}

/// Normalize a raw command name into a stack buffer (strip leading `/`, ASCII-lowercase).
///
/// Returns `None` when empty, non-ASCII, or longer than Telegram's 32-byte limit.
#[doc(hidden)]
pub fn normalize_cmd_buf<'a>(name: &str, buf: &'a mut [u8; 32]) -> Option<&'a str> {
    let stripped = name.strip_prefix('/').unwrap_or(name);
    let bytes = stripped.as_bytes();
    if bytes.is_empty() || bytes.len() > buf.len() || !stripped.is_ascii() {
        return None;
    }
    for (dst, &src) in buf.iter_mut().zip(bytes) {
        *dst = src.to_ascii_lowercase();
    }
    str::from_utf8(&buf[..bytes.len()]).ok()
}

/// Parse a single required whitespace-delimited command argument via `FromStr`.
pub fn parse_command_arg<T>(command: &str, args: &str) -> Result<T, CommandArgsError>
where
    T: FromStr,
    T::Err: ToString,
{
    let mut parts = args.split_whitespace();
    let value = parse_next_arg::<T>(command, &mut parts)?;
    ensure_no_extra_args(command, &mut parts)?;
    Ok(value)
}

/// Parse a single optional whitespace-delimited command argument via `FromStr`.
pub fn parse_optional_command_arg<T>(
    command: &str,
    args: &str,
) -> Result<Option<T>, CommandArgsError>
where
    T: FromStr,
    T::Err: ToString,
{
    let mut parts = args.split_whitespace();
    let value = parse_next_optional_arg::<T>(command, &mut parts)?;
    ensure_no_extra_args(command, &mut parts)?;
    Ok(value)
}

/// Parse the entire trimmed remainder of a command's arguments as one required value.
pub fn parse_rest_arg<T>(command: &str, args: &str) -> Result<T, CommandArgsError>
where
    T: FromStr,
    T::Err: ToString,
{
    let trimmed = args.trim();
    if trimmed.is_empty() {
        return Err(CommandArgsError::MissingArgument {
            command: command.to_owned(),
        });
    }
    trimmed
        .parse::<T>()
        .map_err(|err| CommandArgsError::InvalidArgument {
            command: command.to_owned(),
            raw: trimmed.to_owned(),
            reason: err.to_string(),
        })
}

/// Parse the entire trimmed remainder of a command's arguments as an optional value.
pub fn parse_optional_rest_arg<T>(command: &str, args: &str) -> Result<Option<T>, CommandArgsError>
where
    T: FromStr,
    T::Err: ToString,
{
    let trimmed = args.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    trimmed
        .parse::<T>()
        .map(Some)
        .map_err(|err| CommandArgsError::InvalidArgument {
            command: command.to_owned(),
            raw: trimmed.to_owned(),
            reason: err.to_string(),
        })
}

/// Parse the next required whitespace-delimited token from `parts`.
pub fn parse_next_arg<T>(
    command: &str,
    parts: &mut SplitWhitespace<'_>,
) -> Result<T, CommandArgsError>
where
    T: FromStr,
    T::Err: ToString,
{
    let Some(token) = parts.next() else {
        return Err(CommandArgsError::MissingArgument {
            command: command.to_owned(),
        });
    };
    token
        .parse::<T>()
        .map_err(|err| CommandArgsError::InvalidArgument {
            command: command.to_owned(),
            raw: token.to_owned(),
            reason: err.to_string(),
        })
}

/// Parse the next optional whitespace-delimited token from `parts`.
pub fn parse_next_optional_arg<T>(
    command: &str,
    parts: &mut SplitWhitespace<'_>,
) -> Result<Option<T>, CommandArgsError>
where
    T: FromStr,
    T::Err: ToString,
{
    let Some(token) = parts.next() else {
        return Ok(None);
    };
    token
        .parse::<T>()
        .map(Some)
        .map_err(|err| CommandArgsError::InvalidArgument {
            command: command.to_owned(),
            raw: token.to_owned(),
            reason: err.to_string(),
        })
}

/// Reject any trailing unexpected tokens remaining in `parts`.
pub fn ensure_no_extra_args(
    command: &str,
    parts: &mut SplitWhitespace<'_>,
) -> Result<(), CommandArgsError> {
    if let Some(extra) = parts.next() {
        return Err(CommandArgsError::UnexpectedExtraArgs {
            command: command.to_owned(),
            extra: extra.to_owned(),
        });
    }
    Ok(())
}
