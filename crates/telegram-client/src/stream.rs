//! Runtime-agnostic throttled text streaming with overflow rollover.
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
use core::error::Error as CoreError;
use core::fmt;
use core::future::{pending, poll_fn, ready};
use core::mem;
use core::pin::Pin;
use core::task::Poll;
#[cfg(feature = "std")]
use core::task::{Context, Waker};
#[cfg(feature = "std")]
use std::sync::{Arc, Mutex, PoisonError};
#[cfg(feature = "std")]
use std::time::Instant;

use relega_telegram_types::model::{InputRichMessage, Message};
use relega_telegram_types::target::ChatTarget;
use relega_telegram_types::{ChatId, ParseMode};

use crate::reply::apply_send_message_target;
use crate::requests::{
    EditMessageText, MessageOrBoolean, SendMessage, SendMessageDraft, SendRichMessage,
    SendRichMessageDraft,
};
use crate::{ApiErrorKind, ClientError, Execute, Outcome};

/// Default Telegram UTF-16 text limit per message.
pub const DEFAULT_STREAM_MAX_UTF16: usize = 4096;

/// Default throttle window between intermediate stream edits (Telega profile: 700 ms).
pub const DEFAULT_STREAM_THROTTLE_MS: u64 = 700;

/// Default throttle window between native `sendMessageDraft` updates (250 ms).
pub const DEFAULT_DRAFT_THROTTLE_MS: u64 = 250;

/// Default live streaming cursor appended only to intermediate frames.
pub const DEFAULT_STREAM_CURSOR: &str = "▌";

/// Error classification used by [`stream_text`], [`stream_into`], and native draft streaming
/// to decide whether an intermediate failure is transient (safe to swallow while streaming
/// continues) or permanent (must abort streaming and surface immediately).
pub trait StreamError {
    /// Returns `true` when this error is transient (such as 429 flood control, a transient
    /// 5xx or network error on an idempotent edit, or a full outbound queue).
    fn is_transient(&self) -> bool;

    /// Returns `true` when Telegram rejected a draft method as unsupported for this chat
    /// (used only by explicit [`stream_draft_with_edit_fallback`]).
    fn supports_edit_fallback(&self) -> bool {
        false
    }
}

impl<E> StreamError for ClientError<E> {
    fn is_transient(&self) -> bool {
        matches!(self.outcome(), Outcome::Transient)
    }

    fn supports_edit_fallback(&self) -> bool {
        matches!(
            self,
            Self::Telegram {
                code: 400 | 404,
                ..
            }
        ) && matches!(
            self.classify(),
            ApiErrorKind::BadRequest | ApiErrorKind::Other
        )
    }
}

/// Monotonic millisecond clock and timer controlling [`stream_text`] edit throttling.
pub trait StreamClock: Send + Sync {
    /// Current monotonic timestamp in milliseconds.
    fn now_ms(&self) -> u64;

    /// Wait asynchronously for `ms` milliseconds so throttled buffered edits flush even when
    /// the chunk producer pauses.
    ///
    /// Dropping the returned future must cancel the timer immediately.
    fn sleep_ms(&self, ms: u64) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// Wall-clock monotonic [`StreamClock`] backed by [`Instant`].
///
/// Because `relega-telegram-client` is runtime-agnostic and never spawns OS threads or blocks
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
/// for zero-sleep streaming tests.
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

/// Stream chunks into a newly sent message that edits in place and rolls over on overflow.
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

/// Stream chunks into an existing placeholder `message_id`.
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
            // Initial send failure MUST surface so callers know no message was created.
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
                    // errors MUST surface immediately.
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

// ---------------------------------------------------------------------------
// Cooperative cancellation & Bot API 10.5 native draft streaming
// ---------------------------------------------------------------------------

/// Runtime-agnostic cancellation signal observed by [`stream_draft`] and [`stream_rich_draft`].
///
/// Triggered out-of-band when Telegram delivers a `stopped_message_generation` update (for
/// example via `relega_tokio::DraftRegistry`) or by an application timeout/abort signal.
pub trait CancelSignal: Send + Sync {
    /// Returns `true` if cancellation has already been requested.
    fn is_cancelled(&self) -> bool;

    /// Resolves once cancellation is requested (or immediately if already cancelled).
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// [`CancelSignal`] that never fires.
#[derive(Debug, Clone, Copy, Default)]
pub struct NeverCancel;

impl CancelSignal for NeverCancel {
    fn is_cancelled(&self) -> bool {
        false
    }

    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(pending())
    }
}

#[cfg(feature = "std")]
#[derive(Debug, Default)]
struct ManualCancelState {
    cancelled: bool,
    next_id: u64,
    waiters: Vec<(u64, Waker)>,
}

#[cfg(feature = "std")]
struct ManualCancelled {
    state: Arc<Mutex<ManualCancelState>>,
    id: u64,
    registered: bool,
    completed: bool,
}

#[cfg(feature = "std")]
impl Future for ManualCancelled {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if this.completed {
            return Poll::Ready(());
        }
        let mut state = this.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.cancelled {
            if this.registered {
                state.waiters.retain(|(id, _)| *id != this.id);
                this.registered = false;
            }
            this.completed = true;
            return Poll::Ready(());
        }
        if let Some((_, waker)) = state.waiters.iter_mut().find(|(id, _)| *id == this.id) {
            waker.clone_from(cx.waker());
        } else {
            state.waiters.push((this.id, cx.waker().clone()));
            this.registered = true;
        }
        Poll::Pending
    }
}

#[cfg(feature = "std")]
impl Drop for ManualCancelled {
    fn drop(&mut self) {
        if self.registered && !self.completed {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.waiters.retain(|(id, _)| *id != self.id);
        }
    }
}

/// Deterministic runtime-agnostic [`CancelSignal`] for unit tests and manual cancellation.
#[cfg(feature = "std")]
#[derive(Debug, Clone, Default)]
pub struct ManualCancelSignal {
    state: Arc<Mutex<ManualCancelState>>,
}

#[cfg(feature = "std")]
impl ManualCancelSignal {
    /// Create an initially uncancelled signal.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Trigger cancellation and wake all awaiting tasks immediately.
    pub fn cancel(&self) {
        let wakers = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.cancelled = true;
            mem::take(&mut state.waiters)
        };
        for (_, waker) in wakers {
            waker.wake();
        }
    }
}

#[cfg(feature = "std")]
impl CancelSignal for ManualCancelSignal {
    fn is_cancelled(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .cancelled
    }

    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let id = state.next_id;
        state.next_id = state.next_id.wrapping_add(1);
        drop(state);
        Box::pin(ManualCancelled {
            state: Arc::clone(&self.state),
            id,
            registered: false,
            completed: false,
        })
    }
}

/// Error returned when converting a username-addressed [`ChatTarget`] into a [`DraftTarget`].
///
/// Telegram's `sendMessageDraft` and `sendRichMessageDraft` require a numeric `chat_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NonNumericDraftChat;

impl fmt::Display for NonNumericDraftChat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("draft streaming requires a numeric chat_id")
    }
}

impl CoreError for NonNumericDraftChat {}

/// Destination for Bot API 10.5 `sendMessageDraft` and `sendRichMessageDraft`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DraftTarget {
    /// Numeric private `chat_id`.
    pub chat_id: i64,
    /// Optional private-chat forum topic thread identifier.
    pub message_thread_id: Option<i64>,
}

impl DraftTarget {
    /// Target numeric `chat_id` without a topic thread.
    #[must_use]
    pub const fn new(chat_id: i64) -> Self {
        Self {
            chat_id,
            message_thread_id: None,
        }
    }

    /// Attach a `message_thread_id` for private chats with topics enabled.
    #[must_use]
    pub const fn thread_id(mut self, message_thread_id: i64) -> Self {
        self.message_thread_id = Some(message_thread_id);
        self
    }

    /// Convert into a [`ChatTarget`] for final `sendMessage` / `sendRichMessage` delivery.
    #[must_use]
    pub fn to_chat_target(self) -> ChatTarget {
        let mut target = ChatTarget::new(self.chat_id);
        target.message_thread_id = self.message_thread_id;
        target
    }
}

impl TryFrom<&ChatTarget> for DraftTarget {
    type Error = NonNumericDraftChat;

    fn try_from(target: &ChatTarget) -> Result<Self, Self::Error> {
        match target.chat_id {
            ChatId::Id(chat_id) => Ok(Self {
                chat_id,
                message_thread_id: target.message_thread_id,
            }),
            ChatId::Username(_) => Err(NonNumericDraftChat),
        }
    }
}

/// Configuration for Bot API 10.5 native draft streaming ([`stream_draft`] and [`stream_rich_draft`]).
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors Bot API draft flags alongside independent client controls"
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftConfig {
    /// Non-zero draft identifier (`0` is normalized to `1`).
    pub draft_id: i64,
    /// Minimum milliseconds between intermediate draft updates (default `250`).
    pub throttle_ms: u64,
    /// Pass `can_stop: true` so Telegram displays a native "Stop" button.
    pub can_stop: bool,
    /// Pass `keep_on_stop: true` so Telegram keeps the partial draft visible until finalized.
    pub keep_on_stop: bool,
    /// Optional `parse_mode` applied to text drafts and final `sendMessage` calls.
    pub parse_mode: Option<ParseMode>,
    /// Maximum UTF-16 code units per Telegram text message (default `4096`).
    pub max_utf16_units: usize,
    /// Send an initial empty `sendMessageDraft` immediately to display Telegram's "Thinking..."
    /// indicator before the first chunk arrives.
    pub thinking_placeholder: bool,
    /// When stopped via [`CancelSignal`] with non-empty accumulated text, finalize the partial
    /// text as a real message (`sendMessage` / `sendRichMessage`) so it stays in chat history.
    pub finalize_on_stop: bool,
}

impl Default for DraftConfig {
    fn default() -> Self {
        Self {
            draft_id: 1,
            throttle_ms: DEFAULT_DRAFT_THROTTLE_MS,
            can_stop: true,
            keep_on_stop: true,
            parse_mode: None,
            max_utf16_units: DEFAULT_STREAM_MAX_UTF16,
            thinking_placeholder: false,
            finalize_on_stop: true,
        }
    }
}

impl DraftConfig {
    /// Start a draft configuration with an explicit non-zero `draft_id`.
    #[must_use]
    pub fn with_draft_id(draft_id: i64) -> Self {
        Self {
            draft_id: normalize_draft_id(draft_id),
            ..Self::default()
        }
    }

    /// Override the throttle window in milliseconds.
    #[must_use]
    pub const fn throttle_ms(mut self, throttle_ms: u64) -> Self {
        self.throttle_ms = throttle_ms;
        self
    }

    /// Disable Telegram's native "Stop" button on drafts.
    #[must_use]
    pub const fn without_stop_button(mut self) -> Self {
        self.can_stop = false;
        self
    }

    /// Hide the partial draft immediately when stopped instead of keeping it visible.
    #[must_use]
    pub const fn discard_on_stop(mut self) -> Self {
        self.keep_on_stop = false;
        self.finalize_on_stop = false;
        self
    }

    /// Keep the partial draft visible on stop without automatically sending a final message.
    #[must_use]
    pub const fn manual_finalize_on_stop(mut self) -> Self {
        self.finalize_on_stop = false;
        self
    }

    /// Apply a [`ParseMode`] to `sendMessageDraft` and final `sendMessage` requests.
    #[must_use]
    pub const fn parse_mode(mut self, mode: ParseMode) -> Self {
        self.parse_mode = Some(mode);
        self
    }

    /// Override maximum UTF-16 code units per text message.
    #[must_use]
    pub const fn max_utf16_units(mut self, max_utf16_units: usize) -> Self {
        self.max_utf16_units = max_utf16_units;
        self
    }

    /// Immediately emit an empty `sendMessageDraft` so Telegram shows a "Thinking..." indicator.
    #[must_use]
    pub const fn with_thinking_placeholder(mut self) -> Self {
        self.thinking_placeholder = true;
        self
    }
}

/// Reason a native draft stream terminated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DraftStopReason {
    /// The chunk stream ended normally.
    Completed,
    /// Cancellation fired (for example Telegram's `stopped_message_generation` update).
    Stopped,
}

/// Result returned by [`stream_draft`], [`stream_draft_with_edit_fallback`], and [`stream_rich_draft`].
#[derive(Debug, Clone, PartialEq)]
pub struct StreamedDraft {
    /// Full accumulated plain text emitted across all segments before completion or stop.
    pub text: String,
    /// Finalized permanent messages delivered to the chat (empty if nothing non-whitespace arrived).
    pub messages: Vec<Message>,
    /// Whether the stream completed naturally or was stopped early via [`CancelSignal`].
    pub stop_reason: DraftStopReason,
}

impl StreamedDraft {
    /// Returns `true` if generation was cancelled via [`CancelSignal`].
    #[must_use]
    pub const fn is_stopped(&self) -> bool {
        matches!(self.stop_reason, DraftStopReason::Stopped)
    }

    /// Borrow the last finalized message, if any.
    #[must_use]
    pub fn last_message(&self) -> Option<&Message> {
        self.messages.last()
    }
}

const fn normalize_draft_id(id: i64) -> i64 {
    if id == 0 { 1 } else { id }
}

const fn next_non_zero_draft_id(id: i64) -> i64 {
    let next = id.wrapping_add(1);
    if next == 0 { 1 } else { next }
}

enum DraftRace {
    Chunk(Option<String>),
    FlushTimer,
    Cancelled,
}

async fn race_draft(
    next_fut: &mut Pin<Box<dyn Future<Output = Option<String>> + Send + '_>>,
    timer: Option<&mut Pin<Box<dyn Future<Output = ()> + Send + '_>>>,
    cancel_fut: &mut Pin<Box<dyn Future<Output = ()> + Send + '_>>,
) -> DraftRace {
    let mut timer = timer;
    poll_fn(|cx| {
        if let Poll::Ready(()) = cancel_fut.as_mut().poll(cx) {
            return Poll::Ready(DraftRace::Cancelled);
        }
        if let Poll::Ready(chunk) = next_fut.as_mut().poll(cx) {
            return Poll::Ready(DraftRace::Chunk(chunk));
        }
        if let Some(t) = timer.as_mut()
            && let Poll::Ready(()) = t.as_mut().poll(cx)
        {
            return Poll::Ready(DraftRace::FlushTimer);
        }
        Poll::Pending
    })
    .await
}

fn build_text_draft(
    target: DraftTarget,
    draft_id: i64,
    text: String,
    config: &DraftConfig,
) -> SendMessageDraft {
    let mut req = SendMessageDraft::new(target.chat_id, draft_id).text(text);
    if let Some(tid) = target.message_thread_id {
        req = req.message_thread_id(tid);
    }
    if let Some(mode) = config.parse_mode {
        req = req.parse_mode(mode.as_str());
    }
    if config.can_stop {
        req = req.can_stop(true);
    }
    if config.keep_on_stop {
        req = req.keep_on_stop(true);
    }
    req
}

fn build_final_send_message(
    target: DraftTarget,
    text: String,
    parse_mode: Option<ParseMode>,
) -> SendMessage {
    let chat_target = target.to_chat_target();
    let mut req = apply_send_message_target(
        SendMessage::new(chat_target.chat_id.clone(), text),
        &chat_target,
    );
    if let Some(mode) = parse_mode {
        req = req.parse_mode(mode.as_str());
    }
    req
}

fn build_rich_draft(
    target: DraftTarget,
    draft_id: i64,
    rich_message: InputRichMessage,
    config: &DraftConfig,
) -> SendRichMessageDraft {
    let mut req = SendRichMessageDraft::new(target.chat_id, draft_id, rich_message);
    if let Some(tid) = target.message_thread_id {
        req = req.message_thread_id(tid);
    }
    if config.can_stop {
        req = req.can_stop(true);
    }
    if config.keep_on_stop {
        req = req.keep_on_stop(true);
    }
    req
}

fn build_final_rich_message(
    target: DraftTarget,
    rich_message: InputRichMessage,
) -> SendRichMessage {
    let mut req = SendRichMessage::new(target.chat_id, rich_message);
    if let Some(tid) = target.message_thread_id {
        req = req.message_thread_id(tid);
    }
    req
}

fn draft_remaining_ms<C: StreamClock>(
    dirty: bool,
    buffer: &str,
    last_flush_ms: Option<u64>,
    clock: &C,
    throttle_ms: u64,
) -> Option<u64> {
    if !dirty || buffer.trim().is_empty() {
        return None;
    }
    let Some(prev) = last_flush_ms else {
        return Some(0);
    };
    let elapsed = clock.now_ms().saturating_sub(prev);
    Some(throttle_ms.saturating_sub(elapsed))
}

/// Stream text using Bot API 10.5 `sendMessageDraft` and finalize with `sendMessage`.
///
/// - Sends animated native drafts with optional `can_stop` / `keep_on_stop` controls.
/// - Watches `cancel` out-of-band (for example driven by `stopped_message_generation`
///   via `relega_tokio::DraftRegistry`) and aborts generation immediately.
/// - Never falls back silently to `editMessageText`; use
///   [`stream_draft_with_edit_fallback`] if you explicitly want edit-based fallback.
/// - Rolls over cleanly at `config.max_utf16_units`, sending completed segments via
///   `sendMessage` and advancing `draft_id` for the next segment.
///
/// # Errors
/// Surfaces permanent `sendMessageDraft` errors and any `sendMessage` finalization error.
/// Transient mid-stream draft errors (such as 429 flood control) are swallowed so
/// generation continues smoothly.
pub async fn stream_draft<A, S, C, K>(
    api: &A,
    target: DraftTarget,
    chunks: S,
    clock: &C,
    cancel: &K,
    config: &DraftConfig,
) -> Result<StreamedDraft, <A as Execute<SendMessageDraft>>::Error>
where
    A: Execute<SendMessageDraft>
        + Execute<SendMessage, Error = <A as Execute<SendMessageDraft>>::Error>,
    <A as Execute<SendMessageDraft>>::Error: StreamError,
    S: TextChunkStream,
    C: StreamClock,
    K: CancelSignal,
{
    stream_draft_core(api, target, chunks, clock, cancel, config).await
}

#[expect(
    clippy::too_many_lines,
    reason = "cohesive cancellable draft streaming loop with rollover"
)]
async fn stream_draft_core<A, S, C, K>(
    api: &A,
    target: DraftTarget,
    mut chunks: S,
    clock: &C,
    cancel: &K,
    config: &DraftConfig,
) -> Result<StreamedDraft, <A as Execute<SendMessageDraft>>::Error>
where
    A: Execute<SendMessageDraft>
        + Execute<SendMessage, Error = <A as Execute<SendMessageDraft>>::Error>,
    <A as Execute<SendMessageDraft>>::Error: StreamError,
    S: TextChunkStream,
    C: StreamClock,
    K: CancelSignal,
{
    if cancel.is_cancelled() {
        return Ok(StreamedDraft {
            text: String::new(),
            messages: Vec::new(),
            stop_reason: DraftStopReason::Stopped,
        });
    }

    let max_u16 = config.max_utf16_units.max(1);
    let mut draft_id = normalize_draft_id(config.draft_id);
    let mut full_text = String::new();
    let mut buffer = String::new();
    let mut messages = Vec::new();
    let mut last_flush_ms: Option<u64> = None;
    let mut last_rendered: Option<String> = None;
    let mut had_draft = false;
    let mut dirty = false;
    let mut stopped = false;

    if config.thinking_placeholder {
        let req = build_text_draft(target, draft_id, String::new(), config);
        api.execute(req).await?;
        had_draft = true;
        last_flush_ms = Some(clock.now_ms());
    }

    loop {
        if cancel.is_cancelled() {
            stopped = true;
            break;
        }
        let next_chunk = {
            let mut next_fut = chunks.next_chunk();
            let mut cancel_fut = cancel.cancelled();
            loop {
                if let Some(remaining_ms) =
                    draft_remaining_ms(dirty, &buffer, last_flush_ms, clock, config.throttle_ms)
                {
                    if remaining_ms == 0 {
                        flush_text_draft(
                            api,
                            target,
                            draft_id,
                            &buffer,
                            clock,
                            config,
                            &mut last_flush_ms,
                            &mut last_rendered,
                            &mut had_draft,
                            &mut dirty,
                        )
                        .await?;
                        continue;
                    }
                    let mut timer = clock.sleep_ms(remaining_ms);
                    match race_draft(&mut next_fut, Some(&mut timer), &mut cancel_fut).await {
                        DraftRace::Chunk(opt) => break Some(opt),
                        DraftRace::Cancelled => {
                            stopped = true;
                            break None;
                        }
                        DraftRace::FlushTimer => {
                            drop(timer);
                            flush_text_draft(
                                api,
                                target,
                                draft_id,
                                &buffer,
                                clock,
                                config,
                                &mut last_flush_ms,
                                &mut last_rendered,
                                &mut had_draft,
                                &mut dirty,
                            )
                            .await?;
                        }
                    }
                } else {
                    match race_draft(&mut next_fut, None, &mut cancel_fut).await {
                        DraftRace::Chunk(opt) => break Some(opt),
                        DraftRace::Cancelled => {
                            stopped = true;
                            break None;
                        }
                        DraftRace::FlushTimer => {}
                    }
                }
            }
        };

        let Some(Some(chunk)) = next_chunk else {
            break;
        };
        if chunk.is_empty() {
            continue;
        }
        full_text.push_str(&chunk);
        buffer.push_str(&chunk);
        if !buffer.trim().is_empty() {
            dirty = true;
        }

        while utf16_len(&buffer) > max_u16 {
            let split_byte = find_split_byte(&buffer, max_u16);
            let head = buffer[..split_byte].to_owned();
            let tail = buffer[split_byte..].to_owned();
            if !head.trim().is_empty() {
                let msg = api
                    .execute(build_final_send_message(target, head, config.parse_mode))
                    .await?;
                messages.push(msg);
                draft_id = next_non_zero_draft_id(draft_id);
                last_rendered = None;
                last_flush_ms = None;
            }
            buffer = tail;
            dirty = !buffer.trim().is_empty();
        }

        if draft_remaining_ms(dirty, &buffer, last_flush_ms, clock, config.throttle_ms) == Some(0) {
            flush_text_draft(
                api,
                target,
                draft_id,
                &buffer,
                clock,
                config,
                &mut last_flush_ms,
                &mut last_rendered,
                &mut had_draft,
                &mut dirty,
            )
            .await?;
        }
    }

    if !buffer.trim().is_empty() && (!stopped || config.finalize_on_stop) {
        let msg = api
            .execute(build_final_send_message(target, buffer, config.parse_mode))
            .await?;
        messages.push(msg);
    }

    Ok(StreamedDraft {
        text: full_text,
        messages,
        stop_reason: if stopped {
            DraftStopReason::Stopped
        } else {
            DraftStopReason::Completed
        },
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper mutating draft loop state fields directly"
)]
async fn flush_text_draft<A, C>(
    api: &A,
    target: DraftTarget,
    draft_id: i64,
    buffer: &str,
    clock: &C,
    config: &DraftConfig,
    last_flush_ms: &mut Option<u64>,
    last_rendered: &mut Option<String>,
    had_draft: &mut bool,
    dirty: &mut bool,
) -> Result<(), <A as Execute<SendMessageDraft>>::Error>
where
    A: Execute<SendMessageDraft>,
    <A as Execute<SendMessageDraft>>::Error: StreamError,
    C: StreamClock,
{
    if buffer.trim().is_empty() {
        *dirty = false;
        return Ok(());
    }
    if last_rendered.as_deref() == Some(buffer) {
        *last_flush_ms = Some(clock.now_ms());
        *dirty = false;
        return Ok(());
    }
    let req = build_text_draft(target, draft_id, buffer.to_owned(), config);
    match api.execute(req).await {
        Ok(_) => {
            *had_draft = true;
            *last_rendered = Some(buffer.to_owned());
            *last_flush_ms = Some(clock.now_ms());
            *dirty = false;
            Ok(())
        }
        Err(err) => {
            if !*had_draft || !err.is_transient() {
                return Err(err);
            }
            *last_flush_ms = Some(clock.now_ms());
            *dirty = config.throttle_ms > 0;
            Ok(())
        }
    }
}

/// Stream text using `sendMessageDraft`, explicitly falling back to `sendMessage` +
/// `editMessageText` if the very first draft call fails with a fallback-eligible API error
/// (for example on a non-private chat or a Bot API server without draft support).
///
/// Even after falling back to edit-based streaming, cancellation via `cancel` remains active.
///
/// # Errors
/// Surfaces any error that is neither transient nor eligible for initial edit fallback,
/// as well as permanent errors during edit-based streaming.
pub async fn stream_draft_with_edit_fallback<A, S, C, K>(
    api: &A,
    target: DraftTarget,
    mut chunks: S,
    clock: &C,
    cancel: &K,
    config: &DraftConfig,
    edit_config: &StreamConfig,
) -> Result<StreamedDraft, <A as Execute<SendMessageDraft>>::Error>
where
    A: Execute<SendMessageDraft>
        + Execute<SendMessage, Error = <A as Execute<SendMessageDraft>>::Error>
        + Execute<EditMessageText, Error = <A as Execute<SendMessageDraft>>::Error>,
    <A as Execute<SendMessageDraft>>::Error: StreamError,
    S: TextChunkStream,
    C: StreamClock,
    K: CancelSignal,
{
    if cancel.is_cancelled() {
        return Ok(StreamedDraft {
            text: String::new(),
            messages: Vec::new(),
            stop_reason: DraftStopReason::Stopped,
        });
    }

    let draft_id = normalize_draft_id(config.draft_id);
    // Probe with either the thinking placeholder or the first non-empty chunk.
    let mut prefetched: Option<String> = None;
    let probe_err = if config.thinking_placeholder {
        api.execute(build_text_draft(target, draft_id, String::new(), config))
            .await
            .err()
    } else {
        let first = {
            let mut next_fut = chunks.next_chunk();
            let mut cancel_fut = cancel.cancelled();
            match race_draft(&mut next_fut, None, &mut cancel_fut).await {
                DraftRace::Cancelled => {
                    return Ok(StreamedDraft {
                        text: String::new(),
                        messages: Vec::new(),
                        stop_reason: DraftStopReason::Stopped,
                    });
                }
                DraftRace::Chunk(chunk) => chunk,
                DraftRace::FlushTimer => None,
            }
        };
        let Some(first_chunk) = first else {
            return Ok(StreamedDraft {
                text: String::new(),
                messages: Vec::new(),
                stop_reason: DraftStopReason::Completed,
            });
        };
        if first_chunk.trim().is_empty() {
            prefetched = Some(first_chunk);
            None
        } else {
            let err = api
                .execute(build_text_draft(
                    target,
                    draft_id,
                    first_chunk.clone(),
                    config,
                ))
                .await
                .err();
            prefetched = Some(first_chunk);
            err
        }
    };

    if let Some(err) = probe_err {
        if !err.supports_edit_fallback() {
            return Err(err);
        }
        return run_cancellable_edit_fallback(
            api,
            target,
            prefetched,
            chunks,
            clock,
            cancel,
            edit_config,
        )
        .await;
    }

    let mut adjusted = config.clone();
    adjusted.thinking_placeholder = false;
    let chained = PrefixedChunkStream {
        first: prefetched,
        rest: chunks,
    };
    stream_draft_core(api, target, chained, clock, cancel, &adjusted).await
}

struct PrefixedChunkStream<S> {
    first: Option<String>,
    rest: S,
}

impl<S: TextChunkStream> TextChunkStream for PrefixedChunkStream<S> {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>> {
        if let Some(chunk) = self.first.take() {
            return Box::pin(ready(Some(chunk)));
        }
        self.rest.next_chunk()
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "cohesive cancellable edit-based fallback loop"
)]
async fn run_cancellable_edit_fallback<A, S, C, K>(
    api: &A,
    target: DraftTarget,
    prefetched: Option<String>,
    chunks: S,
    clock: &C,
    cancel: &K,
    config: &StreamConfig,
) -> Result<StreamedDraft, <A as Execute<SendMessageDraft>>::Error>
where
    A: Execute<SendMessageDraft>
        + Execute<SendMessage, Error = <A as Execute<SendMessageDraft>>::Error>
        + Execute<EditMessageText, Error = <A as Execute<SendMessageDraft>>::Error>,
    <A as Execute<SendMessageDraft>>::Error: StreamError,
    S: TextChunkStream,
    C: StreamClock,
    K: CancelSignal,
{
    let chat_target = target.to_chat_target();
    let max_u16 = config.max_utf16_units.max(1);
    let mut stream = PrefixedChunkStream {
        first: prefetched,
        rest: chunks,
    };
    let mut state = StreamState {
        message_id: None,
        last_message: None,
        buffer: String::new(),
        last_flush_ms: None,
        last_rendered: None,
        had_successful_render: false,
        emitted_any: false,
        dirty: false,
    };
    let mut full_text = String::new();
    let mut messages = Vec::new();
    let mut stopped = false;

    loop {
        if cancel.is_cancelled() {
            stopped = true;
            break;
        }
        let next_chunk = {
            let mut next_fut = stream.next_chunk();
            let mut cancel_fut = cancel.cancelled();
            loop {
                if let Some(remaining_ms) = remaining_throttle_ms(&state, clock, config) {
                    if remaining_ms == 0 {
                        flush_intermediate(api, &chat_target, &mut state, clock, config, max_u16)
                            .await?;
                        continue;
                    }
                    let mut timer = clock.sleep_ms(remaining_ms);
                    match race_draft(&mut next_fut, Some(&mut timer), &mut cancel_fut).await {
                        DraftRace::Chunk(opt) => break Some(opt),
                        DraftRace::Cancelled => {
                            stopped = true;
                            break None;
                        }
                        DraftRace::FlushTimer => {
                            drop(timer);
                            flush_intermediate(
                                api,
                                &chat_target,
                                &mut state,
                                clock,
                                config,
                                max_u16,
                            )
                            .await?;
                        }
                    }
                } else {
                    match race_draft(&mut next_fut, None, &mut cancel_fut).await {
                        DraftRace::Chunk(opt) => break Some(opt),
                        DraftRace::Cancelled => {
                            stopped = true;
                            break None;
                        }
                        DraftRace::FlushTimer => {}
                    }
                }
            }
        };

        let Some(Some(chunk)) = next_chunk else {
            break;
        };
        if chunk.is_empty() {
            continue;
        }
        full_text.push_str(&chunk);
        state.buffer.push_str(&chunk);
        if !state.buffer.trim().is_empty() {
            state.emitted_any = true;
            state.dirty = true;
        }
        while utf16_len(&state.buffer) > max_u16 {
            let split_byte = find_split_byte(&state.buffer, max_u16);
            let head = state.buffer[..split_byte].to_owned();
            let tail = state.buffer[split_byte..].to_owned();
            if !head.trim().is_empty() {
                if let Some(msg) = finalize_segment(api, &chat_target, &mut state, &head).await? {
                    messages.push(msg);
                }
                state.message_id = None;
                state.last_message = None;
                state.last_rendered = None;
                state.last_flush_ms = None;
                state.had_successful_render = false;
            }
            state.buffer = tail;
            state.dirty = !state.buffer.trim().is_empty();
        }
        if remaining_throttle_ms(&state, clock, config) == Some(0) {
            flush_intermediate(api, &chat_target, &mut state, clock, config, max_u16).await?;
        }
    }

    if state.emitted_any && !state.buffer.trim().is_empty() {
        let final_text = mem::take(&mut state.buffer);
        if let Some(msg) = finalize_segment(api, &chat_target, &mut state, &final_text).await? {
            messages.push(msg);
        }
    }

    Ok(StreamedDraft {
        text: full_text,
        messages,
        stop_reason: if stopped {
            DraftStopReason::Stopped
        } else {
            DraftStopReason::Completed
        },
    })
}

/// Stream rich structured content using Bot API 10.5 `sendRichMessageDraft` and finalize
/// with `sendRichMessage`.
///
/// `render` turns the accumulated text so far into an [`InputRichMessage`] (for instance using
/// `relega_core::rich::RichMessage`). Intermediate draft calls are throttled by `config.throttle_ms`
/// and honour `cancel`, `can_stop`, `keep_on_stop`, and `finalize_on_stop`.
///
/// # Errors
/// Surfaces permanent `sendRichMessageDraft` errors and any `sendRichMessage` finalization error.
#[expect(
    clippy::too_many_lines,
    reason = "cohesive cancellable rich-draft streaming loop"
)]
pub async fn stream_rich_draft<A, S, C, K, F>(
    api: &A,
    target: DraftTarget,
    mut chunks: S,
    clock: &C,
    cancel: &K,
    config: &DraftConfig,
    mut render: F,
) -> Result<StreamedDraft, <A as Execute<SendRichMessageDraft>>::Error>
where
    A: Execute<SendRichMessageDraft>
        + Execute<SendRichMessage, Error = <A as Execute<SendRichMessageDraft>>::Error>,
    <A as Execute<SendRichMessageDraft>>::Error: StreamError,
    S: TextChunkStream,
    C: StreamClock,
    K: CancelSignal,
    F: FnMut(&str) -> InputRichMessage + Send,
{
    if cancel.is_cancelled() {
        return Ok(StreamedDraft {
            text: String::new(),
            messages: Vec::new(),
            stop_reason: DraftStopReason::Stopped,
        });
    }

    let draft_id = normalize_draft_id(config.draft_id);
    let mut full_text = String::new();
    let mut last_flush_ms: Option<u64> = None;
    let mut last_rendered: Option<String> = None;
    let mut had_draft = false;
    let mut dirty = false;
    let mut stopped = false;

    loop {
        if cancel.is_cancelled() {
            stopped = true;
            break;
        }
        let next_chunk = {
            let mut next_fut = chunks.next_chunk();
            let mut cancel_fut = cancel.cancelled();
            loop {
                if let Some(remaining_ms) =
                    draft_remaining_ms(dirty, &full_text, last_flush_ms, clock, config.throttle_ms)
                {
                    if remaining_ms == 0 {
                        flush_rich_draft(
                            api,
                            target,
                            draft_id,
                            &full_text,
                            clock,
                            config,
                            &mut render,
                            &mut last_flush_ms,
                            &mut last_rendered,
                            &mut had_draft,
                            &mut dirty,
                        )
                        .await?;
                        continue;
                    }
                    let mut timer = clock.sleep_ms(remaining_ms);
                    match race_draft(&mut next_fut, Some(&mut timer), &mut cancel_fut).await {
                        DraftRace::Chunk(opt) => break Some(opt),
                        DraftRace::Cancelled => {
                            stopped = true;
                            break None;
                        }
                        DraftRace::FlushTimer => {
                            drop(timer);
                            flush_rich_draft(
                                api,
                                target,
                                draft_id,
                                &full_text,
                                clock,
                                config,
                                &mut render,
                                &mut last_flush_ms,
                                &mut last_rendered,
                                &mut had_draft,
                                &mut dirty,
                            )
                            .await?;
                        }
                    }
                } else {
                    match race_draft(&mut next_fut, None, &mut cancel_fut).await {
                        DraftRace::Chunk(opt) => break Some(opt),
                        DraftRace::Cancelled => {
                            stopped = true;
                            break None;
                        }
                        DraftRace::FlushTimer => {}
                    }
                }
            }
        };

        let Some(Some(chunk)) = next_chunk else {
            break;
        };
        if chunk.is_empty() {
            continue;
        }
        full_text.push_str(&chunk);
        if !full_text.trim().is_empty() {
            dirty = true;
        }

        if draft_remaining_ms(dirty, &full_text, last_flush_ms, clock, config.throttle_ms)
            == Some(0)
        {
            flush_rich_draft(
                api,
                target,
                draft_id,
                &full_text,
                clock,
                config,
                &mut render,
                &mut last_flush_ms,
                &mut last_rendered,
                &mut had_draft,
                &mut dirty,
            )
            .await?;
        }
    }

    let mut messages = Vec::new();
    if !full_text.trim().is_empty() && (!stopped || config.finalize_on_stop) {
        let rich_message = render(&full_text);
        let msg = api
            .execute(build_final_rich_message(target, rich_message))
            .await?;
        messages.push(msg);
    }

    Ok(StreamedDraft {
        text: full_text,
        messages,
        stop_reason: if stopped {
            DraftStopReason::Stopped
        } else {
            DraftStopReason::Completed
        },
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper mutating rich draft loop state fields directly"
)]
async fn flush_rich_draft<A, C, F>(
    api: &A,
    target: DraftTarget,
    draft_id: i64,
    buffer: &str,
    clock: &C,
    config: &DraftConfig,
    render: &mut F,
    last_flush_ms: &mut Option<u64>,
    last_rendered: &mut Option<String>,
    had_draft: &mut bool,
    dirty: &mut bool,
) -> Result<(), <A as Execute<SendRichMessageDraft>>::Error>
where
    A: Execute<SendRichMessageDraft>,
    <A as Execute<SendRichMessageDraft>>::Error: StreamError,
    C: StreamClock,
    F: FnMut(&str) -> InputRichMessage,
{
    if buffer.trim().is_empty() {
        *dirty = false;
        return Ok(());
    }
    if last_rendered.as_deref() == Some(buffer) {
        *last_flush_ms = Some(clock.now_ms());
        *dirty = false;
        return Ok(());
    }
    let rich_message = render(buffer);
    let req = build_rich_draft(target, draft_id, rich_message, config);
    match api.execute(req).await {
        Ok(_) => {
            *had_draft = true;
            *last_rendered = Some(buffer.to_owned());
            *last_flush_ms = Some(clock.now_ms());
            *dirty = false;
            Ok(())
        }
        Err(err) => {
            if !*had_draft || !err.is_transient() {
                return Err(err);
            }
            *last_flush_ms = Some(clock.now_ms());
            *dirty = config.throttle_ms > 0;
            Ok(())
        }
    }
}
