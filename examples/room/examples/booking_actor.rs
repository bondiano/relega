//! Standalone chat-free room reservation actor example (`A01` / `X03`).
//!
//! Demonstrates durable command receipts, conflict detection, explicit revision-guarded
//! `Expire(reservation_id, revision, now_ms)` timer commands, and an event-sourced
//! `AvailabilityProjection` with zero chat SDKs or HTTP servers.
//!
//! Run with:
//! ```bash
//! cargo run --locked -p relega-room --features serde --example booking_actor
//! ```

use std::error::Error;

use relega_room::reservation::{
    AvailabilityProjection, ReservationCommand, ReservationEvent, RoomReservation,
};
use relega_storage::{
    DynDurableHost, EntityExecutor as _, EventSourcingError, FactCodec, ManualClock,
    MemoryDurableHost, ProjectionApplier, replay_fact_stream,
};
use relega_tokio::{DurableActors, DurableActorsConfig};

struct JsonCodec;

impl FactCodec<ReservationEvent> for JsonCodec {
    const CURRENT_VERSION: u32 = 1;

    fn encode(&self, event: &ReservationEvent) -> Result<Vec<u8>, EventSourcingError> {
        serde_json::to_vec(event).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }

    fn decode_version(
        &self,
        version: u32,
        raw: &[u8],
    ) -> Result<ReservationEvent, EventSourcingError> {
        if version != 1 {
            return Err(EventSourcingError::UnknownFactSchema(version));
        }
        serde_json::from_slice(raw).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }
}

struct ProjectionBridge(AvailabilityProjection);

impl ProjectionApplier<ReservationEvent> for ProjectionBridge {
    fn apply_fact(&mut self, stream_id: &str, position: u64, event: &ReservationEvent) -> bool {
        let room = stream_id
            .strip_prefix("stream:booking:")
            .unwrap_or(stream_id);
        self.0.apply(room, position, event)
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let clock = ManualClock::new(1_000);
    let host = DynDurableHost::new(MemoryDurableHost::new(clock));
    let actors = DurableActors::<RoomReservation>::builder_default(host.clone())
        .config(DurableActorsConfig::default())
        .namespace("booking")
        .start()?;

    let hold = actors
        .submit(
            "room:alpha",
            "cmd-1",
            ReservationCommand::PlaceHold {
                tenant_id: String::from("guest:alice"),
                reservation_id: String::from("res-1"),
                slot_start_ms: 10_000,
                slot_end_ms: 20_000,
                expires_at_ms: 5_000,
            },
        )
        .await?;
    println!("Hold result: {hold:?}");

    let expire = actors
        .submit(
            "room:alpha",
            "cmd-expire-1",
            ReservationCommand::Expire {
                reservation_id: String::from("res-1"),
                expected_revision: 1,
                now_ms: 6_000,
            },
        )
        .await?;
    println!("Expire result: {expire:?}");

    let mut proj = ProjectionBridge(AvailabilityProjection::with_rooms([
        "room:alpha",
        "room:beta",
    ]));
    let report =
        replay_fact_stream(&host, "stream:booking:room:alpha", 0, &JsonCodec, &mut proj).await?;
    println!(
        "Replayed {} events -> available rooms for [10_000, 20_000): {:?}",
        report.applied,
        proj.0.available_rooms(10_000, 20_000)
    );
    Ok(())
}
