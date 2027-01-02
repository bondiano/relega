//! B03 runnable migration example: `poise` / `serenity` (`#[poise::command]`, `#[derive(Modal)]`,
//! manual intents) ported to native `relega-discord` (`SlashCommands` + `DiscordModal` +
//! `CustomId` + `DiscordRouter::hybrid` + static `validated_intents()`).

use std::error::Error;
use std::fmt;
use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use relega_discord::cache::{CacheConfig, InMemoryCache};
use relega_discord::client::{Client, PreparedRequest, RawResponse, RequestBody, Transport};
use relega_discord::prelude::*;
use relega_discord::types::{GatewayDispatchKind, GatewayIntents, Permissions, RoleId, UserId};
use serde_json::{Value, json};

#[derive(Debug)]
struct MockErr;

impl fmt::Display for MockErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("mock discord error")
    }
}

impl Error for MockErr {}

type RecordedRequest = (String, Option<Value>);

#[derive(Clone, Default)]
struct RecordingTransport {
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
}

impl RecordingTransport {
    fn calls(&self) -> Vec<RecordedRequest> {
        self.requests.lock().expect("lock").clone()
    }
}

impl Transport for RecordingTransport {
    type Error = MockErr;

    fn send(&self, req: PreparedRequest) -> impl Future<Output = Result<RawResponse, Self::Error>> {
        let parsed = match &req.body {
            RequestBody::Json(bytes) => serde_json::from_slice::<Value>(bytes).ok(),
            _ => None,
        };
        let is_callback = req.path.ends_with("/callback");
        self.requests.lock().expect("lock").push((req.path, parsed));
        if is_callback {
            return ready(Ok(RawResponse {
                status: 204,
                body: Vec::new(),
            }));
        }
        ready(Ok(RawResponse {
            status: 200,
            body: br#"{"id":"999","channel_id":"300","content":"ok","timestamp":"2026-01-01T00:00:00Z","tts":false,"mention_everyone":false,"mentions":[],"mention_roles":[],"attachments":[],"embeds":[],"pinned":false,"type":0,"flags":0,"components":[],"author":{"id":"1","username":"bot","discriminator":"0","avatar":null,"flags":0,"public_flags":0}}"#.to_vec(),
        }))
    }
}

#[derive(SlashCommands)]
enum SupportAdminCmd {
    #[command(description = "Assign a role to a member", permissions = Permissions::MANAGE_ROLES)]
    Assign {
        #[arg(description = "Target member")]
        user: UserId,
        #[arg(description = "Role to assign")]
        role: RoleId,
    },
    #[command(description = "Open the editable support ticket form")]
    Ticket,
}

#[derive(DiscordModal)]
#[modal(id = "ticket_form", title = "Support Ticket")]
struct TicketFormModal {
    #[field(label = "Subject", min = 3, max = 80)]
    subject: String,
    #[field(label = "Details", style = "paragraph", min = 5, max = 500)]
    details: String,
}

#[derive(Clone, Debug, PartialEq, Eq, CustomId)]
#[custom_id(prefix = "tkt")]
enum TicketButton {
    Escalate { ticket_id: u64, rev: u32 },
}

#[derive(Default)]
struct TicketStore {
    subject: String,
    escalated: bool,
    rev: u32,
}

fn build_router(store: &Arc<Mutex<TicketStore>>) -> DiscordRouter<RecordingTransport> {
    let store_modal = Arc::clone(store);
    let store_btn = Arc::clone(store);

    DiscordRouter::<RecordingTransport>::new()
        .hybrid(
            "!",
            |ctx: Arc<HybridCtx<_>>, cmd: SupportAdminCmd| async move {
                match cmd {
                    SupportAdminCmd::Assign { user, role } => {
                        let _grant = ctx.require_perm(Permissions::MANAGE_ROLES)?;
                        ctx.reply(format!("Assigned <@&{}> to <@{}>", role.get(), user.get()))
                            .await?;
                    }
                    SupportAdminCmd::Ticket => {
                        if let Some(slash_ctx) = ctx.slash_ctx() {
                            slash_ctx.show_modal(TicketFormModal::build_modal()).await?;
                        } else {
                            ctx.reply("Use `/ticket` to open the modal form.").await?;
                        }
                    }
                }
                Ok(())
            },
        )
        .modal(move |ctx: Arc<Ctx<_>>, form: TicketFormModal| {
            let store_modal = Arc::clone(&store_modal);
            async move {
                let rev = {
                    let mut guard = store_modal.lock().expect("store lock");
                    guard.subject.clone_from(&form.subject);
                    guard.rev = 1;
                    guard.rev
                };
                let _ = form.details;
                let escalate_cid = TicketButton::Escalate { ticket_id: 7, rev }
                    .encode()
                    .expect("encode escalate custom_id");
                ctx.reply_ephemeral(format!(
                    "Ticket #7 opened: {} (button={escalate_cid})",
                    form.subject
                ))
                .await
            }
        })
        .component(move |ctx: Arc<Ctx<_>>, action: TicketButton| {
            let store_btn = Arc::clone(&store_btn);
            async move {
                match action {
                    TicketButton::Escalate { ticket_id, rev } => {
                        let updated = {
                            let mut guard = store_btn.lock().expect("store lock");
                            if guard.rev == rev && !guard.escalated {
                                guard.escalated = true;
                                guard.rev += 1;
                                true
                            } else {
                                false
                            }
                        };
                        let msg = if updated {
                            format!("Ticket #{ticket_id} escalated (rev=2)")
                        } else {
                            "Stale ticket button ignored.".to_owned()
                        };
                        ctx.reply_ephemeral(msg).await
                    }
                }
            }
        })
        .allow_privileged_intents(GatewayIntents::MESSAGE_CONTENT)
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end Poise migration flow covers prefix command, slash modal, and first form edit button"
)]
async fn b03_poise_migration_hybrid_command_modal_and_first_form_edit_work_offline() {
    let transport = RecordingTransport::default();
    let client = Arc::new(Client::new(transport.clone()));
    let cache = Arc::new(InMemoryCache::new(CacheConfig::default()));
    let store = Arc::new(Mutex::new(TicketStore::default()));
    let router = build_router(&store);

    // Static intent validation and inferred application command specs match Discord v10.
    let intents = router
        .validated_intents()
        .expect("MESSAGE_CONTENT opted in");
    assert!(intents.contains(GatewayIntents::MESSAGE_CONTENT));
    let names: Vec<&str> = router
        .command_specs()
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(names, ["assign", "ticket"]);

    // 1. Classic prefix invocation (`!assign 100 200`) works through the same handler.
    let prefix_msg = json!({
        "id": "501",
        "channel_id": "300",
        "guild_id": "400",
        "content": "!assign 100 200",
        "author": { "id": "50", "username": "mod", "bot": false },
        "member": { "permissions": Permissions::MANAGE_ROLES.bits().to_string(), "roles": [] }
    });
    let outcome = router
        .dispatch_gateway_dispatch(
            Arc::clone(&client),
            Arc::clone(&cache),
            &GatewayDispatchKind::MessageCreate,
            prefix_msg,
        )
        .await
        .expect("dispatch prefix");
    assert_eq!(outcome, RouteOutcome::Handled);

    // 2. `/ticket` opens the typed Modals V2 dialog.
    let ticket_slash = InteractionEnvelope::from_json(&json!({
        "id": "601",
        "application_id": "10",
        "type": 2,
        "token": "tok-slash",
        "channel_id": "300",
        "user": { "id": "50", "username": "mod", "bot": false },
        "data": { "id": "701", "name": "ticket", "type": 1 }
    }))
    .expect("slash env");
    router
        .dispatch_interaction(Arc::clone(&client), Arc::clone(&cache), ticket_slash)
        .await
        .expect("show modal");

    // 3. Submitting the modal persists the ticket and emits the revision-fenced button.
    let modal_submit = InteractionEnvelope::from_json(&json!({
        "id": "602",
        "application_id": "10",
        "type": 5,
        "token": "tok-modal",
        "channel_id": "300",
        "user": { "id": "50", "username": "mod", "bot": false },
        "data": {
            "custom_id": "ticket_form",
            "components": [
                { "type": 18, "component": { "type": 4, "custom_id": "subject", "value": "Billing outage" } },
                { "type": 18, "component": { "type": 4, "custom_id": "details", "value": "Invoices return 502" } }
            ]
        }
    }))
    .expect("modal env");
    router
        .dispatch_interaction(Arc::clone(&client), Arc::clone(&cache), modal_submit)
        .await
        .expect("modal submit");

    // 4. First form edit via typed `CustomId` button click escalates the ticket once.
    let cid = TicketButton::Escalate {
        ticket_id: 7,
        rev: 1,
    }
    .encode()
    .expect("encode");
    let button_click = InteractionEnvelope::from_json(&json!({
        "id": "603",
        "application_id": "10",
        "type": 3,
        "token": "tok-btn",
        "channel_id": "300",
        "user": { "id": "50", "username": "mod", "bot": false },
        "data": { "custom_id": cid, "component_type": 2 }
    }))
    .expect("btn env");
    router
        .dispatch_interaction(Arc::clone(&client), Arc::clone(&cache), button_click)
        .await
        .expect("button click");

    {
        let guard = store.lock().expect("store lock");
        assert_eq!(guard.subject, "Billing outage");
        assert!(guard.escalated);
        assert_eq!(guard.rev, 2);
    }

    let calls = transport.calls();
    assert!(calls.iter().any(|(_, body)| {
        body.as_ref()
            .and_then(|b| b.get("content"))
            .and_then(Value::as_str)
            .is_some_and(|c| c.contains("Assigned <@&200> to <@100>"))
    }));
    assert!(calls.iter().any(|(_, body)| {
        body.as_ref()
            .and_then(|b| b.get("type"))
            .and_then(Value::as_u64)
            == Some(9)
    }));
    assert!(calls.iter().any(|(_, body)| {
        body.as_ref()
            .and_then(|b| b.pointer("/data/content"))
            .and_then(Value::as_str)
            .is_some_and(|c| c.contains("Ticket #7 escalated (rev=2)"))
    }));
}
