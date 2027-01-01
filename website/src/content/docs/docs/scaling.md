---
title: "Scaling Up II: High Load"
description: "Scale Relega bots under heavy traffic with keyed FIFO actors, bounded mailboxes, early filters, priority lanes, multi-bot registries, and horizontal cluster scaling."
sidebar:
  label: "Scaling II: High Load"
---

Processing Telegram updates one-by-one in a single loop breaks down as soon as one user triggers a slow database query, file upload, or LLM stream. Yet naively spawning an unbounded task per update causes race conditions on session state and memory exhaustion during traffic spikes. Relega resolves both with a **sharded, bounded keyed-actor runtime** (`relega-tokio`).

## Concurrency Without Session Races

Every incoming update is mapped by a `session_key` function (`by_chat_and_sender` by default, or `by_chat` / `by_user` / a custom key):

- **Across different keys:** updates run in parallel on a shared Tokio worker pool.
- **Within the same key:** one turn runs at a time. The default mailbox is FIFO. With `.priority(...)`, `Priority::High` runs ahead of queued `Priority::Normal` turns. Each lane preserves FIFO order.

You never need external mutexes or a `sequentialize` middleware to protect session state, and idle actors hold **zero** Tokio tasks in memory.

## Tuning `Registry` for High Throughput

Both examples run offline. Use the default `relega` features plus `tokio`, and add `tokio` with `rt` and `macros`. Each example starts an empty bot and checks that its registry drains cleanly.

```rust
use std::time::Duration;
use relega::bot::Bot;
use relega::runtime::{OverflowPolicy, Priority, Registry, by_chat_and_sender};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let program = Bot::<(), (), _>::new(());
    let actors = Registry::new(program, || ())
        .session_key(by_chat_and_sender)
        .worker_pool_size(16)
        .max_in_flight(512)
        .max_actors(50_000)
        .mailbox_capacity(32)
        .idle_timeout(Some(Duration::from_secs(600)))
        .overflow_policy(OverflowPolicy::Reject)
        .priority(|update| {
            if update.pre_checkout_query.is_some() {
                Priority::High
            } else {
                Priority::Normal
            }
        })
        .start()?;
    assert!(actors.shutdown(Duration::from_secs(5)).await);
    Ok(())
}
```

Defaults are `(available_parallelism * 2).clamp(4, 64)` workers, 100 unfinished turns, 10,000 resident actors, 32 queued turns per key, and a 30-minute idle timeout. `OverflowPolicy::Reject` returns `RejectReason::Full` for a full mailbox.

### Drop Unwanted Traffic Before Actors Spawn (`early_filter`)

For high-volume bots (such as public group bots or spam targets), attach `.early_filter(...)` to reject ignored chats, banned users, or irrelevant updates **before** spawning an actor, allocating a mailbox, or querying your session database:

```rust
use std::collections::HashSet;
use std::time::Duration;
use relega::bot::Bot;
use relega::runtime::{EarlyAction, Registry};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let program = Bot::<(), (), _>::new(HashSet::from([123_i64]));
    let actors = Registry::new(program, || ())
        .early_filter(|update, blocked, _scope| {
            if let Some(msg) = update.message.as_deref()
                && blocked.contains(&msg.chat.id)
            {
                return EarlyAction::Stop;
            }
            EarlyAction::Continue
        })
        .start()?;
    assert!(actors.shutdown(Duration::from_secs(5)).await);
    Ok(())
}
```

For streaming LLM bots, attach `.with_draft_registry(drafts)` so `stopped_message_generation` updates cancel active generation at pre-actor ingress immediately instead of waiting behind an in-flight turn.

## Long Polling vs. Webhooks Under Load

| Aspect | Long Polling (`Polling`) | Webhooks (`relega-axum`) |
| --- | --- | --- |
| **Throughput** | Fetches up to 100 updates per `getUpdates` call, limited by available capacity | `WebhookConfig::max_connections` accepts `1..=100` even with a local Bot API server |
| **Latency** | Extra RTT per poll cycle when idle; very fast under sustained load | Immediate push delivery with zero idle polling |
| **Backpressure** | Pauses advancing `offset` / slows `getUpdates` when `max_in_flight` saturates | Returns `503 Service Unavailable` on mailbox/capacity rejection so Telegram retries |
| **Horizontal scaling** | Single active poller per bot token | Multiple stateless workers behind a load balancer + shared DB or cluster routing |

### Narrow `allowed_updates` Automatically

Relega narrows `allowed_updates` when `Program::metadata()` identifies the update kinds a bot handles. Opaque plugins disable narrowing. Use `.extra_allowed_updates(...)` to include additional kinds or `.allowed_updates(...)` to override inference.

### Keep Outbound I/O From Blocking Intake

- **Reuse one HTTP pool:** clone `Telegram` (`Client<ReqwestTransport>`) across handlers and sibling bots (`api.transport().with_token(other_token)`) so TCP/TLS connections stay warm.
- **Pair with `RequestQueue`:** when hundreds of actors reply concurrently, attach [`RequestQueue`](/relega/docs/flood-limits/) so Telegram's 30/s cap paces sends cleanly without starving `answerPreCheckoutQuery` or flooding `429` errors.
- **Offload heavy CPU work:** move image transcoding, PDF generation, or ML inference onto `tokio::task::spawn_blocking` or background [`Scheduler`](/relega/docs/storage/) jobs instead of holding an actor's turn slot.

## Multi-Bot Hosting in One Process

Running dozens or hundreds of bots on separate runtimes wastes pools and memory. [`relega_tokio::multibot`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/multibot.rs) runs `N` bots inside one shared `(BotId, K)` registry with unified `max_in_flight` limits, dynamic `add_bot` / `remove_bot`, shared `ReqwestTransport` pools via `with_token`, and `relega_axum::multi_bot_webhook_router` (`POST /telegram/webhook/{bot_id}`).

## Scaling Horizontally Across Multiple Nodes

When a single machine is no longer enough, Relega provides two well-defined multi-node paths (never run two uncoordinated pollers on the same token):

1. **Multi-worker webhooks + PostgreSQL (`relega-postgres`):** run `N` Axum webhook workers sharing one `PostgresDurableHost` / `PostgresKvStore` with transactional compare-and-set and `OwnerEpoch` fencing (`VersionedSessionStore::claim_owner`).
2. **Replicated actor cluster (`relega-cluster-net` + `relega-cluster-telegram`):** partition keys across nodes via HRW consistent hashing and replicate critical state and inbox/outbox commits across a 3- or 5-voter Paxos quorum with live ownership handoff. See [Distributed Clusters](/relega/docs/cluster/).

## Observing Saturation Live

Inspect hot actors and bottlenecks in production using built-in `Actors` introspection or the live [`relega-observer`](https://github.com/bondiano/relega/blob/main/crates/observer/README.md) TUI:

- `actors.summary()` reports active and busy actors, in-flight turns, queue depth, and configured limits.
- `actors.top_by_queue(10)` — keys with the deepest mailbox backlog.
- `actors.stuck_turns(Duration::from_secs(10))` — turns exceeding your latency SLO.
- `actors.route_heatmap()` reports hits, errors, and latency per route when the registry enables `.route_heatmap(true)`.
