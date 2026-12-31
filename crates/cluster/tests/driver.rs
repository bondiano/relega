//! Exercise the public I/O boundary without a network or an executor.

use relega_cluster::{
    Action, Ballot, ChatKey, Command, Durable, Event, Message, ProposalId, Replica, WalDelta,
    Worker, WriteId,
};

const ME: Worker = Worker { node: 1, boot: 1 };
const PEER_PROP: ProposalId = ProposalId::new(Worker { node: 2, boot: 1 }, 1);
const FIRST: Ballot = Ballot {
    counter: 1,
    node: 2,
};

fn disk() -> Durable {
    Durable::new(ME.node, [1, 2, 3], 8, 2)
}

fn write(actions: &[Action]) -> (WriteId, WalDelta) {
    let [Action::Persist { id, delta }] = actions else {
        panic!("expected exactly one write and no dependent actions: {actions:?}");
    };
    (*id, delta.clone())
}

fn prepare(ballot: Ballot) -> Event {
    Event::Received {
        from: ballot.node,
        message: Message::Prepare { slot: 1, ballot },
    }
}

fn accept(ballot: Ballot, command: Command) -> Event {
    Event::Received {
        from: ballot.node,
        message: Message::Accept {
            slot: 1,
            ballot,
            proposal_id: PEER_PROP,
            command,
        },
    }
}

#[test]
fn no_promise_or_vote_escapes_before_its_own_durable_confirmation() {
    let mut replica = Replica::open(ME, disk());
    let (promise, _) = write(&replica.step(prepare(FIRST)));
    assert!(replica.step(prepare(FIRST)).is_empty());
    assert!(replica.step(accept(FIRST, Command::Barrier)).is_empty());
    let replies = replica.step(Event::Persisted(promise));
    let [
        Action::Send {
            message: Message::Promise { .. },
            ..
        },
        Action::Send {
            message: Message::Promise { .. },
            ..
        },
        Action::Persist { id: vote, delta },
    ] = replies.as_slice()
    else {
        panic!("expected a second write after two promises: {replies:?}");
    };
    assert_eq!(
        delta,
        &WalDelta::Vote {
            slot: 1,
            promised: FIRST,
            accepted: Some((FIRST, PEER_PROP, Command::Barrier)),
        }
    );
    assert!(replica.step(Event::Persisted(promise)).is_empty());
    assert!(replica.step(Event::StorageFailed(promise)).is_empty());
    assert!(matches!(
        replica.step(Event::Persisted(*vote)).as_slice(),
        [Action::Send {
            to: 2,
            message: Message::Accepted { ballot: FIRST, .. }
        }]
    ));
    assert!(replica.log().is_empty());
}

#[test]
fn old_completions_cannot_release_a_restarted_proposers_messages() {
    let mut stable = disk();
    let mut replica = Replica::open(ME, stable.clone());
    let (old, delta) = write(&replica.step(Event::Propose(Command::Barrier)));
    stable.apply_delta(delta);
    let mut restarted = Replica::open(Worker { boot: 2, ..ME }, stable);
    let (new, _) = write(&restarted.step(Event::Propose(Command::Barrier)));
    assert_ne!(old, new);
    assert!(restarted.step(Event::Persisted(old)).is_empty());
    assert!(restarted.step(Event::StorageFailed(old)).is_empty());
    let packets = restarted.step(Event::Persisted(new));
    assert!(matches!(
        packets.first(),
        Some(Action::Send {
            message: Message::Prepare {
                ballot: Ballot {
                    counter: 2,
                    node: 1
                },
                ..
            },
            ..
        })
    ));
}

#[test]
fn failed_write_stops_the_voter_even_if_a_success_callback_arrives_late() {
    let mut replica = Replica::open(ME, disk());
    let (id, _) = write(&replica.step(prepare(FIRST)));
    assert_eq!(replica.step(Event::StorageFailed(id)), [Action::Halted]);
    assert!(replica.step(Event::Persisted(id)).is_empty());
    assert!(replica.step(accept(FIRST, Command::Barrier)).is_empty());
    assert!(replica.step(Event::Propose(Command::Barrier)).is_empty());
}

#[test]
fn durable_promises_fence_delayed_accepts_and_voters_reject_a_second_value() {
    let mut stable = disk();
    let mut replica = Replica::open(ME, stable.clone());
    let higher = Ballot {
        counter: 2,
        node: 3,
    };
    let (_, delta) = write(&replica.step(prepare(higher)));
    stable.apply_delta(delta);
    let mut replica = Replica::open(Worker { boot: 2, ..ME }, stable);
    assert!(
        matches!(replica.step(accept(FIRST, Command::Barrier)).as_slice(),
        [Action::Send { to: 2, message: Message::Reject {promised, ..} }] if *promised == higher)
    );
    let (id, _) = write(&replica.step(accept(higher, Command::Barrier)));
    replica.step(Event::Persisted(id));
    let alternate = Command::Claim {
        key: ChatKey::new(1, 2),
        worker: ME,
    };
    assert!(replica.step(accept(higher, alternate)).is_empty());
    assert!(
        replica
            .step(Event::Received {
                from: 4,
                message: Message::Learn {
                    slot: 1,
                    proposal_id: PEER_PROP,
                    command: Command::Barrier,
                },
            })
            .is_empty()
    );
    assert!(replica.log().is_empty());
}
