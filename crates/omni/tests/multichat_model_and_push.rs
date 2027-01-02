//! Stage 1 M02 & M03 verification:
//! - M02: separates target selection from per-recipient delivery outcomes, continues to target #3
//!   when target #2 fails, distinguishes `NoSender` / `Queued` / `Delivered` / `Failed` / `Unknown`,
//!   and preserves legacy `OmniPushSink` adapters without fabricating fake remote message IDs.
//! - M03: separates `Account`, `Case`, `Participant`, `ChatBinding`, and `MessageCopy` with strict
//!   organization/integration/thread isolation while preserving `/link` (`OmniKey::LinkedAccount`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_omni::{
    AccountRecord, BindingVisibility, CaseParticipant, ChannelId, ChannelOptions, ChannelPeer,
    ChannelUserId, ChatBinding, ConversationDirectory, ConversationModelError, CopySyncStatus,
    IntegrationId, MessageCopy, OmniActor, OmniCtx, OmniEvent, OmniFuture, OmniKey, OmniPushSink,
    OmniReply, OmniRichText, OmniRuntime, OrganizationId, ParticipantAccess, ParticipantRole,
    PushDeliveryStatus, PushTarget, ThreadKey,
};
use relega_storage::{DynDurableHost, MemoryDurableHost, MemoryStore};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct DemoState {
    turns: u64,
}

struct DemoActor;

impl OmniActor for DemoActor {
    type State = DemoState;
    type Deps = ();

    fn deps(&self) -> Arc<()> {
        Arc::new(())
    }

    async fn handle(&self, state: &mut Self::State, _ctx: &OmniCtx, _event: OmniEvent) {
        state.turns = state.turns.saturating_add(1);
    }
}

struct LegacyOkSink {
    attempts: Arc<Mutex<Vec<String>>>,
}

impl OmniPushSink for LegacyOkSink {
    fn deliver_push<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        _replies: &'a [OmniReply],
    ) -> OmniFuture<'a, Result<(), String>> {
        self.attempts.lock().expect("lock").push(format!(
            "{}:{}",
            peer.channel(),
            peer.conversation_id
        ));
        Box::pin(async { Ok(()) })
    }
}

struct FailingSink {
    attempts: Arc<Mutex<Vec<String>>>,
}

impl OmniPushSink for FailingSink {
    fn deliver_push<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        _replies: &'a [OmniReply],
    ) -> OmniFuture<'a, Result<(), String>> {
        self.attempts.lock().expect("lock").push(format!(
            "{}:{}",
            peer.channel(),
            peer.conversation_id
        ));
        Box::pin(async { Err(String::from("429 rate limited")) })
    }
}

struct ReceiptSink {
    attempts: Arc<Mutex<Vec<String>>>,
    mode: ReceiptMode,
}

#[derive(Clone, Copy)]
enum ReceiptMode {
    DeliveredWithIds,
    UnknownDrop,
}

impl OmniPushSink for ReceiptSink {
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
        _replies: &'a [OmniReply],
    ) -> OmniFuture<'a, PushDeliveryStatus> {
        self.attempts.lock().expect("lock").push(format!(
            "{}:{}",
            peer.channel(),
            peer.conversation_id
        ));
        let mode = self.mode;
        let conv = peer.conversation_id.clone();
        Box::pin(async move {
            match mode {
                ReceiptMode::DeliveredWithIds => PushDeliveryStatus::Delivered {
                    remote_message_id: Some(format!("msg-{conv}-1")),
                    remote_thread_id: Some(format!("thread-{conv}")),
                },
                ReceiptMode::UnknownDrop => PushDeliveryStatus::Unknown {
                    reason: String::from("TCP reset after HTTP body write"),
                },
            }
        })
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end M02 push delivery matrix covering legacy, failing, receipt, NoSender, Queued, and Unknown outcomes"
)]
async fn m02_push_continues_past_second_failure_and_distinguishes_no_sender_queued_legacy_and_unknown()
 {
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let rt = OmniRuntime::new(DemoActor, MemoryStore::default());
    // Sorted BTreeMap channel order: "discord" (1st), "slack" (2nd, fails), "telegram" (3rd, succeeds).
    rt.register_push_sink(
        ChannelId::DISCORD,
        Arc::new(LegacyOkSink {
            attempts: Arc::clone(&attempts),
        }),
    );
    rt.register_push_sink(
        ChannelId::SLACK,
        Arc::new(FailingSink {
            attempts: Arc::clone(&attempts),
        }),
    );
    rt.register_push_sink(
        ChannelId::TELEGRAM,
        Arc::new(ReceiptSink {
            attempts: Arc::clone(&attempts),
            mode: ReceiptMode::DeliveredWithIds,
        }),
    );

    let key = OmniKey::LinkedAccount(String::from("acc_three_targets"));
    let dc_peer = ChannelPeer::discord(Some(777), 100, 1);
    let slack_peer = ChannelPeer::slack(Some(String::from("T-ACME")), "C-TRIAGE", "U1");
    let tg_peer = ChannelPeer::telegram(9001, 42);
    let web_peer = ChannelPeer::web("room-1", "nora");

    rt.linker().record_peer(&key, &dc_peer).await.expect("dc");
    rt.linker()
        .record_peer(&key, &slack_peer)
        .await
        .expect("slack");
    rt.linker().record_peer(&key, &tg_peer).await.expect("tg");
    rt.linker().record_peer(&key, &web_peer).await.expect("web");

    let selected = rt
        .select_push_targets(&key, &PushTarget::AllLinked)
        .await
        .expect("select targets");
    assert_eq!(selected.len(), 4);

    let report = rt
        .push_with_report(
            key.clone(),
            PushTarget::AllLinked,
            vec![OmniReply::Text {
                text: OmniRichText::plain("Update from support"),
                options: ChannelOptions::default(),
            }],
        )
        .await
        .expect("push_with_report");

    assert_eq!(report.selected.len(), 4);
    assert_eq!(report.receipts.len(), 4);

    // Target #1 (legacy Discord adapter): delivered with NO fabricated remote ID.
    let dc_receipt = report
        .receipts
        .iter()
        .find(|r| r.peer.channel() == ChannelId::DISCORD)
        .expect("discord receipt");
    assert!(dc_receipt.status.is_delivered());
    assert_eq!(
        dc_receipt.status.remote_message_id(),
        None,
        "legacy adapter without ID must not fabricate a remote binding"
    );

    // Target #2 (Slack): failed.
    let slack_receipt = report
        .receipts
        .iter()
        .find(|r| r.peer.channel() == ChannelId::SLACK)
        .expect("slack receipt");
    assert!(matches!(
        slack_receipt.status,
        PushDeliveryStatus::Failed {
            retryable: true,
            ..
        }
    ));

    // Target #3 (Telegram): STILL attempted after #2 failed and carries authoritative remote IDs.
    let tg_receipt = report
        .receipts
        .iter()
        .find(|r| r.peer.channel() == ChannelId::TELEGRAM)
        .expect("telegram receipt");
    assert_eq!(tg_receipt.status.remote_message_id(), Some("msg-9001-1"));
    assert_eq!(tg_receipt.status.remote_thread_id(), Some("thread-9001"));

    // Target #4 (Web, no registered sink, non-durable runtime): explicitly `NoSender`, NOT delivered!
    let web_receipt = report
        .receipts
        .iter()
        .find(|r| r.peer.channel() == ChannelId::WEB)
        .expect("web receipt");
    assert_eq!(web_receipt.status, PushDeliveryStatus::NoSender);
    assert!(!web_receipt.status.is_delivered());

    let recorded = attempts.lock().expect("lock").clone();
    assert_eq!(
        recorded,
        vec![
            String::from("discord:100"),
            String::from("slack:C-TRIAGE"),
            String::from("telegram:9001"),
        ]
    );

    // Telemetry must NOT count `NoSender` as a delivered push.
    let web_telemetry = rt
        .channels_snapshot()
        .channels
        .into_iter()
        .find(|c| c.channel == "web");
    assert_eq!(web_telemetry.map_or(0, |c| c.pushes_total), 0);

    // Durable runtime without a registered sink reports `Queued` (distinct from `Delivered` and `NoSender`),
    // while an ambiguous sink reports explicit `Unknown`.
    let durable_rt = OmniRuntime::new(DemoActor, MemoryStore::default()).with_durable_host(
        DynDurableHost::new(MemoryDurableHost::default()),
        "worker-a",
        1,
    );
    durable_rt.register_push_sink(
        ChannelId::TELEGRAM,
        Arc::new(ReceiptSink {
            attempts: Arc::new(Mutex::new(Vec::new())),
            mode: ReceiptMode::UnknownDrop,
        }),
    );
    durable_rt
        .linker()
        .record_peer(&key, &web_peer)
        .await
        .expect("web peer");
    durable_rt
        .linker()
        .record_peer(&key, &tg_peer)
        .await
        .expect("tg peer");
    let durable_report = durable_rt
        .push_with_report(
            key,
            PushTarget::AllLinked,
            vec![OmniReply::Text {
                text: OmniRichText::plain("Queued + Unknown check"),
                options: ChannelOptions::default(),
            }],
        )
        .await
        .expect("durable push_with_report");
    let queued_web = durable_report
        .receipts
        .iter()
        .find(|r| r.peer.channel() == ChannelId::WEB)
        .expect("web receipt");
    assert!(queued_web.status.is_queued());
    assert!(!queued_web.status.is_delivered());
    let unknown_tg = durable_report
        .receipts
        .iter()
        .find(|r| r.peer.channel() == ChannelId::TELEGRAM)
        .expect("tg receipt");
    assert!(unknown_tg.status.is_unknown());
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end M03 shared conversation model verification across org isolation, two cases, two Slack threads, and legacy /link"
)]
async fn m03_shared_conversation_model_isolates_orgs_supports_two_cases_and_two_slack_threads_and_keeps_link()
 {
    let org_acme = OrganizationId::try_new("org:acme").expect("org acme");
    let org_beta = OrganizationId::try_new("org:beta").expect("org beta");
    let slack_acme = IntegrationId::try_new("int:slack-acme").expect("slack acme");
    let tg_acme = IntegrationId::try_new("int:tg-acme").expect("tg acme");

    let mut dir = ConversationDirectory::new();
    dir.upsert_account(AccountRecord {
        org_id: org_acme.clone(),
        account_id: String::from("acct:nora"),
        display_name: String::from("Nora"),
        identities: vec![ChannelUserId::telegram(42), ChannelUserId::web("nora")],
    })
    .expect("nora");

    // One client opens TWO independent cases inside the same organization.
    let _ = dir
        .create_case(
            org_acme.clone(),
            "case-101",
            "acct:nora",
            "CSV export stalled",
        )
        .expect("case 101");
    let _ = dir
        .create_case(
            org_acme.clone(),
            "case-102",
            "acct:nora",
            "API key rotation",
        )
        .expect("case 102");
    assert_eq!(dir.cases_for_client(&org_acme, "acct:nora").len(), 2);
    assert!(dir.cases_for_client(&org_beta, "acct:nora").is_empty());

    // Add Operator and Engineer to case-101.
    dir.upsert_participant(
        &org_acme,
        CaseParticipant {
            org_id: org_acme.clone(),
            case_id: String::from("case-101"),
            account_id: String::from("acct:ivan"),
            role: ParticipantRole::Operator,
            access: ParticipantAccess::Active,
        },
    )
    .expect("add ivan");
    dir.upsert_participant(
        &org_acme,
        CaseParticipant {
            org_id: org_acme.clone(),
            case_id: String::from("case-101"),
            account_id: String::from("acct:sara"),
            role: ParticipantRole::Engineer,
            access: ParticipantAccess::Active,
        },
    )
    .expect("add sara");

    // Attach TWO distinct threads inside the SAME Slack workspace integration + 1 external Telegram chat to case-101.
    dir.attach_binding(
        &org_acme,
        "case-101",
        ChatBinding {
            binding_id: String::from("bind:tg-nora"),
            org_id: org_acme.clone(),
            integration_id: tg_acme.clone(),
            channel: ChannelId::TELEGRAM,
            thread: ThreadKey::root("9001"),
            visibility: BindingVisibility::ExternalClient,
            owner_account_id: Some(String::from("acct:nora")),
            active: true,
        },
    )
    .expect("bind tg");
    dir.attach_binding(
        &org_acme,
        "case-101",
        ChatBinding {
            binding_id: String::from("bind:slack-triage"),
            org_id: org_acme.clone(),
            integration_id: slack_acme.clone(),
            channel: ChannelId::SLACK,
            thread: ThreadKey::threaded("C-TRIAGE", "ts-1001"),
            visibility: BindingVisibility::InternalStaff,
            owner_account_id: Some(String::from("acct:ivan")),
            active: true,
        },
    )
    .expect("bind slack triage");
    dir.attach_binding(
        &org_acme,
        "case-101",
        ChatBinding {
            binding_id: String::from("bind:slack-esc"),
            org_id: org_acme.clone(),
            integration_id: slack_acme.clone(),
            channel: ChannelId::SLACK,
            thread: ThreadKey::threaded("C-ESC", "ts-2002"),
            visibility: BindingVisibility::InternalStaff,
            owner_account_id: Some(String::from("acct:sara")),
            active: true,
        },
    )
    .expect("bind slack esc");

    // Both Slack threads resolve back to case-101 in org:acme, and NEVER in org:beta.
    assert_eq!(
        dir.find_case_by_binding(
            &org_acme,
            &slack_acme,
            &ChannelId::SLACK,
            &ThreadKey::threaded("C-TRIAGE", "ts-1001"),
        )
        .map(|c| c.case_id.as_str()),
        Some("case-101")
    );
    assert_eq!(
        dir.find_case_by_binding(
            &org_acme,
            &slack_acme,
            &ChannelId::SLACK,
            &ThreadKey::threaded("C-ESC", "ts-2002"),
        )
        .map(|c| c.case_id.as_str()),
        Some("case-101")
    );
    assert!(
        dir.find_case_by_binding(
            &org_beta,
            &slack_acme,
            &ChannelId::SLACK,
            &ThreadKey::threaded("C-TRIAGE", "ts-1001"),
        )
        .is_none()
    );

    // Cross-organization mutation is strictly rejected.
    let mismatch = dir.upsert_participant(
        &org_acme,
        CaseParticipant {
            org_id: org_beta.clone(),
            case_id: String::from("case-101"),
            account_id: String::from("acct:intruder"),
            role: ParticipantRole::Operator,
            access: ParticipantAccess::Active,
        },
    );
    assert!(matches!(
        mismatch,
        Err(ConversationModelError::OrganizationMismatch { .. })
    ));

    // Internal notes target ONLY active staff bindings (never external client), and revoking
    // `acct:sara` removes `bind:slack-esc` from eligible internal targets.
    let case = dir.case(&org_acme, "case-101").expect("case-101");
    let internal_ids: Vec<&str> = case
        .eligible_bindings(BindingVisibility::InternalStaff)
        .into_iter()
        .map(|b| b.binding_id.as_str())
        .collect();
    assert_eq!(internal_ids, vec!["bind:slack-esc", "bind:slack-triage"]);
    assert_eq!(
        case.omni_key(),
        OmniKey::shared_case("org:acme", "case-101")
    );

    assert!(
        dir.revoke_participant(&org_acme, "case-101", "acct:sara")
            .expect("revoke sara")
    );
    let after_revoke: Vec<&str> = dir
        .case(&org_acme, "case-101")
        .expect("case-101")
        .eligible_bindings(BindingVisibility::InternalStaff)
        .into_iter()
        .map(|b| b.binding_id.as_str())
        .collect();
    assert_eq!(after_revoke, vec!["bind:slack-triage"]);

    dir.record_copy(
        &org_acme,
        MessageCopy {
            message_id: String::from("msg-1"),
            version: 1,
            org_id: org_acme.clone(),
            case_id: String::from("case-101"),
            binding_id: String::from("bind:tg-nora"),
            integration_id: tg_acme,
            remote_message_id: Some(String::from("tg-5001")),
            remote_thread_id: None,
            status: CopySyncStatus::Delivered,
        },
    )
    .expect("record copy");
    assert_eq!(
        dir.case(&org_acme, "case-101").expect("case").copies.len(),
        1
    );

    // Existing `/link` + `OmniKey::LinkedAccount` mode continues working unchanged.
    let rt = OmniRuntime::new(DemoActor, MemoryStore::default());
    let tg = ChannelPeer::telegram(10, 77);
    let web = ChannelPeer::web("sess-77", "nora-web");
    let tok = rt
        .linker()
        .begin_link(&tg.user, Duration::from_secs(60))
        .await
        .expect("begin_link");
    let acc = rt
        .linker()
        .complete_link(&tok.code, &web.user)
        .await
        .expect("complete_link");
    let t_tg = rt
        .dispatch(tg, OmniEvent::from_text("hi"), None)
        .await
        .expect("tg turn");
    let t_web = rt
        .dispatch(web, OmniEvent::from_text("hello"), None)
        .await
        .expect("web turn");
    assert_eq!(t_tg.key, OmniKey::LinkedAccount(acc.clone()));
    assert_eq!(t_web.key, OmniKey::LinkedAccount(acc));
    assert_eq!(t_web.state.turns, 2);
}
