//! Bilingual RU/EN localization for the restaurant example backed by [`relega_i18n::Catalog`].
//!
//! Supplies localized UI copy, plural forms, dialog widget [`Labels`], and
//! per-locale Telegram `setMyCommands` descriptors from `locales/*.toml`.

use std::path::Path;
use std::str::FromStr;

use relega_flow::BotCommands;
use relega_flow::dialog::types::Labels;
use relega_i18n::telegram::{build_set_my_commands, build_set_my_commands_for_locale};
use relega_i18n::{Catalog, I18nError};
use relega_telegram_client::requests::SetMyCommands;
use serde::{Deserialize, Serialize};
use thiserror::Error;

const EN_TOML: &str = include_str!("../locales/en.toml");
const RU_TOML: &str = include_str!("../locales/ru.toml");

/// Typed slash commands supported by the Bella Vista Restaurant bot.
#[derive(BotCommands, Clone, Copy, Debug, PartialEq, Eq)]
#[command(crate = relega_core)]
pub enum RestaurantCommand {
    /// Open Bella Vista Restaurant
    Start,
    /// Browse the menu
    Menu,
    /// Reserve a table
    Book,
    /// View my reservations
    Bookings,
    /// Register guest profile
    Register,
    /// Switch language (EN/RU)
    Lang(Option<Locale>),
    /// Cancel active dialog
    Cancel,
}

/// Restaurant bot command menu descriptors whose localized descriptions resolve via `cmd.*` keys.
pub const RESTAURANT_COMMANDS: &[(&str, &str)] = RestaurantCommand::DESCRIPTIONS;

/// Error returned when parsing an unsupported [`Locale`] code via [`FromStr`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("unsupported locale `{0}` (expected `en` or `ru`)")]
pub struct ParseLocaleError(pub String);

/// Supported restaurant UI locales.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Locale {
    /// English (default).
    #[default]
    En,
    /// Russian.
    Ru,
}

impl Locale {
    /// Canonical BCP-47 language code used as catalog key.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ru => "ru",
        }
    }

    /// Parse a locale code string (`"ru"` / `"ru-RU"` -> `Ru`, otherwise `En`).
    #[must_use]
    pub fn from_code(raw: &str) -> Self {
        if raw.to_ascii_lowercase().starts_with("ru") {
            Self::Ru
        } else {
            Self::En
        }
    }

    /// Toggle between English and Russian.
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::En => Self::Ru,
            Self::Ru => Self::En,
        }
    }
}

impl FromStr for Locale {
    type Err = ParseLocaleError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let lower = raw.trim().to_ascii_lowercase();
        if lower == "en" || lower.starts_with("en-") || lower.starts_with("en_") {
            Ok(Self::En)
        } else if lower == "ru" || lower.starts_with("ru-") || lower.starts_with("ru_") {
            Ok(Self::Ru)
        } else {
            Err(ParseLocaleError(raw.trim().to_owned()))
        }
    }
}

/// Build the embedded restaurant [`Catalog`] from `locales/en.toml` and `locales/ru.toml`.
#[must_use]
pub fn restaurant_catalog() -> Catalog {
    let mut catalog = Catalog::new("en");
    catalog
        .add_toml("en", EN_TOML)
        .expect("embedded en.toml must be valid");
    catalog
        .add_toml("ru", RU_TOML)
        .expect("embedded ru.toml must be valid");
    catalog
}

/// Load the restaurant [`Catalog`] directly from a `locales/` directory on disk.
pub fn load_catalog_from_dir(dir: &Path) -> Result<Catalog, I18nError> {
    let mut catalog = Catalog::new("en");
    catalog.load_dir(dir)?;
    Ok(catalog)
}

/// Build localized dialog engine and widget [`Labels`] (navigation, pagination, stale toasts) for `locale`.
#[must_use]
pub fn dialog_labels(catalog: &Catalog, locale: &str) -> Labels {
    Labels::from_translator(catalog, locale)
}

/// Build startup `setMyCommands` requests covering the default locale plus every catalog locale.
#[must_use]
pub fn startup_commands(catalog: &Catalog) -> Vec<SetMyCommands> {
    build_set_my_commands(catalog, RESTAURANT_COMMANDS, "cmd.", None)
}

/// Build a localized `setMyCommands` request scoped to `locale` for live language switching.
#[must_use]
pub fn commands_for_locale(catalog: &Catalog, locale: &str) -> SetMyCommands {
    build_set_my_commands_for_locale(
        catalog,
        locale,
        RESTAURANT_COMMANDS,
        "cmd.",
        None,
        Some(locale),
    )
}
