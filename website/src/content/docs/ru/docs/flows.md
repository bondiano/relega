---
title: "Персистентные флоу"
description: "relega-flow даёт персистентные версионированные многошаговые конечные автоматы, которые переживают перезапуски, полностью освобождают задачи воркеров во время ожидания и…"
---

[`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md) даёт персистентные версионированные многошаговые конечные автоматы, которые переживают перезапуски, полностью освобождают задачи воркеров во время ожидания и работают поверх SQLite, PostgreSQL 17, Redis 7.4 и Valkey 8. В сборке по умолчанию у крейта **нет зависимостей от Telegram и Tokio**, а опциональные фичи `telegram` и `dialog` подключают его напрямую к Telegram-ботам.

![Жизненный цикл персистентного флоу, версионированный KvFlowStore, двойные дедлайны и DurableFlowDriver](/relega/diagrams/d2/12-flow-lifecycle.svg)

Каждое обновление, возобновляющее флоу, загружает версионированный экземпляр (`envelope_version` + `data_version`), проверяет двойные дедлайны (`ttl` и `wait_timeout_at`), запускает текущий шаг по его wire-имени и фиксирует полученное `StepDecision`. Когда гонки между подтверждением и таймаутом нужно сериализовать атомарно, к этому контуру подключаются `DurableFlowDriver` и `OperationLedger`.

## Когда выбирать флоу, сцены или диалоги

- Выбирайте **[Короткие ожидания и сцены](/relega/ru/docs/scenes/)**, когда хватает быстрого уточняющего вопроса или простого `enum` в сессии.
- Выбирайте **Персистентные флоу**, если вы строите собственный многосообщенческий UX в Telegram (или сценарии за пределами Telegram), которым нужны сохранность при крашах, двойные таймауты, условное ветвление или ветки `fork/join` с сабфлоу.
- Выбирайте **[Живые диалоги](/relega/ru/docs/dialogs/)**, если интерфейс состоит из одного сообщения Telegram, редактируемого на месте с управляемыми виджетами и кнопкой «Назад» (диалоги компилируются напрямую поверх `relega-flow`).

## Устойчивые к рефакторингу ключи шагов (`#[derive(FlowStep)]`)

У каждого шага флоу есть явное неизменяемое wire-имя через `#[step("...")]`, поэтому переименование варианта Rust-`enum` никогда не ломает уже сохранённые записи в продакшене:

```rust
use relega_flow::FlowStep;

#[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CheckoutStep {
    #[step("ask_address")]
    Address,
    #[step("confirm")]
    Confirm,
}
```

Повторяющиеся, пустые или содержащие NUL-байт имена шагов отклоняются на этапе компиляции.

## Сборка и запуск флоу

Обработчики шагов объявляются через [`Flow::builder`](https://github.com/bondiano/relega/blob/main/crates/flow/src/engine.rs) (или `Flow::with_codec` для версионированных миграций схем через `SessionCodec`). Каждый шаг получает контекст и `FlowInstance<Data>` и возвращает `StepDecision`:

- `StepDecision::wait(inst, WaitKind)`: сохраняет шаг и паркует флоу до прихода подходящего ввода (`WaitKind::Text`, `Callback`, `Photo`, `Any` и т. д.) или срабатывания таймаута.
- `StepDecision::next(inst, next_step)`: сразу переходит на другой шаг.
- `StepDecision::complete(inst, output)`: удаляет активный экземпляр и запускает `on_complete`.
- `StepDecision::cancel(inst)`: прерывает флоу и запускает `on_cancel`.

Объявите эту функцию в том же модуле, что и `CheckoutStep`.

```rust
use relega_flow::{Flow, FlowBuildError, StepDecision, WaitInput, WaitKind};

fn checkout() -> Result<Flow<CheckoutStep, String, (), (), String>, FlowBuildError> {
    Flow::<CheckoutStep, String, (), (), String>::builder("checkout", CheckoutStep::Address)
        .ttl_ms(600_000)
        .step(CheckoutStep::Address, |_, mut inst| {
            Box::pin(async move {
                if let WaitInput::Text(address) = inst.input() {
                    inst.data = address.clone();
                    Ok(StepDecision::next(inst, CheckoutStep::Confirm))
                } else {
                    Ok(StepDecision::wait(inst, WaitKind::Text))
                }
            })
        })
        .step(CheckoutStep::Confirm, |_, inst| {
            Box::pin(async move {
                match inst.input() {
                    WaitInput::Text(reply) if reply == "yes" => {
                        let address = inst.data.clone();
                        Ok(StepDecision::complete(inst, address))
                    }
                    WaitInput::Text(_) => Ok(StepDecision::cancel(inst)),
                    _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                }
            })
        })
        .build()
}
```

## Версионированное хранение и двойные дедлайны

Каждый сохранённый [`FlowInstance`](https://github.com/bondiano/relega/blob/main/crates/flow/src/instance.rs) несёт две независимые версии схемы:

- `envelope_version`: формат служебной обёртки самого `relega-flow`.
- `data_version`: версия схемы вашей предметной структуры `Data`, управляемая через `relega_storage::SessionCodec`.

Неизвестные будущие версии завершаются ошибкой fail-closed без частичного чтения и без перезаписи сохранённых байтов.

**Двойные дедлайны** не дают заброшенным флоу накапливаться бесконечно и при этом сохраняют отзывчивость активных шагов:

- **Общий TTL флоу (`ttl_ms`):** проверяется строго как `now - created_at > ttl`; активность пользователя никогда не продлевает общий TTL.
- **Таймаут ожидания на шаге:** проверяется строго как `now > wait_timeout_at`.
- Записи остаются доступными для чтения после логического истечения срока, чтобы обработчик `on_timeout` мог корректно отработать после удаления, защищённого CAS.

## Реестр флоу, композиция, сабфлоу и fork/join

[`FlowRegistry`](https://github.com/bondiano/relega/blob/main/crates/flow/src/registry.rs) объединяет несколько флоу и живых диалогов внутри одного бота:

- **Детерминированное разрешение конфликтов:** если для одного пользователя сразу несколько флоу ждут один и тот же тип ввода, реестр возобновляет экземпляр с самым свежим временем обновления (при равенстве побеждает порядок по имени флоу).
- **Политики повторного входа:** явно задавайте, что происходит, когда пользователь запускает уже активный флоу (возобновление, перезапуск или отказ).
- **Композиция (`compose.rs`):** выстраивайте цепочки флоу, делайте условную маршрутизацию, подключайте глобальные и пошаговые хуки входа/выхода и middleware, запускайте устойчивые к перезапускам вложенные **сабфлоу** и выполняйте ветки **fork/join** в объявленном порядке.
- **Интеграция с Telegram:** монтируйте `FlowPlugin` или `FlowRegistryPlugin` в конвейер `Bot` после глобальных команд вроде `/cancel`, чтобы команды выхода всегда имели приоритет над припаркованным шагом.

## Подтверждение с защитой от крашей (`DurableFlowDriver`)

Когда пользователь нажимает **Подтвердить** в тот же момент, когда истекает таймаут флоу, или когда процесс падает между фиксацией брони в БД и удалением записи флоу, используйте `FlowEngine` в паре с [`DurableFlowDriver`](https://github.com/bondiano/relega/blob/main/crates/flow/src/durable.rs) поверх `SqliteDurableHost` / `PostgresDurableHost` и `OperationLedger`:

1. Выведите детерминированный идентификатор бизнес-операции внутри состояния флоу (например, `booking_confirm:<id>`).
2. Идемпотентно зафиксируйте доменную запись **до** возврата `StepDecision::complete`.
3. `DurableFlowDriver` атомарно сериализует гонки между подтверждением и таймаутом через durable-хост, исключая и повторные записи, и рассогласованные завершения.

Проверку на реальной матрице крашей через системный `abort()` смотрите в главе [Хранение состояния, сессии и расписание](/relega/ru/docs/storage/) и в [`examples/restaurant`](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md).

## Императивные надёжные воркфлоу (`durable_flow!` / `#[durable_dialog]`)

Когда сценарий удобнее читать как линейный код Rust (`let`, `if`/`else`, `match`, `loop`/`while`), а не как ручную таблицу шагов, используйте макросы `#[durable_dialog]` или `durable_flow!` (`relega_flow::durable_dialog`). На этапе компиляции макрос переводит функцию в версионированный сериализуемый автомат `DurableMachine` поверх `StepJournal` и `AwakeableRegistry` (`relega_storage::execution`), без сохранения замыканий и подвешенных `Future` в хранилище:

В этом примере `quote` и `charge` возвращают тестовые значения, списания денег нет. Используйте `relega-flow`, `relega-storage`, `serde` с фичей `derive` и `serde_json`.

```rust
use relega_flow::{DurableMachineError, durable_dialog};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct OrderReceipt {
    name: String,
    amount: u64,
    tx_id: String,
}

struct CheckoutDeps;

impl CheckoutDeps {
    async fn quote(&self, _name: &str) -> Result<u64, DurableMachineError> {
        Ok(500)
    }

    async fn charge(&self, _name: &str, _amount: u64) -> Result<String, DurableMachineError> {
        Ok("demo-transaction".to_owned())
    }
}

#[durable_dialog(name = "checkout", version = 1)]
async fn checkout_flow(
    ctx: &mut DurableMachineCtx<'_, CheckoutDeps>,
) -> Result<OrderReceipt, DurableMachineError> {
    let name: String = wait_text!("Введите ваше имя:");
    let choice: String = wait_action!("Подтвердить?", ["pay", "cancel"]);
    if choice != "pay" {
        return Err(DurableMachineError::Machine("cancelled".into()));
    }

    // Мемоизация между рестартами под детерминированным step_id:
    let amount: u64 = step!("quote", idempotent = true, {
        ctx.deps().quote(&name).await
    });
    // Неидемпотентный шаг пишет Pending до I/O и при падении переходит в Unknown:
    let tx_id: String = step!("charge", idempotent = false, {
        ctx.deps().charge(&name, amount).await
    });

    // Надёжное ожидание внешнего коллбека с атомарным таймаутом:
    let approved: bool = awakeable!("manager_approval", timeout_ms = 5_000);
    if !approved {
        return Err(DurableMachineError::Machine("rejected".into()));
    }

    sleep!(1_000);
    Ok(OrderReceipt { name, amount, tx_id })
}
```

- **Точки приостановки:** `wait_text!`, `wait_action!`, `awakeable!`, `try_awakeable!`, `step!` и `sleep!`.
- **Безопасное восстановление после сбоя:** шаг `step!(..., idempotent = false, ...)` фиксирует `StepStatus::Pending` до внешнего вызова; после аварийного падения выполнение останавливается в `StepStatus::Unknown` до сверки через `StepReconcileAction`.
- **Версионированные миграции:** параметры `version = N` и `migrate = ...` позволяют безопасно обновлять схему сохранённого `DurableExecutionEnvelope` между релизами. Примеры тестов смотрите в [`crates/flow/tests/durable_flow_macro.rs`](https://github.com/bondiano/relega/blob/main/crates/flow/tests/durable_flow_macro.rs).
