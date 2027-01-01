---
title: "Replies, Formatting & Streaming"
description: "Relega provides an ergonomic per-turn Ctx extractor for everyday replies, nested escape-free formatting with text![] / StyledText, Bot API 10.x RichMessage documents, native…"
---

Relega provides an ergonomic per-turn [`Ctx`](https://github.com/bondiano/relega/blob/main/src/telegram/ctx.rs) extractor for everyday replies, nested escape-free formatting with `text![]` / `StyledText`, Bot API 10.x `RichMessage` documents, native LLM draft streaming, typed inline keyboards, and automatic callback answering.

## Ergonomic replies with `Ctx`

Extract `ctx: Ctx` (`Ctx<A = Telegram>`) in any handler to get lazy `IntoFuture` request builders already addressed to the current chat, forum topic thread (`message_thread_id`), or business connection:

```rust
use relega::telegram::prelude::*;

async fn on_start(_: Command, ctx: Ctx) -> BotResult {
    ctx.answer(text!["Welcome to ", bold("Relega"), "!"])
        .disable_notification(true)
        .await?;
    Ok(Change::Handled)
}
```

### `Ctx` shortcut reference

| Method | Action |
| --- | --- |
| `ctx.answer(body)` | Send a message to the current chat / forum topic / business connection |
| `ctx.reply(body)` | Send a message quoting the incoming message |
| `ctx.edit_text(body)` | Edit the originating callback or inline message in place |
| `ctx.edit_markup(markup)` | Replace or remove (`None`) the inline keyboard |
| `ctx.answer_toast(text)` | Answer the callback query with a toast notification |
| `ctx.answer_alert(text)` | Answer the callback query with a modal alert |
| `ctx.answer_callback()` | Dismiss the button spinner silently |
| `ctx.answer_photo(file)` / `ctx.answer_document(file)` | Send media with optional `.caption(body)` and `.keyboard(...)` |
| `ctx.delete()` / `ctx.copy_here()` / `ctx.copy_to(chat)` | Delete or copy the incoming message |
| `ctx.send_chat_action(action)` | Send a single chat action (`Typing`, `UploadPhoto`, etc.) |
| `ctx.execute(req)` | Run any raw Bot API `Request` through the turn's client |

All text methods accept `OutgoingText`: plain `&str` / `String`, [`StyledText`](https://github.com/bondiano/relega/blob/main/crates/core/src/format.rs) (`text![]`), or `RenderedText`. Chain `.keyboard(...)`, `.parse_mode(...)`, `.disable_notification(true)`, `.protect_content(true)`, or `.with_request(|req| ...)` before `.await?`.

## Escape-free formatting (`StyledText` & `text![]`)

Raw HTML or MarkdownV2 strings break the moment user input contains an unescaped `_`, `*`, or `<`. [`relega::telegram::format::StyledText`](https://github.com/bondiano/relega/blob/main/crates/core/src/format.rs) models formatting as a nested tree and renders cleanly to Telegram HTML, `MarkdownV2`, or positional UTF-16 `MessageEntity` arrays:

```rust
use relega::telegram::prelude::*;

async fn order(_: Command, ctx: Ctx) -> BotResult {
    let body = text![
        "Order ",
        code("#42"),
        " for ",
        bold(text!["Anya ", italic("(VIP)")]),
        "\n",
        blockquote("Deliver to the terrace table"),
    ];

    ctx.answer(body).await?;
    Ok(Change::Handled)
}
```

Available primitives: `bold`, `italic`, `underline`, `strikethrough`, `spoiler`, `code`, `pre`, `link`, `blockquote`, `expandable_blockquote`, plus `date_time` (`<tg-time>`), `mention_user` (`text_mention`), and `custom_emoji`.

- **Parsing external markup:** convert existing HTML or MarkdownV2 strings into `StyledText` with `relega::telegram::format::html::parse` and `relega::telegram::format::markdown_v2::parse`.
- **Reverse-exporting incoming messages:** `MessageTextExt` turns any incoming Telegram `Message` (text + `entities`) back into `msg.to_styled_text()`, `msg.to_html()`, or `msg.to_markdown_v2()`.
- **Lossless message splitting:** `StyledText::split_utf16(4096)` splits long answers on Telegram's UTF-16 code-unit limit while reopening active formatting spans cleanly across chunks.

## Structured rich messages

For Bot API 10.x rich cards (`sendRichMessage` / `sendRichMessageDraft`), use [`relega::telegram::rich::RichMessage`](https://github.com/bondiano/relega/blob/main/crates/core/src/rich.rs):

```rust
use relega::telegram::prelude::*;

async fn send_card(ctx: Ctx) -> BotResult {
    let Some(chat_id) = ctx.chat_id().cloned() else {
        return Ok(Change::Pass);
    };
    let card = RichMessage::new()
        .heading("Release Checklist")
        .subheading("Bot API 10.5")
        .checklist([(true, "Typed models"), (true, "Draft streaming")])
        .quote_by("One actor owns each active key.", "Relega Architecture")
        .divider()
        .footer("Generated offline")
        .build();

    ctx.execute(SendRichMessage::new(chat_id, card)).await?;
    Ok(Change::Handled)
}
```

Attach binary files inside rich photo/document blocks using [`relega::telegram::client::rich::RichMessageUploads`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/rich.rs).

## Streaming and native drafts

![Bot API 10.5 native draft streaming and pre-mailbox cancellation](/relega/diagrams/d2/10-draft-streaming.svg)

Relega supports two streaming strategies in [`relega::telegram::client::stream`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/stream.rs):

1. **Native Bot API 10.5 draft streaming (`stream_draft` / `stream_rich_draft`):**
   - Throttles intermediate updates (default `250 ms`) and streams directly via `sendMessageDraft` / `sendRichMessageDraft`.
   - Attach [`DraftRegistry`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/draft.rs) via `Registry::with_draft_registry(drafts.clone())` so clicking Telegram's Stop button (`stopped_message_generation`) cancels the stream immediately before the actor mailbox.
   - For chats or servers without draft support, opt into `stream_draft_with_edit_fallback(...)`.
2. **Edit-based streaming (`stream_text` / `stream_into`):**
   - Sends an initial message, throttles intermediate `editMessageText` calls (default `700 ms`), appends a live cursor (`▌`) only during streaming, swallows transient 429/5xx mid-stream errors, and rolls over cleanly into a new message at the 4096 UTF-16 boundary.

## Inline keyboards, `#[derive(CallbackData)]`, and auto-answer

Build validated inline keyboards with `InlineKeyboard::builder()` and typed `#[derive(CallbackData)]` payloads:

```rust
use relega::telegram::prelude::*;

#[derive(CallbackData, Debug, Clone, PartialEq, Eq)]
#[callback(prefix = "page")]
struct PageCb {
    page: usize,
}

async fn page(_: Command, ctx: Ctx) -> BotResult {
    let kb = InlineKeyboard::builder()
        .callback_data("Prev", &PageCb { page: 1 })
        .callback_data("Next", &PageCb { page: 3 })
        .url("Docs", "https://github.com/bondiano/relega")
        .adjust([2, 1])
        .build()?;

    ctx.answer("Page 2").keyboard(kb).await?;
    Ok(Change::Handled)
}
```

- **Pagination.** `.pagination(Pagination::new(items, per_page).page(current), |p| PageCb { page: p })` adds previous and next buttons where available. Pages start at 1.
- **Never hang button spinners:** attach `.layer(auto_callback_answer())` on your router (or `.auto_answer_callbacks()` on `PollingApp`). Any handled callback query that did not explicitly call `answer_toast`, `answer_alert`, or `AnswerCallbackQuery` is answered silently once at turn end — never twice.

## Typing indicators and inbound albums

- **Repeating chat actions:** wrap slow handlers with `handler.with_typing()` or `handler.with_chat_action(ChatAction::UploadPhoto)` (re-exported from `relega::telegram::prelude::*`). Internally, [`ChatActionGuard`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/chat_action.rs) fires immediately and repeats every 4 seconds (preserving forum topics) until the handler returns or is dropped.
- **Inbound media groups (albums):** [`relega::telegram::album`](https://github.com/bondiano/relega/blob/main/crates/core/src/album.rs) assembles multi-photo/video `media_group_id` bursts per chat using sliding-window debouncing with cross-chat isolation, graceful shutdown flush, and active-wait bypass. Match assembled albums directly with `.on(album, handle_album)` and extract `incoming: IncomingAlbum`.
