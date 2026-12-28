# Example 08 — Relega Group Bot (`S1` + `S2` + `S4`)

[Project](../../README.md) · [Roadmap M3](../../docs/roadmap/releases.md#m3) · [Storage S1–S4](../../docs/roadmap/storage.md)

Demonstrates three distinct persistence scopes and background reminders sharing one file-backed SQLite database (`WAL`, verified `PRAGMA synchronous=FULL`):

- **Personal session (`VersionedSessionStore`, v1 with v0 migration):** per `(chat_id, user_id)` count of messages sent by that user in that chat.
- **Group counter (`SharedStore`, `StoreKey::Chat(chat_id)`):** shared across every member of the same group via atomic CAS updates.
- **Global counter (`SharedStore`, `StoreKey::Global("messages")`):** shared across all chats handled by the bot.
- **Persisted `/remind <minutes> <what>` jobs (`KvScheduleStore` + `relega-tokio::Scheduler`):** survives OS process restarts, replaces an existing reminder for the same `(chat_id, user_id)` by ID, and uses atomic CAS claiming so two competing workers never fire the same reminder twice.
- **Scoped command menus (`CommandSyncConfig`):** `AllPrivateChats` exposes `/remind` and `/stats`, while `AllGroupChats` exposes `/stats`.

## Verification

```sh
cargo test --locked -p relega-group
cargo run --locked -p relega-group
```
