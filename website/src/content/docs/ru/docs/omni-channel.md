---
title: "Омниканальные общие акторы (Telegram + Discord + Web)"
description: "В Relega можно написать одного stateful-актора, один enum команд (#[derive(OmniCommands)]) и один экран или диалог (OmniScreen, OmniForm, omnidialog!), а затем запустить их…"
sidebar:
  label: "Омниканальные акторы (Telegram + Discord + Web)"
---

В Relega можно написать **одного stateful-актора**, **один enum команд (`#[derive(OmniCommands)]`)** и **один экран или диалог (`OmniScreen`, `OmniForm`, `omni_dialog!`)**, а затем запустить их сразу в **Telegram**, **Discord** и **Web**. Связка аккаунтов через одноразовый `/link <code>` переносит живую сессию между каналами, а тонкие настройки под конкретную платформу задаются через `ChannelOptions` и прямой доступ к нативным контекстам `as_telegram()`, `as_discord()` и `as_web()`.

## Изоляция фич

Крейт `relega-omni` (реэкспорт `relega::omni`) держит все каналы опциональными:

- `features = ["omni"]`: нейтральное ядро (`OmniActor`, `OmniRuntime`, `IdentityLinker`, `OmniScreen`, `OmniForm`, `OmniRichText` и Web JSON адаптер).
- `features = ["omni-telegram"]`: адаптер Telegram `Update`, спецификации `BotCommand`, рендеринг HTML и `InlineKeyboardMarkup` (без крейтов Discord).
- `features = ["omni-discord"]`: адаптер Discord `InteractionEnvelope`, `SlashCommandSpec`, Components V2 `Container` и Modals V2 (без крейтов Telegram).
- `features = ["omni-all"]`: все три канала одновременно в одном рантайме.

## Один актор на три канала

```rust
use std::future::{Future, ready};
use relega::omni::prelude::*;
use relega_storage::MemoryStore;
use serde::{Deserialize, Serialize};

#[derive(Debug, OmniCommands)]
enum DeskCommand {
    /// Создать тикет, доступный во всех связанных каналах
    Open {
        /// Тема обращения
        subject: String,
    },
    /// Показать текущий статус
    Status,
}

omni_dialog! {
    TicketWizard {
        id: "tkt",
        step Open {
            title: "Активный тикет",
            action Escalate("esc", "Повысить до P1"),
            action Close("cls", "Закрыть"),
        },
        step Resolved {
            title: "Тикет закрыт",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct TicketState {
    subject: Option<String>,
    priority: String,
    rev: u64,
}

struct SupportDesk;

impl OmniActor for SupportDesk {
    type State = TicketState;

    fn handle(
        &self,
        state: &mut Self::State,
        ctx: &OmniCtx,
        event: OmniEvent,
    ) -> impl Future<Output = ()> + Send {
        if let Some(Ok(DeskCommand::Open { subject })) = event.parse_command::<DeskCommand>() {
            state.subject = Some(subject.clone());
            state.priority = String::from("normal");
            state.rev += 1;
            let screen = TicketWizard::render_screen(
                TicketWizardStep::Open,
                &format!("Тема: {subject}"),
                state.rev,
            )
            // Дополнительные настройки под конкретные каналы без ветвления логики:
            .with_options(
                ChannelOptions::new()
                    .with_telegram(|t| t.disable_notification = true)
                    .with_discord(|d| {
                        d.ephemeral = true;
                        d.accent_color = Some(0x58_65F2);
                    })
                    .with_web(|w| w.event_tag = Some(String::from("ticket.opened"))),
            );
            ctx.screen(screen);
        }
        ready(())
    }
}
```

## Связывание аккаунтов через `/link <code>`

`OmniRuntime` включает `IdentityLinker<S>` поверх любого `relega-storage::KeyValueStore` (`MemoryStore`, `SqliteStore`, `PostgresStore`, `RedisStore`):

1. Пользователь отправляет `/link` в Telegram, Discord или Web. Рантайм переносит текущее состояние сессии под общий ключ `OmniKey::LinkedAccount(account_id)` и выдаёт одноразовый код `RLG-XXXX-XXXX` с ограниченным TTL.
2. На другой платформе пользователь вводит `/link RLG-XXXX-XXXX`. `IdentityLinker::complete_link` атомарно гасит токен через `KeyValueStore::get_versioned` и `compare_and_delete` (исключая повторное использование при гонке) и привязывает оба канала к одному аккаунту.
3. Все дальнейшие запросы из Telegram, Discord и Web читают и обновляют одно и то же состояние актора в базе.

## Рендеринг по каналам

| Примитив | Telegram | Discord | Web |
| --- | --- | --- | --- |
| `OmniRichText` | Экранированный `ParseMode::Html` | Экранированный Markdown | HTML и plain text |
| `OmniScreen` | HTML и `InlineKeyboardMarkup` | Components V2 `Container` и ряды кнопок | JSON-структура экрана |
| `OmniForm` | Пошаговые текстовые вопросы | Modals V2 (`Label` и `TextInput`) | JSON-схема формы |
| `#[derive(OmniCommands)]` | `BotCommand` (`setMyCommands`) | `SlashCommandSpec` (`sync_commands`) | Парсер `/cmd` |
| Нативный доступ | `ctx.as_telegram()` | `ctx.as_discord()` | `ctx.as_web()` |

## Оффлайн-тестирование через `omni_conversation()`

В `relega-testing` (`features = ["omni"]`) один тест переключается между каналами прямо по ходу сценария:

```rust
use relega_testing::omni_conversation;

let mut conv = omni_conversation(runtime);
conv.as_telegram(10, 100).send("/open vpn-down").await.expect_screen_renders_all_channels();
conv.send("/link").await;
let code = conv.extract_link_code();

conv.as_discord(Some(5), 6, 200)
    .send(format!("/link {code}"))
    .await
    .expect_linked();
conv.as_web("desk", "alex").send("/status").await;
```

Полный рабочий пример с SQLite, Telegram, Discord и Axum Web лежит в [`examples/omnichannel`](https://github.com/bondiano/relega/blob/main/examples/omnichannel/README.md).
