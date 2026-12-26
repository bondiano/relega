# Restaurant Registration & Booking Example (`D2`)

First persistent `Flow` example for Relega (`D2`), structured after Telega's
`06-restaurant-booking` so `D4` dialogs and `D5` widgets can build directly on
the same domain database, menu catalog, and RU/EN localization layer.

## What is included in `D2`

- **Guest registration flow** (`src/flows.rs`): validated name, phone, and email
  steps with localized RU/EN hints, attempt counters, and a `confirm` step that
  commits the guest profile under a unique `S3` operational key before returning
  completion.
- **Table booking confirmation flow** (`src/flows.rs`, `src/db.rs`): date, time,
  guest count (`1..=12`), zone, and `confirm` with `S3` `OperationLedger` domain
  commit before form deletion, plus `MSG5` `DurableFlowDriver` confirm-vs-timeout
  race handling.
- **Menu catalog & RU/EN localization stubs** (`src/menu.rs`, `src/i18n.rs`):
  category/dish navigation, missing-dish handling after catalog updates, and
  bilingual message lookup ready for `D4`/`D5`/`E3`.
- **Crash-matrix verification** (`tests/restaurant_d2_crash_matrix.rs`): real
  SQLite persistence with `ManualClock` and OS child-process `abort()` checks
  for every `AC-D2.6` and `AC-D2.7` boundary.

## Running

```sh
cargo run -p relega-restaurant
cargo test -p relega-restaurant
```
