# Upgrading Unfinished Telegram & Discord Dialogs (`0.4.0 -> 0.5.0`, `B05`)

When deploying a new bot release while users have active multi-step forms, inline callbacks, or Discord custom-ID buttons in flight, follow this three-part pattern verified in CI by `crates/flow/tests/durable_flow_macro.rs::b05_*`:

## 1. Checked-In Compatibility Fixtures in CI

- Telegram `0.4.0` unfinished dialog + callback fixture: `docs/architecture/fixtures/tg-dialog-v04.json`
- Discord `0.4.0` unfinished durable dialog + custom-ID fixture: `docs/architecture/fixtures/discord-dialog-v04.json`

Both fixtures live in Git and run on every CI build so serialization regressions are caught before release.

## 2. Explicit State Migration (`v1 -> v2`)

- **Flow / Dialog `SessionCodec` (`relega-storage`)**: Bump `CURRENT_VERSION` to `2` and handle `1 => ...` inside `decode_version(version, raw)` (supplying explicit defaults for newly added fields). Versions `> CURRENT_VERSION` automatically fail closed with `CodecError::UnsupportedFutureVersion`.
- **`durable_flow!` / `#[durable_dialog]` (`relega-flow`)**: Declare `version = 2, migrate = migrate_v1_to_v2` on the durable machine so persisted `v1` `DurableExecutionEnvelope` snapshots upgrade cleanly on the next user input while preserving step journals and avoiding duplicate external side effects.

## 3. Versioned Callbacks / Custom IDs & Safe Refusal Without Double Execution

- Prefix button payloads with an explicit schema tag (`ord:v1:...` on Telegram, `tkt:v1:...@<rev>` on Discord).
- Route any unrecognized or unsupported button version (`ord:v99:...`, `tkt:v99:...`) to a read-only safe upgrade prompt (`"Please run /start / reopen the command to refresh"`) **before** invoking any domain mutation or external effect.
- Pair compatible button handlers with receipt/operation-key deduplication so duplicate clicks never execute twice.
