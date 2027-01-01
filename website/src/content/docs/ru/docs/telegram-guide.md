---
title: "Экосистема Telegram и границы приёма"
description: "В этом руководстве собраны высокоуровневые возможности экосистемы Telegram (deep links, inline-режим, платежи Telegram Stars и фиатные платежи, локализация, Mini Apps, Telegram…"
---

В этом руководстве собраны высокоуровневые возможности экосистемы Telegram (deep links, inline-режим, платежи Telegram Stars и фиатные платежи, локализация, Mini Apps, Telegram Business, рассылки, мультибот-хостинг и наблюдаемость), а также границы подтверждения для polling и вебхуков.

Базовые блоки построения ботов разобраны в профильных главах:
- [Bot API 10.5](/relega/ru/docs/bot-api-10.5/) · [Роутер и команды](/relega/ru/docs/router/) · [Клиент и транспорты](/relega/ru/docs/client/) · [Ответы, форматирование и стриминг](/relega/ru/docs/replies/)
- [Короткие ожидания и сцены](/relega/ru/docs/scenes/) · [Персистентные флоу](/relega/ru/docs/flows/) · [Живые диалоги](/relega/ru/docs/dialogs/) · [Внедрение зависимостей и права доступа](/relega/ru/docs/dependency-injection/)

## Deep links

[`relega_core::deep_link`](https://github.com/bondiano/relega/blob/main/crates/core/src/deep_link.rs) и [`relega::telegram::deep_link_api`](https://github.com/bondiano/relega/blob/main/src/telegram/deep_link_api.rs) собирают проверенные ссылки `start`, `startgroup` и `startapp` из кэшированного ответа `getMe` ([`GetMeCache`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/middleware.rs)). Они контролируют алфавит base64url и 64-байтовый лимит полезной нагрузки Telegram, а входящие данные `DeepLinkStart` трактуют как недоверенный ввод.

## Inline-режим

[`relega_telegram_client::inline`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/inline.rs) содержит типизированные билдеры `InlineQueryResult`, курсорную пагинацию (`offset`) и обработку `ChosenInlineResult`. Входящие запросы маршрутизируются матчерами `inline_query` и `chosen_inline_result`.

## Платежи, Telegram Stars и платные медиа

[`relega_telegram_client::payments`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/payments.rs) содержит типизированные помощники для счетов, ссылок на оплату, `shipping_query`, `pre_checkout_query`, успешных платежей, возвратов и `sendPaidMedia`.

- **Приоритет pre-checkout:** Telegram требует ответить на `answerPreCheckoutQuery` в течение 10 секунд. Сочетайте платежи с приоритетными очередями [`RequestQueue`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md), чтобы ответы на pre-checkout обходили фоновые рассылки.
- **Идемпотентная выдача заказа:** фиксируйте исполнение заказа по стабильному бизнес-ключу через `SqliteDurableHost` / `PostgresDurableHost` и `OperationLedger`, чтобы краш после оплаты не привёл ни к двойной выдаче, ни к потере заказа.
- Полный запускаемый пример бота-магазина с deep links, постраничным inline-каталогом, оплатой в Stars и фиате, приоритетным pre-checkout, возвратами и платными медиа смотрите в [`examples/store`](https://github.com/bondiano/relega/blob/main/examples/store/README.md).

## Локализация (`relega-i18n`)

Включите фичу `i18n` в `relega` (и `fluent` для плюрализации `.ftl` по правилам CLDR):

- **Независимые от транспорта каталоги:** загружайте переводы из памяти, JSON, TOML или каталогов на диске с цепочками отката BCP-47 и пользовательскими переопределениями `UserLocales`.
- **Макросы с проверкой на этапе компиляции:** `t!(crate = relega, scope, "greeting.welcome", name = user)` и `t_plural!(crate = relega, scope, "items", count, owner = user)` проверяют наличие ключей и аргументов-плейсхолдеров по файлам локалей во время сборки и добавляют хуки пересборки `include_bytes!`.
- **Fluent CLDR (`feature = "fluent"`):** `FluentCatalog` поддерживает шаблоны `.ftl` и полные правила множественного числа CLDR.
- **Локализованные меню команд:** подключайте `Catalog` как `CommandLocalizer` для `setMyCommands` и обновляйте живые диалоги на месте через `relega_flow::dialog::refresh_all`.

Подробнее смотрите в [`crates/i18n/README.md`](https://github.com/bondiano/relega/blob/main/crates/i18n/README.md).

## Mini Apps и Login Widget (`relega-telegram-webapp`)

Включите фичу `webapp` в `relega` (без зависимостей от HTTP, Tokio и SQLite):

- **Telegram Mini Apps (`InitData`):** разбирает сырую строку `initData` в непроверенный [`InitData`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/src/lib.rs) и требует криптографической проверки (`BotSecretVerifier` HMAC-SHA256 или `ThirdPartyVerifier` Ed25519) с контролем свежести и расхождения часов. Только после этого выдаётся доказательство [`VerifiedInitData`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/src/lib.rs), необходимое для вызова `answer_web_app_query`.
- **Telegram Login Widget:** [`login_widget::LoginWidgetVerifier`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/src/login_widget.rs) проверяет подпись callback-данных виджета и выпускает доказательство `VerifiedLoginWidget`.

Подробнее смотрите в [`crates/telegram-webapp/README.md`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/README.md).

## Telegram Business (`relega::telegram::business`)

[`BusinessConnections`](https://github.com/bondiano/relega/blob/main/crates/core/src/business.rs) и `BusinessConnectionsPlugin` пассивно кэшируют обновления `business_connection` и открывают доступ к `BusinessBotRights` (`can_reply`, `can_read_messages`, `can_delete_sent_messages` и др.), а при отсутствии записи в кэше делают ленивый запрос `getBusinessConnection` через `relega::telegram::business::resolve`, `read_message` и `delete_messages`.

## Рассылки с контрольными точками, мультибот и метрики

- **Рассылки с контрольными точками:** `Broadcast::new(...).checkpoint(store, "id").checkpoint_every(n).run_checked().await` (а также `broadcast_text` / `broadcast_copy`) возобновляется после крашей с проверкой отпечатка списка получателей и эксклюзивной блокировкой (включите фичу `storage` у `relega` для `KvBroadcastCheckpointStore` и `KvScheduleBackend`). Если подключена `RequestQueue`, запросы с `.allow_paid_broadcast(true)` идут через полосу `paid_broadcast` с лимитом 1000/с, пока не задано явное правило.
- **Мультибот и Managed Bots:** [`relega_telegram_client::managed_bot`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/managed_bot.rs) проверяет токены соседних ботов с переиспользованием HTTP-пулов (`with_token`); [`relega_tokio::multibot`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/multibot.rs) размещает N ботов в одном общем реестре `(BotId, K)` (`multi_bot_registry`, `ActiveBot<A>`, `MultiBotPolling`, `MultiBotWebhook`); [`relega_axum::multi_bot_webhook_router`](https://github.com/bondiano/relega/blob/main/crates/axum/src/lib.rs) маршрутизирует `POST {base}/{bot_id}` с проверкой секрета каждого бота за константное время и опциональной фильтрацией подсетей Telegram через `WebhookIpFilter`.
- **Метрики Prometheus и Grafana (`feature = "metrics"`):** экспортирует метрики низкой кардинальности для клиентских RPC, кодов ошибок Bot API, flood-wait, акторов, фоновых задач и вебхуков (`MetricsSink` + `relega-telegram-client/metrics`), согласованные с дашбордом [`examples/grafana/relega.json`](https://github.com/bondiano/relega/blob/main/examples/grafana/relega.json).
- **Реакции:** [`relega_core::reactions`](https://github.com/bondiano/relega/blob/main/crates/core/src/reactions.rs) и [`relega_telegram_client::reactions`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/reactions.rs) вычисляют типизированные разницы и дельты реакций и сопоставляют события через `reaction_emoji` и `reaction_custom_emoji`.

<a id="ack"></a>

## Polling, вебхуки и граница подтверждения

![Пограничные проверки вебхука, проба готовности /healthz и сравнение AckBoundary: InMemory и Logged](/relega/diagrams/d2/16-webhook-operations.svg)

И long polling ([`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md)), и вебхуки ([`relega-axum`](https://github.com/bondiano/relega/blob/main/crates/axum/README.md)) задают явную границу подтверждения: что именно должно успешно завершиться, прежде чем Telegram сочтёт обновление полученным.

| Режим приёма | Когда Telegram получает подтверждение | Что может потеряться при краше |
| --- | --- | --- |
| **In-memory polling** (`Polling::new`) | Следующий `getUpdates` сдвигает `offset` по непрерывному префиксу обновлений, принятых в почтовые ящики акторов в RAM | Незавершённые ходы в очередях памяти |
| **Надёжный polling** (`Polling::durable_ingress`) | Следующий `getUpdates` сдвигает `offset` только после фиксации `Tx1` с обновлением и квитанцией `(bot_id, update_id)` в SQLite или PostgreSQL (с сохранением разрывов вроде `[41, 43, 44]` между перезапусками) | Ничего из зафиксированного в `Tx1`; неоднозначные внешние ответы отображаются в outbox как `Unknown` |
| **Кластерный polling** (`Polling::cluster_ingress`) | `offset` сдвигается только после кворумной фиксации в `relega-cluster-net` через [`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md) | Ничего из зафиксированного кворумом |
| **In-memory webhook** (`AckBoundary::InMemory`) | HTTP `200 OK` после постановки в очередь в RAM (при `allow_webhook_reply: true` может нести inline-ответ Bot API через `WebhookResponder`) | Незавершённые ходы в памяти |
| **Журналируемый webhook** (`AckBoundary::Logged` / кластерный webhook) | HTTP `200 OK` только после надёжной фиксации `Tx1` или кворумного коммита; inline-ответы через вебхук отключены, чтобы HTTP `200` никогда не смешивал приём с завершением обработки | Ничего из зафиксированного; при сбое записи на диск или в кворум возвращается `503`, чтобы Telegram повторил доставку |

Про терминацию TLS, проверку секрета, корректное завершение работы и шаблоны деплоя читайте в [руководстве по деплою и эксплуатации](/relega/ru/docs/operations/).
