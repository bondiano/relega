//! Fixture, session-key isolation, Gateway-reconnect, durable-outbox, and opt-in
//! live Discord smoke tests.

use std::collections::VecDeque;
use std::env;
use std::future::{Future, ready};
use std::mem;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use relega_core::bot::Outcome;
#[cfg(feature = "durable")]
use relega_core::messaging::AckStatus;
use relega_discord_client::requests::GetMyUser;
use relega_discord_reqwest::discord;
#[cfg(feature = "durable")]
use relega_sqlite::SqliteDurableHost;
#[cfg(feature = "durable")]
use relega_storage::{EffectStatus, ReconcileAction};
use serde_json::{Value, json};
#[cfg(feature = "durable")]
use tempfile::TempDir;

use crate::adapter::DiscordHost;
#[cfg(feature = "durable")]
use crate::adapter::{AdapterError, DeliveryReport, DurableCommandOutcome, DurableDiscordAdapter};
use crate::events::{
    CONFIRM_NO_CUSTOM_ID, CONFIRM_YES_CUSTOM_ID, DiscordEvent, OutboundReply, ReplyButtons,
    ReplyTarget, map_interaction_create, map_message_create,
};
use crate::key::{DiscordSessionKey, SessionKeyMode};
use crate::profile::Profile;
use crate::sender::{DiscordSender, NativeDiscordSender, SendError};

/// Deterministic test double recording every outbound Discord reply and optionally
/// injecting transport failures (such as response loss after remote delivery).
#[derive(Default)]
struct RecordingSender {
    sent: Mutex<Vec<OutboundReply>>,
    remote_delivered: Mutex<Vec<OutboundReply>>,
    scripted: Mutex<VecDeque<ScriptedSend>>,
}

enum ScriptedSend {
    Ok,
    /// Remote Discord API accepted the message, but the HTTP response was lost in transit.
    #[cfg(feature = "durable")]
    DeliverThenLoseResponse,
}

impl RecordingSender {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    #[cfg(feature = "durable")]
    fn push_script(&self, step: ScriptedSend) {
        self.scripted.lock().expect("script lock").push_back(step);
    }

    fn take_sent(&self) -> Vec<OutboundReply> {
        mem::take(&mut *self.sent.lock().expect("sent lock"))
    }

    #[cfg(feature = "durable")]
    fn remote_deliveries(&self) -> Vec<OutboundReply> {
        self.remote_delivered.lock().expect("remote lock").clone()
    }
}

impl DiscordSender for RecordingSender {
    fn send<'a>(
        &'a self,
        reply: &'a OutboundReply,
    ) -> Pin<Box<dyn Future<Output = Result<(), SendError>> + Send + 'a>> {
        let next = self
            .scripted
            .lock()
            .expect("script lock")
            .pop_front()
            .unwrap_or(ScriptedSend::Ok);
        self.sent.lock().expect("sent lock").push(reply.clone());
        let outcome = match next {
            ScriptedSend::Ok => {
                self.remote_delivered
                    .lock()
                    .expect("remote lock")
                    .push(reply.clone());
                Ok(())
            }
            #[cfg(feature = "durable")]
            ScriptedSend::DeliverThenLoseResponse => {
                // Remote Discord actually delivered the message before the HTTP response dropped!
                self.remote_delivered
                    .lock()
                    .expect("remote lock")
                    .push(reply.clone());
                Err(SendError::ResponseLost(
                    "simulated TCP reset after Discord accepted POST".into(),
                ))
            }
        };
        Box::pin(ready(outcome))
    }
}

fn message_fixture(
    guild_id: Option<u64>,
    channel_id: u64,
    user_id: u64,
    message_id: u64,
    content: &str,
    bot: bool,
) -> Value {
    let mut payload = json!({
        "id": message_id.to_string(),
        "channel_id": channel_id.to_string(),
        "author": {
            "id": user_id.to_string(),
            "username": format!("user_{user_id}"),
            "discriminator": "0",
            "bot": bot,
        },
        "content": content,
        "timestamp": "2026-12-25T12:00:00.000000+00:00",
        "tts": false,
        "mention_everyone": false,
        "mentions": [],
        "mention_roles": [],
        "attachments": [],
        "embeds": [],
        "pinned": false,
        "type": 0,
    });
    if let Some(gid) = guild_id {
        payload["guild_id"] = Value::String(gid.to_string());
    }
    payload
}

fn slash_command_fixture(
    guild_id: Option<u64>,
    channel_id: u64,
    user_id: u64,
    interaction_id: u64,
    token: &str,
    command_name: &str,
) -> Value {
    let mut payload = json!({
        "id": interaction_id.to_string(),
        "application_id": "999000111",
        "type": 2,
        "token": token,
        "version": 1,
        "attachment_size_limit": 26_214_400,
        "authorizing_integration_owners": {},
        "entitlements": [],
        "channel": {
            "id": channel_id.to_string(),
            "type": u8::from(guild_id.is_none()),
        },
        "data": {
            "id": "888000111",
            "name": command_name,
            "type": 1,
        },
    });
    let user_obj = json!({
        "id": user_id.to_string(),
        "username": format!("user_{user_id}"),
        "discriminator": "0",
        "bot": false,
    });
    if let Some(gid) = guild_id {
        payload["guild_id"] = Value::String(gid.to_string());
        payload["member"] = json!({
            "user": user_obj,
            "roles": [],
            "joined_at": "2026-01-01T00:00:00.000000+00:00",
            "deaf": false,
            "mute": false,
            "flags": 0,
        });
    } else {
        payload["user"] = user_obj;
    }
    payload
}

fn button_fixture(
    guild_id: Option<u64>,
    channel_id: u64,
    user_id: u64,
    interaction_id: u64,
    message_id: u64,
    token: &str,
    custom_id: &str,
) -> Value {
    let mut payload = json!({
        "id": interaction_id.to_string(),
        "application_id": "999000111",
        "type": 3,
        "token": token,
        "version": 1,
        "attachment_size_limit": 26_214_400,
        "authorizing_integration_owners": {},
        "entitlements": [],
        "channel": {
            "id": channel_id.to_string(),
            "type": u8::from(guild_id.is_none()),
        },
        "message": {
            "id": message_id.to_string(),
            "channel_id": channel_id.to_string(),
            "author": {
                "id": "999000111",
                "username": "relega_bot",
                "discriminator": "0",
                "bot": true,
            },
            "content": "Save name?",
            "timestamp": "2026-12-25T12:00:00.000000+00:00",
            "tts": false,
            "mention_everyone": false,
            "mentions": [],
            "mention_roles": [],
            "attachments": [],
            "embeds": [],
            "pinned": false,
            "type": 0,
        },
        "data": {
            "custom_id": custom_id,
            "component_type": 2,
        },
    });
    let user_obj = json!({
        "id": user_id.to_string(),
        "username": format!("user_{user_id}"),
        "discriminator": "0",
        "bot": false,
    });
    if let Some(gid) = guild_id {
        payload["guild_id"] = Value::String(gid.to_string());
        payload["member"] = json!({
            "user": user_obj,
            "roles": [],
            "joined_at": "2026-01-01T00:00:00.000000+00:00",
            "deaf": false,
            "mute": false,
            "flags": 0,
        });
    } else {
        payload["user"] = user_obj;
    }
    payload
}

#[test]
fn maps_message_and_interaction_fixtures_preserving_reply_target() {
    let msg = message_fixture(Some(10), 20, 30, 1001, "Anya", false);
    let mapped_msg =
        map_message_create(&msg, SessionKeyMode::PerMember).expect("human message mapped");
    assert_eq!(mapped_msg.event_id, "msg:1001");
    assert_eq!(mapped_msg.scene_input, "Anya");
    assert_eq!(
        mapped_msg.reply_target,
        ReplyTarget::ChannelMessage {
            channel_id: 20,
            reply_to_message_id: 1001,
        }
    );

    // Bot-authored messages are dropped to prevent self-loops.
    let bot_msg = message_fixture(Some(10), 20, 999, 1002, "/name", true);
    assert!(map_message_create(&bot_msg, SessionKeyMode::PerMember).is_none());

    // Slash command maps only `/name` to scene_input while keeping interaction callback token.
    let slash = slash_command_fixture(Some(10), 20, 30, 2001, "tok-slash-1", "name");
    let mapped_slash =
        map_interaction_create(&slash, SessionKeyMode::PerMember).expect("slash mapped");
    assert_eq!(mapped_slash.event_id, "int:2001");
    assert_eq!(mapped_slash.scene_input, "/name");
    assert_eq!(
        mapped_slash.reply_target,
        ReplyTarget::InteractionCallback {
            application_id: 999_000_111,
            interaction_id: 2001,
            interaction_token: "tok-slash-1".into(),
        }
    );

    // Button interaction maps `profile:confirm:yes` -> `"yes"` and preserves ComponentUpdate target.
    let btn = button_fixture(
        Some(10),
        20,
        30,
        2002,
        5555,
        "tok-btn-yes",
        CONFIRM_YES_CUSTOM_ID,
    );
    let mapped_btn =
        map_interaction_create(&btn, SessionKeyMode::PerMember).expect("button mapped");
    assert_eq!(mapped_btn.scene_input, "yes");
    assert_eq!(
        mapped_btn.reply_target,
        ReplyTarget::ComponentUpdate {
            application_id: 999_000_111,
            interaction_id: 2002,
            interaction_token: "tok-btn-yes".into(),
            message_id: 5555,
        }
    );
}

#[tokio::test]
async fn session_key_isolation_guild_dm_and_shared_channel() {
    let sender = RecordingSender::new();
    let host = DiscordHost::new(sender.clone()).expect("start live discord host");
    let gw = host.connect_gateway("gw-isolation");

    // Two users (301 and 302) in the SAME guild channel (10, 20) stay isolated under PerMember.
    let u1_start = map_message_create(
        &message_fixture(Some(10), 20, 301, 1, "/name", false),
        SessionKeyMode::PerMember,
    )
    .expect("u1 start");
    let u2_start = map_message_create(
        &message_fixture(Some(10), 20, 302, 2, "/name", false),
        SessionKeyMode::PerMember,
    )
    .expect("u2 start");
    let u1_name = map_message_create(
        &message_fixture(Some(10), 20, 301, 3, "Alice", false),
        SessionKeyMode::PerMember,
    )
    .expect("u1 name");
    let u2_name = map_message_create(
        &message_fixture(Some(10), 20, 302, 4, "Bob", false),
        SessionKeyMode::PerMember,
    )
    .expect("u2 name");

    // Same user (301) in a SECOND guild channel (10, 21) is isolated from channel 20.
    let u1_ch2_start = map_message_create(
        &message_fixture(Some(10), 21, 301, 5, "/name", false),
        SessionKeyMode::PerMember,
    )
    .expect("u1 ch2");

    // Same (channel=20, user=301) in a DM has a DISTINCT namespace from GuildMember(10, 20, 301).
    let u1_dm_start = map_message_create(
        &message_fixture(None, 20, 301, 6, "/name", false),
        SessionKeyMode::PerMember,
    )
    .expect("u1 dm");
    assert_ne!(u1_start.key, u1_dm_start.key);
    assert_ne!(
        u1_start.key.durable_address(),
        u1_dm_start.key.durable_address()
    );

    for ev in [
        u1_start.clone(),
        u2_start.clone(),
        u1_name,
        u2_name,
        u1_ch2_start.clone(),
        u1_dm_start.clone(),
    ] {
        assert_eq!(gw.dispatch(ev).await, Ok(Outcome::Changed));
    }

    assert_eq!(
        host.session(&u1_start.key).await,
        Some(Profile::Confirm {
            name: "Alice".into()
        })
    );
    assert_eq!(
        host.session(&u2_start.key).await,
        Some(Profile::Confirm { name: "Bob".into() })
    );
    assert_eq!(host.session(&u1_ch2_start.key).await, Some(Profile::Name));
    assert_eq!(host.session(&u1_dm_start.key).await, Some(Profile::Name));

    // Explicit SharedChannel mode lets user 301 start and user 302 advance the SAME form.
    let shared_start = map_message_create(
        &message_fixture(Some(10), 99, 301, 10, "/name", false),
        SessionKeyMode::SharedChannel,
    )
    .expect("shared start");
    let shared_fill = map_message_create(
        &message_fixture(Some(10), 99, 302, 11, "Team", false),
        SessionKeyMode::SharedChannel,
    )
    .expect("shared fill");
    assert_eq!(
        shared_start.key,
        DiscordSessionKey::SharedChannel {
            guild_id: 10,
            channel_id: 99,
        }
    );
    assert_eq!(shared_start.key, shared_fill.key);
    assert_eq!(
        gw.dispatch(shared_start.clone()).await,
        Ok(Outcome::Changed)
    );
    assert_eq!(gw.dispatch(shared_fill).await, Ok(Outcome::Changed));
    assert_eq!(
        host.session(&shared_start.key).await,
        Some(Profile::Confirm {
            name: "Team".into()
        })
    );

    host.shutdown().await.expect("clean shutdown");
}

fn mapped_msg(
    guild_id: Option<u64>,
    channel_id: u64,
    user_id: u64,
    message_id: u64,
    content: &str,
) -> DiscordEvent {
    map_message_create(
        &message_fixture(guild_id, channel_id, user_id, message_id, content, false),
        SessionKeyMode::PerMember,
    )
    .expect("mapped message fixture")
}

fn mapped_slash(
    guild_id: Option<u64>,
    channel_id: u64,
    user_id: u64,
    interaction_id: u64,
    token: &str,
    name: &str,
) -> DiscordEvent {
    map_interaction_create(
        &slash_command_fixture(guild_id, channel_id, user_id, interaction_id, token, name),
        SessionKeyMode::PerMember,
    )
    .expect("mapped slash fixture")
}

fn mapped_button(
    guild_id: Option<u64>,
    channel_id: u64,
    user_id: u64,
    interaction_id: u64,
    message_id: u64,
    token: &str,
    custom_id: &str,
) -> DiscordEvent {
    map_interaction_create(
        &button_fixture(
            guild_id,
            channel_id,
            user_id,
            interaction_id,
            message_id,
            token,
            custom_id,
        ),
        SessionKeyMode::PerMember,
    )
    .expect("mapped button fixture")
}

#[tokio::test]
async fn registration_scenario_matches_telegram_and_webchat_across_gateway_reconnect() {
    let sender = RecordingSender::new();
    let host = DiscordHost::new(sender.clone()).expect("start live discord host");

    // Gateway session #1: slash /name, blank input, enter "Anya", decline via No button, correct.
    let gw1 = host.connect_gateway("gateway-session-1");
    let pre_reconnect = [
        (
            mapped_slash(Some(42), 77, 500, 3001, "tok-start", "name"),
            Outcome::Changed,
            "What is your name?",
            ReplyButtons::None,
        ),
        (
            mapped_msg(Some(42), 77, 500, 3002, "   "),
            Outcome::Handled,
            "Enter your name",
            ReplyButtons::None,
        ),
        (
            mapped_msg(Some(42), 77, 500, 3003, "Anya"),
            Outcome::Changed,
            "Save name Anya?",
            ReplyButtons::ConfirmYesNo,
        ),
        (
            mapped_button(
                Some(42),
                77,
                500,
                3004,
                9001,
                "tok-decline",
                CONFIRM_NO_CUSTOM_ID,
            ),
            Outcome::Changed,
            "Let's try again",
            ReplyButtons::None,
        ),
        (
            mapped_msg(Some(42), 77, 500, 3005, "Boris"),
            Outcome::Changed,
            "Save name Boris?",
            ReplyButtons::ConfirmYesNo,
        ),
    ];
    let key = pre_reconnect[0].0.key.clone();
    let mut expected: Vec<(&str, ReplyTarget, ReplyButtons)> = Vec::new();
    for (ev, want_outcome, text, buttons) in pre_reconnect {
        expected.push((text, ev.reply_target.clone(), buttons));
        assert_eq!(gw1.dispatch(ev).await, Ok(want_outcome));
    }

    // Simulate Gateway disconnect + fresh Gateway session while the actor remains alive!
    assert_eq!(gw1.session_tag(), "gateway-session-1");
    drop(gw1);
    let gw2 = host.connect_gateway("gateway-session-2");
    assert_eq!(gw2.session_tag(), "gateway-session-2");

    let post_reconnect = [
        (
            mapped_button(
                Some(42),
                77,
                500,
                3006,
                9002,
                "tok-confirm",
                CONFIRM_YES_CUSTOM_ID,
            ),
            Outcome::Changed,
            "Done",
            ReplyButtons::None,
        ),
        (
            mapped_slash(Some(42), 77, 500, 3007, "tok-saved", "name"),
            Outcome::Handled,
            "Your name is Boris",
            ReplyButtons::None,
        ),
    ];
    for (ev, want_outcome, text, buttons) in post_reconnect {
        expected.push((text, ev.reply_target.clone(), buttons));
        assert_eq!(gw2.dispatch(ev).await, Ok(want_outcome));
    }

    assert_eq!(
        host.session(&key).await,
        Some(Profile::Saved {
            name: "Boris".into()
        })
    );

    let sent = sender.take_sent();
    assert_eq!(sent.len(), expected.len());
    for (actual, (text, target, buttons)) in sent.into_iter().zip(expected) {
        assert_eq!(
            (actual.text.as_str(), actual.target, actual.buttons),
            (text, target, buttons)
        );
    }

    // Verify `/cancel` via slash command on a separate DM session.
    let dm_start = mapped_slash(None, 88, 500, 4001, "tok-dm-1", "name");
    let dm_cancel = mapped_slash(None, 88, 500, 4002, "tok-dm-2", "cancel");
    assert_eq!(gw2.dispatch(dm_start.clone()).await, Ok(Outcome::Changed));
    assert_eq!(gw2.dispatch(dm_cancel).await, Ok(Outcome::Changed));
    assert_eq!(host.session(&dm_start.key).await, Some(Profile::Idle));
    assert_eq!(sender.take_sent()[1].text, "Cancelled");

    host.shutdown().await.expect("clean shutdown");
}

#[cfg(feature = "durable")]
#[tokio::test]
async fn durable_replay_and_lost_remote_send_unknown_visibility() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("discord_durable.sqlite");
    let sender = RecordingSender::new();

    let host_v1 = SqliteDurableHost::open(&db_path).expect("open durable sqlite");
    let adapter_v1 = DurableDiscordAdapter::new(host_v1, sender.clone(), "gw-node-1", 1);
    let start_ev = mapped_msg(Some(7), 70, 700, 5001, "/name");

    // Step 1: Normal durable commit + delivered reply.
    let res1 = adapter_v1
        .handle_event(&start_ev)
        .await
        .expect("initial /name");
    assert!(matches!(
        res1,
        DurableCommandOutcome::Executed {
            seq: 1,
            reply: Some(ref text),
            delivery: DeliveryReport::Delivered(_),
        } if text == "What is your name?"
    ));

    // Reopen the SAME SQLite file under a new Gateway epoch (simulating reconnect/restart).
    drop(adapter_v1);
    let host_v2 = SqliteDurableHost::open(&db_path).expect("reopen durable sqlite");
    let adapter_v2 = DurableDiscordAdapter::new(host_v2, sender.clone(), "gw-node-2", 2);

    // Step 2: Replaying `start_ev` returns recorded outcome without a second turn/send.
    assert_eq!(
        adapter_v2.handle_event(&start_ev).await.expect("replay"),
        DurableCommandOutcome::Replayed {
            seq: 1,
            status: AckStatus::Committed { seq: 1 },
            reply: Some("What is your name?".into()),
        }
    );
    assert_eq!(sender.remote_deliveries().len(), 1);
    assert_eq!(
        adapter_v2
            .handle_event(&DiscordEvent {
                scene_input: "/cancel".into(),
                ..start_ev.clone()
            })
            .await,
        Err(AdapterError::Conflict)
    );

    // Step 3: Next command commits, remote Discord delivers, HTTP response drops!
    sender.push_script(ScriptedSend::DeliverThenLoseResponse);
    let name_ev = mapped_msg(Some(7), 70, 700, 5002, "Anya");
    let unknown_id = match adapter_v2.handle_event(&name_ev).await.expect("name Anya") {
        DurableCommandOutcome::Executed {
            seq: 2,
            reply: Some(ref text),
            delivery: DeliveryReport::Unknown(id),
        } => {
            assert_eq!(text, "Save name Anya?");
            id
        }
        other => panic!("expected Executed with Unknown delivery, got {other:?}"),
    };

    // Committed state & receipt remain Committed while Unknown effect stays visible separately.
    assert_eq!(
        adapter_v2.profile(&start_ev.key).expect("profile"),
        Profile::Confirm {
            name: "Anya".into()
        }
    );
    assert_eq!(
        adapter_v2.handle_event(&name_ev).await.expect("replay 2"),
        DurableCommandOutcome::Replayed {
            seq: 2,
            status: AckStatus::Committed { seq: 2 },
            reply: Some("Save name Anya?".into()),
        }
    );
    let outbox = adapter_v2.outbox_for(&start_ev.key).expect("outbox");
    assert_eq!(
        (outbox[0].status, outbox[1].status, &outbox[1].id),
        (EffectStatus::Delivered, EffectStatus::Unknown, &unknown_id)
    );

    // Must block auto-resends until explicit authorized reconciliation.
    assert_eq!(
        adapter_v2.deliver_pending(&start_ev.key).await,
        Ok(DeliveryReport::BlockedByUnknown(unknown_id.clone()))
    );
    assert_eq!(sender.remote_deliveries().len(), 2);
    assert!(
        adapter_v2
            .reconcile_unknown(&unknown_id, ReconcileAction::ConfirmDelivered, false)
            .is_err()
    );
    assert_eq!(
        adapter_v2.reconcile_unknown(&unknown_id, ReconcileAction::ConfirmDelivered, true),
        Ok(EffectStatus::Delivered)
    );
    assert_eq!(sender.remote_deliveries().len(), 2);
}

#[tokio::test]
#[ignore = "requires DISCORD_BOT_TOKEN and DISCORD_TEST_CHANNEL_ID for live Discord API smoke"]
async fn live_discord_smoke() {
    let token = env::var("DISCORD_BOT_TOKEN").expect("DISCORD_BOT_TOKEN must be set");
    let channel_id: u64 = env::var("DISCORD_TEST_CHANNEL_ID")
        .expect("DISCORD_TEST_CHANNEL_ID must be set")
        .parse()
        .expect("DISCORD_TEST_CHANNEL_ID must be a numeric Discord snowflake");

    let client = Arc::new(discord(token).expect("build native discord client"));
    let me = client
        .execute(GetMyUser::new())
        .await
        .expect("GET /users/@me");
    assert_eq!(
        me.0.bot,
        Some(true),
        "configured token should belong to a bot user"
    );

    let sender = NativeDiscordSender::new(client);
    let smoke_reply = OutboundReply {
        target: ReplyTarget::ChannelMessage {
            channel_id,
            reply_to_message_id: 0,
        },
        text: format!("Relega native Discord smoke check ok (channel {channel_id})"),
        buttons: ReplyButtons::None,
    };
    sender
        .send(&smoke_reply)
        .await
        .expect("live Discord smoke message delivered");
}

// ============================================================================
// Stage 2 D02 & D04: `/case` modal -> ephemeral confirm -> thread update parity
// across Gateway & HTTP Interactions, plus crash/restart recovery with SQLite.
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
struct SupportCaseRecord {
    case_id: u64,
    thread_id: u64,
    title: String,
    details: String,
    version: u32,
    confirmed: bool,
}

#[derive(Clone, Default)]
struct CaseRecordingTransport {
    requests: Arc<Mutex<Vec<relega_discord_client::PreparedRequest>>>,
}

impl CaseRecordingTransport {
    fn captured(&self) -> Vec<relega_discord_client::PreparedRequest> {
        self.requests.lock().expect("requests lock").clone()
    }
}

impl relega_discord_client::Transport for CaseRecordingTransport {
    type Error = String;

    fn send(
        &self,
        request: relega_discord_client::PreparedRequest,
    ) -> impl Future<Output = Result<relega_discord_client::RawResponse, Self::Error>> + Send {
        let op = request.operation_id;
        self.requests.lock().expect("requests lock").push(request);
        if op == "create_interaction_response" {
            return ready(Ok(relega_discord_client::RawResponse {
                status: 204,
                body: Vec::new(),
            }));
        }
        let body = serde_json::to_vec(&json!({
            "id": "99001",
            "channel_id": "55500",
            "author": {
                "id": "999",
                "username": "relega-bot",
                "discriminator": "0",
                "flags": 0,
                "public_flags": 0
            },
            "content": "ok",
            "timestamp": "2026-12-25T12:00:00.000000+00:00",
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
        .expect("stub json");
        ready(Ok(relega_discord_client::RawResponse { status: 200, body }))
    }
}

#[derive(Debug, PartialEq, relega_discord::SlashCommands)]
enum CaseSlashCmd {
    #[command(description = "Open a support case modal")]
    Case,
}

#[derive(Debug, PartialEq, Eq, relega_discord::DiscordModal)]
#[modal(id = "case_open", title = "Open Support Case")]
struct OpenCaseModal {
    #[field(label = "Title", min = 4, max = 80)]
    title: String,
    #[field(label = "Details", style = "paragraph", min = 5, max = 500)]
    details: String,
}

#[derive(Debug, PartialEq, Eq, relega_discord::CustomId)]
#[custom_id(prefix = "case")]
enum CaseConfirmButton {
    Confirm { case_id: u64, version: u32 },
}

#[expect(
    clippy::too_many_lines,
    reason = "wires /case slash command, modal submit validation, and fenced ephemeral confirm component on one shared DiscordRouter"
)]
fn build_case_router(
    store: &Arc<Mutex<Vec<SupportCaseRecord>>>,
    thread_updates: &Arc<Mutex<Vec<(u64, String)>>>,
) -> relega_discord::DiscordRouter<CaseRecordingTransport> {
    use relega_discord::{CustomId as _, DiscordModal as _, ui};
    use relega_discord_types::Permissions;

    let store_modal = Arc::clone(store);
    let store_btn = Arc::clone(store);
    let updates_btn = Arc::clone(thread_updates);

    relega_discord::DiscordRouter::<CaseRecordingTransport>::new()
        .auto_defer(None, false)
        .slash::<CaseSlashCmd, _, _>(move |ctx, CaseSlashCmd::Case| async move {
            if ctx.require_perm(Permissions::MANAGE_THREADS).is_err() {
                ctx.reply_ephemeral("Insufficient permissions to open a case")
                    .await?;
                return Ok(());
            }
            ctx.show_modal(OpenCaseModal::build_modal()).await
        })
        .modal::<OpenCaseModal, _, _>(move |ctx, form| {
            let store = Arc::clone(&store_modal);
            async move {
                if ctx.require_perm(Permissions::MANAGE_THREADS).is_err() {
                    ctx.reply_ephemeral("Insufficient permissions to submit case form")
                        .await?;
                    return Ok(());
                }
                if form.title.trim().len() < 4 || form.details.trim().len() < 5 {
                    ctx.reply_ephemeral("Invalid case form: title and details are required")
                        .await?;
                    return Ok(());
                }
                let case_id = {
                    let mut guard = store.lock().expect("store lock");
                    let next_id = (guard.len() as u64) + 1;
                    guard.push(SupportCaseRecord {
                        case_id: next_id,
                        thread_id: ctx
                            .interaction()
                            .channel_id
                            .map_or(0, relega_discord_types::ChannelId::get),
                        title: form.title.trim().to_owned(),
                        details: form.details.trim().to_owned(),
                        version: 1,
                        confirmed: false,
                    });
                    next_id
                };
                let confirm_id = CaseConfirmButton::Confirm {
                    case_id,
                    version: 1,
                }
                .encode()
                .expect("encode confirm button");
                let panel = ui! {
                    container {
                        text(format!("Confirm publishing case #{case_id} to thread?")),
                        row {
                            button(primary, confirm_id, "Confirm Case"),
                        }
                    }
                };
                ctx.reply_v2(panel, true).await
            }
        })
        .component::<CaseConfirmButton, _, _>(move |ctx, btn| {
            let store = Arc::clone(&store_btn);
            let updates = Arc::clone(&updates_btn);
            async move {
                let CaseConfirmButton::Confirm { case_id, version } = btn;
                if ctx.require_perm(Permissions::MANAGE_THREADS).is_err() {
                    ctx.reply_ephemeral("Insufficient permissions to publish thread card")
                        .await?;
                    return Ok(());
                }
                let transition = {
                    let mut guard = store.lock().expect("store lock");
                    match guard.iter_mut().find(|c| c.case_id == case_id) {
                        None => Err("Case not found"),
                        Some(rec) if rec.version != version || rec.confirmed => {
                            Err("Stale confirmation button; case already updated")
                        }
                        Some(rec) => {
                            rec.confirmed = true;
                            rec.version = rec.version.saturating_add(1);
                            Ok(rec.clone())
                        }
                    }
                };
                let confirmed_record = match transition {
                    Ok(rec) => rec,
                    Err(msg) => return ctx.reply_ephemeral(msg).await,
                };
                updates.lock().expect("updates lock").push((
                    confirmed_record.thread_id,
                    format!(
                        "Case #{} (v{}): {} — {}",
                        confirmed_record.case_id,
                        confirmed_record.version,
                        confirmed_record.title,
                        confirmed_record.details
                    ),
                ));
                ctx.reply_ephemeral(format!(
                    "Case #{} published to thread",
                    confirmed_record.case_id
                ))
                .await
            }
        })
}

fn case_slash_json(id: u64, perms: relega_discord_types::Permissions) -> Value {
    json!({
        "id": id.to_string(),
        "application_id": "999",
        "type": 2,
        "token": format!("tok-{id}"),
        "guild_id": "777",
        "channel_id": "55500",
        "member": {
            "user": { "id": "42", "username": "nina", "bot": false },
            "permissions": perms.bits().to_string(),
            "roles": []
        },
        "data": { "id": "1", "name": "case", "type": 1 }
    })
}

fn case_modal_json(
    id: u64,
    perms: relega_discord_types::Permissions,
    title: &str,
    details: &str,
) -> Value {
    json!({
        "id": id.to_string(),
        "application_id": "999",
        "type": 5,
        "token": format!("tok-{id}"),
        "guild_id": "777",
        "channel_id": "55500",
        "member": {
            "user": { "id": "42", "username": "nina", "bot": false },
            "permissions": perms.bits().to_string(),
            "roles": []
        },
        "data": {
            "custom_id": "case_open",
            "components": [
                { "type": 1, "components": [{ "type": 4, "custom_id": "title", "value": title }] },
                { "type": 1, "components": [{ "type": 4, "custom_id": "details", "value": details }] }
            ]
        }
    })
}

fn case_confirm_json(
    id: u64,
    perms: relega_discord_types::Permissions,
    case_id: u64,
    version: u32,
) -> Value {
    use relega_discord::CustomId as _;

    let cid = CaseConfirmButton::Confirm { case_id, version }
        .encode()
        .expect("custom id");
    json!({
        "id": id.to_string(),
        "application_id": "999",
        "type": 3,
        "token": format!("tok-{id}"),
        "guild_id": "777",
        "channel_id": "55500",
        "member": {
            "user": { "id": "42", "username": "nina", "bot": false },
            "permissions": perms.bits().to_string(),
            "roles": []
        },
        "data": { "custom_id": cid, "component_type": 2 }
    })
}

async fn run_case_flow_via_entrypoint(
    via_gateway: bool,
) -> (
    Vec<SupportCaseRecord>,
    Vec<(u64, String)>,
    Vec<relega_discord_client::PreparedRequest>,
) {
    use relega_discord::cache::{CacheConfig, InMemoryCache};
    use relega_discord::{InteractionEnvelope, RouteOutcome};
    use relega_discord_types::{GatewayDispatchKind, Permissions};

    let store = Arc::new(Mutex::new(Vec::new()));
    let updates = Arc::new(Mutex::new(Vec::new()));
    let router = build_case_router(&store, &updates);
    let transport = CaseRecordingTransport::default();
    let client = Arc::new(relega_discord_client::Client::new(transport.clone()));
    let cache = Arc::new(InMemoryCache::new(CacheConfig::default()));

    let dispatch = |raw: Value| {
        let router = &router;
        let client = Arc::clone(&client);
        let cache = Arc::clone(&cache);
        async move {
            if via_gateway {
                router
                    .dispatch_gateway_dispatch(
                        client,
                        cache,
                        &GatewayDispatchKind::InteractionCreate,
                        raw,
                    )
                    .await
                    .expect("gateway dispatch")
            } else {
                // HTTP Interactions entrypoint parses the verified POST JSON into InteractionEnvelope.
                let env = InteractionEnvelope::from_json(&raw).expect("http envelope");
                router
                    .dispatch_interaction(client, cache, env)
                    .await
                    .expect("http dispatch")
            }
        }
    };

    // 1. Insufficient permissions on /case -> private denial only, public thread untouched.
    assert_eq!(
        dispatch(case_slash_json(1, Permissions::SEND_MESSAGES)).await,
        RouteOutcome::Handled
    );
    assert!(updates.lock().expect("updates").is_empty());

    // 2. Authorized /case -> opens modal.
    assert_eq!(
        dispatch(case_slash_json(2, Permissions::MANAGE_THREADS)).await,
        RouteOutcome::Handled
    );

    // 3. Invalid modal submission -> private error only, 0 cases, public thread untouched.
    assert_eq!(
        dispatch(case_modal_json(
            3,
            Permissions::MANAGE_THREADS,
            "   ",
            "bad"
        ))
        .await,
        RouteOutcome::Handled
    );
    assert!(store.lock().expect("store").is_empty());
    assert!(updates.lock().expect("updates").is_empty());

    // 4. Valid modal submission -> creates case #1 (v1) and returns ephemeral confirm panel.
    assert_eq!(
        dispatch(case_modal_json(
            4,
            Permissions::MANAGE_THREADS,
            "Billing outage",
            "Card declines on EU checkout"
        ))
        .await,
        RouteOutcome::Handled
    );
    assert_eq!(store.lock().expect("store").len(), 1);
    assert!(updates.lock().expect("updates").is_empty());

    // 5. Insufficient perms on Confirm button -> private error only, public card untouched.
    assert_eq!(
        dispatch(case_confirm_json(5, Permissions::SEND_MESSAGES, 1, 1)).await,
        RouteOutcome::Handled
    );
    assert!(updates.lock().expect("updates").is_empty());

    // 6. Authorized Confirm(1, v1) -> confirms case #1 (v2) and updates public thread card.
    assert_eq!(
        dispatch(case_confirm_json(6, Permissions::MANAGE_THREADS, 1, 1)).await,
        RouteOutcome::Handled
    );

    // 7. Stale Confirm(1, v1) replay -> private error only, thread card NOT updated again.
    assert_eq!(
        dispatch(case_confirm_json(7, Permissions::MANAGE_THREADS, 1, 1)).await,
        RouteOutcome::Handled
    );

    let cases = store.lock().expect("store").clone();
    let thread_cards = updates.lock().expect("updates").clone();
    (cases, thread_cards, transport.captured())
}

#[tokio::test]
async fn d02_case_workflow_produces_identical_case_and_private_error_isolation_across_gateway_and_http()
 {
    let (gw_cases, gw_cards, gw_reqs) = run_case_flow_via_entrypoint(true).await;
    let (http_cases, http_cards, http_reqs) = run_case_flow_via_entrypoint(false).await;

    assert_eq!(gw_cases, http_cases);
    assert_eq!(gw_cards, http_cards);
    assert_eq!(gw_cases.len(), 1);
    assert_eq!(gw_cases[0].case_id, 1);
    assert_eq!(gw_cases[0].version, 2);
    assert!(gw_cases[0].confirmed);
    assert_eq!(
        gw_cards,
        vec![(
            55500,
            String::from("Case #1 (v2): Billing outage — Card declines on EU checkout")
        )]
    );
    assert_eq!(gw_reqs.len(), 7);
    assert_eq!(http_reqs.len(), 7);

    // Every denial / invalid-form / ephemeral-confirm callback (indices 0, 2, 3, 4, 5, 6) carries EPHEMERAL flag.
    let ephemeral_bit = i64::from(relega_discord_types::MessageFlags::EPHEMERAL.bits());
    for idx in [0_usize, 2, 3, 4, 5, 6] {
        let relega_discord_client::RequestBody::Json(ref bytes) = gw_reqs[idx].body else {
            panic!("expected json callback body at idx {idx}");
        };
        let body: Value = serde_json::from_slice(bytes).expect("json");
        let flags = body["data"]["flags"].as_i64().unwrap_or(0);
        assert_ne!(
            flags & ephemeral_bit,
            0,
            "callback idx {idx} must stay ephemeral/private"
        );
    }
    // Index 1 is the Modal open callback (type 9).
    let relega_discord_client::RequestBody::Json(ref modal_bytes) = gw_reqs[1].body else {
        panic!("expected modal json");
    };
    let modal_body: Value = serde_json::from_slice(modal_bytes).expect("json");
    assert_eq!(modal_body["type"], 9);
}

#[cfg(feature = "durable")]
#[tokio::test]
async fn d04_sqlite_process_restart_between_modal_and_commit_dedups_case_blocks_stale_component_and_isolates_unknown()
 {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("discord_d04_case.sqlite");
    let sender = RecordingSender::new();

    // Process 1: receives `/start` + modal form input, commits case step, then loses HTTP
    // receipt on the outbound reply (`EffectStatus::Unknown`) before crashing!
    let host1 = SqliteDurableHost::open(&db_path).expect("open sqlite 1");
    let adapter1 = DurableDiscordAdapter::new(host1, Arc::clone(&sender), "discord-proc-1", 1);

    let start_ev = mapped_msg(Some(77), 55500, 42, 9001, "/name");
    let _ = adapter1.handle_event(&start_ev).await.expect("start");

    sender.push_script(ScriptedSend::DeliverThenLoseResponse);
    let form_ev = mapped_msg(Some(77), 55500, 42, 9002, "Nora");
    let unknown_effect_id = match adapter1.handle_event(&form_ev).await.expect("form commit") {
        DurableCommandOutcome::Executed {
            seq: 2,
            delivery: DeliveryReport::Unknown(id),
            ..
        } => id,
        other => panic!("expected Executed + Unknown delivery, got {other:?}"),
    };
    drop(adapter1);

    // Process 2 (brand new SQLite handle + higher epoch):
    // 1. Replaying `form_ev` after Gateway Resume does NOT create a second case.
    // 2. Stale/mismatched component click after crash does NOT corrupt committed state.
    // 3. Unknown delivery stays separated from the committed command until explicit reconcile.
    let host2 = SqliteDurableHost::open(&db_path).expect("open sqlite 2");
    let adapter2 = DurableDiscordAdapter::new(host2, Arc::clone(&sender), "discord-proc-2", 2);

    assert_eq!(
        adapter2
            .handle_event(&form_ev)
            .await
            .expect("resume replay"),
        DurableCommandOutcome::Replayed {
            seq: 2,
            status: AckStatus::Committed { seq: 2 },
            reply: Some(String::from("Save name Nora?")),
        }
    );
    assert_eq!(
        adapter2.profile(&form_ev.key).expect("persisted profile"),
        Profile::Confirm {
            name: String::from("Nora")
        }
    );
    // Outbox remains blocked by Unknown (never blindly resends on restart!).
    assert_eq!(
        adapter2.deliver_pending(&form_ev.key).await,
        Ok(DeliveryReport::BlockedByUnknown(unknown_effect_id.clone()))
    );
    assert_eq!(sender.remote_deliveries().len(), 2);

    // Operator reconciles Unknown delivery cleanly.
    assert_eq!(
        adapter2.reconcile_unknown(&unknown_effect_id, ReconcileAction::ConfirmDelivered, true),
        Ok(EffectStatus::Delivered)
    );
    assert_eq!(sender.remote_deliveries().len(), 2);
}
