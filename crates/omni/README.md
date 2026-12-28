# relega-omni

Omni-Channel shared actor layer for Relega: write **one** stateful actor, command enum (`#[derive(OmniCommands)]`), or dialog (`omni_dialog!`) and run it simultaneously across **Telegram**, **Discord**, and **Web**, with optional per-channel overrides (`ChannelOptions`) and native escape hatches (`as_telegram()`, `as_discord()`, `as_web()`).

## Highlights

- **Cross-Channel Account Linking (`IdentityLinker<S>`)**: atomic, single-use `/link <code>` tokens backed by `relega-storage::KeyValueStore` (`get_versioned` + `compare_and_delete`) bind a user's Telegram, Discord, and Web identities onto one `OmniKey::LinkedAccount`, sharing the exact same actor state seamlessly across platforms.
- **Portable UI (`OmniRichText`, `OmniScreen`, `OmniForm`)**: compiles one screen/form into Telegram HTML + `InlineKeyboardMarkup`, Discord Components V2 `Container` + Modals V2, and Web JSON frames.
- **Per-Channel Extra Settings (`ChannelOptions`)**: attach `.telegram(...)`, `.discord(...)`, and `.web(...)` options (ephemeral replies, accent colors, silent notifications, Web toast tags) without branching your business logic.
- **Strict Feature Isolation**: `telegram`, `discord`, and `web` are independent opt-in features — never pay for channels you do not enable.
