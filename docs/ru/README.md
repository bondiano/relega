# Документация Relega

[README проекта](../../README.md) · [Примеры](../../examples/README.md) · [Интерактивный атлас](../atlas/index.html) · [Гайд для LLM](llm-guide.md)

![Реле Relega, направляющее сигналы в очереди акторов по ключам и исходящие сообщения](../assets/hero-book.jpg)

Relega объединяет типизированный Rust-фреймворк для stateful-агентов, **Telegram Bot API 10.5**, собственного стека **Discord API v10** и **омниканальных общих акторов** (Telegram + Discord + Web). В основе лежат акторы по ключам, compile-time DSL без внешних зависимостей, подключаемые хранилища и переносимое `#![no_std]`-ядро.

## Маршруты чтения

- **Начинаете с Telegram-бота?** Откройте [Bot API 10.5](bot-api-10.5.md), [Роутер и команды](router.md), [Ответы, форматирование и стриминг](replies.md) и [стартовый шаблон](../../templates/bot/README.md).
- **Пишете нативного Discord-бота на API v10?** Переходите к [Стек Discord API v10](discord-guide.md) и [Compile-time DSL для Discord](discord-dsl.md) (Components V2, Modals V2, Gateway v10, Voice DAVE/Lavalink, Activities, без `twilight`).
- **Нужен один актор сразу в Telegram, Discord и Web?** Читайте [Омниканальные акторы](omni-channel.md) и смотрите пример [`examples/omnichannel`](../../examples/omnichannel/README.md).
- **Нужны многошаговые сценарии и экраны?** Сравните [Короткие ожидания и сцены](scenes.md), [Персистентные флоу](flows.md), [Живые диалоги](dialogs.md) и справочник [DSL на этапе компиляции](dsl.md).
- **Готовите бота к продакшену?** Изучите [Внедрение зависимостей и права доступа](dependency-injection.md), [Хранение состояния, сессии и расписание](storage.md), [Тестирование](testing.md) и [Деплой и эксплуатация](operations.md).
- **Работаете без Telegram, на ESP32 или в кластере?** Переходите к главам [Переносимые агенты без Telegram](portable-agents.md), [Архитектура](architecture.md), [Сообщения, доставка и восстановление](messaging.md), [Встраиваемые системы и ESP32](esp32.md) и [Распределённые кластеры](cluster.md).
- **Переезжаете с другой библиотеки?** Используйте руководства по миграции с [teloxide](migration-from-teloxide.md), [aiogram v3](migration-from-aiogram.md) или [Telega (Gleam)](migration-from-telega.md).

## Быстрый старт и Telegram-боты

| Глава | Что внутри |
| --- | --- |
| [Bot API 10.5](bot-api-10.5.md) | Нативный стриминг черновиков (`sendMessageDraft` + `DraftRegistry`), `RichMessage`, HTML-виджеты, `BotFullInfo`, `setMySettings` и кодогенерация |
| [DSL на этапе компиляции](dsl.md) | Полный разбор `BotCommands`, `CallbackData`, `scene!`, `Scene`/`impl_scene!`, `FlowStep`, `DialogForm`, `RadioChoice`, `dialog!`, `text![]`, `t!`/`t_plural!` и `conversation()` |
| [Роутер и команды](router.md) | Роутинг в порядке объявления, матчеры `&`/`\|`/`!`, `BotCommands`, автофильтрация `@bot`, статический вывод `allowed_updates`, синхронизация `setMyCommands`, middleware и `RoleChecker` |
| [Клиент и транспорты](client.md) | Автономный `Execute<R>`, асинхронный `reqwest`, синхронный `ureq`, `!Send` local, кастомные транспорты, `TelegramEnvironment::Test`, `ClientDefaults`, трансформеры, ретраи, файлы/альбомы/загрузки, `RequestQueue`, рассылки и мультибот |
| [Ответы, форматирование и стриминг](replies.md) | Ленивые методы `Ctx`, `text![]` / `StyledText`, парсинг и обратный экспорт HTML/MarkdownV2, `RichMessage`, `stream_draft` и `stream_text`, клавиатуры, `CallbackData`, автоответ на callback, альбомы и индикаторы набора |
| [Короткие ожидания и сцены](scenes.md) | Неблокирующие продолжения `WaitHandle`, `telegram_wait_bypass`, чистый `scene!` и асинхронный `#[derive(Scene)]` + `impl_scene!` |
| [Персистентные флоу](flows.md) | `#[derive(FlowStep)]`, `Flow::builder`, `FlowEngine`, `FlowRegistry`, версионированное хранение, двойные дедлайны, сабфлоу, fork/join и `DurableFlowDriver` |
| [Живые диалоги](dialogs.md) | Односообщенческие экраны (`dialog!`, `#[derive(DialogForm)]`, `#[derive(RadioChoice)]`), `ShowMode`, 9 встроенных виджетов, защита `@<rev>`, вложенные субдиалоги и экспорт графов |
| [Внедрение зависимостей и права доступа](dependency-injection.md) | `Provides<T>` + `Res<T>`, `State<S>`, `TurnScope`, `!Sync`-доказательства `Grant<T>` и `.authorize(check, on_deny)` |
| [Хранение состояния, сессии и расписание](storage.md) | `KeyValueStore`, `VersionedSessionStore`, `SharedStore`, SQLite WAL, PostgreSQL 17, Redis/Valkey, двутранзакционный `DurableHost`, расписание и компакция event sourcing |
| [Экосистема Telegram и границы приёма](telegram-guide.md) | Deep links, inline-режим, Telegram Stars и фиатные платежи, платные медиа, `relega-i18n`, `relega-telegram-webapp`, Telegram Business, метрики и границы подтверждения (`AckBoundary`) |

## Discord API v10 и омниканальные боты

| Глава | Что внутри |
| --- | --- |
| [Стек Discord API v10](discord-guide.md) | 552 модели OpenAPI 3.1.0 и 250 REST-операций, Sans-I/O лимитер, Gateway v10 (`zlib`/`zstd`), кеш с расчётом прав, Axum Ed25519 Interactions, Voice v8 + DAVE E2EE + Lavalink v4, Activities OAuth2/PKCE и кластер Discord |
| [Compile-time DSL для Discord](discord-dsl.md) | `SlashCommands`, `SlashChoice`, `ContextCommands`, `CustomId`, `DiscordModal`, `ui!`, `embed!`, `md!`, `discord_dialog!`, авто-defer до 3 секунд, статический вывод интентов и `discord_conversation()` |
| [Омниканальные акторы](omni-channel.md) | `relega-omni`, `#[derive(OmniCommands)]`, `omni_dialog!`, `OmniScreen`/`OmniForm`/`OmniRichText`, настройки каналов `ChannelOptions`, одноразовая привязка `/link <code>` и `omni_conversation()` |

## Тестирование, эксплуатация и работа без Telegram

| Глава | Что внутри |
| --- | --- |
| [Тестирование](testing.md) | Пирамида тестов: оффлайн `conversation()`, `stateful_telegram()`, `DialogDriver` + `insta`-снэпшоты, конкурентный rig, матрицы крашей OS и тесты реальных БД в Docker |
| [Деплой и эксплуатация](operations.md) | Polling против Axum-вебхуков, TLS на прокси, проверка секрета, фильтрация CIDR Telegram, `/healthz`, graceful drain, метрики Prometheus и дашборд Grafana |
| [Переносимые агенты без Telegram](portable-agents.md) | Локальный WebSocket-агент (`relega-webchat`), собственные типы событий (`relega-core` + `relega-tokio`), общие сцены между каналами и чистые агрегаты (`relega-room`) |
| [Архитектура](architecture.md) | Границы слоёв, акторная модель, канальные адаптеры, надёжные ходы, Sans-I/O кластер и топология workspace |
| [Сообщения, доставка и восстановление](messaging.md) | Контракты операций (`Tell`/`Ask`/`Query`/`Publish`/`Subscribe`/`Signal`/`Schedule`), области идентичности, политики доставки и разбор `Unknown` в outbox |
| [Распределённые кластеры](cluster.md) | Sans-I/O ядро Paxos (`relega-cluster`), живой TCP+mTLS кластер (`relega-cluster-net`), `DiskReplicaStore`, SWIM/HRW, живая передача владения, Joint Consensus и [TLA+ спецификации](../../specs/tla/README.md) |
| [Встраиваемые системы и ESP32](esp32.md) | `#![no_std]` + `alloc`, роли владения `Standalone`/`Edge`/`Remote`, `FlashStore` + канонический CBOR + MQTT 5 (`relega-device`) и сборка под ESP32-C3/C6/Xtensa |

## Миграции, справочник и внутреннее устройство

| Раздел | Что внутри |
| --- | --- |
| [С `teloxide`](migration-from-teloxide.md) · [с `aiogram` v3](migration-from-aiogram.md) · [с Telega](migration-from-telega.md) | Таблицы соответствий и идиоматичные переводы на Relega |
| [Обзор библиотек Telegram-ботов на Rust](rust-telegram-bots.md) | Сравнение 38 Rust-крейтов по скорости поддержки Bot API, поведению под нагрузкой и компромиссам |
| [Разработка и структура workspace](dx.md) | Справочник команд `cargo relega`, полная таблица крейтов, границы зависимостей и проверки качества |
| [Диаграммы процессов (D2 и TLA+)](diagrams/README.md) · [Интерактивный атлас](../atlas/index.html) | Визуальные схемы архитектуры, графы TLC и интерактивный обзор |
| [Архитектурные решения (ADR)](decisions/README.md) | Принятые ADR, реализованные спецификации и отклонённые варианты |
| [Гайд для LLM](llm-guide.md) · [`llms.txt`](../../llms.txt) | Компактные правила генерации кода и индекс репозитория для ИИ-ассистентов |
