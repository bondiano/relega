//! Verification tests for `S4` baseline scheduler (`AC-S4.1`–`AC-S4.4`) and
//! `MSG5` durable schedules (`AC-MSG5.1`, `AC-MSG5.2`) including real OS
//! child-process crash/restart tests, controlled virtual clocks, and per-address
//! backpressure isolation.

use std::collections::BTreeSet;
use std::env;
use std::future::{Future, ready};
use std::path::Path;
use std::pin::Pin;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_core::messaging::DeliveryPolicy;
use relega_sqlite::{CrashPoint, SqliteDurableHost};
use relega_storage::{
    AdmitOutcome, AdmitRequest, Clock as _, LatePolicy, ManualClock, MemoryDurableHost,
    MissedRunPolicy, Recurrence, SCHEDULE_INBOX_CODEC, ScheduleOp, ScheduleSpec,
    ScheduledCommandEnvelope, TurnCommit, TurnCommitKind,
};
use relega_tokio::{
    BackgroundContextFactory, ContextRetryPolicy, JobError, JobOutcomeKind, JobRunner,
    OwnerDispatchFn, Registry, RuntimeEvent, ScheduleBackend, ScheduledJob, Scheduler,
    ShutdownPhase,
};
use rusqlite::Connection;
use tempfile::tempdir;
use tokio::join;
use tokio::sync::Barrier;
use tokio::task::spawn_blocking;
use tokio::time::{Instant, advance, sleep};

struct SqliteScheduleBackend {
    host: SqliteDurableHost<ManualClock>,
    clock: ManualClock,
}

impl ScheduleBackend for SqliteScheduleBackend {
    fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    fn upsert_job(
        &self,
        job_id: &str,
        target_key: &str,
        handler_name: &str,
        payload: &[u8],
        due_at_ms: u64,
        interval_ms: Option<u64>,
    ) -> impl Future<Output = Result<u64, String>> + Send {
        let spec = match interval_ms {
            Some(ms) => ScheduleSpec::recurring(
                job_id,
                target_key,
                handler_name,
                payload.to_vec(),
                due_at_ms,
                ms,
            ),
            None => ScheduleSpec::one_shot(
                job_id,
                target_key,
                handler_name,
                payload.to_vec(),
                due_at_ms,
            ),
        };
        ready(
            self.host
                .upsert_schedule(&spec)
                .map(|rec| rec.generation)
                .map_err(|e| e.to_string()),
        )
    }

    fn cancel_job(&self, job_id: &str) -> impl Future<Output = Result<bool, String>> + Send {
        ready(self.host.cancel_schedule(job_id).map_err(|e| e.to_string()))
    }

    fn list_pending(&self) -> impl Future<Output = Result<Vec<ScheduledJob>, String>> + Send {
        ready(
            self.host
                .list_pending_schedules()
                .map_err(|e| e.to_string())
                .map(|list| {
                    list.into_iter()
                        .map(|r| ScheduledJob {
                            job_id: r.schedule_id,
                            generation: r.generation,
                            target_key: r.target_address,
                            handler_name: r.handler_name,
                            payload: r.payload,
                            next_run_ms: r.next_run_ms,
                            interval_ms: match r.recurrence {
                                Recurrence::OneShot => None,
                                Recurrence::Every { interval_ms } => Some(interval_ms),
                            },
                        })
                        .collect()
                }),
        )
    }

    fn claim_due(
        &self,
        job_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
        known_handlers: &BTreeSet<String>,
    ) -> impl Future<Output = Result<Vec<ScheduledJob>, String>> + Send {
        let host = self.host.clone();
        let job_id = job_id.to_owned();
        let known = known_handlers.clone();
        async move {
            if let Some(rec) = host.schedule(&job_id).map_err(|e| e.to_string())?
                && !known.contains(&rec.handler_name)
            {
                return Ok(Vec::new());
            }
            let claimed = host
                .claim_due_s4(&job_id, expected_generation, expected_next_run_ms)
                .map_err(|e| e.to_string())?;
            Ok(claimed
                .into_iter()
                .map(|occ| ScheduledJob {
                    job_id: occ.schedule_id,
                    generation: occ.generation,
                    target_key: occ.target_address,
                    handler_name: occ.handler_name,
                    payload: occ.payload,
                    next_run_ms: occ.scheduled_for_ms,
                    interval_ms: None,
                })
                .collect())
        }
    }
}

struct FlakyFactory {
    fail_first: u32,
    attempts: Arc<AtomicU32>,
}

impl BackgroundContextFactory<String, i64> for FlakyFactory {
    fn create(
        &self,
        _job_id: &str,
        _target_key: &str,
    ) -> Pin<Box<dyn Future<Output = Result<(String, i64), String>> + Send + '_>> {
        let count = self.attempts.fetch_add(1, Ordering::SeqCst) + 1;
        let fail_first = self.fail_first;
        Box::pin(async move {
            if count <= fail_first {
                Err(format!("transient failure #{count}"))
            } else {
                Ok((String::from("services-ok"), 77_i64))
            }
        })
    }
}

fn noop_dispatch() -> OwnerDispatchFn {
    Arc::new(|_k, _p| Box::pin(ready(Ok(()))))
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies full S4.1-S4.3 lifecycle with Scheduler, child process restart, CAS exclusivity, and crash skip"
)]
#[tokio::test(start_paused = true)]
async fn ac_s4_1_to_s4_3_scheduler_virtual_clock_restart_cas_and_crash_window() {
    if let Ok(mode) = env::var("RELEGA_S4_CHILD") {
        let db = env::var("RELEGA_S4_DB").expect("db path");
        run_s4_child(&mode, Path::new(&db));
        return;
    }

    let dir = tempdir().expect("tempdir");
    let db = dir.path().join("s4_jobs.sqlite");
    let clock = ManualClock::new(1_000);
    let ran_payloads = Arc::new(Mutex::new(Vec::<String>::new()));

    // 1. Scheduler `run_after`, replace by ID, `run_every`, `list_pending`, cancel BEFORE & DURING execution.
    {
        let host = SqliteDurableHost::open_with_clock(&db, clock.clone()).expect("open");
        let runner = JobRunner::new(
            FlakyFactory {
                fail_first: 0,
                attempts: Arc::new(AtomicU32::new(0)),
            },
            ContextRetryPolicy::default(),
            noop_dispatch(),
        );
        let scheduler = Scheduler::new(
            runner,
            SqliteScheduleBackend {
                host: host.clone(),
                clock: clock.clone(),
            },
        );

        let ran = Arc::clone(&ran_payloads);
        scheduler.register_handler("remind", move |ctx| {
            let ran = Arc::clone(&ran);
            async move {
                ran.lock()
                    .expect("ran")
                    .push(String::from_utf8_lossy(ctx.payload()).into_owned());
                Ok(())
            }
        });

        let started_gate = Arc::new(Barrier::new(2));
        let dropped_in_flight = Arc::new(AtomicBool::new(false));
        let gate_in = Arc::clone(&started_gate);
        let dropped_in = Arc::clone(&dropped_in_flight);
        scheduler.register_handler("cancellable", move |_ctx| {
            let gate = Arc::clone(&gate_in);
            let dropped = Arc::clone(&dropped_in);
            async move {
                struct DropMark(Arc<AtomicBool>);
                impl Drop for DropMark {
                    fn drop(&mut self) {
                        self.0.store(true, Ordering::SeqCst);
                    }
                }
                let _guard = DropMark(dropped);
                let _ = gate.wait().await;
                sleep(Duration::from_secs(60)).await;
                Ok(())
            }
        });

        // `/remind 2 water` then replace by ID -> generation bumps 1 -> 2.
        let gen1 = scheduler
            .run_after(
                "remind-1",
                "chat:7",
                "remind",
                b"water-v1",
                Duration::from_secs(2),
            )
            .await
            .expect("run_after v1");
        assert_eq!(gen1, 1);
        let gen2 = scheduler
            .run_after(
                "remind-1",
                "chat:7",
                "remind",
                b"water",
                Duration::from_secs(2),
            )
            .await
            .expect("replace remind");
        assert_eq!(gen2, 2);

        // Old generation 1 timer MUST never fire replaced job!
        clock.set(3_000);
        assert!(
            host.claim_due_s4("remind-1", 1, 3_000)
                .expect("stale gen")
                .is_empty()
        );
        clock.set(1_000);

        // Recurring digest every 1s + job to cancel before firing + unknown-handler job.
        scheduler
            .run_every(
                "digest-1",
                "chat:7",
                "digest",
                b"daily",
                Duration::from_secs(1),
            )
            .await
            .expect("run_every");
        scheduler
            .run_after(
                "cancel-before",
                "chat:7",
                "remind",
                b"never",
                Duration::from_millis(500),
            )
            .await
            .expect("cancel-before");
        assert!(
            scheduler
                .cancel("cancel-before")
                .await
                .expect("cancel pending")
        );
        host.upsert_schedule(&ScheduleSpec::one_shot(
            "future-s4",
            "chat:7",
            "future_v2_handler",
            b"preserved-s4-payload".to_vec(),
            1_500,
        ))
        .expect("unknown s4 job");

        let pending = scheduler.list_pending().await.expect("list pending");
        assert_eq!(pending.len(), 3);
        assert_eq!(pending[0].job_id, "future-s4");
        assert_eq!(pending[1].job_id, "digest-1");
        assert_eq!(pending[2].job_id, "remind-1");

        // Cancel DURING execution (`AC-S4.1`): start `inflight-job`, block at barrier, call `scheduler.cancel`.
        scheduler
            .run_after(
                "inflight-job",
                "chat:7",
                "cancellable",
                b"x",
                Duration::from_millis(10),
            )
            .await
            .expect("inflight");
        clock.set(1_020);
        let handles = scheduler.tick_once().await.expect("tick inflight");
        assert_eq!(handles.len(), 1);
        let _ = started_gate.wait().await;
        assert!(
            scheduler
                .cancel("inflight-job")
                .await
                .expect("cancel running"),
            "cancel_running must cancel in-flight job"
        );
        let out = handles
            .into_iter()
            .next()
            .expect("handle")
            .await
            .expect("join");
        assert_eq!(out.result, Err(JobError::Cancelled));
        assert!(
            dropped_in_flight.load(Ordering::SeqCst),
            "inner handler task must be aborted and dropped on cancel_running"
        );

        let report = scheduler.shutdown(Duration::from_secs(1)).await;
        assert!(!report.timed_out);
    }

    // 2. `/remind 2 water` survives closing SQLite and executing in a REAL fresh OS child process (`AC-S4.2`)!
    //    Child also exercises `claim_all_due_s4` preserving `future-s4`'s unknown handler payload!
    let exe = env::current_exe().expect("test exe");
    let st_resume = Command::new(&exe)
        .arg("--exact")
        .arg("ac_s4_1_to_s4_3_scheduler_virtual_clock_restart_cas_and_crash_window")
        .env("RELEGA_S4_CHILD", "resume_remind")
        .env("RELEGA_S4_DB", &db)
        .status()
        .expect("spawn s4 resume child");
    assert!(
        st_resume.success(),
        "child process must resume and run /remind"
    );

    // Verify in parent DB that child ran `remind-1`, skipped `future-s4` while preserving its payload!
    let host_check =
        SqliteDurableHost::open_with_clock(&db, ManualClock::new(3_500)).expect("open");
    assert!(
        !host_check
            .schedule("remind-1")
            .expect("r")
            .expect("row")
            .active
    );
    let preserved = host_check
        .schedule("future-s4")
        .expect("r")
        .expect("future-s4 row");
    assert!(preserved.active);
    assert!(preserved.unknown_handler_preserved);
    assert_eq!(preserved.payload, b"preserved-s4-payload");

    // 3. Two competing schedulers race via CAS on recurring interval `digest-1`: STRICTLY ONE wins (`AC-S4.3`)!
    clock.set(12_500);
    let sched_a = SqliteDurableHost::open_with_clock(&db, clock.clone()).expect("open a");
    let sched_b = SqliteDurableHost::open_with_clock(&db, clock.clone()).expect("open b");
    let due_digest = sched_a
        .schedule("digest-1")
        .expect("read")
        .expect("digest row");
    let (res_a, res_b) = join!(
        spawn_blocking({
            let s = sched_a.clone();
            let g = due_digest.generation;
            let nr = due_digest.next_run_ms;
            move || s.claim_due_s4("digest-1", g, nr).expect("claim a")
        }),
        spawn_blocking({
            let s = sched_b.clone();
            let g = due_digest.generation;
            let nr = due_digest.next_run_ms;
            move || s.claim_due_s4("digest-1", g, nr).expect("claim b")
        })
    );
    let win_a = res_a.expect("join a");
    let win_b = res_b.expect("join b");
    assert_eq!(
        usize::from(!win_a.is_empty()) + usize::from(!win_b.is_empty()),
        1,
        "CAS must pick strictly one winner: a={win_a:?}, b={win_b:?}"
    );
    let after_digest = sched_a
        .schedule("digest-1")
        .expect("read")
        .expect("digest row");
    assert!(after_digest.active);
    assert_eq!(
        after_digest.next_run_ms, 13_000,
        "recurring resume skipped 10 missed intervals without burst"
    );

    // 4. Verify `claim_due_s4` does NOT drop occurrences 1.. under `CatchUpBounded { max_per_tick: 2 }`.
    sched_a
        .upsert_schedule(
            &ScheduleSpec::recurring("catch-s4", "chat:9", "digest", b"x".to_vec(), 10_000, 1_000)
                .with_missed_policy(MissedRunPolicy::CatchUpBounded {
                    max_per_tick: 2,
                    max_total: 3,
                }),
        )
        .expect("upsert catch-s4");
    let caught = sched_a
        .claim_due_s4("catch-s4", 1, 10_000)
        .expect("claim catch-s4");
    assert_eq!(
        caught.len(),
        2,
        "claim_due_s4 must return all bounded catch-up occurrences without dropping 1.."
    );

    // 5. Real OS child-process crash BETWEEN S4 claim and execution (`AC-S4.3`):
    //    Telega S4 profile writes `next_run_ms` BEFORE execution, so a crash here skips the
    //    claimed interval (`13_000`) and the next interval (`14_000`) runs cleanly on recovery.
    let st_crash = Command::new(&exe)
        .arg("--exact")
        .arg("ac_s4_1_to_s4_3_scheduler_virtual_clock_restart_cas_and_crash_window")
        .env("RELEGA_S4_CHILD", "crash_after_s4_claim")
        .env("RELEGA_S4_DB", &db)
        .status()
        .expect("spawn s4 crash child");
    assert!(!st_crash.success(), "child must abort after S4 claim");
    let after_crash = sched_a
        .schedule("digest-1")
        .expect("read")
        .expect("digest row");
    assert!(after_crash.active);
    assert_eq!(
        after_crash.next_run_ms, 14_000,
        "S4 Telega profile advanced next_run_ms before crash (single skipped run documented)"
    );

    // 6. Fail-closed on corrupt `missed_policy` in SQLite (never silently defaults to `Skip`).
    {
        let raw = Connection::open(&db).expect("raw sqlite");
        raw.execute(
            "UPDATE durable_timers SET missed_policy = 'corrupt_garbage' WHERE schedule_id = 'digest-1'",
            [],
        )
        .expect("corrupt row");
    }
    assert!(
        sched_a.schedule("digest-1").is_err(),
        "corrupt missed_policy must fail closed instead of defaulting to Skip"
    );
}

fn run_s4_child(mode: &str, db: &Path) {
    match mode {
        "resume_remind" => {
            let clock = ManualClock::new(3_500);
            let host = SqliteDurableHost::open_with_clock(db, clock).expect("open child db");
            // Claim only known `remind` handler -> `remind-1` fires immediately (overdue at 3_500 > 3_000),
            // while `future-s4` (unknown handler) stays intact and marked `unknown_handler_preserved`.
            let known = BTreeSet::from([String::from("remind")]);
            let claimed = host.claim_all_due_s4(&known).expect("claim all due");
            assert_eq!(claimed.len(), 1);
            assert_eq!(claimed[0].schedule_id, "remind-1");
            assert_eq!(claimed[0].payload, b"water");
        }
        "crash_after_s4_claim" => {
            let clock = ManualClock::new(13_000);
            let host = SqliteDurableHost::open_with_clock(db, clock).expect("open child db");
            host.arm_crash_point(Some(CrashPoint::AfterS4ClaimBeforeExecute));
            let _ = host.claim_due_s4("digest-1", 1, 13_000);
        }
        other => panic!("unexpected RELEGA_S4_CHILD mode: {other}"),
    }
}

struct SessionMutationPlugin {
    seen: Arc<Mutex<Vec<String>>>,
}

impl Plugin<Vec<String>, (), (), (String, String)> for SessionMutationPlugin {
    fn handle(
        &self,
        ctx: Context<'_, Vec<String>, (), (String, String)>,
    ) -> impl Future<Output = Result<Change<Vec<String>>, ()>> {
        let mut next = ctx.session.clone();
        next.push(ctx.update.1.clone());
        self.seen.lock().expect("seen").push(ctx.update.1.clone());
        ready(Ok(Change::Set(next)))
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies 60s Telega retry spacing, exhaustion, cancellation during retry sleep, panic, quiescent shutdown, and R3 telemetry"
)]
#[tokio::test(start_paused = true)]
async fn ac_s4_4_context_retries_exhaustion_quiescent_shutdown_and_telemetry() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let actors = Registry::keyed(
        Bot::new(()).plugin(SessionMutationPlugin {
            seen: Arc::clone(&seen),
        }),
        Vec::new,
        |(key, _): &(String, String)| Some(key.clone()),
    )
    .start()
    .expect("start keyed actors");

    let actors_dispatch = actors.clone();
    let dispatch: OwnerDispatchFn = Arc::new(move |key, payload| {
        let actors = actors_dispatch.clone();
        let text = String::from_utf8_lossy(&payload).into_owned();
        Box::pin(async move {
            let ticket = actors
                .try_dispatch((key, text))
                .map_err(|e| JobError::HandlerFailed(e.to_string()))?;
            let _ = ticket
                .await
                .map_err(|e| JobError::HandlerFailed(format!("{e:?}")))?;
            Ok(())
        })
    });

    // 1. Real Telega default retry budget (5 attempts spaced 60s apart) under virtual clock!
    let telega_default = ContextRetryPolicy::default();
    assert_eq!(telega_default.max_attempts, 5);
    assert_eq!(telega_default.delay, Duration::from_secs(60));
    let events = Arc::new(Mutex::new(Vec::<RuntimeEvent>::new()));
    let events_sink = Arc::clone(&events);
    let runner = JobRunner::new(
        FlakyFactory {
            fail_first: 4,
            attempts: Arc::new(AtomicU32::new(0)),
        },
        telega_default,
        Arc::clone(&dispatch),
    );
    let _ = runner.add_telemetry_sink(move |ev: &RuntimeEvent| {
        events_sink.lock().expect("events").push(ev.clone());
    });
    runner.register("remind", |ctx| async move {
        assert_eq!(
            ctx.wait_for_next_message(),
            Err(JobError::InteractiveWaitDisallowed)
        );
        assert_eq!(ctx.services(), "services-ok");
        assert_eq!(*ctx.reply_target(), 77);
        ctx.mutate_session_via_owner(ctx.payload().to_vec()).await
    });

    let t0 = Instant::now();
    let handle = runner
        .spawn_job("job-remind-1", "remind", "chat:77", b"drink water".to_vec())
        .expect("spawn remind");
    let outcome = handle.await.expect("join remind");
    assert_eq!(outcome.context_attempts, 5);
    assert_eq!(outcome.result, Ok(()));
    assert_eq!(
        t0.elapsed(),
        Duration::from_secs(240),
        "4 retries * 60s spacing = 240s on virtual clock"
    );
    assert_eq!(*seen.lock().expect("seen"), vec!["drink water"]);
    assert_eq!(
        actors
            .session(&String::from("chat:77"))
            .await
            .expect("session"),
        Some(vec![String::from("drink water")])
    );

    // 2. Retry exhaustion: 5 failures return ContextCreationFailed { attempts: 5 } at 240s.
    let exhaust_runner = JobRunner::new(
        FlakyFactory {
            fail_first: 10,
            attempts: Arc::new(AtomicU32::new(0)),
        },
        telega_default,
        Arc::clone(&dispatch),
    );
    exhaust_runner.register("remind", |_ctx| async move { Ok(()) });
    let t1 = Instant::now();
    let exhaust_out = exhaust_runner
        .spawn_job("job-exhaust", "remind", "chat:77", vec![])
        .expect("spawn exhaust")
        .await
        .expect("join exhaust");
    assert_eq!(exhaust_out.context_attempts, 5);
    assert!(matches!(
        exhaust_out.result,
        Err(JobError::ContextCreationFailed { attempts: 5, .. })
    ));
    assert_eq!(t1.elapsed(), Duration::from_secs(240));

    // 3. `cancel_running` wakes a 60s retry sleep immediately without waiting 60s!
    let cancel_sleep_runner = JobRunner::new(
        FlakyFactory {
            fail_first: 10,
            attempts: Arc::new(AtomicU32::new(0)),
        },
        telega_default,
        Arc::clone(&dispatch),
    );
    cancel_sleep_runner.register("remind", |_ctx| async move { Ok(()) });
    let t2 = Instant::now();
    let h_sleep = cancel_sleep_runner
        .spawn_job("job-sleeping-retry", "remind", "chat:77", vec![])
        .expect("spawn sleeping retry");
    advance(Duration::from_secs(1)).await;
    assert!(cancel_sleep_runner.cancel_running("job-sleeping-retry"));
    let sleep_out = h_sleep.await.expect("join sleeping retry");
    assert_eq!(sleep_out.result, Err(JobError::Cancelled));
    assert!(t2.elapsed() < Duration::from_secs(5));

    // 4. Panic containment + quiescent shutdown (inner handler dropped BEFORE shutdown returns)
    //    + concurrent shutdown callers sharing the exact same report!
    let panic_runner = Arc::new(JobRunner::new(
        FlakyFactory {
            fail_first: 0,
            attempts: Arc::new(AtomicU32::new(0)),
        },
        ContextRetryPolicy::default(),
        Arc::clone(&dispatch),
    ));
    panic_runner.register("boom", |_ctx| async move {
        panic!("simulated background panic");
    });
    let panic_out = panic_runner
        .spawn_job("job-boom", "boom", "chat:77", vec![])
        .expect("spawn boom")
        .await
        .expect("join boom");
    assert_eq!(panic_out.result, Err(JobError::Panicked));

    let gate = Arc::new(Barrier::new(2));
    let inner_stopped = Arc::new(AtomicBool::new(false));
    let gate_in = Arc::clone(&gate);
    let stopped_in = Arc::clone(&inner_stopped);
    panic_runner.register("slow", move |_ctx| {
        let gate = Arc::clone(&gate_in);
        let stopped = Arc::clone(&stopped_in);
        async move {
            struct QuiescenceGuard(Arc<AtomicBool>);
            impl Drop for QuiescenceGuard {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
            let _guard = QuiescenceGuard(stopped);
            let _ = gate.wait().await;
            sleep(Duration::from_secs(30)).await;
            Ok(())
        }
    });
    let _slow = panic_runner
        .spawn_job("job-slow", "slow", "chat:77", vec![])
        .expect("spawn slow");
    let _ = gate.wait().await;

    let (report_a, report_b) = join!(
        panic_runner.shutdown(Duration::from_millis(50)),
        panic_runner.shutdown(Duration::from_millis(50)),
    );
    assert!(
        inner_stopped.load(Ordering::SeqCst),
        "shutdown must abort AND await inner handler task to full quiescence"
    );
    assert!(report_a.timed_out);
    assert_eq!(report_a.unfinished_job_ids, vec!["job-slow"]);
    assert_eq!(
        report_a, report_b,
        "concurrent shutdown callers must observe the identical report"
    );

    let _ = runner.shutdown(Duration::from_secs(1)).await;
    {
        let recorded = events.lock().expect("events");
        assert!(
            recorded
                .iter()
                .any(|e| matches!(e, RuntimeEvent::JobStarted { .. }))
        );
        assert!(recorded.iter().any(|e| matches!(
            e,
            RuntimeEvent::JobFinished {
                outcome: JobOutcomeKind::Succeeded,
                context_attempts: 5,
                ..
            }
        )));
        assert!(recorded.iter().any(|e| matches!(
            e,
            RuntimeEvent::Shutdown {
                phase: ShutdownPhase::Completed,
                ..
            }
        )));
    }

    let _ = actors.shutdown(Duration::from_secs(1)).await;
}

#[expect(
    clippy::too_many_lines,
    reason = "end-to-end race, dual child-process crash test, envelope handler_name preservation, and InboxFull isolation"
)]
#[test]
fn ac_msg5_1_timer_race_atomic_admit_advance_and_real_crash_both_sides() {
    if let Ok(mode) = env::var("RELEGA_MSG5_CRASH_CHILD") {
        let db = env::var("RELEGA_MSG5_CRASH_DB").expect("db");
        run_msg5_crash_child(&mode, Path::new(&db));
        return;
    }

    let dir = tempdir().expect("tempdir");
    let db = dir.path().join("msg5_atomic.sqlite");
    let clock = ManualClock::new(10_000);
    let host = SqliteDurableHost::open_with_clock(&db, clock.clone()).expect("open");
    host.claim_owner("room:1", "worker-1", 1).expect("claim");

    // 1. Virtual-clock race: cancel vs replace vs fire.
    let s1 = host
        .upsert_schedule(&ScheduleSpec::one_shot(
            "race-job",
            "room:1",
            "expire",
            b"v1".to_vec(),
            15_000,
        ))
        .expect("upsert v1");
    assert_eq!(s1.generation, 1);

    let s2 = host
        .upsert_schedule(&ScheduleSpec::one_shot(
            "race-job",
            "room:1",
            "expire",
            b"v2".to_vec(),
            15_000,
        ))
        .expect("replace v2");
    assert_eq!(s2.generation, 2);

    clock.set(15_000);
    assert!(
        host.admit_schedule_msg5("race-job", 1, None)
            .expect("stale gen")
            .is_empty()
    );
    assert!(host.pending_for("room:1").expect("inbox").is_empty());

    assert!(host.cancel_schedule("race-job").expect("cancel gen 2"));
    assert!(
        host.admit_schedule_msg5("race-job", 2, None)
            .expect("cancelled gen 2")
            .is_empty()
    );
    assert!(host.pending_for("room:1").expect("inbox").is_empty());

    // 2. Real OS child-process crash BEFORE commit of atomic admit+advance.
    host.upsert_schedule(&ScheduleSpec::recurring(
        "crash-job",
        "room:1",
        "tick",
        b"tick-payload".to_vec(),
        20_000,
        5_000,
    ))
    .expect("seed crash-job");

    let exe = env::current_exe().expect("test exe");
    let st_before = Command::new(&exe)
        .arg("--exact")
        .arg("ac_msg5_1_timer_race_atomic_admit_advance_and_real_crash_both_sides")
        .env("RELEGA_MSG5_CRASH_CHILD", "before_sched_admit")
        .env("RELEGA_MSG5_CRASH_DB", &db)
        .status()
        .expect("spawn before child");
    assert!(!st_before.success(), "child must abort before commit");

    let rec_before = host
        .schedule("crash-job")
        .expect("read")
        .expect("crash-job row");
    assert_eq!(rec_before.next_run_ms, 20_000, "schedule did NOT advance");
    assert_eq!(rec_before.occurrence_seq, 0);
    assert!(host.pending_for("room:1").expect("inbox").is_empty());

    // 3. Real OS child-process crash AFTER commit of atomic admit+advance.
    let st_after = Command::new(&exe)
        .arg("--exact")
        .arg("ac_msg5_1_timer_race_atomic_admit_advance_and_real_crash_both_sides")
        .env("RELEGA_MSG5_CRASH_CHILD", "after_sched_admit")
        .env("RELEGA_MSG5_CRASH_DB", &db)
        .status()
        .expect("spawn after child");
    assert!(!st_after.success(), "child must abort after commit");

    let rec_after = host
        .schedule("crash-job")
        .expect("read")
        .expect("crash-job row");
    assert_eq!(rec_after.next_run_ms, 25_000);
    assert_eq!(rec_after.occurrence_seq, 1);

    let pending = host.pending_for("room:1").expect("inbox after crash");
    assert_eq!(pending.len(), 1);
    let occ_id = pending[0].receipt_key.clone();
    assert_eq!(occ_id, "sched:crash-job:gen:1:occ:1");
    assert_eq!(pending[0].codec, SCHEDULE_INBOX_CODEC);
    let env_decoded =
        ScheduledCommandEnvelope::decode_bytes(&pending[0].payload).expect("decode schedule env");
    assert_eq!(env_decoded.handler_name, "tick");
    assert_eq!(env_decoded.payload, b"tick-payload");

    // 4. Re-admitting same stable occurrence ID deduplicates within receipt window.
    let dup = host
        .admit(&AdmitRequest {
            address: String::from("room:1"),
            receipt_key: occ_id.clone(),
            codec: String::from(SCHEDULE_INBOX_CODEC),
            payload: pending[0].payload.clone(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .expect("dedup occurrence");
    assert!(matches!(dup, AdmitOutcome::Duplicate { seq: 1, .. }));

    // Complete turn atomically with inline ScheduleOp::Cancel in Tx2.
    host.complete_turn_with_schedules(
        TurnCommit {
            address: String::from("room:1"),
            expected_seq: 1,
            expected_revision: 0,
            owner_id: String::from("worker-1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"ran-once".to_vec(),
                cached_reply: Some(b"ok".to_vec()),
                operation_key: None,
                facts: vec![],
                effects: vec![],
            },
            receipt_ttl: Some(Duration::from_secs(60)),
        },
        &[ScheduleOp::Cancel {
            schedule_id: String::from("crash-job"),
        }],
    )
    .expect("complete turn with schedule cancel");
    assert!(!host.schedule("crash-job").expect("r").expect("row").active);

    // 5. Cross-address `InboxFull` isolation in BOTH SqliteDurableHost and MemoryDurableHost:
    //    one full address must NOT starve or corrupt schedules for unrelated healthy addresses!
    clock.set(30_000);
    host.admit(&AdmitRequest {
        address: String::from("full-addr"),
        receipt_key: String::from("blocker:1"),
        codec: String::from("raw"),
        payload: vec![1],
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 1,
    })
    .expect("fill full-addr");
    host.upsert_schedule(
        &ScheduleSpec::one_shot("sched-full", "full-addr", "h", vec![2], 30_000)
            .with_inbox_capacity(1),
    )
    .expect("upsert sched-full");
    host.upsert_schedule(
        &ScheduleSpec::one_shot("sched-healthy", "healthy-addr", "h", vec![3], 30_000)
            .with_inbox_capacity(4),
    )
    .expect("upsert sched-healthy");

    let sql_report = host.admit_due_msg5(None).expect("per-schedule admit");
    assert_eq!(sql_report.deferred_full, vec!["sched-full"]);
    assert_eq!(sql_report.admitted.len(), 1);
    assert_eq!(sql_report.admitted[0].schedule_id, "sched-healthy");
    assert!(host.schedule("sched-full").expect("r").expect("row").active);
    assert_eq!(host.pending_for("healthy-addr").expect("p").len(), 1);

    let mem_clock = ManualClock::new(30_000);
    let mem = MemoryDurableHost::new(mem_clock);
    mem.upsert_schedule(
        &ScheduleSpec::recurring("mem-full", "full-addr", "h", vec![1], 28_000, 1_000)
            .with_missed_policy(MissedRunPolicy::CatchUpBounded {
                max_per_tick: 2,
                max_total: 2,
            })
            .with_inbox_capacity(1),
    );
    mem.upsert_schedule(
        &ScheduleSpec::one_shot("mem-ok", "healthy-addr", "h", vec![2], 30_000)
            .with_inbox_capacity(4),
    );
    let mem_report = mem.admit_due_msg5(None).expect("mem admit");
    assert_eq!(mem_report.deferred_full, vec!["mem-full"]);
    assert_eq!(mem_report.admitted.len(), 1);
    assert_eq!(mem_report.admitted[0].schedule_id, "mem-ok");
    // Atomic rollback on `mem-full`: zero partial entries leaked into `full-addr`'s inbox!
    assert!(mem.peek_head("full-addr").is_none());
    assert_eq!(mem.schedule("mem-full").expect("row").occurrence_seq, 0);
}

fn run_msg5_crash_child(mode: &str, db: &Path) {
    let clock = ManualClock::new(20_000);
    let host = SqliteDurableHost::open_with_clock(db, clock).expect("open child db");
    let cp = match mode {
        "before_sched_admit" => CrashPoint::BeforeScheduleAdmitCommit,
        "after_sched_admit" => CrashPoint::AfterScheduleAdmitCommit,
        other => panic!("unexpected mode: {other}"),
    };
    host.arm_crash_point(Some(cp));
    let _ = host.admit_due_msg5(None);
}

#[expect(
    clippy::too_many_lines,
    reason = "seeds and verifies all five late/missed-run policies plus unknown-handler preservation"
)]
#[test]
fn ac_msg5_2_late_missed_ten_intervals_without_burst_and_unknown_handler_preservation() {
    let dir = tempdir().expect("tempdir");
    let db = dir.path().join("msg5_policies.sqlite");
    let clock = ManualClock::new(1_000);

    {
        let host = SqliteDurableHost::open_with_clock(&db, clock.clone()).expect("open");
        host.upsert_schedule(
            &ScheduleSpec::recurring("p-skip", "a:1", "known", b"s".to_vec(), 2_000, 1_000)
                .with_missed_policy(MissedRunPolicy::Skip),
        )
        .expect("skip");
        host.upsert_schedule(
            &ScheduleSpec::recurring("p-coal", "a:2", "known", b"c".to_vec(), 2_000, 1_000)
                .with_missed_policy(MissedRunPolicy::CoalesceOne),
        )
        .expect("coalesce");
        host.upsert_schedule(
            &ScheduleSpec::recurring("p-catch", "a:3", "known", b"b".to_vec(), 2_000, 1_000)
                .with_missed_policy(MissedRunPolicy::CatchUpBounded {
                    max_per_tick: 2,
                    max_total: 3,
                }),
        )
        .expect("catchup");
        host.upsert_schedule(
            &ScheduleSpec::recurring("p-shift", "a:4", "known", b"f".to_vec(), 2_000, 1_000)
                .with_missed_policy(MissedRunPolicy::ShiftFromCompletion),
        )
        .expect("shift");
        host.upsert_schedule(
            &ScheduleSpec::one_shot("p-expire", "a:5", "known", b"e".to_vec(), 2_000)
                .with_late_policy(LatePolicy::ExpireAfter {
                    max_lateness_ms: 500,
                }),
        )
        .expect("expire");
        host.upsert_schedule(&ScheduleSpec::one_shot(
            "p-future",
            "a:6",
            "v2_future_handler",
            b"opaque-v2-data".to_vec(),
            2_000,
        ))
        .expect("future");
    }

    clock.set(12_500);
    let host = SqliteDurableHost::open_with_clock(&db, clock.clone()).expect("reboot open");
    let deploy_v1 = BTreeSet::from([String::from("known")]);
    let tick1 = host.admit_due_msg5(Some(&deploy_v1)).expect("tick 1");
    assert!(tick1.deferred_full.is_empty());

    let count_for = |id: &str| {
        tick1
            .admitted
            .iter()
            .filter(|o| o.schedule_id == id)
            .count()
    };
    assert_eq!(count_for("p-skip"), 1, "Skip emits 1 (no burst)");
    assert_eq!(count_for("p-coal"), 1, "CoalesceOne emits 1 (no burst)");
    assert_eq!(
        count_for("p-catch"),
        2,
        "CatchUpBounded capped by max_per_tick=2"
    );
    assert_eq!(count_for("p-shift"), 1, "ShiftFromCompletion emits 1");
    assert_eq!(count_for("p-expire"), 0, "ExpireAfter expired silently");
    assert_eq!(count_for("p-future"), 0, "Unknown handler skipped safely");

    assert_eq!(
        host.schedule("p-skip")
            .expect("r")
            .expect("row")
            .next_run_ms,
        13_000
    );
    assert_eq!(
        host.schedule("p-coal")
            .expect("r")
            .expect("row")
            .next_run_ms,
        13_000
    );
    assert_eq!(
        host.schedule("p-shift")
            .expect("r")
            .expect("row")
            .next_run_ms,
        13_500
    );
    assert!(!host.schedule("p-expire").expect("r").expect("row").active);

    let tick2 = host.admit_due_msg5(Some(&deploy_v1)).expect("tick 2");
    assert_eq!(tick2.admitted.len(), 1);
    assert_eq!(tick2.admitted[0].schedule_id, "p-catch");
    assert_eq!(
        host.schedule("p-catch")
            .expect("r")
            .expect("row")
            .next_run_ms,
        13_000
    );

    let preserved = host.schedule("p-future").expect("r").expect("future row");
    assert!(preserved.active);
    assert!(preserved.unknown_handler_preserved);
    assert_eq!(preserved.payload, b"opaque-v2-data");

    let deploy_v2 = BTreeSet::from([String::from("known"), String::from("v2_future_handler")]);
    let tick3 = host
        .admit_due_msg5(Some(&deploy_v2))
        .expect("v2 deploy tick");
    assert_eq!(tick3.admitted.len(), 1);
    assert_eq!(tick3.admitted[0].schedule_id, "p-future");
    assert_eq!(tick3.admitted[0].payload, b"opaque-v2-data");
    assert!(!host.schedule("p-future").expect("r").expect("row").active);
}
