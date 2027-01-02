//! Open channel identity types ([`ChannelId`], [`ChannelUserId`], [`ChannelPeer`]), `OmniKey`
//! scoping, and atomic one-time `/link <code>` account linking across Telegram, Discord, Web,
//! Slack, `WhatsApp`, Matrix, and custom third-party adapters.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use relega_storage::{KeyValueStore, StorageError};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

/// Maximum length of a canonical [`ChannelId`] wire tag.
pub const MAX_CHANNEL_ID_LEN: usize = 32;

/// Validation error returned by [`ChannelId::try_new`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error(
    "invalid channel id `{0}`: must be 1..=32 lowercase ASCII alphanumeric, `-`, or `_` characters"
)]
pub struct InvalidChannelId(pub String);

/// Open, extensible identifier for an originating messaging or web platform.
///
/// Built-in constants cover [`Self::TELEGRAM`], [`Self::DISCORD`], [`Self::WEB`], [`Self::SLACK`],
/// [`Self::WHATSAPP`], and [`Self::MATRIX`], while external channel crates can define their own
/// identifiers via [`Self::from_static`] or [`Self::try_new`] without modifying `relega-omni`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChannelId(Cow<'static, str>);

/// Convenient alias for [`ChannelId`] preserving historical `OmniChannel` terminology.
pub type OmniChannel = ChannelId;

impl Default for ChannelId {
    fn default() -> Self {
        Self::WEB
    }
}

impl ChannelId {
    /// Telegram Bot API channel (`"telegram"`).
    pub const TELEGRAM: Self = Self(Cow::Borrowed("telegram"));
    /// Native Discord API v10 channel (`"discord"`).
    pub const DISCORD: Self = Self(Cow::Borrowed("discord"));
    /// Browser / WebSocket / HTTP Web channel (`"web"`).
    pub const WEB: Self = Self(Cow::Borrowed("web"));
    /// Slack Socket Mode / Events API / Block Kit channel (`"slack"`).
    pub const SLACK: Self = Self(Cow::Borrowed("slack"));
    /// `WhatsApp` Cloud API channel (`"whatsapp"`).
    pub const WHATSAPP: Self = Self(Cow::Borrowed("whatsapp"));
    /// Matrix protocol channel (`"matrix"`).
    pub const MATRIX: Self = Self(Cow::Borrowed("matrix"));

    /// Construct a compile-time channel identifier from a static lowercase tag.
    #[must_use]
    pub const fn from_static(id: &'static str) -> Self {
        Self(Cow::Borrowed(id))
    }

    /// Construct and validate a normalized lowercase channel identifier.
    ///
    /// # Errors
    /// Returns [`InvalidChannelId`] if empty, longer than [`MAX_CHANNEL_ID_LEN`], or containing
    /// characters outside `[a-z0-9_-]`.
    pub fn try_new(raw: impl Into<String>) -> Result<Self, InvalidChannelId> {
        let normalized = raw.into().trim().to_ascii_lowercase();
        if normalized.is_empty()
            || normalized.len() > MAX_CHANNEL_ID_LEN
            || !normalized
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        {
            return Err(InvalidChannelId(normalized));
        }
        Ok(Self::from_normalized(normalized))
    }

    /// Construct a channel identifier normalizing `raw` to lowercase ASCII.
    ///
    /// Built-in identifiers reuse static zero-allocation constants.
    #[must_use]
    pub fn new(raw: impl Into<String>) -> Self {
        let normalized = raw.into().trim().to_ascii_lowercase();
        Self::from_normalized(normalized)
    }

    fn from_normalized(normalized: String) -> Self {
        match normalized.as_str() {
            "telegram" => Self::TELEGRAM,
            "discord" => Self::DISCORD,
            "web" => Self::WEB,
            "slack" => Self::SLACK,
            "whatsapp" => Self::WHATSAPP,
            "matrix" => Self::MATRIX,
            _ => Self(Cow::Owned(normalized)),
        }
    }

    /// Stable lowercase wire tag (`"telegram"`, `"discord"`, `"web"`, `"slack"`, ...).
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_ref()
    }

    /// True when this identifier refers to Telegram.
    #[must_use]
    pub fn is_telegram(&self) -> bool {
        self.as_str() == "telegram"
    }

    /// True when this identifier refers to Discord.
    #[must_use]
    pub fn is_discord(&self) -> bool {
        self.as_str() == "discord"
    }

    /// True when this identifier refers to Web.
    #[must_use]
    pub fn is_web(&self) -> bool {
        self.as_str() == "web"
    }

    /// True when this identifier refers to Slack.
    #[must_use]
    pub fn is_slack(&self) -> bool {
        self.as_str() == "slack"
    }

    /// True when this identifier refers to `WhatsApp`.
    #[must_use]
    pub fn is_whatsapp(&self) -> bool {
        self.as_str() == "whatsapp"
    }

    /// True when this identifier refers to Matrix.
    #[must_use]
    pub fn is_matrix(&self) -> bool {
        self.as_str() == "matrix"
    }
}

impl AsRef<str> for ChannelId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl From<&'static str> for ChannelId {
    fn from(value: &'static str) -> Self {
        match value {
            "telegram" => Self::TELEGRAM,
            "discord" => Self::DISCORD,
            "web" => Self::WEB,
            "slack" => Self::SLACK,
            "whatsapp" => Self::WHATSAPP,
            "matrix" => Self::MATRIX,
            other => Self::new(other),
        }
    }
}

impl From<String> for ChannelId {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl fmt::Display for ChannelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for ChannelId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ChannelId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(Self::new(s))
    }
}

/// Unified per-platform user identifier scoped by [`ChannelId`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ChannelUserId {
    /// Platform owning this user identifier.
    pub channel: ChannelId,
    /// Platform-native user identifier encoded canonically as a string.
    pub id: String,
}

impl ChannelUserId {
    /// Construct a user identifier on any open [`ChannelId`].
    #[must_use]
    pub fn new(channel: ChannelId, id: impl Into<String>) -> Self {
        Self {
            channel,
            id: id.into(),
        }
    }

    /// Construct a Telegram user identifier (`i64`).
    #[must_use]
    pub fn telegram(user_id: i64) -> Self {
        Self {
            channel: ChannelId::TELEGRAM,
            id: user_id.to_string(),
        }
    }

    /// Construct a Discord Snowflake user identifier (`u64`).
    #[must_use]
    pub fn discord(user_id: u64) -> Self {
        Self {
            channel: ChannelId::DISCORD,
            id: user_id.to_string(),
        }
    }

    /// Construct a Web authenticated subject / session user identifier.
    #[must_use]
    pub fn web(user_id: impl Into<String>) -> Self {
        Self {
            channel: ChannelId::WEB,
            id: user_id.into(),
        }
    }

    /// Construct a Slack user identifier (e.g. `"U012AB3CD"`).
    #[must_use]
    pub fn slack(user_id: impl Into<String>) -> Self {
        Self {
            channel: ChannelId::SLACK,
            id: user_id.into(),
        }
    }

    /// Construct a `WhatsApp` user identifier (E.164 / `wa_id`).
    #[must_use]
    pub fn whatsapp(wa_id: impl Into<String>) -> Self {
        Self {
            channel: ChannelId::WHATSAPP,
            id: wa_id.into(),
        }
    }

    /// Construct a Matrix user identifier (e.g. `"@alice:example.org"`).
    #[must_use]
    pub fn matrix(mxid: impl Into<String>) -> Self {
        Self {
            channel: ChannelId::MATRIX,
            id: mxid.into(),
        }
    }

    /// Borrow the owning [`ChannelId`].
    #[must_use]
    pub fn channel_ref(&self) -> &ChannelId {
        &self.channel
    }

    /// Clone the owning [`ChannelId`] (zero-allocation for built-in channels).
    #[must_use]
    pub fn channel(&self) -> ChannelId {
        self.channel.clone()
    }

    /// Raw channel-native identifier string.
    #[must_use]
    pub fn raw_id(&self) -> &str {
        &self.id
    }

    /// Parse as a numeric Telegram `i64` user ID when `channel == ChannelId::TELEGRAM`.
    #[must_use]
    pub fn as_telegram_id(&self) -> Option<i64> {
        self.channel.is_telegram().then(|| self.id.parse().ok())?
    }

    /// Parse as a numeric Discord `u64` Snowflake when `channel == ChannelId::DISCORD`.
    #[must_use]
    pub fn as_discord_id(&self) -> Option<u64> {
        self.channel.is_discord().then(|| self.id.parse().ok())?
    }

    /// Canonical storage key suffix (`"tg:123"`, `"dc:456"`, `"web:alice"`, `"slack:U012"`, ...).
    #[must_use]
    pub fn canonical_id(&self) -> String {
        match self.channel.as_str() {
            "telegram" => format!("tg:{}", self.id),
            "discord" => format!("dc:{}", self.id),
            "web" => format!("web:{}", self.id),
            other => format!("{other}:{}", self.id),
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
    /// Optional guild / workspace / Slack team / supergroup scope.
    pub workspace_id: Option<String>,
    /// Optional thread / forum topic identifier (Telegram `message_thread_id`, Discord thread,
    /// Slack `thread_ts`, Matrix thread root, Web sub-room).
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
            user: ChannelUserId::telegram(user_id),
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
            user: ChannelUserId::discord(user_id),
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
            user: ChannelUserId::web(user_id),
            conversation_id: room_id.into(),
            workspace_id: None,
            thread_id: None,
            display_name: None,
            locale: None,
        }
    }

    /// Convenience constructor for a Slack peer.
    #[must_use]
    pub fn slack(
        team_id: Option<String>,
        channel_id: impl Into<String>,
        user_id: impl Into<String>,
    ) -> Self {
        Self {
            user: ChannelUserId::slack(user_id),
            conversation_id: channel_id.into(),
            workspace_id: team_id,
            thread_id: None,
            display_name: None,
            locale: None,
        }
    }

    /// Convenience constructor for a `WhatsApp` peer.
    #[must_use]
    pub fn whatsapp(conversation_id: impl Into<String>, wa_id: impl Into<String>) -> Self {
        Self {
            user: ChannelUserId::whatsapp(wa_id),
            conversation_id: conversation_id.into(),
            workspace_id: None,
            thread_id: None,
            display_name: None,
            locale: None,
        }
    }

    /// Convenience constructor for a Matrix peer.
    #[must_use]
    pub fn matrix(room_id: impl Into<String>, mxid: impl Into<String>) -> Self {
        Self {
            user: ChannelUserId::matrix(mxid),
            conversation_id: room_id.into(),
            workspace_id: None,
            thread_id: None,
            display_name: None,
            locale: None,
        }
    }

    /// Construct a peer for any open custom [`ChannelId`].
    #[must_use]
    pub fn custom(
        channel: ChannelId,
        conversation_id: impl Into<String>,
        user_id: impl Into<String>,
    ) -> Self {
        Self {
            user: ChannelUserId::new(channel, user_id),
            conversation_id: conversation_id.into(),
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

    /// Attach a workspace / team / guild identifier to this peer.
    #[must_use]
    pub fn with_workspace(mut self, workspace_id: impl Into<String>) -> Self {
        self.workspace_id = Some(workspace_id.into());
        self
    }

    /// Originating [`ChannelId`].
    #[must_use]
    pub fn channel(&self) -> ChannelId {
        self.user.channel()
    }

    /// Borrow the originating [`ChannelId`].
    #[must_use]
    pub fn channel_ref(&self) -> &ChannelId {
        self.user.channel_ref()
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
        channel: ChannelId,
    },
    /// Try channels in preference order and deliver to the first known peer.
    PreferredOrder {
        /// Ordered channel preference list.
        channels: Vec<ChannelId>,
    },
}

/// Snapshot of known channel peers and last active channel for one [`OmniKey`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedPeersRecord {
    /// Last active peer recorded on this key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_active: Option<ChannelPeer>,
    /// Most recent known peer per [`ChannelId`].
    #[serde(default)]
    pub peers_by_channel: BTreeMap<ChannelId, ChannelPeer>,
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
/// across linked Telegram, Discord, Web, Slack, and custom identities.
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
        channel: ChannelId,
        /// Channel-scoped conversation/user key.
        scope: String,
    },
    /// Unified cross-channel account key shared across all linked platforms (`/link`).
    LinkedAccount(String),
    /// Organization-scoped shared conversation / support case spanning multiple channels,
    /// integrations, threads, and participant roles.
    SharedCase {
        /// Owning tenant / organization identifier.
        org_id: String,
        /// Case / conversation identifier unique within `org_id`.
        case_id: String,
    },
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

    /// Construct an organization-scoped shared conversation key (`M03`).
    #[must_use]
    pub fn shared_case(org_id: impl Into<String>, case_id: impl Into<String>) -> Self {
        Self::SharedCase {
            org_id: org_id.into(),
            case_id: case_id.into(),
        }
    }

    /// Deterministic storage key representation.
    #[must_use]
    pub fn storage_key(&self) -> String {
        match self {
            Self::PerChannel { channel, scope } => format!("omni:state:ch:{channel}:{scope}"),
            Self::LinkedAccount(acc) => format!("omni:state:acc:{acc}"),
            Self::SharedCase { org_id, case_id } => {
                format!("omni:state:org:{org_id}:case:{case_id}")
            }
        }
    }
}

impl fmt::Display for OmniKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PerChannel { channel, scope } => write!(f, "{channel}:{scope}"),
            Self::LinkedAccount(acc) => write!(f, "account:{acc}"),
            Self::SharedCase { org_id, case_id } => write!(f, "case:{org_id}:{case_id}"),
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

// ============================================================================
// M03 Shared Conversation Model: Organization, Integration, Account, Case,
// Participant, ChatBinding, ThreadKey, and MessageCopy
// ============================================================================

/// Tenant / organization boundary preventing cross-org identity, case, or binding leakage.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OrganizationId(String);

impl OrganizationId {
    /// Construct a validated non-empty organization identifier.
    ///
    /// # Errors
    /// Returns [`ConversationModelError::EmptyIdentifier`] if `raw` is blank.
    pub fn try_new(raw: impl Into<String>) -> Result<Self, ConversationModelError> {
        let trimmed = raw.into().trim().to_owned();
        if trimmed.is_empty() {
            return Err(ConversationModelError::EmptyIdentifier("org_id"));
        }
        Ok(Self(trimmed))
    }

    /// Borrow the underlying organization identifier string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for OrganizationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Specific platform integration / bot installation inside an organization (for example
/// `"slack-acme-workspace"` vs `"slack-beta-workspace"`, or two distinct Telegram bots).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct IntegrationId(String);

impl IntegrationId {
    /// Construct a validated non-empty integration identifier.
    ///
    /// # Errors
    /// Returns [`ConversationModelError::EmptyIdentifier`] if `raw` is blank.
    pub fn try_new(raw: impl Into<String>) -> Result<Self, ConversationModelError> {
        let trimmed = raw.into().trim().to_owned();
        if trimmed.is_empty() {
            return Err(ConversationModelError::EmptyIdentifier("integration_id"));
        }
        Ok(Self(trimmed))
    }

    /// Borrow the underlying integration identifier string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for IntegrationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Channel-scoped chat/thread coordinates distinguishing multiple threads within the same
/// Slack workspace, Discord server, or Telegram forum supergroup.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ThreadKey {
    /// Platform chat / channel / room ID.
    pub conversation_id: String,
    /// Optional thread / topic / `thread_ts` discriminator inside `conversation_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
}

impl ThreadKey {
    /// Construct a top-level conversation coordinate without a sub-thread.
    #[must_use]
    pub fn root(conversation_id: impl Into<String>) -> Self {
        Self {
            conversation_id: conversation_id.into(),
            thread_id: None,
        }
    }

    /// Construct a thread-scoped coordinate inside `conversation_id`.
    #[must_use]
    pub fn threaded(conversation_id: impl Into<String>, thread_id: impl Into<String>) -> Self {
        Self {
            conversation_id: conversation_id.into(),
            thread_id: Some(thread_id.into()),
        }
    }
}

/// Logical role of a [`CaseParticipant`] inside a shared [`ConversationCase`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParticipantRole {
    /// External customer; sees public messages only and never internal staff notes.
    Client,
    /// Support operator; sees all messages, can claim/assign cases, and post public or internal replies.
    Operator,
    /// Escalation engineer; sees internal/public case history and posts internal notes.
    Engineer,
    /// Automated workflow or system actor.
    System,
}

impl ParticipantRole {
    /// True when this role is permitted to view internal staff notes.
    #[must_use]
    pub const fn can_view_internal_notes(self) -> bool {
        matches!(self, Self::Operator | Self::Engineer | Self::System)
    }
}

/// Access status of a [`CaseParticipant`] (supports explicit revocation without deleting history).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParticipantAccess {
    /// Active member receiving eligible deliveries.
    Active,
    /// Access revoked; must not receive subsequent or queued internal deliveries.
    Revoked,
}

/// Visibility boundary of a [`ChatBinding`] attached to a [`ConversationCase`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindingVisibility {
    /// External client-facing chat (internal notes are strictly forbidden here).
    ExternalClient,
    /// Internal staff workspace/thread (may receive both public context and internal notes).
    InternalStaff,
}

/// Account record owned by an [`OrganizationId`], aggregating one or more platform identities.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRecord {
    /// Owning organization boundary.
    pub org_id: OrganizationId,
    /// Organization-scoped account identifier (independent of individual cases).
    pub account_id: String,
    /// Human-readable display name.
    pub display_name: String,
    /// Platform user identities attached to this account.
    #[serde(default)]
    pub identities: Vec<ChannelUserId>,
}

/// Membership of one account inside a specific [`ConversationCase`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseParticipant {
    /// Owning organization boundary.
    pub org_id: OrganizationId,
    /// Owning case identifier.
    pub case_id: String,
    /// Participating account identifier.
    pub account_id: String,
    /// Role governing message visibility and command authority.
    pub role: ParticipantRole,
    /// Current access state (`Active` or `Revoked`).
    pub access: ParticipantAccess,
}

/// Concrete chat/thread destination bound to a [`ConversationCase`].
///
/// One case may hold multiple independent [`ChatBinding`]s on the exact same [`ChannelId`] and
/// [`IntegrationId`] (for example two separate threads inside one Slack workspace).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatBinding {
    /// Stable binding identifier unique within the case.
    pub binding_id: String,
    /// Owning organization boundary.
    pub org_id: OrganizationId,
    /// Specific bot/app integration owning this destination.
    pub integration_id: IntegrationId,
    /// Messaging platform (`telegram`, `slack`, `discord`, `web`, ...).
    pub channel: ChannelId,
    /// Chat and optional thread coordinates.
    pub thread: ThreadKey,
    /// External client vs internal staff visibility class.
    pub visibility: BindingVisibility,
    /// Optional participant account this binding directly represents (used for revocation checks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_account_id: Option<String>,
    /// Whether this binding currently accepts outbound deliveries.
    pub active: bool,
}

/// Lifecycle state of one platform copy of a canonical case message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopySyncStatus {
    /// Recorded locally, not yet queued.
    Pending,
    /// Queued in durable outbox for asynchronous delivery.
    Queued,
    /// Confirmed delivered to the destination binding.
    Delivered,
    /// Delivery failed non-ambiguously (retryable or dead-lettered).
    Failed,
    /// Ambiguous transport outcome requiring reconciliation.
    Unknown,
}

/// Per-binding materialized copy of a canonical conversation message and its version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageCopy {
    /// Canonical message identifier inside the case.
    pub message_id: String,
    /// Monotonic message version (`1` on creation, incremented on edit/delete).
    pub version: u64,
    /// Owning organization boundary.
    pub org_id: OrganizationId,
    /// Owning case identifier.
    pub case_id: String,
    /// Destination [`ChatBinding::binding_id`].
    pub binding_id: String,
    /// Destination integration ID (keeps remote IDs independent across integrations).
    pub integration_id: IntegrationId,
    /// Authoritative remote platform message ID (`None` if not yet delivered or adapter omits it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_message_id: Option<String>,
    /// Authoritative remote thread/topic ID, if applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_thread_id: Option<String>,
    /// Current copy delivery status.
    pub status: CopySyncStatus,
}

/// Shared conversation / support case separating account, case, participants, bindings, and copies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationCase {
    /// Owning organization boundary.
    pub org_id: OrganizationId,
    /// Case identifier unique within `org_id`.
    pub case_id: String,
    /// Primary client account that opened this case (one client may hold many cases).
    pub client_account_id: String,
    /// Short subject/title of the case.
    pub subject: String,
    /// Participants keyed by `account_id`.
    #[serde(default)]
    pub participants: BTreeMap<String, CaseParticipant>,
    /// Bound chats/threads keyed by `binding_id`.
    #[serde(default)]
    pub bindings: BTreeMap<String, ChatBinding>,
    /// Per-binding message copies keyed by `(message_id, binding_id)`.
    #[serde(default)]
    pub copies: Vec<MessageCopy>,
}

impl ConversationCase {
    /// Canonical [`OmniKey::SharedCase`] for this case.
    #[must_use]
    pub fn omni_key(&self) -> OmniKey {
        OmniKey::shared_case(self.org_id.as_str(), self.case_id.clone())
    }

    /// Return all active bindings eligible to receive either a public message or an internal note,
    /// enforcing both [`BindingVisibility`] and active [`CaseParticipant`] revocation rules.
    #[must_use]
    pub fn eligible_bindings(&self, visibility: BindingVisibility) -> Vec<&ChatBinding> {
        self.bindings
            .values()
            .filter(|b| {
                if !b.active {
                    return false;
                }
                if visibility == BindingVisibility::InternalStaff
                    && b.visibility != BindingVisibility::InternalStaff
                {
                    return false;
                }
                if let Some(acc) = &b.owner_account_id
                    && let Some(part) = self.participants.get(acc)
                {
                    if part.access != ParticipantAccess::Active {
                        return false;
                    }
                    if visibility == BindingVisibility::InternalStaff
                        && !part.role.can_view_internal_notes()
                    {
                        return false;
                    }
                }
                true
            })
            .collect()
    }
}

/// Validation and isolation errors for the shared conversation model (`M03`).
#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConversationModelError {
    /// A required identifier (`org_id`, `integration_id`, `case_id`, etc.) was empty.
    #[error("identifier `{0}` must not be empty")]
    EmptyIdentifier(&'static str),
    /// Attempted to mix resources belonging to two different organizations.
    #[error("cross-organization access denied: expected `{expected}`, got `{got}`")]
    OrganizationMismatch {
        /// Owning organization of the target resource.
        expected: String,
        /// Conflicting organization supplied by the caller or record.
        got: String,
    },
    /// Case already exists under `(org_id, case_id)`.
    #[error("case `{case_id}` already exists in organization `{org_id}`")]
    DuplicateCase {
        /// Organization ID.
        org_id: String,
        /// Case ID.
        case_id: String,
    },
    /// Case not found inside the requested organization.
    #[error("case `{case_id}` not found in organization `{org_id}`")]
    CaseNotFound {
        /// Organization ID.
        org_id: String,
        /// Case ID.
        case_id: String,
    },
    /// Binding coordinates `(integration_id, channel, thread)` are already attached to another case.
    #[error("binding `{binding_id}` conflicts with an existing binding in organization `{org_id}`")]
    DuplicateBinding {
        /// Organization ID.
        org_id: String,
        /// Binding ID or coordinate label.
        binding_id: String,
    },
}

/// Organization-isolated directory managing accounts, shared cases, participants, bindings,
/// and per-binding message copies while remaining orthogonal to [`IdentityLinker`].
#[derive(Clone, Debug, Default)]
pub struct ConversationDirectory {
    accounts: BTreeMap<(OrganizationId, String), AccountRecord>,
    cases: BTreeMap<(OrganizationId, String), ConversationCase>,
    binding_index: BTreeMap<(OrganizationId, IntegrationId, ChannelId, ThreadKey), String>,
}

impl ConversationDirectory {
    /// Create an empty conversation directory.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register or update an organization-scoped account record.
    ///
    /// # Errors
    /// Returns [`ConversationModelError::EmptyIdentifier`] if `account.account_id` is blank.
    pub fn upsert_account(&mut self, account: AccountRecord) -> Result<(), ConversationModelError> {
        if account.account_id.trim().is_empty() {
            return Err(ConversationModelError::EmptyIdentifier("account_id"));
        }
        self.accounts.insert(
            (account.org_id.clone(), account.account_id.clone()),
            account,
        );
        Ok(())
    }

    /// Open a new [`ConversationCase`] scoped strictly to `org_id`.
    ///
    /// One client account may own arbitrarily many independent cases inside the same organization.
    ///
    /// # Errors
    /// Returns an error if `case_id` / `client_account_id` is empty or the case already exists.
    pub fn create_case(
        &mut self,
        org_id: OrganizationId,
        case_id: impl Into<String>,
        client_account_id: impl Into<String>,
        subject: impl Into<String>,
    ) -> Result<&ConversationCase, ConversationModelError> {
        let case_id = case_id.into().trim().to_owned();
        let client_account_id = client_account_id.into().trim().to_owned();
        if case_id.is_empty() {
            return Err(ConversationModelError::EmptyIdentifier("case_id"));
        }
        if client_account_id.is_empty() {
            return Err(ConversationModelError::EmptyIdentifier("client_account_id"));
        }
        let key = (org_id.clone(), case_id.clone());
        if self.cases.contains_key(&key) {
            return Err(ConversationModelError::DuplicateCase {
                org_id: org_id.to_string(),
                case_id,
            });
        }
        let mut participants = BTreeMap::new();
        participants.insert(
            client_account_id.clone(),
            CaseParticipant {
                org_id: org_id.clone(),
                case_id: case_id.clone(),
                account_id: client_account_id.clone(),
                role: ParticipantRole::Client,
                access: ParticipantAccess::Active,
            },
        );
        let record = ConversationCase {
            org_id,
            case_id,
            client_account_id,
            subject: subject.into(),
            participants,
            bindings: BTreeMap::new(),
            copies: Vec::new(),
        };
        self.cases.insert(key.clone(), record);
        Ok(&self.cases[&key])
    }

    /// Look up one case strictly within `org_id`.
    #[must_use]
    pub fn case(&self, org_id: &OrganizationId, case_id: &str) -> Option<&ConversationCase> {
        self.cases.get(&(org_id.clone(), case_id.to_owned()))
    }

    /// List all cases belonging to `client_account_id` strictly within `org_id`.
    #[must_use]
    pub fn cases_for_client(
        &self,
        org_id: &OrganizationId,
        client_account_id: &str,
    ) -> Vec<&ConversationCase> {
        self.cases
            .iter()
            .filter(|((o, _), c)| o == org_id && c.client_account_id == client_account_id)
            .map(|(_, c)| c)
            .collect()
    }

    /// Add or update a participant on a case, rejecting cross-organization mismatches.
    ///
    /// # Errors
    /// Returns [`ConversationModelError::OrganizationMismatch`] or [`ConversationModelError::CaseNotFound`].
    pub fn upsert_participant(
        &mut self,
        org_id: &OrganizationId,
        participant: CaseParticipant,
    ) -> Result<(), ConversationModelError> {
        if &participant.org_id != org_id {
            return Err(ConversationModelError::OrganizationMismatch {
                expected: org_id.to_string(),
                got: participant.org_id.to_string(),
            });
        }
        let case = self
            .cases
            .get_mut(&(org_id.clone(), participant.case_id.clone()))
            .ok_or_else(|| ConversationModelError::CaseNotFound {
                org_id: org_id.to_string(),
                case_id: participant.case_id.clone(),
            })?;
        case.participants
            .insert(participant.account_id.clone(), participant);
        Ok(())
    }

    /// Revoke a participant's active access on a case without erasing historical records.
    ///
    /// # Errors
    /// Returns [`ConversationModelError::CaseNotFound`] if the case does not exist in `org_id`.
    pub fn revoke_participant(
        &mut self,
        org_id: &OrganizationId,
        case_id: &str,
        account_id: &str,
    ) -> Result<bool, ConversationModelError> {
        let case = self
            .cases
            .get_mut(&(org_id.clone(), case_id.to_owned()))
            .ok_or_else(|| ConversationModelError::CaseNotFound {
                org_id: org_id.to_string(),
                case_id: case_id.to_owned(),
            })?;
        if let Some(participant) = case.participants.get_mut(account_id) {
            participant.access = ParticipantAccess::Revoked;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Attach a [`ChatBinding`] to `(org_id, case_id)`.
    ///
    /// Supports attaching multiple distinct threads inside the same `(integration_id, channel)`
    /// to one case while preventing two cases from colliding on the exact same thread coordinate.
    ///
    /// # Errors
    /// Returns [`ConversationModelError::OrganizationMismatch`], [`ConversationModelError::CaseNotFound`],
    /// or [`ConversationModelError::DuplicateBinding`].
    pub fn attach_binding(
        &mut self,
        org_id: &OrganizationId,
        case_id: &str,
        binding: ChatBinding,
    ) -> Result<(), ConversationModelError> {
        if &binding.org_id != org_id {
            return Err(ConversationModelError::OrganizationMismatch {
                expected: org_id.to_string(),
                got: binding.org_id.to_string(),
            });
        }
        if binding.binding_id.trim().is_empty() {
            return Err(ConversationModelError::EmptyIdentifier("binding_id"));
        }
        let idx_key = (
            org_id.clone(),
            binding.integration_id.clone(),
            binding.channel.clone(),
            binding.thread.clone(),
        );
        if let Some(existing_case) = self.binding_index.get(&idx_key)
            && existing_case != case_id
        {
            return Err(ConversationModelError::DuplicateBinding {
                org_id: org_id.to_string(),
                binding_id: binding.binding_id,
            });
        }
        let case = self
            .cases
            .get_mut(&(org_id.clone(), case_id.to_owned()))
            .ok_or_else(|| ConversationModelError::CaseNotFound {
                org_id: org_id.to_string(),
                case_id: case_id.to_owned(),
            })?;
        case.bindings.insert(binding.binding_id.clone(), binding);
        self.binding_index.insert(idx_key, case_id.to_owned());
        Ok(())
    }

    /// Resolve which case inside `org_id` owns `(integration_id, channel, thread)`.
    #[must_use]
    pub fn find_case_by_binding(
        &self,
        org_id: &OrganizationId,
        integration_id: &IntegrationId,
        channel: &ChannelId,
        thread: &ThreadKey,
    ) -> Option<&ConversationCase> {
        let case_id = self.binding_index.get(&(
            org_id.clone(),
            integration_id.clone(),
            channel.clone(),
            thread.clone(),
        ))?;
        self.case(org_id, case_id)
    }

    /// Record or update a per-binding [`MessageCopy`] on `(org_id, case_id)`.
    ///
    /// # Errors
    /// Returns [`ConversationModelError::OrganizationMismatch`] or [`ConversationModelError::CaseNotFound`].
    pub fn record_copy(
        &mut self,
        org_id: &OrganizationId,
        copy: MessageCopy,
    ) -> Result<(), ConversationModelError> {
        if &copy.org_id != org_id {
            return Err(ConversationModelError::OrganizationMismatch {
                expected: org_id.to_string(),
                got: copy.org_id.to_string(),
            });
        }
        let case = self
            .cases
            .get_mut(&(org_id.clone(), copy.case_id.clone()))
            .ok_or_else(|| ConversationModelError::CaseNotFound {
                org_id: org_id.to_string(),
                case_id: copy.case_id.clone(),
            })?;
        if let Some(existing) = case
            .copies
            .iter_mut()
            .find(|c| c.message_id == copy.message_id && c.binding_id == copy.binding_id)
        {
            *existing = copy;
        } else {
            case.copies.push(copy);
        }
        Ok(())
    }
}
