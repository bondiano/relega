//! Exact Discord guild, channel, and role-hierarchy permission calculation.
//!
//! Follows the official Discord permission resolution algorithm:
//! 1. Guild owner receives [`Permissions::all()`].
//! 2. Compute base guild permissions by OR-ing `@everyone` (`role.id == guild_id`) with every
//!    role assigned to the member.
//! 3. If base permissions include [`Permissions::ADMINISTRATOR`], return [`Permissions::all()`].
//! 4. Apply channel overwrites in precedence order:
//!    - `@everyone` overwrite (`deny`, then `allow`)
//!    - Union of all member role overwrites (`deny`, then `allow`)
//!    - Member-specific overwrite (`deny`, then `allow`)

use relega_discord_types::{GuildId, Permissions, RoleId, UserId};
use serde::{Deserialize, Serialize};

/// Target kind of a Discord channel permission overwrite (`0` = Role, `1` = Member).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OverwriteKind {
    /// Role overwrite (`type == 0`).
    Role,
    /// Member overwrite (`type == 1`).
    Member,
}

/// Single channel permission overwrite entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelOverwrite {
    /// Role ID or User ID depending on `kind`.
    pub id: u64,
    /// Overwrite target type.
    pub kind: OverwriteKind,
    /// Explicitly allowed permission bits.
    pub allow: Permissions,
    /// Explicitly denied permission bits.
    pub deny: Permissions,
}

/// Role permission and hierarchy summary used by the permission calculator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleSummary {
    /// Role Snowflake ID (`id == guild_id` denotes `@everyone`).
    pub id: RoleId,
    /// Role position in the guild hierarchy (higher = more privileged).
    pub position: i64,
    /// Base guild permissions granted by this role.
    pub permissions: Permissions,
}

/// Compute base guild-level permissions for a member (ignoring channel overwrites).
#[must_use]
pub fn calculate_guild_permissions(
    guild_id: GuildId,
    guild_owner_id: UserId,
    member_id: UserId,
    member_roles: &[RoleId],
    guild_roles: &[RoleSummary],
) -> Permissions {
    if member_id == guild_owner_id {
        return Permissions::all();
    }
    let everyone_id = RoleId::new(guild_id.get());
    let mut perms = Permissions::EMPTY;
    for role in guild_roles {
        if role.id == everyone_id || member_roles.contains(&role.id) {
            perms |= role.permissions;
        }
    }
    if perms.contains(Permissions::ADMINISTRATOR) {
        return Permissions::all();
    }
    perms
}

/// Compute effective permissions for a member inside a specific guild channel.
#[must_use]
pub fn calculate_channel_permissions(
    guild_id: GuildId,
    guild_owner_id: UserId,
    member_id: UserId,
    member_roles: &[RoleId],
    guild_roles: &[RoleSummary],
    overwrites: &[ChannelOverwrite],
) -> Permissions {
    let base = calculate_guild_permissions(
        guild_id,
        guild_owner_id,
        member_id,
        member_roles,
        guild_roles,
    );
    if base.contains(Permissions::ADMINISTRATOR) {
        return Permissions::all();
    }

    let mut perms = base;

    // 1. Apply @everyone channel overwrite.
    if let Some(everyone) = overwrites
        .iter()
        .find(|ow| ow.kind == OverwriteKind::Role && ow.id == guild_id.get())
    {
        perms = perms.difference(everyone.deny).union(everyone.allow);
    }

    // 2. Apply union of member role overwrites (all denies first, then all allows).
    let mut role_deny = Permissions::EMPTY;
    let mut role_allow = Permissions::EMPTY;
    for ow in overwrites {
        if ow.kind == OverwriteKind::Role && member_roles.contains(&RoleId::new(ow.id)) {
            role_deny |= ow.deny;
            role_allow |= ow.allow;
        }
    }
    perms = perms.difference(role_deny).union(role_allow);

    // 3. Apply member-specific overwrite last.
    if let Some(member_ow) = overwrites
        .iter()
        .find(|ow| ow.kind == OverwriteKind::Member && ow.id == member_id.get())
    {
        perms = perms.difference(member_ow.deny).union(member_ow.allow);
    }

    // Without VIEW_CHANNEL, channel-scoped message/voice permissions are ineffective.
    if !perms.contains(Permissions::VIEW_CHANNEL) {
        return Permissions::EMPTY;
    }

    perms
}

/// Return the highest role hierarchy position held by `member_roles` (with `@everyone` = 0).
#[must_use]
pub fn highest_role_position(member_roles: &[RoleId], guild_roles: &[RoleSummary]) -> i64 {
    guild_roles
        .iter()
        .filter(|r| member_roles.contains(&r.id))
        .map(|r| r.position)
        .max()
        .unwrap_or(0)
}

/// Determine whether `actor_id` outranks `target_id` under Discord's role hierarchy rules
/// (required before kicking, banning, muting, or modifying roles of `target_id`).
#[must_use]
pub fn can_manage_member(
    guild_owner_id: UserId,
    actor_id: UserId,
    actor_roles: &[RoleId],
    target_id: UserId,
    target_roles: &[RoleId],
    guild_roles: &[RoleSummary],
) -> bool {
    if target_id == guild_owner_id || actor_id == target_id {
        return false;
    }
    if actor_id == guild_owner_id {
        return true;
    }
    highest_role_position(actor_roles, guild_roles)
        > highest_role_position(target_roles, guild_roles)
}
