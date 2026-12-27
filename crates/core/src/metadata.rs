//! Static assembly-time plugin metadata: `allowed_updates` inference and command catalogs (`P4`).
//!
//! Metadata is collected once while assembling plugins or starting an intake driver.
//! Regular static dispatch never traverses this metadata on incoming updates.

#[cfg(feature = "telegram")]
use alloc::borrow::ToOwned;
#[cfg(feature = "telegram")]
use alloc::collections::{BTreeMap, BTreeSet};
#[cfg(feature = "telegram")]
use alloc::string::String;
#[cfg(feature = "telegram")]
use alloc::vec::Vec;

#[cfg(feature = "telegram")]
use relega_types::model::{BotCommand, BotCommandScope};
#[cfg(feature = "telegram")]
use relega_types::update_info::UpdateKind;
#[cfg(feature = "telegram")]
use thiserror::Error;

/// Telegram's maximum number of commands accepted in one `setMyCommands` request.
#[cfg(feature = "telegram")]
pub const MAX_BOT_COMMANDS: usize = 100;

/// Telegram's maximum character length for one `BotCommand.description`.
#[cfg(feature = "telegram")]
pub const MAX_COMMAND_DESCRIPTION_CHARS: usize = 256;

/// Returns `true` for Telegram update kinds that are **excluded** when `allowed_updates: []`
/// is sent and must be explicitly requested to be delivered (`chat_member`, `message_reaction`,
/// `message_reaction_count`).
#[cfg(feature = "telegram")]
#[must_use]
pub const fn is_telegram_opt_in_update(kind: UpdateKind) -> bool {
    matches!(
        kind,
        UpdateKind::ChatMember | UpdateKind::MessageReaction | UpdateKind::MessageReactionCount
    )
}

/// Static summary of which Telegram update kinds a plugin branch may inspect (`AC-P4.3`).
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateInterest {
    /// Empty branch contributing no subscription requirement.
    #[default]
    Empty,
    /// Statically known set of Telegram update kinds.
    Kinds(BTreeSet<UpdateKind>),
    /// Opaque custom, fallback, filtered, or unknown matcher disabling automatic narrowing.
    Opaque,
}

#[cfg(feature = "telegram")]
impl UpdateInterest {
    /// Interest in a single statically known [`UpdateKind`].
    #[must_use]
    pub fn single(kind: UpdateKind) -> Self {
        let mut set = BTreeSet::new();
        set.insert(kind);
        Self::Kinds(set)
    }

    /// Interest in a statically known set of [`UpdateKind`]s.
    #[must_use]
    pub fn kinds(kinds: impl IntoIterator<Item = UpdateKind>) -> Self {
        let set: BTreeSet<UpdateKind> = kinds.into_iter().collect();
        if set.is_empty() {
            Self::Empty
        } else {
            Self::Kinds(set)
        }
    }

    /// Combine two sibling branches (`AC-P4.3`).
    ///
    /// Empty branches have no effect. Once either side is [`Self::Opaque`], the
    /// result stays [`Self::Opaque`] and extra kinds cannot re-enable narrowing.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::Empty, x) | (x, Self::Empty) => x,
            (Self::Opaque, _) | (_, Self::Opaque) => Self::Opaque,
            (Self::Kinds(mut left), Self::Kinds(right)) => {
                left.extend(right);
                Self::Kinds(left)
            }
        }
    }

    /// Append explicit extra update kinds without re-enabling narrowing if already [`Self::Opaque`].
    #[must_use]
    pub fn with_extra(self, extra: impl IntoIterator<Item = UpdateKind>) -> Self {
        match self {
            Self::Opaque => Self::Opaque,
            other => other.union(Self::kinds(extra)),
        }
    }

    /// Returns the sorted narrowed `allowed_updates` list, or `None` when narrowing is disabled.
    #[must_use]
    pub fn narrowed(&self) -> Option<Vec<UpdateKind>> {
        match self {
            Self::Empty => Some(Vec::new()),
            Self::Kinds(set) => Some(set.iter().copied().collect()),
            Self::Opaque => None,
        }
    }

    /// Whether automatic narrowing was disabled by an opaque/fallback/filtered/unknown branch.
    #[must_use]
    pub const fn is_opaque(&self) -> bool {
        matches!(self, Self::Opaque)
    }
}

/// Validation errors for bot command names and descriptions (`AC-P4.1`).
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommandMetaError {
    /// Command name is empty or exceeds Telegram's 32-character limit.
    #[error("bot command name `{name}` must be 1..=32 lowercase ASCII letters, digits, or `_`")]
    InvalidName {
        /// Raw or normalized command name.
        name: String,
    },
    /// Command description is empty or exceeds Telegram's 256-character limit.
    #[error("bot command `/{name}` description must be 1..=256 characters")]
    InvalidDescription {
        /// Normalized command name.
        name: String,
    },
    /// Scope evaluated to more commands than Telegram's 100-command `setMyCommands` limit.
    #[error("bot command menu has {count} commands, exceeding Telegram limit of {max}")]
    TooManyCommands {
        /// Evaluated command count.
        count: usize,
        /// Telegram Bot API maximum (`100`).
        max: usize,
    },
}

/// Normalize a raw command name (trim whitespace, strip leading `/`, ASCII-lowercase)
/// and validate Telegram's `1..=32` `[a-z0-9_]` contract (`AC-P4.1`).
#[cfg(feature = "telegram")]
pub fn normalize_command_name(raw: &str) -> Result<String, CommandMetaError> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix('/').unwrap_or(trimmed);
    let normalized = stripped.to_ascii_lowercase();
    let valid = !normalized.is_empty()
        && normalized.len() <= 32
        && normalized
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if !valid {
        return Err(CommandMetaError::InvalidName {
            name: raw.to_owned(),
        });
    }
    Ok(normalized)
}

/// A single described bot command collected from a router or plugin (`AC-P4.1`).
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    /// Normalized lowercase command name without leading `/`.
    pub command: String,
    /// Fallback description used when no localized override applies.
    pub description: String,
}

#[cfg(feature = "telegram")]
impl CommandSpec {
    /// Validate and construct a normalized [`CommandSpec`].
    pub fn try_new(
        command: impl AsRef<str>,
        description: impl AsRef<str>,
    ) -> Result<Self, CommandMetaError> {
        let name = normalize_command_name(command.as_ref())?;
        let desc = description.as_ref().trim();
        let len = desc.chars().count();
        if desc.is_empty() || len > 256 {
            return Err(CommandMetaError::InvalidDescription { name });
        }
        Ok(Self {
            command: name,
            description: desc.to_owned(),
        })
    }

    /// Build a spec from already-trimmed static metadata (normalizes name losslessly).
    #[must_use]
    pub fn from_raw(command: &str, description: &str) -> Self {
        let trimmed = command.trim();
        let stripped = trimmed.strip_prefix('/').unwrap_or(trimmed);
        Self {
            command: stripped.to_ascii_lowercase(),
            description: description.trim().to_owned(),
        }
    }
}

/// Assembly-time metadata aggregated across plugins and routers (`P4`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginMeta {
    #[cfg(feature = "telegram")]
    /// Combined update-kind interest of this subtree.
    pub update_interest: UpdateInterest,
    #[cfg(feature = "telegram")]
    /// Opt-in Telegram update kinds (`chat_member`, `message_reaction`, `message_reaction_count`)
    /// requested anywhere in this subtree, preserved even when `update_interest` is `Opaque`.
    pub opt_in_updates: BTreeSet<UpdateKind>,
    #[cfg(feature = "telegram")]
    /// Described commands in declaration order (before deduplication and sorting).
    pub commands: Vec<CommandSpec>,
}

impl PluginMeta {
    /// Metadata for an empty branch (no update requirements, no commands).
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            #[cfg(feature = "telegram")]
            update_interest: UpdateInterest::Empty,
            #[cfg(feature = "telegram")]
            opt_in_updates: BTreeSet::new(),
            #[cfg(feature = "telegram")]
            commands: Vec::new(),
        }
    }

    /// Metadata for an opaque plugin or custom matcher that disables automatic narrowing.
    #[must_use]
    pub const fn opaque() -> Self {
        Self {
            #[cfg(feature = "telegram")]
            update_interest: UpdateInterest::Opaque,
            #[cfg(feature = "telegram")]
            opt_in_updates: BTreeSet::new(),
            #[cfg(feature = "telegram")]
            commands: Vec::new(),
        }
    }

    /// Metadata for a single statically known Telegram [`UpdateKind`].
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn for_kind(kind: UpdateKind) -> Self {
        let mut opt_in_updates = BTreeSet::new();
        if is_telegram_opt_in_update(kind) {
            opt_in_updates.insert(kind);
        }
        Self {
            update_interest: UpdateInterest::single(kind),
            opt_in_updates,
            commands: Vec::new(),
        }
    }

    /// Metadata for a statically known set of Telegram [`UpdateKind`]s.
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn for_kinds(kinds: impl IntoIterator<Item = UpdateKind>) -> Self {
        let all: BTreeSet<UpdateKind> = kinds.into_iter().collect();
        let opt_in_updates = all
            .iter()
            .copied()
            .filter(|&k| is_telegram_opt_in_update(k))
            .collect();
        let update_interest = if all.is_empty() {
            UpdateInterest::Empty
        } else {
            UpdateInterest::Kinds(all)
        };
        Self {
            update_interest,
            opt_in_updates,
            commands: Vec::new(),
        }
    }

    /// Attach a described command to this metadata record.
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn with_command(mut self, spec: CommandSpec) -> Self {
        self.commands.push(spec);
        self
    }

    /// Union two sibling metadata summaries while preserving first-description order.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        #[cfg(feature = "telegram")]
        {
            let mut commands = self.commands;
            commands.extend(other.commands);
            let mut opt_in_updates = self.opt_in_updates;
            opt_in_updates.extend(other.opt_in_updates);
            Self {
                update_interest: self.update_interest.union(other.update_interest),
                opt_in_updates,
                commands,
            }
        }
        #[cfg(not(feature = "telegram"))]
        {
            let _ = other;
            self
        }
    }

    /// Return normalized, deduplicated (first description wins), alphabetically sorted commands.
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn normalized_commands(&self) -> Vec<CommandSpec> {
        let mut by_name: BTreeMap<String, String> = BTreeMap::new();
        for spec in &self.commands {
            let Ok(name) = normalize_command_name(&spec.command) else {
                continue;
            };
            let desc = spec.description.trim();
            if desc.is_empty() || desc.chars().count() > 256 {
                continue;
            }
            by_name.entry(name).or_insert_with(|| desc.to_owned());
        }
        by_name
            .into_iter()
            .map(|(command, description)| CommandSpec {
                command,
                description,
            })
            .collect()
    }

    /// Return the normalized command catalog ready for startup publishing (`AC-P4.1`).
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn command_catalog(&self) -> CommandCatalog {
        CommandCatalog {
            commands: self.normalized_commands(),
        }
    }
}

/// Deduplicated, normalized, alphabetically sorted command catalog (`AC-P4.1`).
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandCatalog {
    commands: Vec<CommandSpec>,
}

#[cfg(feature = "telegram")]
impl CommandCatalog {
    /// Build a normalized, deduplicated (first-description precedence), sorted catalog.
    #[must_use]
    pub fn from_specs(specs: impl IntoIterator<Item = CommandSpec>) -> Self {
        let meta = PluginMeta {
            update_interest: UpdateInterest::Empty,
            opt_in_updates: BTreeSet::new(),
            commands: specs.into_iter().collect(),
        };
        meta.command_catalog()
    }

    /// Borrow normalized commands in deterministic alphabetical order.
    #[must_use]
    pub fn commands(&self) -> &[CommandSpec] {
        &self.commands
    }

    /// Returns `true` when no described commands were collected.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Number of distinct described commands.
    #[must_use]
    pub fn len(&self) -> usize {
        self.commands.len()
    }
}

/// Optional localization adapter for command menu publishing (`AC-P4.2`, `E3`).
///
/// Implemented by `relega-i18n` so `relega-tokio` can localize `setMyCommands` without
/// depending directly on `relega-i18n`.
#[cfg(feature = "telegram")]
pub trait CommandLocalizer: Send + Sync {
    /// Translate the description for normalized `command` in `locale`.
    ///
    /// Return `None` when no translation exists; the planner falls back to configured
    /// fallback locales or the command's registered default description, and never
    /// fabricates commands missing from the [`CommandCatalog`].
    fn translate(&self, locale: &str, command: &str) -> Option<String>;
}

/// One Telegram Bot API command-menu scope entry for startup publication (`AC-P4.2`).
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandScopeConfig {
    /// Target Bot API scope (`None` = Telegram default scope).
    pub scope: Option<BotCommandScope>,
    /// Optional allowlist of normalized command names for this scope.
    pub include: Option<BTreeSet<String>>,
    /// Normalized command names excluded from this scope.
    pub exclude: BTreeSet<String>,
    invalid_names: Vec<String>,
}

#[cfg(feature = "telegram")]
impl Default for CommandScopeConfig {
    fn default() -> Self {
        Self::default_scope()
    }
}

#[cfg(feature = "telegram")]
impl CommandScopeConfig {
    /// Telegram's default (unscoped) command menu.
    #[must_use]
    pub const fn default_scope() -> Self {
        Self {
            scope: None,
            include: None,
            exclude: BTreeSet::new(),
            invalid_names: Vec::new(),
        }
    }

    /// Target an explicit [`BotCommandScope`].
    #[must_use]
    pub const fn for_scope(scope: BotCommandScope) -> Self {
        Self {
            scope: Some(scope),
            include: None,
            exclude: BTreeSet::new(),
            invalid_names: Vec::new(),
        }
    }

    /// Restrict this scope to an explicit set of command names (validated on [`CommandSyncConfig::try_plan`]).
    #[must_use]
    pub fn only<'a>(mut self, commands: impl IntoIterator<Item = &'a str>) -> Self {
        let mut allowed = BTreeSet::new();
        for raw in commands {
            match normalize_command_name(raw) {
                Ok(name) => {
                    allowed.insert(name);
                }
                Err(_) => self.invalid_names.push(raw.to_owned()),
            }
        }
        self.include = Some(allowed);
        self
    }

    /// Fallible variant of [`Self::only`] that rejects invalid command names immediately.
    pub fn try_only<'a>(
        mut self,
        commands: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, CommandMetaError> {
        let mut allowed = BTreeSet::new();
        for raw in commands {
            allowed.insert(normalize_command_name(raw)?);
        }
        self.include = Some(allowed);
        Ok(self)
    }

    /// Exclude command names from this scope (validated on [`CommandSyncConfig::try_plan`]).
    #[must_use]
    pub fn exclude<'a>(mut self, commands: impl IntoIterator<Item = &'a str>) -> Self {
        for raw in commands {
            match normalize_command_name(raw) {
                Ok(name) => {
                    self.exclude.insert(name);
                }
                Err(_) => self.invalid_names.push(raw.to_owned()),
            }
        }
        self
    }

    /// Fallible variant of [`Self::exclude`] that rejects invalid command names immediately.
    pub fn try_exclude<'a>(
        mut self,
        commands: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, CommandMetaError> {
        for raw in commands {
            self.exclude.insert(normalize_command_name(raw)?);
        }
        Ok(self)
    }

    fn allows(&self, normalized_command: &str) -> bool {
        if self.exclude.contains(normalized_command) {
            return false;
        }
        self.include
            .as_ref()
            .is_none_or(|allowed| allowed.contains(normalized_command))
    }
}

/// Concrete startup publication operation produced by [`CommandSyncConfig::plan`] (`AC-P4.1`, `AC-P4.2`).
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandSyncOp {
    /// Call `setMyCommands` with non-empty localized commands.
    Set {
        /// Ordered Telegram `BotCommand` list.
        commands: Vec<BotCommand>,
        /// Target scope (`None` = default).
        scope: Option<BotCommandScope>,
        /// Two-letter ISO 639-1 language code (`None` = default language).
        language_code: Option<String>,
    },
    /// Call `deleteMyCommands` only when [`CommandSyncConfig::clear_empty`] was explicitly opted into.
    Delete {
        /// Target scope (`None` = default).
        scope: Option<BotCommandScope>,
        /// Two-letter ISO 639-1 language code (`None` = default language).
        language_code: Option<String>,
    },
}

/// Opt-in configuration for startup command menu synchronization (`AC-P4.1`, `AC-P4.2`).
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSyncConfig {
    /// Scopes to publish (defaults to a single Telegram default scope).
    pub scopes: Vec<CommandScopeConfig>,
    /// Locales to publish (`None` = default language, `Some("en")` = ISO 639-1 language code).
    pub locales: Vec<Option<String>>,
    /// Fallback locale tag consulted when the target locale lacks a translation.
    pub fallback_locale: Option<String>,
    /// Explicit opt-in to clear an existing menu when the filtered command list is empty.
    pub clear_empty: bool,
    /// Extra manually registered commands merged after plugin-collected commands.
    pub extra_commands: Vec<CommandSpec>,
}

#[cfg(feature = "telegram")]
impl Default for CommandSyncConfig {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "telegram")]
impl CommandSyncConfig {
    /// Default opt-in sync: single default scope, default language, never clears empty menus.
    #[must_use]
    pub fn new() -> Self {
        Self {
            scopes: alloc::vec![CommandScopeConfig::default_scope()],
            locales: alloc::vec![None],
            fallback_locale: None,
            clear_empty: false,
            extra_commands: Vec::new(),
        }
    }

    /// Replace the target scopes list.
    #[must_use]
    pub fn scopes(mut self, scopes: impl IntoIterator<Item = CommandScopeConfig>) -> Self {
        self.scopes = scopes.into_iter().collect();
        self
    }

    /// Publish for specific ISO 639-1 language codes (e.g. `[None, Some("en"), Some("ru")]`).
    #[must_use]
    pub fn locales(mut self, locales: impl IntoIterator<Item = Option<String>>) -> Self {
        self.locales = locales.into_iter().collect();
        self
    }

    /// Configure a fallback locale consulted if the target locale has no translation.
    #[must_use]
    pub fn fallback_locale(mut self, locale: impl Into<String>) -> Self {
        self.fallback_locale = Some(locale.into());
        self
    }

    /// Explicitly delete an existing menu when a `(scope, locale)` pair evaluates to zero commands.
    #[must_use]
    pub const fn clear_empty(mut self, clear: bool) -> Self {
        self.clear_empty = clear;
        self
    }

    /// Append additional described commands (collected plugin descriptions still take precedence).
    #[must_use]
    pub fn extra_commands(mut self, specs: impl IntoIterator<Item = CommandSpec>) -> Self {
        self.extra_commands.extend(specs);
        self
    }

    /// Validate and compute the deterministic sequence of `setMyCommands` / `deleteMyCommands` calls.
    ///
    /// Rejects invalid command names in scope filters, translated descriptions outside
    /// Telegram's `1..=256` character range, and menus exceeding Telegram's 100-command cap.
    pub fn try_plan(
        &self,
        catalog: &CommandCatalog,
        localizer: Option<&dyn CommandLocalizer>,
    ) -> Result<Vec<CommandSyncOp>, CommandMetaError> {
        let mut combined_specs = catalog.commands().to_vec();
        combined_specs.extend(self.extra_commands.iter().cloned());
        let effective = CommandCatalog::from_specs(combined_specs);

        let scopes = if self.scopes.is_empty() {
            alloc::vec![CommandScopeConfig::default_scope()]
        } else {
            self.scopes.clone()
        };
        let locales = if self.locales.is_empty() {
            alloc::vec![None]
        } else {
            self.locales.clone()
        };

        let mut ops = Vec::new();
        for scope_cfg in &scopes {
            if let Some(invalid) = scope_cfg.invalid_names.first() {
                return Err(CommandMetaError::InvalidName {
                    name: invalid.clone(),
                });
            }
            for locale in &locales {
                let mut commands = Vec::new();
                for spec in effective.commands() {
                    if !scope_cfg.allows(&spec.command) {
                        continue;
                    }
                    let description = resolve_description_checked(
                        spec,
                        locale.as_deref(),
                        self.fallback_locale.as_deref(),
                        localizer,
                    )?;
                    commands.push(BotCommand::new(spec.command.clone(), description));
                }

                if commands.len() > MAX_BOT_COMMANDS {
                    return Err(CommandMetaError::TooManyCommands {
                        count: commands.len(),
                        max: MAX_BOT_COMMANDS,
                    });
                }

                if commands.is_empty() {
                    if self.clear_empty {
                        ops.push(CommandSyncOp::Delete {
                            scope: scope_cfg.scope.clone(),
                            language_code: locale.clone(),
                        });
                    }
                } else {
                    ops.push(CommandSyncOp::Set {
                        commands,
                        scope: scope_cfg.scope.clone(),
                        language_code: locale.clone(),
                    });
                }
            }
        }
        Ok(ops)
    }

    /// Compute the deterministic sequence of `setMyCommands` / `deleteMyCommands` calls.
    ///
    /// Prefer [`Self::try_plan`] when validating user-configured scopes or translations.
    #[must_use]
    pub fn plan(
        &self,
        catalog: &CommandCatalog,
        localizer: Option<&dyn CommandLocalizer>,
    ) -> Vec<CommandSyncOp> {
        let mut combined_specs = catalog.commands().to_vec();
        combined_specs.extend(self.extra_commands.iter().cloned());
        let effective = CommandCatalog::from_specs(combined_specs);

        let scopes = if self.scopes.is_empty() {
            alloc::vec![CommandScopeConfig::default_scope()]
        } else {
            self.scopes.clone()
        };
        let locales = if self.locales.is_empty() {
            alloc::vec![None]
        } else {
            self.locales.clone()
        };

        let mut ops = Vec::new();
        for scope_cfg in &scopes {
            for locale in &locales {
                let mut commands = Vec::new();
                for spec in effective.commands() {
                    if !scope_cfg.allows(&spec.command) {
                        continue;
                    }
                    let description = resolve_description(
                        spec,
                        locale.as_deref(),
                        self.fallback_locale.as_deref(),
                        localizer,
                    );
                    if commands.len() < MAX_BOT_COMMANDS {
                        commands.push(BotCommand::new(spec.command.clone(), description));
                    }
                }

                if commands.is_empty() {
                    if self.clear_empty && scope_cfg.invalid_names.is_empty() {
                        ops.push(CommandSyncOp::Delete {
                            scope: scope_cfg.scope.clone(),
                            language_code: locale.clone(),
                        });
                    }
                } else {
                    ops.push(CommandSyncOp::Set {
                        commands,
                        scope: scope_cfg.scope.clone(),
                        language_code: locale.clone(),
                    });
                }
            }
        }
        ops
    }
}

#[cfg(feature = "telegram")]
fn resolve_description_checked(
    spec: &CommandSpec,
    locale: Option<&str>,
    fallback_locale: Option<&str>,
    localizer: Option<&dyn CommandLocalizer>,
) -> Result<String, CommandMetaError> {
    if let Some(loc) = localizer {
        for tag in [locale, fallback_locale].into_iter().flatten() {
            if let Some(raw) = loc.translate(tag, &spec.command) {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    if trimmed.chars().count() > MAX_COMMAND_DESCRIPTION_CHARS {
                        return Err(CommandMetaError::InvalidDescription {
                            name: spec.command.clone(),
                        });
                    }
                    return Ok(trimmed.to_owned());
                }
            }
        }
    }
    let trimmed = spec.description.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_COMMAND_DESCRIPTION_CHARS {
        return Err(CommandMetaError::InvalidDescription {
            name: spec.command.clone(),
        });
    }
    Ok(trimmed.to_owned())
}

#[cfg(feature = "telegram")]
fn resolve_description(
    spec: &CommandSpec,
    locale: Option<&str>,
    fallback_locale: Option<&str>,
    localizer: Option<&dyn CommandLocalizer>,
) -> String {
    if let Some(loc) = localizer {
        for tag in [locale, fallback_locale].into_iter().flatten() {
            if let Some(raw) = loc.translate(tag, &spec.command) {
                let trimmed = raw.trim();
                if !trimmed.is_empty() && trimmed.chars().count() <= MAX_COMMAND_DESCRIPTION_CHARS {
                    return trimmed.to_owned();
                }
            }
        }
    }
    spec.description.trim().to_owned()
}
