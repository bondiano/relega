# Разработка Relega (DX)

[Обзор документации](README.md) · [Корень проекта](../../README.md) · [Архитектура](architecture.md) · [Руководство по тестированию](testing.md) · [Команды xtask](../../xtask/src/main.rs) · [Рецепты just](../../justfile)

Все команды запускаются из корня репозитория. Псевдонимы `cargo relega` и `cargo xtask` настроены в [`.cargo/config.toml`](../../.cargo/config.toml). Рецепты в [`justfile`](../../justfile) запускают те же проверки.

<a id="behavior"></a>

## Проверка конкретного поведения

Начинайте с `cargo relega graph` и минимального набора тестов для затронутой границы. Хостовые проверки ниже не требуют токена Telegram; часть из них открывает loopback-сокеты.

| Изменение или вопрос | Команда | Что проверять |
| --- | --- | --- |
| Переносимые сигнатуры акторов и событий | `cargo relega test agents` | [Ядро без Telegram](../../crates/core/tests/agents.rs), независимый [рантайм с ключами](../../crates/tokio/tests/events.rs), комнату, симуляцию реплик, WebSocket, Discord и сценарии Telegram |
| Повторная отправка на малом устройстве | `cargo test --locked -p relega-room --test portable` | Повтор команды, конфликт, устаревший ID, кешированный отказ, заполненный слот ожидания и позднее подтверждение |
| То же решение после переноса воркера | `cargo test --locked -p relega-room --test replication` | Два визита дают пять посетителей на локальном хосте и трёх симулированных репликах; старый воркер не может подтвердить работу нового владельца |
| Браузерная сессия и путь ответа | `cargo test --locked -p relega-webchat` | [Loopback-тесты](../../examples/webchat/src/tests.rs) проверяют переподключение и изоляцию. Для ручной проверки выполните `cargo run --locked -p relega-webchat` и следуйте [пошаговой инструкции](../../examples/webchat/README.md) |
| Совместимость с Telegram API | `cargo relega test testing` и `cargo relega test runtime` | Проверяет роутинг, состояние, запросы, снэпшоты диалогов, приём polling и остановку |
| Файлы Telegram, повторы и лимиты скорости | `cargo relega test client`, `cargo relega test http` и `cargo relega test runtime` | Разделяет классификацию клиента, реальные HTTP-попытки по loopback и [тесты очереди с виртуальными часами](../../crates/tokio/tests/queue_broadcast.rs) |
| Поведение реплик и кластера | `cargo relega test cluster` | Симулирует падения и потерю пакетов, прогоняет 64-seed DST/BFS, запускает живых TCP+mTLS голосующих, передачу владения, реконфигурацию и проверяет линеаризуемость Jepsen |

Чтобы изолировать документацию переносимого API от объединения фич Cargo, `cargo relega doc` также прогоняет сборку документации для минимальных и opt-in фич отдельно от общей сборки workspace:

```sh
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps --no-default-features -p relega-core -p relega-tokio -p relega-telegram-client -p relega-i18n -p relega-flow
```

**Как читать доказательства.** Прямые наборы тестов `Registry` проверяют работу в памяти, а отдельные наборы проверяют реальные падения дочерних процессов ОС на SQLite (надёжные ходы, вебхуки, расписания, event sourcing, ресторан, групповой бот, webrooms) и PostgreSQL 17, живые многоузловые TCP+mTLS кластеры (`relega-cluster-net`) и хостовый режим `FlashStore` + MQTT 5 (`relega-device`). Прогоны на физическом железе ESP32 с отключением питания остаются отдельно от хостовых и кросс-сборочных тестов (см. [Встраиваемые системы и ESP32](esp32.md)). Сопоставляйте ID входа, подтверждение отправителю, восстановленное состояние и эффекты на стороне получателя со [справочником по доставке](messaging.md#acknowledgments).

## Справочник команд `cargo relega`

| Команда | Описание |
| --- | --- |
| `cargo relega --help` | Вывести список подкоманд |
| `cargo relega graph` | Проверить границы крейтов и бинарников через `cargo metadata`, а также проверить минимальные сборки через `cargo tree` на отсутствие зависимостей Telegram, HTTP и Tokio |
| `cargo relega codegen` | Сгенерировать `crates/telegram-types/src/generated/{types,method_info,update_info}.rs` и `crates/telegram-client/src/generated.rs` из `codegen/telegram/api.json` и отформатировать через `rustfmt` |
| `cargo relega codegen --check` | Проверить в памяти расхождение сгенерированного кода без записи на диск |
| `cargo relega api-check` | Сверить версии Bot API между схемой, метаданными исходников, сгенерированными таблицами, клиентом и корневым README; проверить закреплённый дайджест схемы |
| `cargo relega api-diff [old] [new]` | Сравнить локальные схемы; по умолчанию сравнивает [базовую 10.4](../../codegen/telegram/snapshots/10.4.json) и [текущий контракт](../../codegen/telegram/api.json) |
| `cargo relega api-watch` | Обратиться к внешним источникам и проверить обновления; запускается отдельно от оффлайн-проверок схемы |
| `cargo relega style` | Проверить немедленно вызываемые замыкания, двухветочные wildcard-`match` (`--fix`), тотальность декодирования в `crates/telegram-types/src/`, гигиену README и лицензий в манифестах крейтов, а также инварианты CI-воркфлоу |
| `cargo relega lint` | Запустить `graph`, `api-check`, `codegen --check`, `style`, `rustfmt --check`, независимые сборки с `--no-default-features` (фасад, core, flow, i18n, testing, registry и примеры), изолированные сборки фасада (`regex`, `flow`, `dialog`, `i18n`, `webapp`, `tokio`, `axum`, `ureq`), `clippy --all-targets --all-features -- -D warnings`, `cargo machete` и `cargo deny check` |
| `cargo relega test [types\|client\|http\|agents\|runtime\|cluster\|core\|testing\|consumer\|xtask\|backends]` | Запустить тесты выбранного слоя или всего workspace (`--locked`) |
| `cargo relega test backends` | Поднять временные Docker-контейнеры PostgreSQL 17, Redis 7.4 и Valkey 8 (или использовать `RELEGA_*_URL` в CI) и прогнать тесты KV, durable host, планировщика и персистентных флоу без пропусков |
| `cargo relega test agents` | Проверить переносимые события приложений, CBOR-фикстуры, [`relega-device`](../../crates/device/README.md), очереди по ключам, [локальную и реплицированную комнаты](../../examples/room/README.md), [WebChat](../../examples/webchat/README.md), [WebRooms](../../examples/webrooms/README.md), [Discord](../../examples/discord/README.md) и совместимость сцен Telegram |
| `cargo relega test http` | Проверить общие HTTP-правила, reqwest и ureq по loopback без токена Telegram |
| `cargo relega test runtime` | Проверить [реестр и polling](../../crates/tokio/README.md), ключи сессий, супервизию, короткие ожидания, роли, синхронизацию команд, альбомы, исходящую очередь и рассылки, обработку перегрузки и остановку против локального сервера |
| `cargo relega test cluster` | Запустить симулятор [`relega-cluster`](../../crates/cluster/README.md) + 64-seed DST + BFS model checker, живые TCP+mTLS и Jepsen-тесты [`relega-cluster-net`](../../crates/cluster-net/README.md), [`relega-cluster-telegram`](../../crates/cluster-telegram/README.md) и [миграцию чатов](../../tests/distributed_chats/main.rs) без дефолтных фич фасада |
| `cargo relega tla` | Запустить формальную проверку моделей TLC для [`specs/tla/`](../../specs/tla/) (`RelegaConsensus.tla`, `RelegaOwnershipHandoff.tla` и `RelegaReconfigCompaction.tla` в конфигурациях `3->3`/`3->5`/`5->3`) |
| `cargo relega bench` | Запустить в release-режиме бенчмарки нагрузки на акторов кластера, масштаба на 100k ключей, изоляции и живой автомиграции (`crates/cluster-net/tests/cluster_bench.rs`) |
| `cargo relega test testing` | Проверить [тестовый DSL](../../crates/testing/README.md) (базовый, `tokio`-стенд и снэпшоты `dialog`), обновления, роутинг и middleware (`regex`), ответы и клавиатуры, реакции и обновления Bot API, compile-fail диагностику, smoke-тесты диспетчеризации и сценарии админки/регистрации |
| `cargo relega test consumer` | Скопировать все 5 автономных внешних потребителей ([`tests/standalone/`](../../tests/standalone/): `echo`, `client`, `minimal-bot`, `adapters-bot`, `mixed-consumer`) за пределы репозитория, прогнать оффлайн- и loopback-тесты и убедиться, что запрещённые обычные зависимости не просачиваются |
| `cargo relega doc` | Собрать документацию workspace плюс изолированную документацию `--no-default-features`, `relega-flow/dialog`, `relega-testing/dialog`, `relega-telegram-webapp` и `relega` с `dialog,i18n,webapp` при `RUSTDOCFLAGS="-D warnings"` |
| `cargo relega book [--serve] [--open] [--with-api]` | Собрать или поднять с автообновлением сайт документации `mdBook` (`book.toml` + `docs/SUMMARY.md`) в `target/book`, переписать ссылки на репозиторий, отрендерить блоки-врезки и проверить отсутствие битых HTML-ссылок |
| `cargo relega check` | Запустить `lint`, locked-тесты workspace, наборы opt-in фич (`cbor-fixtures`, `relega-flow` default + `dialog`, `relega-testing/dialog`, `relega-i18n` default + `telegram`, `relega/regex`, `durable`) и строгий Rustdoc |

Запускайте `cargo relega test agents` отдельно для проверки независимых комбинаций фич. `cargo relega check` не перебирает все сочетания фич и не проверяет Markdown-ссылки. [CI-воркфлоу](../../.github/workflows/ci.yml) дополнительно запускает независимый набор `agents` и `just nextest --profile ci`, куда входит отдельный проход doctest.

Кросс-компиляция под ESP32 идёт отдельно от `cargo relega check`. Собрать [переносимую комнату](../../examples/room/README.md) можно командами `cargo room-c3`, `cargo room-c6` или `cargo +esp room-esp32`. Полная настройка тулчейна и команды сборки описаны в [Встраиваемые системы и ESP32](esp32.md#builds). Ни одна из этих команд не прошивает устройство.

## Необходимые инструменты

- **Обязательные:** `rustup` (сам подтягивает канал `1.100.1`, `rustfmt` и `clippy` из [`rust-toolchain.toml`](../../rust-toolchain.toml)), `cargo-machete`, `cargo-deny`.
- **Опциональные (используются в CI и `justfile`):** `just`, `cargo-nextest`.

## Гейты качества и ограничения

Команда `cargo relega check` принудительно проверяет следующие гейты по всему workspace:

| Гейт | Что проверяет |
| --- | --- |
| Компилятор и Clippy | [Workspace](../../Cargo.toml) запрещает `unsafe`-код (`#![forbid(unsafe_code)]`) и неиспользованные результаты. Clippy проверяет все таргеты и фичи с запретом предупреждений, включая [ограничения проекта](../../clippy.toml) |
| `graph` | Проверяет зависимости workspace и бинарные таргеты по метаданным Cargo. Разрешает минимальные сборки независимо, чтобы фичи другого крейта не скрывали нежелательную зависимость |
| `codegen --check` и `api-check` | Воспроизводит сгенерированные файлы, требует классификацию повторов для каждого метода и сверяет [закреплённый контракт](../../codegen/telegram/api.json), метаданные, сгенерированные таблицы и версию Bot API в корневом README |
| `style` | Запрещает немедленно вызываемые замыкания и двухветочные wildcard-`match`, проверяет пути декодирования `relega-telegram-types` на паники, аудирует манифесты и README крейтов, а также проверяет [инварианты CI-воркфлоу](../../.github/workflows/ci.yml) |
| Зависимости и документация | Запускает `cargo machete`, `cargo deny check` с [deny.toml](../../deny.toml), тесты workspace, наборы opt-in фич и Rustdoc с запретом предупреждений |

## Структура workspace

| Крейт | Назначение | Границы (`cargo relega graph`) |
| --- | --- | --- |
| [`relega`](../../src/lib.rs) | Зонтичный фасад с нейтральным `core`, общей `prelude` и канальными фасадами (`telegram`, `discord`, `omni`, `web`), каждый со своей `prelude` | `telegram`, `reqwest` и `flow` включены по умолчанию; `discord*`, `omni*`, `web`, `dialog`, `i18n`, `fluent`, `webapp`, `regex`, `ureq`, `tokio`, `axum`, `metrics` и `storage` подключаются опционально |
| [`relega-core`](../../crates/core/README.md) | Типизированные акторы, агрегаты, контракты сообщений, плагины, маршруты, короткие ожидания, сцены, форматирование, клавиатуры и опциональный CBOR (`RLCB`) | `no_std` с `alloc`. `cbor`, `regex` и `telegram` вынесены под фичи |
| [`relega-macros`](../../crates/macros/README.md) | `#[derive(BotCommands)]`, `#[derive(CallbackData)]`, `#[derive(Scene)]`, `#[derive(FlowStep)]`, `#[derive(DialogForm)]`, `#[derive(RadioChoice)]`, `dialog!`, `t!` и `t_plural!` | Только стандартный `proc_macro`; без внешних зависимостей |
| [`relega-telegram-types`](../../crates/telegram-types/README.md) | Сгенерированные типы Telegram Bot API 10.5, serde-кодеки, `method_info`, `update_info`, примитивы (`ChatId`, `TelegramEnvironment`) | Зависимости рантайма ограничены `serde` и `serde_json`. Проверка тотальности покрывает пути декодирования |
| [`relega-telegram-client`](../../crates/telegram-client/README.md) | Типизированные запросы, файлы/альбомы/загрузки, `RichMessageUploads`, нативный `stream_draft`, `managed_bot`, `ClientDefaults`, `CallbackAnswerTracker`, inline/платежи/реакции, трансформеры, повторы и опциональные `metrics` | Зависимости рантайма ограничены `relega-telegram-types`, `serde`, `serde_json` и `thiserror` (`metrics` опционально) |
| [`relega-telegram-http`](../../crates/telegram-http/README.md) | Валидация URL и токена, маршрутизация `TelegramEnvironment::Test`, таймауты и ошибки HTTP | Общий слой для обоих HTTP-адаптеров без сетевого ввода-вывода |
| [`relega-telegram-reqwest`](../../crates/telegram-reqwest/README.md) | Асинхронный пул соединений (переиспользование пула через `with_token`), JSON и multipart | Работает на Tokio-рантайме приложения |
| [`relega-telegram-ureq`](../../crates/telegram-ureq/README.md) | Синхронный пул соединений (переиспользование пула через `with_token`), JSON и multipart | Работает в вызывающем потоке без Tokio |
| [`relega-tokio`](../../crates/tokio/README.md) | Ограниченные очереди по ключам, супервизия, планировщик/задачи и опциональные polling Telegram, ядро вебхуков, `DraftRegistry`, мультибот-рантайм, очередь запросов `paid_broadcast`, рассылки с контрольными точками, `MetricsSink`, роли, команды и альбомы | Нейтральный рантайм по умолчанию не зависит от Telegram, хранилищ и метрик; `telegram`, `storage` и `metrics` включаются опционально |
| [`relega-axum`](../../crates/axum/README.md) | Тонкий вебхук-адаптер на Axum 0.8 для одного и нескольких ботов с проверкой секрета за постоянное время, опциональным `WebhookIpFilter` по CIDR Telegram, ответом `401` без чтения тела и потоковым `413` | Подключается опционально фичей `axum` в `relega`; исключён из базовой и минимальной сборок фасада |
| [`relega-flow`](../../crates/flow/README.md) | Персистентный `Flow`, реестр и композиция флоу, сабфлоу, fork-join и живые диалоги `Dialog` + 9 виджетов + субдиалоги | Базовая сборка не зависит от Tokio и Telegram; опциональные фичи `telegram` и `dialog` |
| [`relega-i18n`](../../crates/i18n/README.md) | Транспортно-независимая локализация (память/JSON/TOML/каталог), compile-time `t!`/`t_plural!`, `UserLocales`, BCP-47 фолбэки и опциональный `fluent` (`FluentCatalog`) | Базовая сборка не зависит от Tokio и Telegram; опциональные фичи `fluent` и `telegram` |
| [`relega-telegram-webapp`](../../crates/telegram-webapp/README.md) | Проверка `InitData` для Telegram Mini Apps (HMAC-SHA256 / Ed25519) и Telegram Login Widget (`LoginWidgetVerifier`) | `Build::WebApp`; без зависимостей от HTTP, Tokio и SQLite |
| [`relega-storage`](../../crates/storage/README.md) | Переносимый KV, версионированные сессии, общее хранилище, дедупликация, журнал сбоев, расписания, durable host, воркфлоу и воспроизведение event sourcing | Зависит только от `relega-core`; без Tokio и Telegram |
| [`relega-sqlite`](../../crates/sqlite/README.md) | Файловый SQLite WAL (`synchronous=FULL`): `SqliteStore` и `SqliteDurableHost` | Зависит только от `relega-core`, `relega-storage`, `rusqlite`; без Tokio и Telegram |
| [`relega-postgres`](../../crates/postgres/README.md) | PostgreSQL 17: `PostgresKvStore` и многозаписный `PostgresDurableHost` | Опциональный `Build::PostgresBackend`; исключён из минимальной, core-, storage- и Redis-сборок |
| [`relega-redis`](../../crates/redis/README.md) | Redis 7.4 и Valkey 8: `RedisKvStore` с атомарным CAS на Lua 5.1 и `SCAN` с непрозрачным курсором | Опциональный `Build::RedisBackend`; исключён из минимальной, core-, storage- и PostgreSQL-сборок |
| [`relega-testing`](../../crates/testing/README.md) | DSL сценариев, `send_album`, `expect_call::<R>()`, stateful-мок Telegram (`run_stateful`), `click("label")`, конкурентный `rig` (`tokio`) и `DialogDriver` со снэпшотами рендера и графов (`dialog`) | Базовая сборка и сборка с `dialog` не тянут HTTP и Tokio; только в `dev-dependencies` |
| [`relega-device`](../../crates/device/README.md) | `#![no_std]` двухслотовый `FlashStore` с CRC32 и Sans-I/O движок MQTT 5 QoS 1 | Зависит только от `relega-core` (`cbor`); кросс-компилируется под ESP32-C3/C6/Xtensa |
| [`relega-cluster`](../../crates/cluster/README.md) | Реплицированный протокол Paxos и владения, Joint Consensus `Reconfigure`, компакция, DST и BFS-проверщик | Sans-I/O, `no_std` с `alloc`, нулевые зависимости |
| [`relega-cluster-net`](../../crates/cluster-net/README.md) | Живые TCP+mTLS голосующие (`ClusterNode`), `DiskReplicaStore` (`fsync`), SWIM/HRW, чанковый `InstallSnapshot`, опциональный `AutoMigrationController` и внешняя доставка | В рантайме зависит только от `relega-cluster`; без Telegram и SQLite |
| [`relega-cluster-telegram`](../../crates/cluster-telegram/README.md) | Опциональный мост вебхуков, polling и outbox-воркеров Telegram поверх `ClusterNode` | Изолирован в `Build::ClusterTelegram`; не заносит Telegram в `relega-cluster-net` |
| [`relega-room`](../../examples/room/README.md) | Переносимая комната, `GroupRoom`, регистрация и адаптер устройства ESP32 | `no_std` с `alloc`. Кластер используется только в хостовых тестах |
| [`relega-webchat`](../../examples/webchat/README.md) | Локальное анонимное WebSocket-демо | Использует ядро и реестр без Telegram |
| [`relega-webrooms`](../../examples/webrooms/README.md) | Аутентифицированные многопользовательские комнаты с `v = 2`, SQLite и живым восстановлением в кластере | Без Telegram; SQLite включается через `--features durable` |
| [`relega-discord-types`](../../crates/discord-types/README.md) · [`relega-discord-client`](../../crates/discord-client/README.md) · [`relega-discord-ratelimit`](../../crates/discord-ratelimit/README.md) | Сгенерированный стек Discord API v10 (`552` модели, `250` REST-операций, Components V2, Modals V2) и Sans-I/O лимитер (`#![no_std]` + `alloc`) | Без Telegram и Tokio |
| [`relega-discord-http`](../../crates/discord-http/README.md) · [`relega-discord-reqwest`](../../crates/discord-reqwest/README.md) · [`relega-discord-ureq`](../../crates/discord-ureq/README.md) · [`relega-discord-gateway`](../../crates/discord-gateway/README.md) · [`relega-discord-cache`](../../crates/discord-cache/README.md) · [`relega-discord`](../../crates/discord/README.md) | Асинхронный и синхронный REST-транспорты Discord, шардирование Gateway v10 (`zlib`/`zstd`), ограниченный кеш прав, авто-defer `Ctx`, `DiscordRouter` и DSL | Без Telegram и `twilight` |
| [`relega-discord-voice`](../../crates/discord-voice/README.md) · [`relega-discord-activities`](../../crates/discord-activities/README.md) · [`relega-cluster-discord`](../../crates/cluster-discord/README.md) | Voice Gateway v8 + AEAD RTP + DAVE E2EE + Lavalink v4 на чистом Rust, Activities OAuth2 PKCE + `LAUNCH_ACTIVITY` и кластерный мост Discord | Без Telegram и C/FFI |
| [`relega-omni`](../../crates/omni/README.md) | Омниканальный рантайм общих акторов (`OmniActor`, `OmniRuntime`, одноразовая привязка `/link <code>`, `OmniScreen`, `OmniForm`, `ChannelOptions`) | Каналы `telegram`, `discord`, `web` подключаются строго опционально |
| [`relega-discord-example`](../../examples/discord/README.md) | Автономный нативный адаптер Discord API v10 (`relega-discord`, без `twilight`) | Без Telegram и `twilight`; SQLite outbox включается через `--features durable` |
| [`relega-omnichannel-example`](../../examples/omnichannel/README.md) | Один актор `SupportDeskActor` одновременно в Telegram, Discord и Web (Axum) поверх SQLite | Показывает передачу сессии через `/link <code>` и `ChannelOptions` |
| [`relega-group`](../../examples/group/README.md) | Групповой бот с личными, групповыми и глобальными счётчиками в SQLite, перезапуском `/remind`, CAS на двух воркерах и меню команд по областям | Пример бинарника поверх `relega-sqlite`, `relega-storage` и `relega-tokio` |
| [`relega-webhook-example`](../../examples/webhook/README.md) | Встроенный вебхук Telegram внутри существующего приложения Axum | Использует `relega` с `--no-default-features --features axum` |
| [`relega-restaurant`](../../examples/restaurant/README.md) | Бот бронирования ресторана Bella Vista с живыми диалогами, виджетами, локализацией RU/EN, снэпшотами и матрицей крашей ОС на SQLite | Пример бинарника с TOML-каталогами RU/EN и снэпшотами UI и графов |
| [`relega-store`](../../examples/store/README.md) | Бот магазина с deep links, inline-пагинацией, платежами в Stars и фиате, приоритетным pre-checkout, платными медиа и надёжным исполнением заказов | Пример бинарника с приоритетной полосой pre-checkout и идемпотентным исполнением на SQLite |
| [`xtask`](../../xtask/README.md) | Автоматизация workspace для `graph`, `codegen`, `api-check`, `style`, `lint`, `test`, `tla`, `bench` и `doc` | Без внутренних зависимостей |

## Границы крейтов (`cargo relega graph`)

Новые крейты и бинарники в workspace требуют явного правила в [`xtask/src/graph.rs`](../../xtask/src/graph.rs):

- `relega-telegram-types`: внутренние зависимости `∅`; в рантайме разрешены только `serde` и `serde_json`.
- `relega-core` собирается без зависимостей рантайма при отключённых фичах по умолчанию. Фича `cbor` добавляет `cbor4ii` (`no_std`, `MIT`) для ограниченных бинарных кадров (`cbor-fixtures` остаётся opt-in для общих тестовых векторов); фича `telegram` добавляет `relega-telegram-types`. Граф контролирует `ALLOWED_CORE_RUNTIME_DEPS` и запрещает HTTP-клиенты, веб-фреймворки и драйверы БД во всех секциях зависимостей.
- `relega-telegram-client`: разрешены `relega-telegram-types` и крейты из `ALLOWED_CLIENT_RUNTIME_DEPS`. Зависимости между клиентом и ядром запрещены в обе стороны.
- `relega-testing`: зависит от core, client, types и `serde_json`, плюс опциональный `tokio` (включает `relega-tokio` и `tokio` для конкурентного стенда владения ключами) и опциональный `dialog` (включает `relega-flow/dialog` и `relega-storage` для `DialogDriver`, рендереров, графов DOT/Mermaid и `dialog_snapshots`). `cargo relega graph` проверяет, что и базовая сборка, и `--features dialog` обходятся без HTTP и Tokio. Фасад может зависеть от него только в `dev-dependencies`.
- [`relega-flow`](../../crates/flow/README.md): базовая сборка (`Build::Storage`) зависит только от `relega-core`, `relega-macros`, `relega-storage`, `serde`, `serde_json` и `thiserror` без Telegram, HTTP и Tokio. Опциональная фича `telegram` добавляет `relega-telegram-types` (`relega-core/telegram`); опциональная `dialog` расширяет `telegram` крейтом `relega-telegram-client` для живых окон `Dialog`, виджетов и вложенных субдиалогов.
- [`relega-i18n`](../../crates/i18n/README.md): базовая сборка (`Build::Actors`) зависит только от `relega-core`, `serde_json`, `thiserror` и `toml` без Telegram, HTTP и Tokio. Опциональная `telegram` добавляет `relega-telegram-types` и `relega-telegram-client` для `user_language_code`, `resolve_telegram_locale` и билдеров `SetMyCommands`.
- [`relega-telegram-webapp`](../../crates/telegram-webapp/README.md): `Build::WebApp` гарантирует отсутствие зависимостей от HTTP, Tokio и SQLite при проверке `initData` Telegram Mini Apps (HMAC-SHA256 / Ed25519) и `answerWebAppQuery`.
- `relega-cluster`: собирается вообще без зависимостей, включая тесты и симулятор. `graph` проверяет его дерево зависимостей отдельно. Фасад зависит от него только в `dev-dependencies`.
- [`relega-postgres`](../../crates/postgres/README.md) и [`relega-redis`](../../crates/redis/README.md): опциональные бэкенды, изолированные в отдельных проверках графа `Build::PostgresBackend` и `Build::RedisBackend`; ни один драйвер не попадает в минимальный фасад, core, storage, рантайм или сборку другого бэкенда.
- [`relega-cluster-telegram`](../../crates/cluster-telegram/README.md): опциональный мост приёма Telegram и воркеров для кластера, изолированный в `Build::ClusterTelegram`; не заносит зависимости Telegram в `relega-cluster-net` или нейтральные сборки.
- `relega-device`: `#![no_std]`-крейт флеш-хранилища устройства и Sans-I/O MQTT 5, в рантайме зависит только от `relega-core` (с фичей `cbor`).
- Процедурные макросы `relega-macros` используют только стандартный `proc_macro` и не имеют зависимостей от других крейтов.
- [Общая HTTP-логика](../../crates/telegram-http/README.md) зависит от `relega-telegram-client`, `url`, `serde_json` и `thiserror`. Оба адаптера, [reqwest](../../crates/telegram-reqwest/README.md) и [ureq](../../crates/telegram-ureq/README.md), зависят от неё. На Linux для сборки любого из них нужны системные заголовочные файлы разработки OpenSSL.
- `cargo relega graph` проверяет отдельный `relega-telegram-ureq` и фасад с `--no-default-features --features ureq`, чтобы в графе не было reqwest, Hyper и Tokio. Набор фич фасада по умолчанию исключает ureq. `lint` компилирует изолированные конфигурации `ureq` и `tokio`.
- [`relega-tokio`](../../crates/tokio/README.md) зависит от ядра и добавляет клиент только с фичей `telegram`. `graph` отдельно проверяет сборки рантайма и фасад с `--no-default-features --features tokio` без HTTP. Базовый фасад включает транспорт без рантайма. Рантайм работает на Tokio-рантайме приложения.
- [`relega-axum`](../../crates/axum/README.md): тонкий вебхук-адаптер для Axum 0.8, зависит только от `relega-tokio` (`telegram`), `relega-core`, `relega-telegram-client`, `axum`, `http` и `http-body-util`. Исключён из базовой и минимальной сборок фасада, пока не включена фича `--features axum`.
- Фасад `relega` объединяет `relega-telegram-types`, `relega-telegram-client`, `relega-core` и `relega-macros`, где `reqwest` и `flow` включены по умолчанию, а `dialog`, `i18n`, `webapp`, `regex`, `ureq`, `tokio` и `axum` включаются независимо. При `--no-default-features` (пустом, `--features dialog`, `--features i18n`, `--features webapp` и `--features regex`) в графе фасада (`Build::Portable` / `Build::WebApp`) запрещены `relega-telegram-http`, `relega-telegram-reqwest`, `relega-telegram-ureq`, `relega-tokio`, `relega-axum`, `reqwest`, `ureq`, `hyper`, `axum`, `tokio` и `rusqlite`; `lint` также компилирует каждую фичу фасада изолированно (`regex`, `flow`, `dialog`, `i18n`, `webapp`, `tokio`, `axum`, `ureq`).
- [`relega-room`](../../examples/room/README.md), [`relega-webchat`](../../examples/webchat/README.md), [`relega-webrooms`](../../examples/webrooms/README.md) и [`relega-discord-example`](../../examples/discord/README.md) проверяют ядро без Telegram; [`relega-group`](../../examples/group/README.md) показывает личные, групповые и глобальные счётчики в SQLite и перезапуск `/remind`; [`relega-webhook-example`](../../examples/webhook/README.md) встраивает `relega` с `--features axum`; [`relega-restaurant`](../../examples/restaurant/README.md) показывает живые диалоги, виджеты, i18n и восстановление на SQLite; [`relega-store`](../../examples/store/README.md) показывает deep links, inline-режим, Stars/платежи и платные медиа. Объявлять бинарные таргеты разрешено только `relega-webchat`, `relega-webrooms`, `relega-discord-example`, `relega-group`, `relega-restaurant`, `relega-store`, `relega-webhook-example` (`bin = relega-webhook`) и `xtask`. Последний не имеет внутренних зависимостей.

## Как держать документацию актуальной

- Описывайте текущее поведение API и примеры использования в README нужного крейта или примера. Для инвариантов на уровне типов, предусловий, ошибок и доступности по фичам используйте Rustdoc. Запускайте `cargo relega doc` и затронутые doctest.
- Держите у каждого факта один дом: оглавление в [Обзоре документации](README.md), макросы этапа компиляции в [DSL на этапе компиляции](dsl.md), агенты без Telegram в [Переносимых агентах](portable-agents.md), общие термины доставки в [Сообщениях, доставке и восстановлении](messaging.md), слои workspace в [Архитектуре](architecture.md), возможности Telegram в [Руководстве по Telegram](telegram-guide.md), правила персистентности в [Хранилище](storage.md), работу кластера в [Кластере](cluster.md), ограничения микроконтроллеров в [ESP32](esp32.md), уровни проверок в [Тестировании](testing.md), а архитектурные компромиссы в [Архитектурных решениях](decisions/README.md).
- Ограничивайте каждое утверждение тем окружением, которое реально проверялось: симулятор, хостовый тест, кросс-сборка и прогон на физическом железе дают разный уровень доказательств.
- Проверяйте относительные ссылки, якоря и примеры из корня репозитория. Rustdoc проверяет внутренние Rust-ссылки; Markdown-ссылки проверяйте отдельно. При обновлении схемы Telegram следуйте [инструкции генератора](../../codegen/README.md).

## Интеграция с редактором (Zed)

Файл [`.zed/tasks.json`](../../.zed/tasks.json) содержит готовые задачи для `graph`, `codegen`, `lint`, быстрых тестов, полной проверки `check` и сборки `doc`.
