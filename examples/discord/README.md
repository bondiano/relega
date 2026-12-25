# Relega Discord Adapter (`A5`)

Standalone Discord adapter running the exact same [`Profile::step`](../shared/profile.rs) registration scene as Telegram ([`tests/scenes.rs`](../../tests/scenes.rs)) and WebSocket ([`examples/webchat`](../webchat/README.md)), with **zero Telegram dependencies**.

## Architecture

- **No Telegram or SQLite by default:** Default build depends only on `relega-core` (`--no-default-features`), `relega-tokio` (`--no-default-features`), and `twilight-{model,gateway,http}`. Enforced by `cargo relega graph` (`Build::Discord` forbids Telegram crates, `relega-sqlite`, `relega-storage`, and `rusqlite`).
- **Event mapping (`src/events.rs`):** Maps `MESSAGE_CREATE` and `INTERACTION_CREATE` (slash commands `/name`, `/cancel` and confirmation buttons `Yes`/`No`) into `DiscordEvent`, passing only pure text to `Profile::step` while keeping `ReplyTarget` (`ChannelMessage`, `InteractionCallback`, `ComponentUpdate`) inside the adapter.
- **Session key namespaces (`src/key.rs`):**
  - Default guild mode (`PerMember`): `(guild_id, channel_id, user_id)`
  - Direct messages: distinct `(channel_id, user_id)` namespace
  - Opt-in shared mode (`SharedChannel`): `(guild_id, channel_id)`
- **Durable mode (`--features durable`, `src/durable.rs`):** Optional SQLite (`S7`/`MSG2`) mode backed by `SqliteDurableHost`. Replaying an original event ID after Gateway reconnect returns the recorded command outcome without running a second turn; losing an HTTP response after remote Discord delivery leaves the outbox effect visible as `EffectStatus::Unknown` separately from the committed command receipt and blocks automatic duplicate sends until explicit authorized reconciliation.

## Running offline tests

```sh
# Default build (zero Telegram, zero SQLite)
cargo test --locked -p relega-discord

# Durable SQLite outbox / replay tests (AC-A5.4)
cargo test --locked -p relega-discord --features durable

cargo relega graph
```

## Running the live bot

```sh
# Live in-memory actors (zero SQLite)
DISCORD_BOT_TOKEN="Bot ..." cargo run --locked -p relega-discord

# Durable SQLite S7/MSG2 mode
DISCORD_BOT_TOKEN="Bot ..." RELEGA_DISCORD_DB=/tmp/discord.sqlite \
  cargo run --locked -p relega-discord --features durable
```

Optional environment variables:
- `DISCORD_SESSION_MODE=per-member|shared-channel` (default: `per-member`)
- `RELEGA_DISCORD_DB=/path/to/discord.sqlite` (requires `--features durable`)

## Live smoke test (`AC-A5.5`)

Before advertising supported live Discord entry points, run the opt-in live smoke test against a real bot token and test channel:

```sh
DISCORD_BOT_TOKEN="Bot ..." DISCORD_TEST_CHANNEL_ID=123456789012345678 \
  cargo test --locked -p relega-discord -- --ignored ac_a5_5_live_discord_smoke
```
