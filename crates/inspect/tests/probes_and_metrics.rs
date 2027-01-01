//! Integration tests for Kubernetes `/livez`, `/readyz`, Prometheus `/metrics`,
//! and the pure-Rust `--drain` preStop HTTP client (`run_drain_http`).

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use relega_cluster_net::tls::test_pki::generate_cluster_pki;
use relega_cluster_net::{ClusterNode, NodeConfig};
use relega_core::bot::{Bot, Change, Program};
use relega_core::router::{Routable, Router};
use relega_inspect::{DrainCliError, InspectConfig, InspectHost, JsonInspectCodec, run_drain_http};
use relega_tokio::Registry;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt as _;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct MiniState {
    hits: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct MiniEvent {
    room: String,
}

#[derive(Debug)]
struct MiniErr;

impl fmt::Display for MiniErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("mini err")
    }
}

impl Routable for MiniEvent {
    type Message = Self;

    fn message(&self) -> Option<&Self::Message> {
        Some(self)
    }
}

fn mini_program() -> impl Program<MiniState, MiniErr, (), MiniEvent, ()> {
    let router = Router::for_event().on(
        |_ev: &MiniEvent| Some(()),
        |(): ()| async { Ok(Change::Handled) },
    );
    Bot::<MiniState, MiniErr, (), MiniEvent>::new(()).plugin(router)
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end Kubernetes probes, Prometheus metrics, and pure-Rust --drain preStop integration test"
)]
async fn livez_readyz_metrics_and_pure_rust_drain_client() {
    let dir = TempDir::new().expect("tempdir");
    let voters = vec![1_u64];
    let pki = generate_cluster_pki("inspect-k8s", &voters);
    let mut cfg = NodeConfig::voter(
        "inspect-k8s",
        1,
        voters,
        dir.path().join("n1"),
        pki[&1].clone(),
    );
    cfg.listen_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let node = ClusterNode::start(cfg).await.expect("start single voter");

    // Commit one write + one ReadIndex so Prometheus metrics are non-zero.
    node.add_learner(0, 2, Duration::from_secs(3))
        .await
        .expect("commit learner");
    assert!(node.is_shard_healthy(0, Duration::from_secs(3)).await);

    let actors = Registry::keyed(mini_program(), MiniState::default, |ev: &MiniEvent| {
        Some(ev.room.clone())
    })
    .start()
    .expect("start actors");

    let host = InspectHost::new(
        actors,
        JsonInspectCodec::new(),
        InspectConfig::default()
            .node_name("relega-0")
            .bearer_token("k8s-drain-secret")
            .allow_mutations(true),
    )
    .with_cluster(node.clone());

    let app = host.router();

    // 1. /livez & /readyz work without Bearer token and return 200 OK while healthy.
    let live_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/livez")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("livez");
    assert_eq!(live_resp.status(), StatusCode::OK);

    let ready_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/readyz")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("readyz");
    assert_eq!(ready_resp.status(), StatusCode::OK);
    let ready_json: Value = serde_json::from_slice(
        &ready_resp
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes(),
    )
    .expect("json");
    assert_eq!(ready_json["ready"], true);

    // 2. /metrics exports Prometheus format with real non-zero Paxos, WAL, ReadIndex, and SWIM gauges.
    let metrics_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/metrics")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("metrics");
    assert_eq!(metrics_resp.status(), StatusCode::OK);
    let prom_body = String::from_utf8(
        metrics_resp
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec(),
    )
    .expect("utf8");
    assert!(prom_body.contains("relega_actors_active "));
    assert!(prom_body.contains("relega_paxos_commit_duration_seconds_count 1"));
    assert!(prom_body.contains("relega_read_index_duration_seconds_count 1"));
    assert!(prom_body.contains("relega_wal_fsync_duration_seconds_count"));
    assert!(prom_body.contains("relega_swim_peers_by_state{state=\"alive\"} 1"));
    assert!(prom_body.contains("relega_learners_count 1"));

    // 3. Spawn real TCP InspectHost and exercise pure-Rust `run_drain_http` (no curl/sh!).
    let handle = host
        .spawn_tcp(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .await
        .expect("spawn tcp");
    let addr = handle.local_addr().expect("addr").to_string();

    // Missing / wrong token MUST fail loudly with HTTP 401 (no `|| true`!).
    let unauth = run_drain_http(&addr, None, 0, Duration::from_secs(5)).await;
    assert!(matches!(
        unauth,
        Err(DrainCliError::HttpStatus { status: 401, .. })
    ));

    // Valid token succeeds and puts node into `Draining` state.
    let ok_body = run_drain_http(&addr, Some("k8s-drain-secret"), 0, Duration::from_secs(5))
        .await
        .expect("authorized drain");
    assert!(ok_body.contains("Draining"));

    // 4. After drain: /readyz MUST return 503 while /livez STILL returns 200 OK!
    let ready_after = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/readyz")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("readyz after drain");
    assert_eq!(ready_after.status(), StatusCode::SERVICE_UNAVAILABLE);

    let live_after = app
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/livez")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("livez after drain");
    assert_eq!(live_after.status(), StatusCode::OK);

    handle.shutdown().await;
    node.shutdown().await;
}
