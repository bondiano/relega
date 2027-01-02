//! Integration tests for `A01` (chat-free Room reservation actor on Memory + SQLite with
//! controlled-clock explicit `Expire(reservation_id, revision)` scheduling) and `X03` (modular
//! domain/handler/storage/read/adapter split with duplicate-safe event-sourced
//! `AvailabilityProjection`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_room::reservation::{
    AvailabilityProjection, ReservationCommand, ReservationEvent, ReservationRejection,
    ReservationStatus, RoomReservation,
};
use relega_sqlite::SqliteDurableHost;
use relega_storage::{
    Clock, DurableHost as _, DynDurableHost, EntityExecutor as _, EventSourcingError, FactCodec,
    ManualClock, MemoryDurableHost, ProjectionApplier, SubmitOutcome, replay_fact_stream,
};
use relega_tokio::{DurableActors, DurableActorsConfig};
use serde_json::{Value, json};

// ============================================================================
// Layer 2: Command Handler (wraps DurableActors<RoomReservation> + controlled timer queue)
// ============================================================================

#[derive(Clone, Debug)]
struct ScheduledExpiry {
    room_id: String,
    reservation_id: String,
    revision: u64,
    expires_at_ms: u64,
    dispatched: bool,
}

#[derive(Clone)]
struct ControlledExpiryScheduler {
    clock: ManualClock,
    timers: Arc<Mutex<Vec<ScheduledExpiry>>>,
}

impl ControlledExpiryScheduler {
    fn new(clock: ManualClock) -> Self {
        Self {
            clock,
            timers: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn schedule_hold_expiry(
        &self,
        room_id: &str,
        reservation_id: &str,
        revision: u64,
        expires_at_ms: u64,
    ) {
        self.timers.lock().expect("lock").push(ScheduledExpiry {
            room_id: room_id.to_owned(),
            reservation_id: reservation_id.to_owned(),
            revision,
            expires_at_ms,
            dispatched: false,
        });
    }

    /// Fire every due timer as an explicit `ReservationCommand::Expire(reservation_id, revision, now_ms)`.
    async fn fire_due(
        &self,
        handler: &BookingCommandHandler,
    ) -> Vec<SubmitOutcome<ReservationEvent, ReservationRejection>> {
        let now_ms = self.clock.now_ms();
        let due: Vec<ScheduledExpiry> = {
            let mut guard = self.timers.lock().expect("lock");
            let mut out = Vec::new();
            for entry in guard.iter_mut() {
                if !entry.dispatched && entry.expires_at_ms <= now_ms {
                    entry.dispatched = true;
                    out.push(entry.clone());
                }
            }
            out
        };
        let mut results = Vec::with_capacity(due.len());
        for timer in due {
            let cmd_id = format!(
                "timer:expire:{}:{}:{}",
                timer.room_id, timer.reservation_id, timer.revision
            );
            let out = handler
                .submit(
                    &timer.room_id,
                    &cmd_id,
                    ReservationCommand::Expire {
                        reservation_id: timer.reservation_id,
                        expected_revision: timer.revision,
                        now_ms,
                    },
                )
                .await
                .expect("dispatch timer");
            results.push(out);
        }
        results
    }
}

struct BookingCommandHandler {
    actors: DurableActors<RoomReservation>,
}

impl BookingCommandHandler {
    fn start(host: DynDurableHost, scheduler: ControlledExpiryScheduler) -> Self {
        let actors = DurableActors::<RoomReservation>::builder_default(host)
            .config(DurableActorsConfig::default())
            .namespace("booking")
            .on_committed(move |ctx| {
                if let ReservationEvent::HoldPlaced {
                    reservation_id,
                    expires_at_ms,
                    revision,
                    ..
                } = ctx.event()
                {
                    scheduler.schedule_hold_expiry(
                        ctx.key(),
                        reservation_id,
                        *revision,
                        *expires_at_ms,
                    );
                }
            })
            .start()
            .expect("start booking actors");
        Self { actors }
    }

    async fn submit(
        &self,
        room_id: &str,
        command_id: &str,
        command: ReservationCommand,
    ) -> Result<SubmitOutcome<ReservationEvent, ReservationRejection>, relega_storage::DurableError>
    {
        self.actors.submit(room_id, command_id, command).await
    }

    async fn read_authoritative(&self, room_id: &str) -> RoomReservation {
        self.actors
            .read_state(room_id)
            .await
            .expect("read room state")
    }

    fn stream_id_for(room_id: &str) -> String {
        format!("stream:booking:{room_id}")
    }
}

// ============================================================================
// Layer 4: Read Model Adapter (bridges DurableHost fact stream -> pure AvailabilityProjection)
// ============================================================================

struct JsonReservationFactCodec;

impl FactCodec<ReservationEvent> for JsonReservationFactCodec {
    const CURRENT_VERSION: u32 = 1;

    fn encode(&self, event: &ReservationEvent) -> Result<Vec<u8>, EventSourcingError> {
        serde_json::to_vec(event).map_err(|err| EventSourcingError::Decode(err.to_string()))
    }

    fn decode_version(
        &self,
        version: u32,
        raw: &[u8],
    ) -> Result<ReservationEvent, EventSourcingError> {
        if version != 1 {
            return Err(EventSourcingError::UnknownFactSchema(version));
        }
        serde_json::from_slice(raw).map_err(|err| EventSourcingError::Decode(err.to_string()))
    }
}

struct RoomAvailabilityAdapter {
    projection: AvailabilityProjection,
}

impl ProjectionApplier<ReservationEvent> for RoomAvailabilityAdapter {
    fn apply_fact(&mut self, stream_id: &str, position: u64, event: &ReservationEvent) -> bool {
        let room_id = stream_id
            .strip_prefix("stream:booking:")
            .unwrap_or(stream_id);
        self.projection.apply(room_id, position, event)
    }
}

// ============================================================================
// Layer 5: External Adapter (JSON request/response facade, never mutating storage directly)
// ============================================================================

struct BookingExternalAdapter {
    handler: BookingCommandHandler,
}

impl BookingExternalAdapter {
    fn new(handler: BookingCommandHandler) -> Self {
        Self { handler }
    }

    async fn post_hold(&self, payload: &Value) -> Value {
        let room_id = payload["room_id"].as_str().unwrap_or("");
        let cmd_id = payload["command_id"].as_str().unwrap_or("");
        let cmd = ReservationCommand::PlaceHold {
            tenant_id: payload["tenant_id"].as_str().unwrap_or("").to_owned(),
            reservation_id: payload["reservation_id"].as_str().unwrap_or("").to_owned(),
            slot_start_ms: payload["slot_start_ms"].as_u64().unwrap_or(0),
            slot_end_ms: payload["slot_end_ms"].as_u64().unwrap_or(0),
            expires_at_ms: payload["expires_at_ms"].as_u64().unwrap_or(0),
        };
        match self.handler.submit(room_id, cmd_id, cmd).await {
            Ok(SubmitOutcome::Committed { duplicate, .. }) => json!({
                "status": "committed",
                "duplicate": duplicate
            }),
            Ok(SubmitOutcome::Rejected { rejection }) => json!({
                "status": "rejected",
                "reason": format!("{rejection:?}")
            }),
            Ok(SubmitOutcome::Conflict) => json!({ "status": "conflict" }),
            Ok(SubmitOutcome::Pending { seq }) => json!({ "status": "pending", "seq": seq }),
            Err(err) => json!({ "status": "error", "detail": err.to_string() }),
        }
    }

    /// Pure side-effect-free availability query evaluated strictly against the read projection.
    fn query_availability(
        projection: &AvailabilityProjection,
        slot_start_ms: u64,
        slot_end_ms: u64,
    ) -> Value {
        json!({
            "available_rooms": projection.available_rooms(slot_start_ms, slot_end_ms),
            "remaining_capacity": projection.remaining_capacity(slot_start_ms, slot_end_ms),
        })
    }
}

/// Shared A01 acceptance suite executed identically against BOTH `MemoryDurableHost`
/// and `SqliteDurableHost`.
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end A01 room reservation acceptance suite run identically on Memory and SQLite"
)]
async fn run_a01_room_reservation_suite(host: DynDurableHost, clock: ManualClock) {
    let scheduler = ControlledExpiryScheduler::new(clock.clone());
    let handler = BookingCommandHandler::start(host, scheduler.clone());

    let hold_a = ReservationCommand::PlaceHold {
        tenant_id: String::from("client:alice"),
        reservation_id: String::from("res-1"),
        slot_start_ms: 10_000,
        slot_end_ms: 20_000,
        expires_at_ms: 5_000,
    };

    // 1. Client A holds [10_000, 20_000).
    let res1 = handler
        .submit("room:alpha", "cmd-a-1", hold_a.clone())
        .await
        .expect("hold A");
    assert!(matches!(
        res1,
        SubmitOutcome::Committed {
            duplicate: false,
            ..
        }
    ));

    // 2. Client B cannot reserve an overlapping slot [15_000, 25_000).
    let overlap = handler
        .submit(
            "room:alpha",
            "cmd-b-1",
            ReservationCommand::PlaceHold {
                tenant_id: String::from("client:bob"),
                reservation_id: String::from("res-2"),
                slot_start_ms: 15_000,
                slot_end_ms: 25_000,
                expires_at_ms: 8_000,
            },
        )
        .await
        .expect("overlap");
    assert!(matches!(
        overlap,
        SubmitOutcome::Rejected {
            rejection: ReservationRejection::OverlappingSlot {
                ref conflicting_reservation_id
            }
        } if conflicting_reservation_id == "res-1"
    ));

    // 3. Replaying Client A's exact command_id + payload returns idempotent duplicate receipt.
    let dup = handler
        .submit("room:alpha", "cmd-a-1", hold_a)
        .await
        .expect("duplicate");
    assert!(matches!(
        dup,
        SubmitOutcome::Committed {
            duplicate: true,
            ..
        }
    ));

    // 4. Replaying Client A's command_id with MUTATED payload yields Conflict!
    let mutated = ReservationCommand::PlaceHold {
        tenant_id: String::from("client:alice"),
        reservation_id: String::from("res-1"),
        slot_start_ms: 10_000,
        slot_end_ms: 25_000, // altered slot_end_ms!
        expires_at_ms: 5_000,
    };
    let conflict = handler
        .submit("room:alpha", "cmd-a-1", mutated)
        .await
        .expect("conflict");
    assert_eq!(conflict, SubmitOutcome::Conflict);

    // 5. Controlled clock before expires_at_ms (3_000 < 5_000): nothing expires yet, and an
    // early explicit Expire is rejected with NotYetExpired.
    clock.set(3_000);
    assert!(scheduler.fire_due(&handler).await.is_empty());
    let early_expire = handler
        .submit(
            "room:alpha",
            "cmd-early-expire",
            ReservationCommand::Expire {
                reservation_id: String::from("res-1"),
                expected_revision: 1,
                now_ms: clock.now_ms(),
            },
        )
        .await
        .expect("early expire");
    assert!(matches!(
        early_expire,
        SubmitOutcome::Rejected {
            rejection: ReservationRejection::NotYetExpired { .. }
        }
    ));

    // 6. Advance controlled clock past expires_at_ms (5_000): scheduler dispatches explicit
    // Expire(res-1, revision=1) freeing the slot ONCE.
    clock.advance(Duration::from_secs(3)); // now = 6_000
    let expired = scheduler.fire_due(&handler).await;
    assert_eq!(expired.len(), 1);
    assert!(matches!(
        expired[0],
        SubmitOutcome::Committed {
            duplicate: false,
            event: Some(ReservationEvent::Expired { revision: 2, .. }),
            ..
        }
    ));
    let state_after_expire = handler.read_authoritative("room:alpha").await;
    assert_eq!(state_after_expire.active_count(), 0);
    assert_eq!(
        state_after_expire.reservations["res-1"].status,
        ReservationStatus::Expired
    );

    // Second Expire with a new command_id cannot release the slot twice!
    let double_expire = handler
        .submit(
            "room:alpha",
            "cmd-second-expire",
            ReservationCommand::Expire {
                reservation_id: String::from("res-1"),
                expected_revision: 1,
                now_ms: clock.now_ms(),
            },
        )
        .await
        .expect("double expire");
    assert!(matches!(
        double_expire,
        SubmitOutcome::Rejected {
            rejection: ReservationRejection::StaleRevision {
                expected: 1,
                actual: 2
            }
        }
    ));

    // 7. Client B can now hold and confirm the freed slot; late stale Expire(res-3, rev=1)
    // after confirmation is rejected and preserves the confirmed booking!
    let hold_b = handler
        .submit(
            "room:alpha",
            "cmd-b-2",
            ReservationCommand::PlaceHold {
                tenant_id: String::from("client:bob"),
                reservation_id: String::from("res-3"),
                slot_start_ms: 15_000,
                slot_end_ms: 25_000,
                expires_at_ms: 9_000,
            },
        )
        .await
        .expect("hold B");
    assert!(matches!(hold_b, SubmitOutcome::Committed { .. }));

    let confirm_b = handler
        .submit(
            "room:alpha",
            "cmd-b-confirm",
            ReservationCommand::Confirm {
                tenant_id: String::from("client:bob"),
                reservation_id: String::from("res-3"),
                expected_revision: 1,
            },
        )
        .await
        .expect("confirm B");
    assert!(matches!(
        confirm_b,
        SubmitOutcome::Committed {
            event: Some(ReservationEvent::Confirmed { revision: 2, .. }),
            ..
        }
    ));

    clock.set(12_000);
    let late_timers = scheduler.fire_due(&handler).await;
    assert_eq!(late_timers.len(), 1);
    assert!(matches!(
        late_timers[0],
        SubmitOutcome::Rejected {
            rejection: ReservationRejection::StaleRevision {
                expected: 1,
                actual: 2
            }
        }
    ));
    let final_state = handler.read_authoritative("room:alpha").await;
    assert_eq!(
        final_state.reservations["res-3"].status,
        ReservationStatus::Confirmed
    );
}

#[tokio::test]
async fn a01_room_reservation_actor_passes_identically_on_memory_and_sqlite() {
    // Run on MemoryDurableHost with ManualClock.
    let mem_clock = ManualClock::new(1_000);
    let mem_host = DynDurableHost::new(MemoryDurableHost::new(mem_clock.clone()));
    run_a01_room_reservation_suite(mem_host, mem_clock).await;

    // Run the exact same suite on SqliteDurableHost with ManualClock.
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("room_booking_a01.db");
    let sql_clock = ManualClock::new(1_000);
    let sql_host = DynDurableHost::new(
        SqliteDurableHost::open_with_clock(&db_path, sql_clock.clone()).expect("sqlite"),
    );
    run_a01_room_reservation_suite(sql_host, sql_clock).await;
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end X03 modular domain/handler/storage/projection/adapter test"
)]
async fn x03_modular_booking_app_rebuilds_availability_projection_and_tolerates_duplicates() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("room_booking_x03.db");
    let clock = ManualClock::new(1_000);
    let host = DynDurableHost::new(
        SqliteDurableHost::open_with_clock(&db_path, clock.clone()).expect("sqlite"),
    );
    let scheduler = ControlledExpiryScheduler::new(clock.clone());
    let handler = BookingCommandHandler::start(host.clone(), scheduler.clone());
    let adapter = BookingExternalAdapter::new(handler);

    // Drive mutations strictly through External Adapter -> Command Handler -> Durable Storage.
    let rooms = ["room:alpha", "room:beta", "room:gamma"];
    let r1 = adapter
        .post_hold(&json!({
            "room_id": "room:alpha",
            "command_id": "c-1",
            "tenant_id": "guest:1",
            "reservation_id": "r-1",
            "slot_start_ms": 10_000,
            "slot_end_ms": 20_000,
            "expires_at_ms": 5_000
        }))
        .await;
    assert_eq!(r1["status"], "committed");

    let r2 = adapter
        .post_hold(&json!({
            "room_id": "room:beta",
            "command_id": "c-2",
            "tenant_id": "guest:2",
            "reservation_id": "r-2",
            "slot_start_ms": 10_000,
            "slot_end_ms": 20_000,
            "expires_at_ms": 5_000
        }))
        .await;
    assert_eq!(r2["status"], "committed");

    // Expire room:alpha hold so room:alpha becomes free again, leaving only room:beta occupied.
    clock.set(6_000);
    let expired = scheduler.fire_due(&adapter.handler).await;
    assert_eq!(expired.len(), 2);

    // Re-hold room:beta permanently so we have HoldPlaced + Expired + HoldPlaced in history.
    let r3 = adapter
        .post_hold(&json!({
            "room_id": "room:beta",
            "command_id": "c-3",
            "tenant_id": "guest:3",
            "reservation_id": "r-3",
            "slot_start_ms": 10_000,
            "slot_end_ms": 20_000,
            "expires_at_ms": 50_000
        }))
        .await;
    assert_eq!(r3["status"], "committed");

    // Build live incremental projection by replaying committed stream facts from SQLite.
    let mut live_view = RoomAvailabilityAdapter {
        projection: AvailabilityProjection::with_rooms(rooms),
    };
    let codec = JsonReservationFactCodec;
    for room in rooms {
        let stream_id = BookingCommandHandler::stream_id_for(room);
        let _ = replay_fact_stream(&host, &stream_id, 0, &codec, &mut live_view)
            .await
            .expect("live replay");
    }

    // Read query executes strictly on the read projection with zero write-side side effects.
    let rev_before = host
        .actor("booking:room:beta")
        .await
        .expect("actor")
        .expect("exists")
        .revision;
    let query_json =
        BookingExternalAdapter::query_availability(&live_view.projection, 12_000, 18_000);
    assert_eq!(query_json["remaining_capacity"], 2);
    assert_eq!(
        query_json["available_rooms"],
        json!(["room:alpha", "room:gamma"])
    );
    let rev_after = host
        .actor("booking:room:beta")
        .await
        .expect("actor")
        .expect("exists")
        .revision;
    assert_eq!(
        rev_before, rev_after,
        "read query must have zero side effects on authoritative storage"
    );

    // Replaying every stream a SECOND time (100% duplicate event delivery) does NOT distort
    // remaining capacity or occupied slots!
    let mut dup_skipped_total = 0;
    for room in rooms {
        let stream_id = BookingCommandHandler::stream_id_for(room);
        let report = replay_fact_stream(&host, &stream_id, 0, &codec, &mut live_view)
            .await
            .expect("duplicate replay");
        assert_eq!(report.applied, 0, "duplicate stream events must be skipped");
        dup_skipped_total += report.duplicates_skipped;
    }
    assert!(
        dup_skipped_total >= 4,
        "expected replayed duplicates to be counted"
    );
    assert_eq!(live_view.projection.remaining_capacity(12_000, 18_000), 2);
    assert_eq!(
        live_view.projection.available_rooms(12_000, 18_000),
        vec![String::from("room:alpha"), String::from("room:gamma")]
    );

    // Fresh rebuild from scratch using persisted SQLite history yields the exact same view!
    let mut rebuilt = RoomAvailabilityAdapter {
        projection: AvailabilityProjection::with_rooms(rooms),
    };
    for room in rooms {
        let stream_id = BookingCommandHandler::stream_id_for(room);
        let _ = replay_fact_stream(&host, &stream_id, 0, &codec, &mut rebuilt)
            .await
            .expect("rebuild");
    }
    assert_eq!(
        rebuilt.projection, live_view.projection,
        "rebuilding availability projection from history must match live view identically"
    );
}
