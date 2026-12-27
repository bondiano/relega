# relega-core

[Project](../../README.md) · [Architecture](../../docs/architecture.md) · [Roadmap](../../docs/roadmap.md)

Use `relega-core` to define a stateful agent with your own Rust types. A shared [`Program<S, E, D, M>`](src/bot.rs) handles events of type `M`. Each `Actor<S, M>` owns a separate state of type `S`. The core works with `no_std` and `alloc` and leaves scheduling, storage and I/O to the application.

## Application events

Disable default features to build without Telegram. Use `Bot::new(dependencies).plugin(...)` to assemble a program. Call `actor.receive(&program, &event).await` to process one event. Only `Change::Set(next)` replaces the current state. An error leaves that state in place, though any external effects may already have run.

The [counter test](tests/agents.rs) drives an actor directly, including a rejected write, overflow and expiration. The [router](src/router.rs) and [scenes](src/scene.rs) work with application events. For a bounded queue and one actor per key, see [`Registry::keyed`](../tokio/README.md#application-events).

For routed events, implement `Routable` to borrow the payload used by matchers. Use `Router::for_event()` or `impl_scene! { Form on Input { ... } }` (with optional `Form as "name" on Input`, wildcard `_ => { ... }` rules, and `matcher => ok_fn else on_err` for `on_result`). A plugin that handles the entire event directly can read `ctx.update`. Pure `impl_scene! { Form on &str => String { ... } }` transitions need neither a router nor an actor.

## Commands and facts

The [domain module](src/domain.rs) defines a stable `Address<K>`, typed envelopes and the pure `Aggregate::decide` and `Aggregate::evolve` operations. Its optional in-memory `Entity` host keeps one receipt and one pending event. With fixed-size data it allocates nothing. A single producer supplies increasing IDs per address. See [the room example](../../examples/room/README.md) for the sensor, WebSocket and replica paths.

`Entity::submit` returning `Submission::Committed` means the state and pending fact changed in RAM. The same ID and payload return `Duplicate` or the original refusal. Changing that payload gives `Conflict`, and older IDs give `Stale`. A new command returns `Pending` until the application acknowledges the outgoing fact with its matching address and ID. A reset discards the receipt and fact. See the [delivery proposal](../../docs/messaging.md#delivery) for stronger guarantees that require storage.

## Telegram bindings

The default `telegram` feature supplies `Update` as the default event, `ChatActor<S>` as an alias for `Actor<S, Update>`, and `allowed_updates` verification. Existing `Router::new()` and `impl_scene! { Form { ... } }` matchers infer the Telegram message type. The [registration example](../../tests/scenes.rs) uses the [same scene](../../examples/shared/profile.rs) as the WebSocket example.

[`session`](src/session.rs) provides `by_chat_and_sender`, `by_chat`, and `by_user`. [`update`](src/update.rs) provides `UpdateView`, separating `Initiator`, `SessionKey`, and `ReplyTarget` (with `ChatTarget`, `EditTarget`, `CallbackTarget`, and `MessageBinding` from `relega-types`), plus UTF-16 `parse_command` and separate `caption` matching. For both the [registry](../tokio/README.md) and the [testing DSL](../testing/README.md), choose a selector via `.session_key(...)`. The session key and reply target are independent.

## Boundaries and dependencies

- [`relega-types`](../types/README.md) is optional and enabled by `telegram`.
- The standalone core has zero runtime dependencies without default features. [Graph checks](../../xtask/src/graph.rs) exclude HTTP clients, web frameworks and storage adapters from this crate.

## Verification

```sh
cargo relega test agents
cargo relega test core
cargo test --locked -p relega --test dsl --test scenes
cargo run --locked --example admin_feature
```
