# `relega-discord-types`

Pure `#![no_std]` + `alloc` Discord API v10 data models, Snowflakes, Permissions, Gateway v10 events, Voice Gateway v8 opcodes, Webhook Events, and compile-time-safe Components V2 / Modals V2 types.

## Guarantees

- **Zero I/O, zero `unsafe`:** runtime dependencies are strictly limited to `serde` and `serde_json` (`cargo relega graph`).
- **Totality checked in CI:** `cargo relega style` forbids `panic!`, `todo!`, `unimplemented!`, `unreachable!`, `.unwrap()`, and `.expect()` across all non-test files in `src/`.
- **Spec-driven:** generated directly from vendored `codegen/discord/openapi.json` (Discord API v10, OpenAPI 3.1.0: 552 schemas, 250 REST operations) and `codegen/discord/gateway.json` (79 Gateway dispatch events, 24 Voice v8 opcodes, 6 Webhook Event kinds) via `cargo relega discord-codegen`.
- **Three-state PATCH semantics:** [`Patch<T>`](https://github.com/bondiano/relega/blob/main/crates/discord-types/src/patch.rs) distinguishes `Unchanged` (omitted), `Set(T)`, and `Clear` (`null`).
- **Typed Components V2 & Modals V2:** prevents nesting `Container` inside `Container` and enforces valid child components per layout/modal container at the type level.
