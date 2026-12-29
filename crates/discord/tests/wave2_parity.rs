//! Integration tests for Wave 2 `relega-discord` parity:
//! - Nested `SubCommand` and `SubCommandGroup` (`#[derive(SlashSubCommands)]`)
//! - User-Installable Apps (`install = "guild,user"`, `contexts = "guild,bot_dm,private_channel"`)
//! - Typed `Polls` DSL (`PollBuilder` + `Ctx::reply_poll`)
//! - Monetization & Entitlements (`Grant<Entitled<Sku>>`, `InteractionEnvelope.entitlements`,
//!   `ENTITLEMENT_CREATE`/`UPDATE`/`DELETE` cache sync, and REST `GetEntitlements` fallback)

use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use relega_discord::cache::{CacheConfig, InMemoryCache};
use relega_discord::client::{Client, PreparedRequest, RawResponse, RequestBody, Transport};
use relega_discord::prelude::*;
use relega_discord::types::RoleId;
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct MockTransport {
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    entitlements_response: Arc<Mutex<Value>>,
}

impl MockTransport {
    fn new() -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            entitlements_response: Arc::new(Mutex::new(json!([]))),
        }
    }
}

impl Transport for MockTransport {
    type Error = io::Error;

    fn send(
        &self,
        req: PreparedRequest,
    ) -> impl Future<Output = Result<RawResponse, Self::Error>> + Send {
        let body = match &req.body {
            RequestBody::Json(bytes) => serde_json::from_slice(bytes).unwrap_or(Value::Null),
            _ => Value::Null,
        };
        self.calls
            .lock()
            .expect("lock")
            .push((req.path.clone(), body));
        let resp = if req.path.contains("/entitlements") {
            let payload = self.entitlements_response.lock().expect("lock").clone();
            RawResponse {
                status: 200,
                body: serde_json::to_vec(&payload).expect("json"),
            }
        } else {
            RawResponse {
                status: 204,
                body: Vec::new(),
            }
        };
        async move { Ok(resp) }
    }
}

#[derive(Debug, PartialEq, Eq, SlashSubCommands)]
enum RoleSub {
    #[command(description = "Grant a role to a member")]
    Add {
        #[arg(description = "Target user")]
        user: UserId,
        #[arg(description = "Role to assign")]
        role: RoleId,
    },
    #[command(description = "List active roles")]
    List,
}

#[derive(Debug, PartialEq, Eq, SlashSubCommands)]
enum AdminSub {
    #[command(description = "Manage server roles")]
    Role(RoleSub),
    #[command(description = "Show audit summary")]
    Audit,
}

#[derive(Debug, PartialEq, Eq, SlashCommands)]
#[command(install = "guild,user", contexts = "guild,bot_dm,private_channel")]
enum ParityCmd {
    #[command(description = "Admin controls")]
    Admin(AdminSub),
    #[command(
        description = "Run a quick poll",
        install = "guild",
        contexts = "guild"
    )]
    Vote {
        #[arg(description = "Poll question")]
        question: String,
    },
}

struct ProSku;
impl Sku for ProSku {
    const SKU_ID: u64 = 999_888_777;
}

#[derive(Debug, PartialEq, Eq, SlashCommands)]
enum ProCmd {
    #[command(description = "Pro-only analytics")]
    Insights,
}

#[test]
fn nested_subcommands_subcommand_groups_and_user_install_metadata_serialize_and_parse() {
    let specs = ParityCmd::command_specs();
    assert_eq!(specs.len(), 2);

    // 1. Container-level `install = "guild,user"` & `contexts = "guild,bot_dm,private_channel"`
    let admin = &specs[0];
    assert_eq!(admin.name, "admin");
    assert_eq!(admin.integration_types, Some(vec![0, 1]));
    assert_eq!(admin.contexts, Some(vec![0, 1, 2]));
    let admin_json = admin.to_json_value();
    assert_eq!(admin_json["options"][0]["type"], 2); // SubCommandGroup
    assert_eq!(admin_json["options"][0]["name"], "role");
    assert_eq!(admin_json["options"][0]["options"][0]["type"], 1); // SubCommand
    assert_eq!(admin_json["options"][0]["options"][0]["name"], "add");
    assert_eq!(admin_json["options"][1]["type"], 1); // SubCommand
    assert_eq!(admin_json["options"][1]["name"], "audit");

    // 2. Variant override `install = "guild"`, `contexts = "guild"`
    let vote = &specs[1];
    assert_eq!(vote.integration_types, Some(vec![0]));
    assert_eq!(vote.contexts, Some(vec![0]));

    // 3. Parse nested SubCommandGroup -> SubCommand -> typed Snowflake args
    let parsed = ParityCmd::parse_interaction(
        "admin",
        &[json!({
            "name": "role",
            "type": 2,
            "options": [{
                "name": "add",
                "type": 1,
                "options": [
                    { "name": "user", "type": 6, "value": "12345" },
                    { "name": "role", "type": 8, "value": "67890" }
                ]
            }]
        })],
        None,
    )
    .expect("parse nested subcommand group");
    assert_eq!(
        parsed,
        ParityCmd::Admin(AdminSub::Role(RoleSub::Add {
            user: UserId::new(12345),
            role: RoleId::new(67890),
        }))
    );

    // 4. Parse unit SubCommand
    let audit = ParityCmd::parse_interaction(
        "admin",
        &[json!({ "name": "audit", "type": 1, "options": [] })],
        None,
    )
    .expect("parse unit subcommand");
    assert_eq!(audit, ParityCmd::Admin(AdminSub::Audit));
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "sequential end-to-end test covering interaction entitlements, cache sync, REST fallback, and polls"
)]
async fn entitlements_grant_gateway_events_rest_fallback_and_polls_work_end_to_end() {
    let mock = MockTransport::new();
    let client = Arc::new(Client::new(mock.clone()));
    let cache = Arc::new(InMemoryCache::new(CacheConfig::default()));

    let granted_hits = Arc::new(AtomicUsize::new(0));
    let denied_hits = Arc::new(AtomicUsize::new(0));
    let created_events = Arc::new(AtomicUsize::new(0));

    let g_hits = Arc::clone(&granted_hits);
    let d_hits = Arc::clone(&denied_hits);
    let c_ev = Arc::clone(&created_events);

    let router = DiscordRouter::new()
        .auto_defer(None, false)
        .slash_entitled::<ProCmd, ProSku, _, _, _, _>(
            move |ctx, _cmd, missing| {
                let d_hits = Arc::clone(&d_hits);
                async move {
                    d_hits.fetch_add(1, Ordering::SeqCst);
                    ctx.reply_ephemeral(format!("Upgrade SKU {}", missing.sku_id.get()))
                        .await
                }
            },
            move |ctx, _cmd, grant: Grant<Entitled<ProSku>>| {
                let g_hits = Arc::clone(&g_hits);
                async move {
                    g_hits.fetch_add(1, Ordering::SeqCst);
                    let poll = PollBuilder::new("Pick feature")
                        .answer_with_emoji("A", "🔥")
                        .answer("B")
                        .duration_hours(12)
                        .build()
                        .expect("poll");
                    ctx.reply_poll(
                        poll,
                        Some(format!("Pro unlocked (SKU {})", grant.sku_id().get())),
                    )
                    .await
                }
            },
        )
        .on_entitlement_create(move |_client, _info| {
            let c_ev = Arc::clone(&c_ev);
            async move {
                c_ev.fetch_add(1, Ordering::SeqCst);
            }
        });

    let make_interaction = |id: &str, entitlements: Value| {
        InteractionEnvelope::from_json(&json!({
            "id": id,
            "application_id": "555",
            "type": 2,
            "token": format!("tok_{id}"),
            "guild_id": "77",
            "channel_id": "88",
            "member": {
                "permissions": "0",
                "roles": [],
                "user": { "id": "42", "username": "alice", "bot": false }
            },
            "entitlements": entitlements,
            "data": { "id": "1", "name": "insights", "type": 1 }
        }))
        .expect("interaction")
    };

    // 1. No entitlement -> denied cleanly
    let _ = router
        .dispatch_interaction(
            Arc::clone(&client),
            Arc::clone(&cache),
            make_interaction("1001", json!([])),
        )
        .await
        .expect("dispatch denied");
    assert_eq!(denied_hits.load(Ordering::SeqCst), 1);
    assert_eq!(granted_hits.load(Ordering::SeqCst), 0);

    // 2. Entitlement embedded directly in InteractionEnvelope.entitlements -> Grant<Entitled<ProSku>> + Poll reply!
    let _ = router
        .dispatch_interaction(
            Arc::clone(&client),
            Arc::clone(&cache),
            make_interaction(
                "1002",
                json!([{
                    "id": "5001",
                    "sku_id": "999888777",
                    "application_id": "555",
                    "user_id": "42",
                    "deleted": false,
                    "type": 8
                }]),
            ),
        )
        .await
        .expect("dispatch entitled");
    assert_eq!(granted_hits.load(Ordering::SeqCst), 1);
    {
        let calls = mock.calls.lock().expect("lock");
        let (_, body) = calls.last().expect("poll call");
        assert_eq!(body["data"]["poll"]["question"]["text"], "Pick feature");
        assert_eq!(body["data"]["poll"]["duration"], 12);
    }

    // 3. ENTITLEMENT_CREATE populates cache, ENTITLEMENT_DELETE revokes it
    let _ = router
        .dispatch_gateway_dispatch(
            Arc::clone(&client),
            Arc::clone(&cache),
            &GatewayDispatchKind::EntitlementCreate,
            json!({
                "id": "5002",
                "sku_id": "999888777",
                "application_id": "555",
                "user_id": "42",
                "deleted": false,
                "type": 8
            }),
        )
        .await
        .expect("entitlement create");
    assert_eq!(created_events.load(Ordering::SeqCst), 1);
    assert_eq!(router.entitlements().len(), 1);

    // Now even an interaction with empty `entitlements` passes via EntitlementCache!
    let _ = router
        .dispatch_interaction(
            Arc::clone(&client),
            Arc::clone(&cache),
            make_interaction("1003", json!([])),
        )
        .await
        .expect("dispatch cached");
    assert_eq!(granted_hits.load(Ordering::SeqCst), 2);

    // ENTITLEMENT_DELETE clears cache -> denied again
    let _ = router
        .dispatch_gateway_dispatch(
            Arc::clone(&client),
            Arc::clone(&cache),
            &GatewayDispatchKind::EntitlementDelete,
            json!({
                "id": "5002",
                "sku_id": "999888777",
                "application_id": "555",
                "user_id": "42",
                "deleted": true,
                "type": 8
            }),
        )
        .await
        .expect("entitlement delete");
    assert!(router.entitlements().is_empty());

    // 4. REST fallback (`require_entitlement_or_fetch`) fetches from `/applications/555/entitlements` and caches
    *mock.entitlements_response.lock().expect("lock") = json!([{
        "id": "5003",
        "sku_id": "999888777",
        "application_id": "555",
        "user_id": "42",
        "deleted": false,
        "type": 8
    }]);
    let ctx = Ctx::with_entitlements(
        Arc::clone(&client),
        Arc::clone(&cache),
        router.entitlements(),
        make_interaction("1004", json!([])),
    );
    let rest_grant = ctx
        .require_entitlement_or_fetch::<ProSku>()
        .await
        .expect("REST fallback grant");
    assert_eq!(rest_grant.sku_id(), ProSku::sku_id());
    assert_eq!(router.entitlements().len(), 1);
}
