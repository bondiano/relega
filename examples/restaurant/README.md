# Bella Vista Restaurant Example (`D4` / `D5` / `E3` / `T3`)

Full M4 live-message dialog example ported from Telega's `06-restaurant-booking`
and hardened with Relega's `S3` operational-key commits, `S7` durable outbox,
`MSG5` confirm-vs-timeout races, mandatory `@<rev>` callback revision guards,
and `relega-i18n` TOML catalogs.

## What is included

- **Guest registration dialog** (`src/dialogs.rs`): `D4` live-message wizard
  (`name -> phone -> email -> confirm`) with localized validation banners and
  `S3` `OperationLedger` profile commit before `DialogAction::done`, isolated
  per user in shared chats.
- **Live-DB menu dialog** (`src/dialogs.rs`, `src/menu.rs`): `Window::with_data`
  category and dish views with localized plural item counts and live `paged_select`;
  deleting a dish between renders shows a localized explanation on refresh and removes
  the deleted dish when returning to the category list.
- **Table booking dialog** (`src/dialogs.rs`, `src/db.rs`): validated date,
  12 evening time slots (`17:00..22:30`) paged 6 per page via `paged_select`,
  `counter` guest count (`1..=12`), `radio` seating zone, `multiselect` extras
  (including clearing all extras), dining-hall `photo` media transition
  (`text <-> media`), embedded reusable `delivery_address` subdialog
  (`city -> street`), `/cancel` command wiring, and `confirm` committing under a
  unique per-booking `S3` operational key before `DialogAction::done`.
- **Bilingual RU/EN localization** (`locales/en.toml`, `locales/ru.toml`,
  `src/i18n.rs`, `src/dialogs.rs`): loaded via `relega_i18n::Catalog`, driving copy,
  errors, widget labels, stale-button replies, Russian plurals, and live `/lang`
  switching via `switch_language` (`SetMyCommands` + persisted locale + in-place
  dialog refresh).
- **M4 Acceptance, Snapshots & Crash Matrix**
  (`tests/restaurant_m4_acceptance.rs`): all 8 steps of
  [`parity.md#restaurant`](../../docs/roadmap/parity.md#restaurant) against
  SQLite with `ManualClock`, real OS child-process `abort()` crash boundaries
  (mid-`delivery_address` subdialog crash, `BeforeDomainCommit`,
  `AfterDomainCommitBeforeFormDelete`, `AfterFormDeleteBeforeNotify`, `S7` lost
  notification `Unknown`, and `MSG5` confirm-vs-timeout race with new-wait
  non-interference), plus all 8 `insta` UI and connected Mermaid graph snapshots.

## Running

```sh
cargo run -p relega-restaurant
cargo test -p relega-restaurant
```
