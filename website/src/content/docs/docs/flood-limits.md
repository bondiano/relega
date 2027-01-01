---
title: "Scaling Up IV: Flood Limits"
description: "Prevent HTTP 429 flood waits with RequestQueue priority lanes, per-chat pacing, paid_broadcast 1000/s support, idempotent RetryPolicy, resumable Broadcast, and inbound RateLimitLayer."
sidebar:
  label: "Scaling IV: Flood Limits"
---

Telegram enforces strict outbound rate limits and responds with HTTP `429 Too Many Requests` (`parameters.retry_after`) whenever a bot exceeds them. Repeatedly ignoring `429` errors leads to progressively longer flood waits. Relega handles both **proactive pacing** (`RequestQueue`) and **reactive backoff** (`RetryPolicy`) directly inside the `Client<T>` pipeline.

## Telegram's Rate Limit Rules

| Scope | Approximate Telegram Limit | Relega Default (`QueueConfig::telegram()`) |
| --- | --- | --- |
| **Global (all chats)** | ~30 messages / second | `overall_rate: Some(30)` per `1s` |
| **Single private chat** | ~1 message / second | `PerChatLimits::private_rate = 1` per `1s` |
| **Single group / supergroup / channel** | ~20 messages / minute | `PerChatLimits::group_rate = 20` per `60s` |
| **Paid broadcasts (`allow_paid_broadcast: true`)** | Up to 1,000 messages / second | Automatic `paid_broadcast` lane (`1,000/s`), bypassing the 30/s cap |

## Proactive Outbound Pacing with `RequestQueue`

[`RequestQueue`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/queue.rs) implements `Transformer`, so attaching it once protects every `ctx.answer(...)` and `api.execute(...)` call across your entire bot. `getUpdates` bypasses the queue automatically so intake never stalls behind outbound traffic.

Enable the `tokio` feature on `relega` alongside its default features.

Set `BOT_TOKEN`. Run each setup snippet inside a function returning `Result<(), Box<dyn std::error::Error + Send + Sync>>` and finish with `Ok(())`.

```rust
use std::time::Duration;
use relega::runtime::queue::{Pacing, PerChatLimits, QueueConfig, QueueRule, RequestQueue};
use relega::runtime::TokioSleeper;
use relega::telegram::client::retry::RetryPolicy;

let queue = RequestQueue::new(
    QueueConfig::telegram()
        .rule(QueueRule::new("checkout", 30, Duration::from_secs(1), 0))
        .rule(QueueRule::new("interactive", 25, Duration::from_secs(1), 2))
        .rule(QueueRule::new("bulk", 15, Duration::from_secs(1), 8))
        .per_chat(Some(PerChatLimits::telegram()))
        .pacing(Pacing::Smooth)
        .max_queue_size(Some(5_000)),
);

let api = relega::telegram::client_from_token(std::env::var("BOT_TOKEN")?)?
    .with_transformer(queue.clone())
    .with_retry(RetryPolicy::telega(), TokioSleeper);
```

### Priority Lanes & Reserved Bandwidth

Lower `priority` numbers run first (`0` beats `2`, which beats `8`). Whenever multiple priority tiers are configured, `QueueConfig` automatically reserves `max(1, overall_rate / 5)` slots exclusively for the highest-priority tier (override with `.reserve(Some(n))`).

Tag specific calls with a rule using `Client::execute_with_rule` or `Request::with_rule`:

```rust
use relega::telegram::client::requests::{AnswerPreCheckoutQuery, SendMessage};
use relega::telegram::{Telegram, BotError};

async fn send(api: &Telegram, query_id: String, chat_id: i64) -> Result<(), BotError> {
    // Jumps straight to the front of the queue (Telegram enforces a 10s deadline!)
    api.execute_with_rule("checkout", AnswerPreCheckoutQuery::new(query_id, true))
        .await?;

    // Background notification yields to interactive replies
    api.execute_with_rule("bulk", SendMessage::new(chat_id, "Weekly digest ready."))
        .await?;
    Ok(())
}
```

### Burst vs. Smooth Pacing & Queue Backpressure

- **`Pacing::Burst` (default):** dispatches up to the window limit immediately as requests arrive — lowest latency for interactive chat replies.
- **`Pacing::Smooth`:** spaces admissions evenly (`window / rate`) across the window — reduces sudden micro-bursts during heavy group fan-out or announcements.
- **Bounded waiting:** set `.max_queue_size(Some(n))` so runaway traffic fails fast with `ClientError::QueueFull` instead of accumulating unbounded memory. Monitor `queue.len()`, `queue.in_flight()`, and `queue.is_overheated()` in metrics and health probes.
- **Clean shutdown:** call `queue.shutdown()` during graceful shutdown to wake blocked waiters immediately with `ClientError::QueueClosed`.

## Handling `429 Too Many Requests` with `RetryPolicy`

Even with proactive pacing, temporary Telegram spikes or multiple processes sharing a token can still trigger HTTP `429`. Attach `RetryPolicy::telega()` with `TokioSleeper`:

- Retries execute **inside** the acquired `RequestQueue` permit.
- When Telegram returns `429` with `retry_after <= max_retry_after` (default `60s`), `Client` sleeps for the exact requested duration and retries automatically.
- If `retry_after` exceeds `max_retry_after`, `Client` returns `ClientError::Telegram` immediately so you can defer the work to a persistent `Scheduler` job instead of tying up an actor turn.
- Inspect errors manually with `err.retry_after()`, `err.classify()`, `err.is_bot_blocked()`, and `err.migrate_to_chat_id()`.

:::caution[Idempotency on retries]
`RetryPolicy::telega()` retries `429` responses (because Telegram explicitly rejected execution before acting) and retries `5xx` / transport disconnects **only for idempotent methods** (`RetryOn::OnlyIdempotent`). Do not set `RetryOn::Always` blindly on `sendMessage` or payment calls unless duplicate delivery is acceptable.
:::

## Bulk Broadcasting & Paid Broadcasts

Do not write a raw `for chat_id in users { send_message().await }` loop for thousands of recipients — a process restart loses track of who already received the announcement. Use [`relega_tokio::broadcast::Broadcast`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/broadcast.rs):

- Feeds sends through your `RequestQueue`-backed `Telegram` client.
- `.checkpoint(store, "spring-release").checkpoint_every(50).run_checked().await` saves progress in `KvBroadcastCheckpointStore`, checks the recipient fingerprint and locks the campaign. Recovery resumes from the last saved offset. Messages sent before the next checkpoint may be delivered again.
- For paid broadcasts, set `.allow_paid_broadcast(true)` on the request or in `ClientDefaults` before the queue. With no explicit rule, `RequestQueue` selects the 1,000/s `paid_broadcast` lane. An explicit rule takes precedence.

## Inbound User Flood Control (`RateLimitLayer`)

Outbound pacing protects your bot from Telegram's API caps; inbound rate limiting protects your bot from a single abusive user spamming commands. Mount `RateLimitLayer` on your `Router` (or a specific `.scope(...)`) to throttle per-key incoming turns before handlers run.
