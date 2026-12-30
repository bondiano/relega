//! A custom source needs only one API method. It deliberately has no HTTP client.
use std::{
    future::pending,
    hash::Hash,
    sync::{Arc, Mutex},
    time::Duration,
};

use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_telegram_client::{
    Execute,
    model::Update,
    requests::{GetUpdates, SendMessage},
};
use relega_testing::{
    conversation,
    factory::Factory,
    mock::{MockClient, message_client},
};
use relega_tokio::{
    ConfigError, PollError, Polling, PollingAckMode, Registry, Retry, Status, by_chat,
    by_chat_and_sender,
};
use tokio::{
    sync::{Notify, mpsc},
    task::yield_now,
    time::{advance, timeout},
};

const LIMIT: Duration = Duration::from_secs(3);

struct Feed {
    batch: Mutex<Option<Vec<Update>>>,
    requests: mpsc::UnboundedSender<GetUpdates>,
}

impl Execute<GetUpdates> for Feed {
    type Error = &'static str;

    async fn execute(&self, request: GetUpdates) -> Result<Vec<Update>, Self::Error> {
        self.requests.send(request).expect("record request");
        let batch = self.batch.lock().expect("feed").take();
        match batch {
            Some(updates) => Ok(updates),
            None => pending().await,
        }
    }
}

fn feed(updates: Vec<Update>) -> (Feed, mpsc::UnboundedReceiver<GetUpdates>) {
    let (requests, calls) = mpsc::unbounded_channel();
    (
        Feed {
            batch: Mutex::new(Some(updates)),
            requests,
        },
        calls,
    )
}

struct Paused {
    release: Arc<Notify>,
    started: mpsc::UnboundedSender<i64>,
}

impl Plugin<(), (), ()> for Paused {
    async fn handle(&self, ctx: Context<'_, (), ()>) -> Result<Change<()>, ()> {
        self.started
            .send(ctx.update.update_id)
            .expect("record turn");
        if ctx.update.update_id == 40 {
            self.release.notified().await;
        }
        Ok(Change::Handled)
    }
}

fn setup() -> (
    impl Program<(), (), ()>,
    Arc<Notify>,
    mpsc::UnboundedReceiver<i64>,
) {
    let gate = Arc::new(Notify::new());
    let (started, events) = mpsc::unbounded_channel();
    let bot = Bot::new(()).plugin(Paused {
        release: gate.clone(),
        started,
    });
    (bot, gate, events)
}

async fn next<T>(events: &mut mpsc::UnboundedReceiver<T>) -> T {
    timeout(LIMIT, events.recv())
        .await
        .expect("progress")
        .expect("event")
}

fn message(chat_id: i64, id: i64) -> Update {
    Factory {
        chat_id,
        ..Factory::default()
    }
    .text(id, "message")
}

struct GroupForm(Option<Paused>);

impl Plugin<String, (), MockClient> for GroupForm {
    async fn handle(&self, ctx: Context<'_, String, MockClient>) -> Result<Change<String>, ()> {
        let message = ctx.update.message.as_deref().expect("group message");
        let input = message.text.as_deref().expect("form field");
        if let Some(gate) = &self.0 {
            gate.started
                .send(ctx.update.update_id)
                .expect("record turn");
            if input == "A" {
                gate.release.notified().await;
            }
        }
        let form = format!("{}{input}", ctx.session);
        ctx.deps
            .execute(SendMessage::in_context(message, form.clone()))
            .await
            .expect("group reply");
        Ok(Change::Set(form))
    }
}

#[tokio::test(start_paused = true)]
async fn conversation_and_polling_share_the_same_group_ownership() {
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
    let (a, b) = (a.text(40, "A"), b.text(41, "B"));
    let keys = [route(&a).expect("A"), route(&b).expect("B")];
    let report = conversation()
        .session_key(route)
        .send_update(a.clone())
        .expect_reply_in(-7, "A")
        .send_update(b.clone())
        .expect_reply_in(-7, if shared { "AB" } else { "B" })
        .run(|api| Bot::new(api).plugin(GroupForm(None)), String::new);

    let (api, replies) = message_client();
    let (started, mut events) = mpsc::unbounded_channel();
    let release = Arc::new(Notify::new());
    let bot = Bot::new(api).plugin(GroupForm(Some(Paused {
        started,
        release: release.clone(),
    })));
    let actors = Registry::new(bot, String::new)
        .session_key(route)
        .start()
        .expect("actors");
    let (source, mut calls) = feed(vec![a, b]);
    let mut running = Polling::from_updates(source, actors.clone(), |_| Retry::Stop)
        .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight: 100 })
        .start()
        .expect("poller");
    next(&mut calls).await;
    assert_eq!(next(&mut events).await, 40);
    assert_eq!(next(&mut calls).await.offset, Some(42));
    if shared {
        assert!(events.is_empty());
        assert!(replies.is_empty());
    } else {
        assert_eq!(next(&mut events).await, 41);
        let state = timeout(LIMIT, actors.session(&keys[1]))
            .await
            .expect("B progresses");
        assert_eq!(state.expect("read B").as_deref(), Some("B"));
    }
    release.notify_one();
    if shared {
        assert_eq!(next(&mut events).await, 41);
    }
    for key in &keys {
        let state = actors.session(key).await.expect("read form");
        assert_eq!(state.as_ref(), report.session_by_key(key));
    }
    let mut expected = report.calls;
    if !shared {
        expected.reverse();
    }
    assert_eq!(replies.since(0), expected);
    running.stop();
    running.wait().await.expect("stopped");
}

#[tokio::test(start_paused = true)]
async fn full_chat_leaves_a_hole_but_other_chat_runs_once() {
    let (bot, gate, mut events) = setup();
    let actors = Registry::new(bot, || ())
        .session_key(by_chat)
        .mailbox_capacity(1)
        .max_in_flight(5)
        .start()
        .expect("actors");
    let first = actors.try_dispatch(message(1, 40)).expect("first");
    assert_eq!(next(&mut events).await, 40);
    let (api, mut calls) = feed(vec![
        message(1, 41),
        message(1, 43),
        message(2, 44),
        message(1, 49),
    ]);
    let mut running = Polling::from_updates(api, actors, |_| Retry::Stop)
        .offset(41)
        .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight: 5 })
        .start()
        .expect("poller");
    let request = next(&mut calls).await;
    assert_eq!(request.offset, Some(41));
    assert_eq!(request.limit, Some(4));
    assert_eq!(next(&mut events).await, 44);
    assert_eq!(running.offset(), 42);
    advance(Duration::from_secs(65)).await;
    assert!(calls.is_empty());
    assert!(events.is_empty());
    gate.notify_one();
    first.await.expect("turn 40");
    for id in [41, 43, 49] {
        assert_eq!(next(&mut events).await, id);
    }
    assert_eq!(next(&mut calls).await.offset, Some(50));
    assert!(events.is_empty());
    running.stop();
    running.wait().await.expect("stopped");
}

#[tokio::test(start_paused = true)]
async fn no_get_updates_when_capacity_exhausted_and_no_phantom_reset() {
    let (bot, gate, mut events) = setup();
    let actors = Registry::new(bot, || ())
        .max_in_flight(1)
        .start()
        .expect("actors");
    let (api, mut calls) = feed(vec![message(1, 40)]);
    let mut running = Polling::from_updates(api, actors.clone(), |_| Retry::Stop)
        .timeout(0)
        .start()
        .expect("poller");
    assert_eq!(next(&mut calls).await.limit, Some(1));
    assert_eq!(next(&mut events).await, 40);
    advance(Duration::from_secs(70)).await;
    yield_now().await;
    assert_eq!(actors.in_flight(), 1);
    assert!(calls.is_empty());
    gate.notify_one();
    assert_eq!(next(&mut calls).await.offset, Some(41));
    running.stop();
    running.wait().await.expect("drain");
    assert_eq!(running.status(), Status::Stopped);
}

#[tokio::test(start_paused = true)]
async fn cancellation_with_unaccepted_tail_never_advances_past_it() {
    let (bot, _gate, mut events) = setup();
    let actors = Registry::new(bot, || ())
        .mailbox_capacity(1)
        .start()
        .expect("actors");
    let (api, mut calls) = feed(vec![message(1, 40), message(1, 41), message(1, 43)]);
    let mut running = Polling::from_updates(api, actors.clone(), |_| Retry::Stop)
        .shutdown_timeout(Duration::from_secs(1))
        .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight: 100 })
        .start()
        .expect("poller");
    next(&mut calls).await;
    assert_eq!(next(&mut events).await, 40);
    assert_eq!(running.offset(), 42);
    running.stop();
    assert!(matches!(running.wait().await, Err(PollError::DrainTimeout)));
    assert_eq!(running.status(), Status::Failed);
    assert_eq!(actors.in_flight(), 0);
    assert_eq!(running.offset(), 42);
    assert!(calls.is_empty());
}

#[tokio::test]
async fn bad_config_starts_no_intake() {
    let actors = Registry::new(Bot::<(), (), _>::new(()), || ())
        .start()
        .expect("actors");
    let (api, calls) = feed(vec![]);
    let start = Polling::from_updates(api, actors, |_| Retry::Stop)
        .limit(101)
        .start();
    assert!(matches!(start, Err(ConfigError::BatchSize)));
    assert!(calls.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_registry_has_one_poller_and_external_shutdown_cancels_the_fetch() {
    let actors = Registry::new(Bot::<(), (), _>::new(()), || ())
        .start()
        .expect("actors");
    let (api, mut calls) = feed(vec![]);
    let mut running = Polling::from_updates(api, actors.clone(), |_| Retry::Stop)
        .start()
        .expect("first");
    next(&mut calls).await;
    next(&mut calls).await;
    let (other, second) = feed(vec![]);
    assert!(matches!(
        Polling::from_updates(other, actors.clone(), |_| Retry::Stop).start(),
        Err(ConfigError::AlreadyPolling)
    ));
    assert!(second.is_empty());
    assert!(actors.shutdown(LIMIT).await);
    timeout(LIMIT, running.wait())
        .await
        .expect("cancelled long poll")
        .expect("normal shutdown");
}
