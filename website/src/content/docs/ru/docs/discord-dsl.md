---
title: "Compile-time DSL для Discord"
description: "Макросы relega-macros без внешних зависимостей переносят статические проверки Relega на Discord API v10. Некорректные имена слэш-команд, превышение 100 байт в customid…"
---

Макросы `relega-macros` без внешних зависимостей переносят статические проверки Relega на Discord API v10. Некорректные имена слэш-команд, превышение 100 байт в `custom_id`, вложенные контейнеры Components V2, больше 5 кнопок в ряду и сломанные модальные окна отлавливаются на этапе `cargo build`.

## Слэш-команды, выборы и контекстные меню

```rust
use relega::discord::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, SlashChoice)]
enum DeployEnv {
    #[choice(name = "Staging", value = "staging")]
    Staging,
    #[choice(name = "Production", value = "prod")]
    Production,
}

#[derive(Debug, SlashCommands)]
enum OpsCmd {
    #[command(description = "Запустить деплой релиза", permissions = Permissions::MANAGE_GUILD)]
    Deploy {
        #[arg(description = "Целевое окружение")]
        env: DeployEnv,
        #[arg(description = "Тег релиза", autocomplete)]
        tag: Option<String>,
    },
    #[command(description = "Показать статус кластера")]
    Status,
}

#[derive(Debug, ContextCommands)]
enum ModMenu {
    #[context(user, name = "Проверить участника")]
    InspectMember(UserId),
    #[context(message, name = "В архив")]
    ArchiveMessage(MessageId),
}
```

Компилятор проверяет имена (`1..=32` строчных ASCII-символа), описания (`1..=100` символов), лимит опций (`<= 25`), выборов (`1..=25`) и порядок обязательных аргументов перед опциональными. Функция `sync_commands` синхронизирует список команд с Discord API.

## Типизированные `CustomId` и Modals V2 (`DiscordModal`)

```rust
use relega::discord::{CustomId, DiscordModal};

#[derive(Clone, Copy, Debug, PartialEq, Eq, CustomId)]
#[custom_id(prefix = "ops")]
enum OpsButton {
    Approve { deploy_id: u64 },
    Cancel(u64),
}

#[derive(Debug, DiscordModal)]
#[modal(id = "deploy_approval", title = "Подтверждение релиза")]
struct ApprovalModal {
    #[field(label = "Причина изменения", style = "paragraph", min = 5, max = 500)]
    reason: String,
    #[field(label = "Написать в #releases?", kind = "checkbox")]
    notify: bool,
    #[field(label = "Ссылка на задачу")]
    ticket: Option<String>,
}
```

- `#[derive(CustomId)]` гарантирует, что сериализованный идентификатор (включая ревизию `@<rev>` в `FencedCustomId<T>`) укладывается в 100 байт.
- `#[derive(DiscordModal)]` строит **Modals V2** (`Label` `type: 18` с `TextInput`, `Checkbox`, `RadioGroup`, `Select`, `FileUpload`) и разбирает ответ пользователя в поля структуры.

## Components V2 (`ui!`), `embed!`, `md!` и `discord_dialog!`

```rust
use relega::discord::{discord_dialog, embed, md, ui};
use relega::discord::types::UserId;

let tree = ui! {
    container(accent = 0x58_65F2) {
        section(accessory = button(primary, "ops:approve:42", "Выкатить")) {
            text("## Релиз v2.4.0"),
        },
        separator(divider = true, spacing = small),
        row {
            button(danger, "ops:cancel:42", "Отмена"),
            link_button("https://example.com", "Список изменений"),
        }
    }
};

let card = embed! {
    title: "Release Notes",
    description: "Все проверки прошли",
    color: 0x00_FF88,
    field("Среда", "Production", inline: true),
};

let line = md![
    bold("Деплой"), " от ", user(UserId::new(42)), " ", ts(1_700_000_000, R), "\n",
    subtext("автоматика relega")
];

discord_dialog! {
    ReleaseWizard {
        id: "rel",
        ephemeral: true,
        step Review {
            title: "Проверка релиза",
            action Approve("ok", "Подтвердить"),
            action Abort("no", "Отменить"),
        },
        step Shipped {
            title: "Опубликовано",
        }
    }
}
```

## `DiscordRouter`, авто-defer до 3 секунд и защита привилегированных интентов

`DiscordRouter` статически вычисляет минимальный набор `GatewayIntents` по подключённым обработчикам и не допускает запуска с привилегированными интентами (`MESSAGE_CONTENT`, `GUILD_MEMBERS`, `GUILD_PRESENCES`) без явного вызова `.allow_privileged_intents(...)`:

```rust
use std::time::Duration;
use relega::discord::{DiscordRouter, types::Permissions};

let router = DiscordRouter::new()
    .auto_defer(Some(Duration::from_millis(2_200)), true)
    .slash::<OpsCmd, _, _>(|ctx, cmd| async move {
        let _grant = ctx.require_perm(Permissions::MANAGE_GUILD)?;
        // Если обработчик выполняется дольше 2,2 с, Ctx автоматически отправит DEFERRED ACK,
        // чтобы уложиться в жёсткий лимит Discord 3 секунды, а ctx.reply() прозрачно
        // обновит исходный ответ взаимодействия.
        ctx.reply(format!("Executed {cmd:?}")).await
    });
```

## Гибридные prefix и slash команды (`HybridCtx`)

Один и тот же enum `#[derive(SlashCommands)]` может обслуживать и нативные слэш-команды `/deploy prod v2.0`, и текстовые команды `!deploy prod v2.0` (а также упоминание `@Bot deploy prod v2.0`) через `.hybrid(...)` и `.hybrid_with_config(...)`:

```rust
use std::sync::Arc;
use relega::discord::prelude::*;

let router = DiscordRouter::new()
    .hybrid_with_config(
        HybridConfig::new("!").with_prefix(".").with_mention_prefix(UserId::new(999)),
        |ctx: Arc<HybridCtx<_>>, cmd: OpsCmd| async move {
            ctx.defer().await?; // Defer интеракции на slash или индикатор набора на prefix
            ctx.reply(format!("Handled {cmd:?} (slash={})", ctx.is_slash())).await
        },
    )
    .allow_privileged_intents(GatewayIntents::MESSAGE_CONTENT);
```

Разбор префиксных аргументов автоматически опирается на `SlashCommandSpec`: поддерживаются строки в кавычках (`"несколько слов"`), упоминания пользователей, каналов и ролей (`<@id>`, `<#id>`, `<@&id>`), варианты `#[derive(SlashChoice)]` по имени или значению, вложенные `#[derive(SlashSubCommands)]` и захват остатка строки для последнего текстового аргумента.

## Оффлайн-тесты через `discord_conversation()`

`relega-testing` (`features = ["discord"]`) прогоняет слэш-команды, автодополнение, клики Components V2, отправку Modals V2, лимит ACK 3 секунды, флаг `EPHEMERAL` и REST-запросы полностью без сети:

```rust
use relega_testing::discord_conversation;
use serde_json::json;

let mut conv = discord_conversation(router).with_locale("ru");
conv.slash("deploy", &[("env", json!("prod"))])
    .await
    .expect_ack_within_3s()
    .expect_ephemeral()
    .expect_v2_components()
    .expect_reply_contains("Release");
```
