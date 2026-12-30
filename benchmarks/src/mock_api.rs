//! Local mock Telegram Bot API HTTP server and open-loop webhook load driver.
//!
//! Designed for two uses:
//! 1. In-process end-to-end Relega benchmarks over real loopback HTTP (`relega-telegram-reqwest`,
//!    `relega-tokio`, `relega-axum`).
//! 2. Standalone CLI server (`relega-bench mock`) against which any Telegram bot framework
//!    (`teloxide`, `telers`, `paperplane-tg`, `aiogram`, `grammY`, `telego`, etc.) can run
//!    identical polling or webhook benchmark workloads.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::net::SocketAddr;
use std::str;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use reqwest::Client as HttpClient;
use serde::Serialize;
use serde_json::{Value, json};
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::{Notify, Semaphore, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant as TokioInstant, sleep, sleep_until, timeout};

use crate::fixtures::bot_full_info_json;
use crate::stats::LatencySummary;

/// Telegram's hard deadline for answering a `pre_checkout_query`.
pub const PRE_CHECKOUT_DEADLINE: Duration = Duration::from_secs(10);

/// Errors returned while starting or driving the local mock Bot API server.
#[derive(Debug, Error)]
pub enum MockApiError {
    /// Failed to bind the loopback TCP listener.
    #[error("failed to bind mock Bot API listener: {0}")]
    Bind(#[from] io::Error),
    /// Failed to construct the webhook HTTP client.
    #[error("failed to build webhook load-driver HTTP client: {0}")]
    HttpClient(#[from] reqwest::Error),
}

/// Simulated network and fault-injection profile applied to outbound Bot API calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkProfile {
    /// Immediate loopback responses with zero artificial latency or injected errors.
    ZeroLatency,
    /// Simulated WAN latency with deterministic jitter and optional fault injection.
    Wan {
        /// Minimum response delay added to outbound Bot API calls.
        base_delay: Duration,
        /// Maximum additional deterministic jitter added on top of `base_delay`.
        max_jitter: Duration,
        /// Return HTTP `429` with `retry_after` on every Nth outbound mutation call.
        rate_limit_429_every: Option<u64>,
        /// `parameters.retry_after` value advertised in injected `429` responses.
        retry_after_secs: u64,
        /// Return HTTP `502` HTML error on every Nth outbound mutation call.
        transient_502_every: Option<u64>,
    },
}

impl NetworkProfile {
    /// Realistic WAN preset: 25–65 ms RTT, 1% `429 retry_after=1`, no 502s.
    #[must_use]
    pub const fn realistic_wan() -> Self {
        Self::Wan {
            base_delay: Duration::from_millis(25),
            max_jitter: Duration::from_millis(40),
            rate_limit_429_every: Some(100),
            retry_after_secs: 1,
            transient_502_every: None,
        }
    }

    /// Fast WAN preset tuned for quick benchmark runs: 10–25 ms RTT, 2% `429`.
    #[must_use]
    pub const fn fast_wan() -> Self {
        Self::Wan {
            base_delay: Duration::from_millis(10),
            max_jitter: Duration::from_millis(15),
            rate_limit_429_every: Some(50),
            retry_after_secs: 1,
            transient_502_every: None,
        }
    }
}

/// Configuration for [`MockBotApiServer`].
#[derive(Clone, Debug)]
pub struct MockApiConfig {
    /// Socket address to bind (use `127.0.0.1:0` for an ephemeral loopback port).
    pub bind_addr: SocketAddr,
    /// Expected bot token segment after `/bot`. Ignored when `accept_any_token` is `true`.
    pub bot_token: String,
    /// Accept requests for any `/bot<token>/<method>` path (convenient for third-party bots).
    pub accept_any_token: bool,
    /// Bot username returned by `getMe`.
    pub bot_username: String,
    /// Latency and error injection profile applied to outbound API methods.
    pub profile: NetworkProfile,
}

impl Default for MockApiConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            bot_token: String::from("123456:relega_bench_token"),
            accept_any_token: false,
            bot_username: String::from("relega_bench_bot"),
            profile: NetworkProfile::ZeroLatency,
        }
    }
}

/// Logical traffic bucket used to keep healthy, noisy-neighbor, and priority latencies separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrafficClass {
    /// Standard user chat traffic.
    Healthy,
    /// Intentionally slow or overloaded neighbor chat (for HOL isolation tests).
    Noisy,
    /// Deadline-sensitive updates such as `pre_checkout_query`.
    Priority,
    /// Background traffic whose outbound replies should not mix into interactive latency.
    Background,
}

/// Serializable snapshot of all counters and latency histograms captured by [`MockBotApiServer`].
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct MockApiStats {
    /// Total updates registered with the mock server (polling queue or webhook tracker).
    pub updates_injected: u64,
    /// Total updates handed out via `getUpdates` or pushed via [`WebhookDriver`].
    pub updates_delivered: u64,
    /// Highest polling `offset` acknowledged by the bot via `getUpdates`.
    pub max_acked_offset: i64,
    /// Total correlated outbound replies across all traffic classes.
    pub replies_correlated: u64,
    /// Total outbound replies that matched an already-answered query/update.
    pub duplicate_replies: u64,
    /// Outbound replies with no matching pending update (for example broadcast messages).
    pub uncorrelated_outbound: u64,
    /// Number of `answerPreCheckoutQuery` calls received after [`PRE_CHECKOUT_DEADLINE`].
    pub pre_checkout_expired: u64,
    /// Number of synthetic HTTP `429` responses injected by the WAN profile.
    pub injected_429: u64,
    /// Number of synthetic HTTP `502` responses injected by the WAN profile.
    pub injected_502: u64,
    /// Total calls received per Bot API method name.
    pub method_counts: BTreeMap<String, u64>,
    /// Webhook HTTP status code counts recorded by [`WebhookDriver`].
    pub webhook_status_counts: BTreeMap<u16, u64>,
    /// Webhook transport/connect errors recorded by [`WebhookDriver`].
    pub webhook_transport_errors: u64,
    /// End-to-end latency (`inject -> Bot API reply`) for [`TrafficClass::Healthy`].
    pub healthy_e2e: LatencySummary,
    /// End-to-end latency for [`TrafficClass::Noisy`].
    pub noisy_e2e: LatencySummary,
    /// End-to-end latency for [`TrafficClass::Priority`].
    pub priority_e2e: LatencySummary,
    /// Webhook HTTP `POST -> response` latency recorded by [`WebhookDriver`].
    pub webhook_http: LatencySummary,
}

#[derive(Clone)]
struct PendingUpdate {
    update_id: i64,
    payload: Value,
}

#[derive(Clone, Copy)]
struct TrackedEvent {
    injected_at: Instant,
    class: TrafficClass,
}

#[derive(Default)]
struct MetricsStore {
    method_counts: BTreeMap<String, u64>,
    webhook_status_counts: BTreeMap<u16, u64>,
    webhook_transport_errors: u64,
    duplicate_replies: u64,
    uncorrelated_outbound: u64,
    pre_checkout_expired: u64,
    healthy_e2e: Vec<Duration>,
    noisy_e2e: Vec<Duration>,
    priority_e2e: Vec<Duration>,
    webhook_http: Vec<Duration>,
}

#[derive(Default)]
struct CorrelationState {
    pending_by_chat: HashMap<i64, VecDeque<TrackedEvent>>,
    pending_by_update: HashMap<i64, TrackedEvent>,
    answered_updates: HashMap<i64, u64>,
    pending_callbacks: HashMap<String, TrackedEvent>,
    answered_callbacks: HashMap<String, u64>,
    pending_pre_checkouts: HashMap<String, TrackedEvent>,
    answered_pre_checkouts: HashMap<String, u64>,
    pending_inlines: HashMap<String, TrackedEvent>,
}

#[derive(Default)]
struct PollingQueue {
    /// Updates still unacknowledged by `getUpdates(offset)`.
    updates: VecDeque<PendingUpdate>,
    /// Highest `update_id` already handed to a `getUpdates` call while awaiting offset ack.
    delivered_up_to: i64,
}

struct SharedState {
    config: MockApiConfig,
    polling: Mutex<PollingQueue>,
    correlation: Mutex<CorrelationState>,
    metrics: Mutex<MetricsStore>,
    updates_available: Notify,
    reply_notify: Notify,
    shutting_down: AtomicBool,
    next_message_id: AtomicI64,
    updates_injected: AtomicU64,
    updates_delivered: AtomicU64,
    max_acked_offset: AtomicI64,
    replies_correlated: AtomicU64,
    outbound_mutation_seq: AtomicU64,
    injected_429: AtomicU64,
    injected_502: AtomicU64,
}

impl SharedState {
    fn lock_polling(&self) -> MutexGuard<'_, PollingQueue> {
        self.polling.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_correlation(&self) -> MutexGuard<'_, CorrelationState> {
        self.correlation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_metrics(&self) -> MutexGuard<'_, MetricsStore> {
        self.metrics.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn register_tracking(&self, update: &Value, class: TrafficClass, injected_at: Instant) {
        let mut corr = self.lock_correlation();
        let tracked = TrackedEvent { injected_at, class };
        if let Some(uid) = update.get("update_id").and_then(Value::as_i64) {
            corr.pending_by_update.insert(uid, tracked);
        }
        if let Some(chat_id) = update
            .get("message")
            .and_then(|m| m.get("chat"))
            .and_then(|c| c.get("id"))
            .and_then(Value::as_i64)
        {
            corr.pending_by_chat
                .entry(chat_id)
                .or_default()
                .push_back(tracked);
        }
        if let Some(cb) = update.get("callback_query") {
            if let Some(id) = cb.get("id").and_then(Value::as_str) {
                corr.pending_callbacks.insert(id.to_owned(), tracked);
            }
            if let Some(chat_id) = cb
                .get("message")
                .and_then(|m| m.get("chat"))
                .and_then(|c| c.get("id"))
                .and_then(Value::as_i64)
            {
                corr.pending_by_chat
                    .entry(chat_id)
                    .or_default()
                    .push_back(tracked);
            }
        }
        if let Some(pcq_id) = update
            .get("pre_checkout_query")
            .and_then(|p| p.get("id"))
            .and_then(Value::as_str)
        {
            corr.pending_pre_checkouts
                .insert(pcq_id.to_owned(), tracked);
        }
        if let Some(iq_id) = update
            .get("inline_query")
            .and_then(|q| q.get("id"))
            .and_then(Value::as_str)
        {
            corr.pending_inlines.insert(iq_id.to_owned(), tracked);
        }
    }

    fn record_latency(&self, class: TrafficClass, latency: Duration) {
        if class == TrafficClass::Background {
            return;
        }
        let mut metrics = self.lock_metrics();
        match class {
            TrafficClass::Healthy => metrics.healthy_e2e.push(latency),
            TrafficClass::Noisy => metrics.noisy_e2e.push(latency),
            TrafficClass::Priority => metrics.priority_e2e.push(latency),
            TrafficClass::Background => {}
        }
        drop(metrics);
        self.replies_correlated.fetch_add(1, Ordering::Relaxed);
        self.reply_notify.notify_waiters();
    }

    fn correlate_send_message(&self, params: &Value, now: Instant) {
        let tagged_uid = params
            .get("text")
            .and_then(Value::as_str)
            .and_then(extract_update_tag)
            .or_else(|| params.get("reply_to_message_id").and_then(Value::as_i64))
            .or_else(|| {
                params
                    .get("reply_parameters")
                    .and_then(|r| r.get("message_id"))
                    .and_then(Value::as_i64)
            });

        let mut corr = self.lock_correlation();
        if let Some(uid) = tagged_uid {
            if let Some(tracked) = corr.pending_by_update.remove(&uid) {
                corr.answered_updates.insert(uid, 1);
                if let Some(chat_id) = parse_chat_id(params)
                    && let Some(queue) = corr.pending_by_chat.get_mut(&chat_id)
                {
                    let _ = queue.pop_front();
                }
                drop(corr);
                self.record_latency(
                    tracked.class,
                    now.saturating_duration_since(tracked.injected_at),
                );
                return;
            }
            if let Some(count) = corr.answered_updates.get_mut(&uid) {
                *count += 1;
                drop(corr);
                self.lock_metrics().duplicate_replies += 1;
                return;
            }
        }

        if let Some(chat_id) = parse_chat_id(params)
            && let Some(queue) = corr.pending_by_chat.get_mut(&chat_id)
            && let Some(tracked) = queue.pop_front()
        {
            drop(corr);
            self.record_latency(
                tracked.class,
                now.saturating_duration_since(tracked.injected_at),
            );
            return;
        }
        drop(corr);
        self.lock_metrics().uncorrelated_outbound += 1;
    }

    fn correlate_callback(&self, params: &Value, now: Instant) {
        let Some(cb_id) = params.get("callback_query_id").and_then(Value::as_str) else {
            self.lock_metrics().uncorrelated_outbound += 1;
            return;
        };
        let mut corr = self.lock_correlation();
        if let Some(tracked) = corr.pending_callbacks.remove(cb_id) {
            corr.answered_callbacks.insert(cb_id.to_owned(), 1);
            drop(corr);
            self.record_latency(
                tracked.class,
                now.saturating_duration_since(tracked.injected_at),
            );
            return;
        }
        if let Some(count) = corr.answered_callbacks.get_mut(cb_id) {
            *count += 1;
            drop(corr);
            self.lock_metrics().duplicate_replies += 1;
            return;
        }
        drop(corr);
        self.lock_metrics().uncorrelated_outbound += 1;
    }

    fn correlate_pre_checkout(&self, params: &Value, now: Instant) {
        let Some(pcq_id) = params.get("pre_checkout_query_id").and_then(Value::as_str) else {
            self.lock_metrics().uncorrelated_outbound += 1;
            return;
        };
        let mut corr = self.lock_correlation();
        if let Some(tracked) = corr.pending_pre_checkouts.remove(pcq_id) {
            corr.answered_pre_checkouts.insert(pcq_id.to_owned(), 1);
            drop(corr);
            let elapsed = now.saturating_duration_since(tracked.injected_at);
            if elapsed > PRE_CHECKOUT_DEADLINE {
                self.lock_metrics().pre_checkout_expired += 1;
            }
            self.record_latency(tracked.class, elapsed);
            return;
        }
        if let Some(count) = corr.answered_pre_checkouts.get_mut(pcq_id) {
            *count += 1;
            drop(corr);
            self.lock_metrics().duplicate_replies += 1;
            return;
        }
        drop(corr);
        self.lock_metrics().uncorrelated_outbound += 1;
    }

    fn correlate_inline(&self, params: &Value, now: Instant) {
        let Some(iq_id) = params.get("inline_query_id").and_then(Value::as_str) else {
            self.lock_metrics().uncorrelated_outbound += 1;
            return;
        };
        let tracked = self.lock_correlation().pending_inlines.remove(iq_id);
        if let Some(tracked) = tracked {
            self.record_latency(
                tracked.class,
                now.saturating_duration_since(tracked.injected_at),
            );
        } else {
            self.lock_metrics().uncorrelated_outbound += 1;
        }
    }

    fn snapshot_stats(&self) -> MockApiStats {
        let metrics = self.lock_metrics();
        MockApiStats {
            updates_injected: self.updates_injected.load(Ordering::Relaxed),
            updates_delivered: self.updates_delivered.load(Ordering::Relaxed),
            max_acked_offset: self.max_acked_offset.load(Ordering::Relaxed),
            replies_correlated: self.replies_correlated.load(Ordering::Relaxed),
            duplicate_replies: metrics.duplicate_replies,
            uncorrelated_outbound: metrics.uncorrelated_outbound,
            pre_checkout_expired: metrics.pre_checkout_expired,
            injected_429: self.injected_429.load(Ordering::Relaxed),
            injected_502: self.injected_502.load(Ordering::Relaxed),
            method_counts: metrics.method_counts.clone(),
            webhook_status_counts: metrics.webhook_status_counts.clone(),
            webhook_transport_errors: metrics.webhook_transport_errors,
            healthy_e2e: LatencySummary::from_durations(&metrics.healthy_e2e),
            noisy_e2e: LatencySummary::from_durations(&metrics.noisy_e2e),
            priority_e2e: LatencySummary::from_durations(&metrics.priority_e2e),
            webhook_http: LatencySummary::from_durations(&metrics.webhook_http),
        }
    }
}

/// Running local mock Telegram Bot API HTTP server.
pub struct MockBotApiServer {
    addr: SocketAddr,
    state: Arc<SharedState>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    server_task: Option<JoinHandle<()>>,
}

impl MockBotApiServer {
    /// Bind and start the local mock Bot API HTTP server on the Tokio runtime.
    ///
    /// # Errors
    ///
    /// Returns [`MockApiError::Bind`] if the TCP listener cannot bind to [`MockApiConfig::bind_addr`].
    pub async fn start(config: MockApiConfig) -> Result<Self, MockApiError> {
        let listener = TcpListener::bind(config.bind_addr).await?;
        let addr = listener.local_addr()?;
        let state = Arc::new(SharedState {
            config,
            polling: Mutex::new(PollingQueue::default()),
            correlation: Mutex::new(CorrelationState::default()),
            metrics: Mutex::new(MetricsStore::default()),
            updates_available: Notify::new(),
            reply_notify: Notify::new(),
            shutting_down: AtomicBool::new(false),
            next_message_id: AtomicI64::new(1),
            updates_injected: AtomicU64::new(0),
            updates_delivered: AtomicU64::new(0),
            max_acked_offset: AtomicI64::new(0),
            replies_correlated: AtomicU64::new(0),
            outbound_mutation_seq: AtomicU64::new(0),
            injected_429: AtomicU64::new(0),
            injected_502: AtomicU64::new(0),
        });

        let app = Router::new()
            .route(
                "/bot{token}/{method}",
                post(handle_bot_api).get(handle_bot_api),
            )
            .route("/_bench/stats", get(handle_bench_stats))
            .route("/_bench/health", get(handle_bench_health))
            .with_state(Arc::clone(&state));

        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let shutdown_state = Arc::clone(&state);
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                    shutdown_state.shutting_down.store(true, Ordering::SeqCst);
                    shutdown_state.updates_available.notify_waiters();
                })
                .await;
        });

        Ok(Self {
            addr,
            state,
            shutdown_tx: Some(shutdown_tx),
            server_task: Some(server_task),
        })
    }

    /// Actual bound loopback socket address (useful when binding port `0`).
    #[must_use]
    pub const fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// HTTP base URL suitable for `ReqwestTransport::builder(token).base_url(...)` or
    /// third-party libraries (for example `http://127.0.0.1:8081`).
    #[must_use]
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Configured bot token.
    #[must_use]
    pub fn bot_token(&self) -> &str {
        &self.state.config.bot_token
    }

    /// Enqueue a single update for long-polling bots (`getUpdates`) and start E2E timing.
    pub fn enqueue_polling_update(&self, update: Value, class: TrafficClass) {
        let now = Instant::now();
        let update_id = update.get("update_id").and_then(Value::as_i64).unwrap_or(0);
        self.state.register_tracking(&update, class, now);
        self.state.updates_injected.fetch_add(1, Ordering::Relaxed);
        self.state.lock_polling().updates.push_back(PendingUpdate {
            update_id,
            payload: update,
        });
        self.state.updates_available.notify_waiters();
    }

    /// Enqueue a batch of updates for long-polling bots at once.
    pub fn enqueue_polling_batch(&self, updates: impl IntoIterator<Item = (Value, TrafficClass)>) {
        let now = Instant::now();
        let mut queue = self.state.lock_polling();
        let mut count = 0_u64;
        for (update, class) in updates {
            let update_id = update.get("update_id").and_then(Value::as_i64).unwrap_or(0);
            self.state.register_tracking(&update, class, now);
            queue.updates.push_back(PendingUpdate {
                update_id,
                payload: update,
            });
            count += 1;
        }
        drop(queue);
        if count > 0 {
            self.state
                .updates_injected
                .fetch_add(count, Ordering::Relaxed);
            self.state.updates_available.notify_waiters();
        }
    }

    /// Register an update that will be delivered via webhook push without placing it in `getUpdates`.
    pub fn track_webhook_update(&self, update: &Value, class: TrafficClass, injected_at: Instant) {
        self.state.register_tracking(update, class, injected_at);
        self.state.updates_injected.fetch_add(1, Ordering::Relaxed);
    }

    /// Create an open-loop [`WebhookDriver`] attached to this mock server's correlation metrics.
    ///
    /// # Errors
    ///
    /// Returns [`MockApiError::HttpClient`] if the internal `reqwest` pool cannot be built.
    pub fn webhook_driver(
        &self,
        target_url: impl Into<String>,
        secret_token: Option<String>,
        max_connections: usize,
    ) -> Result<WebhookDriver, MockApiError> {
        let http = HttpClient::builder()
            .pool_max_idle_per_host(max_connections.max(1))
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(WebhookDriver {
            http,
            target_url: target_url.into(),
            secret_token,
            limiter: Arc::new(Semaphore::new(max_connections.max(1))),
            state: Arc::clone(&self.state),
        })
    }

    /// Wait until at least `target_replies` correlated replies have been observed or `deadline` elapses.
    ///
    /// Returns `true` if `target_replies` was reached before timeout.
    pub async fn wait_for_replies(&self, target_replies: u64, deadline: Duration) -> bool {
        timeout(deadline, async {
            loop {
                if self.state.replies_correlated.load(Ordering::Relaxed) >= target_replies {
                    return;
                }
                self.state.reply_notify.notified().await;
            }
        })
        .await
        .is_ok()
    }

    /// Wait until total calls to `method` reach at least `target_calls` or `deadline` elapses.
    pub async fn wait_for_method_calls(
        &self,
        method: &str,
        target_calls: u64,
        deadline: Duration,
    ) -> bool {
        timeout(deadline, async {
            loop {
                let count = self
                    .state
                    .lock_metrics()
                    .method_counts
                    .get(method)
                    .copied()
                    .unwrap_or(0);
                if count >= target_calls {
                    return;
                }
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .is_ok()
    }

    /// Capture an immutable snapshot of all server metrics and latency percentiles.
    #[must_use]
    pub fn stats(&self) -> MockApiStats {
        self.state.snapshot_stats()
    }

    /// Reset all counters, latency buffers, and correlation queues (useful after warm-up).
    pub fn reset_stats(&self) {
        *self.state.lock_metrics() = MetricsStore::default();
        *self.state.lock_correlation() = CorrelationState::default();
        self.state.updates_injected.store(0, Ordering::Relaxed);
        self.state.updates_delivered.store(0, Ordering::Relaxed);
        self.state.replies_correlated.store(0, Ordering::Relaxed);
        self.state.injected_429.store(0, Ordering::Relaxed);
        self.state.injected_502.store(0, Ordering::Relaxed);
    }

    /// Gracefully shut down the mock Bot API HTTP server.
    pub async fn shutdown(mut self) {
        self.state.shutting_down.store(true, Ordering::SeqCst);
        self.state.updates_available.notify_waiters();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.server_task.take() {
            let _ = timeout(Duration::from_secs(2), task).await;
        }
    }
}

/// Open-loop HTTP webhook load driver pushing updates to any Telegram webhook endpoint.
#[derive(Clone)]
pub struct WebhookDriver {
    http: HttpClient,
    target_url: String,
    secret_token: Option<String>,
    limiter: Arc<Semaphore>,
    state: Arc<SharedState>,
}

impl WebhookDriver {
    /// Push a single update payload to the webhook endpoint, recording HTTP and E2E timings.
    pub async fn push_update(&self, update: Value, class: TrafficClass) -> Option<u16> {
        let body = serde_json::to_vec(&update).expect("serialize update JSON");
        let injected_at = Instant::now();
        self.state.register_tracking(&update, class, injected_at);
        self.state.updates_injected.fetch_add(1, Ordering::Relaxed);
        self.send_raw_body(body, self.secret_token.as_deref(), true)
            .await
    }

    /// Push a raw body with an explicit secret header override (for `401` / `413` edge tests).
    pub async fn push_raw(&self, body: Vec<u8>, secret_override: Option<&str>) -> Option<u16> {
        self.send_raw_body(body, secret_override, false).await
    }

    /// Push updates in open-loop mode at `rate_per_sec` updates/s (or unpaced when `rate_per_sec == 0`).
    ///
    /// Scheduling each dispatch off the wall-clock origin prevents Coordinated Omission:
    /// slow webhook responses never slow down the arrival schedule of subsequent updates.
    pub async fn push_open_loop(&self, updates: Vec<(Value, TrafficClass)>, rate_per_sec: f64) {
        let mut tasks = JoinSet::new();
        let origin = TokioInstant::now();
        let interval = if rate_per_sec > 0.0 {
            Some(Duration::from_secs_f64(1.0 / rate_per_sec))
        } else {
            None
        };

        for (idx, (update, class)) in updates.into_iter().enumerate() {
            if let Some(step) = interval
                && let Ok(mult) = u32::try_from(idx)
            {
                let scheduled = origin + step.saturating_mul(mult);
                if scheduled > TokioInstant::now() {
                    sleep_until(scheduled).await;
                }
            }
            let driver = self.clone();
            tasks.spawn(async move {
                let _ = driver.push_update(update, class).await;
            });
        }

        while tasks.join_next().await.is_some() {}
    }

    async fn send_raw_body(
        &self,
        body: Vec<u8>,
        secret: Option<&str>,
        count_delivered: bool,
    ) -> Option<u16> {
        let Ok(_permit) = self.limiter.clone().acquire_owned().await else {
            return None;
        };
        let started = Instant::now();
        let mut req = self
            .http
            .post(&self.target_url)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body);
        if let Some(token) = secret {
            req = req.header("x-telegram-bot-api-secret-token", token);
        }
        if let Ok(resp) = req.send().await {
            let status = resp.status().as_u16();
            let _ = resp.bytes().await;
            let elapsed = started.elapsed();
            if count_delivered && (200..300).contains(&status) {
                self.state.updates_delivered.fetch_add(1, Ordering::Relaxed);
            }
            let mut metrics = self.state.lock_metrics();
            *metrics.webhook_status_counts.entry(status).or_insert(0) += 1;
            metrics.webhook_http.push(elapsed);
            Some(status)
        } else {
            self.state.lock_metrics().webhook_transport_errors += 1;
            None
        }
    }
}

async fn handle_bench_health() -> impl IntoResponse {
    (StatusCode::OK, "ok")
}

async fn handle_bench_stats(State(state): State<Arc<SharedState>>) -> Response {
    let body = serde_json::to_vec(&state.snapshot_stats()).expect("serialize stats");
    json_response(StatusCode::OK, body)
}

async fn handle_bot_api(
    State(state): State<Arc<SharedState>>,
    Path((token, raw_method)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !state.config.accept_any_token && token != state.config.bot_token {
        return telegram_error_response(StatusCode::UNAUTHORIZED, 401, "Unauthorized", None);
    }

    // Telegram Bot API treats method names case-insensitively (for example teloxide sends
    // `SendMessage` / `GetUpdates`, while other clients send `sendMessage` / `getUpdates`).
    let method = normalize_method_name(&raw_method);

    let params = decode_params(&headers, &body, &query);
    {
        let mut metrics = state.lock_metrics();
        *metrics.method_counts.entry(method.clone()).or_insert(0) += 1;
    }

    match method.as_str() {
        "getMe" => {
            let bot_id = state
                .config
                .bot_token
                .split_once(':')
                .and_then(|(id, _)| id.parse::<i64>().ok())
                .unwrap_or(100_000);
            let payload = json!({
                "ok": true,
                "result": bot_full_info_json(bot_id, &state.config.bot_username)
            });
            json_value_response(StatusCode::OK, &payload)
        }
        "getUpdates" => handle_get_updates(&state, &params).await,
        "setWebhook" | "deleteWebhook" | "setMyCommands" | "deleteMyCommands" => {
            json_value_response(StatusCode::OK, &json!({ "ok": true, "result": true }))
        }
        "getWebhookInfo" => json_value_response(
            StatusCode::OK,
            &json!({
                "ok": true,
                "result": {
                    "url": "",
                    "has_custom_certificate": false,
                    "pending_update_count": 0
                }
            }),
        ),
        _ => handle_outbound_mutation(&state, &method, &params).await,
    }
}

async fn handle_get_updates(state: &Arc<SharedState>, params: &Value) -> Response {
    let offset = params.get("offset").and_then(parse_i64_value).unwrap_or(0);
    let limit = usize::try_from(
        params
            .get("limit")
            .and_then(parse_i64_value)
            .unwrap_or(100)
            .clamp(1, 100),
    )
    .unwrap_or(100);
    let wait_secs = u64::try_from(
        params
            .get("timeout")
            .and_then(parse_i64_value)
            .unwrap_or(0)
            .clamp(0, 60),
    )
    .unwrap_or(0);

    if offset > 0 {
        state.max_acked_offset.fetch_max(offset, Ordering::Relaxed);
    }

    let deadline = Instant::now() + Duration::from_secs(wait_secs);
    loop {
        let batch = {
            let mut queue = state.lock_polling();
            if offset > 0 {
                while queue.updates.front().is_some_and(|u| u.update_id < offset) {
                    let _ = queue.updates.pop_front();
                }
            }
            let mut out = Vec::with_capacity(limit.min(queue.updates.len()));
            let mut max_delivered = queue.delivered_up_to;
            for pending in &queue.updates {
                if out.len() >= limit {
                    break;
                }
                if pending.update_id >= offset {
                    out.push(pending.payload.clone());
                    max_delivered = max_delivered.max(pending.update_id);
                }
            }
            queue.delivered_up_to = max_delivered;
            out
        };

        if !batch.is_empty()
            || wait_secs == 0
            || state.shutting_down.load(Ordering::SeqCst)
            || Instant::now() >= deadline
        {
            if !batch.is_empty() {
                state
                    .updates_delivered
                    .fetch_add(u64::try_from(batch.len()).unwrap_or(0), Ordering::Relaxed);
            }
            return json_value_response(StatusCode::OK, &json!({ "ok": true, "result": batch }));
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        let notified = state.updates_available.notified();
        let _ = timeout(remaining.min(Duration::from_millis(250)), notified).await;
    }
}

async fn handle_outbound_mutation(
    state: &Arc<SharedState>,
    method: &str,
    params: &Value,
) -> Response {
    let seq = state.outbound_mutation_seq.fetch_add(1, Ordering::Relaxed) + 1;
    if let NetworkProfile::Wan {
        base_delay,
        max_jitter,
        rate_limit_429_every,
        retry_after_secs,
        transient_502_every,
    } = state.config.profile
    {
        let delay = compute_deterministic_delay(seq, base_delay, max_jitter);
        if !delay.is_zero() {
            sleep(delay).await;
        }
        if let Some(every) = rate_limit_429_every
            && every > 0
            && seq.is_multiple_of(every)
        {
            state.injected_429.fetch_add(1, Ordering::Relaxed);
            return telegram_error_response(
                StatusCode::TOO_MANY_REQUESTS,
                429,
                &format!("Too Many Requests: retry after {retry_after_secs}"),
                Some(retry_after_secs),
            );
        }
        if let Some(every) = transient_502_every
            && every > 0
            && seq.is_multiple_of(every)
        {
            state.injected_502.fetch_add(1, Ordering::Relaxed);
            return (
                StatusCode::BAD_GATEWAY,
                [(header::CONTENT_TYPE, HeaderValue::from_static("text/html"))],
                "<html><body>502 Bad Gateway</body></html>",
            )
                .into_response();
        }
    }

    let now = Instant::now();
    match method {
        "sendMessage" | "editMessageText" | "sendPhoto" => {
            state.correlate_send_message(params, now);
            let msg_id = state.next_message_id.fetch_add(1, Ordering::Relaxed);
            let chat_id = parse_chat_id(params).unwrap_or(1);
            let text = params.get("text").and_then(Value::as_str).unwrap_or("ok");
            let payload = json!({
                "ok": true,
                "result": {
                    "message_id": msg_id,
                    "date": 1_766_900_000_i64,
                    "chat": {
                        "id": chat_id,
                        "type": if chat_id < 0 { "supergroup" } else { "private" }
                    },
                    "text": text
                }
            });
            json_value_response(StatusCode::OK, &payload)
        }
        "answerCallbackQuery" => {
            state.correlate_callback(params, now);
            json_value_response(StatusCode::OK, &json!({ "ok": true, "result": true }))
        }
        "answerPreCheckoutQuery" => {
            state.correlate_pre_checkout(params, now);
            json_value_response(StatusCode::OK, &json!({ "ok": true, "result": true }))
        }
        "answerInlineQuery" => {
            state.correlate_inline(params, now);
            json_value_response(StatusCode::OK, &json!({ "ok": true, "result": true }))
        }
        "deleteMessage" | "editMessageReplyMarkup" | "sendChatAction" | "setMessageReaction" => {
            json_value_response(StatusCode::OK, &json!({ "ok": true, "result": true }))
        }
        _ => json_value_response(StatusCode::OK, &json!({ "ok": true, "result": true })),
    }
}

fn normalize_method_name(raw: &str) -> String {
    let mut bytes = raw.as_bytes().to_vec();
    if let Some(first) = bytes.first_mut() {
        first.make_ascii_lowercase();
    }
    String::from_utf8(bytes).unwrap_or_else(|_| raw.to_owned())
}

fn compute_deterministic_delay(seq: u64, base: Duration, max_jitter: Duration) -> Duration {
    if max_jitter.is_zero() {
        return base;
    }
    let mix = seq
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .rotate_left(27)
        .wrapping_mul(0x517C_C1B7_2722_0A95);
    let max_us = u64::try_from(max_jitter.as_micros()).unwrap_or(u64::MAX);
    let jitter_us = if max_us > 0 { mix % (max_us + 1) } else { 0 };
    base + Duration::from_micros(jitter_us)
}

fn decode_params(headers: &HeaderMap, body: &Bytes, query: &HashMap<String, String>) -> Value {
    if !body.is_empty() {
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if content_type.contains("application/x-www-form-urlencoded") {
            let mut map = serde_json::Map::new();
            for pair in body.split(|&b| b == b'&') {
                if let Some(eq) = pair.iter().position(|&b| b == b'=') {
                    let k = percent_decode(&pair[..eq]);
                    let v = percent_decode(&pair[eq + 1..]);
                    map.insert(k, Value::String(v));
                }
            }
            return Value::Object(map);
        }
        if content_type.contains("multipart/form-data")
            && let Some(val) = decode_multipart(content_type, body)
        {
            return val;
        }
        if let Ok(val) = serde_json::from_slice::<Value>(body) {
            return val;
        }
    }
    if !query.is_empty() {
        let mut map = serde_json::Map::new();
        for (k, v) in query {
            map.insert(k.clone(), Value::String(v.clone()));
        }
        return Value::Object(map);
    }
    Value::Object(serde_json::Map::new())
}

fn decode_multipart(content_type: &str, body: &Bytes) -> Option<Value> {
    let boundary = content_type.split(';').find_map(|part| {
        let trimmed = part.trim();
        trimmed
            .strip_prefix("boundary=")
            .map(|b| b.trim_matches('"'))
    })?;
    let raw = str::from_utf8(body).ok()?;
    let delim = format!("--{boundary}");
    let mut map = serde_json::Map::new();
    for segment in raw.split(&delim) {
        let segment = segment.trim_start_matches("\r\n");
        if segment.is_empty() || segment.starts_with("--") {
            continue;
        }
        let Some((headers_part, value_part)) = segment.split_once("\r\n\r\n") else {
            continue;
        };
        let Some(name) = headers_part.split(';').find_map(|item| {
            item.trim()
                .strip_prefix("name=")
                .map(|n| n.trim_matches('"'))
        }) else {
            continue;
        };
        let value = value_part.trim_end_matches("\r\n");
        map.insert(name.to_owned(), Value::String(value.to_owned()));
    }
    Some(Value::Object(map))
}

fn percent_decode(input: &[u8]) -> String {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if input[i] == b'%'
            && i + 2 < input.len()
            && let (Some(hi), Some(lo)) = (hex_val(input[i + 1]), hex_val(input[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_i64_value(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
}

fn parse_chat_id(params: &Value) -> Option<i64> {
    params.get("chat_id").and_then(parse_i64_value)
}

/// Extract optional `[#12345]` update tag from reply text for exact correlation when
/// multiple messages target the same chat concurrently.
fn extract_update_tag(text: &str) -> Option<i64> {
    let rest = text.split("[#").nth(1)?;
    let digits = rest.split(']').next()?;
    digits.parse::<i64>().ok()
}

fn json_value_response(status: StatusCode, value: &Value) -> Response {
    let bytes = serde_json::to_vec(value).expect("serialize JSON response");
    json_response(status, bytes)
}

fn json_response(status: StatusCode, body: Vec<u8>) -> Response {
    (
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        body,
    )
        .into_response()
}

fn telegram_error_response(
    status: StatusCode,
    error_code: i64,
    description: &str,
    retry_after: Option<u64>,
) -> Response {
    let mut body = json!({
        "ok": false,
        "error_code": error_code,
        "description": description
    });
    if let Some(secs) = retry_after {
        body["parameters"] = json!({ "retry_after": secs });
    }
    json_value_response(status, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_optional_update_tag() {
        assert_eq!(extract_update_tag("reply [#42] ok"), Some(42));
        assert_eq!(extract_update_tag("plain text"), None);
    }

    #[test]
    fn deterministic_delay_stays_within_bounds() {
        let base = Duration::from_millis(10);
        let jitter = Duration::from_millis(15);
        for seq in 1..=200 {
            let d = compute_deterministic_delay(seq, base, jitter);
            assert!(d >= base && d <= base + jitter, "seq {seq}: {d:?}");
        }
    }
}
