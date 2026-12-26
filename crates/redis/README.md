# `relega-redis`

Redis and Valkey key-value backend for Relega ([`RedisKvStore`](src/kv.rs), [`S1`](../../docs/roadmap/storage.md#s1)/[`S2`](../../docs/roadmap/storage.md#s2)/[`S4`](../../docs/roadmap/storage.md#s4)/[`S5`](../../docs/roadmap/storage.md#s5)).

## Guarantees & Design

- **Isolation from minimal builds:** opt-in crate verified by `cargo relega graph` (`Build::RedisBackend`); neither `relega-redis` nor `redis` enters minimal facade, core, storage, or PostgreSQL builds.
- **Atomic Lua 5.1 CAS:** stores an 8-byte big-endian monotonic version header inline with the payload; `compare_and_set` atomically checks `Absent`, `Version`, or `Exact`, leaves TTL untouched on conflict, clears TTL on `None`, deletes immediately on `Duration::ZERO`, and clamps large `Duration`s safely within Lua 5.1 integer and Redis `PX` bounds.
- **Opaque-cursor `SCAN`:** escapes all Redis glob metacharacters (`\`, `*`, `?`, `[`, `]`) in prefixes and deduplicates keys across rehashes in `scan` and `scan_all`.
- **Connection lifecycle & redaction:** enforces connect and command timeouts, invalidates wedged or unrecoverable connections using a monotonic connection generation (preventing ABA reconnect storms), and redacts credentials in `RedisConfig`'s `Debug` output.

## Verification

Unit tests run without a server; live verification runs separately against both Redis 7.4 and Valkey 8 containers with zero skips:

```sh
cargo test --locked -p relega-redis
cargo relega test backends
```
