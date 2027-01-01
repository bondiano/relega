---
title: "Миграция с Telega (Gleam) на Relega (Rust)"
description: "Перенос маршрутов, проверок доступа и аргументов команд из Telega в Relega с явным порядком правил."
sidebar:
  label: "Миграция с Telega (Gleam)"
---

В этом руководстве зафиксированы намеренные отличия в поведении между Telega (`telega-gleam` 4.0.1) и статическим плагинным роутером Relega, а также прямые аналоги комбинаторов роутера, модулей экосистемы и API рантайма Telega.

## 1. Порядок правил: порядок объявления против обратного порядка в Telega

В **Relega** каждый маршрут, смонтированная группа и плагин выполняются строго **в порядке объявления**, и побеждает **первое совпавшее правило**.

В **Telega** вызовы `router.on_*` добавляются в начало внутреннего списка, поэтому более поздние правила получают приоритет над ранними (причём у текстовых и callback-маршрутов отдельный приоритет).

### Широкое текстовое правило перед точным совпадением

Поскольку Relega проверяет правила сверху вниз, широкое правило `text`, объявленное до `exact("ping")`, **перекроет** `exact("ping")`:

```rust
use relega::telegram::prelude::*;

async fn fallback_handler(_: Text, ctx: Ctx) -> BotResult {
    ctx.answer("Try ping").await?;
    Ok(Change::Handled)
}

async fn ping_handler(_: Text, ctx: Ctx) -> BotResult {
    ctx.answer("pong").await?;
    Ok(Change::Handled)
}

// Broad rule wins for "ping" too because it is declared first:
let shadowed = Router::<(), BotError, Telegram>::new()
    .on(text, fallback_handler)
    .on(exact("ping"), ping_handler);
```

При переходе с Telega перенесите широкие перехватывающие обработчики в **конец** как явный резервный маршрут:

```rust
use relega::telegram::prelude::*;

async fn fallback_handler(_: Text, ctx: Ctx) -> BotResult {
    ctx.answer("Try ping").await?;
    Ok(Change::Handled)
}

async fn ping_handler(_: Text, ctx: Ctx) -> BotResult {
    ctx.answer("pong").await?;
    Ok(Change::Handled)
}

// Exact rule runs first; unrelated text falls through to the explicit fallback:
let explicit_fallback = Router::<(), BotError, Telegram>::new()
    .on(exact("ping"), ping_handler)
    .on(text, fallback_handler);
```

Оба порядка проверены в [`tests/routing_and_middleware.rs`](https://github.com/bondiano/relega/blob/main/tests/routing_and_middleware.rs).

## 2. Аналоги комбинаторов роутера

| Комбинатор Telega | Аналог в Relega | Примечания |
| --- | --- | --- |
| `compose` / `merge` | `(plugin_a, plugin_b)` или `Bot::new(deps).plugin(a).plugin(b)` | Разнородные статические кортежи без `Box<dyn Plugin>` |
| `append` | `router.on(matcher, handler)` / `router.mount(child)` | Выполняются строго в порядке объявления |
| `branch` | Вложенный `Router::new().on(...).run_if(guard)`, подключённый через `.mount(...)` | Если условие `guard` прошло, но ни один дочерний маршрут не сработал, следующая группа получает исходную сессию |
| `scope` | `router.scope("billing", child)` или `child.named("billing")` | Записывает `RouteMatch` (`group_path`, `leaf`, `handler`) в `TurnScope` и `tracing` |
| Переход в именованную ветку отказа | `.authorize(check, on_deny)` | Обработчик отказа терминальный: он завершает обработку и не передаёт её дальше в резервные маршруты |

## 3. Матчеры, комбинаторы и типизированные аргументы команд

- Встроенные матчеры (`text`, `photo`, `album`, `command`, `commands`, `commands_for`, `exact`, `prefix`, `suffix`, `substring`, `regex` за опциональной фичей `regex`, `callback`, `callback_prefix`, `callback_codec`, `has_entity`, `has_caption_entity`, `has_media`, а также все 29 типов обновлений Bot API) единообразно работают поверх `&Update`.
- Пользовательские замыкания для `&Message` задаются через `on_message(|msg| ...)` без ручной аннотации типов.
- Предикаты комбинируются с ленивым вычислением через `and(a, b)`, `or(a, b)` и `not(a)` (либо `PredicateExt::{and, or, not}`), а матчеры через `MatcherExt::when(predicate)` и `MatcherExt::or_else_match(other)`.
- Перечисления с несколькими командами используют `#[derive(BotCommands)]` и маршрутизируются через `bot_commands::<Cmd>()` / `bot_commands_for::<Cmd>("bot_name")`.
- Команды с одним аргументом `FromStr` используют `command_args::<T>("limit")` / `command_args_for::<T>("limit", "bot_name")` в паре с `Router::on_result(matcher, ok_handler, usage_reply(...))`:
  - `/limit 5` передаёт `5` в обработчик.
  - `/limit`, `/limit abc` и `/limit 5 extra` отвечают подсказкой по использованию без изменения состояния сессии.
  - `/limit@other_bot 5` проходит мимо без обработки.

## 4. Middleware, контекст хода и типизированные права (`Grant`)

- **Сервисы (`Provides<T>` / `Res<T>`):** живут всё время работы приложения; добавление нового сервиса в другом модуле не затрагивает существующие обработчики.
- **Сессии (`State<S>`):** живут на уровне ключа актора между сообщениями.
- **Факты одного обновления (`TurnScope`) и доказательства (`Grant<T>`):** существуют только в пределах одного обновления. `Grant<T>` помечен как `!Sync` и `!Clone`, а его внутреннее значение приватно и читается через `grant.get()` или `Deref`, поэтому попытка сохранить `Grant<T>` в сессию не скомпилируется.
- **Ранние фильтры до актора (`Registry::early_filter`):** выполняются до запуска актора, загрузки сессии, извлечения ключей или надёжного приёма polling; `EarlyAction::Stop` прерывает обработку сразу.
- **Проверки ролей и групповые гарды (`RoleChecker`, `RoleGuardLayer`):** кешированные и свежие проверки `getChatMember` напрямую встраиваются в `Router::layer` и `Router::authorize`.
- **Меню команд и `allowed_updates`:** список `allowed_updates` по умолчанию выводится статически (сохраняя opt-in обновления `chat_member`, `message_reaction`, `message_reaction_count` даже при наличии непрозрачных матчеров); синхронизация `setMyCommands` включается явно через `Polling::sync_commands(...)` или `WebhookHandle::setup_with_commands(...)` и прерывает старт до `on_start`, если завершилась ошибкой.

## 5. Соответствие вспомогательных крейтов

| Возможность Telega | Крейт / модуль Relega |
| --- | --- |
| Базовые типы и клиент Bot API | [`relega-telegram-types`](https://github.com/bondiano/relega/blob/main/crates/telegram-types/README.md) и [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) (Bot API 10.5, все 194 метода, все 29 типов обновлений) |
| Персистентные флоу и диалоги в живых сообщениях | [`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md) (`Flow`, `FlowRegistry`, `Dialog`, `dialog!`, 9 виджетов, вложенные субдиалоги) |
| Бэкенды хранения (память, SQLite, Postgres, Redis/Valkey) | [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md), [`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md), [`relega-postgres`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md), [`relega-redis`](https://github.com/bondiano/relega/blob/main/crates/redis/README.md) |
| Polling, вебхуки и исходящая очередь | [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) и [`relega-axum`](https://github.com/bondiano/relega/blob/main/crates/axum/README.md) |
| Локализация (`i18n`) | [`relega-i18n`](https://github.com/bondiano/relega/blob/main/crates/i18n/README.md) |
| Проверка `initData` для Mini Apps | [`relega-telegram-webapp`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/README.md) |
| Оффлайн-тестирование и снэпшоты диалогов | [`relega-testing`](https://github.com/bondiano/relega/blob/main/crates/testing/README.md) (`conversation()`, `DialogDriver`, кадры и графы `insta`) |

## 6. Заметки по API для авторов ботов на Rust

- **`Routable for Update`:** `Update::message(&self)` открывает доступ к `&Update`, так что один `Router` может сопоставлять все 29 типов обновлений (callback-запросы, inline-запросы, реакции, платежи, виджеты) наравне с сообщениями. Для предикатов только по сообщениям используйте `on_message(|msg| ...)`.
- **Типизированные матчеры:** хелперы вроде `command`, `text` и `photo` возвращают типизированные структуры матчеров со статическими метаданными `PluginMeta` (`allowed_updates` и описания команд). Прямые проверки через хелперы вызывают `.match_message(&msg)` (например, `command("media").match_message(&msg)`).
- **Инкапсуляция `Grant<G>`:** `Grant<G>` держит внутреннее значение приватным (`!Sync`, `!Clone`), чтобы доказательство авторизации нельзя было перенести в `S: Sync`-сессию; доступ открывается через `Deref` (`admin.collection_id`) или `admin.get()`.
- **`Polling::start`:** возвращает результат синхронно (`Result<Running<_>, ConfigError>`) и сохраняет `Status::Starting` вместе с отчётом об ошибках `on_stop`; ограничения `Execute<SetMyCommands> + Execute<DeleteMyCommands>` требуются только при явном вызове `.sync_commands(...)`.
