//! Explicit retry policies, backoff jitter, and async/sync retry execution.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::error::Error;
use core::pin::Pin;
use core::time::Duration;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use relega_telegram_types::method_info::is_idempotent;
use relega_telegram_types::model::ResponseParameters;
use serde::Deserialize;

#[cfg(feature = "metrics")]
use crate::metrics_hook;
use crate::middleware::{OpaqueError, Payload, RawRequest, Transformer};
use crate::{
    Client, ClientError, Request, SyncTransport, Transport, TransportErrorKind, decode_with_kind,
    prepare,
};

/// Async delay primitive used by [`RetryPolicy`] backoff.
/// Dropping the returned future must cancel the wait cleanly.
pub trait Sleeper: Send + Sync {
    /// Sleep for `duration`.
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// Randomness source for backoff jitter across `[min, max]`.
pub trait Jitter: Send + Sync {
    /// Pick a duration within `min..=max`.
    fn sample(&self, min: Duration, max: Duration) -> Duration;
}

/// Default pseudo-random jitter generator (no external crate required).
#[derive(Debug)]
pub struct DefaultJitter {
    state: AtomicU64,
}

impl Default for DefaultJitter {
    fn default() -> Self {
        Self::new()
    }
}

impl DefaultJitter {
    /// Create a jitter source seeded from monotonic time and a process-local counter.
    pub fn new() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);
        let mix = COUNTER.fetch_add(0xBF58_476D_1CE4_E5B9, Ordering::Relaxed);
        let seed = u64::try_from(Instant::now().elapsed().as_nanos()).unwrap_or(0) ^ mix | 1;
        Self {
            state: AtomicU64::new(seed),
        }
    }

    /// Create a deterministic jitter source from an explicit non-zero seed.
    pub const fn with_seed(seed: u64) -> Self {
        Self {
            state: AtomicU64::new(if seed == 0 { 1 } else { seed }),
        }
    }

    fn next_u64(&self) -> u64 {
        loop {
            let cur = self.state.load(Ordering::Relaxed);
            let mut x = cur;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            if self
                .state
                .compare_exchange_weak(cur, x, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                return x.wrapping_mul(0x2545_F491_4F6C_DD1D);
            }
        }
    }
}

impl Jitter for DefaultJitter {
    fn sample(&self, min: Duration, max: Duration) -> Duration {
        if max <= min {
            return min;
        }
        let span = max.saturating_sub(min).as_nanos();
        let span_u64 = u64::try_from(span).unwrap_or(u64::MAX);
        let offset = if span_u64 == u64::MAX {
            self.next_u64()
        } else {
            self.next_u64() % (span_u64 + 1)
        };
        min.saturating_add(Duration::from_nanos(offset))
    }
}

/// Sleeper that returns immediately. Suitable when `max_attempts == 1` or in unit tests.
#[derive(Debug, Default, Clone, Copy)]
pub struct ImmediateSleeper;

impl Sleeper for ImmediateSleeper {
    fn sleep(&self, _duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }
}

/// When a failed attempt may be automatically repeated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RetryOn {
    /// Never repeat: return the failure after the first attempt.
    Never,
    /// Repeat only methods classified as idempotent in `method_info`.
    /// Unknown methods are never retried automatically.
    OnlyIdempotent,
    /// Repeat every method regardless of idempotency (caller handles deduplication).
    Always,
}

impl RetryOn {
    /// Whether `method` is permitted to retry under this rule.
    pub fn allows(self, method: &str) -> bool {
        match self {
            Self::Never => false,
            Self::OnlyIdempotent => is_idempotent(method),
            Self::Always => true,
        }
    }
}

/// Outcome of evaluating a [`RetryPolicy`] after one failed attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDecision {
    /// Sleep `delay` and perform another attempt.
    RetryAfter(Duration),
    /// Stop retrying and return the error to the caller.
    GiveUp,
}

/// Configuration for automatic retries.
///
/// [`RetryPolicy::telega`] matches Telega's compatibility profile: up to 4 total attempts
/// (including the first), 1 s initial delay doubling up to 30 s, upper-half jitter
/// `[delay / 2, delay]`, `OnlyIdempotent` for both 5xx and transport failures, and up to
/// 60 s wait for explicit 429 `retry_after`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Total attempts including the first. Values `< 1` are treated as `1` (no retries).
    pub max_attempts: u32,
    /// Delay before the first retry; doubles on each subsequent retry.
    pub base_delay: Duration,
    /// Cap on exponential backoff.
    pub max_delay: Duration,
    /// Spread backoff uniformly over `[delay / 2, delay]`.
    pub jitter: bool,
    /// Retry rule for 5xx responses (both Telegram envelopes and HTTP gateway errors).
    pub retry_on_server_errors: RetryOn,
    /// Retry rule for transport-level failures (disconnects, timeouts, connect errors).
    pub retry_on_transport_errors: RetryOn,
    /// Longest Telegram 429 `retry_after` waited out internally; larger values return immediately.
    pub max_retry_after: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self::telega()
    }
}

impl RetryPolicy {
    /// Single attempt, never retries.
    pub const fn none() -> Self {
        Self {
            max_attempts: 1,
            base_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(30),
            jitter: true,
            retry_on_server_errors: RetryOn::Never,
            retry_on_transport_errors: RetryOn::Never,
            max_retry_after: Duration::ZERO,
        }
    }

    /// Telega compatibility profile: 4 attempts, 1 s -> 30 s backoff, upper-half jitter,
    /// `OnlyIdempotent` for 5xx and transport errors, 60 s max `retry_after`.
    pub const fn telega() -> Self {
        Self {
            max_attempts: 4,
            base_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(30),
            jitter: true,
            retry_on_server_errors: RetryOn::OnlyIdempotent,
            retry_on_transport_errors: RetryOn::OnlyIdempotent,
            max_retry_after: Duration::from_secs(60),
        }
    }

    /// Set the total number of attempts (first attempt included; clamped to >= 1).
    #[must_use]
    pub const fn max_attempts(mut self, attempts: u32) -> Self {
        self.max_attempts = if attempts < 1 { 1 } else { attempts };
        self
    }

    /// Set the initial backoff delay before the first retry.
    #[must_use]
    pub const fn base_delay(mut self, delay: Duration) -> Self {
        self.base_delay = delay;
        self
    }

    /// Cap exponential backoff delay.
    #[must_use]
    pub const fn max_delay(mut self, delay: Duration) -> Self {
        self.max_delay = delay;
        self
    }

    /// Enable or disable upper-half jitter `[delay / 2, delay]`.
    #[must_use]
    pub const fn with_jitter(mut self, jitter: bool) -> Self {
        self.jitter = jitter;
        self
    }

    /// Configure whether 5xx errors may be retried.
    #[must_use]
    pub const fn retry_on_server_errors(mut self, rule: RetryOn) -> Self {
        self.retry_on_server_errors = rule;
        self
    }

    /// Configure whether transport failures may be retried.
    #[must_use]
    pub const fn retry_on_transport_errors(mut self, rule: RetryOn) -> Self {
        self.retry_on_transport_errors = rule;
        self
    }

    /// Set the maximum 429 `retry_after` duration waited out automatically.
    #[must_use]
    pub const fn max_retry_after(mut self, limit: Duration) -> Self {
        self.max_retry_after = limit;
        self
    }

    /// Compute the exponential backoff delay for 1-based failed `attempt`.
    pub fn backoff_delay(&self, attempt: u32, jitter: &dyn Jitter) -> Duration {
        let shift = attempt.saturating_sub(1).min(30);
        let factor = 1_u32 << shift;
        let uncapped = self.base_delay.saturating_mul(factor);
        let delay = uncapped.min(self.max_delay);
        if !self.jitter || delay <= Duration::from_nanos(1) {
            return delay;
        }
        let half = delay / 2;
        jitter.sample(half, delay)
    }

    /// Shared attempt calculation used by both async and blocking retry loops.
    pub fn decide<E>(
        &self,
        method: &'static str,
        attempt: u32,
        error: &ClientError<E>,
        jitter: &dyn Jitter,
    ) -> RetryDecision {
        if attempt >= self.max_attempts.max(1) {
            return RetryDecision::GiveUp;
        }
        match error {
            ClientError::Telegram { code: 429, .. } => {
                let wait = error.retry_after().unwrap_or(self.base_delay);
                if wait > self.max_retry_after {
                    RetryDecision::GiveUp
                } else {
                    RetryDecision::RetryAfter(wait)
                }
            }
            ClientError::Transport {
                kind: TransportErrorKind::RateLimited,
                ..
            } => {
                if self.base_delay > self.max_retry_after {
                    RetryDecision::GiveUp
                } else {
                    RetryDecision::RetryAfter(self.base_delay)
                }
            }
            ClientError::Telegram {
                code: 500..=599, ..
            }
            | ClientError::Transport {
                kind: TransportErrorKind::ServerError,
                ..
            } => {
                if self.retry_on_server_errors.allows(method) {
                    RetryDecision::RetryAfter(self.backoff_delay(attempt, jitter))
                } else {
                    RetryDecision::GiveUp
                }
            }
            ClientError::Transport {
                kind: TransportErrorKind::Network,
                ..
            } => {
                if self.retry_on_transport_errors.allows(method) {
                    RetryDecision::RetryAfter(self.backoff_delay(attempt, jitter))
                } else {
                    RetryDecision::GiveUp
                }
            }
            _ => RetryDecision::GiveUp,
        }
    }
}

/// Optional middleware and retry configuration attached to [`Client`].
#[derive(Clone)]
pub(crate) struct Pipeline {
    pub(crate) transformers: Vec<Arc<dyn Transformer>>,
    pub(crate) retry_policy: RetryPolicy,
    pub(crate) sleeper: Arc<dyn Sleeper>,
    pub(crate) jitter: Arc<dyn Jitter>,
}

impl Pipeline {
    pub(crate) fn new() -> Self {
        Self {
            transformers: Vec::new(),
            retry_policy: RetryPolicy::none(),
            sleeper: Arc::new(ImmediateSleeper),
            jitter: Arc::new(DefaultJitter::new()),
        }
    }
}

/// Shared async retry execution loop invoked at the end of a [`Client`] pipeline.
pub(crate) async fn run_with_retry<T: Transport>(
    transport: &T,
    policy: RetryPolicy,
    sleeper: &dyn Sleeper,
    jitter: &dyn Jitter,
    request: RawRequest,
) -> Result<Vec<u8>, ClientError<OpaqueError>> {
    let method = request.method;
    let replayable = request.is_replayable();
    let max_attempts = policy.max_attempts.max(1);
    let mut attempt: u32 = 1;
    let mut payload = Some(request.payload);

    loop {
        let current = if replayable && attempt < max_attempts {
            payload
                .as_ref()
                .expect("replayable payload remains available")
                .clone()
        } else {
            payload
                .take()
                .expect("payload exists on the current attempt")
        };

        let raw_response = match current {
            Payload::Json(body) => transport.post_json(method, body).await,
            Payload::Multipart(form) => match transport.post_multipart(method, form) {
                Some(fut) => fut.await,
                None => return Err(ClientError::MultipartUnsupported { method }),
            },
        };

        let outcome = inspect_raw_response::<T>(method, raw_response);
        match outcome {
            Ok(bytes) => return Ok(bytes),
            Err(error) => match policy.decide(method, attempt, &error, jitter) {
                RetryDecision::GiveUp => return Err(error),
                RetryDecision::RetryAfter(delay) => {
                    #[cfg(feature = "metrics")]
                    if matches!(error, ClientError::Telegram { code: 429, .. }) {
                        metrics_hook::record_flood_wait(method, Some(delay));
                    }
                    if !replayable {
                        return Err(ClientError::NonReplayable {
                            method,
                            reason: "retry skipped: one-shot upload stream cannot be re-opened",
                        });
                    }
                    sleeper.sleep(delay).await;
                    attempt = attempt.saturating_add(1);
                }
            },
        }
    }
}

fn inspect_raw_response<T: Transport>(
    method: &'static str,
    response: Result<Vec<u8>, T::Error>,
) -> Result<Vec<u8>, ClientError<OpaqueError>> {
    let bytes = response.map_err(|cause| {
        let kind = T::error_kind(&cause);
        ClientError::Transport {
            method,
            message: T::error_message(&cause),
            transient: T::is_transient(&cause),
            kind,
            cause: OpaqueError::new(cause),
        }
    })?;
    if let Ok(env) = serde_json::from_slice::<ErrorPeek>(&bytes)
        && !env.ok
        && let (Some(code), Some(description)) = (env.error_code, env.description)
    {
        return Err(ClientError::Telegram {
            method,
            code,
            description,
            parameters: env.parameters,
        });
    }
    Ok(bytes)
}

pub(crate) fn unbox_error<E: Error + 'static>(err: ClientError<OpaqueError>) -> ClientError<E> {
    match err {
        ClientError::InvalidRequest { method, reason } => {
            ClientError::InvalidRequest { method, reason }
        }
        ClientError::FileIo { method, reason } => ClientError::FileIo { method, reason },
        ClientError::NonReplayable { method, reason } => {
            ClientError::NonReplayable { method, reason }
        }
        ClientError::MultipartUnsupported { method } => {
            ClientError::MultipartUnsupported { method }
        }
        ClientError::Encode { method, source } => ClientError::Encode { method, source },
        ClientError::Aborted { method, reason } => ClientError::Aborted { method, reason },
        ClientError::QueueFull { method } => ClientError::QueueFull { method },
        ClientError::QueueClosed { method } => ClientError::QueueClosed { method },
        ClientError::Transport {
            method,
            message,
            transient,
            kind,
            cause,
        } => match cause.downcast::<E>() {
            Ok(cause) => ClientError::Transport {
                method,
                message,
                transient,
                kind,
                cause,
            },
            Err(_) => ClientError::Aborted {
                method,
                reason: message,
            },
        },
        ClientError::Decode { method, source } => ClientError::Decode { method, source },
        ClientError::InvalidEnvelope { method, ok } => ClientError::InvalidEnvelope { method, ok },
        ClientError::Telegram {
            method,
            code,
            description,
            parameters,
        } => ClientError::Telegram {
            method,
            code,
            description,
            parameters,
        },
    }
}

#[derive(Deserialize)]
struct ErrorPeek {
    ok: bool,
    error_code: Option<i64>,
    description: Option<String>,
    parameters: Option<ResponseParameters>,
}

/// Execute a synchronous request with [`RetryPolicy`] and an explicit blocking sleep closure.
pub fn execute_sync_with_retry<T, R, S>(
    client: &Client<T>,
    policy: RetryPolicy,
    jitter: &dyn Jitter,
    mut sleep: S,
    request: R,
) -> Result<R::Output, ClientError<T::Error>>
where
    T: SyncTransport,
    R: Request,
    S: FnMut(Duration),
{
    let method = R::METHOD;
    let form = prepare(request)?;
    let replayable = form.is_replayable();
    let max_attempts = policy.max_attempts.max(1);
    let mut attempt: u32 = 1;
    let mut slot = Some(form);

    loop {
        let current = if replayable && attempt < max_attempts {
            slot.as_ref().expect("replayable form").clone()
        } else {
            slot.take().expect("current form")
        };
        let response = if current.files.is_empty() {
            client.transport.post_json(method, current.parameters)
        } else {
            match client.transport.post_multipart(method, current) {
                Some(res) => res,
                None => return Err(ClientError::MultipartUnsupported { method }),
            }
        };
        match decode_with_kind::<R, _>(response, T::error_message, T::is_transient, T::error_kind) {
            Ok(value) => return Ok(value),
            Err(error) => match policy.decide(method, attempt, &error, jitter) {
                RetryDecision::GiveUp => return Err(error),
                RetryDecision::RetryAfter(delay) => {
                    if !replayable {
                        return Err(ClientError::NonReplayable {
                            method,
                            reason: "retry skipped: one-shot upload stream cannot be re-opened",
                        });
                    }
                    sleep(delay);
                    attempt = attempt.saturating_add(1);
                }
            },
        }
    }
}
