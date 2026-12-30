//! Integration tests for Kubernetes headless Service DNS seed discovery and dynamic refresh.

mod common;

use std::collections::BTreeMap;
use std::future::{Future, ready};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use common::generate_cluster_pki;
use relega_cluster::{ChatKey, Command, NodeId, Outcome};
use relega_cluster_net::{
    ClusterNode, DiscoveryError, DnsDiscoveryConfig, HostResolver, NodeConfig, NodeTlsMaterial,
    SeedEndpoint, TokioHostResolver, resolve_seed_endpoints,
};
use tempfile::TempDir;
use tokio::time::sleep;

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(5);

fn key(id: i64) -> ChatKey {
    ChatKey::entity(10, id)
}

/// Dynamic in-memory [`HostResolver`] simulating Kubernetes headless Service DNS records
/// that can appear after startup or change IP/port when a `StatefulSet` pod restarts.
#[derive(Default)]
struct InMemoryResolver {
    records: Mutex<BTreeMap<(String, u16), Vec<SocketAddr>>>,
    fail_counts: Mutex<BTreeMap<(String, u16), u32>>,
    lookup_calls: AtomicUsize,
}

impl InMemoryResolver {
    fn new() -> Self {
        Self::default()
    }

    fn set(&self, host: &str, port: u16, addrs: Vec<SocketAddr>) {
        self.records
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((host.to_owned(), port), addrs);
    }

    fn fail_first(&self, host: &str, port: u16, failures: u32) {
        self.fail_counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((host.to_owned(), port), failures);
    }

    fn calls(&self) -> usize {
        self.lookup_calls.load(Ordering::SeqCst)
    }
}

impl HostResolver for InMemoryResolver {
    fn resolve(
        &self,
        host: &str,
        port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, String>> + Send + '_>> {
        self.lookup_calls.fetch_add(1, Ordering::SeqCst);
        let lookup_key = (host.to_owned(), port);
        let remaining_fail = {
            let mut fails = self
                .fail_counts
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match fails.get_mut(&lookup_key) {
                Some(count) if *count > 0 => {
                    *count -= 1;
                    true
                }
                Some(_) | None => false,
            }
        };
        if remaining_fail {
            return Box::pin(ready(Err(format!("transient NXDOMAIN for {host}:{port}"))));
        }
        let result = self
            .records
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&lookup_key)
            .cloned()
            .ok_or_else(|| format!("NXDOMAIN for {host}:{port}"));
        Box::pin(ready(result))
    }
}

async fn wait_for_peer_addr(
    node: &ClusterNode,
    peer_id: NodeId,
    expected: SocketAddr,
    timeout: Duration,
) {
    let deadline = Instant::now() + timeout;
    loop {
        if node
            .peers()
            .into_iter()
            .any(|p| p.node_id == peer_id && p.addr == expected)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "node {} never observed peer {peer_id} at {expected}; peers={:?}",
            node.node_id(),
            node.peers()
        );
        sleep(Duration::from_millis(20)).await;
    }
}

#[test]
fn seed_endpoint_parse_valid_and_invalid_cases() {
    let ipv4 = SeedEndpoint::parse("127.0.0.1:7000").expect("valid IPv4");
    assert_eq!(
        ipv4,
        SeedEndpoint::addr("127.0.0.1:7000".parse().expect("addr"))
    );
    assert_eq!(ipv4.to_string(), "127.0.0.1:7000");

    let ipv6 = SeedEndpoint::parse("[::1]:7001").expect("valid IPv6");
    assert_eq!(
        ipv6,
        SeedEndpoint::addr("[::1]:7001".parse().expect("v6 addr"))
    );
    assert_eq!(ipv6.to_string(), "[::1]:7001");

    let ipv6_full = SeedEndpoint::parse("[2001:db8::42]:9443").expect("valid full IPv6");
    assert_eq!(ipv6_full.to_string(), "[2001:db8::42]:9443");

    let k8s_dns = SeedEndpoint::parse("relega-0.relega-headless.default.svc.cluster.local:7000")
        .expect("valid K8s headless DNS");
    assert_eq!(
        k8s_dns,
        SeedEndpoint::host_port("relega-0.relega-headless.default.svc.cluster.local", 7000)
    );
    assert_eq!(
        k8s_dns.to_string(),
        "relega-0.relega-headless.default.svc.cluster.local:7000"
    );

    let k8s_fqdn: SeedEndpoint = "relega-1.relega-headless.default.svc.cluster.local.:7443"
        .parse()
        .expect("valid trailing-dot FQDN");
    assert_eq!(
        k8s_fqdn,
        SeedEndpoint::host_port("relega-1.relega-headless.default.svc.cluster.local.", 7443)
    );

    let localhost = SeedEndpoint::parse("localhost:8080").expect("localhost");
    assert_eq!(localhost, SeedEndpoint::host_port("localhost", 8080));

    // Serde round-trip for both variants.
    for ep in [&ipv4, &ipv6, &k8s_dns] {
        let json = serde_json::to_string(ep).expect("serialize");
        let decoded: SeedEndpoint = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(&decoded, ep);
    }

    let invalid_cases = [
        "",
        ":7000",
        "127.0.0.1:0",
        "[::1]:0",
        "relega-0.relega-headless.default.svc.cluster.local:0",
        "relega-0.relega-headless.default.svc.cluster.local",
        "relega-0.svc:65536",
        "relega-0.svc:abc",
        "relega-0.svc:+7000",
        " 127.0.0.1:7000",
        "relega-0.svc:7000 ",
        "relega 0.svc:7000",
        "relega-0.svc:7000\n",
        "http://relega-0.relega-headless.default.svc.cluster.local:7000",
        "https://relega-0.svc:443",
        "tcp://127.0.0.1:7000",
        "::1:7000",
        "[::1]",
        "[not-an-ip]:7000",
        "[::1]extra:7000",
        "999.999.999.999:7000",
        "-bad.svc:7000",
        "bad-.svc:7000",
        "bad..svc:7000",
        ".svc:7000",
        "relega-0.svc/path:7000",
        "user@relega-0.svc:7000",
    ];
    for raw in invalid_cases {
        let parsed = SeedEndpoint::parse(raw);
        assert!(
            matches!(parsed, Err(DiscoveryError::InvalidEndpoint { .. })),
            "must reject `{raw}`, got: {parsed:?}"
        );
    }
}

#[test]
fn dns_discovery_config_defaults_match_spec() {
    let cfg = DnsDiscoveryConfig::default();
    assert_eq!(cfg.startup_retries, 10);
    assert_eq!(cfg.startup_retry_delay, Duration::from_millis(500));
    assert_eq!(cfg.refresh_interval, Duration::from_secs(15));
}

#[tokio::test]
async fn startup_retries_recover_after_transient_failures_and_report_unresolved() {
    let resolver = InMemoryResolver::new();
    let fixed_addr: SocketAddr = "127.0.0.1:7001".parse().expect("fixed");
    let v6_addr: SocketAddr = "[::1]:7002".parse().expect("v6");
    let v4_high: SocketAddr = "127.0.0.9:7002".parse().expect("v4 high");
    let v4_low: SocketAddr = "127.0.0.2:7002".parse().expect("v4 low");

    resolver.set("pod-1.headless.svc", 7002, vec![v6_addr, v4_high, v4_low]);
    resolver.fail_first("pod-1.headless.svc", 7002, 3);
    // Return empty list for pod-2 to verify empty responses count as ResolveFailed.
    resolver.set("pod-2.headless.svc", 7003, Vec::new());

    let endpoints = vec![
        (1, SeedEndpoint::addr(fixed_addr)),
        (2, SeedEndpoint::host_port("pod-1.headless.svc", 7002)),
        (3, SeedEndpoint::host_port("pod-2.headless.svc", 7003)),
        (4, SeedEndpoint::host_port("pod-3.headless.svc", 7004)),
    ];

    let cfg = DnsDiscoveryConfig {
        startup_retries: 3,
        startup_retry_delay: Duration::from_millis(5),
        refresh_interval: Duration::from_secs(15),
    };

    let result = resolve_seed_endpoints(&endpoints, &resolver, &cfg).await;
    assert!(!result.is_complete());
    assert_eq!(result.resolved, vec![(1, fixed_addr), (2, v4_low)]);
    assert_eq!(result.unresolved.len(), 2);
    assert_eq!(result.unresolved[0].0, 3);
    assert_eq!(
        result.unresolved[0].1,
        SeedEndpoint::host_port("pod-2.headless.svc", 7003)
    );
    assert!(matches!(
        &result.unresolved[0].2,
        DiscoveryError::ResolveFailed { host, port: 7003, .. } if host == "pod-2.headless.svc"
    ));
    assert_eq!(result.unresolved[1].0, 4);
    assert!(matches!(
        &result.unresolved[1].2,
        DiscoveryError::ResolveFailed { host, port: 7004, .. } if host == "pod-3.headless.svc"
    ));
    // 4 attempts for pod-1 (3 failures + 1 success) + 4 attempts each for pod-2 and pod-3 = 12.
    // Fixed Addr endpoint never invokes resolver.
    assert_eq!(resolver.calls(), 12);

    // Verify TokioHostResolver resolves loopback cleanly.
    let tokio_addrs = TokioHostResolver
        .resolve("127.0.0.1", 7000)
        .await
        .expect("tokio resolve loopback");
    assert_eq!(tokio_addrs, vec!["127.0.0.1:7000".parse().expect("addr")]);
}

#[tokio::test]
async fn startup_retry_exhaustion_leaves_slow_pod_unresolved() {
    let resolver = InMemoryResolver::new();
    resolver.set(
        "slow-pod.headless.svc",
        7000,
        vec!["127.0.0.1:7000".parse().expect("addr")],
    );
    resolver.fail_first("slow-pod.headless.svc", 7000, 3);

    let endpoints = vec![(2, SeedEndpoint::host_port("slow-pod.headless.svc", 7000))];
    let cfg = DnsDiscoveryConfig {
        startup_retries: 2,
        startup_retry_delay: Duration::from_millis(5),
        refresh_interval: Duration::from_secs(15),
    };

    let result = resolve_seed_endpoints(&endpoints, &resolver, &cfg).await;
    assert!(result.resolved.is_empty());
    assert_eq!(result.unresolved.len(), 1);
    assert_eq!(resolver.calls(), 3);
}

fn fast_dns_config() -> DnsDiscoveryConfig {
    DnsDiscoveryConfig {
        startup_retries: 2,
        startup_retry_delay: Duration::from_millis(10),
        refresh_interval: Duration::from_millis(40),
    }
}

async fn start_dns_voter(
    cluster_id: &str,
    node_id: NodeId,
    dir: PathBuf,
    tls: NodeTlsMaterial,
    seed_endpoints: Vec<(NodeId, SeedEndpoint)>,
    resolver: Arc<InMemoryResolver>,
) -> ClusterNode {
    let cfg = NodeConfig::voter(cluster_id, node_id, VOTERS, dir, tls)
        .with_seed_endpoints(seed_endpoints)
        .with_dns_discovery(fast_dns_config())
        .with_host_resolver(resolver);
    assert!(format!("{cfg:?}").contains("<HostResolver>"));
    ClusterNode::start(cfg).await.expect("start dns voter")
}

async fn restart_voter(
    cluster_id: &str,
    node_id: NodeId,
    dir: PathBuf,
    tls: NodeTlsMaterial,
    seeds: Vec<(NodeId, SocketAddr)>,
) -> ClusterNode {
    let mut cfg = NodeConfig::voter(cluster_id, node_id, VOTERS, dir, tls);
    cfg.require_existing_disk = true;
    cfg.seeds = seeds;
    ClusterNode::start(cfg).await.expect("restart voter")
}

async fn assert_inbox_payloads(node: &ClusterNode, chat_id: i64, expected: &[&[u8]]) {
    let view = node
        .read_chat_quorum(0, key(chat_id), DEADLINE)
        .await
        .expect("quorum read")
        .expect("chat view present");
    let got: Vec<&[u8]> = view.inbox.iter().map(|(_, body)| body.as_slice()).collect();
    assert_eq!(got, expected);
}

#[tokio::test]
async fn voter_restart_on_new_port_recovers_via_dns_refresh_and_completes_quorum() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("k8s-dns", &VOTERS);
    let resolver = Arc::new(InMemoryResolver::new());

    let host_for = |id: NodeId| format!("relega-{id}.relega-headless.default.svc.cluster.local");
    let all_seeds: Vec<(NodeId, SeedEndpoint)> = VOTERS
        .into_iter()
        .map(|id| (id, SeedEndpoint::host_port(host_for(id), 7000)))
        .collect();

    // Start voter 1 while voters 2 & 3 are still booting (NXDOMAIN at startup) — verifies
    // forward progress when peers are unresolved during initial StatefulSet rollout.
    let mut nodes = Vec::with_capacity(3);
    for (idx, &id) in VOTERS.iter().enumerate() {
        let node = start_dns_voter(
            "k8s-dns",
            id,
            dirs[idx].clone(),
            pki[&id].clone(),
            all_seeds.clone(),
            Arc::clone(&resolver),
        )
        .await;
        resolver.set(&host_for(id), 7000, vec![node.listen_addr()]);
        nodes.push(node);
    }
    let [n1, n2, n3]: [ClusterNode; 3] = nodes.try_into().expect("three voters");
    let old_n3_addr = n3.listen_addr();

    wait_for_peer_addr(&n1, 2, n2.listen_addr(), DEADLINE).await;
    wait_for_peer_addr(&n1, 3, old_n3_addr, DEADLINE).await;
    wait_for_peer_addr(&n2, 3, old_n3_addr, DEADLINE).await;

    let first_outcome = n1
        .propose(
            0,
            Command::enqueue(key(1), 101, b"before-pod-restart".to_vec()),
            DEADLINE,
        )
        .await
        .expect("initial proposal must commit");
    assert!(matches!(first_outcome, Outcome::Admitted(_)));

    // Stop voter 3 and relaunch on a NEW loopback port with NO seeds of its own so ONLY
    // DNS refresh on voters 1 & 2 discovers the new address and drops stale connections.
    n3.shutdown().await;
    let n3_restarted = restart_voter("k8s-dns", 3, dirs[2].clone(), pki[&3].clone(), vec![]).await;
    let new_n3_addr = n3_restarted.listen_addr();
    assert_ne!(new_n3_addr, old_n3_addr);

    resolver.set(&host_for(3), 7000, vec![new_n3_addr]);
    wait_for_peer_addr(&n1, 3, new_n3_addr, DEADLINE).await;
    wait_for_peer_addr(&n2, 3, new_n3_addr, DEADLINE).await;

    // Shut down voter 2 so quorum strictly requires voter 1 + restarted voter 3.
    n2.shutdown().await;
    let second_outcome = n1
        .propose(
            0,
            Command::enqueue(key(1), 102, b"after-dns-refresh".to_vec()),
            DEADLINE,
        )
        .await
        .expect("quorum proposal with restarted voter 3 must succeed");
    assert!(matches!(second_outcome, Outcome::Admitted(_)));

    let expected = [
        b"before-pod-restart".as_slice(),
        b"after-dns-refresh".as_slice(),
    ];
    assert_inbox_payloads(&n1, 1, &expected).await;
    assert_inbox_payloads(&n3_restarted, 1, &expected).await;

    // Shut down remaining nodes and verify the background DNS refresh task terminates cleanly.
    n1.shutdown().await;
    n3_restarted.shutdown().await;
    let calls_after_shutdown = resolver.calls();
    sleep(Duration::from_millis(120)).await;
    assert_eq!(
        resolver.calls(),
        calls_after_shutdown,
        "DNS refresh background task must stop after ClusterNode::shutdown"
    );
}

#[tokio::test]
async fn worker_rpc_forwarding_reconnects_after_voter_dns_address_change() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("v1"),
        temp.path().join("v2"),
        temp.path().join("v3"),
        temp.path().join("w4"),
    ];
    let pki = generate_cluster_pki("k8s-worker-dns", &[1, 2, 3, 4]);
    let resolver = Arc::new(InMemoryResolver::new());

    let mut voters = Vec::with_capacity(3);
    for (idx, &id) in VOTERS.iter().enumerate() {
        let cfg = NodeConfig::voter(
            "k8s-worker-dns",
            id,
            VOTERS,
            dirs[idx].clone(),
            pki[&id].clone(),
        );
        voters.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let [n1, n2, n3]: [ClusterNode; 3] = voters.try_into().expect("three voters");
    for (a, b) in [(&n1, &n2), (&n1, &n3), (&n2, &n3)] {
        a.connect_peer(b.node_id(), b.listen_addr())
            .await
            .expect("connect voters");
    }

    let old_n1_addr = n1.listen_addr();
    resolver.set("relega-1.headless.svc", 7000, vec![old_n1_addr]);
    resolver.set("relega-2.headless.svc", 7000, vec![n2.listen_addr()]);
    resolver.set("relega-3.headless.svc", 7000, vec![n3.listen_addr()]);

    let worker_resolver = Arc::clone(&resolver);
    let worker_cfg = NodeConfig::worker(
        "k8s-worker-dns",
        4,
        VOTERS,
        dirs[3].clone(),
        pki[&4].clone(),
    )
    .with_seed_endpoints([
        (1, SeedEndpoint::host_port("relega-1.headless.svc", 7000)),
        (2, SeedEndpoint::host_port("relega-2.headless.svc", 7000)),
        (3, SeedEndpoint::host_port("relega-3.headless.svc", 7000)),
    ])
    .with_dns_discovery(fast_dns_config())
    .with_host_resolver(worker_resolver);
    let worker = ClusterNode::start(worker_cfg)
        .await
        .expect("start worker 4");

    let out1 = worker
        .propose(
            0,
            Command::enqueue(key(7), 1, b"worker-before".to_vec()),
            DEADLINE,
        )
        .await
        .expect("worker propose before restart");
    assert!(matches!(out1, Outcome::Admitted(_)));

    // Restart voter 1 on a new port, stop voter 2, and block worker -> voter 3 so worker 4
    // must reach voter 1 strictly over its DNS-refreshed address.
    n1.shutdown().await;
    n2.shutdown().await;
    let n1_restarted = restart_voter(
        "k8s-worker-dns",
        1,
        dirs[0].clone(),
        pki[&1].clone(),
        vec![(3, n3.listen_addr())],
    )
    .await;
    let new_n1_addr = n1_restarted.listen_addr();
    assert_ne!(new_n1_addr, old_n1_addr);

    worker.set_blocked_peers(&[2, 3]);
    resolver.set("relega-1.headless.svc", 7000, vec![new_n1_addr]);
    wait_for_peer_addr(&worker, 1, new_n1_addr, DEADLINE).await;

    let out2 = worker
        .propose(
            0,
            Command::enqueue(key(7), 2, b"worker-after".to_vec()),
            DEADLINE,
        )
        .await
        .expect("worker propose after DNS refresh");
    assert!(matches!(out2, Outcome::Admitted(_)));

    assert_inbox_payloads(
        &worker,
        7,
        &[b"worker-before".as_slice(), b"worker-after".as_slice()],
    )
    .await;

    worker.shutdown().await;
    n1_restarted.shutdown().await;
    n3.shutdown().await;
}
