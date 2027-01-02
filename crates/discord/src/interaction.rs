//! Typed Discord Interaction envelope, ACK lifecycle state, and `!Sync` permission [`Grant`].

use std::cell::Cell;
use std::marker::PhantomData;
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, Ordering};

use relega_discord_types::{
    ApplicationId, ChannelId, GuildId, InteractionId, MessageId, Permissions, RoleId, Snowflake,
    UserId,
};
use serde_json::Value;
use thiserror::Error;

use crate::entitlements::EntitlementInfo;

/// Discord interaction category (`Interaction.type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InteractionKind {
    /// Health probe (`1`).
    Ping = 1,
    /// Slash or Context Menu command (`2`).
    ApplicationCommand = 2,
    /// Button or Select Menu interaction (`3`).
    MessageComponent = 3,
    /// Slash command option autocomplete (`4`).
    ApplicationCommandAutocomplete = 4,
    /// Modal dialog submission (`5`).
    ModalSubmit = 5,
}

impl InteractionKind {
    /// Parse from Discord numeric `type`.
    #[must_use]
    pub const fn from_u64(raw: u64) -> Option<Self> {
        match raw {
            1 => Some(Self::Ping),
            2 => Some(Self::ApplicationCommand),
            3 => Some(Self::MessageComponent),
            4 => Some(Self::ApplicationCommandAutocomplete),
            5 => Some(Self::ModalSubmit),
            _ => None,
        }
    }
}

/// Lifecycle state of an interaction's mandatory 3-second acknowledgement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AckState {
    /// Not yet acknowledged (must ACK within 3,000ms).
    #[default]
    Pending,
    /// Deferred ("thinking..." or deferred component update); reply via original-message edit.
    Deferred {
        /// Whether the deferred response was marked ephemeral.
        ephemeral: bool,
    },
    /// Initial response already sent; further replies use webhook follow-ups.
    Responded,
    /// An initial callback left the process but transport or 5xx failure prevented receiving an
    /// authoritative HTTP receipt. No second initial callback may be issued.
    Unknown {
        /// Visibility requested on the ambiguous initial callback.
        ephemeral: bool,
    },
}

impl AckState {
    /// Returns `true` when no initial interaction response has been attempted yet.
    #[must_use]
    pub const fn is_pending(self) -> bool {
        matches!(self, Self::Pending)
    }

    /// Returns `true` when the initial callback outcome is ambiguous due to a lost HTTP receipt.
    #[must_use]
    pub const fn is_unknown(self) -> bool {
        matches!(self, Self::Unknown { .. })
    }
}

/// Immutable point-in-time snapshot of [`InteractionAckMetrics`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InteractionAckMetricsSnapshot {
    /// Number of wire-level `CreateInteractionResponse` requests attempted (`<= 1` per interaction).
    pub initial_responses_attempted: u64,
    /// Number of auto-defer callbacks confirmed by Discord.
    pub auto_defers_sent: u64,
    /// Number of interactions whose initial acknowledgement missed Discord's 3,000ms deadline.
    pub missed_deadlines: u64,
    /// Number of initial callbacks that ended in [`AckState::Unknown`] due to lost HTTP receipts.
    pub unknown_acks: u64,
    /// Number of private replies routed to an ephemeral follow-up to prevent leaking onto a public defer.
    pub privacy_preserved_followups: u64,
}

/// Thread-safe counters tracking Discord interaction ACK races, deadlines, and privacy fallbacks.
#[derive(Debug, Default)]
pub struct InteractionAckMetrics {
    initial_responses_attempted: AtomicU64,
    auto_defers_sent: AtomicU64,
    missed_deadlines: AtomicU64,
    unknown_acks: AtomicU64,
    privacy_preserved_followups: AtomicU64,
}

impl InteractionAckMetrics {
    /// Construct a fresh zeroed metrics collector.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            initial_responses_attempted: AtomicU64::new(0),
            auto_defers_sent: AtomicU64::new(0),
            missed_deadlines: AtomicU64::new(0),
            unknown_acks: AtomicU64::new(0),
            privacy_preserved_followups: AtomicU64::new(0),
        }
    }

    pub(crate) fn record_initial_response_attempt(&self) {
        self.initial_responses_attempted
            .fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn record_auto_defer_sent(&self) {
        self.auto_defers_sent.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn record_missed_deadline(&self) {
        self.missed_deadlines.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn record_unknown_ack(&self) {
        self.unknown_acks.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn record_privacy_preserved_followup(&self) {
        self.privacy_preserved_followups
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Capture an immutable [`InteractionAckMetricsSnapshot`].
    #[must_use]
    pub fn snapshot(&self) -> InteractionAckMetricsSnapshot {
        InteractionAckMetricsSnapshot {
            initial_responses_attempted: self.initial_responses_attempted.load(Ordering::Relaxed),
            auto_defers_sent: self.auto_defers_sent.load(Ordering::Relaxed),
            missed_deadlines: self.missed_deadlines.load(Ordering::Relaxed),
            unknown_acks: self.unknown_acks.load(Ordering::Relaxed),
            privacy_preserved_followups: self.privacy_preserved_followups.load(Ordering::Relaxed),
        }
    }
}

/// Error returned when a user lacks required Discord [`Permissions`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("missing required Discord permissions (required: {required:?}, actual: {actual:?})")]
pub struct MissingPermission {
    /// Required permission bitmask.
    pub required: Permissions,
    /// Effective permissions held by the invoking user.
    pub actual: Permissions,
}

/// Non-`Sync` capability token proving that the invoking member satisfied an authorization
/// predicate `P` (default: Discord [`Permissions`], or monetization [`crate::entitlements::Entitled<S>`]).
///
/// Because `Grant<P>` is `!Sync`, it stays scoped to the current interaction handler turn and
/// cannot be stashed in global state.
#[derive(Debug)]
pub struct Grant<P = Permissions> {
    proof: P,
    _not_sync: PhantomData<Cell<()>>,
}

impl<P> Grant<P> {
    pub(crate) const fn from_proof(proof: P) -> Self {
        Self {
            proof,
            _not_sync: PhantomData,
        }
    }

    /// Borrow the underlying verified authorization proof.
    #[must_use]
    pub const fn proof(&self) -> &P {
        &self.proof
    }
}

impl<P> Deref for Grant<P> {
    type Target = P;

    fn deref(&self) -> &Self::Target {
        &self.proof
    }
}

impl Grant<Permissions> {
    /// Mint a [`Grant`] after verifying `actual.satisfies(required)`.
    pub const fn check(
        actual: Permissions,
        required: Permissions,
    ) -> Result<Self, MissingPermission> {
        if actual.satisfies(required) {
            Ok(Self::from_proof(required))
        } else {
            Err(MissingPermission { required, actual })
        }
    }

    /// Return the permission bits verified by this token.
    #[must_use]
    pub const fn permissions(&self) -> Permissions {
        self.proof
    }
}

/// Normalized Discord `INTERACTION_CREATE` envelope parsed from Gateway or HTTP Interactions JSON.
#[derive(Clone, Debug, PartialEq)]
pub struct InteractionEnvelope {
    /// Interaction Snowflake ID.
    pub id: InteractionId,
    /// Target Discord Application ID.
    pub application_id: ApplicationId,
    /// Interaction kind (`ApplicationCommand`, `MessageComponent`, `Autocomplete`, `ModalSubmit`).
    pub kind: InteractionKind,
    /// Ephemeral 15-minute interaction response token.
    pub token: String,
    /// Originating guild ID (`None` in DMs / private channels).
    pub guild_id: Option<GuildId>,
    /// Originating channel ID.
    pub channel_id: Option<ChannelId>,
    /// Invoking user ID.
    pub user_id: UserId,
    /// Invoking username.
    pub username: String,
    /// Whether the invoking user is a bot.
    pub user_is_bot: bool,
    /// Invoking user's Discord client locale (e.g. `"ru"`, `"en-US"`).
    pub locale: Option<String>,
    /// Guild's preferred locale (when inside a guild).
    pub guild_locale: Option<String>,
    /// Invoking member's effective permissions in the channel (as sent by Discord).
    pub member_permissions: Permissions,
    /// Invoking member's assigned role IDs (when inside a guild).
    pub member_roles: Vec<RoleId>,
    /// Original message ID for component interactions.
    pub message_id: Option<MessageId>,
    /// Active Discord monetization entitlements attached directly by Discord to this interaction.
    pub entitlements: Vec<EntitlementInfo>,
    /// Raw interaction `data` JSON object.
    pub data: Value,
}

impl InteractionEnvelope {
    /// Parse an incoming Discord `INTERACTION_CREATE` JSON object.
    #[must_use]
    pub fn from_json(raw: &Value) -> Option<Self> {
        let kind = InteractionKind::from_u64(raw.get("type")?.as_u64()?)?;
        let id = parse_sf(raw.get("id"))?.into();
        let application_id = parse_sf(raw.get("application_id"))?.into();
        let token = raw
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let guild_id = parse_sf(raw.get("guild_id")).map(GuildId::from);
        let channel_id = parse_sf(raw.get("channel_id"))
            .or_else(|| raw.get("channel").and_then(|c| parse_sf(c.get("id"))))
            .map(ChannelId::from);
        let user_obj = raw
            .get("member")
            .and_then(|m| m.get("user"))
            .or_else(|| raw.get("user"));
        let user_id = user_obj
            .and_then(|u| parse_sf(u.get("id")))
            .map_or(UserId::new(0), UserId::from);
        let username = user_obj
            .and_then(|u| u.get("username"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let user_is_bot = user_obj
            .and_then(|u| u.get("bot"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let locale = raw.get("locale").and_then(Value::as_str).map(str::to_owned);
        let guild_locale = raw
            .get("guild_locale")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let member_permissions = raw
            .get("member")
            .and_then(|m| parse_u64(m.get("permissions")))
            .map_or(Permissions::EMPTY, Permissions::from_bits_retain);
        let member_roles = raw
            .get("member")
            .and_then(|m| m.get("roles"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| parse_sf(Some(v)).map(RoleId::from))
                    .collect()
            })
            .unwrap_or_default();
        let message_id = raw
            .get("message")
            .and_then(|m| parse_sf(m.get("id")))
            .map(MessageId::from);
        let entitlements = raw
            .get("entitlements")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(EntitlementInfo::from_json).collect())
            .unwrap_or_default();
        let data = raw.get("data").cloned().unwrap_or(Value::Null);

        Some(Self {
            id,
            application_id,
            kind,
            token,
            guild_id,
            channel_id,
            user_id,
            username,
            user_is_bot,
            locale,
            guild_locale,
            member_permissions,
            member_roles,
            message_id,
            entitlements,
            data,
        })
    }

    /// Return the command name (`data.name`) for `ApplicationCommand` / `Autocomplete`.
    #[must_use]
    pub fn command_name(&self) -> Option<&str> {
        self.data.get("name").and_then(Value::as_str)
    }

    /// Return the command type (`1` `ChatInput`, `2` User, `3` Message).
    #[must_use]
    pub fn command_type(&self) -> u8 {
        self.data
            .get("type")
            .and_then(Value::as_u64)
            .and_then(|n| u8::try_from(n).ok())
            .unwrap_or(1)
    }

    /// Return the target entity Snowflake ID for User/Message context menu commands.
    #[must_use]
    pub fn target_id(&self) -> Option<Snowflake> {
        parse_sf(self.data.get("target_id"))
    }

    /// Return raw `data.options` slice for slash commands and autocomplete.
    #[must_use]
    pub fn options(&self) -> &[Value] {
        self.data
            .get("options")
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    /// Return the `custom_id` for `MessageComponent` or `ModalSubmit` interactions.
    #[must_use]
    pub fn custom_id(&self) -> Option<&str> {
        self.data.get("custom_id").and_then(Value::as_str)
    }

    /// Return selected values (`data.values`) for select menu interactions.
    #[must_use]
    pub fn selected_values(&self) -> Vec<&str> {
        self.data
            .get("values")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    }

    /// Return submitted `data.components` slice for `ModalSubmit` interactions.
    #[must_use]
    pub fn modal_components(&self) -> &[Value] {
        self.data
            .get("components")
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    /// Return the currently focused `(option_name, typed_value)` during `Autocomplete`.
    #[must_use]
    pub fn focused_autocomplete_option(&self) -> Option<(&str, String)> {
        for opt in self.options() {
            if opt.get("focused").and_then(Value::as_bool) == Some(true) {
                let name = opt.get("name").and_then(Value::as_str)?;
                let val = match opt.get("value") {
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => String::new(),
                };
                return Some((name, val));
            }
        }
        None
    }
}

fn parse_u64(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::String(s) => s.parse::<u64>().ok(),
        Value::Number(n) => n.as_u64(),
        _ => None,
    }
}

fn parse_sf(v: Option<&Value>) -> Option<Snowflake> {
    parse_u64(v).map(Snowflake::new)
}
