//! Concurrent key-owner, barrier, polling, and delayed-eviction tests using `relega-testing`'s
//! public `rig` API.

use std::future::ready;
use std::hash::Hash;
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_core::bot::{Bot, Change, Context, Outcome, Plugin, Program};
use relega_core::session::{SessionKey, by_chat, by_chat_and_sender};
use relega_telegram_client::Execute;
use relega_telegram_client::requests::SendMessage;
use relega_telegram_types::model::Update;
use relega_testing::factory::Factory;
use relega_testing::mock::{MockClient, message_client};
use relega_testing::{Gate, conversation, rig, rig_with, rig_with_loader};
use relega_tokio::PollingAckMode;
use tokio::task::yield_now;
use tokio::time::{advance, sleep, timeout};

const LIMIT: Duration = Duration::from_secs(3);

struct SlowOrHelp {
    gate: Gate,
}

impl Plugin<(), (), MockClient> for SlowOrHelp {
    async fn handle(&self, ctx: Context<'_, (), MockClient>) -> Result<Change<()>, ()> {
        let Some(msg) = ctx.update.message.as_deref() else {
            return Ok(Change::Pass);
        };
        match msg.text.as_deref() {
            Some("/slow") => {
                self.gate.pause().await;
                Ok(Change::Handled)
            }
            Some("/help") => {
                ctx.deps
                    .execute(SendMessage::in_context(msg, "Commands"))
                    .await
                    .expect("help reply");
                Ok(Change::Handled)
            }
            _ => Ok(Change::Pass),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn key_owner_sketch_pauses_one_turn_while_another_replies() {
    let gate = Gate::new();
    let user_a = Factory {
        chat_id: -7,
        user_id: 1,
        chat_type: "supergroup".into(),
        ..Factory::default()
    };
    let user_b = Factory {
        user_id: 2,
        ..user_a.clone()
    };
    let harness = rig(
        {
            let gate = gate.clone();
            move |api| Bot::new(api).plugin(SlowOrHelp { gate })
        },
        || (),
    )
    .start()
    .expect("rig");

    let a1 = harness.submit(user_a.text(1, "/slow")).expect("admit A");
    timeout(LIMIT, gate.wait_until_entered())
        .await
        .expect("A entered handler");

    let b1 = harness.submit(user_b.text(2, "/help")).expect("admit B");
    timeout(LIMIT, b1)
        .await
        .expect("B completed while A paused")
        .expect("turn B ok")
        .expect_reply("Commands")
        .expect_outcome(Outcome::Handled);

    gate.release();
    timeout(LIMIT, a1)
        .await
        .expect("A resumed")
        .expect("turn A ok")
        .expect_outcome(Outcome::Handled);

    assert!(harness.shutdown(LIMIT).await);
}

struct GroupForm {
    gate: Option<Gate>,
}

impl Plugin<String, (), MockClient> for GroupForm {
    async fn handle(&self, ctx: Context<'_, String, MockClient>) -> Result<Change<String>, ()> {
        let msg = ctx.update.message.as_deref().expect("group message");
        let input = msg.text.as_deref().expect("text");
        if let Some(gate) = &self.gate
            && input == "A"
        {
            gate.pause().await;
        }
        let form = format!("{}{input}", ctx.session);
        ctx.deps
            .execute(SendMessage::in_context(msg, form.clone()))
            .await
            .expect("group reply");
        Ok(Change::Set(form))
    }
}

#[tokio::test(start_paused = true)]
async fn group_admission_in_public_rig_matches_conversation_for_both_key_selectors() {
    check_group(by_chat_and_sender, false).await;
    check_group(by_chat, true).await;
}

async fn check_group<K: Clone + Eq + Hash + Send + Sync + 'static>(
    route: fn(&Update) -> Option<K>,
    shared: bool,
) {
    let a = Factory {
        chat_id: -7,
        user_id: 1,
        chat_type: "supergroup".into(),
        ..Factory::default()
    };
    let b = Factory {
        user_id: 2,
        ..a.clone()
    };
    let (msg_a, msg_b) = (a.text(40, "A"), b.text(41, "B"));
    let keys = [route(&msg_a).expect("key A"), route(&msg_b).expect("key B")];

    let report = conversation()
        .session_key(route)
        .send_update(msg_a.clone())
        .expect_request(SendMessage::new(-7, "A"))
        .send_update(msg_b.clone())
        .expect_request(SendMessage::new(-7, if shared { "AB" } else { "B" }))
        .run(
            |api| Bot::new(api).plugin(GroupForm { gate: None }),
            String::new,
        );

    let gate = Gate::new();
    let harness = rig(
        {
            let gate = gate.clone();
            move |api| Bot::new(api).plugin(GroupForm { gate: Some(gate) })
        },
        String::new,
    )
    .session_key(route)
    .start()
    .expect("rig");

    let mut poller = harness
        .start_polling_with_mode(
            vec![vec![msg_a, msg_b]],
            PollingAckMode::InMemoryPipelined { max_in_flight: 16 },
        )
        .expect("poller");
    let _first_poll = poller.next_poll(LIMIT).await;
    timeout(LIMIT, gate.wait_until_entered())
        .await
        .expect("A entered");
    assert_eq!(poller.next_poll(LIMIT).await.offset, Some(42));

    if shared {
        yield_now().await;
        assert!(harness.calls().is_empty(), "shared key must wait for A");
    } else {
        // Under separate keys, B replies immediately while A is still paused.
        let state_b = timeout(LIMIT, harness.session(&keys[1]))
            .await
            .expect("B makes immediate progress")
            .expect("read B");
        assert_eq!(state_b.as_deref(), Some("B"));
        assert_eq!(harness.calls().len(), 1);
    }

    gate.release();
    for key in &keys {
        let state = timeout(LIMIT, harness.session(key))
            .await
            .expect("drained")
            .expect("read state");
        assert_eq!(state.as_ref(), report.session_by_key(key));
    }

    let mut expected = report.calls;
    if !shared {
        expected.reverse();
    }
    assert_eq!(harness.calls().snapshot(), expected);
    poller.stop_and_wait().await.expect("stopped");
}

#[derive(Clone)]
struct DelayedDropSession {
    value: i64,
    hook: Option<Arc<DropHook>>,
}

struct DropHook {
    entered: std_mpsc::Sender<()>,
    release: Mutex<std_mpsc::Receiver<()>>,
}

impl Drop for DropHook {
    fn drop(&mut self) {
        let _ = self.entered.send(());
        let _ = self.release.lock().expect("hook lock").recv();
    }
}

struct SetValue;

impl Plugin<DelayedDropSession, (), MockClient> for SetValue {
    fn handle(
        &self,
        ctx: Context<'_, DelayedDropSession, MockClient>,
    ) -> impl Future<Output = Result<Change<DelayedDropSession>, ()>> {
        let next = ctx.session.value + 1;
        ready(Ok(Change::Set(DelayedDropSession {
            value: next,
            hook: ctx.session.hook.clone(),
        })))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delayed_old_owner_exit_cannot_delete_successor_and_eviction_leaves_zero_tasks() {
    let (entered_tx, entered_rx) = std_mpsc::channel();
    let (release_tx, release_rx) = std_mpsc::channel();
    let first_hook = Arc::new(Mutex::new(Some(Arc::new(DropHook {
        entered: entered_tx,
        release: Mutex::new(release_rx),
    }))));

    let (api, calls) = message_client();
    let bot = Bot::new(api).plugin(SetValue);
    let harness = rig_with_loader(
        bot,
        {
            let first_hook = first_hook.clone();
            move |_key: SessionKey| {
                let hook = first_hook.lock().expect("hook").take();
                async move { Ok(DelayedDropSession { value: 0, hook }) }
            }
        },
        calls,
    )
    .idle_timeout(Some(Duration::from_millis(30)))
    .start()
    .expect("rig");

    let f = Factory::default();
    let key = harness.key(&f.text(1, "hi")).expect("key");
    harness
        .submit(f.text(1, "first"))
        .expect("first")
        .await
        .expect("turn 1")
        .expect_outcome(Outcome::Changed);

    // Wait for owner 1 to retire on idle timeout and enter DropHook::drop
    // (after lease.retire(true), before Lease::drop runs!).
    entered_rx
        .recv_timeout(LIMIT)
        .expect("old owner entered drop");

    // Start successor owner 2 for the exact same key while owner 1 is still exiting.
    harness
        .submit(f.text(2, "successor-1"))
        .expect("successor 1")
        .await
        .expect("turn 2")
        .expect_outcome(Outcome::Changed);
    assert_eq!(harness.len(), 1);

    // Now let owner 1 finish dropping (running Lease::drop -> lease.retire(false)).
    release_tx.send(()).expect("release old owner");
    sleep(Duration::from_millis(10)).await;

    // Owner 2 must still be intact with its own state (value == 1, advancing to 2).
    assert_eq!(harness.len(), 1, "old owner must not delete successor");
    assert_eq!(
        harness
            .session(&key)
            .await
            .expect("read successor")
            .map(|s| s.value),
        Some(1)
    );
    harness
        .submit(f.text(3, "successor-2"))
        .expect("successor 2")
        .await
        .expect("turn 3")
        .expect_outcome(Outcome::Changed);
    assert_eq!(
        harness
            .session(&key)
            .await
            .expect("read successor after turn 3")
            .map(|s| s.value),
        Some(2)
    );

    // Let successor owner 2 idle out; verify zero slots remain and shutdown stops pool workers.
    sleep(Duration::from_millis(80)).await;
    assert!(harness.is_empty(), "zero slots must remain after eviction");
    assert_eq!(harness.in_flight(), 0);
    assert!(harness.shutdown(LIMIT).await);
    assert_eq!(
        harness.worker_tasks(),
        0,
        "zero pool worker tasks must remain after shutdown"
    );
}

#[tokio::test(start_paused = true)]
async fn idle_eviction_under_paused_clock_releases_slot_and_worker_task() {
    let (api, calls) = message_client();
    let bot = Bot::new(api).plugin(GroupForm { gate: None });
    let harness = rig_with(bot, String::new, calls)
        .idle_timeout(Some(Duration::from_secs(5)))
        .start()
        .expect("rig");
    let f = Factory::default();
    let update = f.text(1, "hello");
    let key = harness.key(&update).expect("key");
    harness
        .submit(update)
        .expect("admit")
        .await
        .expect("turn")
        .expect_reply("hello");
    assert_eq!(harness.len(), 1);

    advance(Duration::from_secs(6)).await;
    yield_now().await;
    yield_now().await;
    assert_eq!(harness.session(&key).await.expect("read"), None);
    assert!(harness.is_empty());
    assert!(harness.shutdown(LIMIT).await);
    assert_eq!(harness.worker_tasks(), 0);
}
