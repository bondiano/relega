# Native Telegram (T06) & Discord (D07) Hot-Path Profiling and Optimization Report

> Reproducible test harness: `benchmarks/tests/sdk_profiling_t06_d07.rs`
> Command: `cargo test --locked --release -p relega-bench --test sdk_profiling_t06_d07 -- --test-threads=1 --nocapture`

## 1. Telegram Profiling & Optimization (T06)

### Bottleneck Diagnosis

Profiling both Telegram ingress modes (`polling-durable-pipelined` and `webhook`) showed a sharp split:

1. **Durable SQLite polling (`benchmarks/compare/relega-bot/src/main.rs`)** was dominated by synchronous per-update `SqliteDurableHost::admit` executed directly inside an `async fn` on Tokio worker threads — paying one full SQLite `BEGIN IMMEDIATE ... fsync` per update while blocking worker threads.
2. **Webhook hot path (`WebhookHandle::handle_body` + `Registry` + `BotRouter`)** is already ~1M ops/s on local mock transport, dominated by JSON parsing (`serde_json::from_slice::<Update>`, `p50 = 0.62 us`, `p99 = 0.83 us`) and HTTP I/O rather than small-table routing.

### Evaluated Changes (One Optimization at a Time, Identical Durability & ACK Guarantees)

#### T06-1 — ACCEPTED: Group-Commit `AsyncSqliteDurableHost` in `SqlitePollingIngress`

- **Change**: Replaced synchronous `SqliteDurableHost::open(&db_path)` with `AsyncSqliteDurableHost::open_with_config(&db_path, GroupCommitConfig::new().with_max_batch(64))` in `benchmarks/compare/relega-bot/src/main.rs`.
- **Guarantees preserved**: Identical SQLite `WAL` + verified `PRAGMA synchronous = FULL`, `DeliveryPolicy::EffectivelyOnce`, per-update `SAVEPOINT` error isolation, monotonic `confirm_source_offset`, zero dropped updates (`256/256` accepted across 16 chats in every repeat).
- **Measured BEFORE vs AFTER (3 repeats, 256 concurrent updates / 16 chats, release build)**:

| Run condition | BEFORE (`SqliteDurableHost` sync) | AFTER (`AsyncSqliteDurableHost` group-commit) | Speedup / p99 Delta |
| --- | --- | --- | --- |
| Quiet host median (`--test-threads=1`) | **15,356.0 ops/s** (p99 **5.56 ms**, wall 16.67 ms) | **120,216.0 ops/s** (p99 **1.80 ms**, wall 2.13 ms) | **7.83× throughput**, **3.09× lower p99** |
| Loaded host median (contended CPU/disk) | **1,037.0 ops/s** (p99 **57.81 ms**, wall 246.87 ms) | **11,695.4 ops/s** (p99 **13.43 ms**, wall 21.89 ms) | **11.28× throughput**, **4.30× lower p99** |
| Lost updates / offset mismatches | 0 / 0 | 0 / 0 | Unchanged (exact parity) |

#### T06-2 — REJECTED: Replacing 3-route declarative `BotRouter` with `CommandTable` in `relega-compare-bot`

- **Candidate**: Swapping `.on(command("ping"), on_cmd)` in the 3-route benchmark bot for `.on_commands(|t| t.on("ping", on_cmd))`.
- **Measured data (600 updates, 3 repeats, release build, zero lost answers across all variants)**:
  - Pure `serde_json::from_slice::<Update>`: `1,375,490.6 ops/s` (`p50 = 0.62 us`, `p99 = 0.83 us`).
  - Declarative `BotRouter` (3 routes): median **887,520.1 ops/s** (`p99 = 1.5 us`), 600/600 replies.
  - Indexed `CommandTable` (1 command + 2 routes): median **826,731.0 ops/s** (`p99 = 2.4 us`), 600/600 replies.
  - Manual `Plugin`: median **881,595.8 ops/s** (`p99 = 1.6 us`), 600/600 replies.
- **Decision**: **Rejected** for the 3-route bot — hashing a single command adds slight overhead relative to a direct branch and yields no p99 improvement (`CommandTable` remains valuable for large bots with dozens of commands, as documented in `crates/core/src/router.rs`).

---

## 2. Discord Profiling & Optimization (D07)

### Separated Stage Breakdown (Gateway vs Routing vs Slow HTTP)

All stages are measured independently on a 64-slash-command + 16-component `DiscordRouter`:

1. **Stage A — Gateway decode** (`InteractionEnvelope::from_json`, 8,000 interactions across 4 shards):
   - Quiet release run: **2,328,401.9 ops/s** (`p50 = 0.33 us`, `p99 = 1.42 us`).
2. **Stage B — Router dispatch & `WaitRegistry` check** (4,000 interactions per route, zero-latency mock HTTP):
   - BEFORE optimization (`O(N)` linear scan over 64 `SlashEntry` vectors + unconditional `Mutex::lock` + `cid.to_owned()` in `WaitRegistry::try_fulfill`):
     - `tail_slash_64` (`/cmd_63`, 64th command): median **743,373.5 ops/s** (`p50 = 1.25 us`, `p99 = 1.83 us`).
     - `comp_wait_check` (`btn_0:1`, 0 active waiters): median **867,404.6 ops/s** (`p50 = 1.08 us`, `p99 = 1.46 us`) — tail slash command ran **16.7% slower** than component lookup strictly due to `O(N)` linear scanning.
3. **Stage C — Multi-shard (4 shards × 40 interactions = 160) under Slow HTTP (`120 ms` simulated callback RTT, 2.2s auto-defer armed)**:
   - Gateway decode stays cleanly separated (`p99 = 2.38 us`) from HTTP callback RTT (`p50 = 123.00 ms`, `p99 = 123.10 ms`, total wall `123.31 ms`).
   - Initial ACK within Discord's 3-second deadline: **100%** (`160/160`).
   - `missed_deadlines = 0`, `duplicate_acks = 0`, `unknown_acks = 0`.

### Evaluated Changes (One Optimization at a Time)

#### D07-1 — ACCEPTED (lock-free fast-path & cancellation safety): `WaitRegistry` `AtomicUsize` guard

- **Change**: Added `active_waiters: AtomicUsize` (synchronized with `Mutex` mutations via `Release`/`Acquire`) + drop-safe RAII `WaitCleanup` guard in `crates/discord/src/router.rs`.
- **Single-threaded impact**: Neutral within measurement noise (`850,965.7 ops/s` vs `867,404.6 ops/s`, `p99 = 1.46 us` vs `1.46 us`), because uncontended `parking_lot::Mutex` (~20–30 ns) is small relative to `Ctx` construction + JSON reply encoding (~1.1 us).
- **Why kept**: Eliminates global `Mutex` contention and per-interaction `String` heap allocation on every component/modal interaction across concurrent multi-shard tasks when zero inline waiters exist, while fixing a dropped-future entry leak in `wait_for`.

#### D07-2 — ACCEPTED: `O(1)` `HashMap` routing indexes in `DiscordRouter`

- **Change**: Replaced linear scans over `slash_handlers`, `context_handlers`, `modal_handlers`, and `autocomplete_handlers` in `crates/discord/src/router.rs` with `O(1)` `HashMap` indexes preserving first-registered precedence (`entry(...).or_insert(idx)`), while simplifying the router struct (`-38` lines net).
- **Impact**: Eliminates the 16.7% tail penalty on 64-command routers (`tail_slash_64` p50 now matches `head_slash_0` and `comp_wait_check` within 0–3%), with zero regression on `ack_race_and_deadline` (5/5 PASS), zero missed 3s deadlines, and zero duplicate initial callbacks under 4-shard slow HTTP.
