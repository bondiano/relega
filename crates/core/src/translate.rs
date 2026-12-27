//! Transport-agnostic text localization contract shared across `relega-i18n` and `relega-flow`.

use alloc::string::String;
use alloc::sync::Arc;

/// Read-only localization lookup contract implemented by translation catalogs.
///
/// Allows `relega-flow` dialogs and widgets to translate prompts, labels, and
/// pluralized strings without taking a crate dependency on `relega-i18n`.
pub trait Translator: Send + Sync {
    /// Look up the raw translation template for `key` in `locale`, if present.
    fn lookup(&self, locale: &str, key: &str) -> Option<&str>;

    /// Translate `key` in `locale`, interpolating `{placeholder}` values from `args`.
    fn translate(&self, locale: &str, key: &str, args: &[(&str, &str)]) -> String;

    /// Pluralizing translation for `count` in `locale`.
    fn translate_count(&self, locale: &str, key: &str, count: i64, args: &[(&str, &str)])
    -> String;
}

impl<T: Translator + ?Sized> Translator for &T {
    fn lookup(&self, locale: &str, key: &str) -> Option<&str> {
        (**self).lookup(locale, key)
    }

    fn translate(&self, locale: &str, key: &str, args: &[(&str, &str)]) -> String {
        (**self).translate(locale, key, args)
    }

    fn translate_count(
        &self,
        locale: &str,
        key: &str,
        count: i64,
        args: &[(&str, &str)],
    ) -> String {
        (**self).translate_count(locale, key, count, args)
    }
}

impl<T: Translator + ?Sized> Translator for Arc<T> {
    fn lookup(&self, locale: &str, key: &str) -> Option<&str> {
        (**self).lookup(locale, key)
    }

    fn translate(&self, locale: &str, key: &str, args: &[(&str, &str)]) -> String {
        (**self).translate(locale, key, args)
    }

    fn translate_count(
        &self,
        locale: &str,
        key: &str,
        count: i64,
        args: &[(&str, &str)],
    ) -> String {
        (**self).translate_count(locale, key, count, args)
    }
}
