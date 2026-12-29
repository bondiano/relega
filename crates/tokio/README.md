# relega-tokio

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Runtime](https://img.shields.io/badge/runtime-Tokio%20actors-26A5E4)](https://github.com/bondiano/relega/blob/main/crates/tokio/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Per-key supervised actor registry, bounded FIFO mailboxes, scheduler, and optional Telegram Bot API 10.5 runtime (long polling, webhook core, multi-bot hosting, draft streaming, priority outbound queue, and checkpointed broadcasts) on an application-owned Tokio runtime.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/tokio.png" alt="relega-tokio — cosmic electrical relay feeding three glowing vertical conduit mailboxes with queued FIFO orbs" width="220" />
  <br />
  <sub><em><code>relega-tokio</code> — per-key supervised actors, bounded FIFO mailboxes, polling, queues, and schedules on Tokio.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-tokio">Why</a> ·
  <a href="#application-events">Application events</a> ·
  <a href="#running">Running a Telegram bot</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#who-owns-state">State ownership</a> ·
  <a href="#what-polling-acknowledges">Polling &amp; acks</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a>
</p>

## Why relega-tokio?

Spawning an unbounded task per incoming update causes race conditions on shared chat state, memory exhaustion under burst traffic, and lost in-flight work on deploy; serializing everything through one global queue stalls every user whenever one chat blocks.

`relega-tokio` solves local actor concurrency on an application-owned Tokio runtime:

- **One bounded FIFO actor per active key.** Every active key owns one task, one bounded mailbox (`try_reserve` skips busy keys without stalling siblings), global in-flight semaphore permits, idle eviction, and restart budgets with quarantine ([ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/session-actors.md)).
- **Channel-neutral core, opt-in Telegram batteries.** With `default-features = false`, `relega-tokio` pulls zero Telegram or HTTP crates — powering WebSockets, Discord, and custom event streams through `Registry::keyed`.
- **Honest polling & webhook acknowledgment boundaries.** Polling advances its offset strictly across the contiguous admitted prefix, supports durable SQLite/cluster intake, and exposes `/healthz` plus graceful drain deadlines ([ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/polling.md)).
- **Production Telegram orchestration included.** Multi-bot hosting (`MultiBotPolling` / `MultiBotWebhook`), Bot API 10.5 `DraftRegistry` pre-mailbox cancellation, priority `RequestQueue` (including the 1000/s `paid_broadcast` lane), checkpointed `Broadcast`, and persistent `Scheduler` / `JobRunner`.

Use `relega-tokio` directly for custom non-Telegram event runtimes or via the [`relega`](https://github.com/bondiano/relega/blob/main/README.md) facade (`features = ["tokio"]`); HTTP webhook routing lives in [`relega-axum`](https://github.com/bondiano/relega/blob/main/crates/axum/README.md).

## It provides

- **Actor supervision & telemetry** — [`Registry`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/registry.rs) (`Registry::new`, `Registry::keyed`, `Registry::with_loader`, `try_dispatch`, `session(&key)`, `shutdown(grace)`), restart budgets & quarantine, health probes, structured `TelemetrySink`, flight recorder & route heatmap hooks, and opt-in Prometheus `MetricsSink` (`feature = "metrics"`)
- **Timers, waits & persisted schedules** — short-lived in-memory `wait` timers, background `Scheduler` / `JobRunner`, and opt-in `KvScheduleBackend` + `KvBroadcastCheckpointStore` (`feature = "storage"`)
- **Telegram runtime (`feature = "telegram"`, default)** — [`Polling`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/polling.rs) (`durable_ingress`, `cluster_ingress`, startup `setMyCommands` sync, static `allowed_updates`), framework-agnostic [`webhook`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/webhook.rs) core (`WebhookHandle`, `AckBoundary`), `DraftRegistry` for Bot API 10.5 `StoppedMessageGeneration` cancellation, multi-bot runtime (`multi_bot_registry`, `ActiveBot`, `MultiBotPolling`, `MultiBotWebhook`), priority outbound [`RequestQueue`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/queue.rs) (with automatic `paid_broadcast` 1000/s lane) and checkpointed [`Broadcast`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/broadcast.rs) (`broadcast_copy`), `RoleChecker`, inbound album assembly, `ChatActionGuard`, and Telegram session selectors

<a id="application-events"></a>

## Application events

Disable default features on both `relega-core` and `relega-tokio` to keep Telegram models and clients out of your dependency tree:

```toml
[dependencies]
relega-core = { path = "../relega/crates/core", default-features = false }
relega-tokio = { path = "../relega/crates/tokio", default-features = false }
tokio = { version = "1", features = ["rt", "macros"] }
```

```rust
let actors = Registry::keyed(program, Session::default, |event: &Input| {
    Some(event.conversation_id)
})
.start()?;
let ticket = actors.try_dispatch(event)?;
let outcome = ticket.await?;
```

- Returning `None` from the key selector rejects the event before spawning an actor, returning `Rejected<Input>.update` to the caller.
- Use `Registry::keyed_with_loader(program, load, route)` to load session state asynchronously (see [event tests](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/events.rs)).
- A ticket confirms admission into memory; dropping it stops observation while leaving queued work in the registry. Neither admission nor awaiting a ticket proves a remote client received a reply, nor does the loader automatically persist changes or deduplicate retries (see [acknowledgment boundaries](https://github.com/bondiano/relega/blob/main/docs/messaging.md#acknowledgments)).

<a id="running"></a>

## Running a Telegram bot

Enable `features = ["tokio"]` on the [`relega`](https://github.com/bondiano/relega/blob/main/README.md) facade (default `reqwest` provides HTTP; set `default-features = false, features = ["tokio"]` to plug in a custom transport — `relega-tokio` itself has no normal `reqwest` dependency):

```toml
[dependencies]
relega = { path = "../relega", features = ["tokio"] }
tokio = { version = "1", features = ["rt", "macros", "signal"] }
```

```rust
use relega::{runtime::{Polling, Registry}, update_info::UpdateKind};

let api = relega::telegram(std::env::var("BOT_TOKEN")?)?;
let actors = Registry::new(app(api.clone()), Session::default).start()?;
let mut running = Polling::new(api, actors)
    .allowed_updates([UpdateKind::Message])
    .start()?;

tokio::select! {
    result = running.wait() => result?,
    signal = tokio::signal::ctrl_c() => {
        running.stop();
        running.wait().await?;
        signal?;
    }
}
```

> **Note:** `Polling::new` deletes the bot's webhook on startup — use a dedicated test bot token against Telegram. The [echo example](https://github.com/bondiano/relega/blob/main/crates/tokio/examples/echo/main.rs) shares one `app(api)` plugin (`Execute<SendMessage>`) between `conversation()` tests and [loopback HTTP polling tests](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/poll_http.rs).

## Architecture

Each active key is owned by one supervised Tokio task holding a bounded FIFO channel and global permit budget; panics follow restart budgets and quarantine, while shutdown drains in-flight turns within the deadline.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/02-actor-lifecycle-supervision.svg" alt="Actor lifecycle, admission semaphore, bounded FIFO mailbox, panic recovery, restart budget quarantine, and graceful shutdown" width="600" />
  <br />
  <sub><em>Per-key actor supervision, admission control, and graceful shutdown (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/02-actor-lifecycle-supervision.d2">D2 source</a> · see also <a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/10-draft-streaming.svg">Bot API 10.5 draft streaming</a>).</em></sub>
</p>

```text
Polling / Webhook / WebSocket / Custom Ingress
└── Registry<K, S, E, D, M> (max_in_flight semaphore, max_actors cap, idle_timeout)
    ├── Actor Task [key A]  <- bounded mpsc mailbox (try_reserve; skips busy keys)
    ├── Actor Task [key B]  <- runs concurrently, isolated Session + WaitSlot
    └── Supervision (TelemetrySink, RestartBudget quarantine, health(), shutdown(grace))
```

## Who owns state

| Choice in `Registry` and `conversation()` | Behavior in a group chat |
| --- | --- |
| `by_chat_and_sender` (default) | Members fill independent forms; a slow member never blocks another while global capacity remains |
| `.session_key(by_chat)` | Members mutate one shared form in arrival order (requires a chat ID; matching IDs across business connections merge) |
| `.session_key(by_user)` | A user continues the same form in private chat (requires a real sender) |
| `.session_key(my_key)` | Any `fn(&Update) -> Option<K>` selector (`K: Clone + Eq + Hash + Send + 'static`), e.g. per forum topic |

The shared [selector](https://github.com/bondiano/relega/blob/main/crates/core/src/session.rs) distinguishes user messages, posts on behalf of a channel, business connections, inline queries, callback presses (owned by the clicker), and unknown update kinds (isolated by `update_id`). The session key governs state ownership independently of `SendMessage::in_context` reply targeting (see [group admission test](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/admission.rs)).

```rust
let actors = Registry::new(program, Session::default)
    .session_key(by_chat_and_sender)
    .mailbox_capacity(32)
    .max_in_flight(100)
    .max_actors(10_000)
    .start()?;

let ticket = actors.try_dispatch(update)?;
let outcome = ticket.await?;
```

- `try_dispatch` immediately returns a ticket or `Rejected` (carrying the original update and reason: `Full`, `Capacity`, `ActorLimit`, `NoKey`, or `Closed`).
- `actors.session(&key).await?` snapshots state through a queue slot (requiring `S: Clone` only when called).
- Loaders (`with_loader`) default to a 10 s timeout while subsequent turns enqueue; handlers have no default deadline (`turn_timeout` bounds awaiting the future, though an outbound call may already have completed).
- Idle actors evict after 30 minutes (`idle_timeout(None)` disables eviction). `actors.shutdown(grace).await` sets the drain deadline on the first call and shares that deadline across concurrent waiters ([actor lifecycle tests](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/actors.rs)).

## What polling acknowledges

`Polling::new` calls `getMe` (`BotFullInfo`), `deleteWebhook`, `on_start(&BotFullInfo)`, and `getUpdates`. Queued updates are preserved unless `drop_pending_updates(true)` is set (if that drop's outcome is uncertain, startup fails without retrying). `Polling::from_updates(api, actors, |_| Retry::Stop)` needs only `Execute<GetUpdates>`; implement `Source` for custom startup/recovery.

Defaults: `offset = 0`, `timeout = 30s`, `limit = 100` (capped by free capacity; waits when zero slots remain), 10 ms pause after success (1 s when `timeout(0)`). Calling `allowed_updates([])` sends an empty list; omitting it preserves Telegram's previous filter.

**Admission means enqueuing in process memory.** Telegram acknowledges updates on the next `getUpdates` carrying a higher `offset`; `running.offset()` tracks the contiguous admitted prefix in delivery order (gaps allowed):

1. A is busy. From `[41:A, 43:A, 44:B, 49:A]`, update 41 fills A's last slot, 43 waits, 44 runs on B — cursor advances to `42`.
2. While 43 waits, 49 waits behind it. Only one batch stays in memory (no re-fetch, no duplicate dispatch of 44).
3. Once 43 admits, cursor becomes `45`; once 49 admits, cursor becomes `50`, and the next poll starts without waiting for handlers to finish.

In default in-memory mode, a crash can lose an admitted update or repeat a side effect. For crash-safe intake, opt into `Polling::durable_ingress` ([`SqliteDurableHost`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md), verified across crashes in [`durable_turns.rs`](https://github.com/bondiano/relega/blob/main/crates/sqlite/tests/durable_turns.rs)) or `Polling::cluster_ingress` ([`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md)). See [acknowledgment boundaries](https://github.com/bondiano/relega/blob/main/docs/telegram-guide.md#ack).

### Errors, lifecycle, and design notes

- Decode errors (`result[1]`), missing session keys, hitting `max_actors`, HTTP 401/404, and startup HTTP 409 stop polling. On runtime HTTP 409, polling checks `getWebhookInfo` and clears an active webhook at most once before the next successful batch without dropping pending updates (concurrent-poller conflicts stay visible). HTTP 429 honors `retry_after`; transient network/5xx errors back off 1 s to 60 s.
- `subscribe()` reports `Starting -> Running -> Stopped | Failed`; `stop()` cancels in-flight waits; default drain grace is 5 s (`DrainTimeout` if tasks remain and no earlier error occurred); `on_stop` receives the final status.
- Inspired by [Telega](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/bot.gleam#L843-L883)'s single-lock owner removal and [teloxide](https://docs.rs/teloxide/0.17.0/teloxide/dispatching/dispatcher.rs.html#491-524)'s keyed dispatch, using bounded `mpsc::Sender::try_reserve`, semaphore permits, and `JoinSet` so a full mailbox never stalls sibling keys.

## Features & boundaries

| Feature | Default | Enables |
| --- | --- | --- |
| `telegram` | yes | `Polling`, `webhook` core, `DraftRegistry`, multi-bot runtime, `RequestQueue`, `Broadcast`, `RoleChecker`, album assembly, `ChatActionGuard`, session selectors |
| `serde` | no | `Serialize`/`Deserialize` on runtime types (used by `relega-axum/ws`) |
| `metrics` | no | Prometheus `MetricsSink` + `relega-telegram-client/metrics` |
| `storage` | no | `KvScheduleBackend` and `KvBroadcastCheckpointStore` over `relega-storage` |

[`cargo relega graph`](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs) verifies that `relega-tokio` never pulls in HTTP clients (`reqwest`, `ureq`, `hyper`, `axum`), and that `--no-default-features` excludes all Telegram, storage, and metrics crates.

## Verification

```sh
cargo relega test runtime
cargo test --locked -p relega-tokio --no-default-features
cargo test --locked -p relega-tokio --all-features
# Live echo bot (requires BOT_TOKEN; deletes existing webhook):
cargo run --locked -p relega-tokio --example echo
```

Key tests: [actors & shutdown](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/actors.rs) · [admission & group keys](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/admission.rs) · [custom events](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/events.rs) · [loopback HTTP polling](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/poll_http.rs) · [virtual-clock queue & broadcast](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/queue_broadcast.rs).

## Related crates & docs

- [Operations Guide](https://github.com/bondiano/relega/blob/main/docs/operations.md) · [Telegram Guide](https://github.com/bondiano/relega/blob/main/docs/telegram-guide.md) · [Architecture](https://github.com/bondiano/relega/blob/main/docs/architecture.md) · [Session Actors ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/session-actors.md)
- Sibling crates: [`relega-core`](https://github.com/bondiano/relega/blob/main/crates/core/README.md) · [`relega-axum`](https://github.com/bondiano/relega/blob/main/crates/axum/README.md) · [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) · [`relega-inspect`](https://github.com/bondiano/relega/blob/main/crates/inspect/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
