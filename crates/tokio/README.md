# relega-tokio

A local actor registry and supervision runtime for [Relega](../../README.md). Each active key has one task, one bounded FIFO queue, and one `Actor<S, M>` with restart budgets, health probes, structured telemetry (plus opt-in Prometheus `MetricsSink` behind `feature = "metrics"`), short-lived in-memory `wait` timers, and a persistent background `Scheduler`/`JobRunner` (plus opt-in `KvScheduleBackend` and `KvBroadcastCheckpointStore` behind `feature = "storage"`). All actors share the same program. The application owns Tokio and shutdown signals. The default `telegram` feature also provides long polling, a framework-agnostic webhook core, `DraftRegistry` for Bot API 10.5 `StoppedMessageGeneration` cancellation, multi-bot runtime (`multi_bot_registry`, `ActiveBot`, `MultiBotPolling`, `MultiBotWebhook`), outbound `RequestQueue` (with automatic `paid_broadcast` 1000/s lane) and checkpointed `Broadcast` (`broadcast_copy`), `RoleChecker`, startup command-menu sync and static `allowed_updates` inference, inbound album assembly, `ChatActionGuard`, and Telegram session selectors.

[ADR on session ownership](../../docs/decisions/accepted/architecture/session-actors.md) · [ADR on polling acknowledgment](../../docs/decisions/accepted/architecture/polling.md)

## Application events

For an application with its own event type, disable default features on both dependencies. This keeps the Telegram client and generated models out of the runtime dependency tree.

```toml
[dependencies]
relega-core = { path = "../relega/crates/core", default-features = false }
relega-tokio = { path = "../relega/crates/tokio", default-features = false }
tokio = { version = "1", features = ["rt", "macros"] }
```

Pass the program, session factory, and key selector to `Registry::keyed`. For example, a web application could select a session by a stable conversation ID. A new connection can submit another event to the same live actor.

```rust
let actors = Registry::keyed(program, Session::default, |event: &Input| {
    Some(event.conversation_id)
})
.start()?;
let ticket = actors.try_dispatch(event)?;
let outcome = ticket.await?;
```

Here, the application defines `Input`, `Session`, and the program. A selector returning `None` rejects the event before starting an actor. `Rejected<Input>.update` gives the original boxed input back to the caller. Use `Registry::keyed_with_loader(program, load, route)` to load state asynchronously. The [event tests](tests/events.rs) exercise both constructors, rejected inputs, FIFO order, and isolation across keys.

A ticket confirms admission into memory. Dropping it stops observation and leaves the submitted work in the registry. Awaiting it reports the turn outcome. Neither action confirms that a remote client received a reply. The registry does not deduplicate retries or save session changes through the loader. See [acknowledgment boundaries](../../docs/messaging.md#acknowledgments) before adding reconnect or retry logic.

<a id="running"></a>

## Running a Telegram bot

Enable the `tokio` feature on the facade. The default `reqwest` feature provides the built-in HTTP client. In an application with a custom transport, keep `features = ["tokio"]` and set `default-features = false`. `relega-tokio` itself does not depend on `reqwest` in normal dependencies.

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

Here, `app` and `Session` are defined by the application. In the [full example](examples/echo/main.rs), the session type is `()`. The [plugin](examples/echo/app.rs) requires only `Execute<SendMessage>`. The exact same `app(api)` function is [tested](tests/poll_http.rs) both in `conversation()` and against a local HTTP server.

**`Polling::new` deletes the bot's webhook on startup.** Use a dedicated bot when testing against Telegram. With `BOT_TOKEN` set, run `cargo run --locked -p relega-tokio --example echo`. All automated tests run with `cargo relega test runtime` and need no token.

## Who owns state

| Choice in `Registry` and `conversation()` | Behavior in a group chat |
| --- | --- |
| `by_chat_and_sender` (default) | Members fill independent forms. A slow member does not block another as long as global capacity is available |
| `.session_key(by_chat)` | Members mutate one shared form in arrival order. Requires a chat ID. Matching IDs across different business connections are merged |
| `.session_key(by_user)` | A user continues the same form in a private chat. Requires a real sender |
| `.session_key(my_key)` | A `fn(&Update) -> Option<K>` selector can target e.g. a forum topic. The registry requires `K: Clone + Eq + Hash + Send + 'static` |

The shared [selector](../core/src/session.rs) distinguishes user messages, posts on behalf of a channel, business connections, and inline queries. A callback button belongs to the user who pressed it. Unknown update kinds get an isolated key based on `update_id`. The key governs state ownership; `SendMessage::in_context` derives its reply target from the message. The [group test](tests/admission.rs) compares call order, reply targets, and `report.session_by_key(&key)` against `actors.session(&key).await?` snapshots. Taking a snapshot occupies a queue slot and requires `S: Clone` only when read.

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

This is manual dispatch with default settings. `try_dispatch` immediately returns a ticket or `Rejected` carrying the original update and reason. `Full` applies to one session, `Capacity` to all in-flight turns, and `ActorLimit` to the total number of owners, including idle ones. `NoKey` and `Closed` are also possible. Dropping a ticket leaves the admitted turn queued. Without polling, call `actors.shutdown(grace).await` yourself. The first call sets the drain deadline; subsequent calls wait for the same result. Cancelling a wait [preserves the original deadline](tests/actors.rs).

The first turn spawns the session owner. While `Registry::with_loader(program, |key| async move { … })` loads `Result<S, E>`, subsequent turns can already enqueue. Loaders have a 10-second timeout; handlers have no default deadline. `turn_timeout` bounds awaiting the future, though an outbound request may already have completed by then. An owner is evicted after 30 minutes of inactivity; `idle_timeout(None)` disables eviction. Without external persistence, eviction, a panic, or process exit drops state.

## What polling acknowledges

`Polling::new` calls `getMe` (returning `BotFullInfo`), then `deleteWebhook`, `on_start(&BotFullInfo)`, and `getUpdates`. Queued updates are preserved by default. `drop_pending_updates(true)` applies only at startup. If the outcome of that drop is uncertain, startup fails without retrying it automatically. `Polling::from_updates(api, actors, |_| Retry::Stop)` requires only `Execute<GetUpdates>` and works with an already prepared source. For custom startup and recovery, implement `Source`. For outbound rate limiting and broadcasts on Tokio, the `telegram` feature also provides `queue`, `broadcast`, and `TokioSleeper`.

Defaults are `offset = 0`, `timeout = 30` seconds, and `limit = 100`. Request size is capped by available capacity; when zero slots are free, the loop waits for capacity to open. The pause after success is 10 ms, or 1 second when `timeout(0)` is set; `interval` changes this pause. Calling `allowed_updates([])` sends an empty list; omitting it lets Telegram keep the previous filter.

**Admission means enqueuing in process memory.** Under [Telegram's contract](https://core.telegram.org/bots/api#getupdates), the server receives acknowledgment on the next `getUpdates` with a higher `offset`. `running.offset()` reports the local cursor, which advances across the admitted prefix of the batch in delivery order. Gaps in update IDs are allowed.

1. A is already busy. From the batch `[41:A, 43:A, 44:B, 49:A]`, update 41 takes A's last slot. Update 43 waits. Update 44 runs on B. The cursor is 42.
2. While 43 waits, 49 stays behind it. Only one batch is held in memory; no re-fetch happens and 44 is not dispatched again.
3. Once 43 is admitted, the cursor becomes 45; once 49 is admitted, it becomes 50. Only then does the next poll begin. The loop does not wait for all handlers to finish.

After a crash in default in-memory mode, an admitted update can be lost or an already executed side effect can be repeated; critical operations require an application-level idempotency key. For crash-safe intake, opt into `Polling::durable_ingress` (backed by [`SqliteDurableHost`](../sqlite/src/durable.rs) and verified across restarts for the `[41, 43, 44]` gap in [`durable_turns.rs`](../sqlite/tests/durable_turns.rs)) or `Polling::cluster_ingress` (backed by [`relega-cluster-telegram`](../cluster-telegram/README.md)). See the [acknowledgment boundary](../../docs/telegram-guide.md#ack).

### Errors and shutdown

- Element decoding errors include a path such as `result[1]`. Missing session keys are detected before dispatching a batch. Both errors, as well as hitting the actor limit, stop polling. Errors from already admitted turns are observed via `tracing` or through the ticket under manual dispatch.
- HTTP 401 and 404 stop the loop. HTTP 409 during startup stops the loop. On 409 while polling, it checks `getWebhookInfo` and clears an active webhook at most once before the next successful batch, without dropping pending updates; conflict with another poller remains visible. HTTP 429 honors `retry_after`. On transient network errors or 5xx, backoff grows from 1 to 60 seconds and resets after success.
- `subscribe()` reports `Starting → Running → Stopped` or `Failed`. `stop()` interrupts the in-flight request, queue wait, or retry sleep. `wait()` resolves to the final outcome once. After closing ingress, admitted turns get 5 seconds by default to drain before remaining tasks are aborted. If no earlier polling error occurred, `DrainTimeout` is returned. `on_stop` receives the final status. Starting again requires a new registry.

## Borrowed from Telega and Rust

In [Telega](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/bot.gleam#L843-L883), a process owns a session and the [ETS registry](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/internal/registry.gleam#L48-L60) checks the PID on removal. In [Relega](src/registry.rs), owner verification and removal happen under a single lock, while loading and handling run outside it. [Telega](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/polling.gleam#L405-L446) uses a failsafe counter reset; here, each turn holds a semaphore permit until completion or cancellation.

In [teloxide 0.17](https://docs.rs/teloxide/0.17.0/src/teloxide/dispatching/dispatcher.rs.html#491-524), dispatch routes by key, and sending into a full queue can stall the main loop. Here, [`try_reserve`](https://docs.rs/tokio/latest/tokio/sync/mpsc/struct.Sender.html#method.try_reserve) lets the loop skip a busy key and continue with a sibling. [Kameo](https://docs.rs/kameo/latest/kameo/actor/trait.Spawn.html) and [Ractor](https://docs.rs/ractor/latest/ractor/registry/) provide full actor frameworks; for one typed queue per key inside a single bot, bounded `mpsc` and [`JoinSet`](https://docs.rs/tokio/latest/tokio/task/struct.JoinSet.html) are enough.
