//! Typed Discord Slash Commands, static Choices, Context Menu commands, and bulk command sync.

use std::collections::BTreeMap;

use relega_discord_client::requests::{
    BulkSetApplicationCommands, BulkSetGuildApplicationCommands,
};
use relega_discord_client::{Client, ClientError, Transport};
use relega_discord_types::models::ApplicationCommandUpdateRequest;
use relega_discord_types::{
    ApplicationId, AttachmentId, ChannelId, GuildId, Permissions, RoleId, Snowflake, UserId,
};
use serde_json::{Map, Value, json};
use thiserror::Error;

/// Top-level Discord Application Command type (`1` `ChatInput`, `2` User, `3` Message).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandKind {
    /// Slash command (`/name`).
    ChatInput = 1,
    /// User context menu command.
    User = 2,
    /// Message context menu command.
    Message = 3,
}

/// Discord Slash Command option type (`1..=11`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SlashOptionType {
    /// Subcommand (`1`).
    SubCommand = 1,
    /// Subcommand group (`2`).
    SubCommandGroup = 2,
    /// String (`3`).
    String = 3,
    /// 64-bit integer (`4`).
    Integer = 4,
    /// Boolean (`5`).
    Boolean = 5,
    /// User (`6`).
    User = 6,
    /// Channel (`7`).
    Channel = 7,
    /// Role (`8`).
    Role = 8,
    /// User or Role mentionable (`9`).
    Mentionable = 9,
    /// Double-precision floating-point number (`10`).
    Number = 10,
    /// Uploaded file attachment (`11`).
    Attachment = 11,
}

/// Static choice entry for a Discord Slash Command option.
#[derive(Clone, Debug, PartialEq)]
pub struct SlashOptionChoice {
    /// Display name (`1..=100` chars).
    pub name: String,
    /// Wire value (`String`, `i64`, or `f64`).
    pub value: Value,
    /// Optional Discord locale -> localized display name map.
    pub name_localizations: BTreeMap<String, String>,
}

/// Option specification inside a [`SlashCommandSpec`].
#[derive(Clone, Debug, PartialEq)]
pub struct SlashOptionSpec {
    /// Option wire name (`1..=32` chars).
    pub name: String,
    /// Option description (`1..=100` chars).
    pub description: String,
    /// Discord wire option type.
    pub kind: SlashOptionType,
    /// Whether this option is mandatory.
    pub required: bool,
    /// Whether Discord should dispatch `APPLICATION_COMMAND_AUTOCOMPLETE` for this option.
    pub autocomplete: bool,
    /// Optional static choices (`<= 25`).
    pub choices: Vec<SlashOptionChoice>,
    /// Optional numeric minimum.
    pub min_value: Option<f64>,
    /// Optional numeric maximum.
    pub max_value: Option<f64>,
    /// Optional minimum string length.
    pub min_length: Option<u16>,
    /// Optional maximum string length.
    pub max_length: Option<u16>,
    /// Optional nested subcommand / option specs (used when `kind` is `SubCommand` or `SubCommandGroup`).
    pub options: Vec<Self>,
    /// Optional name localizations.
    pub name_localizations: BTreeMap<String, String>,
    /// Optional description localizations.
    pub description_localizations: BTreeMap<String, String>,
}

impl SlashOptionSpec {
    /// Convert this option spec into its Discord API v10 JSON representation.
    #[must_use]
    pub fn to_json_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("type".to_owned(), json!(self.kind as u8));
        map.insert("name".to_owned(), json!(self.name));
        map.insert("description".to_owned(), json!(self.description));
        if !matches!(
            self.kind,
            SlashOptionType::SubCommand | SlashOptionType::SubCommandGroup
        ) {
            map.insert("required".to_owned(), json!(self.required));
        }
        if !self.options.is_empty() {
            let nested: Vec<Value> = self.options.iter().map(Self::to_json_value).collect();
            map.insert("options".to_owned(), Value::Array(nested));
        }
        if self.autocomplete {
            map.insert("autocomplete".to_owned(), json!(true));
        }
        if !self.choices.is_empty() {
            let choices: Vec<Value> = self
                .choices
                .iter()
                .map(|c| {
                    let mut cm = Map::new();
                    cm.insert("name".to_owned(), json!(c.name));
                    cm.insert("value".to_owned(), c.value.clone());
                    if !c.name_localizations.is_empty() {
                        cm.insert("name_localizations".to_owned(), json!(c.name_localizations));
                    }
                    Value::Object(cm)
                })
                .collect();
            map.insert("choices".to_owned(), Value::Array(choices));
        }
        if let Some(v) = self.min_value {
            map.insert("min_value".to_owned(), json!(v));
        }
        if let Some(v) = self.max_value {
            map.insert("max_value".to_owned(), json!(v));
        }
        if let Some(v) = self.min_length {
            map.insert("min_length".to_owned(), json!(v));
        }
        if let Some(v) = self.max_length {
            map.insert("max_length".to_owned(), json!(v));
        }
        if !self.name_localizations.is_empty() {
            map.insert(
                "name_localizations".to_owned(),
                json!(self.name_localizations),
            );
        }
        if !self.description_localizations.is_empty() {
            map.insert(
                "description_localizations".to_owned(),
                json!(self.description_localizations),
            );
        }
        Value::Object(map)
    }
}

/// Complete Discord Application Command registration specification.
#[derive(Clone, Debug, PartialEq)]
pub struct SlashCommandSpec {
    /// Command wire name (`1..=32` chars).
    pub name: String,
    /// Command description (`1..=100` chars for `ChatInput`, empty for context menus).
    pub description: String,
    /// Application command type (`ChatInput`, `User`, or `Message`).
    pub kind: CommandKind,
    /// Command options (`<= 25`).
    pub options: Vec<SlashOptionSpec>,
    /// Optional default required member permissions bitmask.
    pub default_member_permissions: Option<Permissions>,
    /// Optional installation contexts (`0` = `GuildInstall`, `1` = `UserInstall`).
    pub integration_types: Option<Vec<u8>>,
    /// Optional interaction contexts (`0` = Guild, `1` = `BotDM`, `2` = `PrivateChannel`).
    pub contexts: Option<Vec<u8>>,
    /// Age-restricted flag.
    pub nsfw: bool,
    /// Optional Discord locale -> localized command name map.
    pub name_localizations: BTreeMap<String, String>,
    /// Optional Discord locale -> localized command description map.
    pub description_localizations: BTreeMap<String, String>,
}

impl SlashCommandSpec {
    /// Attach localized command names and descriptions (e.g. from `relega-i18n::discord`).
    #[must_use]
    pub fn with_localizations(
        mut self,
        names: BTreeMap<String, String>,
        descriptions: BTreeMap<String, String>,
    ) -> Self {
        self.name_localizations = names;
        self.description_localizations = descriptions;
        self
    }

    /// Convert to Discord API v10 JSON payload.
    #[must_use]
    pub fn to_json_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("name".to_owned(), json!(self.name));
        map.insert("type".to_owned(), json!(self.kind as u8));
        if matches!(self.kind, CommandKind::ChatInput) {
            map.insert("description".to_owned(), json!(self.description));
        }
        if !self.options.is_empty() {
            let opts: Vec<Value> = self
                .options
                .iter()
                .map(SlashOptionSpec::to_json_value)
                .collect();
            map.insert("options".to_owned(), Value::Array(opts));
        }
        if let Some(perms) = self.default_member_permissions {
            map.insert(
                "default_member_permissions".to_owned(),
                json!(perms.bits().to_string()),
            );
        }
        if let Some(types) = &self.integration_types {
            map.insert("integration_types".to_owned(), json!(types));
        }
        if let Some(ctxs) = &self.contexts {
            map.insert("contexts".to_owned(), json!(ctxs));
        }
        if self.nsfw {
            map.insert("nsfw".to_owned(), json!(true));
        }
        if !self.name_localizations.is_empty() {
            map.insert(
                "name_localizations".to_owned(),
                json!(self.name_localizations),
            );
        }
        if !self.description_localizations.is_empty() {
            map.insert(
                "description_localizations".to_owned(),
                json!(self.description_localizations),
            );
        }
        Value::Object(map)
    }

    /// Convert to the generated [`ApplicationCommandUpdateRequest`] for bulk sync.
    pub fn to_update_request(&self) -> Result<ApplicationCommandUpdateRequest, serde_json::Error> {
        serde_json::from_value(self.to_json_value())
    }
}

/// Errors produced when decoding an incoming Discord slash or context command interaction.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum CommandParseError {
    /// Command name did not match any variant of the enum.
    #[error("unknown Discord command `{0}`")]
    UnknownCommand(String),
    /// A required option was missing from Discord's interaction payload.
    #[error("missing required Discord command option `{0}`")]
    MissingOption(String),
    /// An option value had an unexpected type or failed parsing.
    #[error("invalid value for Discord command option `{name}`: {reason}")]
    InvalidOption {
        /// Option wire name.
        name: String,
        /// Parse failure detail.
        reason: String,
    },
    /// A static choice value did not match any enum variant.
    #[error("invalid static choice value `{0}`")]
    InvalidChoice(String),
}

/// Trait implemented by `#[derive(SlashChoice)]` enums.
pub trait SlashChoice: Sized {
    /// Return all declared Discord choices (`1..=25`).
    fn choices() -> Vec<SlashOptionChoice>;
    /// Decode a wire value into a typed choice variant.
    fn from_choice_value(val: &Value) -> Option<Self>;
}

/// Trait implemented by any Rust type usable as a Discord Slash Command option.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be used as a Discord slash command option",
    label = "unsupported `SlashArg` option type",
    note = "use `String`, `i64`, `f64`, `bool`, `UserId`, `ChannelId`, `RoleId`, `AttachmentId`, `Snowflake`, `Option<T>`, `#[derive(SlashChoice)]`, or implement `SlashArg`"
)]
pub trait SlashArg: Sized {
    /// Discord option type number.
    const OPTION_TYPE: SlashOptionType;

    /// Optional static choices attached to this argument type.
    #[must_use]
    fn choices() -> Vec<SlashOptionChoice> {
        Vec::new()
    }

    /// Parse a Discord option `value` (and optional `resolved` map) into `Self`.
    fn parse_option(value: &Value, resolved: Option<&Value>) -> Result<Self, CommandParseError>;
}

impl SlashArg for String {
    const OPTION_TYPE: SlashOptionType = SlashOptionType::String;

    fn parse_option(value: &Value, _resolved: Option<&Value>) -> Result<Self, CommandParseError> {
        value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| CommandParseError::InvalidOption {
                name: "string".to_owned(),
                reason: "expected string".to_owned(),
            })
    }
}

impl SlashArg for i64 {
    const OPTION_TYPE: SlashOptionType = SlashOptionType::Integer;

    fn parse_option(value: &Value, _resolved: Option<&Value>) -> Result<Self, CommandParseError> {
        value
            .as_i64()
            .ok_or_else(|| CommandParseError::InvalidOption {
                name: "integer".to_owned(),
                reason: "expected integer".to_owned(),
            })
    }
}

impl SlashArg for f64 {
    const OPTION_TYPE: SlashOptionType = SlashOptionType::Number;

    fn parse_option(value: &Value, _resolved: Option<&Value>) -> Result<Self, CommandParseError> {
        value
            .as_f64()
            .ok_or_else(|| CommandParseError::InvalidOption {
                name: "number".to_owned(),
                reason: "expected number".to_owned(),
            })
    }
}

impl SlashArg for bool {
    const OPTION_TYPE: SlashOptionType = SlashOptionType::Boolean;

    fn parse_option(value: &Value, _resolved: Option<&Value>) -> Result<Self, CommandParseError> {
        value
            .as_bool()
            .ok_or_else(|| CommandParseError::InvalidOption {
                name: "boolean".to_owned(),
                reason: "expected boolean".to_owned(),
            })
    }
}

fn parse_snowflake_arg(value: &Value, label: &str) -> Result<Snowflake, CommandParseError> {
    if let Some(s) = value.as_str() {
        return s
            .parse::<Snowflake>()
            .map_err(|_| CommandParseError::InvalidOption {
                name: label.to_owned(),
                reason: "invalid snowflake string".to_owned(),
            });
    }
    if let Some(n) = value.as_u64() {
        return Ok(Snowflake::new(n));
    }
    Err(CommandParseError::InvalidOption {
        name: label.to_owned(),
        reason: "expected snowflake".to_owned(),
    })
}

impl SlashArg for Snowflake {
    const OPTION_TYPE: SlashOptionType = SlashOptionType::Mentionable;

    fn parse_option(value: &Value, _resolved: Option<&Value>) -> Result<Self, CommandParseError> {
        parse_snowflake_arg(value, "snowflake")
    }
}

impl SlashArg for UserId {
    const OPTION_TYPE: SlashOptionType = SlashOptionType::User;

    fn parse_option(value: &Value, _resolved: Option<&Value>) -> Result<Self, CommandParseError> {
        parse_snowflake_arg(value, "user").map(Self::from)
    }
}

impl SlashArg for ChannelId {
    const OPTION_TYPE: SlashOptionType = SlashOptionType::Channel;

    fn parse_option(value: &Value, _resolved: Option<&Value>) -> Result<Self, CommandParseError> {
        parse_snowflake_arg(value, "channel").map(Self::from)
    }
}

impl SlashArg for RoleId {
    const OPTION_TYPE: SlashOptionType = SlashOptionType::Role;

    fn parse_option(value: &Value, _resolved: Option<&Value>) -> Result<Self, CommandParseError> {
        parse_snowflake_arg(value, "role").map(Self::from)
    }
}

impl SlashArg for AttachmentId {
    const OPTION_TYPE: SlashOptionType = SlashOptionType::Attachment;

    fn parse_option(value: &Value, _resolved: Option<&Value>) -> Result<Self, CommandParseError> {
        parse_snowflake_arg(value, "attachment").map(Self::from)
    }
}

/// Helper invoked by `#[derive(SlashCommands)]` to parse a mandatory option by wire name.
pub fn parse_required_option<A: SlashArg>(
    options: &[Value],
    name: &str,
    resolved: Option<&Value>,
) -> Result<A, CommandParseError> {
    let val = options
        .iter()
        .find(|o| o.get("name").and_then(Value::as_str) == Some(name))
        .and_then(|o| o.get("value"))
        .ok_or_else(|| CommandParseError::MissingOption(name.to_owned()))?;
    A::parse_option(val, resolved).map_err(|err| match err {
        CommandParseError::InvalidOption { reason, .. } => CommandParseError::InvalidOption {
            name: name.to_owned(),
            reason,
        },
        other => other,
    })
}

/// Helper invoked by `#[derive(SlashCommands)]` to parse an optional `Option<T>` option.
pub fn parse_optional_option<A: SlashArg>(
    options: &[Value],
    name: &str,
    resolved: Option<&Value>,
) -> Result<Option<A>, CommandParseError> {
    let Some(val) = options
        .iter()
        .find(|o| o.get("name").and_then(Value::as_str) == Some(name))
        .and_then(|o| o.get("value"))
    else {
        return Ok(None);
    };
    A::parse_option(val, resolved)
        .map(Some)
        .map_err(|err| match err {
            CommandParseError::InvalidOption { reason, .. } => CommandParseError::InvalidOption {
                name: name.to_owned(),
                reason,
            },
            other => other,
        })
}

/// Trait implemented by `#[derive(SlashSubCommands)]` for nested `SubCommand` and
/// `SubCommandGroup` trees embedded inside a parent `#[derive(SlashCommands)]` variant.
pub trait SlashSubCommands: Sized {
    /// Return Discord API v10 `SubCommand` (`type: 1`) and `SubCommandGroup` (`type: 2`) specs.
    fn subcommand_specs() -> Vec<SlashOptionSpec>;

    /// Parse the nested `options` array carried by a parent command or subcommand group.
    fn parse_subcommand(
        options: &[Value],
        resolved: Option<&Value>,
    ) -> Result<Self, CommandParseError>;
}

/// Extract the selected nested subcommand or subcommand group `(name, nested_options)` from
/// an incoming Discord `options` slice.
pub fn extract_subcommand_option(
    options: &[Value],
    expected_type: u64,
) -> Option<(&str, &[Value])> {
    let entry = options.iter().find(|opt| {
        opt.get("type").and_then(Value::as_u64) == Some(expected_type)
            || opt.get("options").is_some()
            || opt.get("value").is_none()
    })?;
    let name = entry.get("name").and_then(Value::as_str)?;
    let nested = entry
        .get("options")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    Some((name, nested))
}

/// Trait implemented by `#[derive(SlashCommands)]`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `SlashCommands`",
    label = "command enum must derive `SlashCommands`",
    note = "add `#[derive(SlashCommands)]` to `{Self}` or pass a `SlashCommands` enum as the second handler argument (`|ctx, cmd: MyCmd| ...`)"
)]
pub trait SlashCommands: Sized {
    /// Return Discord API v10 registration specs for every command variant.
    fn command_specs() -> Vec<SlashCommandSpec>;

    /// Parse an incoming Discord `APPLICATION_COMMAND` interaction payload.
    fn parse_interaction(
        name: &str,
        options: &[Value],
        resolved: Option<&Value>,
    ) -> Result<Self, CommandParseError>;
}

/// Trait implemented by `#[derive(ContextCommands)]`.
pub trait ContextCommands: Sized {
    /// Return Discord API v10 registration specs for every context menu command.
    fn command_specs() -> Vec<SlashCommandSpec>;

    /// Parse an incoming User (`kind == 2`) or Message (`kind == 3`) context menu command.
    fn parse_context(kind: u8, name: &str, target_id: Snowflake)
    -> Result<Self, CommandParseError>;
}

/// Idempotently sync (bulk overwrite) Discord global or guild application commands.
pub async fn sync_commands<T: Transport>(
    client: &Client<T>,
    application_id: ApplicationId,
    guild_id: Option<GuildId>,
    specs: &[SlashCommandSpec],
) -> Result<usize, ClientError<T::Error>> {
    let mut body = Vec::with_capacity(specs.len());
    for spec in specs {
        body.push(spec.to_update_request().map_err(ClientError::Encode)?);
    }
    if let Some(gid) = guild_id {
        let resp = client
            .execute(BulkSetGuildApplicationCommands::new(
                application_id,
                gid,
                body,
            ))
            .await?;
        Ok(resp.0.as_ref().map_or(0, Vec::len))
    } else {
        let resp = client
            .execute(BulkSetApplicationCommands::new(application_id, body))
            .await?;
        Ok(resp.0.as_ref().map_or(0, Vec::len))
    }
}
