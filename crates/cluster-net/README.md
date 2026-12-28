# `relega-cluster-net`

Live Tokio TCP + mutual TLS 1.3 driver for Relega's `#![no_std]` replicated partition protocol ([`relega-cluster`](../cluster/README.md)). See the [cluster guide](../../docs/cluster.md) and [messaging guide](../../docs/messaging.md) for deployment topology, fencing invariants, and recovery behavior.

## What It Provides

- **Atomic Disk Persistence:** [`DiskReplicaStore`](src/disk.rs) and [`DiskClaimLog`](src/disk.rs) writing versioned CRC32 images with `fsync` + atomic rename + directory `fsync`, refusing empty-disk rejoins under reused voter identities (`require_existing = true`).
- **Peer Transport & Membership:** length-bounded mTLS 1.3 RPC framing ([`tls`](src/tls.rs), [`wire`](src/wire.rs)), deterministic SHA-256 HRW placement, and SWIM peer membership ([`placement`](src/placement.rs)) keeping dynamic worker discovery strictly separate from consensus voting groups.
- **Quorum Node, Handoff, Reconfigure & Compaction:** [`ClusterNode`](src/node.rs) running live three-voter and five-voter clusters, non-voting workers, live ownership drain/handoff with schema validation and rollback, two-commit Joint Consensus `Reconfigure`, and chunked authenticated `InstallSnapshot` catch-up.
- **External Delivery:** [`ExternalDeliveryWorker`](src/delivery.rs) enforcing real-disk pre-send claims, stable `DeliveryId(key, seq, index)` across handoffs, safe retries only on deduplicating receivers, and authorized `Unknown` reconciliation.
- **Opt-In Auto-Migration:** [`AutoMigrationController`](src/automigrate.rs) (disabled by default until thresholds are tuned for a target workload).

## Verification

```sh
cargo test --locked -p relega-cluster-net
cargo relega bench
```
