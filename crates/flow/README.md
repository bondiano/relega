# relega-flow

Persistent multi-step flows (`D2`), multi-flow composition (`D3`), and live-message dialogs with widgets and nested subdialogs (`D4`–`D5`) built on top of `relega-core` and `relega-storage`.

- **Refactor-safe step keys (`D2`):** implement [`FlowStep`] or derive it with `#[derive(FlowStep)]` and mandatory `#[step("wire_name")]` attributes on every variant.
- **Versioned persistence (`D2`):** every [`FlowInstance`] carries both `envelope_version` and `data_version` via [`relega_storage::SessionCodec`], failing closed on newer incompatible schemas without partial reads.
- **Dual deadlines (`D2`):** logical expiration fires strictly on `now - created_at > ttl` or `now > wait_timeout_at`; activity never extends total TTL, and records remain readable past logical expiration so `on_timeout` can run after CAS-fenced deletion.
- **Durable guarantees (`D2` + `MSG5`):** works over any `S1` [`relega_storage::KeyValueStore`] (`MemoryStore`, SQLite, PostgreSQL, Redis/Valkey) with `S3` [`relega_storage::OperationLedger`], and provides [`DurableFlowDriver`] over `S7`/`MSG5` [`relega_storage::DurableHost`] for crash-safe confirm-vs-timeout races.
- **Multi-flow registry & composition (`D3`):** `FlowRegistry` resolves wait conflicts deterministically (most recently updated, tie-break by name), supports explicit re-entry policies, sequential/conditional composition, global and per-step middleware/hooks, restart-safe nested subflows, fork/join, and declarative graph metadata.
- **Live-message `Dialog` engine & widgets (`D4`–`D5`, opt-in `feature = "dialog"`):** separates external `Window::with_data` loaders, strictly pure `render(&State, &Data, &RenderCtx)`, and Bot API rendering (`EditLive`, `ResendOnUserMessage`, `AlwaysResend`, text ↔ media transitions), embeds mandatory base36 `@<rev>` revision guards in `dlg:` callbacks, ships 9 widget kinds (`pager`, `select`, `radio`, `multiselect`, `paged_select`, `list_group`, `counter`, `calendar`, custom `KeyboardWidget`) with isolated `WidgetStore` state, and supports 2-level nested subdialogs sharing the parent's single live message.

## Feature isolation & verification

Default (`--no-default-features`) depends only on `relega-core`, `relega-macros`, `relega-storage`, `serde`, `serde_json`, and `thiserror` with zero Telegram or Tokio dependencies. Optional `telegram` enables `relega-types`; optional `dialog` adds `relega-client`.

```sh
cargo test --locked -p relega-flow --no-default-features
cargo test --locked -p relega-flow --features dialog
cargo test --locked -p relega-restaurant
```
