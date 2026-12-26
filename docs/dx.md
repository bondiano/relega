# Relega Development (DX)

[Project root](../README.md) · [Architecture](architecture.md) · [Roadmap](roadmap.md) · [xtask commands](../xtask/src/main.rs) · [just recipes](../justfile)

All commands run from the repository root. The `cargo relega` and `cargo xtask` aliases are configured in [`.cargo/config.toml`](../.cargo/config.toml). Recipes in [`justfile`](../justfile) run the same checks.

<a id="behavior"></a>

## Check a behavior

Start with `cargo relega graph` and the smallest suite for the boundary you changed. The host checks below need no Telegram token. Some open loopback sockets.

| Change or question | Command | Observe |
| --- | --- | --- |
| Portable actor and event signatures | `cargo relega test agents` | [Core without Telegram](../crates/core/tests/agents.rs), an independent [keyed runtime](../crates/tokio/tests/events.rs), room, replica simulation, WebSocket and Telegram scenarios |
| Retry on a small device | `cargo test --locked -p relega-room --test portable` | A repeated command, conflict, stale ID, cached rejection, full pending slot and late acknowledgment |
| Same decision after a worker move | `cargo test --locked -p relega-room --test replication` | Two visits produce five visitors on the local host and three simulated replicas. The old worker cannot acknowledge the new owner's work |
| Browser session and reply path | `cargo test --locked -p relega-webchat` | [Loopback tests](../examples/webchat/src/tests.rs) exercise reconnect and isolation. For a manual check, run `cargo run --locked -p relega-webchat` and follow the [walkthrough](../examples/webchat/README.md) |
| Telegram API compatibility | `cargo relega test testing` and `cargo relega test runtime` | Check routing, state, requests, polling admission and shutdown. A ticket observes one turn in RAM |
| Telegram files, retry and rate limits | `cargo relega test client`, `cargo relega test http` and `cargo relega test runtime` | Distinguish client classification, real HTTP attempts over loopback and [virtual-clock queue tests](../crates/tokio/tests/queue_broadcast.rs) |
| Replica behavior | `cargo relega test cluster` | Simulate crashes and packet loss, then exercise a Telegram session handoff. Run the separate room test above for entity-level application behavior |

To isolate the portable API documentation from Cargo feature unification, run the following command separately from the workspace build.

```sh
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps --no-default-features -p relega-core -p relega-tokio
```

**Reading the evidence.** The current suites demonstrate in-memory execution or [simulated recovery](../crates/cluster/README.md). A new storage host must pass [S7](roadmap/storage.md#s7) with a fresh process. A network driver needs [three independently restarted voters](roadmap/cluster.md#disk). A device needs [hardware and power-loss tests](roadmap/esp32.md#flash). Record the input ID, acknowledgment returned to the producer, recovered state and effects observed at the receiver. Check them against the [delivery reference](messaging.md#acknowledgments).

## `cargo relega` command reference

| Command | Description |
| --- | --- |
| `cargo relega --help` | Print the list of subcommands |
| `cargo relega graph` | Verify crate boundaries and binaries via `cargo metadata`, and use `cargo tree` to check minimal builds for Telegram, HTTP and Tokio dependencies |
| `cargo relega codegen` | Generate `crates/types/src/generated/{types,method_info,update_info}.rs` and `crates/client/src/generated.rs` from `codegen/api.json` and format with `rustfmt` |
| `cargo relega codegen --check` | Check in memory for generated-code drift without writing to disk |
| `cargo relega api-check` | Check Bot API versions across the schema, source metadata, generated tables, client and root README. Verify the pinned schema digest |
| `cargo relega api-diff [old] [new]` | Compare local schemas. Defaults to the [10.4 baseline](../codegen/snapshots/10.4.json) and [current contract](../codegen/api.json) |
| `cargo relega api-watch` | Contact upstream sources to check for drift. Run separately from the offline schema checks |
| `cargo relega style` | Check immediately invoked closures, totality in `crates/types/src/` and CI workflow invariants |
| `cargo relega lint` | Run `graph`, `api-check`, `codegen --check`, `style`, `rustfmt --check`, independent minimal builds of the facade, core, registry and web chat, isolated facade builds with `tokio` and `ureq`, `clippy --all-targets --all-features -- -D warnings`, `cargo machete`, and `cargo deny check` |
| `cargo relega test [types\|client\|http\|agents\|runtime\|cluster\|core\|testing\|consumer\|xtask\|backends]` | Run tests for the selected layer or the entire workspace (`--locked`) |
| `cargo relega test backends` | Spin up ephemeral Docker PostgreSQL 17, Redis 7.4, and Valkey 8 containers and run `S5` + PostgreSQL `S7`/`S8` suites with zero skips |
| `cargo relega test agents` | Check [application events](roadmap/agents.md#a1), keyed queues, [local and replicated rooms](../examples/room/README.md), WebSocket demos/rooms ([`A2`–`A4`](roadmap/agents.md)), [Discord adapter (`A5`)](../examples/discord/README.md), and Telegram compatibility |
| `cargo relega test http` | Test shared HTTP rules, reqwest, and ureq over loopback with no Telegram token |
| `cargo relega test runtime` | Test the [registry and polling](../crates/tokio/README.md), session keys, overload handling, and shutdown, including echo against a local server |
| `cargo relega test cluster` | Run [`relega-cluster`](../crates/cluster/README.md) simulator + 64-seed DST + BFS model checker, [`relega-cluster-net`](../crates/cluster-net/) live TCP+mTLS + Jepsen linearizability suites, and [chat migration](../tests/distributed_chats/main.rs) without default facade features |
| `cargo relega tla` | Run TLC formal model checking over [`specs/tla/`](../specs/tla/) (`RelegaConsensus.tla`, `RelegaOwnershipHandoff.tla`, and `RelegaReconfigCompaction.tla` across `3->3`/`3->5`/`5->3`) |
| `cargo relega bench` | Run release-mode post-R6 actor load, isolation, and live auto-migration benchmarks (`crates/cluster-net/tests/post_r6_bench.rs`) |
| `cargo relega test testing` | Test the [testing DSL](../crates/testing/README.md) (default and `tokio` rig), P1 updates, compile-fail diagnostics, dispatch smoke, and admin/registration scenarios |
| `cargo relega test consumer` | Copy [tests/standalone/echo](../tests/standalone/echo/) outside the repository and run offline conversation + live local-HTTP polling with `SIGINT` shutdown |
| `cargo relega doc` | Build `cargo doc --workspace --no-deps --locked` with `RUSTDOCFLAGS="-D warnings"` |
| `cargo relega check` | Run `lint`, locked workspace tests with normal feature selection and strict Rustdoc |

Run `cargo relega test agents` separately to test independent feature selections. `cargo relega check` does not exercise every feature combination or check Markdown links. The [CI workflow](../.github/workflows/ci.yml) also runs the independent agents suite and `just nextest --profile ci`, which adds a separate doctest pass.

Cross-compilation for ESP32 runs separately from `cargo relega check`. Build the [portable room](../examples/room/README.md) with `cargo room-c3`, `cargo room-c6` or `cargo +esp room-esp32`. [Toolchain setup](../README.md#building-for-esp32) and the [commands for all three chips](roadmap/esp32.md#h0) cover the room and Telegram examples. The [CI job](../.github/workflows/ci.yml) also compiles the cluster library for each target. None of these commands flashes firmware.

## Required tools

- **Required:** `rustup` (automatically picks up channel `1.100.1`, `rustfmt`, and `clippy` from [`rust-toolchain.toml`](../rust-toolchain.toml)), `cargo-machete`, `cargo-deny`.
- **Optional (used in CI and `justfile`):** `just`, `cargo-nextest`.

## Crate boundaries (`cargo relega graph`)

New crates and binaries in the workspace require an explicit rule in [`xtask/src/graph.rs`](../xtask/src/graph.rs):

- `relega-types`: internal dependencies `∅`; only `serde` and `serde_json` are allowed at runtime.
- `relega-core` builds with no runtime dependencies when default features are disabled. The `cbor` feature adds `cbor4ii` (`no_std`, `MIT`) for bounded binary frames (`cbor-fixtures` stays opt-in for shared test vectors); the `telegram` feature adds `relega-types`. The graph enforces `ALLOWED_CORE_RUNTIME_DEPS` and forbids HTTP clients, web frameworks and DB drivers in every dependency section.
- `relega-client`: allowed `relega-types` and crates in `ALLOWED_CLIENT_RUNTIME_DEPS`. Dependencies between client and core are forbidden in both directions.
- `relega-testing`: depends on core, client, types, and `serde_json`, with an optional `tokio` feature enabling `relega-tokio` and `tokio` for the concurrent key-owner rig (`cargo relega graph` verifies default builds remain Tokio-free). The facade may depend on it only in `dev-dependencies`.
- `relega-cluster`: builds with zero dependencies, including tests and the simulator. `graph` verifies its dependency tree separately. The facade depends on it only in `dev-dependencies`.
- [`relega-postgres`](../crates/postgres/README.md) and [`relega-redis`](../crates/redis/README.md): opt-in `S5` backends isolated in separate `Build::PostgresBackend` and `Build::RedisBackend` graph checks; neither driver enters minimal facade, core, storage, runtime, or cross-backend builds.
- [`relega-cluster-telegram`](../crates/cluster-telegram/README.md): opt-in Telegram cluster ingress and worker bridge isolated in `Build::ClusterTelegram`; never leaks Telegram dependencies into `relega-cluster-net` or neutral builds.
- `relega-device`: `#![no_std]` device flash (`AC-FLASH`) and Sans-I/O MQTT 5 (`AC-MSG4.3`) crate depending only on `relega-core` (`cbor` feature) at runtime.
- Procedural macro crate `relega-macros` uses standard `proc_macro` only and has no crate dependencies.
- [Shared HTTP logic](../crates/http/README.md) depends on `relega-client`, `url`, `serde_json`, and `thiserror`. Both the [reqwest](../crates/reqwest/README.md) and [ureq](../crates/ureq/README.md) adapters depend on it. On Linux, building either requires system OpenSSL development headers.
- `cargo relega graph` checks standalone `relega-ureq` and the facade with `--no-default-features --features ureq` to ensure reqwest, Hyper, and Tokio are absent. The facade's default feature set excludes ureq. `lint` compiles both isolated `ureq` and `tokio` configurations.
- [`relega-tokio`](../crates/tokio/README.md) depends on the core and adds the client only with `telegram`. `graph` separately checks runtime builds and the facade with `--no-default-features --features tokio` without HTTP. The default facade includes the transport without the runtime. The runtime executes on the application's Tokio runtime.
- [`relega-axum`](../crates/axum/README.md): thin Axum 0.8 webhook adapter depending only on `relega-tokio` (`telegram`), `relega-core`, `relega-client`, `axum`, `http`, and `http-body-util`. Excluded from default/minimal facade builds unless `--features axum` is enabled.
- Facade `relega` combines `relega-types`, `relega-client`, `relega-core`, and `relega-macros`, with `relega-reqwest` enabled by default. Under `--no-default-features` with no extra features, `relega-http`, `relega-reqwest`, `relega-ureq`, `relega-tokio`, `relega-axum`, `reqwest`, `ureq`, `hyper`, `axum`, and `tokio` are forbidden from the facade's graph; the same rule is checked separately for client and core.
- [`relega-room`](../examples/room/README.md), [`relega-webchat`](../examples/webchat/README.md), [`relega-webrooms`](../examples/webrooms/README.md), and [`relega-discord`](../examples/discord/README.md) exercise the core without Telegram; [`relega-webhook-example`](../examples/webhook/README.md) embeds `relega` with `--features axum`. Only `relega-webchat`, `relega-webrooms`, `relega-discord`, `relega-webhook-example`, and `xtask` may declare binary targets. The latter has no internal dependencies.

## Keeping documentation in sync

- Document current API behavior and examples in the relevant crate or example README. Use Rustdoc for type-level invariants, error cases and feature availability. Run `cargo relega doc` and the affected doctests.
- Keep shared terms in the [messaging reference](messaging.md), dependencies in [architecture](architecture.md), trade-offs in a [decision record](decisions/README.md), and unfinished acceptance checks in the [roadmap](roadmap.md#tracks). Preserve linked task IDs when reorganizing a track.
- When a proposal ships, link the code and a failure-path test, update its status in the index and scope the claim to the host actually tested. A simulator, host test, cross-build and hardware run provide different evidence.
- Check relative links, fragments and examples from the repository root. Rustdoc validates Rust references. Markdown paths, browser flows and device installation steps need their own checks. Follow the [generator workflow](../codegen/README.md) for Telegram schema changes.

## Editor integration (Zed)

[`.zed/tasks.json`](../.zed/tasks.json) provides tasks for `graph`, `codegen`, `lint`, quick tests, the full `check`, and `doc` builds.
