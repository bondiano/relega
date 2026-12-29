# relega-i18n

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Formats](https://img.shields.io/badge/formats-TOML%20%7C%20JSON%20%7C%20FTL-0f766e)](https://github.com/bondiano/relega/blob/main/crates/i18n/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Transport-agnostic localization catalogs, BCP-47 fallback chains, East Slavic/English & Fluent CLDR pluralization, per-turn [`TurnScope`](https://github.com/bondiano/relega/blob/main/crates/core/src/scope.rs) bindings, and compile-time-checked `t!` / `t_plural!` macros.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/i18n.png" alt="relega-i18n — cosmic electrical relay coil projecting a glowing faceted crystal globe encircled by cyan-magenta orbital waves" width="220" />
  <br />
  <sub><em><code>relega-i18n</code> — compile-time checked localization catalogs, BCP-47 fallback chains, and Fluent support.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-i18n">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#resolution--safety-guarantees">Resolution &amp; safety</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="https://github.com/bondiano/relega/blob/main/README.md">Workspace</a>
</p>

## Why relega-i18n?

String-key localization breaks silently in production: a typo in a message key renders raw identifiers to users, a missing `{name}` placeholder slips past tests, regional locale tags (`en-US`) trigger HTTP 400 from Telegram's `setMyCommands`, or per-request locale globals leak across concurrent users.

`relega-i18n` eliminates those bugs at compile time and runtime:

- **Compile-time key & placeholder verification (`t!` / `t_plural!`).** Re-exported from [`relega-macros`](https://github.com/bondiano/relega/blob/main/crates/macros/README.md), both macros parse `.toml`, `.json`, and `.ftl` locale files at compile time, verify every key and `{placeholder}` / `{$var}`, and emit `include_bytes!` rebuild hooks.
- **Deterministic, cycle-safe BCP-47 fallback chains.** Canonicalizes tags (`en_US` -> `en-US`, `zh_hans_cn` -> `zh-Hans-CN`) and walks `session override -> incoming language_code -> default locale`, then `exact -> base language -> configured fallbacks -> default -> raw key`.
- **Atomic, symlink-safe directory loading.** `load_dir` / `load_toml_dir` / `load_json_dir` stage and validate all files before mutating the catalog, reporting exact file paths, duplicate normalized locales (`LocaleCollision`), key collisions (`KeyCollision`), and rejecting broken or escaping symlinks.
- **Zero-leak per-turn `TurnScope` & strict Telegram ISO 639-1 sync.** Attaches active locale state to `TurnScope` so consecutive updates never bleed across turns, and filters `setMyCommands` to valid two-letter lowercase ISO 639-1 codes.

Use `relega-i18n` directly (zero Telegram deps by default) or via the [`relega`](https://github.com/bondiano/relega/blob/main/README.md) facade (`features = ["i18n"]` or `["fluent"]`).

## It provides

- **Multi-format CoW `Catalog`** ([`src/lib.rs`](https://github.com/bondiano/relega/blob/main/crates/i18n/src/lib.rs)) — `add_locale`, `merge_locale`, `add_json` / `add_json_file`, `add_toml` / `add_toml_file`, `load_dir` / `load_toml_dir` / `load_json_dir`, `with_fallback`, `translate`, `translate_count`, implementing `relega_core::translate::Translator`
- **Single-pass formatting & pluralization** — single-pass `{placeholder}` interpolation (replacement values are never re-expanded; literal/nested `{` preserved) and candidate-locale East Slavic (`ru`/`uk`/`be`) + English pluralization (`<key>.<category>` then `<key>.other`, with automatic `{count}` overridden by any explicit `"count"` argument)
- **Per-user overrides & `TurnScope` helpers** — `UserLocales` (`RwLock`-backed override store with snapshot/restore) plus `enter_scope`, `enter_scope_translator`, `leave_scope`, `current_locale`, `t_in`, and `tn_in`
- **Compile-time macros** — re-exported `t!`, `t_plural!`, and `TranslateSource`
- **Fluent CLDR backend (`feature = "fluent"`)** ([`src/fluent.rs`](https://github.com/bondiano/relega/blob/main/crates/i18n/src/fluent.rs)) — `FluentCatalog` and `FluentCatalogBuilder` over concurrent `fluent-bundle` with `set_use_isolating(false)` and full CLDR plural rules
- **Telegram helpers (`feature = "telegram"`)** ([`src/lib.rs`](https://github.com/bondiano/relega/blob/main/crates/i18n/src/lib.rs)) — `user_language_code`, `resolve_telegram_locale`, `CatalogCommandLocalizer`, `build_set_my_commands`, and `build_set_my_commands_for_locale`

## Quick start

```toml
[dependencies]
relega-i18n = { path = "../relega/crates/i18n" }
```

```rust
use relega_i18n::Catalog;

let mut catalog = Catalog::new("en");
catalog.add_locale("en", [
    ("guests.one", "{count} guest"),
    ("guests.other", "{count} guests"),
])?;
catalog.add_locale("ru", [
    ("guests.one", "{count} гость"),
    ("guests.few", "{count} гостя"),
    ("guests.many", "{count} гостей"),
])?;

assert_eq!(catalog.translate_count("ru", "guests", 22, &[]), "22 гостя");
```

With compile-time verification against `locales/*.toml` (or `.json` / `.ftl`):

```rust,ignore
use relega_i18n::t;

let greeting = t!(scope, "welcome.greeting", name = user_name);
```

## Architecture

Locale files feed both compile-time macro validation and atomic runtime catalog loading; at request time, `UserLocales` and the BCP-47 fallback chain populate `TurnScope` and ISO 639-1 command menus.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/21-i18n-catalog-resolution.svg" alt="Localization pipeline from TOML/JSON/FTL files through atomic Catalog/FluentCatalog and t! macro to BCP-47 chain, TurnScope, and setMyCommands" width="540" />
  <br />
  <sub><em>Catalog loading, compile-time key checks, BCP-47 fallback resolution, and Telegram command sync (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/21-i18n-catalog-resolution.d2">D2 source</a>).</em></sub>
</p>

```text
locales/{en,ru}.{toml,json,ftl}
├── Compile time: t! / t_plural! (verify keys & placeholders + include_bytes!)
└── Runtime: Catalog / FluentCatalog (atomic, symlink-safe dir load)
    ├── Active locale: UserLocales override -> incoming language_code -> default
    ├── Lookup chain:  exact BCP-47 -> base language -> custom BFS fallbacks -> default
    └── Output:        TurnScope (t_in / tn_in) & build_set_my_commands (2-letter ISO 639-1)
```

## Resolution & safety guarantees

- **BCP-47 normalization:** `en_US` / `EN-us` normalize to `en-US`, `RU-RU` to `ru-RU`, and `zh_hans_cn` to `zh-Hans-CN` across storage, lookup, fallback chains, and plural rules.
- **Telegram `setMyCommands` compliance:** Telegram rejects regional/extended tags like `"en-US"` with HTTP 400. `build_set_my_commands` emits the unscoped default request followed strictly by valid two-letter lowercase ISO 639-1 locales (`"en"`, `"ru"`, etc.) and skips non-ISO-639-1 tags.
- **Filesystem hardening:** directory loaders reject non-regular files, broken symlinks, and any symlink resolving outside the target locale directory.

## Features & boundaries

| Feature | Default | Enables |
| --- | --- | --- |
| *(none)* | yes | `Catalog`, TOML/JSON/dir loaders, `UserLocales`, `TurnScope` helpers, `t!`/`t_plural!` — zero Telegram, HTTP, Fluent, or Tokio deps |
| `fluent` | no | `FluentCatalog` / `FluentCatalogBuilder` (`fluent-bundle`, `unic-langid`) |
| `telegram` | no | `user_language_code`, `resolve_telegram_locale`, `CatalogCommandLocalizer`, `build_set_my_commands` (`relega-telegram-types`, `relega-telegram-client`, `relega-core/telegram`) |

Verified by [`cargo relega graph`](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs) (`Build::Actors` for default build; `fluent-bundle` never leaks into default builds).

## Verification

```sh
cargo test --locked -p relega-i18n --no-default-features
cargo test --locked -p relega-i18n --features fluent
cargo test --locked -p relega-i18n --features telegram
```

Key suites: [catalog, BCP-47, symlinks & Telegram tests](https://github.com/bondiano/relega/blob/main/crates/i18n/tests/i18n.rs) · [compile-time `t!` & Fluent tests](https://github.com/bondiano/relega/blob/main/crates/i18n/tests/compile_time_and_fluent.rs).

## Related crates & docs

- [Compile-Time DSLs (`t!` / `t_plural!`)](https://github.com/bondiano/relega/blob/main/docs/dsl.md) · [Telegram Guide](https://github.com/bondiano/relega/blob/main/docs/telegram-guide.md) · [Restaurant RU/EN Example](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md)
- Sibling crates: [`relega-core`](https://github.com/bondiano/relega/blob/main/crates/core/README.md) · [`relega-macros`](https://github.com/bondiano/relega/blob/main/crates/macros/README.md) · [`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
