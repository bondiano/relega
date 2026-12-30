---
title: "Scaling Up I: Large Codebase"
description: "Organize large Relega bots into clean feature modules and workspace crates with scoped sub-routers, trait-bounded Provides<T> dependencies, and modular DSLs."
sidebar:
  label: "Scaling I: Large Codebase"
---

When a bot outgrows a single `main.rs`, keeping all commands, callbacks, database queries, and flows in one file quickly turns every change into merge conflict bait. Relega's static composition model lets you split a bot into isolated feature modules — or separate workspace crates — while preserving compile-time checking of dependencies, permissions, `allowed_updates`, and command menus.

## Recommended Module Layout

Group files by **domain feature** rather than by technical layer (`handlers/`, `keyboards/`, `filters/`). Each feature owns its commands, callbacks, sub-router, and tests:

```text
src/
├── main.rs            # Wire transport, storage, AppDeps, root Router, and intake
├── deps.rs            # AppDeps struct + Provides<T> impls
├── session.rs         # Session enum/struct + VersionedSessionCodec
├── auth.rs            # Admin/Staff Grant<T> checkers
└── features/
    ├── mod.rs         # Mount all feature routers in declaration order
    ├── onboarding.rs  # /start, deep links, initial scene/flow
    ├── catalog.rs     # Inline catalog, live dialog!, CallbackData
    ├── billing.rs     # Telegram Stars / fiat checkout + pre-checkout
    └── admin.rs       # Staff commands guarded by .authorize(...)
```

For multi-team bots, promote `features/*` into workspace crates (`bot-billing`, `bot-catalog`, `bot-admin`) that depend only on `relega` (or `relega-core` + `relega-telegram-client`) and your domain traits — zero circular imports back to the binary crate.

## Decoupling Feature Modules with `Provides<T>`

Instead of passing a monolithic concrete `AppState` struct into every feature module, bound feature routers on trait constraints (`D: Provides<Telegram> + Provides<BillingRepo> + Sync`):

```rust
use std::sync::Arc;
use relega::bot::Provides;
use relega::telegram::prelude::*;

#[derive(Clone)]
pub struct AppDeps {
    pub api: Telegram,
    pub billing: Arc<BillingRepo>,
    pub admins: Arc<AdminList>,
}

impl Provides<Telegram> for AppDeps {
    fn provide(&self) -> &Telegram {
        &self.api
    }
}

impl Provides<Arc<BillingRepo>> for AppDeps {
    fn provide(&self) -> &Arc<BillingRepo> {
        &self.billing
    }
}
```

Now `features/billing.rs` knows nothing about `AppDeps` or `AdminList`:

```rust
use std::sync::Arc;
use relega::bot::Provides;
use relega::telegram::prelude::*;

pub fn router<D>() -> impl Plugin<Session, BotError, D, Update>
where
    D: Provides<Telegram> + Provides<Arc<BillingRepo>> + Sync,
{
    Router::new()
        .on(command("pay"), start_payment)
        .on(command("refund"), request_refund)
        .run_if(private)
}
```

If you later add a new `Res<Metrics>` extractor inside `billing.rs` and forget to implement `Provides<Metrics>` on `AppDeps`, `cargo build` rejects the root assembly immediately — no runtime dependency-injection panics. See [Dependency Injection & Permissions](/relega/docs/dependency-injection/) for full `Provides<T>` and `Grant<T>` patterns.

## Composing Sub-Routers with `.scope()` and `.mount()`

Assemble features in `features/mod.rs` using `.scope("name", child)` (or `.mount(child)`). Remember that Relega evaluates routes **strictly in declaration order**:

```rust
use relega::telegram::prelude::*;

pub fn root_router<D>() -> impl Plugin<Session, BotError, D, Update>
where
    D: Provides<Telegram>
        + Provides<Arc<BillingRepo>>
        + Provides<Arc<AdminList>>
        + Sync,
{
    Router::new()
        // 1. Specific commands, payments, and scoped feature modules first
        .scope("admin", admin::router().authorize(check_admin, on_denied))
        .scope("billing", billing::router())
        .scope("catalog", catalog::router())
        .scope("onboarding", onboarding::router())
        // 2. Fallback / free-text handlers last
        .on(text, fallback::on_text)
        // 3. Shared cross-cutting layers wrap matched routes outside-in
        .layer(default_command_usage_layer())
        .layer(auto_callback_answer())
}
```

Why `.scope("billing", ...)` beats flat registration in large codebases:

- **Structured diagnostics:** every matched turn records `RouteMatch` (`group_path: ["billing"]`, `leaf`, `handler`) inside `TurnScope`, `tracing` spans, and `Registry::route_heatmap(true)`.
- **Scoped guards and middleware:** `.run_if(private)`, `.authorize(check_admin, on_denied)`, and `.layer(audit_layer)` apply only to routes inside that sub-router.
- **Static metadata rollup:** `Program::metadata()` merges update kinds and `BotCommands` definitions across all mounted sub-routers and plugins automatically, keeping `allowed_updates` and `setMyCommands` exact as features are added or removed.

## Splitting Commands, Callbacks, Flows, and Dialogs

### Disjoint Callback Prefixes

Give each feature its own `#[derive(CallbackData)]` enum with a distinct short `prefix`:

```rust
#[derive(CallbackData, Debug, Clone)]
#[callback(prefix = "cat")]
pub enum CatalogCb {
    Page(u32),
    Open(u64),
}

#[derive(CallbackData, Debug, Clone)]
#[callback(prefix = "bill")]
pub enum BillingCb {
    Confirm(u64),
    Cancel(u64),
}
```

The derive macro enforces separator isolation and Telegram's 64-byte UTF-8 payload budget at compile time, and `callback_data::<CatalogCb>()` never accidentally swallows a `"bill:..."` button click.

### Fast Dispatch Tables for Large Command or Prefix Sets

When a single router registers dozens of sibling commands or callback prefixes, use `Router::on_commands`, `Router::on_callback_prefixes`, `Router::on_keyed`, or `Router::on_prefixes` to dispatch directly by key without linear matcher chains.

### Organizing Multi-Step State Machines

- **Short 1–2 step prompts:** keep local `WaitHandle` continuations inside the owning feature module (see [Short Waits & Scenes](/relega/docs/scenes/)).
- **Long-lived workflows:** register each feature's `Flow` into one shared `FlowRegistry` and mount `FlowRegistryPlugin` after explicit command routes (see [Persistent Flows](/relega/docs/flows/)).
- **Single-message UIs:** define each screen family as its own `dialog!` / `DialogSpec` and navigate between them with nested subdialogs (see [Live-Message Dialogs](/relega/docs/dialogs/)).

## Testing Feature Modules in Isolation

Because each feature router only demands the `Provides<T>` traits it actually uses, you can test `billing::router()` offline with `relega_testing::conversation()` and a tiny test dependency struct — without booting the whole bot, Postgres, or unrelated features. See [Testing](/relega/docs/testing/).
