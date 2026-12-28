//! Configurable Discord state cache and exact effective channel permission calculator.
//!
//! Provides:
//! - [`CacheResources`] bitmask controlling which Gateway resource classes are retained in memory
//! - [`InMemoryCache`] bounded `RwLock`-backed cache automatically updated from Gateway dispatches
//! - [`permissions`] implementing Discord's exact guild, channel overwrite, and role-hierarchy rules
//! - Optional `kv::KvCacheStore` (`feature = "storage"`) persisting guild/channel/member snapshots to
//!   any `relega-storage::KeyValueStore` (Redis, SQLite, PostgreSQL)

pub mod permissions;

use std::collections::VecDeque;
use std::ops::{BitAnd, BitOr, BitOrAssign};

use parking_lot::RwLock;
use relega_discord_types::{
    ChannelId, GatewayDispatchKind, GuildId, MessageId, Permissions, RoleId, UserId,
};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use permissions::{
    ChannelOverwrite, OverwriteKind, RoleSummary, calculate_channel_permissions,
    calculate_guild_permissions, can_manage_member, highest_role_position,
};

/// Bitmask selecting which Discord entities [`InMemoryCache`] stores.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CacheResources(u32);

impl CacheResources {
    /// Cache nothing.
    pub const NONE: Self = Self(0);
    /// Cache guild summaries (`GUILD_CREATE` / `GUILD_UPDATE` / `GUILD_DELETE`).
    pub const GUILDS: Self = Self(1 << 0);
    /// Cache guild and DM channels (`CHANNEL_CREATE` / `UPDATE` / `DELETE`).
    pub const CHANNELS: Self = Self(1 << 1);
    /// Cache guild roles (`GUILD_ROLE_CREATE` / `UPDATE` / `DELETE`).
    pub const ROLES: Self = Self(1 << 2);
    /// Cache guild member role sets (`GUILD_MEMBER_ADD` / `UPDATE` / `REMOVE`).
    pub const MEMBERS: Self = Self(1 << 3);
    /// Cache user profiles (`USER_UPDATE`, `MESSAGE_CREATE`, `GUILD_MEMBER_ADD`).
    pub const USERS: Self = Self(1 << 4);
    /// Cache active voice channel states (`VOICE_STATE_UPDATE`).
    pub const VOICE_STATES: Self = Self(1 << 5);
    /// Cache recent messages per channel (`MESSAGE_CREATE` / `UPDATE` / `DELETE`).
    pub const MESSAGES: Self = Self(1 << 6);

    /// Default lightweight resource mask (guilds, channels, roles, members, users, voice).
    pub const DEFAULT: Self = Self(
        Self::GUILDS.0
            | Self::CHANNELS.0
            | Self::ROLES.0
            | Self::MEMBERS.0
            | Self::USERS.0
            | Self::VOICE_STATES.0,
    );

    /// Every supported cache resource including bounded message history.
    pub const ALL: Self = Self(Self::DEFAULT.0 | Self::MESSAGES.0);

    /// Returns `true` when all bits in `other` are enabled.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

impl Default for CacheResources {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl BitOr for CacheResources {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for CacheResources {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for CacheResources {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

/// Memory bounds and resource filter for [`InMemoryCache`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheConfig {
    /// Resource classes retained by the cache.
    pub resources: CacheResources,
    /// Maximum cached messages retained per channel (default: 100).
    pub max_messages_per_channel: usize,
    /// Maximum cached users (default: 50,000).
    pub max_users: usize,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            resources: CacheResources::DEFAULT,
            max_messages_per_channel: 100,
            max_users: 50_000,
        }
    }
}

/// Cached Discord guild metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedGuild {
    /// Guild Snowflake ID.
    pub id: GuildId,
    /// Guild display name.
    pub name: String,
    /// Guild owner's User ID.
    pub owner_id: UserId,
}

/// Cached Discord channel metadata and permission overwrites.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedChannel {
    /// Channel Snowflake ID.
    pub id: ChannelId,
    /// Owning guild ID (`None` for DMs).
    pub guild_id: Option<GuildId>,
    /// Discord channel type code (`0` text, `2` voice, `11` public thread, etc.).
    pub kind: i64,
    /// Channel name (if present).
    pub name: Option<String>,
    /// Permission overwrites configured on this channel.
    pub permission_overwrites: Vec<ChannelOverwrite>,
}

/// Cached Discord guild member membership and role IDs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedMember {
    /// Guild ID.
    pub guild_id: GuildId,
    /// Member User ID.
    pub user_id: UserId,
    /// Optional guild-specific nickname.
    pub nick: Option<String>,
    /// Assigned role Snowflake IDs.
    pub roles: Vec<RoleId>,
}

/// Cached Discord user profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedUser {
    /// User Snowflake ID.
    pub id: UserId,
    /// Username.
    pub username: String,
    /// Global display name.
    pub global_name: Option<String>,
    /// Whether this account is a bot.
    pub bot: bool,
}

/// Cached member voice state inside a guild.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedVoiceState {
    /// Guild ID.
    pub guild_id: GuildId,
    /// Connected voice channel ID (`None` if disconnected).
    pub channel_id: Option<ChannelId>,
    /// User ID.
    pub user_id: UserId,
    /// Voice session ID.
    pub session_id: String,
    /// Self-muted flag.
    pub self_mute: bool,
    /// Self-deafened flag.
    pub self_deaf: bool,
}

/// Cached lightweight message entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedMessage {
    /// Message Snowflake ID.
    pub id: MessageId,
    /// Channel Snowflake ID.
    pub channel_id: ChannelId,
    /// Optional Guild ID.
    pub guild_id: Option<GuildId>,
    /// Author User ID.
    pub author_id: UserId,
    /// Message content text.
    pub content: String,
}

/// Read-only query interface over Discord cached state.
pub trait DiscordCache: Send + Sync {
    /// Look up a cached guild by ID.
    fn guild(&self, guild_id: GuildId) -> Option<CachedGuild>;
    /// Look up a cached channel by ID.
    fn channel(&self, channel_id: ChannelId) -> Option<CachedChannel>;
    /// Return all cached roles belonging to `guild_id`.
    fn guild_roles(&self, guild_id: GuildId) -> Vec<RoleSummary>;
    /// Look up a cached guild member.
    fn member(&self, guild_id: GuildId, user_id: UserId) -> Option<CachedMember>;
    /// Look up a cached user profile.
    fn user(&self, user_id: UserId) -> Option<CachedUser>;
    /// Look up a user's active voice state in `guild_id`.
    fn voice_state(&self, guild_id: GuildId, user_id: UserId) -> Option<CachedVoiceState>;
    /// Look up a cached message by channel and message ID.
    fn message(&self, channel_id: ChannelId, message_id: MessageId) -> Option<CachedMessage>;
    /// Compute effective channel permissions for `user_id` inside `channel_id`.
    fn effective_channel_permissions(
        &self,
        channel_id: ChannelId,
        user_id: UserId,
    ) -> Option<Permissions>;
    /// Ingest a Gateway v10 dispatch event to keep the cache up to date.
    fn apply_dispatch(&self, kind: &GatewayDispatchKind, data: &Value);
}

#[derive(Default)]
struct CacheInner {
    guilds: FxHashMap<GuildId, CachedGuild>,
    channels: FxHashMap<ChannelId, CachedChannel>,
    roles: FxHashMap<GuildId, FxHashMap<RoleId, RoleSummary>>,
    members: FxHashMap<(GuildId, UserId), CachedMember>,
    users: FxHashMap<UserId, CachedUser>,
    user_order: VecDeque<UserId>,
    voice_states: FxHashMap<(GuildId, UserId), CachedVoiceState>,
    messages: FxHashMap<ChannelId, VecDeque<CachedMessage>>,
}

/// Thread-safe, bounded in-memory Discord Gateway state cache.
pub struct InMemoryCache {
    config: CacheConfig,
    inner: RwLock<CacheInner>,
}

impl InMemoryCache {
    /// Construct a cache with the given [`CacheConfig`].
    #[must_use]
    pub fn new(config: CacheConfig) -> Self {
        Self {
            config,
            inner: RwLock::new(CacheInner::default()),
        }
    }

    /// Construct a cache using default resource settings.
    #[must_use]
    pub fn with_defaults() -> Self {
        Self::new(CacheConfig::default())
    }

    /// Insert or update a guild directly.
    pub fn upsert_guild(&self, guild: CachedGuild) {
        if self.config.resources.contains(CacheResources::GUILDS) {
            self.inner.write().guilds.insert(guild.id, guild);
        }
    }

    /// Insert or update a channel directly.
    pub fn upsert_channel(&self, channel: CachedChannel) {
        if self.config.resources.contains(CacheResources::CHANNELS) {
            self.inner.write().channels.insert(channel.id, channel);
        }
    }

    /// Insert or update a guild role directly.
    pub fn upsert_role(&self, guild_id: GuildId, role: RoleSummary) {
        if self.config.resources.contains(CacheResources::ROLES) {
            self.inner
                .write()
                .roles
                .entry(guild_id)
                .or_default()
                .insert(role.id, role);
        }
    }

    /// Insert or update a guild member directly.
    pub fn upsert_member(&self, member: CachedMember) {
        if self.config.resources.contains(CacheResources::MEMBERS) {
            self.inner
                .write()
                .members
                .insert((member.guild_id, member.user_id), member);
        }
    }

    fn insert_user_locked(&self, inner: &mut CacheInner, user: CachedUser) {
        if !self.config.resources.contains(CacheResources::USERS) || self.config.max_users == 0 {
            return;
        }
        let id = user.id;
        if inner.users.insert(id, user).is_none() {
            inner.user_order.push_back(id);
            while inner.users.len() > self.config.max_users {
                if let Some(evicted) = inner.user_order.pop_front() {
                    inner.users.remove(&evicted);
                } else {
                    break;
                }
            }
        }
    }
}

impl DiscordCache for InMemoryCache {
    fn guild(&self, guild_id: GuildId) -> Option<CachedGuild> {
        self.inner.read().guilds.get(&guild_id).cloned()
    }

    fn channel(&self, channel_id: ChannelId) -> Option<CachedChannel> {
        self.inner.read().channels.get(&channel_id).cloned()
    }

    fn guild_roles(&self, guild_id: GuildId) -> Vec<RoleSummary> {
        self.inner
            .read()
            .roles
            .get(&guild_id)
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }

    fn member(&self, guild_id: GuildId, user_id: UserId) -> Option<CachedMember> {
        self.inner.read().members.get(&(guild_id, user_id)).cloned()
    }

    fn user(&self, user_id: UserId) -> Option<CachedUser> {
        self.inner.read().users.get(&user_id).cloned()
    }

    fn voice_state(&self, guild_id: GuildId, user_id: UserId) -> Option<CachedVoiceState> {
        self.inner
            .read()
            .voice_states
            .get(&(guild_id, user_id))
            .cloned()
    }

    fn message(&self, channel_id: ChannelId, message_id: MessageId) -> Option<CachedMessage> {
        self.inner
            .read()
            .messages
            .get(&channel_id)
            .and_then(|q| q.iter().find(|m| m.id == message_id).cloned())
    }

    fn effective_channel_permissions(
        &self,
        channel_id: ChannelId,
        user_id: UserId,
    ) -> Option<Permissions> {
        let guard = self.inner.read();
        let channel = guard.channels.get(&channel_id)?;
        let guild_id = channel.guild_id?;
        let guild = guard.guilds.get(&guild_id)?;
        let member = guard.members.get(&(guild_id, user_id))?;
        let roles: Vec<RoleSummary> = guard
            .roles
            .get(&guild_id)
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        Some(calculate_channel_permissions(
            guild_id,
            guild.owner_id,
            user_id,
            &member.roles,
            &roles,
            &channel.permission_overwrites,
        ))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "handles all Gateway v10 cache mutation dispatch events cleanly in one place"
    )]
    fn apply_dispatch(&self, kind: &GatewayDispatchKind, data: &Value) {
        let mut inner = self.inner.write();
        match kind {
            GatewayDispatchKind::GuildCreate | GatewayDispatchKind::GuildUpdate => {
                let Some(guild_id) = parse_u64_id(data.get("id")).map(GuildId::new) else {
                    return;
                };
                if self.config.resources.contains(CacheResources::GUILDS) {
                    let name = data
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let owner_id =
                        parse_u64_id(data.get("owner_id")).map_or(UserId::new(0), UserId::new);
                    inner.guilds.insert(
                        guild_id,
                        CachedGuild {
                            id: guild_id,
                            name,
                            owner_id,
                        },
                    );
                }
                if self.config.resources.contains(CacheResources::ROLES)
                    && let Some(roles) = data.get("roles").and_then(Value::as_array)
                {
                    let slot = inner.roles.entry(guild_id).or_default();
                    for raw in roles {
                        if let Some(role) = parse_role(raw) {
                            slot.insert(role.id, role);
                        }
                    }
                }
                if self.config.resources.contains(CacheResources::CHANNELS)
                    && let Some(channels) = data.get("channels").and_then(Value::as_array)
                {
                    for raw in channels {
                        if let Some(mut ch) = parse_channel(raw) {
                            ch.guild_id = Some(guild_id);
                            inner.channels.insert(ch.id, ch);
                        }
                    }
                }
                if let Some(members) = data.get("members").and_then(Value::as_array) {
                    for raw in members {
                        if let Some(user) = raw.get("user").and_then(parse_user) {
                            let uid = user.id;
                            self.insert_user_locked(&mut inner, user);
                            if self.config.resources.contains(CacheResources::MEMBERS) {
                                let member = parse_member(guild_id, uid, raw);
                                inner.members.insert((guild_id, uid), member);
                            }
                        }
                    }
                }
            }
            GatewayDispatchKind::GuildDelete => {
                if let Some(guild_id) = parse_u64_id(data.get("id")).map(GuildId::new) {
                    inner.guilds.remove(&guild_id);
                    inner.roles.remove(&guild_id);
                    inner.channels.retain(|_, c| c.guild_id != Some(guild_id));
                    inner.members.retain(|(g, _), _| *g != guild_id);
                    inner.voice_states.retain(|(g, _), _| *g != guild_id);
                }
            }
            GatewayDispatchKind::ChannelCreate | GatewayDispatchKind::ChannelUpdate => {
                if self.config.resources.contains(CacheResources::CHANNELS)
                    && let Some(ch) = parse_channel(data)
                {
                    inner.channels.insert(ch.id, ch);
                }
            }
            GatewayDispatchKind::ChannelDelete => {
                if let Some(cid) = parse_u64_id(data.get("id")).map(ChannelId::new) {
                    inner.channels.remove(&cid);
                    inner.messages.remove(&cid);
                }
            }
            GatewayDispatchKind::GuildRoleCreate | GatewayDispatchKind::GuildRoleUpdate => {
                if self.config.resources.contains(CacheResources::ROLES)
                    && let Some(guild_id) = parse_u64_id(data.get("guild_id")).map(GuildId::new)
                    && let Some(role) = data.get("role").and_then(parse_role)
                {
                    inner
                        .roles
                        .entry(guild_id)
                        .or_default()
                        .insert(role.id, role);
                }
            }
            GatewayDispatchKind::GuildRoleDelete => {
                if let Some(guild_id) = parse_u64_id(data.get("guild_id")).map(GuildId::new)
                    && let Some(role_id) = parse_u64_id(data.get("role_id")).map(RoleId::new)
                    && let Some(slot) = inner.roles.get_mut(&guild_id)
                {
                    slot.remove(&role_id);
                }
            }
            GatewayDispatchKind::GuildMemberAdd | GatewayDispatchKind::GuildMemberUpdate => {
                if let Some(guild_id) = parse_u64_id(data.get("guild_id")).map(GuildId::new)
                    && let Some(user) = data.get("user").and_then(parse_user)
                {
                    let uid = user.id;
                    self.insert_user_locked(&mut inner, user);
                    if self.config.resources.contains(CacheResources::MEMBERS) {
                        let member = parse_member(guild_id, uid, data);
                        inner.members.insert((guild_id, uid), member);
                    }
                }
            }
            GatewayDispatchKind::GuildMemberRemove => {
                if let Some(guild_id) = parse_u64_id(data.get("guild_id")).map(GuildId::new)
                    && let Some(uid) = data
                        .get("user")
                        .and_then(|u| parse_u64_id(u.get("id")))
                        .map(UserId::new)
                {
                    inner.members.remove(&(guild_id, uid));
                }
            }
            GatewayDispatchKind::VoiceStateUpdate => {
                if self.config.resources.contains(CacheResources::VOICE_STATES)
                    && let Some(guild_id) = parse_u64_id(data.get("guild_id")).map(GuildId::new)
                    && let Some(user_id) = parse_u64_id(data.get("user_id")).map(UserId::new)
                {
                    let channel_id = parse_u64_id(data.get("channel_id")).map(ChannelId::new);
                    if channel_id.is_none() {
                        inner.voice_states.remove(&(guild_id, user_id));
                    } else {
                        inner.voice_states.insert(
                            (guild_id, user_id),
                            CachedVoiceState {
                                guild_id,
                                channel_id,
                                user_id,
                                session_id: data
                                    .get("session_id")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_owned(),
                                self_mute: data
                                    .get("self_mute")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false),
                                self_deaf: data
                                    .get("self_deaf")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false),
                            },
                        );
                    }
                }
            }
            GatewayDispatchKind::MessageCreate => {
                if let Some(author) = data.get("author").and_then(parse_user) {
                    let author_id = author.id;
                    self.insert_user_locked(&mut inner, author);
                    if self.config.resources.contains(CacheResources::MESSAGES)
                        && self.config.max_messages_per_channel > 0
                        && let Some(id) = parse_u64_id(data.get("id")).map(MessageId::new)
                        && let Some(channel_id) =
                            parse_u64_id(data.get("channel_id")).map(ChannelId::new)
                    {
                        let msg = CachedMessage {
                            id,
                            channel_id,
                            guild_id: parse_u64_id(data.get("guild_id")).map(GuildId::new),
                            author_id,
                            content: data
                                .get("content")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                        };
                        let queue = inner.messages.entry(channel_id).or_default();
                        queue.push_back(msg);
                        while queue.len() > self.config.max_messages_per_channel {
                            queue.pop_front();
                        }
                    }
                }
            }
            GatewayDispatchKind::MessageDelete => {
                if let Some(channel_id) = parse_u64_id(data.get("channel_id")).map(ChannelId::new)
                    && let Some(id) = parse_u64_id(data.get("id")).map(MessageId::new)
                    && let Some(queue) = inner.messages.get_mut(&channel_id)
                {
                    queue.retain(|m| m.id != id);
                }
            }
            _ => {}
        }
    }
}

fn parse_u64_id(val: Option<&Value>) -> Option<u64> {
    match val? {
        Value::String(s) => s.parse::<u64>().ok(),
        Value::Number(n) => n.as_u64(),
        _ => None,
    }
}

fn parse_permissions(val: Option<&Value>) -> Permissions {
    parse_u64_id(val).map_or(Permissions::EMPTY, Permissions::from_bits_retain)
}

fn parse_role(raw: &Value) -> Option<RoleSummary> {
    Some(RoleSummary {
        id: RoleId::new(parse_u64_id(raw.get("id"))?),
        position: raw.get("position").and_then(Value::as_i64).unwrap_or(0),
        permissions: parse_permissions(raw.get("permissions")),
    })
}

fn parse_channel(raw: &Value) -> Option<CachedChannel> {
    let id = ChannelId::new(parse_u64_id(raw.get("id"))?);
    let overwrites = raw
        .get("permission_overwrites")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|ow| {
                    let oid = parse_u64_id(ow.get("id"))?;
                    let kind = match ow.get("type").and_then(Value::as_i64)? {
                        0 => OverwriteKind::Role,
                        1 => OverwriteKind::Member,
                        _ => return None,
                    };
                    Some(ChannelOverwrite {
                        id: oid,
                        kind,
                        allow: parse_permissions(ow.get("allow")),
                        deny: parse_permissions(ow.get("deny")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(CachedChannel {
        id,
        guild_id: parse_u64_id(raw.get("guild_id")).map(GuildId::new),
        kind: raw.get("type").and_then(Value::as_i64).unwrap_or(0),
        name: raw.get("name").and_then(Value::as_str).map(str::to_owned),
        permission_overwrites: overwrites,
    })
}

fn parse_user(raw: &Value) -> Option<CachedUser> {
    Some(CachedUser {
        id: UserId::new(parse_u64_id(raw.get("id"))?),
        username: raw
            .get("username")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        global_name: raw
            .get("global_name")
            .and_then(Value::as_str)
            .map(str::to_owned),
        bot: raw.get("bot").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn parse_member(guild_id: GuildId, user_id: UserId, raw: &Value) -> CachedMember {
    let roles = raw
        .get("roles")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_u64_id(Some(v)).map(RoleId::new))
                .collect()
        })
        .unwrap_or_default();
    CachedMember {
        guild_id,
        user_id,
        nick: raw.get("nick").and_then(Value::as_str).map(str::to_owned),
        roles,
    }
}

/// Optional `KeyValueStore`-backed cache adapter (supports `relega-redis`, `relega-sqlite`, etc.).
#[cfg(feature = "storage")]
pub mod kv {
    use relega_discord_types::{ChannelId, GuildId};
    use relega_storage::{KeyValueStore, StorageError};
    use thiserror::Error;

    use crate::{CachedChannel, CachedGuild};

    /// Error returned by [`KvCacheStore`] operations.
    #[derive(Debug, Error)]
    pub enum KvCacheError {
        /// Underlying key-value backend error.
        #[error(transparent)]
        Storage(#[from] StorageError),
        /// JSON serialization/deserialization failure.
        #[error(transparent)]
        Json(#[from] serde_json::Error),
    }

    /// Persistent Discord guild/channel cache backed by any [`KeyValueStore`] (Redis, SQLite, Postgres).
    #[derive(Clone, Debug)]
    pub struct KvCacheStore<S> {
        store: S,
        prefix: String,
    }

    impl<S: KeyValueStore> KvCacheStore<S> {
        /// Wrap a [`KeyValueStore`] under a namespace prefix (e.g. `"discord:cache"`).
        #[must_use]
        pub fn new(store: S, prefix: impl Into<String>) -> Self {
            Self {
                store,
                prefix: prefix.into(),
            }
        }

        /// Persist a [`CachedGuild`].
        pub async fn put_guild(&self, guild: &CachedGuild) -> Result<(), KvCacheError> {
            let key = format!("{}:guild:{}", self.prefix, guild.id);
            let bytes = serde_json::to_vec(guild)?;
            let _ = self.store.set(&key, &bytes, None).await?;
            Ok(())
        }

        /// Load a [`CachedGuild`] by ID.
        pub async fn get_guild(
            &self,
            guild_id: GuildId,
        ) -> Result<Option<CachedGuild>, KvCacheError> {
            let key = format!("{}:guild:{guild_id}", self.prefix);
            let Some(bytes) = self.store.get(&key).await? else {
                return Ok(None);
            };
            Ok(Some(serde_json::from_slice(&bytes)?))
        }

        /// Persist a [`CachedChannel`].
        pub async fn put_channel(&self, channel: &CachedChannel) -> Result<(), KvCacheError> {
            let key = format!("{}:channel:{}", self.prefix, channel.id);
            let bytes = serde_json::to_vec(channel)?;
            let _ = self.store.set(&key, &bytes, None).await?;
            Ok(())
        }

        /// Load a [`CachedChannel`] by ID.
        pub async fn get_channel(
            &self,
            channel_id: ChannelId,
        ) -> Result<Option<CachedChannel>, KvCacheError> {
            let key = format!("{}:channel:{channel_id}", self.prefix);
            let Some(bytes) = self.store.get(&key).await? else {
                return Ok(None);
            };
            Ok(Some(serde_json::from_slice(&bytes)?))
        }
    }
}
