# `relega-flow`

[Project](../../README.md) · [Telegram Guide](../../docs/telegram-guide.md) · [Storage](../../docs/storage.md) · [Testing Guide](../../docs/testing.md)

Persistent multi-step flows, multi-flow composition, and live-message dialogs with managed keyboard widgets and nested subdialogs built on top of `relega-core` and `relega-storage`.

## Capabilities & guarantees

- **Refactor-safe step keys:** implement [`FlowStep`](src/step.rs) or derive it with `#[derive(FlowStep)]` and mandatory `#[step("wire_name")]` attributes on every variant so renaming Rust variants never breaks persisted sessions.
- **Versioned persistence:** every [`FlowInstance`](src/instance.rs) carries both `envelope_version` and `data_version` via `relega_storage::SessionCodec`, failing closed on newer incompatible schemas without partial reads.
- **Dual deadlines:** logical expiration fires strictly on `now - created_at > ttl` or `now > wait_timeout_at`; user activity never extends total TTL, and records remain readable past logical expiration so `on_timeout` runs after CAS-fenced deletion.
- **Durable execution:** works over any [`relega_storage::KeyValueStore`](../storage/src/lib.rs) (`MemoryStore`, SQLite, PostgreSQL, Redis/Valkey) with `relega_storage::OperationLedger`, and provides [`DurableFlowDriver`](src/durable.rs) over `relega_storage::DurableHost` for crash-safe confirmation-vs-timeout races.
- **Multi-flow registry & composition:** [`FlowRegistry`](src/registry.rs) resolves wait conflicts deterministically (most recently updated, tie-break by flow name), supports explicit re-entry policies, sequential/conditional composition ([`compose.rs`](src/compose.rs)), global and per-step middleware/hooks, restart-safe nested subflows, declared-order fork/join, and declarative graph metadata.
- **Live-message `Dialog` engine & widgets (`feature = "dialog"`):** separates external `Window::with_data` loaders, strictly pure `render(&State, &Data, &RenderCtx)`, and Bot API rendering (`EditLive`, `ResendOnUserMessage`, `AlwaysResend`, text ↔ media transitions), embeds mandatory base36 `@<rev>` revision guards in `dlg:` callbacks, ships 9 widget kinds (`pager`, `select`, `radio`, `multiselect`, `paged_select`, `list_group`, `counter`, `calendar`, custom `KeyboardWidget`) with isolated `WidgetStore` state, and supports multi-level nested subdialogs sharing the parent's single live message.

## Feature flags & boundaries

- **Default (`default = []`):** depends only on `relega-core` (`std`), `relega-macros`, `relega-storage`, `serde`, `serde_json`, and `thiserror` with zero Telegram or Tokio dependencies.
- **`telegram`:** enables `relega-types` and Telegram [`FlowPlugin`](src/plugin.rs) / [`FlowRegistryPlugin`](src/registry.rs) adapters.
- **`dialog`:** enables `telegram`, `relega-client`, the live-message [`dialog`](src/dialog/mod.rs) engine, managed [`widget`](src/dialog/widget.rs) library, and `dialog!` declarative DSL.

## Verification

```sh
cargo test --locked -p relega-flow --no-default-features
cargo test --locked -p relega-flow --features dialog
cargo test --locked -p relega-restaurant
```
