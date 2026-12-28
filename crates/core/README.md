# relega-core

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](../../Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](../../LICENSE-MIT)
[![no_std](https://img.shields.io/badge/no__std-alloc-0f766e)](Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](../../Cargo.toml)

The `#![no_std]` + `alloc` actor, aggregate, router, scene, and messaging core of [Relega](../../README.md) — with zero HTTP, storage, or async-runtime dependencies and opt-in Telegram Bot API 10.5 bindings.

<p align="center">
  <img src="../../docs/assets/crates/core.png" alt="relega-core — glowing cosmic electrical relay branching into three isolated circuit rails" width="220" />
  <br />
  <sub><em><code>relega-core</code> — one portable relay core branching into isolated state machines across every channel and target.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-core">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#application-events">Application events</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="../../README.md">Workspace</a>
</p>

## Why relega-core?

Most bot and agent libraries couple state transitions directly to one network transport, one database driver, and Tokio — making unit tests slow, cross-channel reuse impossible, and embedded targets out of reach.

`relega-core` isolates domain and interaction logic behind four structural choices:

- **Explicit state commits.** Each [`Actor<S, M>`](src/bot.rs) owns one state value `S` and processes one event `M` at a time through a shared [`Program<S, E, D, M>`](src/bot.rs). State changes only on `Ok(Change::Set(next))`; errors never corrupt committed state (though any external effects run before the error may already have executed).
- **Compile-time DI & capability proofs.** Shared services flow through `Provides<T>` / `Res<T>`, per-turn scratch facts live in [`TurnScope`](src/scope.rs) (`std`), and `.authorize(check, on_deny)` mints a `!Sync`, `!Clone` `Grant<T>` proof that cannot be stashed into session state.
- **Channel-neutral from the ground up.** With `default-features = false`, `relega-core` compiles in `#![no_std]` + `alloc` with zero runtime dependencies — running identical state machines across Telegram, WebSockets, Discord, clusters, and ESP32 microcontrollers.
- **Deterministic domain & messaging contracts.** [`domain`](src/domain.rs) and [`messaging`](src/messaging.rs) supply pure `Aggregate::decide`/`evolve`, in-memory `Entity` hosts, multi-producer `MessageEnvelope`, and optional canonical RFC 8949 CBOR (`RLCB`) wire frames.

Choose `relega-core` directly when building channel-agnostic agents, custom event loops, or `#![no_std]` firmware; for full Telegram bots with ergonomics and batteries included, start from the [`relega`](../../README.md) facade.

## It provides

- **Actors, programs & plugins** — [`Actor<S, M>`](src/bot.rs), [`Program<S, E, D, M>`](src/bot.rs) (`Bot::new(deps).plugin(...)`), `Change::{Pass, Handled, Set(S)}`, composable middleware ([`middleware.rs`](src/middleware.rs)), per-key rate limiting ([`rate_limit.rs`](src/rate_limit.rs)), and role/authorization guards ([`roles.rs`](src/roles.rs))
- **Declaration-order router & scenes** — [`Router`](src/router.rs) with `Routable`, composable `&`/`|`/`!` matchers, `on_result` (`matcher => ok else err`), pure synchronous `scene!` transitions, and async `impl_scene!` staged workflows ([`scene.rs`](src/scene.rs))
- **Pure aggregates & multi-producer messaging** — [`domain`](src/domain.rs) (`Address<K>`, `Aggregate`, zero-allocation `Entity` host with `Committed` / `Duplicate` / `Conflict` / `Stale` / `Pending` semantics), [`messaging`](src/messaging.rs) (`Tell`/`Ask`/`Query`/`Signal`, `ProducerId`, `ProducerCounter`, `MessageEnvelope`, `ReceiptScopeMigration`, `SignalQueue`, `MessageHost`), and optional bounded canonical RFC 8949 CBOR (`RLCB`, [`cbor.rs`](src/cbor.rs))
- **Telegram Bot API 10.5 bindings (`feature = "telegram"`)** — `ChatActor<S>`, static `allowed_updates` & command-catalog metadata ([`metadata.rs`](src/metadata.rs)), matchers for all 29 update kinds (including `chat_member_transition` / `my_chat_member_transition`), short nonblocking waits ([`wait.rs`](src/wait.rs)), UTF-16-safe `StyledText` / HTML / MarkdownV2 round-tripping and chunking ([`format.rs`](src/format.rs)), Bot API 10.x `RichMessage` builders ([`rich.rs`](src/rich.rs)), inline/reply keyboards with `CallbackCodec` / `CallbackData` ([`keyboard.rs`](src/keyboard.rs)), model extensions ([`extensions.rs`](src/extensions.rs)), Business connection cache ([`business.rs`](src/business.rs)), translation traits ([`translate.rs`](src/translate.rs)), album validation ([`album.rs`](src/album.rs)), deep links ([`deep_link.rs`](src/deep_link.rs)), typed reaction diffs ([`reactions.rs`](src/reactions.rs)), and separated [`session`](src/session.rs) / [`update`](src/update.rs) selectors

## Quick start

Depend on `relega-core` with `default-features = false` for zero-Telegram `#![no_std]` + `alloc` agents (or keep defaults for Telegram bindings):

```toml
[dependencies]
relega-core = { path = "../relega/crates/core", default-features = false }
```

```rust
use relega_core::bot::{Actor, Bot, Change};
use relega_core::router::{Routable, Router, State};

#[derive(Clone, Default)]
struct Counter(i64);

enum Event { Inc }

impl Routable for Event {
    type Message = Self;
    fn message(&self) -> Option<&Self> { Some(self) }
}

async fn inc(
    _: &Event,
    State(counter): State<Counter>,
) -> Result<Change<Counter>, core::convert::Infallible> {
    Ok(Change::Set(Counter(counter.0 + 1)))
}

// Drive one actor turn directly (no Tokio, no Telegram, no I/O):
let program = Bot::new(()).plugin(
    Router::<Counter, _, _, Event>::for_event()
        .on(|ev: &Event| Some(ev), inc),
);
let mut actor = Actor::new(Counter::default());
let _outcome = actor.receive(&program, &Event::Inc).await?;
```

## Architecture

Each incoming event enters a single actor turn in strict deterministic order — short waits first, then declaration-order routing and authorization, then downstream flow/dialog plugins — while keeping dependency, state, turn, and capability lifetimes strictly separated.

<p align="center">
  <img src="../../docs/diagrams/d2/08-update-dispatch-router.svg" alt="Update dispatch and router pipeline: early_filter to WaitSlot to declaration-order Router, Grant authorization, FlowRegistry, and Change" width="520" />
  <br />
  <sub><em>Update dispatch pipeline inside one actor turn (<a href="../../docs/diagrams/d2/08-update-dispatch-router.d2">D2 source</a> · see also <a href="../../docs/diagrams/d2/13-di-lifetimes-grants.svg">four DI lifetimes &amp; Grant&lt;T&gt;</a>).</em></sub>
</p>

```text
Event M
└── Actor<S, M>::receive(&program, &event)
    ├── 1. WaitSlot (armed nonblocking continuation; Telegram commands/payments bypass)
    ├── 2. Bot / Router pipeline (declaration order, composable & / | / ! matchers)
    │      ├── .authorize(check, on_deny) -> mints !Sync !Clone Grant<T> (or terminal Deny)
    │      └── TurnScope (per-turn locale, route metadata, callback state — dropped at turn end)
    └── 3. Result<Change<S>, E> -> state commits ONLY on Ok(Change::Set(next))
```

<a id="application-events"></a>

## Application events

Disable default features to build without Telegram. Assemble a program with `Bot::new(dependencies).plugin(...)` and process events through `actor.receive(&program, &event).await`.

- The [counter test](tests/agents.rs) drives an actor directly across rejected writes, overflow, and expiration.
- For routed events, implement `Routable` to borrow the payload inspected by matchers, then use `Router::for_event()` or `impl_scene! { Form on Input { ... } }` (supporting `Form as "name" on Input`, wildcard `_ => { ... }` arms, and `matcher => ok_fn else on_err` for `on_result`).
- Pure `impl_scene! { Form on &str => String { ... } }` transitions need neither a router nor an actor.
- For one supervised actor and bounded FIFO mailbox per key, pair with [`Registry::keyed`](../tokio/README.md#application-events).

## Commands, messaging, and wire codecs

The [`domain`](src/domain.rs) module defines a stable `Address<K>`, typed envelopes, and pure `Aggregate::decide` / `Aggregate::evolve` transitions. Its optional in-memory `Entity` host tracks one receipt and one pending event; with fixed-size payloads it allocates nothing.

| `Entity::submit` outcome | Meaning |
| --- | --- |
| `Submission::Committed` | State and pending fact updated in RAM |
| `Duplicate` / cached refusal | Same `(address, id)` and identical payload replayed |
| `Conflict` | Same ID submitted with a different payload |
| `Stale` | Command ID older than the last committed ID |
| `Pending` | Previous outgoing fact not yet acknowledged with matching `(address, id)` |

For multi-producer identity and delivery semantics across independent clients, [`messaging`](src/messaging.rs) provides `#![no_std]` `Tell`/`Ask`/`Query`/`Signal`, `ProducerId`, `ProducerCounter`, `MessageEnvelope`, `ReceiptScopeMigration`, `SignalQueue`, and `MessageHost`. Enable `features = ["cbor"]` for bounded canonical RFC 8949 binary frames (`RLCB`, [`cbor.rs`](src/cbor.rs)), and see [`docs/messaging.md`](../../docs/messaging.md#delivery) for durable SQLite/PostgreSQL and cluster hosts.

## Telegram bindings

With the default `telegram` feature enabled:

- [`session`](src/session.rs) provides `by_chat_and_sender`, `by_chat`, and `by_user`.
- [`update`](src/update.rs) provides `UpdateView`, separating `Initiator`, `SessionKey`, and `ReplyTarget` (`ChatTarget`, `EditTarget`, `CallbackTarget`, and `MessageBinding` from `relega-telegram-types`), plus UTF-16 `parse_command` and separate `caption` matching.
- Session key and reply target remain independent across both [`relega-tokio`](../tokio/README.md) and [`relega-testing`](../testing/README.md) via `.session_key(...)`.
- The [registration scenario](../../tests/scenes.rs) reuses the exact [shared profile scene](../../examples/shared/profile.rs) run by the WebSocket example.

## Features & boundaries

| Feature | Default | Enables |
| --- | --- | --- |
| `std` | yes | `TurnScope` per-turn storage and `std` error conversions |
| `telegram` | yes | `relega-telegram-types` models, `ChatActor<S>`, 29-kind `Router`, formatting, keyboards, waits, albums, reactions |
| `cbor` | no | Bounded canonical RFC 8949 wire codecs (`cbor4ii`, `#![no_std]`) |
| `regex` | no | Regex text, caption, and callback matchers (`regex`) |

Without default features, `relega-core` compiles in `#![no_std]` with `alloc` and zero runtime dependencies. [`cargo relega graph`](../../xtask/src/graph.rs) forbids HTTP clients, web frameworks, Tokio, and database drivers in every dependency section.

## Verification

```sh
cargo relega test agents
cargo relega test core
cargo test --locked -p relega-core --no-default-features --features cbor
cargo test --locked -p relega --test dsl --test scenes
cargo run --locked --example admin_feature
```

## Related crates & docs

- [Project README](../../README.md) · [Architecture](../../docs/architecture.md) · [Portable Agents](../../docs/portable-agents.md) · [Telegram Guide](../../docs/telegram-guide.md) · [Messaging & Recovery](../../docs/messaging.md)
- Sibling crates: [`relega-macros`](../macros/README.md) · [`relega-telegram-types`](../telegram-types/README.md) · [`relega-tokio`](../tokio/README.md) · [`relega-flow`](../flow/README.md) · [`relega-testing`](../testing/README.md)

## License

Dual-licensed under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option.
