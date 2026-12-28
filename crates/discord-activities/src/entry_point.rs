//! `PRIMARY_ENTRY_POINT` (`type: 4`) command registration and `LAUNCH_ACTIVITY` (`type: 12`)
//! interaction response helpers.

use std::collections::BTreeMap;

use relega_discord_types::models::{CreateInteractionResponseBodyUnion, InteractionCallbackTypes};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Discord `PRIMARY_ENTRY_POINT` command handler type (`handler` field).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum EntryPointHandler {
    /// `APP_HANDLER = 1`: Discord sends an `INTERACTION_CREATE` so the bot handles launching
    /// (typically returning [`launch_activity_response`]).
    AppHandler = 1,
    /// `DISCORD_LAUNCH_ACTIVITY = 2`: Discord launches the Embedded App directly without calling the bot.
    DiscordLaunchActivity = 2,
}

/// Builder for Discord's `PRIMARY_ENTRY_POINT` (`type: 4`) application command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrimaryEntryPointCommand {
    /// Command name (1–32 lowercase characters, e.g. `"launch"`).
    pub name: String,
    /// Command description (1–100 characters).
    pub description: String,
    /// Launch handler policy (`APP_HANDLER` or `DISCORD_LAUNCH_ACTIVITY`).
    pub handler: EntryPointHandler,
    /// Localized command names keyed by Discord locale code.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub name_localizations: BTreeMap<String, String>,
    /// Localized command descriptions keyed by Discord locale code.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub description_localizations: BTreeMap<String, String>,
    /// Allowed Discord installation contexts (`0` = Guild, `1` = User).
    pub integration_types: Vec<u8>,
    /// Allowed interaction invocation contexts (`0` = Guild, `1` = Bot DM, `2` = Private Channel).
    pub contexts: Vec<u8>,
}

impl PrimaryEntryPointCommand {
    /// Create a default `PRIMARY_ENTRY_POINT` command available across guilds, DMs, and private channels.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        handler: EntryPointHandler,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            handler,
            name_localizations: BTreeMap::new(),
            description_localizations: BTreeMap::new(),
            integration_types: vec![0, 1],
            contexts: vec![0, 1, 2],
        }
    }

    /// Attach a localized command name for a Discord locale (e.g. `"ru"`, `"en-US"`).
    #[must_use]
    pub fn localize_name(mut self, locale: impl Into<String>, name: impl Into<String>) -> Self {
        self.name_localizations.insert(locale.into(), name.into());
        self
    }

    /// Attach a localized command description for a Discord locale.
    #[must_use]
    pub fn localize_description(
        mut self,
        locale: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        self.description_localizations
            .insert(locale.into(), description.into());
        self
    }

    /// Serialize into the JSON object accepted by Discord's `POST /applications/{id}/commands`
    /// or `PUT /applications/{id}/commands`.
    #[must_use]
    pub fn to_command_json(&self) -> Value {
        let mut obj = json!({
            "name": self.name,
            "description": self.description,
            "type": 4,
            "handler": self.handler as u8,
            "integration_types": self.integration_types,
            "contexts": self.contexts,
        });
        if !self.name_localizations.is_empty() {
            obj["name_localizations"] = json!(self.name_localizations);
        }
        if !self.description_localizations.is_empty() {
            obj["description_localizations"] = json!(self.description_localizations);
        }
        obj
    }
}

/// Build the Discord `LAUNCH_ACTIVITY` (`type: 12`) interaction callback JSON payload for
/// Axum HTTP Interactions endpoints.
#[must_use]
pub fn launch_activity_response_json() -> Value {
    json!({
        "type": InteractionCallbackTypes::LaunchActivity
    })
}

/// Build the typed [`CreateInteractionResponseBodyUnion`] launching the bot's Embedded App
/// (`type: 12`, `LAUNCH_ACTIVITY`).
#[must_use]
pub fn launch_activity_response() -> CreateInteractionResponseBodyUnion {
    CreateInteractionResponseBodyUnion::Unknown(launch_activity_response_json())
}
