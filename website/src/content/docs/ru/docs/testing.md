---
title: "Руководство по тестированию"
description: "Relega проверяет поведение на нескольких уровнях тестов: быстрые тесты диалогов в памяти без накладных расходов на HTTP и Tokio, матрицы сбоев дочерних процессов ОС, наборы для…"
sidebar:
  label: "Тестирование"
---

Relega проверяет поведение на нескольких уровнях тестов: быстрые тесты диалогов в памяти без накладных расходов на HTTP и Tokio, матрицы сбоев дочерних процессов ОС, наборы для реальных PostgreSQL/Redis/Valkey, детерминированные хаос-симуляции и проверка моделей в TLA+.

## 1. Уровни тестирования

![Многоуровневая пирамида тестирования: чистые агрегаты и офлайн-DSL внизу, бэкенды в Docker и формальная верификация TLC наверху](/relega/diagrams/d2/15-testing-tiers.svg)

| Уровень | Точка входа | Что доказывает | Скорость / требования |
| --- | --- | --- | --- |
| **Чистые модульные тесты и тесты агрегатов** | `cargo relega test core`, `cargo test -p relega-room --test portable` | Чистые `Aggregate::decide`/`evolve`, границы wire-формата CBOR, маршрутизацию, форматирование и правила повторов и конфликтов без сети и Tokio | Миллисекунды, офлайн |
| **DSL для диалогов (`relega-testing`)** | `cargo relega test testing` | Сквозное выполнение `Program` с `send`, `click("label")`, `capture_button`, `expect_reply`, `expect_state` и записью полезных нагрузок Bot API без HTTP и Tokio | Миллисекунды, офлайн |
| **Драйвер диалогов и `insta`-снэпшоты** | `cargo test -p relega-testing --features dialog`, `cargo test -p relega-restaurant` | Транскрипты `DialogDriver` для живых сообщений, отрендеренные кадры HTML/Markdown, сетки клавиатур, фенсинг callback-ревизий base36 `@<rev>` и графы диалогов DOT/Mermaid | Быстро, офлайн |
| **Конкурентный стенд владельцев ключей и рантайм** | `cargo test -p relega-testing --features tokio`, `cargo relega test runtime`, `cargo relega test http` | FIFO-очереди на каждый ключ, backpressure, карантин супервизора, таймеры с виртуальными часами, приоритеты исходящей очереди и рассылок, а также локальный HTTP polling и вебхуки по loopback | Секунды, только loopback |
| **Наборы сбоев дочерних процессов ОС** | `cargo test -p relega-sqlite`, `cargo test -p relega-group`, `cargo test -p relega-restaurant`, `cargo test -p relega-webrooms --features durable` | Реальные сбои `abort()` на границах `Tx1`/`Tx2`, отправки из outbox, срабатывания расписаний и компакции event sourcing поверх SQLite WAL (`synchronous=FULL`) | Секунды, локальные временные файлы |
| **Реальные внешние бэкенды** | `cargo relega test backends` | PostgreSQL 17 (KV + durable host + матрица сбоев + флоу), Redis 7.4 и отдельные контейнеры Valkey 8 без пропущенных тестов | Нужен Docker или `RELEGA_*_URL` |
| **Распределённая верификация и TLA+** | `cargo relega test cluster`, `cargo relega tla`, `cargo relega bench` | Хаос-тесты DST на 256 сидах, полный обход BFS, живые кластеры из 3 и 5 голосующих узлов по TCP+mTLS, линеаризуемость Wing-Gong, TLC (более 105 млн состояний) и нагрузочные бенчмарки в release-сборке | Секунды или минуты |
| **Автономные внешние потребители** | `cargo relega test consumer` | Копирует 5 независимых крейтов (`echo`, `client`, `minimal-bot`, `adapters-bot`, `mixed-consumer`) за пределы workspace для проверки сборки и изоляции зависимостей | Секунды, офлайн |
| **Compile-fail диагностика** | `cargo test --test compile_fail` | Проверяет границы типобезопасности в местах регистрации (несовпадающие типы сессий, `!Sync` `Grant<T>` внутри сессий, непроверенные `InitData` там, где требуется `VerifiedInitData`) | Секунды, офлайн |

## 2. Офлайн-DSL для диалогов (`relega-testing`)

[`conversation()`](https://github.com/bondiano/relega/blob/main/crates/testing/README.md) запускает точно ту же `Program` и функцию `session_key`, что и продакшен-`Registry`, локально записывая исходящий JSON для Bot API:

```rust
use relega::telegram::prelude::*;
use relega_testing::{conversation, mock::MockClient};

async fn echo(Text(body): Text, ctx: Ctx<MockClient>) -> BotResult<String> {
    ctx.answer(body.clone()).await?;
    Ok(Change::Set(body))
}

fn main() {
    conversation()
        .as_user(1)
        .send("Summer")
        .expect_reply("Summer")
        .expect_state(|state: &String| state == "Summer")
        .run(
            |api| Bot::new(api).plugin(Router::new().on(text, echo)),
            String::new,
        );
}
```

Основные возможности:
- **Управление контекстом:** `as_user(id)`, `in_chat(id, kind)` и `at(unix_seconds)` задают параметры для последующих ходов (`at` выставляет дату сообщений, не затрагивая таймеры рантайма).
- **Inline-кнопки.** `click("Yes")` ищет кнопку по подписи в последней клавиатуре. Создайте `let slot = relega_testing::ButtonSlot::new();`, сохраните кнопку вызовом `.capture_button("Yes", &slot)` и повторите нажатие через `.click_captured(&slot)` после редактирования сообщения или смены прав.
- **Честная проверка путей с ошибками:** мок записывает исходящую попытку *до* выбора ответа. Всегда проверяйте отдельно и возвращённый результат или ошибку, и итоговое состояние сессии; для восстановления после сбоев и внешних побочных эффектов проверяйте напрямую персистентное хранилище и получателя.

<a id="3-dialog-testing-and-snapshot-verification"></a>

## 3. Тестирование диалогов и проверка по снэпшотам

С фичей `relega-testing --features dialog` драйвер [`DialogDriver`](https://github.com/bondiano/relega/blob/main/crates/testing/src/dialog_driver.rs) прогоняет живые диалоги офлайн через полный конвейер `Update -> FlowRegistryPlugin -> DialogEngine`:

- Проверяйте сохранённый `instance_id`, типизированное состояние диалога `State`, историю шагов и активную локаль (`set_locale`).
- Управляйте диалогом по видимой подписи кнопки (`press_label`, `press_label_nth`), явному действию (`press_action`), сохранённым дескрипторам (`capture_button` + `replay_button`), сырым callback-данным, пользовательскому тексту или фотографиям.
- Снимайте через `insta` снэпшоты полных транскриптов Bot API (`transcript()`), отрендеренных кадров окна (`window_frame`), сеток клавиатур (`keyboard_grid`) и экспортированных графов диалога в DOT и Mermaid (`to_dot`, `to_mermaid`).

Полные примеры смотрите в [`crates/testing/tests/dialog_snapshots.rs`](https://github.com/bondiano/relega/blob/main/crates/testing/tests/dialog_snapshots.rs) и [`examples/restaurant/tests/restaurant_booking.rs`](https://github.com/bondiano/relega/blob/main/examples/restaurant/tests/restaurant_booking.rs).

## 4. Тестирование восстановления после сбоев и распределённых отказов

- **Имитация сбоев:** обёртки инъекции сбоев из `relega-storage` и хуки сбоев в `SqliteDurableHost` / `PostgresDurableHost` аварийно завершают запущенный дочерний тестовый бинарник в точных точках транзакции и компакции, а затем перезапускают его во втором дочернем процессе, чтобы проверить восстановление по WAL и БД без дублирования побочных эффектов.
- **Симуляция кластера и живые узлы:** используйте `relega-cluster::sim::Network` для детерминированных потерь, переупорядочивания пакетов, сетевых разделений и сбоев виртуальных дисков; тесты `relega-cluster-net` проверяют реальные сокеты TCP+mTLS, диски с `fsync`, реконфигурацию Joint Consensus и живую передачу владения между процессами ОС.
- **Внешние живые smoke-тесты:** тесты с реальной сетью (например, `live_discord_smoke` в `examples/discord`) по умолчанию помечены `#[ignore]` и требуют явных переменных окружения, поэтому `cargo relega check` остаётся на 100% детерминированным в офлайне.

## 5. Agent Evals и Time-Travel Replay (`relega-testing --features agent`)

С фичей `relega-testing --features agent` раннер [`EvalSuite`](https://github.com/bondiano/relega/blob/main/crates/testing/src/eval.rs) прогоняет JSON-датасеты сценариев поверх любого `DurableAgentRunner` (офлайн через `ScriptedLlm` или с живым провайдером):

- Проверяйте детерминированные инварианты траектории: `expected_tools`, `forbidden_tools`, `expect_hitl`, `expect_guardrail_block`, `expected_substrings`, `forbidden_substrings`, а также лимиты `max_steps`, `max_tokens` и `max_cost_microdollars`.
- Подключайте `EvalJudge` (например, `LlmEvalJudge`) для оценки по рубрике в диапазоне `[0.0, 1.0]` и сохраняйте отчёты для CI в JSON и Markdown (`EvalReport::to_json_pretty`, `EvalReport::to_markdown`).
- Разбирайте регрессии через `DurableAgentRunner::fork_from_step` (неизменяемое ветвление с шага `0..=N` с подменой промпта или выхода инструментов). Пример смотрите в [`crates/testing/tests/agent_evals_and_timetravel.rs`](https://github.com/bondiano/relega/blob/main/crates/testing/tests/agent_evals_and_timetravel.rs).
