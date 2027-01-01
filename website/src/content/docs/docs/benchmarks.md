---
title: "Benchmarks & Framework Comparison"
description: "Reproducible local loopback Telegram Bot API benchmarks comparing Relega against teloxide, telers, paperplane-tg, grammY, and aiogram, plus noisy-neighbor isolation (S3) and crash-safe durability cost (S6)."
sidebar:
  label: "Benchmarks & Comparison"
---

Relega ships a standalone, reproducible local mock Telegram Bot API and open-loop load driver (`relega-bench`) alongside identical benchmark bots for five major Telegram frameworks in [`benchmarks/compare/`](https://github.com/bondiano/relega/tree/main/benchmarks/compare):

- **Relega 0.3** (Rust, `relega-axum` + `relega-tokio` per-chat actor mailboxes + constant-time secret verification + `PollingAckMode::{OnCompleteBarrier, InMemoryPipelined, DurablePipelined}`)
- **teloxide 0.17.0** (Rust, `axum` webhook spawning tasks + `Dispatcher` polling)
- **telers 1.0.0-beta.13** (Rust, `webhooks-axum` `UpdatesHandler` + `Dispatcher` polling)
- **paperplane-tg 1.1.0** (Rust, `webhook().background(true)` + `run_polling`)
- **grammY 1.48.1** (TypeScript on Bun 1.4.4, `Bun.serve` webhook + `bot.start()` polling)
- **aiogram 3.34.0** (Python on CPython 3.14.10 / `uv`, `aiohttp` webhook + `dp.start_polling`)

## Hardware & Methodology

The cross-framework tables report the Relega 0.3 run. The [comparison bot](https://github.com/bondiano/relega/blob/main/benchmarks/compare/relega-bot/Cargo.toml) uses path dependencies, so rerunning the script measures the code in your checkout. The v0.4.0 cluster results come from a separate test, listed below. Run the following command at the repository root with Rust, Bun, `uv` and `nc` installed.

```sh
COUNT=5000 CHATS=200 CONNS=40 ./benchmarks/compare/run.sh
```

| Parameter | Value |
| --- | --- |
| Machine | Apple M4 Max (16 CPU cores, 64 GB unified memory, macOS) |
| Toolchains | Rust `1.100.1` (`--release`), Bun `1.4.4`, CPython `3.14.10` (`uv`) |
| Workload | `5,000` updates across `200` distinct private chats: 70% `/ping` text commands (`sendMessage`) + 30% `act:*` callback queries (`answerCallbackQuery`) |
| Network profile | Zero-latency loopback HTTP (`127.0.0.1`), `40` concurrent webhook connections (Telegram's default `max_connections`) |
| Completion requirement | Every framework must deliver `5,000 / 5,000` correlated outbound Bot API replies (`complete=true`) |

Because every bot talks over real loopback HTTP to the exact same `relega-bench mock` server, serialization, routing, HTTP client pooling, webhook ingress, and scheduling overhead are all included in the measurement.

## Cross-Framework Webhook Benchmark

Webhook delivery is the standard production ingress for high-throughput Telegram bots.

| Framework | Runtime | Throughput | E2E p50 / p95 / p99 | HTTP 200 ACK p50 / p95 / p99 |
| --- | --- | ---: | --- | --- |
| **Relega 0.3** | Rust `1.100.1` (Tokio + Axum + per-chat actors) | **62,207 rps** | **47.90 ms / 70.84 ms / 72.84 ms** | **490.3 us / 1.27 ms / 1.85 ms** |
| **teloxide 0.17.0** | Rust `1.100.1` (Tokio + Axum) | 61,076 rps | 45.49 ms / 71.77 ms / 73.75 ms | 549.1 us / 1.14 ms / 2.06 ms |
| **paperplane-tg 1.1.0** | Rust `1.100.1` (Tokio + Axum) | 52,857 rps | 52.03 ms / 83.74 ms / 86.24 ms | 636.6 us / 1.29 ms / 2.00 ms |
| **telers 1.0.0-beta.13** | Rust `1.100.1` (Tokio + Axum) | 46,609 rps | 56.48 ms / 93.31 ms / 96.76 ms | 734.9 us / 1.35 ms / 3.36 ms |
| **grammY 1.48.1** | Bun `1.4.4` (`Bun.serve`) | 38,085 rps | 70.68 ms / 119.00 ms / 123.01 ms | 862.8 us / 1.59 ms / 2.82 ms |
| **aiogram 3.34.0** | CPython `3.14.10` (`aiohttp`) | 4,062 rps | 586.33 ms / 1,125.52 ms / 1,210.68 ms | 9.16 ms / 10.89 ms / 47.01 ms |

Key observations:

- Relega leads webhook throughput (**62,207 rps**) and end-to-end p99 (**72.84 ms**) even with constant-time `X-Telegram-Bot-Api-Secret-Token` validation, streaming body-cap enforcement, and strict per-chat FIFO actor isolation enabled on every request.
- Compared to `aiogram 3.34.0`, Relega sustains **15.3x** higher webhook throughput with **16.6x** lower E2E p99 latency.
- Compared to `grammY 1.48.1` on Bun, Relega delivers **1.63x** higher throughput and **1.69x** lower E2E p99 while enforcing bounded mailboxes and zero shared-state data races.

## Cross-Framework Long-Polling Benchmark

In long-polling mode (`getUpdates`, batch size 100), framework behavior differs sharply depending on **when `offset` is acknowledged**. Starting in v0.3.0, `relega-tokio::Polling` exposes three explicit `PollingAckMode` strategies so you can choose the exact durability/throughput point your workload needs:

| Framework | Runtime | Throughput | E2E p50 / p95 / p99 | Offset Acknowledgment Behavior |
| --- | --- | ---: | --- | --- |
| **Relega 0.3 (`InMemoryPipelined { max_in_flight: 512 }`)** | Rust `1.100.1` | **78,996 rps** | **41.08 ms / 61.50 ms / 63.12 ms** | Advances `offset` after bounded actor mailbox admission (backpressure without skipping; drains on `Ctrl+C`) |
| **paperplane-tg 1.1.0** | Rust `1.100.1` | 53,185 rps | 52.40 ms / 90.54 ms / 93.68 ms | Advances `offset` immediately and dispatches asynchronously |
| **teloxide 0.17.0** | Rust `1.100.1` | 40,242 rps | 67.27 ms / 119.07 ms / 123.74 ms | Fire-and-forget batch dispatch |
| **telers 1.0.0-beta.13** | Rust `1.100.1` | 21,456 rps | 125.33 ms / 223.43 ms / 232.87 ms | Spawns detached tasks per update |
| **grammY 1.48.1** | Bun `1.4.4` | 18,909 rps | 136.38 ms / 253.76 ms / 262.47 ms | Single-threaded JS polling loop |
| **Relega 0.3 (`DurablePipelined { max_in_flight: 512 }` + SQLite WAL/FULL)** | Rust `1.100.1` | **11,115 rps** | **299.14 ms / 434.93 ms / 447.60 ms** | Advances `offset` after `Tx1` SQLite WAL+FULL `DurableIngress::admit` with contiguous completed-prefix checkpoint |
| **Relega 0.3 (`OnCompleteBarrier`, default)** | Rust `1.100.1` | 6,654 rps | 354.15 ms / 721.50 ms / 750.98 ms | **Safe-offset barrier**: waits for batch admission/completion before advancing `offset` |
| **aiogram 3.34.0** | CPython `3.14.10` | 4,196 rps | 626.14 ms / 1,157.28 ms / 1,186.49 ms | Python `asyncio` polling loop |

Choosing the right `PollingAckMode`:

- **`InMemoryPipelined { max_in_flight }`** reaches **78,996 rps** (**1.49x** faster than `paperplane-tg`, **1.96x** faster than `teloxide`) with bounded in-flight concurrency, per-chat FIFO isolation, and clean `Ctrl+C` drain; unfinished RAM turns are lost on `SIGKILL`.
- **`DurablePipelined { max_in_flight }`** writes every update through SQLite `WAL` + `synchronous=FULL` `DurableIngress::admit` before advancing Telegram's `offset`, sustaining **11,115 durable updates/sec** while surviving `SIGKILL` with zero lost updates and tracking a contiguous completion checkpoint (`Running::completed_offset()`).
- **`OnCompleteBarrier`** remains the conservative default when no `DurableIngress` is attached and strict batch-by-batch completion before offset acknowledgment is desired.

## Noisy-Neighbor Isolation (S3), Backpressure (S4), Priority Lanes (S5) & Durability Cost (S6)

Raw stateless RPS only measures empty echo handlers. Production bots break under slow neighbors, payment deadlines during broadcasts, overload storms, and crash-safe persistence. Relega's built-in `relega-bench scenarios --scenario all --profile zero` suite measures all six end-to-end scenarios directly over loopback HTTP:

| Scenario | Updates / Replies | Throughput | Healthy E2E p50 / p95 / p99 | RSS | Key Metric / Outcome |
| --- | ---: | ---: | --- | ---: | --- |
| `S1-webhook-zero` | 1,000 / 1,000 | 41,818 rps | 12.83 ms / 21.19 ms / 21.77 ms | 30 MiB | 32 commands + callback + audit middleware; HTTP 200 ACK p50/p99 = 995 us / 1.83 ms |
| `S1-polling-zero` | 1,000 / 1,000 | 9,174 rps | 61.45 ms / 108.57 ms / 108.88 ms | 34 MiB | `getUpdates` calls = 10, `max_offset = 901` |
| `S2a-fsm-memory` | 1,500 / 1,500 | 43,416 rps | 5.24 ms / 14.30 ms / 15.06 ms | 39 MiB | 500 users x 3-step FSM in RAM actors |
| `S2b-fsm-sqlite` | 180 / 180 | 11,555 rps | 4.32 ms / 8.02 ms / 8.48 ms | 41 MiB | 60 users x 3-step FSM with SQLite WAL+FULL `get` + `set` per turn |
| `S3a-hol-cross-chat` | 206 / 206 | 375 rps | **2.93 ms / 3.86 ms / 3.95 ms** | 42 MiB | Noisy neighbor p50 = `366.64 ms`; healthy chats unaffected (**93x** faster) |
| `S3b-group-by-chat-sender` | 41 / 41 | 289 rps | **3.77 ms / 5.96 ms / 6.63 ms** | 42 MiB | `by_chat_and_sender` isolates User B from blocking User A in the same group |
| `S3b-group-by-chat-only` | 41 / 41 | 271 rps | 130.26 ms / 132.81 ms / 134.40 ms | 42 MiB | `by_chat` suffers full head-of-line stall (**34.5x** slower for User B) |
| `S4-overload-backpressure` | 230 / 66 | 585 rps | **2.67 ms / 4.06 ms / 4.18 ms** | 42 MiB | Edge rejects `401=20`, `413=10`; sheds storm `503=164` while keeping admitted turns sub-5 ms |
| `S5a-priority-reserve` | 20 / 20 | 749 rps | **2.67 ms / 3.76 ms / 4.13 ms** | 43 MiB | `pre_checkout_query` under broadcast flood: `expired(>10s) = 0`, `bulk_sent = 40` |
| `S5b-flat-queue` | 20 / 20 | 20 rps | 989.57 ms / 990.23 ms / 990.23 ms | 43 MiB | Same load without priority lane: **370x** slower payment checkout latency |
| `S6a-ack-inmemory` | 80 / 80 | 11,684 rps | 4.12 ms / 5.68 ms / 5.77 ms | 43 MiB | `AckBoundary::InMemory`: HTTP 200 ACK p50/p99 = **0.96 ms / 2.64 ms** |
| `S6b-ack-logged-sqlite` | 40 / 40 | **2,763 rps** | 10.92 ms / 13.76 ms / 14.05 ms | 45 MiB | `AckBoundary::Logged` (SQLite WAL+FULL + dedup + outbox): HTTP 200 ACK p50/p99 = **1.60 ms / 4.30 ms**, `dup_turns = 0` |

### What S3, S5, and S6 Prove

1. **Noisy-Neighbor Isolation (S3):** Per-chat and per-`(chat, sender)` mailboxes keep healthy users at **2.93–3.77 ms p50** while a slow handler stalls at **366.64 ms** (cross-chat) or **130.26 ms** (same group without sender keying).
2. **Payment Deadline Protection (S5):** Telegram expires `pre_checkout_query` after 10 seconds. Reserving a priority lane in `RequestQueue` cuts checkout p99 from **990.23 ms** to **4.13 ms** under active bulk broadcast traffic.
3. **Price of Durability (S6):** Switching from `AckBoundary::InMemory` to crash-safe `AckBoundary::Logged` (SQLite `WAL` + `synchronous=FULL` admission, durable outbox, and zero-duplicate replay) adds only **+0.64 ms** to webhook HTTP `200` ACK p50 (`0.96 ms` to `1.60 ms`) while sustaining **2,763 durable updates/sec** on a single embedded database file.

## v0.4.0 Live Multi-Node Cluster Benchmarks (mTLS 1.3 + `F_FULLFSYNC` + `redb`)

Measured on Apple M4 Max (`rustc 1.100.1`, `--release`, real TCP + mutual TLS 1.3, strict `F_FULLFSYNC` WAL disks, and ACID `redb` shard stores via [`crates/cluster-store/tests/cluster_store_bench.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-store/tests/cluster_store_bench.rs)):

| Scenario | v0.3.0 Baseline | v0.4.0 Result | Latency (p50 / p99) | Notes |
| --- | ---: | ---: | --- | --- |
| 3-voter steady commit (1 shard, WAL) | 741.5 ops/s | **2,825.0 ops/s** (`3.81×`) | 13.88 ms / 16.70 ms | Pipelined Multi-Paxos + binary Wire v3 + `NodeGroupWal` |
| 3-voter steady commit (1 shard, `redb`) | — | **2,696.1 ops/s** (`3.64×`) | 12.74 ms / 17.31 ms | Full ACID `redb` materialization |
| 3-voter multi-shard (64 shards `redb` / 256 shards WAL) | 188.8 ops/s (8 shards) | **1,163.4 / 1,238.4 ops/s** | 26.63 / 25.74 ms p50 | Shared `NodeGroupWal` coalescing |
| Multi-voter concurrent writes (all 3 voters) | 45.3 ops/s | **2,889.9 ops/s** (`63.8×`) | 10.65 ms / 16.68 ms | **11.8%** degradation vs single leader (`3,276.8 ops/s`) |
| Quorum `ReadIndex` (pure linearizable reads) | 28.0 ops/s (`Barrier`) | **6,036.8 ops/s** (`215×`) | **0.13 ms / 0.48 ms** | **`0` WAL writes, `0` `fsync`** |
| 50,000-key (`544 MiB` `redb`) streaming snapshot | >16 MiB OOM/halted | **36.6 MiB/s** (`14.85 s`) | Write p99 `14.37 -> 21.43 ms` | Priority wire lanes prevent consensus head-of-line stall |
| 10-minute continuous soak (`RELEGA_SOAK_SECS=600`) | — | **22,009 ops** | Flat under rotating partitions | **26** constant FDs, **19.3 MiB** final RSS, **11.77 MiB** disk |

The table measures quorum `ReadIndex` on a steady leader. For these semantics leave `leader_lease_ticks = None`. A nonzero value enables `LeaderLease` reads subject to timing assumptions. See the [cluster guide](/relega/docs/cluster/).

## Reproduce Locally

```sh
# 1. Full cross-framework comparison + Relega S1..S6 scenarios
COUNT=5000 CHATS=200 CONNS=40 ./benchmarks/compare/run.sh

# 2. Only Relega internal scenarios (S1..S6)
cargo run --release -p relega-bench -- scenarios --scenario all --profile zero

# 3. Internal microbenchmarks (I1..I10: codec, registry, sqlite, crc32)
cargo run --release -p relega-bench -- internal

# 4. Honest live mTLS + F_FULLFSYNC + redb cluster benchmarks & soak
cargo test --locked --release -p relega-cluster-store --test cluster_store_bench -- --ignored --nocapture
```

Every comparison bot lives in [`benchmarks/compare/`](https://github.com/bondiano/relega/tree/main/benchmarks/compare) and can be inspected, modified, or extended with additional frameworks against `relega-bench mock`.
