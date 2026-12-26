//! Runtime-agnostic throttled text streaming with overflow rollover (`AC-P5.4`).
//!
//! Creates a message (or edits an existing placeholder), throttles intermediate edits
//! via [`StreamClock`], flushes buffered edits on a real async timer even when the
//! producer pauses, swallows only transient mid-stream edit failures so the answer
//! continues, rolls over cleanly at UTF-16 message boundaries, and strips the cursor
//! on the final edit. Dropping the returned future stops streaming and cancels any
//! pending timer immediately.

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::{IntoIter, Vec};
use core::future::poll_fn;
#[cfg(feature = "std")]
use core::future::{pending, ready};
use core::mem;
use core::pin::Pin;
use core::task::Poll;
#[cfg(feature = "std")]
use core::task::{Context, Waker};
#[cfg(feature = "std")]
use std::sync::{Arc, Mutex, PoisonError};
#[cfg(feature = "std")]
use std::time::Instant;

use relega_types::model::Message;
use relega_types::target::ChatTarget;

use crate::reply::apply_send_message_target;
use crate::requests::{EditMessageText, MessageOrBoolean, SendMessage};
use crate::{ClientError, Execute, Outcome};

/// Default Telegram UTF-16 text limit per message.
pub const DEFAULT_STREAM_MAX_UTF16: usize = 4096;

/// Default throttle window between intermediate stream edits (Telega profile: 700 ms).
pub const DEFAULT_STREAM_THROTTLE_MS: u64 = 700;

/// Default live streaming cursor appended only to intermediate frames.
pub const DEFAULT_STREAM_CURSOR: &str = "▌";

/// Error classification used by [`stream_text`] and [`stream_into`] to decide whether an
/// intermediate edit failure is transient (safe to swallow while streaming continues) or
/// permanent (must abort streaming and surface immediately) (`AC-P5.4`).
pub trait StreamError {
    /// Returns `true` when this error is transient (such as 429 flood control, a transient
    /// 5xx or network error on an idempotent edit, or a full outbound queue).
    fn is_transient(&self) -> bool;
}

impl<E> StreamError for ClientError<E> {
    fn is_transient(&self) -> bool {
        matches!(self.outcome(), Outcome::Transient)
    }
}

/// Monotonic millisecond clock and timer controlling [`stream_text`] edit throttling (`AC-P5.4`).
pub trait StreamClock: Send + Sync {
    /// Current monotonic timestamp in milliseconds.
    fn now_ms(&self) -> u64;

    /// Wait asynchronously for `ms` milliseconds so throttled buffered edits flush even when
    /// the chunk producer pauses (`AC-P5.4`).
    ///
    /// Dropping the returned future must cancel the timer immediately.
    fn sleep_ms(&self, ms: u64) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// Wall-clock monotonic [`StreamClock`] backed by [`Instant`].
///
/// Because `relega-client` is runtime-agnostic and never spawns OS threads or blocks
/// executor threads, [`StreamClock::sleep_ms`] resolves immediately for `0` and otherwise
/// waits for the next chunk or stream completion. On Tokio, use `TokioStreamClock` for
/// idle-producer flush timers.
#[cfg(feature = "std")]
#[derive(Debug, Clone)]
pub struct SystemStreamClock {
    origin: Instant,
}

#[cfg(feature = "std")]
impl Default for SystemStreamClock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "std")]
impl SystemStreamClock {
    /// Create a clock starting at zero from now.
    #[must_use]
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

#[cfg(feature = "std")]
impl StreamClock for SystemStreamClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn sleep_ms(&self, ms: u64) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        if ms == 0 {
            Box::pin(ready(()))
        } else {
            Box::pin(pending())
        }
    }
}

#[cfg(feature = "std")]
#[derive(Debug, Default)]
struct ManualClockState {
    now_ms: u64,
    next_id: u64,
    waiters: Vec<ManualWaiter>,
}

#[cfg(feature = "std")]
#[derive(Debug)]
struct ManualWaiter {
    id: u64,
    deadline_ms: u64,
    waker: Waker,
}

#[cfg(feature = "std")]
struct ManualSleep {
    state: Arc<Mutex<ManualClockState>>,
    id: u64,
    deadline_ms: u64,
    registered: bool,
    completed: bool,
}

#[cfg(feature = "std")]
impl Future for ManualSleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if this.completed {
            return Poll::Ready(());
        }
        let mut state = this.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.now_ms >= this.deadline_ms {
            if this.registered {
                state.waiters.retain(|w| w.id != this.id);
                this.registered = false;
            }
            this.completed = true;
            return Poll::Ready(());
        }
        if let Some(existing) = state.waiters.iter_mut().find(|w| w.id == this.id) {
            existing.waker.clone_from(cx.waker());
        } else {
            state.waiters.push(ManualWaiter {
                id: this.id,
                deadline_ms: this.deadline_ms,
                waker: cx.waker().clone(),
            });
            this.registered = true;
        }
        Poll::Pending
    }
}

#[cfg(feature = "std")]
impl Drop for ManualSleep {
    fn drop(&mut self) {
        if self.registered && !self.completed {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.waiters.retain(|w| w.id != self.id);
        }
    }
}

#[cfg(feature = "std")]
fn take_ready_wakers(state: &mut ManualClockState) -> Vec<Waker> {
    let now = state.now_ms;
    let mut ready_wakers = Vec::new();
    let mut idx = 0;
    while idx < state.waiters.len() {
        if state.waiters[idx].deadline_ms <= now {
            ready_wakers.push(state.waiters.swap_remove(idx).waker);
        } else {
            idx += 1;
        }
    }
    ready_wakers
}

/// Deterministic manual [`StreamClock`] with timer waking and cancellation tracking
/// for zero-sleep streaming tests (`AC-P5.4`).
#[cfg(feature = "std")]
#[derive(Debug, Clone, Default)]
pub struct ManualStreamClock {
    state: Arc<Mutex<ManualClockState>>,
}

#[cfg(feature = "std")]
impl ManualStreamClock {
    /// Create a manual clock initialized to `initial_ms`.
    #[must_use]
    pub fn new(initial_ms: u64) -> Self {
        Self {
            state: Arc::new(Mutex::new(ManualClockState {
                now_ms: initial_ms,
                next_id: 0,
                waiters: Vec::new(),
            })),
        }
    }

    /// Advance the clock by `delta_ms` and wake any pending timers whose deadline is reached.
    pub fn advance(&self, delta_ms: u64) {
        let to_wake = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.now_ms = state.now_ms.saturating_add(delta_ms);
            take_ready_wakers(&mut state)
        };
        for waker in to_wake {
            waker.wake();
        }
    }

    /// Advance the clock by `delta_ms` and wake any pending timers whose deadline is reached.
    pub fn advance_ms(&self, delta_ms: u64) {
        self.advance(delta_ms);
    }

    /// Set the clock to an exact millisecond timestamp and wake any due timers.
    pub fn set(&self, ms: u64) {
        let to_wake = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.now_ms = ms;
            take_ready_wakers(&mut state)
        };
        for waker in to_wake {
            waker.wake();
        }
    }

    /// Number of currently armed (unfired, uncancelled) [`StreamClock::sleep_ms`] timers.
    #[must_use]
    pub fn pending_timers(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .waiters
            .len()
    }
}

#[cfg(feature = "std")]
impl StreamClock for ManualStreamClock {
    fn now_ms(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .now_ms
    }

    fn sleep_ms(&self, ms: u64) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let id = state.next_id;
        state.next_id = state.next_id.wrapping_add(1);
        let deadline_ms = state.now_ms.saturating_add(ms);
        drop(state);
        Box::pin(ManualSleep {
            state: Arc::clone(&self.state),
            id,
            deadline_ms,
            registered: false,
            completed: false,
        })
    }
}

/// Asynchronous source of text chunks consumed by [`stream_text`] and [`stream_into`].
pub trait TextChunkStream: Send {
    /// Pull the next chunk, or `None` when the stream has finished.
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>>;
}

/// Synchronous iterator wrapped as a [`TextChunkStream`] (useful for deterministic tests).
#[derive(Debug)]
pub struct IterChunkStream<I>(I);

impl<I> IterChunkStream<I> {
    /// Wrap any `Send` iterator yielding strings.
    #[must_use]
    pub const fn new(iter: I) -> Self {
        Self(iter)
    }
}

impl<I, S> TextChunkStream for IterChunkStream<I>
where
    I: Iterator<Item = S> + Send,
    S: Into<String>,
{
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>> {
        let next = self.0.next().map(Into::into);
        Box::pin(async move { next })
    }
}

/// Configuration for [`stream_text`] and [`stream_into`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamConfig {
    /// Minimum milliseconds between intermediate edits.
    pub throttle_ms: u64,
    /// Trailing cursor shown while streaming and removed on the final edit.
    pub cursor: String,
    /// Maximum UTF-16 code units per Telegram message (default `4096`, clamped to `>= 1`).
    pub max_utf16_units: usize,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            throttle_ms: DEFAULT_STREAM_THROTTLE_MS,
            cursor: String::from(DEFAULT_STREAM_CURSOR),
            max_utf16_units: DEFAULT_STREAM_MAX_UTF16,
        }
    }
}

impl StreamConfig {
    /// Construct a streaming config with custom `throttle_ms`.
    #[must_use]
    pub fn with_throttle_ms(throttle_ms: u64) -> Self {
        Self {
            throttle_ms,
            ..Self::default()
        }
    }

    /// Override the streaming cursor string.
    #[must_use]
    pub fn cursor(mut self, cursor: impl Into<String>) -> Self {
        self.cursor = cursor.into();
        self
    }

    /// Override the maximum UTF-16 code units per message (clamped to `>= 1` when streaming).
    #[must_use]
    pub const fn max_utf16_units(mut self, max_utf16_units: usize) -> Self {
        self.max_utf16_units = max_utf16_units;
        self
    }
}

/// Stream chunks into a newly sent message that edits in place and rolls over on overflow (`AC-P5.4`).
///
/// - An empty stream (or only empty/whitespace chunks) sends **zero** requests and returns `Ok(None)`.
/// - Initial send, permanent intermediate edit, and final edit errors surface to the caller;
///   only transient intermediate edit errors are swallowed so streaming continues smoothly.
/// - Buffered text flushes on [`StreamClock::sleep_ms`] even when the producer pauses; dropping
///   the returned future cancels the timer immediately.
/// - No trailing cursor and no empty trailing chunk appear in the finished messages.
pub async fn stream_text<A, S, C>(
    api: &A,
    target: &ChatTarget,
    chunks: S,
    clock: &C,
    config: &StreamConfig,
) -> Result<Option<Message>, <A as Execute<SendMessage>>::Error>
where
    A: Execute<SendMessage> + Execute<EditMessageText, Error = <A as Execute<SendMessage>>::Error>,
    <A as Execute<SendMessage>>::Error: StreamError,
    S: TextChunkStream,
    C: StreamClock,
{
    stream_impl(api, target, None, chunks, clock, config).await
}

/// Stream chunks into an existing placeholder `message_id` (`AC-P5.4`).
///
/// If the very first edit on `message_id` fails (even with a transient error), the error
/// surfaces immediately to the caller.
pub async fn stream_into<A, S, C>(
    api: &A,
    target: &ChatTarget,
    message_id: i64,
    chunks: S,
    clock: &C,
    config: &StreamConfig,
) -> Result<Option<Message>, <A as Execute<SendMessage>>::Error>
where
    A: Execute<SendMessage> + Execute<EditMessageText, Error = <A as Execute<SendMessage>>::Error>,
    <A as Execute<SendMessage>>::Error: StreamError,
    S: TextChunkStream,
    C: StreamClock,
{
    stream_impl(api, target, Some(message_id), chunks, clock, config).await
}

struct StreamState {
    message_id: Option<i64>,
    last_message: Option<Message>,
    buffer: String,
    last_flush_ms: Option<u64>,
    last_rendered: Option<String>,
    had_successful_render: bool,
    emitted_any: bool,
    dirty: bool,
}

enum RaceOutcome {
    Chunk(Option<String>),
    FlushTimer,
}

async fn race_chunk_or_timer(
    next_fut: &mut Pin<Box<dyn Future<Output = Option<String>> + Send + '_>>,
    timer: &mut Pin<Box<dyn Future<Output = ()> + Send + '_>>,
) -> RaceOutcome {
    poll_fn(|cx| {
        if let Poll::Ready(chunk) = next_fut.as_mut().poll(cx) {
            return Poll::Ready(RaceOutcome::Chunk(chunk));
        }
        if let Poll::Ready(()) = timer.as_mut().poll(cx) {
            return Poll::Ready(RaceOutcome::FlushTimer);
        }
        Poll::Pending
    })
    .await
}

fn remaining_throttle_ms<C: StreamClock>(
    state: &StreamState,
    clock: &C,
    config: &StreamConfig,
) -> Option<u64> {
    if !state.dirty || state.buffer.trim().is_empty() {
        return None;
    }
    let Some(prev) = state.last_flush_ms else {
        return Some(0);
    };
    let elapsed = clock.now_ms().saturating_sub(prev);
    Some(config.throttle_ms.saturating_sub(elapsed))
}

fn format_intermediate_frame(buffer: &str, cursor: &str, max_u16: usize) -> String {
    let buf_u16 = utf16_len(buffer);
    let cursor_u16 = utf16_len(cursor);
    if !cursor.is_empty() && buf_u16.saturating_add(cursor_u16) <= max_u16 {
        let mut frame = String::with_capacity(buffer.len() + cursor.len());
        frame.push_str(buffer);
        frame.push_str(cursor);
        frame
    } else {
        buffer.to_owned()
    }
}

async fn stream_impl<A, S, C>(
    api: &A,
    target: &ChatTarget,
    initial_message_id: Option<i64>,
    mut chunks: S,
    clock: &C,
    config: &StreamConfig,
) -> Result<Option<Message>, <A as Execute<SendMessage>>::Error>
where
    A: Execute<SendMessage> + Execute<EditMessageText, Error = <A as Execute<SendMessage>>::Error>,
    <A as Execute<SendMessage>>::Error: StreamError,
    S: TextChunkStream,
    C: StreamClock,
{
    let max_u16 = config.max_utf16_units.max(1);
    let mut state = StreamState {
        message_id: initial_message_id,
        last_message: None,
        buffer: String::new(),
        last_flush_ms: None,
        last_rendered: None,
        had_successful_render: false,
        emitted_any: false,
        dirty: false,
    };

    loop {
        let next_chunk = {
            let mut next_fut = chunks.next_chunk();
            loop {
                if let Some(remaining_ms) = remaining_throttle_ms(&state, clock, config) {
                    if remaining_ms == 0 {
                        flush_intermediate(api, target, &mut state, clock, config, max_u16).await?;
                        continue;
                    }
                    let mut timer = clock.sleep_ms(remaining_ms);
                    match race_chunk_or_timer(&mut next_fut, &mut timer).await {
                        RaceOutcome::Chunk(opt) => break opt,
                        RaceOutcome::FlushTimer => {
                            drop(timer);
                            flush_intermediate(api, target, &mut state, clock, config, max_u16)
                                .await?;
                        }
                    }
                } else {
                    break next_fut.await;
                }
            }
        };

        let Some(chunk) = next_chunk else {
            break;
        };
        if chunk.is_empty() {
            continue;
        }
        state.buffer.push_str(&chunk);
        if !state.buffer.trim().is_empty() {
            state.emitted_any = true;
            state.dirty = true;
        }

        // Roll over only once the plain buffer exceeds `max_u16`.
        while utf16_len(&state.buffer) > max_u16 {
            let split_byte = find_split_byte(&state.buffer, max_u16);
            let head = state.buffer[..split_byte].to_owned();
            let tail = state.buffer[split_byte..].to_owned();

            if !head.trim().is_empty() {
                let finalized = finalize_segment(api, target, &mut state, &head).await?;
                state.last_message = finalized;
                state.message_id = None;
                state.last_rendered = None;
                state.last_flush_ms = None;
                state.had_successful_render = false;
            }
            state.buffer = tail;
            state.dirty = !state.buffer.trim().is_empty();
        }

        if remaining_throttle_ms(&state, clock, config) == Some(0) {
            flush_intermediate(api, target, &mut state, clock, config, max_u16).await?;
        }
    }

    if !state.emitted_any || state.buffer.trim().is_empty() {
        return Ok(state.last_message);
    }

    let final_text = mem::take(&mut state.buffer);
    let final_msg = finalize_segment(api, target, &mut state, &final_text).await?;
    Ok(final_msg.or(state.last_message))
}

async fn flush_intermediate<A, C>(
    api: &A,
    target: &ChatTarget,
    state: &mut StreamState,
    clock: &C,
    config: &StreamConfig,
    max_u16: usize,
) -> Result<(), <A as Execute<SendMessage>>::Error>
where
    A: Execute<SendMessage> + Execute<EditMessageText, Error = <A as Execute<SendMessage>>::Error>,
    <A as Execute<SendMessage>>::Error: StreamError,
    C: StreamClock,
{
    if state.buffer.trim().is_empty() {
        state.dirty = false;
        return Ok(());
    }
    let frame = format_intermediate_frame(&state.buffer, &config.cursor, max_u16);
    if state.last_rendered.as_deref() == Some(frame.as_str()) {
        state.last_flush_ms = Some(clock.now_ms());
        state.dirty = false;
        return Ok(());
    }

    match state.message_id {
        None => {
            // Initial send failure MUST surface (`AC-P5.4`).
            let req = apply_send_message_target(
                SendMessage::new(target.chat_id.clone(), frame.clone()),
                target,
            );
            let msg = api.execute(req).await?;
            state.message_id = Some(msg.message_id);
            state.last_message = Some(msg);
            state.last_rendered = Some(frame);
            state.had_successful_render = true;
            state.last_flush_ms = Some(clock.now_ms());
            state.dirty = false;
        }
        Some(mid) => {
            let req = build_edit(target, mid, frame.clone());
            match api.execute(req).await {
                Ok(resp) => {
                    if let MessageOrBoolean::Message(msg) = resp {
                        state.last_message = Some(*msg);
                    }
                    state.last_rendered = Some(frame);
                    state.had_successful_render = true;
                    state.last_flush_ms = Some(clock.now_ms());
                    state.dirty = false;
                }
                Err(err) => {
                    // Initial edit on a placeholder (`stream_into`) and permanent intermediate
                    // errors MUST surface immediately (`AC-P5.4`).
                    if !state.had_successful_render || !err.is_transient() {
                        return Err(err);
                    }
                    state.last_flush_ms = Some(clock.now_ms());
                    state.dirty = config.throttle_ms > 0;
                }
            }
        }
    }
    Ok(())
}

async fn finalize_segment<A>(
    api: &A,
    target: &ChatTarget,
    state: &mut StreamState,
    text: &str,
) -> Result<Option<Message>, <A as Execute<SendMessage>>::Error>
where
    A: Execute<SendMessage> + Execute<EditMessageText, Error = <A as Execute<SendMessage>>::Error>,
{
    if text.trim().is_empty() {
        return Ok(state.last_message.clone());
    }
    match state.message_id {
        None => {
            let req = apply_send_message_target(
                SendMessage::new(target.chat_id.clone(), text.to_owned()),
                target,
            );
            let msg = api.execute(req).await?;
            state.had_successful_render = true;
            Ok(Some(msg))
        }
        Some(mid) => {
            if state.last_rendered.as_deref() == Some(text) {
                return Ok(state.last_message.clone());
            }
            let req = build_edit(target, mid, text.to_owned());
            let msg = match api.execute(req).await? {
                MessageOrBoolean::Message(msg) => Some(*msg),
                MessageOrBoolean::Boolean(_) => None,
            };
            state.had_successful_render = true;
            Ok(msg)
        }
    }
}

fn build_edit(target: &ChatTarget, message_id: i64, text: String) -> EditMessageText {
    let mut req = EditMessageText::new()
        .chat_id(target.chat_id.clone())
        .message_id(message_id)
        .text(text);
    req.business_connection_id
        .clone_from(&target.business_connection_id);
    req
}

fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

fn find_split_byte(text: &str, max_units: usize) -> usize {
    let mut units = 0_usize;
    let mut last_fit = 0_usize;
    let mut last_newline = None;
    let mut last_space = None;
    for (idx, ch) in text.char_indices() {
        let ch_units = ch.len_utf16();
        if units.saturating_add(ch_units) > max_units {
            break;
        }
        units = units.saturating_add(ch_units);
        let end = idx + ch.len_utf8();
        last_fit = end;
        if ch == '\n' && !text[..end].trim().is_empty() {
            last_newline = Some(end);
        }
        if ch.is_whitespace() && !text[..end].trim().is_empty() {
            last_space = Some(end);
        }
    }
    if last_fit == 0 {
        return text.chars().next().map_or(0, char::len_utf8);
    }
    if last_fit == text.len() {
        return last_fit;
    }
    last_newline.or(last_space).unwrap_or(last_fit)
}

/// Collect chunks from a `Vec<String>` as a [`TextChunkStream`].
#[must_use]
pub fn chunks_from_vec(chunks: Vec<String>) -> IterChunkStream<IntoIter<String>> {
    IterChunkStream::new(chunks.into_iter())
}
