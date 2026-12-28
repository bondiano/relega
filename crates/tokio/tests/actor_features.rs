//! Comprehensive integration tests for Milestone 1 & 2 actor framework features,
//! lifecycle hooks, typed `ask`, `SelfHandle`, priority/overflow mailboxes,
//! `ActorTimers`, live introspection, admin state mutations, and
//! unified durable runners.

use std::future::{Future, ready};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use relega_core::bot::{Bot, Change, Context, Outcome, Plugin, Program};
use relega_core::scene::Scene;
use relega_tokio::{
    ActorLifecycle, ActorTimers, AdminStateError, AskError, CommitMode, OverflowPolicy, PanicInfo,
    PanicPolicy, Priority, Registry, RejectReason, RuntimeEvent, SelfHandle, TapLimits,
    TelemetrySink, TurnError,
};
use tokio::sync::Notify;
use tokio::task::yield_now;
use tokio::time::{advance, sleep};

// ---------------------------------------------------------------------------
// 1. ActorLifecycle (WriteThrough, WriteBehind, Passivating gate, on_stop, on_panic)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct AccountState {
    balance: i64,
    stage: &'static str,
}

impl Scene for AccountState {
    type Stage = &'static str;

    fn stage(&self) -> Self::Stage {
        self.stage
    }

    fn stage_name(&self) -> &'static str {
        self.stage
    }
}

#[derive(Clone, Debug)]
enum AccountCmd {
    Deposit { id: u64, amount: i64 },
    SetStage { id: u64, stage: &'static str },
    SlowDeposit { id: u64, amount: i64 },
    Panic { id: u64, msg: &'static str },
}

impl AccountCmd {
    const fn id(&self) -> u64 {
        match *self {
            Self::Deposit { id, .. }
            | Self::SetStage { id, .. }
            | Self::SlowDeposit { id, .. }
            | Self::Panic { id, .. } => id,
        }
    }
}

#[derive(Default)]
struct RecordingLifecycle {
    fail_commit: AtomicBool,
    evict_started: Notify,
    evict_release: Notify,
    hold_evict: AtomicBool,
    commits: Mutex<Vec<(u64, i64)>>,
    evicts: Mutex<Vec<(u64, i64)>>,
    stops: Mutex<Vec<(u64, i64)>>,
    panics: Mutex<Vec<(u64, String)>>,
    events_order: Mutex<Vec<String>>,
}

impl ActorLifecycle<u64, AccountState, &'static str> for Arc<RecordingLifecycle> {
    fn on_commit(
        &self,
        key: &u64,
        session: &AccountState,
    ) -> impl Future<Output = Result<(), &'static str>> + Send {
        if self.fail_commit.load(Ordering::SeqCst) {
            return ready(Err("db_unavailable"));
        }
        self.commits.lock().push((*key, session.balance));
        self.events_order
            .lock()
            .push(format!("commit:{key}:{}", session.balance));
        ready(Ok(()))
    }

    async fn on_evict(&self, key: &u64, session: Arc<AccountState>) {
        self.events_order
            .lock()
            .push(format!("evict_start:{key}:{}", session.balance));
        self.evict_started.notify_waiters();
        if self.hold_evict.load(Ordering::SeqCst) {
            self.evict_release.notified().await;
        }
        self.evicts.lock().push((*key, session.balance));
        self.events_order
            .lock()
            .push(format!("evict_done:{key}:{}", session.balance));
    }

    async fn on_stop(&self, key: &u64, session: Arc<AccountState>) {
        self.stops.lock().push((*key, session.balance));
        self.events_order
            .lock()
            .push(format!("stop:{key}:{}", session.balance));
    }

    async fn on_panic(&self, key: &u64, _session: &AccountState, panic: &PanicInfo) {
        self.panics.lock().push((*key, panic.message.clone()));
    }
}

struct AccountPlugin {
    slow_gate: Arc<Notify>,
    slow_entered: Arc<Notify>,
}

impl Plugin<AccountState, &'static str, (), AccountCmd, i64> for AccountPlugin {
    async fn handle(
        &self,
        ctx: Context<'_, AccountState, (), AccountCmd>,
    ) -> Result<Change<AccountState, i64>, &'static str> {
        match *ctx.update {
            AccountCmd::Deposit { amount, .. } => {
                let mut next = ctx.session.clone();
                next.balance += amount;
                let bal = next.balance;
                Ok(Change::SetAndReply(next, bal))
            }
            AccountCmd::SetStage { stage, .. } => {
                let mut next = ctx.session.clone();
                next.stage = stage;
                let bal = next.balance;
                Ok(Change::SetAndReply(next, bal))
            }
            AccountCmd::SlowDeposit { amount, .. } => {
                self.slow_entered.notify_waiters();
                self.slow_gate.notified().await;
                let mut next = ctx.session.clone();
                next.balance += amount;
                let bal = next.balance;
                Ok(Change::SetAndReply(next, bal))
            }
            AccountCmd::Panic { msg, .. } => panic!("{msg}"),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn lifecycle_write_through_passivation_barrier_and_stop() {
    let lc = Arc::new(RecordingLifecycle::default());
    lc.hold_evict.store(true, Ordering::SeqCst);
    let slow_gate = Arc::new(Notify::new());
    let slow_entered = Arc::new(Notify::new());
    let load_order = Arc::clone(&lc);

    let program = Bot::new(()).plugin(AccountPlugin {
        slow_gate: Arc::clone(&slow_gate),
        slow_entered: Arc::clone(&slow_entered),
    });
    let actors = Registry::keyed_with_loader(
        program,
        move |key: u64| {
            let order = Arc::clone(&load_order);
            async move {
                order.events_order.lock().push(format!("load:{key}"));
                let restored = order
                    .evicts
                    .lock()
                    .iter()
                    .rev()
                    .find(|(k, _)| *k == key)
                    .map_or(0, |(_, b)| *b);
                Ok(AccountState {
                    balance: restored,
                    stage: "open",
                })
            }
        },
        |cmd: &AccountCmd| Some(cmd.id()),
    )
    .lifecycle(Arc::clone(&lc))
    .commit_mode(CommitMode::WriteThrough)
    .idle_timeout(Some(Duration::from_secs(5)))
    .start()
    .expect("start");

    // 1. Write-through success commits and replies with typed balance.
    let bal = actors
        .ask(AccountCmd::Deposit { id: 1, amount: 50 })
        .await
        .expect("ask ok");
    assert_eq!(bal, 50);

    // 2. Write-through commit failure rolls back RAM state cleanly.
    lc.fail_commit.store(true, Ordering::SeqCst);
    let err = actors
        .ask(AccountCmd::Deposit { id: 1, amount: 25 })
        .await
        .expect_err("write-through failure");
    assert!(matches!(
        err,
        AskError::Turn(TurnError::CommitHook("db_unavailable"))
    ));
    assert_eq!(actors.session_latest(&1).expect("latest").balance, 50);
    lc.fail_commit.store(false, Ordering::SeqCst);

    // 3. Trigger idle eviction and verify concurrent arrival waits for on_evict flush!
    let evict_waiter = lc.evict_started.notified();
    advance(Duration::from_secs(6)).await;
    evict_waiter.await;

    // Reactivate key 1 while on_evict is still blocked -> MUST wait for evict_done before load!
    let reactivate_task = tokio::spawn({
        let actors = actors.clone();
        async move { actors.ask(AccountCmd::Deposit { id: 1, amount: 10 }).await }
    });
    for _ in 0..5 {
        yield_now().await;
    }
    assert!(
        !reactivate_task.is_finished(),
        "reactivation must wait on Passivating barrier until on_evict finishes"
    );

    // Release on_evict -> loader reads persisted balance 50 and adds 10 = 60!
    lc.hold_evict.store(false, Ordering::SeqCst);
    lc.evict_release.notify_waiters();
    let new_bal = reactivate_task.await.expect("join").expect("ask");
    assert_eq!(new_bal, 60);

    let order = lc.events_order.lock().clone();
    let evict_done_idx = order
        .iter()
        .position(|s| s == "evict_done:1:50")
        .expect("evict_done recorded");
    let second_load_idx = order
        .iter()
        .rposition(|s| s == "load:1")
        .expect("second load recorded");
    assert!(
        evict_done_idx < second_load_idx,
        "load must happen strictly after evict_done: {order:?}"
    );

    // 4. Graceful shutdown invokes on_stop with final balance 60.
    assert!(actors.shutdown(Duration::from_secs(2)).await);
    assert_eq!(*lc.stops.lock(), vec![(1, 60)]);
}

// ---------------------------------------------------------------------------
// 2. session_latest (O(1) non-blocking) vs session_consistent (FIFO barrier)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn session_latest_is_nonblocking_while_session_consistent_waits_in_fifo_order() {
    let slow_gate = Arc::new(Notify::new());
    let slow_entered = Arc::new(Notify::new());
    let program = Bot::new(()).plugin(AccountPlugin {
        slow_gate: Arc::clone(&slow_gate),
        slow_entered: Arc::clone(&slow_entered),
    });
    let actors = Registry::keyed(program, AccountState::default, |cmd: &AccountCmd| {
        Some(cmd.id())
    })
    .mailbox_capacity(1)
    .start()
    .expect("start");

    assert_eq!(actors.session_latest(&42), None);
    let _ = actors
        .ask(AccountCmd::Deposit {
            id: 42,
            amount: 100,
        })
        .await
        .expect("init");
    assert_eq!(actors.session_latest(&42).expect("latest").balance, 100);

    // Block turn 2 inside actor and fill mailbox (capacity=1) with turn 3.
    let t2 = actors
        .try_dispatch(AccountCmd::SlowDeposit { id: 42, amount: 50 })
        .expect("t2");
    slow_entered.notified().await;
    let t3 = actors
        .try_dispatch(AccountCmd::Deposit { id: 42, amount: 7 })
        .expect("t3");

    // Consistent read fails immediately with RejectReason::Full when mailbox is full.
    assert_eq!(
        actors.session_consistent(&42).await,
        Err(RejectReason::Full)
    );
    // Latest snapshot succeeds immediately in O(1) without touching mailbox!
    assert_eq!(actors.session_latest(&42).expect("latest").balance, 100);

    // Unblock slow turn -> both turns finish and both read modes see 157.
    slow_gate.notify_waiters();
    assert_eq!(t2.await.expect("t2"), Outcome::ChangedAndReplied(150));
    assert_eq!(t3.await.expect("t3"), Outcome::ChangedAndReplied(157));
    assert_eq!(actors.session_latest(&42).expect("latest").balance, 157);
    assert_eq!(
        actors
            .session_consistent(&42)
            .await
            .expect("consistent")
            .expect("some")
            .balance,
        157
    );
    assert!(actors.shutdown(Duration::from_secs(1)).await);
}

// ---------------------------------------------------------------------------
// 3. PanicPolicy (ReloadFromLoader & QuarantineImmediately) + PanicInfo
// ---------------------------------------------------------------------------

#[tokio::test]
async fn panic_policy_reload_from_loader_and_quarantine_immediately() {
    let lc = Arc::new(RecordingLifecycle::default());
    let load_count = Arc::new(AtomicUsize::new(0));
    let load_counter = Arc::clone(&load_count);

    let program = Bot::new(()).plugin(AccountPlugin {
        slow_gate: Arc::new(Notify::new()),
        slow_entered: Arc::new(Notify::new()),
    });

    // ReloadFromLoader: resets in-memory state from loader on next turn after panic.
    let actors = Registry::keyed_with_loader(
        program,
        move |_key: u64| {
            let n = load_counter.fetch_add(1, Ordering::SeqCst) + 1;
            async move {
                Ok(AccountState {
                    balance: i64::try_from(n * 10).unwrap_or(0),
                    stage: "reloaded",
                })
            }
        },
        |cmd: &AccountCmd| Some(cmd.id()),
    )
    .lifecycle(Arc::clone(&lc))
    .panic_policy(PanicPolicy::ReloadFromLoader)
    .restart_budget(3, Duration::from_secs(60))
    .start()
    .expect("start");

    // Load #1 -> balance 10 -> deposit +5 -> balance 15.
    assert_eq!(
        actors
            .ask(AccountCmd::Deposit { id: 7, amount: 5 })
            .await
            .expect("ok"),
        15
    );
    // Panic -> on_panic captures PanicInfo and flags ReloadFromLoader.
    let err = actors
        .ask(AccountCmd::Panic {
            id: 7,
            msg: "corrupted_in_memory_state",
        })
        .await
        .expect_err("panic");
    assert!(matches!(
        err,
        AskError::Turn(TurnError::Panicked(ref info))
            if info.message.contains("corrupted_in_memory_state")
    ));
    assert_eq!(lc.panics.lock().len(), 1);
    assert!(lc.panics.lock()[0].1.contains("corrupted_in_memory_state"));

    // Next turn triggers Load #2 -> fresh balance 20 -> deposit +1 -> 21!
    assert_eq!(
        actors
            .ask(AccountCmd::Deposit { id: 7, amount: 1 })
            .await
            .expect("ok"),
        21
    );
    assert_eq!(load_count.load(Ordering::SeqCst), 2);
    assert!(actors.shutdown(Duration::from_secs(1)).await);

    // QuarantineImmediately: first panic quarantines immediately despite max_restarts=5.
    let q_actors = Registry::keyed(
        Bot::new(()).plugin(AccountPlugin {
            slow_gate: Arc::new(Notify::new()),
            slow_entered: Arc::new(Notify::new()),
        }),
        AccountState::default,
        |cmd: &AccountCmd| Some(cmd.id()),
    )
    .panic_policy(PanicPolicy::QuarantineImmediately)
    .restart_budget(5, Duration::from_secs(60))
    .start()
    .expect("start");

    let _ = q_actors
        .ask(AccountCmd::Panic {
            id: 9,
            msg: "fatal_invariant",
        })
        .await
        .expect_err("panicked");
    let rej = q_actors
        .try_dispatch(AccountCmd::Deposit { id: 9, amount: 1 })
        .expect_err("quarantined immediately");
    assert_eq!(rej.reason, RejectReason::RestartLimit);
    assert_eq!(q_actors.quarantined().len(), 1);
    assert!(q_actors.admin_unquarantine(&9));
    assert_eq!(q_actors.quarantined().len(), 0);
    assert_eq!(
        q_actors
            .ask(AccountCmd::Deposit { id: 9, amount: 3 })
            .await
            .expect("unquarantined"),
        3
    );
    assert!(q_actors.shutdown(Duration::from_secs(1)).await);
}

// ---------------------------------------------------------------------------
// 4. Actor-to-Actor SelfHandle (tell, ask, SelfDeadlock, HopLimit) + try_tell
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum RpcEvent {
    Ping { target: u64, value: u32 },
    ForwardAsk { target: u64, next: u64, value: u32 },
    SelfAsk { target: u64 },
    Recurse { target: u64 },
}

impl RpcEvent {
    const fn target(&self) -> u64 {
        match *self {
            Self::Ping { target, .. }
            | Self::ForwardAsk { target, .. }
            | Self::SelfAsk { target }
            | Self::Recurse { target } => target,
        }
    }
}

struct RpcPlugin {
    hop_limit_hits: Arc<AtomicUsize>,
    self_deadlock_hits: Arc<AtomicUsize>,
}

impl Plugin<u32, &'static str, (), RpcEvent, u32> for RpcPlugin {
    async fn handle(
        &self,
        ctx: Context<'_, u32, (), RpcEvent>,
    ) -> Result<Change<u32, u32>, &'static str> {
        let handle = SelfHandle::<u64, RpcEvent, &'static str, u32>::from_scope(ctx.scope_ref())
            .expect("SelfHandle seeded lazily");
        assert_eq!(*handle.key(), ctx.update.target());
        match *ctx.update {
            RpcEvent::Ping { value, .. } => {
                let next = *ctx.session + value;
                Ok(Change::SetAndReply(next, next))
            }
            RpcEvent::ForwardAsk { next, value, .. } => {
                let replied = handle
                    .ask(RpcEvent::Ping {
                        target: next,
                        value: value * 2,
                    })
                    .await
                    .map_err(|_| "forward_failed")?;
                Ok(Change::Reply(replied + 1))
            }
            RpcEvent::SelfAsk { target } => {
                let res = handle.ask(RpcEvent::Ping { target, value: 1 }).await;
                if matches!(res, Err(AskError::SelfDeadlock)) {
                    self.self_deadlock_hits.fetch_add(1, Ordering::SeqCst);
                }
                Ok(Change::Reply(0))
            }
            RpcEvent::Recurse { target } => {
                let next_target = target + 1;
                if let Err(rej) = handle.tell(RpcEvent::Recurse {
                    target: next_target,
                }) && rej.reason == RejectReason::HopLimit
                {
                    self.hop_limit_hits.fetch_add(1, Ordering::SeqCst);
                }
                Ok(Change::Handled)
            }
        }
    }
}

#[tokio::test]
async fn self_handle_supports_actor_to_actor_ask_prevents_self_deadlock_and_caps_hop_depth() {
    let hop_limit_hits = Arc::new(AtomicUsize::new(0));
    let self_deadlock_hits = Arc::new(AtomicUsize::new(0));
    let program = Bot::new(()).plugin(RpcPlugin {
        hop_limit_hits: Arc::clone(&hop_limit_hits),
        self_deadlock_hits: Arc::clone(&self_deadlock_hits),
    });
    let actors = Registry::keyed(program, || 0_u32, |ev: &RpcEvent| Some(ev.target()))
        .max_hop_depth(3)
        .start()
        .expect("start");

    // Cross-actor ask: actor 1 asks actor 2 with value 21 -> actor 2 returns 42 -> actor 1 returns 43.
    let ans = actors
        .ask(RpcEvent::ForwardAsk {
            target: 1,
            next: 2,
            value: 21,
        })
        .await
        .expect("forward ask");
    assert_eq!(ans, 43);

    // Self-ask immediately returns AskError::SelfDeadlock without hanging.
    let _ = actors
        .ask(RpcEvent::SelfAsk { target: 1 })
        .await
        .expect("handled self-deadlock");
    assert_eq!(self_deadlock_hits.load(Ordering::SeqCst), 1);

    // Recursive tell stops cleanly at max_hop_depth = 3 (actors 100 -> 101 -> 102 -> 103 stops).
    actors
        .try_tell(RpcEvent::Recurse { target: 100 })
        .expect("try_tell");
    sleep(Duration::from_millis(30)).await;
    assert_eq!(hop_limit_hits.load(Ordering::SeqCst), 1);
    assert!(actors.shutdown(Duration::from_secs(1)).await);
}

// ---------------------------------------------------------------------------
// 5. Priority Lanes + OverflowPolicy (DropOldest & Coalesce)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct MailEvent {
    key: u64,
    label: String,
    urgent: bool,
    sum: i64,
}

struct MailPlugin {
    gate: Arc<Notify>,
    entered: Arc<Notify>,
    block_first: AtomicBool,
    log: Arc<Mutex<Vec<(String, i64)>>>,
}

impl Plugin<(), &'static str, (), MailEvent> for MailPlugin {
    async fn handle(
        &self,
        ctx: Context<'_, (), (), MailEvent>,
    ) -> Result<Change<()>, &'static str> {
        if self.block_first.swap(false, Ordering::SeqCst) {
            self.entered.notify_waiters();
            self.gate.notified().await;
        }
        self.log
            .lock()
            .push((ctx.update.label.clone(), ctx.update.sum));
        Ok(Change::Handled)
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end test covering priority ordering, DropOldest, and Coalesce overflow policies"
)]
async fn priority_high_overtakes_normal_and_overflow_policies_work() {
    // A. High priority overtakes queued Normal turns + DropOldest evicts oldest Normal.
    let gate = Arc::new(Notify::new());
    let entered = Arc::new(Notify::new());
    let log = Arc::new(Mutex::new(Vec::new()));
    let actors = Registry::keyed(
        Bot::new(()).plugin(MailPlugin {
            gate: Arc::clone(&gate),
            entered: Arc::clone(&entered),
            block_first: AtomicBool::new(true),
            log: Arc::clone(&log),
        }),
        || (),
        |e: &MailEvent| Some(e.key),
    )
    .mailbox_capacity(2)
    .priority(|e: &MailEvent| {
        if e.urgent {
            Priority::High
        } else {
            Priority::Normal
        }
    })
    .overflow_policy(OverflowPolicy::DropOldest)
    .start()
    .expect("start");

    let t0 = actors
        .try_dispatch(MailEvent {
            key: 1,
            label: String::from("t0"),
            urgent: false,
            sum: 0,
        })
        .expect("t0");
    entered.notified().await;
    // Queue 2 normal events (fills capacity=2), then 1 urgent -> DropOldest drops n1, urgent runs before n2!
    let n1 = actors
        .try_dispatch(MailEvent {
            key: 1,
            label: String::from("n1"),
            urgent: false,
            sum: 1,
        })
        .expect("n1");
    let n2 = actors
        .try_dispatch(MailEvent {
            key: 1,
            label: String::from("n2"),
            urgent: false,
            sum: 2,
        })
        .expect("n2");
    let hi = actors
        .try_dispatch(MailEvent {
            key: 1,
            label: String::from("hi"),
            urgent: true,
            sum: 99,
        })
        .expect("hi");

    gate.notify_waiters();
    assert!(t0.await.is_ok());
    assert!(matches!(n1.await, Err(TurnError::ActorStopped)));
    assert!(hi.await.is_ok());
    assert!(n2.await.is_ok());

    let seen: Vec<String> = log.lock().iter().map(|(l, _)| l.clone()).collect();
    assert_eq!(seen, vec!["t0", "hi", "n2"]);
    assert!(actors.shutdown(Duration::from_secs(1)).await);

    // B. Coalesce merges incoming event into tail of full queue.
    let gate = Arc::new(Notify::new());
    let entered = Arc::new(Notify::new());
    let log = Arc::new(Mutex::new(Vec::new()));
    let actors = Registry::keyed(
        Bot::new(()).plugin(MailPlugin {
            gate: Arc::clone(&gate),
            entered: Arc::clone(&entered),
            block_first: AtomicBool::new(true),
            log: Arc::clone(&log),
        }),
        || (),
        |e: &MailEvent| Some(e.key),
    )
    .mailbox_capacity(1)
    .overflow_policy(OverflowPolicy::Coalesce(Arc::new(|existing, incoming| {
        existing.label.push('+');
        existing.label.push_str(&incoming.label);
        existing.sum += incoming.sum;
    })))
    .start()
    .expect("start");

    let first = actors
        .try_dispatch(MailEvent {
            key: 2,
            label: String::from("init"),
            urgent: false,
            sum: 1,
        })
        .expect("first");
    entered.notified().await;
    let q1 = actors
        .try_dispatch(MailEvent {
            key: 2,
            label: String::from("a"),
            urgent: false,
            sum: 10,
        })
        .expect("q1");
    let q2 = actors
        .try_dispatch(MailEvent {
            key: 2,
            label: String::from("b"),
            urgent: false,
            sum: 20,
        })
        .expect("q2 coalesced");
    let q3 = actors
        .try_dispatch(MailEvent {
            key: 2,
            label: String::from("c"),
            urgent: false,
            sum: 30,
        })
        .expect("q3 coalesced");

    gate.notify_waiters();
    first.await.expect("first");
    q1.await.expect("q1");
    q2.await.expect("q2");
    q3.await.expect("q3");
    assert_eq!(
        *log.lock(),
        vec![(String::from("init"), 1), (String::from("a+b+c"), 60)]
    );
    assert!(actors.shutdown(Duration::from_secs(1)).await);
}

// ---------------------------------------------------------------------------
// 6. Two-stage Hibernation + Sweeper Idle Eviction + ActorTimers (send_after)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum TimerEvent {
    ArmDebounce { key: u64, tag: &'static str },
    Fired { key: u64, tag: &'static str },
    Cancel { key: u64 },
}

impl TimerEvent {
    const fn key(&self) -> u64 {
        match *self {
            Self::ArmDebounce { key, .. } | Self::Fired { key, .. } | Self::Cancel { key } => key,
        }
    }
}

struct TimerPlugin;

impl Plugin<Vec<&'static str>, &'static str, (), TimerEvent> for TimerPlugin {
    fn handle(
        &self,
        ctx: Context<'_, Vec<&'static str>, (), TimerEvent>,
    ) -> impl Future<Output = Result<Change<Vec<&'static str>>, &'static str>> + Send {
        let timers = ActorTimers::<TimerEvent>::from_scope(ctx.scope_ref()).expect("timers seeded");
        let change = match *ctx.update {
            TimerEvent::ArmDebounce { key, tag } => {
                timers.send_after(
                    "debounce",
                    Duration::from_millis(200),
                    TimerEvent::Fired { key, tag },
                );
                Change::Handled
            }
            TimerEvent::Cancel { .. } => {
                timers.cancel("debounce");
                Change::Handled
            }
            TimerEvent::Fired { tag, .. } => {
                let mut next = ctx.session.clone();
                next.push(tag);
                Change::Set(next)
            }
        };
        ready(Ok(change))
    }
}

#[tokio::test(start_paused = true)]
async fn actor_timers_debounce_cancel_and_idle_eviction() {
    let actors = Registry::keyed(
        Bot::new(()).plugin(TimerPlugin),
        Vec::<&'static str>::new,
        |e: &TimerEvent| Some(e.key()),
    )
    .idle_timeout(Some(Duration::from_millis(500)))
    .start()
    .expect("start");

    // Arm timer "first", then replace with "second" at 120ms -> debounced timer replaces "first".
    actors
        .try_dispatch(TimerEvent::ArmDebounce {
            key: 1,
            tag: "first",
        })
        .expect("arm 1")
        .await
        .expect("ok");
    advance(Duration::from_millis(120)).await;
    yield_now().await;
    assert_eq!(actors.active_len(), 1);

    // Replace timer before 200ms fires.
    actors
        .try_dispatch(TimerEvent::ArmDebounce {
            key: 1,
            tag: "second",
        })
        .expect("arm 2")
        .await
        .expect("ok");

    // Wait for debounced timer to fire at +200ms.
    advance(Duration::from_millis(220)).await;
    for _ in 0..8 {
        yield_now().await;
    }
    assert_eq!(actors.session_latest(&1).as_deref(), Some(&vec!["second"]));

    // Arm timer "canceled" and cancel it explicitly before it fires.
    actors
        .try_dispatch(TimerEvent::ArmDebounce {
            key: 1,
            tag: "canceled",
        })
        .expect("arm cancel")
        .await
        .expect("ok");
    actors
        .try_dispatch(TimerEvent::Cancel { key: 1 })
        .expect("cancel")
        .await
        .expect("ok");
    advance(Duration::from_millis(250)).await;
    for _ in 0..8 {
        yield_now().await;
    }
    assert_eq!(actors.session_latest(&1).as_deref(), Some(&vec!["second"]));

    // After idle_timeout (500ms) + sweeper tick, idle actor is evicted cleanly.
    advance(Duration::from_millis(700)).await;
    for _ in 0..8 {
        yield_now().await;
    }
    assert_eq!(actors.len(), 0);
    assert!(actors.shutdown(Duration::from_secs(1)).await);
}

// ---------------------------------------------------------------------------
// 7. Live Introspection, Flight Recorder, Tap, Slow-turn Watchdog, Admin Patch/Reset/Inject
// ---------------------------------------------------------------------------

struct SlowEventSink {
    slow_events: Arc<AtomicUsize>,
}

impl TelemetrySink for SlowEventSink {
    fn on_event(&self, event: &RuntimeEvent) {
        if matches!(event, RuntimeEvent::TurnSlow { .. }) {
            self.slow_events.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[tokio::test(start_paused = true)]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end test covering flight recorder, taps, slow-turn watchdog, and admin mutations"
)]
async fn introspection_flight_recorder_tap_slow_watchdog_and_admin_mutations() {
    let slow_gate = Arc::new(Notify::new());
    let slow_entered = Arc::new(Notify::new());
    let program = Bot::new(()).plugin(AccountPlugin {
        slow_gate: Arc::clone(&slow_gate),
        slow_entered: Arc::clone(&slow_entered),
    });
    let actors = Registry::keyed(program, AccountState::default, |cmd: &AccountCmd| {
        Some(cmd.id())
    })
    .track_scene_stage::<AccountState>()
    .flight_recorder(16)
    .route_heatmap(true)
    .slow_turn_threshold(Duration::from_millis(50))
    .start()
    .expect("start");

    let slow_events = Arc::new(AtomicUsize::new(0));
    actors.add_sink(SlowEventSink {
        slow_events: Arc::clone(&slow_events),
    });

    // Targeted tap on key 10 with max_events = 3.
    let mut tap = actors.tap(
        10,
        TapLimits {
            ttl: Duration::from_secs(30),
            max_events: 3,
            buffer: 8,
        },
    );

    let _ = actors
        .ask(AccountCmd::SetStage {
            id: 10,
            stage: "ConfirmPayment",
        })
        .await
        .expect("stage");
    let _ = actors
        .ask(AccountCmd::Deposit { id: 10, amount: 42 })
        .await
        .expect("deposit");

    // Verify stage histogram & inspection.
    let stages = actors.stage_histogram();
    assert_eq!(stages.len(), 1);
    assert_eq!(stages[0].stage, "ConfirmPayment");
    assert_eq!(stages[0].count, 1);

    let info = actors.inspect_actor(&10).expect("inspected");
    assert_eq!(info.revision, 2);
    assert_eq!(info.turns_total, 2);
    assert_eq!(info.stage_name.as_deref(), Some("ConfirmPayment"));

    // Optimistic admin state patch: stale revision fails, matching revision succeeds!
    let conflict = actors
        .admin_patch_state(
            &10,
            Some(1),
            AccountState {
                balance: 999,
                stage: "Patched",
            },
        )
        .await
        .expect_err("stale rev");
    assert_eq!(
        conflict,
        AdminStateError::RevisionConflict {
            expected: 1,
            actual: 2
        }
    );

    let new_rev = actors
        .admin_patch_state(
            &10,
            Some(2),
            AccountState {
                balance: 500,
                stage: "Patched",
            },
        )
        .await
        .expect("patch ok");
    assert_eq!(new_rev, 3);
    assert_eq!(actors.session_latest(&10).expect("patched").balance, 500);

    // Tap should have received 3 events (2 turns + 1 admin edit) and closed automatically!
    let ev1 = tap.recv().await.expect("tap 1");
    let ev2 = tap.recv().await.expect("tap 2");
    let ev3 = tap.recv().await.expect("tap 3");
    assert_eq!(ev1.key, 10);
    assert_eq!(ev2.key, 10);
    assert!(ev3.record.admin_edit);
    assert!(tap.recv().await.is_none(), "tap cap closed stream");

    // Admin inject flags Flight Recorder record with `injected: true`.
    let injected_ticket = actors
        .admin_inject(AccountCmd::Deposit { id: 10, amount: 5 }, Priority::High)
        .expect("inject");
    assert_eq!(
        injected_ticket.await.expect("injected"),
        Outcome::ChangedAndReplied(505)
    );
    let history = actors.flight_recorder(&10).expect("recorder");
    assert!(history.last().expect("last").injected);

    // Slow-turn watchdog emits TurnSlow and stuck_turns detects the running actor.
    let slow_ticket = actors
        .try_dispatch(AccountCmd::SlowDeposit { id: 10, amount: 1 })
        .expect("slow");
    slow_entered.notified().await;
    advance(Duration::from_millis(80)).await;
    yield_now().await;
    assert_eq!(slow_events.load(Ordering::SeqCst), 1);

    slow_gate.notify_waiters();
    slow_ticket.await.expect("slow finished");

    // Admin reset restores default AccountState.
    let reset_rev = actors.admin_reset_state(&10, None).await.expect("reset ok");
    assert!(reset_rev > new_rev);
    assert_eq!(actors.session_latest(&10).expect("reset").balance, 0);

    // Admin evict removes actor immediately.
    assert!(actors.admin_evict(&10).await);
    assert_eq!(actors.inspect_actor(&10), None);
    assert!(actors.shutdown(Duration::from_secs(1)).await);
}

// ---------------------------------------------------------------------------
// 8. Unified Durable Runners (AggregateRunner + ProgramDurableRunner)
// ---------------------------------------------------------------------------

#[cfg(feature = "storage")]
mod durable_fixtures {
    use std::future::{Future, ready};

    use relega_core::bot::{Change, Context, Plugin};
    use relega_core::domain::Aggregate;
    use relega_storage::durable::OutboxSpec;
    use relega_tokio::OutboxCollector;
    use serde::{Deserialize, Serialize};

    #[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
    pub(super) struct CounterAgg {
        pub(super) value: i64,
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    pub(super) enum CounterCmd {
        Add(i64),
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    pub(super) struct AddedEvent(pub(super) i64);

    impl Aggregate for CounterAgg {
        type Command = CounterCmd;
        type Event = AddedEvent;
        type Rejection = &'static str;

        fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
            match *command {
                CounterCmd::Add(n) if n > 0 => Ok(AddedEvent(n)),
                CounterCmd::Add(_) => Err("must_be_positive"),
            }
        }

        fn evolve(&self, event: &Self::Event) -> Self {
            Self {
                value: self.value + event.0,
            }
        }
    }

    pub(super) struct DurablePlugin;

    impl Plugin<CounterAgg, &'static str, (), CounterCmd, i64> for DurablePlugin {
        fn handle(
            &self,
            ctx: Context<'_, CounterAgg, (), CounterCmd>,
        ) -> impl Future<Output = Result<Change<CounterAgg, i64>, &'static str>> + Send {
            let CounterCmd::Add(n) = *ctx.update;
            let collector = OutboxCollector::from_scope(ctx.scope_ref()).expect("collector");
            collector.record_effect(OutboxSpec {
                target: String::from("webhook:out"),
                payload: format!("prog:+{n}").into_bytes(),
                idempotent: true,
            });
            let next = CounterAgg {
                value: ctx.session.value + n,
            };
            let v = next.value;
            ready(Ok(Change::SetAndReply(next, v)))
        }
    }
}

#[cfg(feature = "storage")]
#[tokio::test]
async fn durable_aggregate_and_program_runners_commit_state_facts_and_outbox() {
    use durable_fixtures::{CounterAgg, CounterCmd, DurablePlugin};
    use relega_core::messaging::{AckStatus, DeliveryPolicy};
    use relega_storage::clock::SystemClock;
    use relega_storage::durable::{AdmitRequest, MemoryDurableHost, OutboxSpec};
    use relega_tokio::{AggregateRunner, DurableStep, ProgramDurableRunner};

    let host = Arc::new(MemoryDurableHost::new(SystemClock));
    host.claim_owner("counter:1", "worker-a", 1).expect("claim");
    let _ = host
        .admit(&AdmitRequest {
            address: String::from("counter:1"),
            receipt_key: String::from("r1"),
            codec: String::from("json"),
            payload: serde_json::to_vec(&CounterCmd::Add(10)).expect("json"),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .expect("admit 1");
    let _ = host
        .admit(&AdmitRequest {
            address: String::from("counter:1"),
            receipt_key: String::from("r2"),
            codec: String::from("json"),
            payload: serde_json::to_vec(&CounterCmd::Add(-5)).expect("json"),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .expect("admit 2");

    let runner =
        AggregateRunner::<_, CounterAgg>::json(Arc::clone(&host)).with_effects(|addr, seq, ev| {
            vec![OutboxSpec {
                target: format!("notify:{addr}"),
                payload: format!("seq={seq}:+{}", ev.0).into_bytes(),
                idempotent: true,
            }]
        });

    let steps = runner
        .drain_address("counter:1", "worker-a", 1, 10)
        .await
        .expect("drain");
    assert_eq!(
        steps,
        vec![
            DurableStep::Committed {
                seq: 1,
                status: AckStatus::Committed { seq: 1 },
            },
            DurableStep::Rejected { seq: 2 },
            DurableStep::Idle,
        ]
    );
    let outbox = host.outbox_for("counter:1");
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].payload, b"seq=1:+10");

    // ProgramDurableRunner with OutboxCollector.

    host.claim_owner("prog:1", "worker-a", 1)
        .expect("claim prog");
    let _ = host
        .admit(&AdmitRequest {
            address: String::from("prog:1"),
            receipt_key: String::from("p1"),
            codec: String::from("json"),
            payload: serde_json::to_vec(&CounterCmd::Add(7)).expect("json"),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .expect("admit p1");

    let prog_runner =
        ProgramDurableRunner::json(Arc::clone(&host), Bot::new(()).plugin(DurablePlugin));
    let step = prog_runner
        .step_address("prog:1", "worker-a", 1)
        .await
        .expect("step prog");
    assert_eq!(
        step,
        DurableStep::Committed {
            seq: 1,
            status: AckStatus::Committed { seq: 1 },
        }
    );
    let receipt = host.receipt("p1").expect("present");
    assert_eq!(receipt.cached_outcome.as_deref(), Some(b"7".as_slice()));
    let prog_outbox = host.outbox_for("prog:1");
    assert_eq!(prog_outbox.len(), 1);
    assert_eq!(prog_outbox[0].payload, b"prog:+7");
}
