# `relega-cluster-telegram`

Opt-in Telegram-to-cluster ingress and worker bridge connecting Telegram webhooks and long polling to [`relega-cluster-net`](../cluster-net/README.md) without leaking Telegram types into the neutral cluster driver (enforced by `cargo relega graph`). See the [cluster guide](../../docs/cluster.md) and [Telegram acknowledgment boundary](../../docs/telegram-guide.md#ack).

## Components

- **Canonical key mapping ([`KeyMode`](src/lib.rs), [`session_key_to_chat_key`](src/lib.rs), [`shard_for_chat_key`](src/lib.rs)):** losslessly maps all canonical `SessionKey` variants (`ChatSender`, `Chat`, `User`, `Business`, `Unknown`) plus optional forum-topic keys into versioned `ChatKey { bot, chat, scope }` values isolated by `bot_id`, with SHA-256 partition routing (`shard_for_key`).
- **Cluster Webhook ([`ClusterWebhookIngress`](src/lib.rs)):** plugs into `relega-tokio::webhook` with `AckBoundary::ClusterLogged`. Returns `200` only after quorum commit (or for a confirmed duplicate, even when the queue is full or the turn has completed), returns `503` on lost quorum, full queue, conflict, or `Unknown`, probes cluster health for `/healthz`, and forbids webhook replies.
- **Cluster Polling ([`ClusterPollingIngress`](src/lib.rs)):** plugs into `Polling::cluster_ingress`. Advances the bot cursor strictly along the contiguous admitted prefix, never claims chat ownership, recovers after restart without a saved offset by matching cluster receipts, uses canonical ingress blocking keys in `Polling::admit_batch`, and halts cleanly with `PollError::DurableIngress` if the backing shard halts.
- **Worker & Non-Idempotent Outbox ([`ClusterTelegramWorker`](src/lib.rs), [`TelegramBotApiReceiver`](src/lib.rs)):** decodes updates before proposing `Command::Begin`, proposes `Command::Fail` on handler/serialization failure after `Begin`, executes outbound Bot API intents strictly through the replicated outbox with `supports_dedup() == false` (marking lost `sendMessage` responses `Unknown` until explicit operator reconciliation), and surfaces `TurnExhausted` explicitly.

> **Precondition:** cluster nodes serving `ClusterWebhookIngress` or `ClusterPollingIngress` must configure `NodeConfig::entity_scope = false` (`ReceiptScope::Bot`) so Telegram `(bot_id, update_id)` deduplication spans the partition.

## Verification

```sh
cargo test --locked -p relega-cluster-telegram
cargo relega test cluster
```
