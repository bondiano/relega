//! Sans-I/O `#![no_std]` + `alloc` Discord REST API v10 rate limiter.
//!
//! Designed for deterministic testing and transport reuse across `relega-discord-reqwest`,
//! `relega-discord-ureq`, and custom embedded/WASM transports.
//!
//! # Protocol rules implemented
//! - **Per-route buckets**: maps `(HttpMethod, route_template, MajorParam)` to Discord's dynamic
//!   `X-RateLimit-Bucket` hash, while keeping distinct major parameters (`channel_id`, `guild_id`,
//!   `webhook_id` + token, `interaction_token`) isolated.
//! - **Global limit**: enforces Discord's 50 req/s sliding window across authenticated routes,
//!   exempting interaction-token endpoints (`MajorParam::Interaction(_)`) per Discord rules.
//! - **Scoped `429` handling**: respects `X-RateLimit-Scope` (`user`, `global`, `shared`) so a
//!   `shared` rate limit delays only that route without poisoning the global bucket or invalid
//!   request counter.
//! - **Invalid-request circuit breaker**: tracks `401` / `403` / non-shared `429` responses in a
//!   10-minute sliding window and pauses outbound traffic before reaching Discord's 10,000/10min
//!   Cloudflare IP ban threshold.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

use alloc::borrow::Cow;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::{String, ToString as _};
use core::cmp::Ordering;

use relega_discord_client::{MajorParam, PreparedRequest};
use relega_discord_types::HttpMethod;

/// Default Discord global REST limit (50 requests per second).
pub const DEFAULT_GLOBAL_LIMIT_PER_SEC: u32 = 50;
/// Default Discord global window length in milliseconds (1 second).
pub const DEFAULT_GLOBAL_WINDOW_MS: u64 = 1_000;
/// Discord Cloudflare invalid-request ban threshold per 10 minutes.
pub const DISCORD_INVALID_REQUEST_BAN_LIMIT: u32 = 10_000;
/// Default soft circuit-breaker threshold before reaching the ban limit.
pub const DEFAULT_INVALID_REQUEST_BREAKER_THRESHOLD: u32 = 9_500;
/// Default invalid-request sliding window length in milliseconds (10 minutes).
pub const DEFAULT_INVALID_REQUEST_WINDOW_MS: u64 = 600_000;
/// Default maximum number of tracked route buckets.
pub const DEFAULT_MAX_BUCKETS: usize = 16_384;

/// Route identity combining HTTP method, `OpenAPI` path template, and major parameter.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RouteKey {
    /// HTTP verb.
    pub method: HttpMethod,
    /// `OpenAPI` path template (e.g. `"/channels/{channel_id}/messages"`).
    pub route_template: Cow<'static, str>,
    /// Concrete major parameter value (`channel_id`, `guild_id`, `webhook_id`, `interaction_token`, or `None`).
    pub major: MajorParam,
}

impl RouteKey {
    /// Build a [`RouteKey`] from a [`PreparedRequest`].
    #[must_use]
    pub fn from_prepared(request: &PreparedRequest) -> Self {
        Self {
            method: request.method,
            route_template: request.route_template.clone(),
            major: request.major_param.clone(),
        }
    }

    /// Returns `true` when this route is exempt from the 50 req/s global rate limit
    /// (interaction callback & follow-up routes keyed by `interaction_token`).
    #[must_use]
    pub const fn is_global_exempt(&self) -> bool {
        matches!(self.major, MajorParam::Interaction(_))
    }

    fn canonical_sort_key(&self) -> (u8, &str, MajorSortKey) {
        let method_ord = match self.method {
            HttpMethod::Get => 0,
            HttpMethod::Post => 1,
            HttpMethod::Put => 2,
            HttpMethod::Patch => 3,
            HttpMethod::Delete => 4,
        };
        let major_ord = match &self.major {
            MajorParam::None => MajorSortKey::None,
            MajorParam::Channel(id) => MajorSortKey::Channel(id.get()),
            MajorParam::Guild(id) => MajorSortKey::Guild(id.get()),
            MajorParam::Webhook { id, token } => MajorSortKey::Webhook(id.get(), token.clone()),
            MajorParam::Interaction(tok) => MajorSortKey::Interaction(tok.clone()),
        };
        (method_ord, self.route_template.as_ref(), major_ord)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MajorSortKey {
    None,
    Channel(u64),
    Guild(u64),
    Webhook(u64, Option<String>),
    Interaction(String),
}

impl Ord for RouteKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.canonical_sort_key().cmp(&other.canonical_sort_key())
    }
}

impl PartialOrd for RouteKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Bucket identifier combining Discord's `X-RateLimit-Bucket` hash with the route's major parameter.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct BucketKey {
    bucket_hash: String,
    major: MajorSortKey,
}

/// Value of Discord's `X-RateLimit-Scope` response header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RateLimitScope {
    /// Per-user/bot bucket rate limit.
    User,
    /// Bot-wide global rate limit (50 req/s).
    Global,
    /// Shared resource rate limit (does not count toward bot's invalid-request quota).
    Shared,
}

impl RateLimitScope {
    /// Parse a case-insensitive header value (`"user"`, `"global"`, `"shared"`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        if raw.eq_ignore_ascii_case("user") {
            Some(Self::User)
        } else if raw.eq_ignore_ascii_case("global") {
            Some(Self::Global)
        } else if raw.eq_ignore_ascii_case("shared") {
            Some(Self::Shared)
        } else {
            None
        }
    }
}

/// Parsed Discord rate-limit metadata extracted from an HTTP response's headers (and optional 429 body).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RateLimitHeaders {
    /// `X-RateLimit-Limit`
    pub limit: Option<u32>,
    /// `X-RateLimit-Remaining`
    pub remaining: Option<u32>,
    /// `X-RateLimit-Reset-After` converted to milliseconds (rounded up).
    pub reset_after_ms: Option<u64>,
    /// `X-RateLimit-Bucket` opaque Discord bucket hash.
    pub bucket: Option<String>,
    /// `X-RateLimit-Global: true`
    pub global: bool,
    /// `X-RateLimit-Scope` (`user`, `global`, `shared`).
    pub scope: Option<RateLimitScope>,
    /// `Retry-After` converted to milliseconds (rounded up).
    pub retry_after_ms: Option<u64>,
}

impl RateLimitHeaders {
    /// Parse Discord rate-limit headers from an iterator of `(header_name, header_value)` pairs.
    #[must_use]
    pub fn from_pairs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut out = Self::default();
        for (name, value) in pairs {
            let trimmed = value.trim();
            if name.eq_ignore_ascii_case("x-ratelimit-limit") {
                out.limit = trimmed.parse::<u32>().ok();
            } else if name.eq_ignore_ascii_case("x-ratelimit-remaining") {
                out.remaining = trimmed.parse::<u32>().ok();
            } else if name.eq_ignore_ascii_case("x-ratelimit-reset-after") {
                out.reset_after_ms = parse_seconds_to_ms(trimmed);
            } else if name.eq_ignore_ascii_case("x-ratelimit-bucket") {
                if !trimmed.is_empty() {
                    out.bucket = Some(trimmed.to_string());
                }
            } else if name.eq_ignore_ascii_case("x-ratelimit-global") {
                out.global = trimmed.eq_ignore_ascii_case("true");
            } else if name.eq_ignore_ascii_case("x-ratelimit-scope") {
                out.scope = RateLimitScope::parse(trimmed);
            } else if name.eq_ignore_ascii_case("retry-after") {
                out.retry_after_ms = parse_seconds_to_ms(trimmed);
            }
        }
        out
    }

    /// Return the effective backoff duration in milliseconds (`retry_after_ms` preferred over `reset_after_ms`).
    #[must_use]
    pub const fn backoff_ms(&self) -> Option<u64> {
        match self.retry_after_ms {
            Some(ms) => Some(ms),
            None => self.reset_after_ms,
        }
    }
}

/// Parse a decimal seconds string (e.g. `"1.25"`, `"0.005"`, `"5"`) into milliseconds,
/// rounding fractional milliseconds upward without relying on `std` float rounding.
#[must_use]
pub fn parse_seconds_to_ms(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return None;
    }
    let (whole_str, frac_str) = match trimmed.split_once('.') {
        Some((w, f)) => (w, f),
        None => (trimmed, ""),
    };
    let whole: u64 = if whole_str.is_empty() {
        0
    } else {
        whole_str.parse().ok()?
    };
    if !frac_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut ms_frac = 0_u64;
    let mut scale = 100_u64;
    let mut round_up = false;
    for b in frac_str.bytes() {
        let digit = u64::from(b - b'0');
        if scale > 0 {
            ms_frac = ms_frac.saturating_add(digit.saturating_mul(scale));
            scale /= 10;
        } else if digit > 0 {
            round_up = true;
        }
    }
    if round_up {
        ms_frac = ms_frac.saturating_add(1);
    }
    Some(whole.saturating_mul(1_000).saturating_add(ms_frac))
}

/// Configuration for [`RateLimiter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RateLimiterConfig {
    /// Maximum authenticated requests per `global_window_ms` (default: `50`).
    pub global_limit_per_sec: u32,
    /// Sliding window for global rate limit in milliseconds (default: `1_000`).
    pub global_window_ms: u64,
    /// Soft circuit-breaker threshold for invalid (`401`/`403`/non-shared `429`) responses (default: `9_500`).
    pub invalid_request_breaker_threshold: u32,
    /// Sliding window length for invalid requests in milliseconds (default: `600_000`).
    pub invalid_request_window_ms: u64,
    /// Safety margin added to Discord `reset_after` / `retry_after` timers in milliseconds (default: `25`).
    pub safety_margin_ms: u64,
    /// Upper bound on cached per-route buckets (default: `16_384`).
    pub max_buckets: usize,
}

impl Default for RateLimiterConfig {
    fn default() -> Self {
        Self {
            global_limit_per_sec: DEFAULT_GLOBAL_LIMIT_PER_SEC,
            global_window_ms: DEFAULT_GLOBAL_WINDOW_MS,
            invalid_request_breaker_threshold: DEFAULT_INVALID_REQUEST_BREAKER_THRESHOLD,
            invalid_request_window_ms: DEFAULT_INVALID_REQUEST_WINDOW_MS,
            safety_margin_ms: 25,
            max_buckets: DEFAULT_MAX_BUCKETS,
        }
    }
}

/// Reason a request must wait before being sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DelayReason {
    /// Bot-wide global 50 req/s window or `X-RateLimit-Global` block is active.
    Global,
    /// Route's Discord rate-limit bucket is exhausted until its reset timestamp.
    RouteBucket,
    /// Route received a `429` with `X-RateLimit-Scope: shared`.
    SharedResource,
    /// Local 10k/10min invalid-request circuit breaker tripped to avoid a Cloudflare ban.
    InvalidRequestCircuitBreaker,
}

/// Opaque ticket returned by [`RateLimiter::acquire`] and passed back to
/// [`RateLimiter::record_response`] or [`RateLimiter::abort`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PermitTicket {
    id: u64,
    bucket_assigned: bool,
}

impl PermitTicket {
    /// Monotonic numeric ticket identifier.
    #[must_use]
    pub const fn id(self) -> u64 {
        self.id
    }
}

/// Outcome of [`RateLimiter::acquire`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermitDecision {
    /// Request may proceed immediately; call [`RateLimiter::record_response`] or [`RateLimiter::abort`] when done.
    Proceed(PermitTicket),
    /// Request must wait `wait_ms` milliseconds before re-acquiring.
    Delay {
        /// Milliseconds until the next check should succeed.
        wait_ms: u64,
        /// Cause of the delay.
        reason: DelayReason,
    },
}

/// Point-in-time observability snapshot of [`RateLimiter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RateLimiterStats {
    /// Requests sent in the active global 1-second window.
    pub global_window_used: usize,
    /// Invalid responses (`401`/`403`/non-shared `429`) recorded in the active 10-minute window.
    pub invalid_requests_in_window: usize,
    /// Number of route -> bucket mappings currently cached.
    pub mapped_routes: usize,
    /// Number of distinct rate-limit buckets tracked.
    pub tracked_buckets: usize,
}

#[derive(Clone, Debug)]
struct BucketState {
    limit: u32,
    remaining: u32,
    reset_at_ms: u64,
    in_flight: u32,
    last_used_ms: u64,
}

/// Deterministic Sans-I/O Discord REST API v10 rate limiter.
#[derive(Clone, Debug)]
pub struct RateLimiter {
    config: RateLimiterConfig,
    next_ticket_id: u64,
    global_timestamps: VecDeque<u64>,
    global_blocked_until_ms: u64,
    invalid_timestamps: VecDeque<u64>,
    route_to_bucket: BTreeMap<RouteKey, BucketKey>,
    buckets: BTreeMap<BucketKey, BucketState>,
    shared_route_blocks: BTreeMap<RouteKey, u64>,
}

impl RateLimiter {
    /// Create a new rate limiter with the given configuration.
    #[must_use]
    pub const fn new(config: RateLimiterConfig) -> Self {
        Self {
            config,
            next_ticket_id: 1,
            global_timestamps: VecDeque::new(),
            global_blocked_until_ms: 0,
            invalid_timestamps: VecDeque::new(),
            route_to_bucket: BTreeMap::new(),
            buckets: BTreeMap::new(),
            shared_route_blocks: BTreeMap::new(),
        }
    }

    /// Create a rate limiter using standard Discord API v10 defaults.
    #[must_use]
    pub fn with_defaults() -> Self {
        Self::new(RateLimiterConfig::default())
    }

    /// Return the active configuration.
    #[must_use]
    pub const fn config(&self) -> RateLimiterConfig {
        self.config
    }

    /// Inspect current limiter statistics at timestamp `now_ms`.
    #[must_use]
    pub fn stats(&mut self, now_ms: u64) -> RateLimiterStats {
        self.prune_windows(now_ms);
        RateLimiterStats {
            global_window_used: self.global_timestamps.len(),
            invalid_requests_in_window: self.invalid_timestamps.len(),
            mapped_routes: self.route_to_bucket.len(),
            tracked_buckets: self.buckets.len(),
        }
    }

    /// Check whether a request to `key` can proceed at timestamp `now_ms`.
    pub fn acquire(&mut self, key: &RouteKey, now_ms: u64) -> PermitDecision {
        self.prune_windows(now_ms);

        // 1. Invalid-request circuit breaker protects against Cloudflare IP bans.
        if self.config.invalid_request_breaker_threshold > 0
            && self.invalid_timestamps.len()
                >= self.config.invalid_request_breaker_threshold as usize
        {
            let wait_ms = self.invalid_timestamps.front().map_or(1_000, |&oldest| {
                oldest
                    .saturating_add(self.config.invalid_request_window_ms)
                    .saturating_sub(now_ms)
                    .max(1)
            });
            return PermitDecision::Delay {
                wait_ms,
                reason: DelayReason::InvalidRequestCircuitBreaker,
            };
        }

        // 2. Shared-resource per-route temporary block (from 429 X-RateLimit-Scope: shared).
        if let Some(&blocked_until) = self.shared_route_blocks.get(key) {
            if blocked_until > now_ms {
                return PermitDecision::Delay {
                    wait_ms: blocked_until.saturating_sub(now_ms),
                    reason: DelayReason::SharedResource,
                };
            }
            self.shared_route_blocks.remove(key);
        }

        // 3. Global 50 req/s window and global 429 block (unless interaction-token exempt).
        if !key.is_global_exempt() {
            if self.global_blocked_until_ms > now_ms {
                return PermitDecision::Delay {
                    wait_ms: self.global_blocked_until_ms.saturating_sub(now_ms),
                    reason: DelayReason::Global,
                };
            }
            if self.config.global_limit_per_sec > 0
                && self.global_timestamps.len() >= self.config.global_limit_per_sec as usize
            {
                let wait_ms = self.global_timestamps.front().map_or(1_000, |&oldest| {
                    oldest
                        .saturating_add(self.config.global_window_ms)
                        .saturating_sub(now_ms)
                        .max(1)
                });
                return PermitDecision::Delay {
                    wait_ms,
                    reason: DelayReason::Global,
                };
            }
        }

        // 4. Per-route Discord bucket check.
        let bucket_key = self.route_to_bucket.get(key).cloned();
        let mut bucket_assigned = false;
        if let Some(bkey) = bucket_key
            && let Some(bucket) = self.buckets.get_mut(&bkey)
        {
            if now_ms >= bucket.reset_at_ms {
                bucket.remaining = bucket.limit;
            }
            let effective_remaining = bucket.remaining.saturating_sub(bucket.in_flight);
            if effective_remaining == 0 {
                let wait_ms = bucket.reset_at_ms.saturating_sub(now_ms).max(1);
                return PermitDecision::Delay {
                    wait_ms,
                    reason: DelayReason::RouteBucket,
                };
            }
            bucket.in_flight = bucket.in_flight.saturating_add(1);
            bucket.last_used_ms = now_ms;
            bucket_assigned = true;
        }

        if !key.is_global_exempt() {
            self.global_timestamps.push_back(now_ms);
        }
        let id = self.next_ticket_id;
        self.next_ticket_id = self.next_ticket_id.saturating_add(1);
        PermitDecision::Proceed(PermitTicket {
            id,
            bucket_assigned,
        })
    }

    /// Release an in-flight reservation when a transport error occurred before receiving a response.
    pub fn abort(&mut self, key: &RouteKey, ticket: PermitTicket) {
        if !ticket.bucket_assigned {
            return;
        }
        if let Some(bkey) = self.route_to_bucket.get(key)
            && let Some(bucket) = self.buckets.get_mut(bkey)
        {
            bucket.in_flight = bucket.in_flight.saturating_sub(1);
        }
    }

    /// Feed HTTP status and Discord rate-limit response headers back into the limiter.
    pub fn record_response(
        &mut self,
        key: &RouteKey,
        ticket: PermitTicket,
        status: u16,
        headers: &RateLimitHeaders,
        now_ms: u64,
    ) {
        self.prune_windows(now_ms);

        // Release in-flight slot if it was reserved on an existing bucket.
        if ticket.bucket_assigned
            && let Some(bkey) = self.route_to_bucket.get(key)
            && let Some(bucket) = self.buckets.get_mut(bkey)
        {
            bucket.in_flight = bucket.in_flight.saturating_sub(1);
        }

        let is_shared_429 = status == 429 && headers.scope == Some(RateLimitScope::Shared);
        let is_global_429 =
            status == 429 && (headers.global || headers.scope == Some(RateLimitScope::Global));

        // Track Cloudflare invalid-request quota (401, 403, and non-shared 429).
        if matches!(status, 401 | 403) || (status == 429 && !is_shared_429) {
            self.invalid_timestamps.push_back(now_ms);
        }

        // Global 429 blocks all non-exempt traffic.
        if is_global_429 {
            let backoff = headers
                .backoff_ms()
                .unwrap_or(1_000)
                .saturating_add(self.config.safety_margin_ms);
            let until = now_ms.saturating_add(backoff);
            if until > self.global_blocked_until_ms {
                self.global_blocked_until_ms = until;
            }
            return;
        }

        // Shared 429 delays only this specific RouteKey without tainting the shared bucket hash.
        if is_shared_429 {
            let backoff = headers
                .backoff_ms()
                .unwrap_or(1_000)
                .saturating_add(self.config.safety_margin_ms);
            self.shared_route_blocks
                .insert(key.clone(), now_ms.saturating_add(backoff));
            return;
        }

        // Update or create dynamic X-RateLimit-Bucket state.
        if let Some(bucket_hash) = &headers.bucket {
            let bkey = BucketKey {
                bucket_hash: bucket_hash.clone(),
                major: key.canonical_sort_key().2,
            };
            self.route_to_bucket.insert(key.clone(), bkey.clone());
            self.evict_if_full();

            let reset_delta = if status == 429 {
                headers.backoff_ms().unwrap_or(1_000)
            } else {
                headers.reset_after_ms.unwrap_or(0)
            };
            let reset_at_ms =
                now_ms
                    .saturating_add(reset_delta)
                    .saturating_add(if reset_delta > 0 {
                        self.config.safety_margin_ms
                    } else {
                        0
                    });

            let entry = self.buckets.entry(bkey).or_insert(BucketState {
                limit: headers.limit.unwrap_or(1),
                remaining: headers.remaining.unwrap_or(1),
                reset_at_ms,
                in_flight: 0,
                last_used_ms: now_ms,
            });
            if let Some(limit) = headers.limit {
                entry.limit = limit;
            }
            if status == 429 {
                entry.remaining = 0;
                if reset_at_ms > entry.reset_at_ms {
                    entry.reset_at_ms = reset_at_ms;
                }
            } else {
                if let Some(remaining) = headers.remaining {
                    entry.remaining = remaining;
                }
                if reset_delta > 0 {
                    entry.reset_at_ms = reset_at_ms;
                }
            }
            entry.last_used_ms = now_ms;
        } else if status == 429 {
            // Fallback when a 429 lacks X-RateLimit-Bucket: delay this route via shared block.
            let backoff = headers
                .backoff_ms()
                .unwrap_or(1_000)
                .saturating_add(self.config.safety_margin_ms);
            self.shared_route_blocks
                .insert(key.clone(), now_ms.saturating_add(backoff));
        }
    }

    fn prune_windows(&mut self, now_ms: u64) {
        let global_cutoff = now_ms.saturating_sub(self.config.global_window_ms);
        while self
            .global_timestamps
            .front()
            .is_some_and(|&ts| ts <= global_cutoff)
        {
            self.global_timestamps.pop_front();
        }
        let invalid_cutoff = now_ms.saturating_sub(self.config.invalid_request_window_ms);
        while self
            .invalid_timestamps
            .front()
            .is_some_and(|&ts| ts <= invalid_cutoff)
        {
            self.invalid_timestamps.pop_front();
        }
    }

    fn evict_if_full(&mut self) {
        if self.config.max_buckets == 0 || self.buckets.len() < self.config.max_buckets {
            return;
        }
        // Evict the oldest idle bucket.
        let oldest = self
            .buckets
            .iter()
            .filter(|(_, state)| state.in_flight == 0)
            .min_by_key(|(_, state)| state.last_used_ms)
            .map(|(k, _)| k.clone());
        if let Some(evicted) = oldest {
            self.buckets.remove(&evicted);
            self.route_to_bucket.retain(|_, v| v != &evicted);
        }
    }
}
