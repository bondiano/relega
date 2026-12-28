//! Tests for Discord permission resolution, role hierarchy, and Gateway dispatch caching.

use pretty_assertions::assert_eq;
use relega_discord_cache::{
    CacheConfig, CacheResources, ChannelOverwrite, DiscordCache, InMemoryCache, OverwriteKind,
    RoleSummary, calculate_channel_permissions, can_manage_member,
};
use relega_discord_types::{
    ChannelId, GatewayDispatchKind, GuildId, MessageId, Permissions, RoleId, UserId,
};
use serde_json::json;

#[test]
fn permission_calculator_follows_official_discord_precedence_rules() {
    let guild = GuildId::new(100);
    let owner = UserId::new(1);
    let admin = UserId::new(2);
    let mod_user = UserId::new(3);
    let regular = UserId::new(4);

    let roles = vec![
        RoleSummary {
            id: RoleId::new(100), // @everyone
            position: 0,
            permissions: Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES,
        },
        RoleSummary {
            id: RoleId::new(200), // Moderator
            position: 5,
            permissions: Permissions::MANAGE_MESSAGES | Permissions::KICK_MEMBERS,
        },
        RoleSummary {
            id: RoleId::new(300), // Admin
            position: 10,
            permissions: Permissions::ADMINISTRATOR,
        },
    ];

    let overwrites = vec![
        // @everyone denied SEND_MESSAGES in announcements channel
        ChannelOverwrite {
            id: 100,
            kind: OverwriteKind::Role,
            allow: Permissions::EMPTY,
            deny: Permissions::SEND_MESSAGES,
        },
        // Moderator role allowed SEND_MESSAGES
        ChannelOverwrite {
            id: 200,
            kind: OverwriteKind::Role,
            allow: Permissions::SEND_MESSAGES,
            deny: Permissions::EMPTY,
        },
        // Specific member override denies SEND_MESSAGES for mod_user
        ChannelOverwrite {
            id: 3,
            kind: OverwriteKind::Member,
            allow: Permissions::EMPTY,
            deny: Permissions::SEND_MESSAGES,
        },
    ];

    // Owner always gets ALL
    assert_eq!(
        calculate_channel_permissions(guild, owner, owner, &[], &roles, &overwrites),
        Permissions::all()
    );
    // Administrator bypasses all channel overwrites
    assert_eq!(
        calculate_channel_permissions(
            guild,
            owner,
            admin,
            &[RoleId::new(300)],
            &roles,
            &overwrites
        ),
        Permissions::all()
    );
    // Regular user inherits @everyone minus SEND_MESSAGES
    let reg_perms = calculate_channel_permissions(guild, owner, regular, &[], &roles, &overwrites);
    assert!(reg_perms.contains(Permissions::VIEW_CHANNEL));
    assert!(!reg_perms.contains(Permissions::SEND_MESSAGES));

    // Member overwrite takes precedence over role allow
    let mod_perms = calculate_channel_permissions(
        guild,
        owner,
        mod_user,
        &[RoleId::new(200)],
        &roles,
        &overwrites,
    );
    assert!(mod_perms.contains(Permissions::MANAGE_MESSAGES));
    assert!(!mod_perms.contains(Permissions::SEND_MESSAGES));

    // Role hierarchy checks
    assert!(can_manage_member(
        owner,
        admin,
        &[RoleId::new(300)],
        mod_user,
        &[RoleId::new(200)],
        &roles
    ));
    assert!(!can_manage_member(
        owner,
        mod_user,
        &[RoleId::new(200)],
        admin,
        &[RoleId::new(300)],
        &roles
    ));
    assert!(!can_manage_member(
        owner,
        admin,
        &[RoleId::new(300)],
        owner,
        &[],
        &roles
    ));
}

#[test]
fn in_memory_cache_ingests_gateway_dispatches_and_respects_bounds() {
    let cache = InMemoryCache::new(CacheConfig {
        resources: CacheResources::ALL,
        max_messages_per_channel: 2,
        max_users: 100,
    });

    cache.apply_dispatch(
        &GatewayDispatchKind::GuildCreate,
        &json!({
            "id": "500",
            "name": "Relega HQ",
            "owner_id": "1",
            "roles": [
                { "id": "500", "position": 0, "permissions": "3072" },
                { "id": "501", "position": 5, "permissions": "8192" }
            ],
            "channels": [
                {
                    "id": "600",
                    "type": 0,
                    "name": "general",
                    "permission_overwrites": []
                }
            ],
            "members": [
                {
                    "user": { "id": "42", "username": "alice", "bot": false },
                    "roles": ["501"]
                }
            ]
        }),
    );

    assert_eq!(
        cache.guild(GuildId::new(500)).expect("guild").name,
        "Relega HQ"
    );
    let perms = cache
        .effective_channel_permissions(ChannelId::new(600), UserId::new(42))
        .expect("perms");
    assert!(perms.contains(Permissions::VIEW_CHANNEL));
    assert!(perms.contains(Permissions::SEND_MESSAGES));
    assert!(perms.contains(Permissions::MANAGE_MESSAGES));

    // Bounded message queue retains only the newest 2 messages
    for id in [1_u64, 2, 3] {
        cache.apply_dispatch(
            &GatewayDispatchKind::MessageCreate,
            &json!({
                "id": id.to_string(),
                "channel_id": "600",
                "guild_id": "500",
                "content": format!("msg {id}"),
                "author": { "id": "42", "username": "alice", "bot": false }
            }),
        );
    }
    assert!(
        cache
            .message(ChannelId::new(600), MessageId::new(1))
            .is_none()
    );
    assert_eq!(
        cache
            .message(ChannelId::new(600), MessageId::new(3))
            .expect("latest")
            .content,
        "msg 3"
    );
}
