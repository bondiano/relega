//! End-to-end security and protocol tests for Discord HTTP Interactions and Webhook Events
//! in `relega-axum`.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use ed25519_dalek::{Signer as _, SigningKey};
use http::{Request, StatusCode};
use http_body_util::BodyExt as _;
use pretty_assertions::assert_eq;
use relega_axum::{
    DiscordEndpointConfig, DiscordPublicKey, discord_interactions_router,
    discord_webhook_events_router,
};
use relega_discord_types::ApplicationWebhookEventKind;
use serde_json::{Value, json};
use tower::ServiceExt as _;

fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn sign_request(key: &SigningKey, path: &str, timestamp: &str, body: &[u8]) -> Request<Body> {
    let mut msg = Vec::with_capacity(timestamp.len() + body.len());
    msg.extend_from_slice(timestamp.as_bytes());
    msg.extend_from_slice(body);
    let sig = key.sign(&msg);
    Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .header("x-signature-ed25519", to_hex(&sig.to_bytes()))
        .header("x-signature-timestamp", timestamp)
        .body(Body::from(body.to_vec()))
        .expect("build request")
}

#[tokio::test]
async fn interactions_router_verifies_ed25519_handles_ping_and_rejects_bad_signatures() {
    let signing_key = SigningKey::from_bytes(&[7_u8; 32]);
    let pub_hex = to_hex(signing_key.verifying_key().as_bytes());
    let pub_key = DiscordPublicKey::from_hex(&pub_hex).expect("valid hex key");
    let config = DiscordEndpointConfig::new(pub_key).with_max_body_bytes(256);

    let router = discord_interactions_router("/interactions", config, |verified| async move {
        let name = verified.payload["data"]["name"]
            .as_str()
            .unwrap_or("unknown");
        json!({
            "type": 4,
            "data": { "content": format!("pong from {name}") }
        })
    });

    // 1. Signed PING auto-replies {"type":1}
    let ping_req = sign_request(
        &signing_key,
        "/interactions",
        "1700000000",
        br#"{"type":1}"#,
    );
    let ping_resp = router.clone().oneshot(ping_req).await.expect("ping");
    assert_eq!(ping_resp.status(), StatusCode::OK);
    let ping_body = ping_resp
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    assert_eq!(&ping_body[..], br#"{"type":1}"#);

    // 2. Signed slash command invokes user handler
    let cmd_body = br#"{"type":2,"id":"10","data":{"name":"status"}}"#;
    let cmd_req = sign_request(&signing_key, "/interactions", "1700000001", cmd_body);
    let cmd_resp = router.clone().oneshot(cmd_req).await.expect("cmd");
    assert_eq!(cmd_resp.status(), StatusCode::OK);
    let cmd_json: Value = serde_json::from_slice(
        &cmd_resp
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes(),
    )
    .expect("json");
    assert_eq!(cmd_json["data"]["content"], "pong from status");

    // 3. Tampered body returns 401 with ZERO-byte body
    let mut bad_req = sign_request(
        &signing_key,
        "/interactions",
        "1700000002",
        br#"{"type":1}"#,
    );
    *bad_req.body_mut() = Body::from(br#"{"type":2}"#.to_vec());
    let bad_resp = router.clone().oneshot(bad_req).await.expect("tampered");
    assert_eq!(bad_resp.status(), StatusCode::UNAUTHORIZED);
    assert!(
        bad_resp
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .is_empty()
    );

    // 4. Oversized payload rejected with 413 before signature/JSON work
    let big_body = vec![b'a'; 512];
    let big_req = sign_request(&signing_key, "/interactions", "1700000003", &big_body);
    let big_resp = router.oneshot(big_req).await.expect("oversized");
    assert_eq!(big_resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn webhook_events_router_verifies_ed25519_handles_ping_and_dispatches_events() {
    let signing_key = SigningKey::from_bytes(&[9_u8; 32]);
    let pub_key =
        DiscordPublicKey::from_bytes(signing_key.verifying_key().as_bytes()).expect("valid key");
    let config = DiscordEndpointConfig::new(pub_key);
    let seen = Arc::new(Mutex::new(Vec::<ApplicationWebhookEventKind>::new()));
    let seen_clone = Arc::clone(&seen);

    let router = discord_webhook_events_router("/webhook-events", config, move |payload| {
        let seen = Arc::clone(&seen_clone);
        async move {
            if let Some(ev) = payload.event {
                seen.lock().expect("lock").push(ev.kind());
            }
        }
    });

    // PING -> 204 without invoking handler
    let ping_body = br#"{"version":1,"application_id":"123","type":0}"#;
    let ping_resp = router
        .clone()
        .oneshot(sign_request(
            &signing_key,
            "/webhook-events",
            "1700000010",
            ping_body,
        ))
        .await
        .expect("ping");
    assert_eq!(ping_resp.status(), StatusCode::NO_CONTENT);
    assert!(seen.lock().expect("lock").is_empty());

    // EVENT -> 204 and handler receives typed ApplicationWebhookEventKind
    let ev_body = br#"{"version":1,"application_id":"123","type":1,"event":{"type":"ENTITLEMENT_CREATE","timestamp":"2026-01-01T00:00:00Z","data":{}}}"#;
    let ev_resp = router
        .oneshot(sign_request(
            &signing_key,
            "/webhook-events",
            "1700000011",
            ev_body,
        ))
        .await
        .expect("event");
    assert_eq!(ev_resp.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        *seen.lock().expect("lock"),
        vec![ApplicationWebhookEventKind::EntitlementCreate]
    );
}
