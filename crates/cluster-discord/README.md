# relega-cluster-discord

Cluster Discord Gateway & HTTP Interactions ingress and replicated outbox bridge over `relega-cluster-net` (zero Telegram dependencies):

- **Canonical Discord `ChatKey` routing (`DiscordKeyMode`)**: lossless, deterministic mapping for `(application_id, guild_id, channel_id, thread_id, user_id)` onto `relega_cluster::ChatKey` and `shard_for_key`.
- **Cluster Discord Ingress (`ClusterDiscordIngress`)**: admits Gateway events and HTTP Interactions via `Command::Admit` with Snowflake deduplication (`Accepted`, `Duplicate`, `Full`, `Unknown`).
- **Replicated Non-Idempotent Outbox (`DiscordOutboundIntent` + `DiscordRestReceiver<T>`)**: serializes any generated `relega_discord_client::Request` into the replicated outbox log and delivers strictly through `ExternalDeliveryWorker` + `Command::Ack` with explicit `reconcile_unknown_effect` support.
- **Epoch-Fenced Worker (`ClusterDiscordWorker`)**: claims partition ownership (`Command::Claim`), decodes the head Discord event BEFORE `Command::Begin`, revokes with `Command::Fail` on handler errors so `chat.running` never wedges, and commits state + outbound intents atomically via `Command::Finish`.
