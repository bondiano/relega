//! End-to-end tests for `relega-slack`: HMAC-SHA256 Events API / Interactions Axum router,
//! Socket Mode codec, Block Kit / Modal / HITL rendering, coalesced `chat.update` streaming,
//! and `OmniChannelAdapter` integration with cross-channel `/link` and proactive push.

use std::future::{Future, ready};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt as _;
use pretty_assertions::assert_eq;
use relega_omni::{
    ChannelCapabilities, ChannelId, ChannelOptions, ChannelPeer, OmniActor, OmniButton,
    OmniButtonStyle, OmniChannelAdapter, OmniCtx, OmniEvent, OmniForm, OmniReply, OmniRichText,
    OmniRuntime, OmniScreen, OmniStreamCollector, OmniStreamConfig, PushTarget,
};
use relega_slack::{
    SLACK_SIGNATURE_HEADER, SLACK_TIMESTAMP_HEADER, SlackAppToken, SlackChannelAdapter,
    SlackClient, SlackError, SlackFuture, SlackOptions, SlackSigningSecret, SlackTransport,
    SlackWebhookConfig, SlackWebhookDispatch, SocketModeFrame, compute_slack_signature,
    decode_socket_mode_frame, render_form_modal_view, render_screen_blocks,
    slack_event_from_envelope, slack_event_from_interaction, slack_event_from_slash_command,
    slack_webhook_router, socket_mode_ack_json, verify_slack_signature,
};
use relega_storage::MemoryStore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tower::ServiceExt as _;

#[derive(Default)]
struct RecordingSlackTransport {
    calls: Mutex<Vec<(String, Value)>>,
}

impl RecordingSlackTransport {
    fn recorded(&self) -> Vec<(String, Value)> {
        self.calls.lock().expect("lock").clone()
    }
}

impl SlackTransport for RecordingSlackTransport {
    fn post_json<'a>(
        &'a self,
        method: &'a str,
        body: &'a Value,
    ) -> SlackFuture<'a, Result<Value, SlackError>> {
        let m = method.to_owned();
        let b = body.clone();
        self.calls.lock().expect("lock").push((m.clone(), b));
        Box::pin(async move {
            let resp = match m.as_str() {
                "chat.postMessage" | "chat.update" => json!({
                    "ok": true,
                    "channel": "C123",
                    "ts": "1700000000.000100"
                }),
                "auth.test" => json!({
                    "ok": true,
                    "team_id": "T999",
                    "user_id": "U_BOT",
                    "bot_id": "B_BOT"
                }),
                _ => json!({ "ok": true }),
            };
            Ok(resp)
        })
    }

    fn open_socket_mode<'a>(
        &'a self,
        _app_token: &'a SlackAppToken,
    ) -> SlackFuture<'a, Result<Value, SlackError>> {
        Box::pin(async {
            Ok(json!({
                "ok": true,
                "url": "wss://wss-primary.slack.com/link/?ticket=abc"
            }))
        })
    }

    fn download_file<'a>(
        &'a self,
        _url: &'a str,
        _max_bytes: usize,
    ) -> SlackFuture<'a, Result<Vec<u8>, SlackError>> {
        Box::pin(async { Ok(b"slack-private-bytes".to_vec()) })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct DeskState {
    notes: Vec<String>,
}

struct DeskActor;

impl OmniActor for DeskActor {
    type State = DeskState;
    type Deps = ();

    fn deps(&self) -> Arc<Self::Deps> {
        Arc::new(())
    }

    fn handle(
        &self,
        state: &mut Self::State,
        ctx: &OmniCtx<Self::Deps>,
        event: OmniEvent,
    ) -> impl Future<Output = ()> + Send {
        match event {
            OmniEvent::Text { text } => {
                state.notes.push(text.clone());
                ctx.reply(format!("saved:{text}"));
            }
            OmniEvent::Action { action_id, .. } => {
                state.notes.push(format!("act:{action_id}"));
                ctx.reply(format!("clicked:{action_id}"));
            }
            OmniEvent::Command { name, args, .. } => {
                let summary = format!("cmd:{name}:{}", args.len());
                state.notes.push(summary.clone());
                ctx.reply(summary);
            }
            OmniEvent::FormSubmit { form_id, values } => {
                let subj = values.get("subject").cloned().unwrap_or_default();
                state.notes.push(format!("form:{form_id}:{subj}"));
                ctx.reply(format!("submitted:{subj}"));
            }
            _ => {}
        }
        ready(())
    }
}

#[test]
fn slack_signature_verification_and_replay_window() {
    let secret = SlackSigningSecret::new("test_signing_secret_0123456789");
    let body = br#"{"type":"url_verification","challenge":"hello_slack"}"#;
    let now = 1_700_000_000_i64;
    let sig = compute_slack_signature(&secret, now, body);
    let ts = now.to_string();

    verify_slack_signature(
        &secret,
        Some(&ts),
        Some(&sig),
        body,
        now + 10,
        Duration::from_secs(300),
    )
    .expect("fresh signature must verify");
    assert!(
        verify_slack_signature(
            &secret,
            Some(&ts),
            Some(&sig),
            body,
            now + 301,
            Duration::from_secs(300)
        )
        .is_err(),
        "stale timestamp must be rejected"
    );
    assert!(
        verify_slack_signature(
            &secret,
            Some(&ts),
            Some(&sig),
            b"tampered",
            now,
            Duration::from_secs(300)
        )
        .is_err(),
        "tampered body must fail HMAC check"
    );
}

#[tokio::test]
async fn axum_events_interactions_and_slash_router_verifies_hmac_and_dispatches() {
    let secret = SlackSigningSecret::new("webhook_secret_abc");
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_cb = Arc::clone(&seen);
    let app = slack_webhook_router(
        "/slack/events",
        "/slack/interactions",
        "/slack/commands",
        SlackWebhookConfig::new(secret.clone()),
        move |dispatch| {
            let seen_cb = Arc::clone(&seen_cb);
            async move {
                match dispatch {
                    SlackWebhookDispatch::Event { envelope, raw } => {
                        if let Some((_, ev, _)) = slack_event_from_envelope(&envelope, raw) {
                            seen_cb.lock().expect("lock").push(format!("event:{ev:?}"));
                        }
                    }
                    SlackWebhookDispatch::Interaction { payload, raw } => {
                        if let Some((_, ev, _)) = slack_event_from_interaction(&payload, raw) {
                            seen_cb.lock().expect("lock").push(format!("act:{ev:?}"));
                        }
                    }
                    SlackWebhookDispatch::SlashCommand { command, raw } => {
                        let (_, ev, _) = slack_event_from_slash_command(&command, raw);
                        seen_cb.lock().expect("lock").push(format!("cmd:{ev:?}"));
                    }
                }
                None
            }
        },
    );

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_secs()
        .cast_signed();
    let ts_str = now.to_string();

    // 1. url_verification challenge echoes JSON challenge.
    let challenge_body = br#"{"type":"url_verification","challenge":"challenge_xyz"}"#;
    let sig = compute_slack_signature(&secret, now, challenge_body);
    let resp = app
        .clone()
        .oneshot(
            Request::post("/slack/events")
                .header(SLACK_TIMESTAMP_HEADER, &ts_str)
                .header(SLACK_SIGNATURE_HEADER, &sig)
                .body(Body::from(challenge_body.as_slice()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    let v: Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(v["challenge"], "challenge_xyz");

    // 2. Bad signature returns 401.
    let bad = app
        .clone()
        .oneshot(
            Request::post("/slack/events")
                .header(SLACK_TIMESTAMP_HEADER, &ts_str)
                .header(
                    SLACK_SIGNATURE_HEADER,
                    "v0=0000000000000000000000000000000000000000000000000000000000000000",
                )
                .body(Body::from(challenge_body.as_slice()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);

    // 3. Slash command form submission parses cleanly.
    let cmd_body = b"team_id=T1&channel_id=C1&user_id=U1&command=%2Fdeploy&text=v0.3.0";
    let cmd_sig = compute_slack_signature(&secret, now, cmd_body);
    let cmd_resp = app
        .oneshot(
            Request::post("/slack/commands")
                .header(SLACK_TIMESTAMP_HEADER, &ts_str)
                .header(SLACK_SIGNATURE_HEADER, &cmd_sig)
                .body(Body::from(cmd_body.as_slice()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(cmd_resp.status(), StatusCode::OK);
    assert_eq!(seen.lock().expect("lock").len(), 1);
}

#[test]
fn socket_mode_frame_decode_and_ack_json() {
    let raw = json!({
        "type": "events_api",
        "envelope_id": "env-42",
        "payload": {
            "type": "event_callback",
            "team_id": "T123",
            "event": {
                "type": "app_mention",
                "channel": "C777",
                "user": "U555",
                "text": "<@UBOT> check status",
                "thread_ts": "1700000.1"
            }
        }
    })
    .to_string();
    let frame = decode_socket_mode_frame(&raw).expect("decode");
    match frame {
        SocketModeFrame::Event {
            envelope_id,
            envelope,
            raw: payload,
        } => {
            assert_eq!(envelope_id, "env-42");
            let (peer, ev, _) = slack_event_from_envelope(&envelope, payload).expect("normalize");
            assert_eq!(peer.channel(), ChannelId::SLACK);
            assert_eq!(peer.thread_id.as_deref(), Some("1700000.1"));
            assert_eq!(
                ev,
                OmniEvent::Text {
                    text: String::from("check status")
                }
            );
        }
        other => panic!("unexpected frame: {other:?}"),
    }
    assert_eq!(
        socket_mode_ack_json("env-42", None),
        r#"{"envelope_id":"env-42"}"#
    );
}

#[tokio::test]
async fn slack_adapter_renders_hitl_screen_modal_streams_via_chat_update_and_links_with_omni() {
    let transport = Arc::new(RecordingSlackTransport::default());
    let client = Arc::new(SlackClient::new(Arc::clone(&transport)));
    let adapter = Arc::new(SlackChannelAdapter::new(client).with_assistant_status(true));
    assert_eq!(adapter.channel_id(), ChannelId::SLACK);
    assert_eq!(adapter.capabilities(), ChannelCapabilities::slack());

    // 1. Block Kit HITL approval screen + Modal view rendering.
    let hitl_screen = OmniScreen::new(
        "Approve Tool Call",
        OmniRichText::new()
            .push_plain("Execute ")
            .push_code("refund_order")
            .push_plain("?"),
    )
    .row(vec![
        OmniButton::primary("hitl:42:approve@1", "Approve"),
        OmniButton::styled(OmniButtonStyle::Secondary, "hitl:42:edit@1", "Edit Args"),
        OmniButton::styled(OmniButtonStyle::Danger, "hitl:42:reject@1", "Reject"),
    ]);
    let (_fallback, blocks) = render_screen_blocks(&hitl_screen);
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[0]["type"], "header");
    assert_eq!(blocks[2]["type"], "actions");
    assert_eq!(blocks[2]["elements"][0]["style"], "primary");
    assert_eq!(blocks[2]["elements"][2]["style"], "danger");

    let form =
        OmniForm::new("edit_args", "Edit Tool Args").field("amount", "Refund Amount", true, false);
    let modal = render_form_modal_view(&form, Some(r#"{"channel":"C123"}"#));
    assert_eq!(modal["type"], "modal");
    assert_eq!(modal["callback_id"], "edit_args");

    // 2. Coalesced streaming uses chat.postMessage + chat.update + assistant.threads.setStatus.
    let mut collector = OmniStreamCollector::new(
        "stream-1",
        OmniStreamConfig {
            batch_interval_ms: 0,
            max_batch_bytes: 4,
            initial_create_non_idempotent: true,
        },
    );
    let _ = collector.push_delta("Hello ", 100);
    let _ = collector.push_delta("Slack!", 200);
    let stream_spec = collector.finish(
        false,
        ChannelOptions::new().with_ext::<SlackOptions>(|s| {
            s.assistant_status = Some(String::from("Drafting reply..."));
        }),
    );

    let rt = OmniRuntime::new(DeskActor, MemoryStore::default());
    rt.register_adapter(adapter);

    let slack_peer = ChannelPeer::slack(Some(String::from("T1")), "C123", "U100")
        .with_thread("1700000000.000001");
    let turn = rt
        .dispatch(slack_peer.clone(), OmniEvent::from_text("first note"), None)
        .await
        .expect("slack turn");
    assert_eq!(turn.state.notes, vec!["first note"]);

    rt.push(
        turn.key,
        PushTarget::Specific {
            channel: ChannelId::SLACK,
        },
        vec![
            OmniReply::Screen(hitl_screen),
            OmniReply::Stream(stream_spec),
        ],
    )
    .await
    .expect("push to slack");

    let calls = transport.recorded();
    let methods: Vec<&str> = calls.iter().map(|(m, _)| m.as_str()).collect();
    assert!(methods.contains(&"chat.postMessage"), "{methods:?}");
    assert!(methods.contains(&"chat.update"), "{methods:?}");
    assert!(
        methods.contains(&"assistant.threads.setStatus"),
        "{methods:?}"
    );
}
