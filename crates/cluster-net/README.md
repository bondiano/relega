# relega-cluster-net

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Transport](https://img.shields.io/badge/net-TCP%20%2B%20mTLS%201.3-26A5E4)](https://github.com/bondiano/relega/blob/main/crates/cluster-net/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Live Tokio TCP + mutual TLS 1.3 driver for [`relega-cluster`](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) — providing `fsync` WAL/snapshot replica disks, SWIM/HRW placement, live handoff, Joint Consensus reconfiguration, chunked `InstallSnapshot`, opt-in auto-migration, and disk-fenced external delivery.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/cluster-net.png" alt="relega-cluster-net — three cosmic electrical relays seated on glowing disk platters linked by armored mTLS crystal padlock tunnels" width="220" />
  <br />
  <sub><em><code>relega-cluster-net</code> — live Tokio TCP+mTLS voters, <code>fsync</code> replica disks, SWIM/HRW placement, and live handoff.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-cluster-net">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#subsystems--guarantees">Subsystems &amp; guarantees</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="https://github.com/bondiano/relega/blob/main/README.md">Workspace</a>
</p>

## Why relega-cluster-net?

Turning a pure consensus state machine into a production cluster fails at the OS boundary: un-fsynced files lose committed promises after a power cut, rejoined nodes with empty disks violate Paxos quorums, membership gossip accidentally alters voting groups, or live migration double-fires external API calls.

`relega-cluster-net` drives `#![no_std]` `relega-cluster` on real disks and sockets without sacrificing a single protocol invariant:

- **Authenticated mTLS 1.3 transport, hot cert rotation & binary Wire v3 (`RLNW` v3).** Enforces TLS 1.3 only, extracts `NodeId` via a pure-Rust ASN.1 DER X.509 `Subject CN`/`SAN` parser, supports zero-downtime certificate & CA bundle hot reload (`ReloadableTlsMaterial`), negotiates `N`/`N-1` wire versions + capabilities in `Hello`/`JoinAck`, and separates control/consensus/SWIM traffic from bulk `InstallSnapshot` chunks across priority lanes.
- **Group-commit WAL (`NodeGroupWal`), atomic resets & DI seams (`PeerTransport` / `ClusterFs`).** [`DiskReplicaStore`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/disk.rs) and `NodeGroupWal` coalesce multi-shard writes into a single `F_FULLFSYNC` (macOS) / `fdatasync` (Linux) barrier, atomically replace `.wal` via `.wal.tmp + fsync + rename + sync_dir`, fail loud on corrupt `.boot`, recover zero-filled torn WAL tails cleanly, and inject `PeerTransport` + `ClusterFs` for deterministic `turmoil` crash simulation.
- **Active SWIM, leader forwarding & Kubernetes operations.** Drives direct/indirect `SwimPing`/`SwimPingReq`/`SwimAck` probes with `Suspect -> Dead` eviction, O(1) randomized fan-out gossip, incarnation bump on DNS IP refresh, steady-leader proposal forwarding (`11.8%` multi-voter degradation), `ClusterEnvConfig` (`RELEGA_CLUSTER_*`/`RELEGA_TLS_*`), and `ClusterNode::graceful_drain` for `preStop` hooks.
- **Consensus-replicated non-idempotent delivery claims & `Unknown` gating.** [`ExternalDeliveryWorker`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/delivery.rs) commits consensus `ClaimIntent` before non-idempotent sends (0-RTT fast path when `supports_dedup() == true`), releases claims cleanly on `DeliveryOutcome::Rejected`, and gates lost responses under consensus `Unknown` across cross-node failover until authorized `reconcile_unknown`.

Use `relega-cluster-net` for live multi-node consensus, SWIM, and handoff; for full ACID `redb` materialized state, `ClusterDurableHost`, Durable Sagas, and online shard split/merge, layer [`relega-cluster-store`](https://github.com/bondiano/relega/blob/main/crates/cluster-store/README.md) on top.

## It provides

- **Cluster node & orchestration** ([`src/node.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/node.rs)) — `ClusterNode` (`start`, `connect_peer`, `propose`, `read_chat_quorum`, `local_chat_view`, `compact_shard`, `reconfigure_voters`, `trigger_sync`, `handoff`, `begin_drain`, `cluster_topology`, `shutdown`), `NodeConfig::{voter, worker}`, control-proposal priority bypassing admission backpressure, and test fault hooks
- **Atomic disk persistence** ([`src/disk.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/disk.rs)) — `DiskReplicaStore` (O(1) CRC32 `.wal` with group-commit batching up to 64 + atomic `.snap` replacement + `EmptyDiskRejoin` guard), `DiskClaimLog` (`RLCS`/`RLCW` pre-send claim log), and `DiskCrashPoint` hooks
- **mTLS & framed RPC wire** ([`src/tls.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/tls.rs), [`src/wire.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/wire.rs)) — `rustls` (`aws-lc-rs`, `WebPkiClientVerifier`), `NodeTlsMaterial`, `RLNW` v2 framing (11 frame kinds + `ReplicaPacketChunk` bounded to 64 transfers / 8 per peer / 64 MiB / 30 s TTL), and `test_pki::generate_cluster_pki` (`feature = "test-pki"`)
- **Placement & opt-in auto-migration** ([`src/placement.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/placement.rs), [`src/automigrate.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/automigrate.rs)) — `Membership` (SWIM `Alive`/`Suspect`/`Draining`/`Dead`), SHA-256 `shard_for_key` & `owner_score` HRW ranking, and `AutoMigrationController` (disabled by default; separates local CPU time from external I/O wait, requires sustained windows + cooldown, and returns keys to HRW home when calm)
- **External delivery & worker helpers** ([`src/delivery.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/delivery.rs), plus `feature = "worker"`: [`src/worker.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/worker.rs), [`src/entity.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/entity.rs)) — `ExternalDeliveryWorker`, stable `DeliveryId(key, seq, index)`, `EffectReceiver`, `Reconciliation`, `ClusterWorkerHost`, `ClusterOutboxCollector`, and `ClusterAggregate<A>`

## Quick start

```toml
[dependencies]
relega-cluster = { path = "../relega/crates/cluster" }
relega-cluster-net = { path = "../relega/crates/cluster-net" }
```

```rust
use relega_cluster_net::node::{ClusterNode, NodeConfig};

let config = NodeConfig::voter("prod-cluster", node_id, [1, 2, 3], data_dir, tls_material);
let node = ClusterNode::start(config).await?;
node.connect_peer(peer_id, peer_addr).await?;

// Propose replicated commands, perform live zero-loss handoff, compact shards,
// or reconfigure voter membership (3->3, 3->5, 5->3) online via Joint Consensus.
```

See [`examples/webrooms`](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md) and [`crates/cluster-net/tests/network_and_handoff.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/tests/network_and_handoff.rs) for full 3-voter and 5-voter setups.

## Architecture

`ClusterNode` connects voters and non-voting workers over mutually authenticated TCP+TLS tunnels, persisting every vote and pre-send claim to disk before advancing handoffs or delivering external side effects.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/05-handoff-fencing-delivery.svg" alt="Live handoff (Drain, Activate, Abort, Recover), epoch fencing, DiskClaimLog pre-send claims, and DeliveryId external delivery" width="560" />
  <br />
  <sub><em>Live ownership handoff, epoch fencing, and disk-claimed external delivery (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/05-handoff-fencing-delivery.d2">D2 source</a> · see also <a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/04-paxos-consensus-disk.svg">multi-slot Paxos &amp; disk fsync</a>).</em></sub>
</p>

```text
ClusterNode (Voter | Worker)
├── TCP + mTLS 1.3 (RLNW v2, X.509 NodeId verification, chunked InstallSnapshot)
├── DiskReplicaStore (O(1) CRC32 WAL group-commit + atomic fsync/rename .snap + .boot)
├── SWIM Membership + SHA-256 HRW Placement (strictly separate from Paxos voters)
├── Live Handoff: ReserveHandoff -> Drain -> VerifyReservation -> Activate (or Abort)
└── ExternalDeliveryWorker + DiskClaimLog (RLCS/RLCW) -> DeliveryId -> Ack | Unknown
```

## Subsystems & guarantees

| Subsystem | Key guarantee |
| --- | --- |
| **mTLS identity** | Leaf X.509 CN/SAN `relega-node-<id>.` verified by CA must match `Hello.node_id`, `cluster_id`, `WIRE_VERSION`, and `config_version` |
| **Disk durability** | `ReserveBallot`/`Vote`/`Commit` `sync_data()` WAL appends before peer replies; empty-disk rejoin refused under reused voter ID |
| **Live handoff** | Four-step protocol (`ReserveHandoff -> Drain -> VerifyReservation -> Activate`) with schema checks and `Abort` rollback; old epoch fenced by `Rejected(Stale)` |
| **External delivery** | Pre-send `Claimed` written to `DiskClaimLog` before calling receiver; non-dedup `ResponseLost` halts head under `ClaimState::Unknown` until authorized `reconcile_unknown` |
| **Auto-migration** | Disabled by default (`AutoMigrationConfig::enabled = false`); ignores external I/O latency when scoring CPU load |

## Features & boundaries

| Feature | Default | Enables |
| --- | --- | --- |
| *(none)* | yes | `ClusterNode`, `DiskReplicaStore`, `DiskClaimLog`, mTLS/wire, SWIM/HRW, `ExternalDeliveryWorker`, `AutoMigrationController` — zero Telegram or SQLite deps |
| `worker` | no | `ClusterWorkerHost`, `ClusterOutboxCollector`, and `ClusterAggregate<A>` (`relega-core`, `relega-storage`) |
| `test-pki` | no | Ephemeral in-memory CA & node certificate generator (`rcgen`) for tests and demos |

Verified by [`cargo relega graph`](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs) (`Build::ClusterNet`): zero Telegram, HTTP client, Axum, or SQLite dependencies enter `relega-cluster-net`.

## Verification

```sh
cargo test --locked -p relega-cluster-net
cargo test --locked -p relega-cluster-net --all-features
cargo relega bench
```

Key suites (9 integration files, 50 tests): [disk & quorum](https://github.com/bondiano/relega/blob/main/crates/cluster-net/tests/disk_and_quorum.rs) · [network & live handoff](https://github.com/bondiano/relega/blob/main/crates/cluster-net/tests/network_and_handoff.rs) · [Joint Consensus & compaction](https://github.com/bondiano/relega/blob/main/crates/cluster-net/tests/reconfig_and_compaction.rs) · [external delivery & Unknown](https://github.com/bondiano/relega/blob/main/crates/cluster-net/tests/external_delivery.rs) · [Jepsen linearizability](https://github.com/bondiano/relega/blob/main/crates/cluster-net/tests/distributed_verification.rs) · [WAL group-commit & worker](https://github.com/bondiano/relega/blob/main/crates/cluster-net/tests/wal_batch_and_worker.rs) · [auto-migration & load](https://github.com/bondiano/relega/blob/main/crates/cluster-net/tests/automigration_and_load.rs) · [100k-key benchmark](https://github.com/bondiano/relega/blob/main/crates/cluster-net/tests/cluster_bench.rs).

## Related crates & docs

- [Distributed Clusters Guide](https://bondiano.github.io/relega/docs/cluster/) · [Messaging & Recovery](https://bondiano.github.io/relega/docs/messaging/) · [TLA+ Ownership Handoff Graph](https://github.com/bondiano/relega/blob/main/docs/diagrams/tla/ownership-handoff-graph.svg)
- Sibling crates: [`relega-cluster`](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) · [`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md) · [`relega-inspect`](https://github.com/bondiano/relega/blob/main/crates/inspect/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
