//! Integration tests for `PollingAckMode` (`OnCompleteBarrier`, `InMemoryPipelined`,
//! `DurablePipelined`), contiguous `completed_offset` tracking, semaphore concurrency caps,
//! mailbox backpressure, pipelined zero-interval fetch overlap, graceful drain, and
//! crash/replay durable deduplication.

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::pending;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_core::messaging::DeliveryPolicy;
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableError, EffectStatus, MemoryDurableHost, OutboxSpec,
    ReconcileAction, TurnCommit, TurnCommitKind,
};
use relega_telegram_client::Execute;
use relega_telegram_client::model::Update;
use relega_telegram_client::requests::GetUpdates;
use relega_testing::factory::Factory;
use relega_tokio::{
    AckBoundary, ConfigError, DurableIngress, IngressAdmission, IngressFuture, PollError, Polling,
    PollingAckMode, Registry, Retry, SecretToken, Status, WebhookConfig, WebhookHandle,
    WebhookIngress, by_chat,
};
use tokio::pin;
use tokio::sync::{Notify, mpsc};
use tokio::task::{spawn, yield_now};
use tokio::time::{Instant, advance, timeout};

const LIMIT: Duration = Duration::from_secs(3);

fn msg(chat_id: i64, update_id: i64) -> Update {
    Factory {
        chat_id,
        user_id: chat_id,
        ..Factory::default()
    }
    .text(update_id, format!("msg-{update_id}"))
}

struct RecordedRequest {
    request: GetUpdates,
    at: Instant,
}

struct ScriptedFeed {
    batches: Mutex<VecDeque<Vec<Update>>>,
    requests: mpsc::UnboundedSender<RecordedRequest>,
}

impl ScriptedFeed {
    fn new(
        batches: impl IntoIterator<Item = Vec<Update>>,
    ) -> (Self, mpsc::UnboundedReceiver<RecordedRequest>) {
        let (requests, rx) = mpsc::unbounded_channel();
        (
            Self {
                batches: Mutex::new(batches.into_iter().collect()),
                requests,
            },
            rx,
        )
    }
}

impl Execute<GetUpdates> for ScriptedFeed {
    type Error = &'static str;

    async fn execute(&self, request: GetUpdates) -> Result<Vec<Update>, Self::Error> {
        let _ = self.requests.send(RecordedRequest {
            request,
            at: Instant::now(),
        });
        let next = self.batches.lock().expect("scripted batches").pop_front();
        match next {
            Some(batch) => Ok(batch),
            None => pending().await,
        }
    }
}

/// Per-update gate controller allowing deterministic out-of-order turn completion
/// while measuring live and peak concurrency.
#[derive(Clone, Default)]
struct TurnController {
    gates: Arc<Mutex<HashMap<i64, Arc<Notify>>>>,
    released: Arc<Mutex<HashSet<i64>>>,
    started_tx: Arc<Mutex<Option<mpsc::UnboundedSender<i64>>>>,
    finished: Arc<Mutex<Vec<i64>>>,
    active: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
}

impl TurnController {
    fn with_started_channel() -> (Self, mpsc::UnboundedReceiver<i64>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let ctrl = Self {
            started_tx: Arc::new(Mutex::new(Some(tx))),
            ..Self::default()
        };
        (ctrl, rx)
    }

    fn gate(&self, update_id: i64) {
        self.gates
            .lock()
            .expect("gates")
            .insert(update_id, Arc::new(Notify::new()));
    }

    fn release(&self, update_id: i64) {
        self.released.lock().expect("released").insert(update_id);
        if let Some(notify) = self.gates.lock().expect("gates").get(&update_id).cloned() {
            notify.notify_waiters();
        }
    }

    fn peak_concurrency(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    fn finished_ids(&self) -> Vec<i64> {
        self.finished.lock().expect("finished").clone()
    }
}

struct GatedPlugin {
    ctrl: TurnController,
}

impl Plugin<(), (), ()> for GatedPlugin {
    async fn handle(&self, ctx: Context<'_, (), ()>) -> Result<Change<()>, ()> {
        let id = ctx.update.update_id;
        let now_active = self.ctrl.active.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.ctrl.peak.fetch_max(now_active, Ordering::SeqCst);
        if let Some(tx) = self.ctrl.started_tx.lock().expect("started_tx").as_ref() {
            let _ = tx.send(id);
        }
        let gate = self.ctrl.gates.lock().expect("gates").get(&id).cloned();
        if let Some(notify) = gate {
            loop {
                let notified = notify.notified();
                pin!(notified);
                notified.as_mut().enable();
                if self.ctrl.released.lock().expect("released").contains(&id) {
                    break;
                }
                notified.await;
            }
        }
        self.ctrl.finished.lock().expect("finished").push(id);
        self.ctrl.active.fetch_sub(1, Ordering::SeqCst);
        Ok(Change::Handled)
    }
}

#[derive(Clone, Default)]
struct MemoryDurableIngress {
    receipts: Arc<Mutex<HashSet<i64>>>,
    admit_calls: Arc<Mutex<Vec<i64>>>,
    confirmed_history: Arc<Mutex<Vec<i64>>>,
    confirmed: Arc<AtomicI64>,
}

impl MemoryDurableIngress {
    fn confirmed_offset(&self) -> i64 {
        self.confirmed.load(Ordering::SeqCst)
    }

    fn receipts_snapshot(&self) -> HashSet<i64> {
        self.receipts.lock().expect("receipts").clone()
    }
}

impl DurableIngress for MemoryDurableIngress {
    fn admit<'a>(
        &'a self,
        update: &'a Update,
    ) -> IngressFuture<'a, Result<IngressAdmission, String>> {
        let id = update.update_id;
        self.admit_calls.lock().expect("admit_calls").push(id);
        let inserted = self.receipts.lock().expect("receipts").insert(id);
        Box::pin(async move {
            if inserted {
                Ok(IngressAdmission::Accepted)
            } else {
                Ok(IngressAdmission::Duplicate)
            }
        })
    }

    fn confirm_offset(&self, next_offset: i64) -> IngressFuture<'_, Result<(), String>> {
        self.confirmed.store(next_offset, Ordering::SeqCst);
        self.confirmed_history
            .lock()
            .expect("confirmed_history")
            .push(next_offset);
        Box::pin(async { Ok(()) })
    }

    fn blocking_key(&self, update: &Update) -> Option<String> {
        by_chat(update).map(|k| format!("chat:{k:?}"))
    }
}

async fn recv_item<T>(rx: &mut mpsc::UnboundedReceiver<T>) -> T {
    timeout(LIMIT, rx.recv())
        .await
        .expect("timed out waiting for event")
        .expect("channel closed")
}

#[tokio::test(start_paused = true)]
async fn on_complete_barrier_waits_for_slow_batch_before_advancing_offset() {
    let (ctrl, mut started) = TurnController::with_started_channel();
    ctrl.gate(10);
    let bot = Bot::new(()).plugin(GatedPlugin { ctrl: ctrl.clone() });
    let actors = Registry::new(bot, || ())
        .session_key(by_chat)
        .start()
        .expect("actors");

    let (feed, mut polls) = ScriptedFeed::new([vec![msg(1, 10), msg(2, 11)], vec![msg(3, 12)]]);
    // Default ack_mode MUST be PollingAckMode::OnCompleteBarrier.
    assert_eq!(PollingAckMode::default(), PollingAckMode::OnCompleteBarrier);
    let mut running = Polling::from_updates(feed, actors, |_| Retry::Stop)
        .offset(10)
        .start()
        .expect("poller");

    let first_poll = recv_item(&mut polls).await;
    assert_eq!(first_poll.request.offset, Some(10));

    // Both updates start; 11 finishes immediately while 10 remains blocked.
    let mut seen = HashSet::new();
    seen.insert(recv_item(&mut started).await);
    seen.insert(recv_item(&mut started).await);
    assert_eq!(seen, HashSet::from([10, 11]));

    for _ in 0..8 {
        yield_now().await;
    }
    assert_eq!(ctrl.finished_ids(), vec![11]);
    assert_eq!(
        running.offset(),
        10,
        "OnCompleteBarrier must NOT advance offset while update 10 is still running"
    );
    assert_eq!(running.completed_offset(), 10);
    assert_eq!(running.in_flight(), 1);

    // Even after virtual time advances, NO second getUpdates is sent until 10 completes.
    advance(Duration::from_secs(5)).await;
    yield_now().await;
    assert!(
        polls.try_recv().is_err(),
        "must not fetch batch 2 while batch 1 is incomplete"
    );

    // Complete 10 -> offset and completed_offset advance to 12, then batch 2 is fetched.
    ctrl.release(10);
    let second_poll = recv_item(&mut polls).await;
    assert_eq!(second_poll.request.offset, Some(12));
    assert_eq!(recv_item(&mut started).await, 12);

    let mut progress = running.subscribe();
    timeout(LIMIT, progress.wait_for(|p| p.offset == 13))
        .await
        .expect("batch 2 completes")
        .expect("progress watch");
    assert_eq!(running.offset(), 13);
    assert_eq!(running.completed_offset(), 13);
    assert_eq!(running.in_flight(), 0);

    running.stop();
    running.wait().await.expect("clean stop");
    assert_eq!(running.status(), Status::Stopped);
}

#[tokio::test(start_paused = true)]
async fn completed_offset_advances_strictly_across_contiguous_prefix_out_of_order() {
    let (ctrl, mut started) = TurnController::with_started_channel();
    for id in [10, 12, 13, 15] {
        ctrl.gate(id);
    }
    let bot = Bot::new(()).plugin(GatedPlugin { ctrl: ctrl.clone() });
    let actors = Registry::new(bot, || ())
        .session_key(by_chat)
        .start()
        .expect("actors");

    // Batch 1 has gap (11 missing), Batch 2 overlaps with Batch 1 (14 missing).
    let (feed, mut polls) =
        ScriptedFeed::new([vec![msg(1, 10), msg(2, 12), msg(3, 13)], vec![msg(4, 15)]]);
    let mut running = Polling::from_updates(feed, actors, |_| Retry::Stop)
        .offset(10)
        .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight: 8 })
        .start()
        .expect("poller");
    let mut progress = running.subscribe();

    assert_eq!(recv_item(&mut polls).await.request.offset, Some(10));
    assert_eq!(recv_item(&mut polls).await.request.offset, Some(14));
    assert_eq!(recv_item(&mut polls).await.request.offset, Some(16));

    let mut seen = HashSet::new();
    for _ in 0..4 {
        seen.insert(recv_item(&mut started).await);
    }
    assert_eq!(seen, HashSet::from([10, 12, 13, 15]));
    assert_eq!(running.offset(), 16);
    assert_eq!(running.completed_offset(), 10);
    assert_eq!(running.in_flight(), 4);

    // Finish 15 (batch 2), then 13, then 12 -> watermark MUST stay at 10!
    ctrl.release(15);
    timeout(LIMIT, progress.wait_for(|p| p.in_flight == 3))
        .await
        .expect("15 finished")
        .expect("watch");
    assert_eq!(running.completed_offset(), 10);

    ctrl.release(13);
    timeout(LIMIT, progress.wait_for(|p| p.in_flight == 2))
        .await
        .expect("13 finished")
        .expect("watch");
    assert_eq!(running.completed_offset(), 10);

    ctrl.release(12);
    timeout(LIMIT, progress.wait_for(|p| p.in_flight == 1))
        .await
        .expect("12 finished")
        .expect("watch");
    assert_eq!(running.completed_offset(), 10);

    // Finish 10 -> contiguous completed prefix collapses all the way to 16!
    ctrl.release(10);
    timeout(
        LIMIT,
        progress.wait_for(|p| p.completed_offset == 16 && p.in_flight == 0),
    )
    .await
    .expect("prefix collapsed to 16")
    .expect("watch");
    assert_eq!(running.offset(), 16);
    assert_eq!(running.completed_offset(), 16);
    assert_eq!(running.in_flight(), 0);

    running.stop();
    running.wait().await.expect("clean stop");
}

#[tokio::test(start_paused = true)]
async fn in_memory_pipelined_overlaps_batch_fetch_without_default_interval_sleep() {
    let (ctrl, mut started) = TurnController::with_started_channel();
    for id in [10, 11, 12] {
        ctrl.gate(id);
    }
    let bot = Bot::new(()).plugin(GatedPlugin { ctrl: ctrl.clone() });
    let actors = Registry::new(bot, || ())
        .session_key(by_chat)
        .start()
        .expect("actors");

    // Batch 1 (non-empty), Batch 2 (non-empty), Batch 3 (empty -> MUST sleep default 10ms!).
    let (feed, mut polls) =
        ScriptedFeed::new([vec![msg(1, 10), msg(2, 11)], vec![msg(3, 12)], vec![]]);
    let mut running = Polling::from_updates(feed, actors, |_| Retry::Stop)
        .offset(10)
        .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight: 4 })
        .start()
        .expect("poller");

    let p1 = recv_item(&mut polls).await;
    let p2 = recv_item(&mut polls).await;
    let p3 = recv_item(&mut polls).await;
    assert_eq!(p1.request.offset, Some(10));
    assert_eq!(p2.request.offset, Some(12));
    assert_eq!(p3.request.offset, Some(13));

    // Non-empty batches MUST NOT incur the default 10ms sleep in pipelined mode!
    assert_eq!(
        p2.at.duration_since(p1.at),
        Duration::ZERO,
        "batch 2 fetch must overlap immediately without 10ms sleep"
    );
    assert_eq!(
        p3.at.duration_since(p2.at),
        Duration::ZERO,
        "batch 3 fetch after non-empty batch 2 must also avoid 10ms sleep"
    );

    // All 3 turns from overlapping batches 1 and 2 run concurrently!
    let mut seen = HashSet::new();
    for _ in 0..3 {
        seen.insert(recv_item(&mut started).await);
    }
    assert_eq!(seen, HashSet::from([10, 11, 12]));
    assert_eq!(ctrl.peak_concurrency(), 3);

    // After empty batch 3, the next poll MUST wait the default 10ms interval.
    for _ in 0..8 {
        yield_now().await;
    }
    assert!(
        polls.try_recv().is_err(),
        "empty batch must sleep default 10ms interval"
    );
    advance(Duration::from_millis(10)).await;
    let p4 = recv_item(&mut polls).await;
    assert_eq!(p4.at.duration_since(p3.at), Duration::from_millis(10));

    for id in [10, 11, 12] {
        ctrl.release(id);
    }
    running.stop();
    running.wait().await.expect("clean stop");

    // Explicit `.interval(50ms)` MUST still be honored even on non-empty batches.
    let bot2 = Bot::new(()).plugin(GatedPlugin {
        ctrl: TurnController::default(),
    });
    let actors2 = Registry::new(bot2, || ())
        .session_key(by_chat)
        .start()
        .expect("actors2");
    let (feed2, mut polls2) = ScriptedFeed::new([vec![msg(1, 20)], vec![msg(2, 21)]]);
    let mut running2 = Polling::from_updates(feed2, actors2, |_| Retry::Stop)
        .offset(20)
        .interval(Duration::from_millis(50))
        .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight: 4 })
        .start()
        .expect("poller2");
    let q1 = recv_item(&mut polls2).await;
    for _ in 0..8 {
        yield_now().await;
    }
    assert!(
        polls2.try_recv().is_err(),
        "explicit .interval() must pause before batch 2"
    );
    advance(Duration::from_millis(50)).await;
    let q2 = recv_item(&mut polls2).await;
    assert_eq!(q2.at.duration_since(q1.at), Duration::from_millis(50));
    running2.stop();
    running2.wait().await.expect("clean stop 2");
}

#[tokio::test(start_paused = true)]
async fn in_memory_pipelined_enforces_max_in_flight_cap() {
    // Sub-case A: across overlapping batches.
    let (ctrl, mut started) = TurnController::with_started_channel();
    for id in [10, 11, 12, 13] {
        ctrl.gate(id);
    }
    let bot = Bot::new(()).plugin(GatedPlugin { ctrl: ctrl.clone() });
    let actors = Registry::new(bot, || ())
        .session_key(by_chat)
        .max_in_flight(64)
        .start()
        .expect("actors");

    let (feed, mut polls) = ScriptedFeed::new([
        vec![msg(1, 10)],
        vec![msg(2, 11)],
        vec![msg(3, 12)],
        vec![msg(4, 13)],
    ]);
    let mut running = Polling::from_updates(feed, actors, |_| Retry::Stop)
        .offset(10)
        .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight: 2 })
        .start()
        .expect("poller");

    let p1 = recv_item(&mut polls).await;
    assert_eq!(p1.request.limit, Some(2));
    assert_eq!(recv_item(&mut started).await, 10);

    // 1 permit left -> batch 2 fetched immediately with limit=1!
    let p2 = recv_item(&mut polls).await;
    assert_eq!(p2.request.offset, Some(11));
    assert_eq!(p2.request.limit, Some(1));
    assert_eq!(recv_item(&mut started).await, 11);

    // 0 permits left -> batch 3 MUST NOT be fetched while 10 & 11 are active!
    for _ in 0..8 {
        yield_now().await;
    }
    assert_eq!(running.in_flight(), 2);
    assert!(
        polls.try_recv().is_err(),
        "must not fetch batch 3 when max_in_flight == 2 permits are all held"
    );

    // Releasing 10 frees 1 permit -> batch 3 starts immediately, peak stays <= 2!
    ctrl.release(10);
    let p3 = recv_item(&mut polls).await;
    assert_eq!(p3.request.offset, Some(12));
    assert_eq!(recv_item(&mut started).await, 12);
    assert_eq!(ctrl.peak_concurrency(), 2);

    // Release remaining turns.
    ctrl.release(11);
    let p4 = recv_item(&mut polls).await;
    assert_eq!(p4.request.offset, Some(13));
    assert_eq!(recv_item(&mut started).await, 13);
    ctrl.release(12);
    ctrl.release(13);

    let mut progress = running.subscribe();
    timeout(
        LIMIT,
        progress.wait_for(|p| p.completed_offset == 14 && p.in_flight == 0),
    )
    .await
    .expect("all 4 finished")
    .expect("watch");
    assert_eq!(ctrl.peak_concurrency(), 2);

    running.stop();
    running.wait().await.expect("clean stop");
}

#[tokio::test(start_paused = true)]
async fn in_memory_pipelined_enforces_max_in_flight_cap_within_oversized_batch() {
    let (ctrl2, mut started2) = TurnController::with_started_channel();
    for id in 20..25 {
        ctrl2.gate(id);
    }
    let bot2 = Bot::new(()).plugin(GatedPlugin {
        ctrl: ctrl2.clone(),
    });
    let actors2 = Registry::new(bot2, || ())
        .session_key(by_chat)
        .max_in_flight(64)
        .start()
        .expect("actors2");
    let (feed2, _polls2) = ScriptedFeed::new([vec![
        msg(1, 20),
        msg(2, 21),
        msg(3, 22),
        msg(4, 23),
        msg(5, 24),
    ]]);
    let mut running2 = Polling::from_updates(feed2, actors2, |_| Retry::Stop)
        .offset(20)
        .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight: 2 })
        .start()
        .expect("poller2");

    let first = recv_item(&mut started2).await;
    let second = recv_item(&mut started2).await;
    for _ in 0..8 {
        yield_now().await;
    }
    assert!(
        started2.try_recv().is_err(),
        "3rd turn must not start while 2 permits are held"
    );
    assert_eq!(ctrl2.peak_concurrency(), 2);

    ctrl2.release(first);
    let third = recv_item(&mut started2).await;
    assert_eq!(ctrl2.peak_concurrency(), 2);
    ctrl2.release(second);
    let fourth = recv_item(&mut started2).await;
    assert_eq!(ctrl2.peak_concurrency(), 2);
    ctrl2.release(third);
    let fifth = recv_item(&mut started2).await;
    assert_eq!(ctrl2.peak_concurrency(), 2);
    ctrl2.release(fourth);
    ctrl2.release(fifth);

    let mut progress2 = running2.subscribe();
    timeout(
        LIMIT,
        progress2.wait_for(|p| p.completed_offset == 25 && p.in_flight == 0),
    )
    .await
    .expect("oversized batch finished")
    .expect("watch");
    assert_eq!(ctrl2.peak_concurrency(), 2);

    running2.stop();
    running2.wait().await.expect("clean stop 2");
}

#[tokio::test(start_paused = true)]
async fn in_memory_pipelined_backpressures_full_mailbox_preserving_per_key_fifo() {
    let (ctrl, mut started) = TurnController::with_started_channel();
    ctrl.gate(30);
    let bot = Bot::new(()).plugin(GatedPlugin { ctrl: ctrl.clone() });
    let actors = Registry::new(bot, || ())
        .session_key(by_chat)
        .mailbox_capacity(1)
        .max_in_flight(16)
        .start()
        .expect("actors");

    // Chat 1 receives 30 (active), 31 (mailbox slot 1), 32 (Full!), 34 (blocked behind 32);
    // Chat 2 receives 33 (admits immediately without stalling behind Chat 1!).
    let (feed, mut polls) = ScriptedFeed::new([vec![
        msg(1, 30),
        msg(1, 31),
        msg(1, 32),
        msg(2, 33),
        msg(1, 34),
    ]]);
    let mut running = Polling::from_updates(feed, actors, |_| Retry::Stop)
        .offset(30)
        .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight: 8 })
        .start()
        .expect("poller");

    assert_eq!(recv_item(&mut polls).await.request.offset, Some(30));
    let mut initial = HashSet::new();
    initial.insert(recv_item(&mut started).await);
    initial.insert(recv_item(&mut started).await);
    assert_eq!(initial, HashSet::from([30, 33]));

    for _ in 0..8 {
        yield_now().await;
    }
    // 30 and 31 admitted -> offset is 32 (MUST NOT skip 32!).
    // 33 completed on chat 2, but completed_offset stays 30 until 30 finishes.
    assert_eq!(running.offset(), 32);
    assert_eq!(running.completed_offset(), 30);
    assert_eq!(ctrl.finished_ids(), vec![33]);

    // Release 30 -> 31, 32, 34 drain in exact FIFO order for chat 1!
    ctrl.release(30);
    let mut progress = running.subscribe();
    timeout(
        LIMIT,
        progress.wait_for(|p| p.offset == 35 && p.completed_offset == 35 && p.in_flight == 0),
    )
    .await
    .expect("all updates drained")
    .expect("watch");

    let chat1_order: Vec<i64> = ctrl
        .finished_ids()
        .into_iter()
        .filter(|&id| id != 33)
        .collect();
    assert_eq!(chat1_order, vec![30, 31, 32, 34]);
    assert_eq!(recv_item(&mut polls).await.request.offset, Some(35));

    running.stop();
    running.wait().await.expect("clean stop");
}

#[tokio::test(start_paused = true)]
async fn in_memory_pipelined_drains_all_in_flight_turns_on_stop_and_reports_timeout() {
    // Sub-case A: graceful drain finishes every in-flight turn.
    let (ctrl, mut started) = TurnController::with_started_channel();
    for id in [40, 41, 42] {
        ctrl.gate(id);
    }
    let bot = Bot::new(()).plugin(GatedPlugin { ctrl: ctrl.clone() });
    let actors = Registry::new(bot, || ())
        .session_key(by_chat)
        .start()
        .expect("actors");
    let (feed, _polls) = ScriptedFeed::new([vec![msg(1, 40), msg(2, 41)], vec![msg(3, 42)]]);
    let mut running = Polling::from_updates(feed, actors, |_| Retry::Stop)
        .offset(40)
        .shutdown_timeout(Duration::from_secs(5))
        .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight: 4 })
        .start()
        .expect("poller");

    for _ in 0..3 {
        let _ = recv_item(&mut started).await;
    }
    assert_eq!(running.offset(), 43);
    assert_eq!(running.in_flight(), 3);
    assert_eq!(running.completed_offset(), 40);

    running.stop();
    // Release turns after stop() was signalled -> shutdown drains them all cleanly.
    let ctrl_release = ctrl.clone();
    let releaser = spawn(async move {
        advance(Duration::from_millis(20)).await;
        for id in [40, 41, 42] {
            ctrl_release.release(id);
        }
    });
    running.wait().await.expect("graceful drain");
    releaser.await.expect("releaser");

    assert_eq!(running.status(), Status::Stopped);
    assert_eq!(running.in_flight(), 0);
    assert_eq!(running.completed_offset(), 43);
    let mut finished = ctrl.finished_ids();
    finished.sort_unstable();
    assert_eq!(finished, vec![40, 41, 42]);
}

#[tokio::test(start_paused = true)]
async fn in_memory_pipelined_drain_timeout_does_not_advance_completed_offset() {
    let (ctrl_stuck, mut started_stuck) = TurnController::with_started_channel();
    ctrl_stuck.gate(50);
    let bot_stuck = Bot::new(()).plugin(GatedPlugin {
        ctrl: ctrl_stuck.clone(),
    });
    let actors_stuck = Registry::new(bot_stuck, || ())
        .session_key(by_chat)
        .start()
        .expect("actors_stuck");
    let (feed_stuck, _polls_stuck) = ScriptedFeed::new([vec![msg(1, 50), msg(2, 51)]]);
    let mut running_stuck = Polling::from_updates(feed_stuck, actors_stuck, |_| Retry::Stop)
        .offset(50)
        .shutdown_timeout(Duration::from_millis(50))
        .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight: 4 })
        .start()
        .expect("poller_stuck");

    let mut seen = HashSet::new();
    seen.insert(recv_item(&mut started_stuck).await);
    seen.insert(recv_item(&mut started_stuck).await);
    assert_eq!(seen, HashSet::from([50, 51]));
    assert_eq!(running_stuck.offset(), 52);

    running_stuck.stop();
    let err = running_stuck.wait().await.expect_err("must drain timeout");
    assert!(matches!(err, PollError::DrainTimeout));
    assert_eq!(running_stuck.status(), Status::Failed);
    assert_eq!(running_stuck.in_flight(), 0);
    assert_eq!(
        running_stuck.completed_offset(),
        50,
        "completed_offset must NOT advance past aborted turn 50"
    );
}

#[tokio::test(start_paused = true)]
async fn validation_rejects_invalid_ack_modes_synchronously() {
    let actors = Registry::new(Bot::<(), (), _>::new(()), || ())
        .start()
        .expect("actors");

    // DurablePipelined without durable_ingress or cluster_ingress fails with ConfigError.
    let (feed1, mut polls1) = ScriptedFeed::new([]);
    let err = Polling::from_updates(feed1, actors.clone(), |_| Retry::Stop)
        .ack_mode(PollingAckMode::DurablePipelined { max_in_flight: 4 })
        .start()
        .err()
        .expect("DurablePipelined requires durable ingress");
    assert_eq!(err, ConfigError::DurablePipelinedRequiresIngress);
    let poll_err: PollError<&'static str> = err.into();
    assert!(matches!(
        poll_err,
        PollError::Config(ConfigError::DurablePipelinedRequiresIngress)
    ));
    assert!(polls1.try_recv().is_err());

    // DurablePipelined with max_in_flight == 0 fails with ConfigError::Capacity.
    let (feed2, mut polls2) = ScriptedFeed::new([]);
    let err2 = Polling::from_updates(feed2, actors.clone(), |_| Retry::Stop)
        .durable_ingress(MemoryDurableIngress::default())
        .ack_mode(PollingAckMode::DurablePipelined { max_in_flight: 0 })
        .start()
        .err()
        .expect("max_in_flight == 0 must fail");
    assert_eq!(err2, ConfigError::Capacity("max_in_flight"));
    assert!(polls2.try_recv().is_err());

    // InMemoryPipelined with max_in_flight == 0 fails with ConfigError::Capacity.
    let (feed3, mut polls3) = ScriptedFeed::new([]);
    let err3 = Polling::from_updates(feed3, actors, |_| Retry::Stop)
        .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight: 0 })
        .start()
        .err()
        .expect("max_in_flight == 0 must fail");
    assert_eq!(err3, ConfigError::Capacity("max_in_flight"));
    assert!(polls3.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn durable_pipelined_confirms_after_admit_bounds_concurrency_and_tracks_watermark() {
    let store = MemoryDurableIngress::default();
    let (ctrl1, mut started1) = TurnController::with_started_channel();
    for id in [100, 101, 102, 103] {
        ctrl1.gate(id);
    }
    let bot1 = Bot::new(()).plugin(GatedPlugin {
        ctrl: ctrl1.clone(),
    });
    let actors1 = Registry::new(bot1, || ())
        .session_key(by_chat)
        .start()
        .expect("actors1");
    let (feed1, mut polls1) = ScriptedFeed::new([
        vec![msg(1, 100), msg(2, 101)],
        vec![msg(3, 102)],
        vec![msg(4, 103)],
    ]);
    let mut running1 = Polling::from_updates(feed1, actors1, |_| Retry::Stop)
        .offset(100)
        .durable_ingress(store.clone())
        .ack_mode(PollingAckMode::DurablePipelined { max_in_flight: 3 })
        .start()
        .expect("poller1");
    let mut progress1 = running1.subscribe();

    let p1 = recv_item(&mut polls1).await;
    let p2 = recv_item(&mut polls1).await;
    assert_eq!(p1.request.offset, Some(100));
    assert_eq!(p2.request.offset, Some(102));
    assert_eq!(
        p2.at.duration_since(p1.at),
        Duration::ZERO,
        "DurablePipelined must overlap batch 2 without 10ms sleep"
    );

    let mut seen = HashSet::new();
    for _ in 0..3 {
        seen.insert(recv_item(&mut started1).await);
    }
    assert_eq!(seen, HashSet::from([100, 101, 102]));
    for _ in 0..8 {
        yield_now().await;
    }

    assert_eq!(store.confirmed_offset(), 103);
    assert_eq!(running1.offset(), 103);
    assert_eq!(running1.completed_offset(), 100);
    assert_eq!(running1.in_flight(), 3);
    assert_eq!(ctrl1.peak_concurrency(), 3);
    assert!(
        polls1.try_recv().is_err(),
        "batch 3 must wait while max_in_flight == 3 permits are held"
    );

    ctrl1.release(102);
    let p3 = recv_item(&mut polls1).await;
    assert_eq!(p3.request.offset, Some(103));
    assert_eq!(recv_item(&mut started1).await, 103);
    assert_eq!(ctrl1.peak_concurrency(), 3);
    assert_eq!(running1.completed_offset(), 100);

    ctrl1.release(101);
    timeout(LIMIT, progress1.wait_for(|p| p.in_flight == 2))
        .await
        .expect("101 finished")
        .expect("watch");
    assert_eq!(running1.completed_offset(), 100);

    ctrl1.release(100);
    timeout(LIMIT, progress1.wait_for(|p| p.completed_offset == 103))
        .await
        .expect("watermark advanced to 103")
        .expect("watch");
    assert_eq!(running1.in_flight(), 1);

    ctrl1.release(103);
    timeout(
        LIMIT,
        progress1.wait_for(|p| p.completed_offset == 104 && p.in_flight == 0),
    )
    .await
    .expect("all 4 finished")
    .expect("watch");
    assert_eq!(store.confirmed_offset(), 104);
    assert_eq!(
        store.receipts_snapshot(),
        HashSet::from([100, 101, 102, 103])
    );

    running1.stop();
    running1.wait().await.expect("run 1 stopped");
}

#[tokio::test(start_paused = true)]
async fn durable_pipelined_crash_replay_deduplicates_persisted_receipts() {
    let store = MemoryDurableIngress::default();

    // Run 1 processes updates 100..=103 and persists receipts.
    let ctrl1 = TurnController::default();
    let bot1 = Bot::new(()).plugin(GatedPlugin {
        ctrl: ctrl1.clone(),
    });
    let actors1 = Registry::new(bot1, || ())
        .session_key(by_chat)
        .start()
        .expect("actors1");
    let (feed1, _polls1) =
        ScriptedFeed::new([vec![msg(1, 100), msg(2, 101), msg(3, 102), msg(4, 103)]]);
    let mut running1 = Polling::from_updates(feed1, actors1, |_| Retry::Stop)
        .offset(100)
        .durable_ingress(store.clone())
        .ack_mode(PollingAckMode::DurablePipelined { max_in_flight: 3 })
        .start()
        .expect("poller1");
    let mut progress1 = running1.subscribe();
    timeout(
        LIMIT,
        progress1.wait_for(|p| p.completed_offset == 104 && p.in_flight == 0),
    )
    .await
    .expect("run 1 completed")
    .expect("watch");
    running1.stop();
    running1.wait().await.expect("run 1 stopped");
    assert_eq!(
        store.receipts_snapshot(),
        HashSet::from([100, 101, 102, 103])
    );

    // Run 2 simulates crash/restart at offset 100 with redelivered [100..=104].
    // Only 104 MUST execute; persisted receipts 100..=103 are deduplicated.
    let (ctrl2, mut started2) = TurnController::with_started_channel();
    let bot2 = Bot::new(()).plugin(GatedPlugin {
        ctrl: ctrl2.clone(),
    });
    let actors2 = Registry::new(bot2, || ())
        .session_key(by_chat)
        .start()
        .expect("actors2");
    let (feed2, mut polls2) = ScriptedFeed::new([vec![
        msg(1, 100),
        msg(2, 101),
        msg(3, 102),
        msg(4, 103),
        msg(5, 104),
    ]]);
    let mut running2 = Polling::from_updates(feed2, actors2, |_| Retry::Stop)
        .offset(100)
        .durable_ingress(store.clone())
        .ack_mode(PollingAckMode::DurablePipelined { max_in_flight: 3 })
        .start()
        .expect("poller2");
    let mut progress2 = running2.subscribe();

    assert_eq!(recv_item(&mut polls2).await.request.offset, Some(100));
    assert_eq!(recv_item(&mut started2).await, 104);
    timeout(
        LIMIT,
        progress2.wait_for(|p| p.offset == 105 && p.completed_offset == 105 && p.in_flight == 0),
    )
    .await
    .expect("run 2 completed")
    .expect("watch");

    running2.stop();
    running2.wait().await.expect("run 2 stopped");

    assert_eq!(
        ctrl2.finished_ids(),
        vec![104],
        "persisted receipts 100..=103 MUST NOT re-execute on restart replay"
    );
    assert_eq!(store.confirmed_offset(), 105);
}

#[tokio::test(start_paused = true)]
async fn durable_pipelined_mailbox_backpressure_and_cluster_ingress() {
    // Sub-case A: mailbox backpressure in DurablePipelined preserves FIFO without dropping 202.
    let store = MemoryDurableIngress::default();
    let (ctrl, mut started) = TurnController::with_started_channel();
    ctrl.gate(200);
    let bot = Bot::new(()).plugin(GatedPlugin { ctrl: ctrl.clone() });
    let actors = Registry::new(bot, || ())
        .session_key(by_chat)
        .mailbox_capacity(1)
        .start()
        .expect("actors");
    let (feed, _polls) =
        ScriptedFeed::new([vec![msg(1, 200), msg(1, 201), msg(1, 202), msg(2, 203)]]);
    let mut running = Polling::from_updates(feed, actors, |_| Retry::Stop)
        .offset(200)
        .durable_ingress(store.clone())
        .ack_mode(PollingAckMode::DurablePipelined { max_in_flight: 4 })
        .start()
        .expect("poller");

    let mut initial = HashSet::new();
    initial.insert(recv_item(&mut started).await);
    initial.insert(recv_item(&mut started).await);
    assert_eq!(initial, HashSet::from([200, 203]));
    for _ in 0..8 {
        yield_now().await;
    }
    // 202 MUST NOT have been persisted into receipts yet while chat 1's mailbox was full!
    assert!(
        !store.receipts_snapshot().contains(&202),
        "must not persist receipt for update rejected by full local mailbox"
    );
    assert_eq!(running.offset(), 202);

    ctrl.release(200);
    let mut progress = running.subscribe();
    timeout(
        LIMIT,
        progress.wait_for(|p| p.offset == 204 && p.completed_offset == 204 && p.in_flight == 0),
    )
    .await
    .expect("all durable updates finished")
    .expect("watch");
    let chat1_order: Vec<i64> = ctrl
        .finished_ids()
        .into_iter()
        .filter(|&id| id != 203)
        .collect();
    assert_eq!(chat1_order, vec![200, 201, 202]);
    running.stop();
    running.wait().await.expect("clean stop");

    // Sub-case B: cluster_ingress satisfies DurablePipelined and advances without local actor dispatch.
    let cluster_store = MemoryDurableIngress::default();
    let cluster_ctrl = TurnController::default();
    let cluster_bot = Bot::new(()).plugin(GatedPlugin {
        ctrl: cluster_ctrl.clone(),
    });
    let cluster_actors = Registry::new(cluster_bot, || ())
        .session_key(by_chat)
        .start()
        .expect("cluster_actors");
    let (cluster_feed, mut cluster_polls) =
        ScriptedFeed::new([vec![msg(1, 300), msg(2, 301)], vec![msg(3, 302)]]);
    let mut cluster_running = Polling::from_updates(cluster_feed, cluster_actors, |_| Retry::Stop)
        .offset(300)
        .cluster_ingress(cluster_store.clone())
        .ack_mode(PollingAckMode::DurablePipelined { max_in_flight: 4 })
        .start()
        .expect("cluster poller");

    let cp1 = recv_item(&mut cluster_polls).await;
    let cp2 = recv_item(&mut cluster_polls).await;
    let cp3 = recv_item(&mut cluster_polls).await;
    assert_eq!(cp1.request.offset, Some(300));
    assert_eq!(cp2.request.offset, Some(302));
    assert_eq!(cp3.request.offset, Some(303));
    assert_eq!(cp2.at.duration_since(cp1.at), Duration::ZERO);
    assert_eq!(cluster_running.offset(), 303);
    assert_eq!(cluster_running.completed_offset(), 303);
    assert_eq!(cluster_running.in_flight(), 0);
    assert!(
        cluster_ctrl.finished_ids().is_empty(),
        "cluster_ingress must never dispatch to local actors"
    );

    cluster_running.stop();
    cluster_running.wait().await.expect("cluster stop");
}

impl WebhookIngress for MemoryDurableIngress {
    fn admit_webhook<'a>(
        &'a self,
        update: &'a Update,
        has_ram_capacity: bool,
    ) -> IngressFuture<'a, Result<IngressAdmission, String>> {
        let store = self.clone();
        let id = update.update_id;
        Box::pin(async move {
            let mut receipts = store.receipts.lock().expect("receipts");
            if receipts.contains(&id) {
                return Ok(IngressAdmission::Duplicate);
            }
            if !has_ram_capacity {
                return Err(String::from("ram queue saturated"));
            }
            receipts.insert(id);
            store.admit_calls.lock().expect("admit_calls").push(id);
            Ok(IngressAdmission::Accepted)
        })
    }
}

/// Stage 2 T03: verifies Telegram restart behavior across polling (`OnCompleteBarrier`,
/// `InMemoryPipelined`, `DurablePipelined`), webhook (`AckBoundary::InMemory`,
/// `AckBoundary::Logged`), and ambiguous outbound send recovery (`EffectStatus::Unknown`).
#[tokio::test(start_paused = true)]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end T03 restart matrix covering intake stop, durable commit stop, in-memory loss boundary, webhook Logged vs InMemory, and ambiguous send blocking"
)]
async fn t03_telegram_restart_matrix_webhook_polling_and_ambiguous_send_recovery() {
    // 1. Polling `OnCompleteBarrier`: stop after intake before handler finishes -> offset does NOT
    //    advance past the unfinished update, so Telegram redelivers it after restart.
    {
        let (ctrl1, mut started1) = TurnController::with_started_channel();
        ctrl1.gate(401);
        let actors1 = Registry::new(
            Bot::new(()).plugin(GatedPlugin {
                ctrl: ctrl1.clone(),
            }),
            || (),
        )
        .session_key(by_chat)
        .start()
        .expect("actors1");
        let (feed1, _polls1) = ScriptedFeed::new([vec![msg(1, 400), msg(2, 401)]]);
        let mut running1 = Polling::from_updates(feed1, actors1, |_| Retry::Stop)
            .offset(400)
            .ack_mode(PollingAckMode::OnCompleteBarrier)
            .start()
            .expect("poller1");
        let mut seen = HashSet::new();
        seen.insert(recv_item(&mut started1).await);
        seen.insert(recv_item(&mut started1).await);
        assert_eq!(seen, HashSet::from([400, 401]));
        let mut p1 = running1.subscribe();
        timeout(LIMIT, p1.wait_for(|p| p.completed_offset == 401))
            .await
            .expect("400 completed")
            .expect("watch");
        // Simulated crash before 401 finishes: completed_offset stays at 401 (next offset = 401).
        let resume_offset = running1.completed_offset();
        assert_eq!(resume_offset, 401);
        ctrl1.release(401);
        running1.stop();
        running1.wait().await.expect("stop1");

        // Restart from `resume_offset` = 401: update 401 is re-fetched and completes cleanly.
        let ctrl2 = TurnController::default();
        let actors2 = Registry::new(
            Bot::new(()).plugin(GatedPlugin {
                ctrl: ctrl2.clone(),
            }),
            || (),
        )
        .session_key(by_chat)
        .start()
        .expect("actors2");
        let (feed2, mut polls2) = ScriptedFeed::new([vec![msg(2, 401)]]);
        let mut running2 = Polling::from_updates(feed2, actors2, |_| Retry::Stop)
            .offset(resume_offset)
            .ack_mode(PollingAckMode::OnCompleteBarrier)
            .start()
            .expect("poller2");
        assert_eq!(recv_item(&mut polls2).await.request.offset, Some(401));
        let mut p2 = running2.subscribe();
        timeout(LIMIT, p2.wait_for(|p| p.completed_offset == 402))
            .await
            .expect("401 completed after restart")
            .expect("watch");
        assert_eq!(ctrl2.finished_ids(), vec![401]);
        running2.stop();
        running2.wait().await.expect("stop2");
    }

    // 2. Explicit in-memory loss boundary (`PollingAckMode::InMemoryPipelined` + `AckBoundary::InMemory`):
    //    advances fetch offset / returns HTTP 200 BEFORE handler completion, so a crash mid-flight
    //    loses unpersisted in-memory state (bounded to `in_flight` turns).
    {
        let (ctrl_mem, mut started_mem) = TurnController::with_started_channel();
        ctrl_mem.gate(450);
        let actors_mem = Registry::new(
            Bot::new(()).plugin(GatedPlugin {
                ctrl: ctrl_mem.clone(),
            }),
            || (),
        )
        .session_key(by_chat)
        .start()
        .expect("actors_mem");
        let (feed_mem, mut polls_mem) = ScriptedFeed::new([vec![msg(1, 450)], vec![]]);
        let mut run_mem = Polling::from_updates(feed_mem, actors_mem, |_| Retry::Stop)
            .offset(450)
            .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight: 2 })
            .start()
            .expect("poller_mem");
        assert_eq!(recv_item(&mut started_mem).await, 450);
        let first_poll = recv_item(&mut polls_mem).await;
        let second_poll = recv_item(&mut polls_mem).await;
        assert_eq!(first_poll.request.offset, Some(450));
        // Second poll already acknowledges offset 451 to Telegram while 450 is still in RAM!
        assert_eq!(second_poll.request.offset, Some(451));
        assert_eq!(run_mem.in_flight(), 1);
        assert!(ctrl_mem.finished_ids().is_empty());
        ctrl_mem.release(450);
        run_mem.stop();
        run_mem.wait().await.expect("stop mem");
    }

    // 3. Webhook `AckBoundary::Logged` restart durability vs `AckBoundary::InMemory`:
    //    durably logged update 601 returns 200 OK, survives restart in durable store, and
    //    redelivery after restart deduplicates cleanly without double execution.
    {
        let durable_ingress = MemoryDurableIngress::default();
        let ctrl1 = TurnController::default();
        let actors1 = Registry::new(
            Bot::new(()).plugin(GatedPlugin {
                ctrl: ctrl1.clone(),
            }),
            || (),
        )
        .session_key(by_chat)
        .start()
        .expect("wh actors1");
        let cfg1 = WebhookConfig::new("https://bot.example", "/webhook")
            .secret_token(SecretToken::try_new("t03-secret-token").expect("secret"))
            .durable_ingress(durable_ingress.clone());
        let handle1 = WebhookHandle::new(actors1, cfg1).expect("webhook handle1");

        let body_601 = serde_json::to_vec(&msg(9, 601)).expect("json");
        let resp1 = handle1.handle_body(&body_601).await;
        assert_eq!(resp1.status, 200);
        assert!(durable_ingress.receipts_snapshot().contains(&601));

        // Process restarts with a brand-new WebhookHandle backed by the same durable log:
        // update 601 is discovered in durable receipts and NOT re-executed on Telegram retry.
        let ctrl2 = TurnController::default();
        let actors2 = Registry::new(
            Bot::new(()).plugin(GatedPlugin {
                ctrl: ctrl2.clone(),
            }),
            || (),
        )
        .session_key(by_chat)
        .start()
        .expect("wh actors2");
        let cfg2 = WebhookConfig::new("https://bot.example", "/webhook")
            .secret_token(SecretToken::try_new("t03-secret-token").expect("secret"))
            .durable_ingress(durable_ingress.clone());
        let handle2 = WebhookHandle::new(actors2, cfg2).expect("webhook handle2");

        let dup_resp = handle2.handle_body(&body_601).await;
        assert_eq!(dup_resp.status, 200);
        for _ in 0..8 {
            yield_now().await;
        }
        assert!(
            ctrl2.finished_ids().is_empty(),
            "durably committed webhook update 601 must not re-execute after restart"
        );

        // Fresh update 602 after restart executes normally.
        let body_602 = serde_json::to_vec(&msg(9, 602)).expect("json");
        let resp_602 = handle2.handle_body(&body_602).await;
        assert_eq!(resp_602.status, 200);
        assert!(durable_ingress.receipts_snapshot().contains(&602));

        // InMemory webhook returns 200 immediately without durable receipt log.
        let actors_mem = Registry::new(Bot::new(()).plugin(GatedPlugin { ctrl: ctrl2 }), || ())
            .session_key(by_chat)
            .start()
            .expect("wh actors_mem");
        let cfg_mem = WebhookConfig::new("https://bot.example", "/webhook-mem")
            .secret_token(SecretToken::try_new("t03-secret-token").expect("secret"))
            .ack_boundary(AckBoundary::InMemory {
                allow_webhook_reply: false,
            });
        let handle_mem = WebhookHandle::new(actors_mem, cfg_mem).expect("mem webhook");
        assert_eq!(handle_mem.handle_body(&body_601).await.status, 200);
    }

    // 4. Ambiguous outbound send (lost HTTP response / crash mid-send): non-idempotent Telegram
    //    `sendMessage` transitions to `EffectStatus::Unknown` and is NEVER blindly retried after
    //    restart until explicit operator reconciliation.
    {
        let host = MemoryDurableHost::default();
        let addr = "tg:chat:777";
        let _ = host.claim_owner(addr, "worker-1", 1).expect("claim1");
        let admit = host
            .admit(&AdmitRequest {
                address: String::from(addr),
                receipt_key: String::from("tg:bot:701"),
                codec: String::from("json"),
                payload: b"{\"update_id\":701}".to_vec(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: Some(701),
                source_stream: Some(String::from("tg:updates")),
                inbox_capacity: 16,
            })
            .expect("admit");
        let AdmitOutcome::Accepted { seq, .. } = admit else {
            panic!("expected accepted admission");
        };
        let _ = host
            .complete_turn(TurnCommit {
                address: String::from(addr),
                expected_seq: seq,
                expected_revision: 0,
                owner_id: String::from("worker-1"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: b"{\"order\":\"confirmed\"}".to_vec(),
                    cached_reply: None,
                    operation_key: None,
                    facts: Vec::new(),
                    effects: vec![OutboxSpec {
                        target: String::from("telegram:sendMessage"),
                        payload: b"Order #42 confirmed".to_vec(),
                        idempotent: false,
                    }],
                },
                receipt_ttl: None,
            })
            .expect("commit turn");

        // Worker 1 claims the non-idempotent sendMessage and crashes before HTTP receipt returns.
        let claimed = host
            .claim_next_effect(addr, "worker-1", 1)
            .expect("claim effect")
            .expect("pending effect");

        // Process restarts as Worker 2 (epoch 2): attempting to claim MUST fail with
        // `BlockedByUnknown` and MUST NOT blindly re-send the ambiguous message!
        let _ = host.claim_owner(addr, "worker-2", 2).expect("claim2");
        let err = host
            .claim_next_effect(addr, "worker-2", 2)
            .expect_err("ambiguous non-idempotent send must block blind retry after restart");
        assert_eq!(err, DurableError::BlockedByUnknown(claimed.id.clone()));
        assert_eq!(host.outbox_for(addr)[0].status, EffectStatus::Unknown);

        // Only explicit operator reconciliation resolves the Unknown effect.
        host.reconcile_unknown(&claimed.id, ReconcileAction::ConfirmDelivered, true)
            .expect("reconcile");
        assert_eq!(host.outbox_for(addr)[0].status, EffectStatus::Delivered);
        assert_eq!(
            host.claim_next_effect(addr, "worker-2", 2)
                .expect("after reconcile"),
            None
        );
    }
}
