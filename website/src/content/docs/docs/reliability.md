---
title: "Scaling Up III: Reliability"
description: "Build crash-safe Relega bots with layered error boundaries, actor supervision and quarantine budgets, durable acknowledgment boundaries, Unknown outbox reconciliation, and graceful shutdown."
sidebar:
  label: "Scaling III: Reliability"
---

A network failure can leave a payment in doubt even after a state commit. Separate handler errors from delivery failures, bound the drain time, and record enough information for reconciliation after a restart.

## Layered Error & Panic Boundaries

Relega separates routine domain/API errors from unexpected panics and hung futures:

1. **Typed handler errors (`Result<Change<S>, E>`):** returning `Err(e)` aborts the turn and leaves the actor's committed `State<S>` **untouched**. The next update for that key still sees the last clean state.
2. **Panic isolation.** `PanicPolicy` applies when a panic unwinds to the registry. `CatchPanicLayer` can handle it earlier. An aborting panic terminates the process.
3. **Timeouts.** `Registry::turn_timeout` bounds a turn and `TimeoutLayer` can limit individual handlers. `slow_turn_threshold` only emits `RuntimeEvent::TurnSlow`.
4. **Restart budgets & quarantine (`Registry::restart_budget`):** if one poison update or corrupted session repeatedly panics an actor, Relega quarantines **only that key** after exceeding `max_restarts` within `window` (default: 3 restarts per 60 seconds), returning `RejectReason::RestartLimit` while the rest of the bot stays healthy. Operators can inspect quarantined keys via `actors.quarantined()` and lift quarantine with `actors.admin_unquarantine(&key)` after fixing the root cause.

Both examples use the default `relega` features plus `tokio`, and `tokio` with `rt` and `macros`. The first starts a registry with the default `PanicPolicy::KeepState` and checks shutdown offline.

```rust
use std::time::Duration;
use relega::bot::Bot;
use relega::runtime::{PanicPolicy, Registry};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let program = Bot::<(), (), _>::new(());
    let actors = Registry::new(program, || ())
        .turn_timeout(Duration::from_secs(30))
        .slow_turn_threshold(Duration::from_secs(5))
        .panic_policy(PanicPolicy::KeepState)
        .restart_budget(3, Duration::from_secs(60))
        .on_unfinished(|turn| eprintln!("{:?}", turn.reason))
        .start()?;
    assert!(actors.shutdown(Duration::from_secs(5)).await);
    Ok(())
}
```

## Choosing the Right Acknowledgment Boundary

Polling uses `PollingAckMode` to control when it advances the Telegram offset. Webhooks use `AckBoundary` to decide when to return HTTP 200.

- **In-memory intake.** `PollingAckMode::InMemoryPipelined` and webhook `AckBoundary::InMemory` can acknowledge work queued in RAM. A crash can lose those turns. The default polling mode, `PollingAckMode::OnCompleteBarrier`, waits for batch completion.
- **Durable intake.** Supply a `DurableIngress` adapter to `Polling::durable_ingress` or a `WebhookIngress` adapter to `AckBoundary::Logged`. The adapter must commit the update and its `(bot_id, update_id)` receipt in `Tx1` before reporting acceptance.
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
3. `BlockedByUnknown` prevents automatic retries of that effect and blocks dependent sends while its status is unresolved.
4. Use `ReconcileAction::ConfirmDelivered` for confirmed delivery, `ReconcileAction::RequeuePending` for confirmed absence, or `ReconcileAction::MarkFailed` for a terminal failure. Use `FailureLog` and `ManualReplayer` separately for failed turns.

See [Messaging, Delivery & Recovery](/relega/docs/messaging/) for the full two-transaction recovery protocol.

## Coordinated Graceful Shutdown

`Polling` drains its registry on exit. Set `.shutdown_timeout(Duration::from_secs(20))` before `.start()?`, then use `running.wait_until_shutdown().await?` to handle `Ctrl+C` and Unix `SIGTERM`. For a registry you own directly, wait for the signal yourself. Run the example and press `Ctrl+C` to trigger the drain.

```rust
use std::time::Duration;
use relega::bot::Bot;
use relega::runtime::{Registry, shutdown_signal};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let actors = Registry::new(Bot::<(), (), _>::new(()), || ()).start()?;
    shutdown_signal().await?;
    if !actors.shutdown(Duration::from_secs(20)).await {
        return Err("actor shutdown timed out".into());
    }
    Ok(())
}
```

If you also run a scheduler, check `unfinished_job_ids` in the report from `scheduler.shutdown(Duration::from_secs(10)).await`. Call `queue.shutdown()` to wake outbound waiters, then release database handles.

Always set your process supervisor timeout (`TimeoutStopSec=35s` in `systemd`, `terminationGracePeriodSeconds: 35` in Kubernetes) strictly higher than `actor_grace + scheduler_grace` so the OS does not send `SIGKILL` mid-drain.

## Schema Evolution Without Breaking Active Users

- **Versioned sessions:** wrap state with `VersionedSessionStore` and bump `SessionCodec::CURRENT_VERSION` whenever fields change. Undecodable or future versions return `SessionError::Codec` and leave raw bytes intact for safe rollbacks.
- **Versioned flows & dialogs:** `relega-flow` stamps `envelope_version`, `data_version`, and decoupled `#[step("wire_name")]` identifiers on every persisted instance, and `dialog!` appends `@<rev>` base36 revision tags to inline buttons so clicks from pre-deploy messages never corrupt newer screens.

For concrete `systemd`, `Dockerfile`, and SQLite backup procedures, continue to [Deployment & Operations](/relega/docs/operations/) and the [Deployment Checklist](/relega/docs/deployment-checklist/).
