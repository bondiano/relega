---
title: "Омниканальные общие акторы (Telegram, Discord, Slack, Web и внешние каналы)"
description: "Один stateful-актор, один enum команд (#[derive(OmniCommands)]) и один экран или диалог (OmniScreen, OmniForm, omni_dialog!) работают сразу в Telegram, Discord, Slack, Web и сторонних канальных крейтах."
sidebar:
  label: "Омниканальные акторы (Telegram, Discord, Slack, Web)"
---

В Relega можно написать **одного stateful-актора**, **один enum команд (`#[derive(OmniCommands)]`)** и **один экран или диалог (`OmniScreen`, `OmniForm`, `omni_dialog!`)**, а затем запустить их сразу в **Telegram**, **Discord**, **Slack**, **Web** и любом стороннем канальном адаптере. Связка аккаунтов через одноразовый `/link <code>` переносит живую сессию между платформами, настройки под конкретный канал задаются через `ChannelOptions` и `ChannelOptionExt`, а `ChannelCapabilities` автоматически адаптирует экраны под ограничения канала.

## Изоляция фич

Крейт `relega-omni` (реэкспорт `relega::omni`) держит все каналы опциональными:

- `features = ["omni"]`: нейтральное ядро (`OmniActor`, `OmniRuntime`, `ChannelId`, `ChannelUserId`, `OmniChannelAdapter`, `ChannelCapabilities`, `IdentityLinker`, `OmniScreen`, `OmniForm`, `OmniRichText` и Web JSON адаптер).
- `features = ["omni-telegram"]`: адаптер Telegram `Update`, спецификации `BotCommand`, рендеринг HTML и `InlineKeyboardMarkup` (без крейтов Discord и Slack).
- `features = ["omni-discord"]`: адаптер Discord `InteractionEnvelope`, `SlashCommandSpec`, Components V2 `Container` и Modals V2 (без крейтов Telegram и Slack).
- `features = ["omni-slack"]`: нативный [`relega-slack`](https://github.com/bondiano/relega/blob/main/crates/slack/README.md) (`SlackChannelAdapter`, Block Kit, модалки `views.open`, Events API с HMAC-SHA256 `slack_webhook_router`, Socket Mode `run_socket_mode`, коалесцированный стриминг `chat.update` и `assistant.threads.setStatus`).
- `features = ["omni-all"]` — подключает адаптеры Telegram, Discord и Web. Для встроенных раннеров используйте `omni-runners`, для Slack добавьте `omni-slack`.

## Открытая модель каналов (`ChannelId` и `ChannelCapabilities`)

Начиная с v0.3.0, идентификатор канала открыт для расширения: `ChannelId(Cow<'static, str>)` (`pub type OmniChannel = ChannelId;`) со встроенными константами `TELEGRAM`, `DISCORD`, `WEB`, `SLACK`, `WHATSAPP` и `MATRIX`, а также конструкторами `ChannelId::from_static` и `ChannelId::try_new` для сторонних крейтов.

- **Унифицированные идентификаторы:** `ChannelUserId { channel, id }` с конструкторами `telegram(i64)`, `discord(u64)`, `slack(&str)`, `web(&str)`, `whatsapp(&str)`, `matrix(&str)` и `custom(channel, id)`.
- **Расширяемые опции каналов:** `ChannelOptions` объединяет встроенные поля Telegram/Discord/Web с картой расширений `BTreeMap<ChannelId, Value>`, доступной через трейт `ChannelOptionExt` (`with_ext` / `ext::<SlackOptions>()`).
- **Деградация экранов по возможностям:** адаптер реализует `OmniChannelAdapter` и объявляет `ChannelCapabilities` (стратегия стриминга `NativeDraft | EditInPlace | None`, лимит длины сообщения, лимиты кнопок на экран и ряд, размер callback, поддержка редактирования, ephemeral, тредов, реакций, вложений и форм). Функция `adapt_screen_to_capabilities` автоматически упрощает экраны и HITL-карточки для платформ с жёсткими лимитами вроде `WhatsApp` (до 3 кнопок) или Matrix (текстовый фолбэк).

## Один актор на все каналы

Чтобы исключить Telegram при сборке для другой платформы, задайте `default-features = false` для `relega`. Здесь `OmniBot` регистрирует диалог, обрабатывает обе команды и задаёт настройки Slack. Добавьте `relega-omni` как прямую зависимость, так как на него ссылаются макросы. Поместите оба блока Rust в `src/lib.rs` и запустите `cargo test`.

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git", default-features = false, features = ["omni-slack"] }
relega-omni = { git = "https://github.com/bondiano/relega.git" }
serde = { version = "1", features = ["derive"] }

[dev-dependencies]
relega-storage = { git = "https://github.com/bondiano/relega.git" }
relega-testing = { git = "https://github.com/bondiano/relega.git", features = ["omni"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use relega::omni::prelude::*;
use relega::slack::SlackOptions;
use serde::{Deserialize, Serialize};

#[derive(Debug, OmniCommands)]
enum DeskCommand {
    /// Создать обращение
    Open {
        /// Тема обращения
        subject: String,
    },
    /// Показать текущее обращение
    Status,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct TicketState {
    subject: String,
    urgent: bool,
}

omni_dialog! {
    TicketWizard for TicketState {
        id: "tkt",
        initial: Open,
        window Open("open") {
            view: |state, _ctx, ui| {
                ui.title("Активное обращение")
                    .text(format!("{} {}", state.subject, if state.urgent { "P1" } else { "" }))
                    .buttons(|row| {
                        row.primary(TicketWizardAction::OpenEscalate, "P1")
                            .primary(TicketWizardAction::OpenClose, "Закрыть");
                    })
                    .options(
                        ChannelOptions::new()
                            .with_telegram(|t| t.disable_notification = true)
                            .with_discord(|d| d.ephemeral = true)
                            .with_ext::<SlackOptions>(|s| s.ephemeral = true)
                            .with_web(|w| w.event_tag = Some("ticket.opened".into())),
                    );
            };
            on action Escalate("esc") => |state, _ctx| {
                state.urgent = true;
                OmniNav::stay()
            };
            on action Close("cls") => |state, _ctx| {
                state.subject.clear();
                OmniNav::goto(TicketWizardStep::Resolved)
            };
        }
        window Resolved("done") {
            view: |_state, _ctx, ui| {
                ui.title("Обращение закрыто");
            };
        }
    }
}

fn support_bot() -> OmniBot<TicketState, DeskCommand> {
    OmniBot::new()
        .dialog(TicketWizard)
        .on_command_sync(|state, ctx, cmd| match cmd {
            DeskCommand::Open { subject } => {
                state.subject = subject;
                state.urgent = false;
                ctx.open_dialog::<TicketWizard>();
            }
            DeskCommand::Status => ctx.reply(state.subject.clone()),
        })
}
```

## Нативный адаптер Slack (`relega-slack`)

Зарегистрируйте `SlackChannelAdapter` через `OmniRuntime::register_adapter`, чтобы экраны `OmniScreen`, формы `OmniForm`, HITL-карточки и стриминг AI-агента работали напрямую в Slack:

- **Events API и интеракции (`events`):** роутер Axum (`slack_webhook_router`) с проверкой `X-Slack-Signature` (HMAC-SHA256 за постоянное время) и 5-минутным окном против replay, автоматическим ответом на `url_verification` и декодированием slash-команд, block actions и отправленных модалок.
- **Socket Mode (`socket-mode`):** исходящее WebSocket-подключение (`run_socket_mode`) через `apps.connections.open` с мгновенным ACK конвертов и переподключением с backoff без публичного HTTPS-входа.
- **Block Kit и стриминг (модуль `block_kit`, фича `omni`):** проекция `OmniScreen` в блоки `header` / `section` (`mrkdwn`) / `actions`, `OmniForm` в модалки `views.open`, а живых потоков агента в `chat.postMessage` и коалесцированный `chat.update` (плюс опциональный `assistant.threads.setStatus`).

## Связывание аккаунтов через `/link <code>`

`OmniRuntime` включает `IdentityLinker<S>` поверх любого `relega-storage::KeyValueStore` (`MemoryStore`, `SqliteStore`, `PostgresStore`, `RedisStore`):

1. Пользователь отправляет `/link` в Telegram, Discord, Slack или Web. Рантайм переносит текущее состояние сессии под общий ключ `OmniKey::LinkedAccount(account_id)` и выдаёт одноразовый код `RLG-XXXX-XXXX` с ограниченным TTL.
2. На другой платформе пользователь вводит `/link RLG-XXXX-XXXX`. `IdentityLinker::complete_link` атомарно гасит токен через `KeyValueStore::get_versioned` и `compare_and_delete` (исключая повторное использование при гонке) и привязывает оба канала к одному аккаунту.
3. Все дальнейшие запросы из Telegram, Discord, Slack и Web читают и обновляют одно и то же состояние актора в базе.

## Рендеринг по каналам

| Примитив | Telegram | Discord | Slack | Web |
| --- | --- | --- | --- | --- |
| `OmniRichText` | Экранированный `ParseMode::Html` | Экранированный Markdown | Экранированный `mrkdwn` | HTML и plain text |
| `OmniScreen` | HTML и `InlineKeyboardMarkup` | Components V2 `Container` и ряды кнопок | Block Kit `header` / `section` / `actions` | JSON-структура экрана |
| `OmniForm` | Пошаговые текстовые вопросы | Modals V2 (`Label` и `TextInput`) | Модальное окно (`views.open`) | JSON-схема формы |
| Живой стриминг | `sendMessageDraft` (`NativeDraft`) | Коалесцированный edit (`EditInPlace`) | `chat.postMessage` + `chat.update` (`EditInPlace`) | WebSocket-фреймы (`NativeDraft`) |
| `#[derive(OmniCommands)]` | `BotCommand` (`setMyCommands`) | `SlashCommandSpec` (`sync_commands`) | Слэш-команды (`SlackSlashCommand`) | Парсер `/cmd` |
| Нативный доступ | `ctx.as_telegram()` | `ctx.as_discord()` | `SlackOptions` / `raw_payload` | `ctx.as_web()` |

## Оффлайн-тестирование через `omni_conversation()`

В `relega-testing` (`features = ["omni"]`) один тест переключается между каналами прямо по ходу сценария:

```rust
#[tokio::test]
async fn ticket_follows_linked_accounts() {
    use relega_storage::MemoryStore;
    use relega_testing::omni_conversation;

    let runtime = OmniRuntime::new(support_bot(), MemoryStore::default());
    let mut conv = omni_conversation(runtime);
    conv.as_telegram(10, 100)
        .send("/open vpn-down").await
        .expect_screen_renders_all_channels();

    conv.send("/link").await;
    let code = conv.extract_link_code();
    conv.as_discord(Some(5), 6, 200)
        .send(format!("/link {code}")).await
        .expect_linked();

    conv.send("/link").await;
    let web_code = conv.extract_link_code();
    conv.as_web("desk", "alex")
        .send(format!("/link {web_code}")).await
        .expect_linked();
    conv.send("/status").await.expect_reply_contains("vpn-down");
}
```

Полный рабочий пример с SQLite, Telegram, Discord и Axum Web лежит в [`examples/omnichannel`](https://github.com/bondiano/relega/blob/main/examples/omnichannel/README.md), а интеграционные тесты Slack в [`crates/slack/tests/slack_e2e.rs`](https://github.com/bondiano/relega/blob/main/crates/slack/tests/slack_e2e.rs).
