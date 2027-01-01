//! Concrete execution trace exporter for automated TLA+ `TraceSpec` refinement
//! (`cargo relega tla --trace`).
//!
//! Runs the REAL `relega_cluster::Replica` and `relega_cluster::Machine` without any
//! `cfg(test)` hooks inside library code, emitting NDJSON transition traces verified by TLC
//! against `RelegaConsensusTrace.tla` and `RelegaOwnershipTrace.tla`.

use std::collections::VecDeque;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use relega_cluster::{
    Action, ChatKey, Command, Durable, Event, Machine, Message, NodeId, Outcome, ReadId, Rejection,
    Replica, ReplicaConfig, Worker,
};

const VOTERS: [NodeId; 3] = [1, 2, 3];

fn label_for_command(cmd: &Command) -> &'static str {
    match cmd {
        Command::Admit { update_id: 2, .. } => "v2",
        Command::Admit { update_id: 3, .. } => "v3",
        _ => "v1",
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "formats one canonical NDJSON consensus transition record"
)]
fn push_consensus_line(
    out: &mut String,
    step: &mut usize,
    action: &str,
    node: NodeId,
    slot: u64,
    ballot_c: u64,
    ballot_n: NodeId,
    val: &str,
    disks: &[Durable; 3],
) {
    *step += 1;
    let l1 = disks[0].log().len();
    let l2 = disks[1].log().len();
    let l3 = disks[2].log().len();
    let p1 = disks[0].promised().map_or(0, |b| b.counter);
    let p2 = disks[1].promised().map_or(0, |b| b.counter);
    let p3 = disks[2].promised().map_or(0, |b| b.counter);
    let _ = writeln!(
        out,
        "{{\"step\":{step},\"action\":\"{action}\",\"node\":{node},\"slot\":{slot},\"ballot_c\":{ballot_c},\"ballot_n\":{ballot_n},\"val\":\"{val}\",\"log_lens\":[{l1},{l2},{l3}],\"promised_c\":[{p1},{p2},{p3}]}}"
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "drives real 3-voter pipelined Replica across Prepare/Accept/SteadyAccept/ReadIndex/Crash/Restart"
)]
fn emit_consensus_trace() -> String {
    let cfg = ReplicaConfig {
        pipeline_window: 2,
        ..ReplicaConfig::default()
    };
    let mut disks = [
        Durable::for_entities(1, VOTERS, 8, 2),
        Durable::for_entities(2, VOTERS, 8, 2),
        Durable::for_entities(3, VOTERS, 8, 2),
    ];
    let mut replicas: [Option<Replica>; 3] = [
        Some(Replica::open_with_config(
            Worker { node: 1, boot: 1 },
            disks[0].clone(),
            cfg,
        )),
        Some(Replica::open_with_config(
            Worker { node: 2, boot: 1 },
            disks[1].clone(),
            cfg,
        )),
        Some(Replica::open_with_config(
            Worker { node: 3, boot: 1 },
            disks[2].clone(),
            cfg,
        )),
    ];

    let mut ndjson = String::new();
    let mut step = 0_usize;
    let mut net_q: VecDeque<(NodeId, NodeId, Message)> = VecDeque::new();
    let mut steady_established = false;
    let mut decided_slots: [[bool; 4]; 3] = [[false; 4]; 3];

    let key = ChatKey::entity(1, 1);
    let cmd1 = Command::enqueue(key.clone(), 1, b"v1".to_vec());
    let cmd2 = Command::enqueue(key.clone(), 2, b"v2".to_vec());
    let cmd3 = Command::enqueue(key, 3, b"v3".to_vec());

    let drive = |idx: usize,
                 ev: Event,
                 replicas: &mut [Option<Replica>; 3],
                 disks: &mut [Durable; 3],
                 net_q: &mut VecDeque<(NodeId, NodeId, Message)>,
                 ndjson: &mut String,
                 step: &mut usize,
                 steady_established: &mut bool,
                 decided_slots: &mut [[bool; 4]; 3]| {
        let node = VOTERS[idx];
        let mut work = VecDeque::new();
        work.push_back(ev);
        while let Some(cur_ev) = work.pop_front() {
            let is_learn_ev = matches!(
                cur_ev,
                Event::Received {
                    message: Message::Learn { .. },
                    ..
                }
            );
            let prev_log_len = disks[idx].log().len();
            let Some(rep) = replicas[idx].as_mut() else {
                continue;
            };
            let actions = rep.step(cur_ev);
            let mut deferred_sends = Vec::new();
            for act in actions {
                match act {
                    Action::Persist { id, delta } => {
                        disks[idx].apply_delta(delta);
                        work.push_back(Event::Persisted(id));
                    }
                    Action::Send { to, message } => {
                        deferred_sends.push((to, message));
                    }
                    Action::ReadReady { .. } => {
                        push_consensus_line(
                            ndjson,
                            step,
                            "ReadIndex",
                            node,
                            0,
                            0,
                            0,
                            "NoVal",
                            disks,
                        );
                    }
                    Action::Schedule { .. }
                    | Action::Applied { .. }
                    | Action::SnapshotInstalled { .. }
                    | Action::LeadershipTransferred { .. }
                    | Action::Retry(_)
                    | Action::Halted => {}
                }
            }
            let new_log_len = disks[idx].log().len();
            if new_log_len > prev_log_len {
                for s_idx in prev_log_len..new_log_len {
                    let s = u64::try_from(s_idx + 1).expect("slot");
                    let val = label_for_command(&disks[idx].log()[s_idx]);
                    if !decided_slots[idx][s_idx + 1] {
                        decided_slots[idx][s_idx + 1] = true;
                        let action_name = if is_learn_ev { "HandleLearn" } else { "Decide" };
                        let (bc, bn) = disks[idx]
                            .promised()
                            .map_or((0, 0), |b| (b.counter, b.node));
                        push_consensus_line(ndjson, step, action_name, node, s, bc, bn, val, disks);
                    }
                }
            }

            let mut saw_prepare = false;
            let mut saw_accept: Option<(u64, u64, NodeId, &'static str)> = None;
            let mut saw_promise: Option<(u64, u64, NodeId)> = None;
            let mut saw_accepted: Option<(u64, u64, NodeId, &'static str)> = None;
            for (to, msg) in deferred_sends {
                match &msg {
                    Message::Prepare { slot, ballot } => {
                        if !saw_prepare {
                            saw_prepare = true;
                            push_consensus_line(
                                ndjson,
                                step,
                                "SendPrepare",
                                node,
                                *slot,
                                ballot.counter,
                                ballot.node,
                                "NoVal",
                                disks,
                            );
                        }
                    }
                    Message::Promise { slot, ballot, .. } => {
                        if saw_promise.is_none() {
                            saw_promise = Some((*slot, ballot.counter, ballot.node));
                        }
                    }
                    Message::Accept {
                        slot,
                        ballot,
                        command,
                        ..
                    } => {
                        if saw_accept.is_none() {
                            saw_accept = Some((
                                *slot,
                                ballot.counter,
                                ballot.node,
                                label_for_command(command),
                            ));
                        }
                    }
                    Message::Accepted { slot, ballot, .. } if saw_accepted.is_none() => {
                        saw_accepted = Some((*slot, ballot.counter, ballot.node, "v1"));
                    }
                    _ => {}
                }
                net_q.push_back((node, to, msg));
            }
            if let Some((slot, bc, bn)) = saw_promise {
                push_consensus_line(
                    ndjson,
                    step,
                    "HandlePrepare",
                    node,
                    slot,
                    bc,
                    bn,
                    "NoVal",
                    disks,
                );
            }
            if let Some((slot, bc, bn, val)) = saw_accept {
                let act_name = if *steady_established && slot > 1 {
                    "SendSteadyAccept"
                } else {
                    *steady_established = true;
                    "SendAccept"
                };
                push_consensus_line(ndjson, step, act_name, node, slot, bc, bn, val, disks);
            }
            if let Some((slot, bc, bn, val)) = saw_accepted {
                push_consensus_line(ndjson, step, "HandleAccept", node, slot, bc, bn, val, disks);
            }
        }
    };

    // Phase 1: Leader 1 proposes slot 1 (Prepare -> Promise -> Accept -> Accepted -> Decide -> Learn).
    drive(
        0,
        Event::Propose(cmd1),
        &mut replicas,
        &mut disks,
        &mut net_q,
        &mut ndjson,
        &mut step,
        &mut steady_established,
        &mut decided_slots,
    );
    while let Some((from, to, msg)) = net_q.pop_front() {
        let to_idx = usize::try_from(to - 1).expect("idx");
        drive(
            to_idx,
            Event::Received { from, message: msg },
            &mut replicas,
            &mut disks,
            &mut net_q,
            &mut ndjson,
            &mut step,
            &mut steady_established,
            &mut decided_slots,
        );
    }
    assert_eq!(disks[0].log().len(), 1);
    assert_eq!(disks[1].log().len(), 1);
    assert_eq!(disks[2].log().len(), 1);

    // Phase 2: Crash voter 3, then pipeline slots 2 & 3 on steady leader 1 (window=2, 1-RTT SendSteadyAccept!).
    replicas[2] = None;
    push_consensus_line(&mut ndjson, &mut step, "Crash", 3, 0, 0, 0, "NoVal", &disks);

    drive(
        0,
        Event::Propose(cmd2),
        &mut replicas,
        &mut disks,
        &mut net_q,
        &mut ndjson,
        &mut step,
        &mut steady_established,
        &mut decided_slots,
    );
    drive(
        0,
        Event::Propose(cmd3),
        &mut replicas,
        &mut disks,
        &mut net_q,
        &mut ndjson,
        &mut step,
        &mut steady_established,
        &mut decided_slots,
    );
    while let Some((from, to, msg)) = net_q.pop_front() {
        let to_idx = usize::try_from(to - 1).expect("idx");
        if replicas[to_idx].is_some() {
            drive(
                to_idx,
                Event::Received { from, message: msg },
                &mut replicas,
                &mut disks,
                &mut net_q,
                &mut ndjson,
                &mut step,
                &mut steady_established,
                &mut decided_slots,
            );
        }
    }
    assert_eq!(disks[0].log().len(), 3);
    assert_eq!(disks[1].log().len(), 3);
    assert_eq!(disks[2].log().len(), 1);

    // Phase 3: Linearizable clock-free quorum ReadIndex on steady leader 1!
    drive(
        0,
        Event::ReadIndex(ReadId::new(Worker { node: 1, boot: 1 }, 1)),
        &mut replicas,
        &mut disks,
        &mut net_q,
        &mut ndjson,
        &mut step,
        &mut steady_established,
        &mut decided_slots,
    );
    while let Some((from, to, msg)) = net_q.pop_front() {
        let to_idx = usize::try_from(to - 1).expect("idx");
        if replicas[to_idx].is_some() {
            drive(
                to_idx,
                Event::Received { from, message: msg },
                &mut replicas,
                &mut disks,
                &mut net_q,
                &mut ndjson,
                &mut step,
                &mut steady_established,
                &mut decided_slots,
            );
        }
    }

    // Phase 4: Restart voter 3 and catch up slots 2 & 3 via Learn!
    replicas[2] = Some(Replica::open_with_config(
        Worker { node: 3, boot: 2 },
        disks[2].clone(),
        cfg,
    ));
    push_consensus_line(
        &mut ndjson,
        &mut step,
        "Restart",
        3,
        0,
        0,
        0,
        "NoVal",
        &disks,
    );
    drive(
        2,
        Event::Sync,
        &mut replicas,
        &mut disks,
        &mut net_q,
        &mut ndjson,
        &mut step,
        &mut steady_established,
        &mut decided_slots,
    );
    while let Some((from, to, msg)) = net_q.pop_front() {
        let to_idx = usize::try_from(to - 1).expect("idx");
        drive(
            to_idx,
            Event::Received { from, message: msg },
            &mut replicas,
            &mut disks,
            &mut net_q,
            &mut ndjson,
            &mut step,
            &mut steady_established,
            &mut decided_slots,
        );
    }
    assert_eq!(disks[2].log().len(), 3);
    ndjson
}

fn worker_label(node: NodeId) -> &'static str {
    if node == 1 { "A" } else { "B" }
}

#[expect(
    clippy::too_many_arguments,
    reason = "formats one canonical NDJSON ownership transition record"
)]
fn push_ownership_line(
    out: &mut String,
    step: &mut usize,
    action: &str,
    worker: &str,
    seq: u64,
    idemp: bool,
    machine: &Machine,
    key: &ChatKey,
    max_attempts: u32,
) {
    *step += 1;
    let chat = machine.chat(key);
    let (owner_w, owner_epoch) = chat
        .and_then(|c| c.owner)
        .map_or(("NONE", 0), |o| (worker_label(o.worker.node), o.epoch));
    let done = chat.map_or(0, |c| c.done);
    let exhausted = chat
        .is_some_and(|c| !c.inbox.is_empty() && c.running.is_none() && c.attempts >= max_attempts);
    let dead_letters = chat.map_or(0, |c| c.dead_letters.len());
    let outbox_len = chat.map_or(0, |c| c.outbox.len());
    let _ = writeln!(
        out,
        "{{\"step\":{step},\"action\":\"{action}\",\"worker\":\"{worker}\",\"seq\":{seq},\"idemp\":{idemp},\"owner_w\":\"{owner_w}\",\"owner_epoch\":{owner_epoch},\"done\":{done},\"exhausted\":{exhausted},\"dead_letters\":{dead_letters},\"outbox_len\":{outbox_len}}}"
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "exercises complete ownership, handoff, replicated claim/Rejected/Unknown, and Exhausted/DeadLetterHead trace"
)]
fn emit_ownership_trace() -> String {
    let max_attempts = 2_u32;
    let mut m = Machine::for_entities(8, max_attempts);
    let key = ChatKey::entity(1, 42);
    let worker_a = Worker { node: 1, boot: 1 };
    let worker_b = Worker { node: 2, boot: 1 };
    let mut out = String::new();
    let mut step = 0_usize;

    // 1. Admit two inputs.
    assert!(matches!(
        m.apply(&Command::enqueue(key.clone(), 1, b"m1".to_vec())),
        Outcome::Admitted(1)
    ));
    push_ownership_line(
        &mut out,
        &mut step,
        "Admit",
        "NONE",
        1,
        false,
        &m,
        &key,
        max_attempts,
    );
    assert!(matches!(
        m.apply(&Command::enqueue(key.clone(), 2, b"m2".to_vec())),
        Outcome::Admitted(2)
    ));
    push_ownership_line(
        &mut out,
        &mut step,
        "Admit",
        "NONE",
        2,
        false,
        &m,
        &key,
        max_attempts,
    );

    // 2. Claim("A").
    let Outcome::Owned(mut owner) = m.apply(&Command::Claim {
        key: key.clone(),
        worker: worker_a,
    }) else {
        panic!("claim A");
    };
    push_ownership_line(
        &mut out,
        &mut step,
        "Claim",
        "A",
        0,
        false,
        &m,
        &key,
        max_attempts,
    );

    // 3. Begin -> Fail -> Begin -> Fail (triggers Exhausted at max_attempts = 2!).
    for _ in 0..2 {
        let Outcome::Begun(ticket) = m.apply(&Command::Begin {
            key: key.clone(),
            owner,
            seq: 1,
        }) else {
            panic!("begin seq 1");
        };
        push_ownership_line(
            &mut out,
            &mut step,
            "Begin",
            "A",
            1,
            false,
            &m,
            &key,
            max_attempts,
        );
        let Outcome::Owned(bumped) = m.apply(&Command::Fail {
            ticket,
            reason: b"transient".to_vec(),
        }) else {
            panic!("fail seq 1");
        };
        owner = bumped;
        push_ownership_line(
            &mut out,
            &mut step,
            "Fail",
            "A",
            1,
            false,
            &m,
            &key,
            max_attempts,
        );
    }
    assert_eq!(
        m.apply(&Command::Begin {
            key: key.clone(),
            owner,
            seq: 1,
        }),
        Outcome::Rejected(Rejection::Exhausted)
    );

    // 4. ResetAttempts -> Begin -> Finish (non-idempotent outbox effect).
    assert_eq!(
        m.apply(&Command::ResetAttempts {
            key: key.clone(),
            owner,
            seq: 1,
            operator: String::from("ops-admin"),
        }),
        Outcome::AttemptsReset
    );
    push_ownership_line(
        &mut out,
        &mut step,
        "ResetAttempts",
        "A",
        1,
        false,
        &m,
        &key,
        max_attempts,
    );
    let Outcome::Begun(ticket) = m.apply(&Command::Begin {
        key: key.clone(),
        owner,
        seq: 1,
    }) else {
        panic!("begin after reset");
    };
    push_ownership_line(
        &mut out,
        &mut step,
        "Begin",
        "A",
        1,
        false,
        &m,
        &key,
        max_attempts,
    );
    assert_eq!(
        m.apply(&Command::Finish {
            ticket,
            snapshot: b"s1".to_vec(),
            intents: vec![b"charge-card".to_vec()],
        }),
        Outcome::Finished
    );
    push_ownership_line(
        &mut out,
        &mut step,
        "Finish",
        "A",
        1,
        false,
        &m,
        &key,
        max_attempts,
    );

    // 5. ClaimIntent -> ReleaseIntentClaim (DeliveryOutcome::Rejected without Unknown!).
    assert_eq!(
        m.apply(&Command::ClaimIntent {
            key: key.clone(),
            owner,
            seq: 1,
            index: 0,
        }),
        Outcome::IntentClaimed
    );
    push_ownership_line(
        &mut out,
        &mut step,
        "ClaimIntent",
        "A",
        1,
        false,
        &m,
        &key,
        max_attempts,
    );
    assert_eq!(
        m.apply(&Command::ReleaseIntentClaim {
            key: key.clone(),
            owner,
            seq: 1,
            index: 0,
            reason: String::from("429 rate-limited"),
        }),
        Outcome::IntentReleased
    );
    push_ownership_line(
        &mut out,
        &mut step,
        "ReleaseRejectedIntent",
        "A",
        1,
        false,
        &m,
        &key,
        max_attempts,
    );

    // 6. ClaimIntent -> MarkIntentUnknown -> Recover("B") -> ReconcileIntent(confirmed_delivered = true)!
    assert_eq!(
        m.apply(&Command::ClaimIntent {
            key: key.clone(),
            owner,
            seq: 1,
            index: 0,
        }),
        Outcome::IntentClaimed
    );
    push_ownership_line(
        &mut out,
        &mut step,
        "ClaimIntent",
        "A",
        1,
        false,
        &m,
        &key,
        max_attempts,
    );
    assert!(matches!(
        m.apply(&Command::MarkIntentUnknown {
            key: key.clone(),
            owner,
            seq: 1,
            index: 0,
            cause: String::from("timeout"),
        }),
        Outcome::IntentUnknown { .. }
    ));
    push_ownership_line(
        &mut out,
        &mut step,
        "DeliverAmbiguousOrFailover",
        "A",
        1,
        false,
        &m,
        &key,
        max_attempts,
    );

    let Outcome::Owned(owner_b) = m.apply(&Command::Recover {
        key: key.clone(),
        owner,
        to: worker_b,
        done: 1,
    }) else {
        panic!("recover to B");
    };
    owner = owner_b;
    push_ownership_line(
        &mut out,
        &mut step,
        "Recover",
        "B",
        1,
        false,
        &m,
        &key,
        max_attempts,
    );

    assert_eq!(
        m.apply(&Command::ReconcileIntent {
            key: key.clone(),
            owner,
            seq: 1,
            index: 0,
            confirmed_delivered: true,
            operator: String::from("ops-admin"),
        }),
        Outcome::Acknowledged
    );
    push_ownership_line(
        &mut out,
        &mut step,
        "ReconcileUnknownConfirm",
        "B",
        1,
        false,
        &m,
        &key,
        max_attempts,
    );

    // 7. Exhaust seq 2 -> DeadLetterHead -> Drain("A") -> Activate!
    for _ in 0..2 {
        let Outcome::Begun(t2) = m.apply(&Command::Begin {
            key: key.clone(),
            owner,
            seq: 2,
        }) else {
            panic!("begin seq 2");
        };
        push_ownership_line(
            &mut out,
            &mut step,
            "Begin",
            "B",
            2,
            false,
            &m,
            &key,
            max_attempts,
        );
        let Outcome::Owned(bumped) = m.apply(&Command::Fail {
            ticket: t2,
            reason: b"poison".to_vec(),
        }) else {
            panic!("fail seq 2");
        };
        owner = bumped;
        push_ownership_line(
            &mut out,
            &mut step,
            "Fail",
            "B",
            2,
            false,
            &m,
            &key,
            max_attempts,
        );
    }
    assert!(matches!(
        m.apply(&Command::DeadLetterHead {
            key: key.clone(),
            owner,
            seq: 2,
            reason: b"poison".to_vec(),
            operator: String::from("ops-admin"),
        }),
        Outcome::DeadLettered { .. }
    ));
    push_ownership_line(
        &mut out,
        &mut step,
        "DeadLetterHead",
        "B",
        2,
        false,
        &m,
        &key,
        max_attempts,
    );

    assert_eq!(
        m.apply(&Command::Drain {
            key: key.clone(),
            owner,
            to: worker_a,
        }),
        Outcome::Draining
    );
    push_ownership_line(
        &mut out,
        &mut step,
        "Drain",
        "A",
        2,
        false,
        &m,
        &key,
        max_attempts,
    );
    let Outcome::Owned(_) = m.apply(&Command::Activate {
        key: key.clone(),
        owner,
        to: worker_a,
        done: 2,
    }) else {
        panic!("activate A");
    };
    push_ownership_line(
        &mut out,
        &mut step,
        "Activate",
        "A",
        2,
        false,
        &m,
        &key,
        max_attempts,
    );
    out
}

#[test]
fn export_tla_refinement_traces() {
    let consensus_ndjson = emit_consensus_trace();
    let ownership_ndjson = emit_ownership_trace();
    assert!(
        consensus_ndjson.contains("\"SendSteadyAccept\""),
        "consensus trace must exercise pipelined 1-RTT SendSteadyAccept"
    );
    assert!(
        consensus_ndjson.contains("\"ReadIndex\""),
        "consensus trace must exercise linearizable ReadIndex"
    );
    assert!(
        ownership_ndjson.contains("\"ReleaseRejectedIntent\"")
            && ownership_ndjson.contains("\"DeadLetterHead\""),
        "ownership trace must exercise Rejected release and Exhausted DeadLetterHead"
    );

    if let Ok(dir) = env::var("RELEGA_TLA_TRACE_DIR") {
        let dir_path = PathBuf::from(dir);
        fs::create_dir_all(&dir_path).expect("create trace dir");
        fs::write(dir_path.join("consensus_trace.ndjson"), &consensus_ndjson)
            .expect("write consensus_trace.ndjson");
        fs::write(dir_path.join("ownership_trace.ndjson"), &ownership_ndjson)
            .expect("write ownership_trace.ndjson");
    }
}
