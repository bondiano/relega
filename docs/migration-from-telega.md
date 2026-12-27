# Migrating from Telega (Gleam) to Relega (Rust)

[Roadmap](roadmap.md) · [Plugins & Router](roadmap/plugins.md#p2) · [Telega Parity](roadmap/parity.md)

This guide documents the deliberate behavioral differences between Telega (`telega-gleam` 4.0.1) and Relega's static plugin router, along with direct equivalents for every Telega router combinator and contract notes for M2 router API updates.

## 1. Rule Order: Declaration Order vs. Telega Reverse Order (`AC-P2.1`)

In **Relega**, every route, mounted group, and plugin runs strictly **in declaration order**, and the **first matching rule wins**.

In **Telega**, `router.on_*` prepends to an internal list so later calls take precedence over earlier ones (and text/callback routes have separate precedence).

### Broad Text Before Exact Match

Because Relega evaluates top-to-bottom, placing a broad `text` rule ahead of `exact("ping")` **shadows** `exact("ping")`:

```rust
// Broad rule wins for "ping" too because it is declared first:
let shadowed = Router::new()
    .on(text, fallback_handler)
    .on(exact("ping"), ping_handler);
```

When migrating from Telega, move broad catch-all handlers to the **bottom** as an explicit fallback:

```rust
// Exact rule runs first; unrelated text falls through to the explicit fallback:
let explicit_fallback = Router::new()
    .on(exact("ping"), ping_handler)
    .on(text, fallback_handler);
```

Both orders are verified in [`tests/p2_p3_routing_middleware.rs`](../tests/p2_p3_routing_middleware.rs).

## 2. Router Combinator Equivalents (`AC-P2.2`)

| Telega combinator | Relega equivalent | Notes |
| --- | --- | --- |
| `compose` / `merge` | `(plugin_a, plugin_b)` or `Bot::new(deps).plugin(a).plugin(b)` | Heterogeneous static tuples; zero `Box<dyn Plugin>` |
| `append` | `router.on(matcher, handler)` / `router.mount(child)` | Evaluated in exact declaration order |
| `branch` | Nested `Router::new().on(...).run_if(guard)` mounted with `.mount(...)` | If guard passes and no child matches, next group sees the original session |
| `scope` | `router.scope("billing", child)` or `child.named("billing")` | Records `RouteMatch` (`group_path`, `leaf`, `handler`) in `TurnScope` + `tracing` |
| Jump to named rejection branch | `.authorize(check, on_deny)` | Denial handler is terminal — does not fall through to fallback routes |

## 3. Matchers, Combinators, and Typed Command Arguments (`AC-P2.3`, `AC-P2.5`)

- Built-in matchers (`text`, `photo`, `album`, `command`, `commands`, `commands_for`, `exact`, `prefix`, `suffix`, `substring`, `regex` (behind optional `regex` feature), `callback`, `callback_prefix`, `callback_codec`, `has_entity`, `has_caption_entity`, `has_media`, plus all 29 Bot API update kinds) work uniformly over `&Update`.
- Custom `&Message` closures use `on_message(|msg| ...)` without writing a type annotation.
- Predicates combine with short-circuiting `and(a, b)`, `or(a, b)`, and `not(a)` (or `PredicateExt::{and, or, not}`), and matchers combine via `MatcherExt::when(predicate)` and `MatcherExt::or_else_match(other)`.
- Single-argument `FromStr` commands use `command_args::<T>("limit")` / `command_args_for::<T>("limit", "bot_name")` paired with `Router::on_result(matcher, ok_handler, usage_reply(...))`:
  - `/limit 5` passes `5` to the handler.
  - `/limit`, `/limit abc`, and `/limit 5 extra` reply with usage guidance without mutating session state.
  - `/limit@other_bot 5` passes through untouched.

## 4. Middleware, Per-Update Scope, and Typed Grants (`AC-P3.1`–`AC-P3.4`)

- **Services (`Provides<T>` / `Res<T>`):** live for the lifetime of the app; adding a new service in another module does not alter existing handlers.
- **Sessions (`State<S>`):** live per actor key across messages.
- **Per-update facts (`TurnScope`) and proofs (`Grant<T>`):** live only within one update. `Grant<T>` is `!Sync` and `!Clone` with a private payload accessed via `grant.get()` or `Deref`, so attempting to store a `Grant<T>` inside a session fails to compile.
- **Early pre-actor filters (`Registry::early_filter`):** execute before spawning an actor, loading a session, extracting keys, or durable polling admission; `EarlyAction::Stop` aborts immediately.
- **Role checks & group guards (`RoleChecker`, `RoleGuardLayer`):** cached/fresh `getChatMember` checks integrate directly with `Router::layer` and `Router::authorize`.
- **Command menus & `allowed_updates` (`P4`):** `allowed_updates` is inferred statically by default (preserving opt-in `chat_member`/`message_reaction`/`message_reaction_count` even alongside opaque matchers); `setMyCommands` is opt-in via `Polling::sync_commands(...)` or `WebhookHandle::setup_with_commands(...)` and fails startup before `on_start`.

## 5. Contract Notes for Existing M1b Callers (`T4`)

- **`Routable for Update`:** `Update::message(&self)` now exposes `&Update` rather than `&Message` so a single `Router` can match all 29 update kinds (callbacks, inline queries, reactions, payments, widgets) alongside messages. Custom `&Message` closures migrate from `|msg| ...` to `on_message(|msg| ...)`.
- **Matcher helpers (`command`, `text`, `photo`):** return typed matcher structs carrying static `PluginMeta` (`allowed_updates` + command descriptions) instead of bare function pointers. Direct helper checks use `.match_message(&msg)` (e.g. `command("media").match_message(&msg)`).
- **`Grant<G>` encapsulation:** `Grant<G>`'s inner proof is private (`!Sync`, `!Clone`) to prevent moving grants into `S: Sync` sessions; access via `Deref` (`admin.collection_id`) or `admin.get()`.
- **`Polling::start`:** remains synchronous (`Result<Running<_>, ConfigError>`) and preserves `Status::Starting` and `on_stop` failure reporting; `Execute<SetMyCommands> + Execute<DeleteMyCommands>` bounds apply only when `.sync_commands(...)` is explicitly called.
