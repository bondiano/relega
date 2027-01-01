---
title: "DSL на этапе компиляции в Relega"
description: "Relega поставляет единый набор процедурных и декларативных макросов без внешних зависимостей (relega-macros и relega-core), которые переводят структурные ошибки бота в ошибки…"
sidebar:
  label: "DSL на этапе компиляции"
---

Relega поставляет единый набор процедурных и декларативных макросов без внешних зависимостей (`relega-macros` и `relega-core`), которые переводят структурные ошибки бота в ошибки компиляции. Ни один из этих макросов не тянет `syn` или `quote` в дерево зависимостей, а любая сгенерированная конструкция разворачивается в обычный статически типизированный Rust.

## Зачем нужны compile-time DSL?

В stateful-ботах и многошаговых интерфейсах большинство продакшен-регрессий случается из-за строковой склейки, а не из-за бизнес-логики:

- Полезная нагрузка callback-кнопки незаметно превышает лимит Telegram в 64 байта UTF-8 в рантайме.
- Кнопка ведёт на экран с опечаткой в имени или вызывает действие, на которое не назначен ни один обработчик.
- Обработчик подтверждения делает `unwrap` на полях `Option<String>`, которые мастер забыл заполнить.
- Переименование варианта Rust-перечисления конечного автомата (FSM) тихо ломает сохранённые в базе сессии.
- Обращение к i18n ссылается на несуществующий ключ или пропускает `{placeholder}` в одной из локалей.

Макросы проверяют структуру при сборке. Значения полей callback проверяются при упаковке, а полноту перевода каждой локали нужно проверять отдельно.

## Обзор

| DSL / Макрос | Крейт / Фича | Что определяет | Что проверяется на этапе компиляции |
| --- | --- | --- | --- |
| `#[derive(BotCommands)]` | `relega` / `relega-core` | Enum слэш-команд + типизированные аргументы `FromStr` + меню `setMyCommands` | Валидный синтаксис команд Telegram (`1..=32` символа), уникальные имена и алиасы, описания до 256 символов, порядок обязательных аргументов перед `Option` |
| `#[derive(CallbackData)]` | `relega` / `relega-core` | Типизированные структуры и enum для callback-кнопок inline-клавиатуры | Валидный префикс и разделитель, конкретное кодирование без дженериков (плюс рантайм-проверки лимита 64 байт UTF-8 и коллизий разделителя) |
| `scene!` / `#[derive(Scene)]` + `impl_scene!` | `relega` / `relega-core` | Чистые конечные автоматы без I/O или асинхронные `Plugin` с маршрутизацией по стадиям | Валидные варианты/стадии enum, исчерпывающая диспетчеризация стадий, совместимость с `Router`, `Grant<T>` и middleware |
| `#[derive(FlowStep)]` | `relega-flow` | Enum шагов персистентного флоу | Обязательный уникальный непустой `#[step("wire_name")]` на каждом варианте, чтобы переименования в Rust не ломали сохранённые флоу |
| `#[derive(DialogForm)]` | `relega-flow` (`dialog`) | Линейная многошаговая форма в одном живом сообщении | Бюджет 64 байт на callback (с запасом под ревизию `@zzz`), ссылки `args(...)` только на предыдущие поля, typestate `.summary().on_confirm()`, итоговая структура без `Option`, безотказный `.finish()` |
| `#[derive(RadioChoice)]` | `relega-flow` (`dialog`) | Типизированные варианты для диалоговых виджетов `radio` | Уникальные непустые сетевые ID без `:`, `@` и NUL |
| `dialog!` | `relega-flow` (`dialog`) | Интерактивный граф многоэкранного UI в одном живом сообщении с виджетами и субдиалогами | Ограниченная навигация `Nav<Step, Sub>`, пооконные enum `<Win>Act` (`dead_code` на неотрисованных действиях), исчерпывающие шаги, `const`-проверка 64-байтного лимита callback и запаса под вложенные субдиалоги (`assert_sub_fits`), типизированная привязка `bind = state.<field>` |
| `text![]` | `relega` / `relega-core` | Вложенная композиция форматированного текста `StyledText` | Типобезопасная вложенность с рендером UTF-16 entity, экранированием HTML/MarkdownV2 и разбиением без потерь по лимиту 4096 кодовых единиц |
| `t!` / `t_plural!` | `relega` / `relega-i18n` | Поиск локализованных строк (TOML, JSON, Fluent `.ftl`) | Существование ключа в файлах локалей, точное совпадение аргументов плейсхолдеров, хуки пересборки `include_bytes!` |
| `conversation()` | `relega-testing` | Оффлайн-сценарии тестирования `send -> click -> expect -> run` | Проверка типов `Program`, предикаты состояния сессии и проверки исходящих запросов `expect_call::<R>()` |

---

## 1. Команды и callback-данные (`#[derive(BotCommands)]`, `#[derive(CallbackData)]`)

### `#[derive(BotCommands)]`

Объединяет сопоставление слэш-команд, типизированный разбор аргументов, подсказки при неверных аргументах и каталог `setMyCommands` для Telegram в одном перечислении:

```rust
use relega::telegram::prelude::*;

#[derive(BotCommands, Debug, PartialEq, Eq)]
enum Cmd {
    /// Открыть главное меню
    #[command(alias = "h")]
    Start,
    /// Переключить язык интерфейса
    Lang(Option<String>),
    /// Отправить объявление (забирает остаток строки)
    #[command(rest)]
    Say(String),
    /// Скрытая внутренняя команда (не попадает в setMyCommands)
    #[command(hide)]
    DebugDump,
}
```

- Док-комментарии заполняют `Cmd::DESCRIPTIONS` для `PollingApp::sync_commands()` (лимит Telegram в 256 символов на описание проверяется на этапе компиляции).
- Маршрутизируйте команды через `.on(bot_commands::<Cmd>(), handler)` и `.layer(default_command_usage_layer())` либо через `.on_result(bot_commands::<Cmd>(), ok_handler, err_handler)` для собственных ответов об ошибках.
- `Polling` и `WebhookHandle` автоматически передают `BotFullInfo` в `TurnScope`, поэтому `/start@other_bot` в группах игнорируется без хардкода имени бота.

### `#[derive(CallbackData)]`

Заменяет ручное разбиение строк вроде `"ord:cancel:42"` на типизированную структуру или enum:

Поместите этот пример в функцию, которая возвращает `Result<(), Box<dyn std::error::Error>>`, и завершите её выражением `Ok(())`.

```rust
use relega::telegram::prelude::*;

#[derive(CallbackData, Debug, Clone, PartialEq, Eq)]
#[callback(prefix = "counter")]
enum CounterAction {
    Inc,
    Add(u32),
    Reset,
}

let kb = InlineKeyboard::builder()
    .callback_data("+1", &CounterAction::Inc)
    .callback_data("+5", &CounterAction::Add(5))
    .callback_data("Reset", &CounterAction::Reset)
    .adjust([2, 1])
    .build()?;

async fn on_action(cb: Callback<CounterAction>, ctx: Ctx) -> BotResult {
    ctx.answer_toast(format!("{:?}", cb.data)).await?;
    Ok(Change::Handled)
}

let router = Router::<(), BotError, Telegram>::new()
    .on(callback_data::<CounterAction>(), on_action)
    .layer(auto_callback_answer());
```

`CallbackData` соблюдает ограничение Telegram в 64 байта UTF-8 на полезную нагрузку и отклоняет поля, содержащие заданный разделитель (по умолчанию `:`).

---

## 2. Сцены с состоянием (`scene!`, `#[derive(Scene)]`, `impl_scene!`)

Сцены моделируют конечные автоматы, в которых активный шаг представлен вариантом Rust-enum и хранит ровно те данные, которые имеют смысл на этом шаге.

### Чистые переходы (`scene!` и `impl_scene! ... on Event => Effect`)

Используйте `scene!` (или `impl_scene! { Form on &str => Effect { ... } }` для существующего enum), когда нужен автомат без I/O, пригодный для повторного использования в Telegram, WebSockets, Discord и `#![no_std]`-прошивках для ESP32:

```rust
use relega_core::scene;
use relega_core::scene::Transition::{Go, Stay};

scene! {
    #[derive(Debug, PartialEq)]
    enum Name { Idle, Waiting, Known { name: String } }
    on &str => &'static str {
        Idle, "/name" => Go(Name::Waiting, "Your name?"),
        Waiting, "" => Stay("Please enter a name"),
        Waiting, text => Go(Name::Known { name: text.into() }, "Saved"),
        Known { name }, value if value == name => Stay("Already saved"),
    }
}
```

Готовый пример чистой сцены, без изменений работающей в пяти разных каналах, лежит в [`examples/shared/profile.rs`](https://github.com/bondiano/relega/blob/main/examples/shared/profile.rs).

### Асинхронная маршрутизация по стадиям (`#[derive(Scene)]` + `impl_scene!`)

Когда каждой стадии нужны асинхронные обработчики, экстракторы, middleware или доказательства авторизации, выведите `Scene` и привяжите маршруты по стадиям с помощью `impl_scene!`:

```rust
use relega::telegram::prelude::*;

#[derive(Scene, Default, Clone)]
#[scene(name = "admin_media")]
enum Media {
    #[default]
    Idle,
    Upload,
}

async fn start_upload(_: Command, ctx: Ctx) -> BotResult<Media> {
    ctx.answer("Send a photo").await?;
    Ok(Change::Set(Media::Upload))
}

async fn received(_: Photo, ctx: Ctx) -> BotResult<Media> {
    ctx.answer("Photo received").await?;
    Ok(Change::Set(Media::Idle))
}

fn media_routes() -> impl Plugin<Media, BotError, Telegram> {
    impl_scene! {
        Media {
            Idle => { command("media") => start_upload, },
            Upload => { photo => received, },
        }
    }
}
```

- `#[derive(Scene)]` генерирует enum `MediaStage` без полей и читает `session.stage()` без клонирования данных варианта.
- `impl_scene!` возвращает обычный `Plugin`, совместимый с `Router`, поэтому `.authorize(...)` (`Grant<T>`), `.layer(...)`, `.run_if(...)` и `.mount(...)` комбинируются статически.
- Для событий не из Telegram добавьте `on MyEvent` (`impl_scene! { Form on Input { ... } }`).

Полный запускаемый пример находится в [`examples/admin_feature/admin.rs`](https://github.com/bondiano/relega/blob/main/examples/admin_feature/admin.rs).

---

## 3. Линейные формы (`#[derive(DialogForm)]`)

Когда бот собирает фиксированную последовательность валидируемых полей с кнопкой «Назад» и опциональным экраном подтверждения, объявите целевую структуру напрямую через `#[derive(DialogForm)]` (нужна фича `dialog` у крейта `relega` или `relega-flow`):

Для обоих примеров добавьте `relega` со стандартными фичами, `relega-flow` с фичей `dialog` и `serde` с фичей `derive`. Разместите каждый пример в отдельном модуле. В рабочем приложении `on_confirm` должен сохранить результат до завершения формы.

```rust
use relega::telegram::Telegram;
use relega_flow::{DialogForm, dialog::{EmailInput, FormDialogOf, NonEmptyText, PhoneInput}};
use serde::{Deserialize, Serialize};

#[derive(DialogForm, Clone, Debug, Serialize, Deserialize)]
#[form(id = "register", confirm(step = "confirm", btn = "Confirm"))]
struct Registration {
    #[step("name", ask = "Name?", err = "Enter your name")]
    name: NonEmptyText,
    #[step("phone", ask = "Phone?", err = "Invalid phone")]
    phone: PhoneInput,
    #[step("email", ask = "Email?", err = "Invalid email")]
    email: EmailInput,
}

fn registration() -> FormDialogOf<Registration, Telegram, (), String> {
    Registration::dialog()
        .summary(|r, _| format!("{} | {} | {}", r.name, r.phone, r.email))
        .on_confirm(|_, _| async { Ok(()) })
        .finish()
}
```

Что генерирует и проверяет макрос:

- Создаёт `<Name>Step` (реализует `FlowStep`), `<Name>Draft` (сохраняемый черновик с полями `Option`) и typestate-билдер `<Name>DialogBuilder`.
- Если указан `confirm(...)`, typestate-билдер **требует** вызвать `.summary(...)` и `.on_confirm(...)`, прежде чем `.finish()` станет доступен.
- `summary`, `on_confirm`, `on_done` и родительский `on_sub_result` получают **готовую структуру `Registration` без `Option`**, избавляя от `.unwrap()` на полях формы.
- `args(earlier_field)` подставляет ранее собранные поля в ключи последующих подсказок и на этапе компиляции отклоняет ссылки на ещё не заполненные поля.
- Проверяет сетевые ID и 64-байтный бюджет `callback_data` Telegram (включая запас под ревизию `@zzz`) в `const`-утверждениях, поэтому вызов `.finish()` не может вернуть ошибку.

---

## 4. Интерактивные UI в живом сообщении (`dialog!` и `#[derive(RadioChoice)]`)

Для экранных интерфейсов в Telegram (панелей настроек, мастеров бронирования, каталогов с пагинацией, меню со сменой медиа и переиспользуемых субдиалогов) макрос `dialog!` компилирует декларативный граф экранов в персистентный односообщенческий [`Dialog`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md).

```text
┌────────────────────────────────────┐
│ Choose preferences                 │   Одно живое сообщение Telegram,
│                                    │   обновляемое на месте при каждом
├────────────────────────────────────┤   клике или текстовом вводе. Каждая
│ [ ● Terrace ] [ ○ Main Hall ]      │   кнопка несёт токен @<rev> в base36,
│ [ ✓ Birthday cake ] [   Flowers ]  │   защищая от устаревших нажатий.
│ [ Continue ] [ Back ]              │
└────────────────────────────────────┘
```

### `#[derive(RadioChoice)]`

Определяет независимые от локали доменные варианты выбора для виджетов `radio`:

```rust
use relega_flow::RadioChoice;
use serde::{Deserialize, Serialize};

#[derive(RadioChoice, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Zone {
    #[default]
    #[choice("terrace", label = "zone.terrace")]
    Terrace,
    #[choice("main_hall", label = "zone.main_hall")]
    MainHall,
}
```

### `dialog!`

```rust
use relega::telegram::Telegram;
use relega_flow::{dialog, dialog::types::ShowMode};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct BookingState {
    guests: i64,
}

dialog! {
    fn booking_dialog(api: Telegram, err: String) -> BookingState (
        id = "booking",
        spec = Booking,
        step = enum BookStep,
        initial = Guests,
        init = |_| BookingState { guests: 2 },
        ttl = 600s,
        show_mode = ShowMode::EditLive,
    ) {
        window Guests("guests") {
            text: "How many guests?";
            buttons: [goto("Continue" as "next" => Summary)];
            widget counter("n", 1..=12, step = 1, bind = state.guests);
        }

        window Summary("summary") {
            text_fn: |state, _| format!("Guests: {}", state.guests);
            back;
        }
    }
}
```

Что `dialog!` проверяет на этапе компиляции:

1. **Ограниченная навигация (`Nav<Step, Sub>`):** обработчики могут переходить только к шагам, объявленным в этом диалоге (`Nav::goto(BookStep::Summary)`), или запускать субдиалоги из блока `subs = { ... }`. Переход на чужой шаг или неподключённый субдиалог не скомпилируется.
2. **Типизированные действия для каждого окна:** каждое `on <action>` порождает вариант enum `<Win>Act` (с типизированным декодированием `ActionArg` для параметров вроде `on sync cat(id: CategoryId)`). Если объявить обработчик `on`, кнопка которого нигде не рендерится, сработает стандартное предупреждение Rust `dead_code`.
3. **Исчерпывающее покрытие шагов:** макрос либо генерирует `step = enum BookStep` прямо на месте, либо создаёт исчерпывающий `match` с `#[deny(unreachable_patterns)]` по существующему enum с `#[derive(FlowStep)]`.
4. **Const-проверка лимита 64 байт для callback и запаса субдиалогов:** на этапе компиляции валидируются каждый ID диалога, сетевое имя шага, ID виджета, ID действия и префикс вложенного субдиалога (`assert_sub_fits::<Sub>(ID)`), чтобы callback-данные никогда не превысили лимит Telegram в 64 байта в рантайме.
5. **Декларативная привязка состояния (`bind = state.<field>`):** напрямую связывает `prompt`, `counter`, `radio`, `multiselect`, `paged_select` и `select` с типизированными полями структуры состояния.
6. **Чёткое разделение загрузки и рендера:** `load:` загружает внешние данные асинхронно, а `view:` и `text_fn:` строго чисты. Благодаря этому каждый экран напрямую тестируется снэпшотами через `insta` и экспортируется методами `to_dot()` и `to_mermaid()`.

Четыре рабочих диалога (`Registration`, `menu_dialog`, `Address`, `booking_dialog`) со снэпшотами и тестами восстановления после аварийного завершения процесса на SQLite смотрите в [`examples/restaurant/src/dialogs.rs`](https://github.com/bondiano/relega/blob/main/examples/restaurant/src/dialogs.rs).

---

## 5. Шаги персистентного флоу (`#[derive(FlowStep)]`)

Если вы строите собственный персистентный конечный автомат напрямую поверх [`Flow::builder`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md) без `dialog!`, выведите `FlowStep` с обязательными явными сетевыми именами:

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

Переименование `CheckoutStep::Address` в `CheckoutStep::ShippingAddress` в Rust-коде оставляет строку `"ask_address"` на диске нетронутой, поэтому активные флоу в SQLite, PostgreSQL или Redis продолжают работу без сбоев. Повторяющиеся или пустые сетевые имена вызывают ошибку компиляции.

---

## 6. Форматирование и локализация (`text![]`, `t!`, `t_plural!`)

### `text![]`

Собирает вложенные фрагменты [`StyledText`](https://github.com/bondiano/relega/blob/main/crates/core/src/format.rs), которые безопасно рендерятся в Telegram HTML, `MarkdownV2` или массивы UTF-16 `MessageEntity` (включая `bold`, `italic`, `underline`, `strikethrough`, `spoiler`, `code`, `pre`, `link`, `blockquote`, `expandable_blockquote`, `date_time` и `mention_user`):

```rust
use relega::telegram::prelude::*;

async fn greeting(_: Command, ctx: Ctx) -> BotResult {
    let msg = text![
        "Hello, ",
        bold(text!["Anya ", italic("(VIP)")]),
        " — code: ",
        code("42"),
    ];
    ctx.answer(msg).await?;
    Ok(Change::Handled)
}
```

### `t!` и `t_plural!`

Проверяют ключи переводов и аргументы `{placeholder}` / `{$var}` по файлам `.toml`, `.json` или Fluent `.ftl` на этапе компиляции, а также регистрируют зависимости через `include_bytes!`, чтобы Cargo пересобирал проект при изменении файлов локалей:

Включите фичу `i18n` у `relega`. Скопируйте [en.toml](https://github.com/bondiano/relega/blob/main/crates/i18n/tests/fixtures/toml/en.toml) и [ru.toml](https://github.com/bondiano/relega/blob/main/crates/i18n/tests/fixtures/toml/ru.toml) в каталог `locales/` рядом с `Cargo.toml`. Параметр `crate = relega` позволяет обойтись без прямой зависимости от `relega-core`.

```rust
use relega::{i18n::Catalog, t, t_plural};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut catalog = Catalog::new("en");
    catalog.load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/locales"))?;

    let greeting = t!(crate = relega, (&catalog, "en"), "greeting.welcome", name = "Ada");
    let summary = t_plural!(crate = relega, (&catalog, "ru"), "items", 3, owner = "Ада");

    assert_eq!(greeting, "Hello, Ada!");
    assert_eq!(summary, "3 товара для Ада");
    Ok(())
}
```

Загрузчики каталогов, цепочки фолбэков BCP-47, `UserLocales` и правила плюрализации Fluent CLDR описаны в [`crates/i18n/README.md`](https://github.com/bondiano/relega/blob/main/crates/i18n/README.md).

---

## 7. Оффлайн-DSL для диалоговых тестов (`conversation()`)

[`relega-testing`](https://github.com/bondiano/relega/blob/main/crates/testing/README.md) предлагает декларативный DSL `send -> click -> expect -> run`, который прогоняет реальную программу `Bot`/`Router`/`Scene` и функцию `session_key` без HTTP и Tokio:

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

В середине теста можно переключать отправителя через `.as_user(2)`, нажимать inline-кнопки по видимому тексту через `.click("Yes")`, сохранять и повторно отправлять устаревшие кнопки через `.capture_button(...)`, проверять типизированные исходящие запросы через `.expect_call::<SendMessage>(|req| ...)` и тестировать живые диалоги через `DialogDriver`. Подробности в главе [Тестирование](/relega/ru/docs/testing/).
