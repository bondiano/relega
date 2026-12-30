---
title: "Deployment Checklist"
description: "Pre-launch production checklist for Relega bots covering intake security, flood limits, durable storage, graceful shutdown, schema evolution, and observability."
sidebar:
  label: "Deployment Checklist"
---

Run through this checklist before shipping a Relega bot to production. For concrete `systemd` units, `Dockerfile` templates, and recovery commands, pair this page with the [Deployment & Operations Guide](/relega/docs/operations/).

## 1. Intake & Transport

- [ ] **Pick one intake mode per token:** never run `Polling` and webhook workers concurrently against the same `BOT_TOKEN` (`Polling` calls `deleteWebhook` at startup).
- [ ] **Keep `allowed_updates` tight:** rely on Relega's static `Program::metadata()` inference rather than subscribing to unused update kinds.
- [ ] **Verify webhook secret in constant time:** always configure a high-entropy `WebhookConfig::secret_token(...)` and pass the same token to `setWebhook`.
- [ ] **Bound webhook payloads:** keep `WebhookConfig::max_body_bytes(...)` set so oversized requests abort with `413 Payload Too Large` while streaming.
- [ ] **Restrict webhook source IPs (optional):** enable `WebhookIpFilter::TelegramDirect` or `WebhookIpFilter::TelegramTrustedProxy(...)` in `relega-axum` (never trust raw `X-Forwarded-For` without an explicit trusted-proxy extractor).
- [ ] **Terminate TLS at the edge:** run HTTPS 1.2/1.3 at Caddy/nginx/Envoy/ALB and keep `/healthz` internal to your orchestrator.
- [ ] **Check proxy & poll timeouts:** when running behind a proxy, verify `timeout >= poll_timeout + 5s` (see [Proxy Support](/relega/docs/proxy/)).

## 2. Rate Limits & Retries

- [ ] **Attach `RequestQueue`:** wrap `Telegram` with `RequestQueue::new(QueueConfig::telegram())` so global (30/s) and per-chat limits are respected proactively (see [Flood Limits](/relega/docs/flood-limits/)).
- [ ] **Prioritize time-critical calls:** put `answerPreCheckoutQuery` (10-second deadline) and interactive replies in higher-priority `QueueRule` lanes ahead of bulk notifications.
- [ ] **Configure idempotent retries:** attach `.with_retry(RetryPolicy::telega(), TokioSleeper)` so `429 retry_after` and idempotent `5xx`/disconnects recover automatically without double-sending non-idempotent POSTs.
- [ ] **Throttle abusive users:** mount `RateLimitLayer` on user-facing routes and `early_filter` on `Registry` to drop spam before spawning actors.
- [ ] **Use checkpointed broadcasts:** send bulk announcements through `Broadcast::new(...).checkpoint(...)` rather than an untracked loop.

## 3. State, Durability & Upgrades

- [ ] **Choose the right `AckBoundary`:** use `Polling::durable_ingress` or `AckBoundary::Logged` (SQLite WAL or PostgreSQL) whenever losing an update on crash is unacceptable.
- [ ] **Put SQLite on local POSIX storage:** never store `.sqlite3` files on NFS/SMB; schedule online backups (`sqlite3 bot.db ".backup ..."`).
- [ ] **Version your schemas:** use `VersionedSessionStore` with explicit `SessionCodec::CURRENT_VERSION` and decoupled `#[step("wire_name")]` names in `relega-flow` so rolling deploys and rollbacks never corrupt sessions.
- [ ] **Have an `Unknown` & `FailureLog` playbook:** know how your team inspects `FailureLog::list(...)`, reconciles `EffectStatus::Unknown` (`MarkDelivered` vs `Retry`), and runs `ManualReplayer` (see [Reliability](/relega/docs/reliability/)).
- [ ] **Guard multi-process writers:** never point two independent processes at one SQLite file as writers or share a bot token without `OwnerEpoch` fencing (`PostgresDurableHost` / `relega-cluster-net`).

## 4. Concurrency, Supervision & Shutdown

- [ ] **Bound `Registry` resources:** set explicit `max_in_flight`, `max_actors`, `mailbox_capacity`, `idle_timeout`, and `turn_timeout` matching your container RAM and latency budget (see [High Load](/relega/docs/scaling/)).
- [ ] **Isolate panics & poison keys:** configure `PanicPolicy::Restart`, `restart_budget(max_restarts, window)`, and `on_unfinished(...)`.
- [ ] **Wire coordinated graceful shutdown:** listen on `shutdown_signal()` (`SIGINT` + `SIGTERM`), stop intake first (flipping `/healthz` to `503`), drain `actors.shutdown(grace)`, drain `scheduler.shutdown(...)`, call `queue.shutdown()`, and flush DB handles.
- [ ] **Match supervisor stop timeouts:** set `TimeoutStopSec` / `terminationGracePeriodSeconds` strictly above `actor_grace + scheduler_grace`.

## 5. Security & Secrets

- [ ] **Keep secrets out of git and logs:** load `BOT_TOKEN`, webhook secrets, database URIs, and proxy passwords from environment variables or a secret manager (Relega redacts credentials in `TransportError` and `OpaqueError`).
- [ ] **Verify Mini App & Login Widget data:** always convert raw `initData` into `VerifiedInitData` via `relega-telegram-webapp` before trusting user IDs.
- [ ] **Enforce authorization at compile time:** protect staff/admin routes with `.authorize(check, on_deny)` and require `Grant<Admin>` in handlers.

## 6. Commands, Testing & Observability

- [ ] **Sync command menus at startup:** enable `.sync_commands()` (with `CommandLocalizer` for multilingual bots) so Telegram's `/` menu matches your `#[derive(BotCommands)]` enum.
- [ ] **Cover critical flows offline:** run `relega_testing::conversation()` and `DialogDriver` snapshot tests in CI before deploying (see [Testing](/relega/docs/testing/)).
- [ ] **Export metrics & structured logs:** enable `tracing` JSON logs, Prometheus `MetricsSink` (`feature = "metrics"`), and import [`examples/grafana/relega.json`](https://github.com/bondiano/relega/blob/main/examples/grafana/relega.json).
- [ ] **Verify live diagnostics:** enable `route_heatmap(true)` and `flight_recorder(capacity)` if you operate the bot with `relega-observer`.
