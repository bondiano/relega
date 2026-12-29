# Relega Group Bot

[Project](../../README.md) · [Examples](../README.md) · [Telegram Guide](https://bondiano.github.io/relega/docs/telegram-guide/) · [Storage & Scheduling](https://bondiano.github.io/relega/docs/storage/)

Telegram group bot demonstrating three isolated persistence scopes, versioned session migration, typed slash commands with scoped menus, and crash-safe background reminders sharing one file-backed SQLite store (`WAL`, verified `PRAGMA synchronous=FULL`).

## Architecture and Modules

- **Bot library (`src/lib.rs`):**
  - **Personal session (`VersionedSessionStore`, `GroupSessionCodec` v1):** Tracks non-command messages sent per `(chat_id, user_id)` session key, transparently migrating legacy unversioned `v0` JSON payloads to `v1` while rejecting unknown future schema versions without overwriting stored bytes.
  - **Group counter (`SharedStore`, `StoreKey::Chat(chat_id)`):** Counts messages across all members of one group via atomic compare-and-swap (CAS) updates.
  - **Global counter (`SharedStore`, `StoreKey::Global("messages")`):** Counts messages across every chat handled by the bot.
  - **Persisted reminders (`KvScheduleStore` + `KvScheduleBackend` + `relega_tokio::Scheduler`):** Handles `/remind <minutes> <what>` by upserting a one-shot job keyed by `reminder:{chat_id}:{user_id}`.
  - **Typed commands & scoped menus (`GroupCommand`, `group_command_sync_config`):** `#[derive(BotCommands)]` parses `/stats` and `/remind <minutes> <what>`; `AllPrivateChats` advertises `/remind` and `/stats`, while `AllGroupChats` advertises `/stats`.
- **Offline binary (`src/main.rs`):** Minimal entry point printing the configured store key, handler name, and a sample parsed reminder without connecting to Telegram.
- **Integration suite (`tests/group_bot.rs`):** Drives the full bot and SQLite store through `Registry::keyed_with_loader`, real OS child-process restarts, and concurrent two-worker scheduler contention.

## Guarantees and Failure Boundaries

- **Read-only commands:** `/stats` reads personal, group, and global counters without incrementing any counter.
- **Restart survival and replacement by ID:** Scheduling `/remind` twice for the same `(chat_id, user_id)` replaces the pending job under the same schedule ID; after an OS process restart, only the latest reminder fires once when due.
- **Multi-worker CAS claim:** Two independent `Scheduler` workers sharing one SQLite database race `claim_due` using generation + due-time CAS; strictly one worker claims and delivers each reminder.
- **Schema safety:** Decoding a record stamped with a newer unsupported version returns `SessionError::Codec` and leaves the raw SQLite bytes intact.

## Run and Test

```sh
cargo test --locked -p relega-group
cargo run --locked -p relega-group
```
