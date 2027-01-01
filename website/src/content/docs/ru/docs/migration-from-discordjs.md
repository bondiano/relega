---
title: "Миграция с `discord.js` на Relega"
description: "Перенос slash-команд, коллекторов, Components V2, модальных окон, prefix-обработчиков и шардирования из discord.js v14 в стек Discord API v10 на Rust в Relega."
sidebar:
  label: "Миграция с discord.js"
---

Руководство помогает перевести ботов с `discord.js` v14 на Relega (`relega::discord`), сохранив привычную эргономику и получив проверку схем при компиляции, предсказуемое потребление памяти и встроенную персистентность.

## Карта соответствия

| `discord.js` v14 | Relega (`relega::discord`) | Примечания |
| --- | --- | --- |
| `new SlashCommandBuilder().setName(...).addUserOption(...)` | `#[derive(SlashCommands)]` enum | Схемы регистрации, типы опций, ограничения и разбор аргументов всегда синхронизированы |
| `client.on(Events.InteractionCreate, ...)` + `isChatInputCommand()` | `DiscordRouter::new().slash::<Cmd, _, _>(...)` | Типизированная маршрутизация для slash, контекстных меню, компонентов, модалок и автодополнения |
| Ручной разбор префикса в `Events.MessageCreate` | `DiscordRouter::new().hybrid("!", ...)` | Один обработчик обслуживает `/cmd` и `!cmd` с кавычками, упоминаниями и подкомандами |
| Ручной `interaction.deferReply()` | Встроенный **таймер авто-defer на 2.2 с** | Защищает от ошибки `Unknown interaction (10062)`, когда запрос к БД или LLM идёт дольше 3 секунд |
| `interaction.reply()` / `editReply()` / `followUp()` | `ctx.reply(...)` / `ctx.reply_with(...)` | Сам выбирает callback, редактирование `@original` или follow-up по `AckState` |
| `ActionRowBuilder` / `ButtonBuilder` / `ContainerBuilder` | `ui! { ... }` + `ctx.reply_v2(...)` | Проверка **Components V2** (`IS_COMPONENTS_V2`) на компиляции и `#[derive(CustomId)]` для полезной нагрузки кнопок |
| `channel.awaitMessageComponent({ filter, time })` | `router.waits().wait_for(custom_id, user_id, timeout)` | Одноразовое ожидание клика или модалки без ручной очистки коллекторов |
| `ModalBuilder` + `interaction.fields.getTextInputValue(...)` | `#[derive(DiscordModal)]` + `ctx.show_modal(...)` | Декодирование в типизированную структуру с проверкой длины и типов |
| `REST.put(Routes.applicationCommands(...))` | `sync_commands(&client, app_id, guild_id, router.command_specs())` | Встроенный помаршрутный лимитер (`relega-discord-ratelimit`) сам обрабатывает `429` |
| `ShardingManager` (`spawn()`) | `ShardGroup` + `ShardPlan` (`relega-discord-gateway`) | Один многопоточный бинарник соблюдает 5-секундные окна `max_concurrency` и сжатие `zstd-stream` |
| `@discordjs/voice` + `@snazzah/davey` | `relega` (`discord-voice-mls`) + `relega-voice` | Voice Gateway v8, AEAD RTP, **DAVE E2EE MLS** на чистом Rust и голосовые AI-пайплайны |

## Пример до и после

### До (`discord.js` v14)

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

### После (Relega)

Для этого примера нужны `relega-discord` с фичей `reqwest` и `serde_json`.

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

## Что меняется в эксплуатации

1. **Предсказуемая память:** битовая маска `CacheResources` в `relega-discord-cache` не хранит лишние статусы и участников крупных серверов, убирая скачки кучи, характерные для Node.js.
2. **Устойчивые состояния и расписания:** вместо `setTimeout` и ручной сериализации в Redis подключается `DurableHost` (`SqliteDurableHost`, `PostgresDurableHost` или `RedisDurableHost`), в котором таймеры атомарно переживают рестарт.
3. **Безопасные `CustomId`:** вместо ручного разбора строк вроде `"ticket:close:42"` макрос `#[derive(CustomId)]` кодирует и валидирует данные кнопок в пределах лимита 100 байт с необязательным суффиксом ревизии `@<rev>` (`FencedCustomId`).
4. **Встроенные AI-агенты и MCP:** тот же Discord-бот подключается к `relega-agent` (`DurableAgentRunner` со стриминговым редактированием, подтверждениями HITL, инструментами MCP и трассировкой OTel) без отдельного микросервиса на Python или Node.js.
