//! Comprehensive D1 acceptance tests (`AC-D1.2` through `AC-D1.5`):
//! - All reusable `wait_*` matchers (any, command, commands, text, hears, message,
//!   callback, photo, audio, video, voice, number with inclusive bounds, email,
//!   choice returning domain value, custom predicate)
//! - Miss policy (hint handler vs unhandled ordinary input, bypass of commands,
//!   `shipping_query`, and `pre_checkout_query` without clearing wait, distinction
//!   from open-scene `Pass`)
//! - Single-owner concurrency races (reply queued behind command, timeout vs reply
//!   vs in-handler cancel vs external cancel by key, stale timer from earlier attempt
//!   never cancelling a newer wait, displaced wait never resurrecting, `map_error`)
//! - Non-blocking proof (`AC-D1.5`): two messages sent back-to-back finish two turns
//!   with zero success-wait timer.

use std::future::{Future, pending, ready};
use std::mem;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_client::model::{Message, Update};
use relega_core::bot::{Bot, Change, ChatActor, Context, Outcome, Plugin, Program};
use relega_core::router::{Command, Router, Text, command, text};
use relega_core::wait::{
    ChoiceSelection, ChoiceSpec, TextPattern, WaitAttemptId, WaitHandle, wait_any, wait_audio,
    wait_callback, wait_callback_matching, wait_choice, wait_command, wait_commands, wait_email,
    wait_for, wait_hears, wait_message, wait_number, wait_photo, wait_text, wait_video, wait_voice,
};
use relega_testing::factory::{self, Factory};
use relega_tokio::{Registry, RejectReason, RuntimeEvent, SessionKey, TurnError};
use serde_json::json;
use tokio::spawn;
use tokio::sync::Notify;
use tokio::task::yield_now;
use tokio::time::{advance, pause, sleep, timeout};

#[derive(Debug, Clone, PartialEq, Eq)]
enum PlanTier {
    Free,
    Pro,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct State {
    log: Vec<String>,
    open_scene: bool,
}

#[derive(Default, Clone)]
struct Recorder(Arc<Mutex<Vec<String>>>);

impl Recorder {
    fn push(&self, item: impl Into<String>) {
        self.0.lock().expect("recorder").push(item.into());
    }

    fn take(&self) -> Vec<String> {
        mem::take(&mut *self.0.lock().expect("recorder"))
    }
}

fn shipping_query(update_id: i64, user_id: i64) -> Update {
    serde_json::from_value(json!({
        "update_id": update_id,
        "shipping_query": {
            "id": format!("ship-{update_id}"),
            "from": { "id": user_id, "is_bot": false, "first_name": "Guest" },
            "invoice_payload": "order-1",
            "shipping_address": {
                "country_code": "US",
                "state": "CA",
                "city": "SF",
                "street_line1": "1 Market St",
                "street_line2": "",
                "post_code": "94105"
            }
        }
    }))
    .expect("valid shipping_query update")
}

fn pre_checkout_query(update_id: i64, user_id: i64) -> Update {
    serde_json::from_value(json!({
        "update_id": update_id,
        "pre_checkout_query": {
            "id": format!("pre-{update_id}"),
            "from": { "id": user_id, "is_bot": false, "first_name": "Guest" },
            "currency": "USD",
            "total_amount": 500,
            "invoice_payload": "order-1"
        }
    }))
    .expect("valid pre_checkout_query update")
}

#[test]
#[allow(clippy::too_many_lines)]
fn ac_d1_2_reusable_wait_library_covers_all_kinds_and_keeps_waiting_on_mismatch() {
    let f = Factory::default();

    // 1. wait_any
    assert!(wait_any().evaluate(&f.text(1, "anything")).is_some());
    assert!(wait_any().evaluate(&f.callback(2, "btn")).is_some());

    // 2. wait_command & wait_commands
    let cmd_wait = wait_command("confirm");
    assert_eq!(
        cmd_wait
            .evaluate(&f.command(3, "/confirm 42"))
            .map(|c| c.args),
        Some("42".into())
    );
    assert!(cmd_wait.evaluate(&f.command(4, "/other")).is_none());
    assert!(cmd_wait.evaluate(&f.text(5, "confirm")).is_none());

    let multi_cmd_wait = wait_commands(["yes", "/ok"]);
    let matched = multi_cmd_wait
        .evaluate(&f.command(6, "/ok now"))
        .expect("matched /ok");
    assert_eq!(matched.name, "ok");
    assert_eq!(matched.args, "now");
    assert!(multi_cmd_wait.evaluate(&f.command(7, "/no")).is_none());

    // 3. wait_text & wait_hears
    assert_eq!(
        wait_text().evaluate(&f.text(8, "hello")),
        Some("hello".into())
    );
    assert!(wait_text().evaluate(&f.command(9, "/start")).is_none());

    let hears = wait_hears(TextPattern::wildcard("table-*"));
    assert_eq!(
        hears.evaluate(&f.text(10, "table-7")),
        Some("table-7".into())
    );
    assert!(hears.evaluate(&f.text(11, "chair-7")).is_none());

    // 4. wait_message
    assert!(wait_message().evaluate(&f.text(12, "msg")).is_some());
    assert!(
        wait_message()
            .evaluate(&f.photo(13, vec![factory::photo_size("p1")]))
            .is_some()
    );
    assert!(wait_message().evaluate(&f.callback(14, "x")).is_none());

    // 5. wait_callback & wait_callback_matching
    assert_eq!(
        wait_callback()
            .evaluate(&f.callback(15, "act:1"))
            .map(|c| c.data),
        Some("act:1".into())
    );
    let cb_prefix = wait_callback_matching(TextPattern::prefix("pay:"));
    assert!(cb_prefix.evaluate(&f.callback(16, "pay:ok")).is_some());
    assert!(cb_prefix.evaluate(&f.callback(17, "other:ok")).is_none());
    assert!(cb_prefix.evaluate(&f.text(18, "pay:ok")).is_none());

    // 6. photo, audio, video, voice
    assert_eq!(
        wait_photo()
            .evaluate(&f.photo(
                19,
                vec![factory::photo_size("small"), factory::photo_size("big")]
            ))
            .map(|p| p.file_id),
        Some("big".into())
    );
    assert!(wait_photo().evaluate(&f.text(20, "no photo")).is_none());
    assert!(
        wait_audio()
            .evaluate(&f.audio(21, factory::audio()))
            .is_some()
    );
    assert!(
        wait_video()
            .evaluate(&f.video(22, factory::video()))
            .is_some()
    );
    assert!(
        wait_voice()
            .evaluate(&f.voice(23, factory::voice()))
            .is_some()
    );

    // 7. wait_number (inclusive both ends + float finite check)
    let age_wait = wait_number::<i64>(Some(18), Some(65));
    assert_eq!(age_wait.evaluate(&f.text(24, "18")), Some(18));
    assert_eq!(age_wait.evaluate(&f.text(25, "65")), Some(65));
    assert!(age_wait.evaluate(&f.text(26, "17")).is_none());
    assert!(age_wait.evaluate(&f.text(27, "66")).is_none());
    assert!(age_wait.evaluate(&f.text(28, "abc")).is_none());
    assert!(
        wait_number::<f64>(None, None)
            .evaluate(&f.text(29, "NaN"))
            .is_none()
    );

    // 8. wait_email
    assert_eq!(
        wait_email().evaluate(&f.text(30, " guest@bistro.org ")),
        Some("guest@bistro.org".into())
    );
    assert!(wait_email().evaluate(&f.text(31, "not-an-email")).is_none());

    // 9. wait_choice returning domain value; invalid index/foreign prefix leaves waiting
    let spec = ChoiceSpec::new([("Free", PlanTier::Free), ("Pro", PlanTier::Pro)]);
    let choice_wait = wait_choice(spec);
    assert_eq!(
        choice_wait
            .evaluate(&f.callback(32, "choice:1"))
            .map(|s| s.value),
        Some(PlanTier::Pro)
    );
    assert!(choice_wait.evaluate(&f.callback(33, "choice:9")).is_none());
    assert!(choice_wait.evaluate(&f.callback(34, "choice:01")).is_none());
    assert!(choice_wait.evaluate(&f.callback(35, "other:0")).is_none());
    assert!(choice_wait.evaluate(&f.text(36, "choice:0")).is_none());

    // 10. wait_for custom predicate
    let pred = wait_for(|u| {
        u.message
            .as_deref()
            .and_then(|m| m.text.as_deref())
            .is_some_and(|t| t.starts_with("VIP:"))
    });
    assert!(pred.evaluate(&f.text(37, "VIP:Anna")).is_some());
    assert!(pred.evaluate(&f.text(38, "guest")).is_none());
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d1_2_and_d1_3_miss_policy_bypass_and_distinction_from_open_scene_pass() {
    struct PaymentAndScenePlugin;

    impl Plugin<State, &'static str, Recorder> for PaymentAndScenePlugin {
        fn handle(
            &self,
            ctx: Context<'_, State, Recorder>,
        ) -> impl Future<Output = Result<Change<State>, &'static str>> {
            if let Some(q) = &ctx.update.shipping_query {
                ctx.deps.push(format!("shipping:{}", q.id));
                return ready(Ok(Change::Handled));
            }
            if let Some(q) = &ctx.update.pre_checkout_query {
                ctx.deps.push(format!("pre_checkout:{}", q.id));
                return ready(Ok(Change::Handled));
            }
            if let Some(msg) = ctx.update.message.as_deref() {
                match msg.text.as_deref() {
                    Some("/ask_with_hint") => {
                        ctx.deps.push("prompt:number");
                        ctx.wait().arm::<&'static str>(
                            wait_number::<i64>(Some(1), Some(5))
                                .then(|n, next_ctx: Context<'_, State, Recorder>| {
                                    let mut next = next_ctx.session.clone();
                                    next.log.push(format!("num:{n}"));
                                    next_ctx.deps.push(format!("got:{n}"));
                                    ready(Ok(Change::Set(next)))
                                })
                                .on_miss(|miss_ctx: Context<'_, State, Recorder>| {
                                    miss_ctx.deps.push("hint:1..=5");
                                    ready(Ok(Change::Handled))
                                }),
                        );
                        return ready(Ok(Change::Handled));
                    }
                    Some("/ask_silent") => {
                        ctx.deps.push("prompt:choice");
                        let spec =
                            ChoiceSpec::new([("Free", PlanTier::Free), ("Pro", PlanTier::Pro)]);
                        ctx.wait().arm::<&'static str>(wait_choice(spec).then(
                            |sel: ChoiceSelection<PlanTier>,
                             next_ctx: Context<'_, State, Recorder>| {
                                next_ctx.deps.push(format!("picked:{:?}", sel.value));
                                ready(Ok(Change::Handled))
                            },
                        ));
                        return ready(Ok(Change::Handled));
                    }
                    Some("/help") => {
                        ctx.deps.push("router:help");
                        return ready(Ok(Change::Handled));
                    }
                    Some("/cancel") => {
                        ctx.wait().cancel();
                        ctx.deps.push("router:cancelled");
                        return ready(Ok(Change::Handled));
                    }
                    Some("/open_scene") => {
                        let mut next = ctx.session.clone();
                        next.open_scene = true;
                        return ready(Ok(Change::Set(next)));
                    }
                    _ => {}
                }
            }
            ready(Ok(Change::Pass))
        }
    }

    // Fallback echo plugin: MUST catch Pass from an open scene, MUST NOT catch missed
    // regular input while a short wait is armed (`AC-D1.3`).
    struct FallbackEcho;
    impl Plugin<State, &'static str, Recorder> for FallbackEcho {
        fn handle(
            &self,
            ctx: Context<'_, State, Recorder>,
        ) -> impl Future<Output = Result<Change<State>, &'static str>> {
            if let Some(t) = ctx
                .update
                .message
                .as_deref()
                .and_then(|m| m.text.as_deref())
            {
                ctx.deps.push(format!("echo:{t}"));
                return ready(Ok(Change::Handled));
            }
            ready(Ok(Change::Pass))
        }
    }

    let recorder = Recorder::default();
    let program = Bot::new(recorder.clone()).plugin((PaymentAndScenePlugin, FallbackEcho));
    let mut actor = ChatActor::new(State::default());
    let f = Factory::default();

    // Open scene returns Pass -> FallbackEcho handles ordinary text.
    assert_eq!(
        actor.receive(&program, &f.command(1, "/open_scene")).await,
        Ok(Outcome::Changed)
    );
    assert_eq!(
        actor.receive(&program, &f.text(2, "hello")).await,
        Ok(Outcome::Handled)
    );
    assert_eq!(recorder.take(), vec!["echo:hello"]);

    // Arm wait with miss hint handler:
    // - wrong text -> hint, wait stays active
    // - wrong type (photo) -> hint, wait stays active
    // - /help, shipping_query, pre_checkout_query -> bypass BEFORE miss handler, wait stays active!
    // - valid boundary 5 -> consumed and wait clears
    assert_eq!(
        actor
            .receive(&program, &f.command(3, "/ask_with_hint"))
            .await,
        Ok(Outcome::Handled)
    );
    assert!(actor.has_active_wait());

    assert_eq!(
        actor.receive(&program, &f.text(4, "99")).await,
        Ok(Outcome::Handled)
    );
    assert_eq!(
        actor
            .receive(&program, &f.photo(5, vec![factory::photo_size("p")]))
            .await,
        Ok(Outcome::Handled)
    );
    assert_eq!(
        actor.receive(&program, &f.command(6, "/help")).await,
        Ok(Outcome::Handled)
    );
    assert_eq!(
        actor.receive(&program, &shipping_query(7, 1)).await,
        Ok(Outcome::Handled)
    );
    assert_eq!(
        actor.receive(&program, &pre_checkout_query(8, 1)).await,
        Ok(Outcome::Handled)
    );
    assert!(
        actor.has_active_wait(),
        "bypasses and misses must keep wait active"
    );

    assert_eq!(
        actor.receive(&program, &f.text(9, "5")).await,
        Ok(Outcome::Changed)
    );
    assert!(!actor.has_active_wait());
    assert_eq!(
        recorder.take(),
        vec![
            "prompt:number",
            "hint:1..=5",
            "hint:1..=5",
            "router:help",
            "shipping:ship-7",
            "pre_checkout:pre-8",
            "got:5"
        ]
    );

    // Arm silent wait (no miss handler):
    // - unexpected ordinary text and bad choice index return Unmatched (NOT FallbackEcho!)
    // - wait stays active until valid choice arrives or /cancel cancels it.
    assert_eq!(
        actor.receive(&program, &f.command(10, "/ask_silent")).await,
        Ok(Outcome::Handled)
    );
    assert_eq!(
        actor.receive(&program, &f.text(11, "plain text")).await,
        Ok(Outcome::Unmatched)
    );
    assert_eq!(
        actor.receive(&program, &f.callback(12, "choice:99")).await,
        Ok(Outcome::Unmatched)
    );
    assert_eq!(
        actor.receive(&program, &f.callback(13, "other:0")).await,
        Ok(Outcome::Unmatched)
    );
    assert!(actor.has_active_wait());
    assert_eq!(
        actor.receive(&program, &f.callback(14, "choice:0")).await,
        Ok(Outcome::Handled)
    );
    assert!(!actor.has_active_wait());
    assert_eq!(recorder.take(), vec!["prompt:choice", "picked:Free"]);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d1_4_and_d1_5_single_owner_races_timers_cancel_displacement_and_non_blocking_turns() {
    #[derive(Clone)]
    struct Deps {
        log: Recorder,
        gate: Arc<Notify>,
    }

    struct RacePlugin;
    impl Plugin<State, &'static str, Deps> for RacePlugin {
        async fn handle(
            &self,
            ctx: Context<'_, State, Deps>,
        ) -> Result<Change<State>, &'static str> {
            let Some(msg) = ctx.update.message.as_deref() else {
                return Ok(Change::Pass);
            };
            match msg.text.as_deref() {
                Some("/start_slow") => {
                    // Simulate slow turn so a reply is already queued behind the command (`AC-D1.4`).
                    ctx.deps.gate.notified().await;
                    ctx.deps.log.push("armed:first");
                    ctx.wait().arm::<&'static str>(
                        wait_text()
                            .then(|text: String, next_ctx: Context<'_, State, Deps>| {
                                next_ctx.deps.log.push(format!("first_reply:{text}"));
                                ready(Ok(Change::Handled))
                            })
                            .timeout(Duration::from_secs(5)),
                    );
                    Ok(Change::Handled)
                }
                Some("/arm_100ms") => {
                    ctx.deps.log.push("armed:100ms");
                    ctx.wait().arm::<&'static str>(
                        wait_text()
                            .then(|text: String, next_ctx: Context<'_, State, Deps>| {
                                next_ctx.deps.log.push(format!("reply_100ms:{text}"));
                                ready(Ok(Change::Handled))
                            })
                            .timeout(Duration::from_millis(100)),
                    );
                    Ok(Change::Handled)
                }
                Some("/replace_long") => {
                    ctx.deps.log.push("armed:long");
                    ctx.wait().arm::<&'static str>(
                        wait_text()
                            .then(|text: String, next_ctx: Context<'_, State, Deps>| {
                                next_ctx.deps.log.push(format!("reply_long:{text}"));
                                ready(Ok(Change::Handled))
                            })
                            .timeout(Duration::from_secs(60)),
                    );
                    Ok(Change::Handled)
                }
                Some("/cancel") => {
                    ctx.wait().cancel();
                    ctx.deps.log.push("cancelled:in_handler");
                    Ok(Change::Handled)
                }
                Some("/arm_fail") => {
                    ctx.wait().arm::<&'static str>(
                        wait_text().then(|_: String, _: Context<'_, State, Deps>| {
                            ready(Ok(Change::Handled))
                        }),
                    );
                    Err("boom")
                }
                Some(other) => {
                    ctx.deps.log.push(format!("normal:{other}"));
                    Ok(Change::Handled)
                }
                None => Ok(Change::Pass),
            }
        }
    }

    pause();

    let log = Recorder::default();
    let slow_gate = Arc::new(Notify::new());

    let events = Arc::new(Mutex::new(Vec::<RuntimeEvent>::new()));
    let events_sink = Arc::clone(&events);

    let program = Bot::new(Deps {
        log: log.clone(),
        gate: Arc::clone(&slow_gate),
    })
    .plugin(RacePlugin);
    let actors = Registry::new(program, State::default)
        .start()
        .expect("registry");
    actors.add_sink(move |ev: &RuntimeEvent| {
        events_sink.lock().expect("events").push(ev.clone());
    });

    let f = Factory::default();
    let key = SessionKey::ChatSender(f.chat_id, f.user_id);

    // 1. Reply queued directly behind command is accepted without loss (`AC-D1.4`, `AC-D1.5`).
    let t1 = actors
        .try_dispatch(f.command(1, "/start_slow"))
        .expect("t1");
    let t2 = actors.try_dispatch(f.text(2, "Anya")).expect("t2");
    slow_gate.notify_one();
    assert_eq!(t1.await.expect("t1 ok"), Outcome::Handled);
    assert_eq!(t2.await.expect("t2 ok"), Outcome::Handled);
    assert_eq!(log.take(), vec!["armed:first", "first_reply:Anya"]);
    assert_eq!(actors.active_wait_attempt(&key).await.expect("query"), None);

    // 2. Late timer from attempt N cannot cancel attempt N+1; displaced wait never resurrects.
    actors
        .try_dispatch(f.command(3, "/arm_100ms"))
        .expect("t3")
        .await
        .expect("t3 ok");
    let first_attempt = actors
        .active_wait_attempt(&key)
        .await
        .expect("attempt")
        .expect("active");
    actors
        .try_dispatch(f.command(4, "/replace_long"))
        .expect("t4")
        .await
        .expect("t4 ok");
    let second_attempt = actors
        .active_wait_attempt(&key)
        .await
        .expect("attempt")
        .expect("active");
    assert!(second_attempt > first_attempt);

    // Explicit stale-attempt cancel (simulating late timer from attempt 1) is a no-op!
    assert!(
        !actors
            .cancel_wait_attempt(&key, first_attempt)
            .await
            .expect("stale")
    );
    // Advance virtual time well past 100ms (attempt 1's timeout), still < 60s (attempt 2).
    advance(Duration::from_secs(1)).await;
    sleep(Duration::from_millis(1)).await;
    assert_eq!(
        actors.active_wait_attempt(&key).await.expect("active"),
        Some(second_attempt)
    );
    actors
        .try_dispatch(f.text(5, "still-alive"))
        .expect("t5")
        .await
        .expect("t5 ok");
    assert_eq!(
        log.take(),
        vec!["armed:100ms", "armed:long", "reply_long:still-alive"]
    );

    // 3. In-handler cancellation clears wait without resurrecting.
    actors
        .try_dispatch(f.command(6, "/replace_long"))
        .expect("t6")
        .await
        .expect("t6 ok");
    actors
        .try_dispatch(f.command(7, "/cancel"))
        .expect("t7")
        .await
        .expect("t7 ok");
    assert_eq!(actors.active_wait_attempt(&key).await.expect("none"), None);
    actors
        .try_dispatch(f.text(8, "after-cancel"))
        .expect("t8")
        .await
        .expect("t8 ok");
    assert_eq!(
        log.take(),
        vec!["armed:long", "cancelled:in_handler", "normal:after-cancel"]
    );

    // 4. External cancellation by key cancels active wait cleanly.
    actors
        .try_dispatch(f.command(9, "/replace_long"))
        .expect("t9")
        .await
        .expect("t9 ok");
    assert!(actors.cancel_wait(&key).await.expect("cancel"));
    assert!(!actors.cancel_wait(&key).await.expect("cancel again"));
    actors
        .try_dispatch(f.text(10, "after-ext-cancel"))
        .expect("t10")
        .await
        .expect("t10 ok");
    assert_eq!(log.take(), vec!["armed:long", "normal:after-ext-cancel"]);

    // 5. Real timeout expires active wait silently (with telemetry) and lets next text route normally.
    actors
        .try_dispatch(f.command(11, "/arm_100ms"))
        .expect("t11")
        .await
        .expect("t11 ok");
    advance(Duration::from_millis(150)).await;
    sleep(Duration::from_millis(1)).await;
    assert_eq!(
        actors.active_wait_attempt(&key).await.expect("expired"),
        None
    );
    actors
        .try_dispatch(f.text(12, "after-timeout"))
        .expect("t12")
        .await
        .expect("t12 ok");
    assert_eq!(log.take(), vec!["armed:100ms", "normal:after-timeout"]);

    // 6. Failed turn never commits a newly armed wait.
    let err = actors
        .try_dispatch(f.command(13, "/arm_fail"))
        .expect("t13")
        .await;
    assert!(err.is_err());
    assert_eq!(actors.active_wait_attempt(&key).await.expect("none"), None);

    // Verify telemetry recorded both WaitCancelled and WaitTimedOut.
    {
        let recorded = events.lock().expect("events");
        assert!(
            recorded
                .iter()
                .any(|e| matches!(e, RuntimeEvent::WaitCancelled))
        );
        assert!(
            recorded
                .iter()
                .any(|e| matches!(e, RuntimeEvent::WaitTimedOut))
        );
    }

    assert!(actors.shutdown(Duration::from_secs(1)).await);
}

#[tokio::test]
async fn ac_d1_4_router_wait_handle_extractor_and_map_error_work_transparently() {
    #[derive(Debug, PartialEq, Eq)]
    enum AppErr {
        Inner(&'static str),
    }

    async fn ask_name(
        _: Command,
        wait: WaitHandle<String, ()>,
    ) -> Result<Change<String>, &'static str> {
        wait.arm(
            wait_text().then(|name: String, _: Context<'_, String, ()>| {
                if name == "bad" {
                    ready(Err("rejected_name"))
                } else {
                    ready(Ok(Change::Set(name)))
                }
            }),
        );
        Ok(Change::Handled)
    }

    async fn fallback(Text(body): Text) -> Result<Change<String>, AppErr> {
        Ok(Change::Set(format!("fallback:{body}")))
    }

    let feature = Router::<String, &'static str, ()>::new()
        .on(command("name"), ask_name)
        .map_error(AppErr::Inner);

    let program = Bot::new(())
        .plugin(feature)
        .plugin(Router::new().on(text, fallback));

    let mut actor = ChatActor::new(String::new());
    let f = Factory::default();

    // Non-blocking proof (`AC-D1.5`): two consecutive turns complete immediately with no timer.
    assert_eq!(
        actor.receive(&program, &f.command(1, "/name")).await,
        Ok(Outcome::Handled)
    );
    assert_eq!(actor.active_wait_attempt(), Some(WaitAttemptId(1)));
    assert_eq!(
        actor.receive(&program, &f.text(2, "bad")).await,
        Err(AppErr::Inner("rejected_name"))
    );
    assert_eq!(actor.session(), "");

    // Re-arm and succeed.
    assert_eq!(
        actor.receive(&program, &f.command(3, "/name")).await,
        Ok(Outcome::Handled)
    );
    assert_eq!(
        actor.receive(&program, &f.text(4, "Anya")).await,
        Ok(Outcome::Changed)
    );
    assert_eq!(actor.session(), "Anya");

    // Next normal text hits fallback router.
    let _: Message = f.message(5, "hi");
    assert_eq!(
        actor.receive(&program, &f.text(5, "hi")).await,
        Ok(Outcome::Changed)
    );
    assert_eq!(actor.session(), "fallback:hi");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d1_2_edited_message_excluded_commands_bypass_wait_message_and_filter_combinators() {
    struct MsgWaitPlugin;
    impl Plugin<State, &'static str, Recorder> for MsgWaitPlugin {
        fn handle(
            &self,
            ctx: Context<'_, State, Recorder>,
        ) -> impl Future<Output = Result<Change<State>, &'static str>> {
            if let Some(msg) = ctx.update.message.as_deref() {
                let text = msg.text.as_deref();
                if text == Some("/ask_msg") {
                    ctx.wait().arm::<&'static str>(wait_message().then(
                        |m: Message, next_ctx: Context<'_, State, Recorder>| {
                            next_ctx
                                .deps
                                .push(format!("got_msg:{}", m.text.unwrap_or_default()));
                            ready(Ok(Change::Handled))
                        },
                    ));
                    return ready(Ok(Change::Handled));
                } else if text == Some("/help") {
                    ctx.deps.push("help_ran");
                    return ready(Ok(Change::Handled));
                }
            }
            ready(Ok(Change::Pass))
        }
    }

    let f = Factory::default();

    // `edited_message` MUST NOT trigger any fresh-message wait (`AC-D1.2`).
    let edited_text = f.edited_text(1, "42");
    let edited_cmd = f.edited_text(2, "/confirm");
    assert!(wait_text().evaluate(&edited_text).is_none());
    assert!(
        wait_hears(TextPattern::exact("42"))
            .evaluate(&edited_text)
            .is_none()
    );
    assert!(wait_message().evaluate(&edited_text).is_none());
    assert!(
        wait_number::<i64>(Some(1), Some(100))
            .evaluate(&edited_text)
            .is_none()
    );
    assert!(wait_email().evaluate(&f.edited_text(3, "a@b.co")).is_none());
    assert!(wait_command("confirm").evaluate(&edited_cmd).is_none());
    assert!(wait_commands(["confirm"]).evaluate(&edited_cmd).is_none());

    // `wait_message()` excludes commands so commands bypass to the router (`AC-D1.2`, `AC-D1.3`).
    assert!(wait_message().evaluate(&f.command(4, "/help")).is_none());
    assert!(wait_message().should_bypass(&f.command(4, "/help")));
    assert!(wait_message().evaluate(&f.text(5, "plain")).is_some());

    // `filter` and `filter_map` keep waiting on rejection and transform on acceptance (`AC-D1.2`).
    let filtered = wait_text().filter(|s| s.len() >= 3);
    assert!(filtered.evaluate(&f.text(6, "ab")).is_none());
    assert_eq!(filtered.evaluate(&f.text(7, "abc")), Some("abc".into()));

    let mapped = wait_text().filter_map(|s| s.strip_prefix("id:").map(str::to_owned));
    assert!(mapped.evaluate(&f.text(8, "plain")).is_none());
    assert_eq!(mapped.evaluate(&f.text(9, "id:42")), Some("42".into()));

    // End-to-end actor proof: `/help` bypasses `wait_message()` without dropping the wait,
    // and `edited_message` does not satisfy `wait_message()`.
    let rec = Recorder::default();
    let program = Bot::new(rec.clone()).plugin(MsgWaitPlugin);
    let mut actor = ChatActor::new(State::default());

    assert_eq!(
        actor.receive(&program, &f.command(10, "/ask_msg")).await,
        Ok(Outcome::Handled)
    );
    assert_eq!(
        actor.receive(&program, &f.command(11, "/help")).await,
        Ok(Outcome::Handled)
    );
    assert!(
        actor.has_active_wait(),
        "command must bypass wait_message without dropping it"
    );
    assert_eq!(
        actor.receive(&program, &f.edited_text(12, "edited")).await,
        Ok(Outcome::Unmatched)
    );
    assert!(
        actor.has_active_wait(),
        "edited_message must not consume wait_message"
    );
    assert_eq!(
        actor.receive(&program, &f.text(13, "real reply")).await,
        Ok(Outcome::Handled)
    );
    assert!(!actor.has_active_wait());
    assert_eq!(rec.take(), vec!["help_ran", "got_msg:real reply"]);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d1_3_active_wait_survives_bypassed_turn_timeout_and_panic() {
    struct FaultyBypassPlugin;
    impl Plugin<State, &'static str, Recorder> for FaultyBypassPlugin {
        async fn handle(
            &self,
            ctx: Context<'_, State, Recorder>,
        ) -> Result<Change<State>, &'static str> {
            let Some(msg) = ctx.update.message.as_deref() else {
                return Ok(Change::Pass);
            };
            match msg.text.as_deref() {
                Some("/ask") => {
                    ctx.wait().arm::<&'static str>(
                        wait_text()
                            .then(|answer: String, next_ctx: Context<'_, State, Recorder>| {
                                next_ctx.deps.push(format!("answered:{answer}"));
                                ready(Ok(Change::Handled))
                            })
                            .timeout(Duration::from_secs(30)),
                    );
                    Ok(Change::Handled)
                }
                Some("/hang") => {
                    pending::<()>().await;
                    Ok(Change::Handled)
                }
                Some("/panic") => {
                    panic!("simulated bypassed command panic");
                }
                _ => Ok(Change::Pass),
            }
        }
    }

    let rec = Recorder::default();
    let program = Bot::new(rec.clone()).plugin(FaultyBypassPlugin);
    let actors = Registry::new(program, State::default)
        .turn_timeout(Duration::from_millis(25))
        .start()
        .expect("registry");
    let f = Factory::default();
    let key = SessionKey::ChatSender(f.chat_id, f.user_id);

    actors
        .try_dispatch(f.command(1, "/ask"))
        .expect("arm")
        .await
        .expect("armed");
    let attempt = actors
        .active_wait_attempt(&key)
        .await
        .expect("query")
        .expect("active");

    // 1. Bypassed command hits turn_timeout -> active wait MUST survive!
    let timed_out = actors
        .try_dispatch(f.command(2, "/hang"))
        .expect("hang")
        .await;
    assert!(timed_out.is_err());
    assert_eq!(
        actors
            .active_wait_attempt(&key)
            .await
            .expect("still active"),
        Some(attempt)
    );

    // 2. Bypassed command panics -> active wait MUST survive!
    let panicked = actors
        .try_dispatch(f.command(3, "/panic"))
        .expect("panic")
        .await;
    assert!(panicked.is_err());
    assert_eq!(
        actors
            .active_wait_attempt(&key)
            .await
            .expect("still active after panic"),
        Some(attempt)
    );

    // 3. Real reply still completes the surviving wait.
    actors
        .try_dispatch(f.text(4, "survived"))
        .expect("reply")
        .await
        .expect("handled");
    assert_eq!(actors.active_wait_attempt(&key).await.expect("done"), None);
    assert_eq!(rec.take(), vec!["answered:survived"]);
    assert!(actors.shutdown(Duration::from_secs(1)).await);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d1_4_chained_waits_under_map_error_huge_timeout_and_nonblocking_cancel_wait() {
    #[derive(Debug, PartialEq, Eq)]
    enum InnerErr {
        BadStep,
    }
    #[derive(Debug, PartialEq, Eq)]
    enum OuterErr {
        Wrapped(InnerErr),
    }

    struct ChainedPlugin;
    impl Plugin<Vec<String>, InnerErr, ()> for ChainedPlugin {
        fn handle(
            &self,
            ctx: Context<'_, Vec<String>, ()>,
        ) -> impl Future<Output = Result<Change<Vec<String>>, InnerErr>> {
            if ctx
                .update
                .message
                .as_deref()
                .and_then(|m| m.text.as_deref())
                == Some("/chain")
            {
                ctx.wait().arm::<InnerErr>(wait_text().then(
                    |first: String, step1_ctx: Context<'_, Vec<String>, ()>| {
                        let mut next = step1_ctx.session.clone();
                        next.push(first);
                        // Arm a SECOND wait with InnerErr inside the first mapped wait!
                        step1_ctx.wait().arm::<InnerErr>(wait_text().then(
                            |second: String, step2_ctx: Context<'_, Vec<String>, ()>| {
                                if second == "fail" {
                                    return ready(Err(InnerErr::BadStep));
                                }
                                let mut done = step2_ctx.session.clone();
                                done.push(second);
                                ready(Ok(Change::Set(done)))
                            },
                        ));
                        ready(Ok(Change::Set(next)))
                    },
                ));
                return ready(Ok(Change::Handled));
            }
            ready(Ok(Change::Pass))
        }
    }

    struct QueueFullPlugin {
        entered: Arc<Notify>,
        gate: Arc<Notify>,
    }
    impl Plugin<State, &'static str, ()> for QueueFullPlugin {
        async fn handle(&self, ctx: Context<'_, State, ()>) -> Result<Change<State>, &'static str> {
            match ctx
                .update
                .message
                .as_deref()
                .and_then(|m| m.text.as_deref())
            {
                Some("/huge") => {
                    ctx.wait().arm::<&'static str>(
                        wait_text()
                            .then(|_: String, _: Context<'_, State, ()>| ready(Ok(Change::Handled)))
                            .timeout(Duration::MAX),
                    );
                    Ok(Change::Handled)
                }
                Some("/block") => {
                    self.entered.notify_one();
                    self.gate.notified().await;
                    Ok(Change::Handled)
                }
                _ => Ok(Change::Pass),
            }
        }
    }

    let program = Bot::<Vec<String>, OuterErr, ()>::new(())
        .plugin(ChainedPlugin.map_error(OuterErr::Wrapped));
    let mut actor = ChatActor::new(Vec::new());
    let f = Factory::default();

    assert_eq!(
        actor.receive(&program, &f.command(1, "/chain")).await,
        Ok(Outcome::Handled)
    );
    assert_eq!(
        actor.receive(&program, &f.text(2, "one")).await,
        Ok(Outcome::Changed)
    );
    assert!(
        actor.has_active_wait(),
        "chained wait armed under map_error must survive into next turn"
    );
    assert_eq!(
        actor.receive(&program, &f.text(3, "two")).await,
        Ok(Outcome::Changed)
    );
    assert_eq!(actor.session(), &vec!["one".to_owned(), "two".to_owned()]);

    // Exercise depth-2 error mapping ("fail" -> Err(OuterErr::Wrapped(InnerErr::BadStep))).
    assert_eq!(
        actor.receive(&program, &f.command(4, "/chain")).await,
        Ok(Outcome::Handled)
    );
    assert_eq!(
        actor.receive(&program, &f.text(5, "first-ok")).await,
        Ok(Outcome::Changed)
    );
    assert!(actor.has_active_wait());
    assert_eq!(
        actor.receive(&program, &f.text(6, "fail")).await,
        Err(OuterErr::Wrapped(InnerErr::BadStep))
    );
    assert!(!actor.has_active_wait());
    assert_eq!(
        actor.session(),
        &vec!["one".to_owned(), "two".to_owned(), "first-ok".to_owned()]
    );

    // Also verify Duration::MAX timeout never panics and cancel_wait never blocks on full queue.
    let entered = Arc::new(Notify::new());
    let gate = Arc::new(Notify::new());
    let actors = Registry::new(
        Bot::new(()).plugin(QueueFullPlugin {
            entered: Arc::clone(&entered),
            gate: Arc::clone(&gate),
        }),
        State::default,
    )
    .mailbox_capacity(1)
    .start()
    .expect("registry");
    let key = SessionKey::ChatSender(f.chat_id, f.user_id);

    // Duration::MAX must not panic in WaitTimerGuard::arm.
    actors
        .try_dispatch(f.command(10, "/huge"))
        .expect("huge")
        .await
        .expect("ok");
    assert!(actors.active_wait_attempt(&key).await.expect("q").is_some());

    // Fill the mailbox completely (1 running bypassed `/block` + 1 queued `/block` = mailbox full).
    let running = actors.try_dispatch(f.command(11, "/block")).expect("run");
    entered.notified().await;
    let queued = actors.try_dispatch(f.command(12, "/block")).expect("queue");
    assert!(actors.try_dispatch(f.command(13, "/block")).is_err());

    // Trigger cancel_wait while mailbox is completely full; it enters out-of-band control channel
    // without blocking on mailbox capacity and executes immediately before the queued turn!
    let actors_cancel = actors.clone();
    let key_cancel = key.clone();
    let cancel_task = spawn(async move { actors_cancel.cancel_wait(&key_cancel).await });
    yield_now().await;
    gate.notify_one();
    assert!(cancel_task.await.expect("join").expect("cancel"));
    let _ = running.await;
    gate.notify_one();
    let _ = queued.await;
    assert!(actors.shutdown(Duration::from_secs(1)).await);
}

#[tokio::test]
async fn ac_d1_3_direct_actor_wait_survives_dropped_bypass_and_miss_futures() {
    struct CancelPlugin;
    impl Plugin<State, &'static str, Recorder> for CancelPlugin {
        async fn handle(
            &self,
            ctx: Context<'_, State, Recorder>,
        ) -> Result<Change<State>, &'static str> {
            let Some(msg) = ctx.update.message.as_deref() else {
                return Ok(Change::Pass);
            };
            match msg.text.as_deref() {
                Some("/ask") => {
                    ctx.wait().arm::<&'static str>(
                        wait_number::<i64>(Some(1), Some(10))
                            .then(|n, next_ctx: Context<'_, State, Recorder>| {
                                next_ctx.deps.push(format!("got:{n}"));
                                ready(Ok(Change::Handled))
                            })
                            .on_miss(|_miss_ctx: Context<'_, State, Recorder>| async {
                                pending::<()>().await;
                                Ok(Change::Handled)
                            }),
                    );
                    Ok(Change::Handled)
                }
                Some("/hang") => {
                    pending::<()>().await;
                    Ok(Change::Handled)
                }
                _ => Ok(Change::Pass),
            }
        }
    }

    let rec = Recorder::default();
    let program = Bot::new(rec.clone()).plugin(CancelPlugin);
    let mut actor = ChatActor::new(State::default());
    let f = Factory::default();

    assert_eq!(
        actor.receive(&program, &f.command(1, "/ask")).await,
        Ok(Outcome::Handled)
    );
    assert!(actor.has_active_wait());

    // Dropping a suspended bypassed-command future must restore the active wait.
    let cancelled_bypass = timeout(
        Duration::from_millis(10),
        actor.receive(&program, &f.command(2, "/hang")),
    )
    .await;
    assert!(cancelled_bypass.is_err());
    assert!(
        actor.has_active_wait(),
        "dropped bypassed-command future on Actor::receive must preserve active wait"
    );

    // Dropping a suspended miss-handler future must also restore the active wait.
    let cancelled_miss = timeout(
        Duration::from_millis(10),
        actor.receive(&program, &f.text(3, "not-a-number")),
    )
    .await;
    assert!(cancelled_miss.is_err());
    assert!(
        actor.has_active_wait(),
        "dropped miss-handler future on Actor::receive must preserve active wait"
    );

    // Next matching reply still completes the preserved wait.
    assert_eq!(
        actor.receive(&program, &f.text(4, "7")).await,
        Ok(Outcome::Handled)
    );
    assert!(!actor.has_active_wait());
    assert_eq!(rec.take(), vec!["got:7"]);
}

#[tokio::test]
async fn ac_d1_3_registry_wait_survives_miss_handler_timeout_and_panic() {
    struct FaultyMissPlugin;
    impl Plugin<State, &'static str, Recorder> for FaultyMissPlugin {
        fn handle(
            &self,
            ctx: Context<'_, State, Recorder>,
        ) -> impl Future<Output = Result<Change<State>, &'static str>> + Send {
            let Some(msg) = ctx.update.message.as_deref() else {
                return ready(Ok(Change::Pass));
            };
            if msg.text.as_deref() == Some("/ask") {
                ctx.wait().arm::<&'static str>(
                    wait_number::<i64>(Some(1), Some(10))
                        .then(|n, next_ctx: Context<'_, State, Recorder>| {
                            next_ctx.deps.push(format!("got:{n}"));
                            ready(Ok(Change::Handled))
                        })
                        .on_miss(|miss_ctx: Context<'_, State, Recorder>| {
                            let body = miss_ctx
                                .update
                                .message
                                .as_deref()
                                .and_then(|m| m.text.as_deref());
                            let should_hang = body == Some("hang");
                            let should_panic = body == Some("panic");
                            async move {
                                if should_hang {
                                    pending::<()>().await;
                                }
                                assert!(!should_panic, "simulated miss handler panic");
                                Ok(Change::Handled)
                            }
                        })
                        .timeout(Duration::from_secs(30)),
                );
                return ready(Ok(Change::Handled));
            }
            ready(Ok(Change::Pass))
        }
    }

    let rec = Recorder::default();
    let program = Bot::new(rec.clone()).plugin(FaultyMissPlugin);
    let actors = Registry::new(program, State::default)
        .turn_timeout(Duration::from_millis(25))
        .start()
        .expect("registry");
    let f = Factory::default();
    let key = SessionKey::ChatSender(f.chat_id, f.user_id);

    actors
        .try_dispatch(f.command(1, "/ask"))
        .expect("arm")
        .await
        .expect("armed");
    let attempt = actors
        .active_wait_attempt(&key)
        .await
        .expect("query")
        .expect("active");

    // 1. Miss handler hits turn_timeout -> active wait MUST survive!
    let timed_out = actors
        .try_dispatch(f.text(2, "hang"))
        .expect("miss hang")
        .await;
    assert!(matches!(timed_out, Err(TurnError::Timeout)));
    assert_eq!(
        actors.active_wait_attempt(&key).await.expect("active"),
        Some(attempt)
    );

    // 2. Miss handler panics -> active wait MUST survive!
    let panicked = actors
        .try_dispatch(f.text(3, "panic"))
        .expect("miss panic")
        .await;
    assert!(matches!(panicked, Err(TurnError::ActorStopped)));
    assert_eq!(
        actors.active_wait_attempt(&key).await.expect("active"),
        Some(attempt)
    );

    // 3. Matching reply completes the preserved wait.
    actors
        .try_dispatch(f.text(4, "9"))
        .expect("reply")
        .await
        .expect("handled");
    assert_eq!(actors.active_wait_attempt(&key).await.expect("done"), None);
    assert_eq!(rec.take(), vec!["got:9"]);
    assert!(actors.shutdown(Duration::from_secs(1)).await);
}

#[tokio::test]
async fn ac_d1_3_repeated_misses_with_on_miss_stay_constant_depth_and_still_match() {
    struct RepeatedMissPlugin {
        misses: Arc<AtomicUsize>,
    }
    impl Plugin<State, &'static str, Recorder> for RepeatedMissPlugin {
        fn handle(
            &self,
            ctx: Context<'_, State, Recorder>,
        ) -> impl Future<Output = Result<Change<State>, &'static str>> {
            if ctx
                .update
                .message
                .as_deref()
                .and_then(|m| m.text.as_deref())
                == Some("/ask")
            {
                let misses = Arc::clone(&self.misses);
                ctx.wait().arm::<&'static str>(
                    wait_number::<i64>(Some(1), Some(10))
                        .then(|n, next_ctx: Context<'_, State, Recorder>| {
                            next_ctx.deps.push(format!("matched:{n}"));
                            ready(Ok(Change::Handled))
                        })
                        .on_miss(move |_miss_ctx: Context<'_, State, Recorder>| {
                            misses.fetch_add(1, Ordering::Relaxed);
                            ready(Ok(Change::Handled))
                        }),
                );
                return ready(Ok(Change::Handled));
            }
            ready(Ok(Change::Pass))
        }
    }

    let misses = Arc::new(AtomicUsize::new(0));
    let rec = Recorder::default();
    let program = Bot::new(rec.clone()).plugin(RepeatedMissPlugin {
        misses: Arc::clone(&misses),
    });
    let mut actor = ChatActor::new(State::default());
    let f = Factory::default();

    assert_eq!(
        actor.receive(&program, &f.command(1, "/ask")).await,
        Ok(Outcome::Handled)
    );
    for idx in 0_i64..2_000 {
        assert_eq!(
            actor.receive(&program, &f.text(idx + 2, "wrong")).await,
            Ok(Outcome::Handled)
        );
    }
    assert_eq!(misses.load(Ordering::Relaxed), 2_000);
    assert!(actor.has_active_wait());

    assert_eq!(
        actor.receive(&program, &f.text(3_000, "4")).await,
        Ok(Outcome::Handled)
    );
    assert!(!actor.has_active_wait());
    assert_eq!(rec.take(), vec!["matched:4"]);
}

#[tokio::test(start_paused = true)]
async fn restart_budget_with_duration_max_window_keeps_key_quarantined() {
    struct AlwaysPanicPlugin;
    impl Plugin<State, &'static str, ()> for AlwaysPanicPlugin {
        async fn handle(
            &self,
            _ctx: Context<'_, State, ()>,
        ) -> Result<Change<State>, &'static str> {
            panic!("intentional crash for quarantine overflow test");
        }
    }

    let actors = Registry::new(Bot::new(()).plugin(AlwaysPanicPlugin), State::default)
        .restart_budget(0, Duration::MAX)
        .start()
        .expect("registry");
    let f = Factory::default();

    let first = actors
        .try_dispatch(f.text(1, "boom"))
        .expect("first admitted")
        .await;
    assert!(matches!(first, Err(TurnError::ActorStopped)));

    let rejected_immediately = actors
        .try_dispatch(f.text(2, "blocked"))
        .expect_err("key must stay quarantined when window overflows Instant");
    assert_eq!(rejected_immediately.reason, RejectReason::RestartLimit);

    advance(Duration::from_secs(3_600)).await;
    let rejected_later = actors
        .try_dispatch(f.text(3, "still-blocked"))
        .expect_err("Duration::MAX quarantine must not expire");
    assert_eq!(rejected_later.reason, RejectReason::RestartLimit);

    assert!(actors.shutdown(Duration::from_secs(1)).await);
}
