# Storage Choice Cost Report (`A08`)

Reproducible cost comparison running the exact same [`RoomReservation`](../../examples/room/src/reservation.rs) command (`PlaceHold`), duplicate receipt replay, external outbox effect lifecycle (`claim_next_effect` + `mark_effect_delivered`), and cold restart recovery across Relega's built-in `DurableHost` backends.

## Reproducible Command

```sh
cargo test --locked -p relega-cluster-store --test storage_choice_cost -- --nocapture
```

## Environment & Methodology

- **Workload**: 16 sequential `PlaceHold` turns per mode (`Tx1 admit` -> `Tx2 complete_turn` with 1 stream fact + 1 outbox effect -> `Tx1 duplicate replay` -> `outbox claim + mark_delivered`), followed by full backend teardown and cold restart recovery reading back committed actor state.
- **Two contention shapes measured separately**:
  1. `single_hot_key`: all 16 commands hit `room:hot-1` (single shard / single actor serialization point).
  2. `many_keys_16`: commands spread across 16 independent rooms `room:many-00..15` (4 shards on the 3-node cluster).
- **Host**: Apple Silicon macOS (APFS NVMe with hardware `F_FULLFSYNC` barrier), unoptimized `dev` test profile (`--test storage_choice_cost`). For release multi-writer batch throughput (`bench_0`, up to `8,603.9 ops/s` on macOS and `>20,000 ops/s` on Linux across 64 shards), see [`cluster_store_bench.rs`](../../crates/cluster-store/tests/cluster_store_bench.rs).

## Measured Results (`dev` profile, single-stream latency)

| Backend | Workload | Disk & Commit Settings | Admit p50 / p99 (µs) | Commit p50 / p99 (µs) | Duplicate Replay p50 / p99 (µs) | External Effect p50 / p99 (µs) | Cold Recovery (µs) | Footprint (KiB) |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `MemoryDurableHost` | `single_hot_key` | RAM only, `0 fsync` (**volatile — state lost on restart**) | `2 / 101` | `3 / 210` | `0 / 355` | `1 / 40` | `2` (empty) | `0.0` |
| `SqliteDurableHost` | `single_hot_key` | SQLite `WAL` + verified `PRAGMA synchronous = FULL` | `830 / 5,531` | `1,513 / 3,253` | `30 / 62` | `784 / 6,609` | `1,302` | `120.0` |
| `AsyncSqliteDurableHost` | `single_hot_key` | SQLite `WAL` + `FULL` + group-commit writer thread | `2,437 / 9,877` | `3,685 / 8,536` | `320 / 8,223` | `4,362 / 9,244` | `10,012` | `1,665.5` |
| `ClusterDurableHost (3v)` | `single_hot_key` | 3-voter Multi-Paxos TCP+mTLS + `F_FULLFSYNC` WAL + `redb` `WalBackedCheckpoint` (1 shard) | `46,470 / 122,897` | `82,617 / 218,341` | `79,681 / 166,013` | `77,686 / 213,022` | `1,063,996` | `1,160.0` |
| `MemoryDurableHost` | `many_keys_16` | RAM only, `0 fsync` (**volatile — state lost on restart**) | `2 / 157` | `4 / 50` | `0 / 4` | `2 / 30` | `2` (empty) | `0.0` |
| `SqliteDurableHost` | `many_keys_16` | SQLite `WAL` + verified `PRAGMA synchronous = FULL` | `806 / 4,087` | `1,912 / 7,513` | `56 / 274` | `921 / 6,107` | `2,495` | `120.0` |
| `AsyncSqliteDurableHost` | `many_keys_16` | SQLite `WAL` + `FULL` + group-commit writer thread | `1,057 / 8,453` | `1,688 / 9,647` | `124 / 277` | `1,611 / 3,276` | `15,287` | `1,894.5` |
| `ClusterDurableHost (3v)` | `many_keys_16` | 3-voter Multi-Paxos TCP+mTLS + `F_FULLFSYNC` WAL + `redb` `WalBackedCheckpoint` (4 shards) | `30,815 / 109,045` | `35,351 / 148,566` | `32,053 / 79,499` | `60,880 / 150,649` | `1,325,315` | `1,908.9` |

## Practical Engineering Trade-Offs

1. **Duplicate replay cost**: On SQLite, duplicate detection is a pure indexed read (~`30–56 µs` p50, zero `fsync`), whereas `ClusterDurableHost::admit` replicates through consensus to guarantee linearizability across failovers (`~32–80 ms` single-stream `dev` latency on macOS `F_FULLFSYNC`, amortized under concurrent multi-key batching).
2. **`SqliteDurableHost` vs `AsyncSqliteDurableHost`**: A single sequential writer pays slightly more per-op coordination latency on `AsyncSqliteDurableHost` due to the dedicated group-commit channel handoff, while multi-client Tokio workloads win dramatically by amortizing one `fsync` across up to 64 concurrent turns and serving reads concurrently from the WAL read pool.
3. **Single hot key vs many keys**: On `ClusterDurableHost`, spreading 16 rooms across 4 shards reduces median commit latency (`82.6 ms -> 35.4 ms`) and enables parallel multi-shard scaling (`bench_0`). Cold recovery time on a 3-node cluster includes mTLS handshake, peer reconnection, WAL replay, and leader election across all voters (~`1.06–1.33 s`).
4. **PostgreSQL and Redis (`ServerPostgres` / `ServerRedis`)**:
   - `PostgresDurableHost` is verified against live PostgreSQL 17 in the CI `backends` job (`cargo relega test backends`); local latency numbers are intentionally omitted here rather than fabricated because no external PostgreSQL server is running on this workstation.
   - `RedisStore` is a KV-only backend without two-transaction `DurableHost` support (`EntityStorageSpec::validate()` rejects `ServerRedis` for `RequiredStorageGuarantees::local_durable()` before any event is admitted).
