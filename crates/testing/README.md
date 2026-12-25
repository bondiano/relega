# relega-testing

Bot tests without networking, tokens, or timer waits. Add this crate under `[dev-dependencies]`. A conversation feeds real `Update` values into `ChatActor::receive`, running the same plugins, access checks, and middleware as production.

[ADR on conversation test boundaries](../../docs/decisions/accepted/testing/conversation.md)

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
| `send_photo`, `send_video`, `send_audio`, `send_voice` | Same method names without arguments, plus `*_with` variants taking `model` payloads |
| `send_message`, `send_callback` | `send_message(msg)`, `send_callback("yes")`. Also `send_inline_query(query)` and `send_update(update)` |
| `expect_reply`, `expect_reply_containing` | Exact match or substring. `expect_reply_in(chat, text)` also checks the target chat |
| `expect_keyboard`, `expect_reply_with_keyboard` | `expect_keyboard(["Yes", "No"])` checks button labels. `expect_reply_with_keyboard("Continue", ["Yes"])` checks text and buttons in a single reply |
| `expect_api_call` | `expect_api_call("copyMessage", "@log")` matches a substring in the method name, then in compact JSON. For strict method and field checks, use `expect_request(SendMessage::new(12, "Yes"))` |
| `run_with_dependencies`, `run_with_mock` and their combinations | `run_with(&bot, init, &calls)`; services already live inside `bot` |
| `mock.get_calls`, `render.calls_transcript` | `report.calls` and `report.transcript()`. Reading preserves history |

Each `send*` starts a new step. Assertions inspect only calls made during that step, in order. For instance, `expect_reply` skips `copyMessage` and matches the first `sendMessage` or `editMessageText`. A text mismatch fails the test immediately. Two reply assertions require two messages. To check a single message with buttons, use the combined method. Matches in message text or `callback_data` do not count as button labels.

`expect_state` accepts a function or non-capturing closure. `expect_outcome` checks `Changed`, `Handled`, or `Unmatched`. Both preserve the current cursor in the call log. `expect_call_count(n)`, `expect_no_calls()`, and `expect_no_reply()` apply to the entire step. Extra calls are allowed unless the test asserts a count.

## Sessions and time

`as_user(id)`, `in_chat(id, kind)`, and `at(unix_seconds)` apply to subsequent events. Defaults are private chat `123456789`, user `987654321`, and timestamp `1640995200`. The first `update_id` is 1. Use `at` to test logic based on message dates. It leaves runtime timers and the system clock untouched. See [runtime tests](../../docs/roadmap/testing.md#t2) for independent timer control.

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

The [mock](src/mock.rs) swaps out `Transport`; the regular `Client` still serializes requests and decodes responses. `message_client()` handles `sendMessage` and `copyMessage`, using synthetic chat ID `-1` for channel usernames. Unknown methods return a Telegram 404 error. `routed_client` picks the first exact match on method name. `stateful_client(|call, index| ...)` receives each request and its zero-based index. Use `mock::stub()` (`StubBuilder` + `StubAction`) for method+body matching (`on_match` / `on_request`), `Gate`-delayed responses, dropped connections (`Outcome::Unknown` / `Transient`), and reusing an existing `Calls` journal. For a custom `Execute` implementation, record calls via `Calls::record`.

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

- The [button conversation](tests/conversation.rs) uses `SendMessage::keyboard` and handles callbacks in a plain `Plugin`. The Telegram `Router` currently matches `Update.message` only. For a custom event, drive [the actor directly](../core/tests/agents.rs) or use a [loopback client](../../examples/webchat/src/tests.rs).
- The mock logs attempts before choosing a response. An observed request may have failed. Assert the error or outcome and the session separately. Recovery and delivery require checks at the [store and receiver](../../docs/roadmap/testing.md#t2).
- For an isolated plugin, call `run_plugin(&plugin, &session, &deps, &update)` (or async `call_plugin`) with [`Factory`](src/factory.rs) and inspect `Change` and the call log. For pure transitions, call `Profile::step` directly.
- Conversations drive actors sequentially in memory. Enable `features = ["tokio"]` for concurrent [`rig`](src/rig.rs) tests (mailboxes, barriers, and idle eviction).

Run from the repository root with `cargo relega test testing`.
