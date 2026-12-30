---
title: "Relega Operations Guide"
description: "Deployment, shutdown, upgrade, and recovery playbook covering polling, webhooks, databases, and supervision."
sidebar:
  label: "Deployment & Operations"
---

Deployment, shutdown, upgrade, and recovery playbook covering polling, webhooks, databases, and supervision.

---

## 1. Polling Mode (`relega` + `tokio`)

### Environment Variables

| Variable | Required | Purpose |
| --- | --- | --- |
| `BOT_TOKEN` | Yes | Telegram Bot API token (`123456:ABC...`). Keep out of logs; Relega redacts secrets via `secrecy`. |
| `BOT_API_BASE_URL` | No | Override Bot API root (for local Bot API servers or tests). Defaults to `https://api.telegram.org`. |
| `DATABASE_PATH` / `RELEGA_PG_URL` | Optional | Persistent SQLite file path or PostgreSQL connection URI for session, schedule, and durable-turn recovery. |

### Startup to First Update

1. Construct the HTTP transport (`relega::telegram::Telegram::from_env()` or `Client::new(ReqwestTransport::new(token)?)`), optionally wrapped with `RetryPolicy::telega()` and `RequestQueue::new(QueueConfig::telegram())`.
2. Start the keyed actor registry (`Registry::new(program, default_state)` or `Registry::keyed_with_loader(...)`).
3. Configure `Polling::new(api, actors)`:
   - `allowed_updates` is derived statically from registered plugins (`Program::metadata()`). Pass `.allowed_updates(...)` only when overriding manually.
   - Opt into startup menu publication with `.sync_commands(CommandSyncConfig::new())`. Failures abort startup before `on_start` runs.
   - For durable intake, attach `.durable_ingress(SqliteDurableHost::open(path)?)` (or `PostgresDurableHost`) so Telegram offsets advance **only after** `Tx1` commits the update and `(bot_id, update_id)` receipt.
   - Choose an explicit [`PollingAckMode`](https://github.com/bondiano/relega/blob/main/crates/tokio/src/polling.rs) via `.ack_mode(...)`:
     - `PollingAckMode::OnCompleteBarrier` (default): safest single-batch offset barrier; waits for the batch to finish before advancing `offset`.
     - `PollingAckMode::DurablePipelined { max_in_flight }`: advances Telegram `offset` immediately after `DurableIngress::admit` commits `Tx1`, caps concurrent turns via `max_in_flight`, and tracks a contiguous completed-prefix checkpoint (`Progress::completed_offset`, `Running::completed_offset`). Requires `.durable_ingress(...)`.
     - `PollingAckMode::InMemoryPipelined { max_in_flight }`: advances `offset` once updates enter bounded actor mailboxes (applying backpressure without skipping on `Full` and draining in-flight turns on `Ctrl+C`; unfinished RAM turns are lost on `SIGKILL`).
4. `Polling::start()` runs `getMe` (`BotFullInfo`), `deleteWebhook`, optional command sync, `on_start`, and begins long polling.

> **Note:** Calling `deleteWebhook` clears any active webhook on the bot token. Never run polling and webhook workers against the same bot token concurrently.

---

## 2. Webhook Mode (`relega-axum`)

### Reverse Proxy & TLS

![Production webhook intake, reverse proxy TLS, edge guards, /healthz, and AckBoundary](/relega/diagrams/d2/16-webhook-operations.svg)

Terminate TLS 1.2/1.3 at a reverse proxy (Caddy, nginx, Envoy, or cloud ALB) and forward only the configured webhook path to your Relega process over loopback or a private network. Keep `/healthz` internal to your orchestrator/load balancer.

```text
Telegram (HTTPS + X-Telegram-Bot-Api-Secret-Token)
   │
   ▼
Reverse Proxy (TLS termination, HTTP/1.1 or HTTP/2, request size cap)
   │  http://127.0.0.1:8080/telegram/webhook
   ▼
relega-axum (`webhook_router` merged with `/healthz` and app routes)
```

### Configuration Checklist

- **Secret verification:** always set a high-entropy `WebhookConfig::secret_token(...)` (verified with constant-time `subtle` comparison) and pass the same secret to `setWebhook`.
- **Body size limit:** keep `WebhookConfig::max_body_bytes(...)` bounded (default protects memory before JSON parsing).
- **Readiness & liveness (`/healthz`):** mount the health probe backed by `Actors::health()`. It returns `200 OK` while accepting work and transitions to `503 Service Unavailable` immediately when graceful shutdown starts, allowing load balancers to stop routing new deliveries before the socket closes.
- **Admission & HTTP status semantics:**
  - `200 OK` — update durably admitted (or already present as a duplicate ticket in logged durable mode).
  - `401 Unauthorized` — missing or mismatched `X-Telegram-Bot-Api-Secret-Token` (zero body bytes read).
  - `413 Payload Too Large` — body exceeds `max_body_bytes` (rejected while streaming).
  - `503 Service Unavailable` — actor mailbox full, disk write failed, or server draining; Telegram retries later.
- **Webhook reply trade-off:** `AckBoundary::InMemory { allow_webhook_reply: true }` allows inline HTTP response replies (`WebhookResponder`), but offers no durable intake guarantee. Use durable logged ingress (no inline webhook reply) whenever losing a turn on crash is unacceptable.

---

## 3. Graceful Shutdown

Wire `SIGINT` and `SIGTERM` into one coordinated drain sequence:

1. **Stop intake first:** cancel `Polling` (`running.stop().await`) or stop accepting new webhook HTTP connections (switching `/healthz` to `503`).
2. **Drain actors with a finite grace window:** `let drained = actors.shutdown(Duration::from_secs(20)).await;`
   - Any turn still unfinished when the grace deadline expires is handed to `Registry::on_unfinished(...)`. Persist those payloads into `FailureLog` for inspection and single replay after restart.
3. **Drain background jobs & outbound queues:**
   - `let job_report = scheduler.shutdown(Duration::from_secs(10)).await;` (inspect `unfinished_job_ids` and `timed_out`).
   - `queue.shutdown();` wakes any blocked outbound waiters cleanly with `ClientError::QueueClosed`.
4. **Flush durable storage:** drop `SqliteStore` / `SqliteDurableHost` / `PgPool` cleanly before returning `Ok(())` from `main`.

Match container/systemd stop timeouts (`TimeoutStopSec=35s`, Kubernetes `terminationGracePeriodSeconds: 35`) to stay strictly above `actor_grace + scheduler_grace`.

---

## 4. Safe Upgrades & Draining In-Flight Dialogs

### Schema Versioning

- **Sessions (`VersionedSessionStore`):** bump `SessionCodec::CURRENT_VERSION` whenever serialized fields change, and decode older versions in `decode_version(version, raw)`. Unwrapped legacy records decode as `v0`. A failed decode or unknown future version returns `SessionError::Codec` and **preserves the original stored bytes intact** so rolling back does not lose data.
- **Flows & Dialogs (`relega-flow`):** `FlowInstance` envelopes carry both `envelope_version` and `data_version`, and step identifiers use decoupled wire names (`#[step("wire_name")]`). Never read a newer unsupported version partially.
- **Callback revisions:** dialog callback payloads carry a mandatory base36 render revision (`dlg:<dialog>:<window>@<rev>:<action>`), so buttons rendered before an upgrade cannot mutate a newer state revision.

### Draining When Dropping an Old Schema

When removing support for a legacy `SessionCodec` or `Flow` data version:

1. **Deploy dual-read version (`N`):** decode both `v(N-1)` and `vN`, writing `vN` on every transition.
2. **Drain or migrate remaining `v(N-1)` rows:**
   - Either wait for the flow's logical `ttl` (total wall-clock lifetime from creation) to expire inactive dialogs naturally, OR run a one-off migration scan over `KeyValueStore::scan_all` rewriting remaining `v(N-1)` records via `compare_and_set`.
   - For an immediate hard cutover without migration, stop intake, drain active turns, verify zero active `v(N-1)` rows remain (or intentionally archive/reset them), and start the new binary.
3. **Deploy version `N+1`:** remove the `v(N-1)` decoder branch only after step 2 reaches zero rows.

---

## 5. Database Recovery, `Unknown` Effects, and Manual Replay

### SQLite (`relega-sqlite`)

- Always store the `.sqlite3` file on a local POSIX filesystem (never NFS/SMB). `SqliteStore` and `SqliteDurableHost` enable `WAL` mode and verify `PRAGMA synchronous = FULL` on every connection.
- Back up live databases using SQLite's online backup API (`sqlite3 bot.db ".backup bot-backup.db"`) rather than copying raw files mid-write; if copying offline, copy `.sqlite3`, `-wal`, and `-shm` together after clean shutdown.
- After an OS crash (`SIGKILL` or power loss on a barrier-honoring filesystem), restarting the process on the same file replays WAL automatically, restores unfinished durable inbox entries in sequence order, and preserves `(bot_id, update_id)` deduplication tickets across gaps.

### Reconciling `EffectStatus::Unknown`

When a network timeout or crash occurs **after** transmitting a non-idempotent API call (such as `sendMessage` or `refundStarPayment`) and **before** recording its response:

1. The domain commit remains durable (`Committed`), while the outbox effect is marked `EffectStatus::Unknown`.
2. Restarting or redelivering the input **never** auto-resends an `Unknown` effect (`BlockedByUnknown`), preventing duplicate messages or double refunds.
3. Inspect the receiver/Telegram state (or check the payment/message ledger), then explicitly reconcile the outbox entry (`ReconcileAction::MarkDelivered` or `ReconcileAction::Retry`) before clearing the block.

### Inspecting & Replaying `FailureLog`

1. List failed or timed-out turns via `FailureLog::list(...)` (kept strictly outside normal user command routes).
2. Fix the underlying outage or permission issue.
3. Run `ManualReplayer::replay_all(&failure_log, page_size, authorize_fn, replay_fn)`:
   - Entries whose `authorize_fn` denies permission (for example after a role revocation) remain recorded as `unauthorized` and are not executed.
   - Succeeded entries are deleted from `FailureLog`.
   - Still-failing or corrupt entries remain with incremented `attempts` and updated cause.

---

## 6. Deployment Templates & Multi-Process Limits

### Choosing a Deployment Topology

| Topology | Storage / Coordination | Process Limit | What Survives Crash |
| --- | --- | --- | --- |
| Single process + memory | `Registry` (in-memory) | **1 process** | Nothing across restart; best-effort only |
| Single process + SQLite | `SqliteStore` / `SqliteDurableHost` | **1 bot process** per DB file (scheduler workers may share the file via CAS) | Sessions, counters, reminders, durable inbox/outbox/receipts |
| Multi-worker + PostgreSQL | `PostgresKvStore` / `PostgresDurableHost` | **N workers** sharing one DB with `OwnerEpoch` fencing & CAS | Same as SQLite plus cross-worker failover and shared schedule claiming |
| Replicated cluster | `relega-cluster-net` (3 or 5 voters + workers, TCP+mTLS) | **3+ voters** (survives minority failure; 2-of-3 quorum) | Quorum-replicated inbox, snapshots, handoff, and external delivery claims |

> **Multi-process rule:** Never run two polling loops for the same bot token, and never mount two independent writers without `OwnerEpoch` fencing (`VersionedSessionStore::claim_owner`) or transactional CAS (`PostgresDurableHost` / `ClusterNode`).

### Minimal `systemd` Service (Single Host)

```ini
[Unit]
Description=Relega Telegram Bot
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=relega
Group=relega
WorkingDirectory=/var/lib/relega
EnvironmentFile=/etc/relega/bot.env
ExecStart=/usr/local/bin/my-relega-bot
Restart=on-failure
RestartSec=3s
KillSignal=SIGINT
TimeoutStopSec=35s
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=/var/lib/relega

[Install]
WantedBy=multi-user.target
```

### Ready-Made Deploy Kits (`deploy/` & `relega new --deploy`)

Relega ships production deployment kits in [`deploy/`](https://github.com/bondiano/relega/tree/main/deploy) and generates project-specific copies via `relega new --deploy docker|compose|k8s|all`:

- **Multi-stage container ([`deploy/Dockerfile`](https://github.com/bondiano/relega/blob/main/deploy/Dockerfile)):** `runtime-distroless` (`gcr.io/distroless/cc-debian12:nonroot`) for minimal stateless/DB bots, and `runtime-cluster` (non-root Debian slim with `curl`) for Kubernetes `preStop` cluster drain hooks.
- **Full observability stack ([`deploy/docker-compose.yml`](https://github.com/bondiano/relega/blob/main/deploy/docker-compose.yml)):** bot + PostgreSQL 17 (`pgvector`) + Valkey 8 / Redis + Jaeger v2 (OTLP HTTP `4318`) + Prometheus + Grafana pre-provisioned with [`examples/grafana/relega.json`](https://github.com/bondiano/relega/blob/main/examples/grafana/relega.json).
- **Kubernetes StatefulSet Helm chart ([`deploy/helm/relega/`](https://github.com/bondiano/relega/tree/main/deploy/helm/relega)):** 3-voter `relega-cluster-net` `StatefulSet` with headless Service DNS seed discovery (`SeedEndpoint::HostPort`), mTLS Secrets, quorum-preserving `PodDisruptionBudget`, `/healthz` + `/readyz` probes, and `lifecycle.preStop` calling `POST /_relega/cluster/drain`.

```sh
# Scaffold a standalone project with Docker, Compose, and Kubernetes manifests:
relega new my-agent --template agent --storage postgres --otel --deploy all

# Or render the workspace Helm chart directly:
helm template relega deploy/helm/relega --set image.repository=ghcr.io/your-org/relega-bot
```

Mount a persistent volume at `/var/lib/relega` when using SQLite or `DiskReplicaStore`, and point readiness probes at `GET /readyz` (or `GET /healthz` for webhook-only services).
