# Relega Documentation

[Project README](../README.md) · [Examples](../examples/README.md) · [Interactive Atlas](atlas/index.html) · [LLM Guide](llm-guide.md)

![Relega relay switching signal lines into per-key actor queues and outgoing messages](assets/hero-book.jpg)

Relega is a typed Rust framework for stateful agents, **Telegram Bot API 10.5**, **native Discord API v10**, and **Omni-Channel shared actors** — built around per-key actors, zero-dependency compile-time DSLs, pluggable persistence, and a `#![no_std]` core.

## Reading paths

- **New to Relega for Telegram bots?** Start with [Bot API 10.5](bot-api-10.5.md), [Router & Commands](router.md), [Replies, Formatting & Streaming](replies.md), and the [starter template](../templates/bot/README.md).
- **Building a native Discord API v10 bot?** Read [Discord API v10 Stack](discord-guide.md) and [Discord Compile-Time DSLs](discord-dsl.md) (Components V2, Modals V2, Gateway v10, Voice DAVE/Lavalink, Activities, zero `twilight`).
- **Sharing one actor across Telegram, Discord, and Web?** Read [Omni-Channel Shared Actors](omni-channel.md) and explore [`examples/omnichannel`](../examples/omnichannel/README.md).
- **Building interactive multi-step UIs?** Compare [Short Waits & Scenes](scenes.md), [Persistent Flows](flows.md), [Live-Message Dialogs](dialogs.md), and the [Compile-Time DSLs](dsl.md) reference.
- **Preparing for production?** Read [Dependency Injection & Permissions](dependency-injection.md), [Storage, Sessions & Schedules](storage.md), [Testing](testing.md), and [Deployment & Operations](operations.md).
- **Building without Telegram, for ESP32, or across nodes?** Read [Portable Agents](portable-agents.md), [Architecture](architecture.md), [Messaging & Recovery](messaging.md), [Embedded & ESP32](esp32.md), and [Distributed Clusters](cluster.md).
- **Migrating from another library?** Pick the guide for [teloxide](migration-from-teloxide.md), [aiogram v3](migration-from-aiogram.md), or [Telega (Gleam)](migration-from-telega.md).

## Getting started & Telegram bots

| Guide | Covers |
| --- | --- |
| [Bot API 10.5](bot-api-10.5.md) | Native draft streaming (`sendMessageDraft` + `DraftRegistry`), `RichMessage`, HTML widgets, `BotFullInfo`, `setMySettings`, and schema codegen |
| [Compile-Time DSLs](dsl.md) | Complete guide to `BotCommands`, `CallbackData`, `scene!`, `Scene`/`impl_scene!`, `FlowStep`, `DialogForm`, `RadioChoice`, `dialog!`, `text![]`, `t!`/`t_plural!`, and `conversation()` |
| [Router & Commands](router.md) | Declaration-order routing, `&`/`\|`/`!` matchers, `BotCommands`, automatic `@bot` filtering, static `allowed_updates`, `setMyCommands` sync, middleware, and `RoleChecker` |
| [Client & Transports](client.md) | Standalone `Execute<R>`, `reqwest` async, `ureq` sync, `!Send` local, custom transports, `TelegramEnvironment::Test`, `ClientDefaults`, transformers, retries, files/albums/downloads, `RequestQueue`, broadcasts, and multi-bot |
| [Replies, Formatting & Streaming](replies.md) | `Ctx` lazy helpers, `text![]` / `StyledText`, HTML/MarkdownV2 round-tripping, `RichMessage`, `stream_draft` & `stream_text`, keyboards, `CallbackData`, auto callback answering, albums, and typing indicators |
| [Short Waits & Scenes](scenes.md) | Nonblocking `WaitHandle` continuations, `telegram_wait_bypass`, pure `scene!`, and async `#[derive(Scene)]` + `impl_scene!` |
| [Persistent Flows](flows.md) | `#[derive(FlowStep)]`, `Flow::builder`, `FlowEngine`, `FlowRegistry`, versioned persistence, dual deadlines, subflows, fork/join, and `DurableFlowDriver` |
| [Live-Message Dialogs](dialogs.md) | Single-message UIs (`dialog!`, `#[derive(DialogForm)]`, `#[derive(RadioChoice)]`), `ShowMode`, 9 managed widgets, `@<rev>` fencing, nested subdialogs, and graph export |
| [Dependency Injection & Permissions](dependency-injection.md) | `Provides<T>` + `Res<T>`, `State<S>`, `TurnScope`, `!Sync` `Grant<T>` capability proofs, and `.authorize(check, on_deny)` |
| [Storage, Sessions & Schedules](storage.md) | `KeyValueStore`, `VersionedSessionStore`, `SharedStore`, SQLite WAL, PostgreSQL 17, Redis/Valkey, two-transaction `DurableHost`, schedules, and event-sourced compaction |
| [Telegram Ecosystem & Intake](telegram-guide.md) | Deep links, inline mode, Telegram Stars & fiat payments, paid media, `relega-i18n`, `relega-telegram-webapp`, Business connections, metrics, and polling/webhook `AckBoundary` |

## Discord API v10 & Omni-Channel

| Guide | Covers |
| --- | --- |
| [Discord API v10 Stack](discord-guide.md) | 552 OpenAPI 3.1.0 models & 250 REST requests, Sans-I/O rate limiter, Gateway v10 sharding (`zlib`/`zstd`), bounded cache, Axum Ed25519 Interactions, Voice v8 + DAVE E2EE + Lavalink v4, Activities OAuth2/PKCE, and Cluster Discord |
| [Discord Compile-Time DSLs](discord-dsl.md) | `SlashCommands`, `SlashChoice`, `ContextCommands`, `CustomId`, `DiscordModal`, `ui!`, `embed!`, `md!`, `discord_dialog!`, auto-defer 3s watchdog, static intent inference, and `discord_conversation()` |
| [Omni-Channel Shared Actors](omni-channel.md) | `relega-omni`, `#[derive(OmniCommands)]`, `omni_dialog!`, `OmniScreen`/`OmniForm`/`OmniRichText`, per-channel `ChannelOptions`, atomic `/link <code>` account linking, and `omni_conversation()` |

## Testing, deployment & beyond Telegram

| Guide | Covers |
| --- | --- |
| [Testing](testing.md) | Layered test tiers, offline `conversation()`, `stateful_telegram()`, `DialogDriver` + `insta` snapshots, concurrent key-owner rig, OS crash matrices, and Docker backend suites |
| [Deployment & Operations](operations.md) | Polling vs. Axum webhooks, reverse-proxy TLS, secret verification, Telegram CIDR filtering, `/healthz`, graceful drain, Prometheus metrics, and Grafana |
| [Portable Agents (No Telegram)](portable-agents.md) | Local WebSocket agents (`relega-webchat`), custom event types (`relega-core` + `relega-tokio`), shared cross-channel scenes, and pure aggregates (`relega-room`) |
| [Architecture](architecture.md) | Layer boundaries, actor execution, channel adapters, durable turns, Sans-I/O cluster split, and workspace dependency topology |
| [Messaging, Delivery & Recovery](messaging.md) | Operation contracts (`Tell`/`Ask`/`Query`/`Publish`/`Subscribe`/`Signal`/`Schedule`), identity scopes, delivery policies, and `Unknown` outbox reconciliation |
| [Distributed Clusters](cluster.md) | Sans-I/O Paxos core (`relega-cluster`), live TCP+mTLS voters (`relega-cluster-net`), `DiskReplicaStore`, SWIM/HRW, live handoff, Joint Consensus, and [TLA+ specs](../specs/tla/README.md) |
| [Embedded & ESP32](esp32.md) | `#![no_std]` + `alloc` architecture, Standalone/Edge/Remote roles, `FlashStore` + canonical CBOR + MQTT 5 (`relega-device`), and ESP32-C3/C6/Xtensa toolchains |

## Migrations, reference & internals

| Document | Covers |
| --- | --- |
| [Migrating from `teloxide`](migration-from-teloxide.md) · [from `aiogram` v3](migration-from-aiogram.md) · [from Telega](migration-from-telega.md) | Side-by-side concept mappings and idiomatic Rust translations |
| [Rust Telegram Bot Libraries](rust-telegram-bots.md) | Survey of 38 Rust bot crates across Bot API cadence, load/failure behavior, and trade-offs |
| [Development & Workspace Layout](dx.md) | `cargo relega` command reference, full workspace crate table, crate dependency boundaries, and quality gates |
| [Process Diagrams (D2 & TLA+)](diagrams/README.md) · [Interactive Atlas](atlas/index.html) | Visual architecture diagrams, TLC protocol graphs, and interactive explorer |
| [Architecture Decisions (ADRs)](decisions/README.md) | Accepted ADRs, implemented design specs, and rejected alternatives |
| [LLM Coding Guide](llm-guide.md) · [`llms.txt`](../llms.txt) | Compact coding conventions and repository index for AI assistants |
