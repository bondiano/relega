---
title: "Discord API v10 Stack"
description: "Relega ships a complete, 100% native Discord API v10 stack (#![forbid(unsafecode)], zero twilight or third-party Discord client dependencies) built on the same #![nostd]…"
---

Relega ships a complete, 100% native **Discord API v10** stack (`#![forbid(unsafe_code)]`, zero `twilight` or third-party Discord client dependencies) built on the same `#![no_std]` codegen, Sans-I/O state machine, and strict crate-isolation architecture as the Telegram Bot API 10.5 stack.

Enable Discord through the root facade (`relega` with `features = ["discord", "discord-gateway", "discord-reqwest"]`, zero Telegram dependencies pulled when `default-features = false`) or depend on any layer crate directly.

## Generated OpenAPI 3.1.0 & Gateway v10 Surface

Every Discord REST model, request, Gateway dispatch, Voice opcode, and Webhook Event is generated deterministically from vendored official specifications under `codegen/discord/`:

- `codegen/discord/openapi.json` (official `discord/discord-api-spec` OpenAPI 3.1.0): **552 typed schemas** and **250 typed REST operations**.
- `codegen/discord/gateway.json`: **79 Gateway v10 dispatch events**, Gateway opcodes/close codes, Voice v8 opcodes (including DAVE E2EE opcodes `21..=31` and close code `4017`), and Application Webhook Events.
- Verified in CI by `cargo relega discord-api-check` and `cargo relega discord-codegen --check`.

### Key foundational types (`relega-discord-types`, `#![no_std]` + `alloc`)

- **Typed Snowflakes (`Snowflake`, `GuildId`, `ChannelId`, `UserId`, `MessageId`, `RoleId`, `InteractionId`, `ApplicationId`, `WebhookId`, `EmojiId`)**: deserialize from Discord string/integer wire formats, extract millisecond timestamps and `(guild_id >> 22) % num_shards` shard indices.
- **Three-state `Patch<T>`**: distinguishes `Unchanged` (omitted from JSON), `Clear` (`null`), and `Set(T)` so `PATCH` requests never accidentally wipe fields.
- **Typed bitflags**: `Permissions`, `GatewayIntents` (including `PRIVILEGED` mask check), `MessageFlags` (including `EPHEMERAL`, `SUPPRESS_EMBEDS`, `IS_COMPONENTS_V2`).
- **Components V2 & Modals V2 builders + validator**: `container`, `section`, `text_display`, `separator`, `media_gallery`, `action_row`, `button`, `link_button`, `modal_label`, `modal_text_input`, `validate_v2_tree` enforcing Discord's 40-component and 4000-character limits.

## Transport-Independent REST & Sans-I/O Rate Limiter

- **`relega-discord-client` (`#![no_std]` + `alloc`)**: all 250 generated `Request` types, `OptionalJsonOutput<T>` for dual `200`/`204` endpoints (`create_interaction_response`, `execute_webhook`, `trigger_typing_indicator`), multipart `DiscordFile` (`payload_json` + `files[N]`), `X-Audit-Log-Reason` header support, and CDN URL builder (`cdn::*`).
- **`relega-discord-ratelimit` (`#![no_std]` + `alloc`)**: Sans-I/O per-route bucket coordinator tracking `(method, route_template, MajorParam) -> X-RateLimit-Bucket`, 50 req/s global bucket with interaction-token exemption, scoped `429` handling (`user`, `global`, `shared`), and a 10,000/10min invalid-request circuit breaker.
- **`relega-discord-reqwest` & `relega-discord-ureq`**: async Tokio (`reqwest`) and blocking sync (`ureq`, zero Tokio) transports sharing `relega-discord-http`, both wired to `relega-discord-ratelimit` with automatic `429` retry.

## Gateway v10 Sharding & Cache

- **`relega-discord-gateway`**:
  - Sans-I/O `ShardFsm` handling `Hello` jittered heartbeats, ACK watchdog zombie reconnects, `RESUME` via `resume_gateway_url`, full close-code recovery matrix, and 120 commands / 60s outbound limiter preserving heartbeat capacity.
  - Pure-Rust streaming transport decompression: `zlib-stream` (`flate2` `rust_backend`) and `zstd-stream` (`ruzstd >= 0.9.1`, bounded frame cap).
  - `ShardPlan` & `LocalShardCoordinator` enforcing Discord's `max_concurrency` 5-second identify bucket windows, plus Tokio `ShardRunner` & `ShardGroup`.
- **`relega-discord-cache`**: opt-in `CacheResources` bitmask, bounded `InMemoryCache`, exact Discord channel permission & role hierarchy calculator, and optional `KvCacheStore` over `relega-storage::KeyValueStore`.

## HTTP Interactions & Webhook Events (`relega-axum`)

Enable `relega-axum` with `--no-default-features --features discord` (zero Telegram and zero `relega-core` dependencies):

- Streaming body size limit (`413 Payload Too Large` before buffering).
- Strict Ed25519 signature verification (`ed25519-dalek`) over `X-Signature-Timestamp || raw_body`.
- Zero-byte `401 Unauthorized` rejection for invalid or missing signatures (required by Discord's automated endpoint security probe).
- Automatic `PING` (`{"type": 1}`) and Webhook Event `PING` (`204 No Content`) responses.

## Voice (DAVE E2EE + Pure-Rust Lavalink v4), Activities & Cluster

- **`relega-discord-voice`** (`features = ["discord-voice"]` or `["discord-lavalink"]`):
  - Pure-Rust Voice Gateway v8 Sans-I/O FSM (`Identify` with `max_dave_protocol_version: 1`, v8 `seq_ack` heartbeating, `Ready`, `SelectProtocol`, `SessionDescription`, `Speaking`, `Resume`, DAVE MLS opcodes `21..=31`, close code `4017 DaveRequired`).
  - 74-byte UDP IP Discovery codec, AEAD RTP transport encryption (`aead_xchacha20_poly1305_rtpsize` and `aead_aes256_gcm_rtpsize`, rejecting deprecated `xsalsa20_*`), and Opus 20ms + 5-frame silence burst packetizer.
  - DAVE v1 media frame codec (`0xFAFA` footer, ULEB128 nonce, constant-time 8-byte truncated AES-128-GCM tag) and pluggable `DaveSession` MLS trait.
  - Pure-Rust **Lavalink v4** REST (`/v4/loadtracks`, `/v4/sessions/{id}/players/{guild}`, `/v4/info`) + WebSocket event stream (`ready`, `playerUpdate`, `stats`, `event`).
- **`relega-discord-activities`** (`features = ["discord-activities"]`): RFC 7636 PKCE `S256` OAuth2 authorize/token exchange builders, `PRIMARY_ENTRY_POINT` (`type: 4`) registration helper, `LAUNCH_ACTIVITY` (`type: 12`) callback response, and `https://<app_id>.discordsays.com` origin verification.
- **`relega-cluster-discord`**: mirrors `relega-cluster-telegram` over `relega-cluster-net` with canonical Discord `ChatKey` partitioning, Snowflake `Command::Admit` deduplication, epoch-fenced `ClusterDiscordWorker`, and non-idempotent `DiscordRestReceiver<T>` outbox delivery with explicit `Unknown` reconciliation.

See [Discord Compile-Time DSLs](/relega/docs/discord-dsl/), [Omni-Channel Shared Actors](/relega/docs/omni-channel/), [Migrating from serenity / poise](/relega/docs/migration-from-serenity/), and [Migrating from discord.js](/relega/docs/migration-from-discordjs/).
