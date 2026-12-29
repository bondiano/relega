//! Discord Monetization & Entitlements: typed [`Sku`], unforgeable `!Sync`
//! `Grant<Entitled<S>>`, in-memory [`EntitlementCache`] synced with
//! `ENTITLEMENT_CREATE` / `ENTITLEMENT_UPDATE` / `ENTITLEMENT_DELETE`, and REST fallback.

use std::collections::HashMap;
use std::marker::PhantomData;

use parking_lot::RwLock;
use relega_discord_types::models::EntitlementResponse;
use relega_discord_types::{ApplicationId, EntitlementId, GuildId, Snowflake, UserId};
use serde_json::Value;
use thiserror::Error;

use crate::interaction::Grant;

/// Discord Monetization SKU Snowflake ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SkuId(pub u64);

impl SkuId {
    /// Construct a typed [`SkuId`].
    #[must_use]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// Raw numeric Snowflake value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl From<Snowflake> for SkuId {
    fn from(value: Snowflake) -> Self {
        Self(value.get())
    }
}

impl From<SkuId> for Snowflake {
    fn from(value: SkuId) -> Self {
        Self::new(value.0)
    }
}

/// Compile-time marker trait identifying one paid Discord Application SKU.
///
/// Implement on a zero-sized marker struct to gate commands with `Grant<Entitled<ProPlan>>`.
pub trait Sku: Send + Sync + 'static {
    /// Discord SKU Snowflake ID from the Developer Portal.
    const SKU_ID: u64;

    /// Typed [`SkuId`] helper.
    #[must_use]
    fn sku_id() -> SkuId {
        SkuId(Self::SKU_ID)
    }
}

/// Normalized Discord entitlement record parsed from `InteractionEnvelope.entitlements`,
/// Gateway `ENTITLEMENT_*` events, or `GET /applications/{app}/entitlements`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntitlementInfo {
    /// Entitlement Snowflake ID.
    pub id: EntitlementId,
    /// Entitled SKU Snowflake ID.
    pub sku_id: SkuId,
    /// Owning application ID.
    pub application_id: ApplicationId,
    /// Entitled user ID (`None` for guild-only subscriptions if omitted).
    pub user_id: Option<UserId>,
    /// Entitled guild ID (for guild subscriptions).
    pub guild_id: Option<GuildId>,
    /// Whether this entitlement has been deleted / revoked.
    pub deleted: bool,
    /// Whether a consumable SKU has already been consumed.
    pub consumed: bool,
    /// Optional ISO-8601 activation timestamp.
    pub starts_at: Option<String>,
    /// Optional ISO-8601 expiration timestamp.
    pub ends_at: Option<String>,
}

impl EntitlementInfo {
    /// Parse an [`EntitlementInfo`] from Discord Gateway or Interaction JSON.
    #[must_use]
    pub fn from_json(raw: &Value) -> Option<Self> {
        let id = EntitlementId::from(parse_sf(raw.get("id"))?);
        let sku_id = SkuId::from(parse_sf(raw.get("sku_id"))?);
        let application_id = ApplicationId::from(parse_sf(raw.get("application_id"))?);
        let user_id = parse_sf(raw.get("user_id")).map(UserId::from);
        let guild_id = parse_sf(raw.get("guild_id")).map(GuildId::from);
        let deleted = raw.get("deleted").and_then(Value::as_bool).unwrap_or(false);
        let consumed = raw
            .get("consumed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let starts_at = raw
            .get("starts_at")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let ends_at = raw
            .get("ends_at")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Some(Self {
            id,
            sku_id,
            application_id,
            user_id,
            guild_id,
            deleted,
            consumed,
            starts_at,
            ends_at,
        })
    }

    /// Convert from a generated REST [`EntitlementResponse`].
    #[must_use]
    pub fn from_response(resp: &EntitlementResponse) -> Self {
        Self {
            id: EntitlementId::from(resp.id),
            sku_id: SkuId::from(resp.sku_id),
            application_id: ApplicationId::from(resp.application_id),
            user_id: Some(UserId::from(resp.user_id)),
            guild_id: resp.guild_id.map(GuildId::from),
            deleted: resp.deleted,
            consumed: resp.consumed.unwrap_or(false),
            starts_at: resp.starts_at.clone(),
            ends_at: resp.ends_at.clone(),
        }
    }

    /// Returns `true` when this entitlement is neither deleted nor consumed and matches
    /// `(sku_id, user_id, guild_id)`.
    #[must_use]
    pub fn is_active_for(&self, sku_id: SkuId, user_id: UserId, guild_id: Option<GuildId>) -> bool {
        if self.deleted || self.consumed || self.sku_id != sku_id {
            return false;
        }
        let user_ok = self.user_id == Some(user_id);
        let guild_ok = self.guild_id.is_some() && self.guild_id == guild_id;
        user_ok || guild_ok
    }
}

/// Unforgeable authorization proof that the invoking user or guild holds an active
/// entitlement for SKU `S`. Always wrapped in a turn-scoped `!Sync` [`Grant<Entitled<S>>`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entitled<S: Sku> {
    info: EntitlementInfo,
    _sku: PhantomData<fn() -> S>,
}

impl<S: Sku> Entitled<S> {
    pub(crate) const fn new(info: EntitlementInfo) -> Self {
        Self {
            info,
            _sku: PhantomData,
        }
    }

    /// Borrow the verified [`EntitlementInfo`] that backed this grant.
    #[must_use]
    pub const fn entitlement(&self) -> &EntitlementInfo {
        &self.info
    }

    /// Verified [`SkuId`].
    #[must_use]
    pub const fn sku_id(&self) -> SkuId {
        self.info.sku_id
    }
}

/// Error returned when a user or guild does not possess an active entitlement for `sku_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("missing active Discord entitlement for SKU {} (user {})", sku_id.get(), user_id.get())]
pub struct MissingEntitlement {
    /// Required Discord SKU ID.
    pub sku_id: SkuId,
    /// Invoking Discord user ID.
    pub user_id: UserId,
    /// Originating guild ID, if any.
    pub guild_id: Option<GuildId>,
}

/// Thread-safe cache of live Discord monetization entitlements populated from Gateway
/// `ENTITLEMENT_CREATE` / `ENTITLEMENT_UPDATE` / `ENTITLEMENT_DELETE` events and REST queries.
#[derive(Debug, Default)]
pub struct EntitlementCache {
    by_id: RwLock<HashMap<EntitlementId, EntitlementInfo>>,
}

impl EntitlementCache {
    /// Construct an empty [`EntitlementCache`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert or update an entitlement record (used on `ENTITLEMENT_CREATE`,
    /// `ENTITLEMENT_UPDATE`, and REST `GetEntitlements` fills).
    pub fn upsert(&self, info: EntitlementInfo) {
        let mut guard = self.by_id.write();
        if info.deleted {
            let _ = guard.remove(&info.id);
        } else {
            let _ = guard.insert(info.id, info);
        }
    }

    /// Mark an entitlement deleted / removed (used on `ENTITLEMENT_DELETE`).
    pub fn remove(&self, id: EntitlementId) {
        let _ = self.by_id.write().remove(&id);
    }

    /// Look up an active entitlement matching `(sku_id, user_id, guild_id)`.
    #[must_use]
    pub fn find_active(
        &self,
        sku_id: SkuId,
        user_id: UserId,
        guild_id: Option<GuildId>,
    ) -> Option<EntitlementInfo> {
        self.by_id
            .read()
            .values()
            .find(|e| e.is_active_for(sku_id, user_id, guild_id))
            .cloned()
    }

    /// Total number of cached active entitlements.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_id.read().len()
    }

    /// Returns `true` when no active entitlements are cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_id.read().is_empty()
    }
}

/// Check `interaction_entitlements` and `cache` for an active entitlement matching `S`,
/// minting a turn-scoped `!Sync` [`Grant<Entitled<S>>`] on match.
pub fn check_entitlement<S: Sku>(
    interaction_entitlements: &[EntitlementInfo],
    cache: &EntitlementCache,
    user_id: UserId,
    guild_id: Option<GuildId>,
) -> Result<Grant<Entitled<S>>, MissingEntitlement> {
    let sku_id = S::sku_id();
    if let Some(found) = interaction_entitlements
        .iter()
        .find(|e| e.is_active_for(sku_id, user_id, guild_id))
    {
        return Ok(Grant::from_proof(Entitled::new(found.clone())));
    }
    if let Some(found) = cache.find_active(sku_id, user_id, guild_id) {
        return Ok(Grant::from_proof(Entitled::new(found)));
    }
    Err(MissingEntitlement {
        sku_id,
        user_id,
        guild_id,
    })
}

fn parse_sf(v: Option<&Value>) -> Option<Snowflake> {
    match v? {
        Value::String(s) => s.parse::<u64>().ok().map(Snowflake::new),
        Value::Number(n) => n.as_u64().map(Snowflake::new),
        _ => None,
    }
}
