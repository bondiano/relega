---
title: "Bot API 10.5"
slug: docs/bot-api-10.5
description: "Relega targets Telegram Bot API 10.5. All 426 data models, 194 typed requests, 997 parameters, the fail-closed method idempotency table, and parsing for all 29 Update variants…"
---

Relega targets **Telegram Bot API 10.5**. All 426 data models, 194 typed requests, 997 parameters, the fail-closed method idempotency table, and parsing for all 29 `Update` variants are generated directly from the vendored contract [`codegen/telegram/api.json`](https://github.com/bondiano/relega/blob/main/codegen/telegram/api.json) and verified in CI (`cargo relega api-check` and `cargo relega codegen --check`).

## Native draft streaming (`sendMessageDraft` & `sendRichMessageDraft`)

Bot API 10.5 enables native streaming drafts that update smoothly on the client without hitting `editMessageText` rate limits and let users cancel generation mid-stream via `stopped_message_generation`.

Wire [`DraftRegistry`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/draft.rs) into `Registry::with_draft_registry(...)` so incoming `StoppedMessageGeneration` updates cancel active streams **before** entering the per-chat actor mailbox — avoiding deadlock while a handler is still streaming:

![Bot API 10.5 native draft streaming and pre-mailbox cancellation sequence](/relega/diagrams/d2/10-draft-streaming.svg)

How the sequence avoids deadlock: while the chat actor holds its own mailbox turn streaming `sendMessageDraft` deltas every 250 ms, `Registry` inspects `stopped_message_generation` at ingress and signals `DraftRegistry` directly without waiting in the mailbox queue.

Enable the `tokio` feature on `relega` and start the registry inside a Tokio runtime. Pass the resulting `actors` handle to polling or webhook intake.

Set `BOT_TOKEN`. Run each setup snippet inside a function returning `Result<(), Box<dyn std::error::Error + Send + Sync>>` and finish with `Ok(())`.

```rust
use relega::telegram::prelude::*;
use relega::telegram::client::stream::{DraftTarget, chunks_from_vec, stream_draft};
use relega::runtime::{DraftRegistry, Registry, TokioStreamClock};

async fn draft(_: Command, Res(drafts): Res<DraftRegistry>, ctx: Ctx) -> BotResult {
    let Some(ChatId::Id(chat_id)) = ctx.chat_id() else {
        return Ok(Change::Pass);
    };
    let active = drafts.start(DraftTarget::new(*chat_id));
    let chunks = chunks_from_vec(vec!["Hello".into(), " world!".into()]);
    stream_draft(
        ctx.api(),
        active.target(),
        chunks,
        &TokioStreamClock::new(),
        &active.signal(),
        &active.config(),
    )
    .await?;
    Ok(Change::Handled)
}

struct Deps(Telegram, DraftRegistry);
impl Provides<Telegram> for Deps {
    fn provide(&self) -> &Telegram { &self.0 }
}
impl Provides<DraftRegistry> for Deps {
    fn provide(&self) -> &DraftRegistry { &self.1 }
}

let drafts = DraftRegistry::new();
let api = telegram(std::env::var("BOT_TOKEN")?)?;
let program = Bot::new(Deps(api, drafts.clone()))
    .plugin(Router::new().on(command("draft"), draft));
let actors = Registry::new(program, || ())
    .with_draft_registry(drafts)
    .start()?;
```

- Use `stream_rich_draft` to stream structured [`RichMessage`](/relega/docs/replies/#structured-rich-messages) blocks.
- For group chats or servers that do not support draft endpoints, opt into `stream_draft_with_edit_fallback(...)`.
- See [Replies, Formatting & Streaming](/relega/docs/replies/#streaming-and-native-drafts) for throttling, cursor options, and overflow rollover.

## Structured rich messages (`sendRichMessage`)

[`relega::telegram::rich::RichMessage`](https://github.com/bondiano/relega/blob/main/crates/core/src/rich.rs) builds Bot API 10.x `InputRichMessage` documents from typed blocks without hand-constructing nested JSON trees:

```rust
use relega::telegram::prelude::*;

async fn order(api: &Telegram, chat_id: i64) -> Result<(), BotError> {
    let doc = RichMessage::new()
        .heading("Order #42")
        .paragraph(text!["Status: ", bold("Confirmed")])
        .table(["Item", "Qty"], [["Espresso", "2"], ["Croissant", "1"]])
        .checklist([(true, "Paid"), (false, "Delivered")])
        .buttons([callback_button("Track", "order:track:42")?])
        .build();

    api.execute(SendRichMessage::new(chat_id, doc)).await?;
    Ok(())
}
```

Pair with [`relega::telegram::client::rich::RichMessageUploads`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/rich.rs) when attaching local files or byte buffers via `attach://` inside rich photo or document blocks.

:::note
In Bot API 10.5, expandable block quotations (`RichBlockExpandableBlockQuotation` and `InputRichBlockExpandableBlockQuotation`) replace the 10.4 `text` field with `blocks: Vec<RichBlock>` / `Vec<InputRichBlock>`. `RichMessage::expandable_quote(body)` constructs the 10.5 structure automatically.
:::

## HTML widgets

Bot API 10.4+ HTML widgets are available as typed requests and router matchers:

- Send widgets with `SendWidget::new(chat_id, html)` (with `.allow_queries(true)` and `.is_shared(true)`) and `SendSharedWidget::new(...)`.
- Update widget payloads with `EditMessageWidgetData` and `EditSharedWidgetData`.
- Route widget callbacks using `widget_query` and `shared_widget_query`, and answer with `AnswerWidgetQuery::new(query.id)`.
- Widget matchers automatically contribute their update kinds to static `allowed_updates` inference.

## `getMe` returns `BotFullInfo` & `setMySettings`

Two Bot API 10.5 protocol additions affect bot startup and configuration:

1. **`GetMe` returns `BotFullInfo` instead of `User`.**
   - Bot-only flags (`can_join_groups`, `can_read_all_group_messages`, `supports_inline_queries`, `can_connect_to_business`, `has_main_web_app`, `has_topics_enabled`, `can_manage_bots`, etc.) live on `BotFullInfo`, alongside `has_topic_sidebar`, `active_usernames`, `inline_query_placeholder`, and `needs_inline_query_location`.
   - `Polling` and `WebhookHandle::setup` automatically seed `BotFullInfo` into `TurnScope` so `/cmd@other_bot` filtering matches both `username` and `active_usernames`.
2. **`SetMySettings`** configures bot-level settings (for example `SetMySettings::new().has_topic_sidebar(true)`) and is classified as idempotent in `method_info`.

## Callback-only ephemeral replies & other 10.5 fields

- Send methods supporting ephemeral callback responses accept `Option<ChatId>`, allowing `SendMessage::for_callback(callback_query_id, text)` without supplying a separate `chat_id`.
- `WriteAccessAllowed` exposes `inviter: Option<User>`.
- TON wallet/NFT models, gift endpoints (`GetUniqueGift`, `DeleteBusinessAccountGift`), chat share themes (`GetChatShareThemeBackdrops`), and Bot API 10.5 reactions are all generated in [`relega-telegram-types`](https://github.com/bondiano/relega/blob/main/crates/telegram-types/README.md).

## Schema updates & verification

Run `cargo relega api-diff` to inspect the structural diff between the archived 10.4 baseline (`codegen/telegram/snapshots/10.4.json`) and the current `codegen/telegram/api.json`. See [`codegen/README.md`](https://github.com/bondiano/relega/blob/main/codegen/README.md) and [`crates/telegram-client/PORTING.md`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/PORTING.md) for the full codegen workflow and compatibility notes.
