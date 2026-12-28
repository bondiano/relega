//! Opt-in Project Fluent (`.ftl`) backend with full CLDR plural rules (`feature = "fluent"`).
//!
//! Uses `fluent_bundle::concurrent::FluentBundle` (`Send + Sync`) with Unicode bidi
//! isolation marks disabled (`set_use_isolating(false)`) so rendered Telegram text stays clean.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource, FluentValue};
use relega_core::translate::Translator;
use unic_langid::LanguageIdentifier;

use crate::{I18nError, normalize_locale_tag};

struct FluentCatalogInner {
    default_locale: String,
    bundles: BTreeMap<String, FluentBundle<FluentResource>>,
    fallbacks: BTreeMap<String, Vec<String>>,
}

/// Builder for an immutable, cheaply cloneable [`FluentCatalog`].
pub struct FluentCatalogBuilder {
    default_locale: String,
    bundles: BTreeMap<String, FluentBundle<FluentResource>>,
    fallbacks: BTreeMap<String, Vec<String>>,
}

impl fmt::Debug for FluentCatalogBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FluentCatalogBuilder")
            .field("default_locale", &self.default_locale)
            .field("locales", &self.bundles.keys().collect::<Vec<_>>())
            .field("fallbacks", &self.fallbacks)
            .finish()
    }
}

impl FluentCatalogBuilder {
    /// Start a builder with `default_locale` (for example `"en"`).
    #[must_use]
    pub fn new(default_locale: impl Into<String>) -> Self {
        Self {
            default_locale: normalize_locale_tag(&default_locale.into()),
            bundles: BTreeMap::new(),
            fallbacks: BTreeMap::new(),
        }
    }

    /// Configure explicit fallback locales checked after `locale` and before `default_locale`.
    #[must_use]
    pub fn with_fallback(
        mut self,
        locale: impl Into<String>,
        chain: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        let key = normalize_locale_tag(&locale.into());
        let list: Vec<String> = chain
            .into_iter()
            .map(|tag| normalize_locale_tag(&tag.into()))
            .filter(|tag| !tag.is_empty())
            .collect();
        self.fallbacks.insert(key, list);
        self
    }

    /// Parse and attach a Fluent (`.ftl`) document to `locale`.
    ///
    /// # Errors
    /// Returns [`I18nError::Parse`] if `locale` is not a valid Unicode language identifier
    /// or if the `.ftl` resource has syntax or duplicate-message errors.
    pub fn add_ftl(
        mut self,
        locale: impl AsRef<str>,
        source: impl Into<String>,
    ) -> Result<Self, I18nError> {
        self.add_ftl_inner(locale.as_ref(), source.into(), None)?;
        Ok(self)
    }

    /// Load every `*.ftl` file in `dir`, deriving each file's locale from its file stem
    /// (for example `en.ftl` -> `"en"`, `ru.ftl` -> `"ru"`).
    ///
    /// # Errors
    /// Returns [`I18nError::File`], [`I18nError::Parse`], or [`I18nError::LocaleCollision`].
    pub fn load_dir(mut self, dir: impl AsRef<Path>) -> Result<Self, I18nError> {
        let dir = dir.as_ref();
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
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("ftl") {
                paths.push(path);
            }
        }
        paths.sort();

        let mut seen_locales: BTreeMap<String, PathBuf> = BTreeMap::new();
        for path in paths {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            let locale = normalize_locale_tag(stem);
            if let Some(existing_path) = seen_locales.insert(locale.clone(), path.clone()) {
                return Err(I18nError::LocaleCollision {
                    locale,
                    path,
                    existing_path,
                });
            }
            let content = fs::read_to_string(&path).map_err(|source| I18nError::File {
                path: path.clone(),
                source,
            })?;
            self.add_ftl_inner(&locale, content, Some(&path))?;
        }
        Ok(self)
    }

    fn add_ftl_inner(
        &mut self,
        locale: &str,
        source: String,
        path: Option<&Path>,
    ) -> Result<(), I18nError> {
        let normalized = normalize_locale_tag(locale);
        let lang_id: LanguageIdentifier = normalized.parse().map_err(|err| I18nError::Parse {
            path: path.map(Path::to_path_buf),
            message: format!("invalid locale identifier `{locale}`: {err}"),
        })?;
        let resource = FluentResource::try_new(source).map_err(|(_, errs)| I18nError::Parse {
            path: path.map(Path::to_path_buf),
            message: errs
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; "),
        })?;

        let bundle = self.bundles.entry(normalized).or_insert_with(|| {
            let mut b = FluentBundle::new_concurrent(vec![lang_id]);
            b.set_use_isolating(false);
            b
        });
        bundle
            .add_resource(resource)
            .map_err(|errs| I18nError::Parse {
                path: path.map(Path::to_path_buf),
                message: errs
                    .iter()
                    .map(|e| format!("{e:?}"))
                    .collect::<Vec<_>>()
                    .join("; "),
            })?;
        Ok(())
    }

    /// Freeze this builder into an immutable, cheaply cloneable [`FluentCatalog`].
    #[must_use]
    pub fn build(self) -> FluentCatalog {
        FluentCatalog {
            inner: Arc::new(FluentCatalogInner {
                default_locale: self.default_locale,
                bundles: self.bundles,
                fallbacks: self.fallbacks,
            }),
        }
    }
}

/// Thread-safe Project Fluent (`.ftl`) localization catalog with full CLDR pluralization
/// and BCP-47 fallback chains.
///
/// Implements [`Translator`], so it works directly with `t!`, `t_plural!`, `relega-flow`
/// dialogs, and `enter_scope_translator`.
#[derive(Clone)]
pub struct FluentCatalog {
    inner: Arc<FluentCatalogInner>,
}

impl fmt::Debug for FluentCatalog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FluentCatalog")
            .field("default_locale", &self.inner.default_locale)
            .field("locales", &self.locales())
            .finish()
    }
}

impl FluentCatalog {
    /// Start building a [`FluentCatalog`] with `default_locale` (for example `"en"`).
    #[must_use]
    pub fn builder(default_locale: impl Into<String>) -> FluentCatalogBuilder {
        FluentCatalogBuilder::new(default_locale)
    }

    /// Configured default fallback locale tag.
    #[must_use]
    pub fn default_locale(&self) -> &str {
        &self.inner.default_locale
    }

    /// Registered normalized locale tags in deterministic sorted order.
    #[must_use]
    pub fn locales(&self) -> Vec<String> {
        self.inner.bundles.keys().cloned().collect()
    }

    /// Compute the deterministic BCP-47 fallback chain for `locale`.
    #[must_use]
    pub fn fallback_chain(&self, locale: &str) -> Vec<String> {
        let mut chain = Vec::new();
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();
        let initial = normalize_locale_tag(locale);
        if !initial.is_empty() {
            queue.push_back(initial);
        }
        while let Some(tag) = queue.pop_front() {
            if !visited.insert(tag.clone()) {
                continue;
            }
            chain.push(tag.clone());
            if let Some(pos) = tag.rfind('-') {
                queue.push_back(tag[..pos].to_owned());
            }
            if let Some(extras) = self.inner.fallbacks.get(&tag) {
                for extra in extras {
                    queue.push_back(extra.clone());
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

    /// Returns `true` if `key` exists in `locale` or any fallback in its chain.
    #[must_use]
    pub fn has_message(&self, locale: &str, key: &str) -> bool {
        self.fallback_chain(locale).iter().any(|candidate| {
            self.inner
                .bundles
                .get(candidate)
                .is_some_and(|bundle| bundle.has_message(key))
        })
    }

    fn format_with_fluent_args(
        &self,
        locale: &str,
        key: &str,
        fluent_args: Option<&FluentArgs<'_>>,
    ) -> String {
        for candidate in self.fallback_chain(locale) {
            let Some(bundle) = self.inner.bundles.get(&candidate) else {
                continue;
            };
            let Some(msg) = bundle.get_message(key) else {
                continue;
            };
            let Some(pattern) = msg.value() else {
                continue;
            };
            let mut errors = Vec::new();
            let formatted = bundle.format_pattern(pattern, fluent_args, &mut errors);
            return formatted.into_owned();
        }
        key.to_owned()
    }
}

impl Translator for FluentCatalog {
    fn lookup(&self, _locale: &str, _key: &str) -> Option<&str> {
        None
    }

    fn translate(&self, locale: &str, key: &str, args: &[(&str, &str)]) -> String {
        if args.is_empty() {
            return self.format_with_fluent_args(locale, key, None);
        }
        let mut fargs = FluentArgs::new();
        for &(name, val) in args {
            fargs.set(name, FluentValue::from(val));
        }
        self.format_with_fluent_args(locale, key, Some(&fargs))
    }

    fn translate_count(
        &self,
        locale: &str,
        key: &str,
        count: i64,
        args: &[(&str, &str)],
    ) -> String {
        let mut fargs = FluentArgs::new();
        fargs.set("count", FluentValue::from(count));
        for &(name, val) in args {
            fargs.set(name, FluentValue::from(val));
        }
        self.format_with_fluent_args(locale, key, Some(&fargs))
    }
}
