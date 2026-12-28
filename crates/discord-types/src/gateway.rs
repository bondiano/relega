//! Discord Gateway v10 wire envelope and core payload types.

use alloc::string::String;
use alloc::vec::Vec;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::GatewayIntents;
use crate::generated::gateway_info::{GatewayDispatchKind, GatewayOpcode};
use crate::snowflake::{ApplicationId, GuildId, UserId};

/// Wire envelope received from or sent to Discord Gateway v10.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GatewayPayload {
    /// Gateway opcode (`op`).
    pub op: u8,
    /// Optional event payload (`d`).
    #[serde(default)]
    pub d: Option<Value>,
    /// Monotonic dispatch sequence number (`s`, present only on `op == 0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s: Option<u64>,
    /// Dispatch event wire name (`t`, present only on `op == 0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t: Option<String>,
}

impl GatewayPayload {
    /// Decode the numeric opcode into a typed [`GatewayOpcode`].
    #[must_use]
    pub const fn opcode(&self) -> GatewayOpcode {
        GatewayOpcode::from_u8(self.op)
    }

    /// Decode the dispatch event name (`t`), when present.
    #[must_use]
    pub fn dispatch_kind(&self) -> Option<GatewayDispatchKind> {
        self.t.as_deref().map(GatewayDispatchKind::from_wire_name)
    }
}

/// `HELLO` (`op: 10`) payload received upon WebSocket open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayHello {
    /// Heartbeat interval in milliseconds.
    pub heartbeat_interval: u64,
}

/// Shard identifier `[shard_id, num_shards]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ShardId {
    /// Zero-based shard index.
    pub id: u32,
    /// Total number of shards for this bot.
    pub total: u32,
}

impl ShardId {
    /// Construct a single-shard configuration (`[0, 1]`).
    pub const SINGLE: Self = Self { id: 0, total: 1 };

    /// Construct a shard pair `(id, total)`, returning `None` when `total == 0` or `id >= total`.
    #[must_use]
    pub const fn try_new(id: u32, total: u32) -> Option<Self> {
        if total == 0 || id >= total {
            return None;
        }
        Some(Self { id, total })
    }

    /// Wire representation `[id, total]` expected by Discord `IDENTIFY`.
    #[must_use]
    pub const fn as_pair(self) -> [u32; 2] {
        [self.id, self.total]
    }
}

/// Connection properties sent inside `IDENTIFY` (`op: 2`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentifyProperties {
    /// Operating system name.
    pub os: String,
    /// Library/browser identifier.
    pub browser: String,
    /// Library/device identifier.
    pub device: String,
}

/// `IDENTIFY` (`op: 2`) payload sent by the client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayIdentify {
    /// Bot authentication token.
    pub token: String,
    /// Gateway intent bitmask.
    pub intents: GatewayIntents,
    /// Client environment properties.
    pub properties: IdentifyProperties,
    /// Optional `[shard_id, num_shards]` pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard: Option<[u32; 2]>,
    /// Optional large-guild offline member threshold (`50..=250`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub large_threshold: Option<u8>,
    /// Enable per-payload compression (distinct from transport `zlib-stream`/`zstd-stream`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compress: Option<bool>,
}

/// `RESUME` (`op: 6`) payload sent after a resumable disconnect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayResume {
    /// Bot authentication token.
    pub token: String,
    /// Session ID returned in the prior `READY` event.
    pub session_id: String,
    /// Last received dispatch sequence number.
    pub seq: u64,
}

/// Minimal `READY` dispatch payload fields needed by the Gateway state machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayReady {
    /// Negotiated Gateway protocol version (`10`).
    pub v: u8,
    /// Session identifier used for `RESUME`.
    pub session_id: String,
    /// Dedicated WSS endpoint to connect to when resuming this session.
    pub resume_gateway_url: String,
    /// Authenticated bot user summary.
    pub user: GatewayReadyUser,
    /// Partial application metadata.
    pub application: GatewayReadyApplication,
    /// Optional shard tuple `[id, total]`.
    #[serde(default)]
    pub shard: Option<[u32; 2]>,
    /// Initial unavailable guild placeholders.
    #[serde(default)]
    pub guilds: Vec<UnavailableGuild>,
}

/// Authenticated bot user summary in `READY`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayReadyUser {
    /// Bot user Snowflake ID.
    pub id: UserId,
    /// Bot username.
    pub username: String,
    /// Whether this account is a bot.
    #[serde(default)]
    pub bot: bool,
}

/// Partial application object in `READY`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayReadyApplication {
    /// Application Snowflake ID.
    pub id: ApplicationId,
    /// Application public flags bitfield.
    #[serde(default)]
    pub flags: u32,
}

/// Unavailable guild placeholder emitted in `READY` and `GUILD_DELETE`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnavailableGuild {
    /// Guild Snowflake ID.
    pub id: GuildId,
    /// `true` when the guild is temporarily unavailable due to an outage.
    #[serde(default)]
    pub unavailable: bool,
}
