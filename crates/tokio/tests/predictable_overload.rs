//! `A04`: Predictable actor overload, panic quarantine, and graceful shutdown policy.
//!
//! Verifies:
//! 1. Bounded per-key queue limit (`mailbox_capacity`) enforces an exact upper bound on queued
//!    turns and returns explicit `Overloaded` (`RejectReason::Full`) without stalling or
//!    dropping sibling keys.
//! 2. Explicit three-way outcome separation:
//!    - `Overloaded` (`RejectReason::Full` / `Capacity`)
//!    - `Rejected` (clean domain business refusal leaving actor healthy and unquarantined)
//!    - `Unknown` (in-flight turn interrupted by graceful shutdown timeout -> `on_unfinished`
//!      callback with `UnfinishedReason::InFlightTimeout`)
//! 3. Handler panics trigger `RestartBudget` quarantine (`RejectReason::RestartLimit`) strictly
//!    on the failing key while healthy sibling keys keep processing normally.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_core::bot::{Bot, Change, Context, Outcome, Plugin, Program};
use relega_tokio::{Registry, RejectReason, TurnError, UnfinishedReason};
use tokio::sync::Notify;
use tokio::time::timeout;

const TEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
enum BookingOp {
    SlowHold { id: u32 },
    FastHold { id: u32 },
    DomainReject,
    PanicCrash,
}

#[derive(Clone, Debug)]
struct BookingMsg {
    room_key: u16,
    op: BookingOp,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct RoomState {
    committed_ids: Vec<u32>,
}

#[derive(Default)]
struct SharedDeps {
    hot_entered: Notify,
    hot_release: Notify,
    max_observed_queued: AtomicUsize,
    queued_hot: AtomicUsize,
}

struct BookingPlugin;

impl Plugin<RoomState, &'static str, Arc<SharedDeps>, BookingMsg> for BookingPlugin {
    async fn handle(
        &self,
        ctx: Context<'_, RoomState, Arc<SharedDeps>, BookingMsg>,
    ) -> Result<Change<RoomState>, &'static str> {
        match ctx.update.op {
            BookingOp::SlowHold { id } => {
                ctx.deps.hot_entered.notify_waiters();
                ctx.deps.hot_release.notified().await;
                let mut next = ctx.session.clone();
                next.committed_ids.push(id);
                Ok(Change::Set(next))
            }
            BookingOp::FastHold { id } => {
                if ctx.update.room_key == 1 {
                    ctx.deps.queued_hot.fetch_sub(1, Ordering::SeqCst);
                }
                let mut next = ctx.session.clone();
                next.committed_ids.push(id);
                Ok(Change::Set(next))
            }
            BookingOp::DomainReject => {
                // Clean business refusal: never panics and never consumes restart budget!
                Err("slot_overlap_business_rejection")
            }
            BookingOp::PanicCrash => {
                panic!("simulated handler bug");
            }
        }
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end A04 test covering bounded queue isolation, three-way outcome separation, panic quarantine, and shutdown handoff"
)]
async fn a04_bounded_queue_isolates_hot_key_separates_overload_reject_unknown_and_quarantines_panics()
 {
    const PER_KEY_QUEUE_LIMIT: usize = 3;

    let deps = Arc::new(SharedDeps::default());
    let unfinished_log: Arc<Mutex<Vec<(u16, UnfinishedReason)>>> = Arc::new(Mutex::new(Vec::new()));
    let unfinished_sink = Arc::clone(&unfinished_log);

    let program = Bot::new(Arc::clone(&deps)).plugin(BookingPlugin);
    let actors = Registry::keyed(program, RoomState::default, |msg: &BookingMsg| {
        Some(msg.room_key)
    })
    .mailbox_capacity(PER_KEY_QUEUE_LIMIT)
    .restart_budget(2, Duration::from_secs(60))
    .on_unfinished(move |u| {
        unfinished_sink
            .lock()
            .expect("unfinished lock")
            .push((u.event.room_key, u.reason));
    })
    .start()
    .expect("start registry");

    // 1. Hold key=1 in-flight on SlowHold so its bounded mailbox fills deterministically.
    let slow_ticket = actors
        .try_dispatch(BookingMsg {
            room_key: 1,
            op: BookingOp::SlowHold { id: 100 },
        })
        .expect("admit slow turn");
    timeout(TEST_TIMEOUT, deps.hot_entered.notified())
        .await
        .expect("slow turn entered handler");

    // Fill key=1's mailbox up to exact PER_KEY_QUEUE_LIMIT (3) and verify attempts 4..=8
    // return explicit Overloaded (`RejectReason::Full`) while enforcing queue upper bound <= 3!
    let mut queued_tickets = Vec::new();
    let mut overloaded_count = 0_usize;
    for id in 1..=8_u32 {
        match actors.try_dispatch(BookingMsg {
            room_key: 1,
            op: BookingOp::FastHold { id },
        }) {
            Ok(ticket) => {
                let cur = deps.queued_hot.fetch_add(1, Ordering::SeqCst) + 1;
                deps.max_observed_queued.fetch_max(cur, Ordering::SeqCst);
                queued_tickets.push(ticket);
            }
            Err(rejected) => {
                assert_eq!(rejected.reason, RejectReason::Full);
                overloaded_count += 1;
            }
        }
    }
    assert_eq!(queued_tickets.len(), PER_KEY_QUEUE_LIMIT);
    assert_eq!(overloaded_count, 5);
    assert!(
        deps.max_observed_queued.load(Ordering::SeqCst) <= PER_KEY_QUEUE_LIMIT,
        "observed queue length must never exceed configured limit"
    );

    // 2. While key=1 is completely saturated & overflowing, sibling key=2 processes cleanly!
    for id in 1..=5_u32 {
        let sib_ticket = actors
            .try_dispatch(BookingMsg {
                room_key: 2,
                op: BookingOp::FastHold { id },
            })
            .expect("sibling key must not be blocked by hot key overflow");
        let res = timeout(TEST_TIMEOUT, sib_ticket)
            .await
            .expect("sibling finishes promptly")
            .expect("sibling succeeds");
        assert_eq!(res, Outcome::Changed);
    }

    // 3. Domain business refusal (`Rejected`) is distinct from `Overloaded` and does NOT quarantine!
    let reject_ticket = actors
        .try_dispatch(BookingMsg {
            room_key: 2,
            op: BookingOp::DomainReject,
        })
        .expect("admit domain reject");
    let reject_err = timeout(TEST_TIMEOUT, reject_ticket)
        .await
        .expect("reject finishes")
        .expect_err("business rejection returns TurnError::Handler");
    assert!(matches!(
        reject_err,
        TurnError::Handler("slot_overlap_business_rejection")
    ));
    let healthy_after = actors
        .try_dispatch(BookingMsg {
            room_key: 2,
            op: BookingOp::FastHold { id: 6 },
        })
        .expect("key 2 remains healthy");
    assert_eq!(
        timeout(TEST_TIMEOUT, healthy_after)
            .await
            .expect("finishes")
            .expect("ok"),
        Outcome::Changed
    );

    // 4. Panic quarantine on key=3 isolates crashes without harming key=2!
    for _ in 0..3 {
        let panic_ticket = actors
            .try_dispatch(BookingMsg {
                room_key: 3,
                op: BookingOp::PanicCrash,
            })
            .expect("admit panic");
        let err = timeout(TEST_TIMEOUT, panic_ticket)
            .await
            .expect("panic caught")
            .expect_err("panic error");
        assert!(matches!(err, TurnError::Panicked(_)));
    }
    let quarantined = actors.try_dispatch(BookingMsg {
        room_key: 3,
        op: BookingOp::FastHold { id: 1 },
    });
    assert_eq!(
        quarantined.expect_err("key 3 quarantined").reason,
        RejectReason::RestartLimit
    );

    // Release hot key=1 and verify all 1+3 admitted requests complete with explicit outcomes!
    deps.hot_release.notify_waiters();
    assert_eq!(
        timeout(TEST_TIMEOUT, slow_ticket)
            .await
            .expect("slow completes")
            .expect("ok"),
        Outcome::Changed
    );
    for t in queued_tickets {
        assert_eq!(
            timeout(TEST_TIMEOUT, t)
                .await
                .expect("queued completes")
                .expect("ok"),
            Outcome::Changed
        );
    }

    // 5. Graceful shutdown timeout surfaces interrupted in-flight work explicitly as `Unknown`
    //    (`UnfinishedReason::InFlightTimeout`) via `on_unfinished` rather than silently dropping!
    let _hung = actors
        .try_dispatch(BookingMsg {
            room_key: 4,
            op: BookingOp::SlowHold { id: 999 },
        })
        .expect("admit hung turn");
    timeout(TEST_TIMEOUT, deps.hot_entered.notified())
        .await
        .expect("key 4 entered slow hold");
    let drained_cleanly = actors.shutdown(Duration::from_millis(60)).await;
    assert!(!drained_cleanly, "hung turn should exceed drain grace");
    let unfinished = unfinished_log.lock().expect("unfinished lock").clone();
    assert!(
        unfinished
            .iter()
            .any(|(k, reason)| *k == 4 && *reason == UnfinishedReason::InFlightTimeout),
        "interrupted in-flight turn must be reported as explicit InFlightTimeout (Unknown outcome): {unfinished:?}"
    );
}
