//! Phase 0 / Phase 1 P0 safety regression tests for `relega-cluster`.
//!
//! Each test pins one concrete consensus, linearizability, WAL replay, liveness-probe,
//! or exhaustion defect discovered during the v0.3.0 audit.

use relega_cluster::sim::Network;
use relega_cluster::{
    Action, Ballot, ChatKey, Command, Durable, Event, ExhaustedPolicy, IntentState, Machine,
    Outcome, ProposalId, ReadId, Rejection, Replica, ReplicaConfig, VoterConfig, WalDelta, Worker,
};

const VOTERS: [u64; 3] = [1, 2, 3];

#[test]
fn batch_must_not_bypass_joint_consensus_reconfiguration() {
    let mut net = Network::for_entities(VOTERS, 8, 2);
    net.add_joining_node(0, 4, VOTERS);

    // Attempting to bundle ReconfigureJoint + ReconfigureFinalize in a single Batch
    // would skip the dual-majority Joint quorum completely and enable split-brain.
    let illegal_batch = Command::Batch(vec![
        Command::ReconfigureJoint {
            new_voters: vec![2, 3, 4],
        },
        Command::ReconfigureFinalize,
    ]);
    net.propose(0, 1, illegal_batch);
    assert!(net.run(128));

    let cfg = net.replica(0, 1).expect("v1").config();
    assert_eq!(
        cfg,
        &VoterConfig::Single(vec![1, 2, 3]),
        "Batch must never execute ReconfigureJoint/ReconfigureFinalize"
    );
}

#[test]
fn batch_must_not_bypass_two_member_liveness_probes_for_recover() {
    let mut net = Network::for_entities(VOTERS, 8, 2);
    let key = ChatKey::entity(1, 1);
    net.propose(
        0,
        1,
        Command::Claim {
            key: key.clone(),
            worker: Worker { node: 1, boot: 1 },
        },
    );
    assert!(net.run(128));
    let owner = net
        .replica(0, 1)
        .expect("v1")
        .machine()
        .chat(&key)
        .expect("chat")
        .owner
        .expect("owner");

    // Node 1 is completely alive and healthy; wrapping Recover inside Batch must NOT
    // bypass liveness probes and fence a healthy live owner!
    net.propose(
        0,
        2,
        Command::Batch(vec![Command::Recover {
            key: key.clone(),
            owner,
            to: Worker { node: 2, boot: 1 },
            done: 0,
        }]),
    );
    assert!(net.run(128));

    let after = net
        .replica(0, 1)
        .expect("v1")
        .machine()
        .chat(&key)
        .expect("chat")
        .owner
        .expect("owner");
    assert_eq!(
        after, owner,
        "Batch must never bypass Recover liveness probes against a live owner"
    );
}

#[test]
fn lagging_voter_must_not_complete_new_proposal_on_historical_learn() {
    let mut net = Network::for_entities(VOTERS, 8, 2);
    let key = ChatKey::entity(2, 1);
    let w1 = Worker { node: 1, boot: 1 };
    let w2 = Worker { node: 2, boot: 1 };

    // Isolate voter 3 so it lags at slot 0.
    net.isolate(3);
    net.propose(
        0,
        1,
        Command::Claim {
            key: key.clone(),
            worker: w1,
        },
    );
    assert!(net.run(128));
    // Crash node 1 and recover ownership to w2 on {2, 3}? Use node 1 crash + wait?
    // Even simpler: use explicit Drain + Activate (1 -> 2) while voter 3 is isolated!
    let o1 = net
        .replica(0, 1)
        .expect("v1")
        .machine()
        .chat(&key)
        .expect("chat")
        .owner
        .expect("owner");
    net.propose(
        0,
        1,
        Command::Drain {
            key: key.clone(),
            owner: o1,
            to: w2,
        },
    );
    assert!(net.run(128));
    net.propose(
        0,
        1,
        Command::Activate {
            key: key.clone(),
            owner: o1,
            to: w2,
            done: 0,
        },
    );
    assert!(net.run(128));
    let _ = net.take_observations();

    // Now heal voter 3 (still at slot 0!) and submit a BRAND NEW Claim(key, w1) on voter 3.
    // Linearizable outcome MUST be Rejected(Stale) at slot >= 4, NEVER the historical
    // slot 1 Owned(w1, epoch=1)!
    net.heal();
    net.propose(
        0,
        3,
        Command::Claim {
            key: key.clone(),
            worker: w1,
        },
    );
    assert!(net.run(256));

    let local_outcomes: Vec<(u64, Outcome)> = net
        .take_observations()
        .into_iter()
        .filter_map(|(_, worker, action)| match action {
            Action::Applied {
                slot,
                outcome,
                local: true,
                ..
            } if worker.node == 3 => Some((slot, outcome)),
            _ => None,
        })
        .collect();

    assert_eq!(
        local_outcomes.len(),
        1,
        "voter 3 must emit exactly one local completion"
    );
    assert!(
        local_outcomes[0].0 >= 4,
        "voter 3 falsely completed on historical slot {} instead of slot >= 4",
        local_outcomes[0].0
    );
    assert_eq!(
        local_outcomes[0].1,
        Outcome::Rejected(Rejection::Stale),
        "new Claim after handoff must return Stale, not historical Owned(w1, epoch=1)"
    );
}

#[test]
fn apply_delta_replace_image_must_not_regress_newer_snapshot_or_ballot() {
    let mut newer = Durable::for_entities(1, VOTERS, 8, 2);
    newer.apply_delta(WalDelta::ReserveBallot {
        slot: 1,
        counter: 10,
        promised: Ballot {
            counter: 10,
            node: 1,
        },
    });
    newer.apply_delta(WalDelta::Commit {
        slot: 1,
        proposal_id: ProposalId::new(Worker { node: 1, boot: 1 }, 1),
        command: Command::Barrier,
    });
    newer.apply_delta(WalDelta::Commit {
        slot: 2,
        proposal_id: ProposalId::new(Worker { node: 1, boot: 1 }, 2),
        command: Command::Barrier,
    });
    let mut rep = Replica::open(Worker { node: 1, boot: 1 }, newer.clone());
    let mut compacted = None;
    for act in rep.step(Event::Compact(2)) {
        if let Action::Persist {
            delta: WalDelta::ReplaceImage(img),
            ..
        } = act
        {
            compacted = Some(img);
        }
    }
    let mut newest = compacted.expect("compacted image at base_slot 2");
    assert_eq!(newest.base_slot(), 2);
    assert_eq!(newest.counter(), 10);

    // Simulate stale WAL replay containing an older ReplaceImage from base_slot 0, counter 1.
    let mut older = Durable::for_entities(1, VOTERS, 8, 2);
    older.apply_delta(WalDelta::ReserveBallot {
        slot: 1,
        counter: 1,
        promised: Ballot {
            counter: 1,
            node: 1,
        },
    });
    newest.apply_delta(WalDelta::ReplaceImage(older));

    assert!(
        newest.base_slot() >= 2,
        "stale ReplaceImage regressed base_slot from 2 to {}",
        newest.base_slot()
    );
    assert!(
        newest.counter() >= 10,
        "stale ReplaceImage regressed counter from 10 to {}",
        newest.counter()
    );
    assert!(
        newest.promised()
            >= Some(Ballot {
                counter: 10,
                node: 1
            }),
        "stale ReplaceImage regressed promised ballot"
    );
}

fn decide_on(net: &mut Network, via: u64, command: Command) -> Outcome {
    net.propose(0, via, command);
    assert!(net.run(512), "proposal did not settle via node {via}");
    net.take_observations()
        .into_iter()
        .find_map(|(_, worker, action)| match action {
            Action::Applied {
                local: true,
                outcome,
                ..
            } if worker.node == via => Some(outcome),
            _ => None,
        })
        .expect("local committed outcome")
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end test covering Pause, ResetAttempts, DeadLetterHead, ReplayDeadLetter, and AutoDeadLetter"
)]
fn exhausted_head_can_be_unblocked_via_dead_letter_reset_and_auto_policy() {
    let mut net = Network::for_entities(VOTERS, 8, 2);
    let key = ChatKey::entity(10, 1);
    let w1 = Worker { node: 1, boot: 1 };

    assert_eq!(
        decide_on(
            &mut net,
            1,
            Command::enqueue(key.clone(), 1, b"poison".to_vec())
        ),
        Outcome::Admitted(1)
    );
    assert_eq!(
        decide_on(
            &mut net,
            1,
            Command::enqueue(key.clone(), 2, b"good".to_vec())
        ),
        Outcome::Admitted(2)
    );
    let Outcome::Owned(mut owner) = decide_on(
        &mut net,
        1,
        Command::Claim {
            key: key.clone(),
            worker: w1,
        },
    ) else {
        panic!("expected Owned");
    };

    // Fail twice -> reaches max_attempts = 2 -> Exhausted.
    for _ in 0..2 {
        let Outcome::Begun(t) = decide_on(
            &mut net,
            1,
            Command::Begin {
                key: key.clone(),
                owner,
                seq: 1,
            },
        ) else {
            panic!("expected Begun");
        };
        let Outcome::Owned(next_owner) = decide_on(
            &mut net,
            1,
            Command::Fail {
                ticket: t,
                reason: b"boom".to_vec(),
            },
        ) else {
            panic!("expected Owned after Fail");
        };
        owner = next_owner;
    }
    assert_eq!(
        decide_on(
            &mut net,
            1,
            Command::Begin {
                key: key.clone(),
                owner,
                seq: 1,
            }
        ),
        Outcome::Rejected(Rejection::Exhausted)
    );

    // Operator resets attempts -> Begin succeeds again.
    assert_eq!(
        decide_on(
            &mut net,
            1,
            Command::ResetAttempts {
                key: key.clone(),
                owner,
                seq: 1,
                operator: "ops-1".to_string(),
            }
        ),
        Outcome::AttemptsReset
    );
    let Outcome::Begun(t3) = decide_on(
        &mut net,
        1,
        Command::Begin {
            key: key.clone(),
            owner,
            seq: 1,
        },
    ) else {
        panic!("expected Begun after ResetAttempts");
    };
    let Outcome::Owned(next_owner) = decide_on(
        &mut net,
        1,
        Command::Fail {
            ticket: t3,
            reason: b"boom-again".to_vec(),
        },
    ) else {
        panic!("expected Owned after Fail");
    };
    owner = next_owner;

    // Dead-letter head unblocks seq 2 immediately and retains audit record.
    let Outcome::DeadLettered { id: dl_id } = decide_on(
        &mut net,
        1,
        Command::DeadLetterHead {
            key: key.clone(),
            owner,
            seq: 1,
            reason: b"poison payload".to_vec(),
            operator: "ops-1".to_string(),
        },
    ) else {
        panic!("expected DeadLettered");
    };
    let chat = net
        .replica(0, 1)
        .expect("v1")
        .machine()
        .chat(&key)
        .expect("chat");
    assert_eq!(chat.done, 1);
    assert_eq!(chat.dead_letters.len(), 1);
    assert_eq!(chat.dead_letters[0].id, dl_id);

    // ReplayDeadLetter re-enqueues the poison message at the back of the inbox.
    let Outcome::DeadLetterReplayed(replayed_seq) = decide_on(
        &mut net,
        1,
        Command::ReplayDeadLetter {
            key: key.clone(),
            owner,
            dead_letter_id: dl_id,
        },
    ) else {
        panic!("expected DeadLetterReplayed on ReplayDeadLetter");
    };
    assert_eq!(replayed_seq, 3);

    // AutoDeadLetter policy automatically moves exhausted head into dead_letters on final Fail.
    let auto_disk = Durable::for_entities(1, VOTERS, 8, 1)
        .with_exhausted_policy(ExhaustedPolicy::AutoDeadLetter);
    assert_eq!(
        auto_disk.exhausted_policy(),
        ExhaustedPolicy::AutoDeadLetter
    );
    let mut auto_machine = Machine::for_entities_with_voters(8, 1, VOTERS)
        .with_exhausted_policy(ExhaustedPolicy::AutoDeadLetter);
    auto_machine.apply(&Command::enqueue(key.clone(), 1, b"bad".to_vec()));
    let Outcome::Owned(o) = auto_machine.apply(&Command::Claim {
        key: key.clone(),
        worker: w1,
    }) else {
        panic!("claim");
    };
    let Outcome::Begun(t) = auto_machine.apply(&Command::Begin {
        key: key.clone(),
        owner: o,
        seq: 1,
    }) else {
        panic!("begin");
    };
    assert!(matches!(
        auto_machine.apply(&Command::Fail {
            ticket: t,
            reason: b"fatal".to_vec(),
        }),
        Outcome::DeadLettered { .. }
    ));
    assert_eq!(auto_machine.chat(&key).expect("chat").done, 1);
    assert_eq!(auto_machine.chat(&key).expect("chat").dead_letters.len(), 1);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end replicated delivery claim, rejection release, cross-node Unknown failover, and reconciliation test"
)]
fn replicated_delivery_claims_prevent_cross_node_duplicate_and_allow_rejected_retry() {
    let mut net = Network::for_entities(VOTERS, 8, 3);
    let key = ChatKey::entity(11, 1);
    let w1 = Worker { node: 1, boot: 1 };
    let w2 = Worker { node: 2, boot: 1 };

    assert_eq!(
        decide_on(
            &mut net,
            1,
            Command::enqueue(key.clone(), 1, b"pay".to_vec())
        ),
        Outcome::Admitted(1)
    );
    let Outcome::Owned(o1) = decide_on(
        &mut net,
        1,
        Command::Claim {
            key: key.clone(),
            worker: w1,
        },
    ) else {
        panic!("claim");
    };
    let Outcome::Begun(t1) = decide_on(
        &mut net,
        1,
        Command::Begin {
            key: key.clone(),
            owner: o1,
            seq: 1,
        },
    ) else {
        panic!("begin");
    };
    assert_eq!(
        decide_on(
            &mut net,
            1,
            Command::Finish {
                ticket: t1,
                snapshot: b"s1".to_vec(),
                intents: vec![b"charge-100".to_vec()],
            }
        ),
        Outcome::Finished
    );

    // 1. Node 1 claims intent before HTTP call; HTTP 429 Rejected releases claim cleanly.
    assert_eq!(
        decide_on(
            &mut net,
            1,
            Command::ClaimIntent {
                key: key.clone(),
                owner: o1,
                seq: 1,
                index: 0,
            }
        ),
        Outcome::IntentClaimed
    );
    assert_eq!(
        decide_on(
            &mut net,
            1,
            Command::ReleaseIntentClaim {
                key: key.clone(),
                owner: o1,
                seq: 1,
                index: 0,
                reason: "http 429".to_string(),
            }
        ),
        Outcome::IntentReleased
    );
    assert_eq!(
        net.replica(0, 1)
            .expect("v1")
            .machine()
            .chat(&key)
            .expect("c")
            .outbox[0]
            .state,
        IntentState::Pending
    );

    // 2. Node 1 re-claims intent, then crashes / hands off to Node 2 BEFORE Ack!
    assert_eq!(
        decide_on(
            &mut net,
            1,
            Command::ClaimIntent {
                key: key.clone(),
                owner: o1,
                seq: 1,
                index: 0,
            }
        ),
        Outcome::IntentClaimed
    );
    assert_eq!(
        decide_on(
            &mut net,
            1,
            Command::Drain {
                key: key.clone(),
                owner: o1,
                to: w2
            }
        ),
        Outcome::Draining
    );
    let Outcome::Owned(o2) = decide_on(
        &mut net,
        1,
        Command::Activate {
            key: key.clone(),
            owner: o1,
            to: w2,
            done: 1,
        },
    ) else {
        panic!("activate");
    };

    // Node 2 attempts ClaimIntent -> MUST transition fail-closed to IntentUnknown across all voters!
    assert!(matches!(
        decide_on(
            &mut net,
            2,
            Command::ClaimIntent {
                key: key.clone(),
                owner: o2,
                seq: 1,
                index: 0,
            }
        ),
        Outcome::IntentUnknown { .. }
    ));
    for n in VOTERS {
        net.sync(0, n);
    }
    assert!(net.run(256));
    for n in VOTERS {
        assert!(matches!(
            net.replica(0, n)
                .expect("v")
                .machine()
                .chat(&key)
                .expect("c")
                .outbox[0]
                .state,
            IntentState::Unknown { .. }
        ));
    }

    // Operator reconciles after verifying provider -> ConfirmedDelivered pops outbox head.
    assert_eq!(
        decide_on(
            &mut net,
            2,
            Command::ReconcileIntent {
                key: key.clone(),
                owner: o2,
                seq: 1,
                index: 0,
                confirmed_delivered: true,
                operator: "ops".to_string(),
            }
        ),
        Outcome::Acknowledged
    );
    assert!(
        net.replica(0, 2)
            .expect("v2")
            .machine()
            .chat(&key)
            .expect("c")
            .outbox
            .is_empty()
    );
}

#[test]
fn non_blocking_probes_do_not_stall_consensus_for_other_keys() {
    let mut net = Network::for_entities(VOTERS, 8, 2);
    let dead_key = ChatKey::entity(20, 1);
    let healthy_key = ChatKey::entity(20, 2);
    let w1 = Worker { node: 1, boot: 1 };
    let w2 = Worker { node: 2, boot: 1 };

    let Outcome::Owned(o1) = decide_on(
        &mut net,
        1,
        Command::Claim {
            key: dead_key.clone(),
            worker: w1,
        },
    ) else {
        panic!("claim");
    };
    // Crash node 1 so probing w1 will wait for probe_ping_ticks.
    net.crash(1);
    // Start Recover for dead_key on voter 2 (launches non-blocking probes).
    net.propose(
        0,
        2,
        Command::Recover {
            key: dead_key.clone(),
            owner: o1,
            to: w2,
            done: 0,
        },
    );
    // Immediately on the next tick, while probes for dead_key are still pending,
    // propose an unrelated command on voter 2 for healthy_key!
    let _ = net.step();
    assert!(
        net.replica(0, 2).expect("v2").pending_probe_candidates() > 0,
        "probe for dead_key should be active"
    );
    net.propose(
        0,
        2,
        Command::enqueue(healthy_key.clone(), 1, b"fast".to_vec()),
    );
    assert!(net.run(128));
    assert_eq!(
        net.replica(0, 2)
            .expect("v2")
            .machine()
            .chat(&healthy_key)
            .expect("healthy")
            .inbox
            .len(),
        1,
        "healthy_key must commit while dead_key recovery probes are in flight"
    );
    assert_eq!(
        net.replica(0, 2)
            .expect("v2")
            .machine()
            .chat(&dead_key)
            .expect("dead")
            .owner
            .expect("recovered")
            .worker,
        w2
    );
}

#[test]
fn pipelined_multi_paxos_commits_32_slots_concurrently_without_retry() {
    let cfg = ReplicaConfig {
        pipeline_window: 32,
        ..ReplicaConfig::default()
    };
    let mut net = Network::for_entities_with_config(VOTERS, 64, 2, cfg);
    let key = ChatKey::entity(30, 1);

    // Establish steady leader on node 1 via 1 initial commit.
    assert_eq!(decide_on(&mut net, 1, Command::Barrier), Outcome::Barrier);
    assert!(
        net.replica(0, 1).expect("v1").steady_leader().is_some(),
        "node 1 must hold steady_ballot after initial commit"
    );

    // Submit 32 commands back-to-back BEFORE advancing the network!
    for i in 1..=32_i64 {
        net.propose(
            0,
            1,
            Command::enqueue(key.clone(), i, format!("p{i}").into_bytes()),
        );
    }
    assert!(net.run(1024));

    let obs = net.take_observations();
    let retries = obs
        .iter()
        .filter(|(_, w, a)| w.node == 1 && matches!(a, Action::Retry(_)))
        .count();
    let local_commits = obs
        .iter()
        .filter(|(_, w, a)| w.node == 1 && matches!(a, Action::Applied { local: true, .. }))
        .count();
    assert_eq!(
        retries, 0,
        "all 32 pipelined proposals must be accepted without Retry"
    );
    assert_eq!(
        local_commits, 32,
        "all 32 pipelined proposals must commit locally"
    );
    assert_eq!(
        net.replica(0, 1)
            .expect("v1")
            .machine()
            .chat(&key)
            .expect("chat")
            .inbox
            .len(),
        32
    );
}

#[test]
fn read_index_requires_fresh_quorum_by_default_and_safe_lease_when_opted_in() {
    // Default (`leader_lease_ticks: None`): every read requires fresh quorum heartbeat (0 WAL writes).
    {
        let mut net = Network::for_entities_with_config(VOTERS, 8, 2, ReplicaConfig::default());
        let key = ChatKey::entity(40, 1);
        assert_eq!(
            decide_on(&mut net, 1, Command::enqueue(key, 1, vec![1])),
            Outcome::Admitted(1)
        );
        let leader = Worker { node: 1, boot: 1 };
        let base_slot = net.replica(0, 1).expect("leader").last_slot();
        for seq in 1..=2 {
            let read = ReadId::new(leader, seq);
            net.read_index(0, 1, read);
            assert!(
                net.take_observations().is_empty(),
                "default ReadIndex must wait for quorum"
            );
            assert!(net.run(128));
            assert!(net.take_observations().into_iter().any(|(_, w, a)| {
                w == leader && matches!(a, Action::ReadReady { read_id, at_slot } if read_id == read && at_slot == base_slot)
            }));
            assert_eq!(net.replica(0, 1).expect("leader").last_slot(), base_slot);
        }
        net.isolate(1);
        let read = ReadId::new(leader, 3);
        net.read_index(0, 1, read);
        net.advance(20);
        assert!(!net.take_observations().into_iter().any(|(_, w, a)| {
            w == leader && matches!(a, Action::ReadReady { read_id, .. } if read_id == read)
        }));
    }

    // Opt-in (`leader_lease_ticks: Some(20)`): serves 0-RTT read within lease window,
    // expires cleanly after 20 ticks, and isolated leader cannot serve reads after expiry.
    {
        let cfg = ReplicaConfig {
            leader_lease_ticks: Some(20),
            ..ReplicaConfig::default()
        };
        let mut net = Network::for_entities_with_config(VOTERS, 8, 2, cfg);
        net.advance(10);
        let key = ChatKey::entity(40, 1);
        assert_eq!(
            decide_on(&mut net, 1, Command::enqueue(key, 1, vec![1])),
            Outcome::Admitted(1)
        );
        let leader = Worker { node: 1, boot: 1 };
        let base_slot = net.replica(0, 1).expect("leader").last_slot();
        // Refresh lease via one quorum ReadIndex (since `decide_on`'s `net.run` drained retry timers).
        let warm = ReadId::new(leader, 1);
        net.read_index(0, 1, warm);
        net.advance(4);
        assert!(net.take_observations().into_iter().any(|(_, w, a)| {
            w == leader
                && matches!(a, Action::ReadReady { read_id, at_slot } if read_id == warm && at_slot == base_slot)
        }));
        // Within the active 20-tick lease window, the next read completes immediately in 0 RTT!
        let leased_read = ReadId::new(leader, 2);
        net.read_index(0, 1, leased_read);
        assert!(
            net.take_observations().into_iter().any(|(_, w, a)| {
                w == leader
                    && matches!(a, Action::ReadReady { read_id, at_slot } if read_id == leased_read && at_slot == base_slot)
            }),
            "opt-in LeaderLease must serve 0-RTT read while lease is active"
        );

        // After lease expires (> 20 ticks), an isolated leader MUST NOT serve stale reads.
        net.advance(30);
        net.isolate(1);
        let after_expiry = ReadId::new(leader, 3);
        net.read_index(0, 1, after_expiry);
        net.advance(20);
        assert!(!net.take_observations().into_iter().any(|(_, w, a)| {
            w == leader && matches!(a, Action::ReadReady { read_id, .. } if read_id == after_expiry)
        }));
    }
}

#[test]
fn single_voter_is_its_own_fresh_read_quorum() {
    let mut net = Network::for_entities([1], 8, 2);
    assert_eq!(decide_on(&mut net, 1, Command::Barrier), Outcome::Barrier);
    let read = ReadId::new(Worker { node: 1, boot: 1 }, 1);
    net.read_index(0, 1, read);
    assert!(matches!(
        net.take_observations().as_slice(),
        [(_, _, Action::ReadReady { read_id, at_slot: 1 })] if *read_id == read
    ));
}

#[test]
fn isolated_leader_must_not_serve_stale_read_after_new_leader_commits() {
    for leader_lease_ticks in [None, Some(8)] {
        let cfg = ReplicaConfig {
            leader_lease_ticks,
            ..ReplicaConfig::default()
        };
        let mut net = Network::for_entities_with_config(VOTERS, 8, 2, cfg);
        let key = ChatKey::entity(40, 2);
        let old_leader = Worker { node: 1, boot: 1 };
        net.propose(0, 1, Command::enqueue(key.clone(), 1, vec![1]));
        net.advance(50);
        let _ = net.take_observations();

        // Warm read on leader 1, then isolate leader 1 and let node 2 commit slot 2 once
        // any follower lease holdoff expires.
        let warm = ReadId::new(old_leader, 1);
        net.read_index(0, 1, warm);
        net.advance(4);
        assert!(net.take_observations().into_iter().any(|(_, w, a)| {
            w == old_leader
                && matches!(a, Action::ReadReady { read_id, at_slot: 1 } if read_id == warm)
        }));
        net.isolate(1);
        let cmd2 = Command::enqueue(key.clone(), 2, vec![2]);
        net.propose(0, 2, cmd2.clone());
        net.advance(20);
        let first_obs = net.take_observations();
        let mut committed_slot2 = first_obs.iter().any(|(_, w, a)| {
            w.node == 2
                && matches!(
                    a,
                    Action::Applied {
                        local: true,
                        slot: 2,
                        outcome: Outcome::Admitted(2),
                        ..
                    }
                )
        });
        if leader_lease_ticks.is_some() {
            // While follower holdoff for leader 1 is still active, node 2 MUST refuse self-election
            // and emit `Action::Retry` rather than violating `LeaseSafety`!
            assert!(
                !committed_slot2
                    && first_obs
                        .iter()
                        .any(|(_, w, a)| w.node == 2 && matches!(a, Action::Retry(_))),
                "follower must honor its own follower_lease_until holdoff before self-electing"
            );
            // Once holdoff expires, retrying the proposal on node 2 elects cleanly and commits slot 2.
            net.propose(0, 2, cmd2);
            net.advance(64);
            committed_slot2 = net.take_observations().into_iter().any(|(_, w, a)| {
                w.node == 2
                    && matches!(
                        a,
                        Action::Applied {
                            local: true,
                            slot: 2,
                            outcome: Outcome::Admitted(2),
                            ..
                        }
                    )
            });
        }
        assert!(committed_slot2);

        // The second read starts strictly after the new write completed: by follower holdoff
        // invariant, old leader 1's lease is guaranteed expired -> MUST NOT return stale slot 1!
        let read = ReadId::new(old_leader, 2);
        net.read_index(0, 1, read);
        net.advance(5);
        assert!(
            !net.take_observations().into_iter().any(|(_, w, a)| {
                w == old_leader && matches!(a, Action::ReadReady { read_id, .. } if read_id == read)
            }),
            "isolated leader served stale data with leader_lease_ticks={leader_lease_ticks:?}"
        );

        net.heal();
        net.sync(0, 1);
        let fresh = ReadId::new(Worker { node: 2, boot: 1 }, 3);
        net.read_index(0, 2, fresh);
        net.advance(50);
        assert!(net.take_observations().into_iter().any(|(_, w, a)| {
            w.node == 2 && matches!(a, Action::ReadReady { read_id, at_slot } if read_id == fresh && at_slot >= 2)
        }));
    }
}

#[test]
fn atomic_batch_rolls_back_all_subcommands_on_any_rejection() {
    let mut net = Network::for_entities(VOTERS, 2, 2);
    let k1 = ChatKey::entity(50, 1);
    let k2 = ChatKey::entity(50, 2);

    // Fill k2 to capacity (2) so a 3rd enqueue to k2 will reject with Full.
    assert_eq!(
        decide_on(&mut net, 1, Command::enqueue(k2.clone(), 1, b"a".to_vec())),
        Outcome::Admitted(1)
    );
    assert_eq!(
        decide_on(&mut net, 1, Command::enqueue(k2.clone(), 2, b"b".to_vec())),
        Outcome::Admitted(2)
    );

    // AtomicBatch touches k1 (valid) AND k2 (will fail Full) -> NEITHER may apply!
    let outcome = decide_on(
        &mut net,
        1,
        Command::AtomicBatch(vec![
            Command::enqueue(k1.clone(), 1, b"debit".to_vec()),
            Command::enqueue(k2.clone(), 3, b"credit".to_vec()),
        ]),
    );
    assert_eq!(
        outcome,
        Outcome::AtomicAborted {
            failed_index: 1,
            rejection: Rejection::Full,
        }
    );
    assert!(
        net.replica(0, 1).expect("v1").machine().chat(&k1).is_none(),
        "AtomicBatch rollback must leave k1 completely untouched"
    );
}

#[test]
fn transfer_leadership_hands_off_steady_leader_to_target() {
    let mut net = Network::for_entities(VOTERS, 8, 2);
    assert_eq!(decide_on(&mut net, 1, Command::Barrier), Outcome::Barrier);
    assert!(net.replica(0, 1).expect("v1").steady_leader().is_some());

    net.transfer_leadership(0, 1, 2);
    assert!(net.run(256));
    assert!(
        net.replica(0, 1).expect("v1").steady_leader().is_none(),
        "old leader must step down"
    );
    assert!(
        net.replica(0, 2).expect("v2").steady_leader().is_some(),
        "target voter 2 must become steady leader after TransferLeadership"
    );
}
