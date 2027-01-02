//! End-to-end verification for Stage 3 Chunk 3A support multi-channel primitives:
//! - `M08`: Per-recipient isolated outbox queues (`claim_next_effect_for_target`), strict
//!   per-binding message ordering, retry-time revocation suppression, and explicit `Unknown`
//!   reconciliation without stalling sibling platforms.
//! - `M09`: Web support history cursor catch-up before live delivery, role-based filtering,
//!   compaction gap resync (`WebHistoryPoll::ResyncRequired`), and immediate multi-tab close
//!   on participant revocation.
//! - `M10`: Discord thread-to-case routing (independent guild threads, internal discussion vs
//!   explicit client reply, bot-echo/reconnect dedup) and strict non-fallback `DiscordPushSink`
//!   behavior when a Discord thread is deleted (`10003` / HTTP 404).
//! - `M11`: Observer delivery status (`OmniSupportInspectAdapter`), restart-safe case discovery
//!   by `case_id`, role-scoped internal-note hiding, strictly PII-free/text-free metrics, and
//!   role-scoped single-binding retry/reconciliation.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_omni::{
    BindingVisibility, CaseParticipant, ChannelId, ChannelPeer, ChatBinding, CopySyncStatus,
    DeliveryStepOutcome, IntegrationId, OmniFuture, OmniKey, OmniPushSink, OmniReply,
    OrganizationId, ParticipantAccess, ParticipantRole, PushDeliveryStatus,
    ReconcileDeliveryAction, SupportCaseHost, SupportCommand, SupportDeliveryMeta,
    SupportDeliveryWorker, SupportEvent, SupportSubmitOutcome, ThreadKey, WebHistoryPoll,
    WebSupportSessionHub,
};
use relega_storage::{
    DurableHost as _, DynDurableHost, EffectStatus, ManualClock, MemoryDurableHost, RetentionPolicy,
};

#[derive(Clone)]
struct RecordedPush {
    message_id: String,
}

#[derive(Clone, Default)]
struct ScriptedSink {
    mode: Arc<Mutex<SinkMode>>,
    deliveries: Arc<Mutex<Vec<RecordedPush>>>,
    seq: Arc<AtomicU64>,
}

#[derive(Clone, Default)]
enum SinkMode {
    #[default]
    Ok,
    RateLimited429,
    Permanent404,
    UnknownTimeout,
}

impl ScriptedSink {
    fn new(mode: SinkMode) -> Self {
        Self {
            mode: Arc::new(Mutex::new(mode)),
            deliveries: Arc::new(Mutex::new(Vec::new())),
            seq: Arc::new(AtomicU64::new(100)),
        }
    }

    fn set_mode(&self, mode: SinkMode) {
        *self.mode.lock().expect("mode lock") = mode;
    }

    fn deliveries(&self) -> Vec<RecordedPush> {
        self.deliveries.lock().expect("deliveries lock").clone()
    }
}

impl OmniPushSink for ScriptedSink {
    fn deliver_push<'a>(
        &'a self,
        _peer: &'a ChannelPeer,
        _replies: &'a [OmniReply],
    ) -> OmniFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn deliver_push_receipt<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, PushDeliveryStatus> {
        Box::pin(async move {
            let mode = self.mode.lock().expect("mode lock").clone();
            let message_id = match replies.first() {
                Some(OmniReply::Text { options, .. }) => {
                    options.ext::<SupportDeliveryMeta>().message_id
                }
                _ => String::new(),
            };
            match mode {
                SinkMode::Ok => {
                    self.deliveries
                        .lock()
                        .expect("deliveries lock")
                        .push(RecordedPush { message_id });
                    let id = self.seq.fetch_add(1, Ordering::Relaxed);
                    PushDeliveryStatus::Delivered {
                        remote_message_id: Some(format!("remote-{id}")),
                        remote_thread_id: peer.thread_id.clone(),
                    }
                }
                SinkMode::RateLimited429 => PushDeliveryStatus::Failed {
                    error: String::from("http 429 rate limited"),
                    retryable: true,
                },
                SinkMode::Permanent404 => PushDeliveryStatus::Failed {
                    error: String::from("http 404 channel deleted"),
                    retryable: false,
                },
                SinkMode::UnknownTimeout => PushDeliveryStatus::Unknown {
                    reason: String::from("connection reset after write"),
                },
            }
        })
    }
}

async fn seed_four_channel_case(
    host: &SupportCaseHost,
    org: &OrganizationId,
    case_id: &str,
) -> OmniKey {
    let key = OmniKey::shared_case(org.as_str(), case_id);
    host.submit(
        &key,
        "open",
        SupportCommand::OpenCase {
            org_id: org.clone(),
            case_id: case_id.to_owned(),
            client_account_id: String::from("acc:client-elena"),
            subject: String::from("Multi-channel delivery verification"),
        },
    )
    .await
    .expect("open case");

    for (cmd_id, account_id, role) in [
        ("p-op", "acc:op-boris", ParticipantRole::Operator),
        ("p-eng", "acc:eng-dana", ParticipantRole::Engineer),
    ] {
        host.submit(
            &key,
            cmd_id,
            SupportCommand::UpsertParticipant {
                org_id: org.clone(),
                participant: CaseParticipant {
                    org_id: org.clone(),
                    case_id: case_id.to_owned(),
                    account_id: account_id.to_owned(),
                    role,
                    access: ParticipantAccess::Active,
                },
            },
        )
        .await
        .expect("upsert participant");
    }

    let bindings = [
        ChatBinding {
            binding_id: String::from("b-tg-client"),
            org_id: org.clone(),
            integration_id: IntegrationId::try_new("tg-prod").expect("tg int"),
            channel: ChannelId::TELEGRAM,
            thread: ThreadKey::root("tg-chat-101"),
            visibility: BindingVisibility::ExternalClient,
            owner_account_id: Some(String::from("acc:client-elena")),
            active: true,
        },
        ChatBinding {
            binding_id: String::from("b-web-client"),
            org_id: org.clone(),
            integration_id: IntegrationId::try_new("web-portal").expect("web int"),
            channel: ChannelId::WEB,
            thread: ThreadKey::root("web-room-101"),
            visibility: BindingVisibility::ExternalClient,
            owner_account_id: Some(String::from("acc:client-elena")),
            active: true,
        },
        ChatBinding {
            binding_id: String::from("b-sl-ops"),
            org_id: org.clone(),
            integration_id: IntegrationId::try_new("slack-acme").expect("slack int"),
            channel: ChannelId::SLACK,
            thread: ThreadKey::threaded("C-OPS", "1700000000.000100"),
            visibility: BindingVisibility::InternalStaff,
            owner_account_id: Some(String::from("acc:op-boris")),
            active: true,
        },
        ChatBinding {
            binding_id: String::from("b-dc-eng"),
            org_id: org.clone(),
            integration_id: IntegrationId::try_new("dc-guild").expect("dc int"),
            channel: ChannelId::DISCORD,
            thread: ThreadKey::threaded("990001", "770101"),
            visibility: BindingVisibility::InternalStaff,
            owner_account_id: Some(String::from("acc:eng-dana")),
            active: true,
        },
    ];
    for (idx, binding) in bindings.into_iter().enumerate() {
        host.submit(
            &key,
            &format!("bind-{idx}"),
            SupportCommand::AttachBinding {
                org_id: org.clone(),
                binding,
            },
        )
        .await
        .expect("attach binding");
    }
    key
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end M08 test across 4 bindings, 429 backoff, Unknown isolation, and revocation"
)]
async fn m08_isolated_recipient_queues_backoff_revocation_and_unknown_never_stall_siblings() {
    let clock = ManualClock::new(1_000);
    let durable = DynDurableHost::new(MemoryDurableHost::new(clock.clone()));
    let case_host = SupportCaseHost::new(durable, "worker-m08", 1);
    let org = OrganizationId::try_new("acme").expect("org");
    let key = seed_four_channel_case(&case_host, &org, "case-m08").await;

    let tg_sink = Arc::new(ScriptedSink::new(SinkMode::Ok));
    let web_sink = Arc::new(ScriptedSink::new(SinkMode::Ok));
    let sl_sink = Arc::new(ScriptedSink::new(SinkMode::Ok));
    let dc_sink = Arc::new(ScriptedSink::new(SinkMode::RateLimited429));

    let worker =
        SupportDeliveryWorker::new(case_host.clone()).with_retry_policy(Duration::from_secs(60), 3);
    worker.register_channel_sink(ChannelId::TELEGRAM, tg_sink.clone());
    worker.register_channel_sink(ChannelId::WEB, web_sink.clone());
    worker.register_channel_sink(ChannelId::SLACK, sl_sink.clone());
    worker.register_channel_sink(ChannelId::DISCORD, dc_sink.clone());

    // Emit two ordered public replies so every recipient gets m1 then m2.
    for (cmd_id, msg_id, text) in [
        ("pub-1", "m1", "First public update"),
        ("pub-2", "m2", "Second public update"),
    ] {
        case_host
            .submit(
                &key,
                cmd_id,
                SupportCommand::PostPublicReply {
                    org_id: org.clone(),
                    actor_account_id: String::from("acc:op-boris"),
                    message_id: String::from(msg_id),
                    text: String::from(text),
                    in_reply_to: None,
                    reply_to_remote: None,
                    origin_binding_id: None,
                    origin_remote: None,
                    remote_event_id: None,
                },
            )
            .await
            .expect("post public reply");
    }

    // Drain all recipient queues independently: Discord hits 429 + 60s backoff, yet Telegram,
    // Web, and Slack MUST deliver both m1 and m2 in exact order without stalling!
    let results = worker.drain_all_bindings(&key).await.expect("drain all");
    assert_eq!(
        tg_sink
            .deliveries()
            .iter()
            .map(|d| d.message_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m1", "m2"]
    );
    assert_eq!(
        web_sink
            .deliveries()
            .iter()
            .map(|d| d.message_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m1", "m2"]
    );
    assert_eq!(
        sl_sink
            .deliveries()
            .iter()
            .map(|d| d.message_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m1", "m2"]
    );
    assert!(dc_sink.deliveries().is_empty());
    assert!(matches!(
        results.get("b-dc-eng").and_then(|v| v.first()),
        Some(DeliveryStepOutcome::Failed {
            status: EffectStatus::Pending,
            ..
        })
    ));

    // Before backoff elapses, Discord binding is idle (still backing off).
    assert_eq!(
        worker
            .deliver_next_for_binding(&key, "b-dc-eng")
            .await
            .expect("dc idle during backoff"),
        DeliveryStepOutcome::Idle
    );

    // Post an internal staff note (queued for Slack + Discord) and let Discord finish m1
    // as Unknown while Slack delivers immediately!
    case_host
        .submit(
            &key,
            "note-3",
            SupportCommand::PostInternalNote {
                org_id: org.clone(),
                actor_account_id: String::from("acc:op-boris"),
                message_id: String::from("m3-secret"),
                text: String::from("Internal root cause: pool saturation"),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("post internal note");

    clock.advance(Duration::from_secs(65));
    dc_sink.set_mode(SinkMode::UnknownTimeout);

    // Discord m1 becomes Unknown -> blocks ONLY b-dc-eng; Slack still receives m3-secret!
    let dc_unknown = worker
        .deliver_next_for_binding(&key, "b-dc-eng")
        .await
        .expect("dc unknown");
    let unknown_effect_id = match dc_unknown {
        DeliveryStepOutcome::BlockedByUnknown { effect_id, job } => {
            assert_eq!(job.as_ref().map(|j| j.message_id.as_str()), Some("m1"));
            effect_id
        }
        other => panic!("expected BlockedByUnknown on Discord m1, got {other:?}"),
    };
    let sl_step = worker
        .deliver_next_for_binding(&key, "b-sl-ops")
        .await
        .expect("slack unaffected by discord unknown");
    assert!(matches!(
        sl_step,
        DeliveryStepOutcome::Delivered { ref job, .. } if job.message_id == "m3-secret"
    ));
    assert_eq!(tg_sink.deliveries().len(), 2);
    assert_eq!(web_sink.deliveries().len(), 2);

    // Re-claiming Discord without explicit reconciliation MUST remain blocked by Unknown.
    assert!(matches!(
        worker
            .deliver_next_for_binding(&key, "b-dc-eng")
            .await
            .expect("still blocked"),
        DeliveryStepOutcome::BlockedByUnknown { .. }
    ));

    // Explicitly reconcile Discord m1 as delivered, switch Discord back to OK, deliver m2,
    // and REVOKE Dana's access BEFORE m3-secret is delivered on Discord!
    worker
        .reconcile_delivery(
            &key,
            &unknown_effect_id,
            ReconcileDeliveryAction::ConfirmDelivered {
                remote_message_id: Some(String::from("dc-confirmed-m1")),
                remote_thread_id: Some(String::from("770101")),
            },
            true,
        )
        .await
        .expect("reconcile m1");
    dc_sink.set_mode(SinkMode::Ok);
    assert!(matches!(
        worker
            .deliver_next_for_binding(&key, "b-dc-eng")
            .await
            .expect("deliver m2"),
        DeliveryStepOutcome::Delivered { ref job, .. } if job.message_id == "m2"
    ));

    case_host
        .submit(
            &key,
            "revoke-dana",
            SupportCommand::RevokeParticipant {
                org_id: org.clone(),
                actor_account_id: String::from("acc:op-boris"),
                target_account_id: String::from("acc:eng-dana"),
            },
        )
        .await
        .expect("revoke dana");

    let suppressed = worker
        .deliver_next_for_binding(&key, "b-dc-eng")
        .await
        .expect("suppressed delivery");
    assert!(matches!(
        suppressed,
        DeliveryStepOutcome::SuppressedAccessRevoked { ref job, .. } if job.message_id == "m3-secret"
    ));
    assert_eq!(
        dc_sink
            .deliveries()
            .iter()
            .map(|d| d.message_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m2"]
    );
    let case_after = case_host.load_case(&key).await.expect("load case");
    assert_eq!(
        case_after
            .copies
            .get(&(String::from("m3-secret"), String::from("b-dc-eng")))
            .map(|c| c.status),
        Some(CopySyncStatus::Failed)
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end M09 test covering cursor catch-up, live dedup, compaction gap, and multi-tab revocation"
)]
async fn m09_web_cursor_catchup_role_filter_compaction_resync_and_multitab_revocation() {
    let durable = DynDurableHost::new(MemoryDurableHost::default());
    let case_host = SupportCaseHost::new(durable.clone(), "worker-m09", 1);
    let org = OrganizationId::try_new("acme").expect("org");
    let key = seed_four_channel_case(&case_host, &org, "case-m09").await;
    let hub = WebSupportSessionHub::new();

    let initial_pos = durable
        .stream_revision(&WebSupportSessionHub::stream_id_for(&key))
        .await
        .expect("stream rev");
    let tab1_init = hub
        .connect_and_catch_up(&case_host, &key, "acc:client-elena", "tab-1", initial_pos)
        .await
        .expect("tab1 init");
    let tab2_init = hub
        .connect_and_catch_up(&case_host, &key, "acc:client-elena", "tab-2", initial_pos)
        .await
        .expect("tab2 init");
    assert!(matches!(
        tab1_init,
        WebHistoryPoll::Events { ref frames, next_cursor } if frames.is_empty() && next_cursor == initial_pos
    ));
    assert!(matches!(tab2_init, WebHistoryPoll::Events { .. }));

    for (cmd_id, is_note, msg_id, text) in [
        ("c1", false, "pub-1", "Public hello"),
        ("c2", true, "note-1", "Secret staff triage note"),
        ("c3", false, "pub-2", "Public follow-up"),
    ] {
        let cmd = if is_note {
            SupportCommand::PostInternalNote {
                org_id: org.clone(),
                actor_account_id: String::from("acc:op-boris"),
                message_id: String::from(msg_id),
                text: String::from(text),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            }
        } else {
            SupportCommand::PostPublicReply {
                org_id: org.clone(),
                actor_account_id: String::from("acc:op-boris"),
                message_id: String::from(msg_id),
                text: String::from(text),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            }
        };
        case_host.submit(&key, cmd_id, cmd).await.expect("submit");
    }

    let catchup = hub
        .connect_and_catch_up(
            &case_host,
            &key,
            "acc:client-elena",
            "tab-offline",
            initial_pos,
        )
        .await
        .expect("catch up");
    let caught_cursor = match catchup {
        WebHistoryPoll::Events {
            frames,
            next_cursor,
        } => {
            let msg_ids: Vec<&str> = frames
                .iter()
                .filter_map(|f| match &f.event {
                    SupportEvent::MessageRecorded { message, .. } => {
                        Some(message.message_id.as_str())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(msg_ids, vec!["pub-1", "pub-2"]);
            assert!(frames.iter().all(|f| f.replay));
            assert!(frames.windows(2).all(|w| w[0].cursor < w[1].cursor));
            next_cursor
        }
        other => panic!("expected Events catch-up, got {other:?}"),
    };

    let case_now = case_host.load_case(&key).await.expect("load case");
    let dup_ev = SupportEvent::CaseClosed {
        actor_account_id: String::from("acc:op-boris"),
        case_version: 99,
    };
    hub.publish_live(&case_now, &key, caught_cursor, &dup_ev);
    assert_eq!(
        hub.tab(&key, "tab-offline").expect("tab").delivered.len(),
        2,
        "live cursor <= last_cursor must be deduplicated"
    );

    let stream_id = WebSupportSessionHub::stream_id_for(&key);
    let latest_pos = durable.stream_revision(&stream_id).await.expect("rev");
    let cp = durable
        .install_staging_checkpoint(&stream_id, latest_pos, 1, b"snapshot".to_vec())
        .await
        .expect("stage checkpoint");
    durable
        .verify_and_promote_checkpoint(&stream_id, cp.generation, |_, _| Ok(()))
        .await
        .expect("promote checkpoint");
    durable
        .prune_stream_with_policy(&stream_id, latest_pos, RetentionPolicy::default())
        .await
        .expect("prune stream");

    let stale_poll = hub
        .connect_and_catch_up(
            &case_host,
            &key,
            "acc:client-elena",
            "tab-stale",
            initial_pos,
        )
        .await
        .expect("stale poll");
    match stale_poll {
        WebHistoryPoll::ResyncRequired {
            expected_next,
            earliest_available,
            snapshot_messages,
        } => {
            assert_eq!(expected_next, initial_pos + 1);
            assert!(earliest_available > expected_next);
            let visible_ids: Vec<&str> = snapshot_messages
                .iter()
                .map(|m| m.message_id.as_str())
                .collect();
            assert_eq!(visible_ids, vec!["pub-1", "pub-2"]);
        }
        other => panic!("expected ResyncRequired after compaction, got {other:?}"),
    }

    let revoke_out = case_host
        .submit(
            &key,
            "revoke-elena",
            SupportCommand::RevokeParticipant {
                org_id: org.clone(),
                actor_account_id: String::from("acc:op-boris"),
                target_account_id: String::from("acc:client-elena"),
            },
        )
        .await
        .expect("revoke elena");
    let revoke_ev = match revoke_out {
        SupportSubmitOutcome::Committed { event, .. } => *event,
        other @ SupportSubmitOutcome::Rejected { .. } => {
            panic!("expected committed revoke, got {other:?}")
        }
    };
    let case_revoked = case_host.load_case(&key).await.expect("load revoked case");
    hub.publish_live(&case_revoked, &key, latest_pos + 1, &revoke_ev);

    for tid in ["tab-1", "tab-2", "tab-offline"] {
        let tab = hub.tab(&key, tid).expect("tab exists");
        assert!(
            !tab.open,
            "tab `{tid}` must be closed immediately on revocation"
        );
    }
    let reconnect = hub
        .connect_and_catch_up(&case_host, &key, "acc:client-elena", "tab-new", latest_pos)
        .await
        .expect("reconnect after revoke");
    assert_eq!(reconnect, WebHistoryPoll::Revoked);
}

#[cfg(feature = "discord-runner")]
mod m10_discord_tests {
    use std::collections::BTreeMap;
    use std::error::Error;
    use std::fmt;
    use std::future::{Future, ready};
    use std::slice;

    use relega_discord_client::{Client, PreparedRequest, RawResponse, Transport};
    use relega_omni::runners::discord::DiscordPushSink;
    use relega_omni::{ChannelOptions, DiscordThreadBinding, DiscordThreadRouter, OmniRichText};

    use super::*;

    #[derive(Debug)]
    struct MockTransportErr(String);
    impl fmt::Display for MockTransportErr {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(&self.0)
        }
    }
    impl Error for MockTransportErr {}

    #[derive(Clone, Default)]
    struct MockDiscordTransport {
        requests: Arc<Mutex<Vec<String>>>,
        deleted_channels: Arc<Mutex<BTreeMap<String, bool>>>,
        next_msg_id: Arc<AtomicU64>,
    }

    impl MockDiscordTransport {
        fn mark_deleted(&self, channel_id: &str) {
            self.deleted_channels
                .lock()
                .expect("lock")
                .insert(channel_id.to_owned(), true);
        }

        fn recorded_paths(&self) -> Vec<String> {
            self.requests.lock().expect("lock").clone()
        }
    }

    impl Transport for MockDiscordTransport {
        type Error = MockTransportErr;

        fn send(
            &self,
            request: PreparedRequest,
        ) -> impl Future<Output = Result<RawResponse, Self::Error>> + Send {
            self.requests
                .lock()
                .expect("lock")
                .push(request.path.clone());
            let target_id = request
                .path
                .split('/')
                .nth(2)
                .unwrap_or_default()
                .to_owned();
            if self
                .deleted_channels
                .lock()
                .expect("lock")
                .get(&target_id)
                .copied()
                .unwrap_or(false)
            {
                return ready(Ok(RawResponse {
                    status: 404,
                    body: br#"{"code":10003,"message":"Unknown Channel"}"#.to_vec(),
                }));
            }
            let msg_id = 880_000 + self.next_msg_id.fetch_add(1, Ordering::Relaxed);
            let body = serde_json::json!({
                "id": msg_id.to_string(),
                "channel_id": target_id,
                "author": {
                    "id": "550001",
                    "username": "relega-support-bot",
                    "discriminator": "0",
                    "flags": 0,
                    "public_flags": 0
                },
                "content": "ok",
                "timestamp": "2027-01-02T12:00:00Z",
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
            });
            ready(Ok(RawResponse {
                status: 200,
                body: serde_json::to_vec(&body).expect("encode discord msg"),
            }))
        }
    }

    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "end-to-end M10 test covering independent threads, internal vs public, reconnect dedup, and deleted-thread non-fallback"
    )]
    async fn m10_discord_threads_isolated_internal_vs_public_no_general_fallback_and_reconnect_dedup()
     {
        let durable = DynDurableHost::new(MemoryDurableHost::default());
        let case_host = SupportCaseHost::new(durable, "worker-m10", 1);
        let org = OrganizationId::try_new("acme").expect("org");
        let key_101 = seed_four_channel_case(&case_host, &org, "case-101").await;
        let key_102 = seed_four_channel_case(&case_host, &org, "case-102").await;

        let mut router = DiscordThreadRouter::new();
        let integration = IntegrationId::try_new("dc-guild").expect("int");
        router.register_thread(DiscordThreadBinding {
            org_id: org.clone(),
            case_id: String::from("case-101"),
            binding_id: String::from("b-dc-eng"),
            integration_id: integration.clone(),
            guild_id: String::from("guild-1"),
            parent_channel_id: String::from("990001"),
            thread_id: String::from("770101"),
            public_reply_prefix: String::from("/reply "),
        });
        router.register_thread(DiscordThreadBinding {
            org_id: org.clone(),
            case_id: String::from("case-102"),
            binding_id: String::from("b-dc-eng"),
            integration_id: integration.clone(),
            guild_id: String::from("guild-1"),
            parent_channel_id: String::from("990001"),
            thread_id: String::from("770202"),
            public_reply_prefix: String::from("/reply "),
        });

        let internal = router
            .ingest_thread_message(
                &case_host,
                &integration,
                "guild-1",
                "770101",
                "acc:eng-dana",
                false,
                "9001",
                "gw-ev-1",
                "Checking shard logs before replying to customer",
                false,
            )
            .await
            .expect("ingest internal")
            .expect("matched thread");
        assert!(matches!(
            internal,
            SupportSubmitOutcome::Committed {
                duplicate: false,
                ..
            }
        ));

        let public = router
            .ingest_thread_message(
                &case_host,
                &integration,
                "guild-1",
                "770202",
                "acc:op-boris",
                false,
                "9002",
                "gw-ev-2",
                "/reply Your fix is live now!",
                false,
            )
            .await
            .expect("ingest public")
            .expect("matched thread");
        assert!(matches!(
            public,
            SupportSubmitOutcome::Committed {
                duplicate: false,
                ..
            }
        ));

        let replayed = router
            .ingest_thread_message(
                &case_host,
                &integration,
                "guild-1",
                "770202",
                "acc:op-boris",
                false,
                "9002",
                "gw-ev-2",
                "/reply Your fix is live now!",
                false,
            )
            .await
            .expect("replay dedup")
            .expect("matched");
        assert!(matches!(
            replayed,
            SupportSubmitOutcome::Committed {
                duplicate: true,
                ..
            }
        ));
        let bot_echo = router
            .ingest_thread_message(
                &case_host,
                &integration,
                "guild-1",
                "770202",
                "acc:bot",
                true,
                "9003",
                "gw-ev-3",
                "Your fix is live now!",
                false,
            )
            .await
            .expect("bot echo ignored");
        assert!(bot_echo.is_none());

        let c101 = case_host.load_case(&key_101).await.expect("load 101");
        let c102 = case_host.load_case(&key_102).await.expect("load 102");
        assert_eq!(c101.messages.len(), 1);
        assert_eq!(
            c101.messages[0].visibility,
            BindingVisibility::InternalStaff
        );
        assert_eq!(c102.messages.len(), 1);
        assert_eq!(
            c102.messages[0].visibility,
            BindingVisibility::ExternalClient
        );
        assert_eq!(c102.messages[0].text, "Your fix is live now!");

        let transport = MockDiscordTransport::default();
        let client = Arc::new(Client::new(transport.clone()));
        let sink = DiscordPushSink::new(client);
        let peer = ChannelPeer::discord(Some(1), 990_001, 42).with_thread("770101");
        let outbound = OmniReply::Text {
            text: OmniRichText::plain("Sync into thread"),
            options: ChannelOptions::default(),
        };

        let ok_status = sink
            .deliver_push_receipt(&peer, slice::from_ref(&outbound))
            .await;
        assert!(matches!(
            ok_status,
            PushDeliveryStatus::Delivered {
                remote_message_id: Some(_),
                remote_thread_id: Some(ref tid),
            } if tid == "770101"
        ));

        transport.mark_deleted("770101");
        let deleted_status = sink.deliver_push_receipt(&peer, &[outbound]).await;
        assert!(matches!(
            deleted_status,
            PushDeliveryStatus::Failed {
                retryable: false,
                ..
            }
        ));
        let paths = transport.recorded_paths();
        assert_eq!(
            paths,
            vec!["/channels/770101/messages", "/channels/770101/messages"]
        );
        assert!(
            paths.iter().all(|p| !p.contains("990001")),
            "deleted Discord thread MUST NEVER fall back to parent/general channel!"
        );
    }
}

#[cfg(feature = "inspect")]
mod m11_inspect_tests {
    use relega_inspect::SupportDeliveryInspectBackend as _;
    use relega_inspect::wire::{CaseDeliveryActionWire, CaseDeliveryRetryRequestWire};
    use relega_omni::OmniSupportInspectAdapter;

    use super::*;

    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "end-to-end M11 test covering restart discovery, role redaction, PII-free metrics, and scoped retry"
    )]
    async fn m11_observer_delivery_status_survives_restart_hides_internal_notes_keeps_metrics_pii_free_and_retries_only_failed_binding()
     {
        let durable = DynDurableHost::new(MemoryDurableHost::default());
        let org = OrganizationId::try_new("acme").expect("org");
        let case_id = "case-m11";
        let key = OmniKey::shared_case(org.as_str(), case_id);

        // Phase 1 (before simulated restart): Telegram/Web/Slack succeed; Discord fails 404.
        {
            let case_host = SupportCaseHost::new(durable.clone(), "proc-1", 1);
            seed_four_channel_case(&case_host, &org, case_id).await;
            let ok_sink = Arc::new(ScriptedSink::new(SinkMode::Ok));
            let failing_dc = Arc::new(ScriptedSink::new(SinkMode::Permanent404));
            let worker = SupportDeliveryWorker::new(case_host.clone());
            worker.register_channel_sink(ChannelId::TELEGRAM, ok_sink.clone());
            worker.register_channel_sink(ChannelId::WEB, ok_sink.clone());
            worker.register_channel_sink(ChannelId::SLACK, ok_sink.clone());
            worker.register_channel_sink(ChannelId::DISCORD, failing_dc);

            case_host
                .submit(
                    &key,
                    "pub-1",
                    SupportCommand::PostPublicReply {
                        org_id: org.clone(),
                        actor_account_id: String::from("acc:op-boris"),
                        message_id: String::from("m-pub"),
                        text: String::from("Order status: shipping today"),
                        in_reply_to: None,
                        reply_to_remote: None,
                        origin_binding_id: None,
                        origin_remote: None,
                        remote_event_id: None,
                    },
                )
                .await
                .expect("submit public");
            case_host
                .submit(
                    &key,
                    "note-1",
                    SupportCommand::PostInternalNote {
                        org_id: org.clone(),
                        actor_account_id: String::from("acc:op-boris"),
                        message_id: String::from("m-secret"),
                        text: String::from("CONFIDENTIAL_INTERNAL_NOTE_4242"),
                        in_reply_to: None,
                        reply_to_remote: None,
                        origin_binding_id: None,
                        origin_remote: None,
                        remote_event_id: None,
                    },
                )
                .await
                .expect("submit internal");
            worker.drain_all_bindings(&key).await.expect("drain all");
        }

        // Phase 2 (after restart): brand-new host/worker/inspector reading only persisted state.
        let recovered_host = SupportCaseHost::new(durable.clone(), "proc-2", 2);
        let tg_after = Arc::new(ScriptedSink::new(SinkMode::Ok));
        let dc_recovered = Arc::new(ScriptedSink::new(SinkMode::Ok));
        let recovered_worker = SupportDeliveryWorker::new(recovered_host.clone());
        recovered_worker.register_channel_sink(ChannelId::TELEGRAM, tg_after.clone());
        recovered_worker.register_channel_sink(ChannelId::WEB, tg_after.clone());
        recovered_worker.register_channel_sink(ChannelId::SLACK, tg_after.clone());
        recovered_worker.register_channel_sink(ChannelId::DISCORD, dc_recovered.clone());

        let adapter = OmniSupportInspectAdapter::new(recovered_host, recovered_worker);

        let op_snap = adapter
            .case_snapshot("acme", case_id, "operator")
            .await
            .expect("operator snapshot");
        let failed_dc_rows: Vec<_> = op_snap
            .rows
            .iter()
            .filter(|r| r.binding_id == "b-dc-eng" && r.queue_status == "failed")
            .collect();
        assert_eq!(failed_dc_rows.len(), 2);
        assert!(
            failed_dc_rows[0]
                .available_actions
                .contains(&CaseDeliveryActionWire::RetryFailed)
        );

        let client_snap = adapter
            .case_snapshot("acme", case_id, "client")
            .await
            .expect("client snapshot");
        let client_json = serde_json::to_string(&client_snap).expect("serialize client snap");
        assert!(
            !client_json.contains("CONFIDENTIAL_INTERNAL_NOTE_4242"),
            "internal note text leaked to client role: {client_json}"
        );
        assert!(
            client_snap
                .rows
                .iter()
                .all(|r| r.visibility == "external_client" && r.available_actions.is_empty())
        );

        let metrics = adapter.metrics().await;
        let metrics_json = serde_json::to_string(&metrics).expect("serialize metrics");
        assert_eq!(metrics.total_cases, 1);
        assert_eq!(metrics.failed_total, 2);
        assert_eq!(metrics.per_channel_failed.get("discord"), Some(&2));
        for forbidden in [
            "CONFIDENTIAL_INTERNAL_NOTE_4242",
            "Order status: shipping today",
            "acc:client-elena",
            "acc:op-boris",
            "acc:eng-dana",
        ] {
            assert!(
                !metrics_json.contains(forbidden),
                "metrics leaked forbidden PII/text `{forbidden}`: {metrics_json}"
            );
        }

        let target_row = failed_dc_rows[0];
        let client_retry = adapter
            .retry_or_reconcile(CaseDeliveryRetryRequestWire {
                org_id: String::from("acme"),
                case_id: String::from(case_id),
                binding_id: target_row.binding_id.clone(),
                effect_seq: target_row.event_seq,
                effect_index: target_row.effect_index,
                action: CaseDeliveryActionWire::RetryFailed,
                viewer_role: String::from("client"),
                remote_message_id: None,
            })
            .await;
        assert!(client_retry.is_err(), "client must not trigger retries");

        let op_retry = adapter
            .retry_or_reconcile(CaseDeliveryRetryRequestWire {
                org_id: String::from("acme"),
                case_id: String::from(case_id),
                binding_id: target_row.binding_id.clone(),
                effect_seq: target_row.event_seq,
                effect_index: target_row.effect_index,
                action: CaseDeliveryActionWire::RetryFailed,
                viewer_role: String::from("operator"),
                remote_message_id: None,
            })
            .await
            .expect("operator retry succeeds");
        assert!(op_retry.ok);
        assert_eq!(dc_recovered.deliveries().len(), 1);
        assert_eq!(
            dc_recovered.deliveries()[0].message_id,
            target_row.message_id
        );
        assert!(
            tg_after.deliveries().is_empty(),
            "retrying failed Discord binding must not re-deliver healthy channels"
        );
    }
}
