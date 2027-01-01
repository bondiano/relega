---
title: "Внедрение зависимостей и права доступа"
description: "Relega разделяет сервисы приложения, состояние пользовательской сессии, данные одного хода и доказательства прав доступа на четыре отдельных статически проверяемых времени…"
---

Relega разделяет сервисы приложения, состояние пользовательской сессии, данные одного хода и доказательства прав доступа на четыре отдельных статически проверяемых времени жизни. Отсутствующая зависимость или забытая проверка прав ловится на этапе **`cargo build`**, а не паникой `TypeMap` в продакшене.

## Четыре явных времени жизни

![Четыре времени жизни в Relega и граница проверки Grant<T> на этапе компиляции](/relega/diagrams/d2/13-di-lifetimes-grants.svg)

Обратите внимание на пунктирное ребро на схеме: `Grant<T>` выдаётся на один ход методом `.authorize(...)` и попадает напрямую в сработавший обработчик через `Deref`, тогда как попытку сохранить его в `Sync`-состояние `State<S>` актора отклоняет компилятор.

| Время жизни | Механизм | Сохраняется на диск? | Правила |
| --- | --- | --- | --- |
| **Сервисы приложения** | `Provides<T>` + экстрактор `Res<T>` | Нет | Передаются один раз в `Bot::new(deps)`. Разделяются всеми акторами и никогда не сериализуются |
| **Состояние сессии актора** | Экстрактор `State<S>` | Опционально (через `VersionedSessionStore`) | Принадлежит одному актору на `SessionKey`; обновляется только при `Ok(Change::Set(next))` |
| **Факты одного хода** | [`TurnScope`](https://github.com/bondiano/relega/blob/main/crates/core/src/scope.rs) | Нет | Хранит метаданные текущего обновления (активную локаль, `RouteMatch`, `BotFullInfo`, флаг ответа на callback) и уничтожается по завершении хода |
| **Доказательство прав на один ход** | [`Grant<T>`](https://github.com/bondiano/relega/blob/main/crates/core/src/router.rs) | **Запрещено компилятором** | Выдаётся через `.authorize(check, on_deny)`. Имеет маркеры `!Sync` и `!Clone` с приватным внутренним значением, поэтому сохранение гранта внутри `Sync`-сессии не компилируется |

## Внедрение сервисов (`Provides<T>` и `Res<T>`)

Опишите структуру зависимостей с общими ресурсами бота (пул соединений к БД, клиент Telegram, каталог i18n, сборщик метрик) и реализуйте `Provides<T>` для каждого сервиса:

```rust
use relega::telegram::prelude::*;
use std::sync::Arc;
use std::collections::HashMap;

type Bookings = Arc<HashMap<i64, Vec<String>>>;

#[derive(Clone)]
struct AppDeps {
    api: Telegram,
    db: Bookings,
}

impl Provides<Telegram> for AppDeps {
    fn provide(&self) -> &Telegram { &self.api }
}
impl Provides<Bookings> for AppDeps {
    fn provide(&self) -> &Bookings { &self.db }
}
```

Любой обработчик в роутере, сцене или подключённом плагине может извлечь ровно те сервисы, которые ему нужны, через `Res<T>` (а `Ctx` автоматически извлекает клиент из `Provides<Telegram>`):

Поместите обработчик в тот же модуль, что и `AppDeps` и `Bookings`.

```rust
async fn my_bookings(_: Command, Res(db): Res<Bookings>, ctx: Ctx) -> BotResult {
    let Some(user_id) = ctx.sender_id() else {
        return Ok(Change::Pass);
    };
    let bookings = db.get(&user_id).map(Vec::as_slice).unwrap_or_default();
    ctx.answer(format!("Bookings: {}", bookings.len())).await?;
    Ok(Change::Handled)
}
```

- **Добавление нового сервиса не ломает остальные обработчики.** `Provides<NewService>` требуется только тем обработчикам, которые запрашивают `Res<NewService>`.
- **Боты с одним сервисом без лишнего кода:** `impl<T> Provides<T> for T` уже встроен, поэтому `Bot::new(api)` удовлетворяет `Provides<Telegram>` без обёрточной структуры.
- **Точная диагностика компилятора:** если подключить плагин с требованием `Res<Bookings>` к `Bot`, чей тип `Deps` не реализует `Provides<Bookings>`, компилятор выдаст конкретную ошибку с именем недостающего сервиса.

:::tip
Нужны два разных сервиса с одинаковым базовым типом (например, пул реплики только для чтения и основной пул для записи)? Оберните их в отдельные newtype-структуры (`struct ReadDb(Pool)` и `struct WriteDb(Pool)`) и реализуйте `Provides` для каждой.
:::

<a id="capability-proofs-with-grantt"></a>

## Доказательства прав через `Grant<T>`

Вместо того чтобы повторять проверки `if !is_admin(user)` в каждом обработчике и рисковать забыть их на новом маршруте, повесьте `.authorize(check, on_deny)` на роутер или сцену:

```rust
use relega::telegram::prelude::*;
use std::collections::BTreeMap;
use std::sync::Arc;

type Permissions = Arc<BTreeMap<i64, i64>>;

struct MediaAdmin {
    collection_id: i64,
}

async fn media_access(
    (Res(perms), ctx): (Res<Permissions>, Ctx),
) -> Result<Access<MediaAdmin, ()>, BotError> {
    let collection = ctx.sender_id().and_then(|id| perms.get(&id));
    Ok(match collection {
        Some(&collection_id) => Access::Allow(MediaAdmin { collection_id }),
        None => Access::Deny(()),
    })
}

async fn no_rights(_: (), ctx: Ctx) -> BotResult {
    ctx.answer("No media permissions").await?;
    Ok(Change::Handled)
}

async fn show_collection(_: Command, admin: Grant<MediaAdmin>, ctx: Ctx) -> BotResult {
    let collection_id = admin.collection_id;
    ctx.answer(format!("Collection #{collection_id}")).await?;
    Ok(Change::Handled)
}

fn admin_routes<D>() -> impl Plugin<(), BotError, D>
where
    D: Provides<Telegram> + Provides<Permissions> + Sync,
{
    Router::new()
        .on(command("collection"), show_collection)
        .authorize(media_access, no_rights)
}
```

Инварианты, которые проверяет система типов:

1. **Обработчики, требующие `Grant<MediaAdmin>`, нельзя подключить вне `.authorize(...)`.** Попытка зарегистрировать `show_collection` без подходящей проверки доступа не пройдёт компиляцию.
2. **Гранты не могут утечь между ходами.** `Grant<T>` имеет маркеры `!Sync` и `!Clone` и скрытое внутреннее поле, доступное через `Deref` или `.get()`, поэтому попытка сохранить `Grant<MediaAdmin>` внутри структуры `Session: Sync` не компилируется (это проверено в [`router.rs`](https://github.com/bondiano/relega/blob/main/crates/core/src/router.rs)).
3. **Отказ завершает выбор маршрута.** При `Access::Deny(())` срабатывает `no_rights`. Защищённый обработчик не запускается. В этом примере `Change::Handled` также останавливает цепочку плагинов.

## Пользовательские экстракторы хода (`FromContext`)

Реализуйте `FromContext<S, D, M>`, чтобы создать предметные экстракторы, читающие входящее обновление, заимствованную сессию, зависимости или `TurnScope` без клонирования состояния:

```rust
use relega::bot::Context;
use relega::telegram::model::Update;
use relega::router::FromContext;

struct UpdateId(i64);

impl<S, D: Sync> FromContext<S, D, Update> for UpdateId {
    fn from_context(ctx: &Context<'_, S, D, Update>, _update: &Update) -> Self {
        Self(ctx.update.update_id)
    }
}
```

## Тестирование с подменёнными зависимостями

Поскольку плагины опираются на трейты (`Execute<SendMessage>`, `Provides<Bookings>`), а не на конкретные сетевые клиенты, тесты собирают тот же самый `Router` или `Bot` с тестовыми сервисами и локальным записывающим клиентом. Подробнее смотрите в [руководстве по тестированию](/relega/ru/docs/testing/) и в [`examples/admin_feature/admin.rs`](https://github.com/bondiano/relega/blob/main/examples/admin_feature/admin.rs).
