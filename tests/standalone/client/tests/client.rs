//! Loopback verification of the standalone `relega-telegram-client` + `relega-telegram-ureq` consumer
//! without `relega`, `relega-core`, `tokio`, or `reqwest`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread;

use relega_standalone_client::{build_client, greet_bot_sync};
use serde_json::{Value, json};

fn serve_once(listener: &TcpListener, expected_method: &str, result: Value) -> Value {
    let (stream, _) = listener.accept().expect("accept");
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).expect("request line");
    assert!(
        line.starts_with(&format!("POST /bot999:tok/{expected_method} ")),
        "unexpected request line: {line}"
    );
    let mut content_length = 0_usize;
    loop {
        line.clear();
        reader.read_line(&mut line).expect("header");
        if line == "\r\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            content_length = v.trim().parse().expect("content-length");
        }
    }
    let mut body = vec![0_u8; content_length];
    reader.read_exact(&mut body).expect("body");
    let parsed: Value = serde_json::from_slice(&body).expect("json body");

    let payload = json!({ "ok": true, "result": result }).to_string();
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    reader
        .into_inner()
        .write_all(reply.as_bytes())
        .expect("write reply");
    parsed
}

#[test]
fn standalone_client_calls_bot_api_10_5_get_me_and_send_message_without_tokio() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("local addr");

    let server = thread::spawn(move || {
        let p1 = serve_once(
            &listener,
            "getMe",
            json!({
                "id": 77,
                "is_bot": true,
                "first_name": "StandaloneBot",
                "username": "standalone_bot",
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
        );
        assert_eq!(p1, json!({}));

        let p2 = serve_once(
            &listener,
            "sendMessage",
            json!({
                "message_id": 12,
                "date": 1_700_000_000,
                "chat": { "id": 55, "type": "private" },
                "text": "hello standalone"
            }),
        );
        assert_eq!(p2["chat_id"], 55);
        assert_eq!(p2["text"], "hello standalone");
    });

    let client = build_client("999:tok", &format!("http://{addr}")).expect("client");
    let (me, msg) = greet_bot_sync(&client, 55, "hello standalone").expect("calls ok");
    assert_eq!(me.id, 77);
    assert_eq!(me.username.as_deref(), Some("standalone_bot"));
    assert_eq!(msg.message_id, 12);
    server.join().expect("server thread");
}
