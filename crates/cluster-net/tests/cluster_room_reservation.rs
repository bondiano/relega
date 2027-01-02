//! `A02`: 3-node replicated `RoomReservation` actor over `ClusterAggregate` verifying:
//! 1. State and command outcomes match the local `A01` reference byte-for-byte
//!    (no double-booking, idempotent duplicate receipt, conflicting payload rejected,
//!    explicit `Expire(reservation_id, revision, now_ms)` frees the held slot once).
//! 2. Leader failover with an active pending hold transfers ownership to surviving voters;
//!    the old stopped leader cannot mutate state and the new leader expires the hold once.
//! 3. Quorum loss (2 of 3 voters down) returns an explicit error and NEVER returns a false
//!    confirmation to the client.

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use common::generate_cluster_pki;
use relega_cluster::NodeId;
use relega_cluster_net::{ClusterAggregate, ClusterNode, NodeConfig, NodeTlsMaterial};
use relega_core::domain::Aggregate as _;
use relega_room::reservation::{
    BOOKING_ROOM_NAMESPACE, ReservationCommand, ReservationEvent, ReservationRejection,
    ReservationStatus, RoomReservation,
};
use relega_storage::{EntityExecutor as _, SubmitOutcome};
use tempfile::TempDir;

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(5);

async fn start_three_voters(
    dirs: &[PathBuf; 3],
    pki: &BTreeMap<NodeId, NodeTlsMaterial>,
) -> [ClusterNode; 3] {
    let mut nodes = Vec::with_capacity(3);
    for (idx, &id) in VOTERS.iter().enumerate() {
        let cfg = NodeConfig::voter(
            "a02-booking-cluster",
            id,
            VOTERS,
            dirs[idx].clone(),
            pki[&id].clone(),
        );
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let addrs: Vec<_> = nodes
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for node in &nodes {
        for &(peer_id, addr) in &addrs {
            if peer_id != node.node_id() {
                node.connect_peer(peer_id, addr).await.expect("connect");
            }
        }
    }
    nodes.try_into().expect("three voters")
}

/// Pure local A01 reference trace executing the exact same command sequence for state parity.
fn run_local_reference(commands: &[ReservationCommand]) -> (RoomReservation, Vec<bool>) {
    let mut state = RoomReservation::default();
    let mut accepted = Vec::with_capacity(commands.len());
    for cmd in commands {
        match state.decide(cmd) {
            Ok(ev) => {
                state = state.evolve(&ev);
                accepted.push(true);
            }
            Err(_) => accepted.push(false),
        }
    }
    (state, accepted)
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end A02 3-voter ClusterAggregate verification covering local parity, failover with pending hold, stale owner fencing, and quorum loss"
)]
async fn a02_room_reservation_on_three_nodes_matches_local_survives_failover_and_rejects_without_quorum()
 {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("a02-booking-cluster", &VOTERS);
    let [n1, n2, n3] = start_three_voters(&dirs, &pki).await;

    let agg_n1 = ClusterAggregate::<RoomReservation>::with_default(
        n1.clone(),
        BOOKING_ROOM_NAMESPACE,
        |_| Vec::new(),
    )
    .deadline(DEADLINE);
    let agg_n2 = ClusterAggregate::<RoomReservation>::with_default(
        n2.clone(),
        BOOKING_ROOM_NAMESPACE,
        |_| Vec::new(),
    )
    .deadline(DEADLINE);

    let room = "room-atlas-1";
    let hold_1 = ReservationCommand::PlaceHold {
        reservation_id: String::from("res-1"),
        tenant_id: String::from("tenant-a"),
        slot_start_ms: 10_000,
        slot_end_ms: 20_000,
        expires_at_ms: 15_000,
    };
    let overlap_hold = ReservationCommand::PlaceHold {
        reservation_id: String::from("res-overlap"),
        tenant_id: String::from("tenant-b"),
        slot_start_ms: 12_000,
        slot_end_ms: 18_000,
        expires_at_ms: 16_000,
    };
    let expire_1 = ReservationCommand::Expire {
        reservation_id: String::from("res-1"),
        expected_revision: 1,
        now_ms: 15_500,
    };
    let hold_2 = ReservationCommand::PlaceHold {
        reservation_id: String::from("res-2"),
        tenant_id: String::from("tenant-b"),
        slot_start_ms: 10_000,
        slot_end_ms: 20_000,
        expires_at_ms: 25_000,
    };
    let confirm_2 = ReservationCommand::Confirm {
        reservation_id: String::from("res-2"),
        tenant_id: String::from("tenant-b"),
        expected_revision: 1,
    };

    // 1. Place hold-1, verify idempotent duplicate receipt, reject overlapping hold-b,
    //    and reject mutated payload under the same command_id.
    let o1 = agg_n1
        .submit(room, "cmd-hold-1", hold_1.clone())
        .await
        .expect("hold 1");
    assert!(matches!(
        o1,
        SubmitOutcome::Committed {
            event: Some(ReservationEvent::HoldPlaced {
                ref reservation_id,
                revision: 1,
                ..
            }),
            duplicate: false,
            ..
        } if reservation_id == "res-1"
    ));

    let dup = agg_n1
        .submit(room, "cmd-hold-1", hold_1.clone())
        .await
        .expect("duplicate receipt");
    assert!(matches!(
        dup,
        SubmitOutcome::Committed {
            duplicate: true,
            ..
        }
    ));

    let conflict_payload = agg_n1
        .submit(room, "cmd-hold-1", overlap_hold.clone())
        .await
        .expect("conflict outcome");
    assert_eq!(
        conflict_payload,
        SubmitOutcome::Conflict,
        "mutated payload for existing receipt must return SubmitOutcome::Conflict"
    );

    let overlap = agg_n1
        .submit(room, "cmd-overlap", overlap_hold.clone())
        .await
        .expect("overlap rejected");
    assert!(matches!(
        overlap,
        SubmitOutcome::Rejected {
            rejection: ReservationRejection::OverlappingSlot { .. },
        }
    ));

    // 2. Failover while `res-1` hold is still pending: stop `n1`, recover fenced ownership onto
    //    surviving quorum node `n2`, and verify old owner `n1` cannot mutate state!
    n1.shutdown().await;
    let stale_old_owner = agg_n1
        .submit(
            room,
            "cmd-stale-n1",
            ReservationCommand::Cancel {
                reservation_id: String::from("res-1"),
                tenant_id: String::from("tenant-a"),
                expected_revision: 1,
            },
        )
        .await;
    assert!(
        stale_old_owner.is_err(),
        "stopped old owner must not mutate cluster state"
    );

    let new_owner = agg_n2
        .recover_owner(room)
        .await
        .expect("surviving quorum transfers ownership to n2");
    assert_eq!(new_owner.worker, n2.worker());
    assert!(
        new_owner.epoch > 1,
        "failover recovery must bump owner epoch"
    );

    // Test scheduler fires explicit `Expire(res-1, revision=1, now_ms=15_500)` on surviving node `n2`!
    let exp_out = agg_n2
        .submit(room, "timer-expire-res-1-r1", expire_1.clone())
        .await
        .expect("expire after failover");
    assert!(matches!(
        exp_out,
        SubmitOutcome::Committed {
            event: Some(ReservationEvent::Expired {
                ref reservation_id,
                revision: 2,
                ..
            }),
            duplicate: false,
            ..
        } if reservation_id == "res-1"
    ));

    // Replaying an old stale-revision Expire with a fresh command ID MUST be rejected!
    let stale_exp = agg_n2
        .submit(room, "timer-expire-res-1-stale", expire_1.clone())
        .await
        .expect("stale expire rejected");
    assert!(matches!(
        stale_exp,
        SubmitOutcome::Rejected {
            rejection: ReservationRejection::AlreadyTerminal
                | ReservationRejection::NotHeld
                | ReservationRejection::StaleRevision { .. },
        }
    ));

    // Slot is now free: tenant-b places `res-2` and confirms it on `n2`.
    let o2 = agg_n2
        .submit(room, "cmd-hold-2", hold_2.clone())
        .await
        .expect("hold 2");
    assert!(matches!(o2, SubmitOutcome::Committed { .. }));
    let c2 = agg_n2
        .submit(room, "cmd-confirm-2", confirm_2.clone())
        .await
        .expect("confirm 2");
    assert!(matches!(c2, SubmitOutcome::Committed { .. }));

    // Compare cluster state byte-for-byte with local pure A01 reference!
    let cluster_state = agg_n2.read_state(room).await.expect("load cluster state");
    let (local_state, _) =
        run_local_reference(&[hold_1, overlap_hold, expire_1, hold_2, confirm_2]);
    assert_eq!(cluster_state, local_state);
    assert_eq!(
        cluster_state.reservations.get("res-1").map(|r| r.status),
        Some(ReservationStatus::Expired)
    );
    assert_eq!(
        cluster_state.reservations.get("res-2").map(|r| r.status),
        Some(ReservationStatus::Confirmed)
    );

    // 3. Quorum loss: stop `n3` so only `n2` (1 of 3 voters) remains alive.
    //    Submitting a new reservation MUST fail and NEVER return a false confirmation!
    n3.shutdown().await;
    let short_agg = agg_n2.clone().deadline(Duration::from_millis(600));
    let no_quorum = short_agg
        .submit(
            room,
            "cmd-no-quorum",
            ReservationCommand::PlaceHold {
                reservation_id: String::from("res-3"),
                tenant_id: String::from("tenant-c"),
                slot_start_ms: 30_000,
                slot_end_ms: 40_000,
                expires_at_ms: 35_000,
            },
        )
        .await;
    assert!(
        no_quorum.is_err(),
        "quorum loss must return an explicit error, never false confirmation: {no_quorum:?}"
    );

    n2.shutdown().await;
}
