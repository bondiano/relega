# Bella Vista Restaurant Bot

[Project](../../README.md) · [Examples](../README.md) · [Telegram Guide](https://bondiano.github.io/relega/docs/telegram-guide/) · [Storage](https://bondiano.github.io/relega/docs/storage/) · [Testing](https://bondiano.github.io/relega/docs/testing/)

Full-featured Telegram live-message dialog bot built with Relega's `dialog!` DSL, `#[derive(DialogForm)]`, `#[derive(RadioChoice)]`, `DialogEnv`, `relega-i18n` TOML catalogs, SQLite operational-key commits, durable outbox tracking, and `insta` frame and graph snapshots.

## Architecture and Modules

- **Guest registration dialog (`src/dialogs.rs` — `registration_dialog`):** `#[derive(DialogForm)]` wizard (`Registration`: `name -> phone -> email -> confirm`) with compile-time 64-byte callback budget checks, typestate confirm wiring, non-`Option` validated state, localized validation banners, built-in `Back` navigation, and idempotent `OperationLedger` profile commit before `Done`. State and profiles are isolated per `(bot_key, session_key)` in shared chats.
- **Live-DB menu dialog (`src/dialogs.rs`, `src/menu.rs` — `menu_dialog`):** Typed `dialog!` with generated `MenuStep`, `ActionArg` (`CategoryId`) buttons, live catalog loaders, localized plural item counts, and `paged_select`. Deleting a dish from `MenuCatalog` between renders displays a localized missing-dish notice on refresh and removes that dish when returning to the category list.
- **Table booking dialog (`src/dialogs.rs`, `src/db.rs` — `booking_dialog`):** Typed `dialog!` with generated `BookStep`, scoped `Nav`/`WindowUi`, ISO date validation, 12 evening time slots (`17:00..22:30`) paged 6 per page via `paged_select`, guest `counter` (`1..=12`), `#[derive(RadioChoice)]` seating `radio` (`Zone`), `multiselect` extras (including clearing all extras), dining-hall `photo` media transition (`text <-> media`), embedded reusable `#[derive(DialogForm)]` `Address` subdialog (`city -> street` with compile-time `assert_sub_fits` budget check), `/cancel` handling, and idempotent confirmation commit before `Nav::done()`.
- **Domain repository (`src/db.rs` — `RestaurantDb`):** Wraps `KeyValueStore` and `OperationLedger` with unique per-booking operational keys (`booking_confirm:<booking_id>`). Writes the authoritative ledger row first and lazily repairs secondary lookup indexes on read or retry after a mid-write crash.
- **Bilingual RU/EN localization (`locales/en.toml`, `locales/ru.toml`, `src/i18n.rs`):** Cheap-clone `relega_i18n::Catalog` exposed via `DialogEnv` on `RestaurantDeps`, driving copy, validation banners, widget labels, stale-button toasts, Russian plurals, startup `setMyCommands`, and live `/lang` switching (`switch_language` persists locale, updates bot commands, and calls `dialog::refresh_all`).
- **Runnable bot (`src/main.rs`, `src/inspect.rs`):** Wires `DialogApp`, `DynClient`, `DynKeyValueStore`, `#[derive(BotCommands)]` (`RestaurantCommand`), `SqliteStore`, `relega-telegram-reqwest`, `relega-tokio` polling, and an embedded `relega-inspect` server (`GuestSessionState` stage projection, route topology + live heatmap, Flight Recorder, and optional `--demo` local simulation mode).
- **Integration, snapshot, inspect, and crash suite (`tests/restaurant_booking.rs`, `tests/restaurant_inspect.rs`):** Verifies live-DB menu edits, RU/EN live switching, stale/foreign callback guards, `/cancel`, multi-booking key uniqueness, live `relega-inspect` HTTP/JSON/patch/durable endpoints, real OS child-process `abort()` crashes, confirm-vs-timeout races, lost notification responses, and all 8 `insta` frame and Mermaid graph snapshots.

## Guarantees and Failure Boundaries

- **Commit before completion:** Both registration and booking commit their `OperationLedger` entry before returning `Done`, so single-booking guarantees never depend on `on_done` running cleanly.
- **Callback revision and ownership guards:** Every inline callback carries `@<rev>` and is scoped to the owning user and active live message ID; clicks from old messages, other chat members, or closed/cancelled dialogs return a localized stale toast without mutating bookings.
- **OS crash recovery matrix:**
  - Crash mid-subdialog (`delivery_address.street`): reopening SQLite restores persisted locale, subdialog step, and parent booking fields cleanly.
  - Crash before domain commit: zero bookings and zero notifications; retrying confirm creates exactly one booking.
  - Crash after domain commit, before dialog deletion: booking is already visible in the ledger and bookings list; retrying confirm hits the operational key idempotently and closes the form with still one booking.
  - Crash after dialog deletion, before notification: booking remains committed, dialog is closed, and replayed confirm clicks return stale.
  - Lost notification response after remote send (`SqliteDurableHost`): booking receipt and domain operation remain `Committed`, while only the outbox notification enters `EffectStatus::Unknown` and blocks blind duplicate sends (`DurableError::BlockedByUnknown`).
- **Confirm-vs-timeout race:** Strict `>` timeout comparison resolves ties in favor of an active confirmation; once confirmation wins, the losing timeout produces `StaleAttempt`, and replaying the winning `command_id` returns `AlreadyCompleted` without disturbing a subsequent booking dialog on the same address.

## Run and Test

```sh
# Offline integration, snapshot, and crash-matrix tests
cargo test --locked -p relega-restaurant

# Live Telegram polling bot + embedded `relega-inspect` on 127.0.0.1:9091
# (optional: RESTAURANT_DB=bella-vista.sqlite, INSPECT_ADDR=127.0.0.1:9091|off,
#  INSPECT_UDS=/tmp/bella-vista.sock, INSPECT_TOKEN=..., INSPECT_ALLOW_MUTATIONS=1)
BOT_TOKEN=<your_bot_token> cargo run --locked -p relega-restaurant

# Local Telegram-free demo mode (real dialogs + SQLite + durable host + InspectHost)
cargo run --locked -p relega-restaurant -- --demo

# Attach the interactive MVU TUI observer in another terminal
cargo relega inspect --url http://127.0.0.1:9091
```
