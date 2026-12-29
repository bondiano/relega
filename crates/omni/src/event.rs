//! Cross-channel command trait (`OmniCommand`) and normalized [`OmniEvent`] enum.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::mem::take;

#[cfg(feature = "discord")]
use relega_discord::{CommandKind, SlashCommandSpec, SlashOptionSpec, SlashOptionType};
use relega_flow::BgDialogCommand;
#[cfg(feature = "i18n")]
use relega_i18n::Catalog;
#[cfg(all(feature = "discord", feature = "i18n"))]
use relega_i18n::discord::build_discord_localizations;
#[cfg(feature = "telegram")]
use relega_telegram_types::model::BotCommand;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::ui::OmniAttachment;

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
    /// Optional i18n lookup key for localized command descriptions (e.g. `"cmd.open"`).
    pub desc_key: Option<&'static str>,
    /// Positional/named arguments.
    pub args: &'static [OmniArgSpec],
}

impl OmniCommandSpec {
    /// Format a concise human-readable usage string (e.g. `"/open <subject>"` or `"/lang [locale]"`).
    #[must_use]
    pub fn usage(self) -> String {
        let mut out = format!("/{}", self.name);
        for arg in self.args {
            if arg.required {
                let _ = write!(out, " <{}>", arg.name);
            } else {
                let _ = write!(out, " [{}]", arg.name);
            }
        }
        out
    }

    /// Convert this omni command spec into a Telegram `BotCommand` registration object.
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn to_telegram_bot_command(self) -> BotCommand {
        BotCommand::new(self.name, self.description)
    }

    /// Convert this omni command spec into a localized Telegram `BotCommand` using `catalog`.
    #[cfg(all(feature = "telegram", feature = "i18n"))]
    #[must_use]
    pub fn to_telegram_bot_command_localized(self, locale: &str, catalog: &Catalog) -> BotCommand {
        let key = self
            .desc_key
            .map_or_else(|| format!("cmd.{}", self.name), str::to_owned);
        let desc = catalog
            .lookup(locale, &key)
            .map_or_else(|| self.description.to_owned(), str::to_owned);
        BotCommand::new(self.name, desc)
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
                options: Vec::new(),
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

    /// Convert this omni command spec into a Discord `SlashCommandSpec` with localized descriptions
    /// populated from `catalog`.
    #[cfg(all(feature = "discord", feature = "i18n"))]
    #[must_use]
    pub fn to_discord_slash_spec_localized(self, catalog: &Catalog) -> SlashCommandSpec {
        let mut spec = self.to_discord_slash_spec();
        let key = self
            .desc_key
            .map_or_else(|| format!("cmd.{}", self.name), str::to_owned);
        let locs = build_discord_localizations(catalog, &key);
        if !locs.is_empty() {
            spec.description_localizations = locs;
        }
        spec
    }
}

/// Built-in `/link [code]` command spec for registering cross-channel account linking on
/// Telegram (`setMyCommands`) and Discord (`sync_commands`).
#[must_use]
pub const fn link_command_spec() -> OmniCommandSpec {
    const ARGS: &[OmniArgSpec] = &[OmniArgSpec {
        name: "code",
        description: "One-time link code from another channel",
        required: false,
    }];
    OmniCommandSpec {
        name: "link",
        description: "Link Telegram, Discord, and Web into one shared session",
        desc_key: Some("cmd.link"),
        args: ARGS,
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

    /// Look up the [`OmniCommandSpec`] for `name`, if declared.
    #[must_use]
    fn spec_for(name: &str) -> Option<&'static OmniCommandSpec> {
        Self::command_specs().iter().find(|s| s.name == name)
    }

    /// Parse a slash command string such as `"/deploy prod v2"` or `"/open VPN is down"`.
    fn parse_slash_text(text: &str) -> Result<Self, OmniCommandError> {
        let trimmed = text.trim();
        let rest = trimmed
            .strip_prefix('/')
            .ok_or_else(|| OmniCommandError::UnknownCommand(trimmed.to_owned()))?;
        let mut tokens = tokenize_command_args(rest);
        if tokens.is_empty() {
            return Err(OmniCommandError::UnknownCommand(String::new()));
        }
        let raw_cmd = tokens.remove(0);
        // Strip optional Telegram `@botusername` suffix
        let cmd = raw_cmd
            .split('@')
            .next()
            .unwrap_or(&raw_cmd)
            .to_ascii_lowercase();
        let args: Vec<(String, String)> = tokens
            .into_iter()
            .enumerate()
            .map(|(i, tok)| (format!("_{i}"), tok))
            .collect();
        Self::parse_omni(&cmd, &args)
    }
}

/// Tokenize command arguments with quote awareness (`"multi word"`, `'multi word'`, `\"`).
#[must_use]
pub fn tokenize_command_args(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    let mut had_token = false;

    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            had_token = true;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                in_quote = None;
            } else {
                current.push(ch);
            }
            had_token = true;
            continue;
        }
        if ch.is_whitespace() {
            if had_token {
                out.push(take(&mut current));
                had_token = false;
            }
        } else if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
            had_token = true;
        } else {
            current.push(ch);
            had_token = true;
        }
    }
    if had_token {
        out.push(current);
    }
    out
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

/// Helper used by `#[derive(OmniCommands)]` for the final `String` / `Option<String>` argument
/// of a command: returns the named Discord option directly, or joins remaining positional
/// Telegram/Web tokens (`index..`) with spaces so `/open VPN is down` preserves the full phrase.
#[must_use]
pub fn find_rest_arg(args: &[(String, String)], name: &str, index: usize) -> Option<String> {
    if let Some((_, v)) = args.iter().find(|(k, _)| k == name) {
        let trimmed = v.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_owned());
    }
    let slice = args.get(index..)?;
    if slice.is_empty() {
        return None;
    }
    let joined = slice
        .iter()
        .map(|(_, v)| v.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let trimmed = joined.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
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
    /// Inbound media / file / voice attachment(s) with optional caption and thread ID.
    Media {
        /// Attached media items.
        attachments: Vec<OmniAttachment>,
        /// Optional accompanying caption text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
        /// Optional originating thread or forum topic identifier.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
    },
    /// Emoji reaction added or removed on a message.
    Reaction {
        /// Target message identifier on the originating channel.
        message_id: String,
        /// Unicode emoji or custom emoji name/ID.
        emoji: String,
        /// True if added, false if removed.
        added: bool,
    },
    /// Proactive background dialog command routed strictly through the actor's FIFO mailbox.
    BgDialog(BgDialogCommand),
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
            let mut tokens = tokenize_command_args(rest);
            if !tokens.is_empty() {
                let raw_cmd = tokens.remove(0);
                let name = raw_cmd
                    .split('@')
                    .next()
                    .unwrap_or(&raw_cmd)
                    .to_ascii_lowercase();
                let args: Vec<(String, String)> = tokens
                    .into_iter()
                    .enumerate()
                    .map(|(i, tok)| (format!("_{i}"), tok))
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
