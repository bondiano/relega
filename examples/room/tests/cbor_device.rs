//! Device-side verification of the shared golden CBOR wire fixtures.
//!
//! Confirms `relega-core`'s `no_std` CBOR decoder accepts the canonical binary
//! fixture suite and feeds decoded visit commands directly into [`Entity`] over
//! the portable [`Room`] aggregate.

use relega_core::cbor::{FrameLimits, WireFrame, decode_frame, fixtures};
use relega_core::domain::{Address, Entity, Envelope, Submission};
use relega_room::{Room, Visit};

#[test]
fn device_decodes_shared_cbor_fixtures_and_applies_room_visit() {
    fixtures::verify_shared_cbor_suite().expect("device side passes shared CBOR fixtures");

    let frame = decode_frame(fixtures::ROOM_VISIT_ENVELOPE_BYTES, &FrameLimits::default())
        .expect("decode shared room visit frame");
    let WireFrame::Envelope(env) = frame else {
        panic!("expected WireFrame::Envelope");
    };
    let count = u16::from_be_bytes([env.payload[0], env.payload[1]]);
    let key = Address {
        namespace: env.target_ns,
        id: env.target_id,
    };
    let mut room = Entity::new(key, Room::default());
    let submission = room
        .submit(Envelope {
            address: key,
            command_id: i64::try_from(env.message_id).expect("message_id fits i64"),
            payload: Visit(count),
        })
        .expect("apply decoded room visit");
    assert_eq!(submission, Submission::Committed);
    assert_eq!(room.state().visitors, 3);
}
