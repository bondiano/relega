# Cross-Framework Telegram & Discord Benchmarks (B01 Protocol)

Reproducible loopback comparison harness and strict benchmark methodology for comparing Relega against native Telegram and Discord frameworks without mixing incomparable modes.

The machine-readable rules live in [`protocol.json`](./protocol.json) and are enforced automatically by [`benchmarks/tests/compare_protocol.rs`](../tests/compare_protocol.rs).

---

## 1. Separated Non-Comparable Tracks

Results from different tracks **must never** be combined into one ranking table:

| Track ID | Channel & Transport | Mandatory Security Work | Identical Useful Work | Allowed ACK Boundaries | Persistence Pairings |
|---|---|---|---|---|---|
| `telegram_webhook` | Telegram HTTP POST webhook | Constant-time `X-Telegram-Bot-Api-Secret-Token` check on every request | 70% `/ping` -> `sendMessage`, 30% `callback_query` -> `answerCallbackQuery` across `N` chats | `ack_after_enqueue_bounded` or `ack_after_reply_complete` (matched per pair) | `memory` vs `memory`, `sqlite_wal` vs `sqlite_wal` |
| `telegram_polling` | Telegram `getUpdates` long polling | Authenticated Bot API calls | Same 70% text + 30% callback workload | `on_complete_barrier`, `in_memory_pipelined`, or `durable_pipelined` (reported separately) | `memory` vs `memory`, `sqlite_wal` vs `sqlite_wal` |
| `discord_gateway` | Discord WebSocket Gateway | Full `HELLO`/`IDENTIFY`/`HEARTBEAT` & sequence tracking | Synthetic `INTERACTION_CREATE` (slash + component) -> initial response / followup | `initial_callback_within_3s_deadline` or `auto_defer_plus_followup` | `memory` vs `memory`, `sqlite_wal` vs `sqlite_wal` |
| `discord_http_interactions` | Discord HTTP Interactions webhook | Mandatory Ed25519 signature + timestamp verification on every POST | Synthetic HTTP POST Interaction (`PING`, slash, component) -> HTTP 200 response | `sync_http_200_interaction_response` or `deferred_http_200_plus_followup` | `memory` vs `memory`, `sqlite_wal` vs `sqlite_wal` |

> **Why separate Poise/Serenity and Twilight on Discord?** Poise/Serenity runs on Gateway, while Twilight can run on Gateway or HTTP Interactions; each competitor is benchmarked strictly inside the track(s) matching its transport and ACK boundary.

---

## 2. Measurement, Warmup, Repeats, and Metrics

Every published comparison report MUST record:
- **Warmup**: `200` warmup requests per framework/mode, discarded before measurement.
- **Repeats**: **at least 5 independent runs (`min_runs = 5`)**, keeping raw per-run JSON alongside summary `median`, `min`, `max`, and `iqr_pct`.
- **Versions & Environment**: `relega_version`, `relega_commit`, `competitor_name`, `competitor_version`, `runtime_version`, `rustc_version`, `os`, `cpu_model`, `ram_gb`.
- **Required Metrics**:
  - Throughput: `throughput_ops_s`
  - Latency: `p50`, `p95`, `p99`, `p99_9` (ms)
  - Process resources: `cpu_user_ms`, `cpu_sys_ms`, `peak_rss_kb`
  - Delivery integrity: `expected_replies`, `delivered_replies`, `dropped_updates`, `duplicate_replies`, `errors`

---

## 3. Automatic Invalidation Rules

A sample or comparison is **INVALID** (and must be rejected, never published as a speedup) if **any** of the following holds:
1. `delivered_replies < expected_replies` (missing replies or early abort)
2. `dropped_updates > 0`
3. `duplicate_replies > 0`
4. `errors > 0`
5. Webhook / HTTP Interactions signature verification disabled
6. Fewer than `5` repeated runs
7. Mismatched ACK boundary or mismatched persistence mode between compared frameworks

---

## 4. Current Telegram Comparison Bots

- `relega-bot` (Tokio + Axum + per-chat actors + constant-time webhook secret check + `PollingAckMode::{OnCompleteBarrier, InMemoryPipelined, DurablePipelined}`)
- `teloxide-bot` (`teloxide` 0.17.0)
- `telers-bot` (`telers` 1.0.0-beta.13)
- `paperplane-bot` (`paperplane-tg` 1.1.0)
- `grammy-bot` (`grammy` 1.48.1 on Bun)
- `aiogram-bot` (`aiogram` 3.34.0 on Python / `uv`)

### Prerequisites

- Rust toolchain (`cargo`)
- `bun` (for `grammy-bot`: run `bun install` inside `benchmarks/compare/grammy-bot`)
- `uv` (for `aiogram-bot`: run `uv sync` inside `benchmarks/compare/aiogram-bot`)

### Run

```sh
COUNT=5000 CHATS=200 CONNS=40 ./benchmarks/compare/run.sh
```

JSON reports and per-bot logs are written to `benchmarks/compare/results/` (gitignored), followed by Relega's internal scenario suite (`S1..S6`, including S3 noisy-neighbor isolation and S6 SQLite durability cost).
