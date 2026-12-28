//! Admission and completion are separate. A blocked turn must never hold the registry lock.

use std::{
    future::pending,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use relega_core::bot::{Bot, Change, Context, Outcome, Plugin, Program};
use relega_testing::factory::Factory;
use relega_tokio::{ConfigError, Registry, RejectReason, SessionKey, Ticket, TurnError, by_chat};
use tokio::{
    sync::{Barrier, Notify},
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
            .expect("turn started");
    }
}

type History = Vec<i64>;
type Failure = &'static str;

struct Record;

impl Plugin<History, Failure, Arc<Gate>> for Record {
    async fn handle(
        &self,
        ctx: Context<'_, History, Arc<Gate>>,
    ) -> Result<Change<History>, Failure> {
        match ctx
            .update
            .message
            .as_ref()
            .and_then(|msg| msg.text.as_deref())
        {
            Some("wait") => ctx.deps.pause().await,
            Some("fail") => return Err("denied"),
            Some("hang") => pending().await,
            Some("panic") => {
                ctx.deps.pause().await;
                panic!("deliberate actor failure");
            }
            _ => {}
        }
        let mut history = ctx.session.clone();
        history.push(ctx.update.update_id);
        Ok(Change::Set(history))
    }
}

fn program(gate: Arc<Gate>) -> impl Program<History, Failure, Arc<Gate>> {
    Bot::new(gate).plugin(Record)
}

async fn changed(ticket: Ticket<Failure>) {
    let outcome = timeout(LIMIT, ticket)
        .await
        .expect("turn must make progress");
    assert_eq!(outcome.expect("turn"), Outcome::Changed);
}

fn sender(chat_id: i64, user_id: i64) -> Factory {
    Factory {
        chat_id,
        user_id,
        chat_type: "supergroup".into(),
        ..Factory::default()
    }
}

#[tokio::test(start_paused = true)]
async fn full_mailbox_returns_original_event_and_other_chat_finishes_first() {
    let gate = Arc::new(Gate::default());
    let actors = Registry::new(program(gate.clone()), History::new)
        .session_key(by_chat)
        .mailbox_capacity(1)
        .max_in_flight(3)
        .start::<i64, History, Failure, Arc<Gate>>()
        .expect("start");
    let a = sender(1, 10);
    let first = actors.try_dispatch(a.text(1, "wait")).expect("A1");
    gate.wait().await;
    let second = actors
        .try_dispatch(sender(1, 20).text(2, "next"))
        .expect("A2");
    let third = a.text(3, "retry");
    let rejected = actors
        .try_dispatch(third.clone())
        .expect_err("mailbox full");
    assert_eq!(rejected.reason, RejectReason::Full);
    assert_eq!(rejected.to_string(), "update 3: session mailbox full");
    assert_eq!(*rejected.update, third);

    let other = actors
        .try_dispatch(sender(2, 10).text(4, "free"))
        .expect("B1");
    assert_eq!(actors.in_flight(), 3);
    let overflow = actors
        .try_dispatch(sender(3, 10).text(5, "extra"))
        .expect_err("global limit");
    assert_eq!(overflow.reason, RejectReason::Capacity);
    assert_eq!(actors.len(), 2);
    changed(other).await;
    assert_eq!(actors.in_flight(), 2);

    gate.release.notify_one();
    changed(first).await;
    changed(second).await;
    changed(actors.try_dispatch(*rejected.update).expect("retry")).await;
    assert_eq!(actors.session(&1).await.expect("read"), Some(vec![1, 2, 3]));
    assert_eq!(actors.session(&2).await.expect("read"), Some(vec![4]));
    assert_eq!(actors.in_flight(), 0);
}

#[tokio::test(start_paused = true)]
async fn default_key_isolates_two_senders_in_one_group_and_one_sender_across_groups() {
    let gate = Arc::new(Gate::default());
    let actors = Registry::new(program(gate.clone()), History::new)
        .start()
        .expect("start");
    let first = actors
        .try_dispatch(sender(1, 10).text(1, "wait"))
        .expect("A");
    gate.wait().await;
    for (chat, user, id) in [(1, 20, 2), (2, 10, 3)] {
        let turn = actors
            .try_dispatch(sender(chat, user).text(id, "free"))
            .expect("other");
        changed(turn).await;
        let key = SessionKey::ChatSender(chat, user);
        assert_eq!(actors.session(&key).await.expect("read"), Some(vec![id]));
    }
    gate.release.notify_one();
    first.await.expect("A completed");
    assert_eq!(actors.len(), 3);
}

#[tokio::test(start_paused = true)]
async fn custom_key_separates_topics_and_does_not_allocate_for_unroutable_updates() {
    let actors = Registry::new(program(Arc::default()), History::new)
        .session_key(|update| {
            let msg = update.message.as_ref()?;
            Some((msg.chat.id, msg.message_thread_id?))
        })
        .start()
        .expect("start");
    let a = sender(1, 10);
    let rejected = actors
        .try_dispatch(a.text(1, "no topic"))
        .expect_err("no key");
    assert_eq!(rejected.reason, RejectReason::NoKey);
    assert_eq!(actors.session(&(1, 2)).await.expect("read"), None);
    assert!(actors.is_empty());
    for id in [2, 3] {
        let mut update = a.text(id, "topic");
        update.message.as_mut().expect("message").message_thread_id = Some(id);
        changed(actors.try_dispatch(update).expect("topic")).await;
        assert_eq!(
            actors.session(&(1, id)).await.expect("read"),
            Some(vec![id])
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_first_turns_share_a_single_load_without_blocking_another_key() {
    let gate = Arc::new(Gate::default());
    let loads = Arc::new(AtomicUsize::new(0));
    let actors = Registry::with_loader(program(gate.clone()), {
        let gate = gate.clone();
        let loads = loads.clone();
        move |key| {
            let gate = gate.clone();
            let loads = loads.clone();
            async move {
                if key == 1 {
                    loads.fetch_add(1, Ordering::SeqCst);
                    gate.pause().await;
                }
                Ok(vec![0])
            }
        }
    })
    .session_key(by_chat)
    .start()
    .expect("start");
    let barrier = Arc::new(Barrier::new(2));
    let submit = |id| {
        let barrier = barrier.clone();
        let actors = actors.clone();
        tokio::spawn(async move {
            barrier.wait().await;
            actors.try_dispatch(sender(1, 10).text(id, "go"))
        })
    };
    let (a, b) = tokio::join!(submit(1), submit(2));
    gate.wait().await;
    let other = actors
        .try_dispatch(sender(2, 10).text(3, "free"))
        .expect("other");
    changed(other).await;
    gate.release.notify_one();
    for ticket in [a, b] {
        changed(ticket.expect("submit").expect("admitted")).await;
    }
    assert_eq!(loads.load(Ordering::SeqCst), 1);
    let state = actors.session(&1).await.expect("read").expect("loaded");
    assert!(matches!(state.as_slice(), [0, 1, 2] | [0, 2, 1]));
}

#[tokio::test(start_paused = true)]
async fn failed_load_and_init_timeout_release_all_waiters() {
    let actors = Registry::with_loader(Bot::<(), Failure, ()>::new(()), |key| async move {
        match key {
            1 => Err("offline"),
            2 => pending().await,
            _ => Ok(()),
        }
    })
    .session_key(by_chat)
    .max_in_flight(2)
    .start()
    .expect("start");
    for id in [1, 2] {
        let a = sender(id, 1);
        let first = actors.try_dispatch(a.text(1, "load")).expect("first");
        let next = actors.try_dispatch(a.text(2, "queued")).expect("next");
        match id {
            1 => assert!(matches!(first.await, Err(TurnError::Initialize("offline")))),
            _ => assert!(matches!(first.await, Err(TurnError::InitTimeout))),
        }
        assert!(matches!(next.await, Err(TurnError::ActorStopped)));
        assert_eq!(actors.in_flight(), 0);
        assert!(actors.is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn handler_failure_and_timeout_preserve_state_and_dropping_ticket_keeps_the_turn() {
    let gate = Arc::new(Gate::default());
    let actors = Registry::new(program(gate.clone()), History::new)
        .session_key(by_chat)
        .turn_timeout(LIMIT)
        .max_in_flight(1)
        .start()
        .expect("start");
    let a = sender(1, 10);
    drop(actors.try_dispatch(a.text(1, "wait")).expect("admitted"));
    gate.wait().await;
    assert_eq!(actors.in_flight(), 1);
    gate.release.notify_one();
    assert_eq!(actors.session(&1).await.expect("read"), Some(vec![1]));
    let failed = actors.try_dispatch(a.text(2, "fail")).expect("admitted");
    assert!(matches!(failed.await, Err(TurnError::Handler("denied"))));
    let hung = actors.try_dispatch(a.text(3, "hang")).expect("admitted");
    assert!(matches!(hung.await, Err(TurnError::Timeout)));
    assert_eq!(actors.in_flight(), 0);
    assert_eq!(actors.session(&1).await.expect("read"), Some(vec![1]));
}

#[tokio::test(start_paused = true)]
async fn panic_recovers_committed_state_and_quarantines_after_exceeding_budget() {
    let gate = Arc::new(Gate::default());
    let actors = Registry::new(program(gate.clone()), History::new)
        .session_key(by_chat)
        .restart_budget(1, Duration::from_secs(10))
        .start()
        .expect("start");
    let a = sender(1, 10);
    changed(actors.try_dispatch(a.text(1, "ok")).expect("commit")).await;

    // First crash stays within budget: queued turn runs on the last committed state.
    let first_panic = actors.try_dispatch(a.text(2, "panic")).expect("first");
    gate.wait().await;
    let queued = actors.try_dispatch(a.text(3, "queued")).expect("next");
    gate.release.notify_one();
    assert!(matches!(
        first_panic.await,
        Err(TurnError::Panicked(ref info)) if info.message.contains("deliberate actor failure")
    ));
    changed(queued).await;
    assert_eq!(actors.session(&1).await.expect("read"), Some(vec![1, 3]));

    // Second crash exceeds budget: queued turn fails explicitly and key enters quarantine.
    let second_panic = actors.try_dispatch(a.text(4, "panic")).expect("second");
    gate.wait().await;
    let dropped = actors.try_dispatch(a.text(5, "queued")).expect("queued");
    gate.release.notify_one();
    assert!(matches!(
        second_panic.await,
        Err(TurnError::Panicked(ref info)) if info.message.contains("deliberate actor failure")
    ));
    assert!(matches!(dropped.await, Err(TurnError::ActorStopped)));
    assert_eq!(actors.in_flight(), 0);
    assert_eq!(
        actors
            .try_dispatch(a.text(6, "blocked"))
            .expect_err("quarantined")
            .reason,
        RejectReason::RestartLimit
    );

    // After the sliding window expires, a fresh owner can be admitted again.
    advance(Duration::from_secs(10)).await;
    changed(actors.try_dispatch(a.text(7, "again")).expect("new owner")).await;
    assert_eq!(actors.session(&1).await.expect("read"), Some(vec![7]));
}

#[tokio::test(start_paused = true)]
async fn idle_eviction_only_removes_an_inactive_owner_and_can_be_disabled() {
    let gate = Arc::new(Gate::default());
    for idle in [Some(LIMIT), None] {
        let actors = Registry::new(program(gate.clone()), History::new)
            .session_key(by_chat)
            .idle_timeout(idle)
            .max_actors(1)
            .start()
            .expect("start");
        let a = sender(1, 10);
        let first = actors.try_dispatch(a.text(1, "wait")).expect("first");
        gate.wait().await;
        let next = actors.try_dispatch(a.text(2, "queued")).expect("queued");
        advance(2 * LIMIT).await;
        assert_eq!(actors.len(), 1);
        gate.release.notify_one();
        first.await.expect("first");
        next.await.expect("second");
        assert_eq!(actors.session(&1).await.expect("read"), Some(vec![1, 2]));
        let refused = actors
            .try_dispatch(sender(2, 10).text(3, "other"))
            .expect_err("actor limit");
        assert_eq!(refused.reason, RejectReason::ActorLimit);
        advance(2 * LIMIT).await;
        yield_now().await;
        assert_eq!(actors.is_empty(), idle.is_some());
    }
}

#[tokio::test(start_paused = true)]
async fn shutdown_closes_admission_then_drains_or_aborts_by_deadline() {
    for drain in [true, false] {
        let gate = Arc::new(Gate::default());
        let actors = Registry::new(program(gate.clone()), History::new)
            .start()
            .expect("start");
        let a = sender(1, 10);
        let first = actors.try_dispatch(a.text(1, "wait")).expect("start");
        gate.wait().await;
        let queued = actors.try_dispatch(a.text(2, "next")).expect("queued");
        // The first caller owns the deadline. The second joins the same drain
        // even if its own deadline would have been shorter.
        let join_drain = async {
            let result = actors.shutdown(Duration::ZERO).await;
            assert_eq!(actors.in_flight(), 0, "joined shutdown returned early");
            result
        };
        let after_close = async {
            let rejection = actors.try_dispatch(a.text(3, "late")).expect_err("closed");
            assert_eq!(rejection.reason, RejectReason::Closed);
            if drain {
                gate.release.notify_one();
            }
        };
        let (finished, joined, ()) =
            tokio::join!(biased; actors.shutdown(LIMIT), join_drain, after_close);
        assert_eq!(finished, drain);
        assert_eq!(joined, finished, "shutdown callers saw different results");
        for ticket in [first, queued] {
            if drain {
                assert_eq!(ticket.await.expect("drain"), Outcome::Changed);
            } else {
                assert!(matches!(ticket.await, Err(TurnError::ActorStopped)));
            }
        }
        assert_eq!(actors.in_flight(), 0);
        assert!(actors.is_empty());
    }
}

#[test]
fn rejects_bad_limits_and_missing_runtime_before_spawning() {
    let registry = || Registry::new(Bot::<(), (), ()>::new(()), || ());
    assert!(matches!(
        registry().mailbox_capacity(0).start(),
        Err(ConfigError::Capacity(_))
    ));
    assert!(matches!(
        registry().init_timeout(Duration::ZERO).start(),
        Err(ConfigError::Timeout(_))
    ));
    assert!(matches!(
        registry().start(),
        Err(ConfigError::MissingRuntime)
    ));
}

#[tokio::test(start_paused = true)]
async fn dropping_a_shutdown_waiter_preserves_the_original_drain_and_deadline() {
    for finish in [true, false] {
        let gate = Arc::new(Gate::default());
        let actors = Registry::new(program(gate.clone()), History::new)
            .start()
            .expect("start");
        let first = actors
            .try_dispatch(sender(1, 10).text(1, "wait"))
            .expect("A");
        gate.wait().await;
        timeout(Duration::from_secs(1), actors.shutdown(LIMIT))
            .await
            .expect_err("caller gives up before the drain deadline");
        assert!(actors.is_closed());
        if finish {
            gate.release.notify_one();
        }
        let result = timeout(LIMIT, actors.shutdown(10 * LIMIT))
            .await
            .expect("original deadline still applies");
        assert_eq!(result, finish);
        if finish {
            changed(first).await;
        } else {
            assert!(matches!(first.await, Err(TurnError::ActorStopped)));
        }
        assert_eq!(actors.in_flight(), 0);
    }
}
