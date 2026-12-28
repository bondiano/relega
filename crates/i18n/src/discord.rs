//! Discord API v10 localization helpers (`name_localizations`, `description_localizations`,
//! and `Interaction.locale` / `guild_locale` resolution).

use std::collections::BTreeMap;

use relega_discord_types::models::AvailableLocalesEnum;

use crate::Catalog;

/// Official Discord API v10 locale codes accepted in `*_localizations` maps.
pub const DISCORD_LOCALES: &[&str] = &[
    "id", "da", "de", "en-GB", "en-US", "es-ES", "es-419", "fr", "hr", "it", "lt", "hu", "nl",
    "no", "pl", "pt-BR", "ro", "fi", "sv-SE", "vi", "tr", "cs", "el", "bg", "ru", "uk", "hi", "th",
    "zh-CN", "ja", "zh-TW", "ko",
];

/// Map a Relega / BCP-47 locale tag (such as `"en"`, `"en_US"`, `"ru"`, `"pt-br"`) to a
/// canonical Discord API v10 locale identifier, if supported.
#[must_use]
pub fn to_discord_locale(tag: &str) -> Option<&'static str> {
    let normalized = tag.trim().replace('_', "-");
    for &canonical in DISCORD_LOCALES {
        if canonical.eq_ignore_ascii_case(&normalized) {
            return Some(canonical);
        }
    }
    match normalized.to_ascii_lowercase().as_str() {
        "en" => Some("en-US"),
        "es" => Some("es-ES"),
        "pt" => Some("pt-BR"),
        "sv" => Some("sv-SE"),
        "zh" => Some("zh-CN"),
        _ => None,
    }
}

/// Convert a canonical Discord locale string into the generated [`AvailableLocalesEnum`].
#[must_use]
pub fn as_available_locale(tag: &str) -> Option<AvailableLocalesEnum> {
    let canonical = to_discord_locale(tag)?;
    let parsed = AvailableLocalesEnum::from_wire(canonical);
    if matches!(parsed, AvailableLocalesEnum::Unknown(_)) {
        None
    } else {
        Some(parsed)
    }
}

/// Build a Discord `name_localizations` or `description_localizations` map from `catalog`
/// for `key`, emitting only locales recognized by Discord API v10.
#[must_use]
pub fn build_discord_localizations(catalog: &Catalog, key: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for locale in catalog.locales() {
        let Some(discord_locale) = to_discord_locale(locale) else {
            continue;
        };
        if let Some(value) = catalog.lookup(locale, key)
            && !value.is_empty()
        {
            out.insert(discord_locale.to_owned(), value.to_owned());
        }
    }
    out
}

/// Resolve the effective catalog locale for a Discord interaction, preferring the invoking
/// user's `locale`, then `guild_locale`, then the catalog default, matching against the
/// catalog's loaded locales.
#[must_use]
pub fn resolve_discord_locale(
    catalog: &Catalog,
    interaction_locale: Option<&str>,
    guild_locale: Option<&str>,
) -> String {
    let available = catalog.locales();
    for candidate in [interaction_locale, guild_locale].into_iter().flatten() {
        let norm = candidate.trim().replace('_', "-");
        if let Some(&hit) = available.iter().find(|a| a.eq_ignore_ascii_case(&norm)) {
            return hit.to_owned();
        }
        if let Some((base, _)) = norm.split_once('-')
            && let Some(&hit) = available.iter().find(|a| a.eq_ignore_ascii_case(base))
        {
            return hit.to_owned();
        }
    }
    catalog.resolve_locale(None, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn maps_locales_and_builds_command_localizations() {
        assert_eq!(to_discord_locale("en"), Some("en-US"));
        assert_eq!(to_discord_locale("ru"), Some("ru"));
        assert_eq!(to_discord_locale("pt_BR"), Some("pt-BR"));
        assert!(as_available_locale("ru").is_some());

        let mut catalog = Catalog::new("en");
        catalog
            .add_locale("en", [("cmd.deploy", "Deploy a service")])
            .expect("add en");
        catalog
            .add_locale("ru", [("cmd.deploy", "Задеплоить сервис")])
            .expect("add ru");
        let locs = build_discord_localizations(&catalog, "cmd.deploy");
        assert_eq!(
            locs.get("en-US").map(String::as_str),
            Some("Deploy a service")
        );
        assert_eq!(
            locs.get("ru").map(String::as_str),
            Some("Задеплоить сервис")
        );
        assert_eq!(
            resolve_discord_locale(&catalog, Some("ru"), Some("en-US")),
            "ru"
        );
        assert_eq!(
            resolve_discord_locale(&catalog, Some("zz-ZZ"), Some("en-US")),
            "en"
        );
    }
}
