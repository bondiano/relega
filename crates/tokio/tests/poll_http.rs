//! Exercise long polling, dispatch and typed replies against a loopback Bot API.

use std::time::Duration;

#[path = "../examples/echo/app.rs"]
mod app;

use app::app;
use relega_reqwest::{ReqwestTransport, Telegram};
use relega_testing::conversation;
use relega_testing::factory::Factory;
use relega_tokio::{Polling, Registry, SessionKey, Status};
use serde_json::{Value, from_slice, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::timeout,
};

#[test]
fn echo_program_is_identical_in_the_offline_dsl() {
    conversation()
        .in_chat(-7, "supergroup")
        .as_user(1)
        .send("first")
        .expect_reply("first")
        .as_user(2)
        .send("second")
        .expect_reply("second")
        .send_photo()
        .expect_no_calls()
        .run(app, || ());
}

async fn request(listener: &TcpListener) -> (TcpStream, String, Value) {
    let (stream, _) = listener.accept().await.expect("accept");
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.expect("request line");
    let method = line
        .strip_prefix("POST /bot123:fixture/")
        .and_then(|path| path.strip_suffix(" HTTP/1.1\r\n"))
        .expect("Bot API request")
        .to_owned();
    let mut size = None;
    loop {
        line.clear();
        reader.read_line(&mut line).await.expect("header");
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').expect("header field");
        if key.eq_ignore_ascii_case("content-length") {
            size = Some(value.trim().parse::<usize>().expect("valid length"));
        }
    }
    let mut body = vec![0; size.expect("content length")];
    reader.read_exact(&mut body).await.expect("read JSON body");
    (
        reader.into_inner(),
        method,
        from_slice(&body).expect("JSON"),
    )
}

async fn respond(mut stream: TcpStream, result: Value) {
    let body = json!({"ok": true, "result": result}).to_string();
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(reply.as_bytes()).await.expect("respond");
}

#[tokio::test]
async fn polls_gaps_echoes_in_order_and_cancels_the_pending_request() {
    timeout(Duration::from_secs(8), exercise())
        .await
        .expect("polling and graceful shutdown");
}

async fn server() -> (TcpListener, Telegram) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let transport = ReqwestTransport::builder("123:fixture")
        .base_url(format!("http://{address}"))
        .build()
        .expect("transport");
    (listener, Telegram::new(transport))
}

async fn startup(listener: &TcpListener) -> (TcpStream, Value) {
    let (stream, method, params) = request(listener).await;
    assert_eq!(method, "getMe");
    assert_eq!(params, json!({}));
    respond(
        stream,
        json!({
            "id": 5,
            "first_name": "Echo",
            "is_bot": true,
            "can_join_groups": true,
            "can_read_all_group_messages": false,
            "supports_guest_queries": false,
            "supports_inline_queries": false,
            "needs_inline_query_location": false,
            "can_connect_to_business": false,
            "has_main_web_app": false,
            "has_topics_enabled": false,
            "allows_users_to_create_topics": false,
            "has_topic_sidebar": false,
            "can_manage_bots": false,
            "supports_join_request_queries": false
        }),
    )
    .await;
    let (stream, method, params) = request(listener).await;
    assert_eq!(method, "deleteWebhook");
    assert!(matches!(
        params["drop_pending_updates"],
        Value::Null | Value::Bool(false)
    ));
    respond(stream, json!(true)).await;

    let (stream, method, params) = request(listener).await;
    assert_eq!(method, "getUpdates");
    (stream, params)
}

async fn exercise() {
    let (listener, api) = server().await;
    let bot = app(api.clone());
    let actors = Registry::new(bot, || ()).start().expect("registry");
    let mut running = Polling::new(api, actors.clone()).start().expect("poller");
    let fixture = Factory::default();
    let (stream, params) = startup(&listener).await;
    assert_eq!(params, json!({"offset": 0, "limit": 100, "timeout": 30}));
    respond(
        stream,
        json!([41, 43, 44].map(|id| fixture.text(id, id.to_string()))),
    )
    .await;

    // A long poll may start while replies are still in flight. Keep its socket
    // open while accepting the remaining sends, regardless of interleaving.
    let mut echoes = Vec::new();
    let mut empty_returned = false;
    let mut pending = None;
    while echoes.len() < 3 || pending.is_none() {
        let (stream, method, params) = request(&listener).await;
        match method.as_str() {
            "sendMessage" => {
                assert_eq!(params["chat_id"], fixture.chat_id);
                echoes.push(params["text"].as_str().expect("echo text").to_owned());
                respond(stream, json!(fixture.message(100, "sent"))).await;
            }
            "getUpdates" => {
                assert_eq!(params["offset"], 45);
                if empty_returned {
                    assert!(pending.replace(stream).is_none());
                } else {
                    empty_returned = true;
                    respond(stream, json!([])).await;
                }
            }
            _ => panic!("unexpected {method}"),
        }
    }
    assert_eq!(echoes, ["41", "43", "44"]);
    assert_eq!(running.status(), Status::Running);
    assert_eq!(running.offset(), 45);
    running.stop();
    running.wait().await.expect("joined");
    assert_eq!(running.status(), Status::Stopped);
    assert!(actors.is_closed());
    assert_eq!(actors.in_flight(), 0);
    let mut stream = pending.expect("third getUpdates");
    assert_eq!(stream.read(&mut [0]).await.expect("EOF"), 0);
}

async fn expect_echo(listener: &TcpListener, text: &str) -> TcpStream {
    let (stream, method, params) = request(listener).await;
    assert_eq!(method, "sendMessage");
    assert_eq!(params["text"], text);
    stream
}

#[tokio::test]
async fn a_full_session_holds_the_cursor_while_another_group_member_finishes() {
    for with_tail in [false, true] {
        timeout(Duration::from_secs(8), overloaded_group(with_tail))
            .await
            .expect("queued updates must drain without re-fetching the batch");
    }
}

async fn overloaded_group(with_tail: bool) {
    let (listener, api) = server().await;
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
    let bot = app(api.clone());
    let actors = Registry::new(bot, || ())
        .mailbox_capacity(1)
        .max_in_flight(5)
        .start()
        .expect("registry");

    // Withhold the HTTP response for A1. A2 occupies the single waiting slot.
    let first = actors.try_dispatch(a.text(40, "A1")).expect("admit A1");
    let a1 = expect_echo(&listener, "A1").await;
    let mut running = Polling::new(api, actors.clone())
        .offset(41)
        .start()
        .expect("poller");
    let mut progress = running.subscribe();
    let (stream, params) = startup(&listener).await;
    assert_eq!(params, json!({"offset": 41, "limit": 4, "timeout": 30}));
    let mut batch = vec![a.text(41, "A2"), a.text(43, "A3"), b.text(44, "B1")];
    if with_tail {
        batch.push(a.text(49, "A4"));
    }
    respond(stream, json!(batch)).await;

    let sent = json!(a.message(100, "sent"));
    respond(expect_echo(&listener, "B1").await, sent.clone()).await;
    // The FIFO snapshot is a completion barrier for B1.
    let b_key = SessionKey::ChatSender(b.chat_id, b.user_id);
    assert_eq!(actors.session(&b_key).await.expect("read B"), Some(()));
    assert_eq!(actors.in_flight(), 2);
    assert_eq!(running.offset(), 42);

    respond(a1, sent.clone()).await;
    first.await.expect("A1 completed");
    progress
        .wait_for(|p| p.offset == 45)
        .await
        .expect("A3 queued behind A2");
    assert_eq!(actors.in_flight(), 2);
    let (active, queued, offset) = if with_tail {
        respond(expect_echo(&listener, "A2").await, sent.clone()).await;
        progress
            .wait_for(|p| p.offset == 50)
            .await
            .expect("A4 queued behind A3");
        ("A3", "A4", 50)
    } else {
        ("A2", "A3", 45)
    };

    // Admission, not completion, allows the next poll. The running echo and
    // getUpdates can reach the server in either order; hold both open.
    let mut echo = None;
    let mut poll = None;
    for _ in 0..2 {
        let (stream, method, params) = request(&listener).await;
        match method.as_str() {
            "sendMessage" => {
                assert_eq!(params["text"], active);
                echo = Some(stream);
            }
            "getUpdates" => {
                assert_eq!(params["offset"], offset);
                poll = Some(stream);
            }
            _ => panic!("unexpected {method}"),
        }
    }
    let mut pending = poll.expect("next poll");
    respond(echo.expect("active turn"), sent.clone()).await;
    respond(expect_echo(&listener, queued).await, sent).await;
    running.stop();
    running.wait().await.expect("all turns drained");
    assert_eq!(actors.in_flight(), 0);
    assert_eq!(pending.read(&mut [0]).await.expect("EOF"), 0);
}
