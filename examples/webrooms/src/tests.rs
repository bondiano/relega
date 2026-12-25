//! Real loopback HTTP + WebSocket tests covering AC-A3.1, AC-A3.2, AC-A3.3, and R3 health/shutdown.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::http::HeaderName;
use futures_util::{SinkExt, StreamExt};
use relega_room::group::{DEFAULT_BOT_ID, GroupRefusal};
use relega_tokio::HealthStatus;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite::{Error as WsError, Message, client::IntoClientRequest};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, client_async, connect_async};

use super::hub::{Config, RoomService, RoomTurnError};
use super::protocol::{
    CLOSE_GOING_AWAY, CLOSE_REVOKED, CLOSE_SLOW_CONSUMER, ClientFrame, PROTOCOL_VERSION,
    PrivateRole, Scope, ServerFrame, WireAuthor, WireEventKind, WireRoomEvent,
};
use super::{Failure, run_with_service};

type WsClient = WebSocketStream<MaybeTlsStream<TcpStream>>;
type RawWsClient = WebSocketStream<TcpStream>;

const WAIT: Duration = Duration::from_secs(3);

struct TestServer {
    addr: SocketAddr,
    service: Arc<RoomService>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<Result<(), Failure>>,
}

impl TestServer {
    async fn start(config: Config) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let service = RoomService::start(config).await.expect("start service");
        let (stop, closed) = oneshot::channel();
        let task = tokio::spawn(run_with_service(listener, Arc::clone(&service), async {
            let _ = closed.await;
        }));
        Self {
            addr,
            service,
            stop,
            task,
        }
    }

    fn ws_url(&self, room_id: &str) -> String {
        format!("ws://{}/ws/rooms/{room_id}", self.addr)
    }

    async fn http(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> HttpResponse {
        let mut stream = TcpStream::connect(self.addr).await.expect("connect http");
        let payload = body.unwrap_or("");
        let mut raw = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n",
            self.addr,
            payload.len()
        );
        if body.is_some() {
            raw.push_str("Content-Type: application/json\r\n");
        }
        for (name, value) in headers {
            let _ = write!(raw, "{name}: {value}\r\n");
        }
        raw.push_str("\r\n");
        raw.push_str(payload);
        stream.write_all(raw.as_bytes()).await.expect("write http");

        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.expect("read http");
        let text = String::from_utf8(buf).expect("utf8 http");
        let (head, body_part) = text.split_once("\r\n\r\n").expect("http delimiter");
        let mut lines = head.lines();
        let status_line = lines.next().expect("status line");
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .expect("status code")
            .parse()
            .expect("numeric status");
        let mut resp_headers = BTreeMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                resp_headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
            }
        }
        HttpResponse {
            status,
            headers: resp_headers,
            body: body_part.to_owned(),
        }
    }

    async fn login(&self, username: &str) -> AuthCreds {
        let payload = format!(r#"{{"username":"{username}"}}"#);
        let resp = self.http("POST", "/auth/login", &[], Some(&payload)).await;
        assert_eq!(resp.status, 200, "login failed: {}", resp.body);
        let set_cookie = resp
            .headers
            .get("set-cookie")
            .expect("HttpOnly session cookie")
            .clone();
        assert!(set_cookie.contains("HttpOnly"));
        assert!(set_cookie.contains("SameSite=Strict"));
        let cookie_pair = set_cookie.split(';').next().expect("cookie kv").to_owned();
        let json: Value = serde_json::from_str(&resp.body).expect("login json");
        let token = json["token"].as_str().expect("token").to_owned();
        AuthCreds {
            bearer: format!("Bearer {token}"),
            cookie: cookie_pair,
            raw_token: token,
        }
    }

    async fn shutdown(self) {
        let _ = self.stop.send(());
        timeout(WAIT, self.task)
            .await
            .expect("server stopped in time")
            .expect("server task joined")
            .expect("server exited cleanly");
    }
}

struct HttpResponse {
    status: u16,
    headers: BTreeMap<String, String>,
    body: String,
}

struct AuthCreds {
    bearer: String,
    cookie: String,
    raw_token: String,
}

async fn connect_ws(url: &str, header_name: &str, header_val: &str) -> WsClient {
    let mut req = url.into_client_request().expect("ws request");
    req.headers_mut().insert(
        header_name.parse::<HeaderName>().expect("hdr"),
        header_val.parse().expect("hdr val"),
    );
    let (socket, _) = connect_async(req).await.expect("ws connect");
    socket
}

async fn connect_ws_expect_status(url: &str, headers: &[(&str, &str)], expected_status: u16) {
    let mut req = url.into_client_request().expect("ws request");
    for (name, val) in headers {
        req.headers_mut().insert(
            name.parse::<HeaderName>().expect("hdr"),
            val.parse().expect("hdr val"),
        );
    }
    let Err(WsError::Http(resp)) = connect_async(req).await else {
        panic!("expected HTTP {expected_status} rejection before WS upgrade for {url}");
    };
    assert_eq!(resp.status().as_u16(), expected_status);
}

async fn send_client(socket: &mut WsClient, scope: Scope, text: &str) {
    let frame = ClientFrame {
        v: PROTOCOL_VERSION,
        scope,
        text: text.to_owned(),
    };
    let json = serde_json::to_string(&frame).expect("encode client frame");
    socket
        .send(Message::Text(json.into()))
        .await
        .expect("send ws text");
}

async fn recv_frame(socket: &mut WsClient) -> ServerFrame {
    let msg = timeout(WAIT, socket.next())
        .await
        .expect("frame before timeout")
        .expect("socket still open")
        .expect("valid ws frame");
    let Message::Text(text) = msg else {
        panic!("expected JSON text frame, got {msg:?}");
    };
    serde_json::from_str(&text).expect("valid ServerFrame JSON")
}

async fn recv_raw_frame(socket: &mut RawWsClient) -> ServerFrame {
    let msg = timeout(WAIT, socket.next())
        .await
        .expect("raw frame before timeout")
        .expect("raw socket open")
        .expect("valid raw frame");
    let Message::Text(text) = msg else {
        panic!("expected raw JSON text frame, got {msg:?}");
    };
    serde_json::from_str(&text).expect("valid ServerFrame JSON")
}

async fn expect_closed_with(socket: &mut WsClient, expected_code: u16) {
    loop {
        let next = timeout(WAIT, socket.next())
            .await
            .expect("close before timeout");
        match next {
            Some(Ok(Message::Close(Some(frame)))) => {
                assert_eq!(u16::from(frame.code), expected_code);
                return;
            }
            Some(Ok(Message::Text(_))) => {}
            other => panic!("expected Close({expected_code}), got {other:?}"),
        }
    }
}

#[tokio::test]
async fn auth_and_revocation_terminate_both_tabs_and_block_reconnect_and_private_dialog() {
    let server = TestServer::start(Config::default()).await;
    let lobby = server.ws_url("lobby");

    let alice = server.login("alice").await;
    let bob = server.login("bob").await;
    let charlie = server.login("charlie").await;

    // Pre-upgrade guards: unauthenticated -> 401, query token -> 401, missing room -> 404,
    // non-member -> 403, foreign origin -> 403.
    connect_ws_expect_status(&lobby, &[], 401).await;
    let query_leak = format!("{lobby}?token={}", bob.raw_token);
    connect_ws_expect_status(&query_leak, &[], 401).await;
    connect_ws_expect_status(
        &server.ws_url("does-not-exist"),
        &[("authorization", &alice.bearer)],
        404,
    )
    .await;
    connect_ws_expect_status(&lobby, &[("authorization", &charlie.bearer)], 403).await;
    connect_ws_expect_status(
        &lobby,
        &[
            ("authorization", &alice.bearer),
            ("origin", "https://evil.example"),
        ],
        403,
    )
    .await;

    // Open alice + TWO tabs for bob (one via HttpOnly cookie, one via Bearer token).
    let mut alice_ws = connect_ws(&lobby, "authorization", &alice.bearer).await;
    let mut bob_tab1 = connect_ws(&lobby, "cookie", &bob.cookie).await;
    let mut bob_tab2 = connect_ws(&lobby, "authorization", &bob.bearer).await;
    assert!(matches!(
        recv_frame(&mut alice_ws).await,
        ServerFrame::Joined { .. }
    ));
    assert!(matches!(
        recv_frame(&mut bob_tab1).await,
        ServerFrame::Joined { .. }
    ));
    assert!(matches!(
        recv_frame(&mut bob_tab2).await,
        ServerFrame::Joined { .. }
    ));
    assert_eq!(server.service.hub().active_in_room("lobby"), 3);

    // Non-owner bob cannot revoke alice.
    let denied = server
        .http(
            "DELETE",
            "/rooms/lobby/members/alice",
            &[("authorization", &bob.bearer)],
            None,
        )
        .await;
    assert_eq!(denied.status, 403);

    // Owner alice revokes bob -> BOTH tabs lose access immediately with Close 4003.
    let revoked = server
        .http(
            "DELETE",
            "/rooms/lobby/members/bob",
            &[("authorization", &alice.bearer)],
            None,
        )
        .await;
    assert_eq!(revoked.status, 200);

    expect_closed_with(&mut bob_tab1, CLOSE_REVOKED).await;
    expect_closed_with(&mut bob_tab2, CLOSE_REVOKED).await;

    // Alice observes the ordered system revocation event.
    let notice = recv_frame(&mut alice_ws).await;
    assert!(matches!(
        notice,
        ServerFrame::RoomEvent {
            entry: WireRoomEvent {
                author: WireAuthor::System,
                event: WireEventKind::MemberRevoked { ref user },
                ..
            },
            ..
        } if user == "bob"
    ));

    // Reconnecting with the copied room ID is rejected before upgrade (403).
    connect_ws_expect_status(&lobby, &[("cookie", &bob.cookie)], 403).await;
    connect_ws_expect_status(&lobby, &[("authorization", &bob.bearer)], 403).await;

    // Bob's private bot dialog for this room is also blocked after revocation.
    let priv_err = server
        .service
        .send_private_message(&Arc::from("lobby"), &Arc::from("bob"), "/name".into())
        .await
        .expect_err("revoked member blocked from private dialog");
    assert_eq!(priv_err, RoomTurnError::Refusal(GroupRefusal::NotMember));

    // Subscriptions for both revoked tabs were cleaned up.
    assert_eq!(server.service.hub().active_in_room("lobby"), 1);

    drop((alice_ws, bob_tab1, bob_tab2));
    server.shutdown().await;
}

fn assert_shared_order_and_bot_replies(frames: &[ServerFrame]) {
    let mut seqs = Vec::new();
    let mut human_seqs = Vec::new();
    let mut bot_replies = Vec::new();
    let mut saw_visit_total = false;
    for frame in frames {
        let ServerFrame::RoomEvent { entry, .. } = frame else {
            panic!("expected RoomEvent, got {frame:?}");
        };
        seqs.push(entry.seq);
        match (&entry.author, &entry.event) {
            (WireAuthor::User { .. }, WireEventKind::Message { .. }) => {
                human_seqs.push(entry.seq);
            }
            (
                WireAuthor::Bot { id },
                WireEventKind::Message {
                    text,
                    in_reply_to: Some(trigger),
                },
            ) => {
                assert_eq!(id, DEFAULT_BOT_ID);
                bot_replies.push(*trigger);
                if text == "Room visits: 1" {
                    saw_visit_total = true;
                }
            }
            other => panic!("unexpected room entry: {other:?}"),
        }
    }
    assert!(
        seqs.windows(2).all(|w| w[1] == w[0] + 1),
        "contiguous seqs: {seqs:?}"
    );
    human_seqs.sort_unstable();
    bot_replies.sort_unstable();
    // Every human message triggered exactly ONE bot reply.
    assert_eq!(bot_replies, human_seqs);
    assert!(saw_visit_total);
}

#[tokio::test]
async fn concurrent_order_bot_single_reply_no_loop_and_private_form_isolation() {
    let server = TestServer::start(Config::default()).await;
    let lobby = server.ws_url("lobby");
    let alice = server.login("alice").await;
    let bob = server.login("bob").await;
    let charlie = server.login("charlie").await;

    let mut alice_tab1 = connect_ws(&lobby, "authorization", &alice.bearer).await;
    let mut alice_tab2 = connect_ws(&lobby, "cookie", &alice.cookie).await;
    let mut bob_ws = connect_ws(&lobby, "authorization", &bob.bearer).await;
    assert!(matches!(
        recv_frame(&mut alice_tab1).await,
        ServerFrame::Joined { .. }
    ));
    assert!(matches!(
        recv_frame(&mut alice_tab2).await,
        ServerFrame::Joined { .. }
    ));
    assert!(matches!(
        recv_frame(&mut bob_ws).await,
        ServerFrame::Joined { .. }
    ));

    // Alice and Bob send concurrently (2 human messages each -> 4 human + 4 bot = 8 room events).
    let ((), ()) = tokio::join!(
        async {
            send_client(&mut alice_tab1, Scope::Room, "/visit").await;
            send_client(&mut alice_tab1, Scope::Room, "ping room-bot /visit").await;
        },
        async {
            send_client(&mut bob_ws, Scope::Room, "hello from bob").await;
            send_client(&mut bob_ws, Scope::Room, "/help").await;
        }
    );

    let (mut seen_a1, mut seen_a2, mut seen_bob) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..8 {
        seen_a1.push(recv_frame(&mut alice_tab1).await);
        seen_a2.push(recv_frame(&mut alice_tab2).await);
        seen_bob.push(recv_frame(&mut bob_ws).await);
    }
    assert_eq!(seen_a1, seen_a2);
    assert_eq!(seen_a1, seen_bob);
    assert_shared_order_and_bot_replies(&seen_a1);

    // Wait briefly to confirm the bot does NOT trigger an endless self-loop.
    assert!(
        timeout(Duration::from_millis(120), alice_tab1.next())
            .await
            .is_err(),
        "bot must not keep emitting messages after replying once"
    );

    // Private form isolation: Alice registers her name via scope="private".
    for (input, expected_reply) in [
        ("/name", "What is your name?"),
        ("Аня", "Save name Аня?"),
        ("yes", "Done"),
    ] {
        send_client(&mut alice_tab1, Scope::Private, input).await;
        for tab in [&mut alice_tab1, &mut alice_tab2] {
            assert!(matches!(
                recv_frame(tab).await,
                ServerFrame::Private { role: PrivateRole::User, ref text, .. } if text == input
            ));
            assert!(matches!(
                recv_frame(tab).await,
                ServerFrame::Private { role: PrivateRole::Bot, ref text, .. } if text == expected_reply
            ));
        }
    }
    assert!(
        timeout(Duration::from_millis(100), bob_ws.next())
            .await
            .is_err()
    );

    // Bob runs his own independent private form; Alice sees none of it.
    send_client(&mut bob_ws, Scope::Private, "/name").await;
    assert!(matches!(
        recv_frame(&mut bob_ws).await,
        ServerFrame::Private {
            role: PrivateRole::User,
            ..
        }
    ));
    assert!(matches!(
        recv_frame(&mut bob_ws).await,
        ServerFrame::Private { role: PrivateRole::Bot, ref text, .. } if text == "What is your name?"
    ));
    assert!(
        timeout(Duration::from_millis(80), alice_tab1.next())
            .await
            .is_err()
    );

    // Adding charlie and joining exposes only public room history, never private form data.
    let added = server
        .http(
            "POST",
            "/rooms/lobby/members",
            &[("authorization", &alice.bearer)],
            Some(r#"{"user":"charlie"}"#),
        )
        .await;
    assert_eq!(added.status, 200);
    let mut charlie_ws = connect_ws(&lobby, "authorization", &charlie.bearer).await;
    let joined_json =
        serde_json::to_string(&recv_frame(&mut charlie_ws).await).expect("joined json");
    assert!(!joined_json.contains("Аня"));
    assert!(!joined_json.contains("Save name"));

    drop((alice_tab1, alice_tab2, bob_ws, charlie_ws));
    server.shutdown().await;
}

async fn burst_until_slow_reader_evicted(service: &RoomService, healthy: &mut WsClient) -> usize {
    let padding = "x".repeat(1400);
    let mut received = 0_usize;
    for i in 0..600 {
        send_client(healthy, Scope::Room, &format!("msg-{i}-{padding}")).await;
        let (mut saw_human, mut saw_bot) = (false, false);
        while !(saw_human && saw_bot) {
            if let ServerFrame::RoomEvent { entry, .. } = recv_frame(healthy).await {
                match entry.author {
                    WireAuthor::User { .. } => saw_human = true,
                    WireAuthor::Bot { .. } => saw_bot = true,
                    WireAuthor::System => {}
                }
                received += 1;
            }
        }
        if service.hub().active_in_room("lobby") == 1 {
            return received;
        }
    }
    panic!(
        "paused slow reader was not evicted (active={})",
        service.hub().active_in_room("lobby")
    );
}

async fn drain_until_slow_disconnect(socket: &mut RawWsClient) {
    for _ in 0..4096 {
        match timeout(Duration::from_secs(2), socket.next()).await {
            Ok(Some(Ok(Message::Close(Some(frame))))) => {
                assert_eq!(u16::from(frame.code), CLOSE_SLOW_CONSUMER);
                return;
            }
            Ok(None | Some(Err(_) | Ok(Message::Close(None)))) => return,
            Ok(Some(Ok(_))) => {}
            Err(_) => break,
        }
    }
    panic!("evicted slow reader socket did not terminate");
}

#[tokio::test]
async fn slow_reader_is_evicted_without_stalling_others_cleans_up_reconnects_and_shuts_down() {
    let config = Config {
        outgoing_queue_capacity: 4,
        write_timeout: Duration::from_millis(150),
        history_limit: 6,
        ..Config::default()
    };
    let server = TestServer::start(config).await;
    let lobby = server.ws_url("lobby");
    let alice = server.login("alice").await;
    let bob = server.login("bob").await;

    let health = server.http("GET", "/healthz", &[], None).await;
    assert_eq!(health.status, 200);
    let health_json: Value = serde_json::from_str(&health.body).expect("health json");
    assert_eq!(health_json["status"], "healthy");

    let mut alice_ws = connect_ws(&lobby, "authorization", &alice.bearer).await;
    assert!(matches!(
        recv_frame(&mut alice_ws).await,
        ServerFrame::Joined { .. }
    ));

    // Connect bob over a real TcpSocket with a tiny receive buffer so pausing reads
    // produces genuine TCP backpressure that fills the server's bounded outgoing queue.
    let tcp_socket = TcpSocket::new_v4().expect("tcp v4");
    let _ = tcp_socket.set_recv_buffer_size(4096);
    let raw_stream = tcp_socket.connect(server.addr).await.expect("connect slow");
    let mut slow_req = lobby.as_str().into_client_request().expect("slow req");
    slow_req
        .headers_mut()
        .insert("authorization", bob.bearer.parse().expect("bearer"));
    let (mut bob_slow, _) = client_async(slow_req, raw_stream).await.expect("slow ws");
    assert!(matches!(
        recv_raw_frame(&mut bob_slow).await,
        ServerFrame::Joined { .. }
    ));
    assert_eq!(server.service.hub().active_in_room("lobby"), 2);

    // Pause bob while alice sends and keeps receiving uninterrupted.
    let alice_received = burst_until_slow_reader_evicted(&server.service, &mut alice_ws).await;
    assert!(alice_received >= 2);
    drain_until_slow_disconnect(&mut bob_slow).await;
    drop(bob_slow);
    assert_eq!(server.service.hub().active_in_room("lobby"), 1);

    // Slow reader reconnects cleanly, sees bounded history with gap, and resumes live order.
    let mut bob_reconnected = connect_ws(&lobby, "authorization", &bob.bearer).await;
    let ServerFrame::Joined {
        history,
        history_gap,
        ..
    } = recv_frame(&mut bob_reconnected).await
    else {
        panic!("expected joined snapshot on reconnect");
    };
    assert!(history.len() <= 6);
    assert!(history_gap, "bounded ring buffer must report history_gap");

    send_client(&mut alice_ws, Scope::Room, "welcome back bob").await;
    assert_eq!(
        recv_frame(&mut alice_ws).await,
        recv_frame(&mut bob_reconnected).await
    );
    assert_eq!(
        recv_frame(&mut alice_ws).await,
        recv_frame(&mut bob_reconnected).await
    );

    // Graceful shutdown closes active sockets with Going Away (1001) and cleans up state.
    let service = Arc::clone(&server.service);
    server.stop.send(()).expect("signal shutdown");
    for sock in [&mut alice_ws, &mut bob_reconnected] {
        loop {
            match timeout(WAIT, sock.next()).await.expect("shutdown close") {
                Some(Ok(Message::Close(Some(frame)))) => {
                    assert_eq!(u16::from(frame.code), CLOSE_GOING_AWAY);
                    break;
                }
                None | Some(Err(_) | Ok(Message::Close(None))) => break,
                Some(Ok(_)) => {}
            }
        }
    }
    timeout(WAIT, server.task)
        .await
        .expect("server shutdown in time")
        .expect("join server")
        .expect("clean shutdown");
    sleep(Duration::from_millis(10)).await;
    assert_eq!(service.hub().total_active(), 0);
    let post_health = service.health(Duration::from_secs(1)).await;
    assert_eq!(post_health.status, HealthStatus::Unavailable);
    assert_eq!(post_health.http_status_code(), 503);
}

#[tokio::test]
async fn room_http_lifecycle_logout_and_wire_frame_validation() {
    let server = TestServer::start(Config::default()).await;
    let alice = server.login("alice").await;
    let charlie = server.login("charlie").await;

    // `/auth/me` returns the authenticated user; `/rooms` shows only rooms they belong to.
    let me = server
        .http("GET", "/auth/me", &[("authorization", &alice.bearer)], None)
        .await;
    assert_eq!(me.status, 200);
    assert!(me.body.contains("\"alice\""));

    let charlie_rooms = server
        .http("GET", "/rooms", &[("authorization", &charlie.bearer)], None)
        .await;
    assert_eq!(charlie_rooms.status, 200);
    assert_eq!(charlie_rooms.body, "[]");

    // Charlie creates a new room and owns it; alice cannot access it until added.
    let created = server
        .http(
            "POST",
            "/rooms",
            &[("authorization", &charlie.bearer)],
            Some(r#"{"room_id":"team-alpha"}"#),
        )
        .await;
    assert_eq!(created.status, 201);
    connect_ws_expect_status(
        &server.ws_url("team-alpha"),
        &[("authorization", &alice.bearer)],
        403,
    )
    .await;

    // Unsupported version & malformed JSON return structured Error frames without killing the socket.
    let mut charlie_ws = connect_ws(
        &server.ws_url("team-alpha"),
        "authorization",
        &charlie.bearer,
    )
    .await;
    assert!(matches!(
        recv_frame(&mut charlie_ws).await,
        ServerFrame::Joined { .. }
    ));
    charlie_ws
        .send(Message::Text("not-json".into()))
        .await
        .expect("send bad json");
    assert!(matches!(
        recv_frame(&mut charlie_ws).await,
        ServerFrame::Error { ref code, .. } if code == "bad_json"
    ));
    charlie_ws
        .send(Message::Text(
            r#"{"v":2,"scope":"room","text":"hi"}"#.into(),
        ))
        .await
        .expect("send v2");
    assert!(matches!(
        recv_frame(&mut charlie_ws).await,
        ServerFrame::Error { ref code, .. } if code == "unsupported_version"
    ));

    // Logout invalidates the session token for subsequent HTTP & WS requests.
    let out = server
        .http(
            "POST",
            "/auth/logout",
            &[("authorization", &charlie.bearer)],
            None,
        )
        .await;
    assert_eq!(out.status, 204);
    let after_logout = server
        .http(
            "GET",
            "/auth/me",
            &[("authorization", &charlie.bearer)],
            None,
        )
        .await;
    assert_eq!(after_logout.status, 401);

    drop(charlie_ws);
    server.shutdown().await;
}
