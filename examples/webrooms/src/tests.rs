//! Real loopback HTTP + WebSocket tests covering authentication, revocation,
//! shared room ordering, pluggable bots (`room-bot`, `timer-bot`), private form
//! isolation & inactivity auto-timeout (`ActorTimers`), typing signals (`SignalQueue`),
//! live `/debug/actors` inspector, slow-reader eviction, health/shutdown, durable
//! restart recovery, idempotent retries, two-phase cursor replay (>32 missed events)
//! with compaction gaps, live 3-voter cluster handoff, and wire version validation.

use std::collections::{BTreeMap, BTreeSet};
#[cfg(feature = "durable")]
use std::env;
use std::fmt::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
#[cfg(feature = "durable")]
use std::process::Command as OsCommand;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::http::HeaderName;
use futures_util::{SinkExt, StreamExt};
use relega_cluster::{Command as ClusterCommand, NodeId, Outcome, Owner, Worker};
use relega_cluster_net::tls::test_pki::generate_cluster_pki;
use relega_cluster_net::{ClusterNode, NodeConfig};
use relega_room::group::{
    Author, DEFAULT_BOT_ID, EventKind, GroupRefusal, RoomEvent, TIMER_BOT_ID,
};
#[cfg(feature = "durable")]
use relega_sqlite::SqliteDurableHost;
use relega_tokio::{
    CLOSE_CODE_REVOKED, CLOSE_CODE_SHUTDOWN, CLOSE_CODE_SLOW_CONSUMER, HealthStatus,
};
use serde_json::Value;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
#[cfg(feature = "durable")]
use tokio::runtime::Runtime;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
#[cfg(feature = "durable")]
use tokio::task::spawn_blocking;
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite::{Error as WsError, Message, client::IntoClientRequest};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, client_async, connect_async};

use super::protocol::{
    ClientFrame, CommittedEventsResponse, PROTOCOL_VERSION, PrivateRole, Scope, ServerFrame,
    SignalKind, WireReceiptStatus,
};
use super::service::{
    AfterAdmitHook, Config, RoomService, RoomTurnError, private_cluster_aggregate, private_key,
};
use super::{Failure, run_with_service};

/// Deterministic test pause gate injected into [`Config::after_private_admit`] via DI.
#[derive(Default)]
struct AfterAdmitPause {
    paused: AtomicBool,
    admitted: AtomicBool,
    admitted_notify: Notify,
    resume_notify: Notify,
}

impl AfterAdmitPause {
    fn set_paused(&self, paused: bool) {
        if paused {
            self.admitted.store(false, Ordering::SeqCst);
        }
        self.paused.store(paused, Ordering::SeqCst);
        if !paused {
            self.resume_notify.notify_waiters();
        }
    }

    async fn wait_admitted(&self) {
        loop {
            let notified = self.admitted_notify.notified();
            if self.admitted.load(Ordering::SeqCst) {
                return;
            }
            notified.await;
        }
    }

    async fn maybe_pause(&self) {
        if self.paused.load(Ordering::SeqCst) {
            self.admitted.store(true, Ordering::SeqCst);
            self.admitted_notify.notify_waiters();
            while self.paused.load(Ordering::SeqCst) {
                let notified = self.resume_notify.notified();
                if !self.paused.load(Ordering::SeqCst) {
                    break;
                }
                notified.await;
            }
        }
    }

    fn hook(self: &Arc<Self>) -> AfterAdmitHook {
        let gate = Arc::clone(self);
        Arc::new(move |_key, _seq| {
            let gate = Arc::clone(&gate);
            Box::pin(async move { gate.maybe_pause().await })
        })
    }
}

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
    let frame = ClientFrame::Command {
        v: PROTOCOL_VERSION,
        scope,
        command_id: None,
        text: text.to_owned(),
    };
    let json = serde_json::to_string(&frame).expect("encode client frame");
    socket
        .send(Message::Text(json.into()))
        .await
        .expect("send ws text");
}

async fn send_client_with_id(socket: &mut WsClient, scope: Scope, command_id: &str, text: &str) {
    let frame = ClientFrame::Command {
        v: PROTOCOL_VERSION,
        scope,
        command_id: Some(command_id.to_owned()),
        text: text.to_owned(),
    };
    let json = serde_json::to_string(&frame).expect("encode client frame");
    socket
        .send(Message::Text(json.into()))
        .await
        .expect("send ws text");
}

async fn send_ack_cursor(socket: &mut WsClient, cursor: u64) {
    let frame = ClientFrame::AckCursor {
        v: PROTOCOL_VERSION,
        ack_cursor: cursor,
    };
    let json = serde_json::to_string(&frame).expect("encode ack");
    socket
        .send(Message::Text(json.into()))
        .await
        .expect("send ack");
}

async fn send_typing(socket: &mut WsClient, active: bool) {
    let frame = ClientFrame::Signal {
        v: PROTOCOL_VERSION,
        kind: SignalKind::Typing { active },
    };
    let json = serde_json::to_string(&frame).expect("encode signal");
    socket
        .send(Message::Text(json.into()))
        .await
        .expect("send signal");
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

async fn connect_joined_ws(url: &str, bearer: &str) -> WsClient {
    let mut ws = connect_ws(url, "authorization", bearer).await;
    assert!(matches!(
        recv_frame(&mut ws).await,
        ServerFrame::Joined { .. }
    ));
    ws
}

#[tokio::test]
async fn auth_and_revocation_terminate_both_tabs_and_block_reconnect_and_private_dialog() {
    let server = TestServer::start(Config::default()).await;
    let lobby = server.ws_url("lobby");

    let alice = server.login("alice").await;
    let bob = server.login("bob").await;
    let charlie = server.login("charlie").await;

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

    let mut alice_ws = connect_joined_ws(&lobby, &alice.bearer).await;
    let mut bob_tab1 = connect_ws(&lobby, "cookie", &bob.cookie).await;
    assert!(matches!(
        recv_frame(&mut bob_tab1).await,
        ServerFrame::Joined { .. }
    ));
    let mut bob_tab2 = connect_joined_ws(&lobby, &bob.bearer).await;
    let lobby_key: Arc<str> = Arc::from("lobby");
    assert_eq!(server.service.hub().active_in_topic(&lobby_key), 3);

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

    expect_closed_with(&mut bob_tab1, CLOSE_CODE_REVOKED).await;
    expect_closed_with(&mut bob_tab2, CLOSE_CODE_REVOKED).await;

    let notice = recv_frame(&mut alice_ws).await;
    assert!(matches!(
        notice,
        ServerFrame::RoomEvent {
            entry: RoomEvent {
                author: Author::System,
                kind: EventKind::MemberRevoked { ref user },
                ..
            },
            ..
        } if user == "bob"
    ));

    connect_ws_expect_status(&lobby, &[("cookie", &bob.cookie)], 403).await;
    connect_ws_expect_status(&lobby, &[("authorization", &bob.bearer)], 403).await;

    let priv_err = server
        .service
        .send_private_message("lobby", "bob", None, "/name".into())
        .await
        .expect_err("revoked member blocked from private dialog");
    assert_eq!(priv_err, RoomTurnError::Refusal(GroupRefusal::NotMember));
    assert_eq!(server.service.hub().active_in_topic(&lobby_key), 1);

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
        match (&entry.author, &entry.kind) {
            (Author::User(_), EventKind::Message { .. }) => human_seqs.push(entry.seq),
            (
                Author::Bot(id),
                EventKind::Message {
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

    let mut alice_tab1 = connect_joined_ws(&lobby, &alice.bearer).await;
    let mut alice_tab2 = connect_ws(&lobby, "cookie", &alice.cookie).await;
    assert!(matches!(
        recv_frame(&mut alice_tab2).await,
        ServerFrame::Joined { .. }
    ));
    let mut bob_ws = connect_joined_ws(&lobby, &bob.bearer).await;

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

    // Adding charlie exposes only public room history, never private form data.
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
    let lobby_key: Arc<str> = Arc::from("lobby");
    let padding = "x".repeat(1400);
    let mut received = 0_usize;
    for i in 0..600 {
        send_client(healthy, Scope::Room, &format!("msg-{i}-{padding}")).await;
        let (mut saw_human, mut saw_bot) = (false, false);
        while !(saw_human && saw_bot) {
            if let ServerFrame::RoomEvent { entry, .. } = recv_frame(healthy).await {
                match entry.author {
                    Author::User(_) => saw_human = true,
                    Author::Bot(_) => saw_bot = true,
                    Author::System => {}
                }
                received += 1;
            }
        }
        if service.hub().active_in_topic(&lobby_key) == 1 {
            return received;
        }
    }
    panic!(
        "paused slow reader was not evicted (active={})",
        service.hub().active_in_topic(&lobby_key)
    );
}

async fn drain_until_slow_disconnect(socket: &mut RawWsClient) {
    for _ in 0..4096 {
        match timeout(Duration::from_secs(2), socket.next()).await {
            Ok(Some(Ok(Message::Close(Some(frame))))) => {
                assert_eq!(u16::from(frame.code), CLOSE_CODE_SLOW_CONSUMER);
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
    let lobby_key: Arc<str> = Arc::from("lobby");
    let alice = server.login("alice").await;
    let bob = server.login("bob").await;

    let health = server.http("GET", "/healthz", &[], None).await;
    assert_eq!(health.status, 200);
    let health_json: Value = serde_json::from_str(&health.body).expect("health json");
    assert_eq!(health_json["status"], "healthy");

    let mut alice_ws = connect_joined_ws(&lobby, &alice.bearer).await;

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
    assert_eq!(server.service.hub().active_in_topic(&lobby_key), 2);

    let alice_received = burst_until_slow_reader_evicted(&server.service, &mut alice_ws).await;
    assert!(alice_received >= 2);
    drain_until_slow_disconnect(&mut bob_slow).await;
    drop(bob_slow);
    assert_eq!(server.service.hub().active_in_topic(&lobby_key), 1);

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

    let service = Arc::clone(&server.service);
    server.stop.send(()).expect("signal shutdown");
    for sock in [&mut alice_ws, &mut bob_reconnected] {
        loop {
            match timeout(WAIT, sock.next()).await.expect("shutdown close") {
                Some(Ok(Message::Close(Some(frame)))) => {
                    assert_eq!(u16::from(frame.code), CLOSE_CODE_SHUTDOWN);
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
    let post_health = service.system().health(Duration::from_secs(1)).await;
    assert_eq!(post_health.status, HealthStatus::Unavailable);
    assert_eq!(post_health.http_status_code(), 503);
}

#[tokio::test]
async fn room_http_lifecycle_logout_and_wire_frame_validation() {
    let server = TestServer::start(Config::default()).await;
    let alice = server.login("alice").await;
    let charlie = server.login("charlie").await;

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

    let mut charlie_ws = connect_joined_ws(&server.ws_url("team-alpha"), &charlie.bearer).await;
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
            r#"{"type":"command","v":1,"scope":"room","text":"hi"}"#.into(),
        ))
        .await
        .expect("send obsolete v1");
    assert!(matches!(
        recv_frame(&mut charlie_ws).await,
        ServerFrame::Error { ref code, .. } if code == "unsupported_version"
    ));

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

// ============================================================================
// Showcase Features: Pluggable timer-bot, Private ActorTimers timeout,
// Presence SignalQueue, and Live /debug/actors Inspector
// ============================================================================

#[tokio::test]
async fn timer_bot_private_inactivity_timeout_typing_signals_and_live_inspector() {
    let server = TestServer::start(Config {
        private_inactivity_timeout: Some(Duration::from_millis(250)),
        ..Config::default()
    })
    .await;
    let lobby = server.ws_url("lobby");
    let alice = server.login("alice").await;
    let bob = server.login("bob").await;

    let mut alice_ws = connect_joined_ws(&lobby, &alice.bearer).await;
    let mut bob_ws = connect_joined_ws(&lobby, &bob.bearer).await;

    // 1. Ephemeral typing signal via PresenceActor (#[actor] + SignalQueue) reaches Bob without
    //    mutating the durable room stream!
    send_typing(&mut alice_ws, true).await;
    let sig_bob = recv_frame(&mut bob_ws).await;
    assert_eq!(
        sig_bob,
        ServerFrame::Signal {
            v: PROTOCOL_VERSION,
            room_id: String::from("lobby"),
            user: String::from("alice"),
            kind: SignalKind::Typing { active: true },
        }
    );
    let _ = recv_frame(&mut alice_ws).await; // alice also observes broadcast
    let (_coalesced, dropped) = server
        .service
        .presence_stats("lobby")
        .await
        .expect("presence stats");
    assert_eq!(dropped, 0);

    // 2. Pluggable timer-bot handles `/remind 1s check actors` via ActorTimers + SelfHandle::tell!
    send_client(&mut alice_ws, Scope::Room, "/remind 1s check actors").await;
    let mut saw_timer_ack = false;
    let mut saw_timer_fire = false;
    for _ in 0..3 {
        let frame = recv_frame(&mut bob_ws).await;
        if let ServerFrame::RoomEvent { entry, .. } = frame
            && let Author::Bot(id) = entry.author
            && let EventKind::Message {
                text, in_reply_to, ..
            } = entry.kind
        {
            assert_eq!(id, TIMER_BOT_ID);
            if in_reply_to.is_some() && text.contains("reminder armed for 1s") {
                saw_timer_ack = true;
            } else if in_reply_to.is_none() && text.contains("⏰ @alice: check actors") {
                saw_timer_fire = true;
            }
        }
    }
    assert!(saw_timer_ack && saw_timer_fire);
    // Drain the same 3 frames on alice_ws.
    for _ in 0..3 {
        let _ = recv_frame(&mut alice_ws).await;
    }

    // 3. Private dialog starts `/name` -> `Anya` (Confirm stage) -> inspect `/debug/actors`!
    send_client(&mut alice_ws, Scope::Private, "/name").await;
    for _ in 0..2 {
        let _ = recv_frame(&mut alice_ws).await;
    }
    send_client(&mut alice_ws, Scope::Private, "Anya").await;
    for _ in 0..2 {
        let _ = recv_frame(&mut alice_ws).await;
    }

    let insp = server.http("GET", "/debug/actors", &[], None).await;
    assert_eq!(insp.status, 200, "{}", insp.body);
    let insp_json: Value = serde_json::from_str(&insp.body).expect("inspector json");
    assert_eq!(insp_json["live_subscribers"], 2);
    let regs = insp_json["registries"].as_array().expect("registries");
    let priv_reg = regs
        .iter()
        .find(|r| r["name"] == "private_dialogs")
        .expect("private_dialogs registry");
    assert!(
        priv_reg["summary"]["stages"]
            .as_array()
            .expect("stages")
            .iter()
            .any(|s| s["stage"] == "Confirm" && s["count"] == 1),
        "expected Confirm stage in histogram: {priv_reg}"
    );
    assert!(
        priv_reg["summary"]["active_timers"].as_u64().unwrap_or(0) >= 1,
        "inactivity timer should be armed: {priv_reg}"
    );

    // 4. Wait for the 250ms private inactivity auto-timeout to fire via ActorTimers!
    let timeout_frame = recv_frame(&mut alice_ws).await;
    assert!(
        matches!(
            timeout_frame,
            ServerFrame::Private {
                role: PrivateRole::Bot,
                ref text,
                ref prompt,
                ..
            } if text.contains("timed out") && prompt == "Send /name to register privately."
        ),
        "expected private inactivity timeout frame, got {timeout_frame:?}"
    );

    drop((alice_ws, bob_ws));
    server.shutdown().await;
}

// ============================================================================
// Recovery, Idempotent Retries, Two-Phase Replay (>32 events), Cluster Handoff
// ============================================================================

fn optional_test_db_path(dir: &TempDir, file_name: &str) -> Option<PathBuf> {
    cfg!(feature = "durable").then(|| dir.path().join(file_name))
}

#[cfg(feature = "durable")]
#[test]
fn child_restart_writer_helper() {
    let Ok(db_str) = env::var("RELEGA_WEBROOMS_CHILD_DB") else {
        return;
    };
    let rt = Runtime::new().expect("rt");
    rt.block_on(async move {
        let server = TestServer::start(Config {
            db_path: Some(PathBuf::from(db_str)),
            ..Config::default()
        })
        .await;
        let alice = server.login("alice").await;
        let mut ws = connect_joined_ws(&server.ws_url("lobby"), &alice.bearer).await;

        send_client_with_id(&mut ws, Scope::Private, "step-1", "/name").await;
        for _ in 0..3 {
            let _ = recv_frame(&mut ws).await;
        }
        send_client_with_id(&mut ws, Scope::Private, "step-2", "Anya").await;
        let mut saw_confirm = false;
        for _ in 0..3 {
            if let ServerFrame::Private {
                role: PrivateRole::Bot,
                text,
                ..
            } = recv_frame(&mut ws).await
            {
                assert_eq!(text, "Save name Anya?");
                saw_confirm = true;
            }
        }
        assert!(saw_confirm);
        drop(ws);
        server.shutdown().await;
    });
}

#[cfg(feature = "durable")]
#[tokio::test]
async fn real_os_process_restart_restores_pending_name_without_persisting_sockets() {
    let temp = TempDir::new().expect("tempdir");
    let db_path = temp.path().join("webrooms_restart.sqlite");

    let exe = env::current_exe().expect("test exe");
    let db_arg = db_path.clone();
    let status = spawn_blocking(move || {
        let mut cmd = OsCommand::new(exe);
        cmd.env_clear();
        if let Ok(path) = env::var("PATH") {
            cmd.env("PATH", path);
        }
        cmd.arg("--exact")
            .arg("tests::child_restart_writer_helper")
            .arg("--nocapture")
            .env("RELEGA_WEBROOMS_CHILD_DB", &db_arg)
            .status()
    })
    .await
    .expect("join child")
    .expect("spawn child");
    assert!(status.success(), "child process 1 must succeed");

    let server = TestServer::start(Config {
        db_path: Some(db_path.clone()),
        ..Config::default()
    })
    .await;

    let inspect_host = SqliteDurableHost::open(&db_path).expect("open sqlite for inspection");
    let raw = inspect_host
        .actor(&format!("priv:{}", private_key("lobby", "alice")))
        .expect("read raw snapshot")
        .expect("snapshot exists")
        .snapshot;
    let raw_str = String::from_utf8(raw).expect("json snapshot");
    assert!(raw_str.contains("\"schema_version\":1"), "{raw_str}");
    assert!(raw_str.contains("\"Anya\""), "{raw_str}");
    for forbidden in ["socket", "fd", "port", "tcp", "127.0.0.1", "conn_id"] {
        assert!(
            !raw_str.to_ascii_lowercase().contains(forbidden),
            "socket handle leaked into snapshot: {raw_str}"
        );
    }

    let alice = server.login("alice").await;
    let mut ws = connect_ws(&server.ws_url("lobby"), "authorization", &alice.bearer).await;
    let ServerFrame::Joined { private_prompt, .. } = recv_frame(&mut ws).await else {
        panic!("expected Joined frame");
    };
    assert_eq!(private_prompt, "Save name Anya?");

    send_client_with_id(&mut ws, Scope::Private, "step-3", "yes").await;
    let mut saw_done = false;
    let mut saw_receipt = false;
    for _ in 0..3 {
        let frame = recv_frame(&mut ws).await;
        if let ServerFrame::Private {
            role: PrivateRole::Bot,
            text,
            ..
        } = frame
        {
            assert_eq!(text, "Done");
            saw_done = true;
        } else if let ServerFrame::Receipt {
            status,
            command_id,
            reply,
            ..
        } = frame
        {
            assert_eq!(command_id, "step-3");
            assert_eq!(status, WireReceiptStatus::Committed);
            assert_eq!(reply.as_deref(), Some("Done"));
            saw_receipt = true;
        }
    }
    assert!(saw_done && saw_receipt);
    drop(ws);
    server.shutdown().await;

    let server3 = TestServer::start(Config {
        db_path: Some(db_path),
        ..Config::default()
    })
    .await;
    let alice3 = server3.login("alice").await;
    let mut ws3 = connect_ws(&server3.ws_url("lobby"), "authorization", &alice3.bearer).await;
    let ServerFrame::Joined { private_prompt, .. } = recv_frame(&mut ws3).await else {
        panic!("expected Joined");
    };
    assert_eq!(private_prompt, "Your name is Anya");
    drop(ws3);
    server3.shutdown().await;
}

#[tokio::test]
async fn retries_after_durable_admission_and_after_commit_conflict_and_isolated_scopes() {
    let temp = TempDir::new().expect("tempdir");
    let pause = Arc::new(AfterAdmitPause::default());
    let server = TestServer::start(Config {
        db_path: optional_test_db_path(&temp, "webrooms_retries.sqlite"),
        after_private_admit: Some(pause.hook()),
        ..Config::default()
    })
    .await;
    let alice = server.login("alice").await;
    let bob = server.login("bob").await;

    pause.set_paused(true);

    let big_id = "9007199254740993";

    let mut ws1 = connect_joined_ws(&server.ws_url("lobby"), &alice.bearer).await;
    let admit_waiter = pause.wait_admitted();
    send_client_with_id(&mut ws1, Scope::Private, big_id, "/name").await;
    timeout(WAIT, admit_waiter)
        .await
        .expect("durable admission committed");
    drop(ws1);

    let mut ws2 = connect_joined_ws(&server.ws_url("lobby"), &alice.bearer).await;
    send_client_with_id(&mut ws2, Scope::Private, big_id, "/name").await;
    let pending = recv_frame(&mut ws2).await;
    assert!(
        matches!(
            pending,
            ServerFrame::Receipt {
                status: WireReceiptStatus::Accepted,
                seq: Some(1),
                ref command_id,
                ..
            } if command_id == big_id
        ),
        "retry while pending must join pending turn, got {pending:?}"
    );

    pause.set_paused(false);
    let mut saw_bot_prompt = false;
    for _ in 0..2 {
        if let ServerFrame::Private {
            role: PrivateRole::Bot,
            text,
            seq,
            ..
        } = recv_frame(&mut ws2).await
        {
            assert_eq!((text.as_str(), seq), ("What is your name?", 1));
            saw_bot_prompt = true;
        }
    }
    assert!(saw_bot_prompt);
    drop(ws2);

    let mut ws3 = connect_joined_ws(&server.ws_url("lobby"), &alice.bearer).await;
    send_client_with_id(&mut ws3, Scope::Private, big_id, "/name").await;
    let committed = recv_frame(&mut ws3).await;
    assert!(
        matches!(
            committed,
            ServerFrame::Receipt {
                status: WireReceiptStatus::Committed,
                seq: Some(1),
                reply: Some(ref reply),
                ..
            } if reply == "What is your name?"
        ),
        "post-commit retry must return saved receipt, got {committed:?}"
    );

    send_client_with_id(&mut ws3, Scope::Private, big_id, "/reset").await;
    let conflict = recv_frame(&mut ws3).await;
    assert!(
        matches!(
            conflict,
            ServerFrame::Receipt {
                status: WireReceiptStatus::Conflict,
                ref command_id,
                ..
            } if command_id == big_id
        ),
        "mutated payload must yield conflict, got {conflict:?}"
    );

    let mut bob_ws = connect_joined_ws(&server.ws_url("lobby"), &bob.bearer).await;
    send_client_with_id(&mut bob_ws, Scope::Private, big_id, "/name").await;
    let mut bob_committed = false;
    for _ in 0..3 {
        if let ServerFrame::Receipt {
            status: WireReceiptStatus::Committed,
            seq: Some(1),
            reply: Some(ref reply),
            ..
        } = recv_frame(&mut bob_ws).await
        {
            assert_eq!(reply, "What is your name?");
            bob_committed = true;
        }
    }
    assert!(bob_committed, "Bob must have independent ID scope at seq=1");

    drop((ws3, bob_ws));
    server.shutdown().await;
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end two-phase replay (>queue_cap), dropped ack dedup, compaction gap, and revocation"
)]
async fn cursor_replay_before_live_exceeds_live_queue_cap_dedup_gap_and_revocation() {
    let temp = TempDir::new().expect("tempdir");
    // Tiny outgoing_queue_capacity = 4 proves Phase 1 replays >4 missed events without overflowing!
    let server = TestServer::start(Config {
        outgoing_queue_capacity: 4,
        db_path: optional_test_db_path(&temp, "webrooms_replay.sqlite"),
        ..Config::default()
    })
    .await;
    let alice = server.login("alice").await;
    let bob = server.login("bob").await;

    let mut alice_ws = connect_joined_ws(&server.ws_url("lobby"), &alice.bearer).await;

    let mut bob_ws = connect_ws(
        &format!("{}?sub=bob_sub", server.ws_url("lobby")),
        "authorization",
        &bob.bearer,
    )
    .await;
    let ServerFrame::Joined {
        stream_cursor: bob_cursor_0,
        ..
    } = recv_frame(&mut bob_ws).await
    else {
        panic!("expected Joined");
    };
    drop(bob_ws);

    // While Bob is offline, Alice posts 5 messages -> 10 committed stream events (> queue cap 4!).
    for idx in 1..=5 {
        send_client_with_id(
            &mut alice_ws,
            Scope::Room,
            &format!("r-{idx}"),
            &format!("missed-{idx}"),
        )
        .await;
        let (mut saw_bot, mut saw_receipt) = (false, false);
        while !(saw_bot && saw_receipt) {
            let frame = recv_frame(&mut alice_ws).await;
            if let ServerFrame::RoomEvent {
                entry:
                    RoomEvent {
                        author: Author::Bot(_),
                        ..
                    },
                ..
            } = frame
            {
                saw_bot = true;
            } else if let ServerFrame::Receipt { .. } = frame {
                saw_receipt = true;
            }
        }
    }

    // Bob reconnects -> Phase 1 flushes all 10 missed events cleanly without Overloaded!
    let mut bob_re = connect_ws(
        &format!(
            "{}?last_cursor={bob_cursor_0}&sub=bob_sub",
            server.ws_url("lobby")
        ),
        "authorization",
        &bob.bearer,
    )
    .await;
    assert!(matches!(
        recv_frame(&mut bob_re).await,
        ServerFrame::Joined { gap: None, .. }
    ));
    let mut bob_applied: BTreeSet<u64> = BTreeSet::new();
    let mut last_replayed = bob_cursor_0;
    for _ in 0..10 {
        let ServerFrame::RoomEvent {
            cursor, replayed, ..
        } = recv_frame(&mut bob_re).await
        else {
            panic!("expected replayed RoomEvent");
        };
        assert!(replayed);
        assert!(cursor > last_replayed);
        last_replayed = cursor;
        bob_applied.insert(cursor);
    }

    let partial_ack = bob_cursor_0 + 2;
    send_ack_cursor(&mut bob_re, partial_ack).await;

    // Live event arrives strictly AFTER Phase 1 replay with replayed=false.
    send_client_with_id(&mut alice_ws, Scope::Room, "r-live", "live-msg").await;
    let ServerFrame::RoomEvent {
        cursor: live_cursor,
        replayed,
        ..
    } = recv_frame(&mut bob_re).await
    else {
        panic!("expected live RoomEvent");
    };
    assert!(!replayed);
    assert!(live_cursor > last_replayed);
    bob_applied.insert(live_cursor);
    drop(bob_re);

    // Reconnect from partial_ack: deduplicate cleanly -> only the bot reply to r-live is new!
    let mut bob_dedup = connect_ws(
        &format!(
            "{}?last_cursor={partial_ack}&sub=bob_sub",
            server.ws_url("lobby")
        ),
        "authorization",
        &bob.bearer,
    )
    .await;
    let ServerFrame::Joined {
        stream_cursor: head_cursor,
        ..
    } = recv_frame(&mut bob_dedup).await
    else {
        panic!("expected Joined");
    };
    let mut deduped_new = 0_usize;
    loop {
        let ServerFrame::RoomEvent { cursor, .. } = recv_frame(&mut bob_dedup).await else {
            panic!("expected replay");
        };
        if bob_applied.insert(cursor) {
            deduped_new += 1;
        }
        if cursor >= head_cursor {
            break;
        }
    }
    assert_eq!(deduped_new, 1);
    drop(bob_dedup);

    // Verified 2-phase compaction gap: compact strictly before head_cursor -> stale cursor emits Gap!
    server
        .service
        .compact_room_stream("lobby", head_cursor)
        .await
        .expect("compact stream");
    let mut bob_gap = connect_ws(
        &format!("{}?last_cursor=1&sub=bob_sub", server.ws_url("lobby")),
        "authorization",
        &bob.bearer,
    )
    .await;
    let joined_gap = recv_frame(&mut bob_gap).await;
    assert!(
        matches!(
            joined_gap,
            ServerFrame::Joined {
                history_gap: true,
                gap: Some(ref g),
                ..
            } if g.resync_required && g.earliest_available >= head_cursor
        ),
        "stale cursor past retention must emit explicit Gap, got {joined_gap:?}"
    );
    drop(bob_gap);

    let revoked = server
        .http(
            "DELETE",
            "/rooms/lobby/members/bob",
            &[("authorization", &alice.bearer)],
            None,
        )
        .await;
    assert_eq!(revoked.status, 200);
    connect_ws_expect_status(
        &format!(
            "{}?last_cursor={bob_cursor_0}&sub=bob_sub",
            server.ws_url("lobby")
        ),
        &[("authorization", &bob.bearer)],
        403,
    )
    .await;
    let http_events = server
        .http(
            "GET",
            "/rooms/lobby/events?from_seq=1&scope=private",
            &[("authorization", &bob.bearer)],
            None,
        )
        .await;
    assert_eq!(http_events.status, 403);

    drop(alice_ws);
    server.shutdown().await;
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end live 3-voter TCP+mTLS cluster handoff across two webrooms gateways"
)]
async fn browser_registration_survives_live_cluster_handoff_and_authorized_seq_fetch() {
    const VOTERS: [NodeId; 3] = [1, 2, 3];
    const CLUSTER_WAIT: Duration = Duration::from_secs(3);

    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("webrooms-cluster", &VOTERS);
    let mut nodes = Vec::with_capacity(3);
    for &id in &VOTERS {
        let cfg = NodeConfig::voter(
            "webrooms-cluster",
            id,
            VOTERS,
            temp.path().join(format!("v{id}")),
            pki[&id].clone(),
        );
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let addrs: Vec<_> = nodes
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for node in &nodes {
        for &(peer_id, addr) in &addrs {
            if peer_id != node.node_id() {
                node.connect_peer(peer_id, addr).await.expect("connect");
            }
        }
    }
    let [n1, n2, n3]: [ClusterNode; 3] = nodes.try_into().expect("3 voters");

    let gw_a = TestServer::start(Config {
        cluster_node: Some(n1.clone()),
        ..Config::default()
    })
    .await;
    let gw_b = TestServer::start(Config {
        cluster_node: Some(n2.clone()),
        ..Config::default()
    })
    .await;

    let alice_a = gw_a.login("alice").await;
    let alice_b = gw_b.login("alice").await;
    let bob_b = gw_b.login("bob").await;

    let mut ws_a = connect_joined_ws(&gw_a.ws_url("lobby"), &alice_a.bearer).await;

    send_client_with_id(&mut ws_a, Scope::Private, "1", "/name").await;
    for _ in 0..3 {
        let _ = recv_frame(&mut ws_a).await;
    }
    send_client_with_id(&mut ws_a, Scope::Private, "2", "Anya").await;
    let mut saw_prompt = false;
    for _ in 0..3 {
        if let ServerFrame::Private {
            role: PrivateRole::Bot,
            text,
            ..
        } = recv_frame(&mut ws_a).await
        {
            assert_eq!(text, "Save name Anya?");
            saw_prompt = true;
        }
    }
    assert!(saw_prompt);

    let entity_key = private_key("lobby", "alice");
    let cluster_a = private_cluster_aggregate(n1.clone());
    let key = cluster_a.chat_key(&entity_key);
    let view_before = n1
        .read_chat_quorum(0, key.clone(), CLUSTER_WAIT)
        .await
        .expect("read")
        .expect("chat");
    let (owner_node, owner_boot, owner_epoch) = view_before.owner.expect("owner on A");
    assert_eq!(owner_node, 1);
    let owner_a = Owner {
        worker: Worker {
            node: owner_node,
            boot: owner_boot,
        },
        epoch: owner_epoch,
    };
    assert_eq!(
        n1.propose(
            0,
            ClusterCommand::Drain {
                key: key.clone(),
                owner: owner_a,
                to: n2.worker(),
            },
            CLUSTER_WAIT
        )
        .await
        .expect("drain"),
        Outcome::Draining
    );

    send_client_with_id(&mut ws_a, Scope::Private, "3", "yes").await;
    let queued_receipt = recv_frame(&mut ws_a).await;
    assert!(
        matches!(
            queued_receipt,
            ServerFrame::Receipt {
                status: WireReceiptStatus::Accepted,
                seq: Some(3),
                ..
            }
        ),
        "event admitted during Drain must stay queued at seq=3, got {queued_receipt:?}"
    );
    drop(ws_a);

    let Outcome::Owned(owner_b) = n2
        .propose(
            0,
            ClusterCommand::Activate {
                key,
                owner: owner_a,
                to: n2.worker(),
                done: 2,
            },
            CLUSTER_WAIT,
        )
        .await
        .expect("activate on B")
    else {
        panic!("expected Activate on B");
    };
    assert!(owner_b.epoch > owner_a.epoch);

    let cluster_b = private_cluster_aggregate(n2.clone());
    let executed = cluster_b
        .execute_pending(&entity_key)
        .await
        .expect("B runs queued seq=3");
    assert_eq!(executed.len(), 1);
    assert_eq!(executed[0].0, 3);
    assert_eq!(executed[0].2.reply_text, "Done");

    let fetched = gw_b
        .http(
            "GET",
            "/rooms/lobby/events?scope=private&from_seq=1",
            &[("authorization", &alice_b.bearer)],
            None,
        )
        .await;
    assert_eq!(fetched.status, 200, "{}", fetched.body);
    let parsed: CommittedEventsResponse =
        serde_json::from_str(&fetched.body).expect("committed events json");
    assert_eq!(parsed.events.len(), 3);
    assert_eq!(parsed.events[0].seq, 1);
    assert_eq!(parsed.events[0].payloads, vec!["What is your name?"]);
    assert_eq!(parsed.events[1].seq, 2);
    assert_eq!(parsed.events[1].payloads, vec!["Save name Anya?"]);
    assert_eq!(parsed.events[2].seq, 3);
    assert_eq!(parsed.events[2].payloads, vec!["Done"]);

    let revoke_bob = gw_b
        .http(
            "DELETE",
            "/rooms/lobby/members/bob",
            &[("authorization", &alice_b.bearer)],
            None,
        )
        .await;
    assert_eq!(revoke_bob.status, 200);
    let denied = gw_b
        .http(
            "GET",
            "/rooms/lobby/events?scope=private&from_seq=1",
            &[("authorization", &bob_b.bearer)],
            None,
        )
        .await;
    assert_eq!(denied.status, 403);

    gw_a.shutdown().await;
    gw_b.shutdown().await;
    for node in [n1, n2, n3] {
        node.shutdown().await;
    }
}

#[tokio::test]
async fn json_v3_rejected_before_room_mutation() {
    let srv = TestServer::start(Config::default()).await;
    let alice = srv.login("alice").await;
    let mut ws = connect_ws(&srv.ws_url("lobby"), "authorization", &alice.bearer).await;

    let ServerFrame::Joined {
        seq: seq_before, ..
    } = recv_frame(&mut ws).await
    else {
        panic!("expected Joined frame");
    };

    ws.send(Message::Text(
        r#"{"type":"command","v":3,"scope":"room","command_id":"cmd-v3","text":"should not commit"}"#
            .into(),
    ))
    .await
    .expect("send v3 command");
    assert!(matches!(
        recv_frame(&mut ws).await,
        ServerFrame::Error { ref code, .. } if code == "unsupported_version"
    ));

    ws.send(Message::Text(
        r#"{"type":"ack_cursor","v":3,"ack_cursor":99}"#.into(),
    ))
    .await
    .expect("send v3 ack");
    assert!(matches!(
        recv_frame(&mut ws).await,
        ServerFrame::Error { ref code, .. } if code == "unsupported_version"
    ));

    drop(ws);
    let mut ws_verify = connect_ws(&srv.ws_url("lobby"), "authorization", &alice.bearer).await;
    let ServerFrame::Joined {
        seq: seq_after,
        history,
        ..
    } = recv_frame(&mut ws_verify).await
    else {
        panic!("expected Joined frame on verify");
    };
    assert_eq!(seq_after, seq_before);
    assert!(
        history
            .iter()
            .all(|e| !format!("{:?}", e.kind).contains("should not commit")),
        "v=3 frame must never mutate room history"
    );
    srv.shutdown().await;
}
