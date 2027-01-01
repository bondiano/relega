---
title: "Гайд по Relega для LLM"
description: "Справочник для ИИ-ассистентов и разработчиков, пишущих идиоматичный Rust-код на Relega (MSRV 1.94, edition 2024, #![forbid(unsafe_code)])."
sidebar:
  label: "Гайд для LLM и генерации кода"
---

Справочник для ИИ-ассистентов и разработчиков, пишущих идиоматичный Rust-код на Relega (MSRV `1.94`, edition `2024`, `#![forbid(unsafe_code)]`).

## 1. Импорты и прелюдии

Выбирайте прелюдию под нужный фасад (либо импортируйте символы явно из подмодулей):

```rust
use relega::telegram::prelude::*; // Telegram-боты (ядро + стек Telegram)
// use relega::discord::prelude::*; // Нативные Discord API v10 боты
// use relega::omni::prelude::*;    // Общие Omni-Channel боты (Telegram + Discord + Web)
// use relega::web::prelude::*;     // Axum WebSocket + TopicHub акторы
// use relega::core::prelude::*;    // Строго нейтральное `#![no_std]`-ядро
// use relega::prelude::*;          // Общая бесконфликтная прелюдия (ядро + общие слои + модули фасадов)
```

Для примеров с polling ниже включите фичу `tokio` в дополнение к стандартным фичам `relega`.

## 2. Роутинг, команды, callback-данные и `Ctx`

- Маршруты проверяются **в порядке объявления** (побеждает первое совпадение). Комбинируйте матчеры и предикаты операторами `&`, `|`, `!` (например, `text() & private()`, `(command("a") | command("b")) & !private()`).
- Выводите `#[derive(BotCommands)]` (по умолчанию использует `::relega`, указывать `crate = relega` не нужно) и подключайте через `.on(bot_commands::<Cmd>(), ok_handler)` вместе с `.layer(default_command_usage_layer())` (или `.on_result(bot_commands::<Cmd>(), ok_handler, err_handler)` для собственной обработки ошибок).
- `Polling` и `WebhookHandle` сами помещают `BotFullInfo` в `TurnScope`, поэтому `command("help")` и `bot_commands::<Cmd>()` в группах автоматически принимают `/help@this_bot` и отклоняют `/help@other_bot`.
- Извлекайте `ctx: Ctx` (`Ctx<A = Telegram>`) в обработчиках ради ленивых вызовов `IntoFuture` (`ctx.answer(...)`, `ctx.reply(...)`, `ctx.edit_text(...)`, `ctx.answer_toast(...)`, `ctx.answer_alert(...)`, `ctx.delete()`, `ctx.copy_here()`), которые принимают обычные строки, `text![...]` (`StyledText`) или `RenderedText`, и возвращайте `BotResult<S>` (`Result<Change<S>, BotError>`), чтобы оператор `?` работал без `.map_err(...)`.
- Выводите `#[derive(CallbackData)]` с `#[callback(prefix = "...")]` для структур и перечислений, собирайте клавиатуры через `InlineKeyboard::builder().callback_data(label, &value).adjust([2, 1]).pagination(pag, PageCb).build()?` и сопоставляйте их через `callback_data::<MyCb>()`.
- Фильтруйте переходы статуса участников через `chat_member_transition(ChatMemberTransitions::JOIN | ChatMemberTransitions::PROMOTED)`.
- Подключайте `.layer(auto_callback_answer())` (или `PollingApp::auto_answer_callbacks()`), чтобы индикаторы загрузки на кнопках не зависали без ручной настройки `CallbackAnswerTracker`, а для индикаторов активности на конкретном маршруте используйте `handler.with_typing()` или `handler.with_chat_action(ChatAction::UploadPhoto)`.
- Запускайте long polling для одного бота компактно: `relega::telegram::polling_from_env(router)?.sync_commands().auto_answer_callbacks().run().await` (или `polling_from_env_with_session(router, Session::default)` из `relega::telegram::prelude::*`).

## 3. Форматирование и Rich-сообщения

- Собирайте вложенный форматированный текст через `relega::telegram::format::StyledText` или макрос `relega::telegram::text![]` (`bold`, `italic`, `underline`, `strikethrough`, `spoiler`, `code`, `pre`, `link`, `mention`, `text_mention`, `custom_emoji`, `date_time`, `blockquote`, `expandable_blockquote`).
- Разбирайте входящую или внешнюю разметку через `relega::telegram::format::html::parse` и `relega::telegram::format::markdown_v2::parse`.
- Экспортируйте входящие сообщения Telegram обратно в разметку через `MessageTextExt`: `msg.to_styled_text()`, `msg.to_html()`, `msg.to_markdown_v2()`.
- Собирайте блоки `InputRichMessage` из Bot API 10.x через `relega::telegram::rich::RichMessage` (заголовки, абзацы, таблицы, списки и чек-листы, цитаты с указанием автора, формулы, раскрываемые блоки, кнопки) и прикрепляйте локальные или байтовые файлы через `relega::telegram::client::rich::RichMessageUploads`.

## 4. Нативный стриминг черновиков (LLM-боты, Bot API 10.5)

- Всегда подключайте `DraftRegistry` через `Registry::with_draft_registry(drafts.clone())`, чтобы событие `stopped_message_generation` отменяло активные черновики на входе до актора и до попадания в очереди `by_chat` (это исключает взаимную блокировку).
- Внутри обработчика создавайте `let active = drafts.start(DraftTarget::new(chat_id));` и отправляйте поток через `relega::telegram::client::stream::stream_draft(&api, active.target(), chunks, &TokioStreamClock::new(), &active.signal(), &active.config())` (или `stream_rich_draft` для `InputRichMessage`).
- Для неличных чатов или серверов без поддержки черновиков явно используйте `stream_draft_with_edit_fallback(...)`.

## 5. Настройка клиента и мультибот

- Задавайте глобальные параметры по умолчанию через `ClientDefaults`: `api.with_defaults(ClientDefaults::new().parse_mode(ParseMode::Html).disable_notification(true))`.
- Для тестового дата-центра Telegram (`/test/`) используйте `TelegramEnvironment::Test` (`ReqwestTransport::builder(token).environment(TelegramEnvironment::Test).build()`).
- Делите один HTTP-пул соединений между несколькими ботами через `api.with_transport(api.transport().with_token(other_token)?)`.
- Для Telegram Managed Bots получайте и валидируйте токены функцией `relega::telegram::client::managed_bot::resolve_managed_bot_token(&api, bot_user_id)`.
- Запускайте N ботов внутри одного общего `Registry` через `multi_bot_registry`, `MultiBotPolling`, `MultiBotWebhook` и `relega_axum::multi_bot_webhook_router`, извлекая `bot: ActiveBot<Telegram>` в обработчиках.

## 6. Рассылки, хранение и наблюдаемость

- Для рассылок с возобновлением после падений используйте `broadcast_text` / `broadcast_copy` / `Broadcast::new(...).checkpoint(store, "id").run_checked().await` (включите фичу `storage` у `relega-tokio` для `KvBroadcastCheckpointStore` и `KvScheduleBackend`).
- Включите `feature = "metrics"` для RPC-счётчиков и гистограмм клиента и `MetricsSink` (`actors.add_sink(MetricsSink::new())`) в паре с `examples/grafana/relega.json`.
- Для вебхуков Axum без внешнего WAF передавайте `WebhookRouterConfig::new().telegram_ips_direct()` (или `.telegram_ips_via_trusted_proxy(...)`) в `webhook_router_with_config`.

## 7. Локализация и веб-проверки

- Используйте `relega_i18n::t!(scope, "key", name = user)` для проверки ключей и плейсхолдеров на этапе компиляции (по умолчанию файлы TOML, JSON и FTL в `locales/`); для `FluentCatalog` с полной CLDR-плюрализацией включите фичу `fluent` у `relega-i18n`.
- Проверяйте `initData` для Mini Apps через `relega_telegram_webapp::BotSecretVerifier` / `ThirdPartyVerifier`, а callback-данные Telegram Login Widget через `relega_telegram_webapp::login_widget::LoginWidgetVerifier`.

## 8. Паттерны тестирования

- Используйте `relega_testing::conversation()` вместе с `.send_album(...)`, `.click("Label")`, `.expect_request(...)`, `.expect_call::<SendMessage>(|req| ...)` и `.run_stateful(...)`.
- Используйте `relega_testing::mock::stateful_telegram()`, чтобы проверять оффлайн обработку ошибок `editMessageText` (`message is not modified` / `message to edit not found`) и `deleteMessage`.
