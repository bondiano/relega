//! Integration tests for Discord hybrid prefix + slash commands (`HybridCtx`,
//! `HybridConfig`, `DiscordRouter::hybrid`, and `parse_prefix_command`).

use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use relega_discord::cache::InMemoryCache;
use relega_discord::client::{Client, PreparedRequest, RawResponse, RequestBody, Transport};
use relega_discord::types::{
    ChannelId, GatewayDispatchKind, GatewayIntents, Permissions, RoleId, UserId,
};
use relega_discord::{
    DiscordRouter, HybridConfig, HybridCtx, PrivilegedIntentError, RouteOutcome, SlashChoice,
    SlashCommands, SlashSubCommands, parse_prefix_command,
};
use serde_json::{Value, json};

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
        if op == "create_interaction_response" || op == "trigger_typing_indicator" {
            return ready(Ok(RawResponse {
                status: 204,
                body: Vec::new(),
            }));
        }
        let body = serde_json::to_vec(&json!({
            "id": "99001",
            "channel_id": "500",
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
        .expect("serialize message stub");
        ready(Ok(RawResponse { status: 200, body }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, SlashChoice)]
enum Severity {
    #[choice(name = "Low", value = "low")]
    Low,
    #[choice(name = "High", value = "high")]
    High,
}

#[derive(Debug, PartialEq, SlashSubCommands)]
enum RoleSub {
    #[command(description = "Assign a role to a user")]
    Add {
        #[arg(description = "Target user")]
        user: UserId,
        #[arg(description = "Role to assign")]
        role: RoleId,
    },
    #[command(description = "List configured roles")]
    List,
}

#[derive(Debug, PartialEq, SlashCommands)]
enum ModCmd {
    #[command(description = "Warn a member in a channel")]
    Warn {
        #[arg(description = "Target user")]
        target: UserId,
        #[arg(description = "Log channel")]
        channel: ChannelId,
        #[arg(description = "Severity level")]
        severity: Severity,
        #[arg(description = "Notify via DM?")]
        dm: bool,
        #[arg(description = "Reason text")]
        reason: String,
    },
    #[command(description = "Manage server roles")]
    Role(RoleSub),
    #[command(description = "Ping the bot")]
    Ping,
}

#[test]
fn prefix_parser_handles_mentions_choices_quotes_rest_text_and_subcommands() {
    let parsed = parse_prefix_command::<ModCmd>(
        "warn <@!42> <#77> high yes spamming referral links in general",
    )
    .expect("parse warn")
    .expect("matched warn");
    assert_eq!(
        parsed,
        ModCmd::Warn {
            target: UserId::new(42),
            channel: ChannelId::new(77),
            severity: Severity::High,
            dm: true,
            reason: String::from("spamming referral links in general"),
        }
    );

    // Quoted string with spaces and choice matched by display name ("Low").
    let quoted = parse_prefix_command::<ModCmd>(r#"WARN <@100> 200 Low false "hello \"world\"""#)
        .expect("parse quoted")
        .expect("matched warn");
    assert_eq!(
        quoted,
        ModCmd::Warn {
            target: UserId::new(100),
            channel: ChannelId::new(200),
            severity: Severity::Low,
            dm: false,
            reason: String::from(r#"hello "world""#),
        }
    );

    // Subcommands with user + role mentions.
    let sub = parse_prefix_command::<ModCmd>("role add <@55> <@&88>")
        .expect("parse subcommand")
        .expect("matched role");
    assert_eq!(
        sub,
        ModCmd::Role(RoleSub::Add {
            user: UserId::new(55),
            role: RoleId::new(88),
        })
    );

    let sub_list = parse_prefix_command::<ModCmd>("role list")
        .expect("parse subcommand list")
        .expect("matched role list");
    assert_eq!(sub_list, ModCmd::Role(RoleSub::List));

    // Unrelated command returns Ok(None).
    assert_eq!(
        parse_prefix_command::<ModCmd>("unknown_cmd 1 2").expect("no error"),
        None
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "end-to-end integration test covering slash, prefix, mention-prefix, bot ignore, parse error usage hint, and privileged intent guard"
)]
#[tokio::test]
async fn hybrid_router_dispatches_both_slash_and_prefix_and_enforces_message_content_intent() {
    let seen = Arc::new(Mutex::new(Vec::<(bool, String)>::new()));
    let seen_handler = Arc::clone(&seen);

    let config = HybridConfig::new("!")
        .with_prefix(".")
        .with_mention_prefix(UserId::new(999));

    let router: DiscordRouter<RecordingTransport> = DiscordRouter::new().hybrid_with_config(
        config,
        move |ctx: Arc<HybridCtx<_>>, cmd: ModCmd| {
            let seen = Arc::clone(&seen_handler);
            async move {
                let origin_is_slash = ctx.is_slash();
                match cmd {
                    ModCmd::Ping => {
                        ctx.defer().await?;
                        ctx.reply(format!(
                            "pong from {} ({})",
                            ctx.username(),
                            if origin_is_slash { "slash" } else { "prefix" }
                        ))
                        .await?;
                        seen.lock()
                            .expect("lock")
                            .push((origin_is_slash, String::from("ping")));
                    }
                    ModCmd::Role(RoleSub::Add { user, role }) => {
                        let _grant = ctx.require_perm(Permissions::MANAGE_ROLES)?;
                        ctx.reply(format!("added role {} to {}", role.get(), user.get()))
                            .await?;
                        seen.lock().expect("lock").push((
                            origin_is_slash,
                            format!("role:{}:{}", user.get(), role.get()),
                        ));
                    }
                    _ => {
                        ctx.reply("handled").await?;
                    }
                }
                Ok(())
            }
        },
    );

    // Hybrid prefix registration MUST infer privileged MESSAGE_CONTENT and refuse startup until opted in!
    let err = router
        .validated_intents()
        .expect_err("MESSAGE_CONTENT must be opted in");
    assert_eq!(
        err,
        PrivilegedIntentError {
            missing: GatewayIntents::MESSAGE_CONTENT
        }
    );
    let router = router.allow_privileged_intents(GatewayIntents::MESSAGE_CONTENT);
    let intents = router
        .validated_intents()
        .expect("intents valid after opt-in");
    assert!(intents.contains(GatewayIntents::GUILD_MESSAGES));
    assert!(intents.contains(GatewayIntents::MESSAGE_CONTENT));
    assert_eq!(router.command_specs().len(), 3);

    let transport = RecordingTransport::default();
    let client = Arc::new(Client::new(transport.clone()));
    let cache = Arc::new(InMemoryCache::with_defaults());

    // 1. Slash invocation of `/ping` -> routes via INTERACTION_CREATE.
    let slash_payload = json!({
        "id": "1001",
        "application_id": "2002",
        "type": 2,
        "token": "tok-slash",
        "guild_id": "300",
        "channel_id": "500",
        "member": {
            "user": { "id": "42", "username": "alice", "bot": false },
            "permissions": Permissions::MANAGE_ROLES.bits().to_string(),
            "roles": []
        },
        "data": {
            "id": "7001",
            "name": "ping",
            "type": 1
        }
    });
    let outcome_slash = router
        .dispatch_gateway_dispatch(
            Arc::clone(&client),
            Arc::clone(&cache),
            &GatewayDispatchKind::InteractionCreate,
            slash_payload,
        )
        .await
        .expect("slash dispatch");
    assert_eq!(outcome_slash, RouteOutcome::Handled);

    // 2. Prefix invocation via `!ping` -> routes via MESSAGE_CREATE with typing + CreateMessage reply!
    let prefix_payload = json!({
        "id": "8801",
        "channel_id": "500",
        "guild_id": "300",
        "author": { "id": "42", "username": "alice", "bot": false },
        "content": "!ping",
        "member": {
            "permissions": Permissions::MANAGE_ROLES.bits().to_string(),
            "roles": []
        }
    });
    let outcome_prefix = router
        .dispatch_gateway_dispatch(
            Arc::clone(&client),
            Arc::clone(&cache),
            &GatewayDispatchKind::MessageCreate,
            prefix_payload,
        )
        .await
        .expect("prefix dispatch");
    assert_eq!(outcome_prefix, RouteOutcome::Handled);

    // 3. Mention prefix invocation `<@999> role add <@77> <@&88>` with permission check!
    let mention_payload = json!({
        "id": "8802",
        "channel_id": "500",
        "guild_id": "300",
        "author": { "id": "42", "username": "alice", "bot": false },
        "content": "<@999> role add <@77> <@&88>",
        "member": {
            "permissions": Permissions::MANAGE_ROLES.bits().to_string(),
            "roles": []
        }
    });
    router
        .dispatch_gateway_dispatch(
            Arc::clone(&client),
            Arc::clone(&cache),
            &GatewayDispatchKind::MessageCreate,
            mention_payload,
        )
        .await
        .expect("mention dispatch");

    // 4. Bot messages MUST be ignored even with matching prefix.
    let bot_payload = json!({
        "id": "8803",
        "channel_id": "500",
        "guild_id": "300",
        "author": { "id": "999", "username": "relega-bot", "bot": true },
        "content": "!ping"
    });
    router
        .dispatch_gateway_dispatch(
            Arc::clone(&client),
            Arc::clone(&cache),
            &GatewayDispatchKind::MessageCreate,
            bot_payload,
        )
        .await
        .expect("bot ignored");

    // 5. Invalid arguments send a usage hint reply on prefix invocation.
    let bad_args_payload = json!({
        "id": "8804",
        "channel_id": "500",
        "guild_id": "300",
        "author": { "id": "42", "username": "alice", "bot": false },
        "content": ".warn not-a-user"
    });
    router
        .dispatch_gateway_dispatch(
            Arc::clone(&client),
            Arc::clone(&cache),
            &GatewayDispatchKind::MessageCreate,
            bad_args_payload,
        )
        .await
        .expect("bad args handled");

    assert_eq!(
        *seen.lock().expect("lock"),
        vec![
            (true, String::from("ping")),
            (false, String::from("ping")),
            (false, String::from("role:77:88")),
        ]
    );

    let captured = transport.captured();
    assert!(
        captured
            .iter()
            .any(|r| r.operation_id == "trigger_typing_indicator"),
        "prefix defer() must trigger channel typing indicator"
    );
    let created_contents: Vec<String> = captured
        .iter()
        .filter(|r| r.operation_id == "create_message")
        .filter_map(|r| {
            let RequestBody::Json(bytes) = &r.body else {
                return None;
            };
            let v: Value = serde_json::from_slice(bytes).ok()?;
            v.get("content").and_then(Value::as_str).map(str::to_owned)
        })
        .collect();
    assert_eq!(created_contents.len(), 3);
    assert_eq!(created_contents[0], "pong from alice (prefix)");
    assert_eq!(created_contents[1], "added role 88 to 77");
    assert!(
        created_contents[2].contains("Usage: `.warn <target> <channel> <severity> <dm> <reason>`"),
        "unexpected error reply: {}",
        created_contents[2]
    );
}
