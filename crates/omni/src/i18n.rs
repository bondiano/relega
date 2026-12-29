//! Localization layer for `relega-omni` with optional [`relega_i18n::Catalog`] integration
//! (`feature = "i18n"`) and built-in EN/RU defaults for framework UI copy.

#[cfg(feature = "i18n")]
use std::sync::Arc;

#[cfg(feature = "i18n")]
use relega_i18n::Catalog;

/// Cross-channel locale resolver and translator attached to [`crate::OmniRuntime`] / [`crate::OmniBot`].
///
/// Priority when resolving the active locale for a turn:
/// 1. Persisted user preference (e.g. set via `/lang ru`)
/// 2. Originating channel peer locale (Telegram `language_code`, Discord `interaction.locale`, Web header)
/// 3. Catalog / runtime default locale (defaults to `"en"`)
#[derive(Clone, Debug)]
pub struct OmniI18n {
    #[cfg(feature = "i18n")]
    catalog: Option<Arc<Catalog>>,
    default_locale: String,
}

impl Default for OmniI18n {
    fn default() -> Self {
        Self::new("en")
    }
}

impl OmniI18n {
    /// Create a translator with `default_locale` and built-in EN/RU framework messages.
    #[must_use]
    pub fn new(default_locale: impl Into<String>) -> Self {
        Self {
            #[cfg(feature = "i18n")]
            catalog: None,
            default_locale: default_locale.into(),
        }
    }

    /// Create a translator backed by a [`relega_i18n::Catalog`].
    #[cfg(feature = "i18n")]
    #[must_use]
    pub fn from_catalog(catalog: Catalog) -> Self {
        let default_locale = catalog.default_locale().to_owned();
        Self {
            catalog: Some(Arc::new(catalog)),
            default_locale,
        }
    }

    /// Borrow the underlying [`relega_i18n::Catalog`], if configured.
    #[cfg(feature = "i18n")]
    #[must_use]
    pub fn catalog(&self) -> Option<&Catalog> {
        self.catalog.as_deref()
    }

    /// Default fallback locale code (e.g. `"en"`).
    #[must_use]
    pub fn default_locale(&self) -> &str {
        &self.default_locale
    }

    /// Resolve the effective locale tag for a turn.
    #[must_use]
    pub fn resolve_locale(&self, saved: Option<&str>, peer: Option<&str>) -> String {
        #[cfg(feature = "i18n")]
        if let Some(cat) = &self.catalog {
            let available = cat.locales();
            for candidate in [saved, peer].into_iter().flatten() {
                let norm = candidate.trim().replace('_', "-");
                if norm.is_empty() {
                    continue;
                }
                if let Some(&hit) = available.iter().find(|a| a.eq_ignore_ascii_case(&norm)) {
                    return hit.to_owned();
                }
                if let Some((base, _)) = norm.split_once('-')
                    && let Some(&hit) = available.iter().find(|a| a.eq_ignore_ascii_case(base))
                {
                    return hit.to_owned();
                }
            }
            return cat.default_locale().to_owned();
        }

        for candidate in [saved, peer].into_iter().flatten() {
            let norm = candidate.trim().replace('_', "-");
            if !norm.is_empty() {
                if let Some((base, _)) = norm.split_once('-') {
                    return base.to_ascii_lowercase();
                }
                return norm.to_ascii_lowercase();
            }
        }
        self.default_locale.clone()
    }

    /// Translate `key` with named interpolation arguments (`{name}`), falling back to
    /// built-in EN/RU framework defaults and finally `key` itself.
    #[must_use]
    pub fn translate(&self, locale: &str, key: &str, args: &[(&str, &str)]) -> String {
        #[cfg(feature = "i18n")]
        if let Some(cat) = &self.catalog
            && cat.lookup(locale, key).is_some()
        {
            return cat.translate(locale, key, args);
        }

        if let Some(template) = builtin_message(locale, key) {
            return format_template(template, args);
        }

        #[cfg(feature = "i18n")]
        if let Some(cat) = &self.catalog {
            return cat.translate(locale, key, args);
        }

        key.to_owned()
    }

    /// Translate `key` if present and found; otherwise return `fallback`.
    #[must_use]
    pub fn translate_or(&self, locale: &str, key: Option<&str>, fallback: &str) -> String {
        let Some(k) = key else {
            return fallback.to_owned();
        };
        #[cfg(feature = "i18n")]
        if let Some(cat) = &self.catalog
            && (cat.lookup(locale, k).is_some() || cat.lookup(cat.default_locale(), k).is_some())
        {
            return cat.translate(locale, k, &[]);
        }
        if let Some(template) = builtin_message(locale, k) {
            return template.to_owned();
        }
        fallback.to_owned()
    }
}

fn format_template(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = template.to_owned();
    for (k, v) in args {
        let needle = format!("{{{k}}}");
        out = out.replace(&needle, v);
    }
    out
}

fn is_russian(locale: &str) -> bool {
    let lower = locale.trim().to_ascii_lowercase();
    lower == "ru" || lower.starts_with("ru-") || lower.starts_with("ru_")
}

fn builtin_message(locale: &str, key: &str) -> Option<&'static str> {
    if is_russian(locale) {
        match key {
            "omni.link.prompt" => {
                Some("Выполните /link {code} в Telegram, Discord или Web, чтобы объединить сессию.")
            }
            "omni.link.linked" => Some(
                "Аккаунт привязан! Сессии Telegram, Discord и Web теперь разделяют общее состояние ({account_id}).",
            ),
            "omni.link.invalid" => {
                Some("Код привязки недействителен, истёк или уже был использован.")
            }
            "omni.form.cancel" => Some("Отмена"),
            "omni.form.skip" => Some("Пропустить"),
            "omni.form.cancelled" => Some("Заполнение формы отменено."),
            "omni.form.step_prompt" => Some("Введите «{label}»:"),
            "omni.form.choose_prompt" => Some("Выберите «{label}»:"),
            "omni.form.optional_hint" => Some("(необязательно — можно пропустить)"),
            "omni.form.invalid_input" => Some("Некорректное значение поля «{field}»."),
            "omni.dialog.back" => Some("Назад"),
            "omni.dialog.stale" => Some("Эта кнопка устарела — экран обновлён."),
            "omni.dialog.cancelled" => Some("Диалог закрыт."),
            "omni.cmd.usage" => Some("Использование: {usage}"),
            "omni.cmd.missing_arg" => {
                Some("Не хватает обязательного аргумента `{arg}`. Использование: {usage}")
            }
            "omni.cmd.invalid_arg" => {
                Some("Некорректное значение `{value}` для `{arg}`. Использование: {usage}")
            }
            _ => None,
        }
    } else {
        match key {
            "omni.link.prompt" => {
                Some("Run /link {code} on Telegram, Discord, or Web to share this session.")
            }
            "omni.link.linked" => Some(
                "Account linked! Your Telegram, Discord, and Web sessions now share state under {account_id}.",
            ),
            "omni.link.invalid" => Some("That link code is invalid, expired, or already used."),
            "omni.form.cancel" => Some("Cancel"),
            "omni.form.skip" => Some("Skip"),
            "omni.form.cancelled" => Some("Form cancelled."),
            "omni.form.step_prompt" => Some("Please enter {label}:"),
            "omni.form.choose_prompt" => Some("Please choose {label}:"),
            "omni.form.optional_hint" => Some("(optional — tap Skip to leave empty)"),
            "omni.form.invalid_input" => Some("Invalid value for `{field}`."),
            "omni.dialog.back" => Some("Back"),
            "omni.dialog.stale" => Some("That button is outdated — refreshed the current screen."),
            "omni.dialog.cancelled" => Some("Dialog closed."),
            "omni.cmd.usage" => Some("Usage: {usage}"),
            "omni.cmd.missing_arg" => Some("Missing required argument `{arg}`. Usage: {usage}"),
            "omni.cmd.invalid_arg" => Some("Invalid value `{value}` for `{arg}`. Usage: {usage}"),
            _ => None,
        }
    }
}
