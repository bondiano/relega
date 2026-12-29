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

#[derive(Clone)]
struct AppDeps {
    api: Telegram,
    db: DbPool,
    i18n: Catalog,
}

impl Provides<Telegram> for AppDeps {
    fn provide(&self) -> &Telegram { &self.api }
}
impl Provides<DbPool> for AppDeps {
    fn provide(&self) -> &DbPool { &self.db }
}
impl Provides<Catalog> for AppDeps {
    fn provide(&self) -> &Catalog { &self.i18n }
}
```

Any handler anywhere in your router, scene, or mounted plugin can extract just the services it needs via `Res<T>` (and `Ctx`, which extracts from `Provides<Telegram>` automatically):

```rust
async fn my_bookings(Res(db): Res<DbPool>, ctx: Ctx) -> BotResult {
    let Some(user_id) = ctx.sender_id() else {
        return Ok(Change::Pass);
    };
    let bookings = db.list_bookings(user_id).await?;
    ctx.answer(format_bookings(&bookings)).await?;
    Ok(Change::Handled)
}
```

- **Adding a new service never breaks unrelated handlers.** Only handlers that extract `Res<NewService>` care about `Provides<NewService>`.
- **Zero-boilerplate single-service bots:** `impl<T> Provides<T> for T` is built in, so `Bot::new(api)` satisfies `Provides<Telegram>` with no wrapper struct.
- **Compile-time diagnostics:** mounting a plugin that needs `Res<DbPool>` onto a `Bot` whose `Deps` does not implement `Provides<DbPool>` produces a targeted compiler error naming the missing service.

:::tip
Need two distinct services of the same underlying type (for example a read-only replica pool and a primary write pool)? Wrap them in distinct newtypes (`struct ReadDb(Pool)` and `struct WriteDb(Pool)`) and implement `Provides` for each.
:::

## Capability proofs with `Grant<T>`

Instead of repeating `if !is_admin(user)` checks inside handlers — or forgetting one on a new route — attach `.authorize(check, on_deny)` to a router or scene:

```rust
use relega::telegram::prelude::*;

struct MediaAdmin {
    collection_id: i64,
}

enum Denial {
    MissingRight,
    Expired,
}

async fn media_access(Res(perms): Res<Permissions>, ctx: Ctx) -> Result<Access<MediaAdmin, Denial>, BotError> {
    let Some(user_id) = ctx.sender_id() else {
        return Ok(Access::Deny(Denial::MissingRight));
    };
    match perms.collection_for(user_id).await? {
        Some(collection_id) => Ok(Access::Allow(MediaAdmin { collection_id })),
        None => Ok(Access::Deny(Denial::MissingRight)),
    }
}

async fn no_rights(reason: Denial, ctx: Ctx) -> BotResult {
    let msg = match reason {
        Denial::MissingRight => "No media permissions",
        Denial::Expired => "Confirmation expired",
    };
    ctx.answer_alert(msg).await?;
    Ok(Change::Handled)
}

async fn clear_collection(admin: Grant<MediaAdmin>, ctx: Ctx) -> BotResult {
    // Unreachable unless `media_access` returned `Access::Allow` on THIS turn.
    let collection_id = admin.collection_id;
    ctx.answer(format!("Cleared collection #{collection_id}")).await?;
    Ok(Change::Handled)
}

let admin_routes = Router::new()
    .on(command("clear"), clear_collection)
    .authorize(media_access, no_rights);
```

Key invariants enforced by the type system:

1. **Handlers requiring `Grant<MediaAdmin>` cannot be mounted outside `.authorize(...)`.** Attempting to register `clear_collection` without a matching authorization guard fails to compile.
2. **Grants cannot leak across turns.** `Grant<T>` is `!Sync` and `!Clone` with a private payload accessed via `Deref` or `.get()`, so attempting to store `Grant<MediaAdmin>` inside a `Session: Sync` struct fails to compile (verified in `tests/compile_fail`).
3. **Denial is terminal.** When `media_access` returns `Access::Deny(reason)`, `on_deny` runs and dispatch stops — control never falls through to lower-priority routes.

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

Because plugins depend on traits (`Execute<SendMessage>`, `Provides<DbPool>`) rather than concrete network clients, tests assemble the exact same `Router` / `Bot` with fake services and a local recording client — see [Testing Guide](/relega/docs/testing/) and [`examples/admin_feature/admin.rs`](https://github.com/bondiano/relega/blob/main/examples/admin_feature/admin.rs).
