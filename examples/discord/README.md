# Relega Discord Adapter

[Project](../../README.md) · [Examples](../README.md) · [Architecture](https://bondiano.github.io/relega/docs/architecture/) · [Messaging & Recovery](https://bondiano.github.io/relega/docs/messaging/#recovery) · [Storage](https://bondiano.github.io/relega/docs/storage/)

Standalone Discord Gateway and REST adapter running the exact [`Profile::step`](../shared/profile.rs) registration scene shared with Telegram ([`tests/scenes.rs`](../../tests/scenes.rs)) and WebSocket ([`examples/webchat`](../webchat/README.md)), with zero Telegram dependencies.

## Architecture and Modules

- **Dependency isolation:** Default build depends only on `relega-core` (`--no-default-features`), `relega-tokio` (`--no-default-features`), and Relega's native `relega-discord*` crates (zero Telegram, zero `twilight`). `cargo relega graph` verifies that the Discord target excludes Telegram crates, `twilight-*`, `relega-sqlite`, `relega-storage`, and `rusqlite` unless `--features durable` is enabled.
- **Event mapping (`src/events.rs`):** Translates `MESSAGE_CREATE` and `INTERACTION_CREATE` (slash commands `/name` and `/cancel`, confirmation buttons `Yes` and `No`) into `DiscordEvent`. Drops bot-authored events to prevent self-loops. Passes pure text to `Profile::step` while keeping `ReplyTarget` (`ChannelMessage`, `InteractionCallback`, `ComponentUpdate`) inside the adapter.
- **Session key namespaces (`src/key.rs`):**
  - Default guild mode (`PerMember`): `(guild_id, channel_id, user_id)` — isolates each member's registration form inside shared channels.
  - Direct messages: distinct `(channel_id, user_id)` namespace that never collides with guild keys.
  - Opt-in shared mode (`SharedChannel`): `(guild_id, channel_id)` — multiple members advance one shared form.
- **Live actor host (`src/adapter.rs`):** Runs `Profile::step` inside `relega_tokio::Registry::keyed`. Dropping and recreating a `GatewayConnection` simulates a Discord Gateway reconnect without losing active actor state.
- **Outbound delivery (`src/sender.rs`):** `DiscordSender` abstraction backed by `NativeDiscordSender` (`relega-discord-reqwest` + `relega-discord-client`), classifying transport timeouts/resets as ambiguous (`SendError::ResponseLost`), rate limits and 5xx responses as `SendError::Retryable`, and 4xx rejections as `SendError::Permanent`.
- **Optional durable mode (`--features durable`, `src/durable.rs`):** SQLite-backed `DurableDiscordAdapter` using `SqliteDurableHost`. Separates durable command receipts from outbound Discord delivery effects.

## Guarantees and Failure Boundaries

- **Idempotent event replay (durable mode):** Replaying an original Discord event ID after a Gateway reconnect or process restart returns the recorded command outcome without running a second scene turn or sending a second reply. Replaying the same event ID with different input or target returns `AdapterError::Conflict`.
- **Ambiguous outbound sends (durable mode):** Discord sends are non-idempotent (`idempotent: false`). If the HTTP response drops after Discord accepts a request, the committed command receipt stays `Committed`, the outbox record transitions to `EffectStatus::Unknown`, and subsequent deliveries return `DeliveryReport::BlockedByUnknown` until explicit authorized reconciliation via `DurableDiscordAdapter::reconcile_unknown`.
- **Live mode boundary:** Without `--features durable`, actor state lives in RAM and is discarded on process exit; Gateway reconnects preserve live actors while the process stays up.

## Running Offline Tests

```sh
# Default build (zero Telegram, zero SQLite)
cargo test --locked -p relega-discord-example

# Durable SQLite outbox and replay tests
cargo test --locked -p relega-discord-example --features durable

# Verify crate dependency boundaries
cargo relega graph
```

## Running the Live Bot

```sh
# Live in-memory actors (zero SQLite)
DISCORD_BOT_TOKEN="Bot ..." cargo run --locked -p relega-discord-example

# Durable SQLite mode
DISCORD_BOT_TOKEN="Bot ..." RELEGA_DISCORD_DB=/tmp/discord.sqlite \
  cargo run --locked -p relega-discord-example --features durable
```

Optional environment variables:
- `DISCORD_SESSION_MODE=per-member|shared-channel` (default: `per-member`)
- `RELEGA_DISCORD_DB=/path/to/discord.sqlite` (requires `--features durable`)

## Live Smoke Test

Run the opt-in live smoke test against a real bot token and test channel to verify REST credentials and message delivery end to end:

```sh
DISCORD_BOT_TOKEN="Bot ..." DISCORD_TEST_CHANNEL_ID=123456789012345678 \
  cargo test --locked -p relega-discord-example -- --ignored live_discord_smoke
```
