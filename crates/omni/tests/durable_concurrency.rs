//! Concurrent dispatch through independent runtimes sharing a durable host.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use relega_core::messaging::DeliveryPolicy;
use relega_omni::{
    ChannelPeer, OmniActor, OmniCtx, OmniError, OmniEvent, OmniFuture, OmniPushSink, OmniReply,
    OmniRuntime, PushDeliveryStatus,
};
use relega_storage::{
    AdmitRequest, DurableError, DurableHost, DynDurableHost, FaultSchedule, FaultyStore,
    KeyValueStore, MemoryDurableHost, MemoryStore,
};
use tokio::sync::Notify;

#[derive(Default)]
struct Counter {
    started: Notify,
    resume: Notify,
}

impl OmniActor for Counter {
    type State = u64;
    type Deps = ();

    fn deps(&self) -> Arc<()> {
        Arc::new(())
    }

    async fn handle(&self, state: &mut u64, ctx: &OmniCtx<()>, event: OmniEvent) {
        if matches!(event, OmniEvent::Text { text } if text == "pause") {
            self.started.notify_one();
            self.resume.notified().await;
        }
        *state += 1;
        ctx.reply(state.to_string());
    }
}

#[tokio::test]
async fn stale_omni_turn_must_not_overwrite_another_runtime() {
    let host = DynDurableHost::new(MemoryDurableHost::default());
    let cache_a = MemoryStore::default();
    let a = OmniRuntime::new(Counter::default(), cache_a.clone()).with_durable_host(
        host.clone(),
        "A",
        1,
    );
    let b = OmniRuntime::new(Counter::default(), MemoryStore::default()).with_durable_host(
        host.clone(),
        "B",
        1,
    );
    let peer = ChannelPeer::web("room", "alice");
    let key = a.resolve_key(&peer).await.expect("resolve peer");
    let address = key.storage_key();

    // A has already loaded zero when B increments the same counter.
    let paused = a.dispatch(peer.clone(), OmniEvent::from_text("pause"), None);
    let other = async {
        a.actor().started.notified().await;
        let result = b
            .dispatch(peer.clone(), OmniEvent::from_text("add"), None)
            .await
            .expect("commit B");
        assert_eq!(result.state, 1);
        a.actor().resume.notify_one();
    };
    let (result, ()) = tokio::join!(paused, other);
    assert!(
        matches!(
            result,
            Err(OmniError::Durable(
                DurableError::SequenceMismatch | DurableError::StaleOwner | DurableError::Conflict
            ))
        ),
        "expected the stale turn to fail, got {result:?}"
    );
    assert_eq!(cache_a.get(&address).await.expect("get A cache"), None);
    assert_eq!(
        host.actor(&address)
            .await
            .expect("load actor")
            .expect("actor exists")
            .revision,
        1
    );
    assert_eq!(
        host.outbox_for(&address).await.expect("read outbox").len(),
        1
    );
    assert!(
        host.peek_head(&address)
            .await
            .expect("check inbox")
            .is_none()
    );

    // Only an explicit retry can safely run the application handler again.
    let retry = a
        .dispatch(peer, OmniEvent::from_text("add"), None)
        .await
        .expect("retry A");
    assert_eq!(retry.state, 2);
    assert_eq!(b.load_state(&key).await.expect("read final state"), 2);
}

#[tokio::test]
async fn failed_kv_mirror_does_not_fail_a_committed_omni_turn() {
    let host = DynDurableHost::new(MemoryDurableHost::default());
    let cache = FaultyStore::new(MemoryStore::default(), FaultSchedule::default());
    let runtime =
        OmniRuntime::new(Counter::default(), cache.clone()).with_durable_host(host, "A", 1);
    let peer = ChannelPeer::web("room", "alice");
    let paused = runtime.dispatch(peer, OmniEvent::from_text("pause"), None);
    let fail_mirror = async {
        runtime.actor().started.notified().await;
        cache.set_schedule(FaultSchedule {
            fail_all: true,
            ..FaultSchedule::default()
        });
        runtime.actor().resume.notify_one();
    };
    let (result, ()) = tokio::join!(paused, fail_mirror);
    let key = result.expect("durable turn committed").key;
    assert_eq!(
        runtime.load_state(&key).await.expect("read durable state"),
        1
    );
    assert_eq!(
        cache
            .inner()
            .get(&key.storage_key())
            .await
            .expect("read cache"),
        None
    );
}

fn pending_turn(address: &str) -> AdmitRequest {
    AdmitRequest {
        address: address.to_owned(),
        receipt_key: format!("omni:{address}:0:1"),
        codec: String::from("relega.omni.turn.v2"),
        payload: Vec::new(),
        policy: DeliveryPolicy::AtLeastOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 512,
    }
}

#[tokio::test]
async fn restart_reuses_legacy_omni_inbox_head() {
    let host = DynDurableHost::new(MemoryDurableHost::default());
    let runtime = OmniRuntime::new(Counter::default(), MemoryStore::default()).with_durable_host(
        host.clone(),
        "new",
        1,
    );
    let peer = ChannelPeer::web("room", "alice");
    let address = runtime
        .resolve_key(&peer)
        .await
        .expect("resolve")
        .storage_key();
    host.claim_owner(&address, "old", 1)
        .await
        .expect("old owner");
    host.admit(&pending_turn(&address))
        .await
        .expect("legacy Tx1");

    for expected in [1, 2] {
        let turn = runtime
            .dispatch(peer.clone(), OmniEvent::from_text("add"), None)
            .await
            .expect("dispatch after restart");
        assert_eq!(turn.state, expected);
        assert!(host.peek_head(&address).await.expect("head").is_none());
    }
    assert_eq!(host.outbox_for(&address).await.expect("effects").len(), 2);

    // A delayed contender can reserve an older revision once its receipt
    // has expired. Its empty slot must not block a fresh decision.
    let mut late = pending_turn(&address);
    late.receipt_key = format!("omni:{address}:0");
    host.admit(&late).await.expect("late reservation");
    let turn = runtime
        .dispatch(peer, OmniEvent::from_text("add"), None)
        .await
        .expect("commit with a stale reservation");
    assert_eq!(turn.state, 3);
    assert!(host.peek_head(&address).await.expect("head").is_none());
}

#[tokio::test]
async fn omni_does_not_consume_or_queue_behind_foreign_inbox_head() {
    let host = DynDurableHost::new(MemoryDurableHost::default());
    let runtime = OmniRuntime::new(Counter::default(), MemoryStore::default()).with_durable_host(
        host.clone(),
        "A",
        1,
    );
    let peer = ChannelPeer::web("room", "alice");
    let address = runtime
        .resolve_key(&peer)
        .await
        .expect("resolve")
        .storage_key();
    let mut request = pending_turn(&address);
    request.codec = String::from("foreign");
    request.payload = vec![42];
    host.admit(&request).await.expect("admit foreign command");
    let result = runtime
        .dispatch(peer, OmniEvent::from_text("add"), None)
        .await;
    assert!(matches!(result, Err(OmniError::Durable(_))));
    let head = host
        .peek_head(&address)
        .await
        .expect("head")
        .expect("foreign command");
    assert_eq!(head.payload, request.payload);
    assert!(
        host.receipt(&format!("omni:{address}:0"))
            .await
            .expect("receipt")
            .is_none()
    );
}

// ============================================================================
// M04, M05, M06: SupportCase RBAC, Atomic DurableHost Outbox Commit, and
// Origin/Copy/Reply/Echo/Crash-Unknown Ledger
// ============================================================================

#[derive(Default)]
struct RecordingSupportSink {
    sent: Mutex<Vec<(ChannelPeer, Vec<OmniReply>)>>,
    next_id: AtomicU64,
    prefix: &'static str,
}

impl RecordingSupportSink {
    fn new(prefix: &'static str) -> Self {
        Self {
            sent: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(1),
            prefix,
        }
    }

    fn sent(&self) -> Vec<(ChannelPeer, Vec<OmniReply>)> {
        self.sent.lock().expect("lock").clone()
    }
}

impl OmniPushSink for RecordingSupportSink {
    fn deliver_push<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, Result<(), String>> {
        self.sent
            .lock()
            .expect("lock")
            .push((peer.clone(), replies.to_vec()));
        Box::pin(async { Ok(()) })
    }

    fn deliver_push_receipt<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, PushDeliveryStatus> {
        self.sent
            .lock()
            .expect("lock")
            .push((peer.clone(), replies.to_vec()));
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let remote_id = format!("{}-{id}", self.prefix);
        let thread_id = peer.thread_id.clone();
        Box::pin(async move {
            PushDeliveryStatus::Delivered {
                remote_message_id: Some(remote_id),
                remote_thread_id: thread_id,
            }
        })
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "seeds synthetic M01 organization participants and multi-channel bindings for tests"
)]
async fn seed_acme_support_case(
    case_host: &relega_omni::SupportCaseHost,
) -> (relega_omni::OrganizationId, relega_omni::OmniKey) {
    use relega_omni::{
        BindingVisibility, CaseParticipant, ChannelId, ChatBinding, IntegrationId, OmniKey,
        OrganizationId, ParticipantAccess, ParticipantRole, SupportCommand, ThreadKey,
    };

    let org = OrganizationId::try_new("org:acme").expect("org");
    let case_key = OmniKey::shared_case("org:acme", "case-101");

    let _ = case_host
        .submit(
            &case_key,
            "open-1",
            SupportCommand::OpenCase {
                org_id: org.clone(),
                case_id: String::from("case-101"),
                client_account_id: String::from("acct:nora"),
                subject: String::from("Invoice export stalled"),
            },
        )
        .await
        .expect("open case");

    for (cmd_id, account_id, role) in [
        ("part-ivan", "acct:ivan", ParticipantRole::Operator),
        ("part-olga", "acct:olga", ParticipantRole::Operator),
        ("part-sara", "acct:sara", ParticipantRole::Engineer),
    ] {
        let _ = case_host
            .submit(
                &case_key,
                cmd_id,
                SupportCommand::UpsertParticipant {
                    org_id: org.clone(),
                    participant: CaseParticipant {
                        org_id: org.clone(),
                        case_id: String::from("case-101"),
                        account_id: String::from(account_id),
                        role,
                        access: ParticipantAccess::Active,
                    },
                },
            )
            .await
            .expect("upsert participant");
    }

    for (cmd_id, binding) in [
        (
            "bind-tg",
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
            "bind-web",
            ChatBinding {
                binding_id: String::from("bind:web-nora"),
                org_id: org.clone(),
                integration_id: IntegrationId::try_new("int:web-acme").expect("int"),
                channel: ChannelId::WEB,
                thread: ThreadKey::root("case-101"),
                visibility: BindingVisibility::ExternalClient,
                owner_account_id: Some(String::from("acct:nora")),
                active: true,
            },
        ),
        (
            "bind-slack-triage",
            ChatBinding {
                binding_id: String::from("bind:slack-triage"),
                org_id: org.clone(),
                integration_id: IntegrationId::try_new("int:slack-acme").expect("int"),
                channel: ChannelId::SLACK,
                thread: ThreadKey::threaded("C-triage", "ts-1001"),
                visibility: BindingVisibility::InternalStaff,
                owner_account_id: Some(String::from("acct:ivan")),
                active: true,
            },
        ),
        (
            "bind-slack-esc",
            ChatBinding {
                binding_id: String::from("bind:slack-esc"),
                org_id: org.clone(),
                integration_id: IntegrationId::try_new("int:slack-acme").expect("int"),
                channel: ChannelId::SLACK,
                thread: ThreadKey::threaded("C-esc", "ts-2002"),
                visibility: BindingVisibility::InternalStaff,
                owner_account_id: Some(String::from("acct:sara")),
                active: true,
            },
        ),
    ] {
        let _ = case_host
            .submit(
                &case_key,
                cmd_id,
                SupportCommand::AttachBinding {
                    org_id: org.clone(),
                    binding,
                },
            )
            .await
            .expect("attach binding");
    }

    (org, case_key)
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end M04 verification covering concurrent assign, RBAC, and audience isolation"
)]
async fn m04_support_case_concurrent_assign_rbac_and_zero_external_jobs_for_internal_note() {
    use relega_omni::{
        OrganizationId, ParticipantRole, SupportCaseHost, SupportCommand, SupportRejection,
        SupportSubmitOutcome,
    };

    let host = DynDurableHost::new(MemoryDurableHost::default());
    let case_host = SupportCaseHost::new(host, "node-a", 1);
    let (org, case_key) = seed_acme_support_case(&case_host).await;

    // 1. Two concurrent Assign commands: strictly one wins, the other gets AlreadyAssigned.
    let assign_ivan = case_host.submit(
        &case_key,
        "assign-ivan",
        SupportCommand::Assign {
            org_id: org.clone(),
            actor_account_id: String::from("acct:ivan"),
            assignee_account_id: String::from("acct:ivan"),
            expected_version: None,
        },
    );
    let assign_olga = case_host.submit(
        &case_key,
        "assign-olga",
        SupportCommand::Assign {
            org_id: org.clone(),
            actor_account_id: String::from("acct:olga"),
            assignee_account_id: String::from("acct:olga"),
            expected_version: None,
        },
    );
    let (res_ivan, res_olga) = tokio::join!(assign_ivan, assign_olga);
    let outcomes = [res_ivan.expect("ivan"), res_olga.expect("olga")];
    let committed_count = outcomes
        .iter()
        .filter(|o| matches!(o, SupportSubmitOutcome::Committed { .. }))
        .count();
    let already_assigned_count = outcomes
        .iter()
        .filter(|o| {
            matches!(
                o,
                SupportSubmitOutcome::Rejected {
                    rejection: SupportRejection::AlreadyAssigned { .. },
                    ..
                }
            )
        })
        .count();
    assert_eq!(committed_count, 1, "exactly one Assign must win");
    assert_eq!(already_assigned_count, 1, "losing Assign must be rejected");

    // 2. Wrong roles and cross-organization commands are rejected with zero outbox jobs.
    let client_note = case_host
        .submit(
            &case_key,
            "bad-client-note",
            SupportCommand::PostInternalNote {
                org_id: org.clone(),
                actor_account_id: String::from("acct:nora"),
                message_id: String::from("msg-forbid-1"),
                text: String::from("client cannot write internal notes"),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("submit");
    assert!(matches!(
        client_note,
        SupportSubmitOutcome::Rejected {
            rejection: SupportRejection::ForbiddenRole {
                role: ParticipantRole::Client,
                ..
            },
            ..
        }
    ));

    let eng_revoke = case_host
        .submit(
            &case_key,
            "bad-eng-revoke",
            SupportCommand::RevokeParticipant {
                org_id: org.clone(),
                actor_account_id: String::from("acct:sara"),
                target_account_id: String::from("acct:ivan"),
            },
        )
        .await
        .expect("submit");
    assert!(matches!(
        eng_revoke,
        SupportSubmitOutcome::Rejected {
            rejection: SupportRejection::ForbiddenRole {
                role: ParticipantRole::Engineer,
                ..
            },
            ..
        }
    ));

    let other_org = OrganizationId::try_new("org:beta").expect("beta");
    let cross_org = case_host
        .submit(
            &case_key,
            "bad-cross-org",
            SupportCommand::PostPublicReply {
                org_id: other_org,
                actor_account_id: String::from("acct:ivan"),
                message_id: String::from("msg-cross-org"),
                text: String::from("cross tenant probe"),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("submit");
    assert!(matches!(
        cross_org,
        SupportSubmitOutcome::Rejected {
            rejection: SupportRejection::OrganizationMismatch { .. },
            ..
        }
    ));
    assert!(
        case_host
            .outbox_jobs(&case_key)
            .await
            .expect("outbox")
            .is_empty(),
        "rejected commands must emit zero outbox jobs"
    );

    // 3. Internal note emits jobs ONLY for InternalStaff bindings; secret text never enters
    // any external client binding's outbox jobs.
    let secret_body = "INTERNAL_ONLY: check worker shard 3 queue before replying";
    let note_outcome = case_host
        .submit(
            &case_key,
            "note-1",
            SupportCommand::PostInternalNote {
                org_id: org.clone(),
                actor_account_id: String::from("acct:ivan"),
                message_id: String::from("msg-2"),
                text: String::from(secret_body),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("internal note");
    assert!(matches!(
        note_outcome,
        SupportSubmitOutcome::Committed { queued_jobs: 2, .. }
    ));

    let outbox = case_host.outbox_jobs(&case_key).await.expect("outbox");
    assert_eq!(outbox.len(), 2);
    for (rec, job) in &outbox {
        assert_ne!(job.binding_id, "bind:tg-nora");
        assert_ne!(job.binding_id, "bind:web-nora");
        assert_eq!(
            job.visibility,
            relega_omni::BindingVisibility::InternalStaff
        );
        assert!(
            !rec.target.contains("tg-nora") && !rec.target.contains("web-nora"),
            "external client binding must never appear in internal note outbox: {}",
            rec.target
        );
    }

    let loaded = case_host.load_case(&case_key).await.expect("load");
    assert!(
        loaded.visible_messages_for("acct:nora").is_empty(),
        "client must not see internal notes"
    );
    assert_eq!(loaded.visible_messages_for("acct:ivan").len(), 1);
    assert_eq!(loaded.visible_messages_for("acct:sara").len(), 1);
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end M05 verification covering crash atomicity, replay dedup, and worker racing"
)]
async fn m05_atomic_commit_all_or_none_replay_dedup_and_no_double_send_between_direct_and_worker() {
    use relega_omni::{
        ChannelId, SupportCaseHost, SupportCommand, SupportDeliveryWorker, SupportHostError,
        SupportSubmitOutcome,
    };

    let host = DynDurableHost::new(MemoryDurableHost::default());
    let case_host = SupportCaseHost::new(host.clone(), "node-a", 1);
    let (org, case_key) = seed_acme_support_case(&case_host).await;
    let tg_sink = Arc::new(RecordingSupportSink::new("tg"));
    let web_sink = Arc::new(RecordingSupportSink::new("web"));
    let slack_sink = Arc::new(RecordingSupportSink::new("slack"));

    let worker = SupportDeliveryWorker::new(case_host.clone());
    worker.register_channel_sink(ChannelId::TELEGRAM, tg_sink.clone());
    worker.register_channel_sink(ChannelId::WEB, web_sink.clone());
    worker.register_channel_sink(ChannelId::SLACK, slack_sink.clone());

    let pre_version = case_host.load_case(&case_key).await.expect("load").version;

    // 1. Simulated crash right before DurableHost::complete_turn -> 0 jobs, unchanged version.
    let public_cmd = SupportCommand::PostPublicReply {
        org_id: org.clone(),
        actor_account_id: String::from("acct:nora"),
        message_id: String::from("msg-1"),
        text: String::from("Monthly CSV export stopped at 40%."),
        in_reply_to: None,
        reply_to_remote: None,
        origin_binding_id: Some(String::from("bind:tg-nora")),
        origin_remote: None,
        remote_event_id: None,
    };
    let crashed = case_host
        .submit_with_before_commit_hook(&case_key, "cmd-msg-1", public_cmd.clone(), || false)
        .await;
    assert!(matches!(
        crashed,
        Err(SupportHostError::SimulatedCrashBeforeCommit)
    ));
    assert_eq!(
        case_host.load_case(&case_key).await.expect("load").version,
        pre_version,
        "failed commit must not advance case version"
    );
    assert!(
        case_host
            .outbox_jobs(&case_key)
            .await
            .expect("outbox")
            .is_empty(),
        "crash before commit must leave 0 outbox jobs (all-or-none)"
    );

    // 2. Retrying the admitted command commits history + version + ALL 3 target jobs atomically
    // with ZERO network sends during submit.
    let committed = case_host
        .submit(&case_key, "cmd-msg-1", public_cmd.clone())
        .await
        .expect("commit after recovery");
    assert!(matches!(
        committed,
        SupportSubmitOutcome::Committed {
            queued_jobs: 3,
            duplicate: false,
            ..
        }
    ));
    assert_eq!(
        case_host
            .outbox_jobs(&case_key)
            .await
            .expect("outbox")
            .len(),
        3,
        "all 3 non-origin eligible bindings must appear together in one commit"
    );
    assert!(
        tg_sink.sent().is_empty() && web_sink.sent().is_empty() && slack_sink.sent().is_empty(),
        "commit must stay strictly separated from network delivery"
    );

    // 3. Replaying the exact same command_id adds 0 jobs and returns duplicate = true.
    let replay = case_host
        .submit(&case_key, "cmd-msg-1", public_cmd)
        .await
        .expect("replay");
    assert!(matches!(
        replay,
        SupportSubmitOutcome::Committed {
            queued_jobs: 3,
            duplicate: true,
            ..
        }
    ));
    assert_eq!(
        case_host
            .outbox_jobs(&case_key)
            .await
            .expect("outbox")
            .len(),
        3,
        "replay must never append duplicate outbox jobs"
    );

    // 4. Direct delivery calls racing with a background worker loop must NEVER double-send.
    let direct_worker = worker.clone();
    let bg_worker = worker.clone();
    let direct_key = case_key.clone();
    let bg_key = case_key.clone();
    let (direct_res, bg_res) = tokio::join!(
        async move {
            let mut count = 0usize;
            for _ in 0..4 {
                if matches!(
                    direct_worker
                        .deliver_next(&direct_key)
                        .await
                        .expect("direct"),
                    relega_omni::DeliveryStepOutcome::Delivered { .. }
                ) {
                    count += 1;
                }
            }
            count
        },
        async move {
            let mut count = 0usize;
            for _ in 0..4 {
                if matches!(
                    bg_worker.deliver_next(&bg_key).await.expect("bg"),
                    relega_omni::DeliveryStepOutcome::Delivered { .. }
                ) {
                    count += 1;
                }
            }
            count
        }
    );
    assert_eq!(direct_res + bg_res, 3, "each of 3 jobs delivered once");
    assert_eq!(web_sink.sent().len(), 1);
    assert_eq!(slack_sink.sent().len(), 2);
    assert_eq!(tg_sink.sent().len(), 0, "origin binding excluded");
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end M06 verification covering cross-channel replies, echo, crash-unknown, and restart replay"
)]
async fn m06_origin_copy_reply_mapping_echo_suppression_restart_replay_crash_unknown_and_independent_integrations()
 {
    use relega_omni::{
        BindingVisibility, ChannelId, ChatBinding, CopySyncStatus, DeliveryStepOutcome,
        IntegrationId, OmniReply, ReconcileDeliveryAction, RemoteMessageRef, SupportCaseHost,
        SupportCommand, SupportDeliveryMeta, SupportDeliveryWorker, SupportRejection,
        SupportSubmitOutcome, ThreadKey,
    };
    use relega_storage::EffectStatus;

    let host = DynDurableHost::new(MemoryDurableHost::default());
    let case_host = SupportCaseHost::new(host.clone(), "node-a", 1);
    let (org, case_key) = seed_acme_support_case(&case_host).await;

    // Add a second distinct Slack integration reusing the same channel/remote ID space.
    let int_slack_acme = IntegrationId::try_new("int:slack-acme").expect("int");
    let int_slack_beta = IntegrationId::try_new("int:slack-beta").expect("int");
    let int_tg_acme = IntegrationId::try_new("int:tg-acme").expect("int");

    let _ = case_host
        .submit(
            &case_key,
            "bind-slack-beta",
            SupportCommand::AttachBinding {
                org_id: org.clone(),
                binding: ChatBinding {
                    binding_id: String::from("bind:slack-beta"),
                    org_id: org.clone(),
                    integration_id: int_slack_beta.clone(),
                    channel: ChannelId::SLACK,
                    thread: ThreadKey::threaded("C-triage", "ts-9009"),
                    visibility: BindingVisibility::InternalStaff,
                    owner_account_id: None,
                    active: true,
                },
            },
        )
        .await
        .expect("attach second slack integration");

    let tg_sink = Arc::new(RecordingSupportSink::new("900"));
    let web_sink = Arc::new(RecordingSupportSink::new("web"));
    let slack_acme_sink = Arc::new(RecordingSupportSink::new("1700"));
    let slack_beta_sink = Arc::new(RecordingSupportSink::new("1700"));

    let worker = SupportDeliveryWorker::new(case_host.clone());
    worker.register_integration_sink(int_tg_acme.clone(), ChannelId::TELEGRAM, tg_sink.clone());
    worker.register_channel_sink(ChannelId::WEB, web_sink.clone());
    worker.register_integration_sink(
        int_slack_acme.clone(),
        ChannelId::SLACK,
        slack_acme_sink.clone(),
    );
    worker.register_integration_sink(
        int_slack_beta.clone(),
        ChannelId::SLACK,
        slack_beta_sink.clone(),
    );

    // 1. Customer opens msg-1 from Telegram with remote_message_id = "5001".
    let origin_tg = RemoteMessageRef {
        integration_id: int_tg_acme.clone(),
        channel: ChannelId::TELEGRAM,
        conversation_id: String::from("9001"),
        thread_id: None,
        remote_message_id: String::from("5001"),
    };
    let _ = case_host
        .submit(
            &case_key,
            "tg-msg-1",
            SupportCommand::PostPublicReply {
                org_id: org.clone(),
                actor_account_id: String::from("acct:nora"),
                message_id: String::from("msg-1"),
                text: String::from("CSV export stalled at 40%"),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: Some(String::from("bind:tg-nora")),
                origin_remote: Some(origin_tg.clone()),
                remote_event_id: Some(String::from("tg-upd-5001")),
            },
        )
        .await
        .expect("msg-1");
    let drained = worker.drain_case(&case_key).await.expect("drain msg-1");
    assert_eq!(drained.len(), 4, "web + 3 slack bindings delivered");

    let loaded = case_host.load_case(&case_key).await.expect("load");
    let slack_acme_copy_id = loaded
        .remote_id_for_binding("msg-1", "bind:slack-triage")
        .expect("slack acme copy ID recorded")
        .to_owned();
    let slack_beta_copy_id = loaded
        .remote_id_for_binding("msg-1", "bind:slack-beta")
        .expect("slack beta copy ID recorded")
        .to_owned();
    // Both integrations returned "1700-1" independently and resolve cleanly under their own key.
    assert_eq!(slack_beta_copy_id, "1700-1");
    assert_eq!(
        loaded.resolve_canonical_message_id(&RemoteMessageRef {
            integration_id: int_slack_acme.clone(),
            channel: ChannelId::SLACK,
            conversation_id: String::from("C-triage"),
            thread_id: Some(String::from("ts-1001")),
            remote_message_id: slack_acme_copy_id.clone(),
        }),
        Some("msg-1")
    );
    assert_eq!(
        loaded.resolve_canonical_message_id(&RemoteMessageRef {
            integration_id: int_slack_beta.clone(),
            channel: ChannelId::SLACK,
            conversation_id: String::from("C-triage"),
            thread_id: Some(String::from("ts-9009")),
            remote_message_id: slack_beta_copy_id,
        }),
        Some("msg-1")
    );

    // 2. Echo of our own outbound Slack copy must NOT create a new event or job.
    let echo = case_host
        .submit(
            &case_key,
            "slack-echo-1",
            SupportCommand::PostPublicReply {
                org_id: org.clone(),
                actor_account_id: String::from("acct:ivan"),
                message_id: String::from("msg-echo"),
                text: String::from("CSV export stalled at 40%"),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: Some(String::from("bind:slack-triage")),
                origin_remote: Some(RemoteMessageRef {
                    integration_id: int_slack_acme.clone(),
                    channel: ChannelId::SLACK,
                    conversation_id: String::from("C-triage"),
                    thread_id: Some(String::from("ts-1001")),
                    remote_message_id: slack_acme_copy_id.clone(),
                }),
                remote_event_id: Some(String::from("slack-ev-echo")),
            },
        )
        .await
        .expect("echo submit");
    assert!(matches!(
        echo,
        SupportSubmitOutcome::Rejected {
            rejection: SupportRejection::EchoIgnored { .. },
            ..
        }
    ));

    // 3. Operator replies in Slack referencing Slack's copy of msg-1 -> Telegram delivery targets
    // msg-1's original Telegram message_id 5001!
    let _ = case_host
        .submit(
            &case_key,
            "slack-reply-1",
            SupportCommand::PostPublicReply {
                org_id: org.clone(),
                actor_account_id: String::from("acct:ivan"),
                message_id: String::from("msg-4"),
                text: String::from("Your CSV export resumed and finishes in 2 minutes."),
                in_reply_to: None,
                reply_to_remote: Some(RemoteMessageRef {
                    integration_id: int_slack_acme.clone(),
                    channel: ChannelId::SLACK,
                    conversation_id: String::from("C-triage"),
                    thread_id: Some(String::from("ts-1001")),
                    remote_message_id: slack_acme_copy_id,
                }),
                origin_binding_id: Some(String::from("bind:slack-triage")),
                origin_remote: Some(RemoteMessageRef {
                    integration_id: int_slack_acme.clone(),
                    channel: ChannelId::SLACK,
                    conversation_id: String::from("C-triage"),
                    thread_id: Some(String::from("ts-1001")),
                    remote_message_id: String::from("1700-reply-4"),
                }),
                remote_event_id: Some(String::from("slack-ev-4")),
            },
        )
        .await
        .expect("slack reply");
    let _ = worker.drain_case(&case_key).await.expect("drain reply");

    let tg_sent = tg_sink.sent();
    assert_eq!(tg_sent.len(), 1, "Telegram must receive operator reply");
    let (_, replies) = &tg_sent[0];
    match &replies[0] {
        OmniReply::Text { options, .. } => {
            assert_eq!(
                options.telegram.reply_to_message_id,
                Some(5001),
                "Slack reply must target Telegram message_id 5001"
            );
            let meta: SupportDeliveryMeta = options.ext();
            assert_eq!(meta.reply_to_remote_message_id.as_deref(), Some("5001"));
        }
        other => panic!("expected text reply, got {other:?}"),
    }

    // 4. Crash between network send and remote-ID persistence -> next worker detects Unknown
    // without blind resend and without fabricating a remote ID, until reconciled!
    let _ = case_host
        .submit(
            &case_key,
            "slack-msg-6",
            SupportCommand::PostPublicReply {
                org_id: org.clone(),
                actor_account_id: String::from("acct:ivan"),
                message_id: String::from("msg-6"),
                text: String::from("Export complete."),
                in_reply_to: Some(String::from("msg-1")),
                reply_to_remote: None,
                origin_binding_id: Some(String::from("bind:slack-triage")),
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("msg-6");

    // Drive jobs until the Telegram job (bind:tg-nora) is sent, then simulate crash after send!
    let mut crashed_effect = None;
    for _ in 0..8 {
        let step = worker
            .deliver_next_with_after_send_hook(&case_key, |job, _| job.binding_id != "bind:tg-nora")
            .await
            .expect("step");
        if let DeliveryStepOutcome::SimulatedCrashAfterSend { effect_id, .. } = step {
            crashed_effect = Some(effect_id);
            break;
        }
    }
    let effect_id = crashed_effect.expect("expected simulated crash on Telegram send");
    assert_eq!(tg_sink.sent().len(), 2, "Telegram received msg-6 once");

    // Simulate process restart with a fresh SupportCaseHost + SupportDeliveryWorker on same host.
    let restarted_host = SupportCaseHost::new(host.clone(), "node-b", 2);
    let restarted_worker = SupportDeliveryWorker::new(restarted_host.clone());
    restarted_worker.register_integration_sink(
        int_tg_acme.clone(),
        ChannelId::TELEGRAM,
        tg_sink.clone(),
    );

    let after_restart = restarted_worker
        .deliver_next(&case_key)
        .await
        .expect("recovery check");
    assert!(matches!(
        after_restart,
        DeliveryStepOutcome::BlockedByUnknown {
            effect_id: ref id,
            ..
        } if id == &effect_id
    ));
    assert_eq!(
        tg_sink.sent().len(),
        2,
        "Unknown effect must NOT be blindly resent after restart"
    );
    let case_unknown = restarted_host.load_case(&case_key).await.expect("load");
    let tg_copy = case_unknown
        .copies
        .get(&(String::from("msg-6"), String::from("bind:tg-nora")))
        .expect("copy exists");
    assert_eq!(tg_copy.status, CopySyncStatus::Unknown);
    assert_eq!(
        tg_copy.remote_message_id, None,
        "Unknown copy must never fabricate a remote ID"
    );

    // Explicit reconciliation restores Delivered with the confirmed remote ID.
    let reconciled = restarted_worker
        .reconcile_delivery(
            &case_key,
            &effect_id,
            ReconcileDeliveryAction::ConfirmDelivered {
                remote_message_id: Some(String::from("900-confirmed")),
                remote_thread_id: None,
            },
            true,
        )
        .await
        .expect("reconcile");
    assert_eq!(reconciled, EffectStatus::Delivered);
    let case_reconciled = restarted_host.load_case(&case_key).await.expect("load");
    assert_eq!(
        case_reconciled.remote_id_for_binding("msg-6", "bind:tg-nora"),
        Some("900-confirmed")
    );

    // 5. Post-restart inbound replay of original Telegram webhook event_id with a NEW command_id
    // is caught via persisted seen_remote_events / remote_index!
    let post_restart_replay = restarted_host
        .submit(
            &case_key,
            "new-cmd-id-after-restart",
            SupportCommand::PostPublicReply {
                org_id: org,
                actor_account_id: String::from("acct:nora"),
                message_id: String::from("msg-1-dup"),
                text: String::from("CSV export stalled at 40%"),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: Some(String::from("bind:tg-nora")),
                origin_remote: Some(origin_tg),
                remote_event_id: Some(String::from("tg-upd-5001")),
            },
        )
        .await
        .expect("post-restart replay");
    assert!(matches!(
        post_restart_replay,
        SupportSubmitOutcome::Rejected {
            rejection: SupportRejection::EchoIgnored { .. }
                | SupportRejection::DuplicateRemoteEvent { .. },
            ..
        }
    ));
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end M18 legacy support case evolution, rollback, thread-preservation, and unknown-schema fail-closed verification"
)]
async fn m18_support_case_history_evolution_thread_preservation_rollback_and_unknown_format_rejection()
 {
    use relega_omni::{
        BindingVisibility, ChannelId, ChatBinding, IntegrationId, OmniKey, SupportCase,
        SupportCaseHost, SupportCommand, SupportDeliveryWorker, SupportHostError, ThreadKey,
    };
    use relega_storage::{TurnCommit, TurnCommitKind};
    use serde_json::Value;

    const LEGACY_EXPORT_JSON: &str =
        include_str!("../../../docs/architecture/fixtures/incident-export-v04-legacy.json");
    let legacy_fixture: Value =
        serde_json::from_str(LEGACY_EXPORT_JSON).expect("parse legacy 0.4.0 support fixture");
    let expected_slack_thread = legacy_fixture["expected_slack_thread_id"]
        .as_str()
        .expect("slack thread");
    let expected_discord_thread = legacy_fixture["expected_discord_thread_id"]
        .as_str()
        .expect("discord thread");

    // 1. Seed a persisted 0.4.0-era support case with prior message versions (edit history),
    //    external thread IDs (Slack + Discord), an internal note, and an UNPROCESSED outbox queue.
    let mem_host = MemoryDurableHost::default();
    let host = DynDurableHost::new(mem_host.clone());
    let old_build_host = SupportCaseHost::new(host.clone(), "v04-node", 1);
    let (org, case_key) = seed_acme_support_case(&old_build_host).await;

    let int_slack_legacy = IntegrationId::try_new("int:slack-legacy").expect("int");
    let int_discord_legacy = IntegrationId::try_new("int:discord-legacy").expect("int");
    for (cmd_id, binding_id, int_id, ch, conv, thread, vis) in [
        (
            "m18-bind-slack",
            "bind:slack-legacy",
            int_slack_legacy.clone(),
            ChannelId::SLACK,
            "C-legacy",
            expected_slack_thread,
            BindingVisibility::InternalStaff,
        ),
        (
            "m18-bind-discord",
            "bind:discord-legacy",
            int_discord_legacy.clone(),
            ChannelId::DISCORD,
            "D-legacy",
            expected_discord_thread,
            BindingVisibility::ExternalClient,
        ),
    ] {
        let _ = old_build_host
            .submit(
                &case_key,
                cmd_id,
                SupportCommand::AttachBinding {
                    org_id: org.clone(),
                    binding: ChatBinding {
                        binding_id: String::from(binding_id),
                        org_id: org.clone(),
                        integration_id: int_id,
                        channel: ch,
                        thread: ThreadKey::threaded(conv, thread),
                        visibility: vis,
                        owner_account_id: None,
                        active: true,
                    },
                },
            )
            .await
            .expect("attach legacy threaded binding");
    }

    // Customer posts message, edits it (creating v1 -> v2 message version history), staff posts
    // an internal note, and operator posts a public reply — ALL left pending in the outbox!
    let _ = old_build_host
        .submit(
            &case_key,
            "m18-msg-1",
            SupportCommand::PostPublicReply {
                org_id: org.clone(),
                actor_account_id: String::from("acct:nora"),
                message_id: String::from("msg-legacy-1"),
                text: String::from("Initial CSV export report"),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: Some(String::from("bind:tg-nora")),
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("customer msg");
    let _ = old_build_host
        .submit(
            &case_key,
            "m18-edit-1",
            SupportCommand::EditMessage {
                org_id: org.clone(),
                actor_account_id: String::from("acct:nora"),
                message_id: String::from("msg-legacy-1"),
                expected_version: 1,
                new_text: String::from("Initial CSV export report (edited with row count)"),
                requested_visibility: None,
            },
        )
        .await
        .expect("edit msg");
    let _ = old_build_host
        .submit(
            &case_key,
            "m18-note-1",
            SupportCommand::PostInternalNote {
                org_id: org.clone(),
                actor_account_id: String::from("acct:ivan"),
                message_id: String::from("note-legacy-1"),
                text: String::from("Internal: check billing tier before refund"),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("internal note");
    let _ = old_build_host
        .submit(
            &case_key,
            "m18-reply-1",
            SupportCommand::PostPublicReply {
                org_id: org.clone(),
                actor_account_id: String::from("acct:ivan"),
                message_id: String::from("msg-legacy-2"),
                text: String::from("We fixed the CSV export worker for your workspace."),
                in_reply_to: Some(String::from("msg-legacy-1")),
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("operator reply");

    // 2. Capture pre-upgrade rollback snapshot BEFORE opening on the upgraded version!
    let rollback_snapshot = mem_host.export_durable_snapshot();
    assert!(
        !old_build_host
            .outbox_jobs(&case_key)
            .await
            .expect("pending outbox")
            .is_empty(),
        "legacy case must have unprocessed outbox jobs prior to upgrade"
    );

    // 3. Open the exact persisted state on the upgraded 0.5.0 SupportCaseHost & verify rollback
    //    before any new write preserves exact snapshot parity.
    let upgraded_host = SupportCaseHost::new(host.clone(), "v05-node", 2);
    let loaded_before_write: SupportCase = upgraded_host
        .load_case(&case_key)
        .await
        .expect("load legacy case on upgraded build");
    let edited_msg = loaded_before_write
        .messages
        .iter()
        .find(|m| m.message_id == "msg-legacy-1")
        .expect("edited message present");
    assert_eq!(edited_msg.version, 2);
    assert_eq!(
        edited_msg.text,
        legacy_fixture["expected_edited_text"]
            .as_str()
            .expect("edited text")
    );
    assert_eq!(
        loaded_before_write.messages.len(),
        usize::try_from(
            legacy_fixture["expected_final_messages"]
                .as_u64()
                .expect("count")
        )
        .expect("usize")
    );

    // Rollback check prior to any new write: restoring into a fresh v0.4 host matches 100%!
    let rolled_back_host = MemoryDurableHost::default();
    let _ = rolled_back_host
        .import_durable_snapshot(&rollback_snapshot)
        .expect("rollback import");
    assert!(
        rollback_snapshot
            .compare_parity(&rolled_back_host.export_durable_snapshot())
            .matches,
        "rollback before new write must achieve 100% parity"
    );

    // 4. Drain unprocessed legacy outbox jobs -> verify old replies target their EXACT original
    //    threads (Slack & Discord) and internal notes NEVER leak to external client bindings!
    let tg_sink = Arc::new(RecordingSupportSink::new("tg"));
    let web_sink = Arc::new(RecordingSupportSink::new("web"));
    let slack_sink = Arc::new(RecordingSupportSink::new("sl"));
    let discord_sink = Arc::new(RecordingSupportSink::new("dc"));
    let worker = SupportDeliveryWorker::new(upgraded_host.clone());
    worker.register_channel_sink(ChannelId::TELEGRAM, tg_sink.clone());
    worker.register_channel_sink(ChannelId::WEB, web_sink.clone());
    worker.register_channel_sink(ChannelId::SLACK, slack_sink.clone());
    worker.register_channel_sink(ChannelId::DISCORD, discord_sink.clone());

    let drained = worker
        .drain_case(&case_key)
        .await
        .expect("drain legacy queue");
    assert!(!drained.is_empty());

    let slack_sent = slack_sink.sent();
    assert!(
        slack_sent
            .iter()
            .any(|(peer, _)| peer.thread_id.as_deref() == Some(expected_slack_thread)),
        "legacy Slack deliveries must address original thread_id {expected_slack_thread}"
    );
    let discord_sent = discord_sink.sent();
    assert!(
        discord_sent
            .iter()
            .any(|(peer, _)| peer.thread_id.as_deref() == Some(expected_discord_thread)),
        "legacy Discord deliveries must address original thread_id {expected_discord_thread}"
    );
    for (label, deliveries) in [
        ("telegram", tg_sink.sent()),
        ("web", web_sink.sent()),
        ("discord", discord_sent),
    ] {
        for (_, replies) in deliveries {
            assert!(
                !replies
                    .iter()
                    .any(|r| format!("{r:?}").contains("check billing tier")),
                "internal note leaked to external client channel {label}!"
            );
        }
    }

    // 5. Unknown future schema version MUST be rejected BEFORE any mutation!
    let future_key = OmniKey::shared_case(org.as_str(), "future-99");
    let future_addr = future_key.storage_key();
    let _ = mem_host
        .claim_owner(&future_addr, "v99-node", 1)
        .expect("claim");
    let admit = mem_host
        .admit(&AdmitRequest {
            address: future_addr.clone(),
            receipt_key: String::from("seed-future-99"),
            codec: String::from("seed"),
            payload: Vec::new(),
            policy: DeliveryPolicy::AtLeastOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .expect("admit future");
    let seq = match admit {
        relega_storage::AdmitOutcome::Accepted { seq, .. }
        | relega_storage::AdmitOutcome::Duplicate { seq, .. } => seq,
    };
    let future_bytes = br#"{"schema":99,"future_only":true}"#.to_vec();
    let _ = mem_host
        .complete_turn(TurnCommit {
            address: future_addr.clone(),
            expected_seq: seq,
            expected_revision: 0,
            owner_id: String::from("v99-node"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 99,
                next_snapshot: future_bytes.clone(),
                cached_reply: None,
                operation_key: None,
                facts: Vec::new(),
                effects: Vec::new(),
            },
            receipt_ttl: None,
        })
        .expect("commit future schema");

    let load_err = upgraded_host
        .load_case(&future_key)
        .await
        .expect_err("unknown future schema must fail closed on load");
    assert!(matches!(
        load_err,
        SupportHostError::UnsupportedSchemaVersion {
            found: 99,
            max_supported: 1
        }
    ));

    let submit_err = upgraded_host
        .submit(
            &future_key,
            "m18-future-write",
            SupportCommand::CloseCase {
                org_id: org,
                actor_account_id: String::from("acct:ivan"),
            },
        )
        .await
        .expect_err("unknown future schema must fail closed BEFORE mutating state");
    assert!(matches!(
        submit_err,
        SupportHostError::UnsupportedSchemaVersion {
            found: 99,
            max_supported: 1
        }
    ));
    let actor_after = mem_host.actor(&future_addr).expect("actor intact");
    assert_eq!(actor_after.revision, 1, "revision must not change");
    assert_eq!(
        actor_after.snapshot, future_bytes,
        "snapshot must not change"
    );
    assert!(
        mem_host.peek_head(&future_addr).is_none(),
        "rejected future schema must not enqueue inbox work"
    );
}
