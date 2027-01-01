//! Phase 0 / Phase 1 P0 consensus, linearizability, Joint Consensus, and chat state-machine
//! regression tests (`relega-cluster`).
//!
//! Each test reproduces a verified v0.4.0 defect on untouched `4d8432f`/`837cbaa` and pins
//! the fixed invariant permanently.

use relega_cluster::codec::{DEFAULT_MAX_BYTES, decode_durable, encode_durable};
use relega_cluster::{
    Action, Ballot, ChatKey, Command, Durable, Event, IntentState, Message, Outcome,
    PartitionSnapshot, ProposalId, ReadId, Replica, ReplicaConfig, WalDelta, Worker,
};

const VOTERS: [u64; 3] = [1, 2, 3];

fn step_flush(replica: &mut Replica, event: Event) -> Vec<Action> {
    let self_node = replica.worker().node;
    let mut out = Vec::new();
    let mut queue = replica.step(event);
    let mut guard = 0;
    while !queue.is_empty() && guard < 64 {
        guard += 1;
        let mut next = Vec::new();
        for act in queue {
            match &act {
                Action::Persist { id, .. } => {
                    let wid = *id;
                    out.push(act);
                    next.extend(replica.step(Event::Persisted(wid)));
                }
                Action::Send { to, message } if *to == self_node => {
                    let msg = message.clone();
                    out.push(act);
                    next.extend(replica.step(Event::Received {
                        from: self_node,
                        message: msg,
                    }));
                }
                _ => out.push(act),
            }
        }
        queue = next;
    }
    out
}

#[test]
fn install_snapshot_must_preserve_future_accepted_window_votes() {
    // Voter 3 lags at slot 1, accepts a future pipelined slot 6 under ballot (1,1),
    // and then receives InstallSnapshot(base_slot = 5). The emitted ReplaceImage
    // persisted to disk (.snap + truncated .wal) MUST retain accepted_window[6].
    let w3 = Worker { node: 3, boot: 1 };
    let mut d3 = Durable::for_entities(3, VOTERS, 8, 2);
    d3.apply_delta(WalDelta::Commit {
        slot: 1,
        proposal_id: ProposalId::new(Worker { node: 1, boot: 1 }, 1),
        command: Command::Barrier,
    });
    let mut r3 = Replica::open(w3, d3);

    let b1 = Ballot {
        counter: 1,
        node: 1,
    };
    let prop6 = ProposalId::new(Worker { node: 1, boot: 1 }, 6);
    let op_a = Command::enqueue(ChatKey::entity(1, 1), 600, b"op-a".to_vec());
    let acts = step_flush(
        &mut r3,
        Event::Received {
            from: 1,
            message: Message::Accept {
                slot: 6,
                ballot: b1,
                proposal_id: prop6,
                command: op_a.clone(),
            },
        },
    );
    assert!(
        acts.iter().any(|a| matches!(
            a,
            Action::Send {
                message: Message::Accepted { slot: 6, .. },
                ..
            }
        )),
        "voter 3 must accept pipelined slot 6"
    );

    // Build a valid PartitionSnapshot at base_slot = 5 from voter 2.
    let mut d2 = Durable::for_entities(2, VOTERS, 8, 2);
    for slot in 1..=5_u64 {
        d2.apply_delta(WalDelta::Commit {
            slot,
            proposal_id: ProposalId::new(Worker { node: 1, boot: 1 }, slot),
            command: Command::Barrier,
        });
    }
    let r2 = Replica::open(Worker { node: 2, boot: 1 }, d2);
    let snap = PartitionSnapshot {
        base_slot: 5,
        config_version: r2.machine().config_version(),
        config: r2.config().clone(),
        machine: r2.machine().clone(),
    };

    let snap_acts = r3.step(Event::Received {
        from: 2,
        message: Message::InstallSnapshot(snap),
    });
    let replaced_image = snap_acts
        .into_iter()
        .find_map(|a| match a {
            Action::Persist {
                delta: WalDelta::ReplaceImage(img),
                ..
            } => Some(img),
            _ => None,
        })
        .expect("InstallSnapshot must emit ReplaceImage");

    // Simulate real DiskReplicaStore::replace_snapshot: encode `state` directly and truncate .wal!
    let on_disk_bytes = encode_durable(&replaced_image);
    let reopened_disk =
        decode_durable(&on_disk_bytes, DEFAULT_MAX_BYTES).expect("decode persisted .snap");
    assert!(
        reopened_disk.accepted_window().contains_key(&6),
        "ReplaceImage persisted by InstallSnapshot(base_slot=5) MUST preserve future accepted_window[6]"
    );

    // Verify reopened voter 3 reports OpA for slot 6 when voter 2 prepares ballot (2,2).
    let mut r3_restarted = Replica::open(Worker { node: 3, boot: 2 }, reopened_disk);
    let prep_acts = step_flush(
        &mut r3_restarted,
        Event::Received {
            from: 2,
            message: Message::Prepare {
                slot: 6,
                ballot: Ballot {
                    counter: 2,
                    node: 2,
                },
            },
        },
    );
    let promised_slot6 = prep_acts.into_iter().find_map(|a| match a {
        Action::Send {
            message: Message::Promise { accepted, .. },
            ..
        } => accepted.into_iter().find(|(s, _, _, _)| *s == 6),
        _ => None,
    });
    assert_eq!(
        promised_slot6.map(|(_, _, _, cmd)| cmd),
        Some(op_a),
        "restarted voter 3 must report accepted OpA for slot 6 so Prepare cannot overwrite it"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end leader-lease holdoff and 0-RTT read scenario"
)]
fn leader_lease_must_prevent_stale_read_via_follower_holdoff_and_serve_zero_rtt_read() {
    let cfg = ReplicaConfig {
        leader_lease_ticks: Some(10),
        ..ReplicaConfig::default()
    };
    let mut r1 = Replica::open_with_config(
        Worker { node: 1, boot: 1 },
        Durable::for_entities(1, VOTERS, 8, 2),
        cfg,
    );
    let mut r2 = Replica::open_with_config(
        Worker { node: 2, boot: 1 },
        Durable::for_entities(2, VOTERS, 8, 2),
        cfg,
    );
    let mut r3 = Replica::open_with_config(
        Worker { node: 3, boot: 1 },
        Durable::for_entities(3, VOTERS, 8, 2),
        cfg,
    );

    for r in [&mut r1, &mut r2, &mut r3] {
        let _ = r.step(Event::Tick(10));
    }
    let prop_acts = step_flush(&mut r1, Event::Propose(Command::Barrier));
    let mut promises = Vec::new();
    for a in &prop_acts {
        if let Action::Send { to, message } = a {
            let target = if *to == 2 { &mut r2 } else { &mut r3 };
            promises.extend(
                step_flush(
                    target,
                    Event::Received {
                        from: 1,
                        message: message.clone(),
                    },
                )
                .into_iter()
                .map(|act| (*to, act)),
            );
        }
    }
    let mut accept_msgs = Vec::new();
    for (from, act) in promises {
        if let Action::Send { to: 1, message } = act {
            accept_msgs.extend(step_flush(&mut r1, Event::Received { from, message }));
        }
    }
    let mut accepted_replies = Vec::new();
    for act in accept_msgs {
        if let Action::Send { to, message } = act {
            let target = if to == 2 { &mut r2 } else { &mut r3 };
            accepted_replies.extend(
                step_flush(target, Event::Received { from: 1, message })
                    .into_iter()
                    .map(|a| (to, a)),
            );
        }
    }
    for (from, act) in accepted_replies {
        if let Action::Send { to: 1, message } = act {
            let _ = step_flush(&mut r1, Event::Received { from, message });
        }
    }
    assert_eq!(r1.last_slot(), 1);

    for r in [&mut r1, &mut r2, &mut r3] {
        let _ = r.step(Event::Tick(12));
    }
    let read_acts = r1.step(Event::ReadIndex(ReadId::new(
        Worker { node: 1, boot: 1 },
        1,
    )));
    assert!(
        read_acts
            .iter()
            .any(|a| matches!(a, Action::ReadReady { at_slot: 1, .. })),
        "opt-in LeaderLease must serve ReadReady locally within active lease window"
    );
    assert!(
        !read_acts.iter().any(|a| matches!(
            a,
            Action::Send {
                message: Message::ReadHeartbeat { .. },
                ..
            }
        )),
        "opt-in LeaderLease must not send ReadHeartbeat during valid lease window"
    );

    let p3_acts = step_flush(
        &mut r3,
        Event::Received {
            from: 2,
            message: Message::Prepare {
                slot: 2,
                ballot: Ballot {
                    counter: 5,
                    node: 2,
                },
            },
        },
    );
    assert!(
        !p3_acts.iter().any(|a| matches!(
            a,
            Action::Send {
                message: Message::Promise { .. },
                ..
            }
        )),
        "follower 3 MUST hold off Prepare while leader 1's lease holdoff window is active"
    );
}

#[test]
fn cold_reads_must_not_complete_on_preexisting_local_commit() {
    let w1 = Worker { node: 1, boot: 1 };
    let mut r1 = Replica::open(w1, Durable::for_entities(1, VOTERS, 8, 2));

    // Pause right BEFORE voter 2's Accepted(1) arrives; first clear steady_ballot via Reject(slot=2),
    // then issue fresh ReadIndex(read_id) (queued in cold_reads), THEN deliver delayed Accepted(1)
    // which commits slot 1 with learned_from = None!
    let mut queue = r1.step(Event::Propose(Command::Barrier));
    let mut ballot = None;
    let mut promised_v2 = false;
    for _ in 0..32 {
        let mut next = Vec::new();
        for act in queue {
            match act {
                Action::Persist { id, .. } => {
                    next.extend(r1.step(Event::Persisted(id)));
                }
                Action::Send { to: 1, message } => {
                    next.extend(r1.step(Event::Received { from: 1, message }));
                }
                Action::Send {
                    to: 2,
                    message: Message::Prepare { ballot: b, .. },
                } => {
                    ballot = Some(b);
                    if !promised_v2 {
                        promised_v2 = true;
                        next.extend(r1.step(Event::Received {
                            from: 2,
                            message: Message::Promise {
                                slot: 1,
                                ballot: b,
                                accepted: Vec::new(),
                            },
                        }));
                    }
                }
                _ => {}
            }
        }
        queue = next;
    }
    let ballot = ballot.expect("prepare ballot");
    assert_eq!(r1.last_slot(), 0);

    // Higher ballot rejects node 1 on slot 1 (clearing steady_ballot as {2,3} move ahead).
    let _ = step_flush(
        &mut r1,
        Event::Received {
            from: 2,
            message: Message::Reject {
                slot: 1,
                ballot,
                promised: Ballot {
                    counter: 2,
                    node: 2,
                },
            },
        },
    );
    assert!(r1.steady_leader().is_none());

    // Brand-new ReadIndex arrives AFTER node 1 lost leadership -> enters cold_reads!
    let read_id = ReadId::new(w1, 99);
    let _ = step_flush(&mut r1, Event::ReadIndex(read_id));

    // Now the delayed Accepted(1, ballot) arrives and commits pre-existing slot 1 with learned_from=None!
    let finished = step_flush(
        &mut r1,
        Event::Received {
            from: 2,
            message: Message::Accepted { slot: 1, ballot },
        },
    );
    let stale_read_ready = finished
        .iter()
        .any(|a| matches!(a, Action::ReadReady { read_id: rid, at_slot: 1 } if *rid == read_id));
    assert!(
        !stale_read_ready,
        "cold_read issued AFTER losing leadership MUST NOT complete on pre-existing Commit(1)"
    );
}

#[test]
fn pipelined_phase1_adoption_must_not_commit_post_reconfig_slot_under_old_config() {
    let w1 = Worker { node: 1, boot: 1 };
    let mut d1 = Durable::for_entities(1, VOTERS, 8, 2);
    d1.apply_delta(WalDelta::Commit {
        slot: 1,
        proposal_id: ProposalId::new(w1, 1),
        command: Command::Barrier,
    });
    let mut r1 = Replica::open(w1, d1);

    let acts = step_flush(&mut r1, Event::Propose(Command::Barrier));
    let ballot = acts
        .iter()
        .find_map(|a| match a {
            Action::Send {
                message: Message::Prepare { ballot, .. },
                ..
            } => Some(*ballot),
            _ => None,
        })
        .expect("prepare ballot");

    let p2 = ProposalId::new(Worker { node: 2, boot: 1 }, 2);
    let p3 = ProposalId::new(Worker { node: 3, boot: 1 }, 3);
    let reconfig = Command::ReconfigureJoint {
        new_voters: vec![4, 5, 6],
    };
    let op_b = Command::enqueue(ChatKey::entity(7, 7), 77, b"post-reconfig".to_vec());

    let p_acts = step_flush(
        &mut r1,
        Event::Received {
            from: 2,
            message: Message::Promise {
                slot: 2,
                ballot,
                accepted: vec![
                    (
                        2,
                        Ballot {
                            counter: 1,
                            node: 2,
                        },
                        p2,
                        reconfig,
                    ),
                    (
                        3,
                        Ballot {
                            counter: 1,
                            node: 3,
                        },
                        p3,
                        op_b,
                    ),
                ],
            },
        },
    );

    let sent_slot3_accept = p_acts.iter().any(|a| {
        matches!(
            a,
            Action::Send {
                message: Message::Accept { slot: 3, .. },
                ..
            }
        )
    });
    assert!(
        !sent_slot3_accept,
        "Phase-1 adoption MUST stop at ReconfigureJoint (slot 2) and never Accept slot 3 under old Single([1,2,3])"
    );
}

#[test]
fn timeout_on_rejected_slot_must_not_retry_already_decided_pipeline_siblings() {
    let w1 = Worker { node: 1, boot: 1 };
    let mut r1 = Replica::open(w1, Durable::for_entities(1, VOTERS, 8, 2));

    let a1 = step_flush(&mut r1, Event::Propose(Command::Barrier));
    let b1 = a1
        .iter()
        .find_map(|a| match a {
            Action::Send {
                message: Message::Prepare { ballot, .. },
                ..
            } => Some(*ballot),
            _ => None,
        })
        .expect("b1");
    let _ = step_flush(
        &mut r1,
        Event::Received {
            from: 2,
            message: Message::Promise {
                slot: 1,
                ballot: b1,
                accepted: Vec::new(),
            },
        },
    );
    let _ = step_flush(
        &mut r1,
        Event::Received {
            from: 2,
            message: Message::Accepted {
                slot: 1,
                ballot: b1,
            },
        },
    );
    assert_eq!(r1.last_slot(), 1);
    assert_eq!(r1.steady_leader(), Some(b1));

    let cmd2 = Command::OpaqueLog {
        namespace: 1,
        payload: b"slot-2".to_vec(),
    };
    let cmd3 = Command::OpaqueLog {
        namespace: 1,
        payload: b"slot-3".to_vec(),
    };
    let a_s2 = step_flush(&mut r1, Event::Propose(cmd2));
    let timer_s2 = a_s2
        .iter()
        .find_map(|a| match a {
            Action::Schedule { id, .. } => Some(*id),
            _ => None,
        })
        .expect("timer for slot 2");
    let _ = step_flush(&mut r1, Event::Propose(cmd3.clone()));

    let _ = step_flush(
        &mut r1,
        Event::Received {
            from: 2,
            message: Message::Accepted {
                slot: 3,
                ballot: b1,
            },
        },
    );

    let _ = step_flush(
        &mut r1,
        Event::Received {
            from: 2,
            message: Message::Reject {
                slot: 2,
                ballot: b1,
                promised: Ballot {
                    counter: 5,
                    node: 2,
                },
            },
        },
    );
    let timeout_acts = step_flush(&mut r1, Event::Timeout(timer_s2));
    let retried_slot3 = timeout_acts
        .iter()
        .any(|a| matches!(a, Action::Retry(cmd) if *cmd == cmd3));
    assert!(
        !retried_slot3,
        "timeout() on rejected slot 2 MUST NOT emit Action::Retry for already-decided slot 3"
    );
}

#[test]
fn invalid_reconfigure_joint_must_not_brick_wal_and_zero_proposal_id_must_not_loop() {
    let w1 = Worker { node: 1, boot: 1 };
    let mut r1 = Replica::open(w1, Durable::for_entities(1, VOTERS, 8, 2));

    let bad_empty = Command::ReconfigureJoint {
        new_voters: Vec::new(),
    };
    let acts_empty = r1.step(Event::Propose(bad_empty));
    assert!(
        !acts_empty
            .iter()
            .any(|a| matches!(a, Action::Persist { .. })),
        "empty ReconfigureJoint must be rejected before writing to WAL"
    );

    let bad_dup = Command::ReconfigureJoint {
        new_voters: vec![1, 1, 2],
    };
    let acts_dup = r1.step(Event::Propose(bad_dup));
    assert!(
        !acts_dup.iter().any(|a| matches!(a, Action::Persist { .. })),
        "duplicate-voter ReconfigureJoint must be rejected before writing to WAL"
    );

    let single = [1_u64];
    let mut r_solo = Replica::open(w1, Durable::for_entities(1, single, 8, 2));
    let zero_acts = step_flush(
        &mut r_solo,
        Event::ProposeWithId {
            proposal_id: ProposalId::ZERO,
            command: Command::Barrier,
        },
    );
    let applied_count = zero_acts
        .iter()
        .filter(|a| matches!(a, Action::Applied { .. }))
        .count();
    assert!(
        applied_count <= 1 && r_solo.last_slot() <= 1,
        "ProposeWithId(ProposalId::ZERO) must not spin into infinite commits (applied={applied_count}, last_slot={})",
        r_solo.last_slot()
    );

    let mut r_max = Replica::open(w1, Durable::for_entities(1, VOTERS, 8, 2));
    let _ = step_flush(
        &mut r_max,
        Event::Received {
            from: 2,
            message: Message::Prepare {
                slot: 1,
                ballot: Ballot {
                    counter: u64::MAX,
                    node: 2,
                },
            },
        },
    );
    let _ = step_flush(&mut r_max, Event::Propose(Command::Barrier));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end ReadHeartbeat rejection and TransferLeadership regression"
)]
fn read_heartbeat_stale_ballot_must_reject_and_transfer_leadership_must_not_leak_reads() {
    let w1 = Worker { node: 1, boot: 1 };
    let w2 = Worker { node: 2, boot: 1 };
    let mut r1 = Replica::open(w1, Durable::for_entities(1, VOTERS, 8, 2));
    let mut r2 = Replica::open(w2, Durable::for_entities(2, VOTERS, 8, 2));

    let _ = step_flush(
        &mut r2,
        Event::Received {
            from: 3,
            message: Message::Prepare {
                slot: 1,
                ballot: Ballot {
                    counter: 5,
                    node: 3,
                },
            },
        },
    );

    let hb_acts = step_flush(
        &mut r2,
        Event::Received {
            from: 1,
            message: Message::ReadHeartbeat {
                ballot: Ballot {
                    counter: 1,
                    node: 1,
                },
                read_id: ReadId::new(w1, 1),
                commit_slot: 0,
            },
        },
    );
    assert!(
        hb_acts.iter().any(|a| matches!(
            a,
            Action::Send {
                to: 1,
                message: Message::Reject {
                    promised: Ballot {
                        counter: 5,
                        node: 3
                    },
                    ..
                }
            }
        )),
        "follower with disk.promised > ballot MUST reply Reject to stale ReadHeartbeat"
    );

    let a1 = step_flush(&mut r1, Event::Propose(Command::Barrier));
    let b1 = a1
        .iter()
        .find_map(|a| match a {
            Action::Send {
                message: Message::Prepare { ballot, .. },
                ..
            } => Some(*ballot),
            _ => None,
        })
        .expect("b1");
    let _ = step_flush(
        &mut r1,
        Event::Received {
            from: 2,
            message: Message::Promise {
                slot: 1,
                ballot: b1,
                accepted: Vec::new(),
            },
        },
    );
    let _ = step_flush(
        &mut r1,
        Event::Received {
            from: 2,
            message: Message::Accepted {
                slot: 1,
                ballot: b1,
            },
        },
    );
    let rid = ReadId::new(w1, 42);
    let _ = r1.step(Event::ReadIndex(rid));
    let _ = r1.step(Event::TransferLeadership(2));

    let a2 = step_flush(&mut r1, Event::Propose(Command::Barrier));
    let b2 = a2
        .iter()
        .find_map(|a| match a {
            Action::Send {
                message: Message::Prepare { ballot, .. },
                ..
            } => Some(*ballot),
            _ => None,
        })
        .expect("b2");
    let _ = step_flush(
        &mut r1,
        Event::Received {
            from: 2,
            message: Message::Promise {
                slot: 2,
                ballot: b2,
                accepted: Vec::new(),
            },
        },
    );
    let done = step_flush(
        &mut r1,
        Event::Received {
            from: 2,
            message: Message::Accepted {
                slot: 2,
                ballot: b2,
            },
        },
    );
    assert!(
        done.iter()
            .any(|a| matches!(a, Action::ReadReady { read_id, .. } if *read_id == rid)),
        "TransferLeadership must transfer pending_reads to cold_reads instead of leaking them forever"
    );
}

fn apply_solo(r: &mut Replica, cmd: Command) -> Outcome {
    let acts = step_flush(r, Event::Propose(cmd));
    acts.into_iter()
        .find_map(|a| match a {
            Action::Applied { outcome, .. } => Some(outcome),
            _ => None,
        })
        .expect("applied outcome")
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end chat receipt pruning, DLQ replay, ClaimIntent and Ack epoch regression"
)]
fn chat_prune_receipts_replay_dlq_claim_intent_and_ack_epoch_safety() {
    let w1 = Worker { node: 1, boot: 1 };
    let w2 = Worker { node: 2, boot: 1 };
    let mut r = Replica::open(w1, Durable::for_entities(1, [1_u64], 8, 2));
    let key = ChatKey::entity(1, 1);

    assert_eq!(
        apply_solo(
            &mut r,
            Command::enqueue(key.clone(), 10, b"payload-10".to_vec())
        ),
        Outcome::Admitted(1)
    );
    let Outcome::Owned(o1) = apply_solo(
        &mut r,
        Command::Claim {
            key: key.clone(),
            worker: w1,
        },
    ) else {
        panic!("claim");
    };
    let dlq_out = apply_solo(
        &mut r,
        Command::DeadLetterHead {
            key: key.clone(),
            owner: o1,
            seq: 1,
            reason: b"bad payload".to_vec(),
            operator: String::from("ops"),
        },
    );
    let Outcome::DeadLettered { id: dlq_id } = dlq_out else {
        panic!("expected DeadLettered, got {dlq_out:?}");
    };
    let _ = apply_solo(
        &mut r,
        Command::PruneReceipts {
            bot: key.bot,
            entity: Some((key.chat, key.scope.clone())),
            up_to_update_id_exclusive: 100,
        },
    );
    let _ = apply_solo(
        &mut r,
        Command::ReplayDeadLetter {
            key: key.clone(),
            owner: o1,
            dead_letter_id: dlq_id,
        },
    );
    let re_admit = apply_solo(
        &mut r,
        Command::enqueue(key.clone(), 10, b"payload-10".to_vec()),
    );
    assert!(
        matches!(re_admit, Outcome::Duplicate(_)),
        "PruneReceipts must not drop receipts for dead-lettered updates (got {re_admit:?})"
    );

    let Outcome::Begun(ticket) = apply_solo(
        &mut r,
        Command::Begin {
            key: key.clone(),
            owner: o1,
            seq: 2,
        },
    ) else {
        panic!("begin");
    };
    assert_eq!(
        apply_solo(
            &mut r,
            Command::Finish {
                ticket,
                snapshot: b"snap".to_vec(),
                intents: vec![b"send-1".to_vec()],
            },
        ),
        Outcome::Finished
    );
    assert_eq!(
        apply_solo(
            &mut r,
            Command::ClaimIntent {
                key: key.clone(),
                owner: o1,
                seq: 2,
                index: 0,
            },
        ),
        Outcome::IntentClaimed
    );
    let retry_claim = apply_solo(
        &mut r,
        Command::ClaimIntent {
            key: key.clone(),
            owner: o1,
            seq: 2,
            index: 0,
        },
    );
    assert_eq!(
        retry_claim,
        Outcome::IntentClaimed,
        "same-owner retry of ClaimIntent must be idempotent, not poison intent into Unknown"
    );
    assert!(
        matches!(
            r.machine().chat(&key).expect("chat").outbox[0].state,
            IntentState::Claimed { .. }
        ),
        "head intent must stay Claimed after same-owner ClaimIntent retry"
    );

    let _ = apply_solo(
        &mut r,
        Command::Drain {
            key: key.clone(),
            owner: o1,
            to: w2,
        },
    );
    let Outcome::Owned(o2) = apply_solo(
        &mut r,
        Command::Activate {
            key: key.clone(),
            owner: o1,
            to: w2,
            done: 2,
        },
    ) else {
        panic!("activate");
    };
    let cross_owner_ack = apply_solo(
        &mut r,
        Command::Ack {
            key: key.clone(),
            owner: o2,
            seq: 2,
            index: 0,
        },
    );
    assert_ne!(
        cross_owner_ack,
        Outcome::Acknowledged,
        "new owner o2 must not Ack an intent still Claimed by prior owner o1's epoch"
    );
}
