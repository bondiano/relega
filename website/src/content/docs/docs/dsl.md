---
title: "Compile-Time DSLs in Relega"
description: "Relega ships a cohesive set of zero-dependency procedural and declarative macros (relega-macros and relega-core) that turn structural bot bugs into compile-time errors. None of…"
sidebar:
  label: "Compile-Time DSLs"
---

Relega ships a cohesive set of zero-dependency procedural and declarative macros (`relega-macros` and `relega-core`) that turn structural bot bugs into compile-time errors. None of these macros pull `syn` or `quote` into your dependency tree, and every generated construct expands to plain, statically typed Rust.

## Why compile-time DSLs?

In stateful bots and multi-step UIs, most production regressions come from string wiring rather than business logic:

- A callback button payload silently exceeds Telegram's 64-byte UTF-8 limit at runtime.
- A button navigates to a misspelled screen name or triggers an action that no handler matches.
- A confirmation handler unwraps `Option<String>` fields that a wizard forgot to populate.
- Refactoring a Rust FSM enum variant silently invalidates persisted database sessions.
- An i18n lookup references a nonexistent key or omits a `{placeholder}` in one locale.

Macros check structure at build time. Callback field values are validated during packing, and translation coverage still needs to be checked per locale.

## Overview

| DSL / Macro | Crate / Feature | What it defines | Verified at compile time |
| --- | --- | --- | --- |
| `#[derive(BotCommands)]` | `relega` / `relega-core` | Slash-command enum + typed `FromStr` args + `setMyCommands` menu | Valid Telegram command syntax (`1..=32` chars), unique names/aliases, 256-char descriptions, required-before-`Option` arg order |
| `#[derive(CallbackData)]` | `relega` / `relega-core` | Typed inline-keyboard callback structs and enums | Valid prefix/separator, concrete non-generic payload encoding (plus runtime 64-byte UTF-8 and separator-collision guards) |
| `scene!` / `#[derive(Scene)]` + `impl_scene!` | `relega` / `relega-core` | Pure I/O-free state machines or stage-routed async `Plugin`s | Valid enum variants/stages, exhaustive stage dispatch, compatibility with `Router`, `Grant<T>`, and middleware |
| `#[derive(FlowStep)]` | `relega-flow` | Persistent workflow step enum | Mandatory unique, non-empty `#[step("wire_name")]` per variant so Rust renames never break persisted flows |
| `#[derive(DialogForm)]` | `relega-flow` (`dialog`) | Linear multi-step live-message form | 64-byte callback budget (with `@zzz` revision headroom), earlier-field-only `args(...)`, typestate `.summary().on_confirm()`, complete non-`Option` output struct, infallible `.finish()` |
| `#[derive(RadioChoice)]` | `relega-flow` (`dialog`) | Typed options for `radio` dialog widgets | Unique, non-empty wire IDs free of `:`, `@`, and NUL |
| `dialog!` | `relega-flow` (`dialog`) | Interactive multi-window live-message UI graph with widgets & subdialogs | Scoped `Nav<Step, Sub>`, per-window `<Win>Act` enums (`dead_code` on unrendered actions), exhaustive steps, `const` 64-byte callback & nested subdialog headroom (`assert_sub_fits`), typed `bind = state.<field>` |
| `text![]` | `relega` / `relega-core` | Nested rich-text `StyledText` composition | Type-safe nesting with UTF-16 entity rendering, HTML/MarkdownV2 escaping, and lossless 4096-unit splitting |
| `t!` / `t_plural!` | `relega` / `relega-i18n` | Localized string lookups (TOML, JSON, Fluent `.ftl`) | Key existence across locale files, exact placeholder argument match, `include_bytes!` rebuild hooks |
| `conversation()` | `relega-testing` | Offline `send -> click -> expect -> run` test scenarios | Type-checked `Program`, session state predicates, and `expect_call::<R>()` request assertions |

---

## 1. Commands & Callbacks (`#[derive(BotCommands)]`, `#[derive(CallbackData)]`)

### `#[derive(BotCommands)]`

Unifies slash-command matching, typed argument parsing, usage errors, and Telegram's `setMyCommands` catalog in one enum:

```rust
use relega::telegram::prelude::*;

#[derive(BotCommands, Debug, PartialEq, Eq)]
enum Cmd {
    /// Open the main menu
    #[command(alias = "h")]
    Start,
    /// Switch UI language
    Lang(Option<String>),
    /// Send an announcement (consumes the rest of the line)
    #[command(rest)]
    Say(String),
    /// Hidden internal command (omitted from setMyCommands)
    #[command(hide)]
    DebugDump,
}
```

- Doc comments populate `Cmd::DESCRIPTIONS` for `PollingApp::sync_commands()` (verified against Telegram's 256-character description limit at compile time).
- Route with `.on(bot_commands::<Cmd>(), handler)` + `.layer(default_command_usage_layer())`, or `.on_result(bot_commands::<Cmd>(), ok_handler, err_handler)` for custom error replies.
- `Polling` and `WebhookHandle` automatically seed `BotFullInfo` into `TurnScope`, so `/start@other_bot` in groups is ignored without hardcoding your username.

### `#[derive(CallbackData)]`

Replaces manual `"ord:cancel:42"` string splitting with a typed struct or enum:

Put this example inside a function returning `Result<(), Box<dyn std::error::Error>>` and finish with `Ok(())`.

```rust
use relega::telegram::prelude::*;

#[derive(CallbackData, Debug, Clone, PartialEq, Eq)]
#[callback(prefix = "counter")]
enum CounterAction {
    Inc,
    Add(u32),
    Reset,
}

let kb = InlineKeyboard::builder()
    .callback_data("+1", &CounterAction::Inc)
    .callback_data("+5", &CounterAction::Add(5))
    .callback_data("Reset", &CounterAction::Reset)
    .adjust([2, 1])
    .build()?;

async fn on_action(cb: Callback<CounterAction>, ctx: Ctx) -> BotResult {
    ctx.answer_toast(format!("{:?}", cb.data)).await?;
    Ok(Change::Handled)
}

let router = Router::<(), BotError, Telegram>::new()
    .on(callback_data::<CounterAction>(), on_action)
    .layer(auto_callback_answer());
```

`CallbackData` enforces Telegram's 64-byte UTF-8 payload cap and rejects fields containing the configured separator (`:` by default).

---

## 2. Stateful Scenes (`scene!`, `#[derive(Scene)]`, `impl_scene!`)

Scenes model state machines where the active step is a Rust enum variant carrying only the data valid in that step.

### Pure transitions (`scene!` and `impl_scene! ... on Event => Effect`)

Use `scene!` (or `impl_scene! { Form on &str => Effect { ... } }` on an existing enum) when you want a zero-I/O state machine reusable across Telegram, WebSockets, Discord, and `#![no_std]` ESP32 firmware:

```rust
use relega_core::scene;
use relega_core::scene::Transition::{Go, Stay};

scene! {
    #[derive(Debug, PartialEq)]
    enum Name { Idle, Waiting, Known { name: String } }
    on &str => &'static str {
        Idle, "/name" => Go(Name::Waiting, "Your name?"),
        Waiting, "" => Stay("Please enter a name"),
        Waiting, text => Go(Name::Known { name: text.into() }, "Saved"),
        Known { name }, value if value == name => Stay("Already saved"),
    }
}
```

See [`examples/shared/profile.rs`](https://github.com/bondiano/relega/blob/main/examples/shared/profile.rs) for a pure scene shared verbatim across five channels.

### Async stage routing (`#[derive(Scene)]` + `impl_scene!`)

When each stage needs async handlers, extractors, middleware, or authorization proofs, derive `Scene` and bind routes per stage with `impl_scene!`:

```rust
use relega::telegram::prelude::*;

#[derive(Scene, Default, Clone)]
#[scene(name = "admin_media")]
enum Media {
    #[default]
    Idle,
    Upload,
}

async fn start_upload(_: Command, ctx: Ctx) -> BotResult<Media> {
    ctx.answer("Send a photo").await?;
    Ok(Change::Set(Media::Upload))
}

async fn received(_: Photo, ctx: Ctx) -> BotResult<Media> {
    ctx.answer("Photo received").await?;
    Ok(Change::Set(Media::Idle))
}

fn media_routes() -> impl Plugin<Media, BotError, Telegram> {
    impl_scene! {
        Media {
            Idle => { command("media") => start_upload, },
            Upload => { photo => received, },
        }
    }
}
```

- `#[derive(Scene)]` generates a fieldless `MediaStage` enum and reads `session.stage()` without cloning variant fields.
- `impl_scene!` returns a normal `Router`-compatible `Plugin`, so `.authorize(...)` (`Grant<T>`), `.layer(...)`, `.run_if(...)`, and `.mount(...)` compose statically.
- For non-Telegram events, add `on MyEvent` (`impl_scene! { Form on Input { ... } }`).

See [`examples/admin_feature/admin.rs`](https://github.com/bondiano/relega/blob/main/examples/admin_feature/admin.rs) for the complete runnable example.

---

## 3. Linear Forms (`#[derive(DialogForm)]`)

When a bot collects a fixed sequence of validated inputs with Back navigation and an optional confirmation screen, declare the target struct directly with `#[derive(DialogForm)]` (requires `relega` feature `dialog`, or `relega-flow` feature `dialog`):

Both examples use `relega` with default features, `relega-flow` with the `dialog` feature, and `serde` with the `derive` feature. Put each in its own module. In production, persist the result inside `on_confirm` before the form finishes.

```rust
use relega::telegram::Telegram;
use relega_flow::{DialogForm, dialog::{EmailInput, FormDialogOf, NonEmptyText, PhoneInput}};
use serde::{Deserialize, Serialize};

#[derive(DialogForm, Clone, Debug, Serialize, Deserialize)]
#[form(id = "register", confirm(step = "confirm", btn = "Confirm"))]
struct Registration {
    #[step("name", ask = "Name?", err = "Enter your name")]
    name: NonEmptyText,
    #[step("phone", ask = "Phone?", err = "Invalid phone")]
    phone: PhoneInput,
    #[step("email", ask = "Email?", err = "Invalid email")]
    email: EmailInput,
}

fn registration() -> FormDialogOf<Registration, Telegram, (), String> {
    Registration::dialog()
        .summary(|r, _| format!("{} | {} | {}", r.name, r.phone, r.email))
        .on_confirm(|_, _| async { Ok(()) })
        .finish()
}
```

What the macro generates and enforces:

- Generates `<Name>Step` (implementing `FlowStep`), `<Name>Draft` (persisted draft with `Option` fields), and a typestate `<Name>DialogBuilder`.
- When `confirm(...)` is specified, the typestate builder **requires** `.summary(...)` and `.on_confirm(...)` before `.finish()` becomes callable.
- `summary`, `on_confirm`, `on_done`, and parent `on_sub_result` receive the **complete non-`Option` `Registration` struct** — no `.unwrap()` on form fields.
- `args(earlier_field)` interpolates previously collected fields into later prompt keys and rejects forward references at compile time.
- Verifies wire IDs and Telegram's 64-byte `callback_data` budget (including `@zzz` revision headroom) in `const` assertions, so `.finish()` is infallible.

---

## 4. Interactive Live-Message UIs (`dialog!` & `#[derive(RadioChoice)]`)

For screen-like Telegram UIs — settings panels, booking wizards, paginated catalogs, menus with media transitions, and reusable subdialogs — `dialog!` compiles a declarative screen graph into a persistent single-message [`Dialog`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md).

```text
┌────────────────────────────────────┐
│ Choose preferences                 │   One live Telegram message,
│                                    │   edited in place on every click
├────────────────────────────────────┤   or text input. Every button
│ [ ● Terrace ] [ ○ Main Hall ]      │   carries a base36 @<rev> token
│ [ ✓ Birthday cake ] [   Flowers ]  │   so stale clicks are fenced.
│ [ Continue ] [ Back ]              │
└────────────────────────────────────┘
```

### `#[derive(RadioChoice)]`

Define locale-independent domain choices for `radio` widgets:

```rust
use relega_flow::RadioChoice;
use serde::{Deserialize, Serialize};

#[derive(RadioChoice, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Zone {
    #[default]
    #[choice("terrace", label = "zone.terrace")]
    Terrace,
    #[choice("main_hall", label = "zone.main_hall")]
    MainHall,
}
```

### `dialog!`

```rust
use relega::telegram::Telegram;
use relega_flow::{dialog, dialog::types::ShowMode};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct BookingState {
    guests: i64,
}

dialog! {
    fn booking_dialog(api: Telegram, err: String) -> BookingState (
        id = "booking",
        spec = Booking,
        step = enum BookStep,
        initial = Guests,
        init = |_| BookingState { guests: 2 },
        ttl = 600s,
        show_mode = ShowMode::EditLive,
    ) {
        window Guests("guests") {
            text: "How many guests?";
            buttons: [goto("Continue" as "next" => Summary)];
            widget counter("n", 1..=12, step = 1, bind = state.guests);
        }

        window Summary("summary") {
            text_fn: |state, _| format!("Guests: {}", state.guests);
            back;
        }
    }
}
```

What `dialog!` verifies at compile time:

1. **Scoped navigation (`Nav<Step, Sub>`):** handlers can only transition to steps declared in this dialog (`Nav::goto(BookStep::Summary)`) or start subdialogs attached in `subs = { ... }`. Jumping to a foreign step or unattached subdialog does not compile.
2. **Typed per-window actions:** every `on <action>` generates a `<Win>Act` enum variant (with typed `ActionArg` decoding for parameters like `on sync cat(id: CategoryId)`). Defining an `on` handler whose button is never rendered triggers a standard Rust `dead_code` warning.
3. **Exhaustive step coverage:** either generates `step = enum BookStep` inline or emits an exhaustive `#[deny(unreachable_patterns)]` match over an existing `#[derive(FlowStep)]` enum.
4. **Const 64-byte callback & subdialog headroom:** validates every dialog ID, step wire name, widget ID, action ID, and nested subdialog prefix (`assert_sub_fits::<Sub>(ID)`) at compile time so callback data never exceeds Telegram's 64-byte limit at runtime.
5. **Declarative state binding (`bind = state.<field>`):** binds `prompt`, `counter`, `radio`, `multiselect`, `paged_select`, and `select` directly to typed fields on your state struct.
6. **Clean separation of loading vs. rendering:** `load:` fetches external data asynchronously; `view:` / `text_fn:` is strictly pure, making every screen directly snapshot-testable with `insta` and exportable via `to_dot()` / `to_mermaid()`.

See [`examples/restaurant/src/dialogs.rs`](https://github.com/bondiano/relega/blob/main/examples/restaurant/src/dialogs.rs) for four working dialogs (`Registration`, `menu_dialog`, `Address`, `booking_dialog`) with snapshots and SQLite OS crash recovery tests.

---

## 5. Persistent Flow Steps (`#[derive(FlowStep)]`)

When building a custom persistent state machine directly over [`Flow::builder`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md) without `dialog!`, derive `FlowStep` with mandatory explicit wire names:

```rust
use relega_flow::FlowStep;

#[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CheckoutStep {
    #[step("ask_address")]
    Address,
    #[step("confirm")]
    Confirm,
}
```

Renaming `CheckoutStep::Address` to `CheckoutStep::ShippingAddress` in Rust keeps `"ask_address"` intact on disk, so in-flight SQLite, PostgreSQL, or Redis flows resume without breaking. Duplicate or empty wire names fail to compile.

---

## 6. Formatting & Localization (`text![]`, `t!`, `t_plural!`)

### `text![]`

Composes nested [`StyledText`](https://github.com/bondiano/relega/blob/main/crates/core/src/format.rs) fragments that render safely to Telegram HTML, `MarkdownV2`, or UTF-16 `MessageEntity` arrays (including `bold`, `italic`, `underline`, `strikethrough`, `spoiler`, `code`, `pre`, `link`, `blockquote`, `expandable_blockquote`, `date_time`, and `mention_user`):

```rust
use relega::telegram::prelude::*;

async fn greeting(_: Command, ctx: Ctx) -> BotResult {
    let msg = text![
        "Hello, ",
        bold(text!["Anya ", italic("(VIP)")]),
        " — code: ",
        code("42"),
    ];
    ctx.answer(msg).await?;
    Ok(Change::Handled)
}
```

### `t!` and `t_plural!`

Validates translation keys and `{placeholder}` / `{$var}` arguments against `.toml`, `.json`, or Fluent `.ftl` files at compile time (and registers `include_bytes!` dependencies so Cargo recompiles when locale files change):

Enable the `i18n` feature on `relega`. Copy [en.toml](https://github.com/bondiano/relega/blob/main/crates/i18n/tests/fixtures/toml/en.toml) and [ru.toml](https://github.com/bondiano/relega/blob/main/crates/i18n/tests/fixtures/toml/ru.toml) to `locales/` next to `Cargo.toml`. The `crate = relega` option lets you use the facade without a direct dependency on `relega-core`.

```rust
use relega::{i18n::Catalog, t, t_plural};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut catalog = Catalog::new("en");
    catalog.load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/locales"))?;

    let greeting = t!(crate = relega, (&catalog, "en"), "greeting.welcome", name = "Ada");
    let summary = t_plural!(crate = relega, (&catalog, "ru"), "items", 3, owner = "Ада");

    assert_eq!(greeting, "Hello, Ada!");
    assert_eq!(summary, "3 товара для Ада");
    Ok(())
}
```

See [`crates/i18n/README.md`](https://github.com/bondiano/relega/blob/main/crates/i18n/README.md) for catalog loaders, BCP-47 fallback chains, `UserLocales`, and Fluent CLDR pluralization.

---

## 7. Offline Conversation DSL (`conversation()`)

[`relega-testing`](https://github.com/bondiano/relega/blob/main/crates/testing/README.md) provides a declarative `send -> click -> expect -> run` DSL that runs your real `Bot`/`Router`/`Scene` program and `session_key` function without HTTP or Tokio:

```rust
use relega::telegram::prelude::*;
use relega_testing::{conversation, mock::MockClient};

async fn echo(Text(body): Text, ctx: Ctx<MockClient>) -> BotResult<String> {
    ctx.answer(body.clone()).await?;
    Ok(Change::Set(body))
}

fn main() {
    conversation()
        .as_user(1)
        .send("Summer")
        .expect_reply("Summer")
        .expect_state(|state: &String| state == "Summer")
        .run(
            |api| Bot::new(api).plugin(Router::new().on(text, echo)),
            String::new,
        );
}
```

Switch senders mid-test with `.as_user(2)`, press inline buttons by visible text with `.click("Yes")`, capture and replay stale buttons with `.capture_button(...)`, inspect typed outgoing requests with `.expect_call::<SendMessage>(|req| ...)`, or drive live-message dialogs with `DialogDriver`. See the [Testing Guide](/relega/docs/testing/).
