---
title: "Relega Development (DX)"
description: "All commands run from the repository root. The cargo relega and cargo xtask aliases are configured in .cargo/config.toml. Recipes in justfile run the same checks."
sidebar:
  label: "Development & Workspace Layout"
---

All commands run from the repository root. The `cargo relega` and `cargo xtask` aliases are configured in [`.cargo/config.toml`](https://github.com/bondiano/relega/blob/main/.cargo/config.toml). Recipes in [`justfile`](https://github.com/bondiano/relega/blob/main/justfile) run the same checks.

## Project scaffolding CLI (`relega-cli`)

To scaffold a new standalone Relega application outside this workspace, install or run [`relega-cli`](https://github.com/bondiano/relega/blob/main/crates/cli/README.md) (binary `relega`):

```sh
cargo install relega-cli
relega new my-bot --template telegram   # templates: telegram | discord | omni | agent
cd my-bot && relega doctor              # inspect toolchain, env vars, and feature flags
```

Available `--template` presets: `telegram` (Bot API 10.5 + `BotCommands` + offline test), `discord` (native Discord v10 + `SlashCommands` + `ui!`), `omni` (shared `OmniActor` on Telegram, Discord & Web), and `agent` (`DurableAgentRunner` + `ToolRegistry` + HITL approval). Use `--storage memory|sqlite|postgres|redis` and `--ci` to include storage wiring and GitHub Actions CI.

<a id="behavior"></a>

## Check a behavior

Start with `cargo relega graph` and the smallest suite for the boundary you changed. The host checks below need no Telegram token; some open loopback sockets.

| Change or question | Command | Observe |
| --- | --- | --- |
| Portable actor and event signatures | `cargo relega test agents` | [Core without Telegram](https://github.com/bondiano/relega/blob/main/crates/core/tests/agents.rs), an independent [keyed runtime](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/events.rs), room, replica simulation, WebSocket, Discord, and Telegram scenarios |
| Retry on a small device | `cargo test --locked -p relega-room --test portable` | Repeated command, conflict, stale ID, cached rejection, full pending slot, and late acknowledgment |
| Same decision after a worker move | `cargo test --locked -p relega-room --test replication` | Two visits produce five visitors on the local host and three simulated replicas; the old worker cannot acknowledge the new owner's work |
| Browser session and reply path | `cargo test --locked -p relega-webchat` | [Loopback tests](https://github.com/bondiano/relega/blob/main/examples/webchat/src/tests.rs) exercise reconnect and isolation. For a manual check, run `cargo run --locked -p relega-webchat` and follow the [walkthrough](https://github.com/bondiano/relega/blob/main/examples/webchat/README.md) |
| Telegram API compatibility | `cargo relega test testing` and `cargo relega test runtime` | Check routing, state, requests, dialog snapshots, polling admission, and shutdown |
| Telegram files, retry, and rate limits | `cargo relega test client`, `cargo relega test http`, and `cargo relega test runtime` | Distinguish client classification, real HTTP attempts over loopback, and [virtual-clock queue tests](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/queue_broadcast.rs) |
| Replica and cluster behavior | `cargo relega test cluster` | Simulate crashes and packet loss, run 64-seed DST/BFS, exercise live TCP+mTLS voters/handoff/reconfiguration, and verify Jepsen linearizability |

To isolate the portable API documentation from Cargo feature unification, `cargo relega doc` also runs minimal and opt-in feature doc passes separately from the workspace build:

```sh
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps --no-default-features -p relega-core -p relega-tokio -p relega-telegram-client -p relega-i18n -p relega-flow
```

**Reading the evidence.** Direct `Registry` suites test in-memory execution, while dedicated suites verify real OS child-process crashes on SQLite (durable turns, webhooks, schedules, event sourcing, restaurant, group, webrooms) and PostgreSQL 17, live multi-voter TCP+mTLS clusters (`relega-cluster-net`), and host-mode `FlashStore` + MQTT 5 (`relega-device`). Physical ESP32 hardware and power-loss runs remain separate from host and cross-build suites (see [Embedded & ESP32 Guide](/relega/docs/esp32/)). Record the input ID, acknowledgment returned to the producer, recovered state, and effects observed at the receiver against the [delivery reference](/relega/docs/messaging/#acknowledgments).

## `cargo relega` command reference

| Command | Description |
| --- | --- |
| `cargo relega --help` | Print the list of subcommands |
| `cargo relega graph` | Verify crate boundaries and binaries via `cargo metadata`, and use `cargo tree` to check minimal builds for Telegram, HTTP, and Tokio dependencies |
| `cargo relega codegen` | Generate `crates/telegram-types/src/generated/{types,method_info,update_info}.rs` and `crates/telegram-client/src/generated.rs` from `codegen/telegram/api.json` and format with `rustfmt` |
| `cargo relega codegen --check` | Check in memory for generated-code drift without writing to disk |
| `cargo relega api-check` | Check Bot API versions across the schema, source metadata, generated tables, client, and root README; verify the pinned schema digest |
| `cargo relega api-diff [old] [new]` | Compare local schemas; defaults to the [10.4 baseline](https://github.com/bondiano/relega/blob/main/codegen/telegram/snapshots/10.4.json) and [current contract](https://github.com/bondiano/relega/blob/main/codegen/telegram/api.json) |
| `cargo relega api-watch` | Contact upstream sources to check for drift; run separately from offline schema checks |
| `cargo relega style` | Check immediately invoked closures, two-arm wildcard `match` expressions (`--fix`), totality in `crates/telegram-types/src/`, crate manifest README/license hygiene, and CI workflow invariants |
| `cargo relega lint` | Run `graph`, `api-check`, `codegen --check`, `style`, `rustfmt --check`, independent `--no-default-features` builds (facade, core, flow, i18n, testing, registry, and examples), isolated facade builds (`regex`, `flow`, `dialog`, `i18n`, `webapp`, `tokio`, `axum`, `ureq`), `clippy --all-targets --all-features -- -D warnings`, `cargo machete`, and `cargo deny check` |
| `cargo relega test [types\|client\|http\|agents\|runtime\|cluster\|core\|testing\|consumer\|xtask\|backends]` | Run tests for the selected layer or the entire workspace (`--locked`) |
| `cargo relega test backends` | Spin up ephemeral Docker PostgreSQL 17, Redis 7.4, and Valkey 8 containers (or honor `RELEGA_*_URL` in CI) and run KV, durable host, scheduler, and persistent flow suites with zero skips |
| `cargo relega test agents` | Check portable application events, CBOR wire fixtures, [`relega-device`](https://github.com/bondiano/relega/blob/main/crates/device/README.md), keyed queues, [local and replicated rooms](https://github.com/bondiano/relega/blob/main/examples/room/README.md), [WebChat](https://github.com/bondiano/relega/blob/main/examples/webchat/README.md), [WebRooms](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md), [Discord](https://github.com/bondiano/relega/blob/main/examples/discord/README.md), and Telegram scene compatibility |
| `cargo relega test http` | Test shared HTTP rules, reqwest, and ureq over loopback with no Telegram token |
| `cargo relega test runtime` | Test the [registry and polling](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md), session keys, supervision, short waits, roles, command sync, albums, outbound queue/broadcast, overload handling, and shutdown against a local server |
| `cargo relega test cluster` | Run [`relega-cluster`](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) simulator + 64-seed DST + BFS model checker, [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) live TCP+mTLS + Jepsen linearizability suites, [`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md), and [chat migration](https://github.com/bondiano/relega/blob/main/tests/distributed_chats/main.rs) without default facade features |
| `cargo relega tla` | Run TLC formal model checking over [`specs/tla/`](https://github.com/bondiano/relega/blob/main/specs/tla) (`RelegaConsensus.tla`, `RelegaOwnershipHandoff.tla`, and `RelegaReconfigCompaction.tla` across `3->3`/`3->5`/`5->3`) |
| `cargo relega bench` | Run release-mode cluster actor load, 100k-key scale, isolation, and live auto-migration benchmarks (`crates/cluster-net/tests/cluster_bench.rs`) |
| `cargo relega test testing` | Test the [testing DSL](https://github.com/bondiano/relega/blob/main/crates/testing/README.md) (default, `tokio` rig, and `dialog` snapshot suite), updates, routing & middleware (`regex`), replies & keyboards, reactions & Bot API updates, compile-fail diagnostics, dispatch smoke, and admin/registration scenarios |
| `cargo relega test consumer` | Copy all 5 standalone external consumers ([`tests/standalone/`](https://github.com/bondiano/relega/blob/main/tests/standalone): `echo`, `client`, `minimal-bot`, `adapters-bot`, `mixed-consumer`) outside the repository, run offline/loopback tests, and verify forbidden normal dependencies never leak |
| `cargo relega doc` | Build workspace docs plus isolated `--no-default-features`, `relega-flow/dialog`, `relega-testing/dialog`, `relega-telegram-webapp`, and `relega` `dialog,i18n,webapp` docs with `RUSTDOCFLAGS="-D warnings"` |
| `cargo relega book [--serve] [--open] [--with-api]` | Build or live-serve the generated `mdBook` documentation site (`book.toml` + `docs/SUMMARY.md`) into `target/book`, rewrite repo links, render callouts, and verify zero broken HTML links |
| `cargo relega check` | Run `lint`, locked workspace tests, opt-in feature suites (`cbor-fixtures`, `relega-flow` default + `dialog`, `relega-testing/dialog`, `relega-i18n` default + `telegram`, `relega/regex`, `durable`), and strict Rustdoc |

Run `cargo relega test agents` separately to test independent feature selections. `cargo relega check` does not exercise every feature combination or check Markdown links. The [CI workflow](https://github.com/bondiano/relega/blob/main/.github/workflows/ci.yml) also runs the independent agents suite and `just nextest --profile ci`, which adds a separate doctest pass.

Cross-compilation for ESP32 runs separately from `cargo relega check`. Build the [portable room](https://github.com/bondiano/relega/blob/main/examples/room/README.md) with `cargo room-c3`, `cargo room-c6`, or `cargo +esp room-esp32`. See the [Embedded & ESP32 Guide](/relega/docs/esp32/#builds) for full toolchain setup and target commands. None of these commands flashes firmware.

## Required tools

- **Required:** `rustup` (automatically picks up channel `1.100.1`, `rustfmt`, and `clippy` from [`rust-toolchain.toml`](https://github.com/bondiano/relega/blob/main/rust-toolchain.toml)), `cargo-machete`, `cargo-deny`.
- **Optional (used in CI and `justfile`):** `just`, `cargo-nextest`.

## Quality gates and guardrails

`cargo relega check` enforces the following gates across the workspace:

| Gate | What it checks |
| --- | --- |
| Compiler and Clippy | The [workspace](https://github.com/bondiano/relega/blob/main/Cargo.toml) forbids unsafe code (`#![forbid(unsafe_code)]`) and denies unused results. Clippy covers all targets and features with warnings denied, including [project restrictions](https://github.com/bondiano/relega/blob/main/clippy.toml) |
| `graph` | Checks workspace dependencies and binary targets against Cargo metadata. Resolves minimal builds independently so another crate's features cannot hide an unwanted dependency |
| `codegen --check` and `api-check` | Reproduces generated files, requires a retry classification for every method, and verifies the [pinned contract](https://github.com/bondiano/relega/blob/main/codegen/telegram/api.json), metadata, generated tables, and root README Bot API version |
| `style` | Rejects immediately invoked closures and two-arm wildcard `match`es, checks `relega-telegram-types` decode paths for panics, audits crate manifests/READMEs, and verifies [CI workflow invariants](https://github.com/bondiano/relega/blob/main/.github/workflows/ci.yml) |
| Dependencies and docs | Runs `cargo machete`, `cargo deny check` with [deny.toml](https://github.com/bondiano/relega/blob/main/deny.toml), workspace tests, opt-in feature suites, and Rustdoc with warnings denied |

## Workspace layout

| Crate | Purpose | Boundaries (`cargo relega graph`) |
| --- | --- | --- |
| [`relega`](https://github.com/bondiano/relega/blob/main/src/lib.rs) | Umbrella facade with neutral `core`, umbrella `prelude`, and channel facades (`telegram`, `discord`, `omni`, `web`) each with its own `prelude` | `telegram`, `reqwest`, and `flow` enabled by default; `discord*`, `omni*`, `web`, `dialog`, `i18n`, `fluent`, `webapp`, `regex`, `ureq`, `tokio`, `axum`, `metrics`, and `storage` are opt-in |
| [`relega-core`](https://github.com/bondiano/relega/blob/main/crates/core/README.md) | Typed actors, aggregates, messaging contracts, plugins, routes, short waits, scenes, formatting, keyboards, and optional CBOR (`RLCB`) | `no_std` with `alloc`. `cbor`, `regex`, and `telegram` are feature-gated |
| [`relega-macros`](https://github.com/bondiano/relega/blob/main/crates/macros/README.md) | `#[derive(BotCommands)]`, `#[derive(CallbackData)]`, `#[derive(Scene)]`, `#[derive(FlowStep)]`, `#[derive(DialogForm)]`, `#[derive(RadioChoice)]`, `dialog!`, `t!`, and `t_plural!` | Standard `proc_macro` only; zero external dependencies |
| [`relega-telegram-types`](https://github.com/bondiano/relega/blob/main/crates/telegram-types/README.md) | Generated Telegram Bot API 10.5 types, serde codecs, `method_info`, `update_info`, primitives (`ChatId`, `TelegramEnvironment`) | Runtime dependencies limited to `serde` and `serde_json`. Totality check covers decoding paths |
| [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) | Typed requests, files/albums/downloads, `RichMessageUploads`, native `stream_draft`, `managed_bot`, `ClientDefaults`, `CallbackAnswerTracker`, inline/payments/reactions, transforms, retries, and opt-in `metrics` | Runtime deps limited to `relega-telegram-types`, `serde`, `serde_json`, and `thiserror` (`metrics` opt-in) |
| [`relega-telegram-http`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) | URL and token validation, `TelegramEnvironment::Test` routing, timeouts, and HTTP errors | Shared layer for both HTTP adapters with no network I/O |
| [`relega-telegram-reqwest`](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/README.md) | Async connection pool (`with_token` pool reuse), JSON, and multipart | Runs on the application's Tokio runtime |
| [`relega-telegram-ureq`](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md) | Sync connection pool (`with_token` pool reuse), JSON, and multipart | Runs on the calling thread without Tokio |
| [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) | Per-key bounded queues, supervision, scheduler/jobs, and optional Telegram polling, webhook core, `DraftRegistry`, multi-bot runtime, `paid_broadcast` request queue, checkpointed broadcasts, `MetricsSink`, roles, commands, and albums | Default neutral runtime has zero Telegram/storage/metrics deps; `telegram`, `storage`, and `metrics` are opt-in |
| [`relega-axum`](https://github.com/bondiano/relega/blob/main/crates/axum/README.md) | Thin Axum 0.8 single-bot and multi-bot webhook adapter with constant-time secret verification, opt-in Telegram CIDR `WebhookIpFilter`, zero-byte `401`, and streaming `413` | Opt-in behind `relega` feature `axum`; excluded from default/minimal facade builds |
| [`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md) | Persistent `Flow`, multi-flow registry/composition/subflows/fork-join, and live-message `Dialog` + 9 widgets + subdialogs | Default build has zero Tokio or Telegram deps; optional `telegram` and `dialog` features |
| [`relega-i18n`](https://github.com/bondiano/relega/blob/main/crates/i18n/README.md) | Transport-agnostic localization (memory/JSON/TOML/dir), compile-time `t!`/`t_plural!`, `UserLocales`, BCP-47 fallbacks, and opt-in `fluent` (`FluentCatalog`) | Default build has zero Tokio or Telegram deps; optional `fluent` and `telegram` features |
| [`relega-telegram-webapp`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/README.md) | Telegram Mini Apps `InitData` (HMAC-SHA256 / Ed25519) and Telegram Login Widget (`LoginWidgetVerifier`) verification | `Build::WebApp`; zero HTTP, Tokio, or SQLite deps |
| [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md) | Portable KV, versioned sessions, shared store, deduplication, failure log, schedules, durable host, workflows, and event-sourced replay | Depends only on `relega-core`; zero Tokio or Telegram deps |
| [`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md) | File-backed SQLite WAL (`synchronous=FULL`) `SqliteStore` and `SqliteDurableHost` | Depends only on `relega-core`, `relega-storage`, `rusqlite`; zero Tokio or Telegram deps |
| [`relega-postgres`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md) | PostgreSQL 17 `PostgresKvStore` and multi-record `PostgresDurableHost` | Opt-in `Build::PostgresBackend`; excluded from minimal, core, storage, and Redis builds |
| [`relega-redis`](https://github.com/bondiano/relega/blob/main/crates/redis/README.md) | Redis 7.4 and Valkey 8 `RedisKvStore` with atomic Lua 5.1 CAS and opaque-cursor `SCAN` | Opt-in `Build::RedisBackend`; excluded from minimal, core, storage, and PostgreSQL builds |
| [`relega-testing`](https://github.com/bondiano/relega/blob/main/crates/testing/README.md) | Conversation DSL, `send_album`, `expect_call::<R>()`, stateful Telegram mock (`run_stateful`), `click("label")`, concurrent `rig` (`tokio`), and `DialogDriver`/render/graph snapshots (`dialog`) | Default and `dialog` builds are HTTP- and Tokio-free; `dev-dependencies` only |
| [`relega-device`](https://github.com/bondiano/relega/blob/main/crates/device/README.md) | `#![no_std]` two-slot CRC32 `FlashStore` and Sans-I/O MQTT 5 QoS 1 engine | Depends only on `relega-core` (`cbor`); cross-builds for ESP32-C3/C6/Xtensa |
| [`relega-cluster`](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) | Replicated Paxos/ownership protocol, Joint Consensus `Reconfigure`, compaction, DST, and BFS checker | Sans-I/O, `no_std` with `alloc`, zero dependencies |
| [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) | Live TCP+mTLS voters (`ClusterNode`), `DiskReplicaStore` (`fsync`), SWIM/HRW, chunked `InstallSnapshot`, opt-in `AutoMigrationController`, and external delivery | Depends only on `relega-cluster` at runtime; zero Telegram or SQLite deps |
| [`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md) | Opt-in Telegram webhook, polling, and outbox worker bridge over `ClusterNode` | Isolated in `Build::ClusterTelegram`; never leaks Telegram into `relega-cluster-net` |
| [`relega-room`](https://github.com/bondiano/relega/blob/main/examples/room/README.md) | Portable room, `GroupRoom`, registration, and ESP32 device adapter | `no_std` with `alloc`. The cluster is used in host tests only |
| [`relega-webchat`](https://github.com/bondiano/relega/blob/main/examples/webchat/README.md) | Local anonymous WebSocket demo | Uses core and registry without Telegram |
| [`relega-webrooms`](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md) | Authenticated multi-user rooms with `v = 2` SQLite and live cluster recovery | Zero Telegram; SQLite opt-in via `--features durable` |
| [`relega-discord-types`](https://github.com/bondiano/relega/blob/main/crates/discord-types/README.md) · [`relega-discord-client`](https://github.com/bondiano/relega/blob/main/crates/discord-client/README.md) · [`relega-discord-ratelimit`](https://github.com/bondiano/relega/blob/main/crates/discord-ratelimit/README.md) | Generated Discord API v10 (`552` schemas, `250` REST ops, Components V2, Modals V2) and Sans-I/O rate limiter (`#![no_std]` + `alloc`) | Zero Telegram or Tokio deps |
| [`relega-discord-http`](https://github.com/bondiano/relega/blob/main/crates/discord-http/README.md) · [`relega-discord-reqwest`](https://github.com/bondiano/relega/blob/main/crates/discord-reqwest/README.md) · [`relega-discord-ureq`](https://github.com/bondiano/relega/blob/main/crates/discord-ureq/README.md) · [`relega-discord-gateway`](https://github.com/bondiano/relega/blob/main/crates/discord-gateway/README.md) · [`relega-discord-cache`](https://github.com/bondiano/relega/blob/main/crates/discord-cache/README.md) · [`relega-discord`](https://github.com/bondiano/relega/blob/main/crates/discord/README.md) | Async/sync Discord REST transports, Gateway v10 sharding (`zlib`/`zstd`), bounded permission cache, auto-defer `Ctx`, `DiscordRouter`, and DSLs | Zero Telegram or `twilight` deps |
| [`relega-discord-voice`](https://github.com/bondiano/relega/blob/main/crates/discord-voice/README.md) · [`relega-discord-activities`](https://github.com/bondiano/relega/blob/main/crates/discord-activities/README.md) · [`relega-cluster-discord`](https://github.com/bondiano/relega/blob/main/crates/cluster-discord/README.md) | Voice Gateway v8 + AEAD RTP + DAVE E2EE + pure-Rust Lavalink v4, Activities OAuth2 PKCE + `LAUNCH_ACTIVITY`, and multi-node Raft Discord cluster bridge | Zero Telegram or C/FFI deps |
| [`relega-omni`](https://github.com/bondiano/relega/blob/main/crates/omni/README.md) | Omni-Channel shared actor runtime (`OmniActor`, `OmniRuntime`, atomic `/link <code>` `IdentityLinker`, `OmniScreen`, `OmniForm`, `ChannelOptions`) | Channel features `telegram`, `discord`, `web` are strictly opt-in |
| [`relega-discord-example`](https://github.com/bondiano/relega/blob/main/examples/discord/README.md) | Standalone native Discord API v10 adapter (`relega-discord`, zero `twilight`) | Zero Telegram or `twilight`; SQLite outbox opt-in via `--features durable` |
| [`relega-omnichannel-example`](https://github.com/bondiano/relega/blob/main/examples/omnichannel/README.md) | Single `SupportDeskActor` running across Telegram, Discord, and Web (Axum) over SQLite | Demonstrates cross-channel `/link <code>` handoff and `ChannelOptions` |
| [`relega-group`](https://github.com/bondiano/relega/blob/main/examples/group/README.md) | Group bot with personal/group/global SQLite counters, `/remind` restart, two-worker CAS, and scoped command menus | Example binary over `relega-sqlite`, `relega-storage`, and `relega-tokio` |
| [`relega-webhook-example`](https://github.com/bondiano/relega/blob/main/examples/webhook/README.md) | Embedded Telegram webhook inside an existing Axum app | Uses `relega` with `--no-default-features --features axum` |
| [`relega-restaurant`](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md) | Bella Vista restaurant booking bot with live-message dialogs, widgets, RU/EN i18n, snapshots, and SQLite OS crash matrix | Example binary with RU/EN TOML catalogs and UI/graph snapshots |
| [`relega-store`](https://github.com/bondiano/relega/blob/main/examples/store/README.md) | Store bot with deep links, inline pagination, Stars/fiat payments, pre-checkout priority, paid media, and durable fulfillment | Example binary with priority-lane pre-checkout and SQLite idempotent fulfillment |
| [`xtask`](https://github.com/bondiano/relega/blob/main/xtask/README.md) | Workspace automation for `graph`, `codegen`, `api-check`, `style`, `lint`, `test`, `tla`, `bench`, and `doc` | No internal dependencies |

## Crate boundaries (`cargo relega graph`)

New crates and binaries in the workspace require an explicit rule in [`xtask/src/graph.rs`](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs):

- `relega-telegram-types`: internal dependencies `∅`; only `serde` and `serde_json` are allowed at runtime.
- `relega-core` builds with no runtime dependencies when default features are disabled. The `cbor` feature adds `cbor4ii` (`no_std`, `MIT`) for bounded binary frames (`cbor-fixtures` stays opt-in for shared test vectors); the `telegram` feature adds `relega-telegram-types`. The graph enforces `ALLOWED_CORE_RUNTIME_DEPS` and forbids HTTP clients, web frameworks, and DB drivers in every dependency section.
- `relega-telegram-client`: allowed `relega-telegram-types` and crates in `ALLOWED_CLIENT_RUNTIME_DEPS`. Dependencies between client and core are forbidden in both directions.
- `relega-testing`: depends on core, client, types, and `serde_json`, with optional `tokio` (enabling `relega-tokio` and `tokio` for the concurrent key-owner rig) and optional `dialog` (enabling `relega-flow/dialog` and `relega-storage` for `DialogDriver`, renderers, DOT/Mermaid graphs, and `dialog_snapshots`). `cargo relega graph` verifies both default and `--features dialog` builds remain HTTP- and Tokio-free. The facade may depend on it only in `dev-dependencies`.
- [`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md): default build (`Build::Storage`) depends only on `relega-core`, `relega-macros`, `relega-storage`, `serde`, `serde_json`, and `thiserror` with zero Telegram, HTTP, or Tokio dependencies. Optional `telegram` adds `relega-telegram-types` (`relega-core/telegram`); optional `dialog` extends `telegram` with `relega-telegram-client` for live-message `Dialog` windows, widgets, and nested subdialogs.
- [`relega-i18n`](https://github.com/bondiano/relega/blob/main/crates/i18n/README.md): default build (`Build::Actors`) depends only on `relega-core`, `serde_json`, `thiserror`, and `toml` with zero Telegram, HTTP, or Tokio dependencies. Optional `telegram` adds `relega-telegram-types` and `relega-telegram-client` for `user_language_code`, `resolve_telegram_locale`, and `SetMyCommands` builders.
- [`relega-telegram-webapp`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/README.md): `Build::WebApp` enforces zero HTTP, Tokio, or SQLite dependencies while verifying Telegram Mini Apps `initData` (HMAC-SHA256 / Ed25519) and `answerWebAppQuery`.
- `relega-cluster`: builds with zero dependencies, including tests and the simulator. `graph` verifies its dependency tree separately. The facade depends on it only in `dev-dependencies`.
- [`relega-postgres`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md) and [`relega-redis`](https://github.com/bondiano/relega/blob/main/crates/redis/README.md): opt-in backends isolated in separate `Build::PostgresBackend` and `Build::RedisBackend` graph checks; neither driver enters minimal facade, core, storage, runtime, or cross-backend builds.
- [`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md): opt-in Telegram cluster ingress and worker bridge isolated in `Build::ClusterTelegram`; never leaks Telegram dependencies into `relega-cluster-net` or neutral builds.
- `relega-device`: `#![no_std]` device flash and Sans-I/O MQTT 5 crate depending only on `relega-core` (`cbor` feature) at runtime.
- Procedural macro crate `relega-macros` uses standard `proc_macro` only and has no crate dependencies.
- [Shared HTTP logic](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) depends on `relega-telegram-client`, `url`, `serde_json`, and `thiserror`. Both the [reqwest](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/README.md) and [ureq](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md) adapters depend on it. On Linux, building either requires system OpenSSL development headers.
- `cargo relega graph` checks standalone `relega-telegram-ureq` and the facade with `--no-default-features --features ureq` to ensure reqwest, Hyper, and Tokio are absent. The facade's default feature set excludes ureq. `lint` compiles both isolated `ureq` and `tokio` configurations.
- [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) depends on the core and adds the client only with `telegram`. `graph` separately checks runtime builds and the facade with `--no-default-features --features tokio` without HTTP. The default facade includes the transport without the runtime. The runtime executes on the application's Tokio runtime.
- [`relega-axum`](https://github.com/bondiano/relega/blob/main/crates/axum/README.md): thin Axum 0.8 webhook adapter depending only on `relega-tokio` (`telegram`), `relega-core`, `relega-telegram-client`, `axum`, `http`, and `http-body-util`. Excluded from default/minimal facade builds unless `--features axum` is enabled.
- Facade `relega` combines `relega-telegram-types`, `relega-telegram-client`, `relega-core`, and `relega-macros`, with `reqwest` and `flow` enabled by default and `dialog`, `i18n`, `webapp`, `regex`, `ureq`, `tokio`, and `axum` enabled independently. Under `--no-default-features` (bare, `--features dialog`, `--features i18n`, `--features webapp`, and `--features regex`), `relega-telegram-http`, `relega-telegram-reqwest`, `relega-telegram-ureq`, `relega-tokio`, `relega-axum`, `reqwest`, `ureq`, `hyper`, `axum`, `tokio`, and `rusqlite` are forbidden from the facade's graph (`Build::Portable` / `Build::WebApp`); `lint` also compiles each isolated facade feature (`regex`, `flow`, `dialog`, `i18n`, `webapp`, `tokio`, `axum`, `ureq`).
- [`relega-room`](https://github.com/bondiano/relega/blob/main/examples/room/README.md), [`relega-webchat`](https://github.com/bondiano/relega/blob/main/examples/webchat/README.md), [`relega-webrooms`](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md), and [`relega-discord-example`](https://github.com/bondiano/relega/blob/main/examples/discord/README.md) exercise the core without Telegram; [`relega-group`](https://github.com/bondiano/relega/blob/main/examples/group/README.md) demonstrates personal/group/global SQLite counters and `/remind` restart; [`relega-webhook-example`](https://github.com/bondiano/relega/blob/main/examples/webhook/README.md) embeds `relega` with `--features axum`; [`relega-restaurant`](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md) demonstrates live-message dialogs, widgets, i18n, and SQLite recovery; [`relega-store`](https://github.com/bondiano/relega/blob/main/examples/store/README.md) demonstrates deep links, inline mode, Stars/payments, and paid media. Only `relega-webchat`, `relega-webrooms`, `relega-discord-example`, `relega-group`, `relega-restaurant`, `relega-store`, `relega-webhook-example` (`bin = relega-webhook`), and `xtask` may declare binary targets. The latter has no internal dependencies.

## Keeping documentation in sync

- Document current API behavior and usage examples in the relevant crate or example README. Use Rustdoc for type-level invariants, preconditions, error cases, and feature availability. Run `cargo relega doc` and the affected doctests.
- Keep one home per fact: documentation index in [Documentation Hub](/relega/docs/), compile-time macros in [DSL Guide](/relega/docs/dsl/), non-Telegram agents in [Portable Agents](/relega/docs/portable-agents/), shared messaging terms in [Messaging & Recovery](/relega/docs/messaging/), workspace layers in [Architecture](/relega/docs/architecture/), Telegram features in the [Telegram Guide](/relega/docs/telegram-guide/), persistence rules in [Storage](/relega/docs/storage/), cluster behavior in [Cluster](/relega/docs/cluster/), embedded constraints in [ESP32](/relega/docs/esp32/), testing tiers in [Testing](/relega/docs/testing/), and architectural trade-offs in [Decision Records](/relega/docs/decisions/).
- Scope every claim to the host actually tested: a simulator, host test, cross-build, and physical hardware run provide different evidence.
- Check relative links, fragments, and examples from the repository root. Rustdoc validates Rust intra-doc references; verify Markdown links separately. Follow the [generator workflow](https://github.com/bondiano/relega/blob/main/codegen/README.md) for Telegram schema changes.

## Editor integration (Zed)

[`.zed/tasks.json`](https://github.com/bondiano/relega/blob/main/.zed/tasks.json) provides tasks for `graph`, `codegen`, `lint`, quick tests, the full `check`, and `doc` builds.
