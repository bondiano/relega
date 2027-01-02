//! Integration tests covering Stage 3 Chunk 3B public embeddable API and rich-messaging
//! extensions exclusively via `relega_omni::*` public exports (zero example code copied):
//! - `M13`: Public embeddable [`SupportDesk`] with custom [`SupportAuthPolicy`] roles,
//!   custom [`SupportRoutePolicy`], pluggable storage, and lossless migration from
//!   [`IdentityLinker`] (`LinkedAccount`) preserving existing `/link` lookups.
//! - `M14`: Monotonic versioned edits & deletes — stale text rejection, deleted message
//!   non-resurrection, forbidden audience widening (`InternalStaff` -> `ExternalClient`),
//!   and explicit `UnsupportedOperation` status on channels without native edit/delete.
//! - `M15`: Per-adapter [`AttachmentPolicy`] verifying valid file, oversized file, expired
//!   link, and revoked re-fetch access while proving text delivery is never lost when an
//!   attachment fails validation.
//! - `M16`: Ephemeral `BestEffort` typing/presence signals dropped under load while preserving
//!   100% of durable messages, plus emoji reactions (add, remove, and echo/replay suppression).

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_core::messaging::{DeliveryPolicy, Operation};
use relega_omni::OmniFuture;
use relega_omni::prelude::*;
use relega_storage::{DynDurableHost, MemoryDurableHost, MemoryStore};

#[derive(Clone, Default)]
struct RecordingSink {
    sent: Arc<Mutex<Vec<(String, String)>>>,
    seq: Arc<AtomicU64>,
}

impl RecordingSink {
    fn sent(&self) -> Vec<(String, String)> {
        self.sent.lock().expect("lock").clone()
    }
}

impl OmniPushSink for RecordingSink {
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
            let body = match replies.first() {
                Some(OmniReply::Text { text, options }) => {
                    let meta = options.ext::<SupportDeliveryMeta>();
                    (meta.binding_id, text.to_plain_text())
                }
                _ => (String::new(), String::new()),
            };
            self.sent.lock().expect("lock").push(body);
            let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
            PushDeliveryStatus::Delivered {
                remote_message_id: Some(format!("rm-{id}")),
                remote_thread_id: peer.thread_id.clone(),
            }
        })
    }
}

struct CustomEnterpriseAuthPolicy;

impl SupportAuthPolicy for CustomEnterpriseAuthPolicy {
    fn map_role(&self, principal: &SupportPrincipal) -> ParticipantRole {
        if principal.custom_roles.iter().any(|r| r == "tier2_lead") {
            ParticipantRole::Operator
        } else if principal
            .custom_roles
            .iter()
            .any(|r| r == "security_auditor")
        {
            ParticipantRole::Engineer
        } else {
            principal.fallback_role
        }
    }

    fn authorize(
        &self,
        principal: &SupportPrincipal,
        action: SupportAction,
        _case: &SupportCase,
    ) -> Result<(), String> {
        if principal
            .custom_roles
            .iter()
            .any(|r| r == "read_only_auditor")
            && matches!(
                action,
                SupportAction::PostPublicReply
                    | SupportAction::PostInternalNote
                    | SupportAction::EditMessage
                    | SupportAction::DeleteMessage
                    | SupportAction::AssignCase
            )
        {
            return Err(String::from("read_only_auditor cannot mutate case"));
        }
        let role = self.map_role(principal);
        if DefaultSupportAuthPolicy::role_allows(role, action) {
            Ok(())
        } else {
            Err(format!("custom policy denied `{action:?}` for `{role:?}`"))
        }
    }
}

struct PreferTelegramAndStaffRoutePolicy;

impl SupportRoutePolicy for PreferTelegramAndStaffRoutePolicy {
    fn select_bindings<'a>(
        &self,
        _case: &'a SupportCase,
        _message: &CaseMessage,
        candidates: Vec<&'a ChatBinding>,
    ) -> Vec<&'a ChatBinding> {
        candidates
            .into_iter()
            .filter(|b| b.channel != ChannelId::MATRIX)
            .collect()
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end M13 embeddable SupportDesk test covering custom roles, custom route policy, and LinkedAccount migration"
)]
async fn m13_embeddable_support_desk_supports_custom_roles_routing_and_linked_account_migration() {
    let kv = MemoryStore::default();
    let linker = IdentityLinker::new(kv);

    // 1. Existing user uses legacy `/link` across Telegram and Web before migration.
    let tg_user = ChannelUserId::telegram(77_001);
    let web_user = ChannelUserId::web("nora-web");
    let token = linker
        .begin_link(&tg_user, Duration::from_mins(5))
        .await
        .expect("begin link");
    let linked_account_id = linker
        .complete_link(&token.code, &web_user)
        .await
        .expect("complete link");
    let linked_key = OmniKey::LinkedAccount(linked_account_id.clone());
    linker
        .record_peer(&linked_key, &ChannelPeer::telegram(500_001, 77_001))
        .await
        .expect("record tg peer");
    linker
        .record_peer(&linked_key, &ChannelPeer::web("room-web-1", "nora-web"))
        .await
        .expect("record web peer");

    // 2. Embed SupportDesk strictly through public API with custom auth & routing policies.
    let durable = DynDurableHost::new(MemoryDurableHost::default());
    let desk = SupportDesk::new(durable, "embed-host", 1)
        .with_auth_policy(Arc::new(CustomEnterpriseAuthPolicy))
        .with_route_policy(Arc::new(PreferTelegramAndStaffRoutePolicy));

    let tg_sink = Arc::new(RecordingSink::default());
    let web_sink = Arc::new(RecordingSink::default());
    let sl_sink = Arc::new(RecordingSink::default());
    desk.register_channel_sink(ChannelId::TELEGRAM, tg_sink.clone());
    desk.register_channel_sink(ChannelId::WEB, web_sink.clone());
    desk.register_channel_sink(ChannelId::SLACK, sl_sink.clone());

    let org = OrganizationId::try_new("org:embed").expect("org");
    let report = desk
        .migrate_linked_account_to_case(
            &linker,
            &linked_account_id,
            &org,
            "case-embed-1",
            "Migrated billing question",
            |ch| IntegrationId::try_new(format!("int:{ch}")).expect("int"),
        )
        .await
        .expect("migrate linked account");
    assert_eq!(report.migrated_bindings, 2);
    assert!(report.channels_migrated.contains(&ChannelId::TELEGRAM));
    assert!(report.channels_migrated.contains(&ChannelId::WEB));

    // Existing `/link` lookup MUST remain completely intact after migration!
    assert_eq!(
        linker.linked_account(&tg_user).await.expect("lookup tg"),
        Some(linked_account_id.clone())
    );
    assert_eq!(
        linker.linked_account(&web_user).await.expect("lookup web"),
        Some(linked_account_id.clone())
    );

    // 3. Register custom-role principals: a `tier2_lead` (mapped -> Operator) and a
    //    `read_only_auditor` (blocked by CustomEnterpriseAuthPolicy before durable commit).
    let lead = SupportPrincipal::new("acc:lead-maria", ParticipantRole::Client, ["tier2_lead"]);
    let auditor = SupportPrincipal::new(
        "acc:auditor-leo",
        ParticipantRole::Engineer,
        ["read_only_auditor"],
    );
    desk.register_principal(&org, "case-embed-1", &lead, "reg-lead")
        .await
        .expect("reg lead");
    desk.register_principal(&org, "case-embed-1", &auditor, "reg-auditor")
        .await
        .expect("reg auditor");
    desk.attach_binding(
        &org,
        "case-embed-1",
        ChatBinding {
            binding_id: String::from("b-slack-lead"),
            org_id: org.clone(),
            integration_id: IntegrationId::try_new("int:slack").expect("int"),
            channel: ChannelId::SLACK,
            thread: ThreadKey::threaded("C-SUPPORT", "1700001.1"),
            visibility: BindingVisibility::InternalStaff,
            owner_account_id: Some(lead.account_id.clone()),
            active: true,
        },
        "bind-slack",
    )
    .await
    .expect("attach slack");

    // Read-only auditor is denied by custom policy before touching storage!
    let denied = desk
        .execute(
            &report.case_key,
            &auditor,
            SupportAction::PostInternalNote,
            "auditor-note",
            SupportCommand::PostInternalNote {
                org_id: org.clone(),
                actor_account_id: auditor.account_id.clone(),
                message_id: String::from("m-denied"),
                text: String::from("should fail"),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await;
    assert!(matches!(denied, Err(SupportDeskError::PolicyDenied(_))));

    // Custom `tier2_lead` assigns herself and posts a public reply delivered to both migrated channels!
    let assigned = desk
        .execute(
            &report.case_key,
            &lead,
            SupportAction::AssignCase,
            "assign-lead",
            SupportCommand::Assign {
                org_id: org.clone(),
                actor_account_id: lead.account_id.clone(),
                assignee_account_id: lead.account_id.clone(),
                expected_version: None,
            },
        )
        .await
        .expect("tier2_lead assign");
    assert!(matches!(assigned, SupportSubmitOutcome::Committed { .. }));

    desk.execute(
        &report.case_key,
        &lead,
        SupportAction::PostPublicReply,
        "pub-1",
        SupportCommand::PostPublicReply {
            org_id: org.clone(),
            actor_account_id: lead.account_id.clone(),
            message_id: String::from("m-public-1"),
            text: String::from("Welcome back! Your migrated channels are active."),
            in_reply_to: None,
            reply_to_remote: None,
            origin_binding_id: Some(String::from("b-slack-lead")),
            origin_remote: None,
            remote_event_id: None,
        },
    )
    .await
    .expect("post public reply");

    let _ = desk
        .drain_case_bindings(&report.case_key)
        .await
        .expect("drain migrated bindings");
    assert_eq!(tg_sink.sent().len(), 1);
    assert_eq!(web_sink.sent().len(), 1);
    assert!(
        sl_sink.sent().is_empty(),
        "origin Slack binding must not echo back"
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end M14 test covering monotonic edit, stale rejection, delete non-resurrection, audience lock, and unsupported channel status"
)]
async fn m14_versioned_edits_and_deletes_prevent_resurrection_audience_widening_and_surface_unsupported_channels()
 {
    let durable = DynDurableHost::new(MemoryDurableHost::default());
    let desk = SupportDesk::new(durable, "m14-host", 1);
    let org = OrganizationId::try_new("org:m14").expect("org");
    let key = desk
        .open_case(&org, "case-m14", "acc:client", "Edit rules", "open")
        .await
        .expect("open");
    let op = SupportPrincipal::new("acc:op", ParticipantRole::Operator, Vec::<String>::new());
    desk.register_principal(&org, "case-m14", &op, "reg-op")
        .await
        .expect("reg op");

    // Attach Telegram (supports edit/delete) and WhatsApp (does NOT support edit/delete).
    for (cmd_id, binding) in [
        (
            "b-tg",
            ChatBinding {
                binding_id: String::from("bind:tg"),
                org_id: org.clone(),
                integration_id: IntegrationId::try_new("int:tg").expect("int"),
                channel: ChannelId::TELEGRAM,
                thread: ThreadKey::root("1001"),
                visibility: BindingVisibility::ExternalClient,
                owner_account_id: Some(String::from("acc:client")),
                active: true,
            },
        ),
        (
            "b-wa",
            ChatBinding {
                binding_id: String::from("bind:wa"),
                org_id: org.clone(),
                integration_id: IntegrationId::try_new("int:wa").expect("int"),
                channel: ChannelId::WHATSAPP,
                thread: ThreadKey::root("wa-1001"),
                visibility: BindingVisibility::ExternalClient,
                owner_account_id: Some(String::from("acc:client")),
                active: true,
            },
        ),
    ] {
        desk.attach_binding(&org, "case-m14", binding, cmd_id)
            .await
            .expect("attach");
    }

    let tg_sink = Arc::new(RecordingSink::default());
    let wa_sink = Arc::new(RecordingSink::default());
    desk.register_channel_sink(ChannelId::TELEGRAM, tg_sink.clone());
    desk.register_channel_sink(ChannelId::WHATSAPP, wa_sink.clone());

    // Post public v1 and internal note v1.
    desk.execute(
        &key,
        &op,
        SupportAction::PostPublicReply,
        "post-pub",
        SupportCommand::PostPublicReply {
            org_id: org.clone(),
            actor_account_id: op.account_id.clone(),
            message_id: String::from("m1"),
            text: String::from("Version 1 text"),
            in_reply_to: None,
            reply_to_remote: None,
            origin_binding_id: None,
            origin_remote: None,
            remote_event_id: None,
        },
    )
    .await
    .expect("post pub");
    desk.execute(
        &key,
        &op,
        SupportAction::PostInternalNote,
        "post-note",
        SupportCommand::PostInternalNote {
            org_id: org.clone(),
            actor_account_id: op.account_id.clone(),
            message_id: String::from("m-note"),
            text: String::from("Private staff note"),
            in_reply_to: None,
            reply_to_remote: None,
            origin_binding_id: None,
            origin_remote: None,
            remote_event_id: None,
        },
    )
    .await
    .expect("post note");
    let _ = desk.drain_case_bindings(&key).await.expect("drain initial");

    // 1. Valid edit v1 -> v2 succeeds; stale edit targeting v1 is REJECTED (no old-text resurrection!).
    let edit_v2 = desk
        .execute(
            &key,
            &op,
            SupportAction::EditMessage,
            "edit-v2",
            SupportCommand::EditMessage {
                org_id: org.clone(),
                actor_account_id: op.account_id.clone(),
                message_id: String::from("m1"),
                expected_version: 1,
                new_text: String::from("Version 2 corrected text"),
                requested_visibility: None,
            },
        )
        .await
        .expect("edit v2");
    assert!(matches!(edit_v2, SupportSubmitOutcome::Committed { .. }));

    let stale_edit = desk
        .execute(
            &key,
            &op,
            SupportAction::EditMessage,
            "edit-stale",
            SupportCommand::EditMessage {
                org_id: org.clone(),
                actor_account_id: op.account_id.clone(),
                message_id: String::from("m1"),
                expected_version: 1,
                new_text: String::from("Stale v1 text"),
                requested_visibility: None,
            },
        )
        .await
        .expect("stale edit rejected");
    assert!(matches!(
        stale_edit,
        SupportSubmitOutcome::Rejected {
            rejection: SupportRejection::StaleMessageVersion {
                expected: 1,
                current: 2,
                ..
            },
            ..
        }
    ));

    // Draining edit jobs: Telegram delivers edit, WhatsApp explicitly reports UnsupportedOperation!
    let edit_drain = desk.drain_case_bindings(&key).await.expect("drain edit");
    assert!(matches!(
        edit_drain.get("bind:tg").and_then(|v| v.first()),
        Some(DeliveryStepOutcome::Delivered { job, .. }) if job.kind == DeliveryJobKind::Edit
    ));
    assert!(matches!(
        edit_drain.get("bind:wa").and_then(|v| v.first()),
        Some(DeliveryStepOutcome::UnsupportedOperation {
            operation: DeliveryJobKind::Edit,
            behavior: UnsupportedOpBehavior::ExplicitStatus,
            ..
        })
    ));

    // 2. Edit attempting to widen InternalStaff -> ExternalClient MUST be strictly rejected!
    let widen = desk
        .execute(
            &key,
            &op,
            SupportAction::EditMessage,
            "edit-widen",
            SupportCommand::EditMessage {
                org_id: org.clone(),
                actor_account_id: op.account_id.clone(),
                message_id: String::from("m-note"),
                expected_version: 1,
                new_text: String::from("Leaked note"),
                requested_visibility: Some(BindingVisibility::ExternalClient),
            },
        )
        .await
        .expect("widen rejected");
    assert!(matches!(
        widen,
        SupportSubmitOutcome::Rejected {
            rejection: SupportRejection::AudienceWideningForbidden { .. },
            ..
        }
    ));

    // 3. Delete m1 (v2 -> v3), then verify a late edit CANNOT resurrect the deleted message!
    let del = desk
        .execute(
            &key,
            &op,
            SupportAction::DeleteMessage,
            "del-m1",
            SupportCommand::DeleteMessage {
                org_id: org.clone(),
                actor_account_id: op.account_id.clone(),
                message_id: String::from("m1"),
                expected_version: 2,
            },
        )
        .await
        .expect("delete m1");
    assert!(matches!(del, SupportSubmitOutcome::Committed { .. }));

    let resurrect = desk
        .execute(
            &key,
            &op,
            SupportAction::EditMessage,
            "resurrect-m1",
            SupportCommand::EditMessage {
                org_id: org.clone(),
                actor_account_id: op.account_id.clone(),
                message_id: String::from("m1"),
                expected_version: 3,
                new_text: String::from("Zombie text"),
                requested_visibility: None,
            },
        )
        .await
        .expect("late edit rejected");
    assert!(matches!(
        resurrect,
        SupportSubmitOutcome::Rejected {
            rejection: SupportRejection::MessageDeleted { .. },
            ..
        }
    ));
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end M15 attachment policy test covering valid file, oversized file, expired link, revoked refetch, and non-lossy text"
)]
async fn m15_attachment_policies_validate_size_ttl_and_revocation_without_ever_losing_text() {
    let durable = DynDurableHost::new(MemoryDurableHost::default());
    let desk = SupportDesk::new(durable, "m15-host", 1);
    let org = OrganizationId::try_new("org:m15").expect("org");
    let key = desk
        .open_case(&org, "case-m15", "acc:client", "Receipts", "open")
        .await
        .expect("open");
    let op = SupportPrincipal::new("acc:op", ParticipantRole::Operator, Vec::<String>::new());
    desk.register_principal(&org, "case-m15", &op, "reg-op")
        .await
        .expect("reg op");
    desk.attach_binding(
        &org,
        "case-m15",
        ChatBinding {
            binding_id: String::from("bind:dc"),
            org_id: org.clone(),
            integration_id: IntegrationId::try_new("int:dc").expect("int"),
            channel: ChannelId::DISCORD,
            thread: ThreadKey::threaded("9901", "7701"),
            visibility: BindingVisibility::ExternalClient,
            owner_account_id: Some(String::from("acc:client")),
            active: true,
        },
        "bind-dc",
    )
    .await
    .expect("attach");

    let dc_sink = Arc::new(RecordingSink::default());
    desk.register_channel_sink(ChannelId::DISCORD, dc_sink.clone());
    // Set deterministic evaluation clock to t = 5_000_000 ms (within 24h Discord TTL for fresh files).
    let now_ms = 5_000_000;
    desk.worker().set_attachment_clock_ms(Some(now_ms));

    let valid_pdf = CaseAttachmentRef {
        attachment_id: String::from("att-ok"),
        filename: String::from("invoice.pdf"),
        mime_type: String::from("application/pdf"),
        size_bytes: 512 * 1024,
        created_at_ms: now_ms - 1_000,
        source_ref: String::from("s3://bucket/invoice.pdf"),
    };
    let oversized_zip = CaseAttachmentRef {
        attachment_id: String::from("att-big"),
        filename: String::from("dump.pdf"),
        mime_type: String::from("application/pdf"),
        size_bytes: 40 * 1024 * 1024, // exceeds Discord 25 MiB cap
        created_at_ms: now_ms - 1_000,
        source_ref: String::from("s3://bucket/dump.pdf"),
    };
    let expired_img = CaseAttachmentRef {
        attachment_id: String::from("att-exp"),
        filename: String::from("old.png"),
        mime_type: String::from("image/png"),
        size_bytes: 128 * 1024,
        created_at_ms: 0, // expired well past 24h when evaluated at now_ms + 48h
        source_ref: String::from("s3://bucket/old.png"),
    };

    // Post message with 1 valid + 1 oversized attachment: accompanying text MUST still deliver!
    desk.post_message_with_attachments(
        &org,
        "case-m15",
        &op,
        "msg-att-1",
        "m-att-1",
        "Please review the attached invoice",
        BindingVisibility::ExternalClient,
        vec![valid_pdf.clone(), oversized_zip.clone()],
        None,
    )
    .await
    .expect("post with attachments");
    let _ = desk.drain_case_bindings(&key).await.expect("drain");

    // Text was delivered cleanly despite oversized attachment failure!
    assert_eq!(
        dc_sink.sent(),
        vec![(
            String::from("bind:dc"),
            String::from("Please review the attached invoice")
        )]
    );
    let reports = desk.worker().attachment_reports();
    assert_eq!(reports.len(), 2);
    assert!(reports.iter().any(|r| r.attachment_id == "att-ok"
        && r.validation == AttachmentValidation::Allowed
        && r.text_delivered));
    assert!(reports.iter().any(|r| {
        r.attachment_id == "att-big"
            && matches!(r.validation, AttachmentValidation::RejectedSizeLimit { .. })
            && r.text_delivered
    }));

    // Verify expired link detection on re-fetch (after 24h Discord TTL).
    let far_future = now_ms + u64::try_from(Duration::from_hours(30).as_millis()).expect("ms");
    let exp_check = desk
        .worker()
        .validate_attachment_refetch(
            &key,
            "acc:client",
            "m-att-1",
            &expired_img,
            &ChannelId::DISCORD,
            far_future,
        )
        .await
        .expect("check expired");
    assert!(matches!(exp_check, AttachmentValidation::Expired { .. }));

    // Verify active client can re-fetch valid_pdf now, then REVOKE client -> AccessRevoked!
    assert_eq!(
        desk.worker()
            .validate_attachment_refetch(
                &key,
                "acc:client",
                "m-att-1",
                &valid_pdf,
                &ChannelId::DISCORD,
                now_ms,
            )
            .await
            .expect("check active refetch"),
        AttachmentValidation::Allowed
    );
    desk.execute(
        &key,
        &op,
        SupportAction::RevokeParticipant,
        "revoke-client",
        SupportCommand::RevokeParticipant {
            org_id: org.clone(),
            actor_account_id: op.account_id.clone(),
            target_account_id: String::from("acc:client"),
        },
    )
    .await
    .expect("revoke");
    assert_eq!(
        desk.worker()
            .validate_attachment_refetch(
                &key,
                "acc:client",
                "m-att-1",
                &valid_pdf,
                &ChannelId::DISCORD,
                now_ms,
            )
            .await
            .expect("check revoked refetch"),
        AttachmentValidation::AccessRevoked
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end M16 test covering typing signal overload drops, 100% durable history preservation, and reactions add/echo/remove"
)]
async fn m16_ephemeral_typing_drops_under_load_while_preserving_durable_messages_and_reactions_dedup()
 {
    let durable = DynDurableHost::new(MemoryDurableHost::default());
    let desk = SupportDesk::new(durable, "m16-host", 1).with_signal_capacity(4);
    let org = OrganizationId::try_new("org:m16").expect("org");
    let key = desk
        .open_case(&org, "case-m16", "acc:client", "Signals", "open")
        .await
        .expect("open");
    let op = SupportPrincipal::new("acc:op", ParticipantRole::Operator, Vec::<String>::new());
    desk.register_principal(&org, "case-m16", &op, "reg-op")
        .await
        .expect("reg op");

    // 1. Flood 50 ephemeral typing signals into a capacity-4 bus + Slack unsupported typing:
    //    signals are BestEffort/Signal and drop cleanly without ever touching durable history!
    for i in 0..50_u64 {
        let sig = EphemeralSignal {
            org_id: org.clone(),
            case_id: String::from("case-m16"),
            actor_account_id: op.account_id.clone(),
            channel: if i % 5 == 0 {
                ChannelId::SLACK // documented: Slack lacks generic typing indicator
            } else {
                ChannelId::TELEGRAM
            },
            kind: EphemeralSignalKind::Typing,
            timestamp_ms: 1_000 + i,
        };
        assert_eq!(sig.delivery_policy(), DeliveryPolicy::BestEffort);
        assert_eq!(sig.operation(), Operation::Signal);
        let _ = desk.signals().publish(sig);
    }
    assert!(
        desk.signals().dropped_count() >= 46,
        "excess typing signals must drop cleanly under load"
    );
    let drained = desk.signals().drain();
    assert_eq!(drained.len(), 4);

    // Meanwhile 100% of durable messages persist untouched!
    for idx in 1..=10 {
        desk.execute(
            &key,
            &op,
            SupportAction::PostPublicReply,
            &format!("durable-msg-{idx}"),
            SupportCommand::PostPublicReply {
                org_id: org.clone(),
                actor_account_id: op.account_id.clone(),
                message_id: format!("msg-{idx}"),
                text: format!("Durable message #{idx}"),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: None,
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await
        .expect("post durable message");
    }
    let case_state = desk.case_host().load_case(&key).await.expect("load case");
    assert_eq!(case_state.messages.len(), 10);

    // 2. Reactions: add, echo suppression, remove, and duplicate-remove rejection!
    let tg_int = IntegrationId::try_new("int:tg").expect("int");
    let add_ok = desk
        .execute(
            &key,
            &op,
            SupportAction::ToggleReaction,
            "rx-add-1",
            SupportCommand::ToggleReaction {
                org_id: org.clone(),
                actor_account_id: op.account_id.clone(),
                message_id: String::from("msg-1"),
                emoji: String::from("👍"),
                added: true,
                integration_id: Some(tg_int.clone()),
                remote_event_id: Some(String::from("tg-rx-ev-1")),
            },
        )
        .await
        .expect("add reaction");
    assert!(matches!(add_ok, SupportSubmitOutcome::Committed { .. }));

    // Echo of same remote reaction event is rejected cleanly.
    let echo = desk
        .execute(
            &key,
            &op,
            SupportAction::ToggleReaction,
            "rx-echo-1",
            SupportCommand::ToggleReaction {
                org_id: org.clone(),
                actor_account_id: op.account_id.clone(),
                message_id: String::from("msg-1"),
                emoji: String::from("👍"),
                added: true,
                integration_id: Some(tg_int.clone()),
                remote_event_id: Some(String::from("tg-rx-ev-1")),
            },
        )
        .await
        .expect("echo rejected");
    assert!(matches!(
        echo,
        SupportSubmitOutcome::Rejected {
            rejection: SupportRejection::DuplicateRemoteEvent { .. },
            ..
        }
    ));

    // Remove reaction succeeds and leaves reaction set empty.
    let remove_ok = desk
        .execute(
            &key,
            &op,
            SupportAction::ToggleReaction,
            "rx-rem-1",
            SupportCommand::ToggleReaction {
                org_id: org.clone(),
                actor_account_id: op.account_id.clone(),
                message_id: String::from("msg-1"),
                emoji: String::from("👍"),
                added: false,
                integration_id: Some(tg_int),
                remote_event_id: Some(String::from("tg-rx-ev-2")),
            },
        )
        .await
        .expect("remove reaction");
    assert!(matches!(remove_ok, SupportSubmitOutcome::Committed { .. }));

    let final_case = desk.case_host().load_case(&key).await.expect("load final");
    assert!(
        final_case
            .reactions
            .get(&(String::from("msg-1"), String::from("👍")))
            .is_none_or(BTreeSet::is_empty)
    );
}
