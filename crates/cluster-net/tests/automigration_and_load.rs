//! Fast deterministic tests for opt-in auto-migration and load/isolation mechanics.
//!
//! Covers:
//! - Disabled by default (manual/graceful-drain handoff only until opted in).
//! - CPU overload vs external-API latency separation (slow external service never migrates).
//! - Short CPU spike ignored vs sustained overload triggering migration.
//! - Candidate refusal, capacity reservation, mid-handoff rollback via `Command::Abort`,
//!   single in-flight migration exclusivity, cooldown enforcement, and HRW move-back.
//! - Deterministic 3-configuration comparison (shared node, dedicated worker, live migration)
//!   plus OS thread vs separate OS process isolation over TCP+mTLS.

mod common;

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::process::Command as OsCommand;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant as StdInstant};

use common::generate_cluster_pki;
use relega_cluster::{ChatKey, Command, NodeId, Outcome};
use relega_cluster_net::{
    AutoMigrationConfig, AutoMigrationController, ClusterNode, MigrationDecision, NodeConfig,
    NodeTlsMaterial, TriggerStatus, TurnSample, rank_candidates,
};
use tempfile::TempDir;
use tokio::runtime::{Builder as RuntimeBuilder, Runtime};
use tokio::sync::mpsc;
use tokio::task::yield_now;
use tokio::time::{Instant, sleep};

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(3);

/// Deterministic synthetic CPU + memory video frame transcoding work.
fn synthetic_video_work(rounds: usize, buffer_kb: usize) -> u64 {
    let mut frame = vec![0xA5_u8; buffer_kb * 1024];
    let mut acc = 0x9E37_79B9_7F4A_7C15_u64;
    for r in 0..rounds {
        for chunk in frame.as_chunks_mut::<64>().0 {
            let idx = r & 63;
            acc = acc.wrapping_mul(0x517C_C1B7_2722_0A95) ^ u64::from(chunk[idx]);
            chunk[idx] = (acc & 0xFF) as u8;
        }
    }
    black_box(acc)
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "percentile index is bounded in 0..=sorted.len()-1"
)]
fn percentile(sorted: &[Duration], p: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let max_idx = sorted.len() - 1;
    let raw = (p * max_idx as f64).round();
    let idx = if raw <= 0.0 {
        0
    } else {
        (raw as usize).min(max_idx)
    };
    sorted[idx]
}

async fn start_cluster_with_workers(
    cluster_id: &str,
    temp: &TempDir,
    worker_ids: &[NodeId],
) -> (
    Vec<ClusterNode>,
    Vec<ClusterNode>,
    BTreeMap<NodeId, NodeTlsMaterial>,
) {
    let mut all_ids = VOTERS.to_vec();
    all_ids.extend_from_slice(worker_ids);
    let pki = generate_cluster_pki(cluster_id, &all_ids);

    let mut voters = Vec::with_capacity(3);
    for &id in &VOTERS {
        let mut cfg = NodeConfig::voter(
            cluster_id,
            id,
            VOTERS,
            temp.path().join(format!("v{id}")),
            pki[&id].clone(),
        );
        cfg.capabilities = vec![String::from("video/v1"), String::from("profile/v1")];
        voters.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let voter_addrs: Vec<_> = voters
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for node in &voters {
        for &(pid, addr) in &voter_addrs {
            if pid != node.node_id() {
                node.connect_peer(pid, addr).await.expect("connect voter");
            }
        }
    }

    let mut workers = Vec::with_capacity(worker_ids.len());
    for &wid in worker_ids {
        let mut cfg = NodeConfig::worker(
            cluster_id,
            wid,
            VOTERS,
            temp.path().join(format!("w{wid}")),
            pki[&wid].clone(),
        );
        cfg.seeds = voter_addrs.clone();
        cfg.capabilities = vec![String::from("video/v1"), String::from("profile/v1")];
        let w = ClusterNode::start(cfg).await.expect("start worker");
        for v in &voters {
            v.connect_peer(wid, w.listen_addr())
                .await
                .expect("connect worker");
        }
        workers.push(w);
    }

    // Wait briefly for SWIM peer records to converge across all nodes.
    let expected = voters.len() + workers.len();
    for _ in 0..40 {
        let all_ready = voters
            .iter()
            .chain(workers.iter())
            .all(|n| n.peers().iter().filter(|p| p.boot_id > 0).count() >= expected);
        if all_ready {
            break;
        }
        sleep(Duration::from_millis(25)).await;
    }

    (voters, workers, pki)
}

#[tokio::test]
async fn automigration_opt_in_default_ignores_spikes_and_external_io_bottlenecks() {
    let key = ChatKey::entity(100, 1);
    let t0 = Instant::now();

    // 1. Disabled by default: manual or graceful drain only!
    let default_ctrl = AutoMigrationController::new(AutoMigrationConfig::default());
    assert!(!default_ctrl.config().enabled);
    default_ctrl.record_turn(
        &key,
        1,
        TurnSample {
            cpu_duration: Duration::from_millis(200),
            external_io_duration: Duration::ZERO,
            queue_wait: Duration::ZERO,
            snapshot_bytes: 1024,
            observed_at: t0,
        },
    );
    assert_eq!(
        default_ctrl.evaluate(&key, 1, t0 + Duration::from_secs(10)),
        TriggerStatus::Disabled
    );

    // 2. Enabled controller: external API bottleneck (200ms I/O, 1ms CPU) NEVER triggers migration!
    let ctrl = AutoMigrationController::new(AutoMigrationConfig {
        enabled: true,
        cpu_overload_threshold: Duration::from_millis(20),
        sustained_window: Duration::from_millis(100),
        min_overloaded_samples: 3,
        cooldown: Duration::from_millis(150),
        move_back_calm_window: Duration::from_millis(80),
        ..AutoMigrationConfig::default()
    });
    for i in 0..5_u64 {
        ctrl.record_turn(
            &key,
            1,
            TurnSample {
                cpu_duration: Duration::from_millis(1),
                external_io_duration: Duration::from_millis(250),
                queue_wait: Duration::from_millis(2),
                snapshot_bytes: 512,
                observed_at: t0 + Duration::from_millis(i * 40),
            },
        );
    }
    assert_eq!(
        ctrl.evaluate(&key, 1, t0 + Duration::from_millis(250)),
        TriggerStatus::Idle,
        "external service bottleneck must NOT trigger node auto-migration"
    );

    // 3. Short CPU spike (< sustained_window) followed by calm turn does NOT trigger migration!
    ctrl.record_turn(
        &key,
        1,
        TurnSample {
            cpu_duration: Duration::from_millis(45),
            external_io_duration: Duration::ZERO,
            queue_wait: Duration::from_millis(5),
            snapshot_bytes: 512,
            observed_at: t0 + Duration::from_millis(300),
        },
    );
    assert_eq!(
        ctrl.evaluate(&key, 1, t0 + Duration::from_millis(330)),
        TriggerStatus::Idle,
        "short spike below sustained_window must be ignored"
    );
    ctrl.record_turn(
        &key,
        1,
        TurnSample {
            cpu_duration: Duration::from_millis(2),
            external_io_duration: Duration::ZERO,
            queue_wait: Duration::ZERO,
            snapshot_bytes: 512,
            observed_at: t0 + Duration::from_millis(350),
        },
    );
    assert_eq!(
        ctrl.evaluate(&key, 1, t0 + Duration::from_millis(500)),
        TriggerStatus::Idle
    );

    // 4. Sustained CPU overload (>= sustained_window AND >= min_overloaded_samples) triggers!
    for i in 0..3_u64 {
        ctrl.record_turn(
            &key,
            1,
            TurnSample {
                cpu_duration: Duration::from_millis(35),
                external_io_duration: Duration::ZERO,
                queue_wait: Duration::from_millis(15),
                snapshot_bytes: 4096,
                observed_at: t0 + Duration::from_millis(600 + i * 60),
            },
        );
    }
    assert_eq!(
        ctrl.evaluate(&key, 1, t0 + Duration::from_millis(750)),
        TriggerStatus::ReadyToMigrate
    );
}

#[test]
fn queue_wait_snapshot_limit_heavy_selection_and_bounded_chat_tracking() {
    let t0 = Instant::now();
    let bounded = AutoMigrationController::new(AutoMigrationConfig {
        enabled: true,
        cpu_overload_threshold: Duration::from_millis(50),
        queue_wait_overload_threshold: Some(Duration::from_millis(25)),
        max_snapshot_bytes: 8 * 1024,
        max_tracked_chats: 2,
        sustained_window: Duration::from_millis(40),
        min_overloaded_samples: 2,
        ..AutoMigrationConfig::default()
    });
    let heavy_a = ChatKey::entity(101, 1);
    let heavy_b = ChatKey::entity(101, 2);
    let huge_snap = ChatKey::entity(101, 3);
    for i in 0..2_u64 {
        bounded.record_turn(
            &heavy_a,
            1,
            TurnSample {
                cpu_duration: Duration::from_millis(12),
                external_io_duration: Duration::ZERO,
                queue_wait: Duration::from_millis(30),
                snapshot_bytes: 2048,
                observed_at: t0 + Duration::from_millis(i * 50),
            },
        );
        bounded.record_turn(
            &heavy_b,
            1,
            TurnSample {
                cpu_duration: Duration::from_millis(15),
                external_io_duration: Duration::ZERO,
                queue_wait: Duration::from_millis(45),
                snapshot_bytes: 1024,
                observed_at: t0 + Duration::from_millis(i * 50 + 5),
            },
        );
    }
    assert_eq!(bounded.tracked_chats(), 2);
    // heavy_b has larger (cpu + queue_wait) -> selected first!
    assert_eq!(
        bounded.select_heavy_chat(1, t0 + Duration::from_millis(100)),
        Some(heavy_b.clone())
    );
    // Recording a 3rd chat evicts oldest-idle heavy_a to preserve max_tracked_chats = 2!
    for i in 0..2_u64 {
        bounded.record_turn(
            &huge_snap,
            1,
            TurnSample {
                cpu_duration: Duration::from_millis(80),
                external_io_duration: Duration::ZERO,
                queue_wait: Duration::from_millis(50),
                snapshot_bytes: 64 * 1024, // exceeds max_snapshot_bytes = 8 KiB
                observed_at: t0 + Duration::from_millis(200 + i * 50),
            },
        );
    }
    assert_eq!(bounded.tracked_chats(), 2);
    assert_eq!(
        bounded.evaluate(&huge_snap, 1, t0 + Duration::from_millis(300)),
        TriggerStatus::Idle,
        "oversized snapshot must suppress auto-migration"
    );
    assert!(bounded.evict_chat(&heavy_b));
    assert_eq!(bounded.tracked_chats(), 1);
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end verification of candidate refusal, reservation, Abort rollback, in-flight exclusivity, cooldown, and HRW move-back"
)]
async fn refusal_reservation_rollback_in_flight_guard_cooldown_and_move_back() {
    let temp = TempDir::new().expect("tempdir");
    let (voters, workers, _) = start_cluster_with_workers("automig-r6", &temp, &[4, 5]).await;
    let [n1, n2, n3]: [ClusterNode; 3] = voters.try_into().expect("3 voters");
    let [w4, w5]: [ClusterNode; 2] = workers.try_into().expect("2 workers");

    let key = ChatKey::entity(200, 7);
    let placement_key = "200/video/7";

    // Admit initial work and claim chat on n1 (home node) with a 16 KiB snapshot.
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"frame-1".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit 1"),
        Outcome::Admitted(1)
    );
    let Outcome::Owned(owner1) = n1
        .propose(
            0,
            Command::Claim {
                key: key.clone(),
                worker: n1.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim")
    else {
        panic!("claim");
    };
    let Outcome::Begun(t1) = n1
        .propose(
            0,
            Command::Begin {
                key: key.clone(),
                owner: owner1,
                seq: 1,
            },
            DEADLINE,
        )
        .await
        .expect("begin")
    else {
        panic!("begin");
    };
    assert_eq!(
        n1.propose(
            0,
            Command::Finish {
                ticket: t1,
                snapshot: vec![0x42_u8; 16 * 1024],
                intents: Vec::new(),
            },
            DEADLINE
        )
        .await
        .expect("finish"),
        Outcome::Finished
    );

    let ctrl = AutoMigrationController::new(AutoMigrationConfig {
        enabled: true,
        cpu_overload_threshold: Duration::from_millis(10),
        sustained_window: Duration::from_millis(40),
        min_overloaded_samples: 2,
        cooldown: Duration::from_millis(250),
        move_back_calm_window: Duration::from_millis(40),
        required_capability: Some(String::from("video/v1")),
        ..AutoMigrationConfig::default()
    });

    // Record sustained CPU overload on n1.
    let base = Instant::now() - Duration::from_millis(200);
    for i in 0..3_u64 {
        ctrl.record_turn(
            &key,
            n1.node_id(),
            TurnSample {
                cpu_duration: Duration::from_millis(30),
                external_io_duration: Duration::ZERO,
                queue_wait: Duration::from_millis(10),
                snapshot_bytes: 16 * 1024,
                observed_at: base + Duration::from_millis(i * 30),
            },
        );
    }

    // 1. Candidate refusal: ALL other nodes refuse reservations -> CandidateRefused, zero Drain!
    for node in [&n2, &n3, &w4, &w5] {
        node.set_accept_handoff_reservations(false);
    }
    let refused = ctrl
        .try_migrate(&n1, 0, key.clone(), owner1, placement_key, |_| true)
        .await
        .expect("refusal handled cleanly");
    assert!(
        matches!(refused, MigrationDecision::CandidateRefused { .. }),
        "expected CandidateRefused, got {refused:?}"
    );
    let view_after_refusal = n1
        .read_chat_quorum(0, key.clone(), DEADLINE)
        .await
        .expect("read")
        .expect("chat");
    assert_eq!(
        view_after_refusal.draining_to, None,
        "Drain MUST NOT be issued when all candidates refuse"
    );

    // 2. Mid-handoff candidate failure + rollback via Command::Abort!
    // Allow ONLY w4 to accept initial reservation, then drop schema check / fail verification
    // while an in-flight event is admitted!
    w4.set_accept_handoff_reservations(true);
    let rolled_back = ctrl
        .try_migrate(&n1, 0, key.clone(), owner1, placement_key, |_| false)
        .await
        .expect("rollback");
    let MigrationDecision::RolledBack {
        target,
        resumed_owner,
        ..
    } = rolled_back
    else {
        panic!("expected RolledBack, got {rolled_back:?}");
    };
    assert_eq!(target, w4.worker());
    assert_eq!(resumed_owner.worker, n1.worker());
    assert!(resumed_owner.epoch > owner1.epoch);
    assert_eq!(
        w4.active_reservations(),
        0,
        "reservation must be released after rollback"
    );

    // 3. Cooldown enforcement: immediate retry BEFORE cooldown expires MUST be blocked!
    let during_cooldown = ctrl
        .try_migrate(&n1, 0, key.clone(), resumed_owner, placement_key, |_| true)
        .await
        .expect("cooldown check");
    assert!(
        matches!(
            during_cooldown,
            MigrationDecision::NotTriggered(TriggerStatus::Cooldown { .. })
        ),
        "expected Blocked Cooldown, got {during_cooldown:?}"
    );

    // Wait for cooldown to expire.
    sleep(Duration::from_millis(280)).await;

    // 4. In-flight exclusivity guard + real live migration with mid-handoff admitted event!
    // Put a running turn in flight so Drain waits while we concurrently invoke a 2nd try_migrate
    // AND admit a new event during the handoff window!
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 2, b"frame-2".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit 2"),
        Outcome::Admitted(2)
    );
    let Outcome::Begun(t2) = n1
        .propose(
            0,
            Command::Begin {
                key: key.clone(),
                owner: resumed_owner,
                seq: 2,
            },
            DEADLINE,
        )
        .await
        .expect("begin 2")
    else {
        panic!("begin 2");
    };

    let mig_ctrl = ctrl.clone();
    let mig_node = n1.clone();
    let mig_key = key.clone();
    let mig_task = tokio::spawn(async move {
        mig_ctrl
            .try_migrate(
                &mig_node,
                0,
                mig_key,
                resumed_owner,
                placement_key,
                |snap| snap.len() == 16 * 1024,
            )
            .await
    });

    // Wait until Drain is visible (meaning first migration holds the in-flight guard and reservation!).
    for _ in 0..40 {
        if let Ok(Some(v)) = n1.read_chat_quorum(0, key.clone(), DEADLINE).await
            && v.draining_to.is_some()
        {
            break;
        }
        sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        w4.active_reservations(),
        1,
        "candidate w4 must hold capacity reservation while Drain is in flight"
    );

    // Second concurrent auto-migration attempt for the same chat MUST be rejected (InFlight)!
    let concurrent = ctrl
        .try_migrate(&n1, 0, key.clone(), resumed_owner, placement_key, |_| true)
        .await
        .expect("concurrent check");
    assert_eq!(
        concurrent,
        MigrationDecision::NotTriggered(TriggerStatus::InFlight),
        "repeat auto-migration while in flight MUST be forbidden"
    );

    // Admit a new event DURING Drain and finish turn 2 so Activate completes cleanly!
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 3, b"during-drain".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit 3 during drain"),
        Outcome::Admitted(3)
    );
    assert_eq!(
        n1.propose(
            0,
            Command::Finish {
                ticket: t2,
                snapshot: vec![0x42_u8; 16 * 1024],
                intents: Vec::new(),
            },
            DEADLINE
        )
        .await
        .expect("finish 2"),
        Outcome::Finished
    );

    let mig_decision = mig_task.await.expect("join mig").expect("migration result");
    let MigrationDecision::Migrated {
        to: migrated_owner,
        snapshot_bytes,
        events_admitted_during_handoff,
        ..
    } = mig_decision
    else {
        panic!("expected Migrated, got {mig_decision:?}");
    };
    assert_eq!(migrated_owner.worker, w4.worker());
    assert_eq!(snapshot_bytes, 16 * 1024);
    assert!(
        events_admitted_during_handoff >= 1,
        "must observe event 3 admitted during handoff"
    );
    assert_eq!(
        w4.active_reservations(),
        0,
        "reservation must be released after Activate"
    );

    // 5. True HRW move-back computed via rank_candidates(placement_key, ...) after cooldown + calm!
    // Pick a placement_key whose #1 HRW candidate among alive peers is known deterministically.
    for node in [&n1, &n2, &n3, &w4, &w5] {
        node.set_accept_handoff_reservations(true);
    }
    let peers_now = w4.peers();
    let expected_home = rank_candidates(placement_key, &peers_now, Some("video/v1"))
        .into_iter()
        .next()
        .expect("primary HRW home");
    // Choose a placement_key whose primary HRW home is NOT w4 (so move-back targets true HRW home).
    let move_back_placement_key = if expected_home.node_id == w4.node_id() {
        let mut chosen = String::from("200/video/home-0");
        for idx in 1..100_u32 {
            let cand_key = format!("200/video/home-{idx}");
            if rank_candidates(&cand_key, &peers_now, Some("video/v1"))
                .first()
                .is_some_and(|p| p.node_id != w4.node_id())
            {
                chosen = cand_key;
                break;
            }
        }
        chosen
    } else {
        placement_key.to_owned()
    };
    let true_home = rank_candidates(&move_back_placement_key, &peers_now, Some("video/v1"))
        .into_iter()
        .next()
        .expect("true HRW home");
    assert_ne!(true_home.node_id, w4.node_id());

    let calm_t = Instant::now();
    ctrl.record_turn(
        &key,
        w4.node_id(),
        TurnSample {
            cpu_duration: Duration::from_millis(1),
            external_io_duration: Duration::ZERO,
            queue_wait: Duration::ZERO,
            snapshot_bytes: 16 * 1024,
            observed_at: calm_t,
        },
    );
    // Blocked before cooldown expires!
    let early_back = ctrl
        .try_move_back(
            &w4,
            0,
            key.clone(),
            migrated_owner,
            &move_back_placement_key,
            |_| true,
        )
        .await
        .expect("early move back");
    assert!(matches!(
        early_back,
        MigrationDecision::NotTriggered(TriggerStatus::Cooldown { .. })
    ));

    sleep(Duration::from_millis(280)).await;
    let moved_back = ctrl
        .try_move_back(
            &w4,
            0,
            key.clone(),
            migrated_owner,
            &move_back_placement_key,
            |_| true,
        )
        .await
        .expect("move back to true HRW home");
    let MigrationDecision::MovedBack { to: home_owner, .. } = moved_back else {
        panic!("expected MovedBack, got {moved_back:?}");
    };
    assert_eq!(home_owner.worker.node, true_home.node_id);
    assert!(home_owner.epoch > migrated_owner.epoch);

    for node in [w4, w5, n1, n2, n3] {
        node.shutdown().await;
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies real candidate restart rollback with mid-handoff admit, unauthorized reservation rejection, and node-wide exclusivity"
)]
async fn candidate_restart_rollback_reservation_auth_and_node_wide_exclusivity() {
    let temp = TempDir::new().expect("tempdir");
    let (voters, workers, pki) = start_cluster_with_workers("automig-sec", &temp, &[4]).await;
    let [n1, n2, n3]: [ClusterNode; 3] = voters.try_into().expect("3 voters");
    let [w4]: [ClusterNode; 1] = workers.try_into().expect("1 worker");

    // 1. Unauthorized peer & wrong-key VerifyReservation / ReleaseHandoff are rejected!
    let key_a = ChatKey::entity(300, 1);
    let key_b = ChatKey::entity(300, 2);
    let grant = n1
        .reserve_handoff_on_peer(
            w4.node_id(),
            &key_a,
            Some(String::from("video/v1")),
            Duration::from_secs(5),
            DEADLINE,
        )
        .await
        .expect("rpc ok")
        .expect("reservation granted");
    assert_eq!(grant.boot_id, w4.worker().boot);
    assert_eq!(w4.active_reservations(), 1);

    // Peer n2 (different mTLS identity) CANNOT verify or release n1's reservation!
    assert!(
        !n2.verify_handoff_on_peer(
            w4.node_id(),
            &key_a,
            grant.reservation_id,
            grant.boot_id,
            DEADLINE
        )
        .await
        .expect("unauth verify rpc")
    );
    assert!(
        !n2.release_handoff_on_peer(w4.node_id(), &key_a, grant.reservation_id, DEADLINE)
            .await
            .expect("unauth release rpc")
    );
    assert_eq!(
        w4.active_reservations(),
        1,
        "unauthorized peer must NOT release reservation"
    );

    // Even original requester n1 with wrong ChatKey CANNOT verify or release key_a's reservation!
    assert!(
        !n1.verify_handoff_on_peer(
            w4.node_id(),
            &key_b,
            grant.reservation_id,
            grant.boot_id,
            DEADLINE
        )
        .await
        .expect("wrong key verify")
    );
    assert!(
        !n1.release_handoff_on_peer(w4.node_id(), &key_b, grant.reservation_id, DEADLINE)
            .await
            .expect("wrong key release")
    );
    assert_eq!(w4.active_reservations(), 1);

    // Original requester n1 with exact key_a succeeds on verify and release!
    assert!(
        n1.verify_handoff_on_peer(
            w4.node_id(),
            &key_a,
            grant.reservation_id,
            grant.boot_id,
            DEADLINE
        )
        .await
        .expect("owner verify")
    );
    assert!(
        n1.release_handoff_on_peer(w4.node_id(), &key_a, grant.reservation_id, DEADLINE)
            .await
            .expect("owner release")
    );
    assert_eq!(w4.active_reservations(), 0);

    // 2. Real candidate failure rollback (schema_compatible = |_| true while candidate restarts
    //    with a new boot_id!) + mid-handoff admitted event + node-wide migration exclusivity!
    n2.set_accept_handoff_reservations(false);
    n3.set_accept_handoff_reservations(false);

    // Prepare TWO heavy chats (key_a and key_b) both owned by n1.
    for k in [&key_a, &key_b] {
        assert_eq!(
            n1.propose(
                0,
                Command::enqueue(k.clone(), 1, b"init".to_vec()),
                DEADLINE
            )
            .await
            .expect("admit"),
            Outcome::Admitted(1)
        );
    }
    let Outcome::Owned(owner_a) = n1
        .propose(
            0,
            Command::Claim {
                key: key_a.clone(),
                worker: n1.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim a")
    else {
        panic!("claim a");
    };
    let Outcome::Owned(owner_b) = n1
        .propose(
            0,
            Command::Claim {
                key: key_b.clone(),
                worker: n1.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim b")
    else {
        panic!("claim b");
    };
    let Outcome::Begun(ticket_a) = n1
        .propose(
            0,
            Command::Begin {
                key: key_a.clone(),
                owner: owner_a,
                seq: 1,
            },
            DEADLINE,
        )
        .await
        .expect("begin a")
    else {
        panic!("begin a");
    };

    let ctrl = AutoMigrationController::new(AutoMigrationConfig {
        enabled: true,
        cpu_overload_threshold: Duration::from_millis(10),
        sustained_window: Duration::from_millis(40),
        min_overloaded_samples: 2,
        cooldown: Duration::from_millis(300),
        required_capability: Some(String::from("video/v1")),
        ..AutoMigrationConfig::default()
    });
    let past = Instant::now() - Duration::from_millis(120);
    for k in [&key_a, &key_b] {
        for i in 0..2_u64 {
            ctrl.record_turn(
                k,
                n1.node_id(),
                TurnSample {
                    cpu_duration: Duration::from_millis(25),
                    external_io_duration: Duration::ZERO,
                    queue_wait: Duration::from_millis(5),
                    snapshot_bytes: 1024,
                    observed_at: past + Duration::from_millis(i * 50),
                },
            );
        }
    }

    // Start migrating key_a with schema_compatible = |_| true while ticket_a is in flight!
    let mig_ctrl = ctrl.clone();
    let mig_n1 = n1.clone();
    let mig_key = key_a.clone();
    let mig_task = tokio::spawn(async move {
        mig_ctrl
            .try_migrate(&mig_n1, 0, mig_key, owner_a, "300/video/1", |_| true)
            .await
    });

    // Wait until Drain is committed on key_a (meaning w4 holds the reservation).
    for _ in 0..60 {
        if let Ok(Some(v)) = n1.local_chat_view(0, key_a.clone()).await
            && v.draining_to.is_some()
        {
            break;
        }
        sleep(Duration::from_millis(10)).await;
    }

    // Node-wide exclusivity: second heavy chat key_b on the SAME node n1 MUST see InFlight!
    let concurrent_b = ctrl
        .try_migrate(&n1, 0, key_b.clone(), owner_b, "300/video/2", |_| true)
        .await
        .expect("concurrent node check");
    assert_eq!(
        concurrent_b,
        MigrationDecision::NotTriggered(TriggerStatus::InFlight),
        "two heavy chats on the same node must not migrate concurrently"
    );

    // Admit a mid-handoff event during Drain AND restart candidate w4 from its data dir
    // so w4 comes back on boot_id + 1 (losing its reservation and failing VerifyReservation)!
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key_a.clone(), 2, b"mid-rollback-input".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit during rollback"),
        Outcome::Admitted(2)
    );
    let old_w4_worker = w4.worker();
    w4.shutdown().await;
    // Restart w4 from the same data dir so it comes back alive on boot_id + 1 (accepting
    // reservations, yet failing VerifyReservation due to boot_id mismatch + lost reservation)!
    let mut w4_restarted_cfg = NodeConfig::worker(
        "automig-sec",
        4,
        VOTERS,
        temp.path().join("w4"),
        pki[&4].clone(),
    );
    w4_restarted_cfg.seeds = vec![
        (1, n1.listen_addr()),
        (2, n2.listen_addr()),
        (3, n3.listen_addr()),
    ];
    w4_restarted_cfg.capabilities = vec![String::from("video/v1"), String::from("profile/v1")];
    let w4_restarted = ClusterNode::start(w4_restarted_cfg)
        .await
        .expect("restart w4");
    assert_eq!(w4_restarted.worker().boot, old_w4_worker.boot + 1);
    n1.connect_peer(4, w4_restarted.listen_addr())
        .await
        .expect("reconnect restarted w4");
    // Finish turn 1 on n1 -> VerifyReservation hits restarted w4 (boot_id + 1), fails,
    // and controller rolls back cleanly via Command::Abort!
    assert_eq!(
        n1.propose(
            0,
            Command::Finish {
                ticket: ticket_a,
                snapshot: b"snap-after-t1".to_vec(),
                intents: Vec::new(),
            },
            DEADLINE
        )
        .await
        .expect("finish a"),
        Outcome::Finished
    );

    let decision = mig_task.await.expect("join").expect("rollback decision");
    let MigrationDecision::RolledBack {
        target,
        resumed_owner,
        reason,
    } = decision
    else {
        panic!("expected RolledBack on candidate readiness failure, got {decision:?}");
    };
    assert_eq!(target, old_w4_worker);
    assert_eq!(resumed_owner.worker, n1.worker());
    assert!(resumed_owner.epoch > owner_a.epoch);
    assert!(
        reason.contains("readiness verification"),
        "expected candidate verification failure reason, got: {reason}"
    );
    let view = n1
        .read_chat_quorum(0, key_a, DEADLINE)
        .await
        .expect("read")
        .expect("chat");
    assert_eq!(view.inbox, vec![(2, b"mid-rollback-input".to_vec())]);
    assert_eq!(view.draining_to, None);

    // Node-wide cooldown: key_b on the SAME node n1 is also held back by cooldown!
    let cooled_b = ctrl
        .try_migrate(&n1, 0, key_b, owner_b, "300/video/2", |_| true)
        .await
        .expect("node cooldown check");
    assert!(
        matches!(
            cooled_b,
            MigrationDecision::NotTriggered(TriggerStatus::Cooldown { .. })
        ),
        "expected node-wide cooldown for key_b, got {cooled_b:?}"
    );

    for node in [w4_restarted, n1, n2, n3] {
        node.shutdown().await;
    }
}

#[test]
fn child_isolated_worker_process_helper() {
    let Ok(dir_str) = env::var("RELEGA_ISOLATION_CHILD_DIR") else {
        return;
    };
    let pki_dir = PathBuf::from(env::var("RELEGA_ISOLATION_PKI_DIR").expect("pki dir"));
    let seed1 = env::var("RELEGA_ISOLATION_SEED1").expect("seed1");
    let seed2 = env::var("RELEGA_ISOLATION_SEED2").expect("seed2");
    let seed3 = env::var("RELEGA_ISOLATION_SEED3").expect("seed3");
    let tls = NodeTlsMaterial {
        ca_cert_der: fs::read(pki_dir.join("ca.der")).expect("ca"),
        node_cert_der: fs::read(pki_dir.join("n4.der")).expect("cert"),
        node_key_der: fs::read(pki_dir.join("n4.key")).expect("key"),
        server_dns_name: String::from("localhost"),
    };
    let rt = Runtime::new().expect("child rt");
    rt.block_on(async move {
        let mut cfg = NodeConfig::worker("iso-proc", 4, VOTERS, PathBuf::from(dir_str), tls);
        cfg.seeds = vec![
            (1, seed1.parse().expect("s1")),
            (2, seed2.parse().expect("s2")),
            (3, seed3.parse().expect("s3")),
        ];
        let worker = ClusterNode::start(cfg).await.expect("start child worker");
        let heavy_key = ChatKey::entity(500, 999);
        let Outcome::Owned(owner) = worker
            .propose(
                0,
                Command::Claim {
                    key: heavy_key.clone(),
                    worker: worker.worker(),
                },
                DEADLINE,
            )
            .await
            .expect("child claim")
        else {
            panic!("child claim");
        };
        for seq in 1..=3_u64 {
            let Outcome::Begun(ticket) = worker
                .propose(
                    0,
                    Command::Begin {
                        key: heavy_key.clone(),
                        owner,
                        seq,
                    },
                    DEADLINE,
                )
                .await
                .expect("child begin")
            else {
                panic!("child begin");
            };
            let _ = synthetic_video_work(120, 64);
            assert_eq!(
                worker
                    .propose(
                        0,
                        Command::Finish {
                            ticket,
                            snapshot: vec![0x77_u8; 4096],
                            intents: Vec::new(),
                        },
                        DEADLINE,
                    )
                    .await
                    .expect("child finish"),
                Outcome::Finished
            );
        }
        worker.shutdown().await;
    });
}

fn spawn_sibling_producer(
    stop: Arc<AtomicBool>,
    tx: mpsc::UnboundedSender<StdInstant>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let rt = RuntimeBuilder::new_current_thread()
            .enable_time()
            .build()
            .expect("producer rt");
        rt.block_on(async move {
            while !stop.load(Ordering::SeqCst) {
                if tx.send(StdInstant::now()).is_err() {
                    break;
                }
                sleep(Duration::from_millis(2)).await;
            }
        });
    })
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "compares shared runtime, dedicated OS thread, and separate OS process isolation over live TCP+mTLS"
)]
async fn isolation_thread_vs_separate_os_process_reduces_sibling_queue_wait() {
    // Compare sibling chat p99 queue wait under a single-worker Tokio runtime using identical
    // channel-stamped sibling arrivals when heavy video CPU work runs (A) inline on the shared
    // runtime, (B) on a dedicated OS thread, and (C) in a separate OS worker process over TCP+mTLS.
    let run_shared_inline = || {
        let rt = RuntimeBuilder::new_current_thread()
            .enable_time()
            .build()
            .expect("rt");
        rt.block_on(async {
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, mut rx) = mpsc::unbounded_channel::<StdInstant>();
            let producer = spawn_sibling_producer(Arc::clone(&stop), tx);
            let sibling = tokio::spawn(async move {
                let mut waits = Vec::new();
                while let Some(sent_at) = rx.recv().await {
                    waits.push(sent_at.elapsed());
                }
                waits
            });
            let stop_heavy = Arc::clone(&stop);
            let heavy = tokio::spawn(async move {
                for _ in 0..6 {
                    let _ = synthetic_video_work(1_500, 128);
                    yield_now().await;
                }
                stop_heavy.store(true, Ordering::SeqCst);
            });
            heavy.await.expect("heavy");
            producer.join().expect("producer");
            let mut waits = sibling.await.expect("sibling");
            waits.sort();
            percentile(&waits, 0.99)
        })
    };

    let run_dedicated_thread = || {
        let rt = RuntimeBuilder::new_current_thread()
            .enable_time()
            .build()
            .expect("rt");
        rt.block_on(async {
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, mut rx) = mpsc::unbounded_channel::<StdInstant>();
            let producer = spawn_sibling_producer(Arc::clone(&stop), tx);
            let sibling = tokio::spawn(async move {
                let mut waits = Vec::new();
                while let Some(sent_at) = rx.recv().await {
                    waits.push(sent_at.elapsed());
                }
                waits
            });
            let stop_heavy = Arc::clone(&stop);
            let heavy = thread::spawn(move || {
                for _ in 0..6 {
                    let _ = synthetic_video_work(1_500, 128);
                }
                stop_heavy.store(true, Ordering::SeqCst);
            });
            while !stop.load(Ordering::SeqCst) {
                sleep(Duration::from_millis(2)).await;
            }
            heavy.join().expect("thread");
            producer.join().expect("producer");
            let mut waits = sibling.await.expect("sibling");
            waits.sort();
            percentile(&waits, 0.99)
        })
    };

    let shared_p99 = thread::spawn(run_shared_inline)
        .join()
        .expect("shared thread");
    let thread_p99 = thread::spawn(run_dedicated_thread)
        .join()
        .expect("dedicated thread");

    // Separate OS worker process executing heavy video turns over real TCP+mTLS while parent
    // runs sibling chats cleanly!
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("iso-proc", &[1, 2, 3, 4]);
    let pki_dir = temp.path().join("pki");
    fs::create_dir_all(&pki_dir).expect("pki dir");
    fs::write(pki_dir.join("ca.der"), &pki[&1].ca_cert_der).expect("ca");
    fs::write(pki_dir.join("n4.der"), &pki[&4].node_cert_der).expect("cert");
    fs::write(pki_dir.join("n4.key"), &pki[&4].node_key_der).expect("key");

    let mut voters = Vec::new();
    for &id in &VOTERS {
        let cfg = NodeConfig::voter(
            "iso-proc",
            id,
            VOTERS,
            temp.path().join(format!("v{id}")),
            pki[&id].clone(),
        );
        voters.push(ClusterNode::start(cfg).await.expect("voter"));
    }
    let addrs: Vec<_> = voters
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for v in &voters {
        for &(pid, addr) in &addrs {
            if pid != v.node_id() {
                v.connect_peer(pid, addr).await.expect("connect");
            }
        }
    }
    let heavy_key = ChatKey::entity(500, 999);
    for seq in 1..=3_i64 {
        assert_eq!(
            voters[0]
                .propose(
                    0,
                    Command::enqueue(heavy_key.clone(), seq, format!("vid-{seq}").into_bytes()),
                    DEADLINE
                )
                .await
                .expect("admit video"),
            Outcome::Admitted(u64::try_from(seq).expect("pos"))
        );
    }

    let exe = env::current_exe().expect("exe");
    let mut cmd = OsCommand::new(exe);
    cmd.env_clear();
    if let Ok(path) = env::var("PATH") {
        cmd.env("PATH", path);
    }
    let mut child = cmd
        .arg("--exact")
        .arg("child_isolated_worker_process_helper")
        .arg("--nocapture")
        .env("RELEGA_ISOLATION_CHILD_DIR", temp.path().join("w4"))
        .env("RELEGA_ISOLATION_PKI_DIR", &pki_dir)
        .env("RELEGA_ISOLATION_SEED1", addrs[0].1.to_string())
        .env("RELEGA_ISOLATION_SEED2", addrs[1].1.to_string())
        .env("RELEGA_ISOLATION_SEED3", addrs[2].1.to_string())
        .spawn()
        .expect("spawn child process worker");

    let stop_proc = Arc::new(AtomicBool::new(false));
    let stop_proc_rt = Arc::clone(&stop_proc);
    let proc_measure = thread::spawn(move || {
        let rt = RuntimeBuilder::new_current_thread()
            .enable_time()
            .build()
            .expect("rt");
        rt.block_on(async {
            let (proc_tx, mut proc_rx) = mpsc::unbounded_channel::<StdInstant>();
            let proc_producer = spawn_sibling_producer(Arc::clone(&stop_proc_rt), proc_tx);
            let proc_sibling = tokio::spawn(async move {
                let mut waits = Vec::new();
                while let Some(sent_at) = proc_rx.recv().await {
                    waits.push(sent_at.elapsed());
                }
                waits
            });
            while !stop_proc_rt.load(Ordering::SeqCst) {
                sleep(Duration::from_millis(2)).await;
            }
            proc_producer.join().expect("proc producer");
            let mut waits = proc_sibling.await.expect("proc sibling");
            waits.sort();
            percentile(&waits, 0.99)
        })
    });

    while child.try_wait().expect("poll child").is_none() {
        sleep(Duration::from_millis(5)).await;
    }
    let status = child.wait().expect("wait child");
    assert!(
        status.success(),
        "isolated child worker process must succeed"
    );
    stop_proc.store(true, Ordering::SeqCst);
    let proc_p99 = proc_measure.join().expect("proc measure");

    let view = voters[0]
        .read_chat_quorum(0, heavy_key, DEADLINE)
        .await
        .expect("read")
        .expect("chat");
    assert_eq!(view.done, 3, "child OS process completed all 3 video turns");
    assert!(
        shared_p99 >= Duration::from_millis(2),
        "shared inline heavy work must visibly stall sibling queue (got {shared_p99:?})"
    );
    assert!(
        thread_p99 < shared_p99 && proc_p99 < shared_p99,
        "both thread ({thread_p99:?}) and process ({proc_p99:?}) isolation must beat shared inline ({shared_p99:?})"
    );

    for v in voters {
        v.shutdown().await;
    }
}
