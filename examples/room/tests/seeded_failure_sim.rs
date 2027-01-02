//! Stage 5B `X09`: Application-level seeded failure simulation for `RoomReservation`.
//!
//! Verifies:
//! 1. Library-driven control of logical clocks, node partitions, duplicate deliveries,
//!    jittered delays, and dropped replies via `relega_cluster::sim::SeededAppSimulator`;
//! 2. Exact deterministic replay of decision order and final state across repeated runs
//!    with the same `AppSimSeed`;
//! 3. Mandatory negative control where a buggy reservation handler permits a double booking
//!    under duplicate/delayed delivery and is caught deterministically with seed + rerun command;
//! 4. Verification that `relega-room` normal dependencies include zero messaging SDK crates (`X12`).

use std::collections::BTreeMap;
use std::env;

use relega_cluster::sim::{
    AppDelivery, AppFaultSchedule, AppReplyOutcome, AppSimSeed, SeededAppSimulator,
};
use relega_core::domain::Aggregate as _;
use relega_room::reservation::{
    ReservationCommand, ReservationEvent, ReservationRejection, ReservationStatus, RoomReservation,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum SimDecision {
    Applied(ReservationEvent),
    Refused(ReservationRejection),
    DuplicateCached(ReservationEvent),
}

type TraceEntry = (u64, u64, bool, SimDecision);

fn run_room_simulation(seed: AppSimSeed) -> (RoomReservation, Vec<TraceEntry>, String) {
    let schedule = AppFaultSchedule {
        duplicate_bps: 7_500, // high duplicate probability
        drop_reply_bps: 4_000,
        min_delay_ms: 5,
        max_delay_ms: 40,
    };
    let mut sim = SeededAppSimulator::new(seed, 10_000, schedule);

    // Phase 1: Partition node 3 so its request is dropped while nodes 1 & 2 race on the same slot.
    sim.partition_node(3);
    sim.submit(
        3,
        1,
        100,
        ReservationCommand::PlaceHold {
            tenant_id: String::from("tenant-partitioned"),
            reservation_id: String::from("res-part"),
            slot_start_ms: 20_000,
            slot_end_ms: 23_000,
            expires_at_ms: 10_500,
        },
    );
    sim.submit(
        2,
        1,
        101,
        ReservationCommand::PlaceHold {
            tenant_id: String::from("tenant-alice"),
            reservation_id: String::from("res-alice"),
            slot_start_ms: 20_000,
            slot_end_ms: 23_000,
            expires_at_ms: 10_500,
        },
    );
    sim.submit(
        2,
        1,
        102,
        ReservationCommand::PlaceHold {
            tenant_id: String::from("tenant-bob"),
            reservation_id: String::from("res-bob"),
            slot_start_ms: 21_000,
            slot_end_ms: 24_000,
            expires_at_ms: 10_500,
        },
    );
    // Schedule an expiry well after the hold deadline.
    sim.schedule_at(
        10_600,
        1,
        1,
        103,
        ReservationCommand::Expire {
            reservation_id: String::from("res-alice"),
            expected_revision: 1,
            now_ms: 10_600,
        },
    );

    let mut state = RoomReservation::default();
    let mut receipts: BTreeMap<u64, ReservationEvent> = BTreeMap::new();

    let report = sim.drain_with(|delivery: &AppDelivery<ReservationCommand>| {
        if let Some(cached) = receipts.get(&delivery.command_id) {
            return SimDecision::DuplicateCached(cached.clone());
        }
        match state.decide(&delivery.payload) {
            Ok(ev) => {
                state = state.evolve(&ev);
                receipts.insert(delivery.command_id, ev.clone());
                SimDecision::Applied(ev)
            }
            Err(refusal) => SimDecision::Refused(refusal),
        }
    });

    assert!(
        report.partitioned_drops >= 1,
        "partitioned node 3 request must be blocked"
    );
    assert!(
        report.duplicates_injected >= 1,
        "seeded schedule must inject at least one duplicate delivery"
    );

    let trace: Vec<(u64, u64, bool, SimDecision)> = report
        .records
        .iter()
        .filter_map(|rec| match &rec.outcome {
            AppReplyOutcome::Delivered(d) | AppReplyOutcome::DroppedReply { actual: d } => Some((
                rec.delivery.clock_ms,
                rec.delivery.command_id,
                rec.delivery.is_duplicate,
                d.clone(),
            )),
            AppReplyOutcome::Partitioned => None,
        })
        .collect();
    let rerun = report.rerun_command("-p relega-room --test seeded_failure_sim");
    (state, trace, rerun)
}

#[test]
fn x09_seeded_room_reservation_reproduces_identical_decision_order_under_faults() {
    let seed = env::var("RELEGA_SIM_SEED")
        .ok()
        .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok())
        .map_or(AppSimSeed(0x0050_2027_0000_0009), AppSimSeed);

    let (state_a, trace_a, rerun_a) = run_room_simulation(seed);
    let (state_b, trace_b, rerun_b) = run_room_simulation(seed);

    assert_eq!(
        state_a, state_b,
        "identical seed must produce identical state"
    );
    assert_eq!(
        trace_a, trace_b,
        "identical seed must reproduce exact decision order ({rerun_a})"
    );
    assert_eq!(rerun_a, rerun_b);
    assert!(rerun_a.contains("RELEGA_SIM_SEED="));
    assert!(rerun_a.contains(&seed.to_hex()));

    // At no point can two overlapping active reservations exist!
    let active_confirmed_or_held = state_a
        .reservations
        .values()
        .filter(|r| {
            matches!(
                r.status,
                ReservationStatus::Held { .. } | ReservationStatus::Confirmed
            )
        })
        .count();
    assert!(
        active_confirmed_or_held <= 1,
        "double booking detected! rerun: {rerun_a}"
    );
}

#[test]
fn x09_negative_control_buggy_reservation_double_booking_detected_with_seed() {
    let seed = AppSimSeed(0xDEAD_BEEF_0000_0009);
    let schedule = AppFaultSchedule {
        duplicate_bps: 5_000,
        drop_reply_bps: 3_000,
        min_delay_ms: 2,
        max_delay_ms: 25,
    };
    let mut sim = SeededAppSimulator::new(seed, 5_000, schedule);
    sim.submit(
        2,
        1,
        201,
        ReservationCommand::PlaceHold {
            tenant_id: String::from("alice"),
            reservation_id: String::from("r-alice"),
            slot_start_ms: 30_000,
            slot_end_ms: 33_000,
            expires_at_ms: 9_000,
        },
    );
    sim.submit(
        3,
        1,
        202,
        ReservationCommand::PlaceHold {
            tenant_id: String::from("bob"),
            reservation_id: String::from("r-bob"),
            slot_start_ms: 31_000,
            slot_end_ms: 34_000,
            expires_at_ms: 9_000,
        },
    );

    // Negative control: buggy handler forgets to enforce `find_overlap`!
    let mut buggy_active: Vec<(String, u64, u64)> = Vec::new();
    let report = sim.drain_with(|delivery: &AppDelivery<ReservationCommand>| {
        if let ReservationCommand::PlaceHold {
            reservation_id,
            slot_start_ms,
            slot_end_ms,
            ..
        } = &delivery.payload
            && !buggy_active.iter().any(|(id, _, _)| id == reservation_id)
        {
            buggy_active.push((reservation_id.clone(), *slot_start_ms, *slot_end_ms));
            return true;
        }
        false
    });

    // Detect overlapping double booking and format diagnostic with seed + rerun command!
    let mut violation: Option<String> = None;
    for i in 0..buggy_active.len() {
        for j in (i + 1)..buggy_active.len() {
            let (id_a, s_a, e_a) = &buggy_active[i];
            let (id_b, s_b, e_b) = &buggy_active[j];
            if s_a < e_b && s_b < e_a {
                violation = Some(format!(
                    "INVARIANT VIOLATION: overlapping bookings {id_a} [{s_a},{e_a}) and {id_b} [{s_b},{e_b}); seed={}; rerun: {}",
                    report.seed.to_hex(),
                    report.rerun_command("-p relega-room --test seeded_failure_sim")
                ));
            }
        }
    }
    let diag = violation.expect("negative control MUST trigger and detect double booking");
    assert!(diag.contains("0xdeadbeef00000009"));
    assert!(diag.contains("RELEGA_SIM_SEED=0xdeadbeef00000009"));
}

#[test]
fn x12_room_crate_pulls_zero_messenger_sdks() {
    let manifest = include_str!("../Cargo.toml");
    let normal_deps_section = manifest
        .split("[dev-dependencies]")
        .next()
        .expect("manifest before dev-dependencies");
    for forbidden in [
        "relega-telegram",
        "relega-discord",
        "relega-slack",
        "relega-omni",
    ] {
        assert!(
            !normal_deps_section.contains(forbidden),
            "relega-room normal dependencies must never pull chat SDK {forbidden}"
        );
    }
}
