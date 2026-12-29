# relega-omni

Omni-Channel shared actor layer for Relega: write **one** bot (`OmniBot`), command enum (`#[derive(OmniCommands)]`), typed form (`#[derive(OmniForm)]`), and state-machine dialog (`omni_dialog!`), then run it simultaneously across **Telegram**, **Discord**, and **Web** over any `relega-storage::KeyValueStore`.

## Highlights

- **Unified State-Machine DSL (`omni_dialog!` + `OmniBot`)**: declare `window`s with dynamic `view`, `back` history stack, `@<rev>` stale-button fencing (with toast + live refresh), typed payload actions, `on text`, and typed `on form` handlers once for every channel.
- **Typed Portable Forms (`#[derive(OmniForm)]`)**: compile one Rust struct (compile-time checked `<= 5` fields) into Discord Modals V2 (`TextInput` + `StringSelect`), Web HTML modal schemas (`<input>`, `<textarea>`, `<select>`), and an automatic Telegram step-by-step runner with inline `Select` buttons, `Skip`, `Cancel`, and per-field validation.
- **Cross-Channel Account Linking (`IdentityLinker<S>`) & Live Sync**: atomic single-use `/link <code>` tokens bind Telegram, Discord, and Web onto one `OmniKey::LinkedAccount`; per-key turn serialization prevents races, and built-in pub/sub pushes Telegram/Discord updates live to connected WebSocket browsers.
- **First-Class `relega-i18n` (`feature = "i18n"`)**: `ctx.t(...)`, automatic locale resolution (saved `/lang` -> peer locale -> default), localized framework prompts/buttons, Telegram per-locale `setMyCommands`, and Discord `description_localizations`.
- **Opt-In Live Runners & Feature Isolation**:
  - Core features stay lean: `telegram`, `discord`, `web`, `i18n`, `all-channels`.
  - Opt-in live runners: `telegram-runner` (Long Polling + edit-in-place), `discord-runner` (Gateway with zero privileged intents by default + Components V2 / Modals V2 + 3s auto-defer), `web-axum` (reusable Axum WebSocket + HTTP router), `all-runners`.
