//! Fixture, key-isolation, Gateway-reconnect, durable-outbox, and opt-in live smoke tests (`A5`).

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
#[cfg(feature = "durable")]
use relega_sqlite::SqliteDurableHost;
#[cfg(feature = "durable")]
use relega_storage::{EffectStatus, ReconcileAction};
use serde_json::{Value, json};
#[cfg(feature = "durable")]
use tempfile::TempDir;
use twilight_http::Client;
use twilight_model::gateway::payload::incoming::{InteractionCreate, MessageCreate};
use twilight_model::id::Id;
use twilight_model::id::marker::ChannelMarker;

use crate::adapter::DiscordHost;
#[cfg(feature = "durable")]
use crate::adapter::{AdapterError, DeliveryReport, DurableCommandOutcome, DurableDiscordAdapter};
use crate::events::{
    CONFIRM_NO_CUSTOM_ID, CONFIRM_YES_CUSTOM_ID, DiscordEvent, OutboundReply, ReplyButtons,
    ReplyTarget, map_interaction_create, map_message_create,
};
use crate::key::{DiscordSessionKey, SessionKeyMode};
use crate::profile::Profile;
use crate::sender::{DiscordSender, SendError, TwilightHttpSender};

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
) -> MessageCreate {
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
    serde_json::from_value(payload).expect("valid twilight MessageCreate JSON fixture")
}

fn slash_command_fixture(
    guild_id: Option<u64>,
    channel_id: u64,
    user_id: u64,
    interaction_id: u64,
    token: &str,
    command_name: &str,
) -> InteractionCreate {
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
    serde_json::from_value(payload).expect("valid twilight slash InteractionCreate JSON fixture")
}

fn button_fixture(
    guild_id: Option<u64>,
    channel_id: u64,
    user_id: u64,
    interaction_id: u64,
    message_id: u64,
    token: &str,
    custom_id: &str,
) -> InteractionCreate {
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
    serde_json::from_value(payload).expect("valid twilight button InteractionCreate JSON fixture")
}

#[test]
fn ac_a5_1_maps_message_and_interaction_fixtures_preserving_reply_target() {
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
async fn ac_a5_2_session_key_isolation_guild_dm_and_shared_channel() {
    let sender = RecordingSender::new();
    let host = DiscordHost::new(sender.clone()).expect("start live discord host");
    let gw = host.connect_gateway("gw-a5-2");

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
async fn ac_a5_3_registration_scenario_matches_telegram_and_webchat_across_gateway_reconnect() {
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
async fn ac_a5_4_durable_replay_and_lost_remote_send_unknown_visibility() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("discord_a5_4.sqlite");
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
async fn ac_a5_5_live_discord_smoke() {
    let token = env::var("DISCORD_BOT_TOKEN").expect("DISCORD_BOT_TOKEN must be set");
    let channel_id: u64 = env::var("DISCORD_TEST_CHANNEL_ID")
        .expect("DISCORD_TEST_CHANNEL_ID must be set")
        .parse()
        .expect("DISCORD_TEST_CHANNEL_ID must be a numeric Discord snowflake");

    let client = Arc::new(Client::new(token));
    let me = client
        .current_user()
        .await
        .expect("GET /users/@me")
        .model()
        .await
        .expect("parse current user");
    assert!(me.bot, "configured token should belong to a bot user");

    let sender = TwilightHttpSender::new(client);
    let smoke_reply = OutboundReply {
        target: ReplyTarget::ChannelMessage {
            channel_id,
            reply_to_message_id: 0,
        },
        text: format!(
            "Relega Discord smoke check ok (channel {})",
            Id::<ChannelMarker>::new(channel_id)
        ),
        buttons: ReplyButtons::None,
    };
    sender
        .send(&smoke_reply)
        .await
        .expect("live Discord smoke message delivered");
}
