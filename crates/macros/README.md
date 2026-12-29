# relega-macros

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Dependencies](https://img.shields.io/badge/external%20deps-0-brightgreen)](https://github.com/bondiano/relega/blob/main/crates/macros/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Zero-dependency procedural macros for [Relega](https://github.com/bondiano/relega/blob/main/README.md) — compiling commands, typed callbacks, staged scenes, actors, persistent flow steps, live-message dialogs, and localization checks directly on Rust's standard `proc_macro`.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/macros.png" alt="relega-macros — cosmic electrical relay spark forging crystalline geometric prism shards" width="220" />
  <br />
  <sub><em><code>relega-macros</code> — zero-dependency compile-time DSLs that catch structural bot bugs before the binary builds.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-macros">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#macro-reference">Macro reference</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="https://github.com/bondiano/relega/blob/main/README.md">Workspace</a>
</p>

## Why relega-macros?

Hand-writing Telegram command parsers, callback codecs, actor message enums, wizard state machines, and i18n lookups produces silent production bugs: callback payloads exceeding Telegram's 64-byte cap, renamed persisted step variants breaking in-flight sessions, dangling screen transitions, and typos in translation placeholders.

`relega-macros` turns those classes of errors into compiler diagnostics:

- **Zero external proc-macro dependencies.** Built directly on Rust's standard `proc_macro` token stream — no `syn`, no `quote`, no `proc-macro2`, keeping clean builds fast and dependency audits tiny.
- **Telegram wire limits checked in `const` assertions.** `#[derive(BotCommands)]`, `#[derive(CallbackData)]`, `#[derive(DialogForm)]`, and `dialog!` enforce command-name syntax, 256-char descriptions, separator rules, and 64-byte `callback_data` budgets (including `@zzz` revision headroom and nested subdialog prefixes) at compile time.
- **Refactor-safe persistence & navigation.** `#[derive(FlowStep)]` requires explicit `#[step("wire_name")]` literals on every variant; `dialog!` generates scoped `Nav<Step, Sub>` and per-window `<Win>Act` enums so unrendered handlers trigger `dead_code` warnings.
- **Compile-time i18n validation.** `t!` and `t_plural!` parse `.toml`, `.json`, and `.ftl` locale files during expansion, verify keys and placeholders, and emit `include_bytes!` rebuild hooks so Cargo recompiles when translations change.

Usually consumed through re-exports in [`relega`](https://github.com/bondiano/relega/blob/main/README.md), [`relega-core`](https://github.com/bondiano/relega/blob/main/crates/core/README.md), [`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md), and [`relega-i18n`](https://github.com/bondiano/relega/blob/main/crates/i18n/README.md); depend on `relega-macros` directly only when assembling custom crates with explicit `crate = ...` paths.

## It provides

All 10 procedural macros live in [`src/lib.rs`](https://github.com/bondiano/relega/blob/main/crates/macros/src/lib.rs):

| Macro | Kind | Re-exported by | Purpose |
| --- | --- | --- | --- |
| `#[derive(BotCommands)]` | derive | `relega`, `relega-core` | Command routing, `FromStr` / `Option<T>` / `#[command(rest)]` parsing, and `setMyCommands` `DESCRIPTIONS` |
| `#[derive(CallbackData)]` | derive | `relega`, `relega-core` | Typed inline-keyboard payload encoding with prefix/separator and 64-byte UTF-8 enforcement |
| `#[derive(Scene)]` | derive | `relega`, `relega-core` | Fieldless `<Name>Stage` enum + `Scene` impl without cloning variant fields |
| `#[actor(...)]` | attribute | `relega`, `relega-core` | Generates message/reply enums, `Plugin`, routing helper, and typed `<Actor>Ref` over `relega-tokio` |
| `#[derive(FlowStep)]` | derive | `relega-flow` | Refactor-safe `#[step("wire_name")]` persistent step keys + `wire_name_const` |
| `#[derive(RadioChoice)]` | derive | `relega-flow` (`dialog`) | Validated unit enums (`#[choice("wire_id")]`) for `radio` dialog widgets |
| `#[derive(DialogForm)]` | derive | `relega-flow` (`dialog`) | Linear multi-step form with typestate builder, Back navigation, and complete non-`Option` struct output |
| `dialog! { ... }` | fn-like | `relega-flow` (`dialog`) | Interactive graph dialog DSL with scoped `Nav<Step, Sub>`, 9 widgets, and const callback budgets |
| `t!(...)` | fn-like | `relega`, `relega-i18n` | Compile-time-checked translation lookup against `.toml` / `.json` / `.ftl` files |
| `t_plural!(...)` | fn-like | `relega`, `relega-i18n` | Compile-time-checked plural translation lookup with key, placeholder, and rebuild-hook verification |

## Quick start

```rust
use relega::{BotCommands, CallbackData, Scene};

#[derive(BotCommands, Debug, PartialEq, Eq)]
enum Cmd {
    /// Open main menu
    #[command(alias = "h")]
    Start,
    /// Switch UI language
    Lang(Option<String>),
    /// Echo the rest of the line
    #[command(rest)]
    Say(String),
    /// Internal admin tool
    #[command(hide)]
    DebugDump,
}

#[derive(CallbackData, Debug, Clone)]
#[callback(prefix = "counter")]
enum CounterAction {
    Inc,
    Reset,
}

#[derive(Scene)]
#[scene(name = "admin_media")]
enum Media {
    Idle,
    Upload { album: String },
    Confirm(i64),
}
```

## Architecture

Every macro expands directly inside `rustc` with zero third-party AST dependencies, lowering declarative annotations into const-checked trait implementations targeting `relega-core`, `relega-flow`, `relega-tokio`, and `relega-i18n`.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/19-macros-compile-time-dsl.svg" alt="relega-macros compile-time pipeline from user derives and DSLs through zero-dep expansion and const checks to generated trait impls" width="640" />
  <br />
  <sub><em>Zero-dependency macro expansion and compile-time verification pipeline (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/19-macros-compile-time-dsl.d2">D2 source</a>).</em></sub>
</p>

```text
User Rust source (derives, #[actor], dialog!, t!/t_plural!)
└── relega-macros (std proc_macro only, 0 external crates)
    ├── Static validation (command syntax, wire-ID uniqueness, args() order, locale files)
    ├── Const assertions (64B Telegram callback budget, @zzz rev headroom, subdialog fit)
    └── Generated impls (BotCommands, CallbackData, Scene, ActorRef, FlowStep, Dialog, i18n)
```

## Macro reference

### `#[derive(Scene)]`
Derives `Scene` and a fieldless `<Name>Stage` enum (`as_str()`) with matching visibility for non-generic enums without explicit discriminants.
- `Scene::stage(&self)` maps variants without cloning fields (`Clone`/`Debug` not required on payloads).
- `#[scene(name = "...")]` sets `Scene::NAME` for `RouteMatch` diagnostics (non-empty, NUL-free).
- `#[scene(crate = path)]` overrides the default `::relega` path (for example `#[scene(crate = relega_core)]`).

### `#[actor(...)]`
Attribute macro placed on an `impl` block to generate message/action/reply enums, a `relega_core::bot::Plugin`, routing helpers, and (unless `generate_ref = false`) a typed `<Actor>Ref` over `relega_tokio::DynActors`.
- **Block options:** `key`, `state`, `deps`, `error`, `vis`, `core_crate`, `tokio_crate`, `generate_ref`.
- **Method attributes:** `#[ask]`, `#[ask(try)]`, `#[ask(change)]`, `#[tell]`, `#[tell(try)]`, `#[tell(change)]`; injects `ctx`/`state`/`deps`/`key` (or explicit `#[ctx]`/`#[state]`/`#[deps]`/`#[key]` parameters).

### `#[derive(BotCommands)]`
Unifies slash-command matching, typed `FromStr` parsing, and `setMyCommands` `DESCRIPTIONS` for non-generic enums.
- **Enum options (`#[command(...)]`):** `crate = path` (default `::relega`), `rename_rule = "snake_case" | "lowercase"` (default `"snake_case"`).
- **Variant options:** `///` doc comments (checked against Telegram's 256-character limit), `name`, `description`, repeatable `alias`, `hide`, and `rest` (trimmed remainder for a single-field tuple variant).
- **Variant shapes:** unit (`Start`), single tuple (`Limit(u32)`, `Lang(Option<String>)`), and multi-field tuple (`Move(i64, u32, Option<String>)`, required fields before `Option<T>`). Rejects struct variants, invalid names (outside `1..=32` `[a-z0-9_]`), and duplicate names/aliases at compile time.

### `#[derive(CallbackData)]`
Derives `CallbackData` for concrete non-generic structs and enums, pairing with `inline_callback_data` and `callback_data::<T>()`.
- **Options (`#[callback(...)]`):** `prefix = "..."` (required, `1..=64` bytes, must not overlap separator), `separator = ":"`, `rename`, `crate = path`. Rejects duplicate wire tags and enforces the 64-byte UTF-8 and separator-collision budget.

### `#[derive(FlowStep)]`
Derives `FlowStep` (`ALL_STEPS`, `WIRE_NAMES`, `wire_name`, `from_wire_name`) and `const fn wire_name_const(self) -> &'static str` for unit enums.
- Every variant **must** carry a unique, non-empty, NUL-free `#[step("wire_name")]`. Override path via `#[flow_step(crate = path)]` (default `::relega_flow`).

### `#[derive(RadioChoice)]`
Derives `RadioChoice` and `RadioField` for unit enums bound to `radio` dialog widgets.
- Every variant **must** carry `#[choice("wire_id")]` or `#[choice("wire_id", label = "i18n.key")]` with unique IDs free of `:`, `@`, and NUL. Override path via `#[choice(crate = path)]`.

### `#[derive(DialogForm)]`
Derives a compile-time-verified linear multi-step form (`DialogForm`, `DialogSpec`, `<Name>Step`, `<Name>Draft`, and typestate `<Name>DialogBuilder` with infallible `.finish()`) for a named-field struct.
- **Struct options (`#[form(...)]`):** required `id = "..."`; optional `env`, `back`, `back_on_first`, `confirm(step = "...", btn = "..." [, action = "..."])`, `ttl_ms`, `show_mode`, `draft`, `step_enum`, `crate`.
- **Field attributes:** either `#[step("wire", ask = "...", err = "..." [, parse = fn] [, args(earlier_field, ...)])]` or `#[form(init = |ctx| ... | default)]`.
- **Compile-time guarantees:** IDs free of `:`, `.`, `@`, and NUL; 64-byte `callback_data` budget including `@zzz` revision headroom and `n:back`/confirm actions; `args(...)` restricted to earlier fields; complete non-`Option` struct passed to `summary`, `on_confirm`, `on_done`, and parent `on_sub_result`; typestate enforces `.summary(...).on_confirm(...)` when `confirm(...)` is set.

### `dialog! { ... }`
Declares a verified interactive graph dialog (`prompt` and `window` steps, managed widgets, typed actions, and nested subdialogs):
- Scoped `Nav<Step, Sub>` prevents transitions to undeclared steps or unattached subdialogs.
- Per-window `<Win>Act` enums (`Infallible` when no `on` handlers exist) catch unrendered actions via `dead_code`.
- Inline `FlowStep` generation (`step = pub enum MyStep`) or exhaustive `#[deny(unreachable_patterns)]` match over an existing `FlowStep`.
- Const 64-byte callback checks and `assert_sub_fits::<Sub>(ID)` headroom checks return a verified `Dialog` without runtime `.build().expect(...)`.
- Declarative `bind = state.<field>` on prompts and widgets (`counter`, `radio`, `multiselect`, `paged_select`, `select`).

### `t!` and `t_plural!`
Parse `.toml`, `.json`, or `.ftl` files from `dir = "..."`, `i18n.toml`, or `<CARGO_MANIFEST_DIR>/locales` at macro expansion time, verify keys and `{placeholder}` / `{$var}` arguments across locales, emit `const _: &[u8] = include_bytes!(...)` rebuild hooks, and dispatch through `TranslateSource` or `TurnScope`.

## Features & boundaries

- **Features:** none (`proc-macro = true`).
- **Dependencies:** zero external crates (`std` `proc_macro` only), enforced by [`cargo relega graph`](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs).
- Generated code references `::core` and configurable crate paths so macros work cleanly in downstream `#![no_std]` crates (`relega-core`, `relega-room`).

## Verification

```sh
cargo test --locked --doc -p relega-macros
cargo test --locked -p relega --test dsl --test scenes
cargo test --locked -p relega-flow --features dialog
cargo test --locked -p relega-i18n --features fluent
```

## Related crates & docs

- [DSL Guide](https://github.com/bondiano/relega/blob/main/docs/dsl.md) · [Live-Message Dialogs](https://github.com/bondiano/relega/blob/main/docs/dialogs.md) · [Telegram Guide](https://github.com/bondiano/relega/blob/main/docs/telegram-guide.md)
- Consumer crates: [`relega-core`](https://github.com/bondiano/relega/blob/main/crates/core/README.md) · [`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md) · [`relega-i18n`](https://github.com/bondiano/relega/blob/main/crates/i18n/README.md) · [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
