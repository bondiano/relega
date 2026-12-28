//! Sharding calculation and `max_concurrency` 5-second `IDENTIFY` bucket coordination.

use std::collections::BTreeMap;
use std::future::Future;
use std::time::{Duration, Instant};

use relega_discord_types::gateway::ShardId;
use relega_discord_types::models::GatewayBotResponse;
use tokio::sync::Mutex;
use tokio::time::sleep;

/// Discord's mandatory interval between `IDENTIFY` calls in the same concurrency bucket.
pub const IDENTIFY_BUCKET_COOLDOWN: Duration = Duration::from_millis(5_200);

/// Resolved sharding topology computed from `/gateway/bot` (`GatewayBotResponse`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShardPlan {
    /// Base WebSocket gateway URL returned by Discord.
    pub url: String,
    /// Total number of shards to spawn (`>= 1`).
    pub total_shards: u32,
    /// Number of shards allowed to identify concurrently per 5-second bucket (`>= 1`).
    pub max_concurrency: u32,
}

impl ShardPlan {
    /// Build a [`ShardPlan`] from a `/gateway/bot` response.
    #[must_use]
    pub fn from_gateway_bot(resp: &GatewayBotResponse) -> Self {
        let total_shards = u32::try_from(resp.shards).unwrap_or(1).max(1);
        let max_concurrency = u32::try_from(resp.session_start_limit.max_concurrency)
            .unwrap_or(1)
            .max(1);
        Self {
            url: resp.url.clone(),
            total_shards,
            max_concurrency,
        }
    }

    /// Enumerate all [`ShardId`]s covered by this plan.
    #[must_use]
    pub fn shard_ids(&self) -> Vec<ShardId> {
        (0..self.total_shards)
            .map(|id| ShardId {
                id,
                total: self.total_shards,
            })
            .collect()
    }

    /// Compute the concurrency bucket index (`shard.id % max_concurrency`) for a shard.
    #[must_use]
    pub const fn concurrency_bucket(&self, shard: ShardId) -> u32 {
        let mc = if self.max_concurrency == 0 {
            1
        } else {
            self.max_concurrency
        };
        shard.id % mc
    }
}

/// Coordination boundary spacing `IDENTIFY` bursts across shards (in-process or cluster-wide).
pub trait ShardCoordinator: Send + Sync {
    /// Wait until `shard` is permitted to send `IDENTIFY` without exceeding Discord's
    /// `max_concurrency` per 5-second window.
    fn acquire_identify_slot(&self, shard: ShardId) -> impl Future<Output = ()> + Send;
}

/// In-process [`ShardCoordinator`] implementing Discord's `shard_id % max_concurrency` buckets.
#[derive(Debug)]
pub struct LocalShardCoordinator {
    max_concurrency: u32,
    cooldown: Duration,
    next_allowed_per_bucket: Mutex<BTreeMap<u32, Instant>>,
}

impl LocalShardCoordinator {
    /// Create a coordinator with Discord's standard ~5.2s cooldown per concurrency bucket.
    #[must_use]
    pub fn new(max_concurrency: u32) -> Self {
        Self::with_cooldown(max_concurrency, IDENTIFY_BUCKET_COOLDOWN)
    }

    /// Create a coordinator with a custom bucket cooldown (useful in tests).
    #[must_use]
    pub fn with_cooldown(max_concurrency: u32, cooldown: Duration) -> Self {
        Self {
            max_concurrency: max_concurrency.max(1),
            cooldown,
            next_allowed_per_bucket: Mutex::new(BTreeMap::new()),
        }
    }

    /// Compute the bucket assigned to `shard`.
    #[must_use]
    pub const fn bucket_for(&self, shard: ShardId) -> u32 {
        shard.id % self.max_concurrency
    }
}

impl ShardCoordinator for LocalShardCoordinator {
    async fn acquire_identify_slot(&self, shard: ShardId) {
        let bucket = self.bucket_for(shard);
        let wait_until = {
            let mut guard = self.next_allowed_per_bucket.lock().await;
            let now = Instant::now();
            let scheduled = guard.get(&bucket).copied().unwrap_or(now).max(now);
            guard.insert(bucket, scheduled + self.cooldown);
            scheduled
        };
        let now = Instant::now();
        if wait_until > now {
            sleep(wait_until - now).await;
        }
    }
}
