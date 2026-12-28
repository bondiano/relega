//! Tokio-native outbound rate-limiting request queue with per-chat limits,
//! priority reserve, burst/smooth pacing, panic-safe permits, and clean shutdown.
//!
//! [`RequestQueue`] implements [`relega_telegram_client::middleware::Transformer`], so attach it
//! directly to a [`Client`](relega_telegram_client::Client) with
//! [`Client::with_transformer`](relega_telegram_client::Client::with_transformer). `getUpdates`
//! automatically bypasses the queue, and retries configured on the client execute inside
//! the acquired [`Permit`].

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_telegram_client::middleware::{Next, RawRequest, TransformFuture, Transformer};
use relega_telegram_client::requests::GetUpdates;
use relega_telegram_client::{ClientError, Request};
use tokio::sync::Notify;
use tokio::time::{Instant, sleep};

/// Built-in lane identifier used automatically for requests with `allow_paid_broadcast: true`.
pub const PAID_BROADCAST_RULE: &str = "paid_broadcast";

/// Telegram's documented paid broadcast throughput cap (1000 messages per second).
pub const TELEGRAM_PAID_BROADCAST_RATE: u32 = 1_000;

/// Admission pacing strategy within a rate window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pacing {
    /// Admit requests up to the sliding-window budget as soon as they arrive.
    Burst,
    /// Space admissions evenly across the window (`window / rate`) to reduce latency spikes.
    Smooth,
}

/// Named rate-limiting and priority lane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRule {
    /// Rule identifier (e.g. `"default"`, `"interactive"`, `"bulk"`).
    pub id: String,
    /// Maximum requests admitted per [`Self::window`].
    pub rate: u32,
    /// Sliding window duration.
    pub window: Duration,
    /// Priority tier: lower numbers are admitted before higher numbers.
    pub priority: u8,
}

impl QueueRule {
    /// Define a queue rule with `rate` requests per `window` at `priority` (lower = higher priority).
    pub fn new(id: impl Into<String>, rate: u32, window: Duration, priority: u8) -> Self {
        Self {
            id: id.into(),
            rate: rate.max(1),
            window: if window.is_zero() {
                Duration::from_millis(1)
            } else {
                window
            },
            priority,
        }
    }
}

/// Telegram's per-chat limits distinguished by numeric `chat_id` sign
/// (`chat_id >= 0` for private chats, `chat_id < 0` for groups, supergroups, and channels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PerChatLimits {
    /// Max requests per [`Self::private_window`] for one private chat.
    pub private_rate: u32,
    /// Sliding window for private chat limits.
    pub private_window: Duration,
    /// Max requests per [`Self::group_window`] for one group, supergroup, or channel.
    pub group_rate: u32,
    /// Sliding window for group chat limits.
    pub group_window: Duration,
    /// Idle duration after which an inactive dynamic per-chat rule is evicted.
    pub idle_ttl: Duration,
}

impl Default for PerChatLimits {
    fn default() -> Self {
        Self::telegram()
    }
}

impl PerChatLimits {
    /// Telegram's documented profile: 1/s per private chat, 20/min per group, 60 s idle eviction.
    pub const fn telegram() -> Self {
        Self {
            private_rate: 1,
            private_window: Duration::from_secs(1),
            group_rate: 20,
            group_window: Duration::from_secs(60),
            idle_ttl: Duration::from_secs(60),
        }
    }
}

/// Configuration for [`RequestQueue`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueConfig {
    /// Configured named rules. `"default"` is used when a request specifies no explicit rule.
    pub rules: Vec<QueueRule>,
    /// Global bot-wide rate cap across all rules within [`Self::overall_window`].
    pub overall_rate: Option<u32>,
    /// Sliding window for [`Self::overall_rate`].
    pub overall_window: Duration,
    /// Maximum number of simultaneously in-flight requests.
    pub max_concurrent: Option<usize>,
    /// Optional per-chat limits for requests with a numeric `target_chat_id`.
    pub per_chat: Option<PerChatLimits>,
    /// Maximum number of queued waiting requests before rejecting with [`QueueReject::Full`].
    pub max_queue_size: Option<usize>,
    /// Reserved slice of `overall_rate` kept exclusively for the highest-priority tier.
    /// `None` defaults to `max(1, overall_rate / 5)` whenever multiple priority tiers exist.
    pub reserve: Option<u32>,
    /// Burst vs smooth admission pacing.
    pub pacing: Pacing,
    /// Per-second rate cap applied automatically to requests with `allow_paid_broadcast: true`
    /// when no explicit `rule` is set (default `1000` per second, bypassing 30/s & per-chat caps).
    pub paid_broadcast_rate: u32,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self::telegram()
    }
}

impl QueueConfig {
    /// Telega's default Telegram profile: 30/s overall, 100 concurrent, 1/s private, 20/min group.
    pub fn telegram() -> Self {
        Self {
            rules: vec![QueueRule::new("default", 30, Duration::from_secs(1), 5)],
            overall_rate: Some(30),
            overall_window: Duration::from_secs(1),
            max_concurrent: Some(100),
            per_chat: Some(PerChatLimits::telegram()),
            max_queue_size: None,
            reserve: None,
            pacing: Pacing::Burst,
            paid_broadcast_rate: TELEGRAM_PAID_BROADCAST_RATE,
        }
    }

    /// Replace the rule list.
    #[must_use]
    pub fn rules(mut self, rules: impl IntoIterator<Item = QueueRule>) -> Self {
        self.rules = rules.into_iter().collect();
        self
    }

    /// Add or replace a single named rule.
    #[must_use]
    pub fn rule(mut self, rule: QueueRule) -> Self {
        if let Some(existing) = self.rules.iter_mut().find(|r| r.id == rule.id) {
            *existing = rule;
        } else {
            self.rules.push(rule);
        }
        self
    }

    /// Set the overall bot-wide rate limit per [`Self::overall_window`].
    #[must_use]
    pub const fn overall_rate(mut self, rate: Option<u32>) -> Self {
        self.overall_rate = rate;
        self
    }

    /// Set the overall rate-limit sliding window.
    #[must_use]
    pub const fn overall_window(mut self, window: Duration) -> Self {
        self.overall_window = window;
        self
    }

    /// Set the maximum concurrent in-flight requests.
    #[must_use]
    pub const fn max_concurrent(mut self, limit: Option<usize>) -> Self {
        self.max_concurrent = limit;
        self
    }

    /// Configure or disable per-chat pacing.
    #[must_use]
    pub const fn per_chat(mut self, limits: Option<PerChatLimits>) -> Self {
        self.per_chat = limits;
        self
    }

    /// Set the maximum number of queued waiting requests.
    #[must_use]
    pub const fn max_queue_size(mut self, limit: Option<usize>) -> Self {
        self.max_queue_size = limit;
        self
    }

    /// Override the overall-rate reserve kept for the best-priority tier.
    #[must_use]
    pub const fn reserve(mut self, reserve: Option<u32>) -> Self {
        self.reserve = reserve;
        self
    }

    /// Select [`Pacing::Burst`] or [`Pacing::Smooth`].
    #[must_use]
    pub const fn pacing(mut self, pacing: Pacing) -> Self {
        self.pacing = pacing;
        self
    }

    /// Override the automatic paid-broadcast rate per second (default `1000`).
    #[must_use]
    pub const fn paid_broadcast_rate(mut self, rate: u32) -> Self {
        self.paid_broadcast_rate = if rate < 1 { 1 } else { rate };
        self
    }
}

/// Reason a request was not admitted to the [`RequestQueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueReject {
    /// Queue already reached [`QueueConfig::max_queue_size`].
    Full,
    /// Queue was shut down via [`RequestQueue::shutdown`].
    Closed,
}

struct RuleBucket {
    rule: QueueRule,
    admissions: VecDeque<Instant>,
}

struct ChatBucket {
    rate: u32,
    window: Duration,
    admissions: VecDeque<Instant>,
    last_used: Instant,
    pending: usize,
}

#[derive(Clone)]
struct WaiterEntry {
    id: u64,
    priority: u8,
    rule_id: Option<String>,
    chat_id: Option<i64>,
    paid_broadcast: bool,
}

/// Fast non-cryptographic mixer for `i64` Telegram chat IDs (zero external dependencies).
#[derive(Default)]
struct ChatIdHasher(u64);

impl Hasher for ChatIdHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        for &b in bytes {
            h = h.wrapping_mul(0x517C_C1B7_2722_0A95) ^ u64::from(b);
        }
        self.0 = h;
    }

    fn write_i64(&mut self, i: i64) {
        let mut x = i.cast_unsigned();
        x ^= x >> 30;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 27;
        x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
        self.0 = x ^ (x >> 31);
    }
}

type ChatBucketMap = HashMap<i64, ChatBucket, BuildHasherDefault<ChatIdHasher>>;

struct SchedulerState {
    closed: bool,
    in_flight: usize,
    next_waiter_id: u64,
    last_chat_sweep: Instant,
    overall_admissions: VecDeque<Instant>,
    paid_broadcast_admissions: VecDeque<Instant>,
    rules: Vec<RuleBucket>,
    chats: ChatBucketMap,
    waiters: Vec<WaiterEntry>,
}

impl SchedulerState {
    fn rule(&self, id: &str) -> Option<&RuleBucket> {
        self.rules.iter().find(|b| b.rule.id == id)
    }

    fn rule_mut(&mut self, id: &str) -> Option<&mut RuleBucket> {
        self.rules.iter_mut().find(|b| b.rule.id == id)
    }
}

struct QueueInner {
    config: QueueConfig,
    top_priority: u8,
    reserve: u32,
    notify: Notify,
    state: Mutex<SchedulerState>,
}

/// Tokio-backed outbound rate-limiting queue.
///
/// Acquiring a [`Permit`] never blocks across network I/O; dropping a [`Permit`]
/// (including during a panic unwind or future cancellation) automatically releases
/// the concurrency slot and wakes waiting callers.
#[derive(Clone)]
pub struct RequestQueue {
    inner: Arc<QueueInner>,
}

impl fmt::Debug for RequestQueue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestQueue")
            .field("queued", &self.len())
            .field("in_flight", &self.in_flight())
            .field("active_chat_rules", &self.active_chat_rules())
            .finish()
    }
}

/// RAII concurrency guard held while one queued request executes.
/// Dropping this permit releases the concurrency slot even if the caller panics or cancels.
pub struct Permit {
    inner: Arc<QueueInner>,
}

impl fmt::Debug for Permit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Permit").finish_non_exhaustive()
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let should_notify = {
            let mut state = self.inner.state.lock().expect("queue lock poisoned");
            state.in_flight = state.in_flight.saturating_sub(1);
            self.inner
                .prune_hot_locked(&mut state, Instant::now(), None);
            !state.waiters.is_empty()
        };
        if should_notify {
            self.inner.notify.notify_waiters();
        }
    }
}

struct WaiterGuard {
    inner: Arc<QueueInner>,
    id: u64,
    chat_id: Option<i64>,
    armed: bool,
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        {
            let mut state = self.inner.state.lock().expect("queue lock poisoned");
            state.waiters.retain(|w| w.id != self.id);
            if let Some(chat_id) = self.chat_id
                && let Some(bucket) = state.chats.get_mut(&chat_id)
            {
                bucket.pending = bucket.pending.saturating_sub(1);
            }
        }
        self.inner.notify.notify_waiters();
    }
}

impl RequestQueue {
    /// Construct a request queue paced by Tokio's monotonic clock and timers.
    pub fn new(config: QueueConfig) -> Self {
        let top_priority = config.rules.iter().map(|r| r.priority).min().unwrap_or(5);
        let has_lower_lane = config.rules.iter().any(|r| r.priority > top_priority);
        let reserve = match (config.overall_rate, config.reserve, has_lower_lane) {
            (Some(rate), Some(explicit), _) => explicit.min(rate.saturating_sub(1)),
            (Some(rate), None, true) => (rate / 5).max(1).min(rate.saturating_sub(1)),
            _ => 0,
        };
        let mut rules: Vec<RuleBucket> = Vec::with_capacity(config.rules.len());
        for rule in &config.rules {
            if let Some(existing) = rules.iter_mut().find(|b| b.rule.id == rule.id) {
                existing.rule = rule.clone();
            } else {
                rules.push(RuleBucket {
                    rule: rule.clone(),
                    admissions: VecDeque::new(),
                });
            }
        }
        Self {
            inner: Arc::new(QueueInner {
                config,
                top_priority,
                reserve,
                notify: Notify::new(),
                state: Mutex::new(SchedulerState {
                    closed: false,
                    in_flight: 0,
                    next_waiter_id: 1,
                    last_chat_sweep: Instant::now(),
                    overall_admissions: VecDeque::new(),
                    paid_broadcast_admissions: VecDeque::new(),
                    rules,
                    chats: ChatBucketMap::default(),
                    waiters: Vec::new(),
                }),
            }),
        }
    }

    /// Number of requests currently waiting for admission.
    pub fn len(&self) -> usize {
        self.inner
            .state
            .lock()
            .expect("queue lock poisoned")
            .waiters
            .len()
    }

    /// Returns `true` if no requests are currently waiting in the queue.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Number of requests currently executing with an active [`Permit`].
    pub fn in_flight(&self) -> usize {
        self.inner
            .state
            .lock()
            .expect("queue lock poisoned")
            .in_flight
    }

    /// Prune expired windows and inactive dynamic per-chat rules at the current instant.
    pub fn prune(&self) {
        let mut state = self.inner.state.lock().expect("queue lock poisoned");
        self.inner.prune_locked(&mut state, Instant::now());
    }

    /// Number of currently active dynamic per-chat rules (after pruning expired idle rules).
    pub fn active_chat_rules(&self) -> usize {
        let mut state = self.inner.state.lock().expect("queue lock poisoned");
        self.inner.prune_locked(&mut state, Instant::now());
        state.chats.len()
    }

    /// Returns `true` if the overall limit, concurrency limit, or any rule window is currently full.
    pub fn is_overheated(&self) -> bool {
        let mut state = self.inner.state.lock().expect("queue lock poisoned");
        self.inner.prune_locked(&mut state, Instant::now());
        if let Some(max) = self.inner.config.max_concurrent
            && state.in_flight >= max
        {
            return true;
        }
        if let Some(rate) = self.inner.config.overall_rate
            && state.overall_admissions.len() >= rate as usize
        {
            return true;
        }
        state
            .rules
            .iter()
            .any(|b| b.admissions.len() >= b.rule.rate as usize)
            || state
                .chats
                .values()
                .any(|b| b.admissions.len() >= b.rate as usize)
    }

    /// Shut down the queue, waking and rejecting all waiting callers with [`QueueReject::Closed`].
    pub fn shutdown(&self) {
        self.inner.state.lock().expect("queue lock poisoned").closed = true;
        self.inner.notify.notify_waiters();
    }

    /// Returns `true` if [`Self::shutdown`] has been called.
    pub fn is_closed(&self) -> bool {
        self.inner.state.lock().expect("queue lock poisoned").closed
    }

    /// Acquire an admission [`Permit`] respecting configured priority, rate, per-chat,
    /// and concurrency bounds.
    pub async fn acquire(
        &self,
        requested_rule: Option<&str>,
        chat_id: Option<i64>,
    ) -> Result<Permit, QueueReject> {
        self.acquire_with_mode(requested_rule, chat_id, false).await
    }

    /// Acquire an admission [`Permit`] on the automatic Telegram paid-broadcast lane
    /// (`paid_broadcast_rate` per second, bypassing global 30/s and per-chat limits while
    /// preserving `max_concurrent`, `max_queue_size`, and shutdown).
    pub async fn acquire_paid_broadcast(&self) -> Result<Permit, QueueReject> {
        self.acquire_with_mode(None, None, true).await
    }

    async fn acquire_with_mode(
        &self,
        requested_rule: Option<&str>,
        chat_id: Option<i64>,
        paid_broadcast: bool,
    ) -> Result<Permit, QueueReject> {
        let (waiter_id, resolved_rule, effective_chat) =
            match self.try_admit_or_enqueue(requested_rule, chat_id, paid_broadcast)? {
                EnqueueOutcome::Admitted(permit) => return Ok(permit),
                EnqueueOutcome::Queued(entry) => entry,
            };

        let mut guard = WaiterGuard {
            inner: Arc::clone(&self.inner),
            id: waiter_id,
            chat_id: effective_chat,
            armed: true,
        };

        loop {
            let notified = self.inner.notify.notified();
            tokio::pin!(notified);

            let delay = {
                let mut state = self.inner.state.lock().expect("queue lock poisoned");
                let now = Instant::now();
                self.inner.prune_hot_locked(&mut state, now, effective_chat);
                self.inner.prune_waiter_chats_locked(&mut state, now);
                if state.closed {
                    return Err(QueueReject::Closed);
                }
                let priority = if paid_broadcast {
                    self.inner.top_priority
                } else {
                    self.inner
                        .resolve_rule_locked(&state, resolved_rule.as_deref())
                        .1
                };
                let blocked_by_earlier = self
                    .inner
                    .higher_priority_ready_locked(&state, now, waiter_id, priority);
                if blocked_by_earlier {
                    notified.as_mut().enable();
                    Some(Duration::from_millis(1))
                } else {
                    match self.inner.wait_delay_locked(
                        &state,
                        now,
                        resolved_rule.as_deref(),
                        priority,
                        effective_chat,
                        paid_broadcast,
                    ) {
                        AdmitCheck::Ready => {
                            state.waiters.retain(|w| w.id != waiter_id);
                            if let Some(cid) = effective_chat
                                && let Some(bucket) = state.chats.get_mut(&cid)
                            {
                                bucket.pending = bucket.pending.saturating_sub(1);
                            }
                            self.inner.commit_admission_locked(
                                &mut state,
                                now,
                                resolved_rule.as_deref(),
                                effective_chat,
                                paid_broadcast,
                            );
                            guard.armed = false;
                            drop(state);
                            self.inner.notify.notify_waiters();
                            return Ok(Permit {
                                inner: Arc::clone(&self.inner),
                            });
                        }
                        AdmitCheck::Wait(delay) => {
                            notified.as_mut().enable();
                            delay
                        }
                    }
                }
            };

            match delay {
                Some(wait) => {
                    tokio::select! {
                        () = notified => {}
                        () = sleep(wait) => {}
                    }
                }
                None => notified.await,
            }
        }
    }

    fn try_admit_or_enqueue(
        &self,
        requested_rule: Option<&str>,
        chat_id: Option<i64>,
        paid_broadcast: bool,
    ) -> Result<EnqueueOutcome, QueueReject> {
        let mut state = self.inner.state.lock().expect("queue lock poisoned");
        let now = Instant::now();
        let effective_chat = if !paid_broadcast && self.inner.config.per_chat.is_some() {
            chat_id
        } else {
            None
        };
        self.inner.prune_hot_locked(&mut state, now, effective_chat);
        if !state.waiters.is_empty() {
            self.inner.prune_waiter_chats_locked(&mut state, now);
        }
        if state.closed {
            return Err(QueueReject::Closed);
        }
        let (resolved_rule, priority) = if paid_broadcast {
            (None, self.inner.top_priority)
        } else {
            self.inner.resolve_rule_locked(&state, requested_rule)
        };

        let blocked_by_earlier = !state.waiters.is_empty()
            && state.waiters.iter().any(|w| {
                w.priority <= priority
                    && self.inner.wait_delay_locked(
                        &state,
                        now,
                        w.rule_id.as_deref(),
                        w.priority,
                        w.chat_id,
                        w.paid_broadcast,
                    ) == AdmitCheck::Ready
            });
        if !blocked_by_earlier
            && self.inner.wait_delay_locked(
                &state,
                now,
                resolved_rule,
                priority,
                effective_chat,
                paid_broadcast,
            ) == AdmitCheck::Ready
        {
            self.inner.commit_admission_locked(
                &mut state,
                now,
                resolved_rule,
                effective_chat,
                paid_broadcast,
            );
            return Ok(EnqueueOutcome::Admitted(Permit {
                inner: Arc::clone(&self.inner),
            }));
        }

        if let Some(max_q) = self.inner.config.max_queue_size
            && state.waiters.len() >= max_q
        {
            return Err(QueueReject::Full);
        }

        let id = state.next_waiter_id;
        state.next_waiter_id = state.next_waiter_id.wrapping_add(1);
        if let Some(cid) = effective_chat {
            let limits = self.inner.config.per_chat.expect("checked above");
            let bucket = QueueInner::ensure_chat_bucket(&mut state, cid, limits, now);
            bucket.pending += 1;
            bucket.last_used = now;
        }
        let owned_rule = resolved_rule.map(str::to_owned);
        state.waiters.push(WaiterEntry {
            id,
            priority,
            rule_id: owned_rule.clone(),
            chat_id: effective_chat,
            paid_broadcast,
        });
        state.waiters.sort_by_key(|w| (w.priority, w.id));
        Ok(EnqueueOutcome::Queued((id, owned_rule, effective_chat)))
    }
}

impl Transformer for RequestQueue {
    fn transform<'a>(&'a self, request: RawRequest, next: Next<'a>) -> TransformFuture<'a> {
        // `getUpdates` always bypasses the outbound send queue.
        if request.method == GetUpdates::METHOD {
            return next.run(request);
        }
        let queue = self.clone();
        Box::pin(async move {
            let method = request.method;
            let permit_res = if request.paid_broadcast && request.rule.is_none() {
                queue.acquire_paid_broadcast().await
            } else {
                queue
                    .acquire(request.rule.as_deref(), request.target_chat_id)
                    .await
            };
            let _permit = permit_res.map_err(|reject| match reject {
                QueueReject::Full => ClientError::QueueFull { method },
                QueueReject::Closed => ClientError::QueueClosed { method },
            })?;
            next.run(request).await
        })
    }
}

enum EnqueueOutcome {
    Admitted(Permit),
    Queued((u64, Option<String>, Option<i64>)),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AdmitCheck {
    Ready,
    Wait(Option<Duration>),
}

impl QueueInner {
    fn resolve_rule_locked<'a>(
        &self,
        state: &SchedulerState,
        requested: Option<&'a str>,
    ) -> (Option<&'a str>, u8) {
        if let Some(name) = requested
            && let Some(bucket) = state.rule(name)
        {
            return (Some(name), bucket.rule.priority);
        }
        if let Some(default_bucket) = state.rule("default") {
            return (Some("default"), default_bucket.rule.priority);
        }
        (None, self.top_priority)
    }

    fn prune_global_and_rules_locked(&self, state: &mut SchedulerState, now: Instant) {
        prune_window(
            &mut state.overall_admissions,
            self.config.overall_window,
            now,
        );
        prune_window(
            &mut state.paid_broadcast_admissions,
            Duration::from_secs(1),
            now,
        );
        for bucket in &mut state.rules {
            prune_window(&mut bucket.admissions, bucket.rule.window, now);
        }
    }

    /// O(1) hot-path prune: cleans global/rule windows plus the single touched `chat_id`,
    /// running a full idle-chat sweep only once per amortized interval.
    fn prune_hot_locked(&self, state: &mut SchedulerState, now: Instant, chat_id: Option<i64>) {
        self.prune_global_and_rules_locked(state, now);
        let Some(limits) = self.config.per_chat else {
            return;
        };
        let sweep_interval = (limits.idle_ttl / 4)
            .clamp(Duration::from_millis(250), Duration::from_secs(5))
            .min(limits.idle_ttl);
        if now.saturating_duration_since(state.last_chat_sweep) >= sweep_interval {
            Self::sweep_idle_chats_locked(state, limits, now);
        } else if let Some(cid) = chat_id
            && let Some(bucket) = state.chats.get_mut(&cid)
        {
            prune_window(&mut bucket.admissions, bucket.window, now);
        }
    }

    fn prune_waiter_chats_locked(&self, state: &mut SchedulerState, now: Instant) {
        if self.config.per_chat.is_none() || state.waiters.is_empty() {
            return;
        }
        for idx in 0..state.waiters.len() {
            if let Some(cid) = state.waiters[idx].chat_id
                && let Some(bucket) = state.chats.get_mut(&cid)
            {
                prune_window(&mut bucket.admissions, bucket.window, now);
            }
        }
    }

    fn sweep_idle_chats_locked(state: &mut SchedulerState, limits: PerChatLimits, now: Instant) {
        state.chats.retain(|_, bucket| {
            prune_window(&mut bucket.admissions, bucket.window, now);
            bucket.pending > 0
                || !bucket.admissions.is_empty()
                || now.saturating_duration_since(bucket.last_used) < limits.idle_ttl
        });
        state.last_chat_sweep = now;
    }

    fn prune_locked(&self, state: &mut SchedulerState, now: Instant) {
        self.prune_global_and_rules_locked(state, now);
        if let Some(limits) = self.config.per_chat {
            Self::sweep_idle_chats_locked(state, limits, now);
        }
    }

    fn ensure_chat_bucket(
        state: &mut SchedulerState,
        chat_id: i64,
        limits: PerChatLimits,
        now: Instant,
    ) -> &mut ChatBucket {
        state.chats.entry(chat_id).or_insert_with(|| {
            let (rate, window) = if chat_id < 0 {
                (limits.group_rate.max(1), limits.group_window)
            } else {
                (limits.private_rate.max(1), limits.private_window)
            };
            ChatBucket {
                rate,
                window,
                admissions: VecDeque::new(),
                last_used: now,
                pending: 0,
            }
        })
    }

    fn overall_budget_for(&self, priority: u8) -> Option<u32> {
        let rate = self.config.overall_rate?;
        if priority <= self.top_priority {
            Some(rate.max(1))
        } else {
            Some(rate.saturating_sub(self.reserve).max(1))
        }
    }

    fn higher_priority_ready_locked(
        &self,
        state: &SchedulerState,
        now: Instant,
        my_id: u64,
        my_priority: u8,
    ) -> bool {
        for waiter in &state.waiters {
            if waiter.id == my_id {
                break;
            }
            if waiter.priority <= my_priority
                && self.wait_delay_locked(
                    state,
                    now,
                    waiter.rule_id.as_deref(),
                    waiter.priority,
                    waiter.chat_id,
                    waiter.paid_broadcast,
                ) == AdmitCheck::Ready
            {
                return true;
            }
        }
        false
    }

    fn wait_delay_locked(
        &self,
        state: &SchedulerState,
        now: Instant,
        rule_id: Option<&str>,
        priority: u8,
        chat_id: Option<i64>,
        paid_broadcast: bool,
    ) -> AdmitCheck {
        if let Some(max_conc) = self.config.max_concurrent
            && state.in_flight >= max_conc
        {
            return AdmitCheck::Wait(None);
        }

        if paid_broadcast {
            let wait = window_wait(
                &state.paid_broadcast_admissions,
                self.config.paid_broadcast_rate.max(1),
                Duration::from_secs(1),
                self.config.pacing,
                now,
            );
            return match wait {
                None => AdmitCheck::Ready,
                Some(delay) => AdmitCheck::Wait(Some(delay.max(Duration::from_nanos(1)))),
            };
        }

        let mut needed: Option<Duration> = None;

        if let Some(budget) = self.overall_budget_for(priority)
            && let Some(wait) = window_wait(
                &state.overall_admissions,
                budget,
                self.config.overall_window,
                self.config.pacing,
                now,
            )
        {
            needed = Some(needed.map_or(wait, |cur| cur.max(wait)));
        }

        if let Some(id) = rule_id
            && let Some(bucket) = state.rule(id)
            && let Some(wait) = window_wait(
                &bucket.admissions,
                bucket.rule.rate,
                bucket.rule.window,
                self.config.pacing,
                now,
            )
        {
            needed = Some(needed.map_or(wait, |cur| cur.max(wait)));
        }

        if let Some(cid) = chat_id
            && let Some(bucket) = state.chats.get(&cid)
            && let Some(wait) = window_wait(
                &bucket.admissions,
                bucket.rate,
                bucket.window,
                Pacing::Burst,
                now,
            )
        {
            needed = Some(needed.map_or(wait, |cur| cur.max(wait)));
        }

        match needed {
            None => AdmitCheck::Ready,
            Some(wait) => AdmitCheck::Wait(Some(wait.max(Duration::from_nanos(1)))),
        }
    }

    fn commit_admission_locked(
        &self,
        state: &mut SchedulerState,
        now: Instant,
        rule_id: Option<&str>,
        chat_id: Option<i64>,
        paid_broadcast: bool,
    ) {
        state.in_flight += 1;
        if paid_broadcast {
            state.paid_broadcast_admissions.push_back(now);
            return;
        }
        if self.config.overall_rate.is_some() {
            state.overall_admissions.push_back(now);
        }
        if let Some(id) = rule_id
            && let Some(bucket) = state.rule_mut(id)
        {
            bucket.admissions.push_back(now);
        }
        if let Some(cid) = chat_id
            && let Some(limits) = self.config.per_chat
        {
            let bucket = Self::ensure_chat_bucket(state, cid, limits, now);
            bucket.admissions.push_back(now);
            bucket.last_used = now;
        }
    }
}

fn prune_window(admissions: &mut VecDeque<Instant>, window: Duration, now: Instant) {
    while let Some(&ts) = admissions.front() {
        if now.saturating_duration_since(ts) >= window {
            admissions.pop_front();
        } else {
            break;
        }
    }
}

fn window_wait(
    admissions: &VecDeque<Instant>,
    rate: u32,
    window: Duration,
    pacing: Pacing,
    now: Instant,
) -> Option<Duration> {
    let rate_usize = rate.max(1) as usize;
    let mut wait: Option<Duration> = None;

    if admissions.len() >= rate_usize {
        let blocker_idx = admissions.len() - rate_usize;
        if let Some(&ts) = admissions.get(blocker_idx)
            && let Some(unlocks_at) = ts.checked_add(window)
            && unlocks_at > now
        {
            wait = Some(unlocks_at.saturating_duration_since(now));
        }
    }

    if pacing == Pacing::Smooth
        && let Some(&last) = admissions.back()
    {
        let spacing = window / rate.max(1);
        if let Some(next_allowed) = last.checked_add(spacing)
            && next_allowed > now
        {
            let gap = next_allowed.saturating_duration_since(now);
            wait = Some(wait.map_or(gap, |cur| cur.max(gap)));
        }
    }

    wait
}
