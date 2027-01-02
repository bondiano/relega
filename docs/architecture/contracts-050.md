# Relega 0.5.0 Public Contracts, Features, Formats, and Compatibility Matrix (`R10`)

This document locks the public Rust APIs, feature flags, persisted wire/storage formats, compatibility windows, experimental modes, and `0.4.0 -> 0.5.0` migration paths for the `0.5.0` release.

## 1. Public Rust Crates & Stability Status

| Crate / Area | Status in `0.5.0` | Public Contract Surface | Compatibility & Breaking Rules |
| --- | --- | --- | --- |
| `relega-core` (`#![no_std]`) | **Stable** | `Aggregate`, `Entity`, `DomainContract`, `AppMetadata`, `Bot`, `Router`, `CommandTable`, `DeliveryPolicy`, `AckStatus` | Additive minor changes only; `#![no_std]` and `#![forbid(unsafe_code)]` preserved |
| `relega-telegram-*` (`types`, `client`, `http`, `reqwest`, `ureq`, `webapp`) | **Stable** | Bot API 10.5 typed models, `Client`/`Execute`, `WebhookHandle`, `Polling` (`OnCompleteBarrier`, `InMemoryPipelined`, `DurablePipelined`) | Zero cross-dependency on Discord crates; schema drift guarded in CI (`T05`) |
| `relega-discord-*` (`types`, `client`, `http`, `ratelimit`, `cache`, `gateway`, `reqwest`, `ureq`, `voice`, `activities`) + `relega-discord` | **Stable** | `DiscordRouter` (`O(1)` command/modal/autocomplete indexes), `Ctx` (3s auto-defer watchdog + privacy-preserving follow-up), `SlashCommands`, `CustomId`, `FencedCustomId`, `ShardGroup` | Zero cross-dependency on Telegram crates; schema drift guarded in CI (`D06`) |
| `relega-tokio`, `relega-axum` | **Stable** | `Registry`, `DurableActors`, `EntityHostCatalog` (`A05`), `WebhookHandle`, `discord_interactions_router`, backpressure & quarantine budgets (`A04`) | Unsupported storage guarantees fail up front with zero silent memory fallback |
| `relega-storage` | **Stable** | `KeyValueStore`, `DurableHost`, `DurableHostSnapshot`, `WorkflowMachine`, `StepJournal`, `AwakeableRegistry`, `DurableExecutionEnvelope`, `DISTRIBUTED_KV_CONTRACT`, `conformance::verify_kv_backend_with_policy` | All versioned envelopes fail closed on `schema_version > supported` |
| `relega-sqlite` | **Stable** | `SqliteStore`, `SqliteDurableHost`, `AsyncSqliteDurableHost` (group-commit `WAL + PRAGMA synchronous = FULL`) | Offline migration to cluster via CRC32-sealed `DurableHostSnapshot` (`A07`) |
| `relega-postgres`, `relega-redis` | **Stable (Feature-Gated)** | `KeyValueStore` backends (`PostgresStore`, `RedisStore`); non-transactional KV-only mode explicitly rejected for durable actors (`A03`, `A05`) | Verified against `relega_storage::conformance`; live server tests clearly separated from offline mock checks |
| `relega-flow` | **Stable** | `Flow`, `FlowEngine`, `FlowInstance`, `durable_flow!`, `#[durable_dialog]`, `DurableMachineRunner` | `0.4.0` unfinished dialogs migrate via `SessionCodec` / `migrate = ...` (`B05`) |
| `relega-omni`, `relega-slack` | **Stable** | `SupportCase`, `SupportCaseHost` (fail-closed `schema_version` check), `SupportDeliveryWorker`, `OmniRuntime`, 4-channel adapters (Telegram, Discord, Web, Slack), `SupportDeliveryInspectBackend` | Internal notes (`BindingVisibility::InternalStaff`) never emit external client jobs (`M04`–`M19`) |
| `relega-cluster`, `relega-cluster-net`, `relega-cluster-store`, `relega-cluster-archive-s3` | **Stable** (cluster actors & archives); **`distributed-kv` feature: Experimental** | Multi-Paxos + `ReadIndex` + Joint Consensus + `RedbShardStore` + `OnlineShardManager` (`split`/`merge`) + `ArchiveManager` PITR + `SeededAppSimulator` (`X09`) | Wire v3↔v4 rolling upgrade verified; `distributed-kv` (`ClusterKvStore`) passes full `KeyValueStore` conformance (`K04`–`K07`) behind explicit `feature = "distributed-kv"` |
| `relega-inspect`, `relega-inspect-wire`, `relega-observer`, `relega-observer-wasm` | **Stable** | `InspectServer` (HITL approval routes), `IncidentExport` v1, `validate_incident_export`, `generate_observer_rust_reproducer` (`X10`–`X11`), Observer TUI/WASM | Default PII/secret redaction enabled; incomplete or future-version incident exports refused |
| `relega-testing` | **Stable** | `graph::of_app_metadata` (`X04`), `boundary::audit_domain_boundaries` (`X05`), `topology::{validate,diff}_execution_topology` (`X06`), `contracts::diff_contract_catalogs` (`X07`) | Public workspace-independent API (zero private `xtask` dependency, verified in `X14`) |
| `relega-agent`, `relega-mcp`, `relega-a2a`, `relega-sandbox`, `relega-voice`, `relega-otel`, `relega-i18n`, `relega-device` | **Stable (Optional Feature Crates)** | Durable agent loops, HITL `Grant<ToolApproved>`, MCP/A2A/Sandbox/Voice/OTel, `#![no_std]` `FlashStore` + MQTT 5 | Opt-in via crate or umbrella facade feature flags |

## 2. Persisted Wire & Storage Formats and Checked-In Golden Fixtures

Every format below is fail-closed on unsupported future versions (`found > max_supported` returns an explicit error **before** mutating state) and carries checked-in golden fixtures verified in CI:

| Format | Version | Fail-Closed Rule | Migration from `0.4.0` | Checked-In Golden Fixture |
| --- | --- | --- | --- | --- |
| `DurableHostSnapshot` (`relega-storage`, `A07`) | `format_version = 1` + IEEE CRC32 | Rejects version mismatch or CRC32 corruption before mutating target | Direct export from `0.4.0` `SqliteDurableHost` -> idempotent chunked import into `ClusterDurableHost` | `docs/architecture/fixtures/durable-snapshot-050-golden.json` |
| `SupportCase` (`relega-omni`, `M18`) | `schema_version = 1` | `SupportHostError::UnsupportedSchemaVersion` rejected before `admit` | Opens `0.4.0` cases with pending outbox, edit versions, and remote thread IDs directly; rollback safe prior to new writes | `docs/architecture/fixtures/incident-export-v04-legacy.json` |
| `FlowInstance` (`relega-flow`, `B05`) | `envelope_version = 1` | `FlowCodecError::UnsupportedEnvelopeVersion` / `CodecError::UnsupportedFutureVersion` | Upgrade `data_version` via `SessionCodec::decode_version`; route unknown callback prefixes to safe upgrade prompt | `docs/architecture/fixtures/tg-dialog-v04.json` |
| `DurableExecutionEnvelope` (`relega-storage` / `relega-flow`, `B05`) | `schema_version = N` | `ExecutionError::UnsupportedVersion` | Declare `migrate = migrate_v1_to_v2` in `durable_flow!` / `#[durable_dialog]` | `docs/architecture/fixtures/discord-dialog-v04.json` |
| `IncidentExport` (`relega-inspect-wire`, `X10`–`X11`) | `format_version = 1` | `validate_incident_export` + `generate_observer_rust_reproducer` reject future versions & missing fields/deps | New in `0.5.0`; checked-in `0.5.0` golden fixture | `docs/architecture/fixtures/incident-export-050-golden.json` |
| `ExecutionTopology` & `ContractCatalog` (`relega-testing`, `X06`–`X07`, `X13`) | `fixture_version = 1` | Breaking changes fail CI naming owner + affected consumers; impossible cross-store atomicity rejected | New in `0.5.0`; shared between CI and `/atlas/#diff` | `docs/architecture/fixtures/atlas-arch-diff-v1-v2.json` |
| `RedbShardStore` MVCC Snapshot (`relega-cluster-store`) | `SNAP_VERSION = 2` (Tags `1..=19`, IEEE CRC32) | Validates header + every record + CRC32 prior to replacing tables; rejects `applied_slot` regression | Tag `18` (`KV_DATA_TABLE`) and Tag `19` (`META_KV_LOGICAL_MS_KEY`) are additive; reads `0.4.0` v1/v2 snapshots cleanly | Verified in `archive_pitr` + `upgrade_and_pitr_acceptance` |
| `ClusterScanCursor` (`relega-cluster-store`, `K05`) | `rkvc1:` (`v = 1`) | Malformed, wrong-version, or wrong-prefix cursor returns `StorageError::InvalidKey` | Experimental (`feature = "distributed-kv"`) | Verified in `kv_conformance_and_consumer::k05_*` |

## 3. Experimental Modes & Explicit Boundaries

1. **`relega-cluster-store` feature `distributed-kv`**: Full `KeyValueStore` implementation (`ClusterKvStore`) passes `relega_storage::conformance::verify_kv_backend_with_policy` (`VersionResetPolicy::MonotonicAcrossDelete`), logical-clock TTL + PITR (`K04`), ordered split/merge prefix scans (`K05`), and standalone non-actor consumers (`K07`). Marked **experimental** in `0.5.0` pending real-world tombstone compaction tuning; cross-key atomic KV transactions are intentionally unsupported (`K01`).
2. **External Postgres / Redis live drivers**: Verified via offline conformance/contract tests in CI when no external database daemon is provisioned; live Postgres/Redis acceptance requires explicit `POSTGRES_URL` / `REDIS_URL` test environments (`A03`, `A08`).
3. **Standalone KV server daemon**: Not part of `0.5.0`; applications embed `ClusterKvStore` directly over `ClusterNode` (`K07`).

## 4. Upgrading from the Last Public Tag (`0.3.x` / Local `0.4.0` SQLite Databases)

1. **Dependencies & MSRV**: Rust MSRV is **`1.94.0`** (edition `2024`). Update all `relega-*` crate versions together to `0.5.0`.
2. **Telegram / Discord bots with unfinished dialogs**: Keep `SessionCodec` / `migrate = ...` handlers for `v1` records and route unknown callback/custom-ID version prefixes to a read-only upgrade prompt (`docs/architecture/dialog-migration-040-to-050.md`).
3. **SQLite-to-Cluster offline cutover**: Pause ingress writes, export via `SqliteDurableHost::export_durable_snapshot()`, validate format & CRC32, import into `ClusterDurableHost::import_durable_snapshot()`, verify `compare_parity().matches == true`, and keep the untouched SQLite file as the verified rollback point before enabling cluster writes (`A07`, `A09`).
4. **Cluster rolling upgrades & PITR**: Follow `docs/architecture/cluster-upgrade-and-pitr-runbook.md` (`A09`).
