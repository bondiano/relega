//! End-to-end SQLite-backed integration test running ONE shared `SupportDeskActor` across
//! Telegram (`Update`), Discord (`InteractionEnvelope` + Components V2 + Modals V2), and
//! Web (Axum HTTP JSON endpoint).

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use pretty_assertions::assert_eq;
use relega_discord::InteractionEnvelope;
use relega_omni::{ChannelUserId, OmniChannel, OmniReply, OmniRuntime};
use relega_omnichannel_example::{
    SupportDeskActor, dispatch_discord_interaction, dispatch_telegram_update, web_router,
};
use relega_sqlite::SqliteStore;
use relega_telegram_types::model::Update;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt as _;

fn tg_text_update(id: i64, chat: i64, user: i64, text: &str) -> Update {
    serde_json::from_value(json!({
        "update_id": id,
        "message": {
            "message_id": id,
            "date": 1_700_000_000,
            "chat": { "id": chat, "type": "private" },
            "from": { "id": user, "is_bot": false, "first_name": "Alex" },
            "text": text
        }
    }))
    .expect("valid telegram update")
}

fn discord_env(id: &str, kind: u8, data: &Value) -> InteractionEnvelope {
    InteractionEnvelope::from_json(&json!({
        "id": id,
        "application_id": "777",
        "type": kind,
        "token": format!("tok_{id}"),
        "guild_id": "88",
        "channel_id": "99",
        "member": {
            "permissions": "0",
            "roles": [],
            "user": { "id": "2002", "username": "alex_dc", "bot": false }
        },
        "data": data
    }))
    .expect("valid discord interaction")
}

async fn web_post(app: &Router, path: &str, body: &Value) -> Value {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .expect("req"),
        )
        .await
        .expect("web resp");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .expect("bytes");
    serde_json::from_slice(&bytes).expect("json")
}

#[tokio::test]
async fn single_sqlite_actor_runs_across_telegram_discord_and_web_with_link_handoff() {
    let dir = TempDir::new().expect("tempdir");
    let store = SqliteStore::open(dir.path().join("omni.db")).expect("open sqlite");
    let runtime = Arc::new(OmniRuntime::new(SupportDeskActor, store));

    // 1. User opens a ticket from Telegram
    let tg_open =
        dispatch_telegram_update(&runtime, &tg_text_update(1, 500, 1001, "/open vpn-down"))
            .await
            .expect("tg open");
    assert_eq!(tg_open.state.subject.as_deref(), Some("vpn-down"));
    let OmniReply::Screen(screen) = &tg_open.replies[0] else {
        panic!("expected OmniScreen");
    };
    let (html, kb) = screen.render_telegram();
    assert!(html.contains("vpn-down"));
    assert_eq!(kb.inline_keyboard[0].len(), 2);

    // 2. User runs `/link` on Telegram to obtain a one-time cross-channel link code
    let tg_link = dispatch_telegram_update(&runtime, &tg_text_update(2, 500, 1001, "/link"))
        .await
        .expect("tg link");
    let OmniReply::Text { text, .. } = &tg_link.replies[0] else {
        panic!("expected link reply");
    };
    let code = text
        .to_plain_text()
        .split_whitespace()
        .find(|t| t.starts_with("RLG-"))
        .expect("RLG code")
        .to_owned();

    // 3. Complete `/link <code>` on Discord & click Components V2 `Escalate P1` button
    let dc_linked = dispatch_discord_interaction(
        &runtime,
        &discord_env(
            "9001",
            2,
            &json!({ "id": "1", "name": "link", "type": 1, "options": [{ "name": "code", "value": code }] }),
        ),
    )
    .await
    .expect("dc link");
    assert_eq!(dc_linked.state.subject.as_deref(), Some("vpn-down"));

    let dc_esc = dispatch_discord_interaction(
        &runtime,
        &discord_env(
            "9002",
            3,
            &json!({ "component_type": 2, "custom_id": "tkt:Open:esc@1" }),
        ),
    )
    .await
    .expect("dc escalate");
    assert_eq!(dc_esc.state.priority, "P1");
    let OmniReply::Screen(esc_screen) = &dc_esc.replies[0] else {
        panic!("expected escalated screen");
    };
    assert_eq!(esc_screen.render_discord_v2().len(), 1);

    // 4. Link Web user via Axum HTTP endpoint & submit resolution form live on Web
    let web_tok = runtime
        .linker()
        .begin_link(&ChannelUserId::Discord(2002), Duration::from_secs(60))
        .await
        .expect("web link tok");
    let app = web_router(Arc::clone(&runtime));
    let _ = web_post(
        &app,
        "/web/desk/alex_web",
        &json!({ "type": "text", "text": format!("/link {}", web_tok.code) }),
    )
    .await;
    let body_json = web_post(
        &app,
        "/web/desk/alex_web",
        &json!({
            "type": "form",
            "form_id": "resolve_form",
            "values": { "note": "Restarted WireGuard gateway" }
        }),
    )
    .await;
    assert_eq!(body_json["ok"], true);
    assert_eq!(body_json["state"]["priority"], "P1");
    assert_eq!(body_json["state"]["resolved"], true);

    // 5. Telegram immediately observes P1 escalation from Discord + resolution from Web
    let tg_status = dispatch_telegram_update(&runtime, &tg_text_update(3, 500, 1001, "/status"))
        .await
        .expect("tg status");
    assert!(tg_status.state.resolved);
    assert_eq!(
        tg_status.state.channels_seen,
        vec![
            OmniChannel::Telegram,
            OmniChannel::Discord,
            OmniChannel::Web
        ]
    );
}
