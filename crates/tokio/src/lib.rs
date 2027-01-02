//! Bounded per-key actors, supervision, health probing, structured telemetry,
//! and optional Telegram long polling, outbound queue, and broadcast runner on
//! an application-owned Tokio runtime.
//!
//! Build a [`Registry`] from a statically composed program. Admission returns a
//! [`Ticket`] immediately. Await it to observe completion. Dropping the ticket
//! leaves the admitted event with the actor. Queues and sessions live in
//! memory. Admission does not confirm delivery of a reply or survive a crash.
//!
//! Use [`Registry::keyed`] with an application-defined event and key selector.
//! Disable default features to leave out the Telegram client, polling, queue,
//! and broadcast modules. Enable the optional `serde` feature to serialize
//! [`HealthReport`] directly.

#[cfg(feature = "telegram")]
pub mod broadcast;
mod budget;
#[cfg(feature = "telegram")]
pub mod chat_action;
#[cfg(feature = "telegram")]
pub mod commands;
#[cfg(feature = "telegram")]
pub mod draft;
#[cfg(feature = "storage")]
pub mod durable_actors;
pub mod hub;
pub mod inspector;
pub mod jobs;
pub mod lifecycle;
pub mod local;
pub mod mailbox;
#[cfg(feature = "metrics")]
pub mod metrics_sink;
#[cfg(feature = "telegram")]
pub mod multibot;
#[cfg(feature = "telegram")]
mod polling;
#[cfg(feature = "telegram")]
pub mod queue;
mod registry;
#[cfg(feature = "telegram")]
pub mod roles;
#[cfg(feature = "storage")]
pub mod runners;
mod scheduler;
#[cfg(feature = "storage")]
pub mod storage_bridge;
pub mod system;
mod telemetry;
pub mod timeout;
#[cfg(feature = "telegram")]
pub mod webhook;

use std::io;
#[cfg(feature = "telegram")]
use std::pin::Pin;
#[cfg(feature = "telegram")]
use std::time::Duration;

#[cfg(feature = "telegram")]
use relega_telegram_client::retry::Sleeper;
#[cfg(feature = "telegram")]
use relega_telegram_client::stream::{StreamClock, TextChunkStream};
#[cfg(feature = "telegram")]
use tokio::sync::mpsc::Receiver;
#[cfg(feature = "telegram")]
use tokio::time::{Instant, sleep};

#[cfg(feature = "telegram")]
pub use chat_action::{
    ChatActionGuard, ChatActionLayer, HandlerChatActionExt, WithChatAction, chat_action_layer,
    typing_layer, with_chat_action, with_typing,
};
#[cfg(feature = "telegram")]
pub use commands::{CommandSyncError, publish_commands};
#[cfg(feature = "telegram")]
pub use draft::{ActiveDraft, DraftCancelSignal, DraftRegistry, DraftStopDispatch};
#[cfg(feature = "metrics")]
pub use metrics_sink::{MetricsSink, RUNTIME_METRIC_NAMES};
#[cfg(feature = "telegram")]
pub use multibot::{
    ActiveBot, BotId, BotManager, MaybeActiveBot, MultiBotPolling, MultiBotPollingConfig,
    MultiBotRoute, MultiBotWebhook, MultiBotWebhookConfig, multi_bot_registry,
    multi_bot_registry_with_loader,
};
#[cfg(feature = "telegram")]
pub use polling::{
    DurableIngress, IngressAdmission, PollError, Polling, PollingAckMode, Progress, Retry, Running,
    Source, Status,
};
#[cfg(feature = "telegram")]
pub use roles::{RoleChecker, RoleDenied, RoleGrant, RoleGuardLayer, RoleTarget, role_guard};
#[cfg(feature = "storage")]
pub use runners::{
    AggregateRunner, CborDurableCodec, CollectedTurnOutputs, DEFAULT_STATE_CACHE_CAPACITY,
    DurableCodec, DurableRunnerConfig, DurableStep, JsonDurableCodec, OutboxCollector,
    ProgramDurableRunner,
};
#[cfg(all(feature = "storage", feature = "telegram"))]
pub use storage_bridge::KvBroadcastCheckpointStore;
#[cfg(feature = "storage")]
pub use storage_bridge::KvScheduleBackend;
pub use timeout::{TimeoutLayer, handler_timeout};
#[cfg(feature = "telegram")]
pub use webhook::{
    AckBoundary, DEFAULT_HEALTH_PROBE_TIMEOUT, DEFAULT_MAX_BODY_BYTES, DEFAULT_REPLY_TIMEOUT,
    IngressFuture, LoggedWebhookResponder, OutboundIntentSink, SecretToken, WEBHOOK_SECRET_HEADER,
    WebhookConfig, WebhookHandle, WebhookIngress, WebhookReplyHub, WebhookResponder,
    WebhookResponse, WebhookSendOutcome, WebhookSetupError,
};

#[cfg(feature = "storage")]
pub use durable_actors::{
    CommitContext, DurableActors, DurableActorsBuilder, DurableActorsConfig, EntityHostCatalog,
    EntityStorageKind, EntityStorageSpec, ExecutionPlacement, RequiredStorageGuarantees,
    StorageCapabilities, StorageSelectionError, StreamReplayPlan,
};
pub use hub::{
    CLOSE_CODE_REVOKED, CLOSE_CODE_SHUTDOWN, CLOSE_CODE_SLOW_CONSUMER, CloseReason,
    SubscriptionGuard, TopicHub, TopicSubscriber,
};
pub use inspector::{
    ActorInspection, AdminStateError, QuarantinedActor, RegistrySummary, RouteMetricSnapshot,
    StageCount, TapEvent, TapLimits, TapSubscription, TurnRecord,
};
pub use jobs::{
    BackgroundContext, BackgroundContextFactory, ContextCreateFuture, ContextRetryPolicy,
    DEFAULT_CONTEXT_RETRY_ATTEMPTS, DEFAULT_CONTEXT_RETRY_DELAY, JobError, JobFuture, JobHandlerFn,
    JobRunOutcome, JobRunner, OwnerDispatchFn, ScheduleBackend, ScheduledJob, Scheduler,
    SchedulerShutdownReport,
};
pub use lifecycle::{
    ActorCtx, ActorLifecycle, ActorTimers, AskError, CommitMode, DEFAULT_MAX_HOP_DEPTH,
    NoopLifecycle, PanicPolicy, SelfHandle,
};
pub use local::{LocalActors, LocalBoxFuture, LocalCoreHandle, LocalRegistry};
pub use mailbox::{OverflowPolicy, Priority};
pub use registry::{
    Actors, ConfigError, DEFAULT_MAX_RESTARTS, DEFAULT_RESTART_WINDOW, EarlyAction, Initialize,
    Registry, RejectReason, Rejected, RestartBudget, Ticket, TurnError, Unfinished,
    UnfinishedReason,
};
#[doc(hidden)]
pub use registry::{Fresh, Loader};
pub use relega_core::middleware::PanicInfo;
#[cfg(feature = "telegram")]
pub use relega_core::session::{
    Sender as SessionSender, SessionKey, by_chat, by_chat_and_sender, by_user,
};
pub use relega_core::wait::WaitAttemptId;
pub use system::{
    ActorSystem, BoxFuture, ComponentInspectorSnapshot, DynActors, QueueActorSnapshot,
    SystemComponent, SystemInspectorSnapshot,
};
pub use telemetry::{
    ActorExitReason, HealthReport, HealthStatus, JobOutcomeKind, RuntimeEvent, ShutdownPhase,
    SinkId, TelemetrySink, TurnOutcomeKind,
};

/// Wait for a process shutdown signal (`Ctrl+C`, and `SIGTERM` on Unix).
///
/// # Errors
/// Returns an [`io::Error`] if the OS signal handler cannot be installed.
pub async fn shutdown_signal() -> io::Result<()> {
    use tokio::signal::ctrl_c;

    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            res = ctrl_c() => res,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    {
        ctrl_c().await
    }
}

/// Async [`Sleeper`] backed by `tokio::time::sleep` (respects `tokio::time::pause`).
#[cfg(feature = "telegram")]
#[derive(Debug, Default, Clone, Copy)]
pub struct TokioSleeper;

#[cfg(feature = "telegram")]
impl Sleeper for TokioSleeper {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(sleep(duration))
    }
}

/// [`StreamClock`] backed by `tokio::time::Instant` (respects `tokio::time::pause` and `advance`).
#[cfg(feature = "telegram")]
#[derive(Debug, Clone)]
pub struct TokioStreamClock {
    origin: Instant,
}

#[cfg(feature = "telegram")]
impl Default for TokioStreamClock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "telegram")]
impl TokioStreamClock {
    /// Start a Tokio stream clock anchored at the current Tokio `Instant`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

#[cfg(feature = "telegram")]
impl StreamClock for TokioStreamClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn sleep_ms(&self, ms: u64) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(sleep(Duration::from_millis(ms)))
    }
}

/// [`TextChunkStream`] backed by a Tokio `mpsc::Receiver<String>`.
#[cfg(feature = "telegram")]
#[derive(Debug)]
pub struct MpscChunkStream {
    rx: Receiver<String>,
}

#[cfg(feature = "telegram")]
impl MpscChunkStream {
    /// Wrap a Tokio `mpsc::Receiver<String>` as a [`TextChunkStream`].
    #[must_use]
    pub const fn new(rx: Receiver<String>) -> Self {
        Self { rx }
    }
}

#[cfg(feature = "telegram")]
impl TextChunkStream for MpscChunkStream {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>> {
        Box::pin(self.rx.recv())
    }
}

#[cfg(all(test, feature = "telegram"))]
mod tests {
    use std::time::Duration;

    use relega_telegram_client::stream::{StreamClock, StreamConfig, TextChunkStream, stream_text};
    use relega_telegram_client::target::ChatTarget;
    use relega_testing::mock;
    use tokio::sync::mpsc;
    use tokio::task::yield_now;
    use tokio::time::advance;

    use super::{MpscChunkStream, TokioStreamClock};

    #[tokio::test(start_paused = true)]
    async fn tokio_stream_clock_tracks_now_sleeps_and_cancels_cleanly() {
        let clock = TokioStreamClock::new();
        assert_eq!(clock.now_ms(), 0);

        // Dropping a pending sleep cancels immediately without panicking or stalling.
        let cancelled = clock.sleep_ms(1_000);
        drop(cancelled);

        let sleeper = clock.sleep_ms(250);
        advance(Duration::from_millis(250)).await;
        sleeper.await;
        assert_eq!(clock.now_ms(), 250);

        // Dropping an in-flight stream_text future cancels its Tokio flush timer cleanly.
        let (client, calls) = mock::interactive_client();
        let (tx, rx) = mpsc::channel(4);
        let target = ChatTarget::new(102);
        let cfg = StreamConfig::with_throttle_ms(500);
        let cancel_clock = TokioStreamClock::new();
        let handle = tokio::spawn(async move {
            stream_text(
                &client,
                &target,
                MpscChunkStream::new(rx),
                &cancel_clock,
                &cfg,
            )
            .await
        });
        tx.send(String::from("First")).await.expect("send first");
        tx.send(String::from(" buffered"))
            .await
            .expect("send buffered");
        for _ in 0..4 {
            yield_now().await;
        }
        assert_eq!(calls.len(), 1);
        handle.abort();
        let _ = handle.await;
        advance(Duration::from_millis(1_000)).await;
        for _ in 0..4 {
            yield_now().await;
        }
        // Aborted stream never fired its pending flush timer.
        assert_eq!(calls.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn mpsc_chunk_stream_flushes_throttled_text_on_timer_while_producer_pauses() {
        let (tx, rx) = mpsc::channel(8);
        let mut raw_stream = MpscChunkStream::new(rx);
        tx.send(String::from("one")).await.expect("send one");
        assert_eq!(raw_stream.next_chunk().await.as_deref(), Some("one"));
        drop(tx);
        assert_eq!(raw_stream.next_chunk().await, None);

        // Full end-to-end idle-producer timer flush with TokioStreamClock + MpscChunkStream.
        let (client, calls) = mock::interactive_client();
        let (tx, rx) = mpsc::channel(8);
        let clock = TokioStreamClock::new();
        let target = ChatTarget::new(101);
        let cfg = StreamConfig::with_throttle_ms(500);

        let handle = tokio::spawn(async move {
            stream_text(&client, &target, MpscChunkStream::new(rx), &clock, &cfg).await
        });

        tx.send(String::from("Hello")).await.expect("send hello");
        tx.send(String::from(" world")).await.expect("send world");
        for _ in 0..4 {
            yield_now().await;
        }
        // Only the initial send ran so far (" world" is throttled for 500ms).
        assert_eq!(calls.len(), 1);
        assert_eq!(calls.snapshot()[0].body["text"], "Hello▌");

        // Advance paused Tokio time while producer stays silent -> timer flushes "Hello world▌"!
        advance(Duration::from_millis(500)).await;
        for _ in 0..4 {
            yield_now().await;
        }
        assert_eq!(calls.len(), 2);
        assert_eq!(calls.snapshot()[1].method, "editMessageText");
        assert_eq!(calls.snapshot()[1].body["text"], "Hello world▌");

        // Closing the channel finalizes without cursor.
        drop(tx);
        let msg = handle
            .await
            .expect("join")
            .expect("stream ok")
            .expect("final message");
        assert_eq!(msg.text.as_deref(), Some("Hello world"));
        assert_eq!(calls.len(), 3);
        assert_eq!(calls.snapshot()[2].body["text"], "Hello world");
    }
}
