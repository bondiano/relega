//! Transport-agnostic localization catalogs, fallback chains, pluralization,
//! per-turn [`TurnScope`] bindings, and optional Telegram helpers.
//!
//! By default this crate has **zero Telegram dependencies**: dictionaries,
//! locale resolution, pluralization, and `TurnScope` helpers work identically
//! for Telegram plugins, WebSocket/HTTP plugins, and CLI or background jobs.
//! Enable `feature = "telegram"` for `telegram::user_language_code` and
//! `telegram::build_set_my_commands`.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, FileType};
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::str;
use std::sync::{Arc, PoisonError, RwLock};

#[cfg(feature = "discord")]
pub mod discord;
#[cfg(feature = "fluent")]
pub mod fluent;

#[cfg(feature = "fluent")]
pub use fluent::{FluentCatalog, FluentCatalogBuilder};
use relega_core::scope::TurnScope;
pub use relega_core::translate::TranslateSource;
use relega_core::translate::{ScopedTranslator, Translator};
pub use relega_macros::{t, t_plural};
use serde_json::{Map as JsonMap, Value as JsonValue};
use thiserror::Error;
use toml::{Table as TomlTable, Value as TomlValue};

/// Errors raised while loading or building a [`Catalog`].
///
/// Every variant preserves the originating file path and/or key when available.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum I18nError {
    /// Reading a locale file or directory failed.
    #[error("i18n file error at `{}`: {source}", .path.display())]
    File {
        /// Path that could not be opened or read.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: io::Error,
    },
    /// Parsing TOML or JSON content failed.
    #[error("i18n parse error{}: {message}", fmt_opt_path(.path.as_deref()))]
    Parse {
        /// File path when loaded from disk.
        path: Option<PathBuf>,
        /// Parser diagnostic message.
        message: String,
    },
    /// Document structure was incompatible with flat string translation entries.
    #[error(
        "i18n invalid structure{}{}: {message}",
        fmt_opt_path(.path.as_deref()),
        fmt_opt_key(.key.as_deref())
    )]
    InvalidStructure {
        /// File path when loaded from disk.
        path: Option<PathBuf>,
        /// Dotted key path where the structural error occurred, if any.
        key: Option<String>,
        /// Human-readable reason.
        message: String,
    },
    /// Two files in the same directory declared the same locale code.
    #[error(
        "i18n locale collision for `{locale}` at `{}` (already loaded from `{}`)",
        .path.display(),
        .existing_path.display()
    )]
    LocaleCollision {
        /// Colliding locale code.
        locale: String,
        /// Duplicate file path.
        path: PathBuf,
        /// Previously loaded file path for the same locale.
        existing_path: PathBuf,
    },
    /// A translation key collided with an existing key in the same locale.
    #[error(
        "i18n key collision for `{key}` in locale `{locale}`{}",
        fmt_opt_path(.path.as_deref())
    )]
    KeyCollision {
        /// Locale containing the duplicate key.
        locale: String,
        /// Dotted key that collided.
        key: String,
        /// File path when loaded from disk.
        path: Option<PathBuf>,
    },
}

impl I18nError {
    /// File path associated with this error, if loaded from disk.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::File { path, .. } | Self::LocaleCollision { path, .. } => Some(path.as_path()),
            Self::Parse { path, .. }
            | Self::InvalidStructure { path, .. }
            | Self::KeyCollision { path, .. } => path.as_deref(),
        }
    }

    /// Translation key associated with this error, if applicable.
    #[must_use]
    pub fn key(&self) -> Option<&str> {
        match self {
            Self::InvalidStructure { key, .. } => key.as_deref(),
            Self::KeyCollision { key, .. } => Some(key.as_str()),
            Self::File { .. } | Self::Parse { .. } | Self::LocaleCollision { .. } => None,
        }
    }
}

fn fmt_opt_path(path: Option<&Path>) -> String {
    match path {
        Some(p) => format!(" in `{}`", p.display()),
        None => String::new(),
    }
}

fn fmt_opt_key(key: Option<&str>) -> String {
    match key {
        Some(k) => format!(" at key `{k}`"),
        None => String::new(),
    }
}

/// Supported baseline CLDR plural categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PluralCategory {
    /// Singular (`1`, and `21, 31, ...` in East Slavic).
    One,
    /// East Slavic paucals (`2..=4, 22..=24, ...`).
    Few,
    /// East Slavic `0, 5..=20, 25..=30, ...`.
    Many,
    /// Default fallback category.
    Other,
}

impl PluralCategory {
    /// Wire suffix appended as `<key>.<suffix>`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::One => "one",
            Self::Few => "few",
            Self::Many => "many",
            Self::Other => "other",
        }
    }
}

impl fmt::Display for PluralCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Canonicalize a BCP-47 / POSIX locale tag:
/// trims surrounding whitespace, replaces `_` with `-`, drops empty segments,
/// lowercases the primary language subtag (and extension/private-use subtags),
/// uppercases two-letter alphabetic region subtags (`en_us` -> `en-US`),
/// and titlecases four-letter alphabetic script subtags (`zh_hans_cn` -> `zh-Hans-CN`).
fn normalize_locale_tag(tag: &str) -> String {
    let trimmed = tag.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(trimmed.len());
    let mut in_extension = false;
    for (idx, part) in trimmed
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .enumerate()
    {
        if idx > 0 {
            out.push('-');
        }
        if idx == 0 || in_extension {
            push_ascii_lower(&mut out, part);
        } else if part.len() == 1 {
            push_ascii_lower(&mut out, part);
            in_extension = true;
        } else if part.len() == 2 && part.as_bytes().iter().all(u8::is_ascii_alphabetic) {
            for b in part.bytes() {
                out.push(char::from(b.to_ascii_uppercase()));
            }
        } else if part.len() == 4 && part.as_bytes().iter().all(u8::is_ascii_alphabetic) {
            let mut bytes = part.bytes();
            if let Some(first) = bytes.next() {
                out.push(char::from(first.to_ascii_uppercase()));
                for b in bytes {
                    out.push(char::from(b.to_ascii_lowercase()));
                }
            }
        } else {
            push_ascii_lower(&mut out, part);
        }
    }
    out
}

fn push_ascii_lower(out: &mut String, text: &str) {
    for ch in text.chars() {
        out.push(ch.to_ascii_lowercase());
    }
}

fn is_canonical_locale_tag(tag: &str) -> bool {
    if tag.is_empty()
        || tag.as_bytes().first().is_some_and(u8::is_ascii_whitespace)
        || tag.as_bytes().last().is_some_and(u8::is_ascii_whitespace)
        || tag.contains('_')
    {
        return false;
    }
    let mut in_extension = false;
    let mut count = 0_usize;
    for part in tag.split('-') {
        if part.is_empty() {
            return false;
        }
        let bytes = part.as_bytes();
        if count == 0 || in_extension {
            if !bytes.iter().all(|b| !b.is_ascii_uppercase()) {
                return false;
            }
        } else if bytes.len() == 1 {
            if bytes[0].is_ascii_uppercase() {
                return false;
            }
            in_extension = true;
        } else if bytes.len() == 2 && bytes.iter().all(u8::is_ascii_alphabetic) {
            if !bytes.iter().all(u8::is_ascii_uppercase) {
                return false;
            }
        } else if bytes.len() == 4 && bytes.iter().all(u8::is_ascii_alphabetic) {
            if !bytes[0].is_ascii_uppercase() || !bytes[1..].iter().all(u8::is_ascii_lowercase) {
                return false;
            }
        } else if !bytes.iter().all(|b| !b.is_ascii_uppercase()) {
            return false;
        }
        count += 1;
    }
    count > 0
}

fn normalize_locale_cow(tag: &str) -> Cow<'_, str> {
    if is_canonical_locale_tag(tag) {
        Cow::Borrowed(tag)
    } else {
        Cow::Owned(normalize_locale_tag(tag))
    }
}

/// Compute the plural category for `count` in `locale`.
///
/// Normalizes `locale` before extracting its primary language subtag. Supports East
/// Slavic (`ru`, `uk`, `be`) `one`/`few`/`many` rules and the baseline English
/// (`one`/`other`) rule for all other locales.
#[must_use]
pub fn plural_category(locale: &str, count: i64) -> PluralCategory {
    let primary = locale
        .trim()
        .split(['-', '_'])
        .find(|part| !part.is_empty())
        .unwrap_or("");
    if primary.eq_ignore_ascii_case("ru")
        || primary.eq_ignore_ascii_case("uk")
        || primary.eq_ignore_ascii_case("be")
    {
        east_slavic_category(count)
    } else {
        english_category(count)
    }
}

fn base_language(locale: &str) -> String {
    locale
        .trim()
        .split(['-', '_'])
        .find(|part| !part.is_empty())
        .map_or_else(String::new, str::to_ascii_lowercase)
}

const fn english_category(count: i64) -> PluralCategory {
    if count == 1 {
        PluralCategory::One
    } else {
        PluralCategory::Other
    }
}

const fn east_slavic_category(count: i64) -> PluralCategory {
    let n = count.unsigned_abs();
    let mod10 = n % 10;
    let mod100 = n % 100;
    if mod10 == 1 && mod100 != 11 {
        PluralCategory::One
    } else if mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14) {
        PluralCategory::Few
    } else {
        PluralCategory::Many
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CatalogInner {
    default_locale: String,
    locales: BTreeMap<String, BTreeMap<String, String>>,
    fallbacks: BTreeMap<String, Vec<String>>,
}

/// Flat-keyed localization catalog supporting memory, JSON, TOML, and directory loading.
///
/// Cloning is `O(1)` via copy-on-write internal sharing so catalogs can be passed by value
/// across dialogs and handlers without wrapping in `Arc`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    inner: Arc<CatalogInner>,
}

impl AsRef<Self> for Catalog {
    fn as_ref(&self) -> &Self {
        self
    }
}

impl Catalog {
    /// Create an empty catalog whose fallback chains terminate at `default_locale`.
    ///
    /// The locale tag is canonicalized to BCP-47 form (for example `"en_us"` -> `"en-US"`).
    #[must_use]
    pub fn new(default_locale: impl Into<String>) -> Self {
        Self {
            inner: Arc::new(CatalogInner {
                default_locale: normalize_locale_tag(&default_locale.into()),
                locales: BTreeMap::new(),
                fallbacks: BTreeMap::new(),
            }),
        }
    }

    /// Borrow the configured default locale.
    #[must_use]
    pub fn default_locale(&self) -> &str {
        &self.inner.default_locale
    }

    /// Return all registered locale identifiers in deterministic sorted order.
    #[must_use]
    pub fn locales(&self) -> Vec<&str> {
        self.inner.locales.keys().map(String::as_str).collect()
    }

    /// Return `true` if `locale` (after BCP-47 normalization) has a registered translation table.
    #[must_use]
    pub fn has_locale(&self, locale: &str) -> bool {
        let normalized = normalize_locale_tag(locale);
        self.inner.locales.contains_key(&normalized)
    }

    /// Register an explicit fallback chain for `locale`.
    ///
    /// Locale tags in both `locale` and `chain` are canonicalized to BCP-47 form.
    /// Configured fallbacks are traversed after the exact locale and its base language,
    /// before `default_locale`, with cycle protection.
    pub fn with_fallback(
        &mut self,
        locale: impl Into<String>,
        chain: impl IntoIterator<Item = impl Into<String>>,
    ) -> &mut Self {
        let locale = normalize_locale_tag(&locale.into());
        if !locale.is_empty() {
            let normalized_chain = chain
                .into_iter()
                .map(|tag| normalize_locale_tag(&tag.into()))
                .filter(|tag| !tag.is_empty())
                .collect();
            Arc::make_mut(&mut self.inner)
                .fallbacks
                .insert(locale, normalized_chain);
        }
        self
    }

    /// Insert entries for `locale`, failing with [`I18nError::KeyCollision`] on any duplicate key.
    ///
    /// `locale` is canonicalized to BCP-47 form. Use [`Self::merge_locale`] when deliberately
    /// overriding existing translations.
    pub fn add_locale<K, V>(
        &mut self,
        locale: impl Into<String>,
        entries: impl IntoIterator<Item = (K, V)>,
    ) -> Result<&mut Self, I18nError>
    where
        K: Into<String>,
        V: Into<String>,
    {
        let locale = normalize_locale_tag(&locale.into());
        let mut incoming = BTreeMap::new();
        for (k, v) in entries {
            let key = k.into();
            if incoming.insert(key.clone(), v.into()).is_some() {
                return Err(I18nError::KeyCollision {
                    locale,
                    key,
                    path: None,
                });
            }
        }
        self.insert_checked(&locale, incoming, None)?;
        Ok(self)
    }

    /// Explicitly merge `entries` into `locale`, overriding any colliding keys.
    ///
    /// `locale` is canonicalized to BCP-47 form before merging.
    pub fn merge_locale<K, V>(
        &mut self,
        locale: impl Into<String>,
        entries: impl IntoIterator<Item = (K, V)>,
    ) -> &mut Self
    where
        K: Into<String>,
        V: Into<String>,
    {
        let locale = normalize_locale_tag(&locale.into());
        let table = Arc::make_mut(&mut self.inner)
            .locales
            .entry(locale)
            .or_default();
        for (k, v) in entries {
            table.insert(k.into(), v.into());
        }
        self
    }

    /// Parse a JSON translation object and insert it into `locale`, failing on duplicate keys.
    pub fn add_json(&mut self, locale: &str, content: &str) -> Result<&mut Self, I18nError> {
        self.add_json_with_path(locale, content, None)
    }

    /// Read and parse a JSON file into `locale`, preserving the file path in any [`I18nError`].
    pub fn add_json_file(
        &mut self,
        locale: &str,
        path: impl AsRef<Path>,
    ) -> Result<&mut Self, I18nError> {
        let path = path.as_ref();
        let content = fs::read_to_string(path).map_err(|source| I18nError::File {
            path: path.to_path_buf(),
            source,
        })?;
        self.add_json_with_path(locale, &content, Some(path))
    }

    /// Parse a TOML translation table and insert it into `locale`, failing on duplicate keys.
    pub fn add_toml(&mut self, locale: &str, content: &str) -> Result<&mut Self, I18nError> {
        self.add_toml_with_path(locale, content, None)
    }

    /// Read and parse a TOML file into `locale`, preserving the file path in any [`I18nError`].
    pub fn add_toml_file(
        &mut self,
        locale: &str,
        path: impl AsRef<Path>,
    ) -> Result<&mut Self, I18nError> {
        let path = path.as_ref();
        let content = fs::read_to_string(path).map_err(|source| I18nError::File {
            path: path.to_path_buf(),
            source,
        })?;
        self.add_toml_with_path(locale, &content, Some(path))
    }

    /// Load all `.toml` and `.json` files in `dir` in sorted filename order.
    ///
    /// Each file's stem is canonicalized to BCP-47 form (`en.toml` -> `"en"`,
    /// `en_us.json` -> `"en-US"`). Two files mapping to the same normalized locale
    /// (for example `en.toml` and `en.json`, or `en_US.toml` and `en-us.json`)
    /// fail with [`I18nError::LocaleCollision`].
    ///
    /// Loading is atomic: all entries are validated and staged before mutating `self`,
    /// and broken symlinks or symlinks resolving outside `dir` return an [`I18nError`].
    pub fn load_dir(&mut self, dir: impl AsRef<Path>) -> Result<&mut Self, I18nError> {
        self.load_dir_filtered(dir.as_ref(), DirFilter::All)
    }

    /// Load all `.toml` files in `dir` in sorted filename order.
    ///
    /// Loading is atomic and validates symlinks identically to [`Self::load_dir`].
    pub fn load_toml_dir(&mut self, dir: impl AsRef<Path>) -> Result<&mut Self, I18nError> {
        self.load_dir_filtered(dir.as_ref(), DirFilter::TomlOnly)
    }

    /// Load all `.json` files in `dir` in sorted filename order.
    ///
    /// Loading is atomic and validates symlinks identically to [`Self::load_dir`].
    pub fn load_json_dir(&mut self, dir: impl AsRef<Path>) -> Result<&mut Self, I18nError> {
        self.load_dir_filtered(dir.as_ref(), DirFilter::JsonOnly)
    }

    /// Resolve the active locale via `session_override -> update_language -> default_locale`.
    ///
    /// Non-empty tags are canonicalized to BCP-47 form (for example `"en_US"` -> `"en-US"`).
    #[must_use]
    pub fn resolve_locale(
        &self,
        session_override: Option<&str>,
        update_language: Option<&str>,
    ) -> String {
        session_override
            .map(normalize_locale_tag)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                update_language
                    .map(normalize_locale_tag)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| self.inner.default_locale.clone())
    }

    /// Compute the deterministic, cycle-free fallback chain for `locale`.
    ///
    /// `locale` is canonicalized to BCP-47 form before traversal.
    /// Order: exact `locale` -> base language (`en-US` -> `en`) -> configured custom fallbacks
    /// (traversed breadth-first with cycle protection) -> `default_locale`.
    #[must_use]
    pub fn fallback_chain(&self, locale: &str) -> Vec<String> {
        let mut chain = Vec::new();
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();

        let initial = normalize_locale_tag(locale);
        if !initial.is_empty() {
            queue.push_back(initial);
        }

        while let Some(current) = queue.pop_front() {
            if current.is_empty() || !visited.insert(current.clone()) {
                continue;
            }
            chain.push(current.clone());

            let base = base_language(&current);
            if !base.is_empty() && base != current && !visited.contains(&base) {
                queue.push_back(base);
            }

            if let Some(extra) = self.inner.fallbacks.get(&current) {
                for next in extra {
                    if !visited.contains(next) {
                        queue.push_back(next.clone());
                    }
                }
            }
        }

        if !self.inner.default_locale.is_empty()
            && visited.insert(self.inner.default_locale.clone())
        {
            chain.push(self.inner.default_locale.clone());
        }
        chain
    }

    fn visit_fallback_chain<R>(
        &self,
        locale: &str,
        mut visit: impl FnMut(&str) -> ControlFlow<R>,
    ) -> Option<R> {
        if self.inner.fallbacks.is_empty() {
            let initial = normalize_locale_cow(locale);
            let default = self.inner.default_locale.as_str();
            if !initial.is_empty() {
                if let ControlFlow::Break(found) = visit(initial.as_ref()) {
                    return Some(found);
                }
                if let Some((base, _)) = initial.split_once('-')
                    && !base.is_empty()
                    && base != initial.as_ref()
                {
                    if let ControlFlow::Break(found) = visit(base) {
                        return Some(found);
                    }
                    if !default.is_empty()
                        && default != initial.as_ref()
                        && default != base
                        && let ControlFlow::Break(found) = visit(default)
                    {
                        return Some(found);
                    }
                    return None;
                }
            }
            if !default.is_empty()
                && default != initial.as_ref()
                && let ControlFlow::Break(found) = visit(default)
            {
                return Some(found);
            }
            return None;
        }
        for candidate in self.fallback_chain(locale) {
            if let ControlFlow::Break(found) = visit(&candidate) {
                return Some(found);
            }
        }
        None
    }

    /// Look up the raw template for `key` in `locale` along [`Self::fallback_chain`].
    #[must_use]
    pub fn lookup(&self, locale: &str, key: &str) -> Option<&str> {
        self.visit_fallback_chain(locale, |candidate| {
            if let Some(table) = self.inner.locales.get(candidate)
                && let Some(template) = table.get(key)
            {
                return ControlFlow::Break(template.as_str());
            }
            ControlFlow::Continue(())
        })
    }

    /// Translate `key` in `locale`, interpolating `{placeholder}` values from `args` in a single pass.
    ///
    /// Empty translations (`""`) are preserved as `""`. Missing keys return `key` unchanged.
    #[must_use]
    pub fn translate(&self, locale: &str, key: &str, args: &[(&str, &str)]) -> String {
        match self.lookup(locale, key) {
            Some(template) => interpolate(template, args),
            None => key.to_owned(),
        }
    }

    /// Pluralizing translation for `count` in `locale`.
    ///
    /// Walks [`Self::fallback_chain`] one candidate locale at a time. For each candidate
    /// locale, computes [`plural_category`] using that candidate's plural rules and checks
    /// `<key>.<category>`, then `<key>.other` within that candidate's table before advancing
    /// to the next fallback locale. If no locale defines a matching plural form, returns
    /// `key` interpolated with the bindings.
    ///
    /// Automatically binds `{count}` to `count.to_string()`; if `args` explicitly supplies a
    /// `"count"` entry, the caller-provided value takes precedence.
    #[must_use]
    pub fn translate_count(
        &self,
        locale: &str,
        key: &str,
        count: i64,
        args: &[(&str, &str)],
    ) -> String {
        let mut count_buf = [0_u8; 24];
        let count_str = format_i64_stack(count, &mut count_buf);
        let mut key_buf = String::with_capacity(key.len() + 6);

        let found = self.visit_fallback_chain(locale, |candidate| {
            let Some(table) = self.inner.locales.get(candidate) else {
                return ControlFlow::Continue(());
            };
            let category = plural_category(candidate, count);
            if category != PluralCategory::Other {
                key_buf.clear();
                key_buf.push_str(key);
                key_buf.push('.');
                key_buf.push_str(category.as_str());
                if let Some(template) = table.get(&key_buf) {
                    return ControlFlow::Break(template.as_str());
                }
            }
            key_buf.clear();
            key_buf.push_str(key);
            key_buf.push_str(".other");
            if let Some(template) = table.get(&key_buf) {
                return ControlFlow::Break(template.as_str());
            }
            ControlFlow::Continue(())
        });

        interpolate_with_count(found.unwrap_or(key), args, Some(count_str))
    }

    fn add_json_with_path(
        &mut self,
        locale: &str,
        content: &str,
        path: Option<&Path>,
    ) -> Result<&mut Self, I18nError> {
        let locale = normalize_locale_tag(locale);
        let flat = parse_json_entries(&locale, content, path)?;
        self.insert_checked(&locale, flat, path)?;
        Ok(self)
    }

    fn add_toml_with_path(
        &mut self,
        locale: &str,
        content: &str,
        path: Option<&Path>,
    ) -> Result<&mut Self, I18nError> {
        let locale = normalize_locale_tag(locale);
        let flat = parse_toml_entries(&locale, content, path)?;
        self.insert_checked(&locale, flat, path)?;
        Ok(self)
    }

    fn insert_checked(
        &mut self,
        locale: &str,
        entries: BTreeMap<String, String>,
        path: Option<&Path>,
    ) -> Result<(), I18nError> {
        let locale = normalize_locale_tag(locale);
        if let Some(existing) = self.inner.locales.get(&locale) {
            check_no_key_collisions(existing, &entries, &locale, path)?;
        }
        Arc::make_mut(&mut self.inner)
            .locales
            .entry(locale)
            .or_default()
            .extend(entries);
        Ok(())
    }

    fn load_dir_filtered(&mut self, dir: &Path, filter: DirFilter) -> Result<&mut Self, I18nError> {
        let read_dir = fs::read_dir(dir).map_err(|source| I18nError::File {
            path: dir.to_path_buf(),
            source,
        })?;

        let mut paths = Vec::new();
        for entry in read_dir {
            let entry = entry.map_err(|source| I18nError::File {
                path: dir.to_path_buf(),
                source,
            })?;
            paths.push(entry.path());
        }
        paths.sort();

        let mut seen_locales: BTreeMap<String, PathBuf> = BTreeMap::new();
        let mut staged: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        let mut canonical_dir: Option<PathBuf> = None;

        for path in paths {
            let meta = fs::symlink_metadata(&path).map_err(|source| I18nError::File {
                path: path.clone(),
                source,
            })?;
            let file_type = meta.file_type();
            if file_type.is_dir() {
                continue;
            }

            let Some(ext) = path.extension().and_then(OsStr::to_str) else {
                continue;
            };
            let format = match (filter, ext) {
                (DirFilter::All | DirFilter::TomlOnly, "toml") => FileFormat::Toml,
                (DirFilter::All | DirFilter::JsonOnly, "json") => FileFormat::Json,
                _ => continue,
            };

            validate_dir_entry(dir, &path, file_type, &mut canonical_dir)?;

            let Some(raw_stem) = path.file_stem().and_then(OsStr::to_str) else {
                return Err(I18nError::InvalidStructure {
                    path: Some(path),
                    key: None,
                    message: String::from("locale filename must be valid UTF-8"),
                });
            };
            let locale = normalize_locale_tag(raw_stem);
            if locale.is_empty() {
                return Err(I18nError::InvalidStructure {
                    path: Some(path),
                    key: None,
                    message: String::from("locale filename stem must not be empty"),
                });
            }

            if let Some(existing_path) = seen_locales.get(&locale) {
                return Err(I18nError::LocaleCollision {
                    locale,
                    path,
                    existing_path: existing_path.clone(),
                });
            }
            seen_locales.insert(locale.clone(), path.clone());

            let content = fs::read_to_string(&path).map_err(|source| I18nError::File {
                path: path.clone(),
                source,
            })?;
            let entries = match format {
                FileFormat::Toml => parse_toml_entries(&locale, &content, Some(&path))?,
                FileFormat::Json => parse_json_entries(&locale, &content, Some(&path))?,
            };

            if let Some(existing) = self.inner.locales.get(&locale) {
                check_no_key_collisions(existing, &entries, &locale, Some(&path))?;
            }
            if let Some(existing) = staged.get(&locale) {
                check_no_key_collisions(existing, &entries, &locale, Some(&path))?;
            }
            staged.entry(locale).or_default().extend(entries);
        }

        let inner = Arc::make_mut(&mut self.inner);
        for (locale, entries) in staged {
            inner.locales.entry(locale).or_default().extend(entries);
        }
        Ok(self)
    }
}

impl Translator for Catalog {
    fn lookup(&self, locale: &str, key: &str) -> Option<&str> {
        Self::lookup(self, locale, key)
    }

    fn translate(&self, locale: &str, key: &str, args: &[(&str, &str)]) -> String {
        Self::translate(self, locale, key, args)
    }

    fn translate_count(
        &self,
        locale: &str,
        key: &str,
        count: i64,
        args: &[(&str, &str)],
    ) -> String {
        Self::translate_count(self, locale, key, count, args)
    }
}

fn validate_dir_entry(
    dir: &Path,
    path: &Path,
    file_type: FileType,
    canonical_dir: &mut Option<PathBuf>,
) -> Result<(), I18nError> {
    if file_type.is_symlink() {
        if canonical_dir.is_none() {
            let resolved = fs::canonicalize(dir).map_err(|source| I18nError::File {
                path: dir.to_path_buf(),
                source,
            })?;
            *canonical_dir = Some(resolved);
        }
        let root_dir = canonical_dir.as_deref().unwrap_or(dir);
        let target = fs::canonicalize(path).map_err(|source| I18nError::File {
            path: path.to_path_buf(),
            source,
        })?;
        if !target.starts_with(root_dir) {
            return Err(I18nError::InvalidStructure {
                path: Some(path.to_path_buf()),
                key: None,
                message: String::from("locale symlink resolves outside the locale directory"),
            });
        }
        let target_meta = fs::metadata(&target).map_err(|source| I18nError::File {
            path: path.to_path_buf(),
            source,
        })?;
        if !target_meta.is_file() {
            return Err(I18nError::InvalidStructure {
                path: Some(path.to_path_buf()),
                key: None,
                message: String::from("locale symlink target must be a regular file"),
            });
        }
        return Ok(());
    }
    if !file_type.is_file() {
        return Err(I18nError::InvalidStructure {
            path: Some(path.to_path_buf()),
            key: None,
            message: String::from("locale entry must be a regular file"),
        });
    }
    Ok(())
}

fn check_no_key_collisions(
    existing: &BTreeMap<String, String>,
    incoming: &BTreeMap<String, String>,
    locale: &str,
    path: Option<&Path>,
) -> Result<(), I18nError> {
    for key in incoming.keys() {
        if existing.contains_key(key) {
            return Err(I18nError::KeyCollision {
                locale: locale.to_owned(),
                key: key.clone(),
                path: path.map(Path::to_path_buf),
            });
        }
    }
    Ok(())
}

fn parse_json_entries(
    locale: &str,
    content: &str,
    path: Option<&Path>,
) -> Result<BTreeMap<String, String>, I18nError> {
    let value: JsonValue = serde_json::from_str(content).map_err(|err| I18nError::Parse {
        path: path.map(Path::to_path_buf),
        message: err.to_string(),
    })?;
    let Some(root) = value.as_object() else {
        return Err(I18nError::InvalidStructure {
            path: path.map(Path::to_path_buf),
            key: None,
            message: String::from("JSON translation root must be an object"),
        });
    };
    let mut flat = BTreeMap::new();
    flatten_json_map(locale, "", root, path, &mut flat)?;
    Ok(flat)
}

fn parse_toml_entries(
    locale: &str,
    content: &str,
    path: Option<&Path>,
) -> Result<BTreeMap<String, String>, I18nError> {
    let root: TomlTable = toml::from_str(content).map_err(|err| I18nError::Parse {
        path: path.map(Path::to_path_buf),
        message: err.to_string(),
    })?;
    let mut flat = BTreeMap::new();
    flatten_toml_table(locale, "", &root, path, &mut flat)?;
    Ok(flat)
}

#[derive(Clone, Copy)]
enum DirFilter {
    All,
    TomlOnly,
    JsonOnly,
}

#[derive(Clone, Copy)]
enum FileFormat {
    Toml,
    Json,
}

fn join_key(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_owned()
    } else {
        format!("{prefix}.{key}")
    }
}

fn flatten_json_map(
    locale: &str,
    prefix: &str,
    map: &JsonMap<String, JsonValue>,
    path: Option<&Path>,
    out: &mut BTreeMap<String, String>,
) -> Result<(), I18nError> {
    for (k, v) in map {
        let full_key = join_key(prefix, k);
        match v {
            JsonValue::Object(child) => {
                flatten_json_map(locale, &full_key, child, path, out)?;
            }
            JsonValue::String(text) => {
                insert_flat_leaf(locale, full_key, text.clone(), path, out)?;
            }
            JsonValue::Number(num) => {
                insert_flat_leaf(locale, full_key, num.to_string(), path, out)?;
            }
            JsonValue::Bool(flag) => {
                insert_flat_leaf(locale, full_key, flag.to_string(), path, out)?;
            }
            JsonValue::Null | JsonValue::Array(_) => {
                return Err(I18nError::InvalidStructure {
                    path: path.map(Path::to_path_buf),
                    key: Some(full_key),
                    message: String::from(
                        "JSON translation values must be strings, numbers, booleans, or nested objects",
                    ),
                });
            }
        }
    }
    Ok(())
}

fn flatten_toml_table(
    locale: &str,
    prefix: &str,
    table: &TomlTable,
    path: Option<&Path>,
    out: &mut BTreeMap<String, String>,
) -> Result<(), I18nError> {
    for (k, v) in table {
        let full_key = join_key(prefix, k);
        match v {
            TomlValue::Table(child) => {
                flatten_toml_table(locale, &full_key, child, path, out)?;
            }
            TomlValue::String(text) => {
                insert_flat_leaf(locale, full_key, text.clone(), path, out)?;
            }
            TomlValue::Integer(num) => {
                insert_flat_leaf(locale, full_key, num.to_string(), path, out)?;
            }
            TomlValue::Float(num) => {
                insert_flat_leaf(locale, full_key, num.to_string(), path, out)?;
            }
            TomlValue::Boolean(flag) => {
                insert_flat_leaf(locale, full_key, flag.to_string(), path, out)?;
            }
            TomlValue::Datetime(dt) => {
                insert_flat_leaf(locale, full_key, dt.to_string(), path, out)?;
            }
            TomlValue::Array(_) => {
                return Err(I18nError::InvalidStructure {
                    path: path.map(Path::to_path_buf),
                    key: Some(full_key),
                    message: String::from(
                        "TOML translation values must be scalars or nested tables, not arrays",
                    ),
                });
            }
        }
    }
    Ok(())
}

fn insert_flat_leaf(
    locale: &str,
    key: String,
    value: String,
    path: Option<&Path>,
    out: &mut BTreeMap<String, String>,
) -> Result<(), I18nError> {
    if out.insert(key.clone(), value).is_some() {
        return Err(I18nError::KeyCollision {
            locale: locale.to_owned(),
            key,
            path: path.map(Path::to_path_buf),
        });
    }
    Ok(())
}

fn format_i64_stack(value: i64, buf: &mut [u8; 24]) -> &str {
    let mut n = value.unsigned_abs();
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'0' + u8::try_from(n % 10).unwrap_or(0);
        n /= 10;
        if n == 0 {
            break;
        }
    }
    if value < 0 {
        pos -= 1;
        buf[pos] = b'-';
    }
    str::from_utf8(&buf[pos..]).unwrap_or("0")
}

/// Single-pass `{placeholder}` interpolation so replacement values are never re-expanded.
fn interpolate(template: &str, args: &[(&str, &str)]) -> String {
    interpolate_with_count(template, args, None)
}

fn interpolate_with_count(
    template: &str,
    args: &[(&str, &str)],
    implicit_count: Option<&str>,
) -> String {
    if (args.is_empty() && implicit_count.is_none()) || !template.contains('{') {
        return template.to_owned();
    }
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find('}') {
            let name = &after_open[..close];
            if let Some(nested) = name.find('{') {
                out.push('{');
                out.push_str(&name[..nested]);
                rest = &after_open[nested..];
                continue;
            }
            if let Some((_, val)) = args.iter().find(|(k, _)| *k == name) {
                out.push_str(val);
            } else if name == "count"
                && let Some(count_val) = implicit_count
            {
                out.push_str(count_val);
            } else {
                out.push('{');
                out.push_str(name);
                out.push('}');
            }
            rest = &after_open[close + 1..];
        } else {
            out.push('{');
            rest = after_open;
        }
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------
// Per-turn TurnScope binding
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct ScopeI18nState {
    catalog: Catalog,
    locale: String,
}

/// Bind `catalog` and resolved `locale` to the current update's [`TurnScope`].
///
/// Accepts [`Catalog`], `&Catalog`, or `Arc<Catalog>`. `locale` is canonicalized to BCP-47
/// form. The binding lives strictly inside `scope` and vanishes when the turn ends,
/// ensuring zero leakage between consecutive updates.
pub fn enter_scope(scope: &TurnScope, catalog: impl AsRef<Catalog>, locale: impl Into<String>) {
    let normalized = normalize_locale_tag(&locale.into());
    let cat = catalog.as_ref().clone();
    ScopedTranslator::install(scope, Arc::new(cat.clone()), normalized.clone());
    scope.insert(ScopeI18nState {
        catalog: cat,
        locale: normalized,
    });
}

/// Bind any [`Translator`] (such as [`Catalog`] or `FluentCatalog`) and resolved `locale`
/// into `scope` so `t!(scope, ...)` and `t_plural!(scope, ...)` resolve against it.
pub fn enter_scope_translator(
    scope: &TurnScope,
    translator: Arc<dyn Translator>,
    locale: impl Into<String>,
) {
    let normalized = normalize_locale_tag(&locale.into());
    ScopedTranslator::install(scope, translator, normalized);
}

/// Explicitly clear any active localization binding from `scope`.
pub fn leave_scope(scope: &TurnScope) {
    let _ = scope.remove::<ScopeI18nState>();
    let _ = scope.remove::<ScopedTranslator>();
}

/// Read the active locale bound to `scope`, if [`enter_scope`] or [`enter_scope_translator`]
/// was called.
#[must_use]
pub fn current_locale(scope: &TurnScope) -> Option<String> {
    scope
        .get::<ScopedTranslator>()
        .map(|state| state.locale)
        .or_else(|| scope.get::<ScopeI18nState>().map(|state| state.locale))
}

/// Translate `key` using the catalog and locale active in `scope`.
///
/// Returns `key` unchanged if no catalog was bound to `scope`.
#[must_use]
pub fn t_in(scope: &TurnScope, key: &str, args: &[(&str, &str)]) -> String {
    if let Some(bound) = scope.get::<ScopedTranslator>() {
        return bound.translator.translate(&bound.locale, key, args);
    }
    match scope.get::<ScopeI18nState>() {
        Some(state) => state.catalog.translate(&state.locale, key, args),
        None => key.to_owned(),
    }
}

/// Pluralizing variant of [`t_in`] reading the active catalog and locale from `scope`.
#[must_use]
pub fn tn_in(scope: &TurnScope, key: &str, count: i64, args: &[(&str, &str)]) -> String {
    if let Some(bound) = scope.get::<ScopedTranslator>() {
        return bound
            .translator
            .translate_count(&bound.locale, key, count, args);
    }
    match scope.get::<ScopeI18nState>() {
        Some(state) => state
            .catalog
            .translate_count(&state.locale, key, count, args),
        None => key.to_owned(),
    }
}

/// Thread-safe in-memory per-user locale override registry.
///
/// Stores explicit user language choices (`set_locale(user_id, "ru")`) with canonical
/// BCP-47 normalization and pairs cleanly with `Catalog::resolve_locale(store.get(user_id).as_deref(), tg_lang)`.
#[derive(Clone, Default)]
pub struct UserLocales {
    overrides: Arc<RwLock<BTreeMap<i64, String>>>,
}

impl fmt::Debug for UserLocales {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UserLocales")
            .field("len", &self.len())
            .finish()
    }
}

impl UserLocales {
    /// Create an empty user-locale override map.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Persist a normalized locale override for `user_id`.
    pub fn set(&self, user_id: i64, locale: impl AsRef<str>) {
        let normalized = normalize_locale_tag(locale.as_ref());
        if !normalized.is_empty() {
            self.overrides
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(user_id, normalized);
        }
    }

    /// Look up the explicit locale override for `user_id`, if any.
    #[must_use]
    pub fn get(&self, user_id: i64) -> Option<String> {
        self.overrides
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&user_id)
            .cloned()
    }

    /// Remove any explicit locale override for `user_id`.
    pub fn clear(&self, user_id: i64) -> Option<String> {
        self.overrides
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&user_id)
    }

    /// Export all overrides as a deterministic sorted map (for snapshotting into external storage).
    #[must_use]
    pub fn snapshot(&self) -> BTreeMap<i64, String> {
        self.overrides
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Restore overrides from a previously exported map.
    pub fn restore(&self, entries: impl IntoIterator<Item = (i64, String)>) {
        let mut guard = self
            .overrides
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        for (user_id, locale) in entries {
            let normalized = normalize_locale_tag(&locale);
            if !normalized.is_empty() {
                guard.insert(user_id, normalized);
            }
        }
    }

    /// Number of stored user overrides.
    #[must_use]
    pub fn len(&self) -> usize {
        self.overrides
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Whether zero user overrides are stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

// ---------------------------------------------------------------------------
// Optional Telegram adapter helpers (`feature = "telegram"`)
// ---------------------------------------------------------------------------

/// Optional Telegram-specific localization helpers (`user_language_code` and `setMyCommands`).
#[cfg(feature = "telegram")]
pub mod telegram {
    use relega_core::metadata::CommandLocalizer;
    use relega_telegram_client::requests::SetMyCommands;
    use relega_telegram_types::model::{BotCommand, BotCommandScope, Update};

    use crate::{Catalog, normalize_locale_tag};

    /// Adapter exposing a [`Catalog`] as a [`CommandLocalizer`] under a key prefix such as
    /// `"commands."`.
    ///
    /// Returns `None` when no translation key exists in the catalog, ensuring missing
    /// commands are never fabricated and fallback resolution keeps each command's
    /// registered description.
    #[derive(Clone, Debug)]
    pub struct CatalogCommandLocalizer {
        catalog: Catalog,
        key_prefix: String,
    }

    impl CatalogCommandLocalizer {
        /// Wrap `catalog` looking up keys at `"{key_prefix}{command}"`.
        ///
        /// Accepts [`Catalog`], `&Catalog`, or `Arc<Catalog>`.
        #[must_use]
        pub fn new(catalog: impl AsRef<Catalog>, key_prefix: impl Into<String>) -> Self {
            Self {
                catalog: catalog.as_ref().clone(),
                key_prefix: key_prefix.into(),
            }
        }
    }

    impl CommandLocalizer for CatalogCommandLocalizer {
        fn translate(&self, locale: &str, command: &str) -> Option<String> {
            let key = format!("{}{}", self.key_prefix, command);
            self.catalog.lookup(locale, &key).map(str::to_owned)
        }
    }

    impl CommandLocalizer for Catalog {
        fn translate(&self, locale: &str, command: &str) -> Option<String> {
            self.lookup(locale, command)
                .or_else(|| self.lookup(locale, &format!("commands.{command}")))
                .map(str::to_owned)
        }
    }

    /// Extract the incoming sender's Telegram `language_code`, if present on `update`.
    #[must_use]
    pub fn user_language_code(update: &Update) -> Option<&str> {
        let user = update
            .message
            .as_deref()
            .and_then(|m| m.from.as_deref())
            .or_else(|| {
                update
                    .edited_message
                    .as_deref()
                    .and_then(|m| m.from.as_deref())
            })
            .or_else(|| {
                update
                    .business_message
                    .as_deref()
                    .and_then(|m| m.from.as_deref())
            })
            .or_else(|| {
                update
                    .edited_business_message
                    .as_deref()
                    .and_then(|m| m.from.as_deref())
            })
            .or_else(|| {
                update
                    .guest_message
                    .as_deref()
                    .and_then(|m| m.from.as_deref())
            })
            .or_else(|| update.business_connection.as_deref().map(|c| &c.user))
            .or_else(|| {
                update
                    .message_reaction
                    .as_deref()
                    .and_then(|r| r.user.as_deref())
            })
            .or_else(|| update.callback_query.as_deref().map(|q| &q.from))
            .or_else(|| update.inline_query.as_deref().map(|q| &q.from))
            .or_else(|| update.chosen_inline_result.as_deref().map(|r| &r.from))
            .or_else(|| update.widget_query.as_deref().map(|q| &q.from))
            .or_else(|| update.shared_widget_query.as_deref().map(|q| &q.from))
            .or_else(|| update.shipping_query.as_deref().map(|q| &q.from))
            .or_else(|| update.pre_checkout_query.as_deref().map(|q| &q.from))
            .or_else(|| update.purchased_paid_media.as_deref().map(|p| &p.from))
            .or_else(|| {
                update
                    .poll_answer
                    .as_deref()
                    .and_then(|a| a.user.as_deref())
            })
            .or_else(|| update.my_chat_member.as_deref().map(|m| &m.from))
            .or_else(|| update.chat_member.as_deref().map(|m| &m.from))
            .or_else(|| update.chat_join_request.as_deref().map(|r| &r.from))
            .or_else(|| update.managed_bot.as_deref().map(|m| &m.user))
            .or_else(|| update.subscription.as_deref().map(|s| &s.user))?;
        user.language_code.as_deref()
    }

    /// Resolve the active locale for a Telegram `update`:
    /// `session_override -> update user's language_code -> catalog.default_locale()`.
    #[must_use]
    pub fn resolve_telegram_locale(
        catalog: &Catalog,
        session_override: Option<&str>,
        update: &Update,
    ) -> String {
        catalog.resolve_locale(session_override, user_language_code(update))
    }

    /// Return a Telegram-compliant two-letter lowercase ISO 639-1 language code if `locale`
    /// represents one (rejecting regional or extended tags like `"en-US"` or `"zh-Hans"`).
    fn telegram_language_code(locale: &str) -> Option<String> {
        let normalized = normalize_locale_tag(locale);
        if normalized.len() == 2 && normalized.as_bytes().iter().all(u8::is_ascii_alphabetic) {
            Some(normalized)
        } else {
            None
        }
    }

    /// Build a single localized [`SetMyCommands`] payload for `locale`.
    ///
    /// Each `(command, fallback_description)` entry looks up `"{key_prefix}{command}"` in
    /// `catalog` for `locale`, keeping `fallback_description` if the key is absent.
    ///
    /// Telegram's `setMyCommands` endpoint only accepts an omitted `language_code` or a
    /// two-letter lowercase ISO 639-1 code (`"en"`, `"ru"`, etc.). If `attach_language_code`
    /// is a valid two-letter ISO 639-1 code it is lowercased and attached; regional or
    /// extended BCP-47 tags (such as `"en-US"`) are omitted so Telegram does not reject the
    /// request with HTTP 400.
    #[must_use]
    pub fn build_set_my_commands_for_locale(
        catalog: &Catalog,
        locale: &str,
        commands: &[(&str, &str)],
        key_prefix: &str,
        scope: Option<BotCommandScope>,
        attach_language_code: Option<&str>,
    ) -> SetMyCommands {
        let translated = commands
            .iter()
            .map(|&(cmd, default_desc)| {
                let key = format!("{key_prefix}{cmd}");
                let desc = catalog
                    .lookup(locale, &key)
                    .map_or_else(|| default_desc.to_owned(), str::to_owned);
                BotCommand::new(cmd, desc)
            })
            .collect();
        let mut req = SetMyCommands::new(translated);
        if let Some(sc) = scope {
            req = req.scope(sc);
        }
        if let Some(lang) = attach_language_code.and_then(telegram_language_code) {
            req = req.language_code(lang);
        }
        req
    }

    /// Build the complete startup set of [`SetMyCommands`] requests for `catalog`.
    ///
    /// Emits the default-locale request first (with `language_code` omitted), followed by one
    /// language-scoped request per registered locale whose tag is a valid two-letter
    /// lowercase ISO 639-1 language code (`"en"`, `"ru"`, etc.).
    ///
    /// Telegram's `setMyCommands` API rejects regional or extended BCP-47 tags (such as
    /// `"en-US"` or `"zh-Hans"`) with HTTP 400, so non-ISO-639-1 locales in `catalog` are
    /// skipped when generating language-scoped requests.
    #[must_use]
    pub fn build_set_my_commands(
        catalog: &Catalog,
        commands: &[(&str, &str)],
        key_prefix: &str,
        scope: Option<&BotCommandScope>,
    ) -> Vec<SetMyCommands> {
        let mut requests = Vec::with_capacity(catalog.locales().len() + 1);
        requests.push(build_set_my_commands_for_locale(
            catalog,
            catalog.default_locale(),
            commands,
            key_prefix,
            scope.cloned(),
            None,
        ));
        for locale in catalog.locales() {
            let Some(lang_code) = telegram_language_code(locale) else {
                continue;
            };
            requests.push(build_set_my_commands_for_locale(
                catalog,
                locale,
                commands,
                key_prefix,
                scope.cloned(),
                Some(&lang_code),
            ));
        }
        requests
    }
}
