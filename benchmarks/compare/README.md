# Cross-Framework Telegram Bot Benchmarks

Reproducible loopback HTTP comparison harness driving six Telegram bot frameworks against the exact same `relega-bench mock` Bot API server:

- `relega-bot` (`relega` 0.3, Tokio + Axum + per-chat actors + constant-time webhook secret check + `PollingAckMode::{OnCompleteBarrier, InMemoryPipelined, DurablePipelined}`)
- `teloxide-bot` (`teloxide` 0.17.0)
- `telers-bot` (`telers` 1.0.0-beta.13)
- `paperplane-bot` (`paperplane-tg` 1.1.0)
- `grammy-bot` (`grammy` 1.48.1 on Bun)
- `aiogram-bot` (`aiogram` 3.34.0 on Python / `uv`)

## Prerequisites

- Rust toolchain (`cargo`)
- `bun` (for `grammy-bot`: run `bun install` inside `benchmarks/compare/grammy-bot`)
- `uv` (for `aiogram-bot`: run `uv sync` inside `benchmarks/compare/aiogram-bot`)

## Run

```sh
COUNT=5000 CHATS=200 CONNS=40 ./benchmarks/compare/run.sh
```

JSON reports and per-bot logs are written to `benchmarks/compare/results/` (gitignored), followed by Relega's full internal scenario suite (`S1..S6`, including S3 noisy-neighbor isolation and S6 SQLite durability cost).
