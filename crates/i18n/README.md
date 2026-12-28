# `relega-i18n`

[Project](../../README.md) · [Telegram Guide](../../docs/telegram-guide.md) · [Architecture](../../docs/architecture.md)

Transport-agnostic localization catalogs, fallback chains, pluralization, per-turn [`TurnScope`](../core/src/scope.rs) bindings, and optional Telegram command/locale helpers for Relega.

## Capabilities & guarantees

- **Multiple loaders with diagnostics:** loads flat or nested dictionaries from memory (`add_locale` / `merge_locale`), JSON (`add_json` / `add_json_file`), TOML (`add_toml` / `add_toml_file`), or directories (`load_dir`, `load_toml_dir`, `load_json_dir`) with file-path and key-collision reporting (`I18nError`).
- **Atomic & symlink-safe directory loading:** directory loaders stage and validate every file before mutating the catalog, rejecting broken symlinks and symlinks resolving outside the locale directory.
- **BCP-47 normalization:** canonicalizes locale tags consistently across storage, lookup, fallback chains, and plural rules (for example `en_US` / `EN-us` -> `en-US`, `RU-RU` -> `ru-RU`).
- **Deterministic resolution & cycle-safe fallbacks:** resolves active locales via `session override -> incoming language_code -> default locale`, then walks `exact locale -> base language -> configured fallbacks -> default locale -> raw key` with cycle protection.
- **Single-pass interpolation & pluralization:** supports single-pass `{placeholder}` interpolation (preserving literal/nested `{` characters) and candidate-locale East Slavic (`ru`/`uk`/`be`) + English pluralization (`<key>.<category>` then `<key>.other` per fallback locale, with automatic `{count}` binding overridden by any explicit caller `"count"` argument).
- **Compile-time key & placeholder checks (`t!` / `t_plural!`):** zero-dep procedural macros re-exported from `relega-macros` verify keys and `{placeholder}` / `{$var}` arguments against TOML, JSON, or `.ftl` locale files at compile time and emit `include_bytes!` rebuild hooks.
- **Per-user overrides & `TurnScope`:** `UserLocales` manages per-user BCP-47 overrides with snapshot/restore; `enter_scope`, `enter_scope_translator`, `leave_scope`, `current_locale`, `t_in`, and `tn_in` attach locale state strictly to `relega_core::scope::TurnScope` so consecutive updates never leak state.

## Feature flags & boundaries

- **Default (`default = []`):** zero Telegram, HTTP, Fluent, or async-runtime dependencies. Depends on `relega-core` (`std`), `relega-macros`, `serde_json`, `toml`, and `thiserror`.
- **`fluent`:** enables `FluentCatalog` and `FluentCatalogBuilder` backed by `fluent-bundle` and `unic-langid` for full CLDR plural rules and `.ftl` templates.
- **`telegram`:** enables `relega_i18n::telegram` (`user_language_code`, `resolve_telegram_locale`, `CatalogCommandLocalizer`, `build_set_my_commands`, and `build_set_my_commands_for_locale`). Because Telegram's `setMyCommands` endpoint only accepts an omitted `language_code` or a two-letter lowercase ISO 639-1 code (`"en"`, `"ru"`, etc.) and rejects regional/extended tags like `"en-US"` with HTTP 400, `build_set_my_commands` emits the default unscoped request followed only by valid two-letter ISO 639-1 locales and skips non-ISO-639-1 tags.

## Usage

```rust
use relega_i18n::Catalog;

let mut catalog = Catalog::new("en");
catalog.add_locale("en", [("guests.one", "{count} guest"), ("guests.other", "{count} guests")])?;
catalog.add_locale("ru", [("guests.one", "{count} гость"), ("guests.few", "{count} гостя"), ("guests.many", "{count} гостей")])?;

assert_eq!(catalog.translate_count("ru", "guests", 22, &[]), "22 гостя");
```

## Verification

```sh
cargo test --locked -p relega-i18n --no-default-features
cargo test --locked -p relega-i18n --features fluent
cargo test --locked -p relega-i18n --features telegram
```
