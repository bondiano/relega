//! End-to-end bot parity tests covering Examples 01–03, keyboards and 5-events-per-3s rate
//! limiting from Example 04, media groups from Example 05, and streaming from Example 07.

use std::future::ready;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::vec::IntoIter;

use relega::bot::{Bot, Change, ChatActor, Outcome, Program, Provides};
use relega::metadata::{CommandSyncConfig, CommandSyncOp};
use relega::middleware::{ManualMillisClock, SharedRateLimiter, rate_limit};
use relega::rate_limit::RateLimitConfig;
use relega::scene::Transition::Go;
use relega::telegram::client::requests::{
    AnswerCallbackQuery, SendDice, SendMediaGroup, SendMessage, SendPhoto,
};
use relega::telegram::client::stream::{StreamClock, StreamConfig, TextChunkStream, stream_text};
use relega::telegram::client::{Album, AlbumError, ClientError, Execute, InputFile};
use relega::telegram::format::StyledText;
use relega::telegram::keyboard::{InlineKeyboard, ReplyKeyboard, inline_raw_callback};
use relega::telegram::model::{CallbackQuery, KeyboardButton};
use relega::telegram::router::{Command, Res, Router, State, Text, callback_prefix, command, text};
use relega::telegram::target::ChatTarget;
use relega::telegram::text_scene_with;
use relega::telegram::update::Initiator;
use relega::{Scene, impl_scene};
use relega_testing::factory::Factory;
use relega_testing::mock::{
    self, MockClient, error_response, interactive_response, stateful_client,
};
use relega_testing::{complete, conversation};

// ---------------------------------------------------------------------------
// Example 01 · Commands: /dice calls sendDice once, appears in menu, not duplicated by catch-all
// ---------------------------------------------------------------------------

#[test]
fn example_01_commands_dice_menu_and_no_catchall_duplication() {
    #[derive(Clone)]
    struct Deps {
        api: MockClient,
    }
    impl Provides<MockClient> for Deps {
        fn provide(&self) -> &MockClient {
            &self.api
        }
    }

    fn app(api: MockClient) -> impl Program<(), ClientError<serde_json::Error>, Deps> {
        let router = Router::new()
            .on(
                command("dice").description("Roll a dice"),
                |_: Command, Res(api): Res<MockClient>, target: Option<ChatTarget>| async move {
                    if let Some(chat) = target {
                        let _ = api.execute(SendDice::new(chat.chat_id)).await?;
                    }
                    Ok(Change::Handled)
                },
            )
            .on(
                command("start").description("Start the bot"),
                |_: Command, Res(api): Res<MockClient>, target: Option<ChatTarget>| async move {
                    if let Some(chat) = target {
                        let _ = api.execute(SendMessage::to_target(&chat, "Welcome")).await?;
                    }
                    Ok(Change::Handled)
                },
            )
            .on(
                text,
                |Text(body): Text, Res(api): Res<MockClient>, target: Option<ChatTarget>| async move {
                    if let Some(chat) = target {
                        let _ = api
                            .execute(SendMessage::to_target(&chat, format!("echo: {body}")))
                            .await?;
                    }
                    Ok(Change::Handled)
                },
            );
        Bot::new(Deps { api }).plugin(router)
    }

    let (client, calls) = mock::interactive_client();
    let bot = app(client);
    // Commands appear in the derived menu plan.
    let ops = CommandSyncConfig::new()
        .try_plan(&bot.metadata().command_catalog(), None)
        .expect("valid plan");
    assert_eq!(ops.len(), 1);
    let CommandSyncOp::Set { commands, .. } = &ops[0] else {
        panic!("expected Set op");
    };
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[0].command, "dice");
    assert_eq!(commands[1].command, "start");

    // `/dice` calls `sendDice` once and is NOT duplicated by the catch-all `text` handler.
    conversation()
        .as_user(7)
        .in_chat(70, "private")
        .send("/dice")
        .expect_request(SendDice::new(70))
        .expect_call_count(1)
        .send("hello")
        .expect_reply("echo: hello")
        .expect_call_count(1)
        .run_with(&bot, || (), &calls);
}

// ---------------------------------------------------------------------------
// Example 02 · Session: before /set_name text does not mutate; /get_name isolated per user
// ---------------------------------------------------------------------------

#[test]
fn example_02_session_isolated_per_user() {
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    struct NameSession {
        waiting_name: bool,
        name: Option<String>,
    }

    #[derive(Clone)]
    struct Deps {
        api: MockClient,
    }
    impl Provides<MockClient> for Deps {
        fn provide(&self) -> &MockClient {
            &self.api
        }
    }

    fn app(api: MockClient) -> impl Program<NameSession, ClientError<serde_json::Error>, Deps> {
        let router = Router::new()
            .on(
                command("set_name"),
                |_: Command,
                 State(mut s): State<NameSession>,
                 Res(api): Res<MockClient>,
                 target: Option<ChatTarget>| async move {
                    s.waiting_name = true;
                    if let Some(chat) = target {
                        let _ = api
                            .execute(SendMessage::to_target(&chat, "Enter name:"))
                            .await?;
                    }
                    Ok(Change::Set(s))
                },
            )
            .on(
                command("get_name"),
                |_: Command,
                 State(s): State<NameSession>,
                 Res(api): Res<MockClient>,
                 target: Option<ChatTarget>| async move {
                    let reply = s.name.unwrap_or_else(|| String::from("Unset"));
                    if let Some(chat) = target {
                        let _ = api.execute(SendMessage::to_target(&chat, reply)).await?;
                    }
                    Ok(Change::Handled)
                },
            )
            .on(
                text,
                |Text(body): Text,
                 State(mut s): State<NameSession>,
                 Res(api): Res<MockClient>,
                 target: Option<ChatTarget>| async move {
                    if !s.waiting_name {
                        return Ok(Change::Pass);
                    }
                    s.waiting_name = false;
                    s.name = Some(body.clone());
                    if let Some(chat) = target {
                        let _ = api
                            .execute(SendMessage::to_target(&chat, format!("Saved: {body}")))
                            .await?;
                    }
                    Ok(Change::Set(s))
                },
            );
        Bot::new(Deps { api }).plugin(router)
    }

    conversation()
        .in_chat(-50, "supergroup")
        .as_user(1)
        .send("random text before /set_name")
        .expect_no_calls()
        .send("/get_name")
        .expect_reply("Unset")
        .send("/set_name")
        .expect_reply("Enter name:")
        .send("Alice")
        .expect_reply("Saved: Alice")
        .send("/get_name")
        .expect_reply("Alice")
        .as_user(2)
        .send("/get_name")
        .expect_reply("Unset")
        .run(app, NameSession::default);
}

// ---------------------------------------------------------------------------
// Example 03 · Conversation: isolated pure transition, command chain, and full bot with /help & /cancel
// ---------------------------------------------------------------------------

#[derive(Scene, Clone, Debug, Default, PartialEq, Eq)]
enum NameFlow {
    #[default]
    Idle,
    AskingName,
    Done {
        name: String,
    },
}

impl_scene! {
    NameFlow on &str => &'static str {
        Idle => {
            "/start" => Go(NameFlow::AskingName, "What is your name?"),
        },
        AskingName => {
            "/cancel" => Go(NameFlow::Idle, "Cancelled"),
            s if !s.starts_with('/') && !s.is_empty() => Go(NameFlow::Done { name: s.into() }, "Nice to meet you!"),
        },
    }
}

#[test]
fn example_03_conversation_isolated_chain_and_full_bot_with_help_and_cancel() {
    #[derive(Clone)]
    struct Deps {
        api: MockClient,
    }
    impl Provides<MockClient> for Deps {
        fn provide(&self) -> &MockClient {
            &self.api
        }
    }

    fn app(api: MockClient) -> impl Program<NameFlow, ClientError<serde_json::Error>, Deps> {
        let help = Router::new().on(
            command("help"),
            |_: Command, Res(api): Res<MockClient>, target: Option<ChatTarget>| async move {
                if let Some(chat) = target {
                    let _ = api
                        .execute(SendMessage::to_target(&chat, "Use /start or /cancel"))
                        .await?;
                }
                Ok(Change::Handled)
            },
        );
        Bot::new(Deps { api }).plugin((text_scene_with(|d: &Deps| &d.api, NameFlow::step), help))
    }

    // 1. Isolated pure scene transition.
    assert!(matches!(
        NameFlow::Idle.step("/start"),
        Go(NameFlow::AskingName, "What is your name?")
    ));
    assert!(matches!(
        NameFlow::AskingName.step("/cancel"),
        Go(NameFlow::Idle, "Cancelled")
    ));

    // 2. Full bot combining scene + /help plugin mid-flow.

    conversation()
        .as_user(10)
        .in_chat(10, "private")
        .send("/start")
        .expect_reply("What is your name?")
        .send("/help")
        .expect_reply("Use /start or /cancel")
        .expect_state(|s| matches!(s, NameFlow::AskingName))
        .send("/cancel")
        .expect_reply("Cancelled")
        .expect_state(|s| matches!(s, NameFlow::Idle))
        .send("/start")
        .expect_reply("What is your name?")
        .send("Ada")
        .expect_reply("Nice to meet you!")
        .expect_state(|s| matches!(s, NameFlow::Done { name } if name == "Ada"))
        .run(app, NameFlow::default);
}

// ---------------------------------------------------------------------------
// Example 04 · Keyboard: reply & inline keyboards, StyledText formatting, 5-per-3s rate limit
// ---------------------------------------------------------------------------

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end Example 04 keyboards, formatting, and 5-events-per-3s rate limit"
)]
fn example_04_keyboards_formatting_and_five_per_three_seconds_rate_limit() {
    #[derive(Clone)]
    struct Deps {
        api: MockClient,
    }
    impl Provides<MockClient> for Deps {
        fn provide(&self) -> &MockClient {
            &self.api
        }
    }

    let clock = ManualMillisClock::new(10_000);
    let limiter = SharedRateLimiter::new(RateLimitConfig::new(5, Duration::from_secs(3)));

    let (client, calls) = mock::interactive_client();
    let limited_count = Arc::new(Mutex::new(0_usize));
    let limited_spy = Arc::clone(&limited_count);

    let router = Router::<(), ClientError<serde_json::Error>, Deps>::new()
        .on(
            command("menu"),
            |_: Command, Res(api): Res<MockClient>, target: Option<ChatTarget>| async move {
                if let Some(chat) = target {
                    let body = StyledText::new()
                        .bold("Menu")
                        .text(" · choose an option")
                        .to_rendered_entities();
                    let kb = InlineKeyboard::row([
                        inline_raw_callback("Ping", "k:ping").expect("ping button")
                    ])
                    .to_markup();
                    let _ = api
                        .execute(
                            SendMessage::to_target(&chat, body.text())
                                .entities(body.entities().unwrap_or_default().to_vec())
                                .reply_markup(kb),
                        )
                        .await?;
                }
                Ok(Change::Handled)
            },
        )
        .on(
            command("reply_kb"),
            |_: Command, Res(api): Res<MockClient>, target: Option<ChatTarget>| async move {
                if let Some(chat) = target {
                    let rkb = ReplyKeyboard::row([
                        KeyboardButton::new("Option A"),
                        KeyboardButton::new("Option B"),
                    ])
                    .resized(true)
                    .to_markup();
                    let _ = api
                        .execute(SendMessage::to_target(&chat, "Pick:").reply_markup(rkb))
                        .await?;
                }
                Ok(Change::Handled)
            },
        )
        .on(
            callback_prefix("k:"),
            |cb: CallbackQuery, Res(api): Res<MockClient>| async move {
                let _ = api
                    .execute(AnswerCallbackQuery::new(cb.id).text("Pong"))
                    .await?;
                Ok(Change::Handled)
            },
        )
        .layer(rate_limit(
            limiter,
            clock.clone(),
            |who: &Option<Initiator>| who.and_then(Initiator::user_id),
            move |_, _: Option<Initiator>| {
                let spy = Arc::clone(&limited_spy);
                async move {
                    *spy.lock().expect("limited") += 1;
                    Ok(Change::Handled)
                }
            },
        ));

    let bot = Bot::new(Deps { api: client }).plugin(router);
    let mut actor = ChatActor::new(());
    let f = Factory::default();

    // First 5 events within 3 seconds succeed (menu, reply_kb, and 3 callback clicks).
    assert_eq!(
        complete(actor.receive(&bot, &f.text(1, "/menu"))).expect("menu"),
        Outcome::Handled
    );
    assert_eq!(
        complete(actor.receive(&bot, &f.text(2, "/reply_kb"))).expect("reply_kb"),
        Outcome::Handled
    );
    for id in 3..=5 {
        assert_eq!(
            complete(actor.receive(&bot, &f.callback(id, "k:ping"))).expect("cb"),
            Outcome::Handled
        );
    }
    assert_eq!(*limited_count.lock().expect("limited"), 0);
    assert_eq!(calls.len(), 5);

    // 6th event inside 3 seconds is rate-limited (no 6th API call).
    assert_eq!(
        complete(actor.receive(&bot, &f.callback(6, "k:ping"))).expect("limited cb"),
        Outcome::Handled
    );
    assert_eq!(*limited_count.lock().expect("limited"), 1);
    assert_eq!(calls.len(), 5);

    // After 3 seconds pass, next event succeeds again.
    clock.advance(3_001);
    assert_eq!(
        complete(actor.receive(&bot, &f.callback(7, "k:ping"))).expect("post window cb"),
        Outcome::Handled
    );
    assert_eq!(calls.len(), 6);
}

// ---------------------------------------------------------------------------
// Example 05 · Media Group: 1 URL -> sendPhoto, N URLs -> album, missing/failed/unreadable outcomes
// ---------------------------------------------------------------------------

#[test]
fn example_05_media_group_single_url_album_and_error_outcomes() {
    #[derive(Debug, PartialEq, Eq)]
    enum MediaOutcome {
        SentSinglePhoto,
        SentAlbum(usize),
        MissingUrl,
        UnreadableFile,
        DeliveryFailed,
    }

    async fn send_urls<A>(api: &A, chat_id: i64, urls: &[&str]) -> MediaOutcome
    where
        A: Execute<SendPhoto> + Execute<SendMediaGroup>,
    {
        match urls {
            [] => MediaOutcome::MissingUrl,
            [single] => match api
                .execute(SendPhoto::new(chat_id, (*single).to_owned()))
                .await
            {
                Ok(_) => MediaOutcome::SentSinglePhoto,
                Err(_) => MediaOutcome::DeliveryFailed,
            },
            many => {
                let mut builder = Album::new();
                for url in many {
                    builder = builder.photo((*url).to_owned());
                }
                let Ok(built) = builder.build() else {
                    return MediaOutcome::UnreadableFile;
                };
                match api.execute(SendMediaGroup::new(chat_id, built)).await {
                    Ok(msgs) => MediaOutcome::SentAlbum(msgs.len()),
                    Err(_) => MediaOutcome::DeliveryFailed,
                }
            }
        }
    }

    let (ok_api, ok_calls) = mock::interactive_client();
    // 1. Missing URL.
    assert_eq!(
        complete(send_urls(&ok_api, 42, &[])),
        MediaOutcome::MissingUrl
    );
    assert_eq!(ok_calls.len(), 0);

    // 2. Single URL -> sendPhoto.
    assert_eq!(
        complete(send_urls(&ok_api, 42, &["https://example.com/1.jpg"])),
        MediaOutcome::SentSinglePhoto
    );
    assert_eq!(ok_calls.snapshot()[0].method, "sendPhoto");

    // 3. Multiple URLs -> sendMediaGroup.
    assert_eq!(
        complete(send_urls(
            &ok_api,
            42,
            &["https://example.com/1.jpg", "https://example.com/2.jpg"]
        )),
        MediaOutcome::SentAlbum(2)
    );
    assert_eq!(ok_calls.snapshot()[1].method, "sendMediaGroup");

    // 4. Failed remote download/delivery returns distinct failure.
    let (fail_api, _) = stateful_client(|call, index| {
        if call.method == "sendPhoto" {
            error_response(400, "wrong file identifier/HTTP URL specified")
        } else {
            interactive_response(call, index)
        }
    });
    assert_eq!(
        complete(send_urls(&fail_api, 42, &["https://bad.example/404.jpg"])),
        MediaOutcome::DeliveryFailed
    );

    // 5. Unreadable local file in album fails cleanly during file reading (after validation).
    let missing = InputFile::path(PathBuf::from("/nonexistent/media_group_example_05.jpg"));
    let built_with_missing = Album::new()
        .photo(missing)
        .photo("https://example.com/2.jpg")
        .build()
        .expect("2 photos pass structural validation");
    let err = complete(ok_api.execute(SendMediaGroup::new(42, built_with_missing)));
    assert!(err.is_err(), "unreadable file must return error");

    // Invalid album (1 item) fails before any file read.
    let single_err = Album::new()
        .photo(InputFile::path(PathBuf::from(
            "/nonexistent/never_read.jpg",
        )))
        .build()
        .expect_err("1-item album rejected before reading file");
    assert_eq!(single_err, AlbumError::InvalidCount(1));
}

// ---------------------------------------------------------------------------
// Example 07 · Streaming: reproducible chunks, edits, overflow rollover, no trailing cursor
// ---------------------------------------------------------------------------

#[test]
fn example_07_streaming_edits_overflow_and_clean_final_reply() {
    struct VecStream(IntoIter<String>);
    impl TextChunkStream for VecStream {
        fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>> {
            Box::pin(ready(self.0.next()))
        }
    }

    struct StepClock(Mutex<u64>);
    impl StreamClock for StepClock {
        fn now_ms(&self) -> u64 {
            let mut g = self.0.lock().expect("clock");
            let current = *g;
            *g += 1_000;
            current
        }
        fn sleep_ms(&self, _ms: u64) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            Box::pin(ready(()))
        }
    }

    let (api, calls) = mock::interactive_client();
    let chunks = vec![
        String::from("Hello "),
        String::from("streaming "),
        "X".repeat(4_090), // triggers rollover past 4096 UTF-16 code units!
        String::from(" tail"),
    ];
    let cfg = StreamConfig::with_throttle_ms(500);
    let clock = StepClock(Mutex::new(0));
    let final_msg = complete(stream_text(
        &api,
        &ChatTarget::new(77),
        VecStream(chunks.into_iter()),
        &clock,
        &cfg,
    ))
    .expect("stream succeeded")
    .expect("non-empty stream returns final message");

    let snap = calls.snapshot();
    // Must contain initial sendMessage, intermediate editMessageText, and rollover sendMessage.
    assert!(snap.iter().any(|c| c.method == "sendMessage"));
    assert!(snap.iter().any(|c| c.method == "editMessageText"));
    let send_count = snap.iter().filter(|c| c.method == "sendMessage").count();
    assert!(
        send_count >= 2,
        "overflow past 4096 UTF-16 units must roll over to a second message"
    );
    // Final text has NO leftover streaming cursor (`▌`).
    assert!(!final_msg.text.as_deref().unwrap_or("").ends_with('▌'));
    assert!(final_msg.text.as_deref().unwrap_or("").ends_with("tail"));
}
