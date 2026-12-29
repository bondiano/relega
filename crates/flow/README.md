# relega-flow

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Widgets](https://img.shields.io/badge/dialog%20widgets-9-26A5E4)](https://github.com/bondiano/relega/blob/main/crates/flow/src/dialog/widget.rs)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Crash-safe persistent multi-step flows, multi-flow composition, and single-message live `Dialog` UIs with 9 managed keyboard widgets, `@<rev>` stale-click fencing, and nested subdialogs.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/flow.png" alt="relega-flow — cosmic electrical relay projecting a floating holographic card panel of connected glowing step buttons" width="220" />
  <br />
  <sub><em><code>relega-flow</code> — crash-safe persistent workflows and single-message live <code>Dialog</code> UIs with managed widgets.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-flow">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#flows-vs-live-message-dialogs">Flows vs. dialogs</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="https://github.com/bondiano/relega/blob/main/README.md">Workspace</a>
</p>

## Why relega-flow?

Multi-step Telegram interactions fail in predictable ways: a server restart wipes an in-progress booking, a user taps a button on an older message and mutates the wrong step, a variant rename corrupts persisted JSON, or rendering UI keyboards mixes database queries directly into message builders so screens cannot be snapshotted offline.

`relega-flow` eliminates each failure mode across two complementary layers:

- **Refactor-safe, versioned persistence.** Every step enum uses `#[derive(FlowStep)]` with mandatory `#[step("wire_name")]` literals, and every [`FlowInstance`](https://github.com/bondiano/relega/blob/main/crates/flow/src/instance.rs) persists both `envelope_version` and `data_version` via `SessionCodec` — failing closed on incompatible newer schemas without partial reads.
- **Strict dual deadlines & CAS-fenced timeouts.** Logical expiration fires strictly on `now - created_at > ttl` or `now > wait_timeout_at`; user activity never silently extends total TTL, and records remain readable past expiration so `on_timeout` runs after CAS-fenced deletion.
- **Pure-view live-message `Dialog` engine (`feature = "dialog"`).** Separates async `Window::with_data` loaders from strictly pure `render(&State, &Data, &RenderCtx)` views, manages `EditLive` / `ResendOnUserMessage` / `AlwaysResend` plus text ↔ media transitions, and embeds base36 `@<rev>` revision tokens in `dlg:` callbacks to fence stale clicks automatically.
- **Works over any `KeyValueStore` or `DurableHost`.** Runs on `MemoryStore`, SQLite WAL, PostgreSQL 17, or Redis/Valkey — with zero Tokio or Telegram dependencies in its default build.

Use `relega-flow` directly (or via `relega` with default `flow` / opt-in `dialog` features) whenever multi-step interactions must survive restarts or render live single-message screens; for quick ephemeral follow-ups, use [`WaitHandle` / `Scene`](https://github.com/bondiano/relega/blob/main/crates/core/README.md).

## It provides

- **Persistent Flow engine** ([`src/engine.rs`](https://github.com/bondiano/relega/blob/main/crates/flow/src/engine.rs), [`src/step.rs`](https://github.com/bondiano/relega/blob/main/crates/flow/src/step.rs), [`src/instance.rs`](https://github.com/bondiano/relega/blob/main/crates/flow/src/instance.rs)) — `#[derive(FlowStep)]`, `Flow::builder`, versioned `KvFlowStore`, dual deadlines (`ttl` + per-wait timeout), `OperationLedger` idempotency, and [`DurableFlowDriver`](https://github.com/bondiano/relega/blob/main/crates/flow/src/durable.rs) over `DurableHost` for crash-safe confirmation-vs-timeout races
- **Multi-flow registry & composition** ([`src/registry.rs`](https://github.com/bondiano/relega/blob/main/crates/flow/src/registry.rs), [`src/compose.rs`](https://github.com/bondiano/relega/blob/main/crates/flow/src/compose.rs)) — deterministic conflict resolution (most recently updated, tie-break by flow name), re-entry policies, sequential/conditional composition, global and per-step middleware/hooks, restart-safe nested subflows, declared-order fork/join, and declarative graph metadata
- **Live-message `Dialog` engine (`feature = "dialog"`)** ([`src/dialog/mod.rs`](https://github.com/bondiano/relega/blob/main/crates/flow/src/dialog/mod.rs), [`src/dialog/widget.rs`](https://github.com/bondiano/relega/blob/main/crates/flow/src/dialog/widget.rs)) — `dialog!` graph DSL, `#[derive(DialogForm)]` linear wizards, `#[derive(RadioChoice)]`, scoped `Nav<Step, Sub>`, `ShowMode`, text ↔ media transitions, base36 `@<rev>` stale-click fencing, multi-level nested subdialogs sharing one live message, and 9 widget kinds (`pager`, `select`, `radio`, `multiselect`, `paged_select`, `list_group`, `counter`, `calendar`, custom `KeyboardWidget`) with isolated `WidgetStore` state

## Quick start

```toml
[dependencies]
relega-flow = { path = "../relega/crates/flow", features = ["dialog"] }
```

```rust
use relega_flow::{FlowStep, dialog};

#[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CheckoutStep {
    #[step("ask_address")]
    Address,
    #[step("confirm")]
    Confirm,
}

// Or build an interactive single-message screen graph with `dialog!` or `#[derive(DialogForm)]`:
// window Guests("guests") {
//     text: "booking.ask_guests";
//     buttons: [goto("booking.continue" as "next" => Confirm), back];
//     widget counter("n", 1..=12, step = 1, bind = state.guests);
// }
```

See [`examples/restaurant`](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md) for a complete booking bot combining `dialog!`, `#[derive(DialogForm)]`, `#[derive(RadioChoice)]`, RU/EN i18n, `insta` snapshots, and SQLite OS crash recovery.

## Architecture

`relega-flow` compiles declarative `Dialog` graphs onto the exact same versioned `FlowEngine` and `FlowStore` used by custom persistent flows.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/11-multistep-dialogs.svg" alt="Live-message Dialog render cycle with FlowRegistryPlugin, FlowStore, @rev stale-click check, pure view, and EditLive/media swap" width="540" />
  <br />
  <sub><em>Live-message Dialog render cycle and <code>@rev</code> stale-click fencing (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/11-multistep-dialogs.d2">D2 source</a> · see also <a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/12-flow-lifecycle.svg">persistent Flow lifecycle &amp; dual deadlines</a>).</em></sub>
</p>

```text
Incoming Update (text / callback dlg:<id>:<step>:<act>@<rev>)
└── FlowRegistryPlugin (mounted after escape commands like /cancel)
    ├── Load FlowInstance from KeyValueStore (versioned envelope + dual deadline check)
    ├── Stale @<rev> callback? -> answerCallbackQuery toast without mutating state
    ├── Run step / widget / subdialog handler -> Nav<Step, Sub> or StepDecision
    └── Dialog only: async load: -> pure view: -> EditLive / Resend / MediaSwap (@rev + 1)
```

## Flows vs. live-message dialogs

| Capability | Persistent Flows (`FlowEngine`) | Live-Message Dialogs (`feature = "dialog"`) |
| --- | --- | --- |
| **Definition** | `#[derive(FlowStep)]` + `Flow::builder` | `dialog!` macro or `#[derive(DialogForm)]` |
| **Message rendering** | Application sends/edits custom messages | Single live message (`EditLive`, `ResendOnUserMessage`, `AlwaysResend`, text ↔ media) |
| **Back navigation & widgets** | Manual | Built-in Back stack + 9 managed widgets with isolated `WidgetStore` |
| **Callback safety** | Application-managed | Generated `dlg:` payloads, compile-time 64-byte budget, base36 `@<rev>` fencing |
| **Composition** | Subflows, sequential & fork/join | Multi-level nested subdialogs returning typed values to parent `on_sub` |
| **Offline snapshots & graphs** | `graph::of_flow` / `of_flow_metadata` | Pure `render::window_frame` + `DialogDriver` + DOT/Mermaid graph export |

## Features & boundaries

| Feature | Default | Enables |
| --- | --- | --- |
| *(none)* | yes | Transport-agnostic `Flow`, `FlowEngine`, `FlowRegistry`, `compose`, `DurableFlowDriver` — zero Telegram or Tokio deps |
| `telegram` | no | `relega-telegram-types` + [`FlowPlugin`](https://github.com/bondiano/relega/blob/main/crates/flow/src/plugin.rs) / [`FlowRegistryPlugin`](https://github.com/bondiano/relega/blob/main/crates/flow/src/registry.rs) Telegram adapters |
| `dialog` | no | `telegram` + `relega-telegram-client` + live-message [`dialog`](https://github.com/bondiano/relega/blob/main/crates/flow/src/dialog/mod.rs) engine, 9 [`widget`](https://github.com/bondiano/relega/blob/main/crates/flow/src/dialog/widget.rs) kinds, `dialog!`, `DialogForm`, `RadioChoice` |

[`cargo relega graph`](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs) verifies that default `relega-flow` (`Build::Storage`) depends only on `relega-core`, `relega-macros`, `relega-storage`, `serde`, `serde_json`, and `thiserror` with zero Tokio, HTTP, or Telegram dependencies.

## Verification

```sh
cargo test --locked -p relega-flow --no-default-features
cargo test --locked -p relega-flow --features dialog
cargo test --locked -p relega-testing --features dialog
cargo test --locked -p relega-restaurant
```

## Related crates & docs

- [Persistent Flows Guide](https://github.com/bondiano/relega/blob/main/docs/flows.md) · [Live-Message Dialogs Guide](https://github.com/bondiano/relega/blob/main/docs/dialogs.md) · [Compile-Time DSLs](https://github.com/bondiano/relega/blob/main/docs/dsl.md) · [Restaurant Example](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md)
- Sibling crates: [`relega-core`](https://github.com/bondiano/relega/blob/main/crates/core/README.md) · [`relega-macros`](https://github.com/bondiano/relega/blob/main/crates/macros/README.md) · [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md) · [`relega-testing`](https://github.com/bondiano/relega/blob/main/crates/testing/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
