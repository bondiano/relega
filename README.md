# Relega

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](LICENSE-MIT)
[![Bot API](https://img.shields.io/badge/Bot%20API-10.5-26A5E4)](codegen/telegram/api.json)
[![Docs](https://img.shields.io/badge/docs-EN%20%7C%20RU-0f766e)](https://bondiano.github.io/relega/)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](Cargo.toml)

A typed Rust framework for building stateful agents and Telegram bots — with per-key actors, compile-time DSLs, pluggable persistence, and a `#![no_std]` core.

**Bot API version:** Bot API 10.5.

Bot API 10.5 brings native LLM draft streaming (`stream_draft`, `stream_rich_draft`, and `DraftRegistry` for `StoppedMessageGeneration` cancellation), structured `RichMessage` blocks, HTML widgets, and extended `getMe` (`BotFullInfo`) — all typed and checked in CI against the vendored schema.

<p align="center">
  <img src="docs/logo.png" alt="Relega — three paper planes taking off from an electrical relay" width="240" />
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#compile-time-dsls">DSL overview</a> ·
  <a href="#multi-step-interactions">Multi-step UIs</a> ·
  <a href="docs/README.md">Documentation</a> ·
  <a href="examples/README.md">Examples</a>
</p>

## Why Relega?

Most bot libraries treat incoming updates as stateless HTTP callbacks and leave concurrency, multi-step UIs, crash recovery, and testing to ad-hoc glue. That works for a simple notifier — until a double tap creates two bookings, a stale inline button deletes the wrong record, a restart drops an in-progress form, or one slow chat stalls every other user.

Relega is built around four decisions that eliminate those failure modes by construction:

- **One actor owns each active key.** Within a `Registry`, every `(chat, user)` (or any key you choose) runs behind a bounded FIFO mailbox, processing one turn at a time while other keys run concurrently. State updates only on an explicit `Ok(Change::Set(next))`; errors never corrupt committed state.
- **Structural bot bugs fail at compile time.** Missing dependencies (`Provides<T>`), missing permissions (`Grant<T>`), overflowing 64-byte callback payloads, dangling dialog transitions, renamed persisted steps, and missing i18n placeholders fail at `cargo build` — not in production.
- **Explicit recovery ladder, no hidden magic.** Start in memory with zero database setup, then opt into versioned SQLite/PostgreSQL/Redis persistence, two-transaction durable turns (`Tx1`/`Tx2` + `Unknown` outbox reconciliation), or a live TCP+mTLS replicated cluster without rewriting your handlers.
- **One portable core across channels and targets.** `relega-core` is `#![no_std]` + `alloc` with zero Telegram or Tokio dependencies. Share the exact same state machine across Telegram, WebSockets, Discord, and ESP32, and test every conversation offline in milliseconds.

Choose Relega when your bot or agent holds real state, runs multi-step workflows, or cannot afford silent data loss; if you only need a thin one-shot HTTP wrapper, [`relega-telegram-client`](crates/telegram-client/README.md) works standalone without the rest of the framework.

## It provides

- **Full Bot API 10.5 client** — all 194 typed requests, 29 update kinds, async (`reqwest`), blocking sync (`ureq`), `!Send` local futures, custom transports, test DC routing, `ClientDefaults`, albums, bounded file downloads, inline pagination, Telegram Stars & fiat payments, paid media, and Business connections (`relega-telegram-client`, `relega-telegram-types`)
- **Per-key actor runtime & supervision** — bounded FIFO mailboxes per key (`by_chat_and_sender`, `by_chat`, `by_user`, or custom), backpressure, idle eviction, graceful shutdown, long polling, multi-bot hosting, priority `RequestQueue` (including the 1000/s `paid_broadcast` lane), checkpointed broadcasts, and persisted `Scheduler` (`relega-tokio`)
- **Declaration-order router & ergonomic `Ctx`** — composable matchers (`&`, `|`, `!`), static `allowed_updates` inference, automatic `setMyCommands` sync, lazy `Ctx` reply/edit helpers, auto callback-spinner clearing, repeating typing indicators, middleware, per-key flood control, and `!Sync` authorization proofs (`Grant<T>`) (`relega-core`, `relega`)
- **Zero-dependency compile-time DSLs** — `dialog!`, `#[derive(DialogForm)]`, `#[derive(RadioChoice)]`, `#[derive(Scene)]` / `impl_scene!`, `#[derive(BotCommands)]`, `#[derive(CallbackData)]`, `#[derive(FlowStep)]`, `text![]`, and `t!` / `t_plural!` (`relega-macros`)
- **Three layers of multi-step interactions** — in-memory short waits & scenes, crash-safe persistent flows (subflows, fork/join, dual deadlines), and single-message live `Dialog` UIs with 9 managed widgets and nested subdialogs (`relega-core`, `relega-flow`)
- **Native LLM streaming & rich messages** — Bot API 10.5 `sendMessageDraft` / `sendRichMessageDraft` with pre-mailbox cancellation via `DraftRegistry`, plus structured `RichMessage` builders and `StyledText` HTML/MarkdownV2 round-tripping
- **Pluggable storage & durable turns** — one `KeyValueStore` for versioned sessions, CAS `SharedStore`, schedules, and flows over SQLite WAL, PostgreSQL 17, or Redis/Valkey, plus two-transaction `DurableHost` and event-sourced replay (`relega-storage`, `relega-sqlite`, `relega-postgres`, `relega-redis`)
- **Webhooks, i18n, Mini Apps & metrics** — Axum 0.8 single/multi-bot webhooks with constant-time secret verification and Telegram CIDR filtering (`relega-axum`), TOML/JSON/Fluent localization (`relega-i18n`), Mini Apps & Login Widget verification (`relega-telegram-webapp`), and Prometheus metrics + Grafana dashboard
- **Offline testing toolkit** — declarative `conversation()` DSL, `click("label")`, typed `expect_call::<R>()`, stateful Telegram mock, `DialogDriver`, and `insta` frame/graph snapshots without network or Tokio (`relega-testing`)
- **Multi-channel, `no_std` ESP32 & replicated clusters** — run the same core on custom events (WebSockets, Discord), ESP32-C3/C6/Xtensa (`FlashStore` + canonical CBOR + MQTT 5 in `relega-device`), or live TCP+mTLS Paxos clusters (`relega-cluster`, `relega-cluster-net`, `#![forbid(unsafe_code)]`)

## Quick start

> New to Telegram bots? Read Telegram's official [Introduction for Developers](https://core.telegram.org/bots) and create a bot with [@BotFather](https://t.me/botfather) to get your **bot token**.

Create a project (or start from [`templates/bot`](templates/bot/README.md)) and add `relega` with the `tokio` feature:

```toml
[dependencies]
relega = { path = "../relega", features = ["tokio"] }
tokio = { version = "1", features = ["rt-multi-thread", "macros", "signal"] }
```

Replace `src/main.rs` with:

```rust
use relega::prelude::*;

#[derive(BotCommands, Debug)]
enum Cmd {
    /// Start the bot
    Start,
    /// Show help
    Help,
}

async fn on_command(cmd: Cmd, ctx: Ctx) -> BotResult {
    let reply = match cmd {
        Cmd::Start => text!["Welcome! Send me anything and I will echo it back."],
        Cmd::Help => text!["Use ", code("/start"), " or send any text."],
    };
    ctx.answer(reply).await?;
    Ok(Change::Handled)
}

async fn echo(Text(body): Text, ctx: Ctx) -> BotResult {
    ctx.answer(body).await?;
    Ok(Change::Handled)
}

#[tokio::main]
async fn main() -> Result<(), BotError> {
    // Routes evaluate strictly in declaration order: put specific commands above broad fallbacks.
    let router = Router::new()
        .on(bot_commands::<Cmd>(), on_command)
        .on(text, echo)
        .layer(default_command_usage_layer());

    // Never hardcode the token: pass it via BOT_TOKEN in the environment.
    polling_from_env(router)?
        .sync_commands()
        .run()
        .await
}
```

Export the token from BotFather and run the bot:

```sh
export BOT_TOKEN="123456:your-token-here"
cargo run
```

`polling_from_env` reads `BOT_TOKEN`, derives `allowed_updates` statically from your router, publishes `Cmd`'s doc comments via `setMyCommands`, starts one actor per `(chat, user)`, and drains gracefully on `Ctrl+C` / `SIGTERM`. For stateful sessions use `polling_from_env_with_session(router, Session::default)`, `.by_chat()`, and `.auto_answer_callbacks()`.

> **Not building a Telegram bot, or want a standalone client?** See [Portable Agents & Custom Events](docs/portable-agents.md) for WebSockets, Discord, and zero-Telegram `relega-core`, or [`relega-telegram-client`](crates/telegram-client/README.md) / [`relega-telegram-ureq`](crates/telegram-ureq/README.md) for async and blocking non-Tokio API clients.

### Webhook instead of long polling

Long polling needs no public URL, which makes it ideal for local development. In production you usually prefer a webhook so Telegram POSTs each update directly to your server. Enable `features = ["axum"]` and merge `webhook_router` into your Axum app:

```rust
use axum::Router as HttpRouter;
use relega::axum::webhook_router;
use relega::prelude::*;
use relega::runtime::{Registry, SecretToken, WebhookConfig, WebhookHandle};

let program = Bot::new(api.clone()).plugin(router);
let actors = Registry::new(program, Session::default).start()?;

let config = WebhookConfig::new("https://bot.example.com", "/telegram/webhook")
    .health_path("/healthz")
    .secret_token(SecretToken::try_new(secret)?);
let handle = WebhookHandle::new(actors.clone(), config)?;

let app = HttpRouter::new().merge(webhook_router(handle));
// serve `app` with axum::serve(...) and call `actors.shutdown(grace).await` on SIGINT/SIGTERM
```

The Axum adapter checks `X-Telegram-Bot-Api-Secret-Token` in constant time before reading body bytes, caps streaming request size (`413`), supports optional Telegram CIDR filtering (`WebhookIpFilter`), exposes `/healthz` for load balancers, and returns `503` while overloaded or draining so Telegram redelivers safely. See the [Operations Guide](docs/operations.md) and [`examples/webhook`](examples/webhook/README.md) for TLS, `setWebhook` setup, and logged durable admission.

## Compile-time DSLs

Relega includes zero-dependency procedural and declarative macros (`relega-macros` and `relega-core`) designed so you declare **what** your bot accepts and renders once — and the compiler checks routing, payload budgets, navigation targets, and translation keys at build time.

### Commands & typed callbacks

`#[derive(BotCommands)]` turns one enum into command routing, `FromStr` argument parsing, usage errors, and `setMyCommands` descriptions. `#[derive(CallbackData)]` encodes and decodes inline-keyboard payloads while enforcing Telegram's 64-byte limit:

```rust
#[derive(BotCommands, Debug)]
enum Cmd {
    /// Open main menu
    #[command(alias = "h")]
    Start,
    /// Echo the rest of the line
    #[command(rest)]
    Say(String),
}

#[derive(CallbackData, Debug, Clone)]
#[callback(prefix = "counter")]
enum CounterAction {
    Inc,
    Reset,
}
```

### Staged scenes (`#[derive(Scene)]` + `impl_scene!`)

A scene binds each state variant to the exact routes valid in that stage — with zero boilerplate match arms and full support for middleware and typed `Grant<T>` authorization:

```rust
#[derive(Scene, Default, Clone)]
enum Media {
    #[default]
    Idle,
    Upload { album: String },
}

let feature = impl_scene! {
    Media {
        Idle => {
            bot_commands::<AdminCommand>() => start_upload else ignore_args,
        },
        Upload => {
            album => save_album,
            photo => save_photo,
        },
    }
}
.authorize(media_access, no_rights);
```

For pure I/O-free state machines shared across Telegram, WebSockets, Discord, and ESP32, `scene! { ... }` compiles a synchronous `step(&self, input) -> Transition<Self, Effect>` directly.

### Linear wizards (`#[derive(DialogForm)]`)

Declare the finished Rust struct once and compile it into a validated live-message form with Back navigation and an optional confirmation step:

```rust
#[derive(DialogForm, Clone, Serialize, Deserialize)]
#[form(id = "register", env = AppDeps, confirm(step = "confirm", btn = "reg.confirm_btn"))]
pub struct Registration {
    #[step("name", ask = "reg.ask_name", err = "reg.invalid_name", parse = parse_name)]
    pub name: String,
    #[step("phone", ask = "reg.ask_phone", err = "reg.invalid_phone", parse = parse_phone)]
    pub phone: String,
    #[step("email", ask = "reg.ask_email", err = "reg.invalid_email", parse = parse_email)]
    pub email: String,
}
```

The generated typestate builder enforces `.summary(...).on_confirm(...)` before `.finish()`, verifies Telegram's 64-byte callback budget in `const` assertions, and hands `on_confirm` a **complete non-`Option` `Registration` struct**.

### Interactive live-message screens (`dialog!`)

For screen-like Telegram UIs (menus, settings panels, booking wizards, paginated catalogs), `dialog!` compiles prompts, windows, managed widgets, media transitions, and nested subdialogs into one single-message dialog whose buttons carry automatic base36 `@<rev>` stale-click fencing:

```rust
dialog! {
    pub fn booking_dialog(env: RestaurantDeps, api: DynClient, err: RestaurantError) -> BookingState (
        id = "booking",
        spec = Booking,
        step = pub enum BookStep,
        initial = Date,
        ttl = 600s,
        subs = { Address => address_subdialog() },
        on_done = notify_booking_confirmed,
    ) {
        prompt Date("date") {
            ask: "booking.ask_date",
            err: "booking.invalid_date",
            parse: |raw| CalendarDate::parse_iso(raw.trim()).map(CalendarDate::to_iso),
            bind: state.date,
            next: Time,
        }

        window Time("time") {
            back;
            text: "booking.ask_time", args(date);
            widget paged_select("slot", page = 6, cols = 2) {
                items: |_| TIME_SLOTS.iter().map(|&s| SelectItem::new(s, s)).collect(),
                bind: state.time_slot,
                next: Guests,
            };
        }

        window Guests("guests") {
            text: "booking.ask_guests";
            buttons: [goto("booking.continue" as "next" => Confirm), back];
            widget counter("n", 1..=12, step = 1, bind = state.guests);
        }

        window Confirm("confirm") {
            view: render_booking_confirm_ui;
            on book => confirm_booking;
            on_sub sync Address => |st, addr| {
                st.delivery_address = Some(format!("{}, {}", addr.city, addr.street));
                Nav::stay()
            };
        }
    }
}
```

At compile time, `dialog!` checks scoped navigation (`Nav<Step, Sub>` — impossible to jump to an undeclared step or unattached subdialog), generates typed per-window action enums (flagging unrendered `on` handlers via `dead_code`), verifies every 64-byte callback and nested subdialog budget via `const` assertions, and keeps `view:` strictly pure for `insta` snapshots and DOT/Mermaid graph export.

Relega also provides `text!["Hello, ", bold(name)]` for nested UTF-16-safe rich formatting and `t!(scope, "welcome.greeting", name = user)` / `t_plural!` for compile-time-checked localization against TOML, JSON, or Fluent `.ftl` files. See the full **[DSL Guide](docs/dsl.md)**.

## Architecture

Starting a `Registry` creates one supervised task and bounded FIFO mailbox per active key:

```text
Ingress (Polling / Axum Webhook / WebSocket / Discord / Custom Events)
└── Registry (global concurrency cap, actor cap, idle eviction)
    ├── Actor {chat1:user1}  ← bounded FIFO mailbox, owns Session + WaitSlot
    ├── Actor {chat2:user2}  ← bounded FIFO mailbox, runs concurrently
    └── ...
        └── shared immutable Bot<S, E, D, M> (Router / Scene / Flow / Dialog plugins)
```

- **Key ownership** — by default, `by_chat_and_sender` isolates every member in a group chat so one slow user never blocks another. Switch to `by_chat`, `by_user`, or any `fn(&M) -> Option<K>` selector; reply targeting (`ChatTarget`, including forum topics) stays independent of the session key.
- **Explicit state commits** — an actor replaces its state only on `Ok(Change::Set(next))`. Panics, timeouts, and handler errors leave committed state intact.
- **Graceful shutdown** — `actors.shutdown(grace).await` stops new admissions, switches `/healthz` to `503`, and drains in-flight turns within the deadline.
- **Scale without rewriting handlers** — swap the in-memory `Registry` host for two-transaction SQLite/PostgreSQL durable hosts (`SqliteDurableHost` / `PostgresDurableHost`), a `#![no_std]` ESP32 firmware loop, or a live TCP+mTLS replicated Paxos cluster (`relega-cluster-net`).

See [Architecture](docs/architecture.md), [Portable Agents](docs/portable-agents.md), [Embedded & ESP32](docs/esp32.md), and [Distributed Clusters](docs/cluster.md).

## Multi-step interactions

Three layers, from "ask one follow-up question" to "a screen-like interactive UI":

| | Short waits & Scenes (`relega-core`) | Persistent Flows (`relega-flow`) | Live-message Dialogs (`relega-flow` `dialog`) |
| --- | --- | --- | --- |
| **What it is** | nonblocking `WaitHandle` or staged `#[derive(Scene)]` | a persistent, versioned state machine (`#[derive(FlowStep)]`) | a screen graph (`dialog!` / `#[derive(DialogForm)]`) compiled into a flow |
| **UI model** | bot sends messages | you send and edit them yourself | one live message, auto edit-or-send + text ↔ media transitions |
| **Survives a restart** | scenes: if session is persisted; `WaitHandle`: RAM only | yes (SQLite, PostgreSQL, Redis/Valkey) | yes (via flow storage) |
| **Back navigation** | manual | manual | built in |
| **Callback data** | `#[derive(CallbackData)]` / `CallbackCodec` | manual | generated, const-checked (64 bytes), `@<rev>` fenced |
| **Reusable widgets** | no | no | 9 widgets (`pager`, `select`, `radio`, `multiselect`, `paged_select`, `list_group`, `counter`, `calendar`, custom) |
| **Composition** | nested routers / plugins | subflows, sequential & fork/join | nested subdialogs with typed return values |
| **Reach for it when** | quick follow-ups, confirmations, or cross-channel scenes | branchy durable business processes with custom messages | screen-like UIs: settings, booking wizards, paginated catalogs |

```rust
// Short wait: arm a nonblocking continuation for the next message.
ctx.wait().arm(wait_text().then(|name, next_ctx| async move { /* ... */ }));

// Persistent flow: refactor-safe #[step("ask_name")] parked in storage.
Flow::builder("checkout", Step::AskName).step(Step::AskName, |ctx, inst| /* ... */);

// Live-message dialog: declarative window with managed widgets & scoped Nav.
window Guests("guests") { widget counter("n", 1..=12, step = 1, bind = state.guests); }
```

### Who gets the update

Each incoming update is evaluated in one deterministic order:

1. **An armed short wait (`WaitHandle`)** on the actor. Checked before routing. By default (`telegram_wait_bypass`), fresh slash commands, `shipping_query`, and `pre_checkout_query` bypass the wait and reach the router while the wait stays armed — so `/cancel` works mid-prompt and payment pre-checkout queries never time out.
2. **The `Bot` / `Router` pipeline in declaration order.** First matching route or plugin wins — declare specific commands and exact text rules above catch-all `text` fallbacks.
3. **Persistent flows & dialogs (`FlowPlugin` / `FlowRegistryPlugin`).** Mounted as normal plugins in your `Bot` pipeline; place them after global escape commands (like `/cancel`) so explicit commands still win over a parked step.

See [Telegram Bot Guide](docs/telegram-guide.md) and [`crates/flow/README.md`](crates/flow/README.md).

## Persisting state

One [`KeyValueStore`](crates/storage/README.md) backs versioned sessions, shared counters (`SharedStore`), persistent flows/dialogs, and background schedules. Pick a backend, wire it once, and every subsystem shares it:

```rust
use relega_sqlite::SqliteStore;
use relega_storage::{SessionScope, SharedStore, VersionedSessionStore};

let store = SqliteStore::open("bot.sqlite")?;
let sessions = VersionedSessionStore::new(
    store.clone(),
    SessionScope::new("my-bot", "session"),
    MySessionCodec, // versioned schema with safe v0 -> v1 migration
);
let shared = SharedStore::new(store.clone()); // atomic CAS chat/user/global counters
```

| Backend | Crate | Reach for it when |
| --- | --- | --- |
| **none (default)** | — | bot is stateless, or state may be discarded on process restart |
| **`MemoryStore`** | `relega-storage` | deterministic unit/integration tests with `ManualClock` and fault injection |
| **SQLite WAL** | [`relega-sqlite`](crates/sqlite/README.md) | single host, state must survive restarts (`PRAGMA synchronous = FULL`, single file, zero external services) |
| **PostgreSQL 17** | [`relega-postgres`](crates/postgres/README.md) | multiple workers sharing Postgres with transactional CAS and `OwnerEpoch` fencing |
| **Redis / Valkey** | [`relega-redis`](crates/redis/README.md) | shared high-write-rate KV, sessions, schedules, and flows (atomic Lua 5.1 CAS + `PX` TTL) |
| **Device flash** | [`relega-device`](crates/device/README.md) | `#![no_std]` ESP32 two-slot CRC32 flash recovery + Sans-I/O MQTT 5 |
| **Replicated cluster** | [`relega-cluster-net`](crates/cluster-net/README.md) | multi-node TCP+mTLS Paxos quorum with `fsync` disks, live handoff, and Joint Consensus |

**Direct KV vs. crash-safe durable turns:** `KeyValueStore` persists state across restarts; when an acknowledged update itself must never be lost mid-turn, opt into the two-transaction `DurableHost` (`SqliteDurableHost` / `PostgresDurableHost`) or `ClusterNode`. See [Storage & Persistence](docs/storage.md) and [Messaging & Recovery](docs/messaging.md).

## Dependency injection

Shared services — a database pool, HTTP client, or i18n catalog — are injected statically through `Provides<T>` and extracted with `Res<T>`. Missing services fail at compile time rather than panicking at runtime:

```rust
#[derive(Clone)]
struct Deps {
    api: Telegram,
    db: DbPool,
}

impl Provides<Telegram> for Deps {
    fn provide(&self) -> &Telegram { &self.api }
}
impl Provides<DbPool> for Deps {
    fn provide(&self) -> &DbPool { &self.db }
}

async fn my_bookings(Res(db): Res<DbPool>, ctx: Ctx) -> BotResult {
    let Some(user_id) = ctx.sender_id() else {
        return Ok(Change::Pass);
    };
    let list = db.list_bookings(user_id).await?;
    ctx.answer(format_bookings(&list)).await?;
    Ok(Change::Handled)
}
```

Single-turn facts (active locale, route metadata, callback-answer state) live in `TurnScope` and drop automatically at turn end. Authorization guards (`.authorize(check, on_deny)`) mint a `!Sync`, `!Clone` `Grant<T>` proof so attempting to stash an authorization proof inside a session fails to compile.

## Testing

[`relega-testing`](crates/testing/README.md) runs your exact production `Bot`, `Router`, and `session_key` function offline — no real Telegram API calls, no sockets, and no Tokio required:

```rust
use relega_testing::conversation;

#[test]
fn admin_upload_flow() {
    conversation()
        .as_user(1)
        .send("/media Summer")
        .expect_reply_containing("Summer")
        .send_photo()
        .expect_reply("Photo saved")
        .expect_state(|s| matches!(s, Media::Idle))
        .run(admin_bot, Media::default);
}
```

Click inline buttons by label (`.click("Yes")`), capture and replay stale buttons (`.capture_button(...)`), assert typed outbound requests (`.expect_call::<SendMessage>(|req| ...)`), test edit/delete edge cases against `stateful_telegram()`, or snapshot rendered live-message dialogs and Mermaid graphs with `DialogDriver` + `insta`. See the [Testing Guide](docs/testing.md).

## Ecosystem

Relega is a strictly layered Rust workspace enforced by `cargo relega graph`. Pick the facade features you need, or depend on neutral crates directly without pulling Telegram or Tokio:

| Crate | Purpose |
| --- | --- |
| [`relega`](src/lib.rs) | Umbrella facade (`prelude`, `Ctx`, `Router`, `Scene`, `BotCommands`, `CallbackData`, `reqwest` & `flow` by default; `tokio`, `axum`, `dialog`, `i18n`, `fluent`, `webapp`, `ureq`, `metrics`, `storage`, `regex` opt-in) |
| [`relega-telegram-types`](crates/telegram-types/README.md) · [`relega-telegram-client`](crates/telegram-client/README.md) | Generated Bot API 10.5 types (`no_std + alloc`) and transport-independent client (all 194 requests, streaming drafts, rich messages, payments, inline, retries) |
| [`relega-telegram-reqwest`](crates/telegram-reqwest/README.md) · [`relega-telegram-ureq`](crates/telegram-ureq/README.md) | Async (Tokio) and blocking sync (no-Tokio) HTTP adapters sharing [`relega-telegram-http`](crates/telegram-http/README.md) |
| [`relega-core`](crates/core/README.md) · [`relega-macros`](crates/macros/README.md) | `#![no_std]` actor/aggregate/router/scene core and zero-dependency proc-macros |
| [`relega-tokio`](crates/tokio/README.md) · [`relega-axum`](crates/axum/README.md) | Per-key actor registry, long polling, multi-bot, priority outbound queue, broadcasts, scheduler, and Axum 0.8 webhook adapter |
| [`relega-flow`](crates/flow/README.md) | Persistent multi-step flows and live-message `Dialog` engine (`dialog!`, `#[derive(DialogForm)]`, 9 widgets, nested subdialogs) |
| [`relega-storage`](crates/storage/README.md) · [`relega-sqlite`](crates/sqlite/README.md) · [`relega-postgres`](crates/postgres/README.md) · [`relega-redis`](crates/redis/README.md) | Portable KV, versioned sessions, `SharedStore`, two-transaction `DurableHost`, event sourcing, and database drivers |
| [`relega-i18n`](crates/i18n/README.md) · [`relega-telegram-webapp`](crates/telegram-webapp/README.md) | Compile-time-checked TOML/JSON/Fluent localization and Telegram Mini Apps / Login Widget cryptographic verification |
| [`relega-testing`](crates/testing/README.md) | Offline `conversation()` DSL, `stateful_telegram()`, concurrent `rig`, and `DialogDriver` snapshots |
| [`relega-device`](crates/device/README.md) · [`relega-cluster`](crates/cluster/README.md) · [`relega-cluster-net`](crates/cluster-net/README.md) · [`relega-cluster-telegram`](crates/cluster-telegram/README.md) | `#![no_std]` ESP32 `FlashStore` + MQTT 5, Sans-I/O Paxos core, live TCP+mTLS cluster, and cluster Telegram bridge |

See [Workspace Layout & Boundaries](docs/dx.md#workspace-layout) for the complete workspace crate matrix and dependency rules.

## How Relega compares

Relega brings the router, filter, FSM, and declarative-dialog ergonomics of [aiogram](https://docs.aiogram.dev/) and [Telega](https://github.com/bondiano/telega-gleam) to Rust's static type system — with per-key actors, compile-time DSLs, and an explicit durability ladder up to `no_std` and replicated clusters.

| | Relega (Rust) | [teloxide](https://github.com/teloxide/teloxide) (Rust) | [telers](https://github.com/Desiders/telers) (Rust) | [aiogram](https://docs.aiogram.dev/) (Python) | [Telega](https://github.com/bondiano/telega-gleam) (Gleam) |
| --- | --- | --- | --- | --- | --- |
| **Bot API & types** | Bot API 10.5, generated & CI-checked | 9.1 (0.17 release) | 10.5 (beta) | full, runtime (pydantic) | 10.4, generated & CI-checked |
| **DI & routing safety** | compile-time (`Provides<T>`, `Grant<T>`) | runtime `dptree` check at startup | extractors | runtime | static (typed `Context`) |
| **Concurrency** | bounded FIFO actor per key | keyed queue (chat-keyed dialogue) | spawned tasks + optional isolation | asyncio tasks | OTP supervised actor per chat |
| **Declarative live UIs** | built in (`dialog!`, `DialogForm`, 9 widgets) | manual / external | manual | separate `aiogram-dialog` | built in (`telega/dialog`) |
| **Crash recovery** | SQLite/Postgres `DurableHost`, Redis, TCP+mTLS Paxos | dialogue storage | FSM storage | FSM storage | pluggable KV storage |
| **Non-Telegram / `no_std`** | yes (`relega-core`, WebSockets, Discord, ESP32) | Telegram + Tokio | Telegram + Tokio | Telegram + asyncio | Telegram + BEAM |
| **Ecosystem size** | young | large (Rust) | growing (Rust) | large | small and young |

See the [Rust Telegram Bot Libraries survey](docs/rust-telegram-bots.md) and migration guides from [teloxide](docs/migration-from-teloxide.md), [aiogram v3](docs/migration-from-aiogram.md), and [Telega](docs/migration-from-telega.md).

## Examples

Every example runs locally without an external token or database (see the full [Examples catalog](examples/README.md)):

**Telegram bots**
1. [`templates/bot`](templates/bot/README.md) — Minimal production starter (`BotCommands`, `CallbackData`, `Ctx`, `text![]`, `polling_from_env`)
2. [`echo`](crates/tokio/examples/echo/main.rs) — Long polling with graceful shutdown sharing one `app(api)` between tests and runtime
3. [`admin_feature`](examples/admin_feature/admin.rs) — Pluggable admin module with `#[derive(Scene)]`, `impl_scene!`, `Grant<MediaAdmin>`, and middleware
4. [`group`](examples/group/README.md) — Personal, group, and global SQLite counters + persisted `/remind` jobs across restarts
5. [`webhook`](examples/webhook/README.md) — Embedding `relega::axum::webhook_router` alongside existing Axum routes + `/healthz`
6. [`restaurant`](examples/restaurant/README.md) — Bella Vista booking bot with `dialog!`, `DialogForm`, `RadioChoice`, RU/EN i18n, snapshots, and SQLite crash recovery
7. [`store`](examples/store/README.md) — Deep links, inline pagination, Telegram Stars & fiat payments, priority pre-checkout, paid media, and idempotent fulfillment
8. [`esp32.rs`](examples/esp32.rs) — `#![no_std]` Telegram `/status` bot cross-compiled for ESP32-C3, ESP32-C6, and Classic ESP32

**Multi-channel & portable agents (zero Telegram)**
9. [`webchat`](examples/webchat/README.md) — Local WebSocket chat sharing `Profile::step` across reconnects
10. [`webrooms`](examples/webrooms/README.md) — Authenticated multi-user rooms with resumable cursors, SQLite WAL, and live 3-voter cluster handoff
11. [`discord`](examples/discord/README.md) — Standalone Discord adapter (`twilight` 0.18) with optional SQLite `Unknown` outbox
12. [`room`](examples/room/README.md) — `#![no_std]` aggregate, ESP32 device entry point, CBOR wire fixtures, and cluster replication test

## Documentation

All guides, architecture references, migration docs, ADRs, and diagrams live in the **[Documentation Hub (`docs/README.md`)](docs/README.md)** (Russian edition: [`docs/ru/README.md`](docs/ru/README.md)) and publish to GitHub Pages as a bilingual searchable book ([English](https://bondiano.github.io/relega/) · [Русский](https://bondiano.github.io/relega/ru/)) via `cargo relega book` (`just book-serve` for live local preview):

- [Bot API 10.5](docs/bot-api-10.5.md) · [Compile-time DSLs](docs/dsl.md) · [Router & Commands](docs/router.md) · [Client & Transports](docs/client.md) · [Replies, Formatting & Streaming](docs/replies.md)
- [Short Waits & Scenes](docs/scenes.md) · [Persistent Flows](docs/flows.md) · [Live-Message Dialogs](docs/dialogs.md) · [Dependency Injection](docs/dependency-injection.md)
- [Storage & Persistence](docs/storage.md) · [Telegram Ecosystem & Intake](docs/telegram-guide.md) · [Testing Guide](docs/testing.md) · [Operations Guide](docs/operations.md)
- [Portable Agents (No Telegram)](docs/portable-agents.md) · [Architecture](docs/architecture.md) · [Messaging & Recovery](docs/messaging.md) · [Distributed Clusters](docs/cluster.md) · [Embedded & ESP32](docs/esp32.md)
- [Development & Quality Gates](docs/dx.md) · [LLM Coding Guide](docs/llm-guide.md) ([`llms.txt`](llms.txt))

## Development

Requires Rust (`rust-toolchain.toml` pins the exact channel).

```sh
cargo relega check       # static gates, workspace tests, opt-in feature suites, strict rustdoc
cargo relega test        # run all workspace tests (or pass: agents, cluster, client, runtime, testing, backends)
cargo relega lint        # graph, api-check, codegen --check, style, fmt, clippy, machete, cargo-deny
cargo relega doc         # build workspace + isolated minimal-feature rustdoc with -D warnings
cargo relega book        # build generated mdBook documentation site into target/book (--serve for live reload)
```

See [Development & Workspace Layout](docs/dx.md) for all `cargo relega` commands, quality gates, and ESP32 cross-compilation.

Relega is named after the electrical relay in its logo.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
