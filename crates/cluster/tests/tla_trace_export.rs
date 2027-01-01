//! Strict full-state concrete execution trace exporter for automated TLA+ `TraceSpec`
//! refinement (`cargo relega tla --trace`).
//!
//! Runs the REAL `relega_cluster::Replica` and `relega_cluster::Machine` without any
//! `cfg(test)` hooks inside library code, emitting NDJSON transition traces with FULL
//! post-state verification (exact log contents, `(counter, node)` promised ballot,
//! multi-slot `accepted_window`, volatile `steadyBallot`, and `lastSteadySlot`) across:
//! - multi-leader proposer duels + `Reject` preemption,
//! - read-only `PreVote` (`PrePrepare`/`PrePromise`),
//! - barrier `cold_reads` + async `ReadHeartbeat`/`ReadHeartbeatAck`,
//! - pipelined 1-RTT `SendSteadyAccept` + out-of-order `decided_buffer`,
//! - `TransferLeadership` + `Crash` + `Restart` + `HandleLearn` catch-up.

use std::collections::VecDeque;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use relega_cluster::{
    Action, ChatKey, Command, Durable, Event, Machine, Message, NodeId, Outcome, ReadId, Rejection,
    Replica, ReplicaConfig, TimerId, Worker,
};

const VOTERS: [NodeId; 3] = [1, 2, 3];
const MAX_TRACE_SLOT: usize = 3;

fn label_for_command(cmd: &Command) -> &'static str {
    match cmd {
        Command::Admit { update_id: 2, .. } => "v2",
        Command::Admit { update_id: 3, .. } => "v3",
        _ => "v1",
    }
}

fn format_logs_json(disks: &[Durable; 3]) -> String {
    let mut parts = Vec::with_capacity(3);
    for d in disks {
        let items: Vec<String> = d
            .log()
            .iter()
            .map(|c| format!("\"{}\"", label_for_command(c)))
            .collect();
        parts.push(format!("[{}]", items.join(",")));
    }
    format!("[{}]", parts.join(","))
}

fn format_accepted_json(disks: &[Durable; 3]) -> String {
    let mut per_node = Vec::with_capacity(3);
    for d in disks {
        let mut slots = Vec::with_capacity(MAX_TRACE_SLOT);
        for s in 1..=MAX_TRACE_SLOT {
            let c = d
                .accepted_for_slot(s as u64)
                .map_or(0, |(ballot, _, _)| ballot.counter);
            slots.push(c.to_string());
        }
        per_node.push(format!("[{}]", slots.join(",")));
    }
    format!("[{}]", per_node.join(","))
}

#[expect(
    clippy::too_many_arguments,
    reason = "formats one canonical full-state NDJSON consensus transition record"
)]
fn push_consensus_line(
    out: &mut String,
    step: &mut usize,
    action: &str,
    node: NodeId,
    target: NodeId,
    slot: u64,
    ballot_c: u64,
    ballot_n: NodeId,
    val: &str,
    disks: &[Durable; 3],
    replicas: &[Option<Replica>; 3],
) {
    *step += 1;
    let logs = format_logs_json(disks);
    let pc = [
        disks[0].promised().map_or(0, |b| b.counter),
        disks[1].promised().map_or(0, |b| b.counter),
        disks[2].promised().map_or(0, |b| b.counter),
    ];
    let pn = [
        disks[0].promised().map_or(0, |b| b.node),
        disks[1].promised().map_or(0, |b| b.node),
        disks[2].promised().map_or(0, |b| b.node),
    ];
    let acc = format_accepted_json(disks);
    let sc = [
        replicas[0]
            .as_ref()
            .and_then(Replica::steady_ballot)
            .map_or(0, |b| b.counter),
        replicas[1]
            .as_ref()
            .and_then(Replica::steady_ballot)
            .map_or(0, |b| b.counter),
        replicas[2]
            .as_ref()
            .and_then(Replica::steady_ballot)
            .map_or(0, |b| b.counter),
    ];
    let sn = [
        replicas[0]
            .as_ref()
            .and_then(Replica::steady_ballot)
            .map_or(0, |b| b.node),
        replicas[1]
            .as_ref()
            .and_then(Replica::steady_ballot)
            .map_or(0, |b| b.node),
        replicas[2]
            .as_ref()
            .and_then(Replica::steady_ballot)
            .map_or(0, |b| b.node),
    ];
    let ls = [
        replicas[0].as_ref().map_or(0, Replica::last_steady_slot),
        replicas[1].as_ref().map_or(0, Replica::last_steady_slot),
        replicas[2].as_ref().map_or(0, Replica::last_steady_slot),
    ];
    let _ = writeln!(
        out,
        "{{\"step\":{step},\"action\":\"{action}\",\"node\":{node},\"target\":{target},\"slot\":{slot},\"ballot_c\":{ballot_c},\"ballot_n\":{ballot_n},\"val\":\"{val}\",\"logs\":{logs},\"promised_c\":[{},{},{}],\"promised_n\":[{},{},{}],\"accepted_c\":{acc},\"steady_c\":[{},{},{}],\"steady_n\":[{},{},{}],\"last_steady\":[{},{},{}]}}",
        pc[0],
        pc[1],
        pc[2],
        pn[0],
        pn[1],
        pn[2],
        sc[0],
        sc[1],
        sc[2],
        sn[0],
        sn[1],
        sn[2],
        ls[0],
        ls[1],
        ls[2]
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "drives real 3-voter pipelined Replica across multi-leader duel, Reject, cold_reads, async ReadHeartbeat, TransferLeadership, and Crash/Restart"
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
    let mut decided_slots: [[bool; 4]; 3] = [[false; 4]; 3];
    let mut steady_sent_once: [bool; 3] = [false; 3];
    let mut cold_read_ids: [Option<ReadId>; 3] = [None; 3];
    let mut timers: [VecDeque<TimerId>; 3] = [VecDeque::new(), VecDeque::new(), VecDeque::new()];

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
                 decided_slots: &mut [[bool; 4]; 3],
                 steady_sent_once: &mut [bool; 3],
                 cold_read_ids: &mut [Option<ReadId>; 3],
                 timers: &mut [VecDeque<TimerId>; 3]| {
        let node = VOTERS[idx];
        let is_learn_ev = matches!(
            ev,
            Event::Received {
                message: Message::Learn { .. },
                ..
            }
        );
        let is_reject_ev = matches!(
            ev,
            Event::Received {
                message: Message::Reject { .. },
                ..
            }
        );
        let incoming_prepare = match &ev {
            Event::Received {
                message: Message::Prepare { slot, ballot },
                ..
            } => Some((*slot, ballot.counter, ballot.node)),
            _ => None,
        };
        let incoming_accept = match &ev {
            Event::Received {
                message: Message::Accept { slot, ballot, .. },
                ..
            } => Some((*slot, ballot.counter, ballot.node)),
            _ => None,
        };
        let incoming_rhb = matches!(
            ev,
            Event::Received {
                message: Message::ReadHeartbeat { .. },
                ..
            }
        );
        let incoming_read_id = match &ev {
            Event::ReadIndex(rid) => Some(*rid),
            _ => None,
        };
        let mut work = VecDeque::new();
        work.push_back(ev);
        let mut handled_reject = false;
        while let Some(cur_ev) = work.pop_front() {
            let had_steady_before = replicas[idx]
                .as_ref()
                .and_then(Replica::steady_ballot)
                .is_some();
            let prev_log_len = disks[idx].log().len();

            let Some(rep) = replicas[idx].as_mut() else {
                continue;
            };
            let actions = rep.step(cur_ev);

            if let Some(rid) = incoming_read_id
                && !had_steady_before
                && cold_read_ids[idx] != Some(rid)
                && rep.cold_reads_len() > 0
            {
                cold_read_ids[idx] = Some(rid);
                push_consensus_line(
                    ndjson,
                    step,
                    "StartColdRead",
                    node,
                    0,
                    0,
                    0,
                    0,
                    "NoVal",
                    disks,
                    replicas,
                );
            }

            let mut deferred_sends = Vec::new();
            let mut read_ready_ids = Vec::new();
            let mut transferred_to = None;
            for act in actions {
                match act {
                    Action::Persist { id, delta } => {
                        disks[idx].apply_delta(delta);
                        work.push_back(Event::Persisted(id));
                    }
                    Action::Send { to, message } => {
                        deferred_sends.push((to, message));
                    }
                    Action::ReadReady { read_id, .. } => {
                        read_ready_ids.push(read_id);
                    }
                    Action::LeadershipTransferred { target } => {
                        transferred_to = Some(target);
                    }
                    Action::Schedule { id, .. } => {
                        timers[idx].push_back(id);
                    }
                    Action::Applied { .. }
                    | Action::SnapshotInstalled { .. }
                    | Action::Retry(_)
                    | Action::Halted => {}
                }
            }

            if is_reject_ev && !handled_reject {
                handled_reject = true;
                push_consensus_line(
                    ndjson,
                    step,
                    "HandleReject",
                    node,
                    0,
                    0,
                    0,
                    0,
                    "NoVal",
                    disks,
                    replicas,
                );
            }

            if let Some(target) = transferred_to {
                push_consensus_line(
                    ndjson,
                    step,
                    "TransferLeadership",
                    node,
                    target,
                    0,
                    0,
                    0,
                    "NoVal",
                    disks,
                    replicas,
                );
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
                        push_consensus_line(
                            ndjson,
                            step,
                            action_name,
                            node,
                            0,
                            s,
                            bc,
                            bn,
                            val,
                            disks,
                            replicas,
                        );
                    }
                }
            }

            for rid in read_ready_ids {
                let action_name = if cold_read_ids[idx] == Some(rid) {
                    cold_read_ids[idx] = None;
                    "CompleteColdRead"
                } else {
                    "CompleteReadIndex"
                };
                push_consensus_line(
                    ndjson,
                    step,
                    action_name,
                    node,
                    0,
                    0,
                    0,
                    0,
                    "NoVal",
                    disks,
                    replicas,
                );
            }

            let mut saw_prepare = false;
            let mut saw_accept: Option<(u64, u64, NodeId, &'static str)> = None;
            let mut saw_promise_or_rej = false;
            let mut saw_accepted_or_rej = false;
            let mut saw_rhb_send = false;
            let mut saw_rhb_ack = false;
            for (to, msg) in deferred_sends {
                match &msg {
                    Message::Prepare { slot, ballot } => {
                        if !saw_prepare {
                            saw_prepare = true;
                            steady_sent_once[idx] = false;
                            push_consensus_line(
                                ndjson,
                                step,
                                "SendPrepare",
                                node,
                                0,
                                *slot,
                                ballot.counter,
                                ballot.node,
                                "NoVal",
                                disks,
                                replicas,
                            );
                        }
                    }
                    Message::Promise { .. } => {
                        saw_promise_or_rej = true;
                    }
                    Message::Reject { .. } => {
                        if incoming_prepare.is_some() {
                            saw_promise_or_rej = true;
                        } else if incoming_accept.is_some() {
                            saw_accepted_or_rej = true;
                        } else if incoming_rhb {
                            saw_rhb_ack = true;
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
                    Message::Accepted { .. } => {
                        saw_accepted_or_rej = true;
                    }
                    Message::ReadHeartbeat { .. } => {
                        saw_rhb_send = true;
                    }
                    Message::ReadHeartbeatAck { .. } => {
                        saw_rhb_ack = true;
                    }
                    _ => {}
                }
                net_q.push_back((node, to, msg));
            }
            if saw_promise_or_rej && let Some((slot, bc, bn)) = incoming_prepare {
                push_consensus_line(
                    ndjson,
                    step,
                    "HandlePrepare",
                    node,
                    0,
                    slot,
                    bc,
                    bn,
                    "NoVal",
                    disks,
                    replicas,
                );
            }
            if let Some((slot, bc, bn, val)) = saw_accept {
                let act_name = if steady_sent_once[idx] {
                    "SendSteadyAccept"
                } else {
                    steady_sent_once[idx] = true;
                    "SendAccept"
                };
                push_consensus_line(
                    ndjson, step, act_name, node, 0, slot, bc, bn, val, disks, replicas,
                );
            }
            if saw_accepted_or_rej && let Some((slot, bc, bn)) = incoming_accept {
                push_consensus_line(
                    ndjson,
                    step,
                    "HandleAccept",
                    node,
                    0,
                    slot,
                    bc,
                    bn,
                    "NoVal",
                    disks,
                    replicas,
                );
            }
            if saw_rhb_send {
                push_consensus_line(
                    ndjson,
                    step,
                    "SendReadHeartbeat",
                    node,
                    0,
                    0,
                    0,
                    0,
                    "NoVal",
                    disks,
                    replicas,
                );
            }
            if saw_rhb_ack && incoming_rhb {
                push_consensus_line(
                    ndjson,
                    step,
                    "HandleReadHeartbeat",
                    node,
                    0,
                    0,
                    0,
                    0,
                    "NoVal",
                    disks,
                    replicas,
                );
            }
        }
    };

    // Phase 1: Multi-leader duel + Reject + Cold Read!
    // Voter 2 starts Prepare(1, (1, 2)) and voter 3 promises (1, 2).
    drive(
        1,
        Event::Propose(cmd1.clone()),
        &mut replicas,
        &mut disks,
        &mut net_q,
        &mut ndjson,
        &mut step,
        &mut decided_slots,
        &mut steady_sent_once,
        &mut cold_read_ids,
        &mut timers,
    );
    // Deliver voter 2's Prepare ONLY to voter 3 (drop/hold others) so voter 3 promises (1, 2).
    let mut held = Vec::new();
    while let Some((from, to, msg)) = net_q.pop_front() {
        if from == 2 && to == 3 && matches!(msg, Message::Prepare { .. }) {
            drive(
                2,
                Event::Received { from, message: msg },
                &mut replicas,
                &mut disks,
                &mut net_q,
                &mut ndjson,
                &mut step,
                &mut decided_slots,
                &mut steady_sent_once,
                &mut cold_read_ids,
                &mut timers,
            );
        } else {
            held.push((from, to, msg));
        }
    }
    // Discard voter 2's pending Promise so voter 1 can duel and get a REAL Reject from voter 3!
    net_q.clear();
    let _ = held;

    // Queue a Cold Read on voter 1 BEFORE voter 1 has steady leadership!
    drive(
        0,
        Event::ReadIndex(ReadId::new(Worker { node: 1, boot: 1 }, 10)),
        &mut replicas,
        &mut disks,
        &mut net_q,
        &mut ndjson,
        &mut step,
        &mut decided_slots,
        &mut steady_sent_once,
        &mut cold_read_ids,
        &mut timers,
    );
    // Drain the cold-read triggered Prepare(1, (1, 1)): voter 2 and voter 3 already
    // promised (1, 2), so BOTH emit Reject((1, 2))!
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
            &mut decided_slots,
            &mut steady_sent_once,
            &mut cold_read_ids,
            &mut timers,
        );
    }
    // Fire voter 1's recorded round timeout so it bumps ballot to (2, 1), wins quorum {1, 3},
    // and completes the Cold Read barrier (slot 1) while voter 2 is partitioned!
    while let Some(tid) = timers[0].pop_front() {
        if replicas[0]
            .as_ref()
            .is_some_and(|r| r.in_flight_rounds() > 0)
            && disks[0].log().is_empty()
        {
            drive(
                0,
                Event::Timeout(tid),
                &mut replicas,
                &mut disks,
                &mut net_q,
                &mut ndjson,
                &mut step,
                &mut decided_slots,
                &mut steady_sent_once,
                &mut cold_read_ids,
                &mut timers,
            );
            while let Some((from, to, msg)) = net_q.pop_front() {
                if to == 2 {
                    continue;
                }
                let to_idx = usize::try_from(to - 1).expect("idx");
                drive(
                    to_idx,
                    Event::Received { from, message: msg },
                    &mut replicas,
                    &mut disks,
                    &mut net_q,
                    &mut ndjson,
                    &mut step,
                    &mut decided_slots,
                    &mut steady_sent_once,
                    &mut cold_read_ids,
                    &mut timers,
                );
            }
        }
    }
    assert_eq!(
        disks[0].log().len(),
        1,
        "slot 1 must commit on voter 1 after Reject preemption"
    );
    assert_eq!(
        disks[1].log().len(),
        0,
        "partitioned voter 2 still at slot 0"
    );
    assert_eq!(disks[2].log().len(), 1, "slot 1 must commit on voter 3");

    // Phase 2: Crash partitioned voter 2, pipeline slots 2 & 3 on steady leader 1
    // (window=2, 1-RTT SendSteadyAccept!).
    replicas[1] = None;
    push_consensus_line(
        &mut ndjson,
        &mut step,
        "Crash",
        2,
        0,
        0,
        0,
        0,
        "NoVal",
        &disks,
        &replicas,
    );

    drive(
        0,
        Event::Propose(cmd2),
        &mut replicas,
        &mut disks,
        &mut net_q,
        &mut ndjson,
        &mut step,
        &mut decided_slots,
        &mut steady_sent_once,
        &mut cold_read_ids,
        &mut timers,
    );
    drive(
        0,
        Event::Propose(cmd3),
        &mut replicas,
        &mut disks,
        &mut net_q,
        &mut ndjson,
        &mut step,
        &mut decided_slots,
        &mut steady_sent_once,
        &mut cold_read_ids,
        &mut timers,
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
                &mut decided_slots,
                &mut steady_sent_once,
                &mut cold_read_ids,
                &mut timers,
            );
        }
    }
    assert_eq!(disks[0].log().len(), 3);
    assert_eq!(disks[1].log().len(), 0);
    assert_eq!(disks[2].log().len(), 3);

    // Phase 3: Asynchronous quorum ReadIndex (SendReadHeartbeat -> HandleReadHeartbeat -> CompleteReadIndex)!
    drive(
        0,
        Event::ReadIndex(ReadId::new(Worker { node: 1, boot: 1 }, 11)),
        &mut replicas,
        &mut disks,
        &mut net_q,
        &mut ndjson,
        &mut step,
        &mut decided_slots,
        &mut steady_sent_once,
        &mut cold_read_ids,
        &mut timers,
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
                &mut decided_slots,
                &mut steady_sent_once,
                &mut cold_read_ids,
                &mut timers,
            );
        }
    }

    // Phase 4: TransferLeadership (1 -> 3), then Restart voter 2 and catch up slots 1..=3 via Learn!
    drive(
        0,
        Event::TransferLeadership(3),
        &mut replicas,
        &mut disks,
        &mut net_q,
        &mut ndjson,
        &mut step,
        &mut decided_slots,
        &mut steady_sent_once,
        &mut cold_read_ids,
        &mut timers,
    );
    net_q.clear();

    replicas[1] = Some(Replica::open_with_config(
        Worker { node: 2, boot: 2 },
        disks[1].clone(),
        cfg,
    ));
    push_consensus_line(
        &mut ndjson,
        &mut step,
        "Restart",
        2,
        0,
        0,
        0,
        0,
        "NoVal",
        &disks,
        &replicas,
    );
    drive(
        1,
        Event::Sync,
        &mut replicas,
        &mut disks,
        &mut net_q,
        &mut ndjson,
        &mut step,
        &mut decided_slots,
        &mut steady_sent_once,
        &mut cold_read_ids,
        &mut timers,
    );
    while let Some((from, to, msg)) = net_q.pop_front() {
        let to_idx = usize::try_from(to - 1).expect("idx");
        // Split batched LearnRange into individual Learn messages for the trace!
        if let Message::LearnRange {
            start_slot,
            entries,
        } = msg
        {
            for (offset, (pid, command)) in entries.into_iter().enumerate().rev() {
                net_q.push_front((
                    from,
                    to,
                    Message::Learn {
                        slot: start_slot + offset as u64,
                        proposal_id: pid,
                        command,
                    },
                ));
            }
            continue;
        }
        drive(
            to_idx,
            Event::Received { from, message: msg },
            &mut replicas,
            &mut disks,
            &mut net_q,
            &mut ndjson,
            &mut step,
            &mut decided_slots,
            &mut steady_sent_once,
            &mut cold_read_ids,
            &mut timers,
        );
    }
    assert_eq!(disks[1].log().len(), 3);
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
    reason = "exercises complete ownership, handoff, replicated claim/Rejected/Unknown, PruneReceipts, and Exhausted/DeadLetterHead trace"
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

    // 4. ResetAttempts -> Begin -> Finish (non-idempotent outbox effect) -> PruneReceipts.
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

    let _ = m.apply(&Command::PruneReceipts {
        bot: key.bot,
        entity: Some((key.chat, key.scope.clone())),
        up_to_update_id_exclusive: 2,
    });
    push_ownership_line(
        &mut out,
        &mut step,
        "PruneReceipts",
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
        consensus_ndjson.contains("\"HandleReject\""),
        "consensus trace must exercise multi-leader Reject preemption"
    );
    assert!(
        consensus_ndjson.contains("\"StartColdRead\"")
            && consensus_ndjson.contains("\"CompleteColdRead\""),
        "consensus trace must exercise barrier cold_reads"
    );
    assert!(
        consensus_ndjson.contains("\"SendSteadyAccept\""),
        "consensus trace must exercise pipelined 1-RTT SendSteadyAccept"
    );
    assert!(
        consensus_ndjson.contains("\"SendReadHeartbeat\"")
            && consensus_ndjson.contains("\"CompleteReadIndex\""),
        "consensus trace must exercise async ReadHeartbeat/ReadHeartbeatAck"
    );
    assert!(
        consensus_ndjson.contains("\"TransferLeadership\""),
        "consensus trace must exercise TransferLeadership"
    );
    assert!(
        ownership_ndjson.contains("\"ReleaseRejectedIntent\"")
            && ownership_ndjson.contains("\"DeadLetterHead\"")
            && ownership_ndjson.contains("\"PruneReceipts\""),
        "ownership trace must exercise Rejected release, PruneReceipts, and Exhausted DeadLetterHead"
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
