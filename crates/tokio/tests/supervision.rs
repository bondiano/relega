//! Actor supervision, health probing, graceful shutdown hooks, and structured telemetry.
//!
//! Uses neutral application events so every check runs both with and without
//! the `telegram` feature.

use std::{
    future::{pending, ready},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use relega_core::bot::{Bot, Change, Context, Outcome, Plugin, Program};
use relega_tokio::{
    ActorExitReason, ConfigError, HealthStatus, Registry, RejectReason, Rejected, RuntimeEvent,
    ShutdownPhase, Ticket, TurnError, TurnOutcomeKind, UnfinishedReason,
};
use tokio::{
    sync::Notify,
    task::yield_now,
    time::{advance, timeout},
};

const LIMIT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Gate {
    entered: Notify,
    release: Notify,
}

impl Gate {
    async fn pause(&self) {
        self.entered.notify_one();
        self.release.notified().await;
    }

    async fn wait(&self) {
        timeout(LIMIT, self.entered.notified())
            .await
            .expect("turn entered gate");
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Add(u32),
    Fail,
    Panic,
    Wait(u32),
    Hang,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Event {
    key: u16,
    id: u32,
    secret_body: &'static str,
    action: Action,
}

#[derive(Debug, Default)]
struct NonCloneState {
    total: u32,
    applied: Vec<u32>,
}

struct Worker;

impl Plugin<NonCloneState, &'static str, Arc<Gate>, Event> for Worker {
    async fn handle(
        &self,
        ctx: Context<'_, NonCloneState, Arc<Gate>, Event>,
    ) -> Result<Change<NonCloneState>, &'static str> {
        match ctx.update.action {
            Action::Add(delta) => {
                let mut applied = ctx.session.applied.clone();
                applied.push(ctx.update.id);
                Ok(Change::Set(NonCloneState {
                    total: ctx.session.total + delta,
                    applied,
                }))
            }
            Action::Fail => Err("secret_token=never-log-me"),
            Action::Panic => panic!("intentional turn crash with secret=dont-leak"),
            Action::Wait(delta) => {
                ctx.deps.pause().await;
                let mut applied = ctx.session.applied.clone();
                applied.push(ctx.update.id);
                Ok(Change::Set(NonCloneState {
                    total: ctx.session.total + delta,
                    applied,
                }))
            }
            Action::Hang => pending().await,
        }
    }
}

fn event(key: u16, id: u32, action: Action) -> Event {
    Event {
        key,
        id,
        secret_body: "bearer-super-secret-payload",
        action,
    }
}

async fn assert_changed(ticket: Result<Ticket<&'static str>, Rejected<Event>>) {
    assert_eq!(
        ticket.expect("admitted").await.expect("turn ok"),
        Outcome::Changed
    );
}

#[tokio::test(start_paused = true)]
async fn restart_budget_recovers_committed_state_isolates_siblings_and_quarantines() {
    let gate = Arc::new(Gate::default());
    let observed = Arc::new(Mutex::new(Vec::<RuntimeEvent>::new()));
    let actors = Registry::keyed(
        Bot::new(Arc::clone(&gate)).plugin(Worker),
        NonCloneState::default,
        |ev: &Event| Some(ev.key),
    )
    .restart_budget(2, Duration::from_secs(30))
    .turn_timeout(Duration::from_secs(2))
    .start()
    .expect("registry");

    let sink_log = Arc::clone(&observed);
    let _sink = actors.add_sink(move |ev: &RuntimeEvent| {
        sink_log.lock().expect("log lock").push(ev.clone());
    });

    // Commit state on key 1 and sibling key 2 (NonCloneState proves no S: Clone is required).
    assert_changed(actors.try_dispatch(event(1, 1, Action::Add(10)))).await;
    assert_changed(actors.try_dispatch(event(2, 10, Action::Add(5)))).await;

    // Handler errors and timeouts are NOT crashes and never consume restart budget.
    for id in 2..=6 {
        let res = actors
            .try_dispatch(event(1, id, Action::Fail))
            .expect("fail")
            .await;
        assert!(matches!(res, Err(TurnError::Handler(_))));
    }
    let timed_out = actors
        .try_dispatch(event(1, 7, Action::Hang))
        .expect("hang")
        .await;
    assert!(matches!(timed_out, Err(TurnError::Timeout)));

    // Two panics stay within budget (max_restarts = 2) and recover committed state (total=10).
    for crash_id in [8, 9] {
        let crashed = actors
            .try_dispatch(event(1, crash_id, Action::Panic))
            .expect("panic")
            .await;
        assert!(matches!(crashed, Err(TurnError::ActorStopped)));
    }
    assert_changed(actors.try_dispatch(event(1, 10, Action::Add(7)))).await;

    // Third panic within the window exceeds budget: key 1 enters quarantine, sibling key 2 still runs.
    let exceeded = actors
        .try_dispatch(event(1, 11, Action::Panic))
        .expect("third panic")
        .await;
    assert!(matches!(exceeded, Err(TurnError::ActorStopped)));
    assert_eq!(
        actors
            .try_dispatch(event(1, 12, Action::Add(1)))
            .expect_err("quarantined")
            .reason,
        RejectReason::RestartLimit
    );

    // Sibling key 2 remains completely unaffected.
    assert_changed(actors.try_dispatch(event(2, 13, Action::Add(4)))).await;

    // Sliding window elapses -> quarantine lifts cleanly.
    advance(Duration::from_secs(30)).await;
    assert_changed(actors.try_dispatch(event(1, 14, Action::Add(1)))).await;

    let events = observed.lock().expect("log lock").clone();
    assert!(events.iter().any(|ev| matches!(
        ev,
        RuntimeEvent::ActorQuarantined {
            restarts_in_window: 3,
            max_restarts: 2,
            ..
        }
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        RuntimeEvent::ActorExited {
            reason: ActorExitReason::RestartBudgetExceeded,
            ..
        }
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        RuntimeEvent::AdmissionRejected {
            reason: RejectReason::RestartLimit,
            ..
        }
    )));
    // Redaction check: formatted debug representations of runtime events never expose secrets.
    let dumped = format!("{events:?}");
    assert!(!dumped.contains("bearer-super-secret-payload"));
    assert!(!dumped.contains("never-log-me"));
    assert!(!dumped.contains("dont-leak"));

    assert!(actors.shutdown(LIMIT).await);
}

#[tokio::test(start_paused = true)]
async fn health_probe_tracks_healthy_overloaded_draining_and_unavailable() {
    let gate = Arc::new(Gate::default());
    let actors = Registry::keyed(
        Bot::new(Arc::clone(&gate)).plugin(Worker),
        NonCloneState::default,
        |ev: &Event| Some(ev.key),
    )
    .max_in_flight(1)
    .start()
    .expect("registry");

    let initial = actors.health(Duration::from_secs(1)).await;
    assert_eq!(initial.status, HealthStatus::Healthy);
    assert_eq!(initial.http_status_code(), 200);
    assert_eq!(initial.sessions, 0);
    assert_eq!(initial.in_flight, 0);
    assert_eq!(initial.limit, 1);

    let blocked = actors
        .try_dispatch(event(1, 1, Action::Wait(1)))
        .expect("admit");
    gate.wait().await;

    let overloaded = actors.health(Duration::from_secs(1)).await;
    assert_eq!(overloaded.status, HealthStatus::Overloaded);
    assert_eq!(overloaded.http_status_code(), 503);
    assert_eq!(overloaded.sessions, 1);
    assert_eq!(overloaded.in_flight, 1);
    assert_eq!(overloaded.limit, 1);

    // Release load -> recovers to Healthy.
    gate.release.notify_one();
    assert_eq!(blocked.await.expect("done"), Outcome::Changed);
    let recovered = actors.health(Duration::from_secs(1)).await;
    assert_eq!(recovered.status, HealthStatus::Healthy);
    assert_eq!(recovered.in_flight, 0);

    // Pause a second turn and initiate shutdown -> health reports Draining until done, then Unavailable.
    let draining_turn = actors
        .try_dispatch(event(1, 2, Action::Wait(1)))
        .expect("admit second");
    gate.wait().await;
    let shutdown_task = {
        let actors = actors.clone();
        tokio::spawn(async move { actors.shutdown(LIMIT).await })
    };
    yield_now().await;
    let draining = actors.health(Duration::from_secs(1)).await;
    assert_eq!(draining.status, HealthStatus::Draining);
    assert_eq!(draining.http_status_code(), 503);

    gate.release.notify_one();
    assert_eq!(draining_turn.await.expect("drained"), Outcome::Changed);
    assert!(shutdown_task.await.expect("join shutdown"));

    let stopped = actors.health(Duration::from_secs(1)).await;
    assert_eq!(stopped.status, HealthStatus::Unavailable);
    assert_eq!(stopped.http_status_code(), 503);
}

#[cfg(feature = "serde")]
#[tokio::test]
async fn health_report_serializes_expected_json_fields() {
    let actors = Registry::keyed(
        Bot::new(Arc::new(Gate::default())).plugin(Worker),
        NonCloneState::default,
        |ev: &Event| Some(ev.key),
    )
    .max_in_flight(16)
    .start()
    .expect("registry");

    let report = actors.health(Duration::from_secs(1)).await;
    let json = serde_json::to_value(report).expect("serialize report");
    assert_eq!(
        json,
        serde_json::json!({
            "status": "healthy",
            "sessions": 0,
            "in_flight": 0,
            "limit": 16,
        })
    );
    assert!(actors.shutdown(LIMIT).await);
}

#[tokio::test(start_paused = true)]
async fn shutdown_runs_hook_once_and_hands_off_unfinished_events_on_timeout() {
    let gate = Arc::new(Gate::default());
    let hook_runs = Arc::new(AtomicUsize::new(0));
    let unfinished = Arc::new(Mutex::new(Vec::<(u32, UnfinishedReason)>::new()));

    let hook_counter = Arc::clone(&hook_runs);
    let unfinished_log = Arc::clone(&unfinished);
    let actors = Registry::keyed(
        Bot::new(Arc::clone(&gate)).plugin(Worker),
        NonCloneState::default,
        |ev: &Event| Some(ev.key),
    )
    .on_shutdown(move || async move {
        hook_counter.fetch_add(1, Ordering::SeqCst);
    })
    .on_unfinished(move |item| {
        unfinished_log
            .lock()
            .expect("unfinished lock")
            .push((item.event.id, item.reason));
    })
    .start()
    .expect("registry");

    let events = Arc::new(Mutex::new(Vec::<RuntimeEvent>::new()));
    let sink_events = Arc::clone(&events);
    let _sink = actors.add_sink(move |ev: &RuntimeEvent| {
        sink_events.lock().expect("events").push(ev.clone());
    });

    let active = actors
        .try_dispatch(event(1, 101, Action::Wait(1)))
        .expect("active");
    gate.wait().await;
    let queued = actors
        .try_dispatch(event(1, 102, Action::Add(1)))
        .expect("queued");

    // Two concurrent shutdown calls run one sequence and invoke on_shutdown once.
    let (first, second) = tokio::join!(
        actors.shutdown(Duration::from_millis(50)),
        actors.shutdown(Duration::from_secs(10)),
    );
    assert!(!first);
    assert!(!second);
    assert_eq!(hook_runs.load(Ordering::SeqCst), 1);
    assert!(matches!(active.await, Err(TurnError::ActorStopped)));
    assert!(matches!(queued.await, Err(TurnError::ActorStopped)));
    assert_eq!(actors.in_flight(), 0);
    assert_eq!(actors.worker_tasks(), 0);

    let handed_off = unfinished.lock().expect("unfinished lock").clone();
    assert_eq!(
        handed_off,
        vec![
            (101, UnfinishedReason::InFlightTimeout),
            (102, UnfinishedReason::QueuedAtShutdown),
        ]
    );

    let phases: Vec<ShutdownPhase> = events
        .lock()
        .expect("events")
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::Shutdown { phase, .. } => Some(*phase),
            _ => None,
        })
        .collect();
    assert_eq!(
        phases,
        vec![
            ShutdownPhase::Started,
            ShutdownPhase::TimedOut,
            ShutdownPhase::Completed,
        ]
    );
}

#[tokio::test]
async fn custom_sinks_can_be_attached_detached_and_panicking_sinks_are_isolated() {
    let actors = Registry::keyed(
        Bot::new(Arc::new(Gate::default())).plugin(Worker),
        NonCloneState::default,
        |ev: &Event| Some(ev.key),
    )
    .start()
    .expect("registry");

    let count = Arc::new(AtomicUsize::new(0));
    let panicking_id = actors.add_sink(|_: &RuntimeEvent| {
        panic!("broken observer sink");
    });
    let counter = Arc::clone(&count);
    let healthy_id = actors.add_sink(move |ev: &RuntimeEvent| {
        if matches!(
            ev,
            RuntimeEvent::TurnFinished {
                outcome: TurnOutcomeKind::Changed,
                ..
            }
        ) {
            counter.fetch_add(1, Ordering::SeqCst);
        }
    });

    assert_eq!(
        actors
            .try_dispatch(event(1, 1, Action::Add(1)))
            .expect("first")
            .await
            .expect("ok"),
        Outcome::Changed
    );
    assert_eq!(count.load(Ordering::SeqCst), 1);

    // Detach both sinks; subsequent events no longer increment the detached sink.
    assert!(actors.remove_sink(panicking_id));
    assert!(actors.remove_sink(healthy_id));
    assert!(!actors.remove_sink(healthy_id));

    assert_eq!(
        actors
            .try_dispatch(event(1, 2, Action::Add(1)))
            .expect("second")
            .await
            .expect("ok"),
        Outcome::Changed
    );
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert!(actors.shutdown(LIMIT).await);
}

#[test]
fn zero_restart_window_is_rejected_before_spawning() {
    let result = Registry::keyed(
        Bot::<NonCloneState, &'static str, Arc<Gate>, Event>::new(Arc::new(Gate::default()))
            .plugin(Worker),
        NonCloneState::default,
        |ev: &Event| Some(ev.key),
    )
    .restart_budget(2, Duration::ZERO)
    .start();
    assert!(matches!(
        result,
        Err(ConfigError::Timeout("restart_window"))
    ));
}

#[tokio::test(start_paused = true)]
async fn fast_shutdown_completes_immediately_and_clears_workers() {
    let gate = Arc::new(Gate::default());
    let unfinished = Arc::new(Mutex::new(Vec::<u32>::new()));
    let log = Arc::clone(&unfinished);
    let actors = Registry::keyed(
        Bot::new(Arc::clone(&gate)).plugin(Worker),
        NonCloneState::default,
        |ev: &Event| Some(ev.key),
    )
    .on_unfinished(move |item| {
        log.lock().expect("log lock").push(item.event.id);
    })
    .start()
    .expect("registry");

    let active = actors
        .try_dispatch(event(1, 501, Action::Wait(1)))
        .expect("admit active");
    gate.wait().await;

    assert!(!actors.shutdown(Duration::ZERO).await);
    assert!(matches!(active.await, Err(TurnError::ActorStopped)));
    assert_eq!(actors.in_flight(), 0);
    assert_eq!(actors.worker_tasks(), 0);
    assert_eq!(*unfinished.lock().expect("log lock"), vec![501]);
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct CloneState {
    total: u32,
    applied: Vec<u32>,
}

struct CloneWorker;

impl Plugin<CloneState, &'static str, (), Event> for CloneWorker {
    fn handle(
        &self,
        ctx: Context<'_, CloneState, (), Event>,
    ) -> impl Future<Output = Result<Change<CloneState>, &'static str>> {
        ready(match ctx.update.action {
            Action::Add(delta) => {
                let mut applied = ctx.session.applied.clone();
                applied.push(ctx.update.id);
                Ok(Change::Set(CloneState {
                    total: ctx.session.total + delta,
                    applied,
                }))
            }
            Action::Fail => Err("secret_token=never-log-me"),
            Action::Panic | Action::Wait(_) | Action::Hang => Ok(Change::Handled),
        })
    }
}

#[tokio::test]
async fn concurrent_turns_keep_telemetry_and_state_isolated() {
    let events = Arc::new(Mutex::new(Vec::<RuntimeEvent>::new()));
    let actors = Registry::keyed(
        Bot::new(()).plugin(CloneWorker),
        CloneState::default,
        |ev: &Event| Some(ev.key),
    )
    .start()
    .expect("registry");
    let sink_log = Arc::clone(&events);
    let _sink = actors.add_sink(move |ev: &RuntimeEvent| {
        sink_log.lock().expect("events").push(ev.clone());
    });

    let t1 = actors
        .try_dispatch(event(1, 1, Action::Add(3)))
        .expect("key 1");
    let t2 = actors
        .try_dispatch(event(2, 2, Action::Fail))
        .expect("key 2");
    let (r1, r2) = tokio::join!(t1, t2);
    assert_eq!(r1.expect("key 1 ok"), Outcome::Changed);
    assert!(matches!(r2, Err(TurnError::Handler(_))));

    let s1 = actors
        .session(&1)
        .await
        .expect("read key 1")
        .expect("session 1");
    let s2 = actors
        .session(&2)
        .await
        .expect("read key 2")
        .expect("session 2");
    assert_eq!((s1.total, s1.applied), (3, vec![1]));
    assert_eq!((s2.total, s2.applied), (0, vec![]));

    let recorded = events.lock().expect("events").clone();
    let changed_count = recorded
        .iter()
        .filter(|ev| {
            matches!(
                ev,
                RuntimeEvent::TurnFinished {
                    outcome: TurnOutcomeKind::Changed,
                    ..
                }
            )
        })
        .count();
    let failed_count = recorded
        .iter()
        .filter(|ev| {
            matches!(
                ev,
                RuntimeEvent::TurnFinished {
                    outcome: TurnOutcomeKind::HandlerError,
                    ..
                }
            )
        })
        .count();
    assert_eq!(changed_count, 1);
    assert_eq!(failed_count, 1);
    let dumped = format!("{recorded:?}");
    assert!(!dumped.contains("bearer-super-secret-payload"));
    assert!(!dumped.contains("never-log-me"));
    assert!(actors.shutdown(LIMIT).await);
}

#[cfg(feature = "telegram")]
#[tokio::test(start_paused = true)]
async fn shutdown_hook_wakes_request_queue_waiters() {
    use relega_tokio::queue::{QueueConfig, QueueReject, RequestQueue};

    let queue = RequestQueue::new(
        QueueConfig::telegram()
            .overall_rate(Some(1))
            .max_concurrent(Some(1)),
    );
    let held_permit = queue.acquire(None, Some(42)).await.expect("initial permit");
    let waiter_queue = queue.clone();
    let waiter = tokio::spawn(async move { waiter_queue.acquire(None, Some(42)).await });
    yield_now().await;

    let shutdown_queue = queue.clone();
    let actors = Registry::keyed(
        Bot::new(Arc::new(Gate::default())).plugin(Worker),
        NonCloneState::default,
        |ev: &Event| Some(ev.key),
    )
    .on_shutdown(move || async move {
        shutdown_queue.shutdown();
    })
    .start()
    .expect("registry");

    assert!(actors.shutdown(LIMIT).await);
    let waiter_result = timeout(LIMIT, waiter)
        .await
        .expect("waiter woke promptly")
        .expect("join waiter");
    assert!(matches!(waiter_result, Err(QueueReject::Closed)));
    drop(held_permit);
}
