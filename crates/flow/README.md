# relega-flow

Persistent multi-step flows (`D2`) built on top of `relega-core` and `relega-storage`.

- **Refactor-safe step keys:** implement [`FlowStep`] or derive it with `#[derive(FlowStep)]` and mandatory `#[step("wire_name")]` attributes on every variant.
- **Versioned persistence:** every [`FlowInstance`] carries both `envelope_version` and `data_version` via [`relega_storage::SessionCodec`], failing closed on newer incompatible schemas without partial reads.
- **Dual deadlines:** logical expiration fires strictly on `now - created_at > ttl` or `now > wait_timeout_at`; activity never extends total TTL, and records remain readable past logical expiration so `on_timeout` can run after deletion.
- **Durable guarantees:** works over any `S1` [`relega_storage::KeyValueStore`] (`MemoryStore`, SQLite, PostgreSQL, Redis/Valkey) with `S3` [`relega_storage::OperationLedger`], and provides [`DurableFlowDriver`] over `S7`/`MSG5` [`relega_storage::DurableHost`] for crash-safe confirm-vs-timeout races.
