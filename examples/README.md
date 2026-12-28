# Relega Examples

[Project overview](../README.md) · [Architecture](../docs/architecture.md) · [Telegram Guide](../docs/telegram-guide.md) · [Storage](../docs/storage.md) · [Cluster](../docs/cluster.md) · [ESP32](../docs/esp32.md)

Every example in this directory runs locally without an external token or database unless an optional live mode or durable feature is requested.

## Multi-channel and portable agents (zero Telegram)

| Example | What it demonstrates | Key crates / features | Run & verify |
| --- | --- | --- | --- |
| [`webchat`](webchat/README.md) | Local anonymous WebSocket chat sharing [`Profile::step`](shared/profile.rs) and the room aggregate across reconnects | `relega-core` (`--no-default-features`), `relega-tokio` (`--no-default-features`), Axum | `cargo run --locked -p relega-webchat`<br>`cargo test --locked -p relega-webchat` |
| [`webrooms`](webrooms/README.md) | Authenticated multi-user rooms with pluggable bots (`room-bot`, `timer-bot` `/remind`), isolated private forms with inactivity auto-timeout (`ActorTimers`), typing presence (`#[actor]` + `SignalQueue`), live `/debug/actors` inspector, tagged `v = 2` WebSocket protocol with two-phase replay-before-live (`Gap` resync), optional SQLite WAL recovery, and live 3-voter cluster handoff | `relega-core`, `relega-macros`, `relega-tokio` (`storage`, `serde`), `relega-storage`, `relega-cluster-net` (`worker`), `relega-axum` (`ws`), optional `--features durable` (`relega-sqlite`) | `cargo run --locked -p relega-webrooms`<br>`cargo test --locked -p relega-webrooms --features durable` |
| [`discord`](discord/README.md) | Standalone Discord Gateway + HTTP adapter (`twilight` 0.18) running [`Profile::step`](shared/profile.rs) with per-member, DM, and shared-channel session keys plus optional SQLite durable outbox (`Unknown` tracking) | `relega-core` (`--no-default-features`), `relega-tokio` (`--no-default-features`), `twilight`, optional `--features durable` | `cargo test --locked -p relega-discord-example`<br>`cargo test --locked -p relega-discord-example --features durable` |
| [`room`](room/README.md) | Portable `no_std` visitor counter (`Aggregate::decide`/`evolve`), `GroupRoom`, local `Entity` retry/conflict contract, ESP32 device entry point ([`device.rs`](room/examples/device.rs)), CBOR wire fixtures, and replicated cluster handoff simulation | `relega-core` (`no_std`, optional `cbor`), `relega-cluster` (host tests) | `cargo test --locked -p relega-room`<br>`cargo test --locked -p relega-room --test replication` |

## Telegram bots

| Example | What it demonstrates | Key crates / features | Run & verify |
| --- | --- | --- | --- |
| [`admin_feature`](admin_feature/admin.rs) | Pluggable admin module using `#[derive(BotCommands)]`, `#[derive(Scene)]`, `impl_scene!`, `Router::authorize` with typed `Grant<MediaAdmin>`, audit & typing middleware, typed `CallbackCodec`, and fallthrough to a sibling plugin | `relega` | `cargo run --locked --example admin_feature`<br>`cargo test --locked --test dsl` |
| [`echo`](../crates/tokio/examples/echo/main.rs) | Minimal long-polling Telegram bot with `Registry`, `Polling`, and graceful Ctrl+C shutdown — sharing one `app(api)` assembly between tests and runtime | `relega` (`tokio`) | `cargo test --locked -p relega-tokio --test poll_http` |
| [`group`](group/README.md) | Group bot combining personal (`VersionedSessionStore` v1 with v0 migration), group, and global (`SharedStore`) SQLite counters, persisted `/remind` jobs across OS restarts with two-worker CAS claiming, `#[derive(BotCommands)]`, and scoped command menus | `relega-core`, `relega-sqlite`, `relega-storage`, `relega-tokio` | `cargo test --locked -p relega-group`<br>`cargo run --locked -p relega-group` |
| [`webhook`](webhook/README.md) | Embedding [`relega::axum::webhook_router`](../crates/axum/src/lib.rs) alongside existing Axum routes, declarative `Router` extractors, `WebhookReplyHub`, `AckBoundary::InMemory`, and graceful `SIGINT` drain | `relega` (`--no-default-features --features axum`) | `cargo test --locked -p relega-webhook-example`<br>`cargo run --locked -p relega-webhook-example` |
| [`restaurant`](restaurant/README.md) | Bella Vista booking & menu bot using `dialog!` DSL, `#[derive(DialogForm)]`, `#[derive(RadioChoice)]`, live-message widgets, nested address subdialog, RU/EN TOML `relega-i18n` catalogs, SQLite OS crash recovery, and `insta` frame + Mermaid graph snapshots | `relega-flow` (`dialog`), `relega-i18n` (`telegram`), `relega-sqlite`, `relega-testing` (`dialog`) | `cargo test --locked -p relega-restaurant`<br>`cargo run --locked -p relega-restaurant` |
| [`store`](store/README.md) | Store bot with cached `getMe` deep links (`start`/`startgroup`/`startapp`), paginated inline product catalog, Telegram Stars & fiat invoices, shipping validation, priority-lane pre-checkout under bulk load, SQLite idempotent fulfillment with `Unknown` effect handling, refunds, and paid media | `relega` (`tokio`), `relega-sqlite` | `cargo test --locked -p relega-store`<br>`cargo run --locked -p relega-store` |
| [`esp32.rs`](esp32.rs) | `#![no_std]` Telegram `/status` bot restricted to a configured chat ID using `#[derive(BotCommands)]` and `allow_chats`, cross-compiled for ESP32-C3, ESP32-C6, and Classic ESP32 | `relega` (`--no-default-features`) | `cargo test --locked -p relega --no-default-features --example esp32`<br>`cargo esp32c3` |

## Shared scenes and standalone consumers

- [`shared/profile.rs`](shared/profile.rs) — Pure state machine (`Profile::step`) reused verbatim across Telegram ([`tests/scenes.rs`](../tests/scenes.rs)), WebChat, WebRooms, Discord, and the ESP32 device example.
- [`tests/standalone/`](../tests/standalone/) — Five external consumer projects (`echo`, `client`, `minimal-bot`, `adapters-bot`, `mixed-consumer`) built outside the workspace via `cargo relega test consumer` to guarantee clean public exports and feature isolation.
