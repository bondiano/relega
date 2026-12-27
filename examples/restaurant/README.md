# Bella Vista Restaurant Example (`D4` / `D5` / `E3` / `T3`)

Full M4 live-message dialog example ported from Telega's `06-restaurant-booking`
and hardened with Relega's `S3` operational-key commits, `S7` durable outbox,
`MSG5` confirm-vs-timeout races, mandatory `@<rev>` callback revision guards,
`relega-i18n` TOML catalogs, `DialogEnv`, `#[derive(DialogForm)]`,
`#[derive(RadioChoice)]`, and the compile-time-verified `dialog!` DSL.

## What is included

- **Guest registration dialog** (`src/dialogs.rs`): `#[derive(DialogForm)]`
  wizard (`Registration`: `name -> phone -> email -> confirm`) with compile-time
  64-byte budget checks, typestate confirm wiring, non-`Option` validated state,
  automatic localized validation banners, built-in `Back` navigation, and `S3`
  `OperationLedger` profile commit before completion, isolated per user in
  shared chats.
- **Live-DB menu dialog** (`src/dialogs.rs`, `src/menu.rs`): typed `dialog!`
  with generated `MenuStep`, typed `ActionArg` (`CategoryId`) buttons, `load`
  live DB loaders, localized plural item counts, and `paged_select` (`items_ctx`
  + `bind: state.dish_id`); deleting a dish between renders shows a localized
  explanation on refresh and removes the deleted dish when returning to the
  category list.
- **Table booking dialog** (`src/dialogs.rs`, `src/db.rs`): typed `dialog!`
  with generated `BookStep`, scoped `Nav`/`WindowUi`, validated date prompt,
  12 evening time slots (`17:00..22:30`) paged 6 per page via bound
  `paged_select`, bound `counter` guest count (`1..=12`), `#[derive(RadioChoice)]`
  `radio` seating zone (`Zone`), bound `multiselect` extras (including clearing
  all extras), dining-hall `photo` media transition (`text <-> media`), embedded
  reusable `#[derive(DialogForm)]` `Address` subdialog (`city -> street`,
  compile-time `assert_sub_fits` budget check), `/cancel` command wiring, and
  `confirm` committing under a unique per-booking `S3` operational key before
  `Nav::done()`.
- **Bilingual RU/EN localization** (`locales/en.toml`, `locales/ru.toml`,
  `src/i18n.rs`, `src/dialogs.rs`): cheap-clone `relega_i18n::Catalog` provided
  once via `DialogEnv` on `RestaurantDeps`, driving copy, errors, widget labels,
  stale-button replies, Russian plurals, and live `/lang` switching via
  `switch_language` (`SetMyCommands` + persisted locale + `dialog::refresh_all`).
- **Runnable SQLite + Polling bot** (`src/main.rs`): wired via `DialogApp`,
  `DynClient`, `DynKeyValueStore`, unified `#[derive(BotCommands)]` dispatch
  (`RestaurantCommand`), `SqliteStore`, `relega-reqwest`, and `relega-tokio`
  with no custom mock transport or generic `where` boilerplate.
- **M4 Acceptance, Snapshots & Crash Matrix**
  (`tests/restaurant_m4_acceptance.rs`): all 8 steps of
  [`parity.md#restaurant`](../../docs/roadmap/parity.md#restaurant) against
  SQLite with `ManualClock`, real OS child-process `abort()` crash boundaries,
  plus all 8 `insta` UI and connected Mermaid graph snapshots.

## Running

```sh
BOT_TOKEN=<your_bot_token> cargo run -p relega-restaurant
cargo test -p relega-restaurant
```
