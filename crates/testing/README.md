# relega-testing

Bot tests without networking, tokens, or timer waits. Add this crate under `[dev-dependencies]`. A conversation feeds real `Update` values into `ChatActor::receive`, running the same plugins, access checks, and middleware as production.

[Testing guide](../../docs/testing.md) · [ADR on conversation test boundaries](../../docs/decisions/accepted/testing/conversation.md) · [Telegram bot guide](../../docs/telegram-guide.md)

## Two-user conversation

In the [admin test](../../tests/dsl/conversation.rs), `admin_bot` takes a `MockClient`, wires up services, and registers [`admin_feature`](../../examples/admin_feature/admin.rs). The second user's upload attempt must be rejected while the first admin continues from the same step.

```rust
use relega_testing::conversation;

conversation()
    .as_user(1)
    .send("/media Summer")
    .expect_reply_containing("Summer")
    .expect_state(|s| matches!(s, Media::Upload { album, .. } if album == "Summer"))
    .as_user(2)
    .send("/media")
    .expect_reply("No permission for media")
    .expect_call_count(1)
    .as_user(1)
    .send_photo()
    .expect_reply("Photo saved")
    .expect_state(|s| matches!(s, Media::Idle))
    .run(admin_bot, Media::default);
```

`run` creates a client and call log for a single test. The first argument builds the program; the second initializes the session once per new key. Rust infers the program, session, error, and service types. Sessions do not require `Clone` or `Serialize`. [Registration](../../tests/scenes.rs) shows the same API with a composite session and a generic `app<A>` function.

## Mapping from Telega tests

Sources: [Telega testing docs](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/docs/testing.md) and [conversation implementation](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/testing/conversation.gleam).

| In Telega | In Relega |
| --- | --- |
| `conversation_test() \|> send(...)` | `conversation().send("/media@demo_bot Summer")` with a UTF-16 `bot_command` entity |
| `send_photo`, `send_video`, `send_audio`, `send_voice`, `send_album` | Same method names without arguments, plus `*_with` variants taking `model` payloads and `send_album` / `send_photos` for media-group sequences |
| `send_message`, `send_callback` | `send_message(msg)`, `send_callback("yes")`. Also `send_inline_query(query)` and `send_update(update)` |
| `click` / button replay | `click("Yes")`, `click_nth("Pick", 1)`, `capture_button("Yes", &slot)`, and `click_captured(&slot)` (keyed per chat; ignores failed API calls and clears on markup removal) |
| `expect_reply`, `expect_reply_containing` | Exact match or substring. `expect_reply_in(chat, text)` also checks the target chat |
| `expect_keyboard`, `expect_reply_with_keyboard` | `expect_keyboard(["Yes", "No"])` checks button labels. `expect_reply_with_keyboard("Continue", ["Yes"])` checks text and buttons in a single reply |
| `expect_api_call` | `expect_api_call("copyMessage", "@log")` matches a substring in the method name, then in compact JSON. For strict method and field checks, use `expect_request(SendMessage::new(12, "Yes"))` or typed decoding `expect_call::<SendMessage>(\|req\| ...)` |
| `run_with_dependencies`, `run_with_mock` and their combinations | `run_with(&bot, init, &calls)`; services already live inside `bot` |
| `mock.get_calls`, `render.calls_transcript` | `report.calls` and `report.transcript()`. Reading preserves history |

Each `send*` starts a new step. Assertions inspect only calls made during that step, in order. For instance, `expect_reply` skips `copyMessage` and matches the first `sendMessage` or `editMessageText`. A text mismatch fails the test immediately. Two reply assertions require two messages. To check a single message with buttons, use the combined method. Matches in message text or `callback_data` do not count as button labels.

`expect_state` accepts a function or non-capturing closure. `expect_outcome` checks `Changed`, `Handled`, or `Unmatched`. Both preserve the current cursor in the call log. `expect_call_count(n)`, `expect_no_calls()`, and `expect_no_reply()` apply to the entire step. Extra calls are allowed unless the test asserts a count.

## Sessions and time

`as_user(id)`, `in_chat(id, kind)`, and `at(unix_seconds)` apply to subsequent events. Defaults are private chat `123456789`, user `987654321`, and timestamp `1640995200`. The first `update_id` is 1. Use `at` to test logic based on message dates. It leaves runtime timers and the system clock untouched. See the [testing guide](../../docs/testing.md) and [`rig`](src/rig.rs) for independent Tokio timer and concurrency control.

By default, conversations and the actor registry share [`by_chat_and_sender`](../core/src/session.rs). It picks the owner from the event payload. For example, user 7's private message in chat 7 and their inline query land in separate sessions. An empty update or multiple events in one update fails with the step number and reason.

`report.session(chat_id, sender_id)` first looks up the `(chat, user)` pair, then a sender acting on behalf of a chat. When the IDs match, it also checks chat and user keys individually. For an exact lookup, use `report.session_by_key(&SessionKey::ChatSender(7, 7))` or `report.session_by_key(&SessionKey::User(7))`.

To merge a user's events across contexts, pass the same selector used when running the bot. It applies to the whole conversation. Returning `None` stops the step before creating a session.

```rust
use relega_core::session::by_user;

let report = conversation()
    .session_key(by_user)
    .as_user(7)
    .in_chat(7, "private")
    .send("/name")
    .send_inline_query("query")
    .run(app, Session::default);
assert!(report.session_by_key(&7).is_some());
```

## Custom clients and errors

```rust
use relega_testing::{complete, conversation};
use relega_testing::mock::{error_response, routed_client};

let (client, calls) = routed_client([("sendMessage", error_response(429, "busy"))]);
let bot = app(client);
let result = complete(
    conversation().send("/name").try_run_with(&bot, Session::default, &calls),
);
let error = result.expect_err("Telegram rejected the send");
assert!(error.to_string().contains("Telegram error 429"));
```

The [mock](src/mock.rs) swaps out `Transport`; the regular `Client` still serializes requests and decodes responses. `message_client()` handles `sendMessage` and `copyMessage`, using synthetic chat ID `-1` for channel usernames. `interactive_client()` covers text, media, multipart uploads (`Reply::photo_bytes`), edits, deletions, albums (without `message_id` collisions), and callbacks. For stateful Telegram semantics (stored messages, `message is not modified` / `message to edit not found` errors, draft tracking, and `setMyCommands`), use `mock::interactive_stateful_client()` or `conversation().run_stateful(...)`. Unknown methods return a Telegram 404 error. `routed_client` picks the first exact match on method name. `stateful_client(|call, index| ...)` receives each request and its zero-based index. Use `mock::stub()` (`StubBuilder` + `StubAction`) for method+body matching (`on_match` / `on_request`), `Gate`-delayed responses, dropped connections (`Outcome::Unknown` / `Transient`), and reusing an existing `Calls` journal (recording `response_message_id` and `response_ok`). Decode recorded calls back into typed requests with `Call::decode::<R>()`, `Calls::expect_call::<R>()`, or `Calls::calls_of::<R>()`. For a custom `Execute` implementation, record calls via `Calls::record`.

## Snapshot canonicalizers (`render`)

The [`render`](src/render.rs) module provides token-free, byte-deterministic snapshot helpers:

- `render::canonical_json(input)` — recursively sorts JSON object keys with two-space indentation.
- `render::calls_transcript(calls)` — numbered Bot API transcript omitting empty `{}`/`null` bodies (while `mock::transcript` / `Calls::transcript()` prints every body explicitly).
- `render::keyboard_grid(markup)` — ASCII button grid showing visible labels and payloads.
- `render::formatted_frame` / `render::formatted_frame_as` / `render::entities_frame` — parse-mode (`HTML`, `Markdown`, `MarkdownV2`) and UTF-16 entity snapshots.
- `render::window_frame(window)` *(requires `features = ["dialog"]`)* — pure dialog window frame with media header, text, and button grid.

## Live-message dialog driver and navigation graphs (`dialog` feature)

Enable `features = ["dialog"]` on `relega-testing` to drive live-message dialogs offline through real `Update`s, `Bot` + `FlowRegistryPlugin`, and `ChatActor`, and to export deterministic navigation graphs:

```rust,ignore
use relega_testing::dialog_driver::DialogDriver;
use relega_testing::graph::{of_dialog, to_dot, to_mermaid};

let mut ui = DialogDriver::new(booking_dialog(), deps)?
    .with_cancel_command("cancel")
    .in_chat(42)
    .as_user(7);
ui.start().await?;
let old = ui.message_id().await?.expect("live message");
ui.press("17:00").await?;
ui.press_on_message(old, "18:30").await?;
ui.expect_stale();
assert_eq!(ui.last_callback_answer_text().as_deref(), Some("⏳"));
ui.send_command("/cancel").await?;
```

- `DialogDriver::new`, `DialogDriver::with_store_and_client`, and `DialogDriver::for_program` construct drivers backed by `interactive_client()` (with `text_client()` and `media_client()` aliases) or a full production `Program`.
- Chain `.with_plugin(...)` to install outer authorization/middleware plugins before `FlowRegistryPlugin`, `.with_cancel_command("cancel")` to register slash cancellation, and `.as_user(...)` / `.in_chat(...)` / `.with_locale(...)` (or `set_user` / `set_chat` / `set_locale`) to switch actors mid-dialog with strict per-session isolation.
- Drive turns with `start`, `start_command`, `send_command`, `send_text`, `send_photo`, `press`, `press_label_nth`, `press_action`, `press_on_message` (searches current then historical keyboards on `message_id`, including across `ShowMode::EditLive` edits), `capture_button`, `press_handle`, `refresh`, `restart`, and `cancel`.
- Export flow and dialog graphs via `graph::of_flow`, `graph::of_flow_metadata`, `graph::of_dialog`, and `graph::of_dialog_probing`, rendered to deterministic Graphviz DOT (`graph::to_dot`) or Mermaid (`graph::to_mermaid`) with explicit `unreached` and `truncated` annotations.

## Concurrent key-owner rig (`tokio` feature)

Enable `features = ["tokio"]` on `relega-testing` to test real per-key Tokio actors, barriers, shared vs per-member key selectors, idle eviction, and scripted polling next to `conversation()`:

```rust,ignore
use relega_testing::{Gate, factory::Factory, rig};

let gate = Gate::new();
let harness = rig(|api| app(api, gate.clone()), Session::default).start()?;
let a1 = harness.submit(user_a.text(1, "/slow"))?;
gate.wait_until_entered().await;
let b1 = harness.submit(user_b.text(2, "/help"))?;
b1.await?.expect_reply("Commands");
gate.release();
a1.await?.expect_outcome(Outcome::Handled);
```

See [rig tests](tests/rig.rs) for polling with `start_polling`, key-selector parity against `conversation()`, and delayed old-owner teardown.

`run` and `run_with` assume immediately ready futures. For async services, use `try_run_with(&bot, init, &calls).await` inside your runtime. Assertion failures include the step number, update ID, assertion file and line, and the step's call log; regular messages also show the chat and user. Each test must use its own call log. Calls made from background tasks that outlive a handler return cannot be reliably attributed to a step.

## Scope

- The Telegram `Router` matches all 29 Bot API update kinds (messages, commands, `FromStr` command args, callbacks, inline queries, `chosen_inline_result`, payments, `web_app_data`, reactions, polls, membership, boosts, business events, and widgets) in strict declaration order; the [button conversation](tests/conversation.rs) and [`tests/routing_and_middleware.rs`](../../tests/routing_and_middleware.rs) exercise both `Router` and plain `Plugin` handlers. For a custom event, drive [the actor directly](../core/tests/agents.rs) or use a [loopback client](../../examples/webchat/src/tests.rs).
- The mock logs attempts before choosing a response. An observed request may have failed. Assert the error or outcome and the session separately. Crash recovery and external delivery guarantees require checks at the durable store and receiver directly (see [testing crash recovery](../../docs/testing.md#4-testing-crash-recovery-and-distributed-faults) and [recovery rules](../../docs/messaging.md#recovery)).
- For an isolated plugin, call `run_plugin(&plugin, &session, &deps, &update)` (or async `call_plugin`) with [`Factory`](src/factory.rs) and inspect `Change` and the call log. For pure transitions, call `Profile::step` directly.
- Conversations drive actors sequentially in memory. Enable `features = ["tokio"]` for concurrent [`rig`](src/rig.rs) tests (mailboxes, barriers, and idle eviction).

Run from the repository root with `cargo relega test testing`.
