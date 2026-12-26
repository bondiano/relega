//! Comprehensive acceptance tests for `P5` (replies, formatting, UTF-16 split, streaming,
//! logged effects `Unknown`) and `P6` (reply/inline keyboards, typed 64-byte callbacks,
//! single-flag callback answering, ephemeral replies, and `T1` label-based `click`).

#![cfg(feature = "std")]

use std::collections::VecDeque;
use std::future::{poll_fn, ready};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll, Waker};
use std::vec::IntoIter;

use pretty_assertions::assert_eq;
use relega::bot::{Bot, Change, Context, Outcome, Plugin, Program};
use relega::client::reply::{Reply, ephemeral_photo_for_callback, ephemeral_text_for_callback};
use relega::client::requests::{AnswerCallbackQuery, EditMessageReplyMarkup, SendMessage};
use relega::client::stream::{
    IterChunkStream, ManualStreamClock, StreamConfig, TextChunkStream, stream_into, stream_text,
};
use relega::client::{Album, Execute, Outcome as ClientOutcome};
use relega::format::{
    RichText, TELEGRAM_MAX_TEXT_UTF16, escape_html, escape_markdown, escape_markdown_code,
    escape_markdown_url, escape_markdown_v2, split_text_utf16, utf16_len,
};
use relega::keyboard::{
    CallbackCodec, InlineKeyboard, KeyboardError, ReplyKeyboard, force_reply, hide_keyboard,
    inline_callback, inline_raw_callback, inline_url, text_button,
};
use relega::model::{
    CallbackQuery, KeyboardButtonRequestChat, KeyboardButtonRequestUsers, Message,
};
use relega::reply::{
    answer_alert_scoped, answer_callback_once, answer_quietly_scoped, answer_toast_scoped,
};
use relega::scope::TurnScope;
use relega::target::{ChatTarget, MissingChatTarget, ReplyTarget};
use relega::update::UpdateView;
use relega::{ParseMode, RenderedText};
use relega_testing::mock::{self, Calls, MockClient, StubAction, error_response};
use relega_testing::{ButtonSlot, complete, conversation};
use serde_json::{from_str, json, to_string};

struct ClockAdvancingChunks {
    items: IntoIter<(u64, String)>,
    clock: ManualStreamClock,
}

impl TextChunkStream for ClockAdvancingChunks {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>> {
        let next = self.items.next().map(|(advance_ms, chunk)| {
            self.clock.advance(advance_ms);
            chunk
        });
        Box::pin(async move { next })
    }
}

struct ManualQueueStream(Arc<Mutex<VecDeque<Option<String>>>>);

impl TextChunkStream for ManualQueueStream {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>> {
        let queue = Arc::clone(&self.0);
        Box::pin(poll_fn(move |_| {
            queue
                .lock()
                .expect("queue")
                .pop_front()
                .map_or(Poll::Pending, Poll::Ready)
        }))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum AdminMedia {
    #[default]
    Idle,
    Upload {
        album: String,
        owner: i64,
    },
    ConfirmClear {
        owner: i64,
        message_id: i64,
        revision: i64,
    },
}

#[derive(Clone)]
struct AdminDeps {
    api: MockClient,
    can_clear: Arc<AtomicBool>,
    clear_count: Arc<AtomicUsize>,
    clear_codec: CallbackCodec<i64>,
}

struct AdminButtonPlugin;

async fn handle_admin_callback(
    ctx: &Context<'_, AdminMedia, AdminDeps>,
    view: &UpdateView<'_>,
    query: &CallbackQuery,
) -> Result<Change<AdminMedia>, String> {
    let Some(data) = query.data.as_deref() else {
        return Ok(Change::Pass);
    };
    if !ctx.deps.clear_codec.matches_prefix(data) {
        return Ok(Change::Pass);
    }
    let scope = ctx.scope();
    let Ok(rev) = ctx.deps.clear_codec.unpack(data) else {
        let _ = answer_toast_scoped(&ctx.deps.api, &scope, &query.id, "Invalid button").await;
        let _ = answer_callback_once(&ctx.deps.api, &scope, &query.id).await;
        return Ok(Change::Handled);
    };
    let clicked_mid = view.message_binding().map(|b| b.message_id);
    let AdminMedia::ConfirmClear {
        owner,
        message_id,
        revision,
    } = ctx.session
    else {
        let _ = answer_toast_scoped(&ctx.deps.api, &scope, &query.id, "Stale button").await;
        let _ = answer_callback_once(&ctx.deps.api, &scope, &query.id).await;
        return Ok(Change::Handled);
    };
    if query.from.id != *owner || clicked_mid != Some(*message_id) || rev != *revision {
        let _ = answer_toast_scoped(&ctx.deps.api, &scope, &query.id, "Stale button").await;
        let _ = answer_callback_once(&ctx.deps.api, &scope, &query.id).await;
        return Ok(Change::Handled);
    }
    if !ctx.deps.can_clear.load(Ordering::SeqCst) {
        let _ = answer_alert_scoped(&ctx.deps.api, &scope, &query.id, "No media permission").await;
        let _ = answer_callback_once(&ctx.deps.api, &scope, &query.id).await;
        return Ok(Change::Set(AdminMedia::Idle));
    }
    ctx.deps.clear_count.fetch_add(1, Ordering::SeqCst);
    let _ = answer_toast_scoped(&ctx.deps.api, &scope, &query.id, "Cleared").await;
    let _ = answer_callback_once(&ctx.deps.api, &scope, &query.id).await;
    if let Some(chat) = view.chat_target() {
        let _ = ctx
            .deps
            .api
            .execute(
                EditMessageReplyMarkup::new()
                    .chat_id(chat.chat_id)
                    .message_id(*message_id),
            )
            .await;
    }
    Ok(Change::Set(AdminMedia::Idle))
}

impl Plugin<AdminMedia, String, AdminDeps> for AdminButtonPlugin {
    async fn handle(
        &self,
        ctx: Context<'_, AdminMedia, AdminDeps>,
    ) -> Result<Change<AdminMedia>, String> {
        let Ok(view) = UpdateView::parse(ctx.update) else {
            return Ok(Change::Pass);
        };
        if let Some(query) = view.callback_query() {
            return handle_admin_callback(&ctx, &view, query).await;
        }
        let Some(msg) = ctx.update.message.as_deref() else {
            return Ok(Change::Pass);
        };
        match msg.text.as_deref() {
            Some("Remove all") => {
                let rev = view.update_id();
                let kb = InlineKeyboard::row([
                    inline_callback("Yes", &ctx.deps.clear_codec, &rev).expect("yes"),
                    inline_raw_callback("No", "clear:no").expect("no"),
                ])
                .to_markup();
                let sent: Message = ctx
                    .deps
                    .api
                    .execute(SendMessage::in_context(msg, "Clear all media?").keyboard(kb))
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(Change::Set(AdminMedia::ConfirmClear {
                    owner: msg.from.as_deref().map_or(0, |u| u.id),
                    message_id: sent.message_id,
                    revision: rev,
                }))
            }
            Some("/media Summer") => {
                let _ = ctx
                    .deps
                    .api
                    .execute(SendMessage::in_context(msg, "Send photo for Summer"))
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(Change::Set(AdminMedia::Upload {
                    album: "Summer".into(),
                    owner: msg.from.as_deref().map_or(0, |u| u.id),
                }))
            }
            _ => Ok(Change::Pass),
        }
    }
}

struct DupKb;

impl Plugin<(), String, MockClient> for DupKb {
    async fn handle(&self, ctx: Context<'_, (), MockClient>) -> Result<Change<()>, String> {
        let Some(msg) = ctx.update.message.as_deref() else {
            return Ok(Change::Pass);
        };
        let kb = InlineKeyboard::row([
            inline_raw_callback("Pick", "p:1").expect("1"),
            inline_raw_callback("Pick", "p:2").expect("2"),
        ])
        .to_markup();
        let _ = ctx
            .deps
            .execute(SendMessage::in_context(msg, "Choose").keyboard(kb))
            .await
            .map_err(|e| e.to_string())?;
        Ok(Change::Handled)
    }
}

struct ForeignCatch(Arc<Mutex<Vec<String>>>);

impl Plugin<AdminMedia, String, AdminDeps> for ForeignCatch {
    fn handle(
        &self,
        ctx: Context<'_, AdminMedia, AdminDeps>,
    ) -> impl Future<Output = Result<Change<AdminMedia>, String>> {
        if let Some(q) = &ctx.update.callback_query
            && let Some(data) = &q.data
        {
            self.0.lock().expect("foreign").push(data.clone());
            return ready(Ok(Change::Handled));
        }
        ready(Ok(Change::Pass))
    }
}

#[test]
fn ac_p5_1_replies_laziness_media_markup_and_photo_bytes() {
    complete(async {
        let (client, calls) = mock::interactive_client();
        let reply = Reply::new(&client, ChatTarget::new(42));

        assert_eq!(
            Reply::try_from_reply_target(&client, &ReplyTarget::None).expect_err("chatless"),
            MissingChatTarget
        );

        // Laziness proof (`AC-P5.1`): creating a reply future without `.await` sends zero requests.
        let _unsent = reply.text("never sent");
        assert!(calls.is_empty());

        let m1 = reply.text("hello").await.expect("send");
        let kb = InlineKeyboard::single(inline_url("Docs", "https://example.com")).to_markup();
        let _ = reply
            .text_with_markup("with markup", kb.clone())
            .await
            .expect("text_with_markup");
        let _ = reply
            .quote(Some(m1.message_id), "quoted")
            .await
            .expect("quote");
        let _ = reply.quote(None, "degraded quote").await.expect("degraded");
        let _ = reply.forward(99, 7).await.expect("forward");
        let _ = reply
            .edit_text(m1.message_id, "edited", None)
            .await
            .expect("edit");
        let _ = reply
            .edit_markup(m1.message_id, Some(kb))
            .await
            .expect("markup");
        let _ = reply.dice(Some("🎲")).await.expect("dice");
        let _ = reply
            .poll("Zone?", ["Terrace", "Hall"])
            .await
            .expect("poll");
        let _ = reply.sticker("sticker_file_id").await.expect("sticker");
        let _ = reply
            .photo("https://example.com/hall.jpg", Some("Hall"))
            .await
            .expect("photo url");
        let _ = reply
            .document("https://example.com/menu.pdf", Some("Menu"))
            .await
            .expect("doc url");

        let snap = calls.snapshot();
        assert_eq!(
            snap[1].body["reply_markup"]["inline_keyboard"][0][0]["text"],
            "Docs"
        );
        assert_eq!(
            snap[2].body["reply_parameters"]["message_id"],
            m1.message_id
        );
        assert!(snap[3].body.get("reply_parameters").is_none());
        let methods: Vec<_> = snap[4..12].iter().map(|c| c.method).collect();
        assert_eq!(
            methods,
            [
                "forwardMessage",
                "editMessageText",
                "editMessageReplyMarkup",
                "sendDice",
                "sendPoll",
                "sendSticker",
                "sendPhoto",
                "sendDocument",
            ]
        );
    });
}

#[test]
fn ac_p5_1_reply_album_and_photo_bytes() {
    complete(async {
        let (client, _calls) = mock::interactive_client();
        let reply = Reply::new(&client, ChatTarget::new(42));
        let album = Album::new()
            .photo("https://example.com/1.jpg")
            .photo("https://example.com/2.jpg");
        let sent_album = reply
            .album(album)
            .await
            .expect("valid album")
            .expect("album sent");
        assert_eq!(sent_album.len(), 2);

        // `Reply::photo_bytes` multipart upload via `mock::stub()`.
        let (stub_client, stub_calls) = mock::stub()
            .fallback(|call, idx| StubAction::Respond(mock::interactive_response(call, idx)))
            .build();
        let uploaded = Reply::new(&stub_client, ChatTarget::new(42))
            .photo_bytes(
                "hall.png",
                vec![0x89, b'P', b'N', b'G'],
                Some("Bytes photo"),
            )
            .await
            .expect("photo_bytes");
        assert_eq!(uploaded.caption.as_deref(), Some("Bytes photo"));
        assert_eq!(stub_calls.snapshot()[0].method, "sendPhoto");
        assert_eq!(stub_calls.snapshot()[0].body["caption"], "Bytes photo");
    });
}

#[test]
fn ac_p5_2_formatting_and_escaping() {
    complete(async {
        let (client, calls) = mock::interactive_client();
        let reply = Reply::new(&client, ChatTarget::new(42));

        let doc = RichText::new()
            .bold("Done")
            .text(" 🌊 ")
            .italic("untrusted <a&b> *x*")
            .underline("u")
            .strikethrough("s")
            .spoiler("sp")
            .code(r"let a = `x_\y`;")
            .pre("fn f() { `k` }", Some("rust"))
            .link("Open", "https://example.com/p(1)?a=1-2")
            .mention("chef_bot")
            .custom_emoji("🔥", "5368324170671202286")
            .line_break()
            .blockquote("Quote line")
            .bold("")
            .mention("@");

        assert_eq!(escape_html("<a&b>"), "&lt;a&amp;b&gt;");
        assert_eq!(escape_markdown("_a*"), r"\_a\*");
        assert_eq!(escape_markdown_code(r"a_b`c\d"), r"a_b\`c\\d");
        assert_eq!(
            escape_markdown_url(r"https://ex.io/a-b(1)\2"),
            r"https://ex.io/a-b(1\)\\2"
        );
        assert!(escape_markdown_v2("a.b!").contains(r"\."));
        assert!(!doc.to_html().contains("<b></b>"));
        assert!(!doc.to_markdown_v2().contains("**"));

        let _ = reply
            .rendered(&doc.to_rendered_parse_mode())
            .await
            .expect("html");
        let _ = reply
            .rendered(
                &doc.clone()
                    .with_mode(ParseMode::Markdown)
                    .to_rendered_parse_mode(),
            )
            .await
            .expect("md");
        let _ = reply
            .rendered(
                &doc.clone()
                    .with_mode(ParseMode::MarkdownV2)
                    .to_rendered_parse_mode(),
            )
            .await
            .expect("md2");
        let _ = reply
            .rendered(&doc.to_rendered_entities())
            .await
            .expect("entities");

        let rich_calls = calls.snapshot();
        assert_eq!(rich_calls[0].body["parse_mode"], "HTML");
        assert!(rich_calls[0].body.get("entities").is_none());
        assert_eq!(rich_calls[1].body["parse_mode"], "Markdown");
        assert!(rich_calls[1].body.get("entities").is_none());
        assert_eq!(rich_calls[2].body["parse_mode"], "MarkdownV2");
        assert!(rich_calls[2].body.get("entities").is_none());
        assert!(rich_calls[3].body.get("parse_mode").is_none());
        let entities = rich_calls[3].body["entities"].as_array().expect("entities");
        assert!(
            entities
                .iter()
                .all(|e| e["length"].as_i64().unwrap_or(0) > 0)
        );
        assert_eq!(utf16_len("🌊"), 2);
    });
}

#[test]
fn ac_p5_2_default_parse_mode_and_rendered_text_serde() {
    complete(async {
        let rendered = RichText::new().bold("Receipt").to_rendered_entities();
        let encoded = to_string(&rendered).expect("serialize RenderedText");
        let decoded: RenderedText = from_str(&encoded).expect("deserialize RenderedText");
        assert_eq!(decoded, rendered);

        // `DefaultParseMode` MUST NOT inject `parse_mode` onto raw unescaped `RenderedText::Entities`
        // even when `entities` is empty!
        let (pm_client, pm_calls) = mock::interactive_client();
        let pm_client = pm_client.with_default_parse_mode(ParseMode::Html);
        let pm_reply = Reply::new(&pm_client, ChatTarget::new(42));
        let raw_entities = RenderedText::Entities {
            text: String::from("2 < 3 & 4 > 1"),
            entities: Vec::new(),
        };
        let sent = pm_reply
            .rendered(&raw_entities)
            .await
            .expect("send raw entities under DefaultParseMode");
        let _ = pm_reply
            .edit_rendered(sent.message_id, &raw_entities, None)
            .await
            .expect("edit raw entities under DefaultParseMode");
        let pm_snap = pm_calls.snapshot();
        assert_eq!(pm_snap[0].body["entities"], json!([]));
        assert!(pm_snap[0].body.get("parse_mode").is_none());
        assert_eq!(pm_snap[1].body["entities"], json!([]));
        assert!(pm_snap[1].body.get("parse_mode").is_none());
    });
}

#[test]
fn ac_p5_3_lossless_utf16_splitting_precedence_and_entities() {
    complete(async {
        let (client, _calls) = mock::interactive_client();
        let reply = Reply::new(&client, ChatTarget::new(42));

        for len in [4095_usize, 4096, 4097] {
            let s = "z".repeat(len);
            let chunks = split_text_utf16(&s, TELEGRAM_MAX_TEXT_UTF16).expect("split");
            assert_eq!(chunks.concat(), s);
            assert!(
                chunks
                    .iter()
                    .all(|c| utf16_len(c) <= TELEGRAM_MAX_TEXT_UTF16)
            );
        }

        let emoji_edge = format!("{}🌊end", "a".repeat(4095));
        let edge_chunks = split_text_utf16(&emoji_edge, TELEGRAM_MAX_TEXT_UTF16).expect("emoji");
        assert_eq!(edge_chunks.len(), 2);
        assert_eq!(utf16_len(&edge_chunks[0]), 4095);
        assert_eq!(edge_chunks.concat(), emoji_edge);

        // Precedence: last newline -> last whitespace -> hard UTF-16 boundary.
        let header = format!("Header\n{}", "x".repeat(4096));
        let header_chunks = split_text_utf16(&header, TELEGRAM_MAX_TEXT_UTF16).expect("header");
        assert_eq!(
            header_chunks,
            vec![String::from("Header\n"), "x".repeat(4096)]
        );

        let nl_vs_space = format!(
            "{}\n{} {}",
            "a".repeat(999),
            "b".repeat(1999),
            "c".repeat(2000)
        );
        let nl_chunks = split_text_utf16(&nl_vs_space, TELEGRAM_MAX_TEXT_UTF16).expect("nl wins");
        assert_eq!(nl_chunks.len(), 2);
        assert_eq!(utf16_len(&nl_chunks[0]), 1000);
        assert_eq!(nl_chunks.concat(), nl_vs_space);

        let space_only = format!("{} {}", "a".repeat(499), "b".repeat(4500));
        let sp_chunks = split_text_utf16(&space_only, TELEGRAM_MAX_TEXT_UTF16).expect("space");
        assert_eq!(utf16_len(&sp_chunks[0]), 500);
        assert_eq!(sp_chunks.concat(), space_only);

        let big_doc = RichText::new().bold("Header\n").italic(format!(
            "{}🌊{}",
            "x".repeat(4090),
            "y".repeat(20)
        ));
        let split = big_doc
            .split_entities(TELEGRAM_MAX_TEXT_UTF16)
            .expect("split entities");
        assert_eq!(split.len(), 3);
        assert_eq!(split[0].0, "Header\n");
        let joined: String = split.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(joined, big_doc.to_entities().0);
        let sent = reply.long_entities(split).await.expect("send split");
        assert_eq!(sent.len(), 3);
    });
}

#[test]
fn ac_p5_4_streaming_throttling_rollover_and_empty_streams() {
    complete(async {
        let target = ChatTarget::new(77);

        let (client, calls) = mock::interactive_client();
        let clock = ManualStreamClock::new(0);
        assert!(
            stream_text(
                &client,
                &target,
                IterChunkStream::new(Vec::<String>::new().into_iter()),
                &clock,
                &StreamConfig::default(),
            )
            .await
            .expect("empty stream")
            .is_none()
        );
        assert!(
            stream_text(
                &client,
                &target,
                IterChunkStream::new(["   ", "\n\t"].into_iter()),
                &clock,
                &StreamConfig::default(),
            )
            .await
            .expect("whitespace stream")
            .is_none()
        );
        assert!(calls.is_empty());

        // Throttling, transient mid-stream 429 swallowed, overflow rollover, no trailing cursor.
        let edit_attempts = Arc::new(AtomicUsize::new(0));
        let edit_attempts_hook = Arc::clone(&edit_attempts);
        let (client, calls) = mock::stateful_client(move |call, idx| {
            if call.method == "editMessageText"
                && edit_attempts_hook.fetch_add(1, Ordering::SeqCst) == 0
            {
                return error_response(429, "Too Many Requests: retry after 1");
            }
            mock::interactive_response(call, idx)
        });
        let clock = ManualStreamClock::new(1_000);
        let chunks = ClockAdvancingChunks {
            items: vec![
                (0, "Hello".into()),
                (200, " world".into()),
                (400, "!".into()),
                (600, " next_part".into()),
            ]
            .into_iter(),
            clock: clock.clone(),
        };
        let cfg = StreamConfig::with_throttle_ms(500).max_utf16_units(16);
        let finished = stream_text(&client, &target, chunks, &clock, &cfg)
            .await
            .expect("stream succeeded despite mid-stream 429")
            .expect("final message");
        assert_eq!(finished.text.as_deref(), Some("next_part"));
        assert!(
            !calls.snapshot().last().expect("last call").body["text"]
                .as_str()
                .unwrap_or("")
                .contains('▌')
        );
    });
}

#[test]
fn ac_p5_4_streaming_flush_timer_cancellation_and_no_cursor() {
    complete(async {
        let target = ChatTarget::new(77);

        // Real flush timer while producer pauses + cancellation clears timer (`pending_timers == 0`).
        let (timer_client, timer_calls) = mock::interactive_client();
        let timer_clock = ManualStreamClock::new(0);
        let queue = Arc::new(Mutex::new(VecDeque::from([
            Some(String::from("Hello")),
            Some(String::from(" world")),
        ])));
        let timer_cfg = StreamConfig::with_throttle_ms(500);
        let mut fut = Box::pin(stream_text(
            &timer_client,
            &target,
            ManualQueueStream(Arc::clone(&queue)),
            &timer_clock,
            &timer_cfg,
        ));
        let mut cx = TaskContext::from_waker(Waker::noop());
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        assert_eq!(timer_calls.len(), 1);
        assert_eq!(timer_calls.snapshot()[0].body["text"], "Hello▌");
        assert_eq!(timer_clock.pending_timers(), 1);

        timer_clock.advance_ms(500);
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        assert_eq!(timer_calls.len(), 2);
        assert_eq!(timer_calls.snapshot()[1].method, "editMessageText");
        assert_eq!(timer_calls.snapshot()[1].body["text"], "Hello world▌");
        assert_eq!(timer_clock.pending_timers(), 0);

        queue
            .lock()
            .expect("queue")
            .push_back(Some(String::from("!")));
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        assert_eq!(timer_clock.pending_timers(), 1);
        drop(fut);
        assert_eq!(timer_clock.pending_timers(), 0);

        // `cursor("")` does NOT emit a redundant final edit (`400 message is not modified`).
        let (no_cursor_client, no_cursor_calls) = mock::stateful_client(|call, idx| {
            if call.method == "editMessageText" {
                return error_response(400, "Bad Request: message is not modified");
            }
            mock::interactive_response(call, idx)
        });
        let no_cursor_msg = stream_text(
            &no_cursor_client,
            &target,
            IterChunkStream::new(["Exact"].into_iter()),
            &timer_clock,
            &StreamConfig::default().cursor(""),
        )
        .await
        .expect("cursor(\"\") skips redundant final edit")
        .expect("message");
        assert_eq!(no_cursor_msg.text.as_deref(), Some("Exact"));
        assert_eq!(no_cursor_calls.len(), 1);

        // Exact `max_utf16_units` fits in one message without premature rollover.
        let (exact_client, exact_calls) = mock::interactive_client();
        let exact_msg = stream_text(
            &exact_client,
            &target,
            IterChunkStream::new(["abcd", "efgh"].into_iter()),
            &timer_clock,
            &StreamConfig::with_throttle_ms(0).max_utf16_units(8),
        )
        .await
        .expect("exact max units")
        .expect("single message");
        assert_eq!(exact_msg.text.as_deref(), Some("abcdefgh"));
        assert_eq!(
            exact_calls
                .snapshot()
                .iter()
                .filter(|c| c.method == "sendMessage")
                .count(),
            1
        );
    });
}

#[test]
fn ac_p5_4_and_p5_5_streaming_error_surface_and_unknown_outcome() {
    complete(async {
        let target = ChatTarget::new(77);
        let clock = ManualStreamClock::new(0);

        // Initial send failure MUST surface.
        let (fail_init_client, _) =
            mock::routed_client([("sendMessage", error_response(500, "server error"))]);
        assert!(
            stream_text(
                &fail_init_client,
                &target,
                IterChunkStream::new(["hi"].into_iter()),
                &clock,
                &StreamConfig::default(),
            )
            .await
            .is_err()
        );

        // `stream_into` initial edit failure (even transient 429) MUST surface.
        let (fail_into_client, _) = mock::routed_client([(
            "editMessageText",
            error_response(429, "Too Many Requests: retry after 1"),
        )]);
        assert!(
            stream_into(
                &fail_into_client,
                &target,
                5,
                IterChunkStream::new(["first", "second"].into_iter()),
                &clock,
                &StreamConfig::with_throttle_ms(10_000),
            )
            .await
            .is_err()
        );

        // Permanent intermediate edit failure aborts immediately instead of being swallowed.
        let (perm_mid_client, perm_mid_calls) = mock::stateful_client(|call, idx| {
            if call.method == "editMessageText" {
                return error_response(400, "Bad Request: message to edit not found");
            }
            mock::interactive_response(call, idx)
        });
        let perm_clock = ManualStreamClock::new(0);
        let perm_chunks = ClockAdvancingChunks {
            items: vec![
                (0, "one".into()),
                (600, " two".into()),
                (600, " three".into()),
            ]
            .into_iter(),
            clock: perm_clock.clone(),
        };
        assert!(
            stream_text(
                &perm_mid_client,
                &target,
                perm_chunks,
                &perm_clock,
                &StreamConfig::with_throttle_ms(500),
            )
            .await
            .is_err()
        );
        assert_eq!(perm_mid_calls.len(), 2);

        // `AC-P5.5`: Lost response after send surfaces `ClientOutcome::Unknown`.
        let (drop_client, drop_calls) = mock::stub()
            .on_method("sendMessage", StubAction::DropConnection)
            .build();
        let drop_err = Reply::new(&drop_client, target)
            .rendered(&RenderedText::ParseMode {
                text: "<b>Booked</b>".into(),
                parse_mode: ParseMode::Html,
            })
            .await
            .expect_err("dropped connection must fail");
        assert_eq!(drop_err.outcome(), ClientOutcome::Unknown);
        assert_eq!(drop_calls.len(), 1);
    });
}

#[test]
fn ac_p6_1_reply_and_inline_keyboards() {
    assert_eq!(
        ReplyKeyboard::grid([text_button("A")], 0),
        Err(KeyboardError::ZeroColumns)
    );
    assert_eq!(
        InlineKeyboard::grid([inline_url("A", "https://a.test")], 0),
        Err(KeyboardError::ZeroColumns)
    );
    assert_eq!(ReplyKeyboard::single(text_button("Only")).rows().len(), 1);
    assert_eq!(
        ReplyKeyboard::row([text_button("A"), text_button("B")]).rows()[0].len(),
        2
    );
    let rk_grid = ReplyKeyboard::grid([text_button("1"), text_button("2"), text_button("3")], 2)
        .expect("reply grid");
    assert_eq!(rk_grid.rows().len(), 2);
    assert_eq!(rk_grid.rows()[0].len(), 2);
    assert_eq!(rk_grid.rows()[1].len(), 1);
    assert!(
        ReplyKeyboard::grid(Vec::new(), usize::MAX)
            .expect("large cols empty")
            .rows()
            .is_empty()
    );

    let ik_grid = InlineKeyboard::grid(
        [
            inline_url("A", "https://a.test"),
            inline_url("B", "https://b.test"),
            inline_url("C", "https://c.test"),
        ],
        2,
    )
    .expect("inline grid");
    assert_eq!(ik_grid.rows().len(), 2);
    assert_eq!(ik_grid.rows()[0].len(), 2);
    assert_eq!(ik_grid.rows()[1].len(), 1);

    let hide_sel = hide_keyboard(true);
    assert!(hide_sel.remove_keyboard);
    assert_eq!(hide_sel.selective, Some(true));
    let hide_all = hide_keyboard(false);
    assert!(hide_all.remove_keyboard);
    assert_eq!(hide_all.selective, None);

    let force = force_reply(Some("Enter code"), true);
    assert!(force.force_reply);
    assert_eq!(force.input_field_placeholder.as_deref(), Some("Enter code"));
    assert_eq!(force.selective, Some(true));

    let rk = ReplyKeyboard::builder()
        .text("Yes")
        .contact("Phone")
        .location("GPS")
        .next_row()
        .poll("Quiz", Some("quiz"))
        .users("Users", KeyboardButtonRequestUsers::new(1))
        .chat("Chat", KeyboardButtonRequestChat::new(2, false))
        .web_app("Web", "https://example.com/app")
        .build();
    assert!(rk.matches_text("Yes"));
}

#[test]
fn ac_p6_2_callback_codecs_cyrillic_and_custom_delimiter() {
    #[derive(Debug, PartialEq, Eq)]
    struct PageItem {
        page: u16,
        id: u32,
    }

    let codec = CallbackCodec::<i64>::int("clear").expect("codec");
    assert_eq!(codec.pack(&7), Ok("clear:7".into()));
    assert_eq!(codec.unpack("clear:7"), Ok(7));
    assert_eq!(
        codec.unpack("clear:bad"),
        Err(KeyboardError::InvalidPayload)
    );
    assert_eq!(codec.unpack("other:7"), Err(KeyboardError::ForeignPrefix));

    let cyr_codec = CallbackCodec::string("x").expect("str codec");
    let ok64 = "Б".repeat(31);
    assert_eq!(cyr_codec.pack(&ok64).expect("64 bytes").len(), 64);
    let err65 = format!("{ok64}a");
    assert_eq!(
        cyr_codec.pack(&err65),
        Err(KeyboardError::CallbackDataTooLong { bytes: 65, max: 64 })
    );

    let custom = CallbackCodec::<PageItem>::try_with_delimiter(
        "item",
        "|",
        |v| format!("{}/{}", v.page, v.id),
        |raw| {
            let (p, i) = raw.split_once('/')?;
            Some(PageItem {
                page: p.parse().ok()?,
                id: i.parse().ok()?,
            })
        },
    )
    .expect("custom codec");
    assert_eq!(custom.prefix(), "item|");
    let packed = custom.pack(&PageItem { page: 2, id: 99 }).expect("pack");
    assert_eq!(packed, "item|2/99");
    assert_eq!(custom.unpack(&packed), Ok(PageItem { page: 2, id: 99 }));
    assert_eq!(
        custom.unpack("item|bad"),
        Err(KeyboardError::InvalidPayload)
    );
    assert_eq!(
        custom.unpack("item:2/99"),
        Err(KeyboardError::ForeignPrefix)
    );
}

#[test]
fn ac_p6_3_single_callback_answer_and_rollback() {
    complete(async {
        let (client, calls) = mock::interactive_client();
        let scope1 = TurnScope::new();
        assert!(
            answer_toast_scoped(&client, &scope1, "cb-1", "Saved")
                .await
                .expect("toast")
        );
        assert!(
            !answer_callback_once(&client, &scope1, "cb-1")
                .await
                .expect("auto after toast suppressed")
        );

        let scope2 = TurnScope::new();
        assert!(
            answer_callback_once(&client, &scope2, "cb-2")
                .await
                .expect("auto once")
        );
        assert!(
            !answer_callback_once(&client, &scope2, "cb-2")
                .await
                .expect("auto after auto suppressed")
        );

        let scope3 = TurnScope::new();
        assert!(
            answer_alert_scoped(&client, &scope3, "cb-3", "Denied")
                .await
                .expect("alert")
        );
        assert!(
            !answer_callback_once(&client, &scope3, "cb-3")
                .await
                .expect("auto after alert suppressed")
        );

        let scope4 = TurnScope::new();
        assert!(
            answer_quietly_scoped(&client, &scope4, "cb-4")
                .await
                .expect("quiet")
        );
        assert!(
            !answer_callback_once(&client, &scope4, "cb-4")
                .await
                .expect("auto after quiet suppressed")
        );

        let cb_answers = calls.snapshot();
        assert_eq!(cb_answers.len(), 4);
        assert_eq!(cb_answers[0].body["text"], "Saved");
        assert_eq!(cb_answers[0].body["show_alert"], false);
        assert_eq!(cb_answers[2].body["show_alert"], true);

        // Failed answer rolls back the RAII claim so a fallback answer in the same turn succeeds.
        let fail_first = Arc::new(AtomicBool::new(true));
        let fail_hook = Arc::clone(&fail_first);
        let (retry_client, retry_calls) = mock::stateful_client(move |call, idx| {
            if call.method == "answerCallbackQuery" && fail_hook.swap(false, Ordering::SeqCst) {
                return error_response(500, "temporary error");
            }
            mock::interactive_response(call, idx)
        });
        let scope5 = TurnScope::new();
        assert!(
            answer_toast_scoped(&retry_client, &scope5, "cb-5", "Try")
                .await
                .is_err()
        );
        assert!(
            answer_callback_once(&retry_client, &scope5, "cb-5")
                .await
                .expect("fallback answer after failed toast")
        );
        assert_eq!(retry_calls.len(), 2);
    });
}

#[test]
fn ac_p6_4_ephemeral_replies_wire_fields() {
    complete(async {
        let (ephem_client, ephem_calls) = mock::interactive_client();
        let r = Reply::new(&ephem_client, ChatTarget::new(50));
        let _ = r
            .ephemeral_text_to_user(7, "Secret")
            .await
            .expect("ephem user");
        let _ = ephemeral_text_for_callback(&ephem_client, "cb-1", "Secret cb")
            .await
            .expect("ephem cb standalone");
        let _ = r
            .ephemeral_photo_to_user(7, "photo_id", Some("Preview"))
            .await
            .expect("ephem photo user");
        let _ = ephemeral_photo_for_callback(&ephem_client, "cb-1", "photo_id", None)
            .await
            .expect("ephem photo cb standalone");

        let ephem_sent = ephem_calls.snapshot();
        assert_eq!(ephem_sent.len(), 4);
        assert_eq!(ephem_sent[0].body["chat_id"], 50);
        assert_eq!(
            ephem_sent[0].body["ephemeral_message_parameters"]["receiver_user_id"],
            7
        );
        assert!(
            ephem_sent[0].body["ephemeral_message_parameters"]
                .get("callback_query_id")
                .is_none()
        );
        assert!(ephem_sent[1].body.get("chat_id").is_none());
        assert_eq!(
            ephem_sent[1].body["ephemeral_message_parameters"]["callback_query_id"],
            "cb-1"
        );
        assert_eq!(ephem_sent[2].body["chat_id"], 50);
        assert_eq!(
            ephem_sent[2].body["ephemeral_message_parameters"]["receiver_user_id"],
            7
        );
        assert!(ephem_sent[3].body.get("chat_id").is_none());
        assert_eq!(
            ephem_sent[3].body["ephemeral_message_parameters"]["callback_query_id"],
            "cb-1"
        );
    });
}

#[test]
fn ac_p6_5_admin_button_clicks_and_replays() {
    let (client, calls): (MockClient, Calls) = mock::interactive_client();
    let can_clear = Arc::new(AtomicBool::new(true));
    let clear_count = Arc::new(AtomicUsize::new(0));
    let bot = Bot::new(AdminDeps {
        api: client,
        can_clear: Arc::clone(&can_clear),
        clear_count: Arc::clone(&clear_count),
        clear_codec: CallbackCodec::int("clear").expect("codec"),
    })
    .plugin(AdminButtonPlugin);

    let old_yes = ButtonSlot::new();
    let report = conversation()
        .as_user(1)
        .in_chat(20, "private")
        .send("Remove all")
        .expect_reply_with_keyboard("Clear all media?", ["Yes", "No"])
        .capture_button("Yes", &old_yes)
        .as_user(2)
        .click("Yes")
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_2")
                .text("Stale button")
                .show_alert(false),
        )
        .expect_call_count(1)
        .as_user(1)
        .click("Yes")
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_3")
                .text("Cleared")
                .show_alert(false),
        )
        .expect_call_count(2)
        .click_captured(&old_yes)
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_4")
                .text("Stale button")
                .show_alert(false),
        )
        .expect_call_count(1)
        .send("/media Summer")
        .expect_reply("Send photo for Summer")
        .click_captured(&old_yes)
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_6")
                .text("Stale button")
                .show_alert(false),
        )
        .expect_call_count(1)
        .expect_state(|s| matches!(s, AdminMedia::Upload { album, .. } if album == "Summer"))
        .run_with(&bot, AdminMedia::default, &calls);

    assert_eq!(clear_count.load(Ordering::SeqCst), 1);
    assert!(matches!(
        report.session(20, 1),
        Some(AdminMedia::Upload { album, .. }) if album == "Summer"
    ));
}

#[test]
fn ac_p6_5_revocation_after_display_duplicate_labels_and_prefix_isolation() {
    complete(async {
        // 1. Revoke permission AFTER showing the button on `bot2`.
        let (client2, calls2) = mock::interactive_client();
        let can_clear2 = Arc::new(AtomicBool::new(true));
        let clear_count2 = Arc::new(AtomicUsize::new(0));
        let bot2 = Bot::new(AdminDeps {
            api: client2,
            can_clear: Arc::clone(&can_clear2),
            clear_count: Arc::clone(&clear_count2),
            clear_codec: CallbackCodec::int("clear").expect("codec"),
        })
        .plugin(AdminButtonPlugin);
        let captured2 = ButtonSlot::new();
        let setup2 = conversation()
            .as_user(1)
            .in_chat(20, "private")
            .send("Remove all")
            .expect_reply_with_keyboard("Clear all media?", ["Yes", "No"])
            .capture_button("Yes", &captured2)
            .run_with(&bot2, AdminMedia::default, &calls2);
        let pending2 = setup2
            .session(20, 1)
            .cloned()
            .expect("pending ConfirmClear on bot2");

        can_clear2.store(false, Ordering::SeqCst);
        let after_revoke = conversation()
            .as_user(1)
            .in_chat(20, "private")
            .click_captured(&captured2)
            .expect_request(
                AnswerCallbackQuery::new("test_callback_query_1")
                    .text("No media permission")
                    .show_alert(true),
            )
            .expect_call_count(1)
            .expect_state(|s| matches!(s, AdminMedia::Idle))
            .run_with(&bot2, || pending2.clone(), &calls2);
        assert_eq!(after_revoke.session(20, 1), Some(&AdminMedia::Idle));
        assert_eq!(clear_count2.load(Ordering::SeqCst), 0);

        // 2. Duplicate button labels require disambiguation via `click_nth` (`T1`).
        let (dup_client, dup_calls) = mock::interactive_client();
        let dup_bot = Bot::new(dup_client).plugin(DupKb);
        let dup_err = conversation()
            .send("/go")
            .click("Pick")
            .try_run_with(&dup_bot, || (), &dup_calls)
            .await
            .expect_err("duplicate label must fail");
        assert!(dup_err.to_string().contains("ambiguous button label"));
        assert!(dup_err.to_string().contains("Pick"));

        // 3. Invalid payload under own prefix is handled; foreign prefix passes through untouched.
        let seen_foreign = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_clone = Arc::clone(&seen_foreign);
        let (f_client, f_calls) = mock::interactive_client();
        let f_bot = Bot::new(AdminDeps {
            api: f_client,
            can_clear: Arc::new(AtomicBool::new(true)),
            clear_count: Arc::new(AtomicUsize::new(0)),
            clear_codec: CallbackCodec::int("clear").expect("codec"),
        })
        .plugin((AdminButtonPlugin, ForeignCatch(seen_clone)));
        let _ = conversation()
            .send_callback("clear:not_a_number")
            .expect_outcome(Outcome::Handled)
            .expect_request(
                AnswerCallbackQuery::new("test_callback_query_1")
                    .text("Invalid button")
                    .show_alert(false),
            )
            .expect_call_count(1)
            .send_callback("other_plugin:42")
            .expect_outcome(Outcome::Handled)
            .run_with(&f_bot, AdminMedia::default, &f_calls);
        assert_eq!(
            *seen_foreign.lock().expect("foreign"),
            vec!["other_plugin:42".to_owned()]
        );
    });
}
