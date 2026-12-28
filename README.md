# Relega

<p align="center">
  <img src="docs/logo.png" alt="Three paper planes taking off from an electrical relay" width="240">
</p>

**Relega is a typed Rust framework for building stateful agents.** You define the events, the state and the key that identifies an agent. Within a registry, one actor owns each active key and processes its events in order. Actors with different keys can run concurrently.

[Run a web chat](#run-an-agent-locally) · [Telegram](#telegram-bot-api) · [ESP32](#building-for-esp32) · [Messaging and recovery](docs/messaging.md) · [Roadmap](docs/roadmap.md) · [All guides](#documentation)

## What can I use now?

| Goal | Start here | Current boundary |
| --- | --- | --- |
| Handle your own events | [Portable core](crates/core/README.md) (`MSG1`, `CBOR`, `D1`) and optional [Tokio registry](crates/tokio/README.md#application-events) | One turn at a time per active key in one registry. Direct registry queues live in memory; opt-in durable hosts persist turns across restarts |
| Run a bot across channels | [WebSocket chat](examples/webchat/README.md), [authenticated WebRooms (`A3`/`A4`)](examples/webrooms/README.md), [Discord (`A5`)](examples/discord/README.md), [Telegram polling](crates/tokio/README.md#running), or [Axum webhooks (`R4`)](examples/webhook/README.md) | WebChat, WebRooms, Discord, and Telegram share the same [`Profile::step`](examples/shared/profile.rs) scene. Discord is verified offline (pending opt-in live token smoke run). All 11 Telegram parity examples (`00`–`10`) pass offline, including [admin](examples/admin_feature/admin.rs), [group (`M3`)](examples/group/README.md), [webhook (`R4`)](examples/webhook/README.md), [restaurant (`M4`)](examples/restaurant/README.md), and [store (`E1`/`E2`)](examples/store/README.md) |
| Persist turns, schedules, and dialogs | [SQLite durable host (`S1`–`S4`/`S7`–`S8`)](crates/sqlite/README.md), [PostgreSQL / Redis / Valkey (`S5`)](crates/postgres/README.md), and [persistent flows & dialogs (`D2`–`D5`)](crates/flow/README.md) | SQLite WAL (`synchronous=FULL`) and PostgreSQL 17 pass real OS child-process crash matrices (`S7`/`S8.3`, `MSG2`/`MSG3`/`MSG5`, `M3`, `M4`); PostgreSQL 17, Redis 7.4, and Valkey 8 verify `S1`–`S5` + `D2` Flow recovery in CI (`cargo relega test backends`) |
| Count arrivals without a server | [Room and device inputs](examples/room/README.md) and [`relega-device`](crates/device/README.md) (`FlashStore` + MQTT 5 QoS 1) | Aggregate, CBOR (`RLCB`), `FlashStore`, and MQTT 5 pass host tests and cross-compile for ESP32-C3/C6/Xtensa. Physical board power-loss runs (`H1`–`H5`) remain open |
| Run a replicated cluster | [Sans-I/O cluster simulator](crates/cluster/README.md), [live TCP+mTLS cluster (`S6`/`R5`/`R6`/`DM4`)](crates/cluster-net/src/lib.rs), and [cluster Telegram ingress](crates/cluster-telegram/README.md) | Three-voter TCP+mTLS clusters on real `fsync` disks, SWIM/HRW placement, Joint Consensus `Reconfigure` (`3->3`/`3->5`/`5->3`), chunked `InstallSnapshot`, opt-in `AutoMigrationController`, plus TLC (>105M states), 64-seed DST, BFS, and Jepsen linearizability |

**Direct actors vs. durable and replicated hosts.** Direct in-memory actors in `Registry` do not persist queues or replay lost inputs on process exit. For crash recovery across restarts, opt into the two-transaction durable hosts (`SqliteDurableHost` / `PostgresDurableHost`, implementing [`S7`/`MSG2`/`MSG3`/`MSG5`/`S8`](docs/messaging.md)) or the live TCP+mTLS replicated log (`relega-cluster-net`, implementing [`S6`/`R5`/`R6`/`DM4`](docs/roadmap/cluster.md)).

## Run an agent locally

From the repository root, start the WebSocket example with the [pinned Rust toolchain](rust-toolchain.toml).

```sh
cargo run --locked -p relega-webchat
```

Open [the local client](http://127.0.0.1:3000/). No token or database is required.

1. Send `/name`, enter `Anya` and wait for confirmation. Click **Reconnect** and reply `yes`. Send `/name` again to see the saved name.
2. Send `/visit` twice. Reconnect and send it once more. The count reaches 3. **New chat** starts a separate room whose first visit counts as 1.
3. Restart the server and reuse the conversation ID. The live actor is gone. This is the difference between reconnecting and [recovering state](docs/messaging.md#recovery).

This excerpt from the [Axum server](examples/webchat/src/main.rs) uses the conversation ID to select the actor. Each input carries its own reply channel.

```rust
let program = Bot::new(()).plugin(RoomBot);
let actors = Registry::keyed(program, Session::default, |input: &Input| {
    Some(Address {
        namespace: 1,
        id: input.session.clone(),
    })
})
.max_actors(256)
.start()?;
```

The [WebSocket example](examples/webchat/README.md) trusts client-supplied IDs. Keep it on loopback. The default idle timeout is 30 minutes. Each submitted line is a new event, including a manual retry after a lost reply. See the [reconnect and isolation tests](examples/webchat/src/tests.rs).

## Build with your own events

- **Define the behavior.** [`relega-core`](crates/core/README.md) provides `Actor<S, M>` for state `S` and event type `M`. The [counter example](crates/core/tests/agents.rs) handles writes and expiration with no network or runtime.
- **Choose a key.** [`relega-tokio`](crates/tokio/README.md#application-events) adds a bounded queue per key. The [stream example](crates/tokio/tests/events.rs) groups events by stream ID and returns rejected events to the caller.
- **Connect a channel.** The [WebSocket example](examples/webchat/src/main.rs) and [Telegram registration test](tests/scenes.rs) share the same [state transitions](examples/shared/profile.rs). Each adapter chooses how to deliver a reply.

For a sibling project that uses the core and queued execution without Telegram, use these dependencies. A direct actor needs only the first line under `[dependencies]`.

```toml
[dependencies]
relega-core = { path = "../relega/crates/core", default-features = false }
relega-tokio = { path = "../relega/crates/tokio", default-features = false }
tokio = { version = "1", features = ["rt", "macros"] }
```

The root `relega` facade keeps Telegram bindings even when its default HTTP transport is disabled. Existing Telegram programs can keep `Bot<S, E, D>`, `ChatActor<S>` and `Registry::new`. A portable program supplies its own event type `M` and can choose a key with `Registry::keyed`. See [the adapter boundary](docs/architecture.md#channel-adapters).

## Test an owner change

The [room agent](examples/room/README.md) counts visitors. The same [aggregate](crates/core/src/domain.rs) handles a `Visit` command and applies a `Visited` event on a device, in the WebSocket example and in the cluster simulator.

The [replication test](examples/room/tests/replication.rs) submits `Visit(3)`, hands the room to a second worker and submits `Visit(2)`. It retries both commands and restarts a replica. The local counter and all three simulated replicas must agree on five visitors.

```sh
cargo test --locked -p relega-room --test replication
```

The [sensor test](examples/room/tests/portable.rs) demonstrates the smallest retry contract. An identical retry of command 42 returns `Duplicate`. Changing its count returns `Conflict`. Command 43 returns `Pending` until the fact from 42 is acknowledged. A reset loses the receipt. In the simulator, a successor can acknowledge the first pending intent after a handoff. Neither test sends an event to a real receiver.

For decisions about retries and storage, start with [what success proves](docs/messaging.md), [delivery policies](docs/messaging.md#delivery) and [storage choices](docs/roadmap/storage.md#backends).

## Telegram Bot API

**Bot API version:** Bot API 10.5. Data models, **all 194 typed requests**, their response types, the idempotency table, and parsing for all 29 update kinds are generated from the [spec](codegen/api.json).

The [standalone client](crates/client/README.md) works with an application-supplied transport. It provides synchronous calls, `!Send` local futures, and async `Execute<R>`. In the facade's default build, the [HTTP transport](crates/reqwest/README.md) uses reqwest and Tokio, and [`relega-flow`](crates/flow/README.md) provides persistent multi-step flows. Optional features enable live-message dialogs (`dialog`), [localization](crates/i18n/README.md) (`i18n`), [Mini Apps verification](crates/webapp/README.md) (`webapp`), [Tokio actors and polling](crates/tokio/README.md) (`tokio`), [Axum webhooks](crates/axum/README.md) (`axum`), synchronous HTTP (`ureq`), and regex matchers (`regex`). [Retry rules](crates/client/README.md#retry) and the [outgoing request queue](crates/client/README.md#outbound) apply to client calls and are process-local; durable command turns use `SqliteDurableHost` or `PostgresDurableHost`.

The [Telegram release plan](docs/roadmap/releases.md) and [porting matrix](docs/roadmap/parity.md) track compatibility with [`telega-gleam`](https://github.com/bondiano/telega-gleam), the inspiration for Relega's bot API.

### Standalone client

```rust
use relega::client::{Execute, model::Message, requests::SendMessage};
use std::{env, error::Error};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let api = relega::telegram(env::var("BOT_TOKEN")?)?;
    let sent = greet(&api, env::var("CHAT_ID")?.parse()?).await?;
    println!("Sent message {}", sent.message_id);
    Ok(())
}

async fn greet<A: Execute<SendMessage>>(api: &A, chat: i64) -> Result<Message, A::Error> {
    api.execute(SendMessage::new(chat, "Hello").disable_notification(true)).await
}
```

This example requires `tokio` with the `rt` and `macros` features in your application. The [framework-free version](crates/reqwest/examples/send_message.rs) uses only `relega-reqwest` and Tokio. To bring your own transport, depend on `relega` with `default-features = false` or on `relega-client` directly. Both compile without reqwest or Tokio.

In a test, implementing `Execute<SendMessage>` alone is enough. The real `Client<T>` has a single `Execute<R>` implementation for every request. See the [client README](crates/client/README.md) and the [checks against Telega fixtures](crates/client/tests/telega_api.rs) for details and examples.

#### Synchronous client without Tokio

For a CLI utility, depend on [`relega-ureq`](crates/ureq/README.md) directly or enable the facade's `ureq` feature. Here is the configuration for a sibling project.

```toml
[dependencies]
relega = { path = "../relega", default-features = false, features = ["ureq"] }
```

```rust
use relega::{client::requests::GetMe, telegram_sync};
use std::{env, error::Error};

fn main() -> Result<(), Box<dyn Error>> {
    let api = telegram_sync(env::var("BOT_TOKEN")?)?;
    let me = api.execute_sync(GetMe::new())?;
    println!("{}", me.first_name);
    Ok(())
}
```

`execute_sync` blocks the calling thread until a response arrives. Both transports support JSON, memory/disk/stream multipart uploads, albums, and bounded file downloads. For [Tokio actors](crates/tokio/README.md), use the async client. See [HTTP adapter choices and trade-offs](docs/decisions/accepted/architecture/http-transports.md).

### Long-polling bot

Enable `relega` with `features = ["tokio"]`. Handlers are assembled in `app(api)`, and `Session::default` creates each initial session. Program, client, and state types are inferred at startup.

```rust
use relega::runtime::{Polling, Registry};

let api = relega::telegram(std::env::var("BOT_TOKEN")?)?;
let actors = Registry::new(app(api.clone()), Session::default).start()?;
let mut running = Polling::new(api, actors).start()?;
running.wait().await?;
```

By default, each member of a group chat gets their own queue. For a shared chat-wide dialog, pass `.session_key(relega::session::by_chat)` to both `Registry` and `conversation()`. The [echo example](crates/tokio/examples/echo/main.rs) shows graceful shutdown on Ctrl+C. **`Polling::new` deletes the bot's webhook on startup** while keeping pending updates by default. Queues and sessions live in process memory. See [acknowledgement and error-handling rules](crates/tokio/README.md#what-polling-acknowledges).

### Bot example with permissions and a scene

[`admin_feature`](examples/admin_feature/admin.rs) groups message handlers into a single `Plugin`. The application declares steps with `#[derive(Scene)]` and binds each step to routes with `impl_scene!`. Both branches share a common access check and middleware.

```rust
let bot = Bot::new(services)
    .plugin(admin_feature())
    .plugin(Router::new().on(text, echo));
```

Run `cargo run --locked --example admin_feature`. The [example](examples/admin_feature/main.rs) prints transitions, permission-service calls, and replies for three users. It runs locally with no token or network, demonstrating delete confirmation, upload cancellation, access denial, and fallthrough to the next plugin.

For pure transition logic, see the [registration example](tests/scenes.rs) with `Profile::step`, input validation, and a mock client.

### Testing dialogs

[`relega-testing`](crates/testing/README.md) ports the `send → expect → run` chain from Telega. In the [end-to-end test](tests/dsl/conversation.rs), the bot uses the same routes and services as the example, while the Telegram transport records JSON locally.

```rust
conversation()
    .as_user(1)
    .send("/media Summer")
    .expect_reply_containing("Summer")
    .send_photo()
    .expect_reply("Photo saved")
    .expect_state(|s| matches!(s, Media::Idle))
    .run(admin_bot, Media::default);
```

## Building for ESP32

[Why we use `no_std` and `alloc`](docs/decisions/accepted/architecture/esp32.md) · [Plan for running a bot on hardware](docs/roadmap/esp32.md)

The [portable device example](examples/room/examples/device.rs) uses the same `RoomBot` as the web service. Supply decoded text and a bounded reply queue in firmware. This build needs `no_std` with `alloc` and has no Telegram, Tokio or HTTP dependency. The board supplies its network stack and executor. Use [the room guide](examples/room/README.md) for a synchronous sensor input.

Choose which system owns each address. A standalone board can decide locally. An edge device can queue facts for a server. A remote device can submit commands to a server-owned room. The [device roadmap](docs/roadmap/esp32.md#roles) separates cross-compilation from tests on a board. Two-slot CRC32 flash recovery (`FlashStore`), bounded CBOR (`RLCB`), and the `#![no_std]` Sans-I/O MQTT 5 QoS 1 engine are host-verified in [`relega-device`](crates/device/README.md) and cross-compile for ESP32-C3, ESP32-C6, and Classic ESP32 in CI; physical board runs (`H1`–`H5`) remain open.

For Telegram, the facade builds with default features disabled. Models, the client, `Bot`, `Router`, scenes, and `ChatActor` are all available. The [example](examples/esp32.rs) replies to `/status` only in a configured chat. Commands run from the repository root build the library and example in release mode. The firmware image itself is built in the board project.

**Classic ESP32** requires the [Espressif compiler](https://docs.espressif.com/projects/rust/book/getting-started/toolchain.html#xtensa-devices). On Linux and macOS, install it once, then source the environment in each new terminal.

```sh
cargo install espup --locked --version 0.19.0
espup install --targets esp32 --toolchain-version 1.100.0.0 --skip-version-parse
. "$HOME/export-esp.sh"
cargo +esp esp32
cargo +esp room-esp32
```

**ESP32-C3 and ESP32-C6** use the Rust toolchain from `rust-toolchain.toml`. Pick the command for your board.

```sh
rustup target add riscv32imc-unknown-none-elf riscv32imac-unknown-none-elf
cargo esp32c3
cargo esp32c6
cargo room-c3
cargo room-c6
```

For the Telegram example, depend on `relega` with `default-features = false`. If both projects live side by side, use this firmware dependency.

```toml
[dependencies]
relega = { path = "../relega", default-features = false }
```

The firmware initializes a [global allocator](https://docs.espressif.com/projects/rust/book/application-development/alloc.html), sets up networking, and passes its own HTTPS transport to `Client::new`. The example needs a `Transport` and an async executor. For standalone calls without an executor, use [`SyncTransport` and `execute_sync`](crates/client/README.md#choosing-an-execution-mode). The client buffers the response body in memory, so start polling with `GetUpdates::new().limit(1)`.

The C3 CPU lacks atomic operations needed for `Arc`. When a route matches, the router clones the handler, middleware, and access-check functions, so they must implement `Clone`. On classic ESP32, keep `Arc` in internal RAM due to [PSRAM atomic restrictions](https://docs.espressif.com/projects/rust/book/application-development/alloc.html#psram).

## Verification

Requires Rust (toolchain version and components are pinned in [rust-toolchain.toml](rust-toolchain.toml)). A full `lint` run also needs `cargo-machete` and `cargo-deny` (`just` and `cargo-nextest` are optional).

```sh
cargo relega test agents    # portable events, CBOR, device, room, simulator, webchat/webrooms, Discord, and Telegram scenes
cargo relega test cluster   # simulator, 64-seed DST/BFS, live TCP+mTLS cluster-net, cluster-telegram, and Jepsen linearizability
cargo relega test client    # contract for all requests and transport tests without network
cargo relega test http      # reqwest, ureq, shared HTTP rules, and local test server
cargo relega test runtime   # registry, queues, polling, supervision, D1 waits, P3/P4/P7, and C6 queue/broadcast
cargo relega test testing   # testing DSL, T3 56-snapshot suite, P1–P6/E5 tests, rig, and admin/registration scenarios
cargo relega test consumer  # 5 standalone external consumers (echo, client, minimal-bot, adapters-bot, mixed-consumer) on Bot API 10.5
cargo relega test backends  # live Docker/CI PostgreSQL 17, Redis 7.4, and Valkey 8 S5 + D2 Flow + PostgreSQL S7/S8 suites
cargo relega tla            # TLC formal model checking (>105M states across specs/tla/)
cargo relega bench          # release-mode post-R6 actor load, 100k-key T2 scale, isolation, and auto-migration benchmarks
cargo relega check          # all static gates + workspace tests + opt-in feature suites + strict rustdoc (-D warnings)
cargo relega lint           # graph, api-check, codegen --check, style, fmt, feature checks, clippy, machete, cargo-deny
cargo relega codegen        # regenerate Bot API model, requests, and tables
cargo relega api-diff       # semantic diff between Bot API 10.4 baseline and 10.5
cargo relega graph          # verify and print the workspace dependency graph
just nextest                # run tests under cargo-nextest + doctests
```

## Workspace layout

| Crate | Purpose | Boundaries (`cargo relega graph`) |
| --- | --- | --- |
| [`relega-core`](crates/core/README.md) | Typed actors, aggregates, `MSG1` contracts, plugins, routes, `D1` waits, scenes, and optional CBOR (`RLCB`) | `no_std` with `alloc`. `cbor`, `regex`, and `telegram` are feature-gated |
| [`relega-storage`](crates/storage/README.md) | Portable `S1`–`S4`/`S7`–`S8`/`MSG2`–`MSG3`/`MSG5` contracts, `MemoryStore`, `MemoryDurableHost`, `WorkflowMachine`, and event-sourced replay | Depends only on `relega-core`; zero Tokio or Telegram deps |
| [`relega-sqlite`](crates/sqlite/README.md) | File-backed SQLite WAL (`synchronous=FULL`) `SqliteStore` and `SqliteDurableHost` | Depends only on `relega-core`, `relega-storage`, `rusqlite`; zero Tokio or Telegram deps |
| [`relega-postgres`](crates/postgres/README.md) | PostgreSQL 17 `PostgresKvStore` and multi-record `PostgresDurableHost` (`S5`/`S7`/`S8`) | Opt-in `Build::PostgresBackend`; excluded from minimal, core, storage, and Redis builds |
| [`relega-redis`](crates/redis/README.md) | Redis 7.4 and Valkey 8 `RedisKvStore` (`S5`) with atomic Lua 5.1 CAS and `SCAN` | Opt-in `Build::RedisBackend`; excluded from minimal, core, storage, and PostgreSQL builds |
| [`relega-flow`](crates/flow/README.md) | Persistent `Flow` (`D2`), multi-flow registry/composition/subflows/fork-join (`D3`), and live-message `Dialog` + 9 widgets + subdialogs (`D4`–`D5`) | Default build has zero Tokio or Telegram deps; optional `telegram` and `dialog` features |
| [`relega-i18n`](crates/i18n/README.md) | Transport-agnostic localization (`E3`: memory/JSON/TOML/dir), BCP-47 fallbacks, and East Slavic/English plurals | Default build has zero Tokio or Telegram deps; optional `telegram` adds `SetMyCommands` helpers |
| [`relega-webapp`](crates/webapp/README.md) | Telegram Mini Apps `InitData` parsing and HMAC-SHA256 / Ed25519 verification (`E4`) | `Build::WebApp`; zero HTTP, Tokio, or SQLite deps |
| [`relega-device`](crates/device/README.md) | `#![no_std]` two-slot CRC32 `FlashStore` and Sans-I/O MQTT 5 QoS 1 engine | Depends only on `relega-core` (`cbor`); cross-builds for ESP32-C3/C6/Xtensa |
| [`relega-tokio`](crates/tokio/README.md) | Per-key bounded queues, supervision (`R3`), jobs (`S4`), and optional Telegram polling (`R2`), webhook core (`R4`), queue/broadcast (`C6`), roles (`P3`), commands (`P4`), and albums (`P7`) | Default neutral runtime has zero Telegram deps; `telegram` feature adds Bot API integration |
| [`relega-axum`](crates/axum/README.md) | Thin Axum 0.8 webhook adapter (`R4`) with zero-byte `401` and streaming `413` | Opt-in behind `relega` feature `axum`; excluded from default/minimal facade builds |
| [`relega-cluster`](crates/cluster/README.md) | Replicated Paxos/ownership protocol, Joint Consensus `Reconfigure`, compaction, DST, and BFS checker | Sans-I/O, `no_std` with `alloc`, zero dependencies |
| [`relega-cluster-net`](crates/cluster-net/README.md) | Live TCP+mTLS voters (`ClusterNode`), `DiskReplicaStore` (`fsync`), SWIM/HRW, chunked `InstallSnapshot`, opt-in `AutoMigrationController`, and `DM4` delivery | Depends only on `relega-cluster` at runtime; zero Telegram or SQLite deps |
| [`relega-cluster-telegram`](crates/cluster-telegram/README.md) | Opt-in Telegram webhook (`R4 + S6`), polling (`R2 + S6`), and outbox worker bridge over `ClusterNode` | Isolated in `Build::ClusterTelegram`; never leaks Telegram into `relega-cluster-net` |
| [`relega`](src/lib.rs) | Facade with Telegram models, client, router/scenes, and actor APIs | `reqwest` and `flow` enabled by default; `dialog`, `i18n`, `webapp`, `regex`, `ureq`, `tokio`, and `axum` are opt-in |
| [`relega-types`](crates/types/README.md) | Generated Telegram Bot API types, serde codecs, `method_info`, `update_info`, primitives (`ChatId`) | Runtime dependencies limited to `serde` and `serde_json`. The totality check covers decoding paths |
| [`relega-client`](crates/client/README.md) | Typed requests, files/albums/downloads, inline/payments/reactions, transforms, retries, and response parsing | Runtime deps limited to `relega-types`, `serde`, `serde_json`, and `thiserror` |
| [`relega-http`](crates/http/README.md) | URL and token validation, timeouts, and HTTP errors | Shared layer for both adapters with no network I/O |
| [`relega-reqwest`](crates/reqwest/README.md) | Async connection pool, JSON, and multipart | Runs on the application's Tokio runtime |
| [`relega-ureq`](crates/ureq/README.md) | Sync connection pool, JSON, and multipart | Runs on the calling thread without Tokio |
| [`relega-macros`](crates/macros/README.md) | `#[derive(Scene)]` (with `#[scene(name)]`) and `#[derive(FlowStep)]` | Standard `proc_macro` only; zero external dependencies |
| [`relega-testing`](crates/testing/README.md) | Conversation DSL, `click("label")`, mock stubs, concurrent `rig` (`tokio`), and `DialogDriver`/render/graph snapshots (`dialog`) | Default and `dialog` builds are HTTP- and Tokio-free; `dev-dependencies` only |
| [`relega-room`](examples/room/README.md) | Portable room, `GroupRoom`, registration, and ESP32 device adapter | `no_std` with `alloc`. The cluster is used in host tests only |
| [`relega-webchat`](examples/webchat/README.md) | Local anonymous WebSocket demo (`A2`) | Uses core and registry without Telegram |
| [`relega-webrooms`](examples/webrooms/README.md) | Authenticated multi-user rooms (`A3`) and v2 SQLite/cluster recovery (`A4`) | Zero Telegram; SQLite opt-in via `--features durable` |
| [`relega-discord`](examples/discord/README.md) | Standalone Discord adapter (`A5`) on `twilight` 0.18 | Zero Telegram; SQLite outbox opt-in via `--features durable` |
| [`relega-group`](examples/group/README.md) | M3 Group bot (Example 08: personal/group/global SQLite counters `2`/`5`/`9`, `/remind` restart, two-worker CAS) | Example binary over `relega-sqlite`, `relega-storage`, and `relega-tokio` |
| [`relega-webhook-example`](examples/webhook/README.md) | Embedded Telegram webhook inside an existing Axum app (Example 09, `R4`) | Uses `relega` with `--no-default-features --features axum` |
| [`relega-restaurant`](examples/restaurant/README.md) | M4 Bella Vista restaurant booking bot (`D4`–`D5`, `E3`, `T3`, SQLite OS crash matrix) | Example binary with RU/EN TOML catalogs and 8 UI/graph snapshots |
| [`relega-store`](examples/store/README.md) | M5 Store bot (Example 10, `E1` deep links/inline + `E2` Stars/payments/paid media) | Example binary with `C6` pre-checkout prioritization and `S7` idempotent fulfillment |
| [`xtask`](xtask/README.md) | Workspace automation for `graph`, `codegen`, `api-check`, `style`, `lint`, `test`, `tla`, `bench`, and `doc` | No internal dependencies |

## Quality gates and guardrails

`cargo relega check` runs the following checks. The [development guide](docs/dx.md#behavior) lists the separate suites for feature isolation, device builds and runtime behavior.

| Gate | What it checks |
| --- | --- |
| Compiler and Clippy | The [workspace](Cargo.toml) forbids unsafe code and denies unused results. Clippy covers all targets and features with warnings denied, including the [project restrictions](clippy.toml) |
| `graph` | Check workspace dependencies and binary targets against Cargo metadata. Resolve minimal builds independently so another crate's features cannot hide an unwanted dependency |
| `codegen --check` and `api-check` | Reproduce generated files, require a retry classification for every method, and verify the [pinned contract](codegen/api.json), metadata, generated tables and README version |
| `style` | Reject immediately invoked closures, check decoding paths for panics and verify [CI workflow invariants](.github/workflows/ci.yml) |
| Dependencies and docs | Run `cargo machete`, `cargo deny check` with [deny.toml](deny.toml), workspace tests and Rustdoc with warnings denied |

## Documentation

| Question | Guide |
| --- | --- |
| How do I run or change an agent? | [Web chat](examples/webchat/README.md) · [WebRooms](examples/webrooms/README.md) · [Discord](examples/discord/README.md) · [Portable room](examples/room/README.md) · [Group (`M3`)](examples/group/README.md) · [Restaurant (`M4`)](examples/restaurant/README.md) · [Store (`E1`/`E2`)](examples/store/README.md) · [Webhook (`R4`)](examples/webhook/README.md) |
| How do I deploy, upgrade, or recover in production? | [Operations guide (`T4`)](docs/operations.md) · [Messaging reference](docs/messaging.md) · [Local polling](docs/decisions/accepted/architecture/polling.md) · [Durable turns](docs/decisions/proposed/architecture/durable-turns.md) · [Formal TLA+ specs](specs/tla/README.md) |
| Where does a change belong? | [Architecture and crate graph](docs/architecture.md) · [Process diagrams (TLA+ & D2)](docs/diagrams/README.md) · [Decision records](docs/decisions/README.md) · [Development and checks](docs/dx.md) · [Automation](xtask/README.md) |
| How do I upgrade or migrate Telegram bots? | [Migrating from Telega](docs/migration-from-telega.md) · [Generator](codegen/README.md) · [Models](crates/types/README.md) · [Client](crates/client/README.md) · [Porting notes](crates/client/PORTING.md) |
| What comes next? | [Framework milestones and all tracks](docs/roadmap.md) · [Full Russian roadmap](docs/roadmap-full.md) · [Telegram releases](docs/roadmap/releases.md) · [Library comparison](docs/rust-telegram-bots.md) |

Relega is named after the electrical relay in its logo.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
