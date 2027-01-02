---
title: "Миграция с `serenity` / `poise` на Relega"
description: "Сопоставление шаблонов serenity и poise со стеком Discord API v10 в Relega (relega-discord): гибридные prefix и slash команды, авто-defer, права Grant, Components V2 и голос DAVE MLS."
sidebar:
  label: "Миграция с serenity / poise"
---

Руководство сопоставляет привычные приёмы `serenity` и `poise` с возможностями встроенного стека Discord API v10 в Relega (`relega-discord`, реэкспортирован как `relega::discord`).

## Карта соответствия

| `serenity` / `poise` | Relega (`relega::discord`) | Примечания |
| --- | --- | --- |
| `#[poise::command(slash_command, prefix_command)]` | `#[derive(SlashCommands)]` + `DiscordRouter::hybrid("!", ...)` | Один типизированный enum обслуживает и `/cmd`, и `!cmd` (плюс несколько префиксов и упоминание `@Bot` через `HybridConfig`) |
| `poise::Context<'_, Data, Error>` | `Arc<HybridCtx<T>>` (гибрид) или `Arc<Ctx<T>>` (slash/компоненты/модалки) | Единые методы `reply`, `reply_with`, `reply_v2`, `defer`, `user_id`, `channel_id`, `guild_id`, `require_perm` |
| Ручной `ctx.defer().await?` до дедлайна 3 с | Встроенный **таймер авто-defer на 2.2 с** в `DiscordRouter` | Каждая интеракция автоматически отправляет defer до истечения 3000 мс, если ответ ещё не отправлен |
| Ручной подбор `GatewayIntents::GUILD_MESSAGES \| MESSAGE_CONTENT` | **Статический вывод интентов** + `validated_intents()` | `DiscordRouter` вычисляет минимальную битовую маску по обработчикам и останавливает запуск без явного `allow_privileged_intents(...)` |
| `poise::builtins::register_globally` | `sync_commands(&client, app_id, guild_id, router.command_specs())` | Идемпотентная массовая синхронизация глобальных или серверных команд |
| `#[derive(poise::ChoiceParameter)]` | `#[derive(SlashChoice)]` | Одинаково работает для опций Slash и разбора текстовых prefix-аргументов (по имени или значению) |
| `#[derive(poise::Modal)]` | `#[derive(DiscordModal)]` | Типизированные Modals V2 (`label`, `text_input`, checkbox) с проверкой на этапе компиляции |
| `CreateComponents` / `CreateEmbed` | `ui! { ... }`, `embed! { ... }`, `md! { ... }` | Типизированный **Components V2** (`IS_COMPONENTS_V2`) с проверкой лимитов Discord (40 компонентов и 4000 символов) |
| Проверка прав через `ctx.author_member()` | `ctx.require_perm(Permissions::MANAGE_ROLES)?` -> `Grant` | Возвращает `!Sync`-токен подтверждения прав на время одного хода, который нельзя сохранить в глобальное состояние |
| `songbird` (голос) | `relega` (`features = ["discord-voice-mls"]` или `["discord-lavalink"]`) | Voice Gateway v8, AEAD RTP (`aead_xchacha20_poly1305_rtpsize`), **DAVE E2EE MLS** и Lavalink v4 |
| `serenity::Client::builder(...).event_handler(...)` | `ShardGroup` / `ShardRunner` + `DiscordRouter` (или `relega-axum` HTTP Interactions) | Sans-I/O Gateway v10 (`zlib-stream` и `zstd-stream`) либо HTTP Interactions с проверкой Ed25519 без Gateway |

## Сравнение гибридной команды

### До (`poise`)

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

### После (Relega)

Для этого примера нужны `relega-discord` с фичей `reqwest` и `serde_json`.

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

## Главные архитектурные отличия после перехода

1. **`#![forbid(unsafe_code)]`:** лимитер запросов, распаковка `zstd-stream` в Gateway, AEAD RTP и DAVE MLS написаны на Rust. HTTP-транспорты могут использовать системный TLS.
2. **Офлайн-тесты без живого токена Discord:** используйте `relega_testing::discord_conversation()` или тестовый `Transport`, чтобы прогонять slash- и prefix-команды, кнопки, модальные окна и таймеры авто-defer за миллисекунды.
3. **Общая персистентность и омниканальность:** ту же доменную логику можно подключить к `SqliteDurableHost`, `PostgresDurableHost`, `RedisDurableHost` или `relega::omni`, чтобы обслуживать Telegram, Discord и WebSocket из одного актора.
4. **Нативные HTTP Interactions без Gateway:** боты только на slash-командах запускаются за `relega_axum::discord_interactions_router` с проверкой подписи Ed25519 без расхода памяти на шарды Gateway.

## Исполняемый пример переноса (`poise` → Relega)

Полный пример миграции компилируется и проверяется в CI в [`crates/discord/tests/migration_poise.rs`](https://github.com/bondiano/relega/blob/main/crates/discord/tests/migration_poise.rs) (`cargo test -p relega-discord --test migration_poise`).

### Шаги переноса гибридной команды, модального окна и первой правки формы

1. **Замена `#[poise::command(slash_command, prefix_command)]`:** опишите один enum `#[derive(SlashCommands)]` (`Assign { user, role }`, `Ticket`) и подключите его через `DiscordRouter::new().hybrid("!", ...)`.
2. **Замена `#[derive(poise::Modal)]` и строковых `custom_id`:** используйте `#[derive(DiscordModal)]` (`TicketFormModal`) и `#[derive(CustomId)]` (`TicketButton::Escalate { ticket_id, rev }`) с проверкой лимитов Discord на этапе компиляции.
3. **Замена ручной маски интентов:** вызовите `router.validated_intents()?` — гибридный обработчик автоматически требует явного `.allow_privileged_intents(GatewayIntents::MESSAGE_CONTENT)`.
4. **Авто-defer и права:** используйте встроенный watchdog 2.2 с и `ctx.require_perm(...)`.
5. **Офлайн-прогон:** проверьте `!assign`, `/ticket` → отправку модального окна → нажатие кнопки эскалации формы через локальный тестовый `Transport`.

### Замеры переноса (внутренний контрольный прогон, база `0.4.0`)

| Показатель | База `poise` / `serenity` | Relega (`crates/discord/tests/migration_poise.rs`) |
| --- | --- | --- |
| Объём ручной связки и интентов | ~55 строк (`FrameworkOptions`, ручные `GatewayIntents`, разбор `custom_id`) | **~22 строки** (`DiscordRouter::hybrid` + `modal` + `component` + `validated_intents`) |
| Синхронизация команд | Ручной список в `register_globally` | Автоматический `router.command_specs()` из типов аргументов обработчиков |
| Типовые ошибки переноса | Пропущенный `MESSAGE_CONTENT` падает на Gateway `4014`; ошибки модалки на HTTP `400` | Ловятся до сети: `validated_intents()` блокирует старт без opt-in; `DiscordModal` и `CustomId` проверяются на компиляции |
| Время до первой зелёной правки формы | Требует тестовый сервер Discord или самописный harness | **~11 мин** на перенос + **< 2 с** цикл правки `cargo test` |

> Примечание: замер отражает чистый внутренний контрольный перенос; независимые замеры внешних команд фиксируются в пилотном отчёте `0.5.0`.
