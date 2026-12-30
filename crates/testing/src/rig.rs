//! Concurrent key-owner and polling test rig backed by `relega-tokio` (feature `tokio`).
//!
//! Unlike sequential [`conversation()`](crate::conversation), [`Rig`] runs real
//! per-key Tokio actors, bounded mailboxes, idle eviction, and optional polling
//! batches so bot authors can verify barriers, shared vs per-member key selectors,
//! and owner replacement without writing custom harness boilerplate.

use std::collections::VecDeque;
use std::future::{Future, pending};
use std::hash::Hash;
use std::panic::Location;
use std::pin::Pin;
use std::sync::Mutex;
use std::task::{Context, Poll};
use std::time::Duration;

use relega_core::bot::{Outcome, Program};
use relega_core::session::SessionKey;
use relega_telegram_client::requests::GetUpdates;
use relega_telegram_client::{Execute, Request};
use relega_telegram_types::ChatId;
use relega_telegram_types::model::Update;
use relega_tokio::{
    Actors, ConfigError, Fresh, Initialize, Loader, PollError, Polling, PollingAckMode, Registry,
    RejectReason, Rejected, Retry, Running, Ticket, TurnError,
};
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::check;
use crate::mock::{self, Call, Calls, MockClient};

/// Configure a concurrent [`Rig`] with the same limits and key selector as [`Registry`].
#[must_use = "start the test rig with .start()"]
pub struct RigBuilder<P, I, R = fn(&Update) -> Option<SessionKey>> {
    registry: Registry<P, I, R>,
    calls: Calls,
}

/// Start a [`RigBuilder`] with a fresh recording [`MockClient`] and nonblocking session factory.
pub fn rig<S, E, D, P, I>(build: impl FnOnce(MockClient) -> P, init: I) -> RigBuilder<P, Fresh<I>>
where
    P: Program<S, E, D> + 'static,
    I: Fn() -> S + Send + Sync + 'static,
{
    let (client, calls) = mock::message_client();
    rig_with(build(client), init, calls)
}

/// Start a [`RigBuilder`] from a prebuilt program and shared [`Calls`] journal.
pub fn rig_with<P, I>(program: P, init: I, calls: Calls) -> RigBuilder<P, Fresh<I>> {
    RigBuilder {
        registry: Registry::new(program, init),
        calls,
    }
}

/// Start a [`RigBuilder`] from a prebuilt program and asynchronous session loader.
pub fn rig_with_loader<P, I>(program: P, load: I, calls: Calls) -> RigBuilder<P, Loader<I>> {
    RigBuilder {
        registry: Registry::with_loader(program, load),
        calls,
    }
}

impl<P, I, R> RigBuilder<P, I, R> {
    /// Select owners using the exact same function passed to `Registry::session_key`.
    pub fn session_key<F, K>(self, route: F) -> RigBuilder<P, I, F>
    where
        F: Fn(&Update) -> Option<K>,
    {
        RigBuilder {
            registry: self.registry.session_key(route),
            calls: self.calls,
        }
    }

    /// Maximum queued turns per key beyond the active turn.
    pub fn mailbox_capacity(mut self, count: usize) -> Self {
        self.registry = self.registry.mailbox_capacity(count);
        self
    }

    /// Maximum total admitted, unfinished turns across all keys.
    pub fn max_in_flight(mut self, count: usize) -> Self {
        self.registry = self.registry.max_in_flight(count);
        self
    }

    /// Maximum active owners, including idle actors.
    pub fn max_actors(mut self, count: usize) -> Self {
        self.registry = self.registry.max_actors(count);
        self
    }

    /// Deadline for the session loader.
    pub fn init_timeout(mut self, delay: Duration) -> Self {
        self.registry = self.registry.init_timeout(delay);
        self
    }

    /// Evict inactive actors after `delay`, or pass `None` to disable eviction.
    pub fn idle_timeout(mut self, delay: Option<Duration>) -> Self {
        self.registry = self.registry.idle_timeout(delay);
        self
    }

    /// Limit individual handler execution time.
    pub fn turn_timeout(mut self, delay: Duration) -> Self {
        self.registry = self.registry.turn_timeout(delay);
        self
    }

    /// Bind the actor registry to the current Tokio runtime.
    #[expect(
        clippy::type_complexity,
        reason = "preserves zero-cost concrete Program, Initialize, and selector types inferred at start()"
    )]
    pub fn start<K, S, E, D>(self) -> Result<Rig<Registry<P, I, R>, K, S, E, D>, ConfigError>
    where
        P: Program<S, E, D> + 'static,
        I: Initialize<K, S, E> + 'static,
        R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
        K: Clone + Eq + Hash + Send + Sync + 'static,
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
    {
        Ok(Rig {
            actors: self.registry.start()?,
            calls: self.calls,
        })
    }
}

/// Running concurrent actor harness bound to the test's Tokio runtime.
pub struct Rig<C, K, S, E, D> {
    actors: Actors<C, K, S, E, D>,
    calls: Calls,
}

impl<C, K, S, E, D> Clone for Rig<C, K, S, E, D> {
    fn clone(&self) -> Self {
        Self {
            actors: self.actors.clone(),
            calls: self.calls.clone(),
        }
    }
}

impl<P, I, R, K, S, E, D> Rig<Registry<P, I, R>, K, S, E, D>
where
    P: Program<S, E, D> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    /// Submit an update without blocking on other actors.
    ///
    /// Awaiting the returned [`PendingTurn`] yields a [`TurnReport`] with the
    /// turn's [`Outcome`] and API calls recorded between submission and completion.
    pub fn submit(&self, update: Update) -> Result<PendingTurn<E>, Rejected<Update>> {
        let update_id = update.update_id;
        let start = self.calls.len();
        let ticket = self.actors.try_dispatch(update)?;
        Ok(PendingTurn {
            update_id,
            start,
            calls: self.calls.clone(),
            ticket,
        })
    }

    /// Compute the session key for `update` without starting an actor.
    pub fn key(&self, update: &Update) -> Option<K> {
        self.actors.key(update)
    }

    /// Read a session snapshot in FIFO order. Never initializes an absent key.
    pub async fn session(&self, key: &K) -> Result<Option<S>, RejectReason>
    where
        S: Clone,
    {
        self.actors.session(key).await
    }

    /// Borrow the underlying [`Actors`] registry.
    pub const fn actors(&self) -> &Actors<Registry<P, I, R>, K, S, E, D> {
        &self.actors
    }

    /// Borrow the shared outbound [`Calls`] log.
    pub const fn calls(&self) -> &Calls {
        &self.calls
    }

    /// Number of currently live session slots.
    pub fn len(&self) -> usize {
        self.actors.len()
    }

    /// Whether zero session slots remain active.
    pub fn is_empty(&self) -> bool {
        self.actors.is_empty()
    }

    /// Number of admitted, unfinished turns across all keys.
    pub fn in_flight(&self) -> usize {
        self.actors.in_flight()
    }

    /// Number of background actor tasks still tracked by the registry.
    pub fn worker_tasks(&self) -> usize {
        self.actors.worker_tasks()
    }

    /// Start an in-memory polling loop over scripted update batches using the same registry.
    pub fn start_polling(
        &self,
        batches: impl IntoIterator<Item = Vec<Update>>,
    ) -> Result<PollHarness, ConfigError> {
        self.start_polling_with_mode(batches, PollingAckMode::default())
    }

    /// Start an in-memory polling loop with an explicit [`PollingAckMode`].
    pub fn start_polling_with_mode(
        &self,
        batches: impl IntoIterator<Item = Vec<Update>>,
        mode: PollingAckMode,
    ) -> Result<PollHarness, ConfigError> {
        let (feed, requests) = UpdateFeed::new(batches);
        let running = Polling::from_updates(feed, self.actors.clone(), |_| Retry::Stop)
            .ack_mode(mode)
            .start()?;
        Ok(PollHarness { running, requests })
    }

    /// Gracefully stop intake and drain actors within `grace`.
    pub async fn shutdown(&self, grace: Duration) -> bool {
        self.actors.shutdown(grace).await
    }
}

/// Handle to an admitted concurrent turn. Await to obtain a [`TurnReport`].
#[must_use = "await the pending turn to observe its outcome and calls"]
pub struct PendingTurn<E> {
    update_id: i64,
    start: usize,
    calls: Calls,
    ticket: Ticket<E>,
}

impl<E> Future for PendingTurn<E> {
    type Output = Result<TurnReport, TurnError<E>>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.ticket).poll(cx).map(|result| {
            result.map(|outcome| TurnReport {
                update_id: self.update_id,
                outcome,
                calls: self.calls.since(self.start),
                cursor: 0,
            })
        })
    }
}

/// Outcome and recorded outbound calls for one completed concurrent turn.
///
/// Calls cover the window between this turn's submission and completion. When
/// sibling actors execute concurrently against the same [`Calls`] log, use
/// [`Self::expect_reply_in`], [`Self::expect_request`], or [`Rig::calls`] to
/// target specific recipients.
#[derive(Debug, Clone)]
pub struct TurnReport {
    update_id: i64,
    outcome: Outcome,
    calls: Vec<Call>,
    cursor: usize,
}

impl TurnReport {
    /// Update identifier that triggered this turn.
    pub const fn update_id(&self) -> i64 {
        self.update_id
    }

    /// Dispatch outcome returned by the actor.
    pub const fn outcome(&self) -> Outcome {
        self.outcome
    }

    /// Outbound calls recorded between this turn's submission and completion.
    pub fn calls(&self) -> &[Call] {
        &self.calls
    }

    #[track_caller]
    fn fail(&self, reason: &str) -> ! {
        let at = Location::caller();
        let transcript = if self.calls.is_empty() {
            "(no API calls)".into()
        } else {
            mock::transcript(&self.calls)
        };
        panic!(
            "turn (update {}) at {at}\n{reason}\n{transcript}",
            self.update_id
        );
    }

    /// Assert the actor's dispatch [`Outcome`].
    #[track_caller]
    pub fn expect_outcome(&mut self, expected: Outcome) -> &mut Self {
        if self.outcome != expected {
            self.fail(&format!("expected {expected:?}, got {:?}", self.outcome));
        }
        self
    }

    /// Consume the next text reply (`sendMessage` or `editMessageText`) and compare its text.
    #[track_caller]
    pub fn expect_reply(&mut self, text: impl Into<String>) -> &mut Self {
        let text = text.into();
        let remaining = &self.calls[self.cursor..];
        let mut iter = remaining.iter();
        if let Err(why) = check::check_reply(&mut iter, None, &text) {
            self.fail(&why);
        }
        self.cursor = self.calls.len() - iter.len();
        self
    }

    /// Consume the next text reply and verify both recipient chat and exact text.
    #[track_caller]
    pub fn expect_reply_in(
        &mut self,
        chat: impl Into<ChatId>,
        text: impl Into<String>,
    ) -> &mut Self {
        let chat = chat.into();
        let text = text.into();
        let remaining = &self.calls[self.cursor..];
        let mut iter = remaining.iter();
        if let Err(why) = check::check_reply(&mut iter, Some(&chat), &text) {
            self.fail(&why);
        }
        self.cursor = self.calls.len() - iter.len();
        self
    }

    /// Consume the next call matching `Req::METHOD` and assert exact JSON body equality.
    #[track_caller]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "ergonomic builder call site: expect_request(SendMessage::new(...))"
    )]
    pub fn expect_request<Req: Request>(&mut self, request: Req) -> &mut Self {
        request
            .validate()
            .unwrap_or_else(|why| panic!("invalid expected request `{}`: {why}", Req::METHOD));
        let body = serde_json::to_value(&request)
            .unwrap_or_else(|e| panic!("failed to serialize expected `{}`: {e}", Req::METHOD));
        let remaining = &self.calls[self.cursor..];
        let mut iter = remaining.iter();
        if let Err(why) = check::check_request(&mut iter, Req::METHOD, &body) {
            self.fail(&why);
        }
        self.cursor = self.calls.len() - iter.len();
        self
    }

    /// Assert that zero API calls occurred during this turn window.
    #[track_caller]
    pub fn expect_no_calls(&mut self) -> &mut Self {
        if !self.calls.is_empty() {
            self.fail(&format!("expected 0 API calls, got {}", self.calls.len()));
        }
        self
    }

    /// Assert that no text replies were sent during this turn window.
    #[track_caller]
    pub fn expect_no_reply(&mut self) -> &mut Self {
        if self.calls.iter().any(check::is_reply) {
            self.fail("expected no reply");
        }
        self
    }

    /// Assert the exact number of API calls observed during this turn window.
    #[track_caller]
    pub fn expect_call_count(&mut self, count: usize) -> &mut Self {
        if self.calls.len() != count {
            self.fail(&format!(
                "expected {count} API calls, got {}",
                self.calls.len()
            ));
        }
        self
    }
}

/// Scripted `getUpdates` source for offline polling tests without HTTP.
pub struct UpdateFeed {
    batches: Mutex<VecDeque<Vec<Update>>>,
    requests: mpsc::UnboundedSender<GetUpdates>,
}

impl UpdateFeed {
    /// Create a feed yielding each batch in order, then suspending on subsequent polls.
    pub fn new(
        batches: impl IntoIterator<Item = Vec<Update>>,
    ) -> (Self, mpsc::UnboundedReceiver<GetUpdates>) {
        let (requests, receiver) = mpsc::unbounded_channel();
        (
            Self {
                batches: Mutex::new(batches.into_iter().collect()),
                requests,
            },
            receiver,
        )
    }
}

impl Execute<GetUpdates> for UpdateFeed {
    type Error = &'static str;

    async fn execute(&self, request: GetUpdates) -> Result<Vec<Update>, Self::Error> {
        let _ = self.requests.send(request);
        let next = self
            .batches
            .lock()
            .expect("update feed poisoned")
            .pop_front();
        match next {
            Some(batch) => Ok(batch),
            None => pending().await,
        }
    }
}

/// Running scripted poller paired with a receiver of issued `getUpdates` requests.
pub struct PollHarness {
    running: Running<&'static str>,
    requests: mpsc::UnboundedReceiver<GetUpdates>,
}

impl PollHarness {
    /// Wait for the next `getUpdates` request issued by the poller.
    pub async fn next_poll(&mut self, limit: Duration) -> GetUpdates {
        timeout(limit, self.requests.recv())
            .await
            .expect("poller did not issue getUpdates in time")
            .expect("poller request channel closed")
    }

    /// Current committed local offset.
    pub fn offset(&self) -> i64 {
        self.running.offset()
    }

    /// Stop the poller and wait for graceful shutdown.
    pub async fn stop_and_wait(mut self) -> Result<(), PollError<&'static str>> {
        self.running.stop();
        self.running.wait().await
    }
}
