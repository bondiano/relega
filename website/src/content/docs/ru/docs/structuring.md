---
title: "Масштабирование I: большая кодовая база"
description: "Разбиение крупного бота на Relega на фича-модули и крейты workspace с помощью вложенных роутеров, зависимостей Provides<T> и изолированных DSL."
sidebar:
  label: "Масштабирование I: кодовая база"
---

Когда бот вырастает из одного `main.rs`, хранить все команды, callback-кнопки, запросы к базе и сценарии в одном файле становится неудобно: любая правка порождает конфликты слияния. Статическая композиция Relega позволяет разбить проект на независимые фича-модули или отдельные крейты workspace, сохраняя проверку зависимостей, прав доступа, `allowed_updates` и меню команд на этапе компиляции.

## Рекомендуемая структура модулей

Группируйте код по **продуктовым фичам**, а не по техническим слоям (`handlers/`, `keyboards/`, `filters/`). Каждая фича владеет своими командами, callback-типами, подроутером и тестами:

```text
src/
├── main.rs            # Сборка транспорта, хранилища, AppDeps, корневого Router и запуска
├── deps.rs            # Структура AppDeps и реализации Provides<T>
├── session.rs         # Сессия и VersionedSessionCodec
├── auth.rs            # Проверки прав Grant<T> для админов и сотрудников
└── features/
    ├── mod.rs         # Подключение всех фича-роутеров в порядке приоритета
    ├── onboarding.rs  # /start, deep links, стартовая сцена или флоу
    ├── catalog.rs     # Inline-каталог, живой dialog!, CallbackData
    ├── billing.rs     # Оплата в Telegram Stars / фиате и pre-checkout
    └── admin.rs       # Служебные команды под защитой .authorize(...)
```

В больших командах выносите `features/*` в отдельные крейты workspace (`bot-billing`, `bot-catalog`, `bot-admin`), которые зависят только от `relega` (или `relega-core` + `relega-telegram-client`) и доменных трейтов, без обратных ссылок на бинарный крейт.

## Развязывание фич через `Provides<T>`

Не передавайте монолитную структуру `AppDeps` во все модули. Ограничивайте фича-роутер только нужными трейтами (`D: Provides<Telegram> + Provides<Arc<BillingRepo>> + Sync`):

```rust
use std::sync::Arc;
use relega::telegram::prelude::*;

pub struct BillingRepo {
    pub help: String,
}

pub struct AppDeps {
    pub api: Telegram,
    pub billing: Arc<BillingRepo>,
}

impl Provides<Telegram> for AppDeps {
    fn provide(&self) -> &Telegram { &self.api }
}

impl Provides<Arc<BillingRepo>> for AppDeps {
    fn provide(&self) -> &Arc<BillingRepo> { &self.billing }
}
```

Добавьте этот модуль рядом с `AppDeps`. Обработчик биллинга зависит только от предоставленных сервисов.

```rust
mod billing {
    use super::BillingRepo;
    use std::sync::Arc;
    use relega::telegram::prelude::*;

    async fn help(_: Command, Res(repo): Res<Arc<BillingRepo>>, ctx: Ctx) -> BotResult {
        ctx.answer(repo.help.clone()).await?;
        Ok(Change::Handled)
    }

    pub fn register<D>(router: Router<(), BotError, D>)
        -> Router<(), BotError, D, (), impl relega::router::plan::Select<(), BotError, D, ()>>
    where
        D: Provides<Telegram> + Provides<Arc<BillingRepo>> + Sync,
    {
        router.on(command("billing"), help).run_if(private)
    }
}
```

Если позже добавить в `billing.rs` новый экстрактор `Res<Metrics>` и забыть `Provides<Metrics>` у `AppDeps`, сборка `cargo build` остановится с ошибкой компиляции. Подробнее см. в главе [Внедрение зависимостей и права доступа](/relega/ru/docs/dependency-injection/).

## Композиция подроутеров через `.scope()` и `.mount()`

Собирайте фичи в `features/mod.rs` методами `.scope("name", build_child)` или `.mount(child)`. Relega проверяет маршруты **строго в порядке объявления**:

```rust
fn root_router() -> impl Plugin<(), BotError, AppDeps> {
    Router::new()
        .scope("billing", billing::register)
        .on(text, |_: Text| async { Ok(Change::Pass) })
        .layer(default_command_usage_layer())
        .layer(auto_callback_answer())
}
```

Преимущества `.scope("billing", ...)` в крупной кодовой базе:

- **Структурированная диагностика:** каждый сработавший ход записывает `RouteMatch` (`group_path: ["billing"]`, `leaf`, `handler`) в `TurnScope`, спаны `tracing` и `Registry::route_heatmap(true)`.
- **Локальные ограничения и middleware:** `.run_if(private)`, `.authorize(check_admin, on_denied)` и `.layer(audit_layer)` действуют только внутри подключённого подроутера.
- **Сборка метаданных на этапе компиляции:** `Program::metadata()` объединяет виды апдейтов и описания `BotCommands` со всех вложенных роутеров, автоматически поддерживая точность `allowed_updates` и `setMyCommands`.

## Разделение команд, callback-кнопок, флоу и диалогов

### Раздельные префиксы `CallbackData`

Выделяйте каждой фиче собственный enum с `#[derive(CallbackData)]` и коротким уникальным префиксом:

```rust
use relega::telegram::CallbackData;

#[derive(CallbackData, Debug, Clone)]
#[callback(prefix = "cat")]
pub enum CatalogCb {
    Page(u32),
    Open(u64),
}

#[derive(CallbackData, Debug, Clone)]
#[callback(prefix = "bill")]
pub enum BillingCb {
    Confirm(u64),
    Cancel(u64),
}
```

Макрос проверяет формат префикса и разделителя при компиляции. При упаковке `pack()` проверяются коллизии полей с разделителем и лимит 64 байт UTF-8. Матчер `callback_data::<CatalogCb>()` пропускает чужой префикс `"bill:"`.

### Быстрая диспетчеризация больших наборов команд и префиксов

Когда в одном роутере десятки однотипных команд или префиксов callback-данных, используйте `Router::on_commands`, `Router::on_callback_prefixes`, `Router::on_keyed` или `Router::on_prefixes` вместо длинной линейной цепочки `.on(...)`.

### Организация многошаговых сценариев

- **Короткие запросы на 1-2 шага:** держите `WaitHandle` внутри самой фичи (см. [Короткие ожидания и сцены](/relega/ru/docs/scenes/)).
- **Долгие процессы с персистентностью:** регистрируйте `Flow` каждой фичи в общем `FlowRegistry` и подключайте `FlowRegistryPlugin` после явных команд (см. [Персистентные флоу](/relega/ru/docs/flows/)).
- **Односообщенческие интерфейсы:** описывайте каждый экран через `dialog!` / `DialogSpec` и переходите между фичами через вложенные субдиалоги (см. [Живые диалоги](/relega/ru/docs/dialogs/)).

## Изолированное тестирование фича-модулей

В примере обработчик принимает `Ctx` с клиентом `Telegram`. Для офлайн-теста через `relega_testing::conversation()` используйте `Ctx<MockClient>`, замените ограничение на `Provides<MockClient>` и передайте тестовые зависимости с клиентом и `Arc<BillingRepo>`. См. [Тестирование](/relega/ru/docs/testing/).
