//! Stage 2 D03 verification: eliminates races between manual interaction replies and the
//! auto-defer watchdog under controlled Tokio clocks (`tokio::time::pause()`).
//!
//! Verifies:
//! - at most one initial interaction callback (`POST /interactions/.../callback`) per interaction
//!   even when manual reply and auto-defer fire on the exact same tick;
//! - privacy preservation: a private (`ephemeral`) reply after a public auto-defer routes to an
//!   ephemeral follow-up webhook instead of leaking onto the public `@original` message;
//! - lost HTTP receipt (`ClientError::Transport`) transitions to `AckState::Unknown`, surfaces
//!   `CtxError::AckUnknown`, increments `unknown_acks`, and never sends a duplicate initial ACK;
//! - late completion past Discord's 3,000ms hard deadline increments `missed_deadlines`.

use std::error::Error;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_discord::prelude::*;
use relega_discord_cache::{CacheConfig, InMemoryCache};
use relega_discord_client::{Client, PreparedRequest, RawResponse, RequestBody, Transport};
use relega_discord_types::{HttpMethod, MessageFlags, Permissions};
use serde_json::{Value, json};
use tokio::task::yield_now;
use tokio::time::{Instant, advance, sleep_until};

#[derive(Clone, Debug)]
struct RecordedHttpCall {
    method: HttpMethod,
    path: String,
    body: Option<Value>,
}

#[derive(Clone, Copy, Debug)]
enum FailMode {
    None,
    /// Fail the first `CreateInteractionResponse` with a lost HTTP receipt (`Transport` error).
    DropFirstCallbackReceipt,
    /// Return Discord HTTP 404 code 10062 (`Unknown interaction` — expired 3s token).
    ExpiredToken10062,
}

#[derive(Debug)]
struct MockTransportError(&'static str);

impl fmt::Display for MockTransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl Error for MockTransportError {}

#[derive(Clone)]
struct ControlledTransport {
    calls: Arc<Mutex<Vec<RecordedHttpCall>>>,
    fail_mode: FailMode,
    callback_delay: Duration,
}

impl ControlledTransport {
    fn new(fail_mode: FailMode, callback_delay: Duration) -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            fail_mode,
            callback_delay,
        }
    }

    fn calls(&self) -> Vec<RecordedHttpCall> {
        self.calls.lock().expect("calls lock").clone()
    }

    fn initial_callback_count(&self) -> usize {
        self.calls()
            .into_iter()
            .filter(|c| c.path.contains("/interactions/") && c.path.ends_with("/callback"))
            .count()
    }
}

impl Transport for ControlledTransport {
    type Error = MockTransportError;

    async fn send(&self, request: PreparedRequest) -> Result<RawResponse, Self::Error> {
        let is_callback =
            request.path.contains("/interactions/") && request.path.ends_with("/callback");
        let parsed_body = match &request.body {
            RequestBody::Json(bytes)
            | RequestBody::Multipart {
                payload_json: Some(bytes),
                ..
            } => serde_json::from_slice::<Value>(bytes).ok(),
            _ => None,
        };
        let call_index = {
            let mut guard = self.calls.lock().expect("calls lock");
            guard.push(RecordedHttpCall {
                method: request.method,
                path: request.path.clone(),
                body: parsed_body,
            });
            guard.len()
        };
        if is_callback && !self.callback_delay.is_zero() {
            sleep_until(Instant::now() + self.callback_delay).await;
        }
        if is_callback {
            match self.fail_mode {
                FailMode::DropFirstCallbackReceipt if call_index == 1 => {
                    return Err(MockTransportError("connection reset before HTTP receipt"));
                }
                FailMode::None | FailMode::DropFirstCallbackReceipt => {}
                FailMode::ExpiredToken10062 => {
                    return Ok(RawResponse {
                        status: 404,
                        body: br#"{"code":10062,"message":"Unknown interaction"}"#.to_vec(),
                    });
                }
            }
        }
        let body = if request.path.contains("/webhooks/") {
            br#"{"id":"1","type":0,"content":"ok","channel_id":"888","author":{"id":"99999","username":"bot","discriminator":"0000","flags":0,"public_flags":0},"timestamp":"2026-12-25T12:00:00.000000+00:00","tts":false,"mention_everyone":false,"mentions":[],"mention_roles":[],"attachments":[],"embeds":[],"pinned":false,"flags":0,"components":[]}"#.to_vec()
        } else {
            Vec::new()
        };
        let status = if body.is_empty() { 204 } else { 200 };
        Ok(RawResponse { status, body })
    }
}

fn slash_interaction(id: u64) -> InteractionEnvelope {
    InteractionEnvelope::from_json(&json!({
        "id": id.to_string(),
        "application_id": "99999",
        "type": 2,
        "token": format!("tok-{id}"),
        "guild_id": "777",
        "channel_id": "888",
        "member": {
            "user": { "id": "42", "username": "nora", "bot": false },
            "permissions": Permissions::SEND_MESSAGES.bits().to_string(),
            "roles": []
        },
        "data": { "id": "1", "name": "case", "type": 1 }
    }))
    .expect("valid slash interaction")
}

#[tokio::test(start_paused = true)]
async fn d03_manual_reply_and_auto_defer_race_sends_at_most_one_initial_callback() {
    for round in 0..16_u64 {
        let transport = ControlledTransport::new(FailMode::None, Duration::from_millis(50));
        let client = Arc::new(Client::new(transport.clone()));
        let cache = Arc::new(InMemoryCache::new(CacheConfig::default()));
        let metrics = Arc::new(InteractionAckMetrics::new());
        let ctx = Arc::new(Ctx::with_entitlements_and_metrics(
            client,
            cache,
            Arc::new(EntitlementCache::new()),
            Arc::clone(&metrics),
            slash_interaction(1000 + round),
        ));

        let start = Instant::now();
        ctx.arm_auto_defer(Duration::from_millis(2_200), false);

        // Race manual reply right around the exact 2,200ms auto-defer tick.
        let reply_ctx = Arc::clone(&ctx);
        let offset_ms = 2_195 + (round % 11);
        let reply_task = tokio::spawn(async move {
            sleep_until(start + Duration::from_millis(offset_ms)).await;
            reply_ctx.reply("Case created").await
        });

        yield_now().await;
        advance(Duration::from_millis(2_350)).await;
        yield_now().await;
        reply_task
            .await
            .expect("join")
            .expect("manual reply succeeds whether before or after auto-defer");
        ctx.disarm_auto_defer().await;

        assert_eq!(
            transport.initial_callback_count(),
            1,
            "round {round}: strictly one CreateInteractionResponse allowed"
        );
        let snap = metrics.snapshot();
        assert_eq!(snap.initial_responses_attempted, 1);
        assert_eq!(snap.missed_deadlines, 0);
        assert_eq!(snap.unknown_acks, 0);
        assert_eq!(ctx.ack_state().await, AckState::Responded);
    }
}

#[tokio::test(start_paused = true)]
async fn d03_private_reply_after_public_auto_defer_preserves_privacy_via_ephemeral_followup() {
    let transport = ControlledTransport::new(FailMode::None, Duration::ZERO);
    let client = Arc::new(Client::new(transport.clone()));
    let cache = Arc::new(InMemoryCache::new(CacheConfig::default()));
    let metrics = Arc::new(InteractionAckMetrics::new());
    let ctx = Arc::new(Ctx::with_entitlements_and_metrics(
        client,
        cache,
        Arc::new(EntitlementCache::new()),
        Arc::clone(&metrics),
        slash_interaction(2001),
    ));

    // Public auto-defer fires at 2,200ms.
    ctx.arm_auto_defer(Duration::from_millis(2_200), false);
    yield_now().await;
    advance(Duration::from_millis(2_250)).await;
    yield_now().await;

    assert_eq!(
        ctx.ack_state().await,
        AckState::Deferred { ephemeral: false }
    );

    // Handler later sends a private ephemeral reply — must NOT edit public `@original`!
    ctx.reply_ephemeral("Internal escalation token: REDACTED")
        .await
        .expect("private reply");
    ctx.disarm_auto_defer().await;

    let calls = transport.calls();
    assert_eq!(transport.initial_callback_count(), 1);
    assert!(
        calls
            .iter()
            .all(|c| !(c.method == HttpMethod::Patch && c.path.ends_with("/messages/@original"))),
        "private reply must never overwrite a public @original placeholder"
    );
    let followup = calls
        .iter()
        .find(|c| c.method == HttpMethod::Post && c.path.contains("/webhooks/"))
        .expect("must send ephemeral webhook follow-up");
    let flags = followup
        .body
        .as_ref()
        .and_then(|v| v.get("flags"))
        .and_then(Value::as_i64)
        .expect("ephemeral flags present");
    assert_ne!(flags & i64::from(MessageFlags::EPHEMERAL.bits()), 0);

    let snap = metrics.snapshot();
    assert_eq!(snap.auto_defers_sent, 1);
    assert_eq!(snap.privacy_preserved_followups, 1);
    assert_eq!(snap.missed_deadlines, 0);
}

#[tokio::test(start_paused = true)]
async fn d03_lost_http_receipt_transitions_to_unknown_and_forbids_duplicate_initial_ack() {
    // Case A: watchdog loses HTTP receipt -> AckState::Unknown, manual reply returns AckUnknown.
    let transport = ControlledTransport::new(FailMode::DropFirstCallbackReceipt, Duration::ZERO);
    let client = Arc::new(Client::new(transport.clone()));
    let metrics = Arc::new(InteractionAckMetrics::new());
    let ctx = Arc::new(Ctx::with_entitlements_and_metrics(
        client,
        Arc::new(InMemoryCache::new(CacheConfig::default())),
        Arc::new(EntitlementCache::new()),
        Arc::clone(&metrics),
        slash_interaction(3001),
    ));

    ctx.arm_auto_defer(Duration::from_millis(2_200), true);
    yield_now().await;
    advance(Duration::from_millis(2_250)).await;
    yield_now().await;

    assert!(ctx.ack_state().await.is_unknown());
    assert_eq!(transport.initial_callback_count(), 1);

    let err = ctx
        .reply_ephemeral("Follow-up after lost defer receipt")
        .await
        .expect_err("must surface AckUnknown instead of retrying initial callback");
    assert!(matches!(err, CtxError::AckUnknown));
    assert_eq!(
        transport.initial_callback_count(),
        1,
        "must never send a second CreateInteractionResponse after AckState::Unknown"
    );
    let snap = metrics.snapshot();
    assert_eq!(snap.initial_responses_attempted, 1);
    assert_eq!(snap.unknown_acks, 1);
    assert_eq!(snap.auto_defers_sent, 0);

    // Case B: direct manual reply loses HTTP receipt -> AckUnknown & no duplicate retry.
    let t2 = ControlledTransport::new(FailMode::DropFirstCallbackReceipt, Duration::ZERO);
    let m2 = Arc::new(InteractionAckMetrics::new());
    let ctx2 = Ctx::with_entitlements_and_metrics(
        Arc::new(Client::new(t2.clone())),
        Arc::new(InMemoryCache::new(CacheConfig::default())),
        Arc::new(EntitlementCache::new()),
        Arc::clone(&m2),
        slash_interaction(3002),
    );
    let first_err = ctx2.reply("Immediate").await.expect_err("transport lost");
    assert!(matches!(first_err, CtxError::AckUnknown));
    assert!(ctx2.ack_state().await.is_unknown());
    let second_err = ctx2.reply("Retry").await.expect_err("still unknown");
    assert!(matches!(second_err, CtxError::AckUnknown));
    assert_eq!(t2.initial_callback_count(), 1);
    assert_eq!(m2.snapshot().unknown_acks, 1);
}

#[tokio::test(start_paused = true)]
async fn d03_late_completion_past_3s_deadline_and_expired_10062_increment_missed_deadlines() {
    // Late reply after 3,500ms without auto-defer records missed_deadlines = 1.
    let transport = ControlledTransport::new(FailMode::None, Duration::ZERO);
    let metrics = Arc::new(InteractionAckMetrics::new());
    let ctx = Ctx::with_entitlements_and_metrics(
        Arc::new(Client::new(transport.clone())),
        Arc::new(InMemoryCache::new(CacheConfig::default())),
        Arc::new(EntitlementCache::new()),
        Arc::clone(&metrics),
        slash_interaction(4001),
    );
    advance(Duration::from_millis(3_500)).await;
    ctx.reply("Too late").await.expect("mock still accepts");
    assert_eq!(metrics.snapshot().missed_deadlines, 1);
    assert_eq!(transport.initial_callback_count(), 1);

    // Discord 10062 Unknown Interaction also records missed_deadlines and blocks duplicate callback.
    let t_exp = ControlledTransport::new(FailMode::ExpiredToken10062, Duration::ZERO);
    let m_exp = Arc::new(InteractionAckMetrics::new());
    let ctx_exp = Ctx::with_entitlements_and_metrics(
        Arc::new(Client::new(t_exp.clone())),
        Arc::new(InMemoryCache::new(CacheConfig::default())),
        Arc::new(EntitlementCache::new()),
        Arc::clone(&m_exp),
        slash_interaction(4002),
    );
    let err = ctx_exp.reply("Expired").await.expect_err("10062 error");
    assert!(matches!(err, CtxError::Client(_)));
    assert_eq!(m_exp.snapshot().missed_deadlines, 1);
    assert_eq!(m_exp.snapshot().unknown_acks, 1);
    let retry_err = ctx_exp
        .reply("Retry after 10062")
        .await
        .expect_err("must not double-send");
    assert!(matches!(retry_err, CtxError::AckUnknown));
    assert_eq!(t_exp.initial_callback_count(), 1);
}
