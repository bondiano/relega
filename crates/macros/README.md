# `relega-macros`

Procedural macros for Relega (`proc_macro` only, zero external runtime or syn/quote dependencies).

Guides: [Telegram bot guide](../../docs/telegram-guide.md) · [`relega-core`](../core/README.md) · [`relega-flow`](../flow/README.md)

## Provided macros

### `#[derive(Scene)]`

Re-exported by `relega` and `relega-core`. Derives `Scene` and a fieldless `<Name>Stage` enum with the same variant names and visibility for non-generic enums without explicit discriminants.

- `Scene::stage(&self)` maps the current variant to `<Name>Stage` without cloning variant fields (variant payloads do not need `Clone` or `Debug`).
- `#[scene(name = "...")]` sets `Scene::NAME` used by `impl_scene!` for `RouteMatch` diagnostics (defaults to the enum name; must be non-empty and NUL-free).
- `#[scene(crate = path)]` overrides the default `::relega` facade path (for example `#[scene(crate = relega_core)]` when depending directly on `relega-core`).

```rust
use relega::Scene;

#[derive(Scene)]
#[scene(name = "admin_media")]
enum Media {
    Idle,
    Upload { album: String },
    Confirm(i64),
}

let session = Media::Upload { album: "Summer".into() };
assert_eq!(session.stage(), MediaStage::Upload);
```

### `#[derive(FlowStep)]`

Re-exported by [`relega-flow`](../flow/README.md). Derives `FlowStep` and a `const fn wire_name_const(self) -> &'static str` for unit enums used as persistent workflow step keys.

- Every variant **must** carry `#[step("wire_name")]` with a unique, non-empty, NUL-free string literal so renaming a Rust variant never silently invalidates persisted flow records.
- `#[flow_step(crate = path)]` overrides the default `::relega_flow` path (for example `#[flow_step(crate = relega::flow)]`).

```rust
use relega_flow::FlowStep;

#[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CheckoutStep {
    #[step("ask_address")]
    Address,
    #[step("confirm")]
    Confirm,
}
```

### `#[derive(BotCommands)]`

Re-exported by `relega` and `relega-core`. Derives `BotCommands` for a non-generic enum, unifying slash-command matching, typed `FromStr` argument parsing, and `setMyCommands` `DESCRIPTIONS`.

- **Enum options (`#[command(...)]`):** `crate = path` (defaults to `::relega`; set `crate = relega_core` when depending directly on `relega-core`), `rename_rule = "snake_case" | "lowercase"` (defaults to `"snake_case"`).
- **Variant options:** doc comments (`/// ...`) populate `DESCRIPTIONS` (checked against Telegram's 256-character limit); `#[command(name = "...")]`, `#[command(description = "...")]`, repeatable `#[command(alias = "...")]`, `#[command(hide)]`, and `#[command(rest)]` (single-field tuple variant parsing the entire trimmed remainder).
- **Variant shapes:** unit (`Start`), single-field tuple (`Limit(u32)` or `Lang(Option<String>)`), and multi-field tuple (`Move(i64, u32, Option<String>)` with required fields before `Option<T>`). Struct variants, invalid Telegram command names (`1..=32` lowercase ASCII letters, digits, or `_`), and duplicate names or aliases are rejected at compile time.

```rust
use relega::BotCommands;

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
```

### `#[derive(RadioChoice)]`

Re-exported by [`relega-flow`](../flow/README.md) (`dialog` feature). Derives `RadioChoice` and `RadioField` for unit enums bound to `radio` dialog widgets.

- Every variant **must** carry `#[choice("wire_id")]` or `#[choice("wire_id", label = "i18n.key")]`.
- Wire IDs are verified at compile time to be non-empty, unique, and free of `:`, `@`, and NUL.
- `#[choice(crate = path)]` overrides the default `::relega_flow` path.

### `#[derive(DialogForm)]`

Re-exported by [`relega-flow`](../flow/README.md) (`dialog` feature). Derives a compile-time-verified linear multi-step form (`DialogForm`, `DialogSpec`, `<Name>Step`, `<Name>Draft`, and typestate `<Name>DialogBuilder`) for a named-field struct.

- **Struct options (`#[form(...)]`):** mandatory `id = "..."`; optional `env = Type`, `back = "i18n.key"`, `back_on_first`, `confirm(step = "...", btn = "..." [, action = "..."])`, `ttl_ms = ...`, `show_mode = ...`, `draft = Ident`, `step_enum = Ident`, `crate = path`.
- **Field attributes:** every field carries either `#[step("wire", ask = "...", err = "..." [, parse = fn] [, args(earlier_field, ...)])]` or `#[form(init = |ctx| ... | default)]`.
- **Compile-time checks:** validates non-empty wire IDs free of `:`, `.`, `@`, and NUL; enforces Telegram's 64-byte `callback_data` budget (including `@zzz` revision headroom and `n:back` / confirm actions); restricts `args(...)` to fields declared earlier in the struct; passes a complete non-`Option` struct to `summary`, `on_confirm`, `on_done`, and parent `on_sub_result`; enforces `.summary(...).on_confirm(...)` via typestate when `confirm(...)` is declared; and exposes an infallible `.finish()`.

### `dialog!`

Re-exported by [`relega-flow`](../flow/README.md) (`dialog` feature). Declares a compile-time-verified interactive graph dialog (`prompt` and `window` steps, widgets, typed actions, and attached subdialogs).

- **Scoped navigation (`Nav<Step, Sub>`):** prevents transitions to undeclared steps or unattached subdialogs.
- **Per-window typed actions:** generates `<Win>Act` (or `Infallible` when no `on` handlers exist) with typed `ActionArg` decoding and `dead_code` warnings for unrendered actions.
- **Exhaustive step coverage:** either generates a `FlowStep` enum inline (`step = pub enum MyStep`) or emits an exhaustive `#[deny(unreachable_patterns)]` match over an existing `FlowStep` enum.
- **Const budget verification:** validates IDs, widget uniqueness, Telegram's 64-byte callback budget, and nested subdialog callback headroom (`assert_sub_fits::<Sub>(ID)`) at compile time, returning a verified `Dialog` without runtime `.build().expect(...)`.
- **Declarative state binding:** supports `bind = state.<field>` on prompts and widgets (`counter`, `radio`, `multiselect`, `paged_select`, `select`).

### `#[derive(CallbackData)]`

Re-exported by `relega` and `relega-core`. Derives `CallbackData` for concrete non-generic structs and enums with compile-time prefix/separator checks and runtime 64-byte UTF-8 and separator-collision enforcement.

- **Options (`#[callback(...)]`):** `prefix = "..."` (required), `separator = ":"` (custom separator), `crate = path` (defaults to `::relega`; set `crate = relega_core` when depending directly on `relega-core`).
- Pairs with `relega::keyboard::inline_callback_data` and `relega::router::callback_data::<T>()`.

### `t!` and `t_plural!`

Re-exported by `relega` and `relega-i18n`. Compile-time checked localization macros that parse `.toml`, `.json`, or `.ftl` locale files at macro expansion time, verify key existence and placeholder arguments across locales, emit `include_bytes!` rebuild hooks, and dispatch through `relega_core::translate::TranslateSource` or `TurnScope`.
