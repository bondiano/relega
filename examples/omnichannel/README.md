# Omni-Channel Relega Example (`relega-omnichannel-example`)

Demonstrates writing **one** bilingual (RU/EN) `SupportDesk` bot with `#[derive(OmniCommands)]`, `#[derive(OmniForm)]`, `omni_dialog!`, `OmniBot`, and `relega-i18n`, then running it simultaneously on:

- **Web** (embedded single-page chat UI + live WebSocket + HTTP JSON over Axum — runs immediately with zero tokens)
- **Telegram** (Long Polling, localized `setMyCommands`, edit-in-place inline keyboards, automatic 3-step `CreateTicketForm` with inline priority buttons, Skip, Cancel, and silent notification overrides)
- **Discord** (Gateway with zero privileged intents by default, localized `sync_commands`, Components V2 containers with priority accent colors, Modals V2 `TextInput` + `StringSelect`, `UPDATE_MESSAGE` edit-in-place, and ephemeral replies)

All three channels share a single SQLite database (`relega-sqlite`), per-key turn serialization, atomic `/link <code>` cross-channel handoff, `/lang [en|ru]` switching, and real-time WebSocket screen sync whenever Telegram, Discord, or another browser tab updates the same linked account.

## Run locally

Web UI works immediately without external tokens:

```bash
cargo run --locked -p relega-omnichannel-example
# Open http://127.0.0.1:8088/
```

To enable live Telegram and/or Discord alongside the Web UI on the same SQLite store:

```bash
TELEGRAM_BOT_TOKEN=... \
DISCORD_BOT_TOKEN=... \
DISCORD_GUILD_ID=... \
cargo run --locked -p relega-omnichannel-example
```

Optional environment variables:
- `OMNI_DB_PATH` — SQLite path (default: `omnichannel.db`)
- `OMNI_BIND_ADDR` — Web bind address (default: `127.0.0.1:8088`)
- `DISCORD_GUILD_ID` — Guild ID for instant slash-command registration (otherwise synced globally)
- `DISCORD_MESSAGE_CONTENT=1` — Opt in to Discord's privileged `MESSAGE_CONTENT` intent for plain-text ticket comments in public guild channels (DMs and Modals V2 work without it)

## Verify offline

```bash
cargo test --locked -p relega-omnichannel-example
```
