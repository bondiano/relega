//! Joint Consensus reconfiguration (`ReconfigureJoint` -> `ReconfigureFinalize`),
//! snapshot-based consensus-log compaction, `InstallSnapshot` catch-up,
//! and explicit `PruneReceipts` tests directly over `#![no_std]` `relega-cluster`.

use std::collections::VecDeque;

use relega_cluster::sim::Network;
use relega_cluster::{
    Action, Ballot, ChatKey, Command, Durable, Event, Machine, Message, NodeId, Outcome, Owner,
    PartitionSnapshot, ProposalId, Rejection, Replica, VoterConfig, Worker,
};

fn decide(net: &mut Network, via: NodeId, command: Command) -> Outcome {
    net.propose(0, via, command);
    assert!(net.run(1024), "proposal did not settle via node {via}");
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
fn joint_consensus_replaces_voter_enforces_dual_majority_and_evicts_old_member() {
    let mut net = Network::for_entities([1, 2, 3], 8, 3);
    let key = ChatKey::entity(7, 42);
    assert_eq!(
        decide(
            &mut net,
            1,
            Command::enqueue(key.clone(), 1, b"init".to_vec())
        ),
        Outcome::Admitted(1)
    );

    // Add joining voter 4 before ReconfigureJoint and sync it up.
    net.add_joining_node(0, 4, [1, 2, 3]);
    net.sync(0, 4);
    assert!(net.run(512));
    assert_eq!(net.replica(0, 4).expect("n4").last_slot(), 1);
    // Node 4 is not a voter yet -> local proposals return Retry.
    net.propose(0, 4, Command::Barrier);
    assert!(net.run(64));
    assert!(
        net.take_observations()
            .iter()
            .any(|(_, w, a)| w.node == 4 && matches!(a, Action::Retry(Command::Barrier)))
    );

    // Phase 1: enter Joint({1,2,3}, {2,3,4}).
    assert_eq!(
        decide(
            &mut net,
            1,
            Command::ReconfigureJoint {
                new_voters: vec![2, 3, 4],
            }
        ),
        Outcome::Reconfigured { config_version: 2 }
    );
    net.sync(0, 4);
    assert!(net.run(512));
    assert_eq!(
        net.replica(0, 4).expect("n4").config(),
        &VoterConfig::joint([1, 2, 3], [2, 3, 4])
    );

    // Dual-majority safety check: {1, 2} is a majority of old {1,2,3} ONLY, NOT of new {2,3,4}.
    // Isolating 3 and 4 MUST block commits while in Joint!
    net.split(&[1, 2]);
    let blocked_slot = net.replica(0, 1).expect("n1").last_slot();
    net.propose(0, 1, Command::enqueue(key.clone(), 2, b"blocked".to_vec()));
    net.advance(120);
    assert_eq!(
        net.replica(0, 1).expect("n1").last_slot(),
        blocked_slot,
        "majority of old config alone MUST NOT commit during Joint"
    );

    // Heal and verify {2, 3} (majority of BOTH old and new) commits cleanly even with 1 & 4 isolated!
    net.heal();
    assert!(net.run(512));
    net.take_observations();

    net.split(&[2, 3]);
    assert_eq!(
        decide(&mut net, 2, Command::ReconfigureFinalize),
        Outcome::Reconfigured { config_version: 3 }
    );
    net.heal();
    for node in [1, 2, 3, 4] {
        net.sync(0, node);
    }
    assert!(net.run(512));

    // After ReconfigureFinalize: {2, 3, 4} is active; evicted node 1 cannot vote or propose.
    assert_eq!(
        net.replica(0, 4).expect("n4").config(),
        &VoterConfig::single([2, 3, 4])
    );
    assert_eq!(
        net.replica(0, 1).expect("n1").config(),
        &VoterConfig::single([2, 3, 4])
    );
    net.propose(0, 1, Command::Barrier);
    assert!(net.run(64));
    assert!(
        net.take_observations()
            .iter()
            .any(|(_, w, a)| w.node == 1 && matches!(a, Action::Retry(Command::Barrier)))
    );

    // Node 4 is now a full voting member and commits with node 3 even while node 1 & 2 are crashed!
    net.crash(1);
    net.crash(2);
    assert_eq!(
        decide(
            &mut net,
            4,
            Command::enqueue(key.clone(), 3, b"post-reconf".to_vec())
        ),
        Outcome::Admitted(3)
    );
}

#[test]
fn joint_consensus_scales_three_to_five_and_back_to_three() {
    let mut net = Network::for_entities([1, 2, 3], 8, 3);
    let key = ChatKey::entity(10, 1);
    assert_eq!(
        decide(&mut net, 1, Command::enqueue(key.clone(), 1, b"a".to_vec())),
        Outcome::Admitted(1)
    );

    // Scale 3 -> 5: add joining nodes 4 and 5.
    net.add_joining_node(0, 4, [1, 2, 3]);
    net.add_joining_node(0, 5, [1, 2, 3]);
    net.sync(0, 4);
    net.sync(0, 5);
    assert!(net.run(512));

    assert_eq!(
        decide(
            &mut net,
            1,
            Command::ReconfigureJoint {
                new_voters: vec![1, 2, 3, 4, 5],
            }
        ),
        Outcome::Reconfigured { config_version: 2 }
    );
    for node in [1, 2, 3, 4, 5] {
        net.sync(0, node);
    }
    assert!(net.run(512));
    assert_eq!(
        decide(&mut net, 2, Command::ReconfigureFinalize),
        Outcome::Reconfigured { config_version: 3 }
    );
    for node in [1, 2, 3, 4, 5] {
        net.sync(0, node);
    }
    assert!(net.run(512));

    // In 5-voter group, tolerate 2 simultaneous crashes ({1, 2} down; {3, 4, 5} form quorum of 3/5).
    net.crash(1);
    net.crash(2);
    assert_eq!(
        decide(&mut net, 5, Command::enqueue(key.clone(), 2, b"b".to_vec())),
        Outcome::Admitted(2)
    );

    // Scale 5 -> 3 ({3, 4, 5}) while 1 & 2 remain down!
    assert_eq!(
        decide(
            &mut net,
            3,
            Command::ReconfigureJoint {
                new_voters: vec![3, 4, 5],
            }
        ),
        Outcome::Reconfigured { config_version: 4 }
    );
    assert_eq!(
        decide(&mut net, 4, Command::ReconfigureFinalize),
        Outcome::Reconfigured { config_version: 5 }
    );
    for node in [3, 4, 5] {
        assert_eq!(
            net.replica(0, node).expect("live").config(),
            &VoterConfig::single([3, 4, 5])
        );
    }
    // Now {4, 5} alone is a 2/3 majority!
    net.crash(3);
    assert_eq!(
        decide(&mut net, 5, Command::enqueue(key.clone(), 3, b"c".to_vec())),
        Outcome::Admitted(3)
    );
    assert_eq!(
        net.replica(0, 5)
            .expect("n5")
            .machine()
            .chat(&key)
            .expect("chat")
            .inbox
            .len(),
        3
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end compaction, restart, InstallSnapshot, and PruneReceipts scenario"
)]
fn consensus_compaction_preserves_tickets_epochs_queues_receipts_and_catches_up_via_install_snapshot()
 {
    let mut net = Network::new([1, 2, 3], 4, 3);
    let key = ChatKey::canonical(77, 1001, "v1:cs:500");
    let worker_a = Worker { node: 1, boot: 1 };
    let worker_b = Worker { node: 2, boot: 1 };

    // Build rich state: admitted inputs, claimed owner, finished turn with unacked outbox,
    // second active running ticket, and pending drain!
    assert_eq!(
        decide(
            &mut net,
            1,
            Command::Admit {
                key: key.clone(),
                update_id: 10,
                payload: b"u10".to_vec(),
            }
        ),
        Outcome::Admitted(1)
    );
    assert_eq!(
        decide(
            &mut net,
            1,
            Command::Admit {
                key: key.clone(),
                update_id: 11,
                payload: b"u11".to_vec(),
            }
        ),
        Outcome::Admitted(2)
    );
    let Outcome::Owned(owner) = decide(
        &mut net,
        1,
        Command::Claim {
            key: key.clone(),
            worker: worker_a,
        },
    ) else {
        panic!("claim");
    };
    let Outcome::Begun(t1) = decide(
        &mut net,
        1,
        Command::Begin {
            key: key.clone(),
            owner,
            seq: 1,
        },
    ) else {
        panic!("begin 1");
    };
    // Crash voter 3 BEFORE Finish 1, Begin 2, Drain, and compaction so voter 3's next slot
    // falls strictly inside the compacted prefix (`slot <= base_slot`) and MUST catch up via
    // Message::InstallSnapshot!
    net.crash(3);

    assert_eq!(
        decide(
            &mut net,
            1,
            Command::Finish {
                ticket: t1,
                snapshot: b"snap-1".to_vec(),
                intents: vec![b"reply-1".to_vec()],
            }
        ),
        Outcome::Finished
    );
    // Start turn 2 AND mark draining_to = worker_b so BOTH active running ticket AND draining_to exist!
    let Outcome::Begun(t2) = decide(
        &mut net,
        1,
        Command::Begin {
            key: key.clone(),
            owner,
            seq: 2,
        },
    ) else {
        panic!("begin 2");
    };
    assert_eq!(
        decide(
            &mut net,
            1,
            Command::Drain {
                key: key.clone(),
                owner,
                to: worker_b,
            }
        ),
        Outcome::Draining
    );

    // Compact voter 1 and voter 2 up to their current committed slot.
    let compact_slot = net.replica(0, 1).expect("n1").last_slot();
    assert!(compact_slot >= 7);
    net.compact(0, 1, compact_slot);
    net.compact(0, 2, compact_slot);
    assert!(net.run(256));
    assert_eq!(net.disk(0, 1).base_slot(), compact_slot);
    assert!(net.disk(0, 1).log().is_empty());

    // Commit one more entry AFTER compaction (tail entry) while voter 3 is still down.
    assert_eq!(
        decide(
            &mut net,
            1,
            Command::Admit {
                key: key.clone(),
                update_id: 12,
                payload: b"u12".to_vec(),
            }
        ),
        Outcome::Admitted(3)
    );

    // Restart voter 1 from compacted disk and verify EVERY piece of state survived!
    net.crash(1);
    net.restart(1);
    let chat_after_restart = net
        .replica(0, 1)
        .expect("n1")
        .machine()
        .chat(&key)
        .expect("chat");
    assert_eq!(
        chat_after_restart.owner,
        Some(Owner {
            worker: worker_a,
            epoch: 1
        })
    );
    assert_eq!(chat_after_restart.running.as_ref(), Some(&t2));
    assert_eq!(chat_after_restart.draining_to, Some(worker_b));
    assert_eq!(chat_after_restart.done, 1);
    assert_eq!(chat_after_restart.snapshot, b"snap-1");
    assert_eq!(chat_after_restart.outbox.len(), 1);
    assert_eq!(chat_after_restart.inbox.len(), 2);

    // Duplicate across compaction boundary MUST still return Outcome::Duplicate(1)!
    assert_eq!(
        decide(
            &mut net,
            2,
            Command::Admit {
                key: key.clone(),
                update_id: 10,
                payload: b"u10".to_vec(),
            }
        ),
        Outcome::Duplicate(1)
    );

    // Active running ticket t2 created BEFORE compaction MUST still commit Finish cleanly!
    assert_eq!(
        decide(
            &mut net,
            2,
            Command::Finish {
                ticket: t2,
                snapshot: b"snap-2".to_vec(),
                intents: vec![b"reply-2".to_vec()],
            }
        ),
        Outcome::Finished
    );

    // Restart lagging voter 3 (whose base_slot == 0) AND add fresh joining voter 4:
    // both MUST catch up via Message::InstallSnapshot + suffix Learn!
    net.restart(3);
    net.sync(0, 3);
    let mut saw_install_snapshot = false;
    for _ in 0..512 {
        if net
            .messages()
            .any(|(_, _, to, m)| to == 3 && matches!(m, Message::InstallSnapshot(_)))
        {
            saw_install_snapshot = true;
        }
        if !net.step() {
            break;
        }
    }
    assert!(
        saw_install_snapshot,
        "lagging voter 3 must receive Message::InstallSnapshot from compacted peers"
    );

    net.add_joining_node(0, 4, [1, 2, 3]);
    net.sync(0, 4);
    assert!(net.run(512));

    let ref_machine = net.replica(0, 2).expect("n2").machine();
    for node in [1, 3, 4] {
        assert_eq!(
            net.replica(0, node).expect("live").machine(),
            ref_machine,
            "node {node} must converge identically to node 2 after compaction + InstallSnapshot"
        );
    }

    // Explicit PruneReceipts removes completed receipts 10 & 11 while preserving unfinished 12!
    assert_eq!(
        decide(
            &mut net,
            2,
            Command::PruneReceipts {
                bot: 77,
                entity: None,
                up_to_update_id_exclusive: 13,
            }
        ),
        Outcome::ReceiptsPruned(2)
    );
    for node in [1, 2, 3] {
        assert_eq!(
            net.replica(0, node)
                .expect("live")
                .machine()
                .receipt_count(),
            1
        );
    }
    // Unfinished receipt 12 still deduplicates and conflicts properly!
    assert_eq!(
        decide(
            &mut net,
            2,
            Command::Admit {
                key: key.clone(),
                update_id: 12,
                payload: b"wrong".to_vec(),
            }
        ),
        Outcome::Rejected(Rejection::ConflictingUpdate)
    );
}

#[test]
fn untrusted_and_malformed_install_snapshot_forgeries_are_rejected() {
    let initial = Durable::for_entities(1, [1, 2, 3], 8, 3);
    let mut replica = Replica::open(Worker { node: 1, boot: 1 }, initial);

    // Commit slot 1 via legitimate voter 2 so replica has real state at config_version=1.
    let key = ChatKey::entity(5, 1);
    let learn_acts = replica.step(Event::Received {
        from: 2,
        message: Message::Learn {
            slot: 1,
            proposal_id: ProposalId::new(Worker { node: 2, boot: 1 }, 1),
            command: Command::enqueue(key.clone(), 1, b"legit".to_vec()),
        },
    });
    for act in learn_acts {
        if let Action::Persist { id, .. } = act {
            let _ = replica.step(Event::Persisted(id));
        }
    }
    assert_eq!(replica.last_slot(), 1);
    assert_eq!(replica.config_version(), 1);

    // 1. Non-member worker (node 99) sends forged InstallSnapshot with config_version = current + 1
    //    and base_slot = u64::MAX - 1 attempting to hijack membership -> MUST be ignored!
    let mut forged_machine = Machine::for_entities_with_voters(8, 3, [1, 2, 3]);
    forged_machine.apply(&Command::ReconfigureJoint {
        new_voters: vec![99],
    });
    let forged_snap = PartitionSnapshot {
        base_slot: u64::MAX - 1,
        config_version: forged_machine.config_version(),
        config: forged_machine.config().clone(),
        machine: forged_machine,
    };
    let acts = replica.step(Event::Received {
        from: 99,
        message: Message::InstallSnapshot(forged_snap),
    });
    assert!(
        acts.is_empty(),
        "forged InstallSnapshot from non-member MUST produce zero actions"
    );
    assert_eq!(replica.base_slot(), 0);
    assert_eq!(replica.last_slot(), 1);
    assert_eq!(replica.config_version(), 1);
    assert_eq!(replica.config(), &VoterConfig::single([1, 2, 3]));

    // 2. Even from a current member (node 2): base_slot == u64::MAX, self-sender (from == 1),
    //    or snapshot.config not containing `from` MUST be rejected!
    let mut max_slot_machine = Machine::for_entities_with_voters(8, 3, [1, 2, 3]);
    max_slot_machine.apply(&Command::Barrier);
    let max_slot_snap = PartitionSnapshot {
        base_slot: u64::MAX,
        config_version: 1,
        config: VoterConfig::single([1, 2, 3]),
        machine: max_slot_machine.clone(),
    };
    assert!(
        replica
            .step(Event::Received {
                from: 2,
                message: Message::InstallSnapshot(max_slot_snap),
            })
            .is_empty(),
        "base_slot == u64::MAX must be rejected"
    );

    let self_snap = PartitionSnapshot {
        base_slot: 10,
        config_version: 1,
        config: VoterConfig::single([1, 2, 3]),
        machine: max_slot_machine,
    };
    assert!(
        replica
            .step(Event::Received {
                from: 1,
                message: Message::InstallSnapshot(self_snap),
            })
            .is_empty(),
        "self-sent InstallSnapshot must be rejected"
    );

    let mut evicted_sender_machine = Machine::for_entities_with_voters(8, 3, [1, 2, 3]);
    evicted_sender_machine.apply(&Command::ReconfigureJoint {
        new_voters: vec![1, 3, 4],
    });
    evicted_sender_machine.apply(&Command::ReconfigureFinalize);
    let evicted_sender_snap = PartitionSnapshot {
        base_slot: 10,
        config_version: evicted_sender_machine.config_version(),
        config: evicted_sender_machine.config().clone(),
        machine: evicted_sender_machine,
    };
    assert!(
        replica
            .step(Event::Received {
                from: 2,
                message: Message::InstallSnapshot(evicted_sender_snap),
            })
            .is_empty(),
        "InstallSnapshot where sender is not a member of snapshot.config must be rejected"
    );
    assert_eq!(replica.base_slot(), 0);
    assert_eq!(replica.config_version(), 1);
}

#[test]
fn uncompacted_learn_catchup_works_through_continuing_voters_across_reconfiguration() {
    let mut net = Network::for_entities([1, 2, 3], 8, 3);
    let key = ChatKey::entity(11, 22);

    assert_eq!(
        decide(
            &mut net,
            1,
            Command::enqueue(key.clone(), 1, b"m1".to_vec())
        ),
        Outcome::Admitted(1)
    );
    net.add_joining_node(0, 4, [1, 2, 3]);
    net.sync(0, 4);
    assert!(net.run(512));

    // Reconfigure {1,2,3} -> {2,3,4} WITHOUT any compaction.
    assert_eq!(
        decide(
            &mut net,
            1,
            Command::ReconfigureJoint {
                new_voters: vec![2, 3, 4],
            }
        ),
        Outcome::Reconfigured { config_version: 2 }
    );
    net.sync(0, 4);
    assert!(net.run(512));
    assert_eq!(
        decide(&mut net, 2, Command::ReconfigureFinalize),
        Outcome::Reconfigured { config_version: 3 }
    );
    assert_eq!(
        decide(
            &mut net,
            4,
            Command::enqueue(key.clone(), 2, b"m2".to_vec())
        ),
        Outcome::Admitted(2)
    );

    // Crash evicted node 1 so only {2, 3, 4} are live. Add a fresh joining node 5 that only
    // knows initial voters {1, 2, 3}; continuing voters {2, 3} are in node 5's config so
    // uncompacted Learn catch-up brings node 5 all the way through Joint -> Single([2,3,4]) -> m2!
    net.crash(1);
    net.add_joining_node(0, 5, [1, 2, 3]);
    net.sync(0, 5);
    assert!(net.run(1024));

    let ref_machine = net.replica(0, 4).expect("n4").machine();
    let n5 = net.replica(0, 5).expect("n5");
    assert_eq!(n5.base_slot(), 0, "no compaction occurred");
    assert_eq!(n5.machine(), ref_machine);
    assert_eq!(n5.config(), &VoterConfig::single([2, 3, 4]));
}

fn step_and_persist(replica: &mut Replica, disk: &mut Durable, event: Event) -> Vec<Action> {
    let mut queue: VecDeque<Action> = replica.step(event).into();
    let mut all = Vec::new();
    while let Some(act) = queue.pop_front() {
        if let Action::Persist { id, delta } = act {
            disk.apply_delta(delta);
            queue.extend(replica.step(Event::Persisted(id)));
        } else {
            all.push(act);
        }
    }
    all
}

#[test]
fn voting_metadata_preserved_across_compact_and_reopen() {
    let mut disk = Durable::for_entities(1, [1, 2, 3], 8, 3);
    let mut replica = Replica::open(Worker { node: 1, boot: 1 }, disk.clone());
    let key = ChatKey::entity(33, 44);

    // Reserve a local ballot counter > 0, then commit slots 1 and 2 via Learn.
    let _ = step_and_persist(
        &mut replica,
        &mut disk,
        Event::Propose(Command::enqueue(key.clone(), 1, b"slot1".to_vec())),
    );
    let saved_counter = disk.counter();
    assert!(saved_counter > 0, "local proposal reserves counter > 0");

    for (slot, cmd) in [
        (1_u64, Command::enqueue(key.clone(), 1, b"slot1".to_vec())),
        (2_u64, Command::enqueue(key.clone(), 2, b"slot2".to_vec())),
    ] {
        let _ = step_and_persist(
            &mut replica,
            &mut disk,
            Event::Received {
                from: 2,
                message: Message::Learn {
                    slot,
                    proposal_id: ProposalId::new(Worker { node: 2, boot: 1 }, slot),
                    command: cmd,
                },
            },
        );
    }

    // Accept a vote for undecided slot 3 so promised = Some(b) AND accepted = Some((b, prop, cmd)).
    let vote_ballot = Ballot {
        counter: 5,
        node: 2,
    };
    let slot3_cmd = Command::enqueue(key, 3, b"slot3".to_vec());
    let slot3_prop = ProposalId::new(Worker { node: 2, boot: 1 }, 3);
    let _ = step_and_persist(
        &mut replica,
        &mut disk,
        Event::Received {
            from: 2,
            message: Message::Accept {
                slot: 3,
                ballot: vote_ballot,
                proposal_id: slot3_prop,
                command: slot3_cmd.clone(),
            },
        },
    );

    // Compact committed slots 1..=2 -> MUST preserve counter, promised, AND accepted!
    let saved_counter = disk.counter();
    assert!(saved_counter > 0, "local proposal reserves counter > 0");
    let _ = step_and_persist(&mut replica, &mut disk, Event::Compact(2));
    assert_eq!(disk.base_slot(), 2);
    assert!(disk.log().is_empty());
    assert_eq!(disk.counter(), saved_counter);
    assert_eq!(disk.promised(), Some(vote_ballot));
    assert_eq!(disk.accepted(), Some((vote_ballot, &slot3_cmd)));

    // Reopen from compacted disk: lower Prepare rejected, higher Prepare reports accepted vote.
    let mut reopened = Replica::open(Worker { node: 1, boot: 2 }, disk.clone());
    let low_ballot = Ballot {
        counter: 4,
        node: 3,
    };
    let low_acts = reopened.step(Event::Received {
        from: 3,
        message: Message::Prepare {
            slot: 3,
            ballot: low_ballot,
        },
    });
    assert!(low_acts.iter().any(|a| matches!(
        a,
        Action::Send {
            to: 3,
            message: Message::Reject { slot: 3, ballot, promised }
        } if *ballot == low_ballot && *promised == vote_ballot
    )));

    let high_ballot = Ballot {
        counter: 6,
        node: 3,
    };
    let high_acts = step_and_persist(
        &mut reopened,
        &mut disk,
        Event::Received {
            from: 3,
            message: Message::Prepare {
                slot: 3,
                ballot: high_ballot,
            },
        },
    );
    assert!(high_acts.iter().any(|a| matches!(
        a,
        Action::Send {
            to: 3,
            message: Message::Promise {
                slot: 3,
                ballot,
                accepted,
            }
        } if *ballot == high_ballot
            && accepted.as_slice() == [(3, vote_ballot, slot3_prop, slot3_cmd.clone())]
    )));
}

#[test]
fn ballot_counter_preserved_across_install_snapshot() {
    let mut disk = Durable::for_entities(1, [1, 2, 3], 8, 3);
    let mut replica = Replica::open(Worker { node: 1, boot: 1 }, disk.clone());
    let key = ChatKey::entity(33, 45);

    let _ = step_and_persist(
        &mut replica,
        &mut disk,
        Event::Propose(Command::enqueue(key.clone(), 1, b"slot1".to_vec())),
    );
    let saved_counter = disk.counter();
    let saved_promised = disk.promised();
    assert!(saved_counter > 0);
    // Reopen idle replica (no active in-flight proposal) so InstallSnapshot does not re-propose.
    let mut replica = Replica::open(Worker { node: 1, boot: 2 }, disk.clone());

    let mut snap_machine = Machine::for_entities_with_voters(8, 3, [1, 2, 3]);
    for i in 1..=5_i64 {
        snap_machine.apply(&Command::enqueue(
            key.clone(),
            i,
            format!("slot{i}").into_bytes(),
        ));
    }
    let snapshot = PartitionSnapshot {
        base_slot: 5,
        config_version: 1,
        config: VoterConfig::single([1, 2, 3]),
        machine: snap_machine,
    };
    let _ = step_and_persist(
        &mut replica,
        &mut disk,
        Event::Received {
            from: 2,
            message: Message::InstallSnapshot(snapshot),
        },
    );
    assert_eq!(disk.base_slot(), 5);
    assert_eq!(
        disk.counter(),
        saved_counter,
        "InstallSnapshot must never reset local monotonic ballot counter"
    );
    assert_eq!(
        disk.promised(),
        saved_promised,
        "InstallSnapshot must preserve monotonic promised ballot for Multi-Paxos safety"
    );
    assert!(disk.accepted().is_none());

    // Subsequent local proposal must strictly exceed saved_counter!
    let _ = step_and_persist(&mut replica, &mut disk, Event::Propose(Command::Barrier));
    assert!(disk.counter() > saved_counter);
}
