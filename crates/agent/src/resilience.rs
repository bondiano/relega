//! Production HTTP resilience (`HttpResilienceConfig`), exponential backoff with jitter and
//! `Retry-After` parsing, pre-first-token streaming retry ([`ResilientProvider`]), circuit-breaking
//! ordered failover ([`FallbackProvider`]), and role-based routing ([`ModelRouter`]).

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(any(feature = "openai-compat", feature = "anthropic", feature = "gemini"))]
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;
use tokio::time::sleep;
use tracing::warn;

use crate::provider::{
    LlmFuture, LlmProvider, LlmRequest, LlmResponse, LlmStreamResponse, ProviderError,
};

/// Default TCP/TLS connection timeout (10 seconds).
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Default non-streaming request timeout (60 seconds).
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Default maximum silence window between streaming SSE chunks (30 seconds).
pub const DEFAULT_STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Default maximum transient retry attempts (3 retries = up to 4 total attempts).
pub const DEFAULT_MAX_RETRIES: u32 = 3;
/// Default initial exponential backoff delay (250 ms).
pub const DEFAULT_BASE_BACKOFF: Duration = Duration::from_millis(250);
/// Default maximum exponential backoff delay (15 seconds).
pub const DEFAULT_MAX_BACKOFF: Duration = Duration::from_secs(15);

/// Shared timeout and retry policy applied across LLM, embedding, and voice HTTP clients.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpResilienceConfig {
    /// TCP/TLS connection timeout.
    pub connect_timeout: Duration,
    /// Total request timeout for non-streaming calls.
    pub request_timeout: Duration,
    /// Maximum idle gap between streaming SSE frames before aborting with `ProviderError::Timeout`.
    pub stream_idle_timeout: Duration,
    /// Maximum retry attempts on transient errors (`429`, `500`, `502`, `503`, `529`, transport, timeout).
    pub max_retries: u32,
    /// Initial backoff delay before attempt 1.
    pub base_backoff: Duration,
    /// Maximum backoff cap (also bounds parsed `Retry-After` hints).
    pub max_backoff: Duration,
    /// Maximum jitter percentage in `0..=50` applied to backoff delays to prevent thundering herds.
    pub jitter_percent: u8,
}

impl Default for HttpResilienceConfig {
    fn default() -> Self {
        Self {
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            stream_idle_timeout: DEFAULT_STREAM_IDLE_TIMEOUT,
            max_retries: DEFAULT_MAX_RETRIES,
            base_backoff: DEFAULT_BASE_BACKOFF,
            max_backoff: DEFAULT_MAX_BACKOFF,
            jitter_percent: 25,
        }
    }
}

impl HttpResilienceConfig {
    /// Build a zero-retry configuration keeping strict connect/request/stream timeouts.
    #[must_use]
    pub fn no_retries() -> Self {
        Self {
            max_retries: 0,
            ..Self::default()
        }
    }

    /// Override connect, request, and stream-idle timeouts.
    #[must_use]
    pub const fn with_timeouts(
        mut self,
        connect: Duration,
        request: Duration,
        stream_idle: Duration,
    ) -> Self {
        self.connect_timeout = connect;
        self.request_timeout = request;
        self.stream_idle_timeout = stream_idle;
        self
    }

    /// Override retry count and backoff window.
    #[must_use]
    pub const fn with_retries(
        mut self,
        max_retries: u32,
        base_backoff: Duration,
        max_backoff: Duration,
    ) -> Self {
        self.max_retries = max_retries;
        self.base_backoff = base_backoff;
        self.max_backoff = max_backoff;
        self
    }

    /// Compute the sleep duration before retry `attempt` (`0`-indexed) honoring an optional
    /// server `Retry-After` hint and bounded deterministic jitter.
    #[must_use]
    pub fn backoff_delay(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {
        let base_ms = u64::try_from(self.base_backoff.as_millis()).unwrap_or(250);
        let max_ms = u64::try_from(self.max_backoff.as_millis()).unwrap_or(15_000);
        let exp_ms = base_ms
            .saturating_mul(1_u64.checked_shl(attempt.min(10)).unwrap_or(u64::MAX))
            .min(max_ms);
        let target_ms = match retry_after {
            Some(hint) => {
                let hint_ms = u64::try_from(hint.as_millis()).unwrap_or(max_ms);
                hint_ms.max(exp_ms).min(max_ms)
            }
            None => exp_ms,
        };
        let jitter_pct = u64::from(self.jitter_percent.min(50));
        if jitter_pct == 0 || target_ms == 0 {
            return Duration::from_millis(target_ms);
        }
        let jitter_span = target_ms.saturating_mul(jitter_pct) / 100;
        if jitter_span == 0 {
            return Duration::from_millis(target_ms);
        }
        let salt = next_jitter_salt();
        let delta = salt % (jitter_span.saturating_add(1));
        Duration::from_millis(target_ms.saturating_add(delta).min(max_ms))
    }
}

static JITTER_COUNTER: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);

fn next_jitter_salt() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_u64, |d| u64::from(d.subsec_nanos()));
    let prev = JITTER_COUNTER.fetch_add(0x517c_c1b7_2722_0a95, Ordering::Relaxed);
    let mut x = prev ^ nanos.rotate_left(17);
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Build a configured `reqwest::Client` applying `connect_timeout` and `request_timeout`.
#[cfg(any(feature = "openai-compat", feature = "anthropic", feature = "gemini"))]
#[must_use]
pub fn build_http_client(config: &HttpResilienceConfig) -> Client {
    Client::builder()
        .connect_timeout(config.connect_timeout)
        .timeout(config.request_timeout)
        .build()
        .unwrap_or_else(|_| Client::new())
}

/// Build a streaming-safe `reqwest::Client` with `connect_timeout` only (idle timeouts are
/// enforced per SSE chunk via `stream_idle_timeout` so long generations never abort mid-stream).
#[cfg(any(feature = "openai-compat", feature = "anthropic", feature = "gemini"))]
#[must_use]
pub fn build_stream_http_client(config: &HttpResilienceConfig) -> Client {
    Client::builder()
        .connect_timeout(config.connect_timeout)
        .build()
        .unwrap_or_else(|_| Client::new())
}

/// Parse an HTTP `Retry-After` header (integer seconds or millisecond float).
#[must_use]
pub fn parse_retry_after(header_value: &str) -> Option<Duration> {
    let trimmed = header_value.trim();
    if let Ok(secs) = trimmed.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    if let Ok(secs_f) = trimmed.parse::<f64>()
        && secs_f.is_finite()
        && secs_f >= 0.0
    {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped finite non-negative seconds converted to milliseconds"
        )]
        let ms = (secs_f.min(3_600.0) * 1_000.0) as u64;
        return Some(Duration::from_millis(ms));
    }
    None
}

/// True when HTTP status code represents a transient rate-limit or upstream overload (`429/5xx/529`).
#[must_use]
pub const fn is_retryable_http_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500 | 502 | 503 | 504 | 529)
}

/// True when a [`ProviderError`] is eligible for automatic retry or fallback to the next provider.
///
/// Client errors (`400`, `401`, `403`, `404`), malformed JSON decodes, and post-first-token
/// [`ProviderError::StreamInterrupted`] are NEVER retried or failed over silently.
#[must_use]
pub const fn is_retryable_provider_error(err: &ProviderError) -> bool {
    match err {
        ProviderError::Transport(_) | ProviderError::Timeout(_) => true,
        ProviderError::Api { status, .. } => is_retryable_http_status(*status),
        ProviderError::Decode(_) | ProviderError::StreamInterrupted(_) => false,
    }
}

/// Extract an optional `Retry-After` hint attached to a [`ProviderError`].
#[must_use]
pub const fn provider_error_retry_after(err: &ProviderError) -> Option<Duration> {
    match err {
        ProviderError::Api {
            retry_after_ms: Some(ms),
            ..
        } => Some(Duration::from_millis(*ms)),
        _ => None,
    }
}

/// Decorator wrapping any [`LlmProvider`] with exponential backoff retries + `Retry-After`
/// handling, strictly enforcing **pre-first-token** retry safety for streaming calls.
#[derive(Clone)]
pub struct ResilientProvider<P> {
    inner: P,
    config: HttpResilienceConfig,
}

impl<P: fmt::Debug> fmt::Debug for ResilientProvider<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResilientProvider")
            .field("inner", &self.inner)
            .field("config", &self.config)
            .finish()
    }
}

impl<P: LlmProvider> ResilientProvider<P> {
    /// Wrap `inner` with `config` retry and timeout policies.
    #[must_use]
    pub const fn new(inner: P, config: HttpResilienceConfig) -> Self {
        Self { inner, config }
    }

    /// Borrow the underlying resilience configuration.
    #[must_use]
    pub const fn config(&self) -> &HttpResilienceConfig {
        &self.config
    }
}

impl<P: LlmProvider> LlmProvider for ResilientProvider<P> {
    fn provider_name(&self) -> &'static str {
        self.inner.provider_name()
    }

    fn complete(&self, request: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {
        Box::pin(async move {
            let mut attempt = 0_u32;
            loop {
                match self.inner.complete(request.clone()).await {
                    Ok(resp) => return Ok(resp),
                    Err(err)
                        if attempt < self.config.max_retries
                            && is_retryable_provider_error(&err) =>
                    {
                        let delay = self
                            .config
                            .backoff_delay(attempt, provider_error_retry_after(&err));
                        warn!(
                            provider = self.inner.provider_name(),
                            attempt = attempt + 1,
                            max_retries = self.config.max_retries,
                            delay_ms = delay.as_millis(),
                            error = %err,
                            "retrying transient LLM error"
                        );
                        attempt += 1;
                        sleep(delay).await;
                    }
                    Err(err) => return Err(err),
                }
            }
        })
    }

    fn stream_complete_to(
        &self,
        request: LlmRequest,
        delta_tx: Option<UnboundedSender<String>>,
    ) -> LlmFuture<'_, Result<LlmStreamResponse, ProviderError>> {
        Box::pin(async move {
            let mut attempt = 0_u32;
            loop {
                let emitted_any = Arc::new(AtomicBool::new(false));
                let (probe_tx, forward_handle) =
                    spawn_stream_probe(delta_tx.clone(), Arc::clone(&emitted_any));
                let result = self
                    .inner
                    .stream_complete_to(request.clone(), probe_tx)
                    .await;
                if let Some(handle) = forward_handle {
                    let _ = handle.await;
                }
                match result {
                    Ok(resp) => return Ok(resp),
                    Err(err) => {
                        if emitted_any.load(Ordering::SeqCst) {
                            return Err(match err {
                                ProviderError::StreamInterrupted(msg) => {
                                    ProviderError::StreamInterrupted(msg)
                                }
                                other => ProviderError::StreamInterrupted(other.to_string()),
                            });
                        }
                        if attempt < self.config.max_retries && is_retryable_provider_error(&err) {
                            let delay = self
                                .config
                                .backoff_delay(attempt, provider_error_retry_after(&err));
                            warn!(
                                provider = self.inner.provider_name(),
                                attempt = attempt + 1,
                                delay_ms = delay.as_millis(),
                                error = %err,
                                "retrying pre-first-token streaming LLM error"
                            );
                            attempt += 1;
                            sleep(delay).await;
                            continue;
                        }
                        return Err(err);
                    }
                }
            }
        })
    }
}

fn spawn_stream_probe(
    downstream: Option<UnboundedSender<String>>,
    emitted_any: Arc<AtomicBool>,
) -> (Option<UnboundedSender<String>>, Option<JoinHandle<()>>) {
    let Some(downstream) = downstream else {
        return (None, None);
    };
    let (tx, mut rx) = unbounded_channel::<String>();
    let handle = tokio::spawn(async move {
        while let Some(chunk) = rx.recv().await {
            if !chunk.is_empty() {
                emitted_any.store(true, Ordering::SeqCst);
            }
            let _ = downstream.send(chunk);
        }
    });
    (Some(tx), Some(handle))
}

/// Circuit-breaker tuning applied per provider inside [`FallbackProvider`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CircuitBreakerConfig {
    /// Consecutive transient failures required to trip the breaker open (default: `3`).
    pub failure_threshold: u32,
    /// Cooldown duration before probing an open provider again in half-open mode (default: `30s`).
    pub open_cooldown: Duration,
}

impl Default for CircuitBreakerConfig {
    fn default() -> Self {
        Self {
            failure_threshold: 3,
            open_cooldown: Duration::from_secs(30),
        }
    }
}

#[derive(Debug, Default)]
struct BreakerState {
    consecutive_failures: u32,
    open_until: Option<Instant>,
}

impl BreakerState {
    fn allows_request(&self, now: Instant) -> bool {
        self.open_until.is_none_or(|until| now >= until)
    }

    fn record_success(&mut self) {
        self.consecutive_failures = 0;
        self.open_until = None;
    }

    fn record_transient_failure(&mut self, cfg: CircuitBreakerConfig, now: Instant) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures >= cfg.failure_threshold.max(1) {
            self.open_until = Some(now + cfg.open_cooldown);
        }
    }
}

/// Entry inside a [`FallbackProvider`] chain optionally overriding the target model identifier.
#[derive(Clone)]
pub struct FallbackEntry {
    /// Underlying dynamic LLM provider.
    pub provider: Arc<dyn LlmProvider>,
    /// Optional model name override when failing over to this provider (e.g. `"gpt-4o-mini"`
    /// when primary `"claude-sonnet-4-5"` fails).
    pub model_override: Option<String>,
}

impl fmt::Debug for FallbackEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FallbackEntry")
            .field("provider", &self.provider.provider_name())
            .field("model_override", &self.model_override)
            .finish()
    }
}

/// Ordered failover [`LlmProvider`] chain with per-provider circuit breakers.
///
/// Fails over strictly on transient errors (`429`, `5xx`, `529`, timeout, transport) and
/// **only before the first streamed token**; client errors (`400`, `401`, `403`) and mid-stream
/// `StreamInterrupted` errors propagate immediately.
#[derive(Clone)]
pub struct FallbackProvider {
    entries: Vec<FallbackEntry>,
    breakers: Arc<Vec<Mutex<BreakerState>>>,
    breaker_config: CircuitBreakerConfig,
}

impl fmt::Debug for FallbackProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FallbackProvider")
            .field("entries", &self.entries)
            .field("breaker_count", &self.breakers.len())
            .field("breaker_config", &self.breaker_config)
            .finish()
    }
}

impl FallbackProvider {
    /// Construct an ordered fallback chain with default [`CircuitBreakerConfig`].
    #[must_use]
    pub fn new(entries: Vec<FallbackEntry>) -> Self {
        let breakers = entries
            .iter()
            .map(|_| Mutex::new(BreakerState::default()))
            .collect();
        Self {
            entries,
            breakers: Arc::new(breakers),
            breaker_config: CircuitBreakerConfig::default(),
        }
    }

    /// Override circuit breaker failure threshold and cooldown window.
    #[must_use]
    pub const fn with_circuit_breaker(mut self, cfg: CircuitBreakerConfig) -> Self {
        self.breaker_config = cfg;
        self
    }

    /// Convenience builder appending a provider with optional `model_override`.
    #[must_use]
    pub fn with_provider(
        mut self,
        provider: Arc<dyn LlmProvider>,
        model_override: Option<String>,
    ) -> Self {
        self.entries.push(FallbackEntry {
            provider,
            model_override,
        });
        let mut new_breakers = Vec::with_capacity(self.entries.len());
        for _ in 0..self.entries.len() {
            new_breakers.push(Mutex::new(BreakerState::default()));
        }
        self.breakers = Arc::new(new_breakers);
        self
    }

    /// Check whether provider at `index` currently has an open circuit breaker.
    #[must_use]
    pub fn is_circuit_open(&self, index: usize) -> bool {
        let now = Instant::now();
        self.breakers.get(index).is_some_and(|b| {
            !b.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .allows_request(now)
        })
    }

    fn candidate_indices(&self) -> Vec<usize> {
        let now = Instant::now();
        let mut open = Vec::new();
        let mut ready = Vec::new();
        for (idx, breaker) in self.breakers.iter().enumerate() {
            if breaker
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .allows_request(now)
            {
                ready.push(idx);
            } else {
                open.push(idx);
            }
        }
        // If every provider's breaker is open, still probe them in order so recovery is possible.
        if ready.is_empty() { open } else { ready }
    }
}

impl LlmProvider for FallbackProvider {
    fn provider_name(&self) -> &'static str {
        self.entries
            .first()
            .map_or("fallback", |e| e.provider.provider_name())
    }

    fn complete(&self, request: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {
        Box::pin(async move {
            if self.entries.is_empty() {
                return Err(ProviderError::Transport(String::from(
                    "FallbackProvider has zero configured entries",
                )));
            }
            let candidates = self.candidate_indices();
            let mut last_err = None;
            for idx in candidates {
                let entry = &self.entries[idx];
                let mut req = request.clone();
                if let Some(model) = &entry.model_override {
                    req.model.clone_from(model);
                }
                match entry.provider.complete(req).await {
                    Ok(resp) => {
                        self.breakers[idx]
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .record_success();
                        return Ok(resp);
                    }
                    Err(err) if is_retryable_provider_error(&err) => {
                        self.breakers[idx]
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .record_transient_failure(self.breaker_config, Instant::now());
                        warn!(
                            provider = entry.provider.provider_name(),
                            error = %err,
                            "provider failed transiently; trying next fallback"
                        );
                        last_err = Some(err);
                    }
                    Err(fatal) => return Err(fatal),
                }
            }
            Err(last_err.unwrap_or_else(|| {
                ProviderError::Transport(String::from("all fallback providers failed"))
            }))
        })
    }

    fn stream_complete_to(
        &self,
        request: LlmRequest,
        delta_tx: Option<UnboundedSender<String>>,
    ) -> LlmFuture<'_, Result<LlmStreamResponse, ProviderError>> {
        Box::pin(async move {
            if self.entries.is_empty() {
                return Err(ProviderError::Transport(String::from(
                    "FallbackProvider has zero configured entries",
                )));
            }
            let candidates = self.candidate_indices();
            let mut last_err = None;
            for idx in candidates {
                let entry = &self.entries[idx];
                let mut req = request.clone();
                if let Some(model) = &entry.model_override {
                    req.model.clone_from(model);
                }
                let emitted_any = Arc::new(AtomicBool::new(false));
                let (probe_tx, forward_handle) =
                    spawn_stream_probe(delta_tx.clone(), Arc::clone(&emitted_any));
                let res = entry.provider.stream_complete_to(req, probe_tx).await;
                if let Some(handle) = forward_handle {
                    let _ = handle.await;
                }
                match res {
                    Ok(resp) => {
                        self.breakers[idx]
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .record_success();
                        return Ok(resp);
                    }
                    Err(err) => {
                        if emitted_any.load(Ordering::SeqCst) {
                            return Err(match err {
                                ProviderError::StreamInterrupted(msg) => {
                                    ProviderError::StreamInterrupted(msg)
                                }
                                other => ProviderError::StreamInterrupted(other.to_string()),
                            });
                        }
                        if is_retryable_provider_error(&err) {
                            self.breakers[idx]
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .record_transient_failure(self.breaker_config, Instant::now());
                            warn!(
                                provider = entry.provider.provider_name(),
                                error = %err,
                                "streaming provider failed before first token; trying next fallback"
                            );
                            last_err = Some(err);
                            continue;
                        }
                        return Err(err);
                    }
                }
            }
            Err(last_err.unwrap_or_else(|| {
                ProviderError::Transport(String::from("all fallback providers failed"))
            }))
        })
    }
}

/// Logical inference role selected by [`ModelRouter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    /// Primary frontier reasoning and tool-calling loop.
    Primary,
    /// Lightweight memory compaction / summarization (`WindowWithSummary`).
    Summarizer,
    /// Fast low-latency deterministic-first intent classification (`CalmBridge`).
    Calm,
    /// Schema-guided corrective retry for `run_structured`.
    StructuredRetry,
}

/// Concrete provider + model target bound to a [`ModelRole`].
#[derive(Clone)]
pub struct ModelRoute {
    /// Target LLM provider (may itself be a [`ResilientProvider`] or [`FallbackProvider`]).
    pub provider: Arc<dyn LlmProvider>,
    /// Target model identifier (e.g. `"claude-sonnet-4-5"`, `"gpt-4o-mini"`, `"gemini-2.5-flash"`).
    pub model: String,
}

impl fmt::Debug for ModelRoute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelRoute")
            .field("provider", &self.provider.provider_name())
            .field("model", &self.model)
            .finish()
    }
}

impl ModelRoute {
    /// Bind `provider` and `model` into a [`ModelRoute`].
    #[must_use]
    pub fn new(provider: Arc<dyn LlmProvider>, model: impl Into<String>) -> Self {
        Self {
            provider,
            model: model.into(),
        }
    }
}

/// Role-aware model & provider router routing `Primary`, `Summarizer`, `Calm`, and
/// `StructuredRetry` calls to cost/latency-appropriate backends.
#[derive(Clone, Debug)]
pub struct ModelRouter {
    primary: ModelRoute,
    roles: BTreeMap<ModelRole, ModelRoute>,
}

impl ModelRouter {
    /// Create a [`ModelRouter`] defaulting every unconfigured role to `primary`.
    #[must_use]
    pub fn new(primary: ModelRoute) -> Self {
        Self {
            primary,
            roles: BTreeMap::new(),
        }
    }

    /// Assign a dedicated [`ModelRoute`] for `role` (for example a fast/cheap model for
    /// [`ModelRole::Summarizer`] or [`ModelRole::Calm`]).
    #[must_use]
    pub fn with_role(mut self, role: ModelRole, route: ModelRoute) -> Self {
        if role == ModelRole::Primary {
            self.primary = route;
        } else {
            self.roles.insert(role, route);
        }
        self
    }

    /// Resolve the [`ModelRoute`] configured for `role`, falling back to [`ModelRole::Primary`].
    #[must_use]
    pub fn route_for(&self, role: ModelRole) -> &ModelRoute {
        if role == ModelRole::Primary {
            return &self.primary;
        }
        self.roles.get(&role).unwrap_or(&self.primary)
    }

    /// Execute a completion on the route assigned to `role`, overriding `request.model` with the
    /// role's configured model.
    pub async fn complete_role(
        &self,
        role: ModelRole,
        mut request: LlmRequest,
    ) -> Result<LlmResponse, ProviderError> {
        let route = self.route_for(role);
        request.model.clone_from(&route.model);
        route.provider.complete(request).await
    }

    /// Execute a streaming completion on the route assigned to `role`.
    pub async fn stream_role(
        &self,
        role: ModelRole,
        mut request: LlmRequest,
        delta_tx: Option<UnboundedSender<String>>,
    ) -> Result<LlmStreamResponse, ProviderError> {
        let route = self.route_for(role);
        request.model.clone_from(&route.model);
        route.provider.stream_complete_to(request, delta_tx).await
    }
}

impl LlmProvider for ModelRouter {
    fn provider_name(&self) -> &'static str {
        self.primary.provider.provider_name()
    }

    fn complete(&self, request: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {
        Box::pin(async move { self.primary.provider.complete(request).await })
    }

    fn stream_complete_to(
        &self,
        request: LlmRequest,
        delta_tx: Option<UnboundedSender<String>>,
    ) -> LlmFuture<'_, Result<LlmStreamResponse, ProviderError>> {
        Box::pin(async move {
            self.primary
                .provider
                .stream_complete_to(request, delta_tx)
                .await
        })
    }
}
