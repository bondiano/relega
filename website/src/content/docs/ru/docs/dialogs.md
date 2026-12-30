---
title: "Живые диалоги"
description: "Диалоги в Relega задают декларативные односообщенческие интерфейсы для Telegram и компилируются напрямую поверх relega-flow (включите фичу dialog у relega или у relega-flow)…"
---

Диалоги в Relega задают декларативные односообщенческие интерфейсы для Telegram и компилируются напрямую поверх [`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md) (включите фичу `dialog` у `relega` или у `relega-flow`). Диалог держит **одно живое сообщение Telegram** и редактирует его на месте при переходе между экранами, генерирует и проверяет через `const` 64-байтовый лимит `callback_data` каждой кнопки, отсекает устаревшие клики токенами `@<rev>` в системе счисления base36, управляет 9 переиспользуемыми клавиатурными виджетами и сохраняет состояние вместе с историей навигации между перезапусками.

![Цикл отрисовки живого диалога, защита callback через @rev и чистый конвейер отображения](/relega/diagrams/d2/11-multistep-dialogs.svg)

Путь одного нажатия кнопки по графу выглядит так: `FlowRegistryPlugin` загружает сохранённое состояние и `@rev`, `DialogEngine` отклоняет устаревший клик всплывающим уведомлением до каких-либо мутаций, запускает типизированное действие или привязку виджета для получения `Nav<Step, Sub>`, при необходимости выполняет асинхронный загрузчик `load:`, строит чистое представление `RenderedWindow` (`view:`), редактирует или пересоздаёт живое сообщение согласно `ShowMode` и сохраняет `@rev + 1`.

```text
┌────────────────────────────────────┐
│ Бронь столика: пожелания           │   Одно сообщение Telegram,
│                                    │   обновляемое на месте при клике
├────────────────────────────────────┤   или вводе текста. Устаревшие
│ [ ● Терраса ] [ ○ Основной зал ]   │   кнопки со старым @<rev>
│ [ ✓ Торт ]    [   Цветы ]          │   отсекаются автоматически.
│ [ Далее ]     [ Назад ]            │
└────────────────────────────────────┘
```

## Два декларативных способа собрать диалог

1. **`#[derive(DialogForm)]`**: линейные пошаговые формы ввода (имя, телефон, email, подтверждение), которые на выходе собирают готовую Rust-структуру без `Option`-полей.
2. **`dialog!`**: ветвящиеся многоэкранные интерфейсы с динамическими загрузчиками, управляемыми виджетами, переходами между текстом и медиа, собственными действиями и вложенными субдиалогами.

Оба инструмента реализованы макросами без внешних зависимостей в [`relega-macros`](https://github.com/bondiano/relega/blob/main/crates/macros/README.md) и проверяются через `const`-утверждения во время `cargo build`.

## Линейные формы с `#[derive(DialogForm)]`

```rust
use relega_flow::DialogForm;
use serde::{Deserialize, Serialize};

#[derive(DialogForm, Clone, Debug, Serialize, Deserialize)]
#[form(
    id = "register",
    env = RestaurantDeps,
    confirm(step = "confirm", btn = "reg.confirm_btn")
)]
pub struct Registration {
    #[form(init = |ctx| format!("{}:{}", ctx.bot_key, ctx.session_key))]
    pub reg_id: String,
    #[step("name", ask = "reg.ask_name", err = "reg.invalid_name", parse = parse_guest_name)]
    pub name: String,
    #[step("phone", ask = "reg.ask_phone", err = "reg.invalid_phone", parse = parse_phone)]
    pub phone: String,
    #[step("email", ask = "reg.ask_email", err = "reg.invalid_email", parse = parse_email)]
    pub email: String,
}

let dialog = Registration::dialog()
    .summary(|r, t| format!("{}\n{} | {} | {}", t.t("reg.confirm_title"), r.name, r.phone, r.email))
    .on_confirm(commit_registration)
    .on_done(|r, ctx| async move {
        ctx.send_text(ctx.t_args("reg.complete", &[("name", &r.name)])).await?;
        Ok(())
    })
    .finish();
```

- Если объявлен `confirm(...)`, сгенерированный typestate-билдер **требует** вызова `.summary(...)` и `.on_confirm(...)`: без них `.finish()` не скомпилируется.
- `args(earlier_field)` подставляет значения предыдущих полей в переводы следующих подсказок и запрещает ссылки на ещё не введённые поля на этапе компиляции.
- Вызов `.finish()` не может вернуть ошибку, поскольку wire-идентификаторы и запас в 64 байта для `callback_data` (включая суффиксы ревизий `@zzz`) проверяются в `const`-блоках.

## Интерактивные экраны с `dialog!`

```rust
use relega_flow::dialog;
use relega_flow::dialog::types::{DialogMedia, ShowMode};
use relega_flow::dialog::Nav;

dialog! {
    pub fn booking_dialog(env: RestaurantDeps, api: DynClient, err: RestaurantError) -> BookingState (
        id = "booking",
        spec = Booking,
        step = pub enum BookStep,
        initial = Date,
        ttl = 600s,
        show_mode = ShowMode::EditLive,
        subs = {
            Address => address_subdialog(),
        },
        on_done = notify_booking_confirmed,
    ) {
        prompt Date("date") {
            ask: "booking.ask_date",
            err: "booking.invalid_date",
            parse: |raw| CalendarDate::parse_iso(raw.trim()).map(CalendarDate::to_iso),
            bind: state.date,
            next: Time,
        }

        window Time("time") {
            back;
            text: "booking.ask_time", args(date);
            widget paged_select("slot", page = 6, cols = 2) {
                items: |_| TIME_SLOTS.iter().map(|&s| SelectItem::new(s, s)).collect(),
                bind: state.time_slot,
                next: Guests,
            };
        }

        window Guests("guests") {
            text: "booking.ask_guests";
            buttons: [goto("booking.guests_continue" as "next" => Prefs), back];
            widget counter("n", 1..=12, step = 1, bind = state.guests);
        }

        window Prefs("prefs") {
            back;
            text: "booking.ask_prefs";
            widget radio("zone", bind = state.zone);
            widget multiselect("extras", 0..=3, items = extra_select_items, bind = state.extras, next = Confirm);
        }

        window Photo("photo") {
            back;
            text: "booking.photo_caption";
            media: DialogMedia::photo("bella_vista_hall_photo");
        }

        window Confirm("confirm") {
            view: render_booking_confirm_ui;
            on book => confirm_booking;
            on_sub sync Address => |st, addr| {
                st.delivery_address = Some(format!("{}, {}", addr.city, addr.street));
                Nav::stay()
            };
        }
    }
}
```

### Устройство окна `dialog!`

- **`load:` (необязательный асинхронный загрузчик данных):** обращается к внешним сервисам или базам данных до рендера, оставляя `view:` и `text_fn:` на 100% чистыми.
- **`text:` / `text_fn:` / `view:` (чистый рендерер):** формирует текст (`StyledText` или обычную строку) и типизированные кнопки (`TypedButton`) без какого-либо I/O, поэтому экраны можно напрямую проверять снэпшот-тестами.
- **`media:`:** отображает экраны с фото или другими медиа; движок автоматически обрабатывает **переходы текст ↔ медиа** (переотправляет сообщение и убирает старое там, где Telegram не позволяет отредактировать текстовое сообщение в фотографию на месте).
- **Обработчики `on`:** генерируют отдельный `enum` `<Win>Act` для каждого окна (с типизированным декодированием `ActionArg`, например `on sync cat(id: CategoryId)`). Если действие из `on` нигде не отрисовано в кнопках, срабатывает стандартный lint Rust `dead_code`.
- **Ограниченная навигация `Nav<Step, Sub>`:** обработчики возвращают `Nav::stay()`, `Nav::goto(Step::...)`, `Nav::back()`, `Nav::start_sub(Sub::...)` или `Nav::done()`. Переход к необъявленному шагу или неподключённому субдиалогу не скомпилируется.

## Управляемые клавиатурные виджеты

Диалоги поставляются с 9 типами виджетов, состояние которых изолированно хранится в `WidgetStore`:

| Виджет | Назначение |
| --- | --- |
| `counter` | Ограниченный числовой счётчик `− / значение / +` (`bind = state.guests`) |
| `radio` | Переключатель одиночного выбора, привязанный к `#[derive(RadioChoice)]` `enum` (`bind = state.zone`) |
| `multiselect` | Флажки множественного выбора с ограничением по минимальному и максимальному числу пунктов (`bind = state.extras`) |
| `select` | Сетка элементов с выбором в одно нажатие |
| `paged_select` | Постраничная сетка элементов с автоматическими кнопками `Prev / Page / Next` |
| `pager` | Самостоятельная панель пагинации для пользовательских представлений |
| `list_group` | Повторяющиеся строки действий для списка элементов |
| `calendar` | Интерактивный выбор даты по месяцам и дням (`CalendarDate`) |
| Пользовательский `KeyboardWidget` | Трейт для собственных переиспользуемых виджетов |

## `ShowMode`, защита `@<rev>` и вложенные субдиалоги

- **`ShowMode`:**
  - `ShowMode::EditLive`: редактирует одно живое сообщение на месте при каждом переходе.
  - `ShowMode::ResendOnUserMessage`: удаляет или очищает старое сообщение и отправляет экран заново внизу чата после того, как пользователь присылает текстовое сообщение, чтобы активный экран не уходил вверх за пределы видимости.
  - `ShowMode::AlwaysResend`: отправляет новое сообщение на каждом шаге.
- **Обязательная защита callback через `@<rev>`:** каждая отрисованная кнопка содержит монотонный суффикс ревизии в base36 (`dlg:...@<rev>`). Нажатие на старую кнопку в устаревшей копии сообщения возвращает локализованное всплывающее уведомление об устаревшем клике вместо изменения текущего экрана.
- **Вложенные субдиалоги:** подключайте любой `Dialog` (включая переиспользуемую форму `#[derive(DialogForm)]` вроде `Address`) в секции `subs = { ... }`. Субдиалог делит с родителем одно живое сообщение, проходит проверку 64-байтового лимита на этапе компиляции через `assert_sub_fits::<Sub>(ID)` и возвращает типизированный результат напрямую в `on_sub`.
- **Обновление локали на месте:** вызывайте `relega_flow::dialog::refresh_all(&registry, &ctx)` после `/lang`, чтобы перевести активные экраны, сообщения об ошибках валидации и подписи виджетов без потери выбранных пользователем значений.

## Фоновое обновление живых диалогов (`BgManager`)

Внешние события (вебхуки оплаты, фоновые джобы, таймеры или действия оператора) часто должны обновить или закрыть открытый у пользователя живой диалог. Прямое обращение к хранилищу или HTTP API в обход актора создало бы гонки с нажатиями кнопок и сломало монотонность `@<rev>`.

[`BgManager`](https://github.com/bondiano/relega/blob/main/crates/flow/src/bg.rs) решает задачу, направляя каждую проактивную команду (`BgDialogCommand`) строго через FIFO-очередь целевого актора (`BgMailboxTarget`):

- **`BgDialogOp::Refresh`:** повторно выполнить `load:` и рендерер текущего окна и обновить живое сообщение.
- **`BgDialogOp::PatchState { patch }`:** применить RFC 7396 JSON merge patch к состоянию активного диалога и перерисовать экран.
- **`BgDialogOp::SwitchWindow { window_wire, patch }`:** перевести пользователя в другое объявленное окно и отрисовать его.
- **`BgDialogOp::Close { final_text }`:** корректно закрыть активный диалог с опциональным итоговым сообщением.
- **`BgUpdateMode::EditInPlace` против `BgUpdateMode::Resend`:** выбрать тихое редактирование на месте или отправку нового экрана внизу чата с очисткой старого, всегда с монотонным сдвигом `@<rev>`.

## Экспорт графа и оффлайн-тестирование снэпшотами

Каждый диалог отдаёт декларативные метаданные для экспорта в Graphviz DOT (`to_dot`) и Mermaid (`to_mermaid`), а также прогоняется оффлайн через [`DialogDriver`](/relega/ru/docs/testing/#3-dialog-testing-and-snapshot-verification) и снэпшоты `insta`. Полный двуязычный бот бронирования и меню со снэпшотами экранов, графов Mermaid и тестами восстановления после краша ОС смотрите в [`examples/restaurant`](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md).
