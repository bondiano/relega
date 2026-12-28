# Long Polling Acknowledges the Admitted Batch Prefix

**Status — accepted and implemented for in-memory queues.** [All decisions](../../README.md) · [Actor registry](session-actors.md) · [Polling implementation](../../../../crates/tokio/src/polling.rs)

## Problem

Telegram returns updates for multiple sessions in a single batch. One session's queue can fill up in the middle of a batch. Skipping an unadmitted update loses data; replaying the entire batch can run an already handled chat twice. In addition, the bot may race with a webhook or a second poller and fail during startup.

## Decision

One registry allows one polling loop. The application owns the runtime and process signals. The [echo example](../../../../crates/tokio/examples/echo/main.rs) wires together a program, `Registry`, and `Polling`. The HTTP client is chosen separately.

| Entry point | Handled by the library |
| --- | --- |
| `Polling::new(api, actors)` | Validates settings, calls `getMe`, **removes the webhook** via `deleteWebhook`, runs `on_start`, and starts `getUpdates` |
| `Polling::from_updates(api, actors, retry)` | Requires only `Execute<GetUpdates>`. Setup, retry policy, and bot metadata belong to the application. No webhook calls or `on_start` |
| `Polling::with_source` | A custom `Source` controls setup, fetching, error classification, and recovery |

On a normal start, queued updates are preserved. `drop_pending_updates(true)` applies only during the initial webhook deletion. A failure in that call aborts startup; retrying after a lost response could drop newer messages.

### When the offset advances

[Telegram](https://core.telegram.org/bots/api#getupdates) treats an update as confirmed once the next request carries a higher `offset`. `running.offset()` exposes the local cursor for the next request. It advances across the admitted prefix of the batch, regardless of gaps in update IDs or handler completion order.

At most one fetched batch stays in memory. Before admitting the first item, keys and representability of the next offset are checked. On subsequent passes, the loop skips already admitted positions. If a key's queue is full, later updates for that same key wait behind it, while other keys in the batch keep making progress as long as global capacity remains.

| Event | Local offset | What happens |
| --- | --- | --- |
| A is busy, 41 for A admitted | 42 | Last slot in A's queue is filled |
| 43 for A waits, 44 for B admitted, 49 for A waits | 42 | B can reply. The next batch is not fetched yet |
| A slot opens for 43 | 45 | 44 was already admitted. B is not called a second time |
| 49 admitted | 50 | Next request with 50 confirms the admitted batch, even if the last turn is still running |

The initial `offset` is 0; negative values are rejected. `limit` is the smaller of the configured cap (default 100) and the number of free slots. At zero free slots the loop waits. Telegram's default wait timeout is 30 seconds. The pause between successful requests is 10 ms for long polling and 1 second when `timeout(0)` is set. Omitting `allowed_updates` keeps Telegram's previous subscription; passing an empty list resets it to the default set.

### Errors and shutdown

| Condition | Managed loop behavior |
| --- | --- |
| `Full` or `Capacity` | Holds the unadmitted tail. On `Full`, tries other keys; on `Capacity`, waits for global space |
| Missing key, actor limit reached, invalid item | Stops admission with an error. A zero-based index is reported for the offending item. Decoding errors in valid JSON point to e.g. `result[1]` |
| 401, 404, permanent configuration error | Propagates the error to the caller without retries |
| 409 on `getUpdates` | Checks `getWebhookInfo`. If a webhook is active, deletes it without dropping pending updates, preserving the cursor. No webhook or a repeated conflict before any successful batch stops the loop. A 409 during startup is terminal |
| 429, 5xx, transient transport error | Honors `retry_after`. Without a hint, backoff grows from 1 to 60 seconds. A successful batch resets the delay |
| Failure after admission | The loop drops `Ticket` and does not rewind the offset. Load and handler errors are logged. With manual dispatch, the outcome is available through the ticket |

`subscribe()` reports `Starting`, `Running`, and a terminal `Stopped` or `Failed` state. `stop()` interrupts an in-flight request, retry backoff, or capacity wait. Closing the registry externally also ends admission. `wait()` awaits completion once. After closing intake, admitted turns get 5 seconds by default to drain. If remaining tasks are cancelled, `DrainTimeout` is returned unless polling already failed earlier. `on_stop` receives the final status.

## Alternatives considered

**Advance to the last element immediately after handing off the batch.** This is how [Telega's dispatcher handoff](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/polling.gleam#L625-L669) works. With bounded queues, 43 can remain unadmitted even after 44 is processed; tracking only the highest admitted ID would hide the gap.

**Wait for space in each queue in strict order.** As with waiting to send in [teloxide's central dispatcher](https://docs.rs/teloxide/0.17.0/src/teloxide/dispatching/dispatcher.rs.html#491-524), a busy A blocks B. Non-blocking admission preserves per-key FIFO while letting B move ahead within the batch.

**Acknowledge only after a turn finishes.** A slow external call stalls reading new messages. A crash between sending a reply and committing the result still allows duplicate side effects. Durable acknowledgment requires a separate log.

## Consequences

Pending work is bounded. Once A's queue fills, an already-fetched B can proceed, but new batches wait until the entire tail is admitted. A crash after acknowledging to Telegram can lose an unfinished turn. A crash before acknowledging lets Telegram redeliver an already completed turn. The current mode provides no exactly-once external effect guarantee.

This boundary is verified by [queue admission tests](../../../../crates/tokio/tests/admission.rs), a [local HTTP server](../../../../crates/tokio/tests/poll_http.rs), and [resilience scenarios](../../../../crates/tokio/tests/resilience.rs). Admission through a [durable or cluster log](../../../telegram-guide.md#ack) is outside the scope of this decision.

The [durable admission spec](../../proposed/architecture/durable-turns.md#admission) changes what must happen before the cursor can advance. [Durable polling](../../../storage.md#6-two-transaction-durable-turns-and-outbox) handles restart with later admitted items behind a gap (`Polling::durable_ingress` and `Polling::cluster_ingress`).
