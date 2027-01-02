//! End-to-end SQLite-backed integration tests proving ONE bilingual `SupportDesk` bot
//! (`#[derive(OmniCommands)]` + `#[derive(OmniForm)]` + `omni_dialog!` + `OmniBot` + `relega-i18n`)
//! runs identically across Telegram, Discord, and Web with:
//! - Telegram step-by-step form runner (`Select` buttons, validation retry, optional `Skip`, `Cancel`)
//! - Discord Components V2, Modals V2 (`TextInput` + `StringSelect`), `UPDATE_MESSAGE`, and localized `sync_commands`
//! - Web HTML UI, `/api/meta`, HTTP JSON, and live WebSocket pub/sub updates
//! - Cross-channel `/link <code>` handoff, `/lang` RU/EN switching, `Back` stack, and stale `@<rev>` fencing

use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use pretty_assertions::assert_eq;
use relega_discord::InteractionEnvelope;
use relega_discord::cache::{CacheConfig, InMemoryCache};
use relega_discord::types::{ApplicationId, GuildId};
use relega_discord_client::{
    Client as DiscordClient, PreparedRequest as DiscordPrepared, RawResponse as DiscordRaw,
    RequestBody as DiscordBody, Transport as DiscordTransport,
};
use relega_omni::runners::discord::{handle_discord_interaction, sync_discord_commands};
use relega_omni::runners::telegram::{deliver_telegram_turn, sync_telegram_commands};
use relega_omni::{ChannelPeer, ChannelUserId, OmniChannel, OmniReply};
use relega_omnichannel_example::{
    TicketPriority, build_support_desk_runtime, dispatch_discord_interaction,
    dispatch_telegram_update, web_router_with_channels,
};
use relega_sqlite::SqliteStore;
use relega_telegram_client::{Client as TelegramClient, Transport as TelegramTransport};
use relega_telegram_types::model::Update;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt as _;

fn tg_text_update(id: i64, chat: i64, user: i64, text: &str, lang: Option<&str>) -> Update {
    serde_json::from_value(json!({
        "update_id": id,
        "message": {
            "message_id": id,
            "date": 1_700_000_000,
            "chat": { "id": chat, "type": "private" },
            "from": {
                "id": user,
                "is_bot": false,
                "first_name": "Alex",
                "language_code": lang
            },
            "text": text
        }
    }))
    .expect("valid telegram text update")
}

fn tg_callback_update(
    id: i64,
    chat: i64,
    msg_id: i64,
    user: i64,
    data: &str,
    lang: Option<&str>,
) -> Update {
    serde_json::from_value(json!({
        "update_id": id,
        "callback_query": {
            "id": format!("cb_{id}"),
            "chat_instance": "inst_1",
            "from": {
                "id": user,
                "is_bot": false,
                "first_name": "Alex",
                "language_code": lang
            },
            "message": {
                "message_id": msg_id,
                "date": 1_700_000_000,
                "chat": { "id": chat, "type": "private" },
                "text": "screen"
            },
            "data": data
        }
    }))
    .expect("valid telegram callback update")
}

fn discord_env(id: &str, kind: u8, locale: &str, data: &Value) -> InteractionEnvelope {
    InteractionEnvelope::from_json(&json!({
        "id": id,
        "application_id": "777",
        "type": kind,
        "token": format!("tok_{id}"),
        "guild_id": "88",
        "channel_id": "99",
        "locale": locale,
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

async fn web_get_text(app: &Router, path: &str) -> (StatusCode, String) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(path)
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .expect("bytes");
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "sequential end-to-end 3-channel SupportDesk journey over SQLite"
)]
async fn single_sqlite_bot_runs_across_telegram_discord_and_web_with_forms_i18n_and_link() {
    let dir = TempDir::new().expect("tempdir");
    let store = SqliteStore::open(dir.path().join("omni.db")).expect("open sqlite");
    let runtime = Arc::new(build_support_desk_runtime(store));

    // 1. User runs `/new` on Telegram -> automatic 3-step linear form (subject -> priority Select -> optional details)
    let f1 = dispatch_telegram_update(&runtime, &tg_text_update(1, 500, 1001, "/new", Some("en")))
        .await
        .expect("tg /new");
    assert!(f1.state.pending_form.is_some());

    // 1a. Too-short subject fails validation and stays on step 0
    let bad = dispatch_telegram_update(&runtime, &tg_text_update(2, 500, 1001, "hi", Some("en")))
        .await
        .expect("tg short subject");
    assert_eq!(
        bad.state.pending_form.as_ref().map(|p| p.field_index),
        Some(0)
    );

    // 1b. Valid multi-word subject -> advances to Priority Select step
    let f2 = dispatch_telegram_update(
        &runtime,
        &tg_text_update(3, 500, 1001, "VPN gateway down in eu-west", Some("en")),
    )
    .await
    .expect("tg subject");
    assert_eq!(
        f2.state.pending_form.as_ref().map(|p| p.field_index),
        Some(1)
    );

    // 1c. Choose Priority "high" (index 2) via inline button -> advances to optional Details step
    let f3 = dispatch_telegram_update(
        &runtime,
        &tg_callback_update(4, 500, 40, 1001, "__of:s:1:2", Some("en")),
    )
    .await
    .expect("tg priority select");
    assert_eq!(
        f3.state.pending_form.as_ref().map(|p| p.field_index),
        Some(2)
    );

    // 1d. Skip optional details -> creates ticket #1 and opens Detail window!
    let created = dispatch_telegram_update(
        &runtime,
        &tg_callback_update(5, 500, 40, 1001, "__of:k:2", Some("en")),
    )
    .await
    .expect("tg skip details");
    assert!(created.state.pending_form.is_none());
    assert_eq!(created.state.state.tickets.len(), 1);
    assert_eq!(
        created.state.state.tickets[0].subject,
        "VPN gateway down in eu-west"
    );
    assert_eq!(
        created.state.state.tickets[0].priority,
        TicketPriority::High
    );
    assert_eq!(
        created.state.dialog.as_ref().map(|d| d.step_wire.as_str()),
        Some("detail")
    );

    // 2. Also test multi-word `/open` shortcut on Telegram -> creates ticket #2
    let quick = dispatch_telegram_update(
        &runtime,
        &tg_text_update(6, 500, 1001, "/open Redis replica lag spike", Some("en")),
    )
    .await
    .expect("tg /open");
    assert_eq!(quick.state.state.tickets.len(), 2);
    assert_eq!(
        quick.state.state.tickets[1].subject,
        "Redis replica lag spike"
    );

    // 3. Switch language to Russian via `/lang ru` -> refreshes live dialog in Russian!
    let ru = dispatch_telegram_update(
        &runtime,
        &tg_text_update(7, 500, 1001, "/lang ru", Some("en")),
    )
    .await
    .expect("tg /lang ru");
    assert_eq!(ru.state.locale.as_deref(), Some("ru"));
    let ru_screen = ru
        .replies
        .iter()
        .find_map(|r| match r {
            OmniReply::Screen(s) => Some(s),
            _ => None,
        })
        .expect("refreshed ru screen");
    assert!(ru_screen.title.contains("Тикет #2"));

    // 4. Generate `/link` code on Telegram (now localized in Russian!)
    let tg_link =
        dispatch_telegram_update(&runtime, &tg_text_update(8, 500, 1001, "/link", Some("en")))
            .await
            .expect("tg /link");
    let OmniReply::Text { text, .. } = &tg_link.replies[0] else {
        panic!("expected link text reply");
    };
    assert!(text.to_plain_text().contains("Выполните /link"));
    let code = text
        .to_plain_text()
        .split_whitespace()
        .find(|t| t.starts_with("RLG-"))
        .expect("RLG code")
        .to_owned();

    // 5. Complete `/link <code>` on Discord -> Discord inherits Russian locale + ticket #2!
    let dc_linked = dispatch_discord_interaction(
        &runtime,
        &discord_env(
            "9001",
            2,
            "en-US",
            &json!({ "id": "1", "name": "link", "type": 1, "options": [{ "name": "code", "value": code }] }),
        ),
    )
    .await
    .expect("dc link");
    assert_eq!(dc_linked.state.state.tickets.len(), 2);
    let rev = dc_linked.state.dialog.as_ref().expect("dlg").revision;

    // 5a. Click Escalate P1 on Discord -> accent color turns red (0xED4245)!
    let dc_esc = dispatch_discord_interaction(
        &runtime,
        &discord_env(
            "9002",
            3,
            "en-US",
            &json!({ "component_type": 2, "custom_id": format!("desk:detail:esc@{rev}") }),
        ),
    )
    .await
    .expect("dc escalate");
    assert_eq!(dc_esc.state.state.tickets[1].priority, TicketPriority::P1);
    let esc_screen = dc_esc
        .replies
        .iter()
        .find_map(|r| match r {
            OmniReply::Screen(s) => Some(s),
            _ => None,
        })
        .expect("escalated screen");
    assert_eq!(esc_screen.options.discord.accent_color, Some(0xED_4245));
    assert_eq!(esc_screen.render_discord_v2().len(), 1);

    // 5b. Submit CommentForm via Discord Modals V2 Label (`type: 18`)
    let dc_cmt = dispatch_discord_interaction(
        &runtime,
        &discord_env(
            "9003",
            5,
            "en-US",
            &json!({
                "custom_id": "comment_form",
                "components": [{
                    "type": 18,
                    "label": "Comment",
                    "component": {
                        "type": 4,
                        "custom_id": "body",
                        "value": "Checked replica offsets, failover healthy"
                    }
                }]
            }),
        ),
    )
    .await
    .expect("dc modal comment");
    assert_eq!(dc_cmt.state.state.tickets[1].comments.len(), 1);
    assert_eq!(
        dc_cmt.state.state.tickets[1].comments[0].channel,
        OmniChannel::DISCORD
    );

    // 6. Link Web via Axum router, inspect HTML/meta/healthz, and resolve ticket #2 on Web!
    let web_tok = runtime
        .linker()
        .begin_link(&ChannelUserId::discord(2002), Duration::from_secs(60))
        .await
        .expect("web link tok");
    let app = web_router_with_channels(
        Arc::clone(&runtime),
        vec![
            String::from("web"),
            String::from("telegram"),
            String::from("discord"),
        ],
    );

    let (status, html) = web_get_text(&app, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("Relega · SupportDesk"));

    let (meta_status, meta_body) = web_get_text(&app, "/api/meta").await;
    assert_eq!(meta_status, StatusCode::OK);
    assert!(meta_body.contains("\"telegram\""));
    assert!(meta_body.contains("\"link\""));

    let _ = web_post(
        &app,
        "/web/desk/alex_web",
        &json!({ "type": "text", "text": format!("/link {}", web_tok.code) }),
    )
    .await;

    let resolved_json = web_post(
        &app,
        "/web/desk/alex_web",
        &json!({
            "type": "form",
            "form_id": "resolve_form",
            "values": { "note": "Promoted standby and cleared backlog" }
        }),
    )
    .await;
    assert_eq!(resolved_json["ok"], true);
    assert_eq!(resolved_json["linked"], true);
    assert_eq!(
        resolved_json["state"]["state"]["tickets"][1]["resolved"],
        true
    );

    // 7. Telegram sees P1 escalation, Discord comment, and Web resolution immediately!
    let tg_status = dispatch_telegram_update(
        &runtime,
        &tg_text_update(9, 500, 1001, "/status", Some("en")),
    )
    .await
    .expect("tg /status");
    assert_eq!(
        tg_status.state.state.tickets[1].priority,
        TicketPriority::P1
    );
    assert!(tg_status.state.state.tickets[1].resolved);
    assert_eq!(
        tg_status.state.state.channels_seen,
        vec![
            OmniChannel::TELEGRAM,
            OmniChannel::DISCORD,
            OmniChannel::WEB
        ]
    );
}

// ---------------------------------------------------------------------------
// Offline mock-transport tests for live Telegram & Discord runners
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct MockTelegramTransport {
    calls: Arc<Mutex<Vec<(String, Value)>>>,
}

impl TelegramTransport for MockTelegramTransport {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let payload = serde_json::from_slice(&body).unwrap_or(Value::Null);
        self.calls
            .lock()
            .expect("lock")
            .push((method.to_owned(), payload));
        let ok = match method {
            "setMyCommands" | "answerCallbackQuery" => json!({"ok": true, "result": true}),
            _ => json!({
                "ok": true,
                "result": {
                    "message_id": 100,
                    "date": 1_700_000_000,
                    "chat": { "id": 500, "type": "private" },
                    "text": "ok"
                }
            }),
        };
        let bytes = serde_json::to_vec(&ok).expect("encode");
        async move { Ok(bytes) }
    }
}

#[derive(Clone, Default)]
struct MockDiscordTransport {
    calls: Arc<Mutex<Vec<(String, Value)>>>,
}

impl DiscordTransport for MockDiscordTransport {
    type Error = io::Error;

    fn send(
        &self,
        req: DiscordPrepared,
    ) -> impl Future<Output = Result<DiscordRaw, Self::Error>> + Send {
        let body = match &req.body {
            DiscordBody::Json(bytes) => serde_json::from_slice(bytes).unwrap_or(Value::Null),
            _ => Value::Null,
        };
        self.calls
            .lock()
            .expect("lock")
            .push((req.path.clone(), body));
        let resp = if req.path.contains("/callback") {
            DiscordRaw {
                status: 204,
                body: Vec::new(),
            }
        } else if req.path.contains("/commands") {
            DiscordRaw {
                status: 200,
                body: b"[]".to_vec(),
            }
        } else {
            let msg = serde_json::to_vec(&json!({
                "id": "9001",
                "channel_id": "99",
                "author": {
                    "id": "777",
                    "username": "relega-bot",
                    "discriminator": "0",
                    "flags": 0,
                    "public_flags": 0
                },
                "content": "",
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
            .expect("serialize stub");
            DiscordRaw {
                status: 200,
                body: msg,
            }
        };
        async move { Ok(resp) }
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies Telegram and Discord live runner wire calls end-to-end"
)]
async fn live_telegram_and_discord_runners_sync_localized_commands_and_deliver_wire_payloads() {
    let dir = TempDir::new().expect("tempdir");
    let store = SqliteStore::open(dir.path().join("runner.db")).expect("open sqlite");
    let runtime = Arc::new(build_support_desk_runtime(store));
    let specs = runtime.actor().command_specs();

    // 1. Telegram runner: syncs default + en + ru commands, and edits screen in place on button click
    let tg_mock = MockTelegramTransport::default();
    let tg_client = TelegramClient::new(tg_mock.clone());
    sync_telegram_commands(&tg_client, &specs, runtime.i18n())
        .await
        .expect("sync tg commands");
    {
        let calls = tg_mock.calls.lock().expect("lock");
        assert_eq!(calls.len(), 3); // default + en + ru
        assert!(
            calls
                .iter()
                .any(|(m, v)| m == "setMyCommands" && v["language_code"] == "ru")
        );
    }

    let open_upd = tg_text_update(1, 500, 1001, "/open Test outage", Some("en"));
    let open_turn = dispatch_telegram_update(&runtime, &open_upd)
        .await
        .expect("open turn");
    deliver_telegram_turn(&tg_client, &open_upd, &open_turn)
        .await
        .expect("deliver open");

    let rev = open_turn.state.dialog.as_ref().expect("dlg").revision;
    let esc_upd = tg_callback_update(
        2,
        500,
        100,
        1001,
        &format!("desk:detail:esc@{rev}"),
        Some("en"),
    );
    let esc_turn = dispatch_telegram_update(&runtime, &esc_upd)
        .await
        .expect("esc turn");
    deliver_telegram_turn(&tg_client, &esc_upd, &esc_turn)
        .await
        .expect("deliver esc");
    {
        let calls = tg_mock.calls.lock().expect("lock");
        assert!(calls.iter().any(|(m, _)| m == "answerCallbackQuery"));
        assert!(
            calls
                .iter()
                .any(|(m, v)| m == "editMessageText" && v["message_id"] == 100)
        );
    }

    // 2. Discord runner: syncs localized guild commands, opens Modals V2 (with StringSelect),
    //    and uses UPDATE_MESSAGE (type 7) for Components V2 button edits!
    let dc_mock = MockDiscordTransport::default();
    let dc_client = Arc::new(DiscordClient::new(dc_mock.clone()));
    let cache = Arc::new(InMemoryCache::new(CacheConfig::default()));

    let synced = sync_discord_commands(
        &dc_client,
        ApplicationId::new(777),
        Some(GuildId::new(88)),
        &specs,
        runtime.i18n(),
    )
    .await
    .expect("sync dc commands");
    assert_eq!(synced, 0); // mock returned []
    {
        let calls = dc_mock.calls.lock().expect("lock");
        let (path, body) = &calls[0];
        assert!(path.contains("/guilds/88/commands"));
        let arr = body.as_array().expect("command array");
        assert!(
            arr.iter().any(|c| {
                c["name"] == "open" && c["description_localizations"]["ru"].is_string()
            })
        );
    }

    // 2a. `/new` on Discord opens Modals V2 (type: 9) containing a StringSelect (type: 3)!
    handle_discord_interaction(
        &runtime,
        Arc::clone(&dc_client),
        Arc::clone(&cache),
        discord_env(
            "1001",
            2,
            "ru",
            &json!({ "id": "1", "name": "new", "type": 1 }),
        ),
    )
    .await
    .expect("discord /new modal");
    {
        let calls = dc_mock.calls.lock().expect("lock");
        let (_, modal_body) = calls.last().expect("modal call");
        assert_eq!(modal_body["type"], 9);
        assert_eq!(modal_body["data"]["custom_id"], "create_ticket");
        // Field 1 (`priority`) is a Modals V2 Label wrapping StringSelect (`type: 3`)
        assert_eq!(modal_body["data"]["components"][1]["component"]["type"], 3);
    }

    // 2b. Submit CreateTicketForm with Modals V2 StringSelect `"values": ["high"]`!
    handle_discord_interaction(
        &runtime,
        Arc::clone(&dc_client),
        Arc::clone(&cache),
        discord_env(
            "1002",
            5,
            "en-US",
            &json!({
                "custom_id": "create_ticket",
                "components": [
                    { "type": 18, "label": "Subject", "component": { "type": 4, "custom_id": "subject", "value": "DNS flapping" } },
                    { "type": 18, "label": "Priority", "component": { "type": 3, "custom_id": "priority", "values": ["high"] } },
                    { "type": 18, "label": "Details", "component": { "type": 4, "custom_id": "details", "value": "" } }
                ]
            }),
        ),
    )
    .await
    .expect("discord modal submit");

    // 2c. Click Escalate button on Discord -> sends UPDATE_MESSAGE (type: 7) with Components V2!
    let dc_peer = ChannelPeer::discord(Some(88), 99, 2002);
    let dc_key = runtime.resolve_key(&dc_peer).await.expect("key");
    let dc_state = runtime.load_state(&dc_key).await.expect("load");
    assert_eq!(dc_state.state.tickets[0].subject, "DNS flapping");
    assert_eq!(dc_state.state.tickets[0].priority, TicketPriority::High);
    let dc_rev = dc_state.dialog.as_ref().expect("dlg").revision;

    let before = dc_mock.calls.lock().expect("lock").len();
    handle_discord_interaction(
        &runtime,
        Arc::clone(&dc_client),
        Arc::clone(&cache),
        discord_env(
            "1003",
            3,
            "en-US",
            &json!({ "component_type": 2, "custom_id": format!("desk:detail:esc@{dc_rev}") }),
        ),
    )
    .await
    .expect("discord escalate update");
    {
        let calls = dc_mock.calls.lock().expect("lock");
        let (_, update_body) = &calls[before];
        assert_eq!(update_body["type"], 7); // UPDATE_MESSAGE edit-in-place!
    }
}

#[tokio::test]
async fn telegram_omni_webhook_enforces_constant_time_secret_and_dispatches() {
    use relega_omni::runners::telegram::{
        TELEGRAM_WEBHOOK_SECRET_HEADER, TelegramWebhookConfig, omni_telegram_webhook_router,
    };

    let dir = TempDir::new().expect("tempdir");
    let store = SqliteStore::open(dir.path().join("wh.db")).expect("open sqlite");
    let runtime = Arc::new(build_support_desk_runtime(store));
    let tg_mock = MockTelegramTransport::default();
    let tg_client = Arc::new(TelegramClient::new(tg_mock.clone()));

    let app = omni_telegram_webhook_router(
        Arc::clone(&runtime),
        tg_client,
        TelegramWebhookConfig::new("super-secret-token"),
    );

    // 1. Missing/wrong secret token MUST fail with 401 and zero-byte body.
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/telegram/webhook")
                .header(TELEGRAM_WEBHOOK_SECRET_HEADER, "wrong-secret")
                .body(Body::from("{}"))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    let body = to_bytes(unauth.into_body(), 1024).await.expect("bytes");
    assert!(body.is_empty());

    // 2. Valid secret dispatches update and delivers replies.
    let upd = tg_text_update(10, 500, 1001, "/open Webhook outage", Some("en"));
    let ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/telegram/webhook")
                .header(TELEGRAM_WEBHOOK_SECRET_HEADER, "super-secret-token")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&upd).expect("json")))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(ok.status(), StatusCode::OK);
    let calls = tg_mock.calls.lock().expect("lock");
    assert!(calls.iter().any(|(m, _)| m == "sendMessage"));
}

#[derive(Clone, Default)]
struct MockSlackTransport {
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    seq: Arc<AtomicU64>,
}

impl relega_slack::SlackTransport for MockSlackTransport {
    fn post_json<'a>(
        &'a self,
        method: &'a str,
        body: &'a Value,
    ) -> relega_slack::SlackFuture<'a, Result<Value, relega_slack::SlackError>> {
        let m = method.to_owned();
        let b = body.clone();
        self.calls.lock().expect("lock").push((m.clone(), b));
        let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        Box::pin(async move {
            let resp = match m.as_str() {
                "chat.postMessage" | "chat.update" => json!({
                    "ok": true,
                    "channel": "C-OPS",
                    "ts": format!("1700000000.{id:06}")
                }),
                _ => json!({ "ok": true }),
            };
            Ok(resp)
        })
    }

    fn open_socket_mode<'a>(
        &'a self,
        _app_token: &'a relega_slack::SlackAppToken,
    ) -> relega_slack::SlackFuture<'a, Result<Value, relega_slack::SlackError>> {
        Box::pin(async { Ok(json!({ "ok": true, "url": "wss://mock.slack.test" })) })
    }

    fn download_file<'a>(
        &'a self,
        _url: &'a str,
        _max_bytes: usize,
    ) -> relega_slack::SlackFuture<'a, Result<Vec<u8>, relega_slack::SlackError>> {
        Box::pin(async { Ok(b"mock-bytes".to_vec()) })
    }
}

#[derive(Clone, Default)]
struct MockWebPushSink {
    delivered: Arc<Mutex<Vec<(String, String)>>>,
    seq: Arc<AtomicU64>,
}

impl relega_omni::OmniPushSink for MockWebPushSink {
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
    ) -> relega_omni::OmniFuture<'a, relega_omni::PushDeliveryStatus> {
        Box::pin(async move {
            let text = match replies.first() {
                Some(OmniReply::Text { text, .. }) => text.to_plain_text(),
                _ => String::new(),
            };
            self.delivered
                .lock()
                .expect("lock")
                .push((peer.conversation_id.clone(), text));
            let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
            relega_omni::PushDeliveryStatus::Delivered {
                remote_message_id: Some(format!("web-msg-{id}")),
                remote_thread_id: peer.thread_id.clone(),
            }
        })
    }
}

fn percentile_us(samples: &mut [u128], pct: usize) -> u128 {
    samples.sort_unstable();
    let idx = ((samples.len().saturating_sub(1)) * pct) / 100;
    samples[idx]
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "full M12 4-platform acceptance covering SQLite restart, two operators, revocation, Unknown reconciliation, p95/p99 copy latency, and all 4 mock adapter receipts"
)]
async fn m12_four_platform_support_case_sqlite_restart_revocation_unknown_latency_and_mock_receipts()
 {
    use relega_inspect::SupportDeliveryInspectBackend as _;
    use relega_inspect::wire::{CaseDeliveryActionWire, CaseDeliveryRetryRequestWire};
    use relega_omni::prelude::*;
    use relega_omni::runners::discord::DiscordPushSink;
    use relega_omni::runners::telegram::TelegramPushSink;
    use relega_slack::{SlackChannelAdapter, SlackClient};
    use relega_sqlite::SqliteDurableHost;
    use relega_storage::{DurableHost as _, DynDurableHost};

    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("m12_four_platform.sqlite3");
    let org = OrganizationId::try_new("org:acme").expect("org");
    let case_id = "case-101";
    let case_key = OmniKey::shared_case(org.as_str(), case_id);

    let tg_mock = MockTelegramTransport::default();
    let dc_mock = MockDiscordTransport::default();
    let sl_mock = Arc::new(MockSlackTransport::default());
    let web_mock = Arc::new(MockWebPushSink::default());

    let wire_desk = |durable: DynDurableHost, owner: &str, epoch: u64| {
        let desk = SupportDesk::new(durable, owner, epoch);
        desk.register_channel_sink(
            ChannelId::TELEGRAM,
            Arc::new(TelegramPushSink::new(
                Arc::new(TelegramClient::new(tg_mock.clone())),
                TelegramDeliveryContext::<relega_storage::MemoryStore>::new(
                    TelegramRunnerConfig::new("mock-tg-token", Vec::new()).drafts,
                ),
            )),
        );
        desk.register_channel_sink(
            ChannelId::DISCORD,
            Arc::new(DiscordPushSink::new(Arc::new(DiscordClient::new(
                dc_mock.clone(),
            )))),
        );
        desk.register_channel_sink(
            ChannelId::SLACK,
            Arc::new(SlackChannelAdapter::new(Arc::new(SlackClient::new(
                Arc::clone(&sl_mock),
            )))),
        );
        desk.register_channel_sink(ChannelId::WEB, web_mock.clone());
        desk
    };

    // Phase 1: open case on real SQLite, register 2 competing operators + engineer,
    // attach all 4 platform bindings (Telegram, Web, Slack, Discord), execute M01 flow.
    let unknown_effect_id = {
        let durable =
            DynDurableHost::new(SqliteDurableHost::open(&db_path).expect("open sqlite p1"));
        let desk = wire_desk(durable.clone(), "node-p1", 1);

        desk.open_case(
            &org,
            case_id,
            "acct:nora",
            "Invoice export stalled",
            "open-101",
        )
        .await
        .expect("open 101");

        let ivan =
            SupportPrincipal::new("acct:ivan", ParticipantRole::Operator, Vec::<String>::new());
        let olga =
            SupportPrincipal::new("acct:olga", ParticipantRole::Operator, Vec::<String>::new());
        let sara =
            SupportPrincipal::new("acct:sara", ParticipantRole::Engineer, Vec::<String>::new());
        for (cid, p) in [("p-ivan", &ivan), ("p-olga", &olga), ("p-sara", &sara)] {
            desk.register_principal(&org, case_id, p, cid)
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
                    owner_account_id: Some(String::from("acct:ivan")),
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
                    thread: ThreadKey::threaded("990001", "770101"),
                    visibility: BindingVisibility::InternalStaff,
                    owner_account_id: Some(String::from("acct:sara")),
                    active: true,
                },
            ),
        ] {
            desk.attach_binding(&org, case_id, binding, cid)
                .await
                .expect("attach binding");
        }

        // Two operators compete to assign: Ivan wins, Olga is deterministically rejected!
        let a1 = desk
            .execute(
                &case_key,
                &ivan,
                SupportAction::AssignCase,
                "assign-ivan",
                SupportCommand::Assign {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:ivan"),
                    assignee_account_id: String::from("acct:ivan"),
                    expected_version: None,
                },
            )
            .await
            .expect("ivan assign");
        let a2 = desk
            .execute(
                &case_key,
                &olga,
                SupportAction::AssignCase,
                "assign-olga",
                SupportCommand::Assign {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:olga"),
                    assignee_account_id: String::from("acct:olga"),
                    expected_version: None,
                },
            )
            .await
            .expect("olga rejected");
        assert!(matches!(a1, SupportSubmitOutcome::Committed { .. }));
        assert!(matches!(
            a2,
            SupportSubmitOutcome::Rejected {
                rejection: SupportRejection::AlreadyAssigned { .. },
                ..
            }
        ));

        // Internal staff note -> delivered ONLY to Slack + Discord (0 copies to Telegram/Web).
        desk.execute(
            &case_key,
            &ivan,
            SupportAction::PostInternalNote,
            "m01-note-1",
            SupportCommand::PostInternalNote {
                org_id: org.clone(),
                actor_account_id: String::from("acct:ivan"),
                message_id: String::from("msg-internal-1"),
                text: String::from("INTERNAL_ONLY_SHARD_3_DIAG"),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("internal note");
        let _ = desk
            .drain_case_bindings(&case_key)
            .await
            .expect("drain note");

        // Public reply -> delivered across ALL FOUR adapters (Telegram, Web, Slack, Discord)!
        desk.execute(
            &case_key,
            &ivan,
            SupportAction::PostPublicReply,
            "m01-pub-1",
            SupportCommand::PostPublicReply {
                org_id: org.clone(),
                actor_account_id: String::from("acct:ivan"),
                message_id: String::from("msg-pub-1"),
                text: String::from("Your CSV export has resumed."),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("public reply");
        let _ = desk
            .drain_case_bindings(&case_key)
            .await
            .expect("drain pub");

        // Simulate crash between send & ID persistence on Telegram -> leaves Claimed -> Unknown on restart!
        desk.execute(
            &case_key,
            &ivan,
            SupportAction::PostPublicReply,
            "m01-pub-ambig",
            SupportCommand::PostPublicReply {
                org_id: org.clone(),
                actor_account_id: String::from("acct:ivan"),
                message_id: String::from("msg-ambig"),
                text: String::from("Export finished — please verify"),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("ambig msg");
        let crash_step = desk
            .worker()
            .deliver_next_for_binding_with_hook(&case_key, "bind:tg-nora", |_, _| false)
            .await
            .expect("simulate crash after tg send");
        match crash_step {
            DeliveryStepOutcome::SimulatedCrashAfterSend { effect_id, .. } => effect_id,
            other => panic!("expected SimulatedCrashAfterSend, got {other:?}"),
        }
    };

    // Phase 2: Full SQLite reopen (process restart!).
    let reopened_durable =
        DynDurableHost::new(SqliteDurableHost::open(&db_path).expect("reopen sqlite p2"));
    let desk_p2 = wire_desk(reopened_durable.clone(), "node-p2", 2);

    // 1. After restart, claiming bind:tg-nora transitions unresolved Claimed -> Unknown;
    //    sibling channels (Web, Slack, Discord) still drain cleanly!
    let tg_blocked = desk_p2
        .worker()
        .deliver_next_for_binding(&case_key, "bind:tg-nora")
        .await
        .expect("tg blocked by unknown");
    assert!(matches!(
        tg_blocked,
        DeliveryStepOutcome::BlockedByUnknown { ref effect_id, .. } if *effect_id == unknown_effect_id
    ));
    for sibling in ["bind:web-nora", "bind:slack-triage", "bind:dc-esc"] {
        let _ = desk_p2
            .worker()
            .drain_binding(&case_key, sibling)
            .await
            .expect("sibling drains");
    }

    // 2. Observer adapter discovers Unknown by `case_id` after restart and reconciles it explicitly.
    let inspect = desk_p2.inspect_adapter();
    let snap = inspect
        .case_snapshot("org:acme", case_id, "operator")
        .await
        .expect("inspect snapshot");
    assert!(
        snap.rows
            .iter()
            .any(|r| r.binding_id == "bind:tg-nora" && r.queue_status == "unknown")
    );
    let rec_ok = inspect
        .retry_or_reconcile(CaseDeliveryRetryRequestWire {
            org_id: String::from("org:acme"),
            case_id: String::from(case_id),
            binding_id: String::from("bind:tg-nora"),
            effect_seq: unknown_effect_id.seq,
            effect_index: unknown_effect_id.index,
            action: CaseDeliveryActionWire::ReconcileConfirmDelivered,
            viewer_role: String::from("operator"),
            remote_message_id: Some(String::from("tg-reconciled-999")),
        })
        .await
        .expect("reconcile unknown");
    assert!(rec_ok.ok);

    // 3. Connect two Web tabs for Sara, then revoke Sara -> both tabs close AND queued internal note
    //    for Sara's Discord binding is suppressed!
    let stream_pos = reopened_durable
        .stream_revision(&WebSupportSessionHub::stream_id_for(&case_key))
        .await
        .expect("stream rev");
    let _ = desk_p2
        .web_hub()
        .connect_and_catch_up(
            desk_p2.case_host(),
            &case_key,
            "acct:sara",
            "sara-t1",
            stream_pos,
        )
        .await
        .expect("sara tab 1");
    let _ = desk_p2
        .web_hub()
        .connect_and_catch_up(
            desk_p2.case_host(),
            &case_key,
            "acct:sara",
            "sara-t2",
            stream_pos,
        )
        .await
        .expect("sara tab 2");

    let ivan = SupportPrincipal::new("acct:ivan", ParticipantRole::Operator, Vec::<String>::new());
    desk_p2
        .execute(
            &case_key,
            &ivan,
            SupportAction::PostInternalNote,
            "m01-note-2",
            SupportCommand::PostInternalNote {
                org_id: org.clone(),
                actor_account_id: String::from("acct:ivan"),
                message_id: String::from("msg-internal-2"),
                text: String::from("POST_REVOKE_CONFIDENTIAL_NOTE"),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("queue note 2");
    let rev_out = desk_p2
        .execute(
            &case_key,
            &ivan,
            SupportAction::RevokeParticipant,
            "revoke-sara",
            SupportCommand::RevokeParticipant {
                org_id: org.clone(),
                actor_account_id: String::from("acct:ivan"),
                target_account_id: String::from("acct:sara"),
            },
        )
        .await
        .expect("revoke sara");
    let rev_ev = match rev_out {
        SupportSubmitOutcome::Committed { event, .. } => *event,
        other @ SupportSubmitOutcome::Rejected { .. } => {
            panic!("expected committed revoke, got {other:?}")
        }
    };
    let case_revoked = desk_p2
        .case_host()
        .load_case(&case_key)
        .await
        .expect("load");
    desk_p2
        .web_hub()
        .publish_live(&case_revoked, &case_key, stream_pos + 10, &rev_ev);
    assert!(
        !desk_p2
            .web_hub()
            .tab(&case_key, "sara-t1")
            .expect("t1")
            .open
    );
    assert!(
        !desk_p2
            .web_hub()
            .tab(&case_key, "sara-t2")
            .expect("t2")
            .open
    );

    let dc_after_revoke = desk_p2
        .worker()
        .deliver_next_for_binding(&case_key, "bind:dc-esc")
        .await
        .expect("dc suppressed");
    assert!(matches!(
        dc_after_revoke,
        DeliveryStepOutcome::SuppressedAccessRevoked { ref job, .. } if job.message_id == "msg-internal-2"
    ));
    let _ = desk_p2
        .worker()
        .drain_binding(&case_key, "bind:slack-triage")
        .await
        .expect("slack gets note 2");

    // 4. Measure first-copy and last-copy delivery latencies (p95 / p99) across 20 multi-channel bursts!
    let mut first_copy_us = Vec::with_capacity(20);
    let mut last_copy_us = Vec::with_capacity(20);
    for idx in 0..20_u32 {
        let t0 = Instant::now();
        desk_p2
            .execute(
                &case_key,
                &ivan,
                SupportAction::PostPublicReply,
                &format!("burst-{idx}"),
                SupportCommand::PostPublicReply {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:ivan"),
                    message_id: format!("burst-msg-{idx}"),
                    text: format!("Status heartbeat #{idx}"),
                    in_reply_to: None,
                    reply_to_remote: None,
                    origin_binding_id: None,
                    origin_remote: None,
                    remote_event_id: None,
                },
            )
            .await
            .expect("burst submit");
        let mut first_lat: Option<u128> = None;
        for b in ["bind:tg-nora", "bind:web-nora", "bind:slack-triage"] {
            let step = desk_p2
                .worker()
                .deliver_next_for_binding(&case_key, b)
                .await
                .expect("burst deliver");
            assert!(matches!(step, DeliveryStepOutcome::Delivered { .. }));
            if first_lat.is_none() {
                first_lat = Some(t0.elapsed().as_micros());
            }
        }
        first_copy_us.push(first_lat.expect("first copy"));
        last_copy_us.push(t0.elapsed().as_micros());
    }
    let first_p95 = percentile_us(&mut first_copy_us, 95);
    let first_p99 = percentile_us(&mut first_copy_us, 99);
    let last_p95 = percentile_us(&mut last_copy_us, 95);
    let last_p99 = percentile_us(&mut last_copy_us, 99);
    assert!(first_p95 <= last_p95 && first_p99 <= last_p99);

    // 5. Final M01 history parity + ZERO internal note leaks to external client adapters +
    //    verified mock-integration receipts for ALL FOUR adapters (Telegram, Discord, Slack, Web)!
    let final_case = desk_p2
        .case_host()
        .load_case(&case_key)
        .await
        .expect("final");
    assert_eq!(final_case.assignee_account_id.as_deref(), Some("acct:ivan"));
    let nora_visible = final_case.visible_messages_for("acct:nora");
    assert!(
        nora_visible
            .iter()
            .all(|m| m.visibility == BindingVisibility::ExternalClient)
    );
    assert!(
        nora_visible
            .iter()
            .all(|m| !m.text.contains("INTERNAL_ONLY_SHARD_3_DIAG"))
    );

    let tg_calls = tg_mock.calls.lock().expect("tg lock");
    let dc_calls = dc_mock.calls.lock().expect("dc lock");
    let sl_calls = sl_mock.calls.lock().expect("sl lock");
    let web_deliveries = web_mock.delivered.lock().expect("web lock");

    assert!(tg_calls.iter().any(|(m, _)| m == "sendMessage"));
    assert!(
        tg_calls
            .iter()
            .all(|(_, v)| !v.to_string().contains("INTERNAL_ONLY_SHARD_3_DIAG")),
        "Telegram must never receive internal notes"
    );
    assert!(
        web_deliveries
            .iter()
            .all(|(_, t)| !t.contains("INTERNAL_ONLY_SHARD_3_DIAG")),
        "Web client must never receive internal notes"
    );
    assert!(
        dc_calls
            .iter()
            .any(|(p, _)| p.contains("/channels/770101/messages"))
    );
    assert!(sl_calls.iter().any(|(m, _)| m == "chat.postMessage"));
    assert!(!web_deliveries.is_empty());

    // Confirm authoritative per-adapter receipts recorded in final case copy ledger:
    assert!(
        final_case
            .copies
            .get(&(String::from("msg-pub-1"), String::from("bind:tg-nora")))
            .and_then(|c| c.remote_message_id.as_deref())
            .is_some()
    );
    assert!(
        final_case
            .copies
            .get(&(String::from("msg-pub-1"), String::from("bind:dc-esc")))
            .and_then(|c| c.remote_message_id.as_deref())
            .is_some()
    );
    assert!(
        final_case
            .copies
            .get(&(String::from("msg-pub-1"), String::from("bind:slack-triage")))
            .and_then(|c| c.remote_message_id.as_deref())
            .is_some()
    );
    assert!(
        final_case
            .copies
            .get(&(String::from("msg-pub-1"), String::from("bind:web-nora")))
            .and_then(|c| c.remote_message_id.as_deref())
            .is_some()
    );
}
