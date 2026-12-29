# relega-inspect

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Protocol](https://img.shields.io/badge/API-HTTP%20%7C%20JSON%20%7C%20SSE-26A5E4)](https://github.com/bondiano/relega/blob/main/crates/inspect/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Embeddable loopback-first admin HTTP, JSON, and Server-Sent Events (SSE) introspection server for Relega actor runtimes ([`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md)), durable turn hosts ([`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md)), and live cluster nodes ([`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md)).

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/inspect.png" alt="relega-inspect — cosmic electrical relay illuminated through a glowing crystal magnifying lens revealing concentric telemetry rings" width="220" />
  <br />
  <sub><em><code>relega-inspect</code> — loopback-first HTTP/JSON/SSE introspection server with secret redaction and audited mailbox edits.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-inspect">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#http--sse-endpoints">HTTP &amp; SSE endpoints</a> ·
  <a href="#security-defaults">Security defaults</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a>
</p>

## Why relega-inspect?

When a stateful bot stalls in production — a stuck actor mailbox, a quarantined key, an `Unknown` outbox effect blocking a chat, or a hot route — operators usually resort to grepping noisy logs or restarting the entire process and losing live state.

`relega-inspect` embeds an Erlang-Observer-style introspection plane directly inside your process with safe-by-default guardrails:

- **Loopback / Unix socket & read-only by default.** Binds `127.0.0.1:9091` (or a Unix domain socket) with `allow_mutations: false` — every mutating endpoint (`PATCH`/`POST`) returns `403 Forbidden` and writes a `"denied"` audit entry unless explicitly opted in.
- **Secret redaction before JSON leaves the process.** [`JsonInspectCodec`](https://github.com/bondiano/relega/blob/main/crates/inspect/src/codec.rs) automatically scrubs keys containing `token`, `secret`, `password`, `passwd`, `api_key`, `apikey`, `authorization`, `cookie`, `credential`, and `private_key` to `"[REDACTED]"` (plus custom redaction hooks).
- **Mailbox-routed mutations with optimistic concurrency.** Live state patches (RFC 7396 merge or full replace), resets, event injection, eviction, unquarantine, and wait cancellation execute strictly through the target actor's own FIFO mailbox with `expected_revision` checking (`409 Conflict` on race) and structured audit logging.
- **Live SSE taps & one-click reproducer exports.** Stream per-actor turn taps (`/_relega/actors/{key}/tap`), runtime events (`/_relega/events`), route heatmaps + shadow warnings, durable diagnostics, and runnable Rust reproducer tests directly to [`relega-observer`](https://github.com/bondiano/relega/blob/main/crates/observer/README.md) or `curl`.

Embed `relega-inspect` in any Relega service to inspect it with [`relega-observer`](https://github.com/bondiano/relega/blob/main/crates/observer/README.md) (`cargo relega inspect`) or standard HTTP/SSE tooling.

## It provides

- **Non-generic server & lifecycle** ([`src/lib.rs`](https://github.com/bondiano/relega/blob/main/crates/inspect/src/lib.rs)) — `InspectConfig`, `InspectHost` (`new`, `with_durable`, `with_cluster`, `router`, `spawn`, `spawn_tcp`, `spawn_uds`), and `InspectHandle` (`local_addr`, `base_url`, `uds_path`, `shutdown`)
- **Codecs & redaction** ([`src/codec.rs`](https://github.com/bondiano/relega/blob/main/crates/inspect/src/codec.rs)) — `InspectKey`, `InspectCodec<S, M>`, `JsonInspectCodec<S, M>`, `ReadOnlyJsonCodec<S, M>`, RFC 7396 `apply_json_merge_patch`, and `redact_sensitive_keys`
- **Reproducer export & typed wire DTOs** ([`src/reproducer.rs`](https://github.com/bondiano/relega/blob/main/crates/inspect/src/reproducer.rs), [`src/wire.rs`](https://github.com/bondiano/relega/blob/main/crates/inspect/src/wire.rs)) — `export_actor_reproducer`, `export_cluster_reproducer`, and complete typed request/response wire structs shared with `relega-observer`

## Quick start

```toml
[dependencies]
relega-inspect = { path = "../relega/crates/inspect" }
```

```rust
use relega_inspect::{InspectConfig, InspectHost, codec::JsonInspectCodec};

let config = InspectConfig::default()
    .node_name("bot-prod-1")
    .bind_addr("127.0.0.1:9091".parse()?)
    .bearer_token(std::env::var("RELEGA_INSPECT_TOKEN")?);
// `allow_mutations` stays `false` (read-only) unless explicitly enabled.

let handle = InspectHost::new(registry.clone(), JsonInspectCodec::new(), config)
    .with_durable(durable_host.clone())
    .spawn()
    .await?;
if let Some(url) = handle.base_url() {
    println!("Inspect listening at {url}");
}
```

`InspectHost::new` automatically enables the registry's route heatmap, flight recorder (`flight_recorder_capacity = 32`), and a `BroadcastTelemetrySink` (unregistered cleanly on `Drop`).

## Architecture

Every HTTP and SSE request passes constant-time Bearer authentication and the 2 MiB body cap before hitting read-only redacted snapshots or the opt-in audited mutation gate backed by type-erased `RegistryBackend`, `DurableBackend`, and `ClusterBackend` adapters.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/27-inspect-admin-server.svg" alt="relega-inspect server flow from Observer/curl through constant-time Bearer auth to GET/SSE routes, opt-in PATCH/POST mutation gate, and type-erased InspectHost backends" width="540" />
  <br />
  <sub><em>Introspection server auth, redaction, audit gate, and type-erased runtime backends (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/27-inspect-admin-server.d2">D2 source</a>).</em></sub>
</p>

```text
relega-observer / curl (Loopback 127.0.0.1:9091 or Unix Domain Socket)
└── Constant-time Bearer auth (401) + 2 MiB body cap (413)
    ├── Read-only GET & SSE (redacted JSON, bounded ring + live broadcast)
    └── Mutating PATCH / POST (requires allow_mutations=true -> else 403 + audit)
        └── InspectHost (type-erased)
            ├── RegistryBackend (actors, routes, flight recorder, mailbox edits + expected_revision)
            ├── DurableBackend  (outbox diagnostics, reconcile_unknown, retry-head)
            └── ClusterBackend  (shard topology, reproducer export, compact shard)
```

## HTTP & SSE endpoints

All 19 routes mounted by `InspectHost::router()`:

| Method & Path | Mode | Purpose |
| --- | --- | --- |
| `GET /_relega/summary` | Read | Node health, actor/queue totals, stage counts, capabilities |
| `GET /_relega/routes` | Read | Registered route table, shadow warnings, live route heatmap |
| `GET /_relega/actors` | Read | Filtered/sorted actor list (`stuck_ms`, `min_queue`, `quarantined`, `stage`, `q`, `sort`, `limit`) |
| `GET /_relega/actors/{key}` | Read | Single actor detail, redacted JSON state, revision, flight-recorder turns |
| `GET /_relega/actors/{key}/tap` | SSE | Live per-actor turn stream (`event: tap`, `ttl_secs`, `max_events`, 10 s keep-alive) |
| `GET /_relega/events` | SSE | Bounded ring replay + live deduped `event: runtime` stream |
| `GET /_relega/audit` | Read | Recent mutation & denial audit entries (`limit`) |
| `GET /_relega/durable/diagnostics` | Read | `Unknown` effects, exhausted inbox entries, subscription lag |
| `GET /_relega/cluster/topology` | Read | Cluster peers, shard voter groups, owners, log lengths |
| `GET /_relega/cluster/reproducer` | Read | Plain-text Rust reproducer snippet (`?shard=...`) |
| `PATCH /_relega/actors/{key}/state` | Mutate | Mailbox-routed RFC 7396 merge or replace with `expected_revision` (`409` on conflict) |
| `POST /_relega/actors/{key}/state/reset` | Mutate | Reset actor state to default via mailbox (`expected_revision`) |
| `POST /_relega/actors/{key}/inject` | Mutate | Inject typed event (verifies routed key matches URL `{key}`) |
| `POST /_relega/actors/{key}/evict` | Mutate | Evict live actor via mailbox |
| `POST /_relega/actors/{key}/unquarantine` | Mutate | Clear restart-budget quarantine on `{key}` |
| `POST /_relega/actors/{key}/cancel-wait` | Mutate | Cancel an armed short `WaitHandle` on `{key}` |
| `POST /_relega/durable/reconcile` | Mutate | Authorized `Unknown` outbox effect reconciliation |
| `POST /_relega/durable/retry-head` | Mutate | Re-attempt an exhausted durable inbox head |
| `POST /_relega/cluster/compact` | Mutate | Trigger cluster shard log compaction |

## Security defaults

- **Bind address:** loopback `127.0.0.1:9091` by default, or optional Unix domain socket (`uds_path`).
- **Read-only by default:** `allow_mutations: false` blocks all 9 mutating endpoints with `403 mutations_disabled` and logs `"denied"` to the bounded `AuditLog` + `tracing::info!(target: "relega_inspect::audit", ...)`.
- **Auth & payload caps:** optional `Authorization: Bearer <token>` verified via `subtle::ConstantTimeEq` (`401`), plus `MAX_ADMIN_BODY_BYTES = 2 MiB` (`413`).
- **Safe RFC 7396 merge patching:** encodes unredacted state strictly in memory for merging, decodes back into `S`, commits through the actor mailbox, and returns redacted JSON in the HTTP response.

## Features & boundaries

- **Features:** none (`std`, `axum`, `tokio`).
- **Dependencies (`cargo relega graph`, `Build::Inspect`):** depends on `relega-core`, `relega-tokio`, `relega-storage`, `relega-cluster-net`, `axum`, `tokio`, `subtle`, `serde`, `serde_json`, `parking_lot`, `futures-core`, and `tracing` — zero Telegram, HTTP client (`reqwest`/`ureq`), or SQLite dependencies.

## Verification

```sh
cargo test --locked -p relega-inspect
```

Key suite: [auth, read-only guard, redaction, mailbox mutations, reproducer, durable & TCP SSE tap](https://github.com/bondiano/relega/blob/main/crates/inspect/tests/inspect_server.rs).

## Related crates & docs

- [Operations Guide](https://github.com/bondiano/relega/blob/main/docs/operations.md) · [Architecture](https://github.com/bondiano/relega/blob/main/docs/architecture.md)
- Companion TUI & instrumented crates: [`relega-observer`](https://github.com/bondiano/relega/blob/main/crates/observer/README.md) · [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) · [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md) · [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
