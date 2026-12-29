//! Channel identity types, `OmniKey` scoping, and atomic one-time `/link <code>` account linking.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use relega_storage::{KeyValueStore, StorageError};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

/// Originating messaging/web platform for an [`crate::OmniEvent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OmniChannel {
    /// Telegram Bot API channel.
    Telegram,
    /// Discord API v10 channel (Gateway or HTTP Interactions).
    Discord,
    /// Browser / WebSocket / HTTP Web channel.
    Web,
}

impl OmniChannel {
    /// Stable lowercase wire tag (`"telegram"`, `"discord"`, `"web"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Telegram => "telegram",
            Self::Discord => "discord",
            Self::Web => "web",
        }
    }
}

impl fmt::Display for OmniChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Strongly typed per-platform user identifier.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "channel", content = "id", rename_all = "lowercase")]
pub enum ChannelUserId {
    /// Telegram user ID (`i64`).
    Telegram(i64),
    /// Discord user Snowflake (`u64`).
    Discord(u64),
    /// Web authenticated subject / session user ID.
    Web(String),
}

impl ChannelUserId {
    /// Platform owning this user identifier.
    #[must_use]
    pub const fn channel(&self) -> OmniChannel {
        match self {
            Self::Telegram(_) => OmniChannel::Telegram,
            Self::Discord(_) => OmniChannel::Discord,
            Self::Web(_) => OmniChannel::Web,
        }
    }

    /// Canonical storage key suffix (`"tg:123"`, `"dc:456"`, `"web:alice"`).
    #[must_use]
    pub fn canonical_id(&self) -> String {
        match self {
            Self::Telegram(id) => format!("tg:{id}"),
            Self::Discord(id) => format!("dc:{id}"),
            Self::Web(id) => format!("web:{id}"),
        }
    }
}

/// Full peer coordinates attached to an inbound [`crate::OmniEvent`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPeer {
    /// User identity on the originating channel.
    pub user: ChannelUserId,
    /// Conversation / chat / channel / room identifier on that platform.
    pub conversation_id: String,
    /// Optional guild / workspace / supergroup scope.
    pub workspace_id: Option<String>,
    /// Optional thread / forum topic identifier (Telegram `message_thread_id`, Discord thread, Web sub-room).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// Optional user display name.
    pub display_name: Option<String>,
    /// Optional BCP-47 locale tag (e.g. `"ru"`, `"en-US"`).
    pub locale: Option<String>,
}

impl ChannelPeer {
    /// Convenience constructor for a Telegram peer.
    #[must_use]
    pub fn telegram(chat_id: i64, user_id: i64) -> Self {
        Self {
            user: ChannelUserId::Telegram(user_id),
            conversation_id: chat_id.to_string(),
            workspace_id: None,
            thread_id: None,
            display_name: None,
            locale: None,
        }
    }

    /// Convenience constructor for a Discord peer.
    #[must_use]
    pub fn discord(guild_id: Option<u64>, channel_id: u64, user_id: u64) -> Self {
        Self {
            user: ChannelUserId::Discord(user_id),
            conversation_id: channel_id.to_string(),
            workspace_id: guild_id.map(|g| g.to_string()),
            thread_id: None,
            display_name: None,
            locale: None,
        }
    }

    /// Convenience constructor for a Web peer.
    #[must_use]
    pub fn web(room_id: impl Into<String>, user_id: impl Into<String>) -> Self {
        Self {
            user: ChannelUserId::Web(user_id.into()),
            conversation_id: room_id.into(),
            workspace_id: None,
            thread_id: None,
            display_name: None,
            locale: None,
        }
    }

    /// Attach a thread or forum topic identifier to this peer.
    #[must_use]
    pub fn with_thread(mut self, thread_id: impl Into<String>) -> Self {
        self.thread_id = Some(thread_id.into());
        self
    }

    /// Originating channel.
    #[must_use]
    pub const fn channel(&self) -> OmniChannel {
        self.user.channel()
    }
}

/// Target channel selection policy for proactive [`crate::OmniRuntime::push`] notifications.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PushTarget {
    /// Deliver to the channel peer that most recently interacted with this actor (default).
    #[default]
    LastActive,
    /// Fan out to every linked channel peer recorded for this account.
    AllLinked,
    /// Deliver strictly to one specific channel (no-op if not linked/known).
    Specific {
        /// Target platform.
        channel: OmniChannel,
    },
    /// Try channels in preference order and deliver to the first known peer.
    PreferredOrder {
        /// Ordered channel preference list.
        channels: Vec<OmniChannel>,
    },
}

/// Snapshot of known channel peers and last active channel for one [`OmniKey`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedPeersRecord {
    /// Last active peer recorded on this key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_active: Option<ChannelPeer>,
    /// Most recent known peer per [`OmniChannel`].
    #[serde(default)]
    pub peers_by_channel: BTreeMap<OmniChannel, ChannelPeer>,
}

impl LinkedPeersRecord {
    /// Record an inbound peer interaction, updating both `last_active` and `peers_by_channel`.
    pub fn record(&mut self, peer: ChannelPeer) {
        self.peers_by_channel.insert(peer.channel(), peer.clone());
        self.last_active = Some(peer);
    }

    /// Select target peers according to `policy`.
    #[must_use]
    pub fn select(&self, policy: &PushTarget) -> Vec<ChannelPeer> {
        match policy {
            PushTarget::LastActive => self.last_active.iter().cloned().collect(),
            PushTarget::AllLinked => self.peers_by_channel.values().cloned().collect(),
            PushTarget::Specific { channel } => self
                .peers_by_channel
                .get(channel)
                .cloned()
                .into_iter()
                .collect(),
            PushTarget::PreferredOrder { channels } => {
                for ch in channels {
                    if let Some(peer) = self.peers_by_channel.get(ch) {
                        return vec![peer.clone()];
                    }
                }
                Vec::new()
            }
        }
    }
}

/// Controls whether an [`crate::OmniRuntime`] isolates state per platform or shares one actor
/// across linked Telegram, Discord, and Web identities.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionSharePolicy {
    /// Always isolate actor state per `(channel, conversation, user)`.
    PerChannelOnly,
    /// Default: use a shared [`OmniKey::LinkedAccount`] whenever the user has linked accounts
    /// via [`IdentityLinker`], falling back to per-channel isolation before linking.
    #[default]
    ShareWhenLinked,
}

/// Canonical actor key inside [`crate::OmniRuntime`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum OmniKey {
    /// Isolated per-channel session key.
    PerChannel {
        /// Originating channel.
        channel: OmniChannel,
        /// Channel-scoped conversation/user key.
        scope: String,
    },
    /// Unified cross-channel account key shared across Telegram, Discord, and Web.
    LinkedAccount(String),
}

impl OmniKey {
    /// Construct an isolated per-channel [`OmniKey`] for `peer`.
    #[must_use]
    pub fn per_channel(peer: &ChannelPeer) -> Self {
        Self::PerChannel {
            channel: peer.channel(),
            scope: format!("{}:{}", peer.conversation_id, peer.user.canonical_id()),
        }
    }

    /// Deterministic storage key representation.
    #[must_use]
    pub fn storage_key(&self) -> String {
        match self {
            Self::PerChannel { channel, scope } => format!("omni:state:ch:{channel}:{scope}"),
            Self::LinkedAccount(acc) => format!("omni:state:acc:{acc}"),
        }
    }
}

impl fmt::Display for OmniKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PerChannel { channel, scope } => write!(f, "{channel}:{scope}"),
            Self::LinkedAccount(acc) => write!(f, "account:{acc}"),
        }
    }
}

/// One-time linking token issued by [`IdentityLinker::begin_link`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkToken {
    /// Human-typeable short code passed to `/link <code>` on another platform (e.g. `RLG-8F3A-9C2D`).
    pub code: String,
    /// Canonical unified account ID that both platforms will share once linked.
    pub account_id: String,
}

/// Errors returned by [`IdentityLinker`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum LinkError {
    /// Backing storage operation failed.
    #[error("identity storage error: {0}")]
    Storage(#[from] StorageError),
    /// Supplied `/link` code was unknown, expired, or already consumed.
    #[error("link code is invalid, expired, or already used")]
    InvalidOrExpiredCode,
    /// Serialization error.
    #[error("identity record codec error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Serialize, Deserialize)]
struct PendingLinkRecord {
    account_id: String,
    origin: ChannelUserId,
}

/// Cross-channel account linker persisted in any [`KeyValueStore`] (`MemoryStore`, `SqliteStore`,
/// `PostgresStore`, `RedisStore`) with a fast local in-memory resolution cache invalidated on link
/// mutations and per-key peer tracking for proactive push.
///
/// Uses [`KeyValueStore::get_versioned`] + [`KeyValueStore::compare_and_delete`] so every
/// `/link <code>` token is strictly single-use even under concurrent completion attempts.
#[derive(Debug)]
pub struct IdentityLinker<S> {
    store: S,
    nonce: AtomicU64,
    namespace: String,
    cache: RwLock<BTreeMap<ChannelUserId, Option<String>>>,
}

impl<S: KeyValueStore> IdentityLinker<S> {
    /// Create a linker over `store` using the default `"omni"` key namespace.
    #[must_use]
    pub fn new(store: S) -> Self {
        Self {
            store,
            nonce: AtomicU64::new(1),
            namespace: String::from("omni"),
            cache: RwLock::new(BTreeMap::new()),
        }
    }

    /// Create a linker with a custom storage key namespace prefix.
    #[must_use]
    pub fn with_namespace(store: S, namespace: impl Into<String>) -> Self {
        Self {
            store,
            nonce: AtomicU64::new(1),
            namespace: namespace.into(),
            cache: RwLock::new(BTreeMap::new()),
        }
    }

    fn identity_key(&self, user: &ChannelUserId) -> String {
        format!("{}:id:{}", self.namespace, user.canonical_id())
    }

    fn peers_key(&self, key: &OmniKey) -> String {
        format!("{}:peers:{}", self.namespace, key.storage_key())
    }

    fn code_key(&self, normalized_code: &str) -> String {
        format!("{}:link_code:{normalized_code}", self.namespace)
    }

    /// Invalidate the cached account binding for `user` (called automatically on `/link`).
    pub fn invalidate_cache(&self, user: &ChannelUserId) {
        self.cache
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(user);
    }

    /// Record an active channel peer for `key` so proactive [`crate::OmniRuntime::push`]
    /// knows the last active channel and all linked channels.
    pub async fn record_peer(&self, key: &OmniKey, peer: &ChannelPeer) -> Result<(), LinkError> {
        let mut record = self.load_peers(key).await?;
        record.record(peer.clone());
        let encoded = serde_json::to_vec(&record)?;
        self.store.set(&self.peers_key(key), &encoded, None).await?;
        Ok(())
    }

    /// Load the known channel peers and last active peer for `key`.
    pub async fn load_peers(&self, key: &OmniKey) -> Result<LinkedPeersRecord, LinkError> {
        let Some(raw) = self.store.get(&self.peers_key(key)).await? else {
            return Ok(LinkedPeersRecord::default());
        };
        Ok(serde_json::from_slice(&raw)?)
    }

    /// Merge all recorded peers from `old_key` into `linked_key` during `/link` migration.
    pub async fn migrate_peers(
        &self,
        old_key: &OmniKey,
        linked_key: &OmniKey,
    ) -> Result<(), LinkError> {
        if old_key == linked_key {
            return Ok(());
        }
        let old = self.load_peers(old_key).await?;
        let mut target = self.load_peers(linked_key).await?;
        for (ch, peer) in old.peers_by_channel {
            target.peers_by_channel.entry(ch).or_insert(peer);
        }
        if target.last_active.is_none() {
            target.last_active = old.last_active;
        }
        let encoded = serde_json::to_vec(&target)?;
        self.store
            .set(&self.peers_key(linked_key), &encoded, None)
            .await?;
        Ok(())
    }

    /// Inspect all currently cached user-to-account bindings (for `relega-inspect` / TUI).
    #[must_use]
    pub fn cached_bindings(&self) -> Vec<(ChannelUserId, String)> {
        self.cache
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter_map(|(u, acc)| acc.as_ref().map(|a| (u.clone(), a.clone())))
            .collect()
    }

    /// Look up the unified account ID bound to `user`, if already linked (checks fast RAM cache first).
    pub async fn linked_account(&self, user: &ChannelUserId) -> Result<Option<String>, LinkError> {
        if let Some(cached) = self
            .cache
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(user)
            .cloned()
        {
            return Ok(cached);
        }
        let fetched = self
            .store
            .get(&self.identity_key(user))
            .await?
            .map(|raw| String::from_utf8_lossy(&raw).into_owned());
        self.cache
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(user.clone(), fetched.clone());
        Ok(fetched)
    }

    /// Issue a one-time `/link <code>` token valid for `ttl`, binding `origin` to an account ID
    /// (reusing `origin`'s existing linked account if already present).
    pub async fn begin_link(
        &self,
        origin: &ChannelUserId,
        ttl: Duration,
    ) -> Result<LinkToken, LinkError> {
        let account_id = if let Some(existing) = self.linked_account(origin).await? {
            existing
        } else {
            let created = self.derive_account_id(origin);
            self.store
                .set(&self.identity_key(origin), created.as_bytes(), None)
                .await?;
            self.cache
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(origin.clone(), Some(created.clone()));
            created
        };

        let code = self.generate_link_code(origin, &account_id);
        let rec = PendingLinkRecord {
            account_id: account_id.clone(),
            origin: origin.clone(),
        };
        let bytes = serde_json::to_vec(&rec)?;
        self.store
            .set(&self.code_key(&code), &bytes, Some(ttl))
            .await?;
        Ok(LinkToken { code, account_id })
    }

    /// Atomically validate and consume `code`, binding `target` to the originating user's unified
    /// account ID so both channels now resolve to the exact same [`OmniKey::LinkedAccount`].
    pub async fn complete_link(
        &self,
        code: &str,
        target: &ChannelUserId,
    ) -> Result<String, LinkError> {
        let normalized = code.trim().to_ascii_uppercase();
        if normalized.is_empty() {
            return Err(LinkError::InvalidOrExpiredCode);
        }
        let key = self.code_key(&normalized);
        let Some(stored) = self.store.get_versioned(&key).await? else {
            return Err(LinkError::InvalidOrExpiredCode);
        };
        // Atomic compare-and-delete ensures the one-time token cannot be replayed concurrently.
        let consumed = self.store.compare_and_delete(&key, stored.version).await?;
        if !consumed {
            return Err(LinkError::InvalidOrExpiredCode);
        }
        let rec: PendingLinkRecord = serde_json::from_slice(&stored.value)?;
        self.store
            .set(
                &self.identity_key(&rec.origin),
                rec.account_id.as_bytes(),
                None,
            )
            .await?;
        self.store
            .set(&self.identity_key(target), rec.account_id.as_bytes(), None)
            .await?;
        {
            let mut guard = self.cache.write().unwrap_or_else(PoisonError::into_inner);
            guard.insert(rec.origin, Some(rec.account_id.clone()));
            guard.insert(target.clone(), Some(rec.account_id.clone()));
        }
        Ok(rec.account_id)
    }

    /// Remove any cross-channel account binding for `user`.
    pub async fn unlink(&self, user: &ChannelUserId) -> Result<bool, LinkError> {
        let deleted = self.store.delete(&self.identity_key(user)).await?;
        self.invalidate_cache(user);
        Ok(deleted)
    }

    /// Resolve the canonical [`OmniKey`] for `peer` under `policy`.
    pub async fn resolve_key(
        &self,
        peer: &ChannelPeer,
        policy: SessionSharePolicy,
    ) -> Result<OmniKey, LinkError> {
        if policy == SessionSharePolicy::ShareWhenLinked
            && let Some(account_id) = self.linked_account(&peer.user).await?
        {
            return Ok(OmniKey::LinkedAccount(account_id));
        }
        let scope = format!("{}:{}", peer.conversation_id, peer.user.canonical_id());
        Ok(OmniKey::PerChannel {
            channel: peer.channel(),
            scope,
        })
    }

    fn derive_account_id(&self, origin: &ChannelUserId) -> String {
        let mut h = Sha256::new();
        h.update(b"relega-omni-account-v1:");
        h.update(origin.canonical_id().as_bytes());
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos());
        h.update(nanos.to_be_bytes());
        h.update(self.nonce.fetch_add(1, Ordering::Relaxed).to_be_bytes());
        let digest = h.finalize();
        format!(
            "acc_{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7]
        )
    }

    fn generate_link_code(&self, origin: &ChannelUserId, account_id: &str) -> String {
        let mut h = Sha256::new();
        h.update(b"relega-omni-code-v1:");
        h.update(origin.canonical_id().as_bytes());
        h.update(account_id.as_bytes());
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos());
        h.update(nanos.to_be_bytes());
        h.update(self.nonce.fetch_add(1, Ordering::Relaxed).to_be_bytes());
        let d = h.finalize();
        format!("RLG-{:02X}{:02X}-{:02X}{:02X}", d[0], d[1], d[2], d[3])
    }
}
