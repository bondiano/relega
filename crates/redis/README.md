# `relega-redis`

Redis and Valkey key-value backend for Relega ([`RedisKvStore`](src/kv.rs)). Implements `relega_storage::KeyValueStore` for shared sessions, counters, deduplication leases, schedules, and workflows (see the [storage guide](../../docs/storage.md#backends)).

## Guarantees & Design

- **Isolation from minimal builds:** opt-in crate verified by `cargo relega graph` (`Build::RedisBackend`); neither `relega-redis` nor `redis` enters minimal facade, core, storage, or PostgreSQL builds.
- **Atomic Lua 5.1 CAS:** stores an 8-byte big-endian monotonic version header inline with the payload. `compare_and_set` atomically checks `Absent`, `Version`, or `Exact`, leaves TTL untouched on conflict, clears TTL on `None`, deletes immediately on `Duration::ZERO`, and clamps large `Duration` values safely within Lua 5.1 integer and Redis `PX` bounds.
- **Opaque-cursor `SCAN`:** escapes all Redis glob metacharacters (`\`, `*`, `?`, `[`, `]`) in prefixes and deduplicates keys across rehashes in `scan` and `scan_all`.
- **Connection lifecycle & redaction:** enforces connect and per-command timeouts via [`RedisConfig`](src/kv.rs), invalidates wedged or dropped connections using a monotonic connection generation (preventing ABA reconnect storms), maps disconnects and timeouts to `BackendErrorKind::Unavailable` / `Io`, and redacts credentials in `RedisConfig`'s `Debug` output.
- **Scope boundary:** provides key-value operations only. For multi-record durable turns, outbox delivery, and event-sourced compaction, use [`relega-sqlite`](../sqlite/README.md), [`relega-postgres`](../postgres/README.md), or [`relega-cluster-net`](../cluster-net/README.md).

## Verification

Unit tests run without a server; live verification runs separately against both Redis 7.4 and Valkey 8 containers with zero skips:

```sh
cargo test --locked -p relega-redis
cargo relega test backends
```
