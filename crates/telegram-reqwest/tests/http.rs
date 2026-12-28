//! Exercise the real transport exclusively over loopback.

use std::time::Duration;

use relega_telegram_client::model::{BotFullInfo, InputMediaPhoto};
use relega_telegram_client::requests::{GetMe, GetUpdates, SendMediaGroup, SendMessage, SendPhoto};
use relega_telegram_client::{
    ApiErrorKind, Client, ClientError, Execute, InputFile, Outcome, Request,
};
use relega_telegram_reqwest::{ReqwestTransport, TransportError};
use serde_json::{Value, from_slice, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

const LIMIT: Duration = Duration::from_secs(5);
const SENT: &str =
    r#"{"ok":true,"result":{"message_id":41,"date":123,"chat":{"id":7,"type":"private"}}}"#;

async fn server(prefix: &str) -> (TcpListener, Client<ReqwestTransport>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("local address");
    let transport = ReqwestTransport::builder("123:test_secret")
        .base_url(format!("http://{address}{prefix}"))
        .build()
        .expect("local transport");
    (listener, Client::new(transport))
}

struct Post {
    content_type: String,
    body: Vec<u8>,
}

impl Post {
    fn part(&self, field: &str, filename: Option<&str>) -> &[u8] {
        let boundary = self
            .content_type
            .strip_prefix("multipart/form-data; boundary=")
            .expect("form");
        let file = filename.map_or_else(String::new, |name| format!("; filename=\"{name}\""));
        let header = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"{file}\r\n\r\n"
        );
        let end = format!("\r\n--{boundary}");
        let position = |bytes: &[u8], marker: &str| {
            bytes
                .windows(marker.len())
                .position(|w| w == marker.as_bytes())
                .expect("form marker")
        };
        let data = &self.body[position(&self.body, &header) + header.len()..];
        &data[..position(data, &end)]
    }
}

async fn receive(listener: &TcpListener, method: &str) -> (TcpStream, Post) {
    let (stream, _) = listener.accept().await.expect("accept");
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.expect("request line");
    assert_eq!(
        line,
        format!("POST /prefix/bot123:test_secret/{method} HTTP/1.1\r\n")
    );
    let mut length = None;
    let mut content_type = None;
    loop {
        line.clear();
        reader.read_line(&mut line).await.expect("header");
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').expect("header field");
        if key.eq_ignore_ascii_case("content-length") {
            length = Some(value.trim().parse::<usize>().expect("body length"));
        } else if key.eq_ignore_ascii_case("content-type") {
            content_type = Some(value.trim().to_owned());
        }
    }
    let mut body = vec![0; length.expect("known body length")];
    reader.read_exact(&mut body).await.expect("request body");
    (
        reader.into_inner(),
        Post {
            content_type: content_type.expect("content type"),
            body,
        },
    )
}

async fn exchange<R: Request>(
    prefix: &str,
    request: R,
    status: u16,
    body: &str,
) -> (Result<R::Output, ClientError<TransportError>>, Post) {
    let (listener, client) = server(prefix).await;
    let reply = async {
        let (mut socket, post) = receive(&listener, R::METHOD).await;
        let location = if status == 307 {
            "Location: /replayed\r\n"
        } else {
            ""
        };
        let content_type = if status == 502 {
            "text/html"
        } else {
            "application/json"
        };
        let response = format!(
            "HTTP/1.1 {status} Test\r\n{location}Content-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        socket
            .write_all(response.as_bytes())
            .await
            .expect("respond");
        post
    };
    timeout(LIMIT, async {
        tokio::join!(client.execute(request), reply)
    })
    .await
    .expect("one HTTP exchange")
}

#[tokio::test]
async fn posts_json_with_or_without_a_trailing_base_slash() {
    let me = r#"{"ok":true,"result":{"id":7,"first_name":"Demo","is_bot":true,"can_join_groups":true,"can_read_all_group_messages":false,"supports_guest_queries":false,"supports_inline_queries":false,"needs_inline_query_location":false,"can_connect_to_business":false,"has_main_web_app":false,"has_topics_enabled":false,"allows_users_to_create_topics":false,"has_topic_sidebar":false,"can_manage_bots":false,"supports_join_request_queries":false}}"#;
    let (result, post) = exchange("/prefix/", GetMe::new(), 200, me).await;
    let bot: BotFullInfo = result.expect("getMe");
    assert_eq!(bot.first_name, "Demo");
    assert!(bot.can_join_groups);
    assert_eq!(post.content_type, "application/json");
    assert_eq!(post.body, b"{}");

    let (result, post) = exchange("/prefix", SendMessage::new(7, "Hi"), 200, SENT).await;
    assert_eq!(result.expect("sendMessage").message_id, 41);
    assert_eq!(
        from_slice::<Value>(&post.body).expect("json"),
        json!({"chat_id":7,"text":"Hi"})
    );
}

#[tokio::test]
async fn preserves_telegram_errors_even_on_non_success_statuses() {
    for (code, parameters) in [
        (400, json!({"migrate_to_chat_id":-9})),
        (429, json!({"retry_after":7})),
    ] {
        let body =
            json!({"ok":false,"error_code":code,"description":"Rejected","parameters":parameters});
        let (result, _) = exchange("/prefix", GetMe::new(), code, &body.to_string()).await;
        let Err(ClientError::Telegram {
            code: actual,
            description,
            parameters: Some(hints),
            ..
        }) = result
        else {
            panic!("expected Telegram error {code}, got {result:?}");
        };
        assert_eq!(actual, i64::from(code));
        assert_eq!(description, "Rejected");
        assert_eq!(hints.retry_after, parameters["retry_after"].as_i64());
        assert_eq!(
            hints.migrate_to_chat_id,
            parameters["migrate_to_chat_id"].as_i64()
        );
    }
}

#[tokio::test]
async fn separates_http_failures_from_decode_and_envelope_errors() {
    for status in [307, 502] {
        let (result, _) = exchange("/prefix", GetMe::new(), status, "<html>gateway</html>").await;
        assert!(
            matches!(result, Err(ClientError::Transport { cause: TransportError::Status(s), .. }) if s == status)
        );
    }
    let (broken, _) = exchange("/prefix", GetMe::new(), 200, "{").await;
    assert!(matches!(broken, Err(ClientError::Decode { .. })));
    let (missing, _) = exchange("/prefix", GetMe::new(), 200, r#"{"ok":true}"#).await;
    assert!(matches!(missing, Err(ClientError::InvalidEnvelope { .. })));
}

#[tokio::test]
async fn does_not_resend_after_disconnect() {
    let (listener, client) = server("/prefix").await;
    timeout(LIMIT, async {
        let send = client.execute(SendMessage::new(7, "Once"));
        tokio::pin!(send);
        tokio::select! {
            result = &mut send => panic!("sent without server: {result:?}"),
            request = receive(&listener, "sendMessage") => drop(request),
        }
        tokio::select! {
            biased;
            _ = listener.accept() => panic!("repeated request after disconnect"),
            result = send => {
                let err = result.expect_err("disconnect");
                assert!(matches!(
                    err,
                    ClientError::Transport { cause: TransportError::Network, .. }
                ));
                assert_eq!(err.outcome(), Outcome::Unknown);
            }
        }
    })
    .await
    .expect("disconnect must complete");

    // Same server disconnect on idempotent getUpdates yields Outcome::Transient,
    // while explicit 400 invalid parameter yields Outcome::Permanent.
    timeout(LIMIT, async {
        let poll = client.execute(GetUpdates::new().offset(10));
        tokio::pin!(poll);
        tokio::select! {
            result = &mut poll => panic!("polled without server: {result:?}"),
            request = receive(&listener, "getUpdates") => drop(request),
        }
        let err = poll.await.expect_err("poll disconnect");
        assert_eq!(err.outcome(), Outcome::Transient);
    })
    .await
    .expect("poll disconnect");

    let bad_param = r#"{"ok":false,"error_code":400,"description":"Bad Request: chat not found"}"#;
    let (res, _) = exchange("/prefix", SendMessage::new(7, "Hi"), 400, bad_param).await;
    let err = res.expect_err("400");
    assert_eq!(err.outcome(), Outcome::Permanent);
    assert_eq!(err.classify(), ApiErrorKind::ChatNotFound);
}

#[tokio::test]
async fn dropping_a_long_poll_releases_the_connection() {
    let (listener, client) = server("/prefix").await;
    timeout(LIMIT, async {
        let (mut socket, post) = tokio::select! {
            result = client.execute(GetUpdates::new().timeout(60)) => panic!("unexpected response: {result:?}"),
            incoming = receive(&listener, "getUpdates") => incoming,
        };
        assert_eq!(from_slice::<Value>(&post.body).expect("json"), json!({"timeout":60}));
        assert_eq!(socket.read(&mut [0]).await.expect("EOF"), 0);
    }).await.expect("cancelled request must release its socket");
}

#[tokio::test]
async fn direct_and_nested_uploads_preserve_bytes_and_parameter_encoding() {
    let bytes = [0, 255, 13, 10, 7];
    let file = || InputFile::bytes("x.jpg", bytes);
    let photo = SendPhoto::new(7, file())
        .caption("Hello! 🌊")
        .disable_notification(false);
    let (result, direct) = exchange("/prefix", photo, 200, SENT).await;
    assert_eq!(result.expect("photo").message_id, 41);
    assert_eq!(direct.part("chat_id", None), b"7");
    assert_eq!(direct.part("caption", None), "Hello! 🌊".as_bytes());
    assert_eq!(direct.part("disable_notification", None), b"false");
    assert_eq!(direct.part("photo", Some("x.jpg")), bytes);

    let album = SendMediaGroup::new(
        7,
        vec![
            InputMediaPhoto::new("cached").into(),
            InputMediaPhoto::new("attach://second").into(),
        ],
    )
    .attach("second", file());
    let (result, nested) = exchange("/prefix", album, 200, r#"{"ok":true,"result":[]}"#).await;
    assert!(result.expect("album").is_empty());
    assert_ne!(direct.content_type, nested.content_type);
    assert_eq!(nested.part("second", Some("x.jpg")), bytes);
    assert_eq!(
        from_slice::<Value>(nested.part("media", None)).expect("media JSON"),
        json!([{"type":"photo","media":"cached"},{"type":"photo","media":"attach://second"}])
    );
}

#[tokio::test]
async fn limits_both_known_length_and_chunked_responses() {
    for headers_and_body in [
        "Content-Length: 42\r\n\r\n",
        "Transfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n",
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("loopback");
        let address = listener.local_addr().expect("local address");
        let transport = ReqwestTransport::builder("123:test_secret")
            .base_url(format!("http://{address}/prefix"))
            .max_response_bytes(4)
            .build()
            .expect("transport");
        let api = Client::new(transport);
        let reply = async {
            let (mut socket, _) = receive(&listener, "getMe").await;
            let response = format!("HTTP/1.1 200 OK\r\n{headers_and_body}");
            socket
                .write_all(response.as_bytes())
                .await
                .expect("respond");
        };
        let (result, ()) = timeout(LIMIT, async {
            tokio::join!(api.execute(GetMe::new()), reply)
        })
        .await
        .expect("bounded exchange");
        assert!(matches!(
            result,
            Err(ClientError::Transport {
                cause: TransportError::ResponseTooLarge(4),
                ..
            })
        ));
    }
}
