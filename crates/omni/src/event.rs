//! Cross-channel command trait (`OmniCommand`) and normalized [`OmniEvent`] enum.

use std::collections::BTreeMap;

#[cfg(feature = "discord")]
use relega_discord::{CommandKind, SlashCommandSpec, SlashOptionSpec, SlashOptionType};
#[cfg(feature = "telegram")]
use relega_telegram_types::model::BotCommand;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Static metadata for one argument of an [`OmniCommand`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OmniArgSpec {
    /// Argument name (used as Discord slash option name and help documentation).
    pub name: &'static str,
    /// Human-readable argument description.
    pub description: &'static str,
    /// Whether the argument must be supplied.
    pub required: bool,
}

/// Static metadata for one command variant derived by `#[derive(OmniCommands)]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OmniCommandSpec {
    /// Lowercase command name without leading `/` (e.g. `"ticket"`).
    pub name: &'static str,
    /// Short command description (`1..=100` chars).
    pub description: &'static str,
    /// Positional/named arguments.
    pub args: &'static [OmniArgSpec],
}

impl OmniCommandSpec {
    /// Convert this omni command spec into a Telegram `BotCommand` registration object.
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn to_telegram_bot_command(self) -> BotCommand {
        BotCommand::new(self.name, self.description)
    }

    /// Convert this omni command spec into a Discord `SlashCommandSpec` registration payload.
    #[cfg(feature = "discord")]
    #[must_use]
    pub fn to_discord_slash_spec(self) -> SlashCommandSpec {
        let options = self
            .args
            .iter()
            .map(|a| SlashOptionSpec {
                name: a.name.to_owned(),
                description: a.description.to_owned(),
                kind: SlashOptionType::String,
                required: a.required,
                autocomplete: false,
                choices: Vec::new(),
                min_value: None,
                max_value: None,
                min_length: None,
                max_length: None,
                name_localizations: BTreeMap::new(),
                description_localizations: BTreeMap::new(),
            })
            .collect();
        SlashCommandSpec {
            name: self.name.to_owned(),
            description: self.description.to_owned(),
            kind: CommandKind::ChatInput,
            options,
            default_member_permissions: None,
            integration_types: None,
            contexts: None,
            nsfw: false,
            name_localizations: BTreeMap::new(),
            description_localizations: BTreeMap::new(),
        }
    }
}

/// Errors returned when parsing a command across Telegram, Discord, or Web.
#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum OmniCommandError {
    /// Command name did not match any variant of `Self`.
    #[error("unknown command `/{0}`")]
    UnknownCommand(String),
    /// Required argument was omitted.
    #[error("missing required argument `{0}`")]
    MissingArgument(&'static str),
    /// Argument string failed `FromStr` parsing.
    #[error("invalid value `{value}` for argument `{name}`")]
    InvalidArgument {
        /// Argument name.
        name: &'static str,
        /// Supplied value.
        value: String,
    },
}

/// Typed cross-channel command enum derived by `#[derive(OmniCommands)]`.
pub trait OmniCommand: Sized {
    /// Static metadata list used to register commands on BOTH Telegram (`setMyCommands`)
    /// and Discord (`sync_commands`).
    fn command_specs() -> &'static [OmniCommandSpec];

    /// Parse a command from its lowercase `name` and `(arg_name, arg_value)` pairs.
    fn parse_omni(name: &str, args: &[(String, String)]) -> Result<Self, OmniCommandError>;

    /// Parse a slash command string such as `"/deploy prod v2"` (Telegram / Web text commands).
    fn parse_slash_text(text: &str) -> Result<Self, OmniCommandError> {
        let trimmed = text.trim();
        let rest = trimmed
            .strip_prefix('/')
            .ok_or_else(|| OmniCommandError::UnknownCommand(trimmed.to_owned()))?;
        let mut parts = rest.split_whitespace();
        let raw_cmd = parts
            .next()
            .ok_or_else(|| OmniCommandError::UnknownCommand(String::new()))?;
        // Strip optional Telegram `@botusername` suffix
        let cmd = raw_cmd
            .split('@')
            .next()
            .unwrap_or(raw_cmd)
            .to_ascii_lowercase();
        let args: Vec<(String, String)> = parts
            .enumerate()
            .map(|(i, tok)| (format!("_{i}"), tok.to_owned()))
            .collect();
        Self::parse_omni(&cmd, &args)
    }
}

/// Helper used by `#[derive(OmniCommands)]` to resolve either named Discord options or
/// positional Telegram/Web tokens.
#[must_use]
pub fn find_arg<'a>(args: &'a [(String, String)], name: &str, index: usize) -> Option<&'a str> {
    if let Some((_, v)) = args.iter().find(|(k, _)| k == name) {
        return Some(v.as_str());
    }
    args.get(index).map(|(_, v)| v.as_str())
}

/// Normalized inbound interaction/message event delivered to any [`crate::OmniActor`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OmniEvent {
    /// Slash command from Telegram `/cmd ...`, Discord Application Command, or Web `/cmd ...`.
    Command {
        /// Lowercase command name without leading `/`.
        name: String,
        /// Named (Discord) or positional (Telegram/Web) arguments.
        args: Vec<(String, String)>,
        /// Original raw command text if available.
        raw_text: String,
    },
    /// Ordinary text message.
    Text {
        /// Message body.
        text: String,
    },
    /// Interactive button / menu action click (with optional parsed `@<rev>` fence).
    Action {
        /// Wire action ID (`callback_data` or `custom_id`).
        action_id: String,
        /// Optional parsed `@<rev>` revision suffix.
        revision: Option<u64>,
    },
    /// Submitted form (Discord Modals V2, Web form, or completed Telegram linear form).
    FormSubmit {
        /// Form identifier.
        form_id: String,
        /// Field values keyed by field ID.
        values: BTreeMap<String, String>,
    },
}

impl OmniEvent {
    /// Construct an [`OmniEvent`] from a raw user text string (automatically detecting `/cmd ...`).
    #[must_use]
    pub fn from_text(text: impl Into<String>) -> Self {
        let text = text.into();
        let trimmed = text.trim();
        if let Some(rest) = trimmed.strip_prefix('/')
            && !rest.is_empty()
        {
            let mut parts = rest.split_whitespace();
            if let Some(raw_cmd) = parts.next() {
                let name = raw_cmd
                    .split('@')
                    .next()
                    .unwrap_or(raw_cmd)
                    .to_ascii_lowercase();
                let args: Vec<(String, String)> = parts
                    .enumerate()
                    .map(|(i, tok)| (format!("_{i}"), tok.to_owned()))
                    .collect();
                return Self::Command {
                    name,
                    args,
                    raw_text: text,
                };
            }
        }
        Self::Text { text }
    }

    /// Construct an [`OmniEvent::Action`], automatically parsing an optional `@<rev>` suffix.
    #[must_use]
    pub fn from_action_id(action_id: impl Into<String>) -> Self {
        let action_id = action_id.into();
        let revision = action_id
            .rsplit_once('@')
            .and_then(|(_, rev)| rev.parse::<u64>().ok());
        Self::Action {
            action_id,
            revision,
        }
    }

    /// Parse this event into a strongly typed [`OmniCommand`] `C` if it is a matching command.
    pub fn parse_command<C: OmniCommand>(&self) -> Option<Result<C, OmniCommandError>> {
        if let Self::Command { name, args, .. } = self {
            Some(C::parse_omni(name, args))
        } else {
            None
        }
    }
}
