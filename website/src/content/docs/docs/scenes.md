---
title: "Short Waits & Scenes"
description: "Relega offers two lightweight ways to handle multi-turn interactions without pulling in a flow database: short waits (WaitHandle) for quick follow-up questions inside a…"
---

Relega offers two lightweight ways to handle multi-turn interactions without pulling in a flow database: **short waits** (`WaitHandle`) for quick follow-up questions inside a handler, and **scenes** (`scene!`, `#[derive(Scene)]`, `impl_scene!`) for explicit enum state machines.

:::tip
Need multi-step interactions to survive process restarts or manage single-message interactive screens? Move up to [Persistent Flows](/relega/docs/flows/) or [Live-Message Dialogs](/relega/docs/dialogs/).
:::

## Short waits (`WaitHandle`)

A short wait lets a handler arm a continuation for the actor's next matching update **without blocking the actor's receive loop or holding an async task suspended in memory**:

```rust
use std::time::Duration;
use relega::telegram::prelude::*;
use relega::wait::wait_text;

async fn ask_name(_: Command, wait: WaitHandle<String, Telegram>, ctx: Ctx) -> BotResult<String> {
    ctx.answer("What is your name?").await?;
    wait.arm::<BotError>(
        wait_text()
            .then(|name: String, next: Context<'_, String, Telegram>| {
                let reply = Ctx::<Telegram>::from_context(&next, next.update);
                async move {
                    reply.answer(format!("Hello, {name}!")).await?;
                    Ok(Change::Set(name))
                }
            })
            .timeout(Duration::from_secs(60)),
    );
    Ok(Change::Handled)
}
```

### Built-in wait matchers

All [`WaitSpec`](https://github.com/bondiano/relega/blob/main/crates/core/src/wait.rs) extractors work under `#![no_std]` + `alloc`:

| Wait matcher | Extracts |
| --- | --- |
| `wait_any()` | Any incoming `Update` |
| `wait_text()` | Non-command plain text (`String`) |
| `wait_hears(TextPattern)` | Text matching `Exact`, `OneOf`, `Prefix`, `Suffix`, `Contains`, `Wildcard`, or `Custom` |
| `wait_command(name)` / `wait_commands([...])` | Parsed `Command` |
| `wait_message()` | Any `Message` |
| `wait_callback()` / `wait_callback_matching(pattern)` | `CallbackQuery` |
| `wait_photo()` / `wait_audio()` / `wait_video()` / `wait_voice()` | Corresponding media payload |
| `wait_number::<T>(min, max)` | Validated numeric input within inclusive bounds |
| `wait_email()` | Validated email string (`is_valid_email`) |
| `wait_choice(ChoiceSpec)` | Typed button or text choice (pairs with `ChoicePrompt`) |
| `wait_successful_payment()` | `SuccessfulPayment` |
| `wait_for(pred)` / `wait_for_map(f)` | Custom predicate or extractor |

### Bypass, misses, and timeouts

![How WaitSlot intercepts updates before the Router while telegram_wait_bypass forwards commands and payment queries](/relega/diagrams/d2/08-update-dispatch-router.svg)

- **Default bypass (`telegram_wait_bypass`):** if a user sends a fresh slash command (such as `/cancel`), a `shipping_query`, or a `pre_checkout_query` that the armed wait did not ask for, the update bypasses the wait and reaches your normal `Router` while the wait stays armed. Customize with `.bypass_when(...)`.
- **Unexpected input:** supply `.on_miss(...)` to prompt the user ("Please enter a valid email") without disarming the wait. Without `.on_miss`, unexpected ordinary messages stay unhandled and do not fall through to lower routes.
- **Monotonic attempt IDs (`WaitAttemptId`):** every armed wait gets a monotonic ID so a stale timeout firing after a replacement wait can never cancel the newer wait.
- **Persistence boundary:** armed `WaitHandle` continuations live in actor RAM only and are cleared on process restart.

## Stateful scenes

When a conversation has several named states with distinct data per state, model it as a Rust enum where invalid transitions are unrepresentable.

### Pure transitions (`scene!` and `impl_scene! ... on Event => Effect`)

A pure scene performs **zero I/O** and returns [`Transition<S, F>`](https://github.com/bondiano/relega/blob/main/crates/core/src/scene.rs) (`Pass`, `Stay(effect)`, or `Go(next_state, effect)`). The exact same state machine runs across Telegram, WebSockets, Discord, and `#![no_std]` ESP32 firmware:

```rust
use relega_core::scene;
use relega_core::scene::Transition::{Go, Stay};

scene! {
    #[derive(Debug, PartialEq)]
    enum Profile { Idle, AskName, Confirm { name: String }, Ready { name: String } }
    on &str => &'static str {
        Idle, "/name" => Go(Profile::AskName, "Enter your name:"),
        AskName, "" => Stay("Name cannot be empty."),
        AskName, input => Go(Profile::Confirm { name: input.into() }, "Save this name? (yes/no)"),
        Confirm { name }, "yes" => Go(Profile::Ready { name: name.clone() }, "Saved!"),
        Confirm { .. }, "no" => Go(Profile::AskName, "Try another name:"),
    }
}
```

See [`examples/shared/profile.rs`](https://github.com/bondiano/relega/blob/main/examples/shared/profile.rs) for a pure scene shared verbatim across five adapters.

### Async stage routing (`#[derive(Scene)]` + `impl_scene!`)

For Telegram (or custom-event) scenes whose handlers run async I/O, middleware, and permission checks, derive `#[derive(Scene)]` and bind each stage to its own routes with `impl_scene!`:

```rust
use relega::telegram::prelude::*;

#[derive(Scene, Default, Clone)]
#[scene(name = "admin_media")]
enum Media {
    #[default]
    Idle,
    Upload,
}

async fn start_upload(_: Command, ctx: Ctx) -> BotResult<Media> {
    ctx.answer("Send a photo").await?;
    Ok(Change::Set(Media::Upload))
}

async fn received(_: Photo, ctx: Ctx) -> BotResult<Media> {
    ctx.answer("Photo received").await?;
    Ok(Change::Set(Media::Idle))
}

fn media_routes() -> impl Plugin<Media, BotError, Telegram> {
    impl_scene! {
        Media {
            Idle => { command("media") => start_upload, },
            Upload => { photo => received, },
        }
    }
}
```

- `#[derive(Scene)]` generates a fieldless `MediaStage` enum; `session.stage()` selects the active stage without cloning variant fields.
- `impl_scene!` produces a normal `Plugin`, so `.authorize(...)`, `.layer(...)`, `.run_if(...)`, and `.mount(...)` compose identically to `Router`.
- Persist scene state across restarts by backing your `Registry` with [`VersionedSessionStore`](/relega/docs/storage/#4-versioned-sessions-and-shared-stores).

See [`examples/admin_feature/admin.rs`](https://github.com/bondiano/relega/blob/main/examples/admin_feature/admin.rs) for the complete runnable scene example.
