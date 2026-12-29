//! Transport-agnostic text localization contract shared across `relega-i18n`,
//! `relega-flow`, and the compile-time `t!` / `t_plural!` macros.

#[cfg(feature = "std")]
use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
#[cfg(target_has_atomic = "ptr")]
use alloc::sync::Arc;
#[cfg(feature = "std")]
use core::fmt;
use core::fmt::Display;

#[cfg(feature = "std")]
use crate::scope::TurnScope;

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

impl<T: Translator + ?Sized> Translator for &mut T {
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

#[cfg(target_has_atomic = "ptr")]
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

/// Unified translation target accepted by compile-time `t!` and `t_plural!` macros.
///
/// Implemented for:
/// - `(catalog, locale)` pairs where `catalog: Translator` (including `&Catalog`,
///   `&FluentCatalog`, `Arc<dyn Translator>`) and `locale: AsRef<str>`
/// - [`TurnScope`] (when `std` is enabled and a translator was bound via `enter_scope`
///   or `enter_scope_translator`).
pub trait TranslateSource {
    /// Translate `key` with named arguments.
    fn translate_with(&self, key: &str, args: &[(&str, &str)]) -> String;

    /// Translate pluralized `key` for `count` with named arguments.
    fn translate_count_with(&self, key: &str, count: i64, args: &[(&str, &str)]) -> String;
}

impl<T: TranslateSource + ?Sized> TranslateSource for &T {
    fn translate_with(&self, key: &str, args: &[(&str, &str)]) -> String {
        (**self).translate_with(key, args)
    }

    fn translate_count_with(&self, key: &str, count: i64, args: &[(&str, &str)]) -> String {
        (**self).translate_count_with(key, count, args)
    }
}

impl<T: Translator, L: AsRef<str>> TranslateSource for (T, L) {
    fn translate_with(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.0.translate(self.1.as_ref(), key, args)
    }

    fn translate_count_with(&self, key: &str, count: i64, args: &[(&str, &str)]) -> String {
        self.0.translate_count(self.1.as_ref(), key, count, args)
    }
}

/// Active translator and canonical locale bound to a [`TurnScope`].
#[cfg(feature = "std")]
#[derive(Clone)]
pub struct ScopedTranslator {
    /// Bound catalog (`Catalog`, `FluentCatalog`, or any custom [`Translator`]).
    pub translator: Arc<dyn Translator>,
    /// Active normalized BCP-47 locale tag for this turn.
    pub locale: String,
}

#[cfg(feature = "std")]
impl fmt::Debug for ScopedTranslator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopedTranslator")
            .field("locale", &self.locale)
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "std")]
impl ScopedTranslator {
    /// Bind `translator` and `locale` into `scope`.
    pub fn install(scope: &TurnScope, translator: Arc<dyn Translator>, locale: impl Into<String>) {
        scope.insert(Self {
            translator,
            locale: locale.into(),
        });
    }
}

#[cfg(feature = "std")]
impl TranslateSource for TurnScope {
    fn translate_with(&self, key: &str, args: &[(&str, &str)]) -> String {
        match self.get::<ScopedTranslator>() {
            Some(bound) => bound.translator.translate(&bound.locale, key, args),
            None => key.to_owned(),
        }
    }

    fn translate_count_with(&self, key: &str, count: i64, args: &[(&str, &str)]) -> String {
        match self.get::<ScopedTranslator>() {
            Some(bound) => bound
                .translator
                .translate_count(&bound.locale, key, count, args),
            None => key.to_owned(),
        }
    }
}

/// Format a placeholder argument for `t!` / `t_plural!` without requiring `extern crate alloc`
/// in downstream callers.
#[doc(hidden)]
#[must_use]
pub fn arg_to_string<T: Display + ?Sized>(value: &T) -> String {
    format!("{value}")
}
