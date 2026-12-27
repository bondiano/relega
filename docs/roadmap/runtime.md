# Actor Runtime and Event Intake

[Roadmap](../roadmap.md) · [Simulator to three machines](cluster.md) · [Protocol](../decisions/proposed/architecture/distributed-chats.md) · [Parity with Telega](parity.md)

[Registry ADR](../decisions/accepted/architecture/session-actors.md) · [Polling ADR](../decisions/accepted/architecture/polling.md) · [Relega actor](../../crates/core/src/bot.rs) · [Telega lifecycle](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega.gleam) · [Supervision & deployment](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/docs/deployment.md)

**[Application events](agents.md#a1).** `Registry::keyed(program, create, route)` accepts a selector `Fn(&M) -> Option<K>`. The selector chooses the state owner before admission. Use `Registry::keyed_with_loader(program, load, route)` to load state asynchronously once per actor lifetime. A web adapter can associate the incoming event with a conversation and reply through the current connection. Polling, offsets, and Telegram-specific keys live behind the `telegram` feature.

**[M1b Telegram run](../../crates/tokio/README.md).** The application chooses how the bot runs. The same `app` function works in tests with `MockClient` and with the network adapter. Through the facade, enable the `tokio` feature alongside defaults.

```rust
use relega::runtime::{Polling, Registry, by_chat_and_sender};

let api = relega::telegram(std::env::var("BOT_TOKEN")?)?;
let actors = Registry::new(app(api.clone()), Session::default)
    .session_key(by_chat_and_sender)
    .start()?;
let mut running = Polling::new(api, actors).start()?;
tokio::select! {
    result = running.wait() => result?,
    _ = shutdown_requested() => {
        running.stop();
        running.wait().await?;
    }
}
```

Here `app`, `Session`, and `shutdown_requested` belong to the application. The [echo test](../../crates/tokio/tests/poll_http.rs) demonstrates startup and shutdown without contacting Telegram.

<a id="r1"></a>

## R1. One owner per active key

**Implemented · M1b · requires [A1](agents.md#a1) and [P1](plugins.md#p1) for Telegram keys.** `Actor<S, M>` applies `Change<S>` sequentially. `ChatActor<S>` keeps the Telegram specialization. [relega-tokio](../../crates/tokio/src/registry.rs) provides the registry, bounded queues, idle task reaping (`Actors::worker_tasks()`), and [two-actor tests](../../crates/tokio/tests/actors.rs). The driver accepts a built program and runs on the application's runtime, and the bot-author [key-owner rig](../../crates/testing/tests/rig.rs) verifies barriers, shared vs per-member keys, delayed old-owner teardown, and zero remaining slots or tasks after eviction. The [default client](../../crates/reqwest/README.md) and actors can share one runtime. [Ownership boundaries](../architecture.md#http-and-runtime).

| Mode | Test |
| --- | --- |
| [Web conversation](agents.md#a2) | A new socket for the same key resumes the active form. A different key starts a fresh form |
| Telegram default `(chat, sender)` | In a group, A and B keep independent names; A's private-chat form in another chat is also independent |
| Shared chat | Two members mutate one queue in intake order |
| User | Moving from a group to a private chat keeps a single session |
| Custom key | Forum partitioned by topic. In shared storage, bot ID and (when applicable) business connection are part of the key namespace |

**One function chooses the key for queues, sessions, and tests.** As shown in the [teloxide vs. Paperplane comparison](../rust-telegram-bots.md#core), mismatched keys alter ordering or mix data. The registry computes the key once at intake. Telegram uses [P1](plugins.md#p1). Reply targeting is resolved separately. Future [storage](storage.md#s2) and [cluster placement](#r5) must use that same key with an explicit namespace.

**AC**

1. Two concurrent first events for the same key trigger a single initialization. While loading is paused, other sessions stay responsive. An old owner exiting after replacement cannot delete its successor's entry. Verify reading a session by key, init timeout, and opt-out idle eviction.
2. With queue capacity 1: handler A1 pauses on a barrier, A2 is admitted, A3 is returned with the original event and an overflow signal. With global capacity available, B1 finishes before the barrier releases. Then A1 and A2 finish in order. Resubmitted A3 executes once.
3. The global limit counts admitted, unfinished events. Error, panic, timeout, cancellation, and closed queues each release the permit exactly once. All waiters receive an outcome. Task and waiter counts stay bounded even when a handler hangs.
4. Eviction never interrupts an active turn or non-empty queue. Re-run this check when albums land in M2 and persistence in M3. A short [D1](dialogs.md#d1) wait may expire with the actor. Telega profile: 10 s init timeout, 30 min idle eviction. Instead of timed BEAM GC, measure release of queues, timers, and memory after idle periods.
5. Session keys do not depend on node, thread ID, or queue address. In the [registration scenario](../../tests/scenes.rs), hand a session to another copy of the program between turns. The new actor resumes from the same step while a second chat keeps its state. Handlers need zero placement knowledge.
6. The [end-to-end admission test](../../crates/tokio/tests/admission.rs) feeds identical events into `conversation()` and polling with global capacity available. Under `(chat, sender)`, B finishes while A is paused and sees its own form. Under `chat`, B waits behind A and sees A's result in the shared form. Both reply to the group. Verify handler entry order and state under the same key in the test report. Repeat on the [T2 harness](testing.md#t2).
7. Pass the same function to [`conversation()`](../../crates/testing/src/conversation.rs) as to `Registry::session_key`. The [counter test](../../crates/testing/tests/conversation.rs) sends a private message from user 7 in chat 7 and an inline query from the same user. Default keying yields [two keys](../../crates/core/src/session.rs), `ChatSender(7, 7)` and `User(7)`, each with value 1. Explicit `by_user` yields one counter with value 2.

<a id="ack"></a>

### Acknowledgment boundary

A registry ticket means the event entered a queue. Awaiting it reports the outcome of that turn. A browser may disconnect before seeing a reply. Track delivery receipts and retries separately in [A4](agents.md#a4). The [replica outbox](domains.md#dm3) also distinguishes admission, turn completion and acknowledgment of an individual effect.

[Messaging operations](../messaging.md#operations) describe proposed caller contracts. A local `try_dispatch` accepts arbitrary input without assigning a durable command ID. Test dropping the ticket after admission and letting the turn finish. In a future `Ask`, a caller timeout ends the wait only. Resolve an uncertain outcome using the original identity. A transient `Signal` can be dropped on disconnect.

| Boundary | What to verify when stopping here |
| --- | --- |
| Local rejection | No handler starts for this submission. The source cursor cannot pass an unadmitted item |
| Local enqueue | Capacity is reserved. A crash can lose work already acknowledged to the source |
| Local ticket completes | Release the slot once. A successful handler result says nothing about a browser receiving its reply |
| Durable admission (`S7`/`S6`) | [SQLite](storage.md#s7), [PostgreSQL](storage.md#s5), or [quorum](storage.md#s6) commits the input and ticket before source confirmation. Redelivery after a lost response finds the same sequence |
| Durable completion (`S7`/`S6`) | Restart exposes either the unfinished input or the whole committed result with its intents. An effect can still be pending |
| Delivery attempt (`MSG2`/`DM4`) | After an ambiguous send, surface `Unknown`. Retry only with evidence of safe repetition or reconcile with the receiver |

Use the [acknowledgment definitions](../messaging.md#acknowledgments) in every adapter test. The durable rows require collecting intents before I/O. Existing handlers that call an external service directly need their own operation keys.

In [Telega](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/polling.gleam#L625-L669), the cursor advances after dispatching a batch. In local M1 mode, an in-memory queue suffices. In [cluster mode](../decisions/proposed/architecture/distributed-chats.md#admission), only the [replicated log](storage.md#s6) confirms intake. For that mode, repeat [R2](#r2) and [R4](#r4) with a dropped response after write, verifying a lower `update_id` returning after idle time, a partially accepted batch, and refusal to send via webhook reply.

<a id="r2"></a>

## R2. Startup and long polling

**Implemented · M1b · requires [C1](client.md#c1), [C2](client.md#c2), [R1](#r1).** [Polling](../../crates/tokio/src/polling.rs) uses the same registry as manual `Update` submission. The [local HTTP test](../../crates/tokio/tests/poll_http.rs) verifies startup, batches with ID gaps, P1 update kinds, echo replies, and shutdown during reads. [Overload](../../crates/tokio/tests/admission.rs) and [polling errors](../../crates/tokio/tests/resilience.rs) are tested separately. Webhooks connect separately in [R4](#r4).

The [standalone Echo 00 consumer](../../tests/standalone/echo/) runs outside the workspace on [Bot API 10.5](client.md#c7) in [CI](../../.github/workflows/ci.yml) (`cargo relega test consumer` on pinned Rust and MSRV `1.100.0`). `relega` (with `tokio`) and Tokio are the only two direct normal dependencies, with `relega-testing` in `dev-dependencies` only and a `Change::Pass` plugin ahead of `/start`, `/help`, and echo. One `app(api)` passes both `conversation()` with `expect_request` and a real spawned binary against a local Bot API server via `ReqwestTransport::builder`, replying in order, advancing to `offset = 45`, and exiting with code 0 on `SIGINT` while waiting on a long poll.

**AC**

1. Startup validates config, fetches bot info, prepares the delivery mode, syncs commands from M2 when [P4](plugins.md#p4) is enabled, runs `on_start`, and opens intake. Failure at any stage releases already-created resources. Polling and webhook cannot both be started from one configuration. Dropping pending updates requires explicit opt-in.
2. Configure initial offset, timeout, batch limit, poll interval, subscription, in-flight cap, and `on_stop`. Comparison baseline from [Telega](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/polling.gleam#L117-L138): 30 s, 100 updates, 1000 ms. `Starting / Running / Stopped / Failed` state is readable while running. Stop interrupts both an active long poll and retry backoff.
3. Advance offset along the admitted batch prefix **in delivery order**, even across ID gaps. For `[41, 43, 44]`, once all three are admitted, the next offset is 45; an empty batch leaves it unchanged. [tgbot-rs](https://github.com/maksimEgo/tgbot-rs/tree/283f06b86d32eab7f2754ab6cf570aff557dbf18) ties advancement to handler completion; Relega ties it to the [intake mode](#ack). Out-of-order handler completion does not corrupt the in-flight cap.
4. On 401 and 404, the poller stops and reports the error once. On 409, verify webhook conflict handling and recovery via `deleteWebhook` in polling mode. Repeated conflicts from competing pollers are surfaced to operators. Transient errors back off from 1 s to 60 s and reset on success. Client retry budgets and the polling loop are tested together.
5. When capacity is exhausted, the next poll waits until a slot frees up. A failing batch item carries its index, cause, and explicitly chosen handling policy. Tests must rule out silent infinite loops and silently skipping subsequent healthy events.
6. The [HTTP test](../../crates/tokio/tests/poll_http.rs) already reproduces [queue overload](../../crates/tokio/tests/admission.rs). While A1 waits on a barrier, admit `41 = A2`, reject `43 = A3`, and finish `44 = B1` from the same batch. Until 43 is admitted, the local offset stays at 42. Once capacity opens, submit A3 from the original batch. For `[41, 43, 44]`, the next request uses `offset = 45`; adding `49 = A4` verifies order A2 → A3 → A4 and `offset = 50`. B1 executes once in both cases. Bound the buffer to one batch. At M1b this guard is per-process; after restart with [S7](storage.md#s7), redeliveries check the log.

<a id="r3"></a>

## R3. Supervision, observability, and graceful shutdown

**Implemented · M3 · requires [R1](#r1), [R2](#r2).** Implemented in [`registry.rs`](../../crates/tokio/src/registry.rs), [`telemetry.rs`](../../crates/tokio/src/telemetry.rs), verified in [`supervision.rs`](../../crates/tokio/tests/supervision.rs) and [`sqlite_kv.rs`](../../crates/sqlite/tests/sqlite_kv.rs) (`on_unfinished` -> `S3` SQLite `FailureLog` single replay after restart). Applications manage process signals themselves; the library never installs global signal handlers when creating `Bot`.

**AC**

1. Set a restart budget per window, crash one owner twice, and exceed the budget. Verify recovery from the last committed version, isolation of sibling actors, and explicit outcomes for dependent requests. A handler error is not a task crash. An async timeout cannot guarantee stopping arbitrary blocking code.
2. A time-bounded health probe returns `Healthy` (200) or `Draining / Overloaded / Unavailable` (503). JSON exposes session count, in-flight count, and limit. Test a hung registry and recovery once load drops.
3. Two shutdown calls trigger one sequence: close intake, stop polling, await active turns and final writes within the timeout, invoke `on_shutdown`, and join child tasks. On timeout in memory mode, hand unfinished events to [S3](storage.md#s3) where possible; with an ingress log, leave them in its queue. S3 only needs the reason and a reference to the original record. Verify single replay after restart, fast shutdown, and waiters in [C6](client.md#c6). Comparison profile: 1 s probe, 5 s shutdown.
4. Map [Telega telemetry events](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/telemetry.gleam#L200-L266) to structured Rust events: start, duration, and outcome of updates and API calls, retries, queue depth, capacity limits, deadlines, actor spawn/exit, storage failures, replays, flow and dialog steps, jobs, and shutdown. Add outcome tests as each subsystem lands. Concurrent updates never mix route fields or logging context.
5. Tokens, user message bodies, payment details, and raw URLs with secrets never appear in default logs. User IDs never become unbounded metric labels. Callers can attach and detach custom event sinks.

<a id="r4"></a>

## R4. Webhook and API calls in HTTP responses

**Implemented (including automatic [P4](plugins.md#p4) `allowed_updates` narrowing via `WebhookHandle::setup` and command publication via `WebhookHandle::setup_with_commands`, verified in [`p3_p4_p7_runtime.rs`](../../crates/tokio/tests/p3_p4_p7_runtime.rs)) · M3 · requires [C2](client.md#c2), [C3](client.md#c3), [P4](plugins.md#p4), [R1](#r1), [R3](#r3).** Framework-agnostic webhook core lives in [`crates/tokio/src/webhook.rs`](../../crates/tokio/src/webhook.rs), the thin Axum 0.8 adapter lives in [`crates/axum`](../../crates/axum/src/lib.rs), and the embedded-app example lives in [`examples/webhook`](../../examples/webhook/src/main.rs), verified end-to-end (including all 29 `P1` variants, `C1` empty/ambiguous/unknown fixtures, real TCP HTTP, zero-byte `401`, chunked `413`, deadline race, `LoggedWebhookResponder` outbox path, and real child-process crash recovery) in [`r4_webhook.rs`](../../crates/axum/tests/r4_webhook.rs) and [`r4_webhook_durable.rs`](../../crates/sqlite/tests/r4_webhook_durable.rs). The core does not embed an HTTP server.

**AC**

1. `setWebhook` receives consistent URL and path; the secret is supplied explicitly or generated on setup. Verify IP, certificate, max connections, `allowed_updates`, and explicit drop-pending-updates. The [P4](plugins.md#p4) subscription list matches polling. The unknown-event and empty-event fixtures from [C1](client.md#c1) normalize identically to polling. The server verifies Telegram's [secret header](https://core.telegram.org/bots/api#setwebhook) before reading the body. Neither registration nor diagnostics leak the secret.
2. A real HTTP test covers the table below. When rejected before reading the stream, the read counter stays zero. Body limits apply even without `Content-Length`. After passing health checks, saturate the queue and contrast a new event with a confirmed duplicate.
3. Outbound calls go through the client by default. The [webhook reply](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/webhook_reply.gleam#L42-L86) optimization allows one eligible JSON POST. Test `answerCallbackQuery`, `deleteMessage`, `setMessageReaction`, `sendChatAction`, and explicit fire-and-forget text send. Second, late, file-upload, or result-requiring calls take the regular path.
4. In a race between deadline and response capture, every call takes exactly one path. On timeout after intake, an empty 200 may be returned while processing continues in the background. Return a dedicated unconfirmed-send result—the fake `message_id = -1` from the Gleam prototype must never become a [D4](dialogs.md#d4) window address.
5. Require an explicit [acknowledgment boundary](#ack) before enabling webhook reply. In logged mode, stall the write before commit: 200 is impossible before commit, and failure or unknown write outcome returns 503. Drop the response after commit and retry: the ticket is unchanged and no second turn is created. In this mode, outbound calls go only through the intent log.

| Request | Observable outcome |
| --- | --- |
| Different endpoint | Passed through to the application's next handler |
| Missing or invalid secret | 401, no actor created |
| Shutting down, log unavailable in logged mode, or full queue for a new event | 503 |
| Confirmed duplicate while queue is full and log is available | 200 without starting a new turn |
| Malformed JSON or body over limit | 400 or 413 respectively (Mist example limit: 4,000,000 bytes) |
| Valid event | 200 after intake, empty body or one eligible API call |
| `GET /healthz` with configurable path | Same status and JSON as [R3](#r3) |

<a id="r5"></a>

## R5. Leaderless peer-to-peer cluster

[Work plan and prototype limits](cluster.md#owners) · [Polling and webhook ingress tests](cluster.md#telegram)

**Implemented · first cluster milestone · requires [R1](#r1), [S6](storage.md#s6).** Implemented in [`crates/cluster-net`](../../crates/cluster-net/src/lib.rs) (TCP+mTLS framing, SWIM peer discovery, SHA-256 HRW placement, non-voting workers, and quorum recovery) and verified in [`r5_r6_network_and_handoff.rs`](../../crates/cluster-net/tests/r5_r6_network_and_handoff.rs).

**AC**

1. A, B, and C join through different seed addresses. Shut down A. B and C continue serving their agents; D joins via B, learns C's address, and can act as a worker. Test foreign cluster ID, incompatible version, identity conflict, and all seeds unreachable. D does not unilaterally alter the voting membership.
2. Under identical membership, reproduce the reference ranking example. Then give B and C diverging peer views and submit the first events for one key concurrently. Only one of the two `Claim` commands succeeds. Both events execute in log order. Different bots sharing chat IDs stay isolated.
3. Saturate one actor's queue, drop the owner notification for another, and retry intake via a third node. Verify the [acknowledgment boundary](#ack), wakeup without new traffic, and absence of infinite forwarding along stale routes.
4. Partition the network into `{A}` and `{B, C}`. A confirms no new intake and receives no leases for the next turn. Test false suspicion and A returning with a fresh `boot_id`. Only the current epoch may commit for that key. Pause an old worker mid-computation, recover on B, then resume the old worker and reject its late result.

<a id="r6"></a>

## R6. Live actor migration between machines

[Simulator scenario](cluster.md) · [Failure points on three machines](cluster.md#handoff)

**Implemented · second cluster milestone · requires [R5](#r5), [S2](storage.md#s2).** Live `Drain`/`Activate`/`Abort`/`Recover` migration over TCP+mTLS voters (`ClusterNode::handoff` in [`node.rs`](../../crates/cluster-net/src/node.rs)), verified on `Profile::step` with sibling isolation, incompatible-schema `Abort`, `A -> B -> A` epoch fencing, `Fail`, real child-process crash on `Activate`, and both `Finish`-vs-`Recover` orderings in [`r5_r6_network_and_handoff.rs`](../../crates/cluster-net/tests/r5_r6_network_and_handoff.rs).

**AC**

1. On A, start registration, enter "Anya", and receive the confirmation prompt. Migrate the chat to B. Send "yes" through A. Verify the saved name on B and a single "Done" reply. A second user on A continues entering their name without stalling during the first chat's migration.
2. Pause a turn before completion and request migration. Submit events before, during, and after handoff through different nodes. Verify contiguous `seq`, partition invariance, and execution order on B. Repeat under a full ingress queue. Defer planned migration during an in-memory-only [D1](dialogs.md#d1) wait.
3. On incompatible schema at B, execute `Abort`. A late acknowledgment from B has no effect even during a subsequent migration to B. After an A → B → A cycle, A's old grant is rejected. Test handler failure on a live node during handoff.
4. Crash A and B individually before and after every command of the [state machine](../decisions/proposed/architecture/distributed-chats.md#turn). Drop the response to `Activate`. Reproduce both `Recover` and `Finish` orderings from the [DSL simulation](../../tests/distributed_chats/main.rs). Every accepted event is either still queued or has one committed outcome. Uncertain sends show status `Unknown` with no automatic `sendMessage` retry.
