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

#[derive(Clone)]
struct AppDeps {
    api: Telegram,
    db: DbPool,
    i18n: Catalog,
}

impl Provides<Telegram> for AppDeps {
    fn provide(&self) -> &Telegram { &self.api }
}
impl Provides<DbPool> for AppDeps {
    fn provide(&self) -> &DbPool { &self.db }
}
impl Provides<Catalog> for AppDeps {
    fn provide(&self) -> &Catalog { &self.i18n }
}
```

Любой обработчик в роутере, сцене или подключённом плагине может извлечь ровно те сервисы, которые ему нужны, через `Res<T>` (а `Ctx` автоматически извлекает клиент из `Provides<Telegram>`):

```rust
async fn my_bookings(Res(db): Res<DbPool>, ctx: Ctx) -> BotResult {
    let Some(user_id) = ctx.sender_id() else {
        return Ok(Change::Pass);
    };
    let bookings = db.list_bookings(user_id).await?;
    ctx.answer(format_bookings(&bookings)).await?;
    Ok(Change::Handled)
}
```

- **Добавление нового сервиса не ломает остальные обработчики.** `Provides<NewService>` требуется только тем обработчикам, которые запрашивают `Res<NewService>`.
- **Боты с одним сервисом без лишнего кода:** `impl<T> Provides<T> for T` уже встроен, поэтому `Bot::new(api)` удовлетворяет `Provides<Telegram>` без обёрточной структуры.
- **Точная диагностика компилятора:** если подключить плагин с требованием `Res<DbPool>` к `Bot`, чей тип `Deps` не реализует `Provides<DbPool>`, компилятор выдаст конкретную ошибку с именем недостающего сервиса.

:::tip
Нужны два разных сервиса с одинаковым базовым типом (например, пул реплики только для чтения и основной пул для записи)? Оберните их в отдельные newtype-структуры (`struct ReadDb(Pool)` и `struct WriteDb(Pool)`) и реализуйте `Provides` для каждой.
:::

<a id="capability-proofs-with-grantt"></a>

## Доказательства прав через `Grant<T>`

Вместо того чтобы повторять проверки `if !is_admin(user)` в каждом обработчике и рисковать забыть их на новом маршруте, повесьте `.authorize(check, on_deny)` на роутер или сцену:

```rust
use relega::telegram::prelude::*;

struct MediaAdmin {
    collection_id: i64,
}

enum Denial {
    MissingRight,
    Expired,
}

async fn media_access(Res(perms): Res<Permissions>, ctx: Ctx) -> Result<Access<MediaAdmin, Denial>, BotError> {
    let Some(user_id) = ctx.sender_id() else {
        return Ok(Access::Deny(Denial::MissingRight));
    };
    match perms.collection_for(user_id).await? {
        Some(collection_id) => Ok(Access::Allow(MediaAdmin { collection_id })),
        None => Ok(Access::Deny(Denial::MissingRight)),
    }
}

async fn no_rights(reason: Denial, ctx: Ctx) -> BotResult {
    let msg = match reason {
        Denial::MissingRight => "No media permissions",
        Denial::Expired => "Confirmation expired",
    };
    ctx.answer_alert(msg).await?;
    Ok(Change::Handled)
}

async fn clear_collection(admin: Grant<MediaAdmin>, ctx: Ctx) -> BotResult {
    // Unreachable unless `media_access` returned `Access::Allow` on THIS turn.
    let collection_id = admin.collection_id;
    ctx.answer(format!("Cleared collection #{collection_id}")).await?;
    Ok(Change::Handled)
}

let admin_routes = Router::new()
    .on(command("clear"), clear_collection)
    .authorize(media_access, no_rights);
```

Инварианты, которые проверяет система типов:

1. **Обработчики, требующие `Grant<MediaAdmin>`, нельзя подключить вне `.authorize(...)`.** Попытка зарегистрировать `clear_collection` без подходящей проверки доступа не пройдёт компиляцию.
2. **Гранты не могут утечь между ходами.** `Grant<T>` имеет маркеры `!Sync` и `!Clone` и скрытое внутреннее поле, доступное через `Deref` или `.get()`, поэтому попытка сохранить `Grant<MediaAdmin>` внутри структуры `Session: Sync` не компилируется (это проверено в `tests/compile_fail`).
3. **Отказ окончателен.** Когда `media_access` возвращает `Access::Deny(reason)`, выполняется `on_deny` и диспетчеризация останавливается: управление никогда не проваливается в маршруты с более низким приоритетом.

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

Поскольку плагины опираются на трейты (`Execute<SendMessage>`, `Provides<DbPool>`), а не на конкретные сетевые клиенты, тесты собирают тот же самый `Router` или `Bot` с тестовыми сервисами и локальным записывающим клиентом. Подробнее смотрите в [руководстве по тестированию](/relega/ru/docs/testing/) и в [`examples/admin_feature/admin.rs`](https://github.com/bondiano/relega/blob/main/examples/admin_feature/admin.rs).
