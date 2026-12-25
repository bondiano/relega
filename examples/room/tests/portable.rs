//! Single-writer delivery rules on the small in-memory host.

use relega_core::domain::{Address, Entity, Envelope, Submission, SubmitError};
use relega_room::{Refusal, Room, Visit, Visited};

const KEY: Address<i64> = Address {
    namespace: 7,
    id: 11,
};

fn visit(command_id: i64, count: u16) -> Envelope<i64, Visit> {
    Envelope {
        address: KEY,
        command_id,
        payload: Visit(count),
    }
}

#[test]
fn one_unconfirmed_fact_blocks_new_commands_and_survives_late_acks() {
    let mut room = Entity::new(KEY, Room::default());
    let other = Address {
        namespace: 8,
        ..KEY
    };
    let request = visit(42, 3);
    assert_eq!(room.submit(request), Ok(Submission::Committed));
    assert_eq!(room.submit(request), Ok(Submission::Duplicate));
    assert_eq!(room.submit(visit(42, 4)), Err(SubmitError::Conflict));
    assert_eq!(room.submit(visit(43, 2)), Err(SubmitError::Pending));
    assert_eq!(
        room.submit(Envelope {
            address: other,
            ..request
        }),
        Err(SubmitError::WrongAddress)
    );
    assert!(!room.acknowledge(&other, 42));
    assert!(!room.acknowledge(&KEY, 41));
    assert_eq!(
        room.pending(),
        Some(&Envelope {
            address: KEY,
            command_id: 42,
            payload: Visited { total: 3 }
        })
    );
    assert!(room.acknowledge(&KEY, 42));
    assert_eq!(room.submit(request), Ok(Submission::Duplicate));
    assert_eq!(room.pending(), None);
    assert_eq!(room.submit(visit(43, 2)), Ok(Submission::Committed));
    assert_eq!(room.submit(request), Err(SubmitError::Stale));
    assert!(!room.acknowledge(&KEY, 42));
    assert_eq!(room.state().visitors, 5);
    assert_eq!(room.pending().expect("second visit").payload.total, 5);
}

#[test]
fn rejected_commands_keep_their_receipt_without_emitting_a_fact() {
    let mut room = Entity::new(
        KEY,
        Room {
            visitors: u32::MAX - 1,
        },
    );
    for _ in 0..2 {
        assert_eq!(
            room.submit(visit(1, 0)),
            Err(SubmitError::Rejected(Refusal::EmptyGroup))
        );
    }
    assert_eq!(room.submit(visit(1, 1)), Err(SubmitError::Conflict));
    assert_eq!(
        room.submit(visit(2, 2)),
        Err(SubmitError::Rejected(Refusal::Full))
    );
    assert_eq!(room.state().visitors, u32::MAX - 1);
    assert_eq!(room.pending(), None);
    assert_eq!(room.submit(visit(3, 1)), Ok(Submission::Committed));
    assert_eq!(room.state().visitors, u32::MAX);
}
