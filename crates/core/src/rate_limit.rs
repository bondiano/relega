//! Sans-I/O per-sender inbound rate limiting and concurrency slot guards (`P3`: `AC-P3.2`).

use alloc::collections::{BTreeMap, VecDeque};
use core::time::Duration;

/// Default maximum number of distinct sender buckets retained in memory.
pub const DEFAULT_MAX_RATE_LIMIT_BUCKETS: usize = 10_000;

/// Configuration for a sliding-window per-sender rate limiter (`AC-P3.2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RateLimitConfig {
    /// Maximum accepted events per sender within [`Self::window`].
    pub max_events: usize,
    /// Sliding time window duration.
    pub window: Duration,
    /// Optional maximum concurrent in-flight slots per sender (released via RAII on completion/error/panic/timeout).
    pub max_in_flight: Option<usize>,
    /// Maximum number of tracked sender buckets before pruning expired/oldest idle buckets.
    pub max_buckets: usize,
}

impl RateLimitConfig {
    /// Allow at most `max_events` per `window` for each sender.
    #[must_use]
    pub const fn new(max_events: usize, window: Duration) -> Self {
        Self {
            max_events,
            window,
            max_in_flight: None,
            max_buckets: DEFAULT_MAX_RATE_LIMIT_BUCKETS,
        }
    }

    /// Also bound concurrent in-flight executions per sender.
    #[must_use]
    pub const fn max_in_flight(mut self, max_in_flight: usize) -> Self {
        self.max_in_flight = Some(max_in_flight);
        self
    }

    /// Configure the maximum number of distinct sender buckets retained in memory.
    #[must_use]
    pub const fn max_buckets(mut self, max_buckets: usize) -> Self {
        self.max_buckets = max_buckets;
        self
    }
}

fn duration_to_ms(duration: Duration) -> u64 {
    if duration.is_zero() {
        0
    } else {
        u64::try_from(duration.as_millis())
            .unwrap_or(u64::MAX)
            .max(1)
    }
}

/// Decision returned by [`RateLimiter::try_acquire`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateLimitDecision {
    /// Event is admitted within both rate and concurrency limits.
    Allowed,
    /// Sliding window quota exceeded; caller may retry after `retry_after_ms`.
    RateLimited {
        /// Milliseconds until the oldest recorded event leaves the window.
        retry_after_ms: u64,
    },
    /// Per-sender concurrent in-flight slot limit reached.
    ConcurrencyLimited,
}

#[derive(Clone, Debug, Default)]
struct SenderBucket {
    timestamps_ms: VecDeque<u64>,
    in_flight: usize,
}

/// Deterministic sans-I/O per-sender rate & concurrency limiter (`AC-P3.2`).
#[derive(Clone, Debug)]
pub struct RateLimiter<K = i64> {
    config: RateLimitConfig,
    window_ms: u64,
    buckets: BTreeMap<K, SenderBucket>,
}

impl<K: Ord + Clone> RateLimiter<K> {
    /// Create a limiter enforcing `config`.
    #[must_use]
    pub fn new(config: RateLimitConfig) -> Self {
        Self {
            window_ms: duration_to_ms(config.window),
            config,
            buckets: BTreeMap::new(),
        }
    }

    /// Borrow the active configuration.
    #[must_use]
    pub const fn config(&self) -> RateLimitConfig {
        self.config
    }

    /// Number of currently tracked sender buckets.
    #[must_use]
    pub fn len(&self) -> usize {
        self.buckets.len()
    }

    /// Whether zero sender buckets are currently tracked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buckets.is_empty()
    }

    /// Try to admit one event for `key` at millisecond timestamp `now_ms`.
    ///
    /// When [`RateLimitDecision::Allowed`] is returned and `max_in_flight` is enabled,
    /// the caller must call [`Self::release_in_flight`] (typically via a `Drop` guard)
    /// when execution finishes, errors, times out, or panics.
    pub fn try_acquire(&mut self, key: K, now_ms: u64) -> RateLimitDecision {
        if self.config.max_in_flight == Some(0) {
            return RateLimitDecision::ConcurrencyLimited;
        }
        if self.config.max_events == 0 {
            return RateLimitDecision::RateLimited {
                retry_after_ms: self.window_ms,
            };
        }

        if !self.buckets.contains_key(&key) {
            if self.config.max_buckets == 0 {
                return RateLimitDecision::ConcurrencyLimited;
            }
            if self.buckets.len() >= self.config.max_buckets {
                self.prune(now_ms);
                if self.buckets.len() >= self.config.max_buckets {
                    let evict = self
                        .buckets
                        .iter()
                        .filter(|(_, b)| b.in_flight == 0)
                        .min_by_key(|(_, b)| b.timestamps_ms.back().copied().unwrap_or(0))
                        .map(|(k, _)| k.clone());
                    if let Some(evict_key) = evict {
                        self.buckets.remove(&evict_key);
                    } else {
                        return RateLimitDecision::ConcurrencyLimited;
                    }
                }
            }
        }

        let bucket = self.buckets.entry(key).or_default();
        let cutoff = now_ms.saturating_sub(self.window_ms);
        while bucket.timestamps_ms.front().is_some_and(|&ts| ts <= cutoff) {
            bucket.timestamps_ms.pop_front();
        }
        if let Some(limit) = self.config.max_in_flight
            && bucket.in_flight >= limit
        {
            return RateLimitDecision::ConcurrencyLimited;
        }
        if bucket.timestamps_ms.len() >= self.config.max_events {
            let oldest = bucket.timestamps_ms.front().copied().unwrap_or(now_ms);
            let retry_after_ms = oldest.saturating_add(self.window_ms).saturating_sub(now_ms);
            return RateLimitDecision::RateLimited { retry_after_ms };
        }
        bucket.timestamps_ms.push_back(now_ms);
        if self.config.max_in_flight.is_some() {
            bucket.in_flight = bucket.in_flight.saturating_add(1);
        }
        RateLimitDecision::Allowed
    }

    /// Release one in-flight slot for `key` (`AC-P3.2`).
    pub fn release_in_flight(&mut self, key: &K) {
        if let Some(bucket) = self.buckets.get_mut(key) {
            bucket.in_flight = bucket.in_flight.saturating_sub(1);
            if bucket.in_flight == 0 && bucket.timestamps_ms.is_empty() {
                self.buckets.remove(key);
            }
        }
    }

    /// Current active in-flight count for `key`.
    #[must_use]
    pub fn in_flight(&self, key: &K) -> usize {
        self.buckets.get(key).map_or(0, |b| b.in_flight)
    }

    /// Prune completely idle buckets whose recorded timestamps are older than the window.
    pub fn prune(&mut self, now_ms: u64) {
        let cutoff = now_ms.saturating_sub(self.window_ms);
        self.buckets.retain(|_, bucket| {
            while bucket.timestamps_ms.front().is_some_and(|&ts| ts <= cutoff) {
                bucket.timestamps_ms.pop_front();
            }
            bucket.in_flight > 0 || !bucket.timestamps_ms.is_empty()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_limits_never_insert_buckets() {
        let mut zero_events = RateLimiter::new(RateLimitConfig::new(0, Duration::from_secs(1)));
        assert_eq!(
            zero_events.try_acquire(1_i64, 0),
            RateLimitDecision::RateLimited {
                retry_after_ms: 1_000
            }
        );
        assert!(zero_events.is_empty());

        let mut zero_conc =
            RateLimiter::new(RateLimitConfig::new(5, Duration::from_secs(1)).max_in_flight(0));
        assert_eq!(
            zero_conc.try_acquire(2_i64, 0),
            RateLimitDecision::ConcurrencyLimited
        );
        assert!(zero_conc.is_empty());
    }

    #[test]
    fn sub_millisecond_window_clamps_to_one_millisecond() {
        let mut limiter = RateLimiter::new(RateLimitConfig::new(1, Duration::from_micros(500)));
        assert_eq!(limiter.try_acquire(1_i64, 10), RateLimitDecision::Allowed);
        assert_eq!(
            limiter.try_acquire(1_i64, 10),
            RateLimitDecision::RateLimited { retry_after_ms: 1 }
        );
        assert_eq!(limiter.try_acquire(1_i64, 11), RateLimitDecision::Allowed);
    }

    #[test]
    fn without_max_in_flight_prune_reclaims_expired_buckets() {
        let mut limiter = RateLimiter::new(RateLimitConfig::new(2, Duration::from_secs(5)));
        assert_eq!(limiter.try_acquire(10_i64, 100), RateLimitDecision::Allowed);
        assert_eq!(limiter.in_flight(&10_i64), 0);
        limiter.prune(5_100);
        assert!(limiter.is_empty());
    }

    #[test]
    fn max_buckets_bounds_memory_across_distinct_keys() {
        let cfg = RateLimitConfig::new(2, Duration::from_secs(1)).max_buckets(4);
        let mut limiter = RateLimiter::new(cfg);
        for key in 0..100_i64 {
            assert_eq!(limiter.try_acquire(key, 100), RateLimitDecision::Allowed);
            assert!(limiter.len() <= 4);
        }
        limiter.prune(2_000);
        assert!(limiter.is_empty());
    }
}
