//! Live `relega-inspect` integration tests for `relega-restaurant`:
//! verifies summary, stage funnel, route topology & live heatmap, per-guest
//! JSON state inspection, live optimistic state patching, durable diagnostics,
//! and admin audit logging over a real loopback TCP server.

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use relega_inspect::InspectConfig;
use relega_inspect::wire::{
    ActorsListResponse, AuditEntry, NodeSummaryResponse, PatchStateResponse, RoutesResponse,
};
use relega_restaurant::db::RestaurantDb;
use relega_restaurant::dialogs::RestaurantDeps;
use relega_restaurant::inspect::{
    BOT_KEY, build_restaurant_program, demo_client, seed_demo_durable, seed_demo_guests,
    start_restaurant_actors,
};
use relega_sqlite::{SqliteDurableHost, SqliteStore};
use relega_storage::DurableDiagnostics;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

async fn http_json<T: DeserializeOwned>(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> T {
    let mut stream = TcpStream::connect(addr).await.expect("connect inspect");
    let payload = body
        .map(|v| serde_json::to_vec(v).expect("encode json"))
        .unwrap_or_default();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if body.is_some() {
        req.push_str("Content-Type: application/json\r\n");
        let _ = write!(req, "Content-Length: {}\r\n", payload.len());
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await.expect("write req");
    if !payload.is_empty() {
        stream.write_all(&payload).await.expect("write body");
    }

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.expect("read resp");
    let text = String::from_utf8(raw).expect("utf8 http response");
    let (head, body_str) = text.split_once("\r\n\r\n").expect("http split");
    assert!(
        head.starts_with("HTTP/1.1 200"),
        "expected 200 OK for {method} {path}, got:\n{head}\n{body_str}"
    );
    serde_json::from_str(body_str).expect("decode json body")
}

#[tokio::test]
async fn restaurant_inspect_exposes_guests_stages_routes_patching_and_durable() {
    let store = SqliteStore::open_in_memory().expect("sqlite store");
    let db = RestaurantDb::new(store.clone());
    let restaurant = RestaurantDeps::new(db);
    let durable = Arc::new(SqliteDurableHost::open_in_memory().expect("durable host"));
    seed_demo_durable(&durable);

    let program =
        build_restaurant_program(demo_client(), store, restaurant).expect("restaurant program");
    let config = InspectConfig::default()
        .node_name(BOT_KEY)
        .allow_mutations(true);
    let (actors, inspect_host) =
        start_restaurant_actors(program, Some(config), Some(durable)).expect("start actors");
    let handle = inspect_host
        .expect("inspect host")
        .spawn_tcp("127.0.0.1:0".parse().expect("loopback"))
        .await
        .expect("spawn tcp");
    let addr = handle.local_addr().expect("local addr");

    seed_demo_guests(&actors).await;

    // 1. Summary & Stage Funnel
    let summary: NodeSummaryResponse = http_json(addr, "GET", "/_relega/summary", None).await;
    assert_eq!(summary.node_name, BOT_KEY);
    assert!(summary.allow_mutations);
    assert!(summary.has_durable);
    assert_eq!(summary.registry.active_actors, 5);
    assert!(!summary.registry.stages.is_empty());

    // 2. Static route tree & live heatmap
    let routes: RoutesResponse = http_json(addr, "GET", "/_relega/routes", None).await;
    assert!(routes.shadowed.is_empty());
    assert!(routes.routes.iter().any(|r| r.path == "restaurant/book"));
    assert!(
        routes
            .heatmap
            .iter()
            .any(|h| h.route == "restaurant/menu" && h.hits >= 1)
    );

    // 3. Actors list & live JSON state inspection
    let list: ActorsListResponse = http_json(addr, "GET", "/_relega/actors?sort=turns", None).await;
    assert_eq!(list.actors.len(), 5);
    assert!(list.actors.iter().any(|a| a.key == "cs:1001:1001"));

    let detail: Value = http_json(addr, "GET", "/_relega/actors/cs%3A1001%3A1001", None).await;
    assert_eq!(detail["state_editable"], json!(true));
    assert_eq!(detail["state"]["last_command"], json!("/register"));
    let rev = detail["actor"]["revision"].as_u64().expect("revision");
    assert!(
        detail["flight_recorder"]
            .as_array()
            .is_some_and(|arr| arr.len() >= 4)
    );

    // 4. Optimistic RFC 7396 Merge Patch updates guest notes through actor mailbox
    let patched: PatchStateResponse = http_json(
        addr,
        "PATCH",
        "/_relega/actors/cs%3A1001%3A1001/state",
        Some(&json!({
            "expected_revision": rev,
            "mode": "merge",
            "state": { "notes": "VIP window table requested" }
        })),
    )
    .await;
    assert_eq!(patched.revision, rev + 1);
    assert_eq!(patched.state["notes"], json!("VIP window table requested"));

    // 5. Durable diagnostics & audit trail
    let diag: DurableDiagnostics =
        http_json(addr, "GET", "/_relega/durable/diagnostics", None).await;
    assert_eq!(diag.unknown_effects.len(), 1);
    assert_eq!(diag.exhausted_inboxes.len(), 1);
    assert_eq!(diag.subscriptions.len(), 1);

    let audit: Vec<AuditEntry> = http_json(addr, "GET", "/_relega/audit?limit=10", None).await;
    assert!(
        audit
            .iter()
            .any(|e| e.action == "state_patch" && e.outcome == "ok")
    );

    let _ = actors.shutdown(Duration::from_secs(1)).await;
    handle.shutdown().await;
}
