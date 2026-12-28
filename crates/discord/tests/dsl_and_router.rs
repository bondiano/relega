//! Comprehensive integration tests for Discord compile-time DSLs, Components V2,
//! Modals V2, auto-defer 3s watchdog, static intent inference, `Grant`, and `discord_dialog!`.

use std::future::{Future, ready};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_discord::cache::InMemoryCache;
use relega_discord::client::{Client, PreparedRequest, RawResponse, RequestBody, Transport};
use relega_discord::types::{GatewayIntents, MessageFlags, Permissions, Snowflake, UserId};
use relega_discord::{
    ContextCommands, CustomId, DiscordModal, DiscordRouter, FencedCustomId, InteractionEnvelope,
    PrivilegedIntentError, RouteOutcome, SlashChoice, SlashCommands, discord_dialog, embed, md, ui,
};
use serde_json::{Value, json};
use tokio::time::sleep;

#[derive(Clone, Default)]
struct RecordingTransport {
    requests: Arc<Mutex<Vec<PreparedRequest>>>,
}

impl RecordingTransport {
    fn captured(&self) -> Vec<PreparedRequest> {
        self.requests.lock().expect("lock").clone()
    }
}

impl Transport for RecordingTransport {
    type Error = String;

    fn send(
        &self,
        request: PreparedRequest,
    ) -> impl Future<Output = Result<RawResponse, Self::Error>> + Send {
        let op = request.operation_id;
        self.requests.lock().expect("lock").push(request);
        if op == "create_interaction_response" {
            return ready(Ok(RawResponse {
                status: 204,
                body: Vec::new(),
            }));
        }
        let body = serde_json::to_vec(&json!({
            "id": "9001",
            "channel_id": "10",
            "author": {
                "id": "999",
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
        ready(Ok(RawResponse { status: 200, body }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, SlashChoice)]
enum DeployEnv {
    #[choice(name = "Staging", value = "staging")]
    Staging,
    #[choice(name = "Production", value = "prod")]
    Production,
}

#[derive(Debug, PartialEq, SlashCommands)]
enum OpsCmd {
    #[command(description = "Deploy a release", permissions = Permissions::MANAGE_GUILD)]
    Deploy {
        #[arg(description = "Target environment")]
        env: DeployEnv,
        #[arg(description = "Optional release tag", autocomplete)]
        tag: Option<String>,
    },
    #[command(description = "Check service status")]
    Status,
}

#[derive(Debug, PartialEq, ContextCommands)]
enum ModMenu {
    #[context(user, name = "Inspect Member")]
    InspectMember(UserId),
    #[context(message, name = "Bookmark Message")]
    Bookmark(Snowflake),
}

#[derive(Debug, PartialEq, Eq, CustomId)]
#[custom_id(prefix = "ops")]
enum OpsButton {
    Approve { deploy_id: u64 },
    Cancel(u64),
}

#[derive(Debug, PartialEq, Eq, DiscordModal)]
#[modal(id = "ops_reason", title = "Deployment Approval")]
struct ApprovalModal {
    #[field(label = "Justification", style = "paragraph", min = 5, max = 500)]
    reason: String,
    #[field(label = "Notify channel?", kind = "checkbox")]
    notify: bool,
    #[field(label = "Ticket URL")]
    ticket: Option<String>,
}

discord_dialog! {
    dialog ReleaseWizard {
        id: "rel",
        ephemeral: true,
        steps {
            Review {
                title: "Review Release",
                actions: [Approve("ok", "Approve"), Abort("no", "Abort")]
            },
            Done {
                title: "Deployed",
                actions: []
            }
        }
    }
}

#[test]
fn slash_context_custom_id_and_modal_macros_work_end_to_end() {
    // 1. SlashCommands registration JSON & parsing
    let specs = OpsCmd::command_specs();
    assert_eq!(specs.len(), 2);
    let deploy_json = specs[0].to_json_value();
    assert_eq!(deploy_json["name"], "deploy");
    assert_eq!(
        deploy_json["options"][0]["choices"]
            .as_array()
            .expect("choices")
            .len(),
        2
    );
    assert_eq!(deploy_json["options"][1]["autocomplete"], true);

    let parsed = OpsCmd::parse_interaction(
        "deploy",
        &[
            json!({ "name": "env", "value": "prod" }),
            json!({ "name": "tag", "value": "v2.4.0" }),
        ],
        None,
    )
    .expect("parse deploy");
    assert_eq!(
        parsed,
        OpsCmd::Deploy {
            env: DeployEnv::Production,
            tag: Some("v2.4.0".to_owned()),
        }
    );

    // 2. ContextCommands
    assert_eq!(ModMenu::command_specs().len(), 2);
    assert_eq!(
        ModMenu::parse_context(2, "Inspect Member", Snowflake::new(77)).expect("user ctx"),
        ModMenu::InspectMember(UserId::new(77))
    );

    // 3. CustomId + @<rev> fencing
    let btn = OpsButton::Approve { deploy_id: 42 };
    let wire = btn.encode().expect("encode");
    assert_eq!(wire, "ops:approve:42");
    assert!(OpsButton::matches(&wire));
    assert_eq!(OpsButton::decode(&wire).expect("decode"), btn);

    let fenced = FencedCustomId::new(OpsButton::Cancel(99), 3);
    let fwire = fenced.encode().expect("encode fenced");
    assert_eq!(fwire, "ops:cancel:99@3");
    assert_eq!(
        FencedCustomId::<OpsButton>::decode(&fwire).expect("decode fenced"),
        fenced
    );

    // 4. DiscordModal V2 builder + submit decoder
    let modal_req = ApprovalModal::build_modal();
    let modal_json = serde_json::to_value(&modal_req).expect("ser modal");
    assert_eq!(modal_json["type"], 9);
    assert_eq!(modal_json["data"]["components"][0]["type"], 18); // Modals V2 Label
    assert_eq!(modal_json["data"]["components"][1]["component"]["type"], 23); // Checkbox

    let submitted = ApprovalModal::from_modal_submit(&[
        json!({ "type": 18, "component": { "type": 4, "custom_id": "reason", "value": "hotfix auth" } }),
        json!({ "type": 18, "component": { "type": 23, "custom_id": "notify", "value": true } }),
        json!({ "type": 18, "component": { "type": 4, "custom_id": "ticket", "value": "" } }),
    ])
    .expect("decode modal");
    assert_eq!(
        submitted,
        ApprovalModal {
            reason: "hotfix auth".to_owned(),
            notify: true,
            ticket: None,
        }
    );
}

#[test]
fn ui_embed_md_and_dialog_macros_work_end_to_end() {
    let tree = ui! {
        container(accent = 0x58_65F2) {
            section(accessory = button(primary, "ops:approve:42", "Ship")) {
                text("## Release v2.4.0"),
            },
            separator(divider = true, spacing = small),
            row {
                button(danger, "ops:cancel:42", "Cancel"),
                link_button("https://example.com", "Changelog"),
            }
        }
    };
    assert_eq!(tree.len(), 1);

    let emb = embed! {
        title: "Release Notes",
        description: "All checks green",
        color: 0x00_FF88,
        field("Env", "Production", inline: true),
    };
    assert_eq!(emb.title.as_deref(), Some("Release Notes"));
    assert_eq!(emb.fields.as_ref().expect("fields").len(), 1);

    let formatted = md![
        bold("Deploy"),
        " by ",
        user(UserId::new(42)),
        " ",
        ts(1_700_000_000, R),
        "\n",
        subtext("automated by relega")
    ];
    assert_eq!(
        formatted,
        "**Deploy** by <@42> <t:1700000000:R>\n-# automated by relega"
    );

    let wizard_screen = ReleaseWizard::render_components(ReleaseWizardStep::Review, "Ready?", 5);
    assert_eq!(wizard_screen.len(), 1);
    assert_eq!(
        ReleaseWizardAction::decode_fenced("rel:Review:ok@5"),
        Some((ReleaseWizardAction::ReviewApprove, 5))
    );
    assert!(ReleaseWizard::to_mermaid().contains("stateDiagram-v2"));
}

#[tokio::test]
async fn router_infers_minimal_intents_guards_privileged_and_auto_defers_slow_handlers() {
    // 1. Slash-only router requires ZERO intents!
    let transport = RecordingTransport::default();
    let client = Arc::new(Client::new(transport.clone()));
    let cache = Arc::new(InMemoryCache::with_defaults());

    let router = DiscordRouter::<RecordingTransport>::new()
        .auto_defer(Some(Duration::from_millis(25)), true)
        .slash::<OpsCmd, _, _>(|ctx, cmd| async move {
            let _grant = ctx.require_perm(Permissions::MANAGE_GUILD)?;
            // Sleep longer than 25ms watchdog so auto-defer fires before reply()
            sleep(Duration::from_millis(60)).await;
            ctx.reply(format!("executed {cmd:?}")).await
        });

    assert_eq!(router.inferred_intents(), GatewayIntents::EMPTY);
    assert_eq!(router.validated_intents(), Ok(GatewayIntents::EMPTY));

    // Adding on_message_content infers privileged MESSAGE_CONTENT and fails guard unless opted in
    let guarded = DiscordRouter::<RecordingTransport>::new().on_message_content(|_, _, _| async {});
    assert_eq!(
        guarded.validated_intents(),
        Err(PrivilegedIntentError {
            missing: GatewayIntents::MESSAGE_CONTENT
        })
    );
    assert!(
        guarded
            .allow_privileged_intents(GatewayIntents::MESSAGE_CONTENT)
            .validated_intents()
            .is_ok()
    );

    // Dispatch a slash interaction and verify:
    // call 1 = auto-defer (POST /interactions/.../callback with type: 5 & EPHEMERAL)
    // call 2 = original webhook update (PATCH /webhooks/.../messages/@original)
    let env = InteractionEnvelope::from_json(&json!({
        "id": "1001",
        "application_id": "2002",
        "type": 2,
        "token": "tok_slow",
        "member": {
            "permissions": Permissions::MANAGE_GUILD.bits().to_string(),
            "roles": [],
            "user": { "id": "3003", "username": "ops", "bot": false }
        },
        "data": { "name": "status", "type": 1, "options": [] }
    }))
    .expect("envelope");

    let outcome = router
        .dispatch_interaction(client, cache, env)
        .await
        .expect("dispatch ok");
    assert_eq!(outcome, RouteOutcome::Handled);

    let sent = transport.captured();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].operation_id, "create_interaction_response");
    if let RequestBody::Json(bytes) = &sent[0].body {
        let v: Value = serde_json::from_slice(bytes).expect("json");
        assert_eq!(v["type"], 5);
        assert_eq!(v["data"]["flags"], MessageFlags::EPHEMERAL.bits());
    } else {
        panic!("expected JSON defer body");
    }
    assert_eq!(sent[1].operation_id, "update_original_webhook_message");
}
