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
pub mod jobs;
#[cfg(feature = "telegram")]
mod polling;
#[cfg(feature = "telegram")]
pub mod queue;
mod registry;
mod telemetry;
#[cfg(feature = "telegram")]
pub mod webhook;

#[cfg(feature = "telegram")]
use std::pin::Pin;
#[cfg(feature = "telegram")]
use std::time::Duration;

#[cfg(feature = "telegram")]
use relega_client::retry::Sleeper;
#[cfg(feature = "telegram")]
use tokio::time::sleep;

#[cfg(feature = "telegram")]
pub use polling::{
    DurableIngress, IngressAdmission, PollError, Polling, Progress, Retry, Running, Source, Status,
};
#[cfg(feature = "telegram")]
pub use webhook::{
    AckBoundary, DEFAULT_HEALTH_PROBE_TIMEOUT, DEFAULT_MAX_BODY_BYTES, DEFAULT_REPLY_TIMEOUT,
    IngressFuture, LoggedWebhookResponder, OutboundIntentSink, SecretToken, WEBHOOK_SECRET_HEADER,
    WebhookConfig, WebhookHandle, WebhookIngress, WebhookReplyHub, WebhookResponder,
    WebhookResponse, WebhookSendOutcome, WebhookSetupError,
};

pub use jobs::{
    BackgroundContext, BackgroundContextFactory, ContextCreateFuture, ContextRetryPolicy,
    DEFAULT_CONTEXT_RETRY_ATTEMPTS, DEFAULT_CONTEXT_RETRY_DELAY, JobError, JobFuture, JobHandlerFn,
    JobRunOutcome, JobRunner, OwnerDispatchFn, ScheduleBackend, ScheduledJob, Scheduler,
    SchedulerShutdownReport,
};
pub use registry::{
    Actors, ConfigError, DEFAULT_MAX_RESTARTS, DEFAULT_RESTART_WINDOW, Initialize, Registry,
    RejectReason, Rejected, RestartBudget, Ticket, TurnError, Unfinished, UnfinishedReason,
};
#[doc(hidden)]
pub use registry::{Fresh, Loader};
#[cfg(feature = "telegram")]
pub use relega_core::session::{
    Sender as SessionSender, SessionKey, by_chat, by_chat_and_sender, by_user,
};
pub use relega_core::wait::WaitAttemptId;
pub use telemetry::{
    ActorExitReason, HealthReport, HealthStatus, JobOutcomeKind, RuntimeEvent, ShutdownPhase,
    SinkId, TelemetrySink, TurnOutcomeKind,
};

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
