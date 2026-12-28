# Omni-Channel Relega Example (`relega-omnichannel-example`)

Demonstrates Relega's core multi-channel promise: **write ONE stateful actor (`SupportDeskActor`), ONE command enum (`#[derive(OmniCommands)]`), and ONE interactive dialog (`omni_dialog!`)**, then serve it simultaneously on:

- **Telegram** (HTML + `InlineKeyboardMarkup` + per-channel silent notification overrides)
- **Discord** (Components V2 `Container` + Modals V2 + ephemeral overrides)
- **Web** (Axum HTTP/JSON API + interactive status route)

All three adapters share a single durable **`SqliteStore`** (`relega-sqlite`) and built-in cryptographic one-time `/link <code>` account linking so a user can open a ticket on Telegram, click **Escalate** in Discord Components V2, and resolve it live in the Web dashboard without losing state.
