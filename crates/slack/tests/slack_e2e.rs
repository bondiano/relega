//! End-to-end tests for `relega-slack`: HMAC-SHA256 Events API / Interactions Axum router,
//! Socket Mode codec, Block Kit / Modal / HITL rendering, coalesced `chat.update` streaming,
//! and `OmniChannelAdapter` integration with cross-channel `/link` and proactive push.

use std::future::{Future, ready};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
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

// ============================================================================
// M07: Telegram <-> Slack SQLite Support Prototype Passing M01 Across Restart
// ============================================================================

#[derive(Default)]
struct MockTelegramApiSink {
    calls: Mutex<Vec<(ChannelPeer, Vec<OmniReply>)>>,
    next_msg_id: AtomicI64,
}

impl MockTelegramApiSink {
    fn new(start_id: i64) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            next_msg_id: AtomicI64::new(start_id),
        }
    }

    fn calls(&self) -> Vec<(ChannelPeer, Vec<OmniReply>)> {
        self.calls.lock().expect("lock").clone()
    }
}

impl relega_omni::OmniPushSink for MockTelegramApiSink {
    fn deliver_push<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> relega_omni::OmniFuture<'a, Result<(), String>> {
        self.calls
            .lock()
            .expect("lock")
            .push((peer.clone(), replies.to_vec()));
        Box::pin(async { Ok(()) })
    }

    fn deliver_push_receipt<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> relega_omni::OmniFuture<'a, relega_omni::PushDeliveryStatus> {
        self.calls
            .lock()
            .expect("lock")
            .push((peer.clone(), replies.to_vec()));
        let id = self.next_msg_id.fetch_add(1, Ordering::Relaxed);
        let thread_id = peer.thread_id.clone();
        Box::pin(async move {
            relega_omni::PushDeliveryStatus::Delivered {
                remote_message_id: Some(id.to_string()),
                remote_thread_id: thread_id,
            }
        })
    }
}

#[derive(Default)]
struct SequencedSlackTransport {
    calls: Mutex<Vec<(String, Value)>>,
    next_ts: AtomicU64,
}

impl SequencedSlackTransport {
    fn recorded(&self) -> Vec<(String, Value)> {
        self.calls.lock().expect("lock").clone()
    }
}

impl SlackTransport for SequencedSlackTransport {
    fn post_json<'a>(
        &'a self,
        method: &'a str,
        body: &'a Value,
    ) -> SlackFuture<'a, Result<Value, SlackError>> {
        let m = method.to_owned();
        let b = body.clone();
        self.calls.lock().expect("lock").push((m, b.clone()));
        let seq = self.next_ts.fetch_add(1, Ordering::Relaxed) + 1;
        Box::pin(async move {
            let channel = b
                .get("channel")
                .and_then(Value::as_str)
                .unwrap_or("C-triage");
            Ok(json!({
                "ok": true,
                "channel": channel,
                "ts": format!("1700000100.{seq:06}")
            }))
        })
    }

    fn open_socket_mode<'a>(
        &'a self,
        _app_token: &'a SlackAppToken,
    ) -> SlackFuture<'a, Result<Value, SlackError>> {
        Box::pin(async { Ok(json!({ "ok": true, "url": "wss://mock.local/socket" })) })
    }

    fn download_file<'a>(
        &'a self,
        _url: &'a str,
        _max_bytes: usize,
    ) -> SlackFuture<'a, Result<Vec<u8>, SlackError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end M07 Telegram <-> Slack SQLite prototype test spanning M01 across restart"
)]
async fn m07_telegram_slack_sqlite_prototype_passes_m01_across_restart_and_isolates_internal_notes()
{
    use relega_omni::{
        BindingVisibility, CaseParticipant, ChatBinding, IntegrationId, OmniKey, OrganizationId,
        ParticipantAccess, ParticipantRole, RemoteMessageRef, SupportCaseHost, SupportCommand,
        SupportDeliveryWorker, SupportRejection, SupportSubmitOutcome, ThreadKey,
    };
    use relega_sqlite::SqliteDurableHost;
    use relega_storage::DynDurableHost;

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("telegram_slack_support.db");

    let org = OrganizationId::try_new("org:acme").expect("org");
    let int_tg = IntegrationId::try_new("int:tg-acme").expect("int_tg");
    let int_slack = IntegrationId::try_new("int:slack-acme").expect("int_slack");
    let case_101 = OmniKey::shared_case("org:acme", "case-101");
    let case_102 = OmniKey::shared_case("org:acme", "case-102");

    let slack_transport = Arc::new(SequencedSlackTransport::default());
    let slack_client = Arc::new(SlackClient::new(Arc::clone(&slack_transport)));
    let slack_adapter = Arc::new(SlackChannelAdapter::new(slack_client));
    let tg_sink = Arc::new(MockTelegramApiSink::new(8001));

    // Phase 1 (before process restart): open case-101 on SQLite, link customer (Telegram)
    // and separate staff accounts (Operator + Engineer in two Slack threads of workspace T-ACME).
    {
        let sqlite = SqliteDurableHost::open(&db_path).expect("open sqlite phase 1");
        let host = SupportCaseHost::new(DynDurableHost::new(sqlite), "bridge-proc-1", 1);
        let worker = SupportDeliveryWorker::new(host.clone());
        worker.register_integration_sink(int_tg.clone(), ChannelId::TELEGRAM, tg_sink.clone());
        worker.register_integration_sink(
            int_slack.clone(),
            ChannelId::SLACK,
            slack_adapter.clone(),
        );

        let _ = host
            .submit(
                &case_101,
                "open-101",
                SupportCommand::OpenCase {
                    org_id: org.clone(),
                    case_id: String::from("case-101"),
                    client_account_id: String::from("acct:nora"),
                    subject: String::from("Invoice export stalled"),
                },
            )
            .await
            .expect("open 101");

        for (cid, acc, role) in [
            ("add-ivan", "acct:ivan", ParticipantRole::Operator),
            ("add-olga", "acct:olga", ParticipantRole::Operator),
            ("add-sara", "acct:sara", ParticipantRole::Engineer),
        ] {
            let _ = host
                .submit(
                    &case_101,
                    cid,
                    SupportCommand::UpsertParticipant {
                        org_id: org.clone(),
                        participant: CaseParticipant {
                            org_id: org.clone(),
                            case_id: String::from("case-101"),
                            account_id: String::from(acc),
                            role,
                            access: ParticipantAccess::Active,
                        },
                    },
                )
                .await
                .expect("upsert");
        }

        for (cid, binding) in [
            (
                "b-tg-nora",
                ChatBinding {
                    binding_id: String::from("bind:tg-nora"),
                    org_id: org.clone(),
                    integration_id: int_tg.clone(),
                    channel: ChannelId::TELEGRAM,
                    thread: ThreadKey::root("9001"),
                    visibility: BindingVisibility::ExternalClient,
                    owner_account_id: Some(String::from("acct:nora")),
                    active: true,
                },
            ),
            (
                "b-sl-triage",
                ChatBinding {
                    binding_id: String::from("bind:slack-triage"),
                    org_id: org.clone(),
                    integration_id: int_slack.clone(),
                    channel: ChannelId::SLACK,
                    thread: ThreadKey::threaded("C-triage", "ts-1001"),
                    visibility: BindingVisibility::InternalStaff,
                    owner_account_id: Some(String::from("acct:ivan")),
                    active: true,
                },
            ),
            (
                "b-sl-esc",
                ChatBinding {
                    binding_id: String::from("bind:slack-esc"),
                    org_id: org.clone(),
                    integration_id: int_slack.clone(),
                    channel: ChannelId::SLACK,
                    thread: ThreadKey::threaded("C-esc", "ts-2002"),
                    visibility: BindingVisibility::InternalStaff,
                    owner_account_id: Some(String::from("acct:sara")),
                    active: true,
                },
            ),
        ] {
            let _ = host
                .submit(
                    &case_101,
                    cid,
                    SupportCommand::AttachBinding {
                        org_id: org.clone(),
                        binding,
                    },
                )
                .await
                .expect("attach");
        }

        // Step 1 (M01): Customer acct:nora sends msg-1 from Telegram -> fanned out to both Slack threads.
        let _ = host
            .submit(
                &case_101,
                "in-tg-5001",
                SupportCommand::PostPublicReply {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:nora"),
                    message_id: String::from("msg-1"),
                    text: String::from("Monthly CSV export stopped at 40%."),
                    in_reply_to: None,
                    reply_to_remote: None,
                    origin_binding_id: Some(String::from("bind:tg-nora")),
                    origin_remote: Some(RemoteMessageRef {
                        integration_id: int_tg.clone(),
                        channel: ChannelId::TELEGRAM,
                        conversation_id: String::from("9001"),
                        thread_id: None,
                        remote_message_id: String::from("5001"),
                    }),
                    remote_event_id: Some(String::from("tg-upd-5001")),
                },
            )
            .await
            .expect("msg-1");
        let delivered_1 = worker.drain_case(&case_101).await.expect("drain msg-1");
        assert_eq!(delivered_1.len(), 2, "both Slack threads delivered");

        // Step 3 (M01): Operator acct:ivan assigns case-101 and posts an internal note.
        let assign_ok = host
            .submit(
                &case_101,
                "assign-ivan",
                SupportCommand::Assign {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:ivan"),
                    assignee_account_id: String::from("acct:ivan"),
                    expected_version: None,
                },
            )
            .await
            .expect("assign ivan");
        assert!(matches!(assign_ok, SupportSubmitOutcome::Committed { .. }));

        let assign_race = host
            .submit(
                &case_101,
                "assign-olga",
                SupportCommand::Assign {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:olga"),
                    assignee_account_id: String::from("acct:olga"),
                    expected_version: None,
                },
            )
            .await
            .expect("assign olga");
        assert!(matches!(
            assign_race,
            SupportSubmitOutcome::Rejected {
                rejection: SupportRejection::AlreadyAssigned { .. },
                ..
            }
        ));

        let _ = host
            .submit(
                &case_101,
                "note-msg-2",
                SupportCommand::PostInternalNote {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:ivan"),
                    message_id: String::from("msg-2"),
                    text: String::from("Internal: check worker shard 3 queue before replying."),
                    in_reply_to: None,
                    reply_to_remote: None,
                    origin_binding_id: Some(String::from("bind:slack-triage")),
                    origin_remote: None,
                    remote_event_id: None,
                },
            )
            .await
            .expect("internal note");
        let delivered_2 = worker.drain_case(&case_101).await.expect("drain msg-2");
        assert_eq!(
            delivered_2.len(),
            1,
            "only escalation Slack thread gets note"
        );
        assert!(
            tg_sink.calls().is_empty(),
            "internal note must NEVER reach Telegram mock API"
        );
    }

    // Phase 2: Full SQLite restart (brand-new SqliteDurableHost + SupportCaseHost + Worker).
    {
        let sqlite = SqliteDurableHost::open(&db_path).expect("reopen sqlite phase 2");
        let host = SupportCaseHost::new(DynDurableHost::new(sqlite), "bridge-proc-2", 2);
        let worker = SupportDeliveryWorker::new(host.clone());
        worker.register_integration_sink(int_tg.clone(), ChannelId::TELEGRAM, tg_sink.clone());
        worker.register_integration_sink(
            int_slack.clone(),
            ChannelId::SLACK,
            slack_adapter.clone(),
        );

        let restored = host.load_case(&case_101).await.expect("load restored");
        assert_eq!(restored.assignee_account_id.as_deref(), Some("acct:ivan"));
        let slack_triage_ts = restored
            .remote_id_for_binding("msg-1", "bind:slack-triage")
            .expect("persisted slack ts for msg-1")
            .to_owned();

        // Duplicate webhook after restart must NOT create a second msg-1 or extra jobs.
        let dup = host
            .submit(
                &case_101,
                "in-tg-5001-replayed-after-restart",
                SupportCommand::PostPublicReply {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:nora"),
                    message_id: String::from("msg-1-dup"),
                    text: String::from("Monthly CSV export stopped at 40%."),
                    in_reply_to: None,
                    reply_to_remote: None,
                    origin_binding_id: Some(String::from("bind:tg-nora")),
                    origin_remote: Some(RemoteMessageRef {
                        integration_id: int_tg.clone(),
                        channel: ChannelId::TELEGRAM,
                        conversation_id: String::from("9001"),
                        thread_id: None,
                        remote_message_id: String::from("5001"),
                    }),
                    remote_event_id: Some(String::from("tg-upd-5001")),
                },
            )
            .await
            .expect("dup after restart");
        assert!(matches!(dup, SupportSubmitOutcome::Rejected { .. }));

        // Step 5 (M01): Operator replies in Slack thread ts-1001 referencing msg-1 -> Telegram
        // receives a threaded reply pointing to Telegram message_id 5001!
        let _ = host
            .submit(
                &case_101,
                "reply-msg-4",
                SupportCommand::PostPublicReply {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:ivan"),
                    message_id: String::from("msg-4"),
                    text: String::from("Your CSV export has resumed and will finish in 2 minutes."),
                    in_reply_to: None,
                    reply_to_remote: Some(RemoteMessageRef {
                        integration_id: int_slack.clone(),
                        channel: ChannelId::SLACK,
                        conversation_id: String::from("C-triage"),
                        thread_id: Some(String::from("ts-1001")),
                        remote_message_id: slack_triage_ts,
                    }),
                    origin_binding_id: Some(String::from("bind:slack-triage")),
                    origin_remote: None,
                    remote_event_id: None,
                },
            )
            .await
            .expect("public reply");
        let _ = worker.drain_case(&case_101).await.expect("drain msg-4");

        // Step 7 (M01): Same client opens a second isolated case-102 in same Slack workspace.
        let _ = host
            .submit(
                &case_102,
                "open-102",
                SupportCommand::OpenCase {
                    org_id: org.clone(),
                    case_id: String::from("case-102"),
                    client_account_id: String::from("acct:nora"),
                    subject: String::from("API key rotation"),
                },
            )
            .await
            .expect("open 102");
        let _ = host
            .submit(
                &case_102,
                "b-sl-triage-2",
                SupportCommand::AttachBinding {
                    org_id: org.clone(),
                    binding: ChatBinding {
                        binding_id: String::from("bind:slack-triage-2"),
                        org_id: org.clone(),
                        integration_id: int_slack.clone(),
                        channel: ChannelId::SLACK,
                        thread: ThreadKey::threaded("C-triage", "ts-3003"),
                        visibility: BindingVisibility::InternalStaff,
                        owner_account_id: None,
                        active: true,
                    },
                },
            )
            .await
            .expect("attach 102");
        let _ = host
            .submit(
                &case_102,
                "msg-101",
                SupportCommand::PostPublicReply {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:nora"),
                    message_id: String::from("msg-101"),
                    text: String::from("Need new API key"),
                    in_reply_to: None,
                    reply_to_remote: None,
                    origin_binding_id: None,
                    origin_remote: None,
                    remote_event_id: None,
                },
            )
            .await
            .expect("msg-101");
        let _ = worker.drain_case(&case_102).await.expect("drain 102");

        // Step 8 (M01): Revoke engineer acct:sara; subsequent internal note msg-5 is NOT sent to sara.
        let _ = host
            .submit(
                &case_101,
                "revoke-sara",
                SupportCommand::RevokeParticipant {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:ivan"),
                    target_account_id: String::from("acct:sara"),
                },
            )
            .await
            .expect("revoke sara");
        let _ = host
            .submit(
                &case_101,
                "note-msg-5",
                SupportCommand::PostInternalNote {
                    org_id: org,
                    actor_account_id: String::from("acct:ivan"),
                    message_id: String::from("msg-5"),
                    text: String::from("Post-mortem credit approved."),
                    in_reply_to: None,
                    reply_to_remote: None,
                    origin_binding_id: Some(String::from("bind:slack-triage")),
                    origin_remote: None,
                    remote_event_id: None,
                },
            )
            .await
            .expect("msg-5");
        let delivered_5 = worker.drain_case(&case_101).await.expect("drain msg-5");
        assert!(
            delivered_5.is_empty(),
            "revoked engineer binding must receive zero copies of msg-5"
        );

        // Final M01 visibility verification across customer, operator, and revoked engineer!
        let final_101 = host.load_case(&case_101).await.expect("final 101");
        let nora_ids: Vec<&str> = final_101
            .visible_messages_for("acct:nora")
            .into_iter()
            .map(|m| m.message_id.as_str())
            .collect();
        let ivan_ids: Vec<&str> = final_101
            .visible_messages_for("acct:ivan")
            .into_iter()
            .map(|m| m.message_id.as_str())
            .collect();
        let sara_ids: Vec<&str> = final_101
            .visible_messages_for("acct:sara")
            .into_iter()
            .map(|m| m.message_id.as_str())
            .collect();
        assert_eq!(nora_ids, vec!["msg-1", "msg-4"]);
        assert_eq!(ivan_ids, vec!["msg-1", "msg-2", "msg-4", "msg-5"]);
        assert_eq!(sara_ids, vec!["msg-1", "msg-2", "msg-4"]);

        let tg_calls = tg_sink.calls();
        assert_eq!(
            tg_calls.len(),
            1,
            "Telegram received only public reply msg-4"
        );
        match &tg_calls[0].1[0] {
            OmniReply::Text { text, options } => {
                assert!(text.to_plain_text().contains("CSV export has resumed"));
                assert_eq!(options.telegram.reply_to_message_id, Some(5001));
            }
            other => panic!("unexpected Telegram reply: {other:?}"),
        }

        let slack_calls = slack_transport.recorded();
        let thread_ids: Vec<String> = slack_calls
            .iter()
            .filter_map(|(_, body)| {
                body.get("thread_ts")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        assert!(thread_ids.contains(&String::from("ts-1001")));
        assert!(thread_ids.contains(&String::from("ts-2002")));
        assert!(thread_ids.contains(&String::from("ts-3003")));
        assert!(
            !slack_calls
                .iter()
                .any(|(_, body)| body["text"] == "Post-mortem credit approved."),
            "revoked engineer thread must not receive post-revocation internal note"
        );
    }
}
