---
title: "Короткие ожидания и сцены"
description: "Relega предлагает два лёгких способа вести многошаговое общение без подключения базы данных для флоу: короткие ожидания (WaitHandle) для быстрых уточняющих вопросов прямо…"
---

Relega предлагает два лёгких способа вести многошаговое общение без подключения базы данных для флоу: **короткие ожидания** (`WaitHandle`) для быстрых уточняющих вопросов прямо внутри обработчика и **сцены** (`scene!`, `#[derive(Scene)]`, `impl_scene!`) для явных конечных автоматов на `enum`.

:::tip
Нужно, чтобы многошаговые сценарии переживали перезапуск процесса или управляли интерактивным экраном в одном сообщении? Переходите к главам [Персистентные флоу](/relega/ru/docs/flows/) или [Живые диалоги](/relega/ru/docs/dialogs/).
:::

## Короткие ожидания (`WaitHandle`)

Короткое ожидание регистрирует продолжение для следующего подходящего обновления актора, **не блокируя цикл приёма актора и не удерживая приостановленную async-задачу в памяти**:

```rust
use std::time::Duration;
use relega::telegram::prelude::*;
use relega::wait::wait_text;

async fn ask_name(_: Command, wait: WaitHandle<String, Telegram>, ctx: Ctx) -> BotResult<String> {
    ctx.answer("What is your name?").await?;
    wait.arm::<BotError>(
        wait_text()
            .then(|name: String, next: Context<'_, String, Telegram>| {
                let reply = Ctx::<Telegram>::from_context(&next, next.update);
                async move {
                    reply.answer(format!("Hello, {name}!")).await?;
                    Ok(Change::Set(name))
                }
            })
            .timeout(Duration::from_secs(60)),
    );
    Ok(Change::Handled)
}
```

### Встроенные матчеры ожидания

Все экстракторы [`WaitSpec`](https://github.com/bondiano/relega/blob/main/crates/core/src/wait.rs) работают в режиме `#![no_std]` + `alloc`:

| Матчер ожидания | Что извлекает |
| --- | --- |
| `wait_any()` | Любое входящее `Update` |
| `wait_text()` | Обычный текст без команды (`String`) |
| `wait_hears(TextPattern)` | Текст, подходящий под `Exact`, `OneOf`, `Prefix`, `Suffix`, `Contains`, `Wildcard` или `Custom` |
| `wait_command(name)` / `wait_commands([...])` | Разобранная команда `Command` |
| `wait_message()` | Любое сообщение `Message` |
| `wait_callback()` / `wait_callback_matching(pattern)` | `CallbackQuery` |
| `wait_photo()` / `wait_audio()` / `wait_video()` / `wait_voice()` | Медиаобъект нужного типа |
| `wait_number::<T>(min, max)` | Проверенное числовое значение во включительных границах |
| `wait_email()` | Проверенная строка email (`is_valid_email`) |
| `wait_choice(ChoiceSpec)` | Типизированный выбор кнопкой или текстом (в паре с `ChoicePrompt`) |
| `wait_successful_payment()` | `SuccessfulPayment` |
| `wait_for(pred)` / `wait_for_map(f)` | Пользовательский предикат или экстрактор |

### Обход ожидания, промахи и таймауты

![Как WaitSlot перехватывает обновления до Router, пока telegram_wait_bypass пропускает команды и платёжные запросы](/relega/diagrams/d2/08-update-dispatch-router.svg)

- **Обход по умолчанию (`telegram_wait_bypass`):** если пользователь присылает новую слэш-команду (например, `/cancel`), `shipping_query` или `pre_checkout_query`, которых активное ожидание не запрашивало, обновление обходит ожидание и попадает в обычный `Router`, а само ожидание остаётся активным. Правило обхода настраивается через `.bypass_when(...)`.
- **Неожиданный ввод:** передайте `.on_miss(...)`, чтобы подсказать пользователю (например, «Введите корректный email») без сброса ожидания. Без `.on_miss` неподходящие обычные сообщения остаются необработанными и не проваливаются в нижестоящие маршруты.
- **Монотонные идентификаторы попыток (`WaitAttemptId`):** каждое установленное ожидание получает монотонный ID, поэтому устаревший таймаут, сработавший после замены ожидания, не сможет отменить более новое.
- **Граница персистентности:** активные продолжения `WaitHandle` хранятся только в оперативной памяти актора и сбрасываются при перезапуске процесса.

## Сцены с состоянием

Когда в диалоге несколько именованных состояний со своим набором данных для каждого, опишите его как Rust-`enum`, где недопустимые переходы невыразимы в типах.

### Чистые переходы (`scene!` и `impl_scene! ... on Event => Effect`)

Чистая сцена не выполняет **никакого I/O** и возвращает [`Transition<S, F>`](https://github.com/bondiano/relega/blob/main/crates/core/src/scene.rs) (`Pass`, `Stay(effect)` или `Go(next_state, effect)`). Один и тот же конечный автомат без изменений работает в Telegram, WebSockets, Discord и `#![no_std]`-прошивках ESP32:

```rust
use relega_core::scene;
use relega_core::scene::Transition::{Go, Stay};

scene! {
    #[derive(Debug, PartialEq)]
    enum Profile { Idle, AskName, Confirm { name: String }, Ready { name: String } }
    on &str => &'static str {
        Idle, "/name" => Go(Profile::AskName, "Enter your name:"),
        AskName, "" => Stay("Name cannot be empty."),
        AskName, input => Go(Profile::Confirm { name: input.into() }, "Save this name? (yes/no)"),
        Confirm { name }, "yes" => Go(Profile::Ready { name: name.clone() }, "Saved!"),
        Confirm { .. }, "no" => Go(Profile::AskName, "Try another name:"),
    }
}
```

Пример чистой сцены, используемой без изменений в пяти разных адаптерах, смотрите в [`examples/shared/profile.rs`](https://github.com/bondiano/relega/blob/main/examples/shared/profile.rs).

### Асинхронная маршрутизация по стадиям (`#[derive(Scene)]` + `impl_scene!`)

Для Telegram-сцен (и сцен с собственными типами событий), чьим обработчикам требуются асинхронный I/O, middleware и проверки прав, выведите `#[derive(Scene)]` и привяжите маршруты каждой стадии через `impl_scene!`:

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

- `#[derive(Scene)]` генерирует `enum` стадий `MediaStage` без полей: `session.stage()` выбирает активную стадию без клонирования полей вариантов.
- `impl_scene!` создаёт обычный `Plugin`, поэтому `.authorize(...)`, `.layer(...)`, `.run_if(...)` и `.mount(...)` комбинируются точно так же, как у `Router`.
- Чтобы сохранять состояние сцены между перезапусками, подключите к `Registry` хранилище [`VersionedSessionStore`](/relega/ru/docs/storage/#4-versioned-sessions-and-shared-stores).

Полный запускаемый пример сцены смотрите в [`examples/admin_feature/admin.rs`](https://github.com/bondiano/relega/blob/main/examples/admin_feature/admin.rs).
