# relega-redis

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Backends](https://img.shields.io/badge/Redis%207.4%20%7C%20Valkey%208-dc382d)](https://github.com/bondiano/relega/blob/main/crates/redis/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Redis 7.4 and Valkey 8 [`KeyValueStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/kv.rs) and [`DurableHost`](https://github.com/bondiano/relega/blob/main/crates/storage/src/durable.rs) backend for [Relega](https://github.com/bondiano/relega/blob/main/README.md) — featuring inline 64-bit version headers, atomic Lua 5.1 compare-and-set with native `PX` TTLs, glob-escaped opaque `SCAN`, cluster-safe hash-tagged durable turns, shared `SubInFlightTracker`, and generation-fenced connection recovery.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/redis.png" alt="relega-redis — cosmic electrical relay firing a neon magenta-cyan arc into a floating three-layer ruby-magenta crystalline cube" width="220" />
  <br />
  <sub><em><code>relega-redis</code> — atomic Lua 5.1 CAS key-value persistence over Redis 7.4 and Valkey 8.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-redis">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#guarantees--scope">Guarantees &amp; scope</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="https://github.com/bondiano/relega/blob/main/README.md">Workspace</a>
</p>

## Why relega-redis?

Naive Redis KV wrappers use `GET` followed by `SET` (losing concurrent updates), stumble over Lua 5.1's 53-bit floating-point precision when incrementing 64-bit versions, accidentally clobber key TTLs on failed CAS attempts, or treat `*`/`?`/`[` inside key prefixes as Redis globs.

`relega-redis` implements exact `relega-storage` KV parity natively on Redis and Valkey:

- **Exact 64-bit versioned Lua 5.1 CAS.** Prepends an 8-byte big-endian `u64` version header inline with every payload; three embedded Lua 5.1 scripts (`SET`, `CAS`, `CAD`) perform exact byte-carry 64-bit increments, verify `Absent` / `Version` / `Exact` atomically, leave TTL untouched on conflict, delete immediately on `Duration::ZERO`, and clear prior TTL on `None`.
- **Safe glob-escaped opaque-cursor `SCAN`.** [`escape_redis_glob`](https://github.com/bondiano/relega/blob/main/crates/redis/src/kv.rs) escapes `\`, `*`, `?`, `[`, and `]` in prefixes and applies literal post-filtering plus cross-rehash deduplication in `scan` and `scan_all`.
- **ABA-proof multiplexed connection recovery.** Caches `redis::aio::MultiplexedConnection` under a monotonic connection generation counter, invalidating only wedged/dropped generations on I/O or timeout errors (mapping cleanly to `BackendErrorKind::Unavailable` / `Io`) and redacting URLs in `RedisConfig`'s `Debug`.
- **Verified against both Redis 7.4 and Valkey 8.** Passes the full real-time KV conformance suite, shared sessions, dedup leases, competing schedulers, workflows, and persistent flows against both engines with zero skips.

Use `relega-redis` for high-write-rate shared KV, sessions, dedup leases, schedules, and flows; for multi-record two-transaction durable turns, outbox delivery, and event-sourced compaction, use [`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md), [`relega-postgres`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md), or [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md).

## It provides

- **Configuration & client** ([`src/kv.rs`](https://github.com/bondiano/relega/blob/main/crates/redis/src/kv.rs)) — `RedisConfig` (`connect_timeout = 5s`, `command_timeout = 5s`, `with_key_prefix`, `with_timeouts`, redacted `Debug`), `RedisKvStore` (`connect`, `connect_with_config`, `ping`, `server_info`), and `escape_redis_glob`
- **Full `relega_storage::KeyValueStore` impl** — `get`, `get_versioned`, `set`, `delete`, `compare_and_delete`, `compare_and_set`, `scan` (`ScanOrder::Unordered`)

## Quick start

```toml
[dependencies]
relega-redis = { path = "../relega/crates/redis" }
relega-storage = { path = "../relega/crates/storage" }
```

```rust
use relega_redis::{RedisConfig, RedisKvStore};
use relega_storage::session::SharedStore;
use std::time::Duration;

let config = RedisConfig::new(redis_url)
    .with_key_prefix("my-bot:")
    .with_timeouts(Duration::from_secs(3), Duration::from_secs(3));
let kv = RedisKvStore::connect_with_config(config).await?;
kv.ping().await?;

let shared = SharedStore::new(kv);
```

## Architecture

Every KV mutation executes atomically inside Redis/Valkey via embedded Lua 5.1 scripts operating on the inline 8-byte big-endian version header, while scans stream opaque cursors with literal prefix matching.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/25-redis-lua-cas.svg" alt="RedisKvStore routing KeyValueStore operations through generation-fenced connection, Lua 5.1 64-bit CAS scripts, and glob-escaped SCAN to Redis 7.4 and Valkey 8" width="480" />
  <br />
  <sub><em>Generation-fenced connection, atomic Lua 5.1 CAS, and glob-escaped <code>SCAN</code> (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/25-redis-lua-cas.d2">D2 source</a>).</em></sub>
</p>

```text
Sessions / SharedStore / Flows / Schedules (KeyValueStore)
└── RedisKvStore (MultiplexedConnection + monotonic generation fence)
    ├── SET / CAS / CAD -> Embedded Lua 5.1 (8B BE u64 byte-carry version + PX TTL)
    └── scan / scan_all -> escape_redis_glob + Redis SCAN opaque cursor + dedup
        └── Redis 7.4 / Valkey 8 ([8-byte BE version][raw payload bytes])
```

## Guarantees & scope

- **TTL precision & bounds:** clamps large `Duration` values safely within Lua 5.1 / Redis `PX` bounds (`MAX_TTL_MS = 2^52 - 1`), passes `PX` as a decimal string without `tonumber`, clears TTL on `None`, deletes atomically on `Duration::ZERO` (used by `ReservationStore::release`), and preserves TTL untouched on CAS conflict.
- **Full `DurableHost` parity (`RedisDurableHost`)**: Atomic Lua 5.1 two-transaction durable turns (`admit` / `complete_turn`), fenced outbox delivery with `Unknown` gating, resumable fact streams, shared cross-worker `SubInFlightTracker`, CRC32 compaction, sorted-set due schedules, `prune_retention`, and Redis Cluster hash-tagged key layout — verified against both live Redis 7.4 and Valkey 8 (`cargo relega test backends`).

## Features & boundaries

- **Features:** none (`std`, `tokio`, `redis`).
- **Dependencies (`cargo relega graph`, `Build::RedisBackend`):** depends strictly on `relega-storage`, `redis`, and `tokio`; never enters minimal facade, core, storage, SQLite, or PostgreSQL builds.

## Verification

Unit tests run without a server; live verification runs separately against both Redis 7.4 and Valkey 8 containers with zero skips:

```sh
cargo test --locked -p relega-redis
cargo relega test backends
# Or against an existing Redis / Valkey server:
RELEGA_REDIS_URL="redis://127.0.0.1:6379" \
  cargo test --locked -p relega-redis -- --ignored
```

Key suite: [live Redis/Valkey KV, sessions, dedup, schedules & flows](https://github.com/bondiano/relega/blob/main/crates/redis/tests/redis_integration.rs).

## Related crates & docs

- [Storage & Persistence Guide](https://bondiano.github.io/relega/docs/storage/#backends) · [Messaging & Recovery](https://bondiano.github.io/relega/docs/messaging/)
- Sibling backends: [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md) · [`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md) · [`relega-postgres`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
