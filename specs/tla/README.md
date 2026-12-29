# Formal TLA+ Specifications for Relega's Distributed Protocol

These TLA+ specifications formally model and model-check the core distributed protocols implemented in [`relega-cluster`](../../crates/cluster/README.md) and [`relega-cluster-net`](../../crates/cluster-net/src/lib.rs).

| Spec | Config | Implementation | Verified by TLC (0 violations) | Checked Safety Invariants |
| --- | --- | --- | --- | --- |
| [`RelegaConsensus.tla`](RelegaConsensus.tla) | [`RelegaConsensus.cfg`](RelegaConsensus.cfg) | [`crates/cluster/src/replica.rs`](../../crates/cluster/src/replica.rs), [`crates/cluster-net/src/disk.rs`](../../crates/cluster-net/src/disk.rs) | 81,309,117 states / 8,480,120 distinct (depth 22) | `TypeOK`, `UniqueChosenPerSlot`, `Agreement`, `LogMatchesChosen`, `SingleValuePerBallot`, `PersistBeforeReply` |
| [`RelegaConsensus.tla`](RelegaConsensus.tla) | [`RelegaConsensusMultiSlot.cfg`](RelegaConsensusMultiSlot.cfg) | Multi-slot advancement & `Learn` catch-up | 15,171,021 states / 1,876,824 distinct (depth 18) | Same 6 consensus invariants across 2 slots |
| [`RelegaOwnershipHandoff.tla`](RelegaOwnershipHandoff.tla) | [`RelegaOwnershipHandoff.cfg`](RelegaOwnershipHandoff.cfg) | [`crates/cluster/src/chat.rs`](../../crates/cluster/src/chat.rs), [`crates/cluster-net/src/delivery.rs`](../../crates/cluster-net/src/delivery.rs) | 69,673 states / 12,403 distinct (depth 23) | `TypeOK`, `EpochMonotonic`, `NoDuplicateTurnCommit`, `DoneMatchesCommitted`, `InFlightMatchesCurrentOwner`, `OutboxStrictlyOrdered`, `NonIdempotentAtMostOnceAutoSend`, `UnknownHeadBlocksTail` |
| [`RelegaReconfigCompaction.tla`](RelegaReconfigCompaction.tla) | [`RelegaReconfigCompaction.cfg`](RelegaReconfigCompaction.cfg) | `3 -> 3` Joint Consensus (`{1,2,3} -> {2,3,4}`), `MaxSlot=3`, `MaxBallot=2`, compaction + `InstallSnapshot` + crashes | 3,200,163 states / 421,626 distinct (depth 26) | `TypeOK`, `UniqueChosenPerSlot`, `TailMatchesChosen`, `StateEquivalence`, `BaseSnapshotMatchesChosen`, `SingleValuePerBallot`, `PersistBeforeReply` |
| [`RelegaReconfigCompaction.tla`](RelegaReconfigCompaction.tla) | [`RelegaReconfigCompaction3to5.cfg`](RelegaReconfigCompaction3to5.cfg) | `3 -> 5` Joint Consensus scaling (`{1,2,3} -> {1,2,3,4,5}`), `MaxSlot=3`, `MaxBallot=2`, compaction + `InstallSnapshot` | 4,086,822 states / 690,109 distinct (depth 30) | Same 7 reconfiguration & compaction invariants |
| [`RelegaReconfigCompaction.tla`](RelegaReconfigCompaction.tla) | [`RelegaReconfigCompaction5to3.cfg`](RelegaReconfigCompaction5to3.cfg) | `5 -> 3` Joint Consensus shrinking (`{1,2,3,4,5} -> {3,4,5}`), `MaxSlot=3`, `MaxBallot=2`, compaction + `InstallSnapshot` | 1,538,599 states / 183,723 distinct (depth 29) | Same 7 reconfiguration & compaction invariants |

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

## Generating Process Diagrams from TLC

Compact visualization configs ([`RelegaConsensusViz.cfg`](RelegaConsensusViz.cfg) and [`RelegaOwnershipHandoffViz.cfg`](RelegaOwnershipHandoffViz.cfg)) drive `tlc2.TLC -dump dot,actionlabels,colorize` via [`export_diagrams.py`](export_diagrams.py) to export quotient protocol state machines and concrete fault/fencing traces directly into [`docs/diagrams/tla/`](../../docs/diagrams/tla/):

```bash
TLA2TOOLS_JAR=/path/to/tla2tools.jar python3 specs/tla/export_diagrams.py
```

See [`docs/diagrams/README.md`](https://bondiano.github.io/relega/docs/diagrams/) and [`docs/architecture.md`](https://bondiano.github.io/relega/docs/architecture/#formal-tla-diagrams) for the rendered SVG/PNG diagrams.

## Complementary Executable Verification in Rust

Formal TLA+ model checking proves protocol-level invariants; executable Rust suites verify the real code and runtime:

- **Deterministic Simulation Testing (DST) & In-Rust Exhaustive BFS Model Checker:** [`crates/cluster/tests/dst_chaos.rs`](../../crates/cluster/tests/dst_chaos.rs) — seeded chaos (asymmetric/gray partitions, packet drop/reorder/duplicate, disk failures, crashes) with per-step invariant oracle + exhaustive BFS over real `relega_cluster::Replica` states.
- **Jepsen Linearizability (Wing–Gong), TLA+ Trace Validation, Asymmetric Partitions & Adversarial Disk/Wire Fuzzing:** [`crates/cluster-net/tests/distributed_verification.rs`](../../crates/cluster-net/tests/distributed_verification.rs).
