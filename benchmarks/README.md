# Relega Benchmarks & Local Mock Telegram Bot API

`relega-bench` provides:

1. **Internal subsystem microbenchmarks (`I1..I9`)** covering `relega-telegram-types` JSON decode & tagged codecs, `relega-core` `StyledText` UTF-16 splitting, static `Router`/`BotCommands`/`TurnScope`, real `relega-tokio::Registry` and `RequestQueue`, `relega-flow::DialogEngine`, `relega-i18n`, `relega-telegram-webapp`, the SQLite durability ladder, and `relega-cluster` binary codecs + CRC32.
2. **End-to-end Telegram bot scenarios (`S1..S6`)** over real HTTP loopback against a local mock Bot API server:
   - **S1:** Stateless floor (32 commands + callback + audit middleware, Webhook & Long Polling, Zero-latency & WAN profiles)
   - **S2:** Multi-step 3-stage FSM conversation (In-memory vs SQLite WAL+FULL)
   - **S3:** Noisy neighbor & group-chat head-of-line isolation (`by_chat_and_sender` vs `by_chat`)
   - **S4:** Edge security rejection (`401`/`413`), overload backpressure (`503`), and post-burst recovery
   - **S5:** Priority `pre_checkout_query` lane vs bulk broadcast saturation (`RequestQueue`)
   - **S6:** Durability price (`AckBoundary::InMemory` vs `AckBoundary::Logged` SQLite WAL+FULL + duplicate webhook dedup)
3. **Standalone local Mock Bot API & open-loop load generator (`relega-bench mock`)** so external Telegram bot frameworks (`teloxide`, `telers`, `paperplane-tg`, `tgbot`, `aiogram`, `grammY`, `telego`) can be benchmarked under identical polling or webhook conditions.

## Running Relega Benchmarks

```sh
# Internal subsystem microbenchmarks (I1..I9)
cargo relega bench internal

# End-to-end Relega bot scenarios (S1..S6)
cargo relega bench scenarios

# Cluster scale, heavy-actor isolation, and live auto-migration
cargo relega bench cluster

# Dispatch Future-size microprobe
cargo relega bench dispatch

# Run everything
cargo relega bench all
```

Or invoke the binary directly for filtering, WAN profiles, and JSON export:

```sh
cargo run --locked --release -p relega-bench --bin relega-bench -- internal --filter codec
cargo run --locked --release -p relega-bench --bin relega-bench -- scenarios --scenario s1 --profile wan --json /tmp/s1-wan.json
```

## Benchmarking External Telegram Bots (`teloxide`, `telers`, `aiogram`, `grammY`, ...)

### Webhook comparison (open-loop load driver)

1. Start your target bot pointing its Bot API base URL at `http://127.0.0.1:8081` and listening for webhooks on e.g. `http://127.0.0.1:8080/webhook`.
2. Run the mock Bot API + open-loop webhook load driver:

```sh
cargo run --locked --release -p relega-bench --bin relega-bench -- mock \
  --listen 127.0.0.1:8081 \
  --accept-any-token \
  --mode webhook-load \
  --webhook-url http://127.0.0.1:8080/webhook \
  --secret my-webhook-secret \
  --count 2000 \
  --chats 200 \
  --rate 500 \
  --max-connections 40 \
  --profile zero
```

### Long Polling comparison

1. Run the mock server in `polling-load` mode (it waits for the bot's first `getUpdates` call before injecting the workload and starting the clock):

```sh
cargo run --locked --release -p relega-bench --bin relega-bench -- mock \
  --listen 127.0.0.1:8081 \
  --accept-any-token \
  --mode polling-load \
  --count 2000 \
  --chats 200 \
  --profile wan
```

2. Start your target bot configured with Bot API URL `http://127.0.0.1:8081`.

### Passive server mode

Start `--mode serve` and inspect live metrics anytime at `GET http://127.0.0.1:8081/_bench/stats`.
