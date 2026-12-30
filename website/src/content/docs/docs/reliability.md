---
title: "Scaling Up III: Reliability"
description: "Build crash-safe Relega bots with layered error boundaries, actor supervision and quarantine budgets, durable acknowledgment boundaries, Unknown outbox reconciliation, and graceful shutdown."
sidebar:
  label: "Scaling III: Reliability"
---

A production bot fails in predictable ways: Telegram drops a connection mid-request, a database stalls, a third-party webhook panics, or an orchestrator sends `SIGTERM` during a rolling deploy. Reliability means ensuring **a single bad update never takes down the process**, **in-flight turns drain cleanly**, and **committed state never drifts out of sync with external side effects**.

## Layered Error & Panic Boundaries

Relega separates routine domain/API errors from unexpected panics and hung futures:

1. **Typed handler errors (`Result<Change<S>, E>`):** returning `Err(e)` aborts the turn and leaves the actor's committed `State<S>` **untouched**. The next update for that key still sees the last clean state.
2. **Panic isolation (`PanicPolicy` + `CatchPanicLayer`):** panics inside an actor turn are caught by the supervision boundary instead of crashing the worker task or other users' actors.
3. **Timeouts (`Registry::turn_timeout` + `slow_turn_threshold` + `TimeoutLayer`):** bound runaway turns so a stuck upstream API cannot wedge a user's mailbox forever.
4. **Restart budgets & quarantine (`Registry::restart_budget`):** if one poison update or corrupted session repeatedly panics an actor, Relega quarantines **only that key** after exceeding `max_restarts` within `window` (default: 3 restarts per 60 seconds), returning `RejectReason::RestartLimit` while the rest of the bot stays healthy. Operators can inspect quarantined keys via `actors.quarantined()` and lift quarantine with `actors.admin_unquarantine(&key)` after fixing the root cause.

```rust
use std::time::Duration;
use relega::runtime::{PanicPolicy, Registry};

let actors = Registry::new(program, Session::default)
    .turn_timeout(Duration::from_secs(30))
    .slow_turn_threshold(Duration::from_secs(5))
    .panic_policy(PanicPolicy::Restart)
    .restart_budget(3, Duration::from_secs(60))
    .on_unfinished(|unfinished| {
        tracing::warn!(reason = ?unfinished.reason, "unfinished turn during shutdown");
    })
    .start()?;
```

## Choosing the Right Acknowledgment Boundary

In bot frameworks, the most common cause of silently lost updates is **confirming an update to Telegram before it is safely persisted**. Relega makes the acknowledgment boundary (`AckBoundary`) explicit:

- **In-memory polling / `AckBoundary::InMemory`:** fast and simple, suitable for stateless or best-effort bots. A `SIGKILL` crash drops turns still sitting in RAM mailboxes.
- **Durable polling (`Polling::durable_ingress`) / `AckBoundary::Logged`:** backed by `SqliteDurableHost` or `PostgresDurableHost`. Telegram's `getUpdates` offset advances (or the webhook returns `200 OK`) **only after `Tx1` commits** the incoming update and `(bot_id, update_id)` deduplication receipt to disk. If disk writes fail or the server is draining, webhooks return `503 Service Unavailable` so Telegram retries later.
- **Quorum cluster ingress (`relega-cluster-telegram`):** confirms updates only after a Paxos majority commits them across voters.

:::caution[Webhook inline replies vs durability]
`AckBoundary::InMemory { allow_webhook_reply: true }` lets a handler reply directly inside the webhook HTTP response, which cannot guarantee durable intake. For payments, orders, or support workflows where losing an update on crash is unacceptable, always use `AckBoundary::Logged` (or durable polling).
:::

## Non-Idempotent Side Effects & `Outcome::Unknown`

Network disconnects during an outgoing Bot API call fall into two very different categories:

- **Idempotent reads (`getMe`, `getChat`, `getFile`):** `method_info::is_idempotent` is `true`, so `RetryPolicy::telega()` retries them automatically.
- **Non-idempotent writes (`sendMessage`, `refundStarPayment`, `sendInvoice`):** if the TCP connection drops after the request leaves your host and before a response arrives, the result is `Outcome::Unknown` — Telegram may have already executed the action.

With a two-transaction `DurableHost` (`SqliteDurableHost` or `PostgresDurableHost`):

1. Domain mutations commit durably while the outbound intent is recorded in the outbox.
2. If an ambiguous network failure occurs mid-delivery, the outbox entry is marked `EffectStatus::Unknown`.
3. Restarts **never** blindly re-execute an `Unknown` effect (`BlockedByUnknown`), eliminating duplicate payments or double messages.
4. Operators reconcile the entry explicitly (`ReconcileAction::MarkDelivered` or `ReconcileAction::Retry`) after verifying external state, and replay failed turns through `FailureLog` + `ManualReplayer`.

See [Messaging, Delivery & Recovery](/relega/docs/messaging/) for the full two-transaction recovery protocol.

## Coordinated Graceful Shutdown

Never rely on abrupt process exit when deploying. Wire `relega::telegram::prelude::shutdown_signal()` (`Ctrl+C` + Unix `SIGTERM`) into a strict four-stage drain sequence:

```rust
use std::time::Duration;
use relega::telegram::prelude::*;

shutdown_signal().await?;

// 1. Stop accepting new Telegram updates (or flip /healthz to 503 in webhook mode)
running.stop();

// 2. Drain admitted actor turns within a finite grace window
let report = actors.shutdown(Duration::from_secs(20)).await;
tracing::info!(?report, "actors drained");

// 3. Drain background jobs and wake outbound queue waiters
let jobs = scheduler.shutdown(Duration::from_secs(10)).await;
queue.shutdown();

// 4. Drop database pools / SQLite handles cleanly before exiting
drop(jobs);
```

Always set your process supervisor timeout (`TimeoutStopSec=35s` in `systemd`, `terminationGracePeriodSeconds: 35` in Kubernetes) strictly higher than `actor_grace + scheduler_grace` so the OS does not send `SIGKILL` mid-drain.

## Schema Evolution Without Breaking Active Users

- **Versioned sessions:** wrap state with `VersionedSessionStore` and bump `SessionCodec::CURRENT_VERSION` whenever fields change. Undecodable or future versions return `SessionError::Codec` and leave raw bytes intact for safe rollbacks.
- **Versioned flows & dialogs:** `relega-flow` stamps `envelope_version`, `data_version`, and decoupled `#[step("wire_name")]` identifiers on every persisted instance, and `dialog!` appends `@<rev>` base36 revision tags to inline buttons so clicks from pre-deploy messages never corrupt newer screens.

For concrete `systemd`, `Dockerfile`, and SQLite backup procedures, continue to [Deployment & Operations](/relega/docs/operations/) and the [Deployment Checklist](/relega/docs/deployment-checklist/).
