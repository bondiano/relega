//! Integration tests for portable actor ergonomics (`#[actor]`, `DynActors`, `ActorCtx`,
//! `ActorSystem`, `TopicHub`, `DynDurableHost`, `DurableActors`, and `EntityExecutor`)
//! running with zero Telegram dependencies (`--no-default-features --features "storage,serde"`).

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use relega_core::bot::{Bot, Program};
use relega_core::domain::Aggregate;
use relega_macros::actor;
use relega_storage::{
    DynDurableHost, DynEntityExecutor, EntityExecutor, MemoryDurableHost, SubmitOutcome,
};
use relega_tokio::{
    ActorSystem, CloseReason, DurableActors, DurableActorsConfig, HealthStatus, Registry,
    StreamReplayPlan, TopicHub, TopicSubscriber,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};
use tokio::time::sleep;

#[derive(Clone, Debug, PartialEq, Eq)]
struct CounterErr(&'static str);

impl fmt::Display for CounterErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

struct CounterActor;

#[actor(
    key = String,
    state = u64,
    deps = (),
    error = CounterErr,
    vis = pub(crate)
)]
impl CounterActor {
    #[ask]
    fn get(&self, state: &u64) -> u64 {
        *state
    }

    #[ask(try)]
    fn add(&self, state: &mut u64, delta: u64) -> Result<u64, CounterErr> {
        if delta == 0 {
            return Err(CounterErr("zero delta"));
        }
        *state += delta;
        Ok(*state)
    }

    #[tell]
    fn bump_via_self(&self, ctx: &CounterActorCtx<'_>, delta: u64) {
        if let Some(me) = ctx.self_handle() {
            let _ = me.tell(CounterActorMsg {
                key: ctx.key().clone(),
                action: CounterActorAction::Add { delta },
            });
        }
    }
}

#[tokio::test]
async fn actor_macro_dyn_actors_actor_system_and_topic_hub() {
    let program = Bot::new(()).plugin(CounterActor);
    let dyn_actors = Registry::keyed(program, || 0_u64, CounterActor::route_key)
        .flight_recorder(16)
        .start()
        .expect("start counter registry")
        .erased();
    let counter = CounterActorRef::new(dyn_actors.clone());

    assert_eq!(counter.get("a".into()).await.expect("get"), 0);
    assert_eq!(counter.add("a".into(), 5).await.expect("add 5"), 5);
    assert!(counter.add("a".into(), 0).await.is_err());
    assert_eq!(counter.get("a".into()).await.expect("unchanged on err"), 5);

    counter.bump_via_self("a".into(), 7).expect("tell self");
    sleep(Duration::from_millis(20)).await;
    assert_eq!(counter.get("a".into()).await.expect("bumped"), 12);

    // TopicHub fan-out, slow consumer eviction, and user revocation.
    let hub: TopicHub<String, String, String> = TopicHub::new();
    let (tx_fast, mut rx_fast) = mpsc::channel(4);
    let (close_fast_tx, _close_fast_rx) = watch::channel(None);
    let guard_fast = hub.attach(
        "room1".into(),
        TopicSubscriber {
            conn_id: hub.next_conn_id(),
            user: "alice".into(),
            tx: tx_fast,
            close_tx: close_fast_tx,
        },
    );

    let (tx_slow, _rx_slow) = mpsc::channel(1);
    let (close_slow_tx, close_slow_rx) = watch::channel(None);
    let guard_slow = hub.attach(
        "room1".into(),
        TopicSubscriber {
            conn_id: hub.next_conn_id(),
            user: "bob".into(),
            tx: tx_slow,
            close_tx: close_slow_tx,
        },
    );

    hub.broadcast(&"room1".into(), &"m1".into());
    hub.broadcast(&"room1".into(), &"m2".into());
    assert_eq!(rx_fast.recv().await.as_deref(), Some("m1"));
    assert_eq!(rx_fast.recv().await.as_deref(), Some("m2"));
    assert_eq!(*close_slow_rx.borrow(), Some(CloseReason::SlowConsumer));

    // ActorSystem coordinates health, inspector, and shutdown across hub + actors.
    let system = ActorSystem::new();
    system
        .register("hub", hub.clone())
        .register("counters", dyn_actors);
    let health = system.health(Duration::from_secs(1)).await;
    assert_eq!(health.status, HealthStatus::Healthy);
    let snap = system.inspector_snapshot(8);
    assert_eq!(snap.registries.len(), 1);
    assert_eq!(snap.registries[0].name, "counters");

    drop(guard_fast);
    drop(guard_slow);
    assert!(system.shutdown(Duration::from_secs(2)).await);
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Ledger {
    total: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Deposit(u64);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Deposited {
    amount: u64,
    total: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum InvalidDeposit {
    Zero,
    Overflow,
}

impl Aggregate for Ledger {
    type Command = Deposit;
    type Event = Deposited;
    type Rejection = InvalidDeposit;

    fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
        if command.0 == 0 {
            return Err(InvalidDeposit::Zero);
        }
        Ok(Deposited {
            amount: command.0,
            total: self
                .total
                .checked_add(command.0)
                .ok_or(InvalidDeposit::Overflow)?,
        })
    }

    fn evolve(&self, event: &Self::Event) -> Self {
        Self { total: event.total }
    }
}

#[tokio::test]
async fn durable_actors_recompute_after_ownership_returns_to_cached_worker() {
    let host = DynDurableHost::new(MemoryDurableHost::default());
    let (commits, mut observed) = mpsc::unbounded_channel();
    let start = |id: &str| {
        let commits = commits.clone();
        DurableActors::<Ledger>::builder_default(host.clone())
            .config(DurableActorsConfig {
                worker_id: id.into(),
                ..Default::default()
            })
            .reply_extractor(|ev| Some(ev.total.to_string().into_bytes()))
            .on_committed(move |ctx| {
                commits
                    .send((ctx.seq(), ctx.state().total))
                    .expect("observe commit");
            })
            .start()
            .expect("start worker")
    };
    let a = start("worker-a");
    let b = start("worker-b");

    // A retains its original session while B takes ownership and commits a deposit.
    for (worker, cmd) in [(&a, "one"), (&b, "two"), (&a, "three")] {
        let result = worker
            .submit("acct", cmd, Deposit(1))
            .await
            .expect("submit");
        assert!(matches!(
            result,
            SubmitOutcome::Committed {
                duplicate: false,
                ..
            }
        ));
    }

    assert_eq!(a.read_state("acct").await.expect("snapshot").total, 3);
    let duplicate = b.submit("acct", "three", Deposit(1)).await.expect("retry");
    assert!(matches!(
        duplicate,
        SubmitOutcome::Committed {
            seq: 3,
            reply: Some(ref reply),
            duplicate: true,
            ..
        } if reply == b"3"
    ));
    // B still has 2 cached. This deposit only overflows on the current state (3).
    let refused = b
        .submit("acct", "overflow", Deposit(u64::MAX - 2))
        .await
        .expect("refusal");
    assert_eq!(
        refused,
        SubmitOutcome::Rejected {
            rejection: InvalidDeposit::Overflow
        }
    );
    assert_eq!(b.read_state("acct").await.expect("after refusal").total, 3);

    for seq in 1..=3 {
        assert_eq!(observed.try_recv().expect("commit hook"), (seq, seq));
    }
    assert!(observed.is_empty());
    let replay = a.plan_replay("sub", "acct", Some(0)).await.expect("replay");
    assert_eq!(
        replay,
        StreamReplayPlan::Replay {
            current_cursor: 3,
            events: (1..=3)
                .map(|total| (total, Deposited { amount: 1, total }))
                .collect(),
        }
    );
    let system = ActorSystem::new();
    system.register("a", a).register("b", b);
    assert!(system.shutdown(Duration::from_secs(2)).await);
}

#[tokio::test]
async fn durable_actors_dyn_host_entity_executor_replay_and_compaction() {
    let host = DynDurableHost::new(MemoryDurableHost::default());
    let actors = DurableActors::<Ledger>::builder_default(host)
        .namespace("ledger")
        .reply_extractor(|ev| Some(format!("total={}", ev.total).into_bytes()))
        .start()
        .expect("start durable actors");

    let exec: DynEntityExecutor<Ledger> = DynEntityExecutor::new(actors.clone());

    let c1 = exec
        .submit("acct-1", "cmd-1", Deposit(10))
        .await
        .expect("c1");
    assert!(matches!(
        c1,
        SubmitOutcome::Committed {
            seq: 1,
            cursor: Some(1),
            duplicate: false,
            ..
        }
    ));

    // Idempotent duplicate returns cached reply without re-executing.
    let dup = exec
        .submit("acct-1", "cmd-1", Deposit(10))
        .await
        .expect("dup");
    assert!(matches!(
        dup,
        SubmitOutcome::Committed {
            seq: 1,
            duplicate: true,
            reply: Some(ref b),
            ..
        } if b == b"total=10"
    ));

    // Conflict on mutated payload under same command_id.
    let conflict = exec
        .submit("acct-1", "cmd-1", Deposit(99))
        .await
        .expect("conflict");
    assert_eq!(conflict, SubmitOutcome::Conflict);

    // Domain refusal clears inbox without mutating state.
    let rej = exec
        .submit("acct-1", "cmd-2", Deposit(0))
        .await
        .expect("rej");
    assert_eq!(
        rej,
        SubmitOutcome::Rejected {
            rejection: InvalidDeposit::Zero
        }
    );

    let c3 = exec
        .submit("acct-1", "cmd-3", Deposit(25))
        .await
        .expect("c3");
    assert!(matches!(
        c3,
        SubmitOutcome::Committed {
            event: Some(Deposited { total: 35, .. }),
            ..
        }
    ));

    assert_eq!(exec.read_state("acct-1").await.expect("read").total, 35);
    assert_eq!(actors.list_keys().await.expect("list"), vec!["acct-1"]);

    // Replay & verified 2-phase compaction gap.
    let plan = actors
        .plan_replay("sub-a", "acct-1", Some(1))
        .await
        .expect("replay");
    assert!(matches!(plan, StreamReplayPlan::Replay { ref events, .. } if events.len() == 1));

    actors.compact_stream("acct-1", 2).await.expect("compact");
    let gap = actors
        .plan_replay("sub-a", "acct-1", Some(0))
        .await
        .expect("gap");
    assert!(matches!(gap, StreamReplayPlan::Gap { .. }));

    let sys = ActorSystem::new();
    sys.register("ledger", actors);
    assert!(Arc::new(sys).shutdown(Duration::from_secs(2)).await);
}
