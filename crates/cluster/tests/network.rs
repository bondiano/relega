//! Quorum, retransmission, catch-up and restart tests using the public driver.

use relega_cluster::sim::Network;
use relega_cluster::{
    Action, ChatKey, Command, Message, NodeId, Outcome, Owner, Probe, Rejection, Worker,
};

const NODES: [NodeId; 3] = [1, 2, 3];
const PAIRS: [[NodeId; 2]; 3] = [[1, 2], [1, 3], [2, 3]];
const KEY: ChatKey = ChatKey::new(10, 20);

fn network() -> Network {
    Network::new(NODES, 8, 3)
}

fn admit(update_id: i64) -> Command {
    Command::Admit {
        key: KEY,
        update_id,
        payload: update_id.to_be_bytes().to_vec(),
    }
}

fn until(net: &mut Network, reached: impl Fn(&Network) -> bool) {
    for _ in 0..256 {
        if reached(net) {
            return;
        }
        assert!(net.step(), "network settled before the expected event");
    }
    panic!("expected event never arrived");
}

fn stop_all(net: &mut Network) {
    for node in NODES {
        net.crash(node);
    }
    assert!(net.run(128)); // packets in flight are lost while all hosts are down
    net.heal();
}

fn assert_prefixes(net: &Network) {
    for [a, b] in PAIRS {
        let left = net.disk(0, a).log();
        let right = net.disk(0, b).log();
        let common = left.len().min(right.len());
        assert_eq!(left[..common], right[..common]);
    }
}

fn assert_converged(net: &Network) {
    let first = net.replica(0, 1).expect("live");
    for node in [2, 3] {
        let other = net.replica(0, node).expect("live");
        assert_eq!(other.log(), first.log());
        assert_eq!(other.machine(), first.machine());
    }
}

#[test]
fn any_quorum_recovers_a_chosen_value_without_a_single_learn_packet() {
    for first in PAIRS {
        for next in PAIRS {
            let mut net = network();
            let missing = NODES
                .into_iter()
                .find(|n| !first.contains(n))
                .expect("third");
            net.isolate(missing);
            net.propose(0, first[0], admit(41));
            until(&mut net, |net| {
                first.iter().all(|n| net.disk(0, *n).accepted().is_some())
            });
            assert!(NODES.iter().all(|n| net.disk(0, *n).log().is_empty()));
            stop_all(&mut net);
            for node in next {
                net.restart(node);
            }
            net.propose(0, next[0], Command::Barrier);
            assert!(net.run(512));
            for node in next {
                assert_eq!(net.disk(0, node).log(), &[admit(41), Command::Barrier]);
            }
            let results = net.take_observations();
            assert!(results.iter().any(|(_, _, a)| matches!(
                a,
                Action::Applied {
                    local: true,
                    outcome: Outcome::Barrier,
                    slot: 2,
                    ..
                }
            )));
            assert!(!results.iter().any(|(_, _, a)| matches!(
                a,
                Action::Applied {
                    local: true,
                    outcome: Outcome::Admitted(_),
                    ..
                }
            )));
        }
    }
}

#[test]
fn a_new_proposer_uses_the_highest_durable_vote_in_its_quorum() {
    for [a, b] in PAIRS {
        let c = NODES
            .into_iter()
            .find(|&n| n != a && n != b)
            .expect("third");
        let mut net = network();
        net.propose(0, c, admit(1));
        until(&mut net, |n| {
            n.messages()
                .any(|(_, _, _, m)| matches!(m, Message::Accept { .. }))
        });
        net.isolate(c);
        until(&mut net, |n| n.disk(0, c).accepted().is_some());
        net.crash(c);
        net.propose(0, a, admit(2));
        until(&mut net, |n| {
            [a, b].iter().all(|&id| n.disk(0, id).accepted().is_some())
        });
        assert!(
            net.disk(0, c).accepted().expect("old vote").0
                < net.disk(0, a).accepted().expect("new vote").0
        );
        stop_all(&mut net);
        net.restart(c);
        net.restart(a);
        net.propose(0, c, Command::Barrier);
        assert!(net.run(512));
        assert_eq!(net.disk(0, c).log(), &[admit(2), Command::Barrier]);
    }
}

#[test]
fn duplicates_never_give_a_single_voter_a_majority() {
    let mut net = network();
    net.propose(0, 1, admit(7));
    until(&mut net, |net| {
        net.messages()
            .any(|(_, _, _, m)| matches!(m, Message::Accept { .. }))
    });
    net.isolate(1);
    until(&mut net, |net| {
        net.messages()
            .any(|(_, _, _, m)| matches!(m, Message::Accepted { .. }))
    });
    for _ in 0..4 {
        assert!(
            net.duplicate_next(|_, from, _, m| from == 1 && matches!(m, Message::Accepted { .. }))
        );
    }
    net.advance(120);
    assert!(net.take_observations().is_empty());
    assert!(net.disk(0, 1).log().is_empty());
    net.propose(0, 2, admit(9));
    net.advance(120);
    assert_eq!(net.disk(0, 2).log(), &[admit(9)]);
    assert!(net.disk(0, 1).log().is_empty());
    net.heal();
    assert!(net.run(512));
    assert_converged(&net);
    assert_eq!(net.disk(0, 1).log(), &[admit(9), admit(7)]);
}

#[test]
fn a_lost_phase_and_a_delayed_old_accept_do_not_skip_the_next_slot() {
    let mut net = network();
    net.propose(0, 1, admit(41));
    until(&mut net, |net| {
        net.messages()
            .any(|(_, _, _, m)| matches!(m, Message::Prepare { .. }))
    });
    for to in [2, 3] {
        assert!(net.drop_next(|_, _, id, m| id == to && matches!(m, Message::Prepare { .. })));
    }
    until(&mut net, |net| {
        net.messages()
            .any(|(_, _, _, m)| matches!(m, Message::Accept { .. }))
    });
    assert!(net.now() >= 16); // only a timer can supply the missing majority
    assert!(net.delay_next(100, |_, _, to, m| to == 3
        && matches!(m, Message::Accept { .. })));
    until(&mut net, |net| {
        net.messages()
            .any(|(_, _, _, m)| matches!(m, Message::Learn { .. }))
    });
    assert!(net.drop_next(|_, _, to, m| to == 3 && matches!(m, Message::Learn { .. })));
    net.advance(4);
    assert!(net.disk(0, 3).log().is_empty());
    net.propose(0, 2, admit(55));
    assert!(net.run(512));
    assert_converged(&net);
    assert_eq!(net.disk(0, 3).log(), &[admit(41), admit(55)]);
}

#[test]
fn a_local_success_survives_loss_of_every_announcement_and_a_proposer_crash() {
    let mut net = network();
    net.isolate(3);
    net.propose(0, 1, admit(41));
    until(&mut net, |net| {
        net.messages()
            .any(|(_, _, _, m)| matches!(m, Message::Learn { .. }))
    });
    assert!(matches!(
        net.take_observations().as_slice(),
        [(
            _,
            _,
            Action::Applied {
                local: true,
                outcome: Outcome::Admitted(1),
                ..
            }
        )]
    ));
    net.crash(1);
    while net.drop_next(|_, _, _, m| matches!(m, Message::Learn { .. })) {}
    net.heal();
    net.propose(0, 3, Command::Barrier);
    assert!(net.run(512));
    net.propose(0, 2, admit(41));
    assert!(net.run(512));
    net.restart(1);
    net.sync(0, 1);
    assert!(net.run(512));
    assert_converged(&net);
    let chat = net
        .replica(0, 1)
        .expect("live")
        .machine()
        .chat(&KEY)
        .expect("admitted");
    assert_eq!(chat.inbox.len(), 1);
    assert_eq!(chat.inbox[0].0, 41);
}

#[test]
fn concurrent_claims_produce_one_owner_and_one_ordered_rejection() {
    let mut net = network();
    for node in [1, 2] {
        net.propose(
            0,
            node,
            Command::Claim {
                key: KEY,
                worker: Worker { node, boot: 1 },
            },
        );
    }
    assert!(net.run(1024));
    assert_converged(&net);
    let results: Vec<_> = net
        .take_observations()
        .into_iter()
        .filter_map(|(_, _, a)| match a {
            Action::Applied {
                local: true,
                outcome,
                ..
            } => Some(outcome),
            _ => None,
        })
        .collect();
    assert!(matches!(
        results.as_slice(),
        [Outcome::Owned(_), Outcome::Rejected(Rejection::Stale)]
    ));
}

fn replay(cut: usize) -> (Vec<Command>, Vec<(usize, Worker, Action)>) {
    let mut net = network();
    net.propose(0, 1, admit(8));
    for _ in 0..cut {
        assert_prefixes(&net);
        if !net.step() {
            break;
        }
    }
    net.crash(1);
    net.propose(0, 3, admit(8)); // unknown original result
    assert!(net.run(512));
    net.restart(1);
    net.sync(0, 1);
    assert!(net.run(512));
    assert_converged(&net);
    let chat = net
        .replica(0, 2)
        .expect("live")
        .machine()
        .chat(&KEY)
        .expect("admitted");
    assert_eq!(chat.inbox.len(), 1);
    (net.disk(0, 1).log().to_vec(), net.take_observations())
}

#[test]
fn every_crash_boundary_replays_deterministically_and_an_input_survives_once() {
    for cut in 0..48 {
        assert_eq!(replay(cut), replay(cut), "crash after event {cut}");
    }
}

#[test]
fn an_answering_worker_or_a_single_repeated_miss_cannot_trigger_recovery() {
    let a = Worker { node: 1, boot: 1 };
    let b = Worker { node: 2, boot: 1 };
    let claim = Command::Claim {
        key: KEY,
        worker: a,
    };
    let recover = Command::Recover {
        key: KEY,
        owner: Owner {
            worker: a,
            epoch: 1,
        },
        to: b,
        done: 0,
    };
    let mut net = network();
    net.propose(0, 1, claim.clone());
    assert!(net.run(128));
    net.take_observations();

    // A answers all three challenges. Any recovery would be unwarranted.
    net.propose(0, 2, recover.clone());
    assert!(net.run(128));
    assert_eq!(
        net.take_observations(),
        [(0, b, Action::Retry(recover.clone()))]
    );

    // C misses its ping. Repeating C's report cannot turn it into two independent votes.
    net.propose(0, 2, recover.clone());
    until(&mut net, |net| {
        net.messages()
            .any(|(_, from, _, m)| from == 3 && matches!(m, Message::Probe(Probe::Ping(..))))
    });
    assert!(
        net.drop_next(|_, from, _, m| from == 3 && matches!(m, Message::Probe(Probe::Ping(..))))
    );
    until(&mut net, |net| {
        net.messages()
            .any(|(_, _, _, m)| matches!(m, Message::Probe(Probe::Miss(_))))
    });
    assert!(net.duplicate_next(|_, _, _, m| matches!(m, Message::Probe(Probe::Miss(_)))));
    assert!(net.run(128));
    assert_eq!(
        net.take_observations(),
        [(0, b, Action::Retry(recover.clone()))]
    );
    assert_eq!(net.disk(0, 2).log(), &[claim]);

    // A restarted. The new boot cannot answer challenges addressed to the previous boot.
    net.crash(1);
    let new_a = net.restart(1);
    assert_ne!(a, new_a);
    net.propose(0, 2, recover);
    assert!(net.run(128));
    assert_converged(&net);
    let chat = net
        .replica(0, 1)
        .expect("live")
        .machine()
        .chat(&KEY)
        .expect("chat");
    assert_eq!(
        chat.owner,
        Some(Owner {
            worker: b,
            epoch: 2
        })
    );
}

fn decide(net: &mut Network, command: Command) -> Outcome {
    net.propose(0, 1, command);
    assert!(net.run(512));
    net.take_observations()
        .into_iter()
        .find_map(|(_, _, action)| match action {
            Action::Applied {
                local: true,
                outcome,
                ..
            } => Some(outcome),
            _ => None,
        })
        .expect("local outcome")
}

#[test]
fn entity_receipts_survive_a_lost_reply_and_replay_without_blocking_other_keys() {
    let mut net = Network::for_entities(NODES, 1, 2);
    let room = ChatKey::entity(10, -7);
    let other = ChatKey::entity(10, -8);
    let tenant = ChatKey::entity(11, -7);
    let join = |key: &ChatKey| Command::enqueue(key.clone(), 1, b"join".to_vec());

    net.propose(0, 2, join(&room));
    assert!(net.run(512));
    drop(net.take_observations()); // a committed admission whose response was lost
    for key in [&other, &tenant] {
        assert_eq!(decide(&mut net, join(key)), Outcome::Admitted(1));
    }
    net.crash(1);
    net.restart(1);
    assert_converged(&net);
    for key in [&room, &other, &tenant] {
        assert_eq!(decide(&mut net, join(key)), Outcome::Duplicate(1));
        assert_eq!(
            decide(
                &mut net,
                Command::enqueue(key.clone(), 1, b"leave".to_vec())
            ),
            Outcome::Rejected(Rejection::ConflictingUpdate)
        );
        let chat = net
            .replica(0, 1)
            .expect("live")
            .machine()
            .chat(key)
            .expect("room");
        assert_eq!(chat.inbox.len(), 1);
        assert_eq!(chat.inbox[0].1, b"join");
    }
    assert_converged(&net);
}

#[test]
fn only_the_current_owner_can_ack_the_head_and_replay_does_not_resurrect_it() {
    let mut net = Network::for_entities(NODES, 1, 2);
    let key = ChatKey::entity(20, 1);
    let worker = Worker { node: 1, boot: 1 };
    let to = Worker { node: 2, boot: 1 };
    let input = Command::enqueue(key.clone(), 99, vec![1]);
    assert_eq!(decide(&mut net, input.clone()), Outcome::Admitted(1));
    let Outcome::Owned(owner) = decide(
        &mut net,
        Command::Claim {
            key: key.clone(),
            worker,
        },
    ) else {
        panic!("first claim");
    };
    let Outcome::Begun(ticket) = decide(
        &mut net,
        Command::Begin {
            key: key.clone(),
            owner,
            seq: 1,
        },
    ) else {
        panic!("first turn");
    };
    assert_eq!(
        decide(
            &mut net,
            Command::Finish {
                ticket,
                snapshot: vec![42],
                intents: vec![vec![2], vec![3]],
            }
        ),
        Outcome::Finished
    );
    let ack = |owner, seq, index| Command::Ack {
        key: key.clone(),
        owner,
        seq,
        index,
    };
    let stale = Outcome::Rejected(Rejection::Stale);
    assert_eq!(decide(&mut net, ack(owner, 1, 1)), stale);
    assert_eq!(decide(&mut net, ack(owner, 2, 0)), stale);
    assert_eq!(decide(&mut net, ack(owner, 1, 0)), Outcome::Acknowledged);
    assert_eq!(decide(&mut net, ack(owner, 1, 0)), stale);

    // Replaying the prefix must restore the remaining effect, without rerunning the turn.
    net.crash(3);
    net.restart(3);
    assert_converged(&net);
    let room = net
        .replica(0, 3)
        .expect("restarted")
        .machine()
        .chat(&key)
        .expect("room");
    assert_eq!(room.snapshot, [42]);
    assert_eq!(room.outbox.len(), 1);
    assert_eq!(room.outbox[0].payload, [3]);

    assert_eq!(
        decide(
            &mut net,
            Command::Drain {
                key: key.clone(),
                owner,
                to
            }
        ),
        Outcome::Draining
    );
    let Outcome::Owned(successor) = decide(
        &mut net,
        Command::Activate {
            key: key.clone(),
            owner,
            to,
            done: 1,
        },
    ) else {
        panic!("handoff");
    };
    assert_eq!(decide(&mut net, ack(owner, 1, 1)), stale);
    assert_eq!(
        decide(&mut net, ack(successor, 1, 1)),
        Outcome::Acknowledged
    );
    assert_eq!(decide(&mut net, ack(successor, 1, 1)), stale);
    assert_eq!(decide(&mut net, input), Outcome::Duplicate(1));
    let room = net
        .replica(0, 2)
        .expect("live")
        .machine()
        .chat(&key)
        .expect("room");
    assert!(room.inbox.is_empty() && room.outbox.is_empty());
    assert_converged(&net);
}

#[test]
fn adopted_non_barrier_command_learned_from_peer_is_not_reproposed_as_duplicate() {
    let mut net = Network::for_entities(NODES, 8, 2);
    let key = ChatKey::entity(30, 1);
    let worker = Worker { node: 4, boot: 1 };
    assert_eq!(
        decide(
            &mut net,
            Command::enqueue(key.clone(), 1, b"/name".to_vec())
        ),
        Outcome::Admitted(1)
    );
    let Outcome::Owned(owner) = decide(
        &mut net,
        Command::Claim {
            key: key.clone(),
            worker,
        },
    ) else {
        panic!("claim");
    };

    // Voter 2 proposes Begin; once voter 2 has accepted it, isolate voter 2 briefly from 1
    // and let voter 3 propose Barrier so voter 3 adopts voter 2's Begin and broadcasts Learn!
    let begin = Command::Begin { key, owner, seq: 1 };
    net.propose(0, 2, begin.clone());
    until(&mut net, |n| {
        n.disk(0, 2)
            .accepted()
            .is_some_and(|(_, cmd)| cmd == &begin)
    });
    // Drop voter 2's own Accept to voter 1 & 3 so voter 3 adopts Begin via Prepare/Promise.
    while net
        .drop_next(|_, from, to, m| from == 2 && to != 2 && matches!(m, Message::Accept { .. }))
    {
    }
    net.propose(0, 3, Command::Barrier);
    assert!(net.run(512));
    assert_converged(&net);

    let local_on_2: Vec<_> = net
        .take_observations()
        .into_iter()
        .filter_map(|(_, w, a)| match a {
            Action::Applied {
                local: true,
                outcome,
                ..
            } if w.node == 2 => Some(outcome),
            _ => None,
        })
        .collect();
    assert!(
        matches!(local_on_2.as_slice(), [Outcome::Begun(_)]),
        "voter 2 must receive its exact Begun outcome once, got {local_on_2:?}"
    );
    // Log must contain Begin exactly once (not duplicated with a Stale rejection).
    let begin_count = net
        .disk(0, 2)
        .log()
        .iter()
        .filter(|cmd| *cmd == &begin)
        .count();
    assert_eq!(begin_count, 1);
}
