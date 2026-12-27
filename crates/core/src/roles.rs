//! Chat member roles and sans-I/O TTL caching for `getChatMember` checks (`P3`: `AC-P3.4`).

use alloc::collections::BTreeMap;
use core::time::Duration;

use relega_types::ChatId;
use relega_types::model::{ChatMember, Update};

use crate::bot::Context;
use crate::router::FromContext;
use crate::update::{Initiator, UpdateView};

/// `(chat_id, user_id)` pair extracted from a Telegram [`Update`] for role checks (`AC-P3.4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RoleTarget {
    /// Target chat ID.
    pub chat_id: i64,
    /// Initiating user ID.
    pub user_id: i64,
}

impl RoleTarget {
    /// Extract a `(chat_id, user_id)` pair from a Telegram [`Update`], if both exist.
    #[must_use]
    pub fn from_update(update: &Update) -> Option<Self> {
        let view = UpdateView::parse(update).ok()?;
        let ChatId::Id(chat_id) = view.chat_target()?.chat_id else {
            return None;
        };
        let user_id = view.initiator().and_then(Initiator::user_id)?;
        Some(Self { chat_id, user_id })
    }
}

impl<S, D> FromContext<S, D, Update> for Option<RoleTarget> {
    fn from_context(_: &Context<'_, S, D, Update>, message: &Update) -> Self {
        RoleTarget::from_update(message)
    }
}

/// Normalized Telegram chat membership role (`AC-P3.4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    /// Chat creator/owner (`ChatMemberOwner`). Implies [`Self::Admin`] and [`Self::Member`].
    Owner,
    /// Chat administrator (`ChatMemberAdministrator`). Implies [`Self::Member`], never [`Self::Owner`].
    Admin,
    /// Regular member (`ChatMemberMember`).
    Member,
    /// Restricted member (`ChatMemberRestricted`).
    Restricted,
    /// User left the chat (`ChatMemberLeft`).
    Left,
    /// User is banned from the chat (`ChatMemberBanned`).
    Banned,
}

impl Role {
    /// Convert a Bot API [`ChatMember`] union into a normalized [`Role`].
    #[must_use]
    pub const fn from_chat_member(member: &ChatMember) -> Self {
        match member {
            ChatMember::Owner(_) => Self::Owner,
            ChatMember::Administrator(_) => Self::Admin,
            ChatMember::Member(_) => Self::Member,
            ChatMember::Restricted(_) => Self::Restricted,
            ChatMember::Left(_) => Self::Left,
            ChatMember::Banned(_) | _ => Self::Banned,
        }
    }

    /// Returns `true` when `self` satisfies `required` (`AC-P3.4`).
    ///
    /// `Owner` satisfies `Owner`, `Admin`, and `Member`; `Admin` satisfies `Admin` and
    /// `Member` (never `Owner`); other roles match only themselves.
    #[must_use]
    pub const fn satisfies(self, required: Self) -> bool {
        match (self, required) {
            (Self::Owner, Self::Owner | Self::Admin | Self::Member)
            | (Self::Admin, Self::Admin | Self::Member) => true,
            (actual, needed) => actual as u8 == needed as u8,
        }
    }

    /// Whether this role is an owner or administrator.
    #[must_use]
    pub const fn is_admin(self) -> bool {
        self.satisfies(Self::Admin)
    }

    /// Whether this role is the chat owner/creator.
    #[must_use]
    pub const fn is_owner(self) -> bool {
        matches!(self, Self::Owner)
    }
}

/// Freshness policy for a role lookup (`AC-P3.4`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoleFreshness {
    /// Allow returning a non-expired cached role when cache TTL > 0.
    #[default]
    Cached,
    /// Bypass the cache and perform a fresh `getChatMember` lookup (for irreversible actions).
    Fresh,
}

/// Cache key scoping a chat member role by `(bot_id, chat_id, user_id)` (`AC-P3.4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoleCacheKey {
    /// Bot account identifier (`BotFullInfo.id`), isolating multi-bot deployments.
    pub bot_id: i64,
    /// Target Telegram chat ID.
    pub chat_id: i64,
    /// Target Telegram user ID.
    pub user_id: i64,
}

impl RoleCacheKey {
    /// Construct a cache key for `(bot_id, chat_id, user_id)`.
    #[must_use]
    pub const fn new(bot_id: i64, chat_id: i64, user_id: i64) -> Self {
        Self {
            bot_id,
            chat_id,
            user_id,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct CachedRole {
    role: Role,
    expires_at_ms: u64,
    version: u64,
}

/// Snapshot token captured before an async `getChatMember` RPC to prevent stale overwrites.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleCacheToken {
    invalidation_epoch: u64,
    entry_version: Option<u64>,
}

fn ttl_to_ms(ttl: Duration) -> u64 {
    if ttl.is_zero() {
        0
    } else {
        u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX).max(1)
    }
}

/// Sans-I/O TTL role cache keyed by `(bot_id, chat_id, user_id)` (`AC-P3.4`).
///
/// `ttl == Duration::ZERO` disables caching completely. Errors are never inserted;
/// callers only call [`Self::insert`] / [`Self::insert_if_current`] / [`Self::insert_fresh`]
/// after a successful `getChatMember` response.
#[derive(Clone, Debug)]
pub struct RoleCache {
    ttl_ms: u64,
    max_entries: usize,
    invalidation_epoch: u64,
    next_version: u64,
    entries: BTreeMap<RoleCacheKey, CachedRole>,
}

impl Default for RoleCache {
    fn default() -> Self {
        Self::new(Duration::from_secs(60))
    }
}

impl RoleCache {
    /// Create a role cache with the given TTL. `Duration::ZERO` disables caching (`AC-P3.4`).
    #[must_use]
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl_ms: ttl_to_ms(ttl),
            max_entries: 4_096,
            invalidation_epoch: 0,
            next_version: 0,
            entries: BTreeMap::new(),
        }
    }

    /// Configure the maximum number of cached entries before pruning expired/oldest entries.
    #[must_use]
    pub const fn max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries;
        self
    }

    /// Configured cache TTL in milliseconds (`0` means caching is disabled).
    #[must_use]
    pub const fn ttl_ms(&self) -> u64 {
        self.ttl_ms
    }

    /// Number of currently stored entries (including any not yet pruned).
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no entries are currently stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Capture the cache epoch for `key` before awaiting `getChatMember`.
    #[must_use]
    pub fn begin_lookup(&self, key: RoleCacheKey) -> RoleCacheToken {
        RoleCacheToken {
            invalidation_epoch: self.invalidation_epoch,
            entry_version: self.entries.get(&key).map(|entry| entry.version),
        }
    }

    /// Read a cached [`Role`] at `now_ms`. Always returns `None` when `ttl == 0` or expired.
    pub fn get(&mut self, key: RoleCacheKey, now_ms: u64) -> Option<Role> {
        if self.ttl_ms == 0 {
            return None;
        }
        let cached = *self.entries.get(&key)?;
        if now_ms >= cached.expires_at_ms {
            self.entries.remove(&key);
            return None;
        }
        Some(cached.role)
    }

    /// Store a verified [`Role`] from a successful `getChatMember` call (`ttl == 0` is a no-op).
    pub fn insert(&mut self, key: RoleCacheKey, role: Role, now_ms: u64) {
        self.insert_with_fetched_at(key, role, now_ms, now_ms);
    }

    /// Store a [`Role`] only if neither invalidation nor a newer write happened since `token`.
    ///
    /// Computes expiry from `fetched_at_ms` (captured before the RPC) and skips insertion if
    /// the entry is already expired at `now_ms`.
    pub fn insert_if_current(
        &mut self,
        key: RoleCacheKey,
        role: Role,
        fetched_at_ms: u64,
        now_ms: u64,
        token: RoleCacheToken,
    ) -> bool {
        if self.invalidation_epoch != token.invalidation_epoch {
            return false;
        }
        if self.entries.get(&key).map(|entry| entry.version) != token.entry_version {
            return false;
        }
        self.insert_with_fetched_at(key, role, fetched_at_ms, now_ms)
    }

    /// Store a freshly fetched [`Role`] and bump the invalidation epoch so older in-flight
    /// lookups cannot overwrite this fresher result.
    pub fn insert_fresh(
        &mut self,
        key: RoleCacheKey,
        role: Role,
        fetched_at_ms: u64,
        now_ms: u64,
    ) -> bool {
        self.invalidation_epoch = self.invalidation_epoch.wrapping_add(1);
        self.insert_with_fetched_at(key, role, fetched_at_ms, now_ms)
    }

    fn insert_with_fetched_at(
        &mut self,
        key: RoleCacheKey,
        role: Role,
        fetched_at_ms: u64,
        now_ms: u64,
    ) -> bool {
        if self.ttl_ms == 0 || self.max_entries == 0 {
            return false;
        }
        let expires_at_ms = fetched_at_ms.saturating_add(self.ttl_ms);
        if now_ms >= expires_at_ms {
            return false;
        }
        if self.entries.len() >= self.max_entries && !self.entries.contains_key(&key) {
            self.prune_expired(now_ms);
            if self.entries.len() >= self.max_entries
                && let Some(oldest_key) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.expires_at_ms)
                    .map(|(k, _)| *k)
            {
                self.entries.remove(&oldest_key);
            }
        }
        self.next_version = self.next_version.wrapping_add(1);
        self.entries.insert(
            key,
            CachedRole {
                role,
                expires_at_ms,
                version: self.next_version,
            },
        );
        true
    }

    /// Explicitly invalidate one cached `(bot, chat, user)` entry and fence older in-flight lookups.
    pub fn invalidate(&mut self, key: RoleCacheKey) -> bool {
        self.invalidation_epoch = self.invalidation_epoch.wrapping_add(1);
        self.entries.remove(&key).is_some()
    }

    /// Remove all entries expired at `now_ms`.
    pub fn prune_expired(&mut self, now_ms: u64) {
        self.entries.retain(|_, entry| now_ms < entry.expires_at_ms);
    }

    /// Clear all cached entries and fence older in-flight lookups.
    pub fn clear(&mut self) {
        self.invalidation_epoch = self.invalidation_epoch.wrapping_add(1);
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sub_millisecond_ttl_clamps_to_one_millisecond() {
        let mut cache = RoleCache::new(Duration::from_micros(250));
        assert_eq!(cache.ttl_ms(), 1);
        let key = RoleCacheKey::new(1, 2, 3);
        cache.insert(key, Role::Admin, 10);
        assert_eq!(cache.get(key, 10), Some(Role::Admin));
        assert_eq!(cache.get(key, 11), None);
    }

    #[test]
    fn invalidate_and_fresh_fence_stale_inserts() {
        let mut cache = RoleCache::new(Duration::from_secs(60));
        let key = RoleCacheKey::new(1, 10, 20);
        let stale_token = cache.begin_lookup(key);

        let _ = cache.invalidate(key);
        assert!(!cache.insert_if_current(key, Role::Admin, 0, 50, stale_token));
        assert_eq!(cache.get(key, 50), None);

        let stale_token2 = cache.begin_lookup(key);
        assert!(cache.insert_fresh(key, Role::Member, 60, 60));
        assert!(!cache.insert_if_current(key, Role::Admin, 55, 100, stale_token2));
        assert_eq!(cache.get(key, 100), Some(Role::Member));
    }
}
