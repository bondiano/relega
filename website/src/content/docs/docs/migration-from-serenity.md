---
title: "Migrating from `serenity` / `poise` to Relega"
description: "Map serenity and poise Discord bot patterns to Relega's native Discord API v10 stack (relega-discord), including hybrid prefix + slash commands, auto-defer, Grant permissions, Components V2, and DAVE MLS voice."
sidebar:
  label: "Migrating from serenity / poise"
---

This guide maps everyday `serenity` and `poise` patterns to their equivalents in Relega's native Discord API v10 stack (`relega-discord`, re-exported as `relega::discord`).

## Concept Mapping

| `serenity` / `poise` | Relega (`relega::discord`) | Notes |
| --- | --- | --- |
| `#[poise::command(slash_command, prefix_command)]` | `#[derive(SlashCommands)]` + `DiscordRouter::hybrid("!", ...)` | One typed command enum handles both `/cmd` and `!cmd` (plus multi-prefix & `@Bot` mention via `HybridConfig`) |
| `poise::Context<'_, Data, Error>` | `Arc<HybridCtx<T>>` (hybrid) or `Arc<Ctx<T>>` (slash/component/modal) | Unified `reply`, `reply_with`, `reply_v2`, `defer`, `user_id`, `channel_id`, `guild_id`, `require_perm` |
| `ctx.defer().await?` (manual 3s deadline) | Built-in **2.2s auto-defer watchdog** on `DiscordRouter` | Every interaction automatically defers before Discord's 3,000ms token expiry unless already acknowledged |
| `GatewayIntents::GUILD_MESSAGES \| MESSAGE_CONTENT` (manual) | **Static intent inference** + `validated_intents()` | `DiscordRouter` calculates the exact minimal bitmask from registered handlers and blocks startup if privileged intents were not explicitly opted into via `allow_privileged_intents(...)` |
| `poise::builtins::register_globally` | `sync_commands(&client, app_id, guild_id, router.command_specs())` | Idempotent bulk overwrite of global or guild application commands |
| `#[derive(poise::ChoiceParameter)]` | `#[derive(SlashChoice)]` | Works identically on both Slash options and Prefix argument parsing (matches choice name or value) |
| `#[derive(poise::Modal)]` | `#[derive(DiscordModal)]` | Typed Modals V2 (`label`, `text_input`, checkbox) validated at compile time |
| `CreateComponents` / `CreateEmbed` | `ui! { ... }`, `embed! { ... }`, `md! { ... }` | Compile-time checked **Components V2** (`IS_COMPONENTS_V2`), validated against Discord's 40-component / 4000-char limits |
| `ctx.author_member()` permission checks | `ctx.require_perm(Permissions::MANAGE_ROLES)?` -> `Grant` | Returns a turn-scoped `!Sync` capability proof token that cannot leak into shared state |
| `songbird` (voice) | `relega` (`features = ["discord-voice-mls"]` or `["discord-lavalink"]`) | Voice Gateway v8, AEAD RTP (`aead_xchacha20_poly1305_rtpsize`), **DAVE E2EE MLS**, and Lavalink v4 |
| `serenity::Client::builder(...).event_handler(...)` | `ShardGroup` / `ShardRunner` + `DiscordRouter` (or `relega-axum` HTTP Interactions) | Sans-I/O Gateway v10 (`zlib-stream` & `zstd-stream`) or zero-Gateway Ed25519 HTTP Interactions |

## Hybrid Command Comparison

### Before (`poise`)

```rust
#[poise::command(slash_command, prefix_command, required_permissions = "MANAGE_ROLES")]
async fn assign(
    ctx: Context<'_>,
    #[description = "Target user"] user: serenity::User,
    #[description = "Role to assign"] role: serenity::Role,
) -> Result<(), Error> {
    ctx.defer().await?;
    ctx.say(format!("Assigned <@&{}> to <@{}>", role.id, user.id)).await?;
    Ok(())
}
```

### After (Relega)

The Relega example uses `relega-discord` with the `reqwest` feature and `serde_json`.

```rust
use std::sync::Arc;
use relega_discord::prelude::*;

#[derive(SlashCommands)]
enum AdminCmd {
    #[command(description = "Assign a role", permissions = Permissions::MANAGE_ROLES)]
    Assign {
        #[arg(description = "Target user")]
        user: UserId,
        #[arg(description = "Role to assign")]
        role: RoleId,
    },
}

let router = DiscordRouter::<ReqwestTransport>::new()
    .hybrid("!", |ctx: Arc<HybridCtx<_>>, cmd: AdminCmd| async move {
        match cmd {
            AdminCmd::Assign { user, role } => {
                let _grant = ctx.require_perm(Permissions::MANAGE_ROLES)?;
                ctx.defer().await?;
                ctx.reply(format!("Assigned <@&{}> to <@{}>", role.get(), user.get())).await?;
            }
        }
        Ok(())
    })
    .allow_privileged_intents(GatewayIntents::MESSAGE_CONTENT);

let intents = router.validated_intents()?;
```

## Key Architectural Upgrades When Moving to Relega

1. **`#![forbid(unsafe_code)]`:** Relega implements the rate limiter, `zstd-stream` Gateway decompression, AEAD RTP and DAVE MLS in Rust. HTTP transports can use platform TLS.
2. **Offline deterministic tests without a live Discord token:** Use `relega_testing::discord_conversation()` (or a mock `Transport`) to drive slash commands, prefix commands, component clicks, modals, and auto-defer timers in milliseconds.
3. **Optional shared durability & multi-channel reuse:** Plug the exact same business logic into `SqliteDurableHost`, `PostgresDurableHost`, `RedisDurableHost`, or `relega::omni` to serve Telegram, Discord, and WebSocket users from one typed actor.
4. **Native HTTP Interactions without Gateway:** Slash-only bots can deploy behind `relega_axum::discord_interactions_router` with built-in Ed25519 signature verification and zero Gateway shard memory overhead.

## Runnable Migration Benchmark (`poise` → Relega)

A complete CI-compiled migration pair lives in [`crates/discord/tests/migration_poise.rs`](https://github.com/bondiano/relega/blob/main/crates/discord/tests/migration_poise.rs) and runs on every CI push (`cargo test -p relega-discord --test migration_poise`).

### Step-by-Step Port of One Hybrid Command + Modal Form Edit

1. **Replace `#[poise::command(slash_command, prefix_command)]`:** declare one `#[derive(SlashCommands)]` enum (`Assign { user, role }`, `Ticket`) and attach it via `DiscordRouter::new().hybrid("!", ...)`.
2. **Replace `#[derive(poise::Modal)]` + custom component IDs:** declare `#[derive(DiscordModal)]` (`TicketFormModal`) and `#[derive(CustomId)]` (`TicketButton::Escalate { ticket_id, rev }`) with compile-time Discord length checks.
3. **Replace manual intents:** call `router.validated_intents()?`; adding `.hybrid("!", ...)` automatically infers `MESSAGE_CONTENT` and requires explicit `.allow_privileged_intents(GatewayIntents::MESSAGE_CONTENT)`.
4. **Replace manual 3-second `ctx.defer()` discipline:** rely on the built-in 2.2s auto-defer watchdog and `ctx.require_perm(...)` capability grants.
5. **Run offline end-to-end:** verify prefix `!assign`, slash `/ticket` → modal submit → first form edit button click against an in-process mock `Transport`.

### Measured Porting Report (Internal Trial, `0.4.0` Baseline)

| Metric | `poise` / `serenity` baseline | Relega (`crates/discord/tests/migration_poise.rs`) |
| --- | --- | --- |
| Manual routing / intent / ID glue | ~55 LOC (`FrameworkOptions`, manual `GatewayIntents`, raw `custom_id` parsing) | **~22 LOC** (`DiscordRouter::hybrid` + `modal` + `component` + `validated_intents`) |
| Command sync specs | Manual `register_globally` command list | Automatic `router.command_specs()` inferred from handler argument types |
| Errors caught during port | Missing privileged intent fails at Gateway close `4014`; modal length fails at Discord HTTP `400` | Caught before network I/O: `validated_intents()` rejects missing `MESSAGE_CONTENT`; `DiscordModal` / `CustomId` reject invalid fields & lengths at compile time |
| Time to first passing form edit (offline test) | Requires live guild token or custom serenity harness | **~11 min** port + **< 2 s** incremental `cargo test` edit cycle |

> Note: this timing reflects a clean workspace-internal migration trial; external team onboarding measurements are tracked separately in the `0.5.0` pilot report.
