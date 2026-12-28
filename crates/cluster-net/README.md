# `relega-cluster-net`

Live Tokio TCP + mutual TLS 1.3 driver for Relega's `#![no_std]` replicated partition protocol (`S6`, `R5`, `R6`, `DM4`, `S8.5`).

## What It Provides

- **Atomic Disk Persistence (`S6`):** [`DiskReplicaStore`](src/disk.rs) and [`DiskClaimLog`](src/disk.rs) writing versioned CRC32 images with `fsync` + atomic rename.
- **Peer Transport & Membership (`R5`):** length-bounded mTLS 1.3 RPC framing ([`tls`](src/tls.rs), [`wire`](src/wire.rs)), deterministic SHA-256 HRW placement, and SWIM peer membership ([`placement`](src/placement.rs)).
- **Quorum Node, Handoff, Reconfigure & Compaction (`R6`, `S8.5`):** [`ClusterNode`](src/node.rs) running live three-voter and five-voter clusters, non-voting workers, live ownership drain/handoff, Joint Consensus `Reconfigure`, and chunked authenticated `InstallSnapshot` catch-up.
- **External Delivery (`DM4`):** [`ExternalDeliveryWorker`](src/delivery.rs) enforcing pre-send claims, stable `DeliveryId(key, seq, index)` across handoffs, and authorized `Unknown` reconciliation.
- **Opt-In Auto-Migration:** [`AutoMigrationController`](src/automigrate.rs) (disabled by default until thresholds are tuned for a target workload).

## Verification

```sh
cargo test --locked -p relega-cluster-net
cargo relega bench
```
