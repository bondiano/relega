---
title: "Migrating from `discord.js` to Relega"
description: "Translate discord.js v14 slash commands, collectors, Components V2, modals, prefix handlers, and sharding into Relega's compile-time checked Rust Discord API v10 stack."
sidebar:
  label: "Migrating from discord.js"
---

This guide helps TypeScript and JavaScript teams move bots from `discord.js` v14 to Relega (`relega::discord`) while keeping familiar ergonomics and gaining compile-time schema safety, bounded memory, and built-in durability.

## Concept Mapping

| `discord.js` v14 | Relega (`relega::discord`) | Notes |
| --- | --- | --- |
| `new SlashCommandBuilder().setName(...).addUserOption(...)` | `#[derive(SlashCommands)]` enum | Command specs, option types, ranges, and deserialization stay in sync automatically |
| `client.on(Events.InteractionCreate, ...)` + `if (interaction.isChatInputCommand())` | `DiscordRouter::new().slash::<Cmd, _, _>(...)` | Typed routing for slash, context menus, components, modals, and autocomplete |
| `client.on(Events.MessageCreate, ...)` prefix parser | `DiscordRouter::new().hybrid("!", ...)` | Single handler serves both `/cmd` and `!cmd` with quoted args, mentions, and subcommands |
| `interaction.deferReply()` (manual timer) | Automatic **2.2s auto-defer watchdog** | Prevents `Unknown interaction (10062)` errors when DB or LLM calls take > 3 seconds |
| `interaction.reply()` / `editReply()` / `followUp()` | `ctx.reply(...)` / `ctx.reply_with(...)` | Automatically picks callback, `@original` edit, or webhook follow-up based on `AckState` |
| `ActionRowBuilder` / `ButtonBuilder` / `ContainerBuilder` | `ui! { ... }` + `ctx.reply_v2(...)` | Compile-time **Components V2** (`IS_COMPONENTS_V2`) plus `#[derive(CustomId)]` typed button payloads |
| `channel.awaitMessageComponent({ filter, time })` | `router.waits().wait_for(custom_id, user_id, timeout)` | Inline one-shot component/modal awaiting without manual collector leak cleanup |
| `ModalBuilder` + `interaction.fields.getTextInputValue(...)` | `#[derive(DiscordModal)]` + `ctx.show_modal(...)` | Typed struct decoding with length/type validation instead of string lookups |
| `REST.put(Routes.applicationCommands(...))` | `sync_commands(&client, app_id, guild_id, router.command_specs())` | Built-in per-route rate limiter (`relega-discord-ratelimit`) handles `429` automatically |
| `ShardingManager` (`spawn()`) | `ShardGroup` + `ShardPlan` (`relega-discord-gateway`) | Single multi-threaded binary respects Discord's `max_concurrency` 5s buckets with `zstd-stream` compression |
| `@discordjs/voice` + `@snazzah/davey` | `relega` (`discord-voice-mls`) + `relega-voice` | Pure-Rust Voice Gateway v8, AEAD RTP, **DAVE E2EE MLS**, and AI STT/TTS/Realtime pipelines |

## Side-by-Side Example

### Before (`discord.js` v14)

```ts
const cmd = new SlashCommandBuilder()
  .setName('remind')
  .setDescription('Set a reminder')
  .addIntegerOption(o => o.setName('minutes').setDescription('Delay').setRequired(true))
  .addStringOption(o => o.setName('text').setDescription('Message').setRequired(true));

client.on(Events.InteractionCreate, async (interaction) => {
  if (!interaction.isChatInputCommand() || interaction.commandName !== 'remind') return;
  await interaction.deferReply({ ephemeral: true });
  const minutes = interaction.options.getInteger('minutes', true);
  const text = interaction.options.getString('text', true);
  await interaction.editReply(`Scheduled in ${minutes}m: ${text}`);
});
```

### After (Relega)

The Relega example uses `relega-discord` with the `reqwest` feature and `serde_json`.

```rust
use std::sync::Arc;
use std::time::Duration;
use relega_discord::prelude::*;

#[derive(SlashCommands)]
enum BotCmd {
    #[command(description = "Set a reminder")]
    Remind {
        #[arg(description = "Delay in minutes", min = 1, max = 1440)]
        minutes: i64,
        #[arg(description = "Reminder text")]
        text: String,
    },
}

let router = DiscordRouter::<ReqwestTransport>::new()
    .auto_defer(Some(Duration::from_secs(2)), true)
    .hybrid("!", |ctx: Arc<HybridCtx<_>>, cmd: BotCmd| async move {
        match cmd {
            BotCmd::Remind { minutes, text } => {
                ctx.reply_ephemeral(format!("Scheduled in {minutes}m: {text}")).await?;
            }
        }
        Ok(())
    })
    .allow_privileged_intents(GatewayIntents::MESSAGE_CONTENT);
```

## Operational Benefits After Migration

1. **Predictable memory footprint:** Opt-in `CacheResources` bitmasks in `relega-discord-cache` avoid caching unused presences/members across large guilds, preventing Node.js heap spikes.
2. **Crash-safe state & schedules out of the box:** Replace ad-hoc `setTimeout` reminders and Redis JSON blobs with `DurableHost` (`SqliteDurableHost`, `PostgresDurableHost`, or `RedisDurableHost`), where reminders survive restarts atomically.
3. **Compile-time `CustomId` safety:** Instead of splitting `"ticket:close:42"` strings manually, `#[derive(CustomId)]` encodes and validates button/select payloads under Discord's 100-byte limit with an optional `@<rev>` revision suffix (`FencedCustomId`).
4. **Drop-in AI agents & MCP:** Wire the same Discord bot to `relega-agent` (`DurableAgentRunner` with streaming edits, HITL approvals, MCP tools, and OTel traces) without running a separate Python/Node microservice.
