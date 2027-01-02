# Three-Level Architecture Course: SupportCase & RoomReservation (`X12`)

This guide walks two complete Relega applications — one messaging-heavy (**`SupportCase`** across Telegram, Discord, Web, and Slack) and one strictly chat-free (**`RoomReservation`** in `#![no_std]` `relega-room` with zero messaging SDK dependencies) — through all three architectural levels supported by Relega `0.5.0`.

| Application | Crate | Messaging SDK Dependencies | Reference Domain Contract |
| --- | --- | --- | --- |
| **`SupportCase`** (4-channel support desk) | `relega-omni` / `examples/omnichannel` | Adapters only (`relega-telegram-*`, `relega-discord`, `relega-slack`, Web) | `SUPPORT_CASE_CONTRACT` (`M02`, `X01`) |
| **`RoomReservation`** (chat-free room booking) | `examples/room` (`relega-room`) | **Zero** (verified in CI by `x12_room_crate_pulls_zero_messenger_sdks`) | `ROOM_RESERVATION_CONTRACT` (`A01`, `X01`) |

---

## Level 1: Domain Model, Pure Commands, and Projections

Both applications isolate business invariants inside pure `decide` / `evolve` state machines with zero I/O:

1. **`SupportCase`** (`crates/omni/src/support.rs`):
   - **Commands**: `OpenCase`, `IngestCustomerMessage`, `AssignOperator`, `PostOperatorReply`, `AddInternalNote`, `EditMessage`, `AddReaction`, `RevokeChannelAccess`, `CloseCase`.
   - **Invariants**: Single authoritative timeline; internal notes (`Visibility::Internal`) never route to external customer bindings; revoked channels never receive delayed retries; duplicate message IDs are idempotent.
   - **Projection** (`X03`): `SupportQueueProjection` rebuilds operator queues purely from committed events.
2. **`RoomReservation`** (`examples/room/src/reservation.rs`):
   - **Commands**: `PlaceHold`, `Confirm`, `Cancel`, `Expire`.
   - **Invariants**: No overlapping active `[slot_start_ms, slot_end_ms)` bookings; terminal states never move backward; revision-fenced `Expire` releases a hold at most once.
   - **Projection** (`X03`): `RoomAvailabilityView` rebuilds free/busy slots purely from committed events without ever bypassing the aggregate for conflict checks.

```sh
cargo test --locked -p relega-omni --test support_case_contract
cargo test --locked -p relega-room --test booking_actor
```

---

## Level 2: Application Graph, CI Domain Boundaries, Execution Topology, and Contract Checks

Using the public `relega-testing` library (without depending on Relega's private `xtask`):

1. **Application module map (`X04`)**: `relega_testing::graph::of_app_metadata` exports deterministic DOT and Mermaid maps for both `SupportCase` and `RoomReservation`, distinguishing declared, extracted, and observed edges plus dashed dynamic edges.
2. **CI domain boundary check (`X05`)**: `relega_testing::boundary::audit_domain_boundaries` parses `cargo metadata --format-version 1` and rejects direct or transitive domain-to-channel leaks (for example `support-domain -> relega-slack`) with the shortest dependency path, while allowing adapter crates to depend on SDKs.
3. **Execution topology (`X06`)**: `relega_testing::topology::validate_execution_topology` and `diff_execution_topologies` bind logical owners to `LocalSqlite` vs `ClusterQuorum`, report guarantee changes, and reject impossible cross-store atomic operations up front.
4. **CI contract diffing (`X07`)**: `relega_testing::contracts::diff_contract_catalogs` permits additive optional fields, rejects field removal / incompatible versions without migration / partition-key changes, and names both the owning aggregate and every affected consumer.

```sh
cargo test --locked -p relega-testing --features dialog --test app_architecture_graph
cargo test --locked -p relega-testing --test domain_boundaries
cargo test --locked -p relega-testing --test topology_and_contracts
cargo test --locked -p relega-testing --test three_level_course_and_atlas
```

---

## Level 3: Durable Sagas, Seeded Failure Simulation, and Zero-Network Observer Reproducers

1. **Cross-domain durable saga (`X08`)**: `crates/storage/tests/two_domain_booking_saga.rs` coordinates `room:*` and `order:*` on separate keys via `WorkflowMachine`, verifying single-shot compensation on duplicate rejections, persisted `ScheduleOp` timeouts, and explicit visibility of `ExternalSendStatus::Unknown` prior to reconciliation.
2. **Seeded application failure simulation (`X09`)**: `relega_cluster::sim::SeededAppSimulator` drives `RoomReservation` through logical clock advances, node partitions, duplicate deliveries, jittered delays, and dropped replies with exact seed replay (`RELEGA_SIM_SEED=0x...`), plus a mandatory negative control that catches double-booking bugs deterministically.
3. **Redacted incident export & standalone Observer Rust reproducer (`X10`–`X11`)**: `relega_inspect_wire::{IncidentExport, validate_incident_export, generate_observer_rust_reproducer}` strips secrets/PII by default, refuses incomplete exports, and generates a zero-network standalone Rust regression test for the revoked-access delayed internal note incident that compiles outside the workspace, fails on buggy delivery code, and passes after the fix.

```sh
cargo test --locked -p relega-storage --test two_domain_booking_saga
cargo test --locked -p relega-room --test seeded_failure_sim -- --nocapture
cargo test --locked -p relega-inspect-wire --test incident_reproducer -- --nocapture
cargo test --locked -p relega-omnichannel-example --test m17_cluster_support
```
