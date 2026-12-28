//! Deterministic offline Discord conversation testing DSL (`discord_conversation()`).
//!
//! Drives a [`DiscordRouter`] against an in-memory [`DiscordMockTransport`], recording
//! every outgoing Discord REST API call, interaction callback, ACK timing, ephemeral/V2 flags,
//! modals, and producing stable snapshot transcripts for `insta`.

use std::fmt::Write as _;
use std::future::{Future, ready};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use relega_discord::{DiscordRouter, InteractionEnvelope, RouteOutcome};
use relega_discord_cache::InMemoryCache;
use relega_discord_client::{
    Client, PreparedRequest, RawResponse, Request, RequestBody, Transport,
};
use relega_discord_types::{GatewayDispatchKind, MessageFlags, Permissions};
use serde_json::{Value, json};

/// In-memory Discord REST transport recording every [`PreparedRequest`] for offline assertions.
#[derive(Clone, Default)]
pub struct DiscordMockTransport {
    calls: Arc<Mutex<Vec<PreparedRequest>>>,
}

impl DiscordMockTransport {
    /// Return a clone of all recorded REST calls so far.
    #[must_use]
    pub fn calls(&self) -> Vec<PreparedRequest> {
        self.calls.lock().expect("mock lock").clone()
    }

    /// Clear recorded calls.
    pub fn clear(&self) {
        self.calls.lock().expect("mock lock").clear();
    }
}

impl Transport for DiscordMockTransport {
    type Error = String;

    fn send(
        &self,
        request: PreparedRequest,
    ) -> impl Future<Output = Result<RawResponse, Self::Error>> + Send {
        let op = request.operation_id;
        self.calls.lock().expect("mock lock").push(request);
        if op == "create_interaction_response" || op.starts_with("delete_") {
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

/// Summary of one simulated Discord interaction or message turn.
#[derive(Clone, Debug)]
pub struct RecordedDiscordTurn {
    /// Human-readable label for the simulated turn (e.g. `"/deploy"` or `"click:ok"`).
    pub label: String,
    /// Routing outcome (`Handled` or `Unhandled`).
    pub outcome: RouteOutcome,
    /// Wall-clock duration of the handler turn.
    pub elapsed: Duration,
    /// Outgoing REST requests emitted during this turn.
    pub calls: Vec<PreparedRequest>,
}

impl RecordedDiscordTurn {
    /// Extract all parsed JSON request bodies from this turn.
    #[must_use]
    pub fn json_bodies(&self) -> Vec<Value> {
        self.calls
            .iter()
            .filter_map(|req| match &req.body {
                RequestBody::Json(b)
                | RequestBody::Multipart {
                    payload_json: Some(b),
                    ..
                } => serde_json::from_slice::<Value>(b).ok(),
                _ => None,
            })
            .collect()
    }
}

/// Offline test harness driving a [`DiscordRouter<DiscordMockTransport>`].
pub struct DiscordConversation {
    router: DiscordRouter<DiscordMockTransport>,
    transport: DiscordMockTransport,
    client: Arc<Client<DiscordMockTransport>>,
    cache: Arc<InMemoryCache>,
    next_id: AtomicU64,
    user_id: u64,
    guild_id: Option<u64>,
    channel_id: u64,
    permissions: Permissions,
    locale: String,
    turns: Vec<RecordedDiscordTurn>,
}

/// Start a deterministic offline Discord test conversation against `router`.
#[must_use]
pub fn discord_conversation(router: DiscordRouter<DiscordMockTransport>) -> DiscordConversation {
    let transport = DiscordMockTransport::default();
    let client = Arc::new(Client::new(transport.clone()));
    let cache = Arc::new(InMemoryCache::with_defaults());
    DiscordConversation {
        router,
        transport,
        client,
        cache,
        next_id: AtomicU64::new(1_000),
        user_id: 42,
        guild_id: Some(100),
        channel_id: 200,
        permissions: Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES,
        locale: String::from("en-US"),
        turns: Vec::new(),
    }
}

impl DiscordConversation {
    /// Set the invoking member's effective [`Permissions`].
    #[must_use]
    pub const fn as_permissions(mut self, permissions: Permissions) -> Self {
        self.permissions = permissions;
        self
    }

    /// Set the invoking user's Discord client locale (e.g. `"ru"`).
    #[must_use]
    pub fn with_locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = locale.into();
        self
    }

    /// Switch simulated context to DM (`guild_id = None`).
    #[must_use]
    pub const fn in_dm(mut self) -> Self {
        self.guild_id = None;
        self
    }

    /// Simulate invoking a slash command (`/name`) with JSON option pairs.
    pub async fn slash(&mut self, name: &str, options: &[(&str, Value)]) -> &mut Self {
        let opts: Vec<Value> = options
            .iter()
            .map(|(k, v)| json!({ "name": k, "value": v }))
            .collect();
        let raw = self.base_interaction(
            2,
            &json!({ "id": "55", "name": name, "type": 1, "options": opts }),
        );
        self.dispatch_raw(format!("/{name}"), raw).await
    }

    /// Simulate typing into an autocomplete slash command option.
    pub async fn autocomplete(&mut self, command: &str, option: &str, typed: &str) -> &mut Self {
        let raw = self.base_interaction(
            4,
            &json!({
                "id": "55",
                "name": command,
                "type": 1,
                "options": [{ "name": option, "value": typed, "focused": true }]
            }),
        );
        self.dispatch_raw(format!("autocomplete:{command}:{option}"), raw)
            .await
    }

    /// Simulate clicking a button carrying `custom_id`.
    pub async fn click(&mut self, custom_id: &str) -> &mut Self {
        let raw = self.base_interaction(3, &json!({ "component_type": 2, "custom_id": custom_id }));
        self.dispatch_raw(format!("click:{custom_id}"), raw).await
    }

    /// Simulate selecting values on a select menu carrying `custom_id`.
    pub async fn select(&mut self, custom_id: &str, values: &[&str]) -> &mut Self {
        let raw = self.base_interaction(
            3,
            &json!({ "component_type": 3, "custom_id": custom_id, "values": values }),
        );
        self.dispatch_raw(format!("select:{custom_id}"), raw).await
    }

    /// Simulate submitting a Modals V2 form carrying `custom_id` and `(field_id, value)` pairs.
    pub async fn submit_modal(&mut self, custom_id: &str, fields: &[(&str, Value)]) -> &mut Self {
        let comps: Vec<Value> = fields
            .iter()
            .map(|(cid, val)| {
                json!({
                    "type": 18,
                    "component": {
                        "type": 4,
                        "custom_id": cid,
                        "value": val
                    }
                })
            })
            .collect();
        let raw = self.base_interaction(5, &json!({ "custom_id": custom_id, "components": comps }));
        self.dispatch_raw(format!("modal:{custom_id}"), raw).await
    }

    /// Simulate a `MESSAGE_CREATE` gateway dispatch.
    pub async fn message(&mut self, content: &str) -> &mut Self {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let before = self.transport.calls().len();
        let start = Instant::now();
        let outcome = self
            .router
            .dispatch_gateway_dispatch(
                Arc::clone(&self.client),
                Arc::clone(&self.cache),
                &GatewayDispatchKind::MessageCreate,
                json!({
                    "id": id.to_string(),
                    "channel_id": self.channel_id.to_string(),
                    "guild_id": self.guild_id.map(|g| g.to_string()),
                    "content": content,
                    "author": { "id": self.user_id.to_string(), "username": "tester", "bot": false }
                }),
            )
            .await
            .expect("message dispatch");
        let calls = self.transport.calls()[before..].to_vec();
        self.turns.push(RecordedDiscordTurn {
            label: format!("msg:{content}"),
            outcome,
            elapsed: start.elapsed(),
            calls,
        });
        self
    }

    /// Assert the most recent turn acknowledged Discord within the hard 3-second deadline.
    #[track_caller]
    pub fn expect_ack_within_3s(&self) -> &Self {
        let turn = self.last_turn();
        assert!(
            turn.elapsed < Duration::from_secs(3),
            "turn `{}` took {:?} (> 3s)",
            turn.label,
            turn.elapsed
        );
        assert!(
            turn.calls
                .iter()
                .any(|c| c.operation_id == "create_interaction_response"),
            "turn `{}` never sent create_interaction_response",
            turn.label
        );
        self
    }

    /// Assert the most recent turn emitted an ephemeral response (`MessageFlags::EPHEMERAL`).
    #[track_caller]
    pub fn expect_ephemeral(&self) -> &Self {
        let turn = self.last_turn();
        let eph = i64::from(MessageFlags::EPHEMERAL.bits());
        let found = turn.json_bodies().iter().any(|v| {
            v.get("data")
                .and_then(|d| d.get("flags"))
                .and_then(Value::as_i64)
                .is_some_and(|f| (f & eph) == eph)
        });
        assert!(found, "turn `{}` was not ephemeral", turn.label);
        self
    }

    /// Assert the most recent turn deferred (`type: 5` or `type: 6`) before replying.
    #[track_caller]
    pub fn expect_deferred(&self) -> &Self {
        let turn = self.last_turn();
        let found = turn
            .json_bodies()
            .iter()
            .any(|v| matches!(v.get("type").and_then(Value::as_i64), Some(5 | 6)));
        assert!(found, "turn `{}` did not defer", turn.label);
        self
    }

    /// Assert the most recent turn emitted a Components V2 message (`IS_COMPONENTS_V2`).
    #[track_caller]
    pub fn expect_v2_components(&self) -> &Self {
        let turn = self.last_turn();
        let v2 = i64::from(MessageFlags::IS_COMPONENTS_V2.bits());
        let found = turn.json_bodies().iter().any(|v| {
            let flags = v
                .get("data")
                .and_then(|d| d.get("flags"))
                .or_else(|| v.get("flags"))
                .and_then(Value::as_i64);
            flags.is_some_and(|f| (f & v2) == v2)
        });
        assert!(found, "turn `{}` did not set IS_COMPONENTS_V2", turn.label);
        self
    }

    /// Assert the most recent turn replied with text or Components V2 JSON containing `needle`.
    #[track_caller]
    pub fn expect_reply_contains(&self, needle: &str) -> &Self {
        let turn = self.last_turn();
        let matched = turn
            .json_bodies()
            .iter()
            .any(|v| v.to_string().contains(needle));
        assert!(
            matched,
            "turn `{}` did not contain `{needle}` in {:?}",
            turn.label,
            turn.json_bodies()
        );
        self
    }

    /// Assert the most recent turn opened a Discord Modal with `custom_id`.
    #[track_caller]
    pub fn expect_modal(&self, custom_id: &str) -> &Self {
        let turn = self.last_turn();
        let found = turn.json_bodies().iter().any(|v| {
            v.get("type").and_then(Value::as_i64) == Some(9)
                && v.get("data")
                    .and_then(|d| d.get("custom_id"))
                    .and_then(Value::as_str)
                    == Some(custom_id)
        });
        assert!(
            found,
            "turn `{}` did not open modal `{custom_id}`",
            turn.label
        );
        self
    }

    /// Assert the most recent turn invoked a specific generated Discord REST [`Request`] type `R`.
    #[track_caller]
    pub fn expect_call<R: Request>(&self) -> &Self {
        let turn = self.last_turn();
        let found = turn.calls.iter().any(|c| c.operation_id == R::OPERATION_ID);
        assert!(
            found,
            "turn `{}` did not invoke `{}`",
            turn.label,
            R::OPERATION_ID
        );
        self
    }

    /// Render a deterministic human-readable transcript of every turn suitable for `insta` snapshots.
    #[must_use]
    pub fn transcript(&self) -> String {
        let mut out = String::new();
        for (idx, turn) in self.turns.iter().enumerate() {
            let _ = writeln!(
                out,
                "[{}] {} -> {:?} ({} calls)",
                idx + 1,
                turn.label,
                turn.outcome,
                turn.calls.len()
            );
            for call in &turn.calls {
                let _ = writeln!(out, "  -> {} {}", call.method.as_str(), call.path);
            }
        }
        out
    }

    /// Return all recorded turns.
    #[must_use]
    pub fn turns(&self) -> &[RecordedDiscordTurn] {
        &self.turns
    }

    fn last_turn(&self) -> &RecordedDiscordTurn {
        self.turns
            .last()
            .expect("no Discord turns recorded yet in DiscordConversation")
    }

    fn base_interaction(&self, kind: u8, data: &Value) -> Value {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let mut payload = json!({
            "id": id.to_string(),
            "application_id": "999",
            "type": kind,
            "token": format!("tok_{id}"),
            "channel_id": self.channel_id.to_string(),
            "locale": self.locale,
            "data": data,
        });
        let user = json!({
            "id": self.user_id.to_string(),
            "username": "tester",
            "bot": false,
        });
        if let Some(gid) = self.guild_id {
            payload["guild_id"] = json!(gid.to_string());
            payload["member"] = json!({
                "permissions": self.permissions.bits().to_string(),
                "roles": [],
                "user": user,
            });
        } else {
            payload["user"] = user;
        }
        payload
    }

    async fn dispatch_raw(&mut self, label: String, raw: Value) -> &mut Self {
        let before = self.transport.calls().len();
        let start = Instant::now();
        let env = InteractionEnvelope::from_json(&raw).expect("valid test interaction envelope");
        let outcome = self
            .router
            .dispatch_interaction(Arc::clone(&self.client), Arc::clone(&self.cache), env)
            .await
            .expect("interaction dispatch");
        let calls = self.transport.calls()[before..].to_vec();
        self.turns.push(RecordedDiscordTurn {
            label,
            outcome,
            elapsed: start.elapsed(),
            calls,
        });
        self
    }
}
