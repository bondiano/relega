//! Standalone echo verification: offline conversation assertions and live process
//! polling against a local Bot API 10.5 server with SIGINT graceful shutdown.

use std::process::{Command, Stdio};
use std::time::Duration;

use relega::telegram::client::requests::SendMessage;
use relega_standalone_echo::app;
use relega_testing::factory::{self, Factory};
use relega_testing::mock;
use relega_testing::{complete, conversation};
use serde_json::{Value, from_slice, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

#[test]
fn offline_conversation_handles_start_help_and_two_texts_with_exact_requests() {
    conversation()
        .in_chat(-7, "supergroup")
        .as_user(1)
        .send("/start")
        .expect_request(SendMessage::new(
            -7,
            "Welcome! Send me any text and I will echo it back.",
        ))
        .send("/help")
        .expect_request(SendMessage::new(
            -7,
            "Commands: /start, /help. Any other text is echoed.",
        ))
        .send("first message")
        .expect_request(SendMessage::new(-7, "first message"))
        .as_user(2)
        .send("second message")
        .expect_request(SendMessage::new(-7, "second message"))
        .run(app, || ());

    // Swapping recipient while keeping text identical pinpoints the failing turn.
    let (client, calls) = mock::message_client();
    let bot = app(client);
    let err = complete(
        conversation()
            .in_chat(-7, "supergroup")
            .send("same text")
            .expect_request(SendMessage::new(999, "same text"))
            .try_run_with(&bot, || (), &calls),
    )
    .expect_err("wrong recipient must fail")
    .to_string();
    assert!(err.contains("turn 1"), "{err}");
    assert!(err.contains("chat_id: expected 999, got -7"), "{err}");
}

async fn read_request(listener: &TcpListener) -> (TcpStream, String, Value) {
    let (stream, _) = listener.accept().await.expect("accept");
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.expect("request line");
    let method = line
        .strip_prefix("POST /bot123:standalone/")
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

#[cfg(unix)]
#[tokio::test]
async fn standalone_binary_polls_local_bot_api_and_exits_cleanly_on_sigint() {
    timeout(Duration::from_secs(15), run_live_process())
        .await
        .expect("standalone echo binary timed out");
}

#[cfg(unix)]
async fn run_live_process() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let bin = env!("CARGO_BIN_EXE_relega-standalone-echo");

    let child = Command::new(bin)
        .env("BOT_TOKEN", "123:standalone")
        .env("BOT_API_BASE_URL", format!("http://{addr}"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn standalone echo binary");

    let fixture = Factory {
        chat_id: -7,
        user_id: 1,
        chat_type: "supergroup".into(),
        ..Factory::default()
    };

    // 1. Bot API 10.5 startup: getMe -> BotFullInfo, deleteWebhook -> true, first getUpdates.
    let (stream, method, params) = read_request(&listener).await;
    assert_eq!(method, "getMe");
    assert_eq!(params, json!({}));
    respond(stream, json!(factory::bot(5))).await;

    let (stream, method, _params) = read_request(&listener).await;
    assert_eq!(method, "deleteWebhook");
    respond(stream, json!(true)).await;

    let (stream, method, params) = read_request(&listener).await;
    assert_eq!(method, "getUpdates");
    assert_eq!(params["offset"], 0);
    respond(
        stream,
        json!([
            fixture.text(41, "/start"),
            fixture.text(42, "/help"),
            fixture.text(43, "alpha"),
            fixture.text(44, "beta"),
        ]),
    )
    .await;

    // 2. Collect all 4 replies and the follow-up long poll requesting offset = 45.
    let mut replies = Vec::new();
    let mut open_poll = None;
    while replies.len() < 4 || open_poll.is_none() {
        let (stream, method, params) = read_request(&listener).await;
        match method.as_str() {
            "sendMessage" => {
                assert_eq!(params["chat_id"], -7);
                replies.push(params["text"].as_str().expect("text").to_owned());
                respond(stream, json!(fixture.message(200, "sent"))).await;
            }
            "getUpdates" => {
                assert_eq!(params["offset"], 45);
                assert!(open_poll.replace(stream).is_none());
            }
            other => panic!("unexpected Bot API method {other}: {params}"),
        }
    }
    assert_eq!(
        replies,
        [
            "Welcome! Send me any text and I will echo it back.",
            "Commands: /start, /help. Any other text is echoed.",
            "alpha",
            "beta",
        ]
    );

    // 3. Interrupt the active long poll with SIGINT and verify clean code-0 exit with zero extra sends.
    let pid = child.id().to_string();
    let signal_status = Command::new("kill")
        .args(["-INT", &pid])
        .status()
        .expect("send SIGINT");
    assert!(signal_status.success(), "kill -INT failed");

    let mut poll_stream = open_poll.expect("open long poll");
    assert_eq!(
        poll_stream.read(&mut [0]).await.expect("poll socket EOF"),
        0,
        "SIGINT must abort the active long-poll request"
    );

    let output = tokio::task::spawn_blocking(move || child.wait_with_output())
        .await
        .expect("join child")
        .expect("wait child");
    assert!(
        output.status.success(),
        "expected exit code 0 on SIGINT, got {:?}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err(),
        "no extra Bot API requests may arrive after shutdown"
    );
}
