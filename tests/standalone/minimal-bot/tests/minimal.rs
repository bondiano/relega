//! Verifies the minimal-feature (`default-features = false`) bot executes offline
//! with zero runtime, HTTP, or testing crate dependencies.

use std::future::ready;
use std::pin::pin;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

use relega::bot::{ChatActor, Outcome, Program};
use relega::telegram::client::Execute;
use relega::telegram::client::requests::SendMessage;
use relega::telegram::model::{Message, Update};
use relega_standalone_minimal_bot::{CounterSession, minimal_app};
use serde_json::json;

#[derive(Default)]
struct RecordingApi {
    sent: Mutex<Vec<String>>,
}

impl Execute<SendMessage> for RecordingApi {
    type Error = &'static str;

    fn execute(&self, request: SendMessage) -> impl Future<Output = Result<Message, Self::Error>> {
        self.sent.lock().expect("sent").push(request.text);
        let msg = serde_json::from_value(json!({
            "message_id": 1,
            "date": 1,
            "chat": { "id": 10, "type": "private" }
        }))
        .map_err(|_| "invalid mock");
        ready(msg)
    }
}

fn complete<F: Future>(fut: F) -> F::Output {
    let mut fut = pin!(fut);
    let mut cx = Context::from_waker(Waker::noop());
    match fut.as_mut().poll(&mut cx) {
        Poll::Ready(out) => out,
        Poll::Pending => panic!("in-memory fake must complete synchronously"),
    }
}

fn update_command(id: i64, text: &str) -> Update {
    let cmd_len = text.split_whitespace().next().map_or(0, str::len);
    serde_json::from_value(json!({
        "update_id": id,
        "message": {
            "message_id": id,
            "date": 1,
            "chat": { "id": 10, "type": "private" },
            "text": text,
            "entities": [{ "type": "bot_command", "offset": 0, "length": cmd_len }]
        }
    }))
    .expect("valid update")
}

#[test]
fn minimal_feature_bot_composes_plugins_without_http_or_tokio() {
    let program = minimal_app(RecordingApi::default());
    let mut actor = ChatActor::new(CounterSession::default());

    assert_eq!(
        complete(actor.receive(&program, &update_command(1, "/greet"))),
        Ok(Outcome::Changed)
    );
    assert_eq!(
        complete(actor.receive(&program, &update_command(2, "/help"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        complete(actor.receive(&program, &update_command(3, "/greet"))),
        Ok(Outcome::Changed)
    );
    assert_eq!(actor.session().greets, 2);

    let sent = program.dependencies().api.sent.lock().expect("sent");
    assert_eq!(
        *sent,
        vec!["Hello #1", "Commands: /greet, /help", "Hello #2"]
    );
}
