# Architectural Contracts of the Two Reference Examples (X01)

This specification defines the formal architectural contracts for Relega's two canonical examples:
1. **Support Case (`support.case`)** — omnichannel customer support conversation with role-based visibility and outbox delivery.
2. **Room Reservation (`booking.room`)** — chat-free durable domain actor with hold expiration, capacity invariants, and event-sourced availability projection.

Both examples share the pure [`Aggregate`](../../crates/core/src/domain.rs) model (`decide` / `evolve`, zero I/O, single-writer ownership per [`Address`](../../crates/core/src/domain.rs)) and are verified as executable Rust tests in [`crates/core/tests/domain_contracts.rs`](../../crates/core/tests/domain_contracts.rs).

---

## 1. Support Case (`support.case`, namespace `1001`)

### Data Owner & Identity
- **Authoritative owner**: one `SupportCase` aggregate per `(org_id, case_id)` (`Address { namespace: 1001, id: CaseKey { org_id, case_id } }`).
- **Write rule**: only the owning `SupportCase` aggregate may mutate case status, participant access, message history, or enqueue outbound delivery jobs. Channel adapters (Telegram, Slack, Discord, Web) and read-model projections never mutate case state directly.

### Commands
- `OpenCase { org_id, customer_account_id, external_binding }`
- `AssignOperator { org_id, actor_account_id, operator_account_id }`
- `PostPublicReply { org_id, author_account_id, text }`
- `PostInternalNote { org_id, author_account_id, text }`
- `RevokeParticipant { org_id, actor_account_id, target_account_id }`
- `CloseCase { org_id, actor_account_id }`

### Events (Immutable Facts)
- `CaseOpened { org_id, customer_account_id, external_binding }`
- `OperatorAssigned { operator_account_id, revision }`
- `PublicReplyRecorded { message_id, author_account_id, text, audience: ExternalAndInternal }`
- `InternalNoteRecorded { message_id, author_account_id, text, audience: InternalOnly }`
- `ParticipantRevoked { target_account_id, revision }`
- `CaseClosed { actor_account_id, revision }`

### Allowed Effects
- `PureStateOnly`: role validation, visibility classification, revision increments.
- `CommittedOutboxJob`: fan-out delivery jobs written atomically with the committed history event; external jobs **never** include `InternalOnly` messages.
- `DomainFactPublication`: append-only case facts streamed to Observer/Inspect and read-model timelines.

### Invariants
1. **SC-INV-1 (Audience boundary)**: `InternalNoteRecorded` is strictly `InternalOnly` and must never target an external customer binding or be authored by a customer.
2. **SC-INV-2 (Active access & lifecycle)**: revoked participants and closed cases reject new replies (`PostPublicReply`, `PostInternalNote`).
3. **SC-INV-3 (Idempotent fenced execution)**: every command carries `(Address, command_id)`. Duplicate `command_id` with identical payload replays the cached receipt without duplicate outbox jobs; conflicting payload on the same `command_id` is rejected (`SubmitError::Conflict`); stale owner/worker leases cannot emit new outbound writes after losing ownership.
4. **SC-INV-4 (Organization & owner isolation)**: every command must match the aggregate's `org_id` and `Address`; cross-org reads/writes and direct adapter DB mutations bypassing the aggregate are forbidden.

### Success Outcome
1. Customer opens `case-101` in `org:acme` -> `CaseOpened` committed at `revision = 1`.
2. Operator `op:nina` is assigned (`OperatorAssigned`, `revision = 2`) and posts an internal note for engineer `eng:leo` (`InternalNoteRecorded`, `audience = InternalOnly`) -> outbox targets internal Slack/triage bindings only; customer binding receives **0** jobs.
3. Operator posts public reply (`PublicReplyRecorded`, `audience = ExternalAndInternal`) -> history entry and outbox jobs commit atomically; Telegram customer binding and Web room receive the reply while redelivery of the same `command_id` returns `Submission::Duplicate` with no duplicate send.

### Counterexamples
| Axis | ID | Forbidden Scenario & Required Outcome |
|---|---|---|
| **Model** | `SC-CE-MODEL-1` | Customer attempts `PostInternalNote`, or revoked engineer attempts `PostPublicReply` after `ParticipantRevoked`, or operator posts after `CaseClosed` -> `decide` returns typed `CaseRejection` (`ForbiddenRole` / `ParticipantRevoked` / `CaseClosed`) and emits **0** events / **0** outbox jobs. |
| **Distributed Execution** | `SC-CE-DIST-1` | Retry reuses an already committed `command_id` with a *different* reply body, OR a second command arrives while a previous fact is unacknowledged (`Pending`), OR a webhook replays an old `command_id < last_id` (`Stale`) -> host rejects with `SubmitError::Conflict` / `Pending` / `Stale` without mutating state or double-delivering. |
| **Data Access** | `SC-CE-DATA-1` | Command from `org:beta` targets `org:acme`'s `case-101` (or arrives with mismatched `Address`) -> rejected (`WrongAddress` / `CrossOrganizationAccess`) with zero state mutation and zero cross-tenant visibility leakage. |

---

## 2. Room Reservation (`booking.room`, namespace `2001`)

### Data Owner & Identity
- **Authoritative owner**: one `RoomReservation` aggregate per `(room_id)` (`Address { namespace: 2001, id: RoomId }`), owning the authoritative active holds and confirmed bookings for that room.
- **Write rule**: capacity/overlap checks and hold expiration run exclusively inside the owning `RoomReservation` aggregate. Availability search projections are read-only derived views and are never trusted for authoritative conflict checks.

### Commands
- `PlaceHold { tenant_id, reservation_id, slot_start_ms, slot_end_ms, expires_at_ms }`
- `ConfirmReservation { tenant_id, reservation_id, expected_revision }`
- `CancelReservation { tenant_id, reservation_id, expected_revision }`
- `ExpireHold { reservation_id, expected_revision, now_ms }` (delivered exclusively by a durable revision-guarded timer)

### Events (Immutable Facts)
- `HoldPlaced { reservation_id, slot_start_ms, slot_end_ms, expires_at_ms, revision }`
- `ReservationConfirmed { reservation_id, revision }`
- `ReservationCancelled { reservation_id, revision }`
- `HoldExpired { reservation_id, revision }`

### Allowed Effects
- `PureStateOnly`: overlap checks, revision checks, deterministic state transitions using explicit `now_ms` passed in the command (never `SystemTime::now()` inside `decide`).
- `DurableRevisionTimer`: schedules `ExpireHold { reservation_id, expected_revision }` keyed by `(reservation_id, revision)` when `HoldPlaced` commits; cancels/supersedes on confirm or cancel.
- `DomainFactPublication`: emits committed reservation facts to an event-sourced availability projection (`AvailabilityProjection`) and downstream billing/order sagas.

### Invariants
1. **RR-INV-1 (No overlapping active bookings)**: at most one active (`Held` or `Confirmed`) reservation may cover any overlapping half-open time interval `[slot_start_ms, slot_end_ms)` for a given room, and `slot_start_ms < slot_end_ms`.
2. **RR-INV-2 (Terminal state & revision monotonicity)**: a `Confirmed`, `Cancelled`, or `Expired` reservation cannot be confirmed again or expired by an older revision.
3. **RR-INV-3 (Stale timer fencing & idempotency)**: `ExpireHold { reservation_id, expected_revision, now_ms }` succeeds **only** if the reservation is still `Held`, `current_revision == expected_revision`, and `now_ms >= expires_at_ms`. Late timers after confirmation, failover, or clock jitter are rejected safely.
4. **RR-INV-4 (Owner-only authoritative reads & single-store atomicity)**: `decide` validates conflicts strictly against the aggregate's own authoritative state (never a stale projection), enforces tenant/room address ownership, and never spans two separate storage engines inside one atomic commit.

### Success Outcome
1. Guest places hold `res-1` on `room:alpha` for `[10:00, 11:00)` expiring at `10:15` -> `HoldPlaced` committed at `revision = 1`, durable timer `ExpireHold(res-1, revision=1)` scheduled.
2. Guest confirms `res-1` with `expected_revision = 1` at `10:05` -> `ReservationConfirmed` committed at `revision = 2`.
3. Availability projection replays `HoldPlaced` + `ReservationConfirmed` and marks `[10:00, 11:00)` booked; when the delayed timer `ExpireHold(res-1, expected_revision=1, now_ms=10:20)` arrives later, it is rejected without releasing the confirmed booking.

### Counterexamples
| Axis | ID | Forbidden Scenario & Required Outcome |
|---|---|---|
| **Model** | `RR-CE-MODEL-1` | Guest B requests `PlaceHold` for `[10:30, 11:30)` overlapping Guest A's active `[10:00, 11:00)` hold (or invalid interval `start >= end`) -> `decide` returns `BookingRejection::OverlappingSlot` / `InvalidInterval`; room state stays unchanged. |
| **Distributed Execution** | `RR-CE-DIST-1` | Delayed/replayed `ExpireHold { reservation_id: "res-1", expected_revision: 1, now_ms: ... }` fires *after* `res-1` was already confirmed at `revision = 2` (or duplicate `command_id` with altered payload arrives after failover) -> rejected (`StaleRevision` / `AlreadyConfirmed` / `SubmitError::Conflict`); confirmed booking is never lost. |
| **Data Access** | `RR-CE-DATA-1` | Caller sends a command for `room:beta` to `room:alpha`'s entity or attempts a cross-tenant confirmation (`tenant_id` mismatch) or relies on a stale read-model projection instead of aggregate state -> rejected (`SubmitError::WrongAddress` / `BookingRejection::WrongTenant`); stale projection cannot bypass authoritative overlap check. |
