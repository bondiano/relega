---
title: "Бенчмарки и сравнение фреймворков"
description: "Воспроизводимые локальные бенчмарки Telegram Bot API через relega-bench: сравнение Relega с teloxide, telers, paperplane-tg, grammY и aiogram, изоляция шумных соседей (S3) и цена долговечности (S6)."
sidebar:
  label: "Бенчмарки и сравнение"
---

В составе Relega есть воспроизводимый локальный мок-сервер Telegram Bot API и генератор открытой нагрузки (`relega-bench`), а в каталоге [`benchmarks/compare/`](https://github.com/bondiano/relega/tree/main/benchmarks/compare) лежат эквивалентные тестовые боты для пяти популярных фреймворков:

- **Relega 0.3** (Rust, `relega-axum` + `relega-tokio`, отдельные акторные очереди на чат, проверка секрета за постоянное время и `PollingAckMode::{OnCompleteBarrier, InMemoryPipelined, DurablePipelined}`)
- **teloxide 0.17.0** (Rust, вебхук на `axum` с `tokio::spawn` и polling через `Dispatcher`)
- **telers 1.0.0-beta.13** (Rust, `webhooks-axum` `UpdatesHandler` и polling через `Dispatcher`)
- **paperplane-tg 1.1.0** (Rust, `webhook().background(true)` и `run_polling`)
- **grammY 1.48.1** (TypeScript на Bun 1.4.4, вебхук на `Bun.serve` и `bot.start()` для polling)
- **aiogram 3.34.0** (Python на CPython 3.14.10 / `uv`, вебхук на `aiohttp` и `dp.start_polling`)

## Стенд и методика замеров

Таблицы сравнения фреймворков показывают замеры для Relega 0.3. [Тестовый бот](https://github.com/bondiano/relega/blob/main/benchmarks/compare/relega-bot/Cargo.toml) использует локальные зависимости, поэтому повторный запуск измерит код из вашей копии репозитория. Результаты для кластера v0.4.0 получены отдельным тестом, указанным ниже. Установите Rust, Bun, `uv` и `nc` и выполните команду в корне репозитория.

```sh
COUNT=5000 CHATS=200 CONNS=40 ./benchmarks/compare/run.sh
```

| Параметр | Значение |
| --- | --- |
| Машина | Apple M4 Max (16 ядер CPU, 64 ГБ объединённой памяти, macOS) |
| Среды исполнения | Rust `1.100.1` (`--release`), Bun `1.4.4`, CPython `3.14.10` (`uv`) |
| Нагрузка | `5 000` обновлений по `200` разным приватным чатам: 70% текстовых команд `/ping` (`sendMessage`) + 30% callback-запросов `act:*` (`answerCallbackQuery`) |
| Сетевой профиль | Локальный loopback HTTP (`127.0.0.1`) без искусственной задержки, `40` параллельных вебхук-соединений (дефолтный `max_connections` в Telegram) |
| Критерий зачёта | Каждый бот обязан вернуть `5 000 / 5 000` коррелированных ответов в Bot API (`complete=true`) |

Каждый бот общается по реальному loopback HTTP с одним и тем же сервером `relega-bench mock`, поэтому замеры честно включают сериализацию JSON/multipart, роутинг, пул HTTP-клиента, приём вебхуков и планировщик рантайма.

## Сравнение в режиме Webhook

Вебхуки остаются основным рабочим способом приёма обновлений для нагруженных Telegram-ботов.

| Фреймворк | Рантайм | Пропускная способность | E2E p50 / p95 / p99 | HTTP 200 ACK p50 / p95 / p99 |
| --- | --- | ---: | --- | --- |
| **Relega 0.3** | Rust `1.100.1` (Tokio + Axum + акторы на чат) | **62 207 rps** | **47.90 ms / 70.84 ms / 72.84 ms** | **490.3 us / 1.27 ms / 1.85 ms** |
| **teloxide 0.17.0** | Rust `1.100.1` (Tokio + Axum) | 61 076 rps | 45.49 ms / 71.77 ms / 73.75 ms | 549.1 us / 1.14 ms / 2.06 ms |
| **paperplane-tg 1.1.0** | Rust `1.100.1` (Tokio + Axum) | 52 857 rps | 52.03 ms / 83.74 ms / 86.24 ms | 636.6 us / 1.29 ms / 2.00 ms |
| **telers 1.0.0-beta.13** | Rust `1.100.1` (Tokio + Axum) | 46 609 rps | 56.48 ms / 93.31 ms / 96.76 ms | 734.9 us / 1.35 ms / 3.36 ms |
| **grammY 1.48.1** | Bun `1.4.4` (`Bun.serve`) | 38 085 rps | 70.68 ms / 119.00 ms / 123.01 ms | 862.8 us / 1.59 ms / 2.82 ms |
| **aiogram 3.34.0** | CPython `3.14.10` (`aiohttp`) | 4 062 rps | 586.33 ms / 1 125.52 ms / 1 210.68 ms | 9.16 ms / 10.89 ms / 47.01 ms |

Что показывают замеры:

- Relega показала самую высокую пропускную способность вебхуков (**62 207 rps**) и самый низкий хвостовой E2E p99 (**72.84 ms**), причём с включённой проверкой заголовка `X-Telegram-Bot-Api-Secret-Token` за постоянное время, потоковым ограничением размера тела и строгой FIFO-изоляцией акторов по чатам.
- Относительно `aiogram 3.34.0` Relega быстрее в **15.3 раза** по пропускной способности при **16.6-кратном** выигрыше в E2E p99.
- Относительно `grammY 1.48.1` на Bun Relega даёт **1.63x** по RPS и **1.69x** по E2E p99, сохраняя ограниченные очереди и защиту от гонок по состоянию чата.

## Сравнение в режиме Long Polling

В режиме `getUpdates` (батчи по 100 обновлений) результат сильно зависит от того, **в какой момент фреймворк сдвигает `offset`**. Начиная с v0.3.0, драйвер `relega-tokio::Polling` поддерживает три явных режима `PollingAckMode`, позволяя выбрать нужный баланс скорости и сохранности:

| Фреймворк | Рантайм | Пропускная способность | E2E p50 / p95 / p99 | Семантика подтверждения `offset` |
| --- | --- | ---: | --- | --- |
| **Relega 0.3 (`InMemoryPipelined { max_in_flight: 512 }`)** | Rust `1.100.1` | **78 996 rps** | **41.08 ms / 61.50 ms / 63.12 ms** | Сдвигает `offset` после постановки в ограниченные почтовые ящики акторов (backpressure без пропусков, дренирование на `Ctrl+C`) |
| **paperplane-tg 1.1.0** | Rust `1.100.1` | 53 185 rps | 52.40 ms / 90.54 ms / 93.68 ms | Сразу сдвигает `offset` и запускает обработчики в фоне |
| **teloxide 0.17.0** | Rust `1.100.1` | 40 242 rps | 67.27 ms / 119.07 ms / 123.74 ms | Фоновая диспетчеризация батча без барьера завершения |
| **telers 1.0.0-beta.13** | Rust `1.100.1` | 21 456 rps | 125.33 ms / 223.43 ms / 232.87 ms | Отдельные фоновые задачи на каждое обновление |
| **grammY 1.48.1** | Bun `1.4.4` | 18 909 rps | 136.38 ms / 253.76 ms / 262.47 ms | Однопоточный цикл обработки JS |
| **Relega 0.3 (`DurablePipelined { max_in_flight: 512 }` + SQLite WAL/FULL)** | Rust `1.100.1` | **11 115 rps** | **299.14 ms / 434.93 ms / 447.60 ms** | Сдвигает `offset` после коммита `Tx1` SQLite WAL+FULL в `DurableIngress::admit` и ведёт локальный чекпоинт завершённого префикса |
| **Relega 0.3 (`OnCompleteBarrier`, по умолчанию)** | Rust `1.100.1` | 6 654 rps | 354.15 ms / 721.50 ms / 750.98 ms | **Безопасный барьер `offset`**: ждёт приёма/завершения батча перед сдвигом `offset` |
| **aiogram 3.34.0** | CPython `3.14.10` | 4 196 rps | 626.14 ms / 1 157.28 ms / 1 186.49 ms | Цикл событий `asyncio` |

Как выбрать `PollingAckMode`:

- **`InMemoryPipelined { max_in_flight }`** выдаёт **78 996 rps** (**в 1.49 раза** быстрее `paperplane-tg` и **в 1.96 раза** быстрее `teloxide`), удерживая ограниченное окно параллелизма, FIFO-изоляцию чатов и корректное дренирование на `Ctrl+C`; при `SIGKILL` незавершённые ходы в RAM теряются.
- **`DurablePipelined { max_in_flight }`** фиксирует каждое обновление в SQLite `WAL` + `synchronous=FULL` через `DurableIngress::admit` до сдвига `offset`, удерживая **11 115 долговечных обновлений в секунду**, переживая `SIGKILL` без потери данных и отслеживая непрерывный префикс завершения (`Running::completed_offset()`).
- **`OnCompleteBarrier`** остаётся консервативным значением по умолчанию, когда `DurableIngress` не подключён и требуется строгое завершение каждого батча до подтверждения смещения.

## Изоляция шумных соседей (S3), backpressure (S4), приоритетные полосы (S5) и цена долговечности (S6)

Голый эхо-RPS на пустых обработчиках слабо отражает реальные отказы в продакшене. Встроенный набор сценариев `relega-bench scenarios --scenario all --profile zero` проверяет шесть боевых профилей нагрузки поверх локального HTTP:

| Сценарий | Обновления / ответы | Пропускная способность | Healthy E2E p50 / p95 / p99 | RSS | Ключевой результат |
| --- | ---: | ---: | --- | ---: | --- |
| `S1-webhook-zero` | 1 000 / 1 000 | 41 818 rps | 12.83 ms / 21.19 ms / 21.77 ms | 30 MiB | 32 команды + callback + аудит-middleware; HTTP 200 ACK p50/p99 = 995 us / 1.83 ms |
| `S1-polling-zero` | 1 000 / 1 000 | 9 174 rps | 61.45 ms / 108.57 ms / 108.88 ms | 34 MiB | Вызовов `getUpdates` = 10, `max_offset = 901` |
| `S2a-fsm-memory` | 1 500 / 1 500 | 43 416 rps | 5.24 ms / 14.30 ms / 15.06 ms | 39 MiB | 500 пользователей x 3 шага FSM в акторах в памяти |
| `S2b-fsm-sqlite` | 180 / 180 | 11 555 rps | 4.32 ms / 8.02 ms / 8.48 ms | 41 MiB | 60 пользователей x 3 шага FSM с SQLite WAL+FULL (`get` + `set` на ход) |
| `S3a-hol-cross-chat` | 206 / 206 | 375 rps | **2.93 ms / 3.86 ms / 3.95 ms** | 42 MiB | Шумный чат: p50 = `366.64 ms`; здоровые чаты не страдают (**в 93 раза** быстрее) |
| `S3b-group-by-chat-sender` | 41 / 41 | 289 rps | **3.77 ms / 5.96 ms / 6.63 ms** | 42 MiB | `by_chat_and_sender` изолирует пользователя B от медленного пользователя A в той же группе |
| `S3b-group-by-chat-only` | 41 / 41 | 271 rps | 130.26 ms / 132.81 ms / 134.40 ms | 42 MiB | `by_chat` даёт полную блокировку в голове очереди (**в 34.5 раза** медленнее для B) |
| `S4-overload-backpressure` | 230 / 66 | 585 rps | **2.67 ms / 4.06 ms / 4.18 ms** | 42 MiB | Отсечка `401=20`, `413=10`; шторм отбрасывается с `503=164`, принятые ходы идут быстрее 5 ms |
| `S5a-priority-reserve` | 20 / 20 | 749 rps | **2.67 ms / 3.76 ms / 4.13 ms** | 43 MiB | `pre_checkout_query` на фоне рассылки: `expired(>10s) = 0`, `bulk_sent = 40` |
| `S5b-flat-queue` | 20 / 20 | 20 rps | 989.57 ms / 990.23 ms / 990.23 ms | 43 MiB | Та же нагрузка без приоритетной полосы: задержка оплаты **в 370 раз** выше |
| `S6a-ack-inmemory` | 80 / 80 | 11 684 rps | 4.12 ms / 5.68 ms / 5.77 ms | 43 MiB | `AckBoundary::InMemory`: HTTP 200 ACK p50/p99 = **0.96 ms / 2.64 ms** |
| `S6b-ack-logged-sqlite` | 40 / 40 | **2 763 rps** | 10.92 ms / 13.76 ms / 14.05 ms | 45 MiB | `AckBoundary::Logged` (SQLite WAL+FULL + дедупликация + outbox): HTTP 200 ACK p50/p99 = **1.60 ms / 4.30 ms**, `dup_turns = 0` |

### Что показывают сценарии S3, S5 и S6

1. **Изоляция шумных соседей (S3):** отдельные очереди на чат и пару `(chat, sender)` удерживают задержку здоровых пользователей в пределах **2.93–3.77 ms p50**, даже когда медленный обработчик тормозит на **366.64 ms** (в другом чате) или **130.26 ms** (в той же группе при ключе только по чату).
2. **Защита дедлайнов оплаты (S5):** Telegram отменяет `pre_checkout_query` через 10 секунд. Приоритетная полоса в `RequestQueue` снижает p99 подтверждения оплаты с **990.23 ms** до **4.13 ms** во время массовой рассылки.
3. **Цена долговечности (S6):** переход с `AckBoundary::InMemory` на краш-устойчивый `AckBoundary::Logged` (SQLite `WAL` + `synchronous=FULL`, надёжный outbox и защита от дублей) добавляет всего **+0.64 ms** к медиане HTTP `200` ACK (`0.96 ms` против `1.60 ms`) и удерживает **2 763 долговечных обновления в секунду** на одном файле базы данных.

## Живые кластерные бенчмарки v0.4.0 (mTLS 1.3 + `F_FULLFSYNC` + `redb`)

Измерено на Apple M4 Max (`rustc 1.100.1`, `--release`, реальный TCP + mutual TLS 1.3, строгий `F_FULLFSYNC` для WAL и ACID-таблицы `redb` в [`crates/cluster-store/tests/cluster_store_bench.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-store/tests/cluster_store_bench.rs)):

| Сценарий | База v0.3.0 | Результат v0.4.0 | Задержка (p50 / p99) | Примечания |
| --- | ---: | ---: | --- | --- |
| 3 воутера, 1 шард (WAL) | 741.5 ops/s | **2 825.0 ops/s** (`3.81x`) | 13.88 ms / 16.70 ms | Конвейерный Multi-Paxos + бинарный Wire v3 + `NodeGroupWal` |
| 3 воутера, 1 шард (`redb`) | н/д | **2 696.1 ops/s** (`3.64x`) | 12.74 ms / 17.31 ms | Полная материализация в ACID `redb` |
| 3 воутера, 64 шарда (`redb`) / 256 шардов (WAL) | 188.8 ops/s (8 шардов) | **1 163.4 / 1 238.4 ops/s** | 26.63 / 25.74 ms p50 | Групповой коммит `NodeGroupWal` |
| Конкурентная запись во все 3 воутера | 45.3 ops/s | **2 889.9 ops/s** (`63.8x`) | 10.65 ms / 16.68 ms | Деградация **11.8%** от одного лидера (`3 276.8 ops/s`) |
| Кворумный `ReadIndex` (линеаризуемые чтения) | 28.0 ops/s (`Barrier`) | **6 036.8 ops/s** (`215x`) | **0.13 ms / 0.48 ms** | **`0` записей в WAL, `0` `fsync`** |
| Потоковый снимок 50 000 ключей (`544 MiB` `redb`) | >16 MiB остановка | **36.6 MiB/s** (`14.85 с`) | Write p99 `14.37 -> 21.43 ms` | Приоритетные очереди не тормозят консенсус |
| 10-минутный soak (`RELEGA_SOAK_SECS=600`) | н/д | **22 009 оп** | Стабильно под разделами | **26** FDs без роста, **19.3 MiB** RSS, **11.77 MiB** диска |

В таблице приведены замеры кворумного `ReadIndex` на действующем лидере. Для такого чтения оставьте `leader_lease_ticks = None`. Ненулевое значение включает `LeaderLease` и требует соблюдать ограничения на дрейф часов. См. [руководство по кластеру](/relega/ru/docs/cluster/).

## Как воспроизвести локально

```sh
# 1. Полное сравнение 6 фреймворков + внутренние сценарии Relega S1..S6
COUNT=5000 CHATS=200 CONNS=40 ./benchmarks/compare/run.sh

# 2. Только внутренние сценарии Relega (S1..S6)
cargo run --release -p relega-bench -- scenarios --scenario all --profile zero

# 3. Внутренние микробенчмарки (I1..I10: кодек, реестр, sqlite, crc32)
cargo run --release -p relega-bench -- internal

# 4. Живые кластерные бенчмарки (mTLS + F_FULLFSYNC + redb) и soak-тест
cargo test --locked --release -p relega-cluster-store --test cluster_store_bench -- --ignored --nocapture
```

Исходники всех шести ботов лежат в [`benchmarks/compare/`](https://github.com/bondiano/relega/tree/main/benchmarks/compare): можно проверить любой параметр, поменять нагрузку или подключить дополнительный фреймворк к `relega-bench mock`.
