//! Live cluster Telegram Webhook (`R4 + S6`), Polling (`R2 + S6`), key-agreement
//! (`R1 + R5`), and non-idempotent outbox delivery (`DM4 + R6`) acceptance tests.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::{Future, ready};
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
use relega_axum::webhook_router;
use relega_client::model::Update;
use relega_client::requests::SendMessage;
use relega_client::{Client, Transport, TransportErrorKind};
use relega_cluster::{ChatKey, Command, NodeId, Outcome};
use relega_cluster_net::{
    ClaimState, ClusterNode, DeliveryError, DeliveryId, DeliveryOutcome, DiskClaimLog,
    EffectReceiver, ExternalDeliveryWorker, NodeConfig, NodeTlsMaterial, Reconciliation,
    ReconciliationAuth, shard_for_key,
};
use relega_cluster_telegram::{
    ClusterPollingIngress, ClusterTelegramError, ClusterTelegramWorker, ClusterWebhookIngress,
    KeyMode, TelegramBotApiReceiver, TelegramOutboundIntent, canonical_chat_key_string,
    chat_key_for_update, chat_key_for_update_with_mode, collect_turn_intents,
    session_key_to_chat_key, shard_for_chat_key,
};
use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_core::scene::Transition;
use relega_core::session::{Sender, SessionKey};
use relega_core::update::UpdateView;
use relega_tokio::{
    AckBoundary, Actors, ConfigError, Fresh, IngressAdmission, IngressFuture, PollError, Polling,
    Registry, SecretToken, WEBHOOK_SECRET_HEADER, WebhookConfig, WebhookHandle, WebhookIngress,
    by_chat, by_chat_and_sender,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

const VOTERS: [NodeId; 3] = [1, 2, 3];
const BOT_ID: u64 = 777;
const DEADLINE: Duration = Duration::from_secs(3);

fn generate_cluster_pki(cluster_id: &str, nodes: &[NodeId]) -> BTreeMap<NodeId, NodeTlsMaterial> {
    let mut ca_params = CertificateParams::default();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(DnType::CommonName, format!("relega-ca-{cluster_id}"));
    let ca_key = KeyPair::generate().expect("ca key");
    let ca_cert = ca_params.self_signed(&ca_key).expect("ca cert");
    let issuer = Issuer::new(ca_params, ca_key);
    let ca_cert_der = ca_cert.der().to_vec();

    let mut out = BTreeMap::new();
    for &node_id in nodes {
        let mut params = CertificateParams::new(vec![
            String::from("localhost"),
            format!("node-{node_id}.{cluster_id}.relega.internal"),
        ])
        .expect("leaf params");
        params
            .distinguished_name
            .push(DnType::CommonName, format!("relega-node-{node_id}.relega"));
        let key = KeyPair::generate().expect("node key");
        let cert = params.signed_by(&key, &issuer).expect("sign leaf");
        out.insert(
            node_id,
            NodeTlsMaterial {
                ca_cert_der: ca_cert_der.clone(),
                node_cert_der: cert.der().to_vec(),
                node_key_der: key.serialize_der(),
                server_dns_name: String::from("localhost"),
            },
        );
    }
    out
}

async fn start_bot_cluster(
    cluster_id: &str,
    temp: &TempDir,
    capacity: usize,
    max_attempts: u32,
) -> [ClusterNode; 3] {
    let pki = generate_cluster_pki(cluster_id, &VOTERS);
    let mut nodes = Vec::with_capacity(3);
    for &id in &VOTERS {
        let mut cfg = NodeConfig::voter(
            cluster_id,
            id,
            VOTERS,
            temp.path().join(format!("v{id}")),
            pki[&id].clone(),
        );
        // Telegram updates require bot-wide `ReceiptScope::Bot`.
        cfg.entity_scope = false;
        cfg.capacity = capacity;
        cfg.max_attempts = max_attempts;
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
    // Wait for initial quorum readiness before starting test assertions.
    assert_eq!(
        nodes[0]
            .propose(0, Command::Barrier, DEADLINE)
            .await
            .expect("initial quorum barrier"),
        Outcome::Barrier
    );
    nodes.try_into().expect("3 voters")
}

fn text_update(update_id: i64, chat_id: i64, user_id: i64, text: &str) -> Update {
    serde_json::from_value(json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id,
            "date": 1_700_000_000,
            "chat": { "id": chat_id, "type": "private" },
            "from": { "id": user_id, "is_bot": false, "first_name": "Anya" },
            "text": text
        }
    }))
    .expect("valid telegram Update")
}

fn topic_update(
    update_id: i64,
    chat_id: i64,
    user_id: i64,
    thread_id: i64,
    is_topic_message: bool,
    text: &str,
) -> Update {
    serde_json::from_value(json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id,
            "date": 1_700_000_000,
            "chat": { "id": chat_id, "type": "supergroup" },
            "from": { "id": user_id, "is_bot": false, "first_name": "Anya" },
            "message_thread_id": thread_id,
            "is_topic_message": is_topic_message,
            "text": text
        }
    }))
    .expect("valid topic Update")
}

fn inline_query_update(update_id: i64, user_id: i64) -> Update {
    serde_json::from_value(json!({
        "update_id": update_id,
        "inline_query": {
            "id": format!("iq-{update_id}"),
            "from": { "id": user_id, "is_bot": false, "first_name": "Ada" },
            "query": "rust",
            "offset": ""
        }
    }))
    .expect("valid inline_query Update")
}

fn poll_update(update_id: i64, poll_id: &str) -> Update {
    serde_json::from_value(json!({
        "update_id": update_id,
        "poll": {
            "id": poll_id,
            "question": "Ready?",
            "options": [],
            "total_voter_count": 0,
            "is_closed": false,
            "is_anonymous": true,
            "type": "regular",
            "allows_multiple_answers": false,
            "allows_revoting": false,
            "members_only": false
        }
    }))
    .expect("valid poll Update")
}

fn pre_checkout_update(update_id: i64, user_id: i64) -> Update {
    serde_json::from_value(json!({
        "update_id": update_id,
        "pre_checkout_query": {
            "id": format!("pcq-{update_id}"),
            "from": { "id": user_id, "is_bot": false, "first_name": "Bob" },
            "currency": "EUR",
            "total_amount": 500,
            "invoice_payload": "order-1"
        }
    }))
    .expect("valid pre_checkout Update")
}

struct PanicIfLocalTurnRuns;

impl Plugin<(), (), ()> for PanicIfLocalTurnRuns {
    async fn handle(&self, _ctx: Context<'_, (), ()>) -> Result<Change<()>, ()> {
        panic!("ingress-only cluster node MUST NOT execute local in-memory actor turns");
    }
}

type IngressOnlyRegistry<P, K> = Registry<P, Fresh<fn() -> ()>, fn(&Update) -> Option<K>, Update>;
type IngressOnlyActors<P, K> = Actors<IngressOnlyRegistry<P, K>, K, (), (), (), Update>;

fn ingress_only_actors() -> IngressOnlyActors<impl Program<(), (), (), Update>, SessionKey> {
    fn init() {}
    Registry::keyed(
        Bot::new(()).plugin(PanicIfLocalTurnRuns),
        init as fn() -> (),
        by_chat_and_sender as fn(&Update) -> Option<SessionKey>,
    )
    .start()
    .expect("actors")
}

fn ingress_only_chat_keyed_actors() -> IngressOnlyActors<impl Program<(), (), (), Update>, i64> {
    fn init() {}
    Registry::keyed(
        Bot::new(()).plugin(PanicIfLocalTurnRuns),
        init as fn() -> (),
        by_chat as fn(&Update) -> Option<i64>,
    )
    .start()
    .expect("chat-keyed actors")
}

async fn spawn_axum(router: Router) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (addr, task)
}

async fn send_raw_http(addr: SocketAddr, request: &[u8]) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream.write_all(request).await.expect("write raw http");
    stream.flush().await.expect("flush");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.expect("read resp");
    let text = String::from_utf8_lossy(&raw);
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .expect("http status");
    let body_str = text
        .split_once("\r\n\r\n")
        .map_or_else(String::new, |(_, b)| b.to_owned());
    (status, body_str)
}

async fn post_webhook(addr: SocketAddr, path: &str, secret: &str, body: &[u8]) -> (u16, String) {
    let mut req = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n{WEBHOOK_SECRET_HEADER}: {secret}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    req.extend_from_slice(body);
    send_raw_http(addr, &req).await
}

async fn get_http(addr: SocketAddr, path: &str) -> (u16, String) {
    let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    send_raw_http(addr, req.as_bytes()).await
}

/// Real HTTP/1.1 `Transport` over loopback TCP (`tokio::net::TcpStream`) so tests exercise
/// `Polling::new(Client::new(..), ..)` and `TelegramBotApiReceiver` over real sockets with
/// zero forbidden HTTP client crates (`xtask/src/graph.rs`).
#[derive(Clone, Debug)]
struct LoopbackHttpTransport {
    addr: SocketAddr,
    token: String,
}

impl LoopbackHttpTransport {
    fn new(addr: SocketAddr) -> Self {
        Self {
            addr,
            token: String::from("777:test-token"),
        }
    }
}

impl Transport for LoopbackHttpTransport {
    type Error = io::Error;

    fn error_message(cause: &Self::Error) -> String {
        format!("loopback http error: {}", cause.kind())
    }

    fn is_transient(cause: &Self::Error) -> bool {
        !matches!(cause.kind(), io::ErrorKind::InvalidInput)
    }

    fn error_kind(cause: &Self::Error) -> TransportErrorKind {
        match cause.kind() {
            io::ErrorKind::InvalidInput => TransportErrorKind::Permanent,
            _ => TransportErrorKind::Network,
        }
    }

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let addr = self.addr;
        let token = self.token.clone();
        async move {
            let mut stream = TcpStream::connect(addr).await?;
            let head = format!(
                "POST /bot{token}/{method} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).await?;
            stream.write_all(&body).await?;
            stream.flush().await?;
            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).await?;
            if raw.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "connection closed without HTTP response",
                ));
            }
            let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "incomplete HTTP response headers",
                ));
            };
            Ok(raw[(pos + 4)..].to_vec())
        }
    }
}

async fn read_bot_api_request(listener: &TcpListener) -> (TcpStream, String, Value) {
    let (stream, _) = listener.accept().await.expect("accept bot api conn");
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.expect("req line");
    let method = line
        .strip_prefix("POST /bot777:test-token/")
        .and_then(|rest| rest.strip_suffix(" HTTP/1.1\r\n"))
        .expect("valid Bot API POST path")
        .to_owned();
    let mut content_length = 0usize;
    loop {
        line.clear();
        reader.read_line(&mut line).await.expect("hdr");
        if line == "\r\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            content_length = v.trim().parse().expect("content length");
        }
    }
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body).await.expect("body");
    let json = if body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&body).expect("valid json body")
    };
    (reader.into_inner(), method, json)
}

async fn write_bot_api_ok(mut stream: TcpStream, result: Value) {
    let payload = json!({ "ok": true, "result": result }).to_string();
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(resp.as_bytes()).await.expect("write resp");
    let _ = stream.flush().await;
}

fn bot_full_info_json() -> Value {
    json!({
        "id": BOT_ID,
        "is_bot": true,
        "first_name": "ClusterBot",
        "username": "relega_cluster_bot",
        "can_join_groups": true,
        "can_read_all_group_messages": false,
        "supports_guest_queries": false,
        "supports_inline_queries": true,
        "needs_inline_query_location": false,
        "can_connect_to_business": true,
        "has_main_web_app": false,
        "has_topics_enabled": true,
        "allows_users_to_create_topics": false,
        "has_topic_sidebar": false,
        "can_manage_bots": false,
        "supports_join_request_queries": false
    })
}

/// Wrapper simulating a real post-commit lost HTTP response on the first commit of `target_id`.
struct PostCommitReplyDrop {
    inner: ClusterWebhookIngress,
    target_update_id: i64,
    dropped_once: Arc<AtomicBool>,
    committed_notify: Arc<Notify>,
}

impl WebhookIngress for PostCommitReplyDrop {
    fn admit_webhook<'a>(
        &'a self,
        update: &'a Update,
        has_ram_capacity: bool,
    ) -> IngressFuture<'a, Result<IngressAdmission, String>> {
        Box::pin(async move {
            let res = self.inner.admit_webhook(update, has_ram_capacity).await?;
            if update.update_id == self.target_update_id
                && res == IngressAdmission::Accepted
                && !self.dropped_once.swap(true, Ordering::SeqCst)
            {
                self.committed_notify.notify_one();
                // Commit succeeded on quorum, then response/reply was lost -> HTTP 503!
                return Ok(IngressAdmission::Unknown);
            }
            Ok(res)
        })
    }

    fn is_healthy(&self) -> IngressFuture<'_, bool> {
        self.inner.is_healthy()
    }
}

struct RecordingBotApiSink {
    sent: Mutex<Vec<(DeliveryId, TelegramOutboundIntent)>>,
}

impl RecordingBotApiSink {
    fn new() -> Self {
        Self {
            sent: Mutex::new(Vec::new()),
        }
    }

    fn snapshot(&self) -> Vec<(DeliveryId, TelegramOutboundIntent)> {
        self.sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl EffectReceiver for RecordingBotApiSink {
    fn supports_dedup(&self) -> bool {
        // Telegram `sendMessage` has no general idempotency key (`distributed-chats.md#effects`).
        false
    }

    fn deliver(
        &self,
        id: DeliveryId,
        payload: &[u8],
    ) -> impl Future<Output = DeliveryOutcome> + Send {
        let intent: TelegramOutboundIntent =
            serde_json::from_slice(payload).expect("valid outbound intent");
        self.sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((id, intent));
        ready(DeliveryOutcome::Confirmed)
    }
}

#[test]
fn canonical_key_agreement_all_variants_multi_bot_and_forum_topics() {
    // 1. All 7 SessionKey variants (including every Business sender shape) map losslessly with
    //    zero collisions and zero unstable Rust Debug formatting.
    let all_variants = [
        SessionKey::ChatSender(100, 1),
        SessionKey::ChatSender(100, 2),
        SessionKey::Chat(100),
        SessionKey::User(100),
        SessionKey::SenderChat(100, 999),
        SessionKey::Business {
            connection: String::from("conn-a"),
            chat: 100,
            sender: Some(Sender::User(1)),
        },
        SessionKey::Business {
            connection: String::from("conn-b"),
            chat: 100,
            sender: Some(Sender::User(1)),
        },
        SessionKey::Business {
            connection: String::from("conn-a"),
            chat: 100,
            sender: Some(Sender::Chat(999)),
        },
        SessionKey::Business {
            connection: String::from("conn-a"),
            chat: 100,
            sender: None,
        },
        SessionKey::Poll(String::from("poll-1")),
        SessionKey::Poll(String::from("poll-2")),
        SessionKey::Unknown(100),
        SessionKey::Unknown(101),
    ];
    let keys: Vec<ChatKey> = all_variants
        .iter()
        .map(|s| session_key_to_chat_key(BOT_ID, s).expect("known SessionKey variant"))
        .collect();
    for i in 0..keys.len() {
        let canon = canonical_chat_key_string(&keys[i]);
        assert!(
            !canon.contains("v1:ext:") && !canon.contains("ChatSender("),
            "must never serialize Rust Debug output: {canon}"
        );
        for j in (i + 1)..keys.len() {
            assert_ne!(keys[i], keys[j], "collision between variants {i} and {j}");
            assert_ne!(
                canonical_chat_key_string(&keys[i]),
                canonical_chat_key_string(&keys[j])
            );
        }
    }

    // 2. Two bots sharing identical numeric chat & user IDs never collide.
    let bot_a = session_key_to_chat_key(1001, &SessionKey::ChatSender(500, 42)).expect("a");
    let bot_b = session_key_to_chat_key(2002, &SessionKey::ChatSender(500, 42)).expect("b");
    assert_ne!(bot_a, bot_b);
    assert_ne!(
        canonical_chat_key_string(&bot_a),
        canonical_chat_key_string(&bot_b)
    );

    // 3. Forum topics vs ordinary non-forum replies.
    let topic_33_u1 = topic_update(1, -10055, 1, 33, true, "t33-u1");
    let topic_33_u2 = topic_update(2, -10055, 2, 33, true, "t33-u2");
    let topic_34_u1 = topic_update(3, -10055, 1, 34, true, "t34-u1");
    let plain_reply_u1 = topic_update(4, -10055, 1, 33, false, "non-forum-reply");

    let k_t33_u1 =
        chat_key_for_update_with_mode(BOT_ID, &topic_33_u1, &KeyMode::ChatTopicAndSender, false)
            .expect("t33 u1");
    let k_t33_u2 =
        chat_key_for_update_with_mode(BOT_ID, &topic_33_u2, &KeyMode::ChatTopicAndSender, false)
            .expect("t33 u2");
    let k_t34_u1 =
        chat_key_for_update_with_mode(BOT_ID, &topic_34_u1, &KeyMode::ChatTopicAndSender, false)
            .expect("t34 u1");
    let k_plain_u1 =
        chat_key_for_update_with_mode(BOT_ID, &plain_reply_u1, &KeyMode::ChatTopicAndSender, false)
            .expect("plain u1");

    assert_eq!(k_t33_u1.scope, "v1:topic:33:v1:cs:1");
    assert_eq!(k_t34_u1.scope, "v1:topic:34:v1:cs:1");
    assert_eq!(k_plain_u1.scope, "v1:cs:1");
    assert_ne!(k_t33_u1, k_t33_u2);
    assert_ne!(k_t33_u1, k_t34_u1);
    assert_ne!(k_t33_u1, k_plain_u1);
}

#[test]
fn canonical_key_agreement_shared_chat_user_reply_target_and_sharding() {
    let topic_33_u1 = topic_update(1, -10055, 1, 33, true, "t33-u1");
    let topic_33_u2 = topic_update(2, -10055, 2, 33, true, "t33-u2");
    let topic_34_u1 = topic_update(3, -10055, 1, 34, true, "t34-u1");
    let plain_reply_u1 = topic_update(4, -10055, 1, 33, false, "non-forum-reply");

    // Shared chat mode (`KeyMode::Chat`) merges different senders in the same chat,
    // and with `include_topic = true` keeps distinct forum topics separate.
    let shared_u1 =
        chat_key_for_update_with_mode(BOT_ID, &topic_33_u1, &KeyMode::Chat, false).expect("s1");
    let shared_u2 =
        chat_key_for_update_with_mode(BOT_ID, &topic_33_u2, &KeyMode::Chat, false).expect("s2");
    assert_eq!(shared_u1, shared_u2);

    let shared_t33_u1 =
        chat_key_for_update_with_mode(BOT_ID, &topic_33_u1, &KeyMode::Chat, true).expect("st1");
    let shared_t33_u2 =
        chat_key_for_update_with_mode(BOT_ID, &topic_33_u2, &KeyMode::Chat, true).expect("st2");
    let shared_t34_u1 =
        chat_key_for_update_with_mode(BOT_ID, &topic_34_u1, &KeyMode::Chat, true).expect("st3");
    assert_eq!(shared_t33_u1, shared_t33_u2);
    assert_ne!(shared_t33_u1, shared_t34_u1);

    // Cross-chat user mode (`KeyMode::User`) merges the same user across two chats.
    let u_chat_a = text_update(10, 100, 42, "a");
    let u_chat_b = text_update(11, 200, 42, "b");
    assert_eq!(
        chat_key_for_update_with_mode(BOT_ID, &u_chat_a, &KeyMode::User, false),
        chat_key_for_update_with_mode(BOT_ID, &u_chat_b, &KeyMode::User, false)
    );

    // Reply-target separation (`UpdateView::reply_target`): chatless updates still get
    // valid cluster state keys without fabricating a private-chat reply target.
    for chatless in [
        inline_query_update(20, 42),
        poll_update(21, "poll-x"),
        pre_checkout_update(22, 42),
    ] {
        assert!(
            chat_key_for_update(BOT_ID, &chatless).is_some(),
            "chatless update still has a canonical state key"
        );
        let view = UpdateView::parse(&chatless).expect("valid view");
        assert!(
            view.reply_target().chat().is_none(),
            "chatless update must never fabricate a chat reply target"
        );
    }
    let forum_view = UpdateView::parse(&topic_33_u1).expect("forum view");
    assert_eq!(
        forum_view
            .reply_target()
            .chat()
            .expect("chat")
            .message_thread_id,
        Some(33)
    );
    let plain_view = UpdateView::parse(&plain_reply_u1).expect("plain view");
    assert_eq!(
        plain_view
            .reply_target()
            .chat()
            .expect("chat")
            .message_thread_id,
        None
    );

    // Deterministic `shard_for_key` partition routing.
    let sample_key = chat_key_for_update(BOT_ID, &u_chat_a).expect("sample");
    assert_eq!(shard_for_chat_key(&sample_key, 0, 1), 0);
    assert_eq!(shard_for_chat_key(&sample_key, 3, 1), 3);
    assert_eq!(
        shard_for_chat_key(&sample_key, 0, 256),
        usize::from(shard_for_key(&canonical_chat_key_string(&sample_key)))
    );
    let mut shards_hit = BTreeSet::new();
    for chat_id in 1..=64 {
        let key = ChatKey::canonical(BOT_ID, chat_id, "v1:c");
        let shard = shard_for_chat_key(&key, 0, 8);
        assert_eq!(
            shard,
            usize::from(shard_for_key(&canonical_chat_key_string(&key))) % 8
        );
        shards_hit.insert(shard);
    }
    assert!(
        shards_hit.len() >= 4,
        "expected deterministic distribution across shards, got {shards_hit:?}"
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end R4+S6 cluster webhook test covering builder orders, HTTP rules, pre-commit stall, post-commit drop failover, full/post-turn dedup, conflict, healthz, and shutdown"
)]
async fn cluster_webhook_r4_s6_full_lifecycle_failover_http_rules_and_healthz() {
    let temp = TempDir::new().expect("tempdir");
    // Inbox capacity == 1 so update 100 fills chat 500 immediately.
    let [n1, n2, n3] = start_bot_cluster("tg-webhook-r4s6", &temp, 1, 3).await;
    let secret = SecretToken::try_new("cluster-webhook-secret-token").expect("secret");

    // 1. BOTH WebhookConfig builder orders MUST reject webhook reply in ClusterLogged mode!
    let actors_chk = ingress_only_actors();
    let bad_order_1 = WebhookConfig::new("https://bot.example.com", "/tg")
        .secret_token(secret.clone())
        .ack_boundary(AckBoundary::InMemory {
            allow_webhook_reply: true,
        })
        .cluster_ingress(ClusterWebhookIngress::new(
            n1.clone(),
            0,
            BOT_ID,
            Duration::from_millis(600),
        ));
    assert!(matches!(
        WebhookHandle::new(actors_chk.clone(), bad_order_1),
        Err(ConfigError::WebhookReplyRequiresInMemory)
    ));

    let bad_order_2 = WebhookConfig::new("https://bot.example.com", "/tg")
        .secret_token(secret.clone())
        .cluster_ingress(ClusterWebhookIngress::new(
            n1.clone(),
            0,
            BOT_ID,
            Duration::from_millis(600),
        ))
        .ack_boundary(AckBoundary::InMemory {
            allow_webhook_reply: true,
        });
    assert!(matches!(
        WebhookHandle::new(actors_chk.clone(), bad_order_2),
        Err(ConfigError::WebhookReplyRequiresInMemory)
    ));
    assert!(actors_chk.shutdown(Duration::from_secs(1)).await);

    // Mount two live Axum webhook servers backed by cluster nodes A (n1) and B (n2).
    // Node A drops its HTTP reply ONCE after committing update 100 to exercise real post-commit drop failover!
    let committed_u100 = Arc::new(Notify::new());
    let actors_a = ingress_only_actors();
    let handle_a = WebhookHandle::new(
        actors_a.clone(),
        WebhookConfig::new("https://bot.example.com", "/tg")
            .secret_token(secret.clone())
            .max_body_bytes(512)
            .health_probe_timeout(Duration::from_millis(800))
            .cluster_ingress(PostCommitReplyDrop {
                inner: ClusterWebhookIngress::new(
                    n1.clone(),
                    0,
                    BOT_ID,
                    Duration::from_millis(900),
                ),
                target_update_id: 100,
                dropped_once: Arc::new(AtomicBool::new(false)),
                committed_notify: Arc::clone(&committed_u100),
            }),
    )
    .expect("handle a");
    let (addr_a, task_a) = spawn_axum(webhook_router(handle_a)).await;

    let actors_b = ingress_only_actors();
    let handle_b = WebhookHandle::new(
        actors_b.clone(),
        WebhookConfig::new("https://bot.example.com", "/tg")
            .secret_token(secret.clone())
            .max_body_bytes(512)
            .health_probe_timeout(Duration::from_millis(800))
            .cluster_ingress(ClusterWebhookIngress::new(
                n2.clone(),
                0,
                BOT_ID,
                Duration::from_millis(900),
            )),
    )
    .expect("handle b");
    let (addr_b, task_b) = spawn_axum(webhook_router(handle_b)).await;

    // 2. R4 HTTP rules against ClusterLogged over real TCP:
    //    (a) Missing & invalid secret return 401 with ZERO body bytes sent/read!
    for secret_hdr in [
        String::new(),
        format!("{WEBHOOK_SECRET_HEADER}: wrong-secret\r\n"),
    ] {
        let mut stream = TcpStream::connect(addr_a).await.expect("connect 401");
        let headers_only = format!(
            "POST /tg HTTP/1.1\r\nHost: localhost\r\n{secret_hdr}Content-Length: 65536\r\nConnection: close\r\n\r\n"
        );
        stream
            .write_all(headers_only.as_bytes())
            .await
            .expect("write hdrs");
        stream.flush().await.expect("flush");
        let mut buf = vec![0u8; 256];
        let n = timeout(Duration::from_millis(500), stream.read(&mut buf))
            .await
            .expect("401 must respond immediately with 0 body bytes transmitted")
            .expect("read 401");
        let resp_head = String::from_utf8_lossy(&buf[..n]);
        assert!(
            resp_head.starts_with("HTTP/1.1 401"),
            "expected 401 without reading body, got: {resp_head}"
        );
    }

    //    (b) Malformed JSON and empty update -> 400.
    let (st_bad_json, _) = post_webhook(addr_a, "/tg", secret.as_str(), b"{bad json").await;
    assert_eq!(st_bad_json, 400);
    let (st_empty_upd, _) =
        post_webhook(addr_a, "/tg", secret.as_str(), br#"{"update_id":999}"#).await;
    assert_eq!(st_empty_upd, 400);

    //    (c) Oversized Content-Length AND oversized chunked body without Content-Length -> 413.
    let oversized = vec![b'a'; 600];
    let (st_413_cl, _) = post_webhook(addr_a, "/tg", secret.as_str(), &oversized).await;
    assert_eq!(st_413_cl, 413);
    let big_chunk = "x".repeat(600);
    let chunked = format!(
        "POST /tg HTTP/1.1\r\nHost: localhost\r\n{WEBHOOK_SECRET_HEADER}: {}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{big_chunk}\r\n0\r\n\r\n",
        secret.as_str(),
        big_chunk.len()
    );
    let (st_413_chunked, _) = send_raw_http(addr_a, chunked.as_bytes()).await;
    assert_eq!(st_413_chunked, 413);

    //    (d) GET /healthz returns 200 healthy when cluster node is healthy.
    let (st_hz, body_hz) = get_http(addr_a, "/healthz").await;
    assert_eq!(st_hz, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&body_hz).expect("hz")["status"],
        "healthy"
    );

    // 3. Real pre-commit stall: partition A away from {B, C} -> POST MUST NOT return 200
    //    while uncommitted, and returns 503 on timeout; /healthz also returns 503!
    n1.set_blocked_peers(&[2, 3]);
    n2.set_blocked_peers(&[1]);
    n3.set_blocked_peers(&[1]);
    let u102 = text_update(102, 501, 43, "pre-commit-stall");
    let u102_bytes = serde_json::to_vec(&u102).expect("json");
    let stalled_post = tokio::spawn({
        let secret_str = secret.as_str().to_owned();
        let body = u102_bytes.clone();
        async move { post_webhook(addr_a, "/tg", &secret_str, &body).await }
    });
    sleep(Duration::from_millis(120)).await;
    assert!(
        !stalled_post.is_finished(),
        "HTTP 200 must NEVER return before quorum commit!"
    );
    let (st_hz_part, body_hz_part) = get_http(addr_a, "/healthz").await;
    assert_eq!(st_hz_part, 503, "/healthz must report 503 when quorum lost");
    assert_eq!(
        serde_json::from_str::<Value>(&body_hz_part).expect("hz")["status"],
        "unavailable"
    );
    let (st_stalled, _) = stalled_post.await.expect("join stalled");
    assert_eq!(
        st_stalled, 503,
        "uncommitted write under minority partition must return 503"
    );

    // While A is STILL isolated in the minority, verify majority {B, C} never committed u102.
    let key_501 = chat_key_for_update(BOT_ID, &u102).expect("key 501");
    assert!(
        n2.read_chat_quorum(0, key_501.clone(), DEADLINE)
            .await
            .expect("read 501")
            .is_none(),
        "minority A must not have committed u102"
    );

    // Heal partition, wait for A to rejoin quorum, then retry u102 via B -> 200 (exact once!).
    n1.set_blocked_peers(&[]);
    n2.set_blocked_peers(&[]);
    n3.set_blocked_peers(&[]);
    assert_eq!(
        n1.propose(0, Command::Barrier, DEADLINE)
            .await
            .expect("n1 rejoined quorum after first partition"),
        Outcome::Barrier
    );
    let (st_u102_ok, _) = post_webhook(addr_b, "/tg", secret.as_str(), &u102_bytes).await;
    assert_eq!(st_u102_ok, 200);
    let view_501 = n2
        .read_chat_quorum(0, key_501, DEADLINE)
        .await
        .expect("read 501 after retry")
        .expect("chat 501 exists");
    assert_eq!(view_501.inbox.len(), 1);
    assert_eq!(view_501.inbox[0].0, 102);

    // 4. Real post-commit dropped response failover:
    //    Enable `set_drop_learn(true)` on A so A commits u100 without sending Learn to B/C,
    //    and `PostCommitReplyDrop` returns HTTP 503 after commit!
    n1.set_drop_learn(true);
    let u100 = text_update(100, 500, 42, "hello");
    let u100_bytes = serde_json::to_vec(&u100).expect("json");
    let (st_drop_a, _) = post_webhook(addr_a, "/tg", secret.as_str(), &u100_bytes).await;
    assert_eq!(
        st_drop_a, 503,
        "simulated lost response after commit returns 503 to Telegram"
    );

    // Immediately isolate A so {B, C} MUST recover the unannounced commit via Paxos Prepare!
    n1.set_blocked_peers(&[2, 3]);
    n2.set_blocked_peers(&[1]);
    n3.set_blocked_peers(&[1]);

    // Telegram retries exact update 100 through node B -> recovers commit, matches receipt
    // with exact same seq=1, returns 200 (empty body) even though chat 500 inbox is now FULL!
    let (st_retry_b, body_retry_b) =
        post_webhook(addr_b, "/tg", secret.as_str(), &u100_bytes).await;
    assert_eq!(
        st_retry_b, 200,
        "retry on B after dropped reply on A must confirm duplicate and return 200"
    );
    assert!(
        body_retry_b.is_empty(),
        "logged mode must never emit webhook reply"
    );

    // Heal A and restore Learn broadcast, waiting for A to catch up and rejoin quorum.
    n1.set_drop_learn(false);
    n1.set_blocked_peers(&[]);
    n2.set_blocked_peers(&[]);
    n3.set_blocked_peers(&[]);
    assert_eq!(
        n1.propose(0, Command::Barrier, DEADLINE)
            .await
            .expect("n1 rejoined quorum after second partition"),
        Outcome::Barrier
    );

    // Confirm chat 500 has EXACTLY 1 queued entry (seq=1, update_id=100) and ZERO duplicates.
    let key_500 = chat_key_for_update(BOT_ID, &u100).expect("key 500");
    let view_500 = n2
        .read_chat_quorum(0, key_500.clone(), DEADLINE)
        .await
        .expect("read 500")
        .expect("chat 500 exists");
    assert_eq!(view_500.done, 0);
    assert_eq!(view_500.inbox.len(), 1);
    assert_eq!(view_500.inbox[0].0, 100);

    // 5. While chat 500 inbox is FULL (cap == 1):
    //    - Confirmed duplicate u100 -> 200
    //    - Conflicting payload with same update_id=100 -> 503 (`ConflictingUpdate`)
    //    - Brand-new u101 for chat 500 -> 503 (`Full`)
    let (st_full_dup, _) = post_webhook(addr_b, "/tg", secret.as_str(), &u100_bytes).await;
    assert_eq!(st_full_dup, 200);

    let u100_conflict = text_update(100, 500, 42, "tampered-payload");
    let u100_conflict_bytes = serde_json::to_vec(&u100_conflict).expect("json");
    let (st_conflict, _) = post_webhook(addr_b, "/tg", secret.as_str(), &u100_conflict_bytes).await;
    assert_eq!(
        st_conflict, 503,
        "conflicting payload for committed update_id must not return 200"
    );

    let u101 = text_update(101, 500, 42, "second-while-full");
    let u101_bytes = serde_json::to_vec(&u101).expect("json");
    let (st_full_new, _) = post_webhook(addr_b, "/tg", secret.as_str(), &u101_bytes).await;
    assert_eq!(st_full_new, 503);

    // 6. Execute turn 100 strictly via ClusterTelegramWorker + outbox intent log.
    let worker = ClusterTelegramWorker::new(n3.clone(), 0, DEADLINE);
    let claims = DiskClaimLog::open(temp.path().join("claims")).expect("claims");
    let delivery = ExternalDeliveryWorker::new(claims);
    let bot_api = RecordingBotApiSink::new();
    assert!(!bot_api.supports_dedup());

    let exec_100 = worker
        .run_next_turn(&key_500, |_snap, upd| {
            let text = upd
                .message
                .as_ref()
                .and_then(|m| m.text.as_deref())
                .unwrap_or_default();
            (
                format!("handled:{text}").into_bytes(),
                vec![
                    TelegramOutboundIntent::from_request(&SendMessage::new(
                        500,
                        format!("echo:{text}"),
                    ))
                    .expect("intent"),
                ],
            )
        })
        .await
        .expect("run turn 100")
        .expect("turn executed");
    assert_eq!(exec_100.update_id, 100);
    assert_eq!(exec_100.seq, 1);
    assert_eq!(exec_100.committed_intents, 1);
    assert!(bot_api.snapshot().is_empty());

    let acked = worker
        .drain_outbox(&key_500, exec_100.owner, &delivery, &bot_api)
        .await
        .expect("drain outbox");
    assert_eq!(acked.len(), 1);
    assert_eq!(bot_api.snapshot().len(), 1);

    // 7. Confirmed duplicate AFTER turn 100 has ALREADY FINISHED MUST still return 200
    //    on BOTH node A and node B and MUST NOT enqueue a second copy!
    let (st_post_finish_a, _) = post_webhook(addr_a, "/tg", secret.as_str(), &u100_bytes).await;
    let (st_post_finish_b, _) = post_webhook(addr_b, "/tg", secret.as_str(), &u100_bytes).await;
    assert_eq!(st_post_finish_a, 200);
    assert_eq!(st_post_finish_b, 200);
    let after_finish = n3
        .read_chat_quorum(0, key_500.clone(), DEADLINE)
        .await
        .expect("read")
        .expect("chat");
    assert_eq!(after_finish.done, 1);
    assert!(
        after_finish.inbox.is_empty(),
        "post-turn duplicate must not re-enqueue update 100"
    );

    // 8. Halted cluster node -> /healthz returns 503 AND webhook POST returns 503!
    n1.shutdown().await;
    let (st_hz_halted, body_hz_halted) = get_http(addr_a, "/healthz").await;
    assert_eq!(st_hz_halted, 503);
    assert_eq!(
        serde_json::from_str::<Value>(&body_hz_halted).expect("hz")["status"],
        "unavailable"
    );
    let u103 = text_update(103, 502, 44, "after-node-halted");
    let (st_post_halted, _) = post_webhook(
        addr_a,
        "/tg",
        secret.as_str(),
        &serde_json::to_vec(&u103).expect("json"),
    )
    .await;
    assert_eq!(st_post_halted, 503);

    // 9. Shutting down local webhook actors -> POST returns 503!
    assert!(actors_b.shutdown(Duration::from_secs(1)).await);
    let (st_actors_closed, _) = post_webhook(
        addr_b,
        "/tg",
        secret.as_str(),
        &serde_json::to_vec(&u103).expect("json"),
    )
    .await;
    assert_eq!(st_actors_closed, 503);

    task_a.abort();
    task_b.abort();
    let _ = actors_a.shutdown(Duration::from_secs(1)).await;
    for node in [n2, n3] {
        node.shutdown().await;
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end R2+S6 real loopback HTTP Bot API polling testbed covering delayed 43, restart without offset, chatless blocking_key, Unknown recovery, lower update_id, and Halted exit"
)]
async fn cluster_polling_r2_s6_real_http_testbed_restart_chatless_unknown_lower_id_and_halted() {
    let temp = TempDir::new().expect("tempdir");
    // Inbox capacity == 1 so we can deterministically delay update 43 by pre-filling chat 200.
    let [n1, n2, n3] = start_bot_cluster("tg-poll-r2s6", &temp, 1, 3).await;

    let u40_blocker = text_update(40, 200, 2, "blocker-in-chat-200");
    let u41 = text_update(41, 100, 1, "first");
    let u43 = text_update(43, 200, 2, "delayed-second");
    let u44 = text_update(44, 300, 3, "third");

    let key_200 = chat_key_for_update(BOT_ID, &u40_blocker).expect("key 200");
    let key_100 = chat_key_for_update(BOT_ID, &u41).expect("key 100");
    let key_300 = chat_key_for_update(BOT_ID, &u44).expect("key 300");
    assert_eq!(
        n1.propose(
            0,
            Command::Admit {
                key: key_200.clone(),
                update_id: 40,
                payload: serde_json::to_vec(&u40_blocker).expect("json"),
            },
            DEADLINE,
        )
        .await
        .expect("admit blocker"),
        Outcome::Admitted(1)
    );

    // Spawn a real loopback TCP HTTP/1.1 Telegram Bot API server supporting getMe, deleteWebhook, getUpdates!
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind bot api");
    let api_addr = listener.local_addr().expect("addr");
    let queue_batches: Arc<Mutex<VecDeque<Vec<Update>>>> = Arc::new(Mutex::new(VecDeque::new()));
    let persistent_updates: Arc<Mutex<Vec<Update>>> =
        Arc::new(Mutex::new(vec![u41.clone(), u43.clone(), u44.clone()]));
    let use_queue_mode = Arc::new(AtomicBool::new(false));
    let requested_offsets: Arc<Mutex<Vec<i64>>> = Arc::new(Mutex::new(Vec::new()));
    let methods_seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    let server_task = tokio::spawn({
        let queue_batches = Arc::clone(&queue_batches);
        let persistent_updates = Arc::clone(&persistent_updates);
        let use_queue_mode = Arc::clone(&use_queue_mode);
        let requested_offsets = Arc::clone(&requested_offsets);
        let methods_seen = Arc::clone(&methods_seen);
        async move {
            loop {
                let (stream, method, params) = read_bot_api_request(&listener).await;
                methods_seen
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(method.clone());
                match method.as_str() {
                    "getMe" => write_bot_api_ok(stream, bot_full_info_json()).await,
                    "deleteWebhook" => write_bot_api_ok(stream, json!(true)).await,
                    "getUpdates" => {
                        let offset = params["offset"].as_i64().unwrap_or(0);
                        requested_offsets
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(offset);
                        let batch = if use_queue_mode.load(Ordering::SeqCst) {
                            queue_batches
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .pop_front()
                                .unwrap_or_default()
                        } else {
                            persistent_updates
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .iter()
                                .filter(|u| u.update_id >= offset)
                                .cloned()
                                .collect()
                        };
                        write_bot_api_ok(stream, json!(batch)).await;
                    }
                    other => panic!("unexpected Bot API method: {other}"),
                }
            }
        }
    });

    // Phase 1: Start managed `Polling::new` over real TCP HTTP against [41, 43, 44].
    //   - 41 admits (offset advances to 42)
    //   - 43 blocked (chat 200 full)
    //   - 44 admits (ticket 44 created in chat 300!), offset stays at 42
    let client1 = Client::new(LoopbackHttpTransport::new(api_addr));
    let ingress1 = ClusterPollingIngress::new(n1.clone(), 0, BOT_ID, DEADLINE);
    let mut poller1 = Polling::new(client1, ingress_only_chat_keyed_actors())
        .timeout(0)
        .interval(Duration::from_millis(20))
        .cluster_ingress(ingress1.clone())
        .start()
        .expect("start poller1");

    let mut ticket_44_admitted = false;
    for _ in 0..200 {
        if let Ok(Some(view_300)) = n2.read_chat_quorum(0, key_300.clone(), DEADLINE).await
            && view_300.inbox.iter().any(|(id, _)| *id == 44)
        {
            ticket_44_admitted = true;
            break;
        }
        sleep(Duration::from_millis(25)).await;
    }
    assert!(
        ticket_44_admitted,
        "ticket 44 must be admitted while 43 is delayed"
    );
    assert_eq!(poller1.offset(), 42);
    // Verify real managed startup executed getMe + deleteWebhook + getUpdates over TCP HTTP!
    {
        let seen = methods_seen.lock().expect("methods");
        assert!(seen.iter().any(|m| m == "getMe"));
        assert!(seen.iter().any(|m| m == "deleteWebhook"));
        assert!(seen.iter().any(|m| m == "getUpdates"));
    }
    // Verify polling receiver NEVER claimed chat ownership!
    for key in [&key_100, &key_300] {
        let view = n2
            .read_chat_quorum(0, key.clone(), DEADLINE)
            .await
            .expect("read")
            .expect("chat exists");
        assert_eq!(view.owner, None, "polling receiver MUST NOT claim owners");
    }

    // Phase 2: Stop receiver #1, flush in-flight proposals on n1, worker drains blocker 40.
    poller1.stop();
    poller1.wait().await.expect("poller1 stopped cleanly");
    let _ = n1
        .propose(0, Command::Barrier, DEADLINE)
        .await
        .expect("flush n1");
    let worker = ClusterTelegramWorker::new(n3.clone(), 0, DEADLINE);
    let drained = worker
        .run_next_turn(&key_200, |_s, _u| (b"drained-40".to_vec(), Vec::new()))
        .await
        .expect("drain blocker")
        .expect("blocker executed");
    assert_eq!(drained.update_id, 40);

    // Phase 3: Restart receiver #2 WITHOUT saved offset (`offset = 0`) over real TCP HTTP!
    requested_offsets.lock().expect("offsets").clear();
    let client2 = Client::new(LoopbackHttpTransport::new(api_addr));
    let ingress2 = ClusterPollingIngress::new(n2.clone(), 0, BOT_ID, DEADLINE);
    let mut poller2 = Polling::new(client2, ingress_only_chat_keyed_actors())
        .offset(0)
        .timeout(0)
        .interval(Duration::from_millis(20))
        .cluster_ingress(ingress2.clone())
        .start()
        .expect("start poller2");

    let mut saw_45 = false;
    for _ in 0..200 {
        if requested_offsets.lock().expect("offsets").contains(&45) {
            saw_45 = true;
            break;
        }
        sleep(Duration::from_millis(25)).await;
    }
    poller2.stop();
    poller2.wait().await.expect("poller2 stopped cleanly");

    assert!(saw_45, "next real HTTP getUpdates MUST request offset=45");
    assert_eq!(
        requested_offsets.lock().expect("offsets").first().copied(),
        Some(0),
        "restarted receiver started without saved offset"
    );
    assert_eq!(ingress2.confirmed_offset(), 45);
    assert_eq!(
        ingress2.duplicate_count(),
        2,
        "restarted receiver must match existing cluster tickets 41 and 44"
    );
    assert_eq!(ingress2.admitted_count(), 1, "only 43 newly admitted");

    // Verify exact-once admission and ZERO Command::Claim on chat 100 and chat 300.
    let v100 = n3
        .read_chat_quorum(0, key_100, DEADLINE)
        .await
        .expect("r")
        .expect("c");
    let v200 = n3
        .read_chat_quorum(0, key_200, DEADLINE)
        .await
        .expect("r")
        .expect("c");
    let v300 = n3
        .read_chat_quorum(0, key_300, DEADLINE)
        .await
        .expect("r")
        .expect("c");
    assert_eq!(v100.owner, None);
    assert_eq!(v300.owner, None);
    assert_eq!(v100.inbox.len(), 1);
    assert_eq!(v100.inbox[0].0, 41);
    assert_eq!(v200.inbox.len(), 1);
    assert_eq!(v200.inbox[0].0, 43);
    assert_eq!(v300.inbox.len(), 1);
    assert_eq!(v300.inbox[0].0, 44);

    // Phase 4: Chatless updates (`InlineQuery`, `Poll`, `PreCheckoutQuery`) on a dummy `by_chat`
    // registry + `IngressAdmission::Unknown` recovery during quorum loss + lower `update_id`
    // returning after extended idle time!
    use_queue_mode.store(true, Ordering::SeqCst);
    requested_offsets.lock().expect("offsets").clear();
    {
        let mut q = queue_batches.lock().expect("queue");
        q.push_back(vec![
            inline_query_update(50, 701),
            poll_update(51, "poll-51"),
            pre_checkout_update(52, 702),
        ]);
        // Simulate Telegram returning a lower `update_id = 10` after idle reset!
        q.push_back(vec![text_update(10, 600, 60, "after-idle-reset")]);
    }

    // Partition n2 BEFORE starting poller3 so the first admission attempt hits `Unknown`!
    n2.set_blocked_peers(&[1, 3]);
    n1.set_blocked_peers(&[2]);
    n3.set_blocked_peers(&[2]);

    let client3 = Client::new(LoopbackHttpTransport::new(api_addr));
    let ingress3 = ClusterPollingIngress::new(n2.clone(), 0, BOT_ID, Duration::from_millis(250));
    let mut poller3 = Polling::new(client3, ingress_only_chat_keyed_actors())
        .offset(50)
        .timeout(0)
        .interval(Duration::from_millis(20))
        .cluster_ingress(ingress3.clone())
        .start()
        .expect("start poller3");

    sleep(Duration::from_millis(350)).await;
    assert_eq!(
        poller3.offset(),
        50,
        "offset must stay at 50 while partitioned (Unknown)"
    );

    // Heal partition -> recovers from Unknown, admits all 3 chatless updates without NoKey abort,
    // advances to 53, then receives lower update_id=10 and advances cleanly to 11!
    n2.set_blocked_peers(&[]);
    n1.set_blocked_peers(&[]);
    n3.set_blocked_peers(&[]);

    let mut saw_11 = false;
    for _ in 0..200 {
        if requested_offsets.lock().expect("offsets").contains(&11) {
            saw_11 = true;
            break;
        }
        sleep(Duration::from_millis(25)).await;
    }
    poller3.stop();
    poller3
        .wait()
        .await
        .expect("poller3 must recover from Unknown and admit chatless + lower update_id cleanly");
    assert!(
        saw_11,
        "expected offset 53 followed by lower update_id advancing to 11, got {:?}",
        *requested_offsets.lock().expect("offsets")
    );
    // Update 50 may either be freshly admitted on retry OR match the already-committed in-flight
    // proposal from before the timeout (`DuplicateSeq`), so total resolved == 4 and exact-once!
    assert_eq!(ingress3.admitted_count() + ingress3.duplicate_count(), 4);
    for (upd, expected_id) in [
        (inline_query_update(50, 701), 50),
        (poll_update(51, "poll-51"), 51),
        (pre_checkout_update(52, 702), 52),
        (text_update(10, 600, 60, "after-idle-reset"), 10),
    ] {
        let key = chat_key_for_update(BOT_ID, &upd).expect("key");
        let view = n3
            .read_chat_quorum(0, key, DEADLINE)
            .await
            .expect("read")
            .expect("chat exists");
        assert_eq!(
            view.inbox.len(),
            1,
            "update {expected_id} must be admitted exactly once"
        );
        assert_eq!(view.inbox[0].0, expected_id);
    }

    // Phase 5: Halted cluster node MUST exit polling cleanly with `PollError::DurableIngress`
    // (NO infinite spin loop!).
    n1.shutdown().await;
    let halted_n2 = n2.clone();
    n2.shutdown().await;
    queue_batches
        .lock()
        .expect("queue")
        .push_back(vec![text_update(60, 601, 61, "halted-node")]);
    let client4 = Client::new(LoopbackHttpTransport::new(api_addr));
    let mut poller_halted = Polling::new(client4, ingress_only_chat_keyed_actors())
        .offset(60)
        .timeout(0)
        .interval(Duration::from_millis(20))
        .cluster_ingress(ClusterPollingIngress::new(
            halted_n2,
            0,
            BOT_ID,
            Duration::from_millis(300),
        ))
        .start()
        .expect("start halted poller");
    let res = timeout(Duration::from_secs(2), poller_halted.wait())
        .await
        .expect("halted cluster node must NOT cause an infinite polling spin loop");
    assert!(
        matches!(res, Err(PollError::DurableIngress { id: 60, .. })),
        "expected PollError::DurableIngress for halted node, got {res:?}"
    );

    server_task.abort();
    n3.shutdown().await;
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end DM4+R6 outbox non-idempotent Bot API receiver, Unknown claim blocking across restart, reconciliation, transitions, and worker Fail/TurnExhausted safety"
)]
async fn cluster_outbox_dm4_r6_non_idempotent_receiver_unknown_reconciliation_and_worker_fail_safety()
 {
    let temp = TempDir::new().expect("tempdir");
    // max_attempts == 2 so we can test Fail recovery AND TurnExhausted cleanly.
    let [n1, n2, n3] = start_bot_cluster("tg-outbox-dm4r6", &temp, 4, 2).await;
    let worker = ClusterTelegramWorker::new(n1.clone(), 0, DEADLINE);

    // 1. Corrupt JSON in inbox fails BEFORE Command::Begin -> chat.running stays false (NOT wedged)!
    let corrupt_key = ChatKey::canonical(BOT_ID, 700, "v1:cs:1");
    assert_eq!(
        n1.propose(
            0,
            Command::Admit {
                key: corrupt_key.clone(),
                update_id: 1,
                payload: b"{corrupt json".to_vec(),
            },
            DEADLINE,
        )
        .await
        .expect("admit corrupt"),
        Outcome::Admitted(1)
    );
    let err = worker
        .run_next_turn(&corrupt_key, |_s, _u| (Vec::new(), Vec::new()))
        .await
        .expect_err("corrupt json must error");
    assert!(matches!(err, ClusterTelegramError::Json(_)));
    let corrupt_view = n2
        .read_chat_quorum(0, corrupt_key, DEADLINE)
        .await
        .expect("read")
        .expect("exists");
    assert!(
        !corrupt_view.running,
        "corrupt JSON must decode before Begin so chat.running is NEVER wedged"
    );

    // 2. Handler failure AFTER Command::Begin proposes Command::Fail (chat.running stays false!)
    //    and allows retry via `collect_turn_intents` + `TelegramTurnEffects`; exhausting
    //    max_attempts returns `ClusterTelegramError::TurnExhausted`.
    let retry_upd = text_update(200, 701, 10, "/name Ada");
    let retry_key = chat_key_for_update(BOT_ID, &retry_upd).expect("retry key");
    assert_eq!(
        n1.propose(
            0,
            Command::Admit {
                key: retry_key.clone(),
                update_id: 200,
                payload: serde_json::to_vec(&retry_upd).expect("json"),
            },
            DEADLINE,
        )
        .await
        .expect("admit"),
        Outcome::Admitted(1)
    );
    let fail_err = worker
        .run_next_turn_fallible(&retry_key, |_snap, _upd| {
            Err(String::from("transient handler failure"))
        })
        .await
        .expect_err("handler failure must return Err");
    assert!(matches!(
        fail_err,
        ClusterTelegramError::HandlerFailed(ref msg) if msg == "transient handler failure"
    ));
    let after_fail = n2
        .read_chat_quorum(0, retry_key.clone(), DEADLINE)
        .await
        .expect("read")
        .expect("exists");
    assert!(
        !after_fail.running,
        "Command::Fail must clear chat.running so the chat is NOT wedged"
    );
    assert_eq!(after_fail.inbox.len(), 1);
    assert_eq!(after_fail.done, 0);

    // Second attempt succeeds using `collect_turn_intents` + `TelegramTurnEffects` producing 2 sends!
    let executed = worker
        .run_next_turn_fallible(&retry_key, |_snap, upd| {
            let text = upd
                .message
                .as_ref()
                .and_then(|m| m.text.as_deref())
                .unwrap_or_default();
            let transition = Transition::Go(
                format!("saved:{text}"),
                (String::from("first-msg"), String::from("second-msg")),
            );
            let (next_state, intents) =
                collect_turn_intents(String::new(), transition, |(m1, m2), effects| {
                    effects
                        .push_request(&SendMessage::new(701, m1))
                        .map_err(|e| e.to_string())?;
                    effects
                        .push_request(&SendMessage::new(701, m2))
                        .map_err(|e| e.to_string())?;
                    Ok::<(), String>(())
                })?;
            Ok((next_state.into_bytes(), intents))
        })
        .await
        .expect("retry succeeds")
        .expect("turn committed");
    assert_eq!(executed.seq, 1);
    assert_eq!(executed.committed_intents, 2);

    // Exhaust retry budget (`max_attempts == 2`) on chat 702 -> `TurnExhausted`!
    let exh_upd = text_update(201, 702, 11, "always-fail");
    let exh_key = chat_key_for_update(BOT_ID, &exh_upd).expect("exh key");
    assert_eq!(
        n1.propose(
            0,
            Command::Admit {
                key: exh_key.clone(),
                update_id: 201,
                payload: serde_json::to_vec(&exh_upd).expect("json"),
            },
            DEADLINE,
        )
        .await
        .expect("admit exh"),
        Outcome::Admitted(1)
    );
    for _ in 0..2 {
        assert!(matches!(
            worker
                .run_next_turn_fallible(&exh_key, |_s, _u| Err(String::from("fail")))
                .await,
            Err(ClusterTelegramError::HandlerFailed(_))
        ));
    }
    let exhausted = worker
        .run_next_turn_fallible(&exh_key, |_s, _u| Ok((Vec::new(), Vec::new())))
        .await;
    assert!(
        matches!(
            exhausted,
            Err(ClusterTelegramError::TurnExhausted { ref key, seq: 1 }) if key == &exh_key
        ),
        "expected TurnExhausted after max_attempts, got {exhausted:?}"
    );

    // 3. Real `TelegramBotApiReceiver` (`supports_dedup() == false`) over loopback HTTP Bot API:
    //    ResponseLost -> ClaimState::Unknown -> BlockedByUnknown -> ZERO second automatic send
    //    after restart/handoff -> explicit reconciliation unblocks subsequent intents!
    let bot_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let bot_addr = bot_listener.local_addr().expect("addr");
    let drop_next_response = Arc::new(AtomicBool::new(true));
    let sent_texts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let bot_server = tokio::spawn({
        let drop_next_response = Arc::clone(&drop_next_response);
        let sent_texts = Arc::clone(&sent_texts);
        async move {
            loop {
                let (stream, method, params) = read_bot_api_request(&bot_listener).await;
                assert_eq!(method, "sendMessage");
                let text = params["text"].as_str().unwrap_or_default().to_owned();
                sent_texts
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(text.clone());
                if drop_next_response.swap(false, Ordering::SeqCst) {
                    // Simulate TCP drop after Telegram received `sendMessage` -> ResponseLost!
                    drop(stream);
                    continue;
                }
                write_bot_api_ok(
                    stream,
                    json!({
                        "message_id": 900,
                        "date": 1_700_000_000,
                        "chat": { "id": params["chat_id"], "type": "private" },
                        "text": text
                    }),
                )
                .await;
            }
        }
    });

    let client = Client::new(LoopbackHttpTransport::new(bot_addr));
    let receiver = TelegramBotApiReceiver::from_client(&client);
    assert!(
        !receiver.supports_dedup(),
        "Telegram sendMessage receiver MUST report supports_dedup() == false"
    );

    let claims_dir = temp.path().join("dm4-claims");
    let delivery_1 = ExternalDeliveryWorker::new(DiskClaimLog::open(&claims_dir).expect("claims"));
    let first_err = worker
        .drain_outbox(&retry_key, executed.owner, &delivery_1, &receiver)
        .await
        .expect_err("ResponseLost on non-idempotent sendMessage must block as Unknown");
    let blocked_id = match first_err {
        ClusterTelegramError::Delivery(DeliveryError::BlockedByUnknown(id)) => id,
        other => panic!("expected BlockedByUnknown, got {other:?}"),
    };
    assert_eq!(blocked_id.key, retry_key);
    assert_eq!(blocked_id.seq, 1);
    assert_eq!(blocked_id.index, 0);
    assert!(matches!(
        delivery_1.claim_state(&blocked_id).expect("claim"),
        Some(ClaimState::Unknown { .. })
    ));
    assert_eq!(
        *sent_texts.lock().expect("sent"),
        vec![String::from("first-msg")]
    );

    // Simulate restart / handoff: a brand-new worker + ExternalDeliveryWorker re-opening the
    // persisted DiskClaimLog MUST NOT automatically re-send `first-msg`!
    let worker_after_restart = ClusterTelegramWorker::new(n2.clone(), 0, DEADLINE);
    let delivery_2 = ExternalDeliveryWorker::new(DiskClaimLog::open(&claims_dir).expect("reopen"));
    let second_err = worker_after_restart
        .drain_outbox(&retry_key, executed.owner, &delivery_2, &receiver)
        .await
        .expect_err("restarted worker must still block on Unknown");
    assert!(matches!(
        second_err,
        ClusterTelegramError::Delivery(DeliveryError::BlockedByUnknown(_))
    ));
    assert_eq!(
        sent_texts.lock().expect("sent").len(),
        1,
        "restart/handoff MUST produce ZERO second automatic sendMessage"
    );

    // Unauthorized reconciliation is rejected without clearing Unknown.
    let unauth = worker_after_restart
        .reconcile_unknown_effect(
            &delivery_2,
            blocked_id.clone(),
            executed.owner,
            Reconciliation::ConfirmedDelivered,
            ReconciliationAuth::Denied,
        )
        .await;
    assert!(matches!(
        unauth,
        Err(ClusterTelegramError::Delivery(DeliveryError::Unauthorized))
    ));

    // Authorized reconciliation (operator verified user received `first-msg`) marks Delivered
    // + Acks index 0, unblocking index 1 (`second-msg`)!
    worker_after_restart
        .reconcile_unknown_effect(
            &delivery_2,
            blocked_id,
            executed.owner,
            Reconciliation::ConfirmedDelivered,
            ReconciliationAuth::Authorized,
        )
        .await
        .expect("authorized reconciliation");

    let remaining_acked = worker_after_restart
        .drain_outbox(&retry_key, executed.owner, &delivery_2, &receiver)
        .await
        .expect("second intent delivered cleanly after reconciliation");
    assert_eq!(remaining_acked.len(), 1);
    assert_eq!(remaining_acked[0].index, 1);
    assert_eq!(
        *sent_texts.lock().expect("sent"),
        vec![String::from("first-msg"), String::from("second-msg")]
    );

    // Outbox is now completely empty.
    let final_view = n3
        .read_chat_quorum(0, retry_key, DEADLINE)
        .await
        .expect("read")
        .expect("exists");
    assert!(final_view.outbox.is_empty());

    // 4. Also verify `Reconciliation::NotDeliveredReset` unblocks resend on a fresh chat!
    let reset_upd = text_update(202, 703, 12, "resend-me");
    let reset_key = chat_key_for_update(BOT_ID, &reset_upd).expect("reset key");
    assert_eq!(
        n1.propose(
            0,
            Command::Admit {
                key: reset_key.clone(),
                update_id: 202,
                payload: serde_json::to_vec(&reset_upd).expect("json"),
            },
            DEADLINE,
        )
        .await
        .expect("admit"),
        Outcome::Admitted(1)
    );
    let exec_reset = worker
        .run_next_turn(&reset_key, |_s, _u| {
            (
                b"ok".to_vec(),
                vec![
                    TelegramOutboundIntent::from_request(&SendMessage::new(
                        703,
                        "retry-after-reset",
                    ))
                    .expect("intent"),
                ],
            )
        })
        .await
        .expect("run")
        .expect("exec");
    drop_next_response.store(true, Ordering::SeqCst);
    let blocked_reset = match worker
        .drain_outbox(&reset_key, exec_reset.owner, &delivery_2, &receiver)
        .await
        .expect_err("drop response")
    {
        ClusterTelegramError::Delivery(DeliveryError::BlockedByUnknown(id)) => id,
        other => panic!("expected BlockedByUnknown, got {other:?}"),
    };
    worker
        .reconcile_unknown_effect(
            &delivery_2,
            blocked_reset,
            exec_reset.owner,
            Reconciliation::NotDeliveredReset,
            ReconciliationAuth::Authorized,
        )
        .await
        .expect("reset unknown");
    let resent_acked = worker
        .drain_outbox(&reset_key, exec_reset.owner, &delivery_2, &receiver)
        .await
        .expect("resend succeeds after NotDeliveredReset");
    assert_eq!(resent_acked.len(), 1);

    bot_server.abort();
    for node in [n1, n2, n3] {
        node.shutdown().await;
    }
}
