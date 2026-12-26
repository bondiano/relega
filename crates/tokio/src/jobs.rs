//! Background job runner and `S4` scheduler (`AC-S4.1`–`AC-S4.4`, `R3` telemetry).
//!
//! - [`JobRunner`] runs registered background handlers with a bounded
//!   context-creation retry budget (Telega baseline: 5 attempts including the
//!   first, spaced 60 s apart), routes session mutations through the key owner,
//!   explicitly rejects interactive "wait for next message" operations, isolates
//!   panics without auto-rescheduling side effects, cancels running jobs and
//!   retry sleeps promptly, and awaits full quiescence on shutdown.
//! - [`Scheduler`] pairs [`JobRunner`] with a pluggable [`ScheduleBackend`]
//!   (such as `SqliteDurableHost`) to provide `run_after`, `run_every`,
//!   replacement by ID, cancellation before and during execution, pending-job
//!   listing, CAS claiming, and a virtual-clock-friendly background timer loop.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::{Future, pending};
use std::mem;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use thiserror::Error;
use tokio::select;
use tokio::sync::{oneshot, watch};
use tokio::task::{JoinHandle, JoinSet, spawn};
use tokio::time::{Instant, sleep, timeout};
use tracing::{debug, warn};

use crate::telemetry::{
    JobOutcomeKind, RuntimeEvent, ShutdownPhase, SinkId, Telemetry, TelemetrySink,
};

/// Default Telega retry attempts for transient background context creation (5 including first).
pub const DEFAULT_CONTEXT_RETRY_ATTEMPTS: u32 = 5;

/// Default Telega delay between background context creation attempts (60 s).
pub const DEFAULT_CONTEXT_RETRY_DELAY: Duration = Duration::from_secs(60);

/// Bounded retry policy for transient background context creation failures (`AC-S4.4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextRetryPolicy {
    /// Total attempts including the initial try (`>= 1`).
    pub max_attempts: u32,
    /// Delay between consecutive attempts.
    pub delay: Duration,
}

impl Default for ContextRetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: DEFAULT_CONTEXT_RETRY_ATTEMPTS,
            delay: DEFAULT_CONTEXT_RETRY_DELAY,
        }
    }
}

/// Errors produced by background job execution (`AC-S4.4`).
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum JobError {
    /// Background jobs cannot block waiting for a user's next interactive message.
    #[error("waiting for the next interactive message is disallowed inside a background job")]
    InteractiveWaitDisallowed,
    /// No handler is registered under this name (persisted job data stays preserved).
    #[error("unregistered job handler: {0}")]
    UnknownHandler(String),
    /// Context creation failed across all configured attempts.
    #[error("background context creation failed after {attempts} attempts: {cause}")]
    ContextCreationFailed {
        /// Total attempts performed.
        attempts: u32,
        /// Safe diagnostic error string.
        cause: String,
    },
    /// Job was cancelled before or during execution.
    #[error("job cancelled")]
    Cancelled,
    /// Application job handler returned an error.
    #[error("job handler failed: {0}")]
    HandlerFailed(String),
    /// Job task panicked (side effects are NOT automatically rescheduled).
    #[error("job handler panicked")]
    Panicked,
}

/// Asynchronous boxed future returned by named background job handlers.
pub type JobFuture = Pin<Box<dyn Future<Output = Result<(), JobError>> + Send>>;

/// Closure dispatching a session mutation through the key owner (`Actors`).
pub type OwnerDispatchFn = Arc<dyn Fn(String, Vec<u8>) -> JobFuture + Send + Sync>;

/// Execution context handed to a running background job (`AC-S4.4`).
///
/// Exposes application services, reply target, and key-owner session dispatch,
/// while explicitly rejecting interactive waits via [`Self::wait_for_next_message`].
pub struct BackgroundContext<S, R> {
    job_id: String,
    target_key: String,
    payload: Vec<u8>,
    services: S,
    reply_target: R,
    dispatch_to_owner: OwnerDispatchFn,
    cancelled: Arc<AtomicBool>,
}

impl<S: fmt::Debug, R: fmt::Debug> fmt::Debug for BackgroundContext<S, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackgroundContext")
            .field("job_id", &self.job_id)
            .field("target_key", &self.target_key)
            .field("services", &self.services)
            .field("reply_target", &self.reply_target)
            .finish_non_exhaustive()
    }
}

impl<S, R> BackgroundContext<S, R> {
    /// Identifier of the currently executing scheduled job.
    pub fn job_id(&self) -> &str {
        &self.job_id
    }

    /// Target actor/session key owning any session mutation.
    pub fn target_key(&self) -> &str {
        &self.target_key
    }

    /// Persisted opaque payload bytes for this job.
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    /// Borrow application services available to this job.
    pub const fn services(&self) -> &S {
        &self.services
    }

    /// Borrow the reply target associated with this job.
    pub const fn reply_target(&self) -> &R {
        &self.reply_target
    }

    /// Check whether cancellation was requested while this job is executing.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Route a session mutation through the key owner rather than mutating state directly.
    pub async fn mutate_session_via_owner(
        &self,
        mutation_payload: Vec<u8>,
    ) -> Result<(), JobError> {
        if self.is_cancelled() {
            return Err(JobError::Cancelled);
        }
        (self.dispatch_to_owner)(self.target_key.clone(), mutation_payload).await
    }

    /// Explicitly reject waiting for the next user message inside a background job (`AC-S4.4`).
    pub const fn wait_for_next_message(&self) -> Result<(), JobError> {
        Err(JobError::InteractiveWaitDisallowed)
    }
}

/// Asynchronous boxed future returned by [`BackgroundContextFactory::create`].
pub type ContextCreateFuture<'a, S, R> =
    Pin<Box<dyn Future<Output = Result<(S, R), String>> + Send + 'a>>;

/// Trait constructing [`BackgroundContext`] inputs for each job invocation (`AC-S4.4`).
pub trait BackgroundContextFactory<S, R>: Send + Sync + 'static {
    /// Create `(services, reply_target)` for `target_key`. Transient errors are retried
    /// according to [`ContextRetryPolicy`].
    fn create(&self, job_id: &str, target_key: &str) -> ContextCreateFuture<'_, S, R>;
}

/// Named background job handler callback.
pub type JobHandlerFn<S, R> = Arc<dyn Fn(BackgroundContext<S, R>) -> JobFuture + Send + Sync>;

/// Outcome of executing one dispatched job occurrence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobRunOutcome {
    /// Job identifier.
    pub job_id: String,
    /// Number of context-creation attempts performed.
    pub context_attempts: u32,
    /// Terminal execution result (`Ok(())` or categorized [`JobError`]).
    pub result: Result<(), JobError>,
}

/// Explicit shutdown report returned by [`JobRunner::shutdown`] (`AC-S4.4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchedulerShutdownReport {
    /// Number of in-flight jobs that completed before the shutdown grace deadline.
    pub completed: usize,
    /// Job IDs that were still running when the grace deadline expired and had to be cancelled/aborted.
    pub unfinished_job_ids: Vec<String>,
    /// `true` if the grace deadline expired with unfinished jobs remaining.
    pub timed_out: bool,
}

struct RunningJobEntry {
    cancelled: Arc<AtomicBool>,
    cancel_tx: watch::Sender<bool>,
}

struct RunnerState {
    closed: bool,
    tasks: JoinSet<JobRunOutcome>,
    running: BTreeMap<String, RunningJobEntry>,
    shutdown_waiter: Option<watch::Receiver<Option<SchedulerShutdownReport>>>,
}

impl Default for RunnerState {
    fn default() -> Self {
        Self {
            closed: false,
            tasks: JoinSet::new(),
            running: BTreeMap::new(),
            shutdown_waiter: None,
        }
    }
}

/// Tokio background job runner supporting named handlers, cancellation before and
/// during execution (waking retry sleeps and aborting inner handler tasks to full
/// quiescence), context-creation retries, panic containment, and structured
/// telemetry (`AC-S4.1`, `AC-S4.3`, `AC-S4.4`, `R3`).
pub struct JobRunner<S, R, F> {
    factory: Arc<F>,
    retry: ContextRetryPolicy,
    dispatch_to_owner: OwnerDispatchFn,
    handlers: Arc<Mutex<BTreeMap<String, JobHandlerFn<S, R>>>>,
    state: Arc<Mutex<RunnerState>>,
    force_stop_tx: watch::Sender<bool>,
    telemetry: Arc<Telemetry>,
}

impl<S, R, F> fmt::Debug for JobRunner<S, R, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobRunner")
            .field("retry", &self.retry)
            .finish_non_exhaustive()
    }
}

impl<S, R, F> JobRunner<S, R, F>
where
    S: Send + 'static,
    R: Send + 'static,
    F: BackgroundContextFactory<S, R>,
{
    /// Create a new background job runner backed by `factory` and key-owner dispatcher.
    pub fn new(factory: F, retry: ContextRetryPolicy, dispatch_to_owner: OwnerDispatchFn) -> Self {
        let (force_stop_tx, _rx) = watch::channel(false);
        Self {
            factory: Arc::new(factory),
            retry: ContextRetryPolicy {
                max_attempts: retry.max_attempts.max(1),
                delay: retry.delay,
            },
            dispatch_to_owner,
            handlers: Arc::new(Mutex::new(BTreeMap::new())),
            state: Arc::new(Mutex::new(RunnerState::default())),
            force_stop_tx,
            telemetry: Arc::new(Telemetry::default()),
        }
    }

    /// Attach a structured [`TelemetrySink`] observing job and shutdown events (`R3`).
    pub fn add_telemetry_sink(&self, sink: impl TelemetrySink) -> SinkId {
        self.telemetry.add_sink(sink)
    }

    /// Register a named background job handler (`AC-S4.1`).
    pub fn register<H, Fut>(&self, name: impl Into<String>, handler: H)
    where
        H: Fn(BackgroundContext<S, R>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), JobError>> + Send + 'static,
    {
        let boxed: JobHandlerFn<S, R> = Arc::new(move |ctx| Box::pin(handler(ctx)));
        self.handlers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name.into(), boxed);
    }

    /// Return the set of currently registered handler names (used to preserve unknown jobs).
    pub fn registered_handler_names(&self) -> BTreeSet<String> {
        self.handlers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect()
    }

    /// Cancel an in-flight job by ID, immediately waking any retry sleep and aborting
    /// the inner handler task cleanly (`AC-S4.1`).
    pub fn cancel_running(&self, job_id: &str) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = state.running.get(job_id) {
            entry.cancelled.store(true, Ordering::SeqCst);
            let _ = entry.cancel_tx.send(true);
            true
        } else {
            false
        }
    }

    /// Spawn execution of a claimed job occurrence with bounded context retries,
    /// cancellation-aware sleeps/handlers, and panic containment.
    ///
    /// Returns a [`JoinHandle`] that resolves to [`JobRunOutcome`] once the job finishes.
    pub fn spawn_job(
        &self,
        job_id: impl Into<String>,
        handler_name: &str,
        target_key: impl Into<String>,
        payload: Vec<u8>,
    ) -> Result<JoinHandle<JobRunOutcome>, JobError> {
        let handler = self
            .handlers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(handler_name)
            .cloned()
            .ok_or_else(|| JobError::UnknownHandler(handler_name.to_owned()))?;

        let job_id = job_id.into();
        let target_key = target_key.into();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let force_stop_rx = self.force_stop_tx.subscribe();

        let factory = Arc::clone(&self.factory);
        let retry = self.retry;
        let dispatch_to_owner = Arc::clone(&self.dispatch_to_owner);
        let state_ref = Arc::clone(&self.state);
        let telemetry = Arc::clone(&self.telemetry);

        let id_for_join = job_id.clone();
        let (tx, rx) = oneshot::channel();

        // Hold `state` mutex across closed-check, `running` insertion, and `tasks.spawn`
        // to eliminate any TOCTOU race against `shutdown()`.
        let active_jobs = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.closed {
                return Err(JobError::Cancelled);
            }
            guard.running.insert(
                job_id.clone(),
                RunningJobEntry {
                    cancelled: Arc::clone(&cancel_flag),
                    cancel_tx,
                },
            );
            let active_now = guard.running.len();
            let flag_for_task = Arc::clone(&cancel_flag);
            let telemetry_for_task = Arc::clone(&telemetry);
            guard.tasks.spawn(execute_job_task(
                JobTaskArgs {
                    job_id,
                    target_key,
                    payload,
                    factory,
                    retry,
                    handler,
                    dispatch_to_owner,
                    cancel_flag: flag_for_task,
                    cancel_rx,
                    force_stop_rx,
                    state: state_ref,
                    telemetry: telemetry_for_task,
                },
                tx,
            ));
            active_now
        };

        telemetry.emit(&RuntimeEvent::JobStarted { active_jobs });

        Ok(spawn(async move {
            rx.await.unwrap_or(JobRunOutcome {
                job_id: id_for_join,
                context_attempts: 0,
                result: Err(JobError::Cancelled),
            })
        }))
    }

    /// Close job intake, await running jobs up to `grace`, and on timeout abort
    /// inner handler tasks and await full quiescence (`AC-S4.4`).
    ///
    /// Concurrent or repeated calls share the same drain state and observe the
    /// identical [`SchedulerShutdownReport`].
    pub async fn shutdown(&self, grace: Duration) -> SchedulerShutdownReport {
        let (existing_waiter, tasks_opt, report_tx) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(waiter) = &guard.shutdown_waiter {
                (Some(waiter.clone()), None, None)
            } else {
                guard.closed = true;
                let (tx, rx) = watch::channel(None);
                guard.shutdown_waiter = Some(rx);
                let tasks = mem::take(&mut guard.tasks);
                (None, Some(tasks), Some(tx))
            }
        };

        if let Some(mut waiter) = existing_waiter {
            loop {
                if let Some(report) = waiter.borrow().clone() {
                    return report;
                }
                if waiter.changed().await.is_err() {
                    return SchedulerShutdownReport {
                        completed: 0,
                        unfinished_job_ids: Vec::new(),
                        timed_out: false,
                    };
                }
            }
        }

        let mut tasks = tasks_opt.unwrap_or_default();
        let initial_in_flight = tasks.len();
        self.telemetry.emit(&RuntimeEvent::Shutdown {
            phase: ShutdownPhase::Started,
            remaining_in_flight: initial_in_flight,
        });

        let mut completed = 0usize;
        let drain_result = timeout(grace, async {
            while let Some(joined) = tasks.join_next().await {
                if joined.is_ok() {
                    completed += 1;
                }
            }
        })
        .await;

        let timed_out = drain_result.is_err();
        let unfinished_job_ids = if timed_out {
            let remaining: Vec<String> = {
                let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                for entry in guard.running.values() {
                    entry.cancelled.store(true, Ordering::SeqCst);
                    let _ = entry.cancel_tx.send(true);
                }
                guard.running.keys().cloned().collect()
            };
            self.telemetry.emit(&RuntimeEvent::Shutdown {
                phase: ShutdownPhase::TimedOut,
                remaining_in_flight: remaining.len(),
            });
            // Signal cooperative force-stop so each wrapper task aborts AND awaits its
            // inner handler task to full quiescence (never detaching running handlers!).
            let _ = self.force_stop_tx.send(true);
            while tasks.join_next().await.is_some() {}
            self.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .running
                .clear();
            remaining
        } else {
            self.telemetry.emit(&RuntimeEvent::Shutdown {
                phase: ShutdownPhase::Drained,
                remaining_in_flight: 0,
            });
            Vec::new()
        };

        self.telemetry.emit(&RuntimeEvent::Shutdown {
            phase: ShutdownPhase::Completed,
            remaining_in_flight: 0,
        });

        let report = SchedulerShutdownReport {
            completed,
            unfinished_job_ids,
            timed_out,
        };
        if let Some(tx) = report_tx {
            let _ = tx.send(Some(report.clone()));
        }
        report
    }
}

struct JobTaskArgs<S, R, F> {
    job_id: String,
    target_key: String,
    payload: Vec<u8>,
    factory: Arc<F>,
    retry: ContextRetryPolicy,
    handler: JobHandlerFn<S, R>,
    dispatch_to_owner: OwnerDispatchFn,
    cancel_flag: Arc<AtomicBool>,
    cancel_rx: watch::Receiver<bool>,
    force_stop_rx: watch::Receiver<bool>,
    state: Arc<Mutex<RunnerState>>,
    telemetry: Arc<Telemetry>,
}

async fn execute_job_task<S, R, F>(
    mut args: JobTaskArgs<S, R, F>,
    tx: oneshot::Sender<JobRunOutcome>,
) -> JobRunOutcome
where
    S: Send + 'static,
    R: Send + 'static,
    F: BackgroundContextFactory<S, R>,
{
    let started_at = Instant::now();
    let (attempts, ctx_pair, last_cause) = acquire_context_with_retries(
        &*args.factory,
        args.retry,
        &args.job_id,
        &args.target_key,
        &args.cancel_flag,
        &mut args.cancel_rx,
        &mut args.force_stop_rx,
    )
    .await;

    let result = if args.cancel_flag.load(Ordering::SeqCst) || *args.force_stop_rx.borrow() {
        Err(JobError::Cancelled)
    } else if let Some((services, reply_target)) = ctx_pair {
        let ctx = BackgroundContext {
            job_id: args.job_id.clone(),
            target_key: args.target_key,
            payload: args.payload,
            services,
            reply_target,
            dispatch_to_owner: args.dispatch_to_owner,
            cancelled: Arc::clone(&args.cancel_flag),
        };
        run_isolated_handler(
            args.handler,
            ctx,
            &args.cancel_flag,
            &mut args.cancel_rx,
            &mut args.force_stop_rx,
        )
        .await
    } else {
        Err(JobError::ContextCreationFailed {
            attempts,
            cause: last_cause,
        })
    };

    args.state
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .running
        .remove(&args.job_id);

    let outcome_kind = classify_job_result(&result);
    args.telemetry.emit(&RuntimeEvent::JobFinished {
        outcome: outcome_kind,
        context_attempts: attempts,
        duration: started_at.elapsed(),
    });

    let outcome = JobRunOutcome {
        job_id: args.job_id,
        context_attempts: attempts,
        result,
    };
    let _ = tx.send(outcome.clone());
    outcome
}

async fn wait_flag(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    pending::<()>().await;
}

async fn acquire_context_with_retries<S, R, F>(
    factory: &F,
    retry: ContextRetryPolicy,
    job_id: &str,
    target_key: &str,
    cancel_flag: &AtomicBool,
    cancel_rx: &mut watch::Receiver<bool>,
    force_stop_rx: &mut watch::Receiver<bool>,
) -> (u32, Option<(S, R)>, String)
where
    F: BackgroundContextFactory<S, R>,
{
    let mut attempts = 0u32;
    let mut last_cause = String::new();
    while attempts < retry.max_attempts {
        if cancel_flag.load(Ordering::SeqCst) || *force_stop_rx.borrow() {
            return (attempts, None, last_cause);
        }
        attempts += 1;
        let create_res = select! {
            biased;
            () = wait_flag(force_stop_rx) => return (attempts, None, last_cause),
            () = wait_flag(cancel_rx) => return (attempts, None, last_cause),
            res = factory.create(job_id, target_key) => res,
        };
        match create_res {
            Ok(pair) => return (attempts, Some(pair), last_cause),
            Err(cause) => {
                last_cause = cause;
                if attempts < retry.max_attempts {
                    select! {
                        biased;
                        () = wait_flag(force_stop_rx) => return (attempts, None, last_cause),
                        () = wait_flag(cancel_rx) => return (attempts, None, last_cause),
                        () = sleep(retry.delay) => {}
                    }
                }
            }
        }
    }
    (attempts, None, last_cause)
}

async fn run_isolated_handler<S, R>(
    handler: JobHandlerFn<S, R>,
    ctx: BackgroundContext<S, R>,
    cancel_flag: &AtomicBool,
    cancel_rx: &mut watch::Receiver<bool>,
    force_stop_rx: &mut watch::Receiver<bool>,
) -> Result<(), JobError>
where
    S: Send + 'static,
    R: Send + 'static,
{
    // Spawn isolated child task for panic containment, but NEVER detach it:
    // on cancel or shutdown force-stop, abort AND await the child handle to quiescence.
    let mut inner = spawn(handler(ctx));
    select! {
        biased;
        joined = &mut inner => match joined {
            Ok(res) => res,
            Err(err) if err.is_cancelled() => Err(JobError::Cancelled),
            Err(_) => Err(JobError::Panicked),
        },
        () = wait_flag(force_stop_rx) => {
            cancel_flag.store(true, Ordering::SeqCst);
            inner.abort();
            let _ = inner.await;
            Err(JobError::Cancelled)
        }
        () = wait_flag(cancel_rx) => {
            cancel_flag.store(true, Ordering::SeqCst);
            inner.abort();
            let _ = inner.await;
            Err(JobError::Cancelled)
        }
    }
}

const fn classify_job_result(res: &Result<(), JobError>) -> JobOutcomeKind {
    match res {
        Ok(()) => JobOutcomeKind::Succeeded,
        Err(JobError::Cancelled) => JobOutcomeKind::Cancelled,
        Err(JobError::ContextCreationFailed { .. }) => JobOutcomeKind::ContextCreationFailed,
        Err(JobError::Panicked) => JobOutcomeKind::Panicked,
        Err(
            JobError::HandlerFailed(_)
            | JobError::InteractiveWaitDisallowed
            | JobError::UnknownHandler(_),
        ) => JobOutcomeKind::HandlerFailed,
    }
}

/// Persisted schedule descriptor managed by [`Scheduler`] (`S4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledJob {
    /// Stable job identifier (replacing by ID increments `generation`).
    pub job_id: String,
    /// Monotonic replacement generation (`>= 1`).
    pub generation: u64,
    /// Target actor/session key receiving mutations.
    pub target_key: String,
    /// Registered background handler name.
    pub handler_name: String,
    /// Opaque persisted payload bytes (preserved even when handler is unknown).
    pub payload: Vec<u8>,
    /// Next due timestamp in milliseconds on the backend clock.
    pub next_run_ms: u64,
    /// Optional repeating interval in milliseconds (`None` for one-shot).
    pub interval_ms: Option<u64>,
}

/// Storage bridge implemented by durable backends (such as `SqliteDurableHost`,
/// `PostgresDurableHost`, or `KvScheduleStore`) to drive [`Scheduler`] without
/// coupling `relega-tokio` to a specific DB driver.
pub trait ScheduleBackend: Send + Sync + 'static {
    /// Current backend clock time in milliseconds.
    fn now_ms(&self) -> u64;

    /// Insert or replace a one-shot or recurring job by ID, returning its generation.
    fn upsert_job(
        &self,
        job_id: &str,
        target_key: &str,
        handler_name: &str,
        payload: &[u8],
        due_at_ms: u64,
        interval_ms: Option<u64>,
    ) -> impl Future<Output = Result<u64, String>> + Send;

    /// Cancel a pending job by ID; returns `true` if it was active.
    fn cancel_job(&self, job_id: &str) -> impl Future<Output = Result<bool, String>> + Send;

    /// List currently pending active jobs ordered by `(next_run_ms, job_id)`.
    fn list_pending(&self) -> impl Future<Output = Result<Vec<ScheduledJob>, String>> + Send;

    /// CAS-claim one due job for `(job_id, expected_generation, expected_next_run_ms)`.
    ///
    /// Unknown handlers must be left intact without claiming.
    fn claim_due(
        &self,
        job_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
        known_handlers: &BTreeSet<String>,
    ) -> impl Future<Output = Result<Vec<ScheduledJob>, String>> + Send;
}

/// Complete `S4` scheduler runtime combining a pluggable [`ScheduleBackend`] with
/// [`JobRunner`] for `run_after`, `run_every`, replacement by ID, cancellation before
/// and during execution, CAS claiming, and a controlled-clock background loop.
pub struct Scheduler<S, R, F, B> {
    runner: Arc<JobRunner<S, R, F>>,
    backend: Arc<B>,
    loop_stop_tx: watch::Sender<bool>,
    loop_task: Mutex<Option<JoinHandle<()>>>,
}

impl<S, R, F, B> fmt::Debug for Scheduler<S, R, F, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scheduler").finish_non_exhaustive()
    }
}

impl<S, R, F, B> Scheduler<S, R, F, B>
where
    S: Send + 'static,
    R: Send + 'static,
    F: BackgroundContextFactory<S, R>,
    B: ScheduleBackend,
{
    /// Construct a scheduler around a [`JobRunner`] and [`ScheduleBackend`].
    pub fn new(runner: JobRunner<S, R, F>, backend: B) -> Self {
        let (loop_stop_tx, _) = watch::channel(false);
        Self {
            runner: Arc::new(runner),
            backend: Arc::new(backend),
            loop_stop_tx,
            loop_task: Mutex::new(None),
        }
    }

    /// Borrow the underlying [`JobRunner`].
    pub fn runner(&self) -> &JobRunner<S, R, F> {
        &self.runner
    }

    /// Borrow the underlying [`ScheduleBackend`].
    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// Register a named background job handler (`AC-S4.1`).
    pub fn register_handler<H, Fut>(&self, name: impl Into<String>, handler: H)
    where
        H: Fn(BackgroundContext<S, R>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), JobError>> + Send + 'static,
    {
        self.runner.register(name, handler);
    }

    /// Schedule (or replace by ID) a one-shot job firing after `delay` (`AC-S4.1`).
    pub async fn run_after(
        &self,
        job_id: &str,
        target_key: &str,
        handler_name: &str,
        payload: &[u8],
        delay: Duration,
    ) -> Result<u64, String> {
        let delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
        let due_at = self.backend.now_ms().saturating_add(delay_ms);
        self.backend
            .upsert_job(job_id, target_key, handler_name, payload, due_at, None)
            .await
    }

    /// Schedule (or replace by ID) a recurring job firing every `interval` (`AC-S4.1`).
    pub async fn run_every(
        &self,
        job_id: &str,
        target_key: &str,
        handler_name: &str,
        payload: &[u8],
        interval: Duration,
    ) -> Result<u64, String> {
        let interval_ms = u64::try_from(interval.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        let first_due = self.backend.now_ms().saturating_add(interval_ms);
        self.backend
            .upsert_job(
                job_id,
                target_key,
                handler_name,
                payload,
                first_due,
                Some(interval_ms),
            )
            .await
    }

    /// Cancel a job both in persistent storage (if pending) AND in flight (if executing) (`AC-S4.1`).
    ///
    /// Returns `true` if either a pending schedule or a running job was cancelled.
    pub async fn cancel(&self, job_id: &str) -> Result<bool, String> {
        let pending_cancelled = self.backend.cancel_job(job_id).await?;
        let running_cancelled = self.runner.cancel_running(job_id);
        Ok(pending_cancelled || running_cancelled)
    }

    /// List currently pending active jobs ordered by `(next_run_ms, job_id)` (`AC-S4.1`).
    pub async fn list_pending(&self) -> Result<Vec<ScheduledJob>, String> {
        self.backend.list_pending().await
    }

    /// Poll due jobs once using CAS claiming per schedule and dispatch claimed jobs to [`JobRunner`].
    pub async fn tick_once(&self) -> Result<Vec<JoinHandle<JobRunOutcome>>, String> {
        let now = self.backend.now_ms();
        let known = self.runner.registered_handler_names();
        let pending = self.backend.list_pending().await?;
        let mut spawned = Vec::new();
        for job in pending {
            if job.next_run_ms > now {
                break;
            }
            let claimed = self
                .backend
                .claim_due(&job.job_id, job.generation, job.next_run_ms, &known)
                .await?;
            for occ in claimed {
                match self.runner.spawn_job(
                    occ.job_id.clone(),
                    &occ.handler_name,
                    occ.target_key,
                    occ.payload,
                ) {
                    Ok(handle) => spawned.push(handle),
                    Err(err) => {
                        warn!(
                            job_id = %occ.job_id,
                            error = %err,
                            "claimed scheduled job could not be spawned"
                        );
                    }
                }
            }
        }
        Ok(spawned)
    }

    /// Start a background Tokio polling loop driven by `poll_interval` (works under
    /// `tokio::time::pause()`). Calling this twice replaces any finished handle.
    pub fn start_loop(&self, poll_interval: Duration) {
        let mut guard = self
            .loop_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if guard.as_ref().is_some_and(|h| !h.is_finished()) {
            return;
        }
        let runner = Arc::clone(&self.runner);
        let backend = Arc::clone(&self.backend);
        let mut stop_rx = self.loop_stop_tx.subscribe();
        let handle = spawn(async move {
            'poll: loop {
                if *stop_rx.borrow() {
                    break 'poll;
                }
                let now = backend.now_ms();
                let known = runner.registered_handler_names();
                let pending_res = select! {
                    biased;
                    () = wait_flag(&mut stop_rx) => break 'poll,
                    res = backend.list_pending() => res,
                };
                match pending_res {
                    Ok(pending) => {
                        for job in pending {
                            if *stop_rx.borrow() {
                                break 'poll;
                            }
                            if job.next_run_ms > now {
                                break;
                            }
                            let claim_res = select! {
                                biased;
                                () = wait_flag(&mut stop_rx) => break 'poll,
                                res = backend.claim_due(
                                    &job.job_id,
                                    job.generation,
                                    job.next_run_ms,
                                    &known,
                                ) => res,
                            };
                            match claim_res {
                                Ok(claimed) => {
                                    for occ in claimed {
                                        if *stop_rx.borrow() {
                                            break 'poll;
                                        }
                                        debug!(job_id = %occ.job_id, "scheduler dispatching due job");
                                        if let Err(err) = runner.spawn_job(
                                            occ.job_id.clone(),
                                            &occ.handler_name,
                                            occ.target_key,
                                            occ.payload,
                                        ) {
                                            warn!(
                                                job_id = %occ.job_id,
                                                error = %err,
                                                "claimed scheduled job could not be spawned"
                                            );
                                        }
                                    }
                                }
                                Err(err) => {
                                    warn!(
                                        job_id = %job.job_id,
                                        error = %err,
                                        "scheduler failed to claim due job"
                                    );
                                }
                            }
                        }
                    }
                    Err(err) => {
                        warn!(error = %err, "scheduler failed to list pending jobs");
                    }
                }
                select! {
                    biased;
                    () = wait_flag(&mut stop_rx) => break 'poll,
                    () = sleep(poll_interval) => {}
                }
            }
        });
        *guard = Some(handle);
    }

    /// Stop the polling loop (if started) and shut down [`JobRunner`] to full quiescence.
    pub async fn shutdown(&self, grace: Duration) -> SchedulerShutdownReport {
        let started = Instant::now();
        let _ = self.loop_stop_tx.send(true);
        let loop_handle = self
            .loop_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut handle) = loop_handle
            && timeout(grace, &mut handle).await.is_err()
        {
            handle.abort();
            let _ = timeout(Duration::from_millis(50), handle).await;
        }
        let remaining = grace.saturating_sub(started.elapsed());
        self.runner.shutdown(remaining).await
    }
}

#[cfg(test)]
mod tests {
    use std::future::ready;
    use std::sync::atomic::AtomicUsize;

    use tokio::sync::Notify;

    use super::*;

    struct DummyFactory;

    impl BackgroundContextFactory<(), ()> for DummyFactory {
        fn create(&self, _job_id: &str, _target_key: &str) -> ContextCreateFuture<'_, (), ()> {
            Box::pin(ready(Ok(((), ()))))
        }
    }

    fn make_runner() -> JobRunner<(), (), DummyFactory> {
        let dispatch: OwnerDispatchFn = Arc::new(|_, _| Box::pin(ready(Ok(()))));
        JobRunner::new(DummyFactory, ContextRetryPolicy::default(), dispatch)
    }

    struct StalledListBackend {
        entered_list: Arc<Notify>,
        claims: Arc<AtomicUsize>,
    }

    impl ScheduleBackend for StalledListBackend {
        fn now_ms(&self) -> u64 {
            1_000
        }

        fn upsert_job(
            &self,
            _job_id: &str,
            _target_key: &str,
            _handler_name: &str,
            _payload: &[u8],
            _due_at_ms: u64,
            _interval_ms: Option<u64>,
        ) -> impl Future<Output = Result<u64, String>> + Send {
            ready(Ok(1))
        }

        fn cancel_job(&self, _job_id: &str) -> impl Future<Output = Result<bool, String>> + Send {
            ready(Ok(false))
        }

        async fn list_pending(&self) -> Result<Vec<ScheduledJob>, String> {
            self.entered_list.notify_one();
            pending::<()>().await;
            Ok(Vec::new())
        }

        fn claim_due(
            &self,
            _job_id: &str,
            _expected_generation: u64,
            _expected_next_run_ms: u64,
            _known_handlers: &BTreeSet<String>,
        ) -> impl Future<Output = Result<Vec<ScheduledJob>, String>> + Send {
            self.claims.fetch_add(1, Ordering::SeqCst);
            ready(Ok(Vec::new()))
        }
    }

    struct StalledClaimBackend {
        entered_claim: Arc<Notify>,
        claims: Arc<AtomicUsize>,
        pending_jobs: Vec<ScheduledJob>,
    }

    impl ScheduleBackend for StalledClaimBackend {
        fn now_ms(&self) -> u64 {
            1_000
        }

        fn upsert_job(
            &self,
            _job_id: &str,
            _target_key: &str,
            _handler_name: &str,
            _payload: &[u8],
            _due_at_ms: u64,
            _interval_ms: Option<u64>,
        ) -> impl Future<Output = Result<u64, String>> + Send {
            ready(Ok(1))
        }

        fn cancel_job(&self, _job_id: &str) -> impl Future<Output = Result<bool, String>> + Send {
            ready(Ok(false))
        }

        fn list_pending(&self) -> impl Future<Output = Result<Vec<ScheduledJob>, String>> + Send {
            ready(Ok(self.pending_jobs.clone()))
        }

        async fn claim_due(
            &self,
            _job_id: &str,
            _expected_generation: u64,
            _expected_next_run_ms: u64,
            _known_handlers: &BTreeSet<String>,
        ) -> Result<Vec<ScheduledJob>, String> {
            self.claims.fetch_add(1, Ordering::SeqCst);
            self.entered_claim.notify_one();
            pending::<()>().await;
            Ok(Vec::new())
        }
    }

    struct GateListBackend {
        release_list: Arc<Notify>,
        entered_list: Arc<Notify>,
        claims: Arc<AtomicUsize>,
        pending_jobs: Vec<ScheduledJob>,
    }

    impl ScheduleBackend for GateListBackend {
        fn now_ms(&self) -> u64 {
            1_000
        }

        fn upsert_job(
            &self,
            _job_id: &str,
            _target_key: &str,
            _handler_name: &str,
            _payload: &[u8],
            _due_at_ms: u64,
            _interval_ms: Option<u64>,
        ) -> impl Future<Output = Result<u64, String>> + Send {
            ready(Ok(1))
        }

        fn cancel_job(&self, _job_id: &str) -> impl Future<Output = Result<bool, String>> + Send {
            ready(Ok(false))
        }

        async fn list_pending(&self) -> Result<Vec<ScheduledJob>, String> {
            self.entered_list.notify_one();
            self.release_list.notified().await;
            Ok(self.pending_jobs.clone())
        }

        fn claim_due(
            &self,
            _job_id: &str,
            _expected_generation: u64,
            _expected_next_run_ms: u64,
            _known_handlers: &BTreeSet<String>,
        ) -> impl Future<Output = Result<Vec<ScheduledJob>, String>> + Send {
            self.claims.fetch_add(1, Ordering::SeqCst);
            ready(Ok(Vec::new()))
        }
    }

    fn due_job(id: &str) -> ScheduledJob {
        ScheduledJob {
            job_id: id.to_owned(),
            generation: 1,
            target_key: String::from("chat:1"),
            handler_name: String::from("noop"),
            payload: Vec::new(),
            next_run_ms: 500,
            interval_ms: None,
        }
    }

    #[tokio::test]
    async fn shutdown_completes_promptly_when_list_pending_is_stalled() {
        let entered = Arc::new(Notify::new());
        let claims = Arc::new(AtomicUsize::new(0));
        let scheduler = Scheduler::new(
            make_runner(),
            StalledListBackend {
                entered_list: Arc::clone(&entered),
                claims: Arc::clone(&claims),
            },
        );
        scheduler.register_handler("noop", |_| async { Ok(()) });
        scheduler.start_loop(Duration::from_millis(10));
        entered.notified().await;

        let started = Instant::now();
        let report = timeout(
            Duration::from_millis(500),
            scheduler.shutdown(Duration::from_millis(100)),
        )
        .await
        .expect("shutdown must not hang on stalled list_pending");
        assert!(!report.timed_out);
        assert!(started.elapsed() < Duration::from_millis(200));
        assert_eq!(claims.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn shutdown_completes_promptly_when_claim_due_is_stalled_and_claims_no_more_jobs() {
        let entered = Arc::new(Notify::new());
        let claims = Arc::new(AtomicUsize::new(0));
        let scheduler = Scheduler::new(
            make_runner(),
            StalledClaimBackend {
                entered_claim: Arc::clone(&entered),
                claims: Arc::clone(&claims),
                pending_jobs: vec![due_job("j1"), due_job("j2"), due_job("j3")],
            },
        );
        scheduler.register_handler("noop", |_| async { Ok(()) });
        scheduler.start_loop(Duration::from_millis(10));
        entered.notified().await;

        let started = Instant::now();
        let report = timeout(
            Duration::from_millis(500),
            scheduler.shutdown(Duration::from_millis(100)),
        )
        .await
        .expect("shutdown must not hang on stalled claim_due");
        assert!(!report.timed_out);
        assert!(started.elapsed() < Duration::from_millis(200));
        // Only the single in-flight claim that started BEFORE shutdown ran; j2 & j3 were never claimed.
        assert_eq!(claims.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn shutdown_prevents_claiming_pending_jobs_after_stop_signal() {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let claims = Arc::new(AtomicUsize::new(0));
        let scheduler = Scheduler::new(
            make_runner(),
            GateListBackend {
                release_list: Arc::clone(&release),
                entered_list: Arc::clone(&entered),
                claims: Arc::clone(&claims),
                pending_jobs: vec![due_job("j1"), due_job("j2")],
            },
        );
        scheduler.register_handler("noop", |_| async { Ok(()) });
        scheduler.start_loop(Duration::from_millis(10));
        entered.notified().await;

        let report = scheduler.shutdown(Duration::from_millis(100)).await;
        release.notify_one();
        assert!(!report.timed_out);
        assert_eq!(claims.load(Ordering::SeqCst), 0);
    }
}
