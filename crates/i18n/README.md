# `relega-i18n`

Transport-agnostic localization crate (`E3`) for Relega.

- Loads dictionaries from memory, JSON, TOML, or a directory of `.toml`/`.json` files with clear file-path and key collision diagnostics.
- Directory loaders (`load_dir`, `load_toml_dir`, `load_json_dir`) are atomic on error (staging every file before mutating the catalog) and validate symlinks safely (rejecting broken symlinks and symlinks resolving outside the locale directory).
- Canonicalizes locale tags to BCP-47 form consistently across storage, lookup, fallback chains, and plural rules (for example `en_US` / `EN-us` -> `en-US`, `RU-RU` -> `ru-RU`).
- Resolves active locales via `session override -> incoming language_code -> default locale`.
- Walks cycle-safe fallback chains: `exact locale -> base language -> configured fallbacks -> default locale -> raw key`.
- Supports single-pass `{placeholder}` interpolation (preserving literal/nested `{` characters) and candidate-locale East Slavic (`ru`/`uk`/`be`) + English pluralization (`<key>.<category>` then `<key>.other` per fallback locale, with automatic `{count}` binding overridden by any explicit caller `"count"` argument).
- Attaches per-turn locale state to `relega_core::scope::TurnScope` with zero leakage between updates.
- Optional `telegram` feature adds `user_language_code(&Update)`, `resolve_telegram_locale`, and `SetMyCommands` translation builders without coupling core catalogs to Telegram. Because Telegram's `setMyCommands` endpoint only accepts an omitted `language_code` or a two-letter lowercase ISO 639-1 code (`"en"`, `"ru"`, etc.) and rejects regional/extended tags like `"en-US"` with HTTP 400, `build_set_my_commands` emits the default unscoped request followed only by valid two-letter ISO 639-1 locales and skips non-ISO-639-1 tags.
