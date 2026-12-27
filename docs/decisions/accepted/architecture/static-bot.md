# Static Plugins, Scenes, and the Session Actor

**Status — accepted and implemented.** [All decisions](../../README.md) · [Initial DSL design](../../rejected/architecture/bot-dsl.md)

## Problem

A user enters their name, asks for help, and returns to confirm. In the same group chat, another person completes registration independently. The bot author wants to plug in reusable features from different crates, catch mismatches at compile time, mock a single Telegram call, and test the entire conversation offline. The application signature must stay short even with dozens of handlers.

## Decision

In [Telega](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/bot.gleam#L100-L122), a running bot carries three type parameters. In Rust we preserve the same information in two places: `Bot<S, E, D>` begins assembly with a concrete set of services, and the builder function returns `impl Program<S, E, D>`. `S` is the session type, `E` is the shared error type, and `D` holds shared dependencies. The concrete pipeline type is known to the compiler.

The [portable core](../../../../crates/core/README.md) also accepts an event type `M` as a trailing parameter. The facade defaults it to Telegram `Update`. Application-defined events can implement `Routable` and use `Router::for_event()` or `impl_scene! { Form on Input { ... } }`. Telegram routing keeps the shorter syntax so inline matchers can access message fields without type annotations.

### First scene

This example uses the public facade. A minimal version is checked in a [doctest](../../../../src/text_scene.rs).

```rust
use relega::{Scene, impl_scene, text_scene};
use relega::bot::{Bot, Program};
use relega::client::{Execute, SendMessage};
use relega::scene::Transition::{Go, Stay};

#[derive(Scene)]
enum Name { Idle, Waiting, Known { name: String } }

impl_scene! {
    Name on &str => &'static str {
        Idle => { "/name" => Go(Name::Waiting, "What is your name?") },
        Waiting => {
            "/cancel" => Go(Name::Idle, "Cancelled"),
            "" => Stay("Enter a name"),
            s if !s.starts_with('/') => Go(Name::Known { name: s.into() }, "Done"),
        },
    }
}

fn app<A>(api: A) -> impl Program<Name, A::Error, A>
where
    A: Execute<SendMessage> + Send,
    A::Error: Send,
{
    Bot::new(api).plugin(text_scene(Name::step))
}
```

Here the client is the entire dependency set. Larger applications use `text_scene_with`, passing a function that extracts the client from `D`. Callers construct the actor with `ChatActor::new(Name::Idle)` and drive it with `actor.receive(&program, &update).await`. Testing the scene alone takes only `Name::Idle.step("/name")`. In `Waiting`, `/help` does not match the guard and falls through to the next plugin.

### Growing the application

This assembly function comes from the [end-to-end test](../../../../tests/scenes.rs). One plugin owns registration rules, while the second works with any session type.

```rust
fn app<A>(api: A) -> impl Program<Session, A::Error, Services<A>>
where
    A: Execute<SendMessage> + Send,
    A::Error: Send,
{
    Bot::new(Services {
        api,
        help: HelpText("Commands /name and /cancel"),
    })
    .plugin((registration(), Help))
}
```

- A plugin implements `Plugin<S, E, D>`. `handle` borrows the session, services, and update. Returning `impl Future + Send` permits async I/O and borrowing the context for the duration of the call without boxing handlers or their futures in `Box<dyn …>`. See [Rust impl Trait semantics](https://doc.rust-lang.org/reference/types/impl-trait.html#abstract-return-types) and [async trait return-position limits](https://blog.rust-lang.org/2023/12/21/async-fn-rpit-in-traits/).
- A module can return `impl Plugin<S, E, D>`. Tuples of 2–8 plugins also implement the trait, and groups can be nested. `.plugin(a).plugin(b)` and `.plugin((a, b))` share the same traversal order: try `a` first, and move to `b` only if `a` passes.
- External crates only need a bound such as `D: Provides<HelpText>`. The service type encodes its role; two databases of the same type can be wrapped as `ReadDb` and `WriteDb`. Different error types converge at module boundaries via `registration().map_error(AppError::Telegram)`.
- Service availability is checked statically. Having another handler earlier in the chain guarantees nothing on its own. When a handler requires an authorization result **for the current request**, only the protected branch receives `MediaAdmin`; putting it in the shared `D` would leak permissions across users.

In the [type inference test](../../../../tests/scenes.rs), the compiler infers all three parameters without an explicit function signature.

```rust
let program = Bot::new(Fake::default()).plugin((
    text_scene(Profile::step),
    text_scene(|_, _| Stay("fallback")),
));
```

With this composition, a three-parameter `Bot<S, E, D>` cannot serve as one concrete type for every possible plugin combination. Returning an [opaque type](https://doc.rust-lang.org/reference/types/impl-trait.html#abstract-return-types) hides nested `Installed<…>` types from callers. Different `if` branches inside the builder must still return one concrete type; runtime-configurable features are better gated inside a plugin or represented by an enum.

### Single-event behavior

[`#[derive(Scene)]`](../../../../crates/macros/src/lib.rs) generates a fieldless step enum, a `stage()` method, and `Scene::NAME` (from optional `#[scene(name = "...")]`, defaulting to the enum name). In the example, `Name::Known { name }` maps to `NameStage::Known` by borrowing the session. [`impl_scene!`](../../../../crates/core/src/scene.rs) with the `Name on Event => Effect` header generates a pure `step` method grouped by step and can be used standalone. The router form without `=> Effect` builds the static router shown below, automatically records `scene/Stage` paths in `RouteMatch` (overridable inline with `Name as "custom"`), accepts stage-independent `_ => { ... }` blocks, and accepts fallible `on_result` arms (`matcher => ok_fn else on_err` or `matcher => { Ok => ok, Err => err }`). The older `scene!` macro is kept for compatibility. Rules are checked top to bottom, and state fields are available by reference: `Confirm { name: String }` guarantees a name is present, whereas `Idle` has none. The author chooses both the event and effect types—for example, taking a domain `PaymentEvent` and returning a `PaymentEffect` command executed via `Transition::apply`.

| Scene decision | Action | Actor outcome |
| --- | --- | --- |
| No matching rule or explicit `Pass` | Effect skipped; try next plugin | `Unmatched`, if no plugin handles the update |
| `Stay(effect)` | Run effect; stop dispatch | `Handled`, previous session kept |
| `Go(next, effect)` | Run effect, then return `Change::Set(next)` | `Changed`, new session stored |
| Effect error | Stop dispatch with `Err(e)` | Previous session kept |

`map_state` embeds a single scene's transition into a larger session. On `Pass` and `Stay`, the application does not rebuild the session; on `Go`, it prepares the next value. In the example, sibling fields are copied as primitives; large immutable fields can share ownership with `Arc`. Mutually exclusive flows fit `enum Active { Idle, Signup(Profile), Upload(Upload) }`, while independent sub-flows can live in separate fields with an explicit dispatch order.

`receive` takes `&mut self`. If an awaiting send is cancelled, the actor keeps its previous session, even though the remote call may already have succeeded. Interior mutability, database writes, and Telegram messages are not rolled back; critical operations require deduplication, recording intent, and post-failure reconciliation.

### Command groups and middleware

The [Telega branch from May 18, 2025](https://github.com/bondiano/telega-gleam/blob/4f848cf76c94c3f6d5e54da2f39a98511d724ca7/test/feature_test.gleam#L8-L38) preserves the `admin_feature` from the original design note, with three `todo`s left in the [implementation](https://github.com/bondiano/telega-gleam/blob/4f848cf76c94c3f6d5e54da2f39a98511d724ca7/src/telega/feature.gleam#L7-L29). Later [Telega merged Router and RouterTree](https://github.com/bondiano/telega-gleam/commit/1cdfcd5ddf015ca3a9ef8fc891df4f24919e942a).

In Relega, [`admin_feature`](../../../../examples/admin_feature/admin.rs) is a single function returning `impl Plugin<Media, Failure, Services>`. `Media` has three states: `Idle` can start an upload or request a clear confirmation; `Upload` holds the album, collection, and author; `ConfirmClear` holds the author, collection, request ID, and expiry timestamp.

```rust
fn admin_feature() -> impl Plugin<Media, Failure, Services> {
    impl_scene! {
        Media {
            Idle => {
                command_for("media", "demo_bot") => start_upload,
                exact("Remove all") => ask_clear,
            },
            Upload => { photo => save_photo },
            ConfirmClear => { command("confirm") => confirm_clear },
        }
    }
    .layer(typing)
    .authorize(media_access, no_rights)
    .on(command("cancel"), cancel)
    .layer(audit)
    .run_if(is_admin)
    .run_if(private)
}
```

At the [entry point](../../../../examples/admin_feature/main.rs), `Bot::new(services).plugin(admin_feature()).plugin(Router::new().on(text, echo))` is enough. Regular message matching is scoped to `Update.message`. Commands match a leading `bot_command` entity; `command_for` additionally accepts `@bot_name` addressing.

| Execution step | Guarantee |
| --- | --- |
| `run_if(private)`, then `run_if(is_admin)` | One guard evaluation per group. The admin list arrives via `Res<Admins>`. On skip, the next plugin can still handle the message |
| `impl_scene!` and `.on` | Picks the first matching `(current step, message)` pair. If nothing matches, audit, access check, and typing indicator never run |
| `audit` | Outer layer observes success, denial, or error. `/cancel` is registered inside audit and outside the media permission check |
| `authorize` | Local checks for owner, request ID, and confirmation expiry run before checking permissions. Check errors propagate to the application. Denial ends dispatch even if the rejection handler returns `Pass` |
| `typing` and handler | Typing indicator starts only after `Grant<MediaAdmin>` is issued. Continuation `next.run().await` is consumed by value. In the example, `Drop` marks the indicator finished even on error |

Within one router, route selection is final. Returning explicit `Change::Pass` from the matched handler passes the update to the next plugin. Guards and layers apply only to routes registered before them: moving `.on(command("cancel"), cancel)` above `.authorize` would require media permissions to cancel as well.

**Handler parameters.** The first parameter is the matcher's event, such as `Photo`. It may be followed by `Grant<G>`, then up to four [`FromContext`](../../../../crates/core/src/router/handler.rs) extractors. `Res<T>` clones a service from `D: Provides<T>`, `State<S>` clones the session, and [`Chat`](../../../../examples/admin_feature/support.rs) demonstrates a custom extractor. Matching a step does not require `S: Clone`. Extraction is synchronous and runs before async authorization; side effects belong in the handler. A `run_if` guard may request one extra parameter; access checks and middleware take one parameter, which may be a tuple.

**Ideas borrowed from other libraries.** [Bevy `run_if`](https://docs.rs/bevy_ecs/latest/bevy_ecs/schedule/trait.IntoScheduleConfigs.html#method.run_if) inspired group-level guards, [`IntoSystem`](https://docs.rs/bevy_ecs/latest/bevy_ecs/system/trait.IntoSystem.html) and [Axum `Handler<T, S>`](https://docs.rs/axum/latest/axum/handler/trait.Handler.html#about-type-parameter-t) inspired parameter inference via signature markers, and [Axum `route_layer`](https://docs.rs/axum/latest/axum/struct.Router.html#method.route_layer) inspired running middleware after route selection. None of these crates are dependencies. In Relega, the [route tree and selected continuation](../../../../crates/core/src/router/plan.rs) have distinct concrete types. On targets with atomic pointers, `Arc<H>` shares ownership of a handler of type `H`. [On ESP32-C3](esp32.md#handler-ownership), the selected continuation receives a clone of the handler itself. In both cases the concrete handler type is preserved.

**Verification.** `cargo run --locked --example admin_feature` exercises the allow, deny, and pass branches. The [DSL tests](../../../../tests/dsl/main.rs) and [re-confirmation test](../../../../tests/dsl/confirmation.rs) reuse the same module. Replies go through `Execute<SendMessage>` on a local client. Typing indicators, photo saves, and clears are recorded in a log. The confirmation ID comes from `update_id`, and expiry is checked against the message timestamp. The example checks permissions and step revision in memory; it does not prevent duplicate external effects after a crash.

### Where a plugin's responsibility ends

The session owner calls `ChatActor::receive` with one `Update`, and the program decides the transition. [Session keys and the local registry](session-actors.md) decide which updates flow through a single `ChatActor`, while [polling](polling.md) drives update intake. The [client](client.md) executes effects. The [testing DSL](../testing/conversation.md) calls the same `receive` and asserts both the outcome and outgoing requests.

### Diagnostics on misuse

Erroneous downstream programs were checked individually on Rust 1.100.1. Missing-trait hints come from [`diagnostic::on_unimplemented`](https://doc.rust-lang.org/reference/attributes/diagnostics.html#the-diagnosticon_unimplemented-attribute). Scene rules preserve source spans for identifiers and expressions.

| Mistake | Error span | Diagnostic |
| --- | --- | --- |
| Omit authorization for `Grant<Admin>` | `.on(text, delete)` | E0277, hinting to add `.authorize(check, denied)` and place the grant argument right after the event |
| Handle text with a photo handler | Handler name in `.on(text, upload)` | E0277, `invalid handler for event` and expected type `Text` |
| Install `Help` without its service | `.plugin(Help)` | E0277, <code>the bot's dependencies `()` do not provide `HelpText`</code> |
| Pass a plugin for a different session | `.plugin(Help)` | E0277, <code>cannot install `Help` for this bot</code>, followed by expected `S, E, D` |
| Typo `Idel` | Left-hand side of rule | E0599, compiler suggests `Idle` |
| Pass an integer for `name: String` | Field value itself | E0308, <code>expected `String`, found integer</code> |

The workspace includes positive and negative doctests, without pinning exact compiler output verbatim. `macro_rules!` provides a fallback syntax error, but does not validate the state graph or accumulate multiple diagnostics in a single pass. Reference points are [Axum's `debug_handler`](https://docs.rs/axum/latest/axum/attr.debug_handler.html) and [trybuild UI tests](https://docs.rs/trybuild/latest/trybuild/). Until those requirements arise, we stick to standard Rust patterns, guards, and expressions.

### Cost of static composition

The [benchmark](../../../../tests/dispatch_cost.rs) compares two ways to register identical `update_id` checks. Each run takes the median of nine series of 200,000 calls. Below are the ranges across two local runs on an Apple M4 Max with Rust 1.100.1 in release profile, using `black_box` and a single `poll` of a ready result.

| Registration | `dispatch` Future size | First rule matched | Last rule matched | No match |
| --- | ---: | ---: | ---: | ---: |
| 8 `.plugin` calls | 456 B | 11–16 ns | 12–19 ns | 12–18 ns |
| Tuple of 8 | 136 B | 3–6 ns | 6–9 ns | 6–10 ns |
| 32 `.plugin` calls | 1800 B | 36–54 ns | 41–60 ns | 39–60 ns |
| 4 groups of 8 | 208 B | 5–8 ns | 22–33 ns | 21–33 ns |

In a chain, the outer call awaits the nested `dispatch`. In a tuple group, one `async fn` awaits each branch sequentially, allowing their states to share stack space. Large modules benefit from grouping related commands. The table measures the `Future` size and simple checks only; it says nothing about network latency, Tokio task overhead, JSON cost, cold compile times, or live bot throughput.

```sh
cargo test --release --locked -p relega --test dispatch_cost -- --ignored --nocapture
cargo relega test testing
cargo relega test client
cargo relega check
```

## Alternatives considered

**[Warp Filter](https://docs.rs/warp/0.4.4/warp/trait.Filter.html) and [Tower ServiceBuilder](https://docs.rs/tower/0.5.3/tower/builder/struct.ServiceBuilder.html).** Strong examples of concrete-type composition and explicit layer ordering; we adopt that technique. [Tower Service](https://docs.rs/tower/0.5.3/tower/trait.Service.html) fits transport boundaries where readiness and limits matter, while a narrower `Plugin` fits handlers choosing between passing and changing session state.

**[teloxide and dptree](https://docs.rs/dptree/latest/dptree/fn.type_check.html).** Dispatch trees and argument extraction are ergonomic for routing, but `DependencyMap` compatibility is checked at runtime. Public Relega plugins require compile-time errors at registration. [Requester](https://docs.rs/teloxide-core/latest/teloxide_core/requests/trait.Requester.html) bundles many methods into one trait, whereas `Execute<R>` limits mocks to the operations actually used.

**[Axum State and FromRef](https://docs.rs/axum/latest/axum/extract/struct.State.html#for-library-authors) or [Frunk HList](https://docs.rs/frunk/latest/frunk/hlist/struct.HCons.html#method.get).** The former suits projecting services out of a named `D`. A heterogeneous list would accumulate types as plugins are installed, but index-based lookup and ambiguity between two identical types worsen error messages. Here services are wired up before registering plugins.

**[statig](https://docs.rs/statig/0.4.1/statig/) and [smlang](https://docs.rs/smlang/0.8.0/smlang/#transition-dsl).** `statig` models states as methods with event delegation to parent states—well suited for nested screens. `smlang` uses `State + Event [guard] / action = Target` tables—well suited for closed protocols with fixed event sets. In Telegram, a handler often needs to pass an unrelated command to the next feature while staying on its current step, so `match` with explicit `Pass` suffices for the first version. A complex state machine can live inside a single plugin.

**[Poise command](https://docs.rs/poise/latest/poise/macros/attr.command.html#internals) and [teloxide BotCommands](https://docs.rs/teloxide/0.17.0/teloxide/utils/command/trait.BotCommands.html).** Function attributes and enum derives help parse arguments and generate help text. In Relega, the procedural macro derives only scene steps; rules and handler expressions stay in `macro_rules!`-based `impl_scene!`.

**A `Vec<Box<dyn Handler>>` for all plugins.** The [initial design](../../rejected/architecture/bot-dsl.md) allowed arbitrary runtime composition, which requires erasing concrete handler types and their futures. A statically typed program gives diagnostics at registration time and preserves context borrowing.

## Consequences

`S`, `E`, and `D` form a compact module boundary. A plugin can be tested with a single Telegram method mocked and compiled against a real client without touching routes. Service availability is verified at installation, and `Grant<G>` proves authorization for a specific turn.

Program structure is fixed at compile time. Switching between pipelines at runtime requires a shared enum or a condition inside a plugin. Monomorphizations and future sizes grow with chain depth; tuple grouping reduces depth as shown in the benchmark.

An unmatched rule passes the update to the next plugin. In a closed domain protocol, an exhaustive `match` helps catch forgotten variants. Running an effect and committing the next session remain separate steps. [Admission guarantees](polling.md) are bounded to process memory.

The [room plugin](../../../../examples/room/src/lib.rs) illustrates the order. A failed enqueue leaves the prior state in place. Once enqueued, the actor may change state even if the socket later fails. The proposed [durable effect path](../../proposed/architecture/durable-turns.md#effects) would persist outgoing work with a domain decision and dispatch it separately. Replaying a live handler could repeat an external call.
