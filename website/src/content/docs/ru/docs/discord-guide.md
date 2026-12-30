---
title: "Стек Discord API v10"
description: "В Relega встроен собственный стек Discord API v10 (#![forbid(unsafecode)], без twilight и сторонних клиентов Discord). Он построен по той же схеме, что и стек Telegram Bot API…"
---

В Relega встроен собственный стек **Discord API v10** (`#![forbid(unsafe_code)]`, без `twilight` и сторонних клиентов Discord). Он построен по той же схеме, что и стек Telegram Bot API 10.5: кодогенерация `#![no_std]`, автоматы Sans-I/O и строгая изоляция зависимостей в workspace.

Подключить стек можно через корневой фасад `relega` (`default-features = false, features = ["discord", "discord-gateway", "discord-reqwest"]` без единого крейта Telegram) или напрямую через отдельные крейты слоёв.

## Кодогенерация OpenAPI 3.1.0 и Gateway v10

Модели, REST-запросы, события Gateway, опкоды Voice и Webhook Events генерируются детерминированно из сохранённых спецификаций в `codegen/discord/`:

- `codegen/discord/openapi.json` (официальная схема `discord/discord-api-spec` OpenAPI 3.1.0): **552 типизированные модели** и **250 REST-операций**.
- `codegen/discord/gateway.json`: **79 dispatch-событий Gateway v10**, опкоды и коды закрытия Gateway, Voice v8 (включая опкоды DAVE E2EE `21..=31` и код закрытия `4017`) и Application Webhook Events.
- Согласованность проверяется в CI командами `cargo relega discord-api-check` и `cargo relega discord-codegen --check`.

### Базовые типы (`relega-discord-types`, `#![no_std]` + `alloc`)

- **Типизированные Snowflake (`Snowflake`, `GuildId`, `ChannelId`, `UserId`, `MessageId`, `RoleId`, `InteractionId`, `ApplicationId`, `WebhookId`, `EmojiId`)**: читаются из строкового и числового JSON, извлекают метку времени и номер шарда `(guild_id >> 22) % num_shards`.
- **Трёхсостоянный `Patch<T>`**: различает `Unchanged` (поле не отправляется), `Clear` (`null`) и `Set(T)`, чтобы `PATCH`-запросы случайно не затирали данные.
- **Битовые флаги**: `Permissions`, `GatewayIntents` (включая проверку `PRIVILEGED`), `MessageFlags` (`EPHEMERAL`, `SUPPRESS_EMBEDS`, `IS_COMPONENTS_V2`).
- **Билдеры и валидатор Components V2 / Modals V2**: `container`, `section`, `text_display`, `separator`, `media_gallery`, `action_row`, `button`, `link_button`, `modal_label`, `modal_text_input` и `validate_v2_tree` с проверкой лимитов 40 компонентов и 4000 символов.

## Независимый от транспорта REST и Sans-I/O лимитер

- **`relega-discord-client` (`#![no_std]` + `alloc`)**: все 250 типизированных `Request`, `OptionalJsonOutput<T>` для эндпоинтов с ответами `200`/`204` (`create_interaction_response`, `execute_webhook`, `trigger_typing_indicator`), multipart-вложения `DiscordFile` (`payload_json` + `files[N]`), заголовок `X-Audit-Log-Reason` и билдер URL для CDN (`cdn::*`).
- **`relega-discord-ratelimit` (`#![no_std]` + `alloc`)**: Sans-I/O планировщик бакетов `(method, route_template, MajorParam) -> X-RateLimit-Bucket`, глобальный лимит 50 req/s с исключением для токенов интеракций, разбор `429` (`user`, `global`, `shared`) и предохранитель на 10 000 ошибочных запросов за 10 минут.
- **`relega-discord-reqwest` и `relega-discord-ureq`**: асинхронный клиент на Tokio (`reqwest`) и синхронный клиент без Tokio (`ureq`) поверх общего `relega-discord-http` с автоматическим повтором при `429`.

## Gateway v10, шардирование и кеш

- **`relega-discord-gateway`**:
  - Sans-I/O автомат `ShardFsm`: heartbeat с джиттером, контроль ACK и переподключение зависших сокетов, `RESUME` через `resume_gateway_url`, матрица кодов закрытия и исходящий лимитер 120 команд / 60 с с резервом под heartbeat.
  - Потоковая распаковка на чистом Rust: `zlib-stream` (`flate2` `rust_backend`) и `zstd-stream` (`ruzstd >= 0.9.1`) с лимитом на размер кадра.
  - `ShardPlan`, `LocalShardCoordinator` с 5-секундными окнами `max_concurrency`, `ShardRunner` и `ShardGroup` на Tokio.
- **`relega-discord-cache`**: битовая маска `CacheResources`, ограниченный `InMemoryCache`, точный расчёт прав канала и иерархии ролей, плюс опциональный `KvCacheStore` поверх `relega-storage::KeyValueStore`.

## HTTP Interactions и Webhook Events (`relega-axum`)

Подключается флагами `relega-axum --no-default-features --features discord` без зависимостей Telegram и `relega-core`:

- Потоковое ограничение размера тела (`413 Payload Too Large` до буферизации).
- Строгая проверка подписи Ed25519 (`ed25519-dalek`) по `X-Signature-Timestamp || raw_body`.
- Ответ `401 Unauthorized` с пустым телом на неверную или отсутствующую подпись (требование автоматических проверок Discord).
- Автоматический ответ на `PING` (`{"type": 1}` для Interactions и `204 No Content` для Webhook Events).

## Голос (DAVE E2EE и Lavalink v4), Activities и кластер

- **`relega-discord-voice`** (`features = ["discord-voice"]` или `["discord-lavalink"]`):
  - Sans-I/O автомат Voice Gateway v8 (`Identify` с `max_dave_protocol_version: 1`, heartbeat v8 с `seq_ack`, `Ready`, `SelectProtocol`, `SessionDescription`, `Speaking`, `Resume`, опкоды DAVE MLS `21..=31`, код закрытия `4017 DaveRequired`).
  - 74-байтный кодек UDP IP Discovery, AEAD-шифрование RTP (`aead_xchacha20_poly1305_rtpsize` и `aead_aes256_gcm_rtpsize`, устаревший `xsalsa20_*` отклоняется) и пакетизатор Opus (кадры по 20 мс и серия из 5 кадров тишины).
  - Кодек медиакадров DAVE v1 (маркер `0xFAFA`, ULEB128 nonce, проверка 8-байтного тега AES-128-GCM за постоянное время) и трейт `DaveSession` для подключения MLS-движка.
  - Клиент **Lavalink v4** на чистом Rust без C/FFI: REST (`/v4/loadtracks`, `/v4/sessions/{id}/players/{guild}`, `/v4/info`) и WebSocket-поток событий (`ready`, `playerUpdate`, `stats`, `event`).
- **`relega-discord-activities`** (`features = ["discord-activities"]`): OAuth2 с PKCE `S256` (RFC 7636), регистрация `PRIMARY_ENTRY_POINT` (`type: 4`), ответ `LAUNCH_ACTIVITY` (`type: 12`) и проверка источника `https://<app_id>.discordsays.com`.
- **`relega-cluster-discord`**: кластерный мост поверх `relega-cluster-net` по аналогии с `relega-cluster-telegram`: канонический `ChatKey`, дедупликация по Snowflake через `Command::Admit`, воркер `ClusterDiscordWorker` с эпохами владения и неидемпотентный outbox `DiscordRestReceiver<T>` с явной сверкой `Unknown`.

Дальше: [Compile-time DSL для Discord](/relega/ru/docs/discord-dsl/), [Общие омниканальные акторы](/relega/ru/docs/omni-channel/), [Миграция с serenity / poise](/relega/ru/docs/migration-from-serenity/) и [Миграция с discord.js](/relega/ru/docs/migration-from-discordjs/).
