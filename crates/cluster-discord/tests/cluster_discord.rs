//! Live 3-voter mTLS cluster tests for `relega-cluster-discord`:
//! Snowflake deduplication, epoch-fenced turn execution, non-idempotent outbox delivery,
//! and replica handoff + `Unknown` reconciliation.

use std::collections::BTreeMap;
use std::future::{Future, ready};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pretty_assertions::assert_eq;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
use relega_cluster::{Command, NodeId, Outcome};
use relega_cluster_discord::{
    ClusterDiscordError, ClusterDiscordIngress, ClusterDiscordWorker, DiscordClusterEvent,
    DiscordIngressOutcome, DiscordKeyMode, DiscordOutboundIntent, DiscordRestReceiver,
    discord_event_to_chat_key,
};
use relega_cluster_net::{
    ClusterNode, DeliveryError, DiskClaimLog, ExternalDeliveryWorker, NodeConfig, NodeTlsMaterial,
    Reconciliation, ReconciliationAuth,
};
use relega_discord_client::requests::CreateMessage;
use relega_discord_client::{PreparedRequest, RawResponse, Transport};
use relega_discord_types::models::MessageCreateRequest;
use relega_discord_types::{ApplicationId, ChannelId, GuildId, UserId};
use serde_json::json;
use tempfile::TempDir;

const VOTERS: [NodeId; 3] = [1, 2, 3];
const APP_ID: ApplicationId = ApplicationId::new(100_000_001);
const DEADLINE: Duration = Duration::from_secs(3);

fn generate_pki(cluster_id: &str) -> BTreeMap<NodeId, NodeTlsMaterial> {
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
    for id in VOTERS {
        let mut params = CertificateParams::new(vec![
            String::from("localhost"),
            format!("node-{id}.{cluster_id}.relega.internal"),
        ])
        .expect("leaf");
        params
            .distinguished_name
            .push(DnType::CommonName, format!("relega-node-{id}.relega"));
        let key = KeyPair::generate().expect("key");
        let cert = params.signed_by(&key, &issuer).expect("cert");
        out.insert(
            id,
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

async fn start_cluster(cluster_id: &str, temp: &TempDir) -> [ClusterNode; 3] {
    let pki = generate_pki(cluster_id);
    let mut nodes = Vec::with_capacity(3);
    for id in VOTERS {
        let mut cfg = NodeConfig::voter(
            cluster_id,
            id,
            VOTERS,
            temp.path().join(format!("n{id}")),
            pki[&id].clone(),
        );
        cfg.entity_scope = false;
        cfg.capacity = 8;
        cfg.max_attempts = 3;
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let addrs: Vec<_> = nodes
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for node in &nodes {
        for &(pid, addr) in &addrs {
            if pid != node.node_id() {
                node.connect_peer(pid, addr).await.expect("connect");
            }
        }
    }
    assert_eq!(
        nodes[0]
            .propose(0, Command::Barrier, DEADLINE)
            .await
            .expect("barrier"),
        Outcome::Barrier
    );
    nodes.try_into().expect("3 voters")
}

#[derive(Clone, Default)]
struct MockDiscordTransport {
    sent: Arc<Mutex<Vec<PreparedRequest>>>,
    fail_next: Arc<AtomicBool>,
}

impl Transport for MockDiscordTransport {
    type Error = String;

    fn send(
        &self,
        request: PreparedRequest,
    ) -> impl Future<Output = Result<RawResponse, Self::Error>> + Send {
        self.sent.lock().expect("lock").push(request);
        if self.fail_next.swap(false, Ordering::SeqCst) {
            return ready(Err(String::from("simulated connection reset after send")));
        }
        ready(Ok(RawResponse {
            status: 200,
            body: br#"{"id":"1"}"#.to_vec(),
        }))
    }
}

#[tokio::test]
async fn cluster_discord_deduplicates_executes_fenced_turns_and_reconciles_unknown_outbox() {
    let temp = TempDir::new().expect("tempdir");
    let nodes = start_cluster("discord-cluster-test", &temp).await;

    let ingress = ClusterDiscordIngress::new(nodes[0].clone(), APP_ID, 0, DEADLINE);
    let ev = DiscordClusterEvent {
        event_id: 987_654_321,
        guild_id: Some(GuildId::new(11)),
        channel_id: ChannelId::new(22),
        thread_id: Some(ChannelId::new(33)),
        user_id: UserId::new(44),
        kind: String::from("INTERACTION_CREATE"),
        payload: json!({ "command": "deploy" }),
    };

    let expected_key = discord_event_to_chat_key(APP_ID, &ev, DiscordKeyMode::GuildChannelUser);
    assert_eq!(expected_key.scope, "v1:dc:g:11:t:33:c:22:u:44");

    // 1. Admit succeeds once; second admission of the same Snowflake is deduplicated!
    let (key, first) = ingress.admit(&ev).await.expect("admit 1");
    assert_eq!(key, expected_key);
    assert_eq!(first, DiscordIngressOutcome::Accepted);
    let (_, second) = ingress.admit(&ev).await.expect("admit 2");
    assert_eq!(second, DiscordIngressOutcome::Duplicate);

    // 2. Worker executes turn and commits state + non-idempotent CreateMessage intent atomically.
    let worker = ClusterDiscordWorker::new(nodes[0].clone(), 0, DEADLINE);
    let turn = worker
        .run_next_turn(&key, |_snap, event| {
            let intent = DiscordOutboundIntent::from_request(CreateMessage::new(
                event.channel_id,
                MessageCreateRequest {
                    content: Some(String::from("Deployment queued")),
                    ..Default::default()
                },
            ))
            .expect("intent");
            (b"state:v1".to_vec(), vec![intent])
        })
        .await
        .expect("run turn")
        .expect("executed");
    assert_eq!(turn.seq, 1);
    assert_eq!(turn.committed_intents, 1);

    // 3. First delivery attempt loses response -> ExternalDeliveryWorker refuses automatic retry
    //    because DiscordRestReceiver::supports_dedup() == false, surfacing Unknown!
    let claim_log = DiskClaimLog::open(temp.path().join("claims.log")).expect("claim log");
    let delivery = ExternalDeliveryWorker::new(claim_log);
    let transport = MockDiscordTransport::default();
    transport.fail_next.store(true, Ordering::SeqCst);
    let receiver = DiscordRestReceiver::new(transport.clone());

    let err = worker
        .drain_outbox(&key, turn.owner, &delivery, &receiver)
        .await
        .expect_err("must stop on Unknown for non-idempotent Discord send");
    let unknown_id = match err {
        ClusterDiscordError::Delivery(DeliveryError::BlockedByUnknown(id)) => id,
        other => panic!("expected DeliveryError::BlockedByUnknown, got {other:?}"),
    };

    // Unauthorized reconciliation must fail without clearing Unknown!
    let denied = worker
        .reconcile_unknown_effect(
            &delivery,
            unknown_id.clone(),
            turn.owner,
            Reconciliation::ConfirmedDelivered,
            ReconciliationAuth::Denied,
        )
        .await;
    assert!(matches!(
        denied,
        Err(ClusterDiscordError::Delivery(DeliveryError::Unauthorized))
    ));

    // 4. Operator verifies message landed on Discord and reconciles as ConfirmedDelivered -> Ack completes!
    worker
        .reconcile_unknown_effect(
            &delivery,
            unknown_id,
            turn.owner,
            Reconciliation::ConfirmedDelivered,
            ReconciliationAuth::Authorized,
        )
        .await
        .expect("reconcile");

    let remaining = worker
        .drain_outbox(&key, turn.owner, &delivery, &receiver)
        .await
        .expect("drain after reconcile");
    assert!(remaining.is_empty());
    assert_eq!(transport.sent.lock().expect("lock").len(), 1);
    assert_eq!(
        transport.sent.lock().expect("lock")[0].path,
        "/channels/22/messages"
    );

    for node in nodes {
        node.shutdown().await;
    }
}
