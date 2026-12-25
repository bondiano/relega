# Formal TLA+ Specifications for Relega's Distributed Protocol

These TLA+ specifications formally model and model-check the core distributed protocols implemented in [`relega-cluster`](../../crates/cluster/README.md) and [`relega-cluster-net`](../../crates/cluster-net/src/lib.rs).

| Spec | Config | Implementation | Verified by TLC (0 violations) | Checked Safety Invariants |
| --- | --- | --- | --- | --- |
| [`RelegaConsensus.tla`](RelegaConsensus.tla) | [`RelegaConsensus.cfg`](RelegaConsensus.cfg) | [`crates/cluster/src/replica.rs`](../../crates/cluster/src/replica.rs), [`crates/cluster-net/src/disk.rs`](../../crates/cluster-net/src/disk.rs) | 81,309,117 states / 8,480,120 distinct (depth 22) | `TypeOK`, `UniqueChosenPerSlot`, `Agreement`, `LogMatchesChosen`, `SingleValuePerBallot`, `PersistBeforeReply` |
| [`RelegaConsensus.tla`](RelegaConsensus.tla) | [`RelegaConsensusMultiSlot.cfg`](RelegaConsensusMultiSlot.cfg) | Multi-slot advancement & `Learn` catch-up | 15,171,021 states / 1,876,824 distinct (depth 18) | Same 6 consensus invariants across 2 slots |
| [`RelegaOwnershipHandoff.tla`](RelegaOwnershipHandoff.tla) | [`RelegaOwnershipHandoff.cfg`](RelegaOwnershipHandoff.cfg) | [`crates/cluster/src/chat.rs`](../../crates/cluster/src/chat.rs), [`crates/cluster-net/src/delivery.rs`](../../crates/cluster-net/src/delivery.rs) | 69,673 states / 12,403 distinct (depth 23) | `TypeOK`, `EpochMonotonic`, `NoDuplicateTurnCommit`, `DoneMatchesCommitted`, `InFlightMatchesCurrentOwner`, `OutboxStrictlyOrdered`, `NonIdempotentAtMostOnceAutoSend`, `UnknownHeadBlocksTail` |

## Running TLC

With `tla2tools.jar` (or `tlc` on `PATH`) and Java 11+:

```bash
# Via xtask runner:
TLA2TOOLS_JAR=/path/to/tla2tools.jar cargo relega tla

# Or directly with TLC:
java -XX:+UseParallelGC -cp /path/to/tla2tools.jar tlc2.TLC -workers auto -deadlock \
  -config specs/tla/RelegaConsensus.cfg specs/tla/RelegaConsensus.tla
java -XX:+UseParallelGC -cp /path/to/tla2tools.jar tlc2.TLC -workers auto -deadlock \
  -config specs/tla/RelegaOwnershipHandoff.cfg specs/tla/RelegaOwnershipHandoff.tla
```

## Complementary Executable Verification in Rust

Formal TLA+ model checking proves protocol-level invariants; executable Rust suites verify the real code and runtime:

- **Deterministic Simulation Testing (DST) & In-Rust Exhaustive BFS Model Checker:** [`crates/cluster/tests/dst_chaos.rs`](../../crates/cluster/tests/dst_chaos.rs) — seeded chaos (asymmetric/gray partitions, packet drop/reorder/duplicate, disk failures, crashes) with per-step invariant oracle + exhaustive BFS over real `relega_cluster::Replica` states.
- **Jepsen Linearizability (Wing–Gong), TLA+ Trace Validation, Asymmetric Partitions & Adversarial Disk/Wire Fuzzing:** [`crates/cluster-net/tests/distributed_verification.rs`](../../crates/cluster-net/tests/distributed_verification.rs).
