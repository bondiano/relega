//! Bilingual RU/EN localization for the restaurant example backed by [`relega_i18n::Catalog`] (`E3`).

use std::path::Path;

use relega_client::requests::SetMyCommands;
use relega_flow::dialog::types::Labels;
use relega_i18n::telegram::{build_set_my_commands, build_set_my_commands_for_locale};
use relega_i18n::{Catalog, I18nError};
use serde::{Deserialize, Serialize};

const EN_TOML: &str = include_str!("../locales/en.toml");
const RU_TOML: &str = include_str!("../locales/ru.toml");

/// Restaurant bot command menu descriptors translated via `cmd.*` keys (`AC-E3.4`).
pub const RESTAURANT_COMMANDS: &[(&str, &str)] = &[
    ("start", "Open Bella Vista Restaurant"),
    ("menu", "Browse the menu"),
    ("book", "Reserve a table"),
    ("bookings", "View my reservations"),
    ("register", "Register guest profile"),
    ("lang", "Switch language (EN/RU)"),
    ("cancel", "Cancel active dialog"),
];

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

/// Load the restaurant [`Catalog`] directly from a locales directory on disk (`AC-E3.1`).
pub fn load_catalog_from_dir(dir: &Path) -> Result<Catalog, I18nError> {
    let mut catalog = Catalog::new("en");
    catalog.load_dir(dir)?;
    Ok(catalog)
}

/// Build localized dialog engine & widget [`Labels`] for `locale` (`AC-D5.5`, `AC-E3.4`).
#[must_use]
pub fn dialog_labels(catalog: &Catalog, locale: &str) -> Labels {
    let mut labels = Labels::default_labels();
    labels.prev = catalog.translate(locale, "labels.prev", &[]);
    labels.next = catalog.translate(locale, "labels.next", &[]);
    labels.done = catalog.translate(locale, "labels.done", &[]);
    labels.stale = catalog.translate(locale, "labels.stale", &[]);
    if Locale::from_code(locale) == Locale::Ru {
        labels.weekdays = [
            String::from("Пн"),
            String::from("Вт"),
            String::from("Ср"),
            String::from("Чт"),
            String::from("Пт"),
            String::from("Сб"),
            String::from("Вс"),
        ];
        labels.months = [
            String::from("Январь"),
            String::from("Февраль"),
            String::from("Март"),
            String::from("Апрель"),
            String::from("Май"),
            String::from("Июнь"),
            String::from("Июль"),
            String::from("Август"),
            String::from("Сентябрь"),
            String::from("Октябрь"),
            String::from("Ноябрь"),
            String::from("Декабрь"),
        ];
    }
    labels
}

/// Build startup `setMyCommands` requests for all restaurant locales (`AC-E3.4`).
#[must_use]
pub fn startup_commands(catalog: &Catalog) -> Vec<SetMyCommands> {
    build_set_my_commands(catalog, RESTAURANT_COMMANDS, "cmd.", None)
}

/// Build a localized `setMyCommands` request for one `locale` (`AC-E3.4`).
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
