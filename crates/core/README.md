# relega-core

[Project](../../README.md) · [Architecture](../../docs/architecture.md) · [Telegram Guide](../../docs/telegram-guide.md) · [Messaging](../../docs/messaging.md)

Use `relega-core` to define a stateful agent with your own Rust types. A shared [`Program<S, E, D, M>`](src/bot.rs) handles events of type `M`. Each `Actor<S, M>` owns a separate state of type `S`. The core works with `no_std` and `alloc` and leaves scheduling, storage and I/O to the application.

## Application events

Disable default features to build without Telegram. Use `Bot::new(dependencies).plugin(...)` to assemble a program. Call `actor.receive(&program, &event).await` to process one event. Only `Change::Set(next)` replaces the current state. An error leaves that state in place, though any external effects may already have run.

The [counter test](tests/agents.rs) drives an actor directly, including a rejected write, overflow and expiration. The [router](src/router.rs) and [scenes](src/scene.rs) work with application events. For a bounded queue and one actor per key, see [`Registry::keyed`](../tokio/README.md#application-events).

For routed events, implement `Routable` to borrow the payload used by matchers. Use `Router::for_event()` or `impl_scene! { Form on Input { ... } }` (with optional `Form as "name" on Input`, wildcard `_ => { ... }` rules, and `matcher => ok_fn else on_err` for `on_result`). A plugin that handles the entire event directly can read `ctx.update`. Pure `impl_scene! { Form on &str => String { ... } }` transitions need neither a router nor an actor.

## Commands, messaging, and wire codecs

The [domain module](src/domain.rs) defines a stable `Address<K>`, typed envelopes and the pure `Aggregate::decide` and `Aggregate::evolve` operations. Its optional in-memory `Entity` host keeps one receipt and one pending event. With fixed-size data it allocates nothing. A single producer supplies increasing IDs per address. See [the room example](../../examples/room/README.md) for the sensor, WebSocket and replica paths.

`Entity::submit` returning `Submission::Committed` means the state and pending fact changed in RAM. The same ID and payload return `Duplicate` or the original refusal. Changing that payload gives `Conflict`, and older IDs give `Stale`. A new command returns `Pending` until the application acknowledges the outgoing fact with its matching address and ID. A reset discards the receipt and fact.

For multi-producer identity and delivery semantics, [`messaging`](src/messaging.rs) provides `#![no_std]` `Tell`/`Ask`/`Query`/`Signal`, `ProducerId`, `ProducerCounter`, `MessageEnvelope`, `ReceiptScopeMigration`, `SignalQueue`, and `MessageHost`. Enable the `cbor` feature for bounded canonical RFC 8949 binary frames (`RLCB`, [`cbor.rs`](src/cbor.rs)), and see [`docs/messaging.md`](../../docs/messaging.md#delivery) for durable SQLite/PostgreSQL and cluster hosts.

## Telegram bindings

The default `telegram` feature supplies `Update` as the default event, `ChatActor<S>` as an alias for `Actor<S, Update>`, and static `allowed_updates` plus command-catalog metadata ([`metadata.rs`](src/metadata.rs)). `Router::new()` and `impl_scene! { Form { ... } }` matchers infer `&Update` and cover all 29 Bot API update kinds (including `chat_member_transition` / `my_chat_member_transition`), composable middleware/rate-limit/roles ([`middleware.rs`](src/middleware.rs), [`rate_limit.rs`](src/rate_limit.rs), [`roles.rs`](src/roles.rs)), short nonblocking waits ([`wait.rs`](src/wait.rs)), nested `StyledText` formatting, HTML/MarkdownV2 parsers, reverse `MessageTextExt` export, and UTF-16 chunk splitting ([`format.rs`](src/format.rs)), Bot API 10.x `RichMessage` builders ([`rich.rs`](src/rich.rs)), reply/inline keyboards with `CallbackCodec` and `CallbackData` ([`keyboard.rs`](src/keyboard.rs)), model extensions ([`extensions.rs`](src/extensions.rs)), Telegram Business connection cache ([`business.rs`](src/business.rs)), translation traits ([`translate.rs`](src/translate.rs)), inbound/outbound album validation ([`album.rs`](src/album.rs)), deep links ([`deep_link.rs`](src/deep_link.rs)), and typed reaction diffs ([`reactions.rs`](src/reactions.rs)). The [registration example](../../tests/scenes.rs) uses the [same scene](../../examples/shared/profile.rs) as the WebSocket example.

[`session`](src/session.rs) provides `by_chat_and_sender`, `by_chat`, and `by_user`. [`update`](src/update.rs) provides `UpdateView`, separating `Initiator`, `SessionKey`, and `ReplyTarget` (with `ChatTarget`, `EditTarget`, `CallbackTarget`, and `MessageBinding` from `relega-types`), plus UTF-16 `parse_command` and separate `caption` matching. For both the [registry](../tokio/README.md) and the [testing DSL](../testing/README.md), choose a selector via `.session_key(...)`. The session key and reply target are independent.

## Feature flags & boundaries

- **`default = ["std", "telegram"]`**: enables `TurnScope` (`std`) and Telegram `Update` bindings (`relega-types`).
- **`cbor`**: enables bounded canonical RFC 8949 wire codecs (`cbor4ii`, `no_std`).
- **`regex`**: enables regex text/caption/callback matchers.
- Without default features, `relega-core` compiles in `#![no_std]` with `alloc` and zero runtime dependencies. [Graph checks](../../xtask/src/graph.rs) exclude HTTP clients, web frameworks, and storage adapters from this crate.

## Verification

```sh
cargo relega test agents
cargo relega test core
cargo test --locked -p relega-core --no-default-features --features cbor
cargo test --locked -p relega --test dsl --test scenes
cargo run --locked --example admin_feature
```
