# relega-cluster-telegram

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](../../Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](../../LICENSE-MIT)
[![Cluster](https://img.shields.io/badge/bridge-Telegram%20%E2%86%94%20Quorum-26A5E4)](Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](../../Cargo.toml)

Opt-in Telegram-to-cluster ingress and outbox worker bridge connecting webhooks and single-receiver polling to [`relega-cluster-net`](../cluster-net/README.md) while keeping Telegram types strictly out of the neutral cluster driver.

<p align="center">
  <img src="../../docs/assets/crates/cluster-telegram.png" alt="relega-cluster-telegram — cosmic electrical relay bridge receiving a white-and-cobalt paper plane and fanning energy into three hexagonal quorum nodes" width="220" />
  <br />
  <sub><em><code>relega-cluster-telegram</code> — quorum-backed Telegram webhook, polling, and outbox bridge over <code>relega-cluster-net</code>.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-cluster-telegram">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#components--guarantees">Components &amp; guarantees</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="../../README.md">Workspace</a>
</p>

## Why relega-cluster-telegram?

Running a Telegram bot across a replicated cluster raises four sharp integration boundaries: mapping rich Telegram `SessionKey` variants losslessly onto partition keys, acknowledging webhooks/polling offsets *only* after quorum commit, preventing corrupt payloads from wedging a chat's running slot, and respecting Telegram's lack of caller-supplied `sendMessage` idempotency keys.

`relega-cluster-telegram` bridges those boundaries cleanly without leaking Telegram into `relega-cluster-net`:

- **Lossless versioned key mapping.** Maps every canonical `SessionKey` variant (`ChatSender`, `Chat`, `User`, `Business`, `Unknown`, plus optional forum topics) into versioned `ChatKey { bot, chat, scope }` values isolated by `bot_id` and routed deterministically via SHA-256 shards.
- **Quorum-backed `AckBoundary::ClusterLogged` ingress.** Webhooks return HTTP `200` strictly after quorum commit (or for a confirmed duplicate, even if the inbox is full or completed) and `503` on lost quorum, full queue, conflict, or `Unknown`; single-receiver polling advances its cursor strictly along the contiguous admitted prefix without claiming chat ownership.
- **Decode-before-`Begin` worker isolation.** [`ClusterTelegramWorker`](src/lib.rs) decodes updates *before* proposing `Command::Begin` (preventing corrupt JSON from wedging `chat.running`), proposes `Command::Fail` on handler/serialization failure after `Begin`, and surfaces `TurnExhausted` explicitly.
- **Honest non-idempotent Bot API outbox.** [`TelegramBotApiReceiver`](src/lib.rs) allowlists 63 typed JSON Bot API methods (rejecting non-replayable multipart uploads) and always reports `supports_dedup() == false` so lost `sendMessage` responses halt under `ClaimState::Unknown` until explicit operator reconciliation.

> **Precondition:** Every [`ClusterNode`](../cluster-net/README.md) backing `ClusterWebhookIngress` or `ClusterPollingIngress` **must** configure `NodeConfig::entity_scope = false` (`ReceiptScope::Bot`) so Telegram `(bot_id, update_id)` deduplication spans the partition.

## It provides

- **Canonical keying & sharding** ([`src/lib.rs`](src/lib.rs)) — `KeyMode::{ChatAndSender, Chat, User, ChatTopicAndSender, Custom}`, `session_key_to_chat_key` (`v1:cs:{u}`, `v1:c`, `v1:u`, `v1:sc:{c}`, `v1:biz:{u|c|n}:{conn}`, `v1:poll:{id}`, `v1:unk`, optional `v1:topic:{thread_id}:...`), `canonical_chat_key_string`, `shard_for_chat_key`, `chat_key_for_update`, `chat_key_for_update_with_mode`
- **Cluster webhook ingress** — `ClusterWebhookIngress` (implements `relega_tokio::WebhookIngress` with `AckBoundary::ClusterLogged`, `/healthz` readiness probing node state + `Command::Barrier`, forbidding webhook replies)
- **Cluster polling ingress** — `ClusterPollingIngress` (implements `relega_tokio::DurableIngress`, recovering offsets after restart from cluster receipts, using canonical blocking keys in `Polling::admit_batch`, halting cleanly with `PollError::DurableIngress` if a shard halts)
- **Replicated worker & Bot API outbox** — `ClusterTelegramWorker` (`for_key`, `run_next_turn`, `run_next_turn_fallible`, `drain_outbox`, `reconcile_unknown_effect`), `TelegramOutboundIntent`, `TelegramTurnEffects`, `collect_turn_intents`, and `TelegramBotApiReceiver<T: Transport>`

## Quick start

```rust
use relega_cluster_telegram::{ClusterWebhookIngress, KeyMode};
use std::time::Duration;

let ingress = ClusterWebhookIngress::new(cluster_node.clone(), 0, bot_id, Duration::from_secs(5))
    .with_key_mode(KeyMode::ChatAndSender);
// Plug into `WebhookHandle` (with `AckBoundary::ClusterLogged`) or `Polling::cluster_ingress(...)`
// while `ClusterTelegramWorker` claims keys, executes pure/async turns, and drains outbound intents.
```

See [`crates/cluster-telegram/tests/cluster_telegram.rs`](tests/cluster_telegram.rs) for end-to-end webhook failover, real-HTTP polling recovery, and `Unknown` outbox reconciliation tests.

## Architecture

Telegram updates enter through webhook or single-receiver polling ingress, commit to the replicated partition via `Command::Admit`, execute inside `ClusterTelegramWorker`, and drain outbound intents through `ExternalDeliveryWorker` with an explicit `Unknown` reconciliation gate.

<p align="center">
  <img src="../../docs/diagrams/d2/26-cluster-telegram-bridge.svg" alt="Cluster Telegram bridge from webhook/polling ingress through session_key_to_chat_key and ClusterNode to ClusterTelegramWorker and non-idempotent TelegramBotApiReceiver" width="520" />
  <br />
  <sub><em>Telegram webhook/polling admission, replicated turn execution, and non-idempotent outbox delivery (<a href="../../docs/diagrams/d2/26-cluster-telegram-bridge.d2">D2 source</a>).</em></sub>
</p>

```text
Telegram Updates (Webhook POST / Single-Receiver getUpdates)
└── ClusterWebhookIngress / ClusterPollingIngress
    └── session_key_to_chat_key (bot_id + versioned scope) -> SHA-256 shard
        └── ClusterNode (ReceiptScope::Bot, Command::Admit -> 200 / offset advance)
            └── ClusterTelegramWorker (decode -> Claim -> Begin -> handler -> Finish(intents))
                └── ExternalDeliveryWorker -> TelegramBotApiReceiver (supports_dedup = false)
                    ├── Confirmed     -> Command::Ack
                    └── ResponseLost  -> ClaimState::Unknown (blocked until reconcile_unknown_effect)
```

## Components & guarantees

| Component | Key behavior |
| --- | --- |
| **`ClusterWebhookIngress`** | `Admitted` / `Duplicate(seq)` -> HTTP `200`; `Full` / lost quorum / `Unknown` / `ConflictingUpdate` -> HTTP `503`; `/healthz` verifies node not `Draining`/`Dead` + `Command::Barrier`; webhook replies forbidden |
| **`ClusterPollingIngress`** | Owns local `offset` only; never claims chat ownership; never eagerly prunes cluster receipts in `confirm_offset`; recovers cleanly after restart via cluster receipts |
| **`ClusterTelegramWorker`** | Decodes `Update` before `Command::Begin`; proposes `Command::Fail` on post-`Begin` errors; commits snapshot + `Vec<TelegramOutboundIntent>` atomically in `Command::Finish` |
| **`TelegramBotApiReceiver`** | Allowlists 63 typed JSON Bot API methods; rejects multipart uploads; returns `DeliveryOutcome::ResponseLost` on HTTP 5xx / invalid envelope / transient transport errors -> `ClaimState::Unknown` |

## Features & boundaries

- **Features:** none (`publish = false`, internal workspace bridge crate).
- **Dependencies (`cargo relega graph`, `Build::ClusterTelegram`):** depends on `relega-telegram-client`, `relega-cluster`, `relega-cluster-net`, `relega-core` (`telegram`), `relega-tokio` (`telegram`), `serde`, `serde_json`, and `thiserror`. Enforced to never leak Telegram dependencies back into `relega-cluster-net` or neutral builds.

## Verification

```sh
cargo test --locked -p relega-cluster-telegram
cargo relega test cluster
```

Key suite: [key mapping, sharding, webhook failover, polling recovery & `Unknown` reconciliation](tests/cluster_telegram.rs).

## Related crates & docs

- [Cluster Guide](https://bondiano.github.io/relega/docs/cluster/) · [Telegram Acknowledgment Boundary](https://bondiano.github.io/relega/docs/telegram-guide/#ack) · [Messaging & Recovery](https://bondiano.github.io/relega/docs/messaging/)
- Sibling crates: [`relega-cluster-net`](../cluster-net/README.md) · [`relega-cluster`](../cluster/README.md) · [`relega-tokio`](../tokio/README.md) · [`relega-axum`](../axum/README.md)

## License

Dual-licensed under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option.
