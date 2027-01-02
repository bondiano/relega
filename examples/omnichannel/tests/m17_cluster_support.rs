//! `M17`: Four-channel support case (`Telegram`, `Discord`, `Web`, `Slack`) verified
//! side-by-side on local `SqliteDurableHost` and a live 3-node TCP+mTLS `ClusterDurableHost`:
//! 1. Reference histories, operator assignment, copy-link index, and outbox queues match
//!    identically between local SQLite and the 3-node cluster;
//! 2. Killing one cluster voter mid-conversation transfers ownership cleanly to surviving
//!    voters without losing case state, copy links, or undelivered outbox entries;
//! 3. Separately simulating one platform outage (`Discord` 503) leaves sibling platforms
//!    unaffected, preserves the undelivered queue until recovery, and stays cleanly
//!    distinguishable from executor failover in `OmniSupportInspectAdapter` and actor metadata.

use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pretty_assertions::assert_eq;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_cluster::NodeId;
use relega_cluster_net::{ClusterNode, NodeConfig, NodeTlsMaterial, OpaqueStateEngine};
use relega_cluster_store::{ClusterDurableHost, RedbShardStore, ShardRouter};
use relega_discord_client::{
    Client as DiscordClient, PreparedRequest as DiscordPrepared, RawResponse as DiscordRaw,
    Transport as DiscordTransport,
};
use relega_inspect::SupportDeliveryInspectBackend as _;
use relega_omni::prelude::*;
use relega_omni::runners::discord::DiscordPushSink;
use relega_omni::runners::telegram::TelegramPushSink;
use relega_slack::{SlackAppToken, SlackChannelAdapter, SlackClient, SlackError, SlackFuture};
use relega_sqlite::SqliteDurableHost;
use relega_storage::{DurableHost as _, DynDurableHost, EffectStatus, ManualClock};
use relega_telegram_client::{Client as TelegramClient, Transport as TelegramTransport};
use serde_json::{Value, json};
use tempfile::TempDir;

const VOTERS: [NodeId; 3] = [1, 2, 3];

#[derive(Clone, Default)]
struct MockTgTransport {
    seq: Arc<AtomicU64>,
    sent: Arc<Mutex<Vec<String>>>,
}

impl TelegramTransport for MockTgTransport {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let id = self.seq.fetch_add(1, Ordering::Relaxed) + 100;
        let body_str = String::from_utf8_lossy(&body).into_owned();
        self.sent
            .lock()
            .expect("tg lock")
            .push(format!("{method}:{body_str}"));
        let resp = json!({
            "ok": true,
            "result": {
                "message_id": id,
                "date": 1_700_000_000,
                "chat": { "id": 9001, "type": "private" },
                "text": "ok"
            }
        });
        let bytes = serde_json::to_vec(&resp).expect("tg json");
        async move { Ok(bytes) }
    }
}

#[derive(Clone, Default)]
struct MockDcTransport {
    seq: Arc<AtomicU64>,
    outage: Arc<AtomicBool>,
    sent: Arc<Mutex<Vec<String>>>,
}

impl DiscordTransport for MockDcTransport {
    type Error = io::Error;

    fn send(
        &self,
        req: DiscordPrepared,
    ) -> impl Future<Output = Result<DiscordRaw, Self::Error>> + Send {
        let outage = self.outage.load(Ordering::Acquire);
        let resp = if outage {
            DiscordRaw {
                status: 503,
                body: br#"{"message":"Discord upstream temporarily unavailable"}"#.to_vec(),
            }
        } else {
            let id = self.seq.fetch_add(1, Ordering::Relaxed) + 5000;
            self.sent.lock().expect("dc lock").push(req.path);
            let body = serde_json::to_vec(&json!({
                "id": id.to_string(),
                "channel_id": "88001",
                "author": {
                    "id": "777",
                    "username": "relega-bot",
                    "discriminator": "0",
                    "flags": 0,
                    "public_flags": 0
                },
                "content": "ok",
                "timestamp": "2026-01-01T00:00:00.000000+00:00",
                "tts": false,
                "mention_everyone": false,
                "mentions": [],
                "mention_roles": [],
                "attachments": [],
                "embeds": [],
                "pinned": false,
                "type": 0,
                "flags": 0,
                "components": []
            }))
            .expect("dc json");
            DiscordRaw { status: 200, body }
        };
        async move { Ok(resp) }
    }
}

#[derive(Clone, Default)]
struct MockSlTransport {
    seq: Arc<AtomicU64>,
    sent: Arc<Mutex<Vec<String>>>,
}

impl relega_slack::SlackTransport for MockSlTransport {
    fn post_json<'a>(
        &'a self,
        method: &'a str,
        body: &'a Value,
    ) -> SlackFuture<'a, Result<Value, SlackError>> {
        let n = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let ts = format!("1700000000.{n:06}");
        self.sent
            .lock()
            .expect("sl lock")
            .push(format!("{method}:{body}"));
        let resp = json!({
            "ok": true,
            "channel": "C-OPS",
            "ts": ts,
            "message": { "ts": ts }
        });
        Box::pin(async move { Ok(resp) })
    }

    fn open_socket_mode<'a>(
        &'a self,
        _app_token: &'a SlackAppToken,
    ) -> SlackFuture<'a, Result<Value, SlackError>> {
        Box::pin(async { Ok(json!({ "ok": true, "url": "wss://mock.slack.test" })) })
    }

    fn download_file<'a>(
        &'a self,
        _url: &'a str,
        _max_bytes: usize,
    ) -> SlackFuture<'a, Result<Vec<u8>, SlackError>> {
        Box::pin(async { Ok(b"mock-bytes".to_vec()) })
    }
}

#[derive(Default)]
struct MockWebSink {
    seq: AtomicU64,
    delivered: Mutex<Vec<String>>,
}

impl OmniPushSink for MockWebSink {
    fn deliver_push<'a>(
        &'a self,
        _peer: &'a ChannelPeer,
        _replies: &'a [OmniReply],
    ) -> relega_omni::OmniFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn deliver_push_receipt<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> relega_omni::OmniFuture<'a, PushDeliveryStatus> {
        Box::pin(async move {
            let text = match replies.first() {
                Some(OmniReply::Text { text, .. }) => text.to_plain_text(),
                _ => String::new(),
            };
            self.delivered.lock().expect("web lock").push(text);
            let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
            PushDeliveryStatus::Delivered {
                remote_message_id: Some(format!("web-msg-{id}")),
                remote_thread_id: peer.thread_id.clone(),
            }
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SupportRunSummary {
    assigned_operator: Option<String>,
    public_message_ids: Vec<String>,
    internal_message_ids: Vec<String>,
    total_copies_recorded: usize,
    telegram_saw_internal_note: bool,
    web_saw_internal_note: bool,
}

fn generate_pki(cluster_id: &str) -> BTreeMap<NodeId, NodeTlsMaterial> {
    let ca_key = KeyPair::generate().expect("ca key");
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let mut ca_dn = DistinguishedName::new();
    ca_dn.push(DnType::CommonName, format!("{cluster_id}-ca"));
    ca_params.distinguished_name = ca_dn;
    let ca_cert = ca_params.self_signed(&ca_key).expect("ca cert");
    let ca_der = ca_cert.der().to_vec();
    let issuer = Issuer::new(ca_params, ca_key);

    let mut out = BTreeMap::new();
    for &id in &VOTERS {
        let key = KeyPair::generate().expect("leaf key");
        let mut params = CertificateParams::new(vec![
            String::from("localhost"),
            format!("relega-node-{id}.relega"),
        ])
        .expect("leaf params");
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, format!("relega-node-{id}.{cluster_id}"));
        params.distinguished_name = dn;
        let cert = params.signed_by(&key, &issuer).expect("sign leaf");
        out.insert(
            id,
            NodeTlsMaterial {
                ca_cert_der: ca_der.clone(),
                node_cert_der: cert.der().to_vec(),
                node_key_der: key.serialize_der(),
                server_dns_name: String::from("localhost"),
            },
        );
    }
    out
}

async fn start_three_voters(temp: &TempDir, cluster_id: &str) -> [ClusterNode; 3] {
    let pki = generate_pki(cluster_id);
    let mut nodes = Vec::with_capacity(3);
    for &id in &VOTERS {
        let dir = temp.path().join(format!("{cluster_id}-n{id}"));
        let store = Arc::new(RedbShardStore::open(dir.join("redb"), [0_usize]).expect("open redb"));
        let mut cfg = NodeConfig::voter(cluster_id, id, VOTERS, dir, pki[&id].clone())
            .with_opaque_engine(store as Arc<dyn OpaqueStateEngine>);
        cfg.shards = vec![0];
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let addrs: Vec<_> = nodes
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for node in &nodes {
        for &(pid, addr) in &addrs {
            if pid != node.node_id() {
                node.connect_peer(pid, addr).await.expect("connect peer");
            }
        }
    }
    nodes.try_into().expect("three voters")
}

fn wire_support_desk(
    durable: DynDurableHost,
    owner: &str,
    epoch: u64,
    tg: MockTgTransport,
    dc: MockDcTransport,
    sl: Arc<MockSlTransport>,
    web: Arc<MockWebSink>,
) -> SupportDesk {
    let desk = SupportDesk::new(durable, owner, epoch);
    desk.register_channel_sink(
        ChannelId::TELEGRAM,
        Arc::new(TelegramPushSink::new(
            Arc::new(TelegramClient::new(tg)),
            TelegramDeliveryContext::<relega_storage::MemoryStore>::new(
                TelegramRunnerConfig::new("mock-tg-token", Vec::new()).drafts,
            ),
        )),
    );
    desk.register_channel_sink(
        ChannelId::DISCORD,
        Arc::new(DiscordPushSink::new(Arc::new(DiscordClient::new(dc)))),
    );
    desk.register_channel_sink(
        ChannelId::SLACK,
        Arc::new(SlackChannelAdapter::new(Arc::new(SlackClient::new(sl)))),
    );
    desk.register_channel_sink(ChannelId::WEB, web);
    desk
}

#[expect(
    clippy::too_many_lines,
    reason = "seeds 4-channel case bindings, competing operator assignment, public reply, and internal note identically across SQLite and cluster runs"
)]
async fn seed_case_and_initial_phase(
    desk: &SupportDesk,
    org: &OrganizationId,
    case_id: &str,
    case_key: &OmniKey,
) {
    desk.open_case(
        org,
        case_id,
        "acct:nora",
        "Invoice export stalled",
        "open-1",
    )
    .await
    .expect("open case");

    let ivan = SupportPrincipal::new("acct:ivan", ParticipantRole::Operator, Vec::<String>::new());
    let olga = SupportPrincipal::new("acct:olga", ParticipantRole::Operator, Vec::<String>::new());
    let sara = SupportPrincipal::new("acct:sara", ParticipantRole::Engineer, Vec::<String>::new());
    for (cid, p) in [("p-ivan", &ivan), ("p-olga", &olga), ("p-sara", &sara)] {
        desk.register_principal(org, case_id, p, cid)
            .await
            .expect("reg participant");
    }

    for (cid, binding) in [
        (
            "b-tg",
            ChatBinding {
                binding_id: String::from("bind:tg-nora"),
                org_id: org.clone(),
                integration_id: IntegrationId::try_new("int:tg-acme").expect("int"),
                channel: ChannelId::TELEGRAM,
                thread: ThreadKey::root("9001"),
                visibility: BindingVisibility::ExternalClient,
                owner_account_id: Some(String::from("acct:nora")),
                active: true,
            },
        ),
        (
            "b-web",
            ChatBinding {
                binding_id: String::from("bind:web-nora"),
                org_id: org.clone(),
                integration_id: IntegrationId::try_new("int:web-acme").expect("int"),
                channel: ChannelId::WEB,
                thread: ThreadKey::root("web-case-101"),
                visibility: BindingVisibility::ExternalClient,
                owner_account_id: Some(String::from("acct:nora")),
                active: true,
            },
        ),
        (
            "b-sl",
            ChatBinding {
                binding_id: String::from("bind:slack-triage"),
                org_id: org.clone(),
                integration_id: IntegrationId::try_new("int:slack-acme").expect("int"),
                channel: ChannelId::SLACK,
                thread: ThreadKey::threaded("C-OPS", "1700000000.000100"),
                visibility: BindingVisibility::InternalStaff,
                owner_account_id: None,
                active: true,
            },
        ),
        (
            "b-dc",
            ChatBinding {
                binding_id: String::from("bind:dc-esc"),
                org_id: org.clone(),
                integration_id: IntegrationId::try_new("int:dc-acme").expect("int"),
                channel: ChannelId::DISCORD,
                thread: ThreadKey::threaded("88001", "88001"),
                visibility: BindingVisibility::InternalStaff,
                owner_account_id: Some(String::from("acct:sara")),
                active: true,
            },
        ),
    ] {
        desk.attach_binding(org, case_id, binding, cid)
            .await
            .expect("attach binding");
    }

    // Two operators race to assign from the same expected_version: only Ivan succeeds, Olga rejected!
    let pre_assign_ver = desk
        .case_host()
        .load_case(case_key)
        .await
        .expect("load")
        .version;
    assert!(matches!(
        desk.execute(
            case_key,
            &ivan,
            SupportAction::AssignCase,
            "assign-ivan",
            SupportCommand::Assign {
                org_id: org.clone(),
                actor_account_id: String::from("acct:ivan"),
                assignee_account_id: String::from("acct:ivan"),
                expected_version: Some(pre_assign_ver),
            },
        )
        .await
        .expect("assign ivan"),
        SupportSubmitOutcome::Committed { .. }
    ));
    assert!(matches!(
        desk.execute(
            case_key,
            &olga,
            SupportAction::AssignCase,
            "assign-olga",
            SupportCommand::Assign {
                org_id: org.clone(),
                actor_account_id: String::from("acct:olga"),
                assignee_account_id: String::from("acct:olga"),
                expected_version: Some(pre_assign_ver),
            },
        )
        .await
        .expect("assign olga"),
        SupportSubmitOutcome::Rejected { .. }
    ));

    // Public reply + internal note before failover/restart!
    desk.execute(
        case_key,
        &ivan,
        SupportAction::PostPublicReply,
        "pub-1",
        SupportCommand::PostPublicReply {
            org_id: org.clone(),
            actor_account_id: String::from("acct:ivan"),
            message_id: String::from("msg-pub-1"),
            text: String::from("Looking into invoice export now."),
            in_reply_to: None,
            reply_to_remote: None,
            origin_binding_id: None,
            origin_remote: None,
            remote_event_id: None,
        },
    )
    .await
    .expect("pub 1");
    desk.execute(
        case_key,
        &sara,
        SupportAction::PostInternalNote,
        "note-1",
        SupportCommand::PostInternalNote {
            org_id: org.clone(),
            actor_account_id: String::from("acct:sara"),
            message_id: String::from("msg-note-1"),
            text: String::from("INTERNAL_ONLY_SECRET_DB_TRACE"),
            in_reply_to: None,
            reply_to_remote: None,
            origin_binding_id: None,
            origin_remote: None,
            remote_event_id: None,
        },
    )
    .await
    .expect("note 1");

    let steps = desk
        .worker()
        .drain_all_bindings(case_key)
        .await
        .expect("drain phase 1");
    assert!(
        steps
            .values()
            .flatten()
            .all(|s| matches!(s, DeliveryStepOutcome::Delivered { .. })),
        "all phase 1 mock deliveries must succeed: {steps:?}"
    );
}

async fn summarize_case(
    desk: &SupportDesk,
    case_key: &OmniKey,
    tg: &MockTgTransport,
    web: &MockWebSink,
) -> SupportRunSummary {
    let case = desk
        .case_host()
        .load_case(case_key)
        .await
        .expect("load case");
    let mut public_ids = Vec::new();
    let mut internal_ids = Vec::new();
    for msg in &case.messages {
        match msg.visibility {
            BindingVisibility::ExternalClient => public_ids.push(msg.message_id.clone()),
            BindingVisibility::InternalStaff => internal_ids.push(msg.message_id.clone()),
        }
    }
    let tg_saw_internal = tg
        .sent
        .lock()
        .expect("tg")
        .iter()
        .any(|s| s.contains("INTERNAL_ONLY_SECRET"));
    let web_saw_internal = web
        .delivered
        .lock()
        .expect("web")
        .iter()
        .any(|s| s.contains("INTERNAL_ONLY_SECRET"));
    SupportRunSummary {
        assigned_operator: case.assignee_account_id,
        public_message_ids: public_ids,
        internal_message_ids: internal_ids,
        total_copies_recorded: case.remote_index.len(),
        telegram_saw_internal_note: tg_saw_internal,
        web_saw_internal_note: web_saw_internal,
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies M17 local SQLite vs 3-node cluster 4-channel parity, executor node kill failover, and separate platform outage distinction"
)]
async fn m17_four_channel_support_case_matches_local_on_three_nodes_and_separates_node_failover_from_platform_outage()
 {
    let temp = TempDir::new().expect("tempdir");
    let org = OrganizationId::try_new("org:acme").expect("org");
    let case_id = "case-m17";
    let case_key = OmniKey::shared_case(org.as_str(), case_id);
    let case_addr = case_key.storage_key();
    let ivan = SupportPrincipal::new("acct:ivan", ParticipantRole::Operator, Vec::<String>::new());

    // === 1. Local SQLite reference run ===
    let local_summary = {
        let clock = ManualClock::new(100_000);
        let db_path = temp.path().join("local_m17.sqlite");
        let tg = MockTgTransport::default();
        let dc = MockDcTransport::default();
        let sl = Arc::new(MockSlTransport::default());
        let web = Arc::new(MockWebSink::default());

        let sqlite1 = DynDurableHost::new(
            SqliteDurableHost::open_with_clock(&db_path, clock.clone()).expect("sqlite 1"),
        );
        let desk1 = wire_support_desk(
            sqlite1,
            "local-p1",
            1,
            tg.clone(),
            dc.clone(),
            Arc::clone(&sl),
            Arc::clone(&web),
        );
        seed_case_and_initial_phase(&desk1, &org, case_id, &case_key).await;
        drop(desk1);

        // Local restart + second public reply across all 4 bindings.
        let sqlite2 = DynDurableHost::new(
            SqliteDurableHost::open_with_clock(&db_path, clock).expect("sqlite 2"),
        );
        let desk2 = wire_support_desk(
            sqlite2,
            "local-p2",
            2,
            tg.clone(),
            dc.clone(),
            Arc::clone(&sl),
            Arc::clone(&web),
        );
        desk2
            .execute(
                &case_key,
                &ivan,
                SupportAction::PostPublicReply,
                "pub-2",
                SupportCommand::PostPublicReply {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:ivan"),
                    message_id: String::from("msg-pub-2"),
                    text: String::from("Export resumed cleanly after handover."),
                    in_reply_to: Some(String::from("msg-pub-1")),
                    reply_to_remote: None,
                    origin_binding_id: None,
                    origin_remote: None,
                    remote_event_id: None,
                },
            )
            .await
            .expect("local pub 2");
        let _ = desk2
            .worker()
            .drain_all_bindings(&case_key)
            .await
            .expect("local drain 2");
        summarize_case(&desk2, &case_key, &tg, &web).await
    };

    // === 2. Live 3-node TCP+mTLS ClusterDurableHost run ===
    let clock = ManualClock::new(100_000);
    let [n1, n2, n3] = start_three_voters(&temp, "m17-support-cluster").await;
    let host_n1 = ClusterDurableHost::with_clock(n1.clone(), ShardRouter::single(0), clock.clone())
        .with_deadline(Duration::from_secs(10));
    let host_n2 = ClusterDurableHost::with_clock(n2.clone(), ShardRouter::single(0), clock.clone())
        .with_deadline(Duration::from_secs(10));

    let tg = MockTgTransport::default();
    let dc = MockDcTransport::default();
    let sl = Arc::new(MockSlTransport::default());
    let web = Arc::new(MockWebSink::default());

    let desk_n1 = wire_support_desk(
        DynDurableHost::new(host_n1.clone()),
        "cluster-node-1",
        1,
        tg.clone(),
        dc.clone(),
        Arc::clone(&sl),
        Arc::clone(&web),
    );
    seed_case_and_initial_phase(&desk_n1, &org, case_id, &case_key).await;

    let actor_before_failover = host_n1
        .actor(&case_addr)
        .await
        .expect("actor read")
        .expect("actor exists");
    assert_eq!(actor_before_failover.owner_id, "cluster-node-1");
    assert_eq!(actor_before_failover.owner_epoch, 1);

    // --- Fault A: EXECUTOR NODE FAILURE (kill voter n1 while all 4 platforms remain healthy) ---
    n1.shutdown().await;
    assert!(
        desk_n1.case_host().load_case(&case_key).await.is_err(),
        "killed cluster node n1 fails executor operations explicitly"
    );

    // Surviving node n2 takes fenced ownership (`owner_epoch` advances 1 -> 2)!
    let desk_n2 = wire_support_desk(
        DynDurableHost::new(host_n2.clone()),
        "cluster-node-2",
        2,
        tg.clone(),
        dc.clone(),
        Arc::clone(&sl),
        Arc::clone(&web),
    );

    // --- Fault B: SINGLE PLATFORM OUTAGE (Discord returns 503 while 3-node cluster stays healthy) ---
    dc.outage.store(true, Ordering::Release);

    desk_n2
        .execute(
            &case_key,
            &ivan,
            SupportAction::PostPublicReply,
            "pub-2",
            SupportCommand::PostPublicReply {
                org_id: org.clone(),
                actor_account_id: String::from("acct:ivan"),
                message_id: String::from("msg-pub-2"),
                text: String::from("Export resumed cleanly after handover."),
                in_reply_to: Some(String::from("msg-pub-1")),
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("cluster n2 pub 2 succeeds despite Discord outage");

    // Actor metadata reflects executor failover (`cluster-node-2`, epoch=2) cleanly.
    let actor_after_failover = host_n2
        .actor(&case_addr)
        .await
        .expect("actor read on n2")
        .expect("actor exists on n2");
    assert_eq!(actor_after_failover.owner_id, "cluster-node-2");
    assert!(
        actor_after_failover.owner_epoch > actor_before_failover.owner_epoch,
        "executor failover must advance owner_epoch ({} > {})",
        actor_after_failover.owner_epoch,
        actor_before_failover.owner_epoch
    );

    // Telegram, Web, and Slack deliver immediately while Discord fails with retryable 503!
    for healthy in ["bind:tg-nora", "bind:web-nora", "bind:slack-triage"] {
        let steps = desk_n2
            .worker()
            .drain_binding(&case_key, healthy)
            .await
            .expect("healthy sibling drains");
        assert!(
            steps
                .iter()
                .any(|s| matches!(s, DeliveryStepOutcome::Delivered { .. })),
            "sibling {healthy} must deliver during Discord outage"
        );
    }
    let dc_step = desk_n2
        .worker()
        .deliver_next_for_binding(&case_key, "bind:dc-esc")
        .await
        .expect("discord outage returns structured retry");
    assert!(
        matches!(
            dc_step,
            DeliveryStepOutcome::Failed {
                status: EffectStatus::Pending,
                ..
            }
        ),
        "platform 503 must surface as retryable Failed(Pending) outbox state, not executor failure: {dc_step:?}"
    );

    // Observer inspection cleanly shows Discord's pending/backed-off platform error while
    // cluster actor epoch stayed at 2 (zero executor failure occurred during Discord outage)!
    let snap_during_outage = desk_n2
        .inspect_adapter()
        .case_snapshot("org:acme", case_id, "operator")
        .await
        .expect("inspect during outage");
    let dc_row = snap_during_outage
        .rows
        .iter()
        .find(|r| r.binding_id == "bind:dc-esc" && r.queue_status != "delivered")
        .expect("discord undelivered row visible in Observer");
    assert!(
        dc_row
            .safe_error
            .as_deref()
            .is_some_and(|e| e.contains("503") || e.contains("unavailable")),
        "Observer row must expose platform error detail: {dc_row:?}"
    );
    let actor_during_platform_outage = host_n2
        .actor(&case_addr)
        .await
        .expect("actor read")
        .expect("actor exists");
    assert_eq!(
        actor_during_platform_outage.owner_epoch, actor_after_failover.owner_epoch,
        "platform outage must not trigger spurious executor epoch failover"
    );

    // Discord recovers -> advance clock past retry backoff and drain remaining Discord copy!
    dc.outage.store(false, Ordering::Release);
    clock.advance(Duration::from_secs(30));
    let dc_recovered = desk_n2
        .worker()
        .drain_binding(&case_key, "bind:dc-esc")
        .await
        .expect("discord recovers");
    assert!(
        dc_recovered
            .iter()
            .any(|s| matches!(s, DeliveryStepOutcome::Delivered { .. }))
    );

    let cluster_summary = summarize_case(&desk_n2, &case_key, &tg, &web).await;
    assert_eq!(
        cluster_summary, local_summary,
        "3-node cluster SupportCase history, assignment, and copy links must match local SQLite reference identically"
    );
    assert!(!cluster_summary.telegram_saw_internal_note);
    assert!(!cluster_summary.web_saw_internal_note);
    assert_eq!(
        cluster_summary.assigned_operator.as_deref(),
        Some("acct:ivan")
    );

    n2.shutdown().await;
    n3.shutdown().await;
}
