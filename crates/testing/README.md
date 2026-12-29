# relega-testing

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Offline](https://img.shields.io/badge/network-zero%20(offline)-0f766e)](https://github.com/bondiano/relega/blob/main/crates/testing/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Deterministic offline testing toolkit for [Relega](https://github.com/bondiano/relega/blob/main/README.md) — declarative `conversation()` DSL, stateful Telegram Bot API mock, snapshot canonicalizers, live-message `DialogDriver`, DOT/Mermaid graph exporters, and a concurrent Tokio key-owner `rig`.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/testing.png" alt="relega-testing — cosmic electrical relay on a test bench projecting an oscilloscope pulse into a glowing emerald-cyan checkmark crystal" width="220" />
  <br />
  <sub><em><code>relega-testing</code> — deterministic offline conversation tests, stateful Telegram mocks, and dialog snapshots.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-testing">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#conversation-dsl--telega-mapping">Conversation DSL</a> ·
  <a href="#dialogdriver--tokio-rig">DialogDriver &amp; Rig</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a>
</p>

## Why relega-testing?

Testing bots against live Telegram servers is slow, flaky, and leaks tokens, while hand-rolled handler mocks skip real `Update` parsing, `Router` precedence, `WaitSlot` bypasses, `Grant<T>` checks, and session-key isolation.

`relega-testing` drives your exact production `Bot`, `Router`, `Plugin`, and `session_key` function offline in milliseconds:

- **Real `Update`s through `ChatActor::receive`.** Swaps only `Transport` underneath `Client<T>` so request validation, JSON/multipart serialization, response decoding, middleware, authorization, and state transitions run identically to production.
- **Stateful Telegram simulation & button clicks.** Click inline buttons by label (`.click("Yes")`), capture and replay stale buttons (`.capture_button`), decode typed outbound calls (`.expect_call::<SendMessage>(...)`), or enable `run_stateful(...)` to test `message is not modified` / `message to edit not found` errors and draft tracking.
- **Deterministic frames & navigation graphs (`feature = "dialog"`).** `DialogDriver` + `render::window_frame` + `graph::{to_dot, to_mermaid}` snapshot live-message UIs and state graphs cleanly with `insta` — zero Tokio or HTTP required.
- **Opt-in concurrent Tokio `rig` (`feature = "tokio"`).** Tests real per-key mailboxes, `Gate` barriers, idle eviction, and scripted polling alongside `conversation()`.

Add `relega-testing` under `[dev-dependencies]` (never as a normal runtime dependency).

## It provides

- **Declarative `conversation()` DSL** ([`src/conversation.rs`](https://github.com/bondiano/relega/blob/main/crates/testing/src/conversation.rs)) — `as_user`, `in_chat`, `at`, `session_key`, `send`, `send_photo`/`video`/`audio`/`voice`/`album`, `send_callback`, `send_inline_query`, `send_update`, `click` / `click_nth` / `capture_button` / `click_captured`, `expect_reply*`, `expect_keyboard`, `expect_request`, `expect_call::<R>()`, `expect_state`, `expect_outcome`, `run`, `run_stateful`, `try_run_with`
- **Pluggable mock transports & call journal** ([`src/mock.rs`](https://github.com/bondiano/relega/blob/main/crates/testing/src/mock.rs)) — `message_client()`, `interactive_client()`, `interactive_stateful_client()`, `routed_client(...)`, `stateful_client(|call, idx| ...)`, `mock::stub()` (`StubBuilder` + `StubAction`, `Gate` delays, dropped connections -> `Outcome::Unknown`/`Transient`), `Call::decode::<R>()`, `Calls::expect_call::<R>()`
- **Byte-deterministic snapshot canonicalizers** ([`src/render.rs`](https://github.com/bondiano/relega/blob/main/crates/testing/src/render.rs)) — `canonical_json`, `calls_transcript`, `keyboard_grid`, `formatted_frame`, `formatted_frame_as`, `entities_frame`, plus `window_frame` (`feature = "dialog"`)
- **Offline `DialogDriver` & graph export (`feature = "dialog"`)** ([`src/dialog_driver.rs`](https://github.com/bondiano/relega/blob/main/crates/testing/src/dialog_driver.rs), [`src/graph.rs`](https://github.com/bondiano/relega/blob/main/crates/testing/src/graph.rs)) — drives live-message dialogs through real `Update`s + `FlowRegistryPlugin`, tests stale `@<rev>` clicks (`press_on_message`, `expect_stale`), and exports DOT/Mermaid graphs (`of_flow`, `of_flow_metadata`, `of_dialog`, `of_dialog_probing`, `to_dot`, `to_mermaid`)
- **Concurrent Tokio actor `rig` (`feature = "tokio"`)** ([`src/rig.rs`](https://github.com/bondiano/relega/blob/main/crates/testing/src/rig.rs)) — `rig`, `Gate`, `Factory`, `start_polling`, key-selector parity against `conversation()`, and delayed teardown testing
- **Isolated plugin helpers** — `run_plugin`, `call_plugin`, and `Factory` for unit-testing single plugins

## Quick start

```toml
[dev-dependencies]
relega-testing = { path = "../relega/crates/testing" }
```

```rust
use relega_testing::conversation;

#[test]
fn admin_upload_flow() {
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
}
```

`run` creates a fresh mock client and call log per test; Rust infers program, session, error, and dependency types without requiring `Clone` or `Serialize` on sessions (see [`tests/dsl/conversation.rs`](https://github.com/bondiano/relega/blob/main/tests/dsl/conversation.rs) and [`tests/scenes.rs`](https://github.com/bondiano/relega/blob/main/tests/scenes.rs)).

## Architecture

`relega-testing` covers the fast offline tiers of Relega's testing pyramid — from pure unit/conversation tests and dialog snapshots up to concurrent Tokio actor rigs — without touching external networks.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/15-testing-tiers.svg" alt="Relega layered testing pyramid from unit and offline conversation/DialogDriver tests to Tokio rig, crash matrices, and formal TLC" width="520" />
  <br />
  <sub><em>Layered testing tiers anchored by offline <code>relega-testing</code> suites (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/15-testing-tiers.d2">D2 source</a>).</em></sub>
</p>

```text
Test script (conversation() / DialogDriver / rig)
└── Factory -> real Update -> ChatActor::receive(&production_bot, &update)
    ├── Exact Router, WaitSlot, Grant<T>, Middleware, FlowRegistryPlugin
    └── Client<MockTransport> (real JSON/multipart encode + decode)
        ├── Calls journal (typed Call::decode::<R>(), transcript(), render::*)
        └── Mock response (interactive / stateful / stub / Gate / Outcome::Unknown)
```

## Conversation DSL & Telega mapping

| In [Telega](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/docs/testing.md) | In Relega |
| --- | --- |
| `conversation_test() \|> send(...)` | `conversation().send("/media@demo_bot Summer")` with UTF-16 `bot_command` entity |
| `send_photo`, `send_video`, `send_audio`, `send_voice`, `send_album` | Same names without arguments, plus `*_with` model variants and `send_album` / `send_photos` |
| `send_message`, `send_callback` | `send_message(msg)`, `send_callback("yes")`, `send_inline_query(query)`, `send_update(update)` |
| `click` / button replay | `click("Yes")`, `click_nth("Pick", 1)`, `capture_button("Yes", &slot)`, `click_captured(&slot)` |
| `expect_reply`, `expect_reply_containing` | Exact match, substring, or `expect_reply_in(chat, text)` |
| `expect_keyboard`, `expect_reply_with_keyboard` | `expect_keyboard(["Yes", "No"])` and combined `expect_reply_with_keyboard("Continue", ["Yes"])` |
| `expect_api_call` | `expect_api_call("copyMessage", "@log")`, strict `expect_request(...)`, or typed `expect_call::<SendMessage>(|req| ...)` |
| `run_with_dependencies`, `run_with_mock` | `run_with(&bot, init, &calls)` (services already live in `bot`) |
| `mock.get_calls`, `render.calls_transcript` | `report.calls` and `report.transcript()` (non-destructive) |

### Steps, sessions, and custom mocks

- Each `send*` starts a new step; assertions inspect only calls made during that step in order. `expect_state` and `expect_outcome` (`Changed`/`Handled`/`Unmatched`) preserve the call cursor; `expect_call_count(n)`, `expect_no_calls()`, and `expect_no_reply()` cover the full step.
- Defaults: private chat `123456789`, user `987654321`, timestamp `1640995200`, `update_id = 1`, selector [`by_chat_and_sender`](https://github.com/bondiano/relega/blob/main/crates/core/src/session.rs). `at(unix_seconds)` sets message dates without touching runtime clocks. Pass `.session_key(by_user)` to match production key grouping, and look up sessions via `report.session(chat, user)` or exact `report.session_by_key(&key)`.
- Swap mocks with `routed_client`, `stateful_client`, `interactive_stateful_client` / `run_stateful`, or `mock::stub()`:

```rust
use relega_testing::{complete, conversation, mock::{error_response, routed_client}};

let (client, calls) = routed_client([("sendMessage", error_response(429, "busy"))]);
let bot = app(client);
let err = complete(conversation().send("/name").try_run_with(&bot, Session::default, &calls))
    .expect_err("Telegram rejected the send");
assert!(err.to_string().contains("Telegram error 429"));
```

`run` and `run_with` expect immediately ready futures; use `try_run_with(&bot, init, &calls).await` inside an async runtime for async services. Remember that the mock logs attempts before choosing a response, so assert errors/outcomes and session state separately (and test crash durability directly against the durable store/receiver).

## DialogDriver & Tokio rig

### Live-message `DialogDriver` & navigation graphs (`features = ["dialog"]`)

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

Supports `.with_plugin(...)`, `.as_user(...)` / `.in_chat(...)` / `.with_locale(...)`, `start_command`, `send_command`, `send_text`, `send_photo`, `press`, `press_label_nth`, `press_action`, `press_on_message` (searching current and historical keyboards across `EditLive`), `capture_button`, `press_handle`, `refresh`, `restart`, `cancel`, and `graph::to_dot` / `graph::to_mermaid` with explicit `unreached` and `truncated` annotations.

### Concurrent key-owner `rig` (`features = ["tokio"]`)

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

## Features & boundaries

| Feature | Default | Enables |
| --- | --- | --- |
| *(none)* | yes | `conversation()`, `mock`, `render`, `Factory`, `run_plugin` — zero HTTP or Tokio deps |
| `dialog` | no | `DialogDriver`, `render::window_frame`, `graph::{of_flow, of_dialog, to_dot, to_mermaid}` — still HTTP- and Tokio-free |
| `tokio` | no | Concurrent key-owner `rig`, `Gate`, scripted `start_polling` (`relega-tokio`, `tokio`) |

[`cargo relega graph`](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs) verifies that both default and `--features dialog` builds stay HTTP- and Tokio-free, and allows `relega` to depend on `relega-testing` solely in `[dev-dependencies]`.

## Verification

```sh
cargo relega test testing
cargo test --locked -p relega-testing --features dialog
cargo test --locked -p relega-testing --features tokio
```

Key suites: [conversation tests](https://github.com/bondiano/relega/blob/main/crates/testing/tests/conversation.rs) · [concurrent Tokio rig](https://github.com/bondiano/relega/blob/main/crates/testing/tests/rig.rs) · [dialog snapshots](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md).

## Related crates & docs

- [Testing Guide](https://github.com/bondiano/relega/blob/main/docs/testing.md) · [Conversation Test Boundaries ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/testing/conversation.md) · [Telegram Guide](https://github.com/bondiano/relega/blob/main/docs/telegram-guide.md)
- Sibling crates: [`relega-core`](https://github.com/bondiano/relega/blob/main/crates/core/README.md) · [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) · [`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md) · [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
