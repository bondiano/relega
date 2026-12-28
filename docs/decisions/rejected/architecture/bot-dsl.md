# Writing bots with Relega

**Status — earlier proposal rejected.** The type-erased handler design was superseded by [static plugin and scene composition](../../accepted/architecture/static-bot.md). The original proposal is preserved below, including its earlier signatures. The [public router](../../../../crates/core/src/router.rs) now implements `Plugin`, and the old test interpreter has been removed.

[Feature example](#proposal) · [Routing](#routing-a-single-update) · [Dialogs](#state-across-messages) · [Client and replies](#bot-api-client-and-replies) · [Telega history](#prior-art-and-decisions-worth-keeping) · [Verification criteria](#verification-criteria)

## Problem

An admin has a `/media Summer` command and a `Remove all` button. Both operations share the same access rules. Unrelated text must fall through to the regular handler. An admin without media permissions must receive exactly one denial. If the permission store is unavailable, an error must surface. While waiting for a photo, the bot must still answer `/help`. Clicking yesterday's button must not delete today's files.

The framework should keep an echo bot brief, while letting a large application split commands across modules, type-check them, and inspect which handler received a given update. The Bot API client must be usable standalone. The application chooses its own HTTP server, database, and runtime.

## Proposal

**A feature is a plain function returning `Router`.** Two `.on` calls define alternatives for a single event. `.around` wraps the matched handler. The user's next message belongs to a separate dialog step. Those three operations need distinct contracts.

A first bot needs only one rule. The `text` extractor sets the type of `ctx.event`; only a text context exposes `ctx.text()`. The closure returns a prepared reply executed by the dispatcher.

```rust
fn app() -> Router {
    Router::new().on(text, |ctx| ctx.reply(ctx.text()))
}
```

Once permissions and multiple actions enter the picture, move the branch into its own module. The catch-all text handler stays after it.

```rust
fn app() -> Router {
    Router::new().mount(media()).on(text, echo)
}

fn media() -> Router {
    Router::new()
        .on(command("media"), start_upload)
        .on(exact("Remove all"), ask_clear)
        .around(typing)
        .authorize(media_access, no_rights)
        .filter(private_admin)
}

async fn start_upload(ctx: Ctx<Command, MediaAdmin>) -> BotResult {
    let album = &ctx.event.args;
    if album.is_empty() {
        return ctx.reply("Send a photo").await;
    }
    ctx.reply(format!("Send a photo for album \"{album}\"")).await
}

async fn ask_clear(ctx: Ctx<Text, MediaAdmin>) -> BotResult {
    let id = ctx.grant.collection_id;
    ctx.reply(format!("Delete all media from collection #{id}?")).await
}
```

In the test, `private_admin` checks the chat type and the application's local admin list. Media permission is checked separately. To illustrate a shared wrapper, both operations mark the start and end of `typing`. In a live bot, the indicator belongs around slow work such as processing an uploaded file, not while waiting on human input.

### Reading the chain

`on` and `mount` read top to bottom. Each wrapper applies to the branch assembled so far. On ingress, the last, outermost `.filter(private_admin)` runs first. After a route matches, execution runs `media_access → typing → handler → end typing`. The parent's `echo` stays outside all three wrappers. For a new route to inherit these checks, add it inside `media()` before `.around`. Moving a handler that requires `MediaAdmin` outside `.authorize` fails to type-check.

| Incoming event | What ran | What the user saw |
| --- | --- | --- |
| Authorized admin sent `/media@Demo_Bot` followed by `Summer` on the next line | Permission check once, start and end of `typing` | "Send a photo for album 'Summer'" |
| Same admin pressed `Remove all` | Second alternative, same permission check | "Delete all media from collection #42?" |
| Unauthorized admin pressed `Remove all` | Only the access check and `no_rights` | "No media permissions" |
| Same admin wrote `Hello` | Only `echo`, no permission lookup | "Hello" |
| Regular user or group member wrote `Remove all` | Branch skipped, `echo` matched | "Remove all" |
| Permission service unavailable | Error propagated to the dispatcher | Neither confirmation nor echo. The application sets the error-reply policy |

This sequence is verified by `cargo test --locked -p relega --test dsl`. The [router](../../../../crates/core/src/router.rs) receives a real `model::Message` extracted from `model::Update`, with transport replaced by a call log. The [confirmation check](../../../../tests/dsl/confirmation.rs) models transitions separately. The tests run without Telegram, timers, queues, or a database.

### What the compiler knows about permissions

The type parameter `G` in `Router<G>` encodes what handlers require. Both `start_upload` and `ask_clear` require `MediaAdmin`, so after the two `.on` calls the branch has type `Router<MediaAdmin>`. `.authorize` supplies the check that issues this grant and turns the branch into a ready `Router<()>`, the only type that exposes `dispatch`. [Axum Router](https://docs.rs/axum/latest/axum/struct.Router.html#what-s-in-router-s-means) uses a similar missing-state pattern.

```rust
async fn media_access(chat: Chat) -> BotResult<Access<MediaAdmin, MissingRight>> {
    if chat.check_rights().await? {
        Ok(Access::Allow(MediaAdmin { collection_id: 42 }))
    } else {
        Ok(Access::Deny(MissingRight))
    }
}

async fn no_rights(ctx: Ctx<MissingRight>) -> BotResult {
    ctx.reply("No media permissions").await
}
```

In an application, the authorization module keeps `MediaAdmin`'s constructor private. Here the grant applies to collection #42, whose ID comes from the access check itself so the handler never trusts a collection ID embedded in a button. Type checking enforces wiring; permission freshness and resource ownership are verified when the operation executes.

Three useful checks when modifying the prototype can be tried one at a time in a copy of the test with `cargo check -p relega --test dsl --locked`.

| Change | Expected Rust diagnostic |
| --- | --- |
| Remove `.authorize(media_access, no_rights)` from `media()` | E0308. Function promises `Router<()>`, found `Router<MediaAdmin>` |
| Pass `start_upload` to `.on(text, …)` | E0631. Handler expects a command, extractor yields text |
| Call `next.await` twice in `typing` | E0382. First await moved `next` |

## Routing a single update

### Matching and execution

1. **Parse once.** Preserve the raw JSON on ingress before selecting a variant. The generated `model::Update` holds a set of `Option` fields. Under [Telegram's contract](https://core.telegram.org/bots/api#update), at most one event field is populated. One known field produces a typed event. A new unknown field routes to an unknown-event handler with the raw payload. Conflicting fields or malformed known payloads return a decode error. This must happen before serde discards unrecognized keys.
2. **Match the first route.** Pure predicates check the scope. An extractor either skips the route or yields an already-parsed value for the handler. A nested group with no match yields control to its next sibling. `fallback` runs after all regular rules in its group, so a local `fallback` absorbs the remainder within that group's scope.
3. **Execute once.** After a route is chosen, matching cannot accidentally resume. `Allow(g)` grants the handler access to `g`. `Deny(reason)` invokes the typed denial handler. `Err(e)` bubbles to the nearest error handler and then to the dispatcher. An error inside the denial handler is also terminal. A reply already sent is not rolled back if a later error occurs.
4. **Finish cleanly.** A wrapper can short-circuit or await `next`, measure latency, or handle errors. For timeouts and cancellation, code after `.await` alone is not enough. A background indicator's lifetime is managed by a guard that signals stop on `Drop`. [Telegram clears the indicator after a few seconds](https://core.telegram.org/bots/api#sendchataction).

This is where `Next`, `Break`, and `Stop` from the design note diverge. Skipping is a matching outcome. A successful `BotResult<()>` ends handling. For `Break(ctx, NoRightFeature)`, a direct reference to `no_rights` suffices. When multiple denial reasons exist, model them with an enum carrying data and a regular `match`. An explicit call does not re-run filters, cannot create redirect loops, and lets IDEs find every call site.

### Order without hidden priority

`mount` occupies a single slot in the sequence. Moving `on(text, echo)` above `mount(media())` sends `Remove all` to `echo`. That is the deliberate cost of registration order. For common overlaps, the builder can point to both registration sites via `#[track_caller]`. Two identical unconditional routes in the same scope are a build error; a broad rule before a narrower one is a warning. Arbitrary predicates cannot be compared reliably ahead of time.

Commands are matched via a leading `bot_command` entity. Bot usernames are matched case-insensitively and arguments are split on whitespace. A command addressed to another bot does not fall through to plain text. Messages without entities require an explicit parsing policy. Edited messages, media captions, and business messages have their own sources; subscribing to plain text does not include them automatically.

For the future public API, `command("media")`, `text`, and `callback(codec)` should be values describing their input so the same value works in `.on`, in a wait, and in a test. Prefix-based parsers need a third outcome beyond skip and match: foreign prefixes are skipped, while an own prefix with corrupted payload is treated as invalid input rather than falling through to a catch-all rule.

### What is assembled at startup

- `Router::build()` constructs the route table and diagnostics. Indexing by update kind and command name preserves original order. No separate public `RouterTree` is needed. Module name, handler name, and branch path are useful in logs; message contents and tokens never enter logs.
- For `allowed_updates`, take the union of inputs from routers, dialogs, and declared waits. Dynamic waits declare any extra event kinds explicitly. Support manual overrides with conflict checks. Passing an empty list to [getUpdates](https://core.telegram.org/bots/api#getupdates) excludes three update types, whereas omitting the field keeps the previous setting—both differ from listing every known type explicitly.
- Commands can be published to the bot menu from explicit declarations and scopes. Command permissions are checked on every invocation, even when the user types the command manually.

In the prototype, the route table stores function values. At `.on`, the event type and permission requirement are type-checked together; afterward, the concrete handler type may be erased behind `dyn` and `Pin<Box<…>>` inside the core. Matching produces a [one-shot plan](https://doc.rust-lang.org/std/ops/trait.FnOnce.html) holding the parsed event, avoiding cloning a large `Update` per candidate. So far, the test implements only messages, commands, and text; builder metadata and overlap diagnostics remain proposed.

## State across messages

**Proposal for the dispatcher.** One session key, one active wait, one recipient for any given event. Linear code, durable steps, and screens all share the same recipient-selection mechanism. A nested screen suspends its parent, so only the top of the stack is active at any time.

| Goal | What the bot author writes | What survives a restart |
| --- | --- | --- |
| Remember a language or counter | Typed handler session | Session data, if persistent storage is configured |
| Ask for a name or photo | `Conversation` with sequential `.wait(...).await` calls | New session resumes without the waiting task |
| Place an order or confirm deletion | `Flow` with a state enum and transitions | Step, data, expiry, schema version, and revision, if persistent storage is configured |
| Show an album picker with "Back" and "Done" buttons | `Dialog` on top of `Flow`, a render function, and typed actions | Flow state, screen stack, and editable message address |

### Short conversation

The proposed linear conversation syntax reuses the same extractors as the router. Unless a test is explicitly referenced, snippets from here on show the proposed future API.

```rust
async fn upload(mut chat: Conversation, album: AlbumId) -> BotResult {
    chat.reply("Send a photo within a minute").await?;
    let photo = chat.wait(photo()).timeout(Duration::from_secs(60)).await?;
    let grant = chat.deps().albums.authorize(chat.actor(), album).await?;
    chat.deps().albums.add(grant, photo.file_id()).await?;
    chat.reply("Photo saved").await
}
```

Starting a conversation is an explicit handler action, such as `ctx.start(upload, album_id)`. The handler registers the task and returns. Waiting releases the key's queue—if the dispatcher held the session lock until all of `upload` finished, the incoming photo would sit behind it in the same queue forever.

- The conversation receives a lightweight handle carrying the reply address and access to services. On every wake-up it sees the fresh sender and current data. Saving requires matching the current session revision.
- The dispatcher runs the current step up to wait registration, completion, or error. A fast reply arriving while the prompt is still being sent stays queued until that boundary. If sending the prompt fails, the wait is cleared.
- Timeout, cancellation, and reply race on a single wait ID. The first accepted outcome closes it, so a late signal cannot cancel a newer wait. Wait errors distinguish `Cancelled`, `TimedOut`, and application shutdown.
- In Rust, local variables can easily hold heavy objects or stale grants across `.await`. Pass only IDs and small values into the task, and have the service re-verify current permissions and resource versions before irreversible actions.

### Durable flows and buttons

To recover across restarts, persist the step data. The minimal example is the [confirmation state machine](../../../../tests/dsl/confirmation.rs), where `State::ConfirmClear { owner, collection_id, revision, expires }` holds everything required to choose a transition once the session is located.

| Event | Decision | Next state |
| --- | --- | --- |
| Photo or `/help` arrives | `Pass` to the regular router | Prompt remains open |
| Another user clicks the button, or revision is stale | `Stale`, answer the callback | Another user's click does not close the prompt |
| Owner sends `/cancel`, or deadline expires | Close the prompt, treat old buttons as stale | `Idle` |
| Permission revoked or granted for a different collection | `Denied` | `Idle` |
| Permission check failed | `Err` | Prompt remains open until expiry |
| Everything matches | `Clear { collection_id, revision }` — intent to delete data | `Idle`, repeated click yields `Stale` |

A production version also tracks the resource version, the flow instance ID, and the message ID holding the button. Revisions must not repeat after closing and reopening. Identity checks read the user from `CallbackQuery.from`; `callback_data` is used solely to locate the action and screen. Deletion executes against the collection version the user saw—if contents changed, show a fresh confirmation.

The keyboard and handler share one codec. Both the action name and version count toward the [1 to 64 byte limit](https://core.telegram.org/bots/api#inlinekeyboardbutton). Larger payloads stay on the server behind a short ID.

```rust
let clear = Callback::<ConfirmClear>::new("media:clear:v1");
let button = clear.button("Yes, delete", ConfirmClear { revision })?;
let flow = Flow::<PendingClear>::new("media.clear", 1)
    .on(callback(clear), confirm_clear)
    .timeout(Duration::from_secs(60));
```

Here `1` is the persisted state's schema version. Loading an older version requires an explicit migration or controlled cancellation. `PendingClear` holds the owner, collection, and revision; the button carries only the session-unique revision. In production code, `flow` is registered at startup and the button is built when rendering the prompt. The branch handling completed or stale clicks stays registered even after exiting the flow.

Buttons from old screens, malformed payloads, and duplicate clicks receive a safe response. An object scoped to the current update owns [answerCallbackQuery](https://core.telegram.org/bots/api#callbackquery). A handler may display a toast or alert; before a slow operation, acknowledge the click explicitly first. If nobody answered yet, the dispatcher clears the loading indicator itself, including on denial paths. Automatic and explicit answers share a single flag. This coordinates within one process run; network delivery can still be uncertain.

`Dialog` layers a `state → text + keyboard` renderer on top of a flow. Within a screen, an action updates state and edits the message in place. `push` opens the album picker in its own state, `finish(album_id)` returns the value to the parent, and `back` pops the top screen—modeled on [aiogram-dialog transitions](https://aiogram-dialog.readthedocs.io/en/stable/transitions/index.html). The stack enforces an explicit depth cap.

### Who receives the next update

1. The dispatcher decodes the event and deduplicates by bot and `update_id`. Time-critical queries are routed immediately into a dedicated queue with reserved capacity—for example, [pre_checkout_query](https://core.telegram.org/bots/api#answerprecheckoutquery) must be answered within 10 seconds, so order validation must never wait behind a photo upload.
2. For ordinary events, the dispatcher derives the session key and enqueues the update into a bounded queue. Distinct keys may execute concurrently.
3. Within a session, explicitly declared interrupts run first: `/cancel` closes the active flow, while `/help` runs without resetting it. An ordinary command does not cancel a wait on its own.
4. An active wait may consume the event or pass it through. Unrelated event kinds fall through to the regular router. An invalid answer to the current prompt—such as an out-of-range number—may keep the wait active and show a hint. The flow distinguishes these outcomes explicitly.
5. If there is no active wait or it returned `Pass`, the regular router runs. Starting a second flow on a busy key returns `Busy`; replacing it requires an explicit `replace`. A durable `Flow` step cannot call `Conversation.wait`—its step context does not expose that method.

By default, a personal flow's key includes the bot, chat, sender, and any applicable topic or business-connection context. For a shared game, the application chooses a chat-level key. An inline event may have a user without a chat, and an anonymous event may have a chat without a user. Distinct key shapes use distinct types or tags. Events without a matching key remain reachable by stateless handlers. Never coalesce unrelated events under a sentinel `0` or treat a session key as a reply address.

Within a single process, per-key sequential execution with eviction of idle queues is enough. Across multiple replicas, you need a single owner per key or revision-checked conditional writes. Do not automatically retry external side effects on conflict. For critical operations, commit the state transition and the action intent in a single transaction, and let a worker execute the intent under a stable operation key. A plain `get/set` interface cannot provide this guarantee. The double-click test proves exactly one transition under sequential delivery.

### What outlives a single update

| Data | Owner | Lifetime |
| --- | --- | --- |
| Client, pools, app configuration | Typed `Deps` | Until application shutdown |
| Event, grant, callback-answer flag, tracing | `Ctx<Event, Grant>` and shared per-update scope | One dispatcher invocation |
| Language, filters, shopping cart | `Session` | Across events for the same key |
| Expected input and step-specific data | `Conversation` or `Flow` | Until completion, cancellation, or timeout |

Applications with custom dependencies and sessions can define local type aliases, such as `type Ctx<E, G = ()> = relega::Ctx<E, G, MySession, Services>`. Handlers stay concise and reach services via `ctx.deps()`. Upgrading to a richer flow requires no change to event types. Session writes commit after a successful step; on error, local changes are discarded. Background jobs receive only the reply address, IDs, and task payload.

## Bot API client and replies

### From first bot to custom server

Launching with a ready-made adapter. `app()` can come from the echo example or the admin branch module. The application calls `run` inside its own async runtime and loads the token from configuration.

```rust
async fn run(token: Token) -> BotResult {
    let client = relega_telegram_reqwest::client(token)?;
    let bot = Bot::new(client).router(app()).build()?;
    bot.run_polling().await
}
```

`build()` validates routes before any network I/O. For webhooks, the same object exposes `bot.dispatch(update).await`: the application adapter authenticates the request, decides when to acknowledge it, and owns the HTTP server. Tests pass updates directly to the dispatcher. Any single bot instance runs only one Telegram update source.

### One request type for bots and background jobs

**Proposal for the client.** Code generation emits each method's parameters, endpoint name, and result type. `Client::execute<R: Request>` returns `Result<R::Output, ApiError>`. A user can start with a single call—no router, session, or polling loop required.

```rust
let sent: Message = client.execute(SendMessage::new(chat_id, "Done")).await?;
let copy: MessageId = client.execute(
    CopyMessage::new(archive_id, chat_id, sent.message_id)
).await?;
```

The method itself determines the output type rather than a caller-supplied decoder, preventing the bug fixed in [Telega #45](https://github.com/bondiano/telega-gleam/issues/45). Beyond method count, checks verify `returns` types, required fields, array encoding, and attachments. Union responses like `Message | True` generate an enum. Methods with multiple valid addressing modes should provide named constructors for each form.

Codegen cannot infer every cross-field constraint from `required: false`. For instance, [answerShippingQuery](https://core.telegram.org/bots/api#answershippingquery)'s valid fields depend on `ok`. In [teloxide](https://github.com/teloxide/teloxide/blob/master/crates/teloxide-core/src/payloads/answer_shipping_query.rs), those parameters are exposed independently. For Relega, we propose a small curated overlay of such cases on top of the spec.

```rust
enum ShippingDecision {
    Offer(Vec<ShippingOption>),
    Reject(String),
}

let answer = AnswerShippingQuery::new(query.id, ShippingDecision::Reject(reason));
client.execute(answer).await?;
```

The encoder sets `ok` and picks the matching field automatically. Length, range, and other input-dependent checks run before hitting the network, reporting both method and field. Full spec coverage must never wait for convenience helpers on `Ctx`.

### Where a fetch callback fits

There are three distinct cases.

- **Swap out HTTP.** An adapter implements `HttpTransport`. For tests, a constructor wrapping an `async` function `request → Result<Response, TransportError>` is convenient. The contract supports both JSON and multipart, keeping library-specific HTTP types inside the adapter.
- **Wrap an outbound call.** Outbound middleware takes a request and a one-shot `next`. Logical-call wrappers execute once; inside them, a retry policy constructs each attempt with a fresh body and time budget. A stream can be retried only if it can be reopened. On a lost `sendMessage` response, automatic retry risks sending a duplicate.
- **Consume the result.** Inside a handler, `.await?` is enough. On ingress, both polling and webhooks call the same `dispatch`. [getUpdates](https://core.telegram.org/bots/api#getupdates) acknowledgment advances only across the completed prefix of a batch, or once the input is durably stored—a later chat finishing must not acknowledge an earlier unfinished update.

When you need a method's return value, send a standalone request. [Responding with a method directly in the webhook HTTP body](https://core.telegram.org/bots/api#making-requests-when-getting-updates) yields no API result. That optimization may be offered explicitly for fire-and-forget calls, but must never fabricate a fake `Message`.

### Reply, send, quote

In the first prototype, `ctx.reply(text)` returns an owned `Reply` implementing [IntoFuture](https://doc.rust-lang.org/std/future/trait.IntoFuture.html). Because it holds the text and reply address, it can outlive the local `ctx` binding: a non-async closure can return it directly, while an `async fn` writes `ctx.reply("Received").await?`. Creating and dropping a draft sends nothing.

Two more operations are proposed for the full client. `ctx.send(body).await?` returns `Message` when the message ID is needed, such as for editing. `.quote_original()` explicitly quotes the triggering message. Both preserve the forum topic, business connection, and channel direct-messages topic where applicable. Events without a chat address expose only valid operations, such as `answer` for an inline query. For a callback whose message is optional, the caller first narrows the target with `match`.

```rust
let body = FormattedText::new()
    .plain("📷 ")
    .bold(album_name)
    .plain(" saved");
let sent = ctx.send(body).quote_original().await?;
```

Formatted text compiles to a plain string and a list of [MessageEntity](https://core.telegram.org/bots/api#messageentity) values. If `album_name` is `Summer`, the bold span has `offset = 3` and `length = 6` in UTF-16 code units. User input like `<b>_*` stays literal text. Types separate plain text, entity lists, and explicit parse modes so `entities` and `parse_mode` cannot be passed together by mistake. Modifier state belongs to a single request.

## Prior art and decisions worth keeping

The [feat/features branch test from May 18, 2025](https://github.com/bondiano/telega-gleam/blob/4f848cf76c94c3f6d5e54da2f39a98511d724ca7/test/feature_test.gleam#L8-L38) preserves an almost verbatim `admin_feature` from the design note, while the [feature module](https://github.com/bondiano/telega-gleam/blob/4f848cf76c94c3f6d5e54da2f39a98511d724ca7/src/telega/feature.gleam#L7-L29) still had three `todo`s. The commit never merged into `master`; the project evolved the idea through routers instead.

| Question from the note | What Telega did | Takeaway for Relega |
| --- | --- | --- |
| API coverage | [Issue #5](https://github.com/bondiano/telega-gleam/issues/5) and [api.gleam](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/api.gleam). Request paths exist for all 193 methods from the shared Bot API 10.4 snapshot | [Our spec](../../../../codegen/telegram/api.json) has 425 types and 29 update kinds. Matching path names alone does not validate codecs |
| Handler groups | [Telega v4 merged Router and RouterTree](https://github.com/bondiano/telega-gleam/commit/1cdfcd5ddf015ca3a9ef8fc891df4f24919e942a). [scope and branch](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/router.gleam#L1447-L1498) can skip a branch; [with_filter](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/router.gleam#L2363-L2374) can swallow an event after matching | Single router type. Test the distinction between skip, denial, and error |
| Flows | [Issue #3](https://github.com/bondiano/telega-gleam/issues/3) cites Telegram.ChatBot directly; [cancellation](https://github.com/bondiano/telega-gleam/issues/13) was discussed; [conversation flows](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/docs/conversation-flows.md#L131-L133) and [dialogs](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/docs/dialogs.md) shipped | Telega's flow registry can intercept media even without a waiting step. In Relega, check active waits before routes |
| Client, replies, formatting | [Issue #15](https://github.com/bondiano/telega-gleam/issues/15) separates client and context; provides [FetchClient](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/client.gleam#L101-L105) and [reply.text / with_entities](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/reply.gleam#L757-L794) | Keep an independent client, concise replies, and access to full results |
| Registry and closures | [Migration to ETS](https://github.com/bondiano/telega-gleam/commit/ec20c3290eef5ab438ed122c9a6567442b5231de) already landed. [Erlang documents copying on process spawn](https://www.erlang.org/doc/system/commoncaveats.html) | In Rust, we choose queue ownership and data lifetimes explicitly. Capturing `Arc` extends an object's lifetime; a `move` closure does not deep-copy its contents on its own |

In Relega, the [core](../../../../crates/core/src/lib.rs) validates `allowed_updates` statically. The superseded two-router / category-priority design was replaced by a single declaration-order `Router` implementing `Plugin` (see [static composition](../../accepted/architecture/static-bot.md)).

## Alternatives and trade-offs

**Middleware chains for everything.** [grammY Composer](https://grammy.dev/ref/core/composer) and [Telego](https://github.com/mymmrac/telego) illustrate scoped checks well. If every command gates continuation, a fallback text branch becomes unreachable; if every handler calls `next`, one event can trigger two replies. [dptree](https://docs.rs/dptree/0.5.1/dptree/struct.Handler.html) separates these via `chain` and `branch`. In Relega, ordinary handlers do not receive a continuation.

**Category priority and a separate tree.** In [Telega](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/router.gleam#L1605-L1650), a parent's own routes beat child routes. That is handy for global rules, but adding a root text handler silently alters every child branch. We choose registration order plus explicit interrupts for flows.

**Automatic conversation replay.** [grammY Conversations](https://grammy.dev/plugins/conversations#conversations-are-replay-engines) enables linear code with crash recovery via execution-history replay, but external service calls and nondeterminism require special handling. For Rust, we choose in-memory short conversations alongside explicit durable state, drawing on [Telegram.ChatBot](https://github.com/visciang/telegram/blob/6dca11fff18c41fafffb92bb82082350ff1df217/lib/chat_bot.ex#L5-L18) and [teloxide Dialogue](https://docs.rs/teloxide/0.17.0/teloxide/dispatching/dialogue/index.html).

**Chained sends with mutable settings.** [Botgram](https://github.com/botgram/botgram/blob/a661ebf27872978cf301a9b4b223c3dcd6ccc0d5/docs/reply.md#L1-L24) shows the value of a lightweight target and predictable sequencing. In Rust, `.await` makes ordering explicit, while a dedicated builder [in the style of Telegramium](https://github.com/apimorphism/telegramium/blob/3d8688443510e53ce68d72b4c6a6a1a065b40bca/README.md#L140-L162) assembles the content of a single message.

**Macros and type-directed handler parameter extraction.** They shorten signatures, but obscure evaluation order, data provenance, and error locations. Plain functions, extractor values, and a single `Ctx` parameter are enough to start. Introduce seams only where a second implementation or consumer already exists: transport swaps for a test mock, storage swaps for persistence, and one extractor serves both routing and waits. Route registration builds a value with no global registry. Startup returns a handle for stopping ingress and draining active tasks.

## Verification criteria

1. **First working bot.** Implement `getMe`, `getUpdates`, `sendMessage`, and `answerCallbackQuery` through the shared client. Drive one event on a mock transport from raw JSON to the outbound request. An echo bot requires only a transport, a token, and a single `.on`. Verify remaining methods against the spec in CI.
2. **Composition.** Port the [DSL tests](../../../../tests/dsl/main.rs) onto the public API and remove the test interpreter. Keep type checks in `compile_fail` doctests. Add coverage for overlapping branches, local fallback, cancellation, and exact `allowed_updates` derivation.
3. **State.** Two users in the same group do not share a personal wait. Concurrent events for one key preserve order. A photo arriving without an active wait routes normally. Test the timeout-vs-reply race, restarts during confirmation, and redelivery after a failure.
4. **Telegram contracts.** Test 64- and 65-byte callbacks, emoji preceding formatted text, replies inside forum topics, callbacks without an accessible chat, unknown update kinds, `429` errors with `retry_after`, and a dropped connection after sending a message.

## Risks

- A broad rule can shadow a narrow one. Before stabilizing the API, provide tracing of the matched path and skip reasons.
- Linear conversations are lost on restart. Critical operations must persist an explicit step from the start.
- Type parameters can hurt Rust diagnostics. If an incompatible handler cannot be pinpointed at its registration site, improve the signatures and error examples first.
