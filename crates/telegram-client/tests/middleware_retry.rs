//! Tests for client transformers, error classification, delivery outcomes, and retry policies
//! using controlled virtual time without real sleeps or network I/O.

use std::collections::VecDeque;
use std::future::{pending, ready};
use std::io::{self, Cursor};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use relega_telegram_client::middleware::{GetMeCache, Next, ParseMode, RawRequest, transformer_fn};
use relega_telegram_client::model::{MessageEntity, ResponseParameters};
use relega_telegram_client::requests::{
    DeleteMessage, GetMe, GetUpdates, SendChatAction, SendMediaGroup, SendMessage, SendPhoto,
};
use relega_telegram_client::retry::{
    DefaultJitter, Jitter, RetryOn, RetryPolicy, Sleeper, execute_sync_with_retry,
};
use relega_telegram_client::{
    Album, ApiErrorKind, Client, ClientError, Execute, InputFile, InputSource, Multipart, Outcome,
    Request, SyncTransport, Transport, TransportErrorKind,
};
use relega_telegram_types::method_info::{is_idempotent, lookup_idempotent};
use serde::Serialize;
use serde_json::{Value, json};

fn complete<T>(future: impl Future<Output = T>) -> T {
    let Poll::Ready(value) = pin!(future).poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("expected synchronous completion under controlled clock")
    };
    value
}

fn bot_info_json(id: i64, name: &str) -> String {
    json!({
        "ok": true,
        "result": {
            "id": id,
            "is_bot": true,
            "first_name": name,
            "can_join_groups": true,
            "can_read_all_group_messages": false,
            "supports_guest_queries": false,
            "supports_inline_queries": false,
            "needs_inline_query_location": false,
            "can_connect_to_business": false,
            "has_main_web_app": false,
            "has_topics_enabled": false,
            "allows_users_to_create_topics": false,
            "has_topic_sidebar": false,
            "can_manage_bots": false,
            "supports_join_request_queries": false
        }
    })
    .to_string()
}

fn msg_ok() -> Vec<u8> {
    json!({
        "ok": true,
        "result": {"message_id": 7, "date": 1, "chat": {"id": 42, "type": "private"}}
    })
    .to_string()
    .into_bytes()
}

#[derive(Debug, Clone, Copy, thiserror::Error)]
enum MockErr {
    #[error("network disconnect")]
    Network,
    #[error("http 502 gateway")]
    Gateway502,
    #[error("http 400 permanent")]
    Permanent,
}

type ReplyQueue = Arc<Mutex<VecDeque<Result<Vec<u8>, MockErr>>>>;

#[derive(Clone)]
struct ScriptedTransport {
    replies: ReplyQueue,
    calls: Arc<Mutex<Vec<(&'static str, Value)>>>,
}

impl ScriptedTransport {
    fn new(replies: impl IntoIterator<Item = Result<Vec<u8>, MockErr>>) -> Self {
        Self {
            replies: Arc::new(Mutex::new(replies.into_iter().collect())),
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn calls(&self) -> Vec<(&'static str, Value)> {
        self.calls.lock().expect("calls").clone()
    }
}

impl Transport for ScriptedTransport {
    type Error = MockErr;

    fn error_message(cause: &Self::Error) -> String {
        cause.to_string()
    }

    fn is_transient(cause: &Self::Error) -> bool {
        !matches!(cause, MockErr::Permanent)
    }

    fn error_kind(cause: &Self::Error) -> TransportErrorKind {
        match cause {
            MockErr::Network => TransportErrorKind::Network,
            MockErr::Gateway502 => TransportErrorKind::ServerError,
            MockErr::Permanent => TransportErrorKind::Permanent,
        }
    }

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let parsed: Value = serde_json::from_slice(&body).expect("json");
        self.calls.lock().expect("calls").push((method, parsed));
        let next = self
            .replies
            .lock()
            .expect("replies")
            .pop_front()
            .expect("scripted reply available");
        ready(next)
    }

    fn post_multipart(
        &self,
        method: &'static str,
        form: Multipart,
    ) -> Option<impl Future<Output = Result<Vec<u8>, Self::Error>> + Send> {
        let parsed: Value = serde_json::from_slice(&form.parameters).expect("params");
        for (_, file) in form.files {
            if let InputSource::Stream(once) = file.into_parts().2 {
                let _ = once.take();
            }
        }
        self.calls.lock().expect("calls").push((method, parsed));
        let next = self
            .replies
            .lock()
            .expect("replies")
            .pop_front()
            .expect("scripted multipart reply available");
        Some(ready(next))
    }
}

impl SyncTransport for ScriptedTransport {
    type Error = MockErr;

    fn error_message(cause: &Self::Error) -> String {
        cause.to_string()
    }

    fn is_transient(cause: &Self::Error) -> bool {
        !matches!(cause, MockErr::Permanent)
    }

    fn error_kind(cause: &Self::Error) -> TransportErrorKind {
        <Self as Transport>::error_kind(cause)
    }

    fn post_json(&self, method: &'static str, body: Vec<u8>) -> Result<Vec<u8>, Self::Error> {
        let parsed: Value = serde_json::from_slice(&body).expect("json");
        self.calls.lock().expect("calls").push((method, parsed));
        self.replies
            .lock()
            .expect("replies")
            .pop_front()
            .expect("scripted sync reply")
    }
}

/// Controlled virtual sleeper that records requested delays without blocking real time.
#[derive(Clone, Default)]
struct RecordingSleeper {
    delays: Arc<Mutex<Vec<Duration>>>,
    stall: bool,
}

impl RecordingSleeper {
    fn stalling() -> Self {
        Self {
            delays: Arc::new(Mutex::new(Vec::new())),
            stall: true,
        }
    }

    fn delays(&self) -> Vec<Duration> {
        self.delays.lock().expect("delays").clone()
    }
}

impl Sleeper for RecordingSleeper {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.delays.lock().expect("delays").push(duration);
        if self.stall {
            Box::pin(pending())
        } else {
            Box::pin(async {})
        }
    }
}

struct MidJitter;
impl Jitter for MidJitter {
    fn sample(&self, min: Duration, max: Duration) -> Duration {
        min + max.saturating_sub(min) / 2
    }
}

#[derive(Serialize)]
struct CustomUnknownMethod {}

impl Request for CustomUnknownMethod {
    const METHOD: &'static str = "futureUnknownMethod";
    type Output = bool;
}

#[test]
fn transformers_run_in_onion_order_and_can_modify_cache_abort_or_pass_through() {
    let trace = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let t1 = trace.clone();
    let t2 = trace.clone();

    let transport = ScriptedTransport::new([Ok(msg_ok()), Ok(msg_ok())]);
    let api = Client::new(transport.clone())
        .with_transformer(transformer_fn(
            move |mut req: RawRequest, next: Next<'_>| {
                let log = t1.clone();
                Box::pin(async move {
                    log.lock().expect("log").push("A:before");
                    if req.method == "deleteMessage" {
                        log.lock().expect("log").push("A:abort");
                        return Err(ClientError::Aborted {
                            method: req.method,
                            reason: "blocked by policy".to_owned(),
                        });
                    }
                    req.modify_json(|v| {
                        if let Some(obj) = v.as_object_mut() {
                            obj.insert("disable_notification".to_owned(), json!(true));
                        }
                    })
                    .expect("modify");
                    let res = next.run(req).await;
                    log.lock().expect("log").push("A:after");
                    res
                })
            },
        ))
        .with_transformer(transformer_fn(move |req: RawRequest, next: Next<'_>| {
            let log = t2.clone();
            Box::pin(async move {
                log.lock().expect("log").push("B:before");
                if req.method == "getMe" {
                    log.lock().expect("log").push("B:cache");
                    return Ok(bot_info_json(99, "Cached").into_bytes());
                }
                let res = next.run(req).await;
                log.lock().expect("log").push("B:after");
                res
            })
        }));

    // 1. Pass-through + body modification in A -> B -> transport -> B -> A order.
    let sent = complete(api.execute(SendMessage::new(42, "Hi"))).expect("sent");
    assert_eq!(sent.message_id, 7);
    assert_eq!(
        *trace.lock().expect("trace"),
        ["A:before", "B:before", "B:after", "A:after"]
    );
    assert_eq!(
        transport.calls()[0].1["disable_notification"],
        json!(true),
        "transformer A must have modified request JSON"
    );

    // 2. Short-circuit cached response in B never calls transport.
    trace.lock().expect("trace").clear();
    let me = complete(api.execute(GetMe::new())).expect("cached getMe");
    assert_eq!(me.id, 99);
    assert_eq!(me.first_name, "Cached");
    assert_eq!(
        *trace.lock().expect("trace"),
        ["A:before", "B:before", "B:cache", "A:after"]
    );
    assert_eq!(transport.calls().len(), 1);

    // 3. Abort in A never calls B or transport.
    trace.lock().expect("trace").clear();
    let err = complete(api.execute(DeleteMessage::new(42, 7))).expect_err("aborted");
    assert!(matches!(
        err,
        ClientError::Aborted {
            method: "deleteMessage",
            ..
        }
    ));
    assert_eq!(err.outcome(), Outcome::Permanent);
    assert_eq!(*trace.lock().expect("trace"), ["A:before", "A:abort"]);
    assert_eq!(transport.calls().len(), 1);
}

#[test]
fn default_parse_mode_respects_explicit_choice_entities_and_multipart_captions() {
    let transport = ScriptedTransport::new([
        Ok(msg_ok()),
        Ok(msg_ok()),
        Ok(msg_ok()),
        Ok(msg_ok()),
        Ok(json!({"ok": true, "result": []}).to_string().into_bytes()),
        Ok(bot_info_json(1, "Bot").into_bytes()),
    ]);
    let api = Client::new(transport.clone()).with_default_parse_mode(ParseMode::Html);

    // 1. Plain SendMessage gets default HTML.
    complete(api.execute(SendMessage::new(42, "<b>Hi</b>"))).expect("default html");
    // 2. Explicit parse_mode is preserved.
    complete(api.execute(SendMessage::new(42, "*Hi*").parse_mode("MarkdownV2")))
        .expect("explicit markdown");
    // 3. Explicit entities prevents injecting parse_mode.
    complete(
        api.execute(SendMessage::new(42, "Hi").entities(vec![MessageEntity::new("bold", 0, 2)])),
    )
    .expect("with entities");
    // 4. Multipart photo with caption gets default HTML; without caption or with caption_entities would not.
    complete(
        api.execute(SendPhoto::new(42, InputFile::bytes("a.jpg", [1, 2])).caption("<i>Pic</i>")),
    )
    .expect("photo caption");
    // 5. Album with one captioned item and one item with explicit caption_entities.
    let album = Album::new()
        .photo_with(InputFile::id("p1"), |p| p.caption("<b>One</b>"))
        .photo_with(InputFile::id("p2"), |p| {
            p.caption("Two")
                .caption_entities(vec![MessageEntity::new("italic", 0, 3)])
        })
        .build()
        .expect("album");
    complete(api.execute(SendMediaGroup::new(42, album))).expect("album");
    // 6. GetMe has no parse_mode field and must stay `{}`.
    complete(api.execute(GetMe::new())).expect("getMe");

    let calls = transport.calls();
    assert_eq!(calls[0].1["parse_mode"], "HTML");
    assert_eq!(calls[1].1["parse_mode"], "MarkdownV2");
    assert!(calls[2].1.get("parse_mode").is_none());
    assert_eq!(calls[3].1["parse_mode"], "HTML");
    assert_eq!(calls[4].1["media"][0]["parse_mode"], "HTML");
    assert!(calls[4].1["media"][1].get("parse_mode").is_none());
    assert_eq!(calls[5].1, json!({}));
}

#[test]
fn get_me_cache_is_isolated_per_bot_explicitly_invalidated_and_never_caches_errors() {
    let t_bot1 = ScriptedTransport::new([
        Err(MockErr::Network),
        Ok(
            json!({"ok": false, "error_code": 500, "description": "internal"})
                .to_string()
                .into_bytes(),
        ),
        Ok(bot_info_json(1, "BotOne").into_bytes()),
        Ok(bot_info_json(1, "BotOneRenamed").into_bytes()),
    ]);
    let t_bot2 = ScriptedTransport::new([Ok(bot_info_json(2, "BotTwo").into_bytes())]);

    let cache1 = GetMeCache::new();
    let cache2 = GetMeCache::new();
    let bot1 = Client::new(t_bot1.clone()).with_get_me_cache(cache1.clone());
    let bot2 = Client::new(t_bot2.clone()).with_get_me_cache(cache2);

    // Transport error and Telegram error must NOT be cached.
    assert!(complete(bot1.execute(GetMe::new())).is_err());
    assert!(!cache1.is_cached());
    assert!(complete(bot1.execute(GetMe::new())).is_err());
    assert!(!cache1.is_cached());

    // Success IS cached.
    let first = complete(bot1.execute(GetMe::new())).expect("first ok");
    assert_eq!(first.first_name, "BotOne");
    assert!(cache1.is_cached());
    let second = complete(bot1.execute(GetMe::new())).expect("cached ok");
    assert_eq!(second.first_name, "BotOne");
    assert_eq!(t_bot1.calls().len(), 3);

    // Bot 2 has its own isolated cache.
    let other = complete(bot2.execute(GetMe::new())).expect("bot2 ok");
    assert_eq!(other.id, 2);
    assert_eq!(other.first_name, "BotTwo");
    assert_eq!(t_bot2.calls().len(), 1);

    // Explicit invalidation refreshes bot 1.
    cache1.invalidate();
    assert!(!cache1.is_cached());
    let refreshed = complete(bot1.execute(GetMe::new())).expect("refreshed");
    assert_eq!(refreshed.first_name, "BotOneRenamed");
    assert_eq!(t_bot1.calls().len(), 4);
}

#[test]
fn error_classification_checks_both_code_and_description_and_preserves_raw_text() {
    fn tg(code: i64, desc: &str, params: Option<ResponseParameters>) -> ClientError<io::Error> {
        ClientError::Telegram {
            method: "sendMessage",
            code,
            description: desc.to_owned(),
            parameters: params,
        }
    }

    let blocked = tg(403, "Forbidden: bot was blocked by the user", None);
    assert!(blocked.is_bot_blocked() && blocked.is_chat_unreachable());
    assert_eq!(
        blocked.description(),
        Some("Forbidden: bot was blocked by the user")
    );
    assert_eq!(blocked.outcome(), Outcome::Permanent);

    let deactivated = tg(403, "Forbidden: user is deactivated", None);
    assert!(deactivated.is_user_deactivated() && deactivated.is_chat_unreachable());

    let kicked1 = tg(403, "Forbidden: bot was kicked from the group chat", None);
    let kicked2 = tg(
        403,
        "Forbidden: bot is not a member of the supergroup chat",
        None,
    );
    assert!(kicked1.is_bot_kicked() && kicked2.is_bot_kicked());

    let not_found = tg(400, "Bad Request: chat not found", None);
    assert!(not_found.is_chat_not_found() && not_found.is_chat_unreachable());

    let write_forb = tg(400, "Bad Request: have no rights to send a message", None);
    assert!(write_forb.is_chat_write_forbidden() && write_forb.is_chat_unreachable());

    assert!(tg(400, "Bad Request: message is not modified", None).is_message_not_modified());
    assert!(tg(400, "Bad Request: message to edit not found", None).is_message_not_found());
    assert!(tg(400, "Bad Request: message can't be edited", None).is_message_cant_be_edited());
    assert!(tg(400, "Bad Request: message is too long", None).is_message_too_long());

    // Rate limit and chat migration parameters.
    let rate = tg(
        429,
        "Too Many Requests: retry after 12",
        Some(ResponseParameters {
            migrate_to_chat_id: None,
            retry_after: Some(12),
        }),
    );
    assert_eq!(rate.retry_after(), Some(Duration::from_secs(12)));
    assert_eq!(
        rate.classify(),
        ApiErrorKind::TooManyRequests {
            retry_after: Some(Duration::from_secs(12))
        }
    );
    assert_eq!(rate.outcome(), Outcome::Transient);

    let migrated = tg(
        400,
        "Bad Request: group chat was upgraded to a supergroup chat",
        Some(ResponseParameters {
            migrate_to_chat_id: Some(-100_999),
            retry_after: None,
        }),
    );
    assert_eq!(migrated.migrate_to_chat_id(), Some(-100_999));
    assert_eq!(
        migrated.classify(),
        ApiErrorKind::ChatMigrated {
            new_chat_id: -100_999
        }
    );

    // Same substring with a DIFFERENT HTTP status code stays generic!
    assert_eq!(
        tg(400, "bot was blocked by the user", None).classify(),
        ApiErrorKind::BadRequest
    );
    assert_eq!(
        tg(403, "message is not modified", None).classify(),
        ApiErrorKind::Forbidden
    );
    assert_eq!(
        tg(500, "chat not found", None).classify(),
        ApiErrorKind::ServerError
    );
    assert_eq!(
        tg(401, "Unauthorized", None).classify(),
        ApiErrorKind::Unauthorized
    );
}

#[test]
fn retry_policy_matches_telega_profile_and_handles_independent_rules_429_cancel_and_streams() {
    // 1. Exact Telega profile defaults + upper-half jitter bounds.
    let profile = RetryPolicy::telega();
    assert_eq!(profile.max_attempts, 4);
    assert_eq!(profile.base_delay, Duration::from_secs(1));
    assert_eq!(profile.max_delay, Duration::from_secs(30));
    assert!(profile.jitter);
    assert_eq!(profile.retry_on_server_errors, RetryOn::OnlyIdempotent);
    assert_eq!(profile.retry_on_transport_errors, RetryOn::OnlyIdempotent);
    assert_eq!(profile.max_retry_after, Duration::from_secs(60));

    let jitter = DefaultJitter::with_seed(42);
    for (attempt, ceiling_ms) in [(1, 1000), (2, 2000), (3, 4000), (6, 30_000)] {
        for _ in 0..32 {
            let d = profile.backoff_delay(attempt, &jitter);
            assert!(
                d >= Duration::from_millis(ceiling_ms / 2)
                    && d <= Duration::from_millis(ceiling_ms),
                "attempt {attempt} jittered delay {d:?} outside [{}, {}]ms",
                ceiling_ms / 2,
                ceiling_ms
            );
        }
    }

    // 2. Under default policy: disconnect after sendMessage -> 1 attempt + Outcome::Unknown.
    let sleeper = RecordingSleeper::default();
    let t = ScriptedTransport::new([Err(MockErr::Network)]);
    let api = Client::new(t.clone()).with_retry_with_jitter(
        RetryPolicy::telega(),
        sleeper.clone(),
        MidJitter,
    );
    let err = complete(api.execute(SendMessage::new(42, "Once"))).expect_err("disconnect");
    assert_eq!(err.outcome(), Outcome::Unknown);
    assert_eq!(t.calls().len(), 1);
    assert!(sleeper.delays().is_empty());

    // 3. Under default policy: getMe with consecutive 5xx -> 4 attempts (3 sleeps).
    let sleeper = RecordingSleeper::default();
    let t = ScriptedTransport::new([
        Err(MockErr::Gateway502),
        Err(MockErr::Gateway502),
        Err(MockErr::Gateway502),
        Err(MockErr::Gateway502),
    ]);
    let api = Client::new(t.clone()).with_retry_with_jitter(
        RetryPolicy::telega(),
        sleeper.clone(),
        MidJitter,
    );
    let err = complete(api.execute(GetMe::new())).expect_err("exhausted 5xx");
    assert_eq!(err.outcome(), Outcome::Transient);
    assert_eq!(t.calls().len(), 4);
    assert_eq!(
        sleeper.delays(),
        [
            Duration::from_millis(750),
            Duration::from_millis(1500),
            Duration::from_millis(3000),
        ]
    );

    // 4. Independent 5xx vs transport rules: Always for 5xx, Never for transport.
    let policy = RetryPolicy::telega()
        .with_jitter(false)
        .retry_on_server_errors(RetryOn::Always)
        .retry_on_transport_errors(RetryOn::Never);
    let sleeper = RecordingSleeper::default();
    let t = ScriptedTransport::new([Err(MockErr::Gateway502), Ok(msg_ok())]);
    let api = Client::new(t.clone()).with_retry(policy, sleeper.clone());
    assert_eq!(
        complete(api.execute(SendMessage::new(42, "ok")))
            .expect("retried 5xx")
            .message_id,
        7
    );
    assert_eq!(t.calls().len(), 2);
    assert_eq!(sleeper.delays(), [Duration::from_secs(1)]);

    let sleeper = RecordingSleeper::default();
    let t = ScriptedTransport::new([Err(MockErr::Network)]);
    let api = Client::new(t.clone()).with_retry(policy, sleeper.clone());
    assert!(complete(api.execute(GetMe::new())).is_err());
    assert_eq!(
        t.calls().len(),
        1,
        "Never must not retry even idempotent getMe"
    );

    // Permanent transport error is never retried even under RetryOn::Always.
    let sleeper = RecordingSleeper::default();
    let t = ScriptedTransport::new([Err(MockErr::Permanent)]);
    let api = Client::new(t.clone()).with_retry(
        RetryPolicy::telega()
            .retry_on_transport_errors(RetryOn::Always)
            .retry_on_server_errors(RetryOn::Always),
        sleeper.clone(),
    );
    let err = complete(api.execute(GetMe::new())).expect_err("permanent");
    assert_eq!(err.outcome(), Outcome::Permanent);
    assert_eq!(t.calls().len(), 1);
    assert!(sleeper.delays().is_empty());
}

#[test]
fn retry_policy_handles_429_unknown_method_cancel_streams_and_sync_parity() {
    // Explicit 429: 60s retries, 61s returns immediately.
    let r429 = |secs: i64| {
        Ok(json!({
            "ok": false,
            "error_code": 429,
            "description": "Too Many Requests",
            "parameters": {"retry_after": secs}
        })
        .to_string()
        .into_bytes())
    };
    let sleeper = RecordingSleeper::default();
    let t = ScriptedTransport::new([r429(60), Ok(msg_ok())]);
    let api = Client::new(t.clone()).with_retry(RetryPolicy::telega(), sleeper.clone());
    assert!(complete(api.execute(SendMessage::new(42, "rate"))).is_ok());
    assert_eq!(t.calls().len(), 2);
    assert_eq!(sleeper.delays(), [Duration::from_secs(60)]);

    let sleeper = RecordingSleeper::default();
    let t = ScriptedTransport::new([r429(61)]);
    let api = Client::new(t.clone()).with_retry(RetryPolicy::telega(), sleeper.clone());
    let err = complete(api.execute(SendMessage::new(42, "rate"))).expect_err("61s too long");
    assert_eq!(err.retry_after(), Some(Duration::from_secs(61)));
    assert_eq!(t.calls().len(), 1);
    assert!(sleeper.delays().is_empty());

    // Unknown method is never retried automatically under OnlyIdempotent.
    let sleeper = RecordingSleeper::default();
    let t = ScriptedTransport::new([Err(MockErr::Gateway502)]);
    let api = Client::new(t.clone()).with_retry(RetryPolicy::telega(), sleeper);
    assert!(complete(api.execute(CustomUnknownMethod {})).is_err());
    assert_eq!(t.calls().len(), 1);

    // 7. Single-attempt budget excludes retries.
    let sleeper = RecordingSleeper::default();
    let t = ScriptedTransport::new([r429(1)]);
    let api =
        Client::new(t.clone()).with_retry(RetryPolicy::telega().max_attempts(1), sleeper.clone());
    assert!(complete(api.execute(GetMe::new())).is_err());
    assert_eq!(t.calls().len(), 1);
    assert!(sleeper.delays().is_empty());

    // 8. Cancellation during pause prevents the next attempt.
    let sleeper = RecordingSleeper::stalling();
    let t = ScriptedTransport::new([
        Err(MockErr::Gateway502),
        Ok(bot_info_json(1, "Never").into_bytes()),
    ]);
    let api = Client::new(t.clone())
        .with_retry(RetryPolicy::telega().with_jitter(false), sleeper.clone());
    {
        let mut fut = pin!(api.execute(GetMe::new()));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
        assert_eq!(t.calls().len(), 1);
        assert_eq!(sleeper.delays(), [Duration::from_secs(1)]);
    }
    assert_eq!(
        t.calls().len(),
        1,
        "cancelled pause must not issue attempt 2"
    );

    // 9. One-shot stream is never replayed on retry and explains why.
    let sleeper = RecordingSleeper::default();
    let t = ScriptedTransport::new([r429(1), Ok(msg_ok())]);
    let api = Client::new(t.clone()).with_retry(RetryPolicy::telega(), sleeper.clone());
    let err = complete(api.execute(SendPhoto::new(
        42,
        InputFile::reader("stream.jpg", Cursor::new(vec![1, 2, 3])),
    )))
    .expect_err("non-replayable stream");
    assert!(matches!(
        err,
        ClientError::NonReplayable {
            method: "sendPhoto",
            ..
        }
    ));
    assert_eq!(t.calls().len(), 1);
    assert!(sleeper.delays().is_empty());
}

#[test]
fn sync_retry_shares_attempt_calculation() {
    let sync_sleeps = Arc::new(AtomicUsize::new(0));
    let t = ScriptedTransport::new([
        Err(MockErr::Gateway502),
        Ok(bot_info_json(5, "Sync").into_bytes()),
    ]);
    let sync_client = Client::new(t.clone());
    let me = execute_sync_with_retry(
        &sync_client,
        RetryPolicy::telega().with_jitter(false),
        &MidJitter,
        |delay| {
            assert_eq!(delay, Duration::from_secs(1));
            sync_sleeps.fetch_add(1, Ordering::SeqCst);
        },
        GetMe::new(),
    )
    .expect("sync retry succeeded");
    assert_eq!(me.first_name, "Sync");
    assert_eq!(sync_sleeps.load(Ordering::SeqCst), 1);
    assert_eq!(t.calls().len(), 2);
}

#[test]
fn idempotency_table_pins_key_methods_and_get_updates_retry_semantics() {
    assert_eq!(lookup_idempotent("sendChatAction"), Some(true));
    assert_eq!(lookup_idempotent("answerGuestQuery"), Some(false));
    assert_eq!(lookup_idempotent("answerWebAppQuery"), Some(false));
    assert_eq!(lookup_idempotent("setMySettings"), Some(true));
    assert!(!is_idempotent("unknownMethod"));

    // sendChatAction retries on 5xx under OnlyIdempotent.
    let sleeper = RecordingSleeper::default();
    let t = ScriptedTransport::new([
        Err(MockErr::Gateway502),
        Ok(r#"{"ok":true,"result":true}"#.as_bytes().to_vec()),
    ]);
    let api = Client::new(t.clone()).with_retry(RetryPolicy::telega().with_jitter(false), sleeper);
    assert!(complete(api.execute(SendChatAction::new(42, "typing"))).expect("retried"));
    assert_eq!(t.calls().len(), 2);

    // getUpdates disconnect yields Outcome::Transient and retries cleanly with the same offset.
    let sleeper = RecordingSleeper::default();
    let t = ScriptedTransport::new([
        Err(MockErr::Network),
        Ok(r#"{"ok":true,"result":[]}"#.as_bytes().to_vec()),
    ]);
    let api = Client::new(t.clone()).with_retry(RetryPolicy::telega().with_jitter(false), sleeper);
    assert!(
        complete(api.execute(GetUpdates::new().offset(55)))
            .expect("retried poll")
            .is_empty()
    );
    assert_eq!(t.calls().len(), 2);
    assert_eq!(t.calls()[0].1["offset"], 55);
    assert_eq!(t.calls()[1].1["offset"], 55);
}
