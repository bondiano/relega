//! Exercise the blocking client against a loopback Bot API without an executor.

use std::{
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

use relega_telegram_ureq::{
    Telegram, TransportError, UreqTransport,
    client::{
        ApiErrorKind, ClientError, InputFile, Outcome, Request,
        model::InputMediaPhoto,
        requests::{GetMe, GetUpdates, SendMediaGroup, SendMessage, SendPhoto},
    },
};
use serde_json::{Value, from_slice, json};

const TOKEN: &str = "123:fixture";
const LIMIT: Duration = Duration::from_secs(5);
const SENT: &str =
    r#"{"ok":true,"result":{"message_id":41,"date":123,"chat":{"id":7,"type":"private"}}}"#;

struct Post {
    content_type: String,
    body: Vec<u8>,
}

impl Post {
    fn part(&self, field: &str, filename: Option<&str>) -> &[u8] {
        let boundary = self
            .content_type
            .strip_prefix("multipart/form-data; boundary=")
            .expect("multipart boundary")
            .trim_matches('"');
        let filename = filename.map_or_else(String::new, |name| format!("; filename=\"{name}\""));
        let header = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"{filename}\r\n"
        );
        let find = |bytes: &[u8], marker: &str| {
            bytes
                .windows(marker.len())
                .position(|part| part == marker.as_bytes())
                .expect("multipart marker")
        };
        let part = &self.body[find(&self.body, &header)..];
        let body = &part[find(part, "\r\n\r\n") + 4..];
        &body[..find(body, &format!("\r\n--{boundary}"))]
    }
}

fn accept(listener: &TcpListener) -> TcpStream {
    let start = Instant::now();
    loop {
        match listener.accept() {
            Ok((socket, _)) => return socket,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                assert!(start.elapsed() < LIMIT, "no request on loopback");
                thread::park_timeout(Duration::from_millis(1));
            }
            Err(error) => panic!("accept: {error}"),
        }
    }
}

fn respond(listener: &TcpListener, method: &str, reply: &str) -> Post {
    let socket = accept(listener);
    socket.set_nonblocking(false).expect("blocking socket");
    socket.set_read_timeout(Some(LIMIT)).expect("read timeout");
    socket
        .set_write_timeout(Some(LIMIT))
        .expect("write timeout");
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).expect("request line");
    assert_eq!(
        line,
        format!("POST /prefix/bot{TOKEN}/{method} HTTP/1.1\r\n")
    );
    let mut length = None;
    let mut content_type = None;
    loop {
        line.clear();
        reader.read_line(&mut line).expect("header");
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
    reader.read_exact(&mut body).expect("request body");
    reader.get_mut().write_all(reply.as_bytes()).expect("reply");
    Post {
        content_type: content_type.expect("content type"),
        body,
    }
}

fn exchange<R: Request>(
    prefix: &str,
    request: R,
    reply: &str,
    max_bytes: usize,
) -> (Result<R::Output, ClientError<TransportError>>, Post) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.set_nonblocking(true).expect("nonblocking accept");
    let address = listener.local_addr().expect("local address");
    let transport = UreqTransport::builder(TOKEN)
        .base_url(format!("http://{address}{prefix}"))
        .timeout(LIMIT)
        .max_response_bytes(max_bytes)
        .build()
        .expect("local transport");
    let api = Telegram::new(transport);
    thread::scope(|scope| {
        let server = scope.spawn(|| respond(&listener, R::METHOD, reply));
        let result = api.execute_sync(request);
        let post = server.join().expect("server");
        // The server closes the first socket. A replay or redirect would queue a second one.
        assert_eq!(
            listener
                .accept()
                .expect_err("unexpected second request")
                .kind(),
            ErrorKind::WouldBlock
        );
        (result, post)
    })
}

fn response(status: u16, body: &str) -> String {
    let location = if status == 307 {
        "Location: /replayed\r\n"
    } else {
        ""
    };
    format!(
        "HTTP/1.1 {status} Test\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[test]
fn posts_json_and_decodes_typed_results_with_either_base_slash() {
    let me = r#"{"ok":true,"result":{"id":7,"first_name":"Demo","is_bot":true,"can_join_groups":true,"can_read_all_group_messages":false,"supports_guest_queries":false,"supports_inline_queries":false,"needs_inline_query_location":false,"can_connect_to_business":false,"has_main_web_app":false,"has_topics_enabled":false,"allows_users_to_create_topics":false,"has_topic_sidebar":false,"can_manage_bots":false,"supports_join_request_queries":false}}"#;
    let (result, post) = exchange("/prefix/", GetMe::new(), &response(200, me), me.len());
    let bot = result.expect("getMe");
    assert_eq!(bot.first_name, "Demo");
    assert!(bot.can_join_groups);
    assert_eq!(post.content_type, "application/json");
    assert_eq!(post.body, b"{}");

    let (result, post) = exchange(
        "/prefix",
        SendMessage::new(7, "Hi"),
        &response(200, SENT),
        1024,
    );
    assert_eq!(result.expect("sendMessage").message_id, 41);
    assert_eq!(
        from_slice::<Value>(&post.body).expect("json"),
        json!({"chat_id":7,"text":"Hi"})
    );
}

#[test]
fn non_success_status_preserves_telegram_parameters() {
    for (status, params) in [
        (400, json!({"migrate_to_chat_id":-9})),
        (429, json!({"retry_after":7})),
    ] {
        let body =
            json!({"ok":false,"error_code":status,"description":"Rejected","parameters":params});
        let (result, _) = exchange(
            "/prefix",
            GetMe::new(),
            &response(status, &body.to_string()),
            1024,
        );
        let Err(ClientError::Telegram {
            code,
            description,
            parameters: Some(hints),
            ..
        }) = result
        else {
            panic!("expected Telegram error {status}, got {result:?}");
        };
        assert_eq!(code, i64::from(status));
        assert_eq!(description, "Rejected");
        assert_eq!(hints.retry_after, params["retry_after"].as_i64());
        assert_eq!(
            hints.migrate_to_chat_id,
            params["migrate_to_chat_id"].as_i64()
        );
    }
}

#[test]
fn refuses_redirects_and_distinguishes_gateway_errors_from_malformed_json() {
    for status in [307, 502] {
        let reply = response(status, "<html>gateway</html>");
        let (result, _) = exchange("/prefix", GetMe::new(), &reply, 1024);
        assert!(matches!(result, Err(ClientError::Transport {
            cause: TransportError::Status(actual), transient, ..
        }) if actual == status && transient == (status == 502)));
    }
    let (broken, _) = exchange("/prefix", GetMe::new(), &response(200, "{"), 1024);
    assert!(matches!(broken, Err(ClientError::Decode { .. })));
    let (missing, _) = exchange(
        "/prefix",
        GetMe::new(),
        &response(200, r#"{"ok":true}"#),
        1024,
    );
    assert!(matches!(missing, Err(ClientError::InvalidEnvelope { .. })));
}

#[test]
fn does_not_replay_after_disconnect_or_disclose_the_path() {
    let (result, _) = exchange("/prefix", SendMessage::new(7, "Once"), "", 1024);
    let error = result.expect_err("connection closed before reply");
    let ClientError::Transport {
        cause,
        transient: true,
        ..
    } = &error
    else {
        panic!("expected transient transport error, got {error:?}");
    };
    assert_eq!(error.outcome(), Outcome::Unknown);
    let output = format!("{error} {error:?} {cause} {cause:?}");
    assert!(!output.contains(TOKEN) && !output.contains("prefix"));

    // Same disconnect on getUpdates is Transient; explicit 400 bad parameter is Permanent.
    let (poll_res, _) = exchange("/prefix", GetUpdates::new().offset(10), "", 1024);
    assert_eq!(
        poll_res.expect_err("poll disconnect").outcome(),
        Outcome::Transient
    );

    let bad = r#"{"ok":false,"error_code":400,"description":"Bad Request: chat not found"}"#;
    let (bad_res, _) = exchange(
        "/prefix",
        SendMessage::new(7, "Once"),
        &response(400, bad),
        1024,
    );
    let bad_err = bad_res.expect_err("400");
    assert_eq!(bad_err.outcome(), Outcome::Permanent);
    assert_eq!(bad_err.classify(), ApiErrorKind::ChatNotFound);
}

#[test]
fn long_poll_rejects_an_incompatible_deadline_before_connecting() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.set_nonblocking(true).expect("nonblocking accept");
    let address = listener.local_addr().expect("address");
    let transport = UreqTransport::builder(TOKEN)
        .base_url(format!("http://{address}"))
        .timeout(Duration::from_secs(1))
        .build()
        .expect("transport");
    let api = Telegram::new(transport);
    assert!(matches!(
        api.execute_sync(GetUpdates::new().timeout(30)),
        Err(ClientError::Transport {
            cause: TransportError::PollTimeout { .. },
            transient: false,
            ..
        })
    ));
    assert_eq!(
        listener.accept().expect_err("no connection").kind(),
        ErrorKind::WouldBlock
    );
}

#[test]
fn limits_declared_and_chunked_response_sizes() {
    for payload in [
        "Content-Length: 42\r\n\r\n",
        "Transfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n",
    ] {
        let reply = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n{payload}");
        let (result, _) = exchange("/prefix", GetMe::new(), &reply, 4);
        assert!(matches!(
            result,
            Err(ClientError::Transport {
                cause: TransportError::ResponseTooLarge(4),
                transient: false,
                ..
            })
        ));
    }
}

#[test]
fn uploads_direct_and_nested_files_with_binary_and_json_parts() {
    let bytes = [0, 255, 13, 10, 7];
    let file = || InputFile::bytes("x.jpg", bytes);
    let photo = SendPhoto::new(7, file())
        .caption("Hello! 🌊")
        .disable_notification(false);
    let (result, direct) = exchange("/prefix", photo, &response(200, SENT), 1024);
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
    let (result, nested) = exchange(
        "/prefix",
        album,
        &response(200, r#"{"ok":true,"result":[]}"#),
        1024,
    );
    assert!(result.expect("album").is_empty());
    assert_eq!(nested.part("second", Some("x.jpg")), bytes);
    assert_eq!(
        from_slice::<Value>(nested.part("media", None)).expect("media JSON"),
        json!([{"type":"photo","media":"cached"},{"type":"photo","media":"attach://second"}])
    );
}
