---
title: "Compile-time DSL для Discord"
description: "Слэш-команды, модальные окна, компоненты и гибридные маршруты Discord с офлайн-тестами."
---

`relega-macros` проверяет имена команд, описания модальных окон и структуру компонентов при компиляции. Динамические значения `custom_id` проверяются ещё и при кодировании, включая лимит в 100 байт после добавления ревизии.

Поместите примеры ниже по порядку в один файл `src/lib.rs`. Макросы ссылаются на крейты Discord напрямую. Последний тест запускается командой `cargo test`.

```toml
[dependencies]
relega-discord = { git = "https://github.com/bondiano/relega.git", default-features = false, features = ["reqwest"] }
relega-discord-types = { git = "https://github.com/bondiano/relega.git" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"

[dev-dependencies]
relega-testing = { git = "https://github.com/bondiano/relega.git", features = ["discord"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

## Слэш-команды, выборы и контекстные меню

```rust
use relega_discord::prelude::*;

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

Компилятор проверяет имена команд и опций (от 1 до 32 символов из набора `a-z`, `0-9`, `-`, `_`), описания (`1..=100` символов), лимит опций (`<= 25`), выборов (`1..=25`) и порядок обязательных аргументов перед опциональными. Для регистрации выполните `sync_commands(&client, app_id, guild_id, &specs).await?`.

## Типизированные `CustomId` и Modals V2 (`DiscordModal`)

```rust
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
- `#[derive(DiscordModal)]` строит **Modals V2** (`Label` `type: 18` с `TextInput`, `Checkbox`, `ColorPicker`) и разбирает ответ пользователя в поля структуры.

## Components V2 (`ui!`), `embed!`, `md!` и `discord_dialog!`

```rust
#[test]
fn build_message() {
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

    let summary = embed! {
        title: "Release Notes",
        description: "Все проверки прошли",
        color: 0x00_FF88,
        field("Среда", "Production", inline: true),
    };

    let line = md![
        bold("Деплой"), " от ", user(UserId::new(42)), " ", ts(1_700_000_000, R), "\n",
        subtext("автоматика relega")
    ];
    assert_eq!(tree.len(), 1);
    assert_eq!(summary.title.as_deref(), Some("Release Notes"));
    assert!(line.contains("<@42>"));
}

discord_dialog! {
    dialog ReleaseWizard {
        id: "rel",
        ephemeral: true,
        steps {
            Review {
                title: "Проверка релиза",
                actions: [Approve("ok", "Подтвердить"), Abort("no", "Отменить")]
            },
            Shipped {
                title: "Опубликовано",
                actions: []
            }
        }
    }
}
```

## `DiscordRouter`, авто-defer до 3 секунд и защита привилегированных интентов

`DiscordRouter` статически вычисляет минимальный набор `GatewayIntents` по подключённым обработчикам и не допускает запуска с привилегированными интентами (`MESSAGE_CONTENT`, `GUILD_MEMBERS`, `GUILD_PRESENCES`) без явного вызова `.allow_privileged_intents(...)`:

```rust
use std::time::Duration;

fn slash_router() -> DiscordRouter<ReqwestTransport> {
    DiscordRouter::new()
        .auto_defer(Some(Duration::from_millis(2_200)), true)
        .slash::<OpsCmd, _, _>(|ctx, cmd| async move {
            let _grant = ctx.require_perm(Permissions::MANAGE_GUILD)?;
            // Если обработчик выполняется дольше 2,2 с, Ctx автоматически отправит DEFERRED ACK,
            // чтобы уложиться в жёсткий лимит Discord 3 секунды, а ctx.reply() прозрачно
            // обновит исходный ответ взаимодействия.
            ctx.reply(format!("Executed {cmd:?}")).await
        })
}
```

## Гибридные prefix и slash команды (`HybridCtx`)

Один и тот же enum `#[derive(SlashCommands)]` может обслуживать и нативные слэш-команды `/deploy prod v2.0`, и текстовые команды `!deploy prod v2.0` (а также упоминание `@Bot deploy prod v2.0`) через `.hybrid(...)` и `.hybrid_with_config(...)`:

```rust
use std::sync::Arc;

fn hybrid_router() -> DiscordRouter<ReqwestTransport> {
    DiscordRouter::new()
        .hybrid_with_config(
            HybridConfig::new("!").with_prefix(".").with_mention_prefix(UserId::new(999)),
            |ctx: Arc<HybridCtx<_>>, cmd: OpsCmd| async move {
                ctx.defer().await?; // Defer интеракции на slash или индикатор набора на prefix
                ctx.reply(format!("Handled {cmd:?} (slash={})", ctx.is_slash())).await
            },
        )
        .allow_privileged_intents(GatewayIntents::MESSAGE_CONTENT)
}
```

Разбор префиксных аргументов автоматически опирается на `SlashCommandSpec`: поддерживаются строки в кавычках (`"несколько слов"`), упоминания пользователей, каналов и ролей (`<@id>`, `<#id>`, `<@&id>`), варианты `#[derive(SlashChoice)]` по имени или значению, вложенные `#[derive(SlashSubCommands)]` и захват остатка строки для последнего текстового аргумента.

## Оффлайн-тесты через `discord_conversation()`

`relega-testing` (`features = ["discord"]`) прогоняет слэш-команды, автодополнение, клики Components V2, отправку Modals V2, лимит ACK 3 секунды, флаг `EPHEMERAL` и REST-запросы полностью без сети:

```rust
#[tokio::test]
async fn deploy_replies_with_a_private_screen() {
    use relega_testing::discord_conversation;
    use serde_json::json;

    let router = DiscordRouter::new().slash::<OpsCmd, _, _>(|ctx, _cmd| async move {
        let components = ReleaseWizard::render_components(ReleaseWizardStep::Review, "Release", 1);
        ctx.reply_v2(components, true).await
    });
    let mut conv = discord_conversation(router).with_locale("ru");
    conv.slash("deploy", &[("env", json!("prod"))])
        .await
        .expect_ack_within_3s()
        .expect_ephemeral()
        .expect_v2_components()
        .expect_reply_contains("Release");
}
```
