//! Managed polling against a scripted Bot API, using only Tokio's virtual clock.

use std::{sync::Arc, time::Duration};

use relega_core::bot::Bot;
use relega_telegram_client::{ClientError, update_info::UpdateKind};
use relega_testing::{
    factory::Factory,
    mock::{bool_response, error_response, ok_response, stateful_client},
};
use relega_tokio::{ConfigError, PollError, Polling, Registry, RejectReason, Status};
use serde_json::{Value, json};
use tokio::{
    sync::{Notify, mpsc},
    time::{Instant, timeout},
};

fn bot() -> Bot<(), (), ()> {
    Bot::new(())
}

fn setup(method: &str) -> Value {
    match method {
        "getMe" => ok_response(json!({
            "id": 9,
            "first_name": "Test",
            "is_bot": true,
            "can_join_groups": true,
            "can_read_all_group_messages": false,
            "supports_guest_queries": false,
            "supports_inline_queries": false,
            "needs_inline_query_location": false,
            "can_connect_to_business": false,
            "has_main_web_app": false,
            "has_topics_enabled": true,
            "allows_users_to_create_topics": false,
            "has_topic_sidebar": true,
            "can_manage_bots": false,
            "supports_join_request_queries": false
        })),
        "deleteWebhook" => bool_response(),
        _ => panic!("unexpected setup call {method}"),
    }
}

#[tokio::test(start_paused = true)]
async fn invalid_settings_never_touch_the_api() {
    let (api, calls) = stateful_client(|_, _| panic!("invalid configuration"));
    let actors = Registry::new(bot(), || ()).start().expect("actors");
    for limit in [0, 101] {
        assert!(matches!(
            Polling::new(api.clone(), actors.clone())
                .limit(limit)
                .start(),
            Err(ConfigError::BatchSize)
        ));
    }
    assert!(matches!(
        Polling::new(api, actors).offset(-1).start(),
        Err(ConfigError::Offset)
    ));
    assert!(calls.is_empty());
}

#[tokio::test(start_paused = true)]
async fn terminal_errors_stop_once_at_any_stage() {
    let methods = ["getMe", "deleteWebhook", "getUpdates"];
    for code in [401, 404] {
        for (index, stage) in methods.into_iter().enumerate() {
            let (api, calls) = stateful_client(move |call, n| {
                assert!(n <= index, "retried a permanent failure");
                if call.method == stage {
                    error_response(code, "permanent")
                } else {
                    setup(call.method)
                }
            });
            let actors = Registry::new(bot(), || ()).start().expect("actors");
            let (stopped, mut events) = mpsc::unbounded_channel();
            let mut running = Polling::new(api, actors.clone())
                .on_stop(move |status| stopped.send(status).expect("stop observer"))
                .start()
                .expect("start");
            assert!(matches!(
                running.wait().await,
                Err(PollError::Api(ClientError::Telegram { code: actual, .. })) if actual == code
            ));
            assert_eq!(running.status(), Status::Failed);
            assert!(actors.is_closed());
            assert_eq!(events.recv().await, Some(Status::Failed));
            assert_eq!(events.recv().await, None);
            let actual: Vec<_> = calls.snapshot().iter().map(|c| c.method).collect();
            assert_eq!(actual, &methods[..=index]);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn resolves_a_webhook_once_and_keeps_the_cursor_and_subscription() {
    let (api, calls) = stateful_client(|call, n| match (n, call.method) {
        (0, "getMe") | (1 | 4, "deleteWebhook") => setup(call.method),
        (2, "getUpdates") => error_response(409, "webhook"),
        (3, "getWebhookInfo") => ok_response(json!({
            "url":"https://example.org/hook", "has_custom_certificate":false, "pending_update_count":4
        })),
        (5, "getUpdates") => ok_response(json!([Factory::default().text(43, "ok")])),
        (6, "getUpdates") => error_response(401, "done"),
        _ => panic!("unexpected request {n} to {}", call.method),
    });
    let log = calls.clone();
    let actors = Registry::new(bot(), || ()).start().expect("actors");
    let mut running = Polling::new(api, actors)
        .offset(41)
        .limit(7)
        .timeout(13)
        .allowed_updates([UpdateKind::Message, UpdateKind::CallbackQuery])
        .drop_pending_updates(true)
        .on_start(move |me| {
            assert_eq!(me.id, 9);
            assert!(me.can_join_groups);
            assert!(me.has_topic_sidebar);
            assert_eq!(log.len(), 2, "startup must precede getUpdates");
        })
        .start()
        .expect("start");
    assert_eq!(running.status(), Status::Starting);
    assert!(matches!(
        running.wait().await,
        Err(PollError::Api(ClientError::Telegram { code: 401, .. }))
    ));
    let history = calls.snapshot();
    assert_eq!(history[1].body["drop_pending_updates"], true);
    assert_eq!(
        history[4].body,
        json!({}),
        "recovery must preserve pending updates"
    );
    for (index, offset) in [(2, 41), (5, 41), (6, 44)] {
        assert_eq!(
            history[index].body,
            json!({
                "offset": offset, "limit": 7, "timeout": 13, "allowed_updates": ["callback_query", "message"]
            })
        );
    }
    assert_eq!(running.offset(), 44);
}

#[tokio::test(start_paused = true)]
async fn another_poller_or_repeated_conflict_is_terminal() {
    for (url, expected) in [("", 4), ("https://example.org/hook", 6)] {
        let (api, calls) = stateful_client(move |call, n| {
            assert!(n < expected, "conflict loop");
            match call.method {
                "getUpdates" => error_response(409, "conflict"),
                "getWebhookInfo" => ok_response(json!({
                    "url":url, "has_custom_certificate":false, "pending_update_count":0
                })),
                other => setup(other),
            }
        });
        let actors = Registry::new(bot(), || ()).start().expect("actors");
        let mut running = Polling::new(api, actors).start().expect("start");
        assert!(matches!(
            running.wait().await,
            Err(PollError::Api(ClientError::Telegram { code: 409, .. }))
        ));
        assert_eq!(calls.len(), expected);
    }
}

#[tokio::test(start_paused = true)]
async fn transient_delays_cap_then_reset_and_honor_retry_after() {
    let start = Instant::now();
    let expected = [0, 1, 3, 7, 15, 31, 63, 123, 183, 186, 187, 194];
    let (api, calls) = stateful_client(move |call, n| {
        if call.method != "getUpdates" {
            return setup(call.method);
        }
        let attempt = n - 2;
        assert_eq!(start.elapsed().as_secs(), expected[attempt]);
        match attempt {
            0..=7 | 9 => error_response(502, "gateway"),
            8 => ok_response(json!([])),
            10 => {
                json!({"ok":false, "error_code":429, "description":"busy", "parameters":{"retry_after":7}})
            }
            _ => error_response(404, "done"),
        }
    });
    let actors = Registry::new(bot(), || ()).start().expect("actors");
    let mut running = Polling::new(api, actors)
        .interval(Duration::from_secs(3))
        .start()
        .expect("start");
    assert!(matches!(
        running.wait().await,
        Err(PollError::Api(ClientError::Telegram { code: 404, .. }))
    ));
    assert_eq!(calls.len(), expected.len() + 2);
}

#[tokio::test(start_paused = true)]
async fn stop_interrupts_backoff() {
    let started = Arc::new(Notify::new());
    let signal = started.clone();
    let (api, calls) = stateful_client(move |call, _| {
        if call.method == "getUpdates" {
            signal.notify_one();
            error_response(503, "unavailable")
        } else {
            setup(call.method)
        }
    });
    let actors = Registry::new(bot(), || ()).start().expect("actors");
    let mut running = Polling::new(api, actors).start().expect("start");
    started.notified().await;
    assert_eq!(running.status(), Status::Running);
    running.stop();
    timeout(Duration::from_millis(100), running.wait())
        .await
        .expect("interrupted")
        .expect("drained");
    assert_eq!(running.status(), Status::Stopped);
    assert_eq!(calls.len(), 3);
}

#[tokio::test(start_paused = true)]
async fn malformed_empty_or_conflicting_items_stop_before_acknowledgement() {
    let message = Factory::default().message(42, "text");
    for invalid in [
        json!({"update_id":42, "message":"private payload"}),
        json!({"update_id":42}),
        json!({"update_id":42, "message":message, "edited_message":message}),
    ] {
        let malformed = invalid["message"].is_string();
        let (api, calls) = stateful_client(move |call, n| {
            assert!(n <= 2, "bad batch was retried");
            if call.method == "getUpdates" {
                let factory = Factory::default();
                ok_response(json!([
                    factory.text(41, "first"),
                    invalid,
                    factory.text(44, "last")
                ]))
            } else {
                setup(call.method)
            }
        });
        let actors = Registry::new(bot(), || ()).start().expect("actors");
        let mut running = Polling::new(api, actors).offset(41).start().expect("start");
        let error = running.wait().await.expect_err("bad batch");
        if malformed {
            assert!(matches!(error, PollError::Api(ClientError::Decode { .. })));
            assert!(error.to_string().contains("result[1]"));
            assert!(!error.to_string().contains("private payload"));
        } else {
            assert!(matches!(
                error,
                PollError::Update {
                    index: 1,
                    id: 42,
                    reason: RejectReason::NoKey
                }
            ));
        }
        assert_eq!(running.offset(), 41);
        assert_eq!(calls.len(), 3);
    }
}

#[tokio::test(start_paused = true)]
async fn never_repeat_a_destructive_delete_after_an_ambiguous_failure() {
    let (api, calls) = stateful_client(|call, n| match n {
        0 => setup(call.method),
        1 => error_response(502, "upstream unavailable"),
        _ => panic!("a second delete could discard new updates"),
    });
    let actors = Registry::new(bot(), || ()).start().expect("actors");
    let mut running = Polling::new(api, actors)
        .drop_pending_updates(true)
        .start()
        .expect("start");
    assert!(matches!(
        running.wait().await,
        Err(PollError::DropPending(_))
    ));
    assert_eq!(calls.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn recovery_retries_a_transient_webhook_inspection() {
    let (api, calls) = stateful_client(|call, n| match n {
        0 | 1 | 5 => setup(call.method),
        2 => error_response(409, "conflict"),
        3 => error_response(503, "gateway"),
        4 => ok_response(
            json!({"url":"https://example.org/hook","has_custom_certificate":false,"pending_update_count":1}),
        ),
        _ => error_response(404, "finished"),
    });
    let actors = Registry::new(bot(), || ()).start().expect("actors");
    let mut running = Polling::new(api, actors).start().expect("poller");
    assert!(matches!(
        running.wait().await,
        Err(PollError::Api(ClientError::Telegram { code: 404, .. }))
    ));
    let history = calls.snapshot();
    assert_eq!(history[3].method, "getWebhookInfo");
    assert_eq!(history[4].method, "getWebhookInfo");
    assert_eq!(history[5].body, json!({}));
    assert_eq!(history.len(), 7);
}

#[tokio::test(start_paused = true)]
async fn bad_transport_configuration_is_not_retried() {
    use relega_telegram_client::{Client, Transport};
    use std::{future::ready, io};

    struct Misconfigured;
    impl Transport for Misconfigured {
        type Error = io::Error;
        fn is_transient(_: &Self::Error) -> bool {
            false
        }
        fn post_json(
            &self,
            _: &'static str,
            _: Vec<u8>,
        ) -> impl Future<Output = io::Result<Vec<u8>>> {
            ready(Err(io::Error::other("invalid local deadline")))
        }
    }
    let actors = Registry::new(bot(), || ()).start().expect("actors");
    let mut running = Polling::new(Client::new(Misconfigured), actors)
        .start()
        .expect("start");
    let result = timeout(Duration::from_millis(10), running.wait())
        .await
        .expect("no backoff");
    assert!(matches!(
        result,
        Err(PollError::Api(ClientError::Transport {
            transient: false,
            ..
        }))
    ));
}
