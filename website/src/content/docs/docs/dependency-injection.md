---
title: "Dependency Injection & Permissions"
description: "Relega separates application services, user session state, single-turn data, and authorization capability proofs into four distinct, statically checked lifetimes. Missing…"
---

Relega separates application services, user session state, single-turn data, and authorization capability proofs into four distinct, statically checked lifetimes. Missing dependencies or missing permission checks fail at **`cargo build` time** — never with a runtime `TypeMap` panic in production.

## Four explicit lifetimes

![Four lifetimes in Relega and the compile-time Grant<T> boundary](/relega/diagrams/d2/13-di-lifetimes-grants.svg)

Look at the dashed edge in the graph: `Grant<T>` is minted per turn by `.authorize(...)` and flows directly into the matched handler via `Deref`, while the compiler rejects storing it inside an actor's `Sync` `State<S>`.

| Lifetime | Mechanism | Persisted? | Rules |
| --- | --- | --- | --- |
| **Application services** | `Provides<T>` + `Res<T>` extractor | No | Injected once in `Bot::new(deps)`. Shared across all actors; never serialized |
| **Actor session state** | `State<S>` extractor | Optional (via `VersionedSessionStore`) | Owned by one actor per `SessionKey`; updated only on `Ok(Change::Set(next))` |
| **Single-turn facts** | [`TurnScope`](https://github.com/bondiano/relega/blob/main/crates/core/src/scope.rs) | No | Holds per-update metadata (active locale, `RouteMatch`, `BotFullInfo`, callback-answer state); dropped when the turn finishes |
| **Single-turn capability proof** | [`Grant<T>`](https://github.com/bondiano/relega/blob/main/crates/core/src/router.rs) | **Forbidden by compiler** | Minted by `.authorize(check, on_deny)`. `!Sync` and `!Clone` with a private inner value so storing a grant inside a `Sync` session does not compile |

## Injecting services (`Provides<T>` & `Res<T>`)

Define a dependency struct for your bot's shared resources (database pool, Telegram client, i18n catalog, metrics handle) and implement `Provides<T>` for each service:

```rust
use relega::telegram::prelude::*;
use std::sync::Arc;
use std::collections::HashMap;

type Bookings = Arc<HashMap<i64, Vec<String>>>;

#[derive(Clone)]
struct AppDeps {
    api: Telegram,
    db: Bookings,
}

impl Provides<Telegram> for AppDeps {
    fn provide(&self) -> &Telegram { &self.api }
}
impl Provides<Bookings> for AppDeps {
    fn provide(&self) -> &Bookings { &self.db }
}
```

Any handler anywhere in your router, scene, or mounted plugin can extract just the services it needs via `Res<T>` (and `Ctx`, which extracts from `Provides<Telegram>` automatically):

Put this handler in the same module as `AppDeps` and `Bookings`.

```rust
async fn my_bookings(_: Command, Res(db): Res<Bookings>, ctx: Ctx) -> BotResult {
    let Some(user_id) = ctx.sender_id() else {
        return Ok(Change::Pass);
    };
    let bookings = db.get(&user_id).map(Vec::as_slice).unwrap_or_default();
    ctx.answer(format!("Bookings: {}", bookings.len())).await?;
    Ok(Change::Handled)
}
```

- **Adding a new service never breaks unrelated handlers.** Only handlers that extract `Res<NewService>` care about `Provides<NewService>`.
- **Zero-boilerplate single-service bots:** `impl<T> Provides<T> for T` is built in, so `Bot::new(api)` satisfies `Provides<Telegram>` with no wrapper struct.
- **Compile-time diagnostics:** mounting a plugin that needs `Res<Bookings>` onto a `Bot` whose `Deps` does not implement `Provides<Bookings>` produces a targeted compiler error naming the missing service.

:::tip
Need two distinct services of the same underlying type (for example a read-only replica pool and a primary write pool)? Wrap them in distinct newtypes (`struct ReadDb(Pool)` and `struct WriteDb(Pool)`) and implement `Provides` for each.
:::

## Capability proofs with `Grant<T>`

Instead of repeating `if !is_admin(user)` checks inside handlers — or forgetting one on a new route — attach `.authorize(check, on_deny)` to a router or scene:

```rust
use relega::telegram::prelude::*;
use std::collections::BTreeMap;
use std::sync::Arc;

type Permissions = Arc<BTreeMap<i64, i64>>;

struct MediaAdmin {
    collection_id: i64,
}

async fn media_access(
    (Res(perms), ctx): (Res<Permissions>, Ctx),
) -> Result<Access<MediaAdmin, ()>, BotError> {
    let collection = ctx.sender_id().and_then(|id| perms.get(&id));
    Ok(match collection {
        Some(&collection_id) => Access::Allow(MediaAdmin { collection_id }),
        None => Access::Deny(()),
    })
}

async fn no_rights(_: (), ctx: Ctx) -> BotResult {
    ctx.answer("No media permissions").await?;
    Ok(Change::Handled)
}

async fn show_collection(_: Command, admin: Grant<MediaAdmin>, ctx: Ctx) -> BotResult {
    let collection_id = admin.collection_id;
    ctx.answer(format!("Collection #{collection_id}")).await?;
    Ok(Change::Handled)
}

fn admin_routes<D>() -> impl Plugin<(), BotError, D>
where
    D: Provides<Telegram> + Provides<Permissions> + Sync,
{
    Router::new()
        .on(command("collection"), show_collection)
        .authorize(media_access, no_rights)
}
```

Key invariants enforced by the type system:

1. **Handlers requiring `Grant<MediaAdmin>` cannot be mounted outside `.authorize(...)`.** Attempting to register `show_collection` without a matching authorization guard fails to compile.
2. **Grants cannot leak across turns.** `Grant<T>` is `!Sync` and `!Clone` with a private payload accessed via `Deref` or `.get()`, so attempting to store `Grant<MediaAdmin>` inside a `Session: Sync` struct fails to compile (verified in [`router.rs`](https://github.com/bondiano/relega/blob/main/crates/core/src/router.rs)).
3. **Denial ends route selection.** On `Access::Deny(())`, `no_rights` runs and the protected handler is skipped. Returning `Change::Handled` here also stops the plugin chain.

## Custom per-turn extractors (`FromContext`)

Implement `FromContext<S, D, M>` to build domain-specific extractors that read the incoming update, borrowed session, dependencies, or `TurnScope` without cloning state:

```rust
use relega::bot::Context;
use relega::telegram::model::Update;
use relega::router::FromContext;

struct UpdateId(i64);

impl<S, D: Sync> FromContext<S, D, Update> for UpdateId {
    fn from_context(ctx: &Context<'_, S, D, Update>, _update: &Update) -> Self {
        Self(ctx.update.update_id)
    }
}
```

## Testing with stubbed dependencies

Because plugins depend on traits (`Execute<SendMessage>`, `Provides<Bookings>`) rather than concrete network clients, tests assemble the exact same `Router` / `Bot` with fake services and a local recording client — see [Testing Guide](/relega/docs/testing/) and [`examples/admin_feature/admin.rs`](https://github.com/bondiano/relega/blob/main/examples/admin_feature/admin.rs).
