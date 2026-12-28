//! Tests for `KeyValueStore`-backed Discord cache persistence (`KvCacheStore`).

use pretty_assertions::assert_eq;
use relega_discord_cache::kv::KvCacheStore;
use relega_discord_cache::{CachedChannel, CachedGuild};
use relega_discord_types::{ChannelId, GuildId, UserId};
use relega_storage::MemoryStore;

#[tokio::test]
async fn kv_cache_store_round_trips_guilds_and_channels() {
    let kv = KvCacheStore::new(MemoryStore::default(), "discord:test");
    let guild = CachedGuild {
        id: GuildId::new(100),
        name: String::from("Guild A"),
        owner_id: UserId::new(1),
    };
    kv.put_guild(&guild).await.expect("put guild");
    assert_eq!(
        kv.get_guild(GuildId::new(100)).await.expect("get"),
        Some(guild)
    );

    let ch = CachedChannel {
        id: ChannelId::new(200),
        guild_id: Some(GuildId::new(100)),
        kind: 0,
        name: Some(String::from("general")),
        permission_overwrites: Vec::new(),
    };
    kv.put_channel(&ch).await.expect("put channel");
    assert_eq!(
        kv.get_channel(ChannelId::new(200)).await.expect("get"),
        Some(ch)
    );
}
