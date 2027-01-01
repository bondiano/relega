---
title: "Библиотеки Telegram-ботов на Rust и место Relega"
description: "Срез на 24 декабря 2026 года, UTC · Корень проекта · Что работает сегодня · Сравнение · Обновления API · Другие библиотеки · Методология"
sidebar:
  label: "Обзор библиотек Telegram-ботов на Rust"
---

Срез на 24 декабря 2026 года, UTC · [Корень проекта](/relega/ru/) · [Что работает сегодня](#today) · [Сравнение](#core) · [Обновления API](#api-updates) · [Другие библиотеки](#catalog) · [Методология](#method)

Таблицы сторонних крейтов и скорости выхода Bot API 10.5 ниже отражают срез crates.io на 24 декабря 2026 года. **Все пробелы самой Relega из того раннего среза уже закрыты:** MSRV снижен до `1.94`, реализованы `relega-tokio` (polling/вебхуки), `relega-axum`, `relega-sqlite`/`relega-postgres`/`relega-redis`, двутранзакционный `DurableHost` с политикой `EffectStatus::Unknown`, типизированные проверки `expect_call::<R>()`, живой TCP+mTLS Paxos-кластер, нативный Discord v10, `relega-omni`, `relega-agent`, `relega-mcp` и `relega-otel`. Актуальные возможности смотрите в [архитектуре](/relega/ru/docs/architecture/), [хранилище](/relega/ru/docs/storage/), [AI-агентах](/relega/ru/docs/agents/) и [кластере](/relega/ru/docs/cluster/).

**Начните с ботов, где ошибочное подтверждение обходится дорого.** В боте бронирования одно нажатие кнопки может создать две брони; в админском боте устаревшее подтверждение может удалить данные. Разработчику нужно воспроизводить эти случаи в тестах ещё до релиза.

На момент обзора Relega умела прогонять диалог без обращений к Telegram, проверять состояние сессии напрямую по полям Rust-структуры и инспектировать запросы, которые бот пытался отправить на каждом шаге. Открытым оставался вопрос, насколько далеко те же обработчики и проверки перенесутся в polling, перезапуски и миграцию между узлами.

**У 18 из 38 крейтов все релизы за последний год пришлись на один месяц.** Только шесть публиковали обновления как минимум в шести разных месяцах: telers, Carapax, tgbot, Frankenstein, botapi и ferobot. Лидер по скачиваниям teloxide по-прежнему принимает коммиты в Git, но в 2026 году новых релизов его основного крейта не выходило. Ближайшие молодые аналоги Relega по охвату задач: Paperplane для диалогов и Telorite для обработки отказов.

<a id="today"></a>

## Что Relega показывает уже сегодня

[Тестовый раннер Telegram](https://github.com/bondiano/relega/blob/main/crates/testing/README.md) и [очереди акторов](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) используют общую функцию выбора ключа сессии. Приложения также могут работать с [ядром без Telegram](https://github.com/bondiano/relega/blob/main/crates/core/README.md#application-events), отключив фичи по умолчанию и задав собственный тип события.

| Сценарий | Что доказывает код | Где заканчивается гарантия |
| --- | --- | --- |
| Два пользователя запускают загрузку | [Админский сценарий](https://github.com/bondiano/relega/blob/main/tests/dsl/conversation.rs) переключает отправителей: второму приходит отказ, а первый продолжает свой альбом. Тест проверяет оба ответа и `Media::Upload` с названием альбома | Пару `(chat, sender)` выбирает [тестовый раннер](https://github.com/bondiano/relega/blob/main/crates/testing/src/conversation.rs), который подаёт события последовательно |
| Просроченная команда удаления и повторное подтверждение | [Тот же тест](https://github.com/bondiano/relega/blob/main/tests/dsl/conversation.rs) выставляет более поздние метки времени сообщений, проверяет отклонение устаревшего подтверждения, однократный запуск очистки и отсутствие вызовов при повторе | Защита реализована в [конкретной сцене](https://github.com/bondiano/relega/blob/main/examples/admin_feature/admin.rs). Проверка охватывает один процесс без сетевых повторов и транзакции БД |
| Ошибка или отмена во время отправки | [`ChatActor::receive`](https://github.com/bondiano/relega/blob/main/crates/core/src/bot.rs) обновляет сессию при `Change::Set` или `Change::SetAndReply`. [Тесты регистрации](https://github.com/bondiano/relega/blob/main/tests/scenes.rs) покрывают ошибки отправки и отмену зависшего запроса | Внешний побочный эффект уже мог произойти: отправленное сообщение или проведённый платёж никуда не исчезают |
| Бот возобновляет диалог с шага «Сохранить имя Anna?» | [Тест регистрации](https://github.com/bondiano/relega/blob/main/tests/scenes.rs) извлекает сессию через `into_session()` и передаёт её новому актору с другой копией программы; второй пользователь остаётся на своём шаге | Оба актора работают в одном процессе; нет передачи по сети, сохранения на диск или автоматического выбора владельца |
| Плагин требует сервис; тест подменяет один метод | [Compile-fail тесты](https://github.com/bondiano/relega/blob/main/crates/core/src/bot.rs) запрещают подключать плагин без нужного сервиса. Для [клиента](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/lib.rs) достаточно реализовать `Execute<SendMessage>`. Сценарии в памяти не требуют `Clone` или `Serialize` на сессии | Проверяется только совместимость типов; это не доказывает корректность переходов, полноту ролей и готовность схемы хранилища |
| Один и тот же эхо-бот работает в тестах и в [polling](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md#running) | [HTTP-тесты](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/poll_http.rs) переиспользуют [эхо-программу](https://github.com/bondiano/relega/blob/main/crates/tokio/examples/echo/app.rs) с моком и локальным HTTP-сервером | По умолчанию `OnCompleteBarrier` ждёт завершения пакета. `InMemoryPipelined` подтверждает приём в память. При сбое ходы из очереди могут потеряться. |
| Браузер переподключается во время регистрации | [WebSocket-демо](https://github.com/bondiano/relega/blob/main/examples/webchat/README.md) и [пример для устройства](https://github.com/bondiano/relega/blob/main/examples/room/examples/device.rs) делят общий плагин. Тесты Telegram переиспользуют его [сцену регистрации](https://github.com/bondiano/relega/blob/main/examples/shared/profile.rs) | Переподключение работает, пока жив актор. Повтор `/visit` засчитывает ещё один визит. Вытеснение или перезапуск сбрасывают сессию |
| После визита меняется владелец | [Симуляция комнаты](https://github.com/bondiano/relega/blob/main/examples/room/tests/replication.rs) передаёт владение, отклоняет устаревшее подтверждение и перезапускает реплику | [Симулятор](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) использует виртуальные диски и узлы в одном процессе. Он не восстанавливает живую сессию Telegram или WebSocket |

Тест бронирования должен проверять сохранённую бронь, квитанцию команды и уведомление по отдельности. Один лишь успешный ход не доказывает, что уведомление дошло. Политика обработки и тестирования потерянного ответа после отправки описана в [справочнике по доставке](/relega/ru/docs/messaging/#delivery) и [руководстве по тестированию](/relega/ru/docs/testing/).

**Обновление статуса (закрыто после среза 24 декабря):** в Relega работают готовые продакшен-раннеры (`polling_from_env`, `relega-tokio::Registry`, вебхуки `relega-axum` и `relega-cluster-telegram`), встроенные матчеры `Router` по обновлениям Telegram, типизированные проверки `expect_call::<R>()` в `relega-testing`, двутранзакционный `DurableHost` на SQLite/PostgreSQL с политикой fail-closed `EffectStatus::Unknown` и живая передача владения по TCP+mTLS Paxos, подтверждённая матрицами крашей ОС.

<a id="core"></a>

## Основная выборка для сравнения

Колонка «Релизы / мес.» показывает число неотозванных версий за 2026 год и число разных месяцев, в которые они выходили. Скачивания округлены за [последние 90 дней](https://github.com/rust-lang/crates.io/blob/main/crates/crates_io_api_types/src/lib.rs); один проект или CI-сервер может скачивать крейт многократно. FSM означает конечный автомат, отслеживающий текущий шаг диалога.

| Крейт | Последний релиз | Релизы / мес. | Скачивания | Сильные стороны | Ограничения для автора бота |
| --- | --- | ---: | ---: | --- | --- |
| [teloxide](https://docs.rs/crate/teloxide/0.17.0) | 0.17.0 · 2025-07-11 | 0 / 0 | 602k | Лидер по скачиваниям в выборке. Деревья обработчиков `dptree`, команды, диалоги, адаптеры запросов, polling и вебхуки | Релиз нацелен на [Bot API 9.1](https://docs.rs/teloxide/0.17.0/teloxide/); [ветка dev на 8 декабря](https://github.com/teloxide/teloxide/blob/85a3a62bcd5c893d20ded768f6a0e0205e16f6d9/README.md) заявляет 9.2. Хранилище диалогов индексируется по чату |
| [telers](https://docs.rs/crate/telers/1.0.0-beta.13) | 1.0.0-beta.13 · 2026-12-21 | 13 / 9 | 2.7k | Модель aiogram, экстракторы в стиле Axum, типизированные команды и callback-данные, FSM, память и Redis, мультибот, `feed_update` | Бета-ветка. Изоляция событий включается отдельно. TTL блокировки в Redis фиксированный |
| [paperplane-tg](https://docs.rs/crate/paperplane-tg/1.1.0) | 1.1.0 · 2026-12-12 | 2 / 2 | 53 | Ближайший аналог по сценам и тестированию. Мастера (wizards), выполнение по ключам, Redis, Postgres, SQLite и мок Telegram | Первый релиз вышел 24 ноября. По умолчанию хранилище и очередь группируют события по-разному; ключи нужно согласовывать вручную |
| [Telorite](https://docs.rs/crate/telorite/0.21.0) | 0.21.0 · 2026-12-21 | 1 / 1 | 78 | Независимый форк teloxide. Версионирование записей, условные обновления, аренда ключей (leases), исходящая очередь и outbox-журнал | Гарантии зависят от бэкенда хранения. Повторное выполнение внешнего действия после падения всё ещё возможно. Один релиз под этим именем |
| [Carapax](https://docs.rs/crate/carapax/0.41.0) | 0.41.0 · 2026-12-01 | 9 / 9 | 836 | Надстройка над tgbot. Цепочки обработчиков, контроль доступа, лимиты частоты, сессии, явные результаты диалога `Next` и `Exit` | [`DialogueState`](https://docs.rs/crate/carapax/0.41.0/source/src/dialogue/state.rs) сразу требует `Default + Serialize + DeserializeOwned`. Менеджер сессий ищется через контекст в рантайме |
| [tgbot](https://docs.rs/crate/tgbot/0.49.0) | 0.49.0 · 2026-12-01 | 10 / 9 | 3.2k | Потоковая работа с файлами, polling с лимитом конкурентности, вебхук на Axum, обработка `retry_after` | Диалоги добавляются через Carapax или на стороне приложения. Обновления требуют отслеживать [ломающие изменения в моделях и методах](https://docs.rs/crate/tgbot/0.49.0/source/CHANGELOG.md) |
| [Frankenstein](https://docs.rs/crate/frankenstein/0.54.0) | 0.54.0 · 2026-11-28 | 12 / 10 | 58.8k | Эталон среди автономных клиентов. Можно взять только типы, синхронный ureq, асинхронный reqwest или свой транспорт | Роутинг и диалоги остаются за приложением. Клиент на reqwest под WASM не поддерживает загрузку файлов |
| [botapi](https://docs.rs/crate/botapi/0.0.89) | 0.0.89 · 2026-11-28 | 20 / 9 | 121 | Кодогенерация по спецификации, билдеры запросов, polling, вебхуки, загрузки файлов, опциональный скриптинг на Rhai | Встроенному серверу вебхуков нужен внешний TLS-прокси. Сгенерированные модели добавляют шаблонный код `BoxWrapper` и `Unbox` |

### Поведение под нагрузкой и при сбоях

**Один загруженный чат.** В teloxide [ключ очереди](https://docs.rs/teloxide/0.17.0/teloxide/dispatching/struct.DispatcherBuilder.html) настраивается, но [`Storage`](https://docs.rs/teloxide/0.17.0/teloxide/dispatching/dialogue/trait.Storage.html) принимает `ChatId`. Если разбить по `(chat, user)` только очередь, состояния диалогов двух пользователей не изолируются. Когда очередь переполняется, [диспетчер ждёт `send().await`](https://docs.rs/crate/teloxide/0.17.0/source/src/dispatching/dispatcher.rs#524) внутри общего цикла, что может затормозить обновления для следующего чата (вывод по коду, без бенчмарка). Совместимость зависимостей `dptree` проверяется при запуске внутри `DispatcherBuilder::build()`.

**Медленный обработчик.** telers поддерживает [ключи сессий](https://docs.rs/crate/telers/1.0.0-beta.13/source/src/fsm.rs) по чату, пользователю, топику и бизнес-подключению. [`RedisEventIsolation`](https://docs.rs/crate/telers/1.0.0-beta.13/source/src/fsm/storage/redis/isolation.rs) удерживает блокировку ключа не дольше 60 секунд, даже если обработчик всё ещё работает. В [polling](https://docs.rs/crate/telers/1.0.0-beta.13/source/src/dispatcher.rs) на каждое событие, считанное из ограниченного канала, спавнится отдельная задача, поэтому одна только ёмкость канала не ограничивает число активных обработчиков.

**Два пользователя в одной группе.** В Paperplane [FSM](https://docs.rs/crate/paperplane-fsm/1.1.0/source/src/key.rs) по умолчанию изолирует пользователей внутри чата, тогда как [диспетчер](https://docs.rs/crate/paperplane-dispatch/1.1.0/source/src/execution.rs) по умолчанию планирует события по чату. Состояния остаются раздельными, но медленный ход одного участника задержит другого; `Concurrency::keyed` даёт альтернативный порядок. Тестовый [`Dialog`](https://docs.rs/crate/paperplane-test/1.1.0/source/src/dialog.rs) умеет переключать пользователей, нажимать кнопки по тексту и проверять типизированные исходящие запросы; [`TestBot`](https://docs.rs/crate/paperplane-test/1.1.0/source/src/test_bot.rs) умеет сдвигать время.

**Падение после отправки.** [Storage V2](https://docs.rs/crate/telorite-storage/0.1.0/source/src/v2.rs) в Telorite отделяет конфликты версий от ошибок хранилища, а его [Outbox](https://docs.rs/crate/telorite-core/0.17.0/source/src/outbound/outbox.rs) прямо допускает повторную доставку, если падение случилось после того, как внешний API принял запрос, но до сохранения исхода. Приложение само определяет и полезную нагрузку операции, и её исполнитель. Relega нужна явная политика для неизвестных исходов отправки.

**Сбой между ответом и переходом шага.** [Carapax](https://docs.rs/crate/carapax/0.41.0/source/src/dialogue/decorator.rs) тоже фиксирует новое состояние только после успешного завершения обработчика. В тестах Relega результат можно проверять напрямую на Rust-типе сессии. [Хранилище](https://docs.rs/crate/paperplane-fsm/1.1.0/source/src/storage.rs) Paperplane внутри разделяет строковый идентификатор шага и JSON-данные, хотя наружу отдаёт типизированный API. При сравнении имеет смысл считать, сколько кода нужно, чтобы проверить конкретные состояния, сбои и восстановление.

<a id="api-updates"></a>

## Как быстро библиотеки догоняют релизы Bot API

[Bot API 10.5 вышел 22 ноября](https://core.telegram.org/bots/api-changelog#november-22-2026). Чтобы сравнить скорость обновлений, в опубликованных исходниках крейтов проверили два добавления: новый метод `setMySettings` и расширенную информацию о боте в ответе `getMe`. Это точечная проверка покрытия API, а не сквозное тестирование против Telegram.

| Когда появились оба изменения | Подтверждено в |
| --- | --- |
| 22 ноября (в день релиза) | [botapi 0.0.88](https://docs.rs/crate/botapi/0.0.88/source/src/gen_methods.rs) |
| 25 ноября (через 3 дня) | [telers-methods 10.5.0](https://docs.rs/crate/telers-methods/10.5.0/source/src/methods/) |
| 28 ноября (через 6 дней) | [Frankenstein 0.54.0](https://docs.rs/crate/frankenstein/0.54.0/source/src/trait_async.rs) |
| 1 декабря | [tgbot 0.49.0](https://docs.rs/crate/tgbot/0.49.0/source/src/types/bot.rs) называет метод и результат `GetBot → Bot`. Также [teloxide-fork-core 0.16.0](https://docs.rs/crate/teloxide-fork-core/0.16.0/source/src/payloads/) |
| Позже в декабре | [Jingzhe](https://docs.rs/crate/jingzhe/0.2.0/source/src/requests/bot.rs), [Paperplane](https://docs.rs/crate/paperplane-client/1.1.0/source/src/generated/methods.rs), [AunuTG](https://docs.rs/crate/aunutg/0.2.0/source/src/methods.rs), [tg-bot](https://docs.rs/crate/tg-bot/0.1.0/source/spec/api.json) и [Telorite](https://docs.rs/crate/telorite-core/0.17.0/source/src/payloads/). Стандартный `get_me()` в Paperplane по-прежнему возвращает `User`; полный ответ отдаёт `get_me_full()` |

**Эксперимент в Relega.** В отдельной копии я заменил схему 10.4 на [10.5 из того же апстрима](https://github.com/PaulSonOfLars/telegram-bot-api-spec/blob/dec1bc21faace4d2b34469f0a1d72fe730c8bb8a/api.json) и запустил `cargo relega codegen`. С тем же генератором выросло число типов (с 425 до 426), методов (с 193 до 194) и параметров (с 982 до 997). В обоих срезах было 29 типов обновлений.

На первой проверке [контрактные тесты](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/contract.rs) остановились на `194 != 193`, а [тест `getMe`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/tests/client.rs) не скомпилировался из-за явного типа `User`. После обновления ожидаемых счётчиков, версии, типа ответа и фикстур `getMe` в клиенте и HTTP-крейтах **все 83 теста целевых крейтов прошли** (`relega-telegram-types`, `relega-telegram-client`, `relega-telegram-reqwest`, `xtask`). После эксперимента рабочее дерево оставили на 10.4.

**Текущий репозиторий.** С тех пор [вендоризованная схема](https://github.com/bondiano/relega/blob/main/codegen/telegram/api.json) перешла на Bot API 10.5. Актуальные счётчики и проверки при обновлении перечислены в [руководстве по генератору](https://github.com/bondiano/relega/blob/main/codegen/README.md).

Реальные релизы требуют также проверки совместимости с существующими данными. Версия 10.5 добавила новые обязательные поля в полный ответ, поле `WriteAccessAllowed.inviter` и изменила представление сворачиваемых цитат (`text → blocks`). Разумная цель для Relega: выпускать проверенное обновление с примером миграции в течение недели после релиза Telegram.

## Что уже реализовано по итогам обзора от 24 декабря

Все четыре приоритета, выделенные в исходном обзоре, доведены до реализации в workspace:

1. **Прямой путь от оффлайн-теста к работающему боту (выполнено):** `polling_from_env`, `templates/bot`, `examples/admin_feature` и `crates/tokio/examples/echo` используют одну и ту же сборку `Bot`/`Router` в тестах и в живом polling/вебхуках, а MSRV снижен с `1.100` до **`1.94`** в [`Cargo.toml`](https://github.com/bondiano/relega/blob/main/Cargo.toml).
2. **Одна функция ключа для очередей, состояния и тестов (выполнено):** [`relega-tokio::Registry`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) изолирует FIFO-очереди и состояние под тем же ключом, что и `conversation()`, что покрыто сценарием `S3` в `relega-bench`.
3. **Сбои и типизированные проверки в сценарных тестах (выполнено):** `relega-testing` даёт типизированные проверки `expect_call::<R>()`, `stateful_telegram()`, `DialogDriver`, `agent_conversation()` и реальные матрицы падений ОС (`abort()`) на SQLite и PostgreSQL.
4. **Живая межпроцессная передача сессии и явная политика `Unknown` (выполнено):** [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) и [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md) обеспечивают передачу владения с epoch fencing и fail-closed сверку `EffectStatus::Unknown` (подтверждено TLA+/TLC, 256-seed DST и примерами `examples/webrooms`, `examples/store`, `examples/agent`).

**Критерий выбора.** Для уведомлений уже достаточно Frankenstein или tgbot. Для командного бота на Redis стоит сравнить telers и teloxide исходя из нужной версии Bot API. Relega становится убедительным выбором в тот момент, когда разработчик может воспроизвести критический сбой в длинном диалоге за один локальный прогон тестов и проверить, кто продолжил работу, что записалось в базу и что увидел пользователь.

<a id="catalog"></a>

## Другие библиотеки

«Мес.» означает число разных месяцев в 2026 году с неотозванными релизами. Для небольших проектов это грубый ориентир ритма релизов, а не оценка качества кода.

### Фреймворки, форки и рантаймы

| Крейт | Версия · дата | Мес. | Что интересного | Ограничения |
| --- | --- | ---: | --- | --- |
| [teloxide-fork](https://docs.rs/crate/teloxide-fork/0.20.0) | 0.20.0 · 2026-12-01 | 2 | Собственное ядро, макросы и dptree; Bot API 10.5; знакомые импорты `teloxide` | Отдельная ветка зависимостей. При переносе проверяйте изменённые сигнатуры, например `send_message(text).chat_id(id)` |
| [ronami](https://docs.rs/crate/ronami/1.5.0) | 1.5.0 · 2026-11-06 | 2 | Вариант teloxide с rich-сообщениями, сообществами и эфемерными ответами | Заявляет [API 10.3](https://github.com/ZethRise/Ronami). В ядре 1.5.0 нет `setMySettings` |
| [teloxide-ng](https://docs.rs/crate/teloxide-ng/0.17.1) | 0.17.1 · 2026-02-10 | 1 | Близок к API апстрима; в релизе заявлен API 9.3 | Один релиз; ссылка на репозиторий ведёт в апстрим, поэтому дальнейший график обновлений неясен |
| [rust-tg-bot](https://docs.rs/crate/rust-tg-bot/1.0.1) | 1.0.1 · 2026-11-20 | 3 | Модель `python-telegram-bot`, типизированный `ConversationHandler`, фоновые задачи, персистентное хранилище | API 10.4. В диалогах с активными обработчиками нужно учитывать [режим `WAITING`](https://docs.rs/crate/rust-tg-bot-ext/1.0.1/source/src/handlers/conversation.rs), способный отбрасывать события |
| [ferobot](https://docs.rs/crate/ferobot/0.2.4) | 0.2.4 · 2026-11-21 | 6 | Сгенерированный клиент, Dispatcher, middleware, диалоги в Redis, сменный HTTP-клиент | [Шаги диалога](https://docs.rs/crate/ferobot/0.2.4/source/src/framework/handlers/conversation.rs) адресуются строками; Rust не поймает опечатки |
| [tgbotrs](https://docs.rs/crate/tgbotrs/0.2.1) | 0.2.1 · 2026-05-01 | 4 | Dispatcher, Poller, сервер вебхуков и собственный `BotClient` для тестов | В README указан API 9.4. Автор тот же, что и у похожего ferobot; рискованно считать их независимыми экосистемами |
| [tg-bot](https://docs.rs/crate/tg-bot/0.1.0) | 0.1.0 · 2026-12-21 | 1 | Сессии, меню, мастера, SQLite, ожидание следующего сообщения внутри async-функции | При остановке [активные ожидания](https://docs.rs/crate/tg-bot/0.1.0/source/src/conversation.rs) завершаются с `Stopped`; для продолжения после перезапуска шаг нужно сохранять |
| [surfgram](https://docs.rs/crate/surfgram/0.1.36) | 0.1.36 · 2026-12-15 | 1 | Атрибутные макросы на функциях, FSM на перечислениях с данными, плагины, [`MockBot`](https://docs.rs/crate/surfgram-testing/0.1.36) | Все 12 релизов фасада вышли за два дня. [Схема кодогенерации](https://docs.rs/crate/surfgram-codegen/0.1.36/source/api.json) в этой версии нацелена на API 10.4 |
| [nyagram](https://docs.rs/crate/nyagram/0.1.0) | 0.1.0 · 2026-12-01 | 1 | Атрибуты команд, права и уровни доступа, FSM, хранение сессий и смещения polling в SQLite, Redis, MariaDB | Один релиз. Схема 10.4; `get_me` возвращает `User` |
| [jingzhe](https://docs.rs/crate/jingzhe/0.2.0) | 0.2.0 · 2026-12-02 | 1 | Команды, общее состояние, callback-запросы, polling и Axum. Модели 10.5 написаны вручную | Оба релиза вышли в один день. Автор предупреждает о ломающих изменениях до 1.0 |
| [rustigram](https://docs.rs/crate/rustigram/0.12.0) | 0.12.0 · 2026-08-16 | 5 | Модульные крейты, фильтры, макросы, Mini Apps, мост Axum + TypeScript | Заявлен API 10.2. Встроенное [`DialogueStorage`](https://docs.rs/crate/rustigram/0.12.0/source/README.md) хранит типы через `Any` в памяти |
| [rustgram-api](https://docs.rs/crate/rustgram-api/0.1.0) | 0.1.0 · 2026-11-11 | 1 | Вложенные роутеры, middleware, FSM, проверка HTML-виджета, вебхуки | Один релиз на API 10.4. По умолчанию хранилище в памяти; надёжные бэкенды подключаются через `StateStorage` |
| [telegram-rs-2](https://docs.rs/crate/telegram-rs-2/0.1.3) | 0.1.3 · 2026-11-15 | 3 | Команды, клавиатуры, вебхук на Actix, Mini Apps и TON Connect | Узкий фокус. В исходниках релиза не найдено встроенных обёрток для новых методов вроде `setMySettings` |
| [aiogram](https://docs.rs/crate/aiogram/0.1.0) | 0.1.0 · 2026-08-01 | 1 | Rust-порт с роутерами, сценами, историей и вариантами хранения в Redis/MongoDB | Один релиз под API 10.2. Паритет с одноимённой библиотекой на Python заявлен как прямая цель |
| [telexide-fork](https://docs.rs/crate/telexide-fork/0.2.6) | 0.2.6 · 2026-12-11 | 1 | Форк Telexide с настраиваемым HTTP, макросами команд, polling и вебхуками | Обновился после паузы. В [списке эндпоинтов](https://docs.rs/crate/telexide-fork/0.2.6/source/src/api/endpoints.rs) нет `sendWidget` и `setMySettings` |
| [xgram](https://docs.rs/crate/xgram/0.3.0) | 0.3.0 · 2026-09-19 | 2 | Прямая привязка обработчиков команд, макрос `command_handler`, Tokio | Автор указывает для сборки Rust nightly |
| [maestro-tgbot](https://docs.rs/crate/maestro-tgbot/0.0.2) | 0.0.2 · 2026-04-19 | 1 | Макрос `bot!` и прямые вызовы по имени метода | [API](https://docs.rs/crate/maestro-tgbot/0.0.2/source/src/bot.rs) принимает строковые параметры и возвращает строки. Глобальный экземпляр `OnceLock` неудобен для изолированных тестов |
| [ll-rust](https://docs.rs/crate/ll-rust/0.1.0) | 0.1.0 · 2026-11-27 | 1 | Очередь на диске, повторы при старте, журнал отказов dead-letter, хуки остановки | Только каркас. Приём вебхуков и цикл polling остаются за приложением; HTTP-хелпер вызывает внешний `curl` |

### Автономные клиенты

| Крейт | Версия · дата | Мес. | Что интересного | Ограничения |
| --- | --- | ---: | --- | --- |
| [aunutg](https://docs.rs/crate/aunutg/0.2.0) | 0.2.0 · 2026-12-19 | 1 | Типизированные билдеры, polling, обработка HTTP 429, методы 10.5 | Роутинг и FSM остаются за приложением. В README загрузка альбомов всё ещё значится в планах, хотя [метод уже есть](https://docs.rs/crate/aunutg/0.2.0/source/src/methods.rs) |
| [telegram-guru](https://docs.rs/crate/telegram-guru/0.1.2) | 0.1.2 · 2026-11-30 | 1 | Сгенерирован по той же спецификации, что и Relega; sync и async | Несмотря на обещание ежедневных обновлений в README, релиз всё ещё несёт схему 10.4 |
| [telegram-api-client](https://docs.rs/crate/telegram-api-client/0.1.8) | 0.1.8 · 2026-10-28 | 1 | Сменный транспорт и моки. [Различает](https://docs.rs/crate/telegram-api-client/0.1.8/source/README.md) временные сбои, неопределённые исходы и фатальные ошибки | Модели обновлений рассчитаны на 10.3 с ограниченным набором методов. Обработка неопределённых исходов остаётся за приложением |
| [shilling](https://docs.rs/crate/shilling/0.2.3) | 0.2.3 · 2026-12-20 | 4 | Типизированные ID, long polling, ограниченные таймауты и отложенные повторы | Покрывает подмножество методов; даже разбор команд остаётся на приложении |
| [conogram](https://docs.rs/crate/conogram/0.2.31) | 0.2.31 · 2026-11-09 | 2 | Кеши callback-данных и участников чата, общие настройки запросов по умолчанию | В [крейте](https://docs.rs/crate/conogram/0.2.31/source/src/methods/) не найдено типизированных `sendWidget` и `setMySettings` |
| [tele](https://docs.rs/crate/tele/0.1.25) | 0.1.25 · 2026-09-22 | 5 | Клиент на `reqx`, асинхронные и блокирующие вызовы, отдельный расширенный набор методов | Закрепляет 185 методов из API 10.3 |
| [laser_tele](https://docs.rs/crate/laser_tele/2.1.0) | 2.1.0 · 2026-10-05 | 1 | Одинаковые операции в режимах Tokio и blocking, обобщённый запасной вызов `call` | Типизированный парсинг покрывает 27 типов обновлений из API 10.3 |
| [frakti](https://docs.rs/crate/frakti/0.51.0) | 0.51.0 · 2026-07-19 | 4 | Форк Frankenstein для однопоточных окружений без ограничений `Send + Sync` | Убирает синхронный клиент; не рассчитан на многопоточный исполнитель |
| [telegram-api-rs](https://docs.rs/crate/telegram-api-rs/0.1.5) | 0.1.5 · 2026-10-15 | 2 | API следует документации Telegram; есть блокирующий режим | Автор отмечает неполноту; перед выбором проверьте наличие нужных методов |
| [nago-telegram](https://docs.rs/crate/nago-telegram/0.1.0) | 0.1.0 · 2026-09-24 | 1 | Стек `nago-http` без Tokio, long polling, клавиатуры, вебхуки | Базовые операции типизированы; всё остальное идёт через `Bot::call` |
| [turingram](https://docs.rs/crate/turingram/0.1.0) | 0.1.0 · 2026-04-14 | 1 | Сменный исполнитель, таргет Cloudflare Workers, неизвестные события сохраняются как JSON | Небольшое подмножество методов для сообщений и callback-запросов |
| [tgrs](https://docs.rs/crate/tgrs/0.1.0) | 0.1.0 · 2026-08-14 | 1 | Компактный асинхронный клиент с билдерами запросов | Один релиз, узкое покрытие методов; роутинг и состояние приложения нужно добавлять отдельно |

### Ещё четыре проекта на GitHub

Даты относятся к проверенному коммиту. Два репозитория `tgbot-rs` принадлежат разным авторам.

| Проект | Дата | Заметные особенности | Ограничение |
| --- | --- | --- | --- |
| [maksimEgo/tgbot-rs](https://github.com/maksimEgo/tgbot-rs/tree/283f06b86d32eab7f2754ab6cf570aff557dbf18) | 2026-12-22 | API 10.5, мультибот, общий пул, сдвигает смещение polling по непрерывному успешному префиксу пакета | Возможна повторная доставка между побочным эффектом и сохранением смещения. Для неизвестных вариантов нужно отдельно доставать сырой JSON |
| [cloudapp3/tgbot-rs](https://github.com/cloudapp3/tgbot-rs/tree/27bd71447ecb48fefca8a7ecb0bc2438ea0307a3) | 2026-12-09 | Сменный транспорт, потоковая загрузка файлов, лимит конкурентности, моки без портов | API 10.3. `AckAfterEnqueue` подтверждает постановку в очередь; успех обработчика нужно отслеживать отдельно |
| [Telora](https://github.com/hamidrezakp/telora/tree/16d5108880055fb98df29a8e51932125e5aae582) | 2026-10-24 | Извлечение аргументов, явные ответы, лимит конкурентности по ключам, настраиваемая точка подтверждения вебхука, Cloudflare Workers | Раннее превью на схеме 10.3. Отказоустойчивое сохранение входящей очереди всё ещё в планах |
| [rattle-telegram](https://github.com/Venius24/rattle-telegram/tree/b0869c6eeae1e95a239e402ef8e24eae3a8dcfed) | 2026-12-21 | Особый случай: написан на Rattle, но собирается через Cargo. Небольшой диспетчер без зависимостей | Только последовательный long polling; нет async, вебхуков и встроенного FSM |

### Надстройки и инструменты экосистемы

- **Тестирование teloxide.** [teloxide_tests 0.4.0](https://docs.rs/teloxide_tests/0.4.0/teloxide_tests/mock_bot/struct.MockBot.html) открывает доступ к состоянию диалога, запросам и файлам, но ограничивает одновременное создание `MockBot` и изменяет переменные окружения. [teremock 0.5.7](https://docs.rs/crate/teremock/0.5.7) поднимает отдельный сервер на тест, поддерживает цепочки сообщений и нажатия кнопок и ориентирован на видимые ответы. Одной лишь изоляции тестов мало, чтобы менять фреймворк.
- **Расширения для teloxide.** [tg-raw](https://github.com/websanya/tg-raw/tree/34f5cc8e90dd7d50b41173e5c6383d500bb9eaec) добавляет новые кнопки и разбор неизвестных полей. [teloxide-router](https://docs.rs/crate/teloxide-router/0.1.0-alpha.1) упрощает регистрацию обработчиков через атрибуты. [telegram-botkit](https://github.com/yoozzeek/telegram-botkit) даёт декларативные экраны. Если болит одна конкретная задача, может хватить одного расширения.
- **Прикладные слои.** [telegram-laravel](https://docs.rs/crate/telegram-laravel/0.5.0) добавляет меню, диалоги и тестовые дубли поверх Frankenstein. [laravel-telegraph](https://docs.rs/crate/laravel-telegraph/1.2.0) строится на `teloxide-core`. [laravel-telegram](https://docs.rs/crate/laravel-telegram/0.2.4) объединяет SDK с уведомлениями. Мультиплатформенным проектам подойдут [botkit-telegram](https://docs.rs/crate/botkit-telegram/0.2.0), [FoukoApi](https://docs.rs/crate/foukoapi/0.1.2-alpha.2) и [адаптер Oxidebot](https://docs.rs/crate/telegram_bot_oxidebot/0.1.4).
- **Узкие утилиты.** [gramic](https://docs.rs/crate/gramic/0.1.0) управляет вебхуками, [telegateway](https://docs.rs/crate/telegateway/0.3.0) ограничивает входящий трафик по чатам, а [kcode-tg-kennedy-bot](https://docs.rs/crate/kcode-tg-kennedy-bot/0.5.9) сочетает собственное окружение с сохранением состояния транспорта. [Lazygram](https://docs.rs/crate/lazygram-core/0.1.1) исполняет собственный скриптовый язык.
- **Альтернативные протоколы Telegram.** [grammers-client](https://docs.rs/crate/grammers-client/0.12.0), [Ferogram](https://docs.rs/crate/ferogram/0.6.9), [Vaegram](https://docs.rs/crate/vaegram/0.4.0) и [Blazegram](https://docs.rs/crate/blazegram/0.4.2) работают по MTProto; [tdlib-rs](https://docs.rs/crate/tdlib-rs/1.4.0) оборачивает TDLib. Это отдельная ветка для юзерботов и кастомных клиентов; у Blazegram выделяются декларативные экраны и обновление сообщений по диффу.

<a id="method"></a>

## Методология и границы выборки

Я проверил [список примеров Telegram](https://core.telegram.org/bots/samples#rust), [поиск по crates.io](https://crates.io/api/v1/crates?q=telegram&per_page=100&sort=recent-updates) и [GitHub](https://github.com/search?q=%22telegram+bot%22+language%3ARust+framework&type=repositories). На crates.io я прошёл все 18 страниц выдачи по запросу `telegram`, отсортированной по свежим обновлениям (1747 уникальных имён), плюс дополнительные запросы `telegram bot`, `tg-bot`, `tgbot`, `botapi`, `teloxide` и известные семейства с форками, вручную отбирая библиотеки общего назначения. Поиск по метаданным всё же может пропустить неопубликованные проекты или крейты с нестандартным описанием.

В основные таблицы вошли **38 крейтов**, у которых в 2026 году был либо релиз, либо активность в основной ветке. Фасады и их внутренние крейты сгруппированы вместе. Автономный клиент tgbot и слой Carapax посчитаны отдельно, как и форки под разными именами. Ещё четыре проекта изучены через GitHub. Таблицы отражают выбор перед разработчиком, а не число независимых команд или зрелых экосистем.

Версии и даты взяты из [индекса Cargo](https://index.crates.io/te/le/telers) (`pubtime` и `yanked`); скачивания взяты из [API crates.io](https://crates.io/api/v1/crates/teloxide). Когда README, поисковый кеш и дерево исходников расходились, приоритет оставался за исходным кодом опубликованного релиза. Оценка опиралась на исходный код, документацию и примеры; сторонние боты не запускались, а сравнительные замеры производительности и отказоустойчивости не проводились.

**Заброшенные и пограничные проекты.** [telegram-bot](https://docs.rs/crate/telegram-bot/0.8.0) и [tbot](https://docs.rs/crate/tbot/0.6.7) последний раз публиковались в 2020 году; [telebot](https://docs.rs/crate/telebot/0.3.1) вышел в 2019 году. Последний найденный коммит в основной ветке [MOBOT](https://github.com/0xfe/mobot/commit/cd826c540c3ff848a06b94f06b7155f587a7f638) датирован 2024 годом; у [Ferrisgram](https://github.com/ferrisgram/ferrisgram/commit/d0c6ff7be9a7f0b0ea0faf0fb9de574c38b5b1e2) и [Syfaro/tgbotapi-rs](https://github.com/Syfaro/tgbotapi-rs/commit/bd553c1da140fdd5ae270d9b34c80c85cf21bae3) последний коммит датирован 2025 годом. Попадание в список Telegram или стабильные скачивания сами по себе не означают активную поддержку.
