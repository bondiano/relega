//! Tokio-native paced mass messaging (`Broadcast`) with list or lazy sources,
//! progress reporting, cancellation, blocked-chat classification, and one accounted
//! 429 retry per recipient.

use std::collections::VecDeque;
use std::fmt;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_telegram_client::ChatId;
use relega_telegram_client::model::{Message, MessageId};
use relega_telegram_client::requests::{CopyMessage, SendMessage};
use relega_telegram_client::{ApiErrorKind, ClientError, Execute};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::{Notify, oneshot};
use tokio::time::{Instant, sleep};

use crate::ConfigError;
use crate::queue::Pacing;

static NEXT_LOCK_OWNER_ID: AtomicU64 = AtomicU64::new(1);

/// Default broadcast pacing rate: 25 recipients per second (below Telegram's ~30/s cap).
pub const DEFAULT_BROADCAST_RATE: u32 = 25;

/// Default broadcast pacing window: 1 second.
pub const DEFAULT_BROADCAST_WINDOW: Duration = Duration::from_secs(1);

/// Durable checkpoint persisted by [`Broadcast::run_checked`] for crash recovery.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BroadcastCheckpoint {
    /// Deterministic fingerprint of the ordered recipient list.
    pub fingerprint: String,
    /// Zero-based index of the next recipient to contact on resume.
    pub next_index: usize,
    /// Number of successfully delivered recipients up to `next_index`.
    pub sent: usize,
    /// Unreachable `chat_id`s recorded up to `next_index`.
    pub blocked: Vec<i64>,
    /// Number of failed recipients up to `next_index`.
    pub failed: usize,
    /// Number of broadcast-level 429 retries up to `next_index`.
    pub retried_429: usize,
}

/// Errors produced when coordinating a checkpointed broadcast via [`Broadcast::run_checked`].
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum BroadcastCheckpointError {
    /// Another worker currently holds the lock for `broadcast_id`.
    #[error("broadcast `{broadcast_id}` is already running under another lock holder")]
    AlreadyRunning {
        /// Identifier of the locked broadcast campaign.
        broadcast_id: String,
    },
    /// The supplied recipient list does not match the saved checkpoint's fingerprint.
    #[error(
        "broadcast `{broadcast_id}` recipient fingerprint mismatch: expected `{expected}`, got `{actual}`"
    )]
    RecipientListMismatch {
        /// Identifier of the broadcast campaign.
        broadcast_id: String,
        /// Fingerprint stored in the existing checkpoint.
        expected: String,
        /// Fingerprint of the current recipient list.
        actual: String,
    },
    /// Underlying checkpoint storage error.
    #[error("broadcast checkpoint storage error: {0}")]
    Storage(String),
}

/// Pluggable lock + checkpoint storage contract for crash-resumable broadcasts.
///
/// Enable `feature = "storage"` on `relega-tokio` to use `KvBroadcastCheckpointStore`
/// backed by any `relega_storage::KeyValueStore` (SQLite, PostgreSQL, Redis/Valkey).
pub trait BroadcastCheckpointStore: Send + Sync {
    /// Atomically acquire the exclusive execution lock for `broadcast_id` under `owner`.
    /// Returns `Ok(true)` if acquired, `Ok(false)` if another worker already holds it.
    fn try_lock<'a>(
        &'a self,
        broadcast_id: &'a str,
        owner: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, String>> + Send + 'a>>;

    /// Load the latest saved [`BroadcastCheckpoint`] for `broadcast_id`, if any.
    fn load<'a>(
        &'a self,
        broadcast_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<BroadcastCheckpoint>, String>> + Send + 'a>>;

    /// Persist `checkpoint` for `broadcast_id`.
    fn save<'a>(
        &'a self,
        broadcast_id: &'a str,
        checkpoint: &'a BroadcastCheckpoint,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

    /// Release the lock for `broadcast_id` if currently held by `owner`.
    fn release<'a>(
        &'a self,
        broadcast_id: &'a str,
        owner: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;
}

/// Compute a deterministic FNV-1a 64-bit fingerprint for an ordered recipient list.
#[must_use]
pub fn fingerprint_recipients(chat_ids: &[i64]) -> String {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for &id in chat_ids {
        for byte in id.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(PRIME);
        }
    }
    format!("{hash:016x}:{}", chat_ids.len())
}

/// Snapshot of a running or completed broadcast.
/// Invariant: `done == sent + blocked + failed` at every observation point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BroadcastProgress {
    /// Total recipient count when known up front (`None` for lazy/streaming sources).
    pub total: Option<usize>,
    /// Finalized recipients processed so far (`sent + blocked + failed`).
    pub done: usize,
    /// Successfully delivered recipients.
    pub sent: usize,
    /// Permanently unreachable recipients (blocked, kicked, deactivated, not found, unwritable).
    pub blocked: usize,
    /// Recipients that failed after client retries and any broadcast-level 429 retry.
    pub failed: usize,
    /// Number of broadcast-level 429 retries performed in the following window.
    pub retried_429: usize,
}

/// Final summary returned when a broadcast finishes or is cancelled.
#[derive(Debug)]
pub struct BroadcastReport<T, E> {
    /// Successfully delivered `(chat_id, output)` pairs in recipient order.
    pub sent: Vec<(i64, T)>,
    /// Unreachable `chat_id`s that should be deactivated in caller storage.
    pub blocked: Vec<i64>,
    /// Remaining failed `(chat_id, error)` pairs after retries.
    pub failed: Vec<(i64, ClientError<E>)>,
    /// Number of broadcast-level 429 retries executed across the run.
    pub retried_429: usize,
    /// Total elapsed duration measured on Tokio's monotonic clock.
    pub duration: Duration,
    /// `true` if cancelled early via [`BroadcastHandle::cancel`].
    pub cancelled: bool,
}

enum RecipientSource {
    List(VecDeque<i64>),
    Chunks {
        next_chunk: Box<dyn FnMut() -> Option<Vec<i64>> + Send>,
        buffer: VecDeque<i64>,
        exhausted: bool,
    },
    Iter(Box<dyn Iterator<Item = i64> + Send>),
}

impl RecipientSource {
    fn total_len(&self) -> Option<usize> {
        match self {
            Self::List(items) => Some(items.len()),
            Self::Chunks { .. } | Self::Iter(_) => None,
        }
    }

    fn next(&mut self) -> Option<i64> {
        match self {
            Self::List(items) => items.pop_front(),
            Self::Iter(iter) => iter.next(),
            Self::Chunks {
                next_chunk,
                buffer,
                exhausted,
            } => {
                if let Some(id) = buffer.pop_front() {
                    return Some(id);
                }
                if *exhausted {
                    return None;
                }
                match next_chunk() {
                    Some(chunk) if !chunk.is_empty() => {
                        *buffer = chunk.into();
                        buffer.pop_front()
                    }
                    _ => {
                        *exhausted = true;
                        None
                    }
                }
            }
        }
    }
}

struct BroadcastControl {
    cancelled: AtomicBool,
    cancel_notify: Notify,
    progress: Mutex<BroadcastProgress>,
}

impl BroadcastControl {
    fn new(total: Option<usize>) -> Self {
        Self {
            cancelled: AtomicBool::new(false),
            cancel_notify: Notify::new(),
            progress: Mutex::new(BroadcastProgress {
                total,
                ..BroadcastProgress::default()
            }),
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.cancel_notify.notify_waiters();
    }

    fn set_progress(&self, progress: BroadcastProgress) {
        *self.progress.lock().expect("broadcast lock poisoned") = progress;
    }

    fn progress(&self) -> BroadcastProgress {
        *self.progress.lock().expect("broadcast lock poisoned")
    }
}

/// Control handle for a background broadcast: inspect [`Self::progress`],
/// [`Self::cancel`], or [`Self::wait`] for the final [`BroadcastReport`].
pub struct BroadcastHandle<T, E> {
    control: Arc<BroadcastControl>,
    report: oneshot::Receiver<BroadcastReport<T, E>>,
}

impl<T, E> fmt::Debug for BroadcastHandle<T, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BroadcastHandle")
            .field("progress", &self.progress())
            .field("cancelled", &self.control.is_cancelled())
            .finish_non_exhaustive()
    }
}

impl<T, E> BroadcastHandle<T, E> {
    /// Read the current monotonic progress snapshot.
    pub fn progress(&self) -> BroadcastProgress {
        self.control.progress()
    }

    /// Stop the broadcast before contacting any further recipients.
    /// Interrupts any active pacing or 429 wait immediately.
    pub fn cancel(&self) {
        self.control.cancel();
    }

    /// Wait until the broadcast finishes or is cancelled and return its [`BroadcastReport`].
    pub async fn wait(self) -> BroadcastReport<T, E> {
        self.report.await.unwrap_or_else(|_| BroadcastReport {
            sent: Vec::new(),
            blocked: Vec::new(),
            failed: Vec::new(),
            retried_429: 0,
            duration: Duration::ZERO,
            cancelled: true,
        })
    }
}

/// Boxed future returned by [`broadcast_text`] for each recipient.
pub type BroadcastMessageFuture<E> =
    Pin<Box<dyn Future<Output = Result<Message, ClientError<E>>> + Send>>;

/// Boxed future returned by [`broadcast_copy`] for each recipient.
pub type BroadcastCopyFuture<E> =
    Pin<Box<dyn Future<Output = Result<MessageId, ClientError<E>>> + Send>>;

/// Configured broadcast ready to [`Self::run`] inline, [`Self::run_checked`] with checkpoints,
/// or [`Self::start`] on Tokio.
pub struct Broadcast<C, F, Fut, T, E> {
    client: C,
    source: RecipientSource,
    recipient_fingerprint: Option<String>,
    send: F,
    rate: u32,
    window: Duration,
    pacing: Pacing,
    on_progress: Option<Box<dyn FnMut(BroadcastProgress) + Send>>,
    checkpoint_store: Option<Arc<dyn BroadcastCheckpointStore>>,
    campaign_id: Option<String>,
    checkpoint_every: usize,
    _fut: PhantomData<fn() -> Fut>,
    _out: PhantomData<fn() -> T>,
    _err: PhantomData<fn() -> E>,
}

impl<C, F, Fut, T, E> fmt::Debug for Broadcast<C, F, Fut, T, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Broadcast")
            .field("rate", &self.rate)
            .field("window", &self.window)
            .field("pacing", &self.pacing)
            .field("total", &self.source.total_len())
            .finish_non_exhaustive()
    }
}

impl<C, F, Fut, T, E> Broadcast<C, F, Fut, T, E>
where
    C: Clone + Send + Sync + 'static,
    F: FnMut(C, i64) -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, ClientError<E>>> + Send,
    T: Send + 'static,
    E: Send + 'static,
{
    fn build(
        client: C,
        source: RecipientSource,
        recipient_fingerprint: Option<String>,
        send: F,
    ) -> Self {
        Self {
            client,
            source,
            recipient_fingerprint,
            send,
            rate: DEFAULT_BROADCAST_RATE,
            window: DEFAULT_BROADCAST_WINDOW,
            pacing: Pacing::Burst,
            on_progress: None,
            checkpoint_store: None,
            campaign_id: None,
            checkpoint_every: 1,
            _fut: PhantomData,
            _out: PhantomData,
            _err: PhantomData,
        }
    }

    /// Create a broadcast over a known list of numeric `chat_id`s (`progress.total == Some(len)`).
    pub fn new(client: C, chat_ids: impl IntoIterator<Item = i64>, send: F) -> Self {
        let items: Vec<i64> = chat_ids.into_iter().collect();
        let fp = fingerprint_recipients(&items);
        Self::build(client, RecipientSource::List(items.into()), Some(fp), send)
    }

    /// Create a broadcast backed by a lazy chunk producer (`progress.total == None`).
    /// Returning `None` or an empty `Vec` terminates the stream.
    pub fn from_chunks(
        client: C,
        next_chunk: impl FnMut() -> Option<Vec<i64>> + Send + 'static,
        send: F,
    ) -> Self {
        Self::build(
            client,
            RecipientSource::Chunks {
                next_chunk: Box::new(next_chunk),
                buffer: VecDeque::new(),
                exhausted: false,
            },
            None,
            send,
        )
    }

    /// Create a broadcast backed by any lazy iterator of `chat_id`s (`progress.total == None`).
    /// Cancellation stops pulling items immediately.
    pub fn from_iter(client: C, iter: impl Iterator<Item = i64> + Send + 'static, send: F) -> Self {
        Self::build(client, RecipientSource::Iter(Box::new(iter)), None, send)
    }

    /// Set the broadcast rate (`rate` sends per `window`). Defaults to 25 per second.
    #[must_use]
    pub const fn rate(mut self, rate: u32, window: Duration) -> Self {
        self.rate = if rate < 1 { 1 } else { rate };
        self.window = if window.is_zero() {
            Duration::from_millis(1)
        } else {
            window
        };
        self
    }

    /// Select [`Pacing::Burst`] or [`Pacing::Smooth`] (even spacing across `window / rate`).
    #[must_use]
    pub const fn pacing(mut self, pacing: Pacing) -> Self {
        self.pacing = pacing;
        self
    }

    /// Register a callback invoked after every finalized recipient with monotonic [`BroadcastProgress`].
    #[must_use]
    pub fn on_progress(mut self, callback: impl FnMut(BroadcastProgress) + Send + 'static) -> Self {
        self.on_progress = Some(Box::new(callback));
        self
    }

    /// Attach a [`BroadcastCheckpointStore`] and campaign `broadcast_id` for crash-resumable
    /// execution via [`Self::run_checked`].
    #[must_use]
    pub fn checkpoint(
        mut self,
        store: impl BroadcastCheckpointStore + 'static,
        broadcast_id: impl Into<String>,
    ) -> Self {
        self.checkpoint_store = Some(Arc::new(store));
        self.campaign_id = Some(broadcast_id.into());
        self
    }

    /// Persist checkpoints every `interval` finalized recipients (default `1`, clamped to `>= 1`).
    ///
    /// A final checkpoint is always saved when the run finishes or stops early.
    #[must_use]
    pub const fn checkpoint_every(mut self, interval: usize) -> Self {
        self.checkpoint_every = if interval < 1 { 1 } else { interval };
        self
    }

    /// Run the broadcast to completion inline on the current Tokio runtime.
    pub async fn run(self) -> BroadcastReport<T, E> {
        let control = BroadcastControl::new(self.source.total_len());
        self.execute_loop(&control, None, None, 0, BroadcastCheckpoint::default())
            .await
            .0
    }

    /// Run the broadcast with lock acquisition, recipient-list fingerprint validation,
    /// resume-from-checkpoint skipping, and periodic checkpoint persistence.
    ///
    /// If [`Self::checkpoint`] was not configured, behaves identically to [`Self::run`].
    ///
    /// # Errors
    /// Returns [`BroadcastCheckpointError::AlreadyRunning`],
    /// [`BroadcastCheckpointError::RecipientListMismatch`], or
    /// [`BroadcastCheckpointError::Storage`].
    pub async fn run_checked(mut self) -> Result<BroadcastReport<T, E>, BroadcastCheckpointError> {
        let Some(store) = self.checkpoint_store.take() else {
            return Ok(self.run().await);
        };
        let broadcast_id = self
            .campaign_id
            .take()
            .unwrap_or_else(|| String::from("default"));
        let owner = format!(
            "worker-{}",
            NEXT_LOCK_OWNER_ID.fetch_add(1, Ordering::Relaxed)
        );
        let locked = store
            .try_lock(&broadcast_id, &owner)
            .await
            .map_err(BroadcastCheckpointError::Storage)?;
        if !locked {
            return Err(BroadcastCheckpointError::AlreadyRunning { broadcast_id });
        }

        let run_result = async {
            let expected_fp = self
                .recipient_fingerprint
                .clone()
                .unwrap_or_else(|| String::from("stream"));
            let checkpoint = match store
                .load(&broadcast_id)
                .await
                .map_err(BroadcastCheckpointError::Storage)?
            {
                Some(existing) => {
                    if existing.fingerprint != expected_fp {
                        return Err(BroadcastCheckpointError::RecipientListMismatch {
                            broadcast_id: broadcast_id.clone(),
                            expected: existing.fingerprint,
                            actual: expected_fp,
                        });
                    }
                    existing
                }
                None => BroadcastCheckpoint {
                    fingerprint: expected_fp,
                    ..BroadcastCheckpoint::default()
                },
            };

            let total = self.source.total_len();
            let skip = checkpoint.next_index;
            for _ in 0..skip {
                if self.source.next().is_none() {
                    break;
                }
            }
            let control = BroadcastControl::new(total);
            control.set_progress(BroadcastProgress {
                total,
                done: checkpoint.sent + checkpoint.blocked.len() + checkpoint.failed,
                sent: checkpoint.sent,
                blocked: checkpoint.blocked.len(),
                failed: checkpoint.failed,
                retried_429: checkpoint.retried_429,
            });
            let (report, save_err) = self
                .execute_loop(
                    &control,
                    Some(Arc::clone(&store)),
                    Some(broadcast_id.clone()),
                    skip,
                    checkpoint,
                )
                .await;
            if let Some(err) = save_err {
                return Err(BroadcastCheckpointError::Storage(err));
            }
            Ok(report)
        }
        .await;

        let _ = store.release(&broadcast_id, &owner).await;
        run_result
    }

    /// Spawn the broadcast on the current Tokio runtime and return its [`BroadcastHandle`]
    /// for live `progress / cancel / wait` control.
    pub fn start(self) -> Result<BroadcastHandle<T, E>, ConfigError>
    where
        Fut: 'static,
    {
        let runtime = Handle::try_current().map_err(|_| ConfigError::MissingRuntime)?;
        let control = Arc::new(BroadcastControl::new(self.source.total_len()));
        let (tx, rx) = oneshot::channel();
        let runner_control = Arc::clone(&control);
        runtime.spawn(async move {
            let (report, _) = self
                .execute_loop(
                    &runner_control,
                    None,
                    None,
                    0,
                    BroadcastCheckpoint::default(),
                )
                .await;
            let _ = tx.send(report);
        });
        Ok(BroadcastHandle {
            control,
            report: rx,
        })
    }

    async fn execute_loop(
        mut self,
        control: &BroadcastControl,
        checkpoint_store: Option<Arc<dyn BroadcastCheckpointStore>>,
        broadcast_id: Option<String>,
        base_index: usize,
        mut checkpoint: BroadcastCheckpoint,
    ) -> (BroadcastReport<T, E>, Option<String>) {
        let started = Instant::now();
        let total = self
            .source
            .total_len()
            .map(|rem| rem.saturating_add(base_index));
        let mut stats = RunAccum::default();
        let base_sent = checkpoint.sent;
        let base_blocked = checkpoint.blocked.len();
        let base_failed = checkpoint.failed;
        let base_retried = checkpoint.retried_429;
        let mut window_start = started;
        let mut window_count = 0_u32;
        let mut last_send: Option<Instant> = None;
        let mut pending_retry: Option<i64> = None;
        let mut cancelled = false;
        let mut finalized_since_save = 0_usize;
        let mut storage_error: Option<String> = None;

        loop {
            if control.is_cancelled() {
                cancelled = true;
                break;
            }
            if let Some(delay) =
                self.next_pacing_delay(&mut window_start, &mut window_count, last_send)
            {
                if !sleep_or_cancel(control, delay).await {
                    cancelled = true;
                    break;
                }
                continue;
            }

            let Some((chat_id, is_retry)) = self.next_target(&mut pending_retry) else {
                break;
            };
            let send_now = Instant::now();
            if send_now.saturating_duration_since(window_start) >= self.window {
                window_start = send_now;
                window_count = 0;
            }
            window_count = window_count.saturating_add(1);
            last_send = Some(send_now);

            let result = (self.send)(self.client.clone(), chat_id).await;
            let retry_429 = self.record_outcome(
                control,
                chat_id,
                is_retry,
                result,
                total,
                (base_sent, base_blocked, base_failed, base_retried),
                &mut stats,
                &mut pending_retry,
            );
            if retry_429 {
                if !sleep_or_cancel(control, self.window).await {
                    cancelled = true;
                    break;
                }
                continue;
            }

            if let (Some(store), Some(id)) = (&checkpoint_store, &broadcast_id) {
                checkpoint.next_index =
                    base_index + stats.sent.len() + stats.blocked.len() + stats.failed.len();
                checkpoint.sent = base_sent + stats.sent.len();
                if stats.blocked.last() == Some(&chat_id) {
                    checkpoint.blocked.push(chat_id);
                }
                checkpoint.failed = base_failed + stats.failed.len();
                checkpoint.retried_429 = base_retried + stats.retried_429;
                finalized_since_save += 1;
                if finalized_since_save >= self.checkpoint_every {
                    finalized_since_save = 0;
                    if let Err(err) = store.save(id, &checkpoint).await {
                        storage_error = Some(err);
                        break;
                    }
                }
            }
        }

        if storage_error.is_none()
            && finalized_since_save > 0
            && let (Some(store), Some(id)) = (&checkpoint_store, &broadcast_id)
            && let Err(err) = store.save(id, &checkpoint).await
        {
            storage_error = Some(err);
        }

        (
            BroadcastReport {
                sent: stats.sent,
                blocked: stats.blocked,
                failed: stats.failed,
                retried_429: stats.retried_429,
                duration: started.elapsed(),
                cancelled,
            },
            storage_error,
        )
    }

    fn next_target(&mut self, pending_retry: &mut Option<i64>) -> Option<(i64, bool)> {
        if let Some(retry_id) = pending_retry.take() {
            Some((retry_id, true))
        } else {
            self.source.next().map(|id| (id, false))
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal accumulator step keeps loop state explicit"
    )]
    fn record_outcome(
        &mut self,
        control: &BroadcastControl,
        chat_id: i64,
        is_retry: bool,
        result: Result<T, ClientError<E>>,
        total: Option<usize>,
        base: (usize, usize, usize, usize),
        stats: &mut RunAccum<T, E>,
        pending_retry: &mut Option<i64>,
    ) -> bool {
        let (base_sent, base_blocked, base_failed, base_retried) = base;
        match result {
            Ok(output) => stats.sent.push((chat_id, output)),
            Err(err) => {
                if matches!(err.classify(), ApiErrorKind::TooManyRequests { .. }) && !is_retry {
                    stats.retried_429 += 1;
                    self.update_progress(
                        control,
                        total,
                        base_sent + stats.sent.len(),
                        base_blocked + stats.blocked.len(),
                        base_failed + stats.failed.len(),
                        base_retried + stats.retried_429,
                        false,
                    );
                    *pending_retry = Some(chat_id);
                    return true;
                }
                if err.is_chat_unreachable() {
                    stats.blocked.push(chat_id);
                } else {
                    stats.failed.push((chat_id, err));
                }
            }
        }
        self.update_progress(
            control,
            total,
            base_sent + stats.sent.len(),
            base_blocked + stats.blocked.len(),
            base_failed + stats.failed.len(),
            base_retried + stats.retried_429,
            true,
        );
        false
    }

    fn next_pacing_delay(
        &self,
        window_start: &mut Instant,
        window_count: &mut u32,
        last_send: Option<Instant>,
    ) -> Option<Duration> {
        let now = Instant::now();
        if now.saturating_duration_since(*window_start) >= self.window {
            *window_start = now;
            *window_count = 0;
        }
        let mut wait: Option<Duration> = None;
        if *window_count >= self.rate
            && let Some(unlocks_at) = window_start.checked_add(self.window)
            && unlocks_at > now
        {
            wait = Some(unlocks_at.saturating_duration_since(now));
        }
        if self.pacing == Pacing::Smooth
            && let Some(prev) = last_send
        {
            let spacing = self.window / self.rate.max(1);
            if let Some(next_allowed) = prev.checked_add(spacing)
                && next_allowed > now
            {
                let gap = next_allowed.saturating_duration_since(now);
                wait = Some(wait.map_or(gap, |cur| cur.max(gap)));
            }
        }
        wait
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "updates all broadcast progress counters atomically"
    )]
    fn update_progress(
        &mut self,
        control: &BroadcastControl,
        total: Option<usize>,
        sent: usize,
        blocked: usize,
        failed: usize,
        retried_429: usize,
        notify_callback: bool,
    ) {
        let progress = BroadcastProgress {
            total,
            done: sent + blocked + failed,
            sent,
            blocked,
            failed,
            retried_429,
        };
        control.set_progress(progress);
        if notify_callback && let Some(callback) = self.on_progress.as_mut() {
            callback(progress);
        }
    }
}

/// Convenience helper for broadcasting identical text via [`SendMessage`].
pub fn broadcast_text<A, E>(
    client: A,
    chat_ids: impl IntoIterator<Item = i64>,
    text: impl Into<String>,
) -> Broadcast<
    A,
    impl FnMut(A, i64) -> BroadcastMessageFuture<E> + Send + 'static,
    BroadcastMessageFuture<E>,
    Message,
    E,
>
where
    A: Execute<SendMessage, Error = ClientError<E>> + Clone + Send + Sync + 'static,
    E: Send + 'static,
{
    let text = text.into();
    Broadcast::new(client, chat_ids, move |api: A, chat_id: i64| {
        let body = text.clone();
        let fut: BroadcastMessageFuture<E> =
            Box::pin(async move { api.execute(SendMessage::new(chat_id, body)).await });
        fut
    })
}

/// Convenience helper for broadcasting a copied message via [`CopyMessage`] (preserves
/// formatting, media, captions, and inline keyboards without re-uploading files).
pub fn broadcast_copy<A, E>(
    client: A,
    chat_ids: impl IntoIterator<Item = i64>,
    from_chat_id: impl Into<ChatId>,
    message_id: i64,
) -> Broadcast<
    A,
    impl FnMut(A, i64) -> BroadcastCopyFuture<E> + Send + 'static,
    BroadcastCopyFuture<E>,
    MessageId,
    E,
>
where
    A: Execute<CopyMessage, Error = ClientError<E>> + Clone + Send + Sync + 'static,
    E: Send + 'static,
{
    let from = from_chat_id.into();
    Broadcast::new(client, chat_ids, move |api: A, chat_id: i64| {
        let source = from.clone();
        let fut: BroadcastCopyFuture<E> = Box::pin(async move {
            api.execute(CopyMessage::new(chat_id, source, message_id))
                .await
        });
        fut
    })
}

struct RunAccum<T, E> {
    sent: Vec<(i64, T)>,
    blocked: Vec<i64>,
    failed: Vec<(i64, ClientError<E>)>,
    retried_429: usize,
}

impl<T, E> Default for RunAccum<T, E> {
    fn default() -> Self {
        Self {
            sent: Vec::new(),
            blocked: Vec::new(),
            failed: Vec::new(),
            retried_429: 0,
        }
    }
}

async fn sleep_or_cancel(control: &BroadcastControl, duration: Duration) -> bool {
    let notified = control.cancel_notify.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if control.is_cancelled() {
        return false;
    }
    tokio::select! {
        () = notified => false,
        () = sleep(duration) => !control.is_cancelled(),
    }
}
