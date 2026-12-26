//! Run the same visits on a device and on a replicated room. Each worker
//! computes its decision outside the log. Replay only applies recorded bytes.
use relega_cluster::sim::Network;
use relega_cluster::{Action, Chat, ChatKey, Command, NodeId, Outcome, Owner, Rejection, Worker};
use relega_core::domain::{Address, Aggregate, Entity, Envelope, Submission};
use relega_room::{Room, Visit};

const ADDRESS: Address<i64> = Address {
    namespace: 7,
    id: 11,
};
const KEY: ChatKey = ChatKey::entity(ADDRESS.namespace, ADDRESS.id);

fn apply(net: &mut Network, via: NodeId, command: Command) -> Outcome {
    net.propose(0, via, command);
    assert!(net.run(512));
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
        .expect("proposal committed")
}

fn read(net: &Network, node: NodeId) -> &Chat {
    net.replica(0, node)
        .expect("live voter")
        .machine()
        .chat(&KEY)
        .expect("admitted room")
}

fn finish_visit(net: &mut Network, owner: Owner, seq: u64) {
    let via = owner.worker.node;
    let Outcome::Begun(ticket) = apply(
        net,
        via,
        Command::Begin {
            key: KEY,
            owner,
            seq,
        },
    ) else {
        panic!("head of the inbox");
    };
    let chat = read(net, via);
    let room = match chat.snapshot.as_slice() {
        [] => Room::default(),
        bytes => Room {
            visitors: u32::from_be_bytes(bytes.try_into().expect("snapshot")),
        },
    };
    let bytes = &chat.inbox.front().expect("pending visit").1;
    let visit = Visit(u16::from_be_bytes(
        bytes.as_slice().try_into().expect("visit"),
    ));
    let event = room.decide(&visit).expect("valid group");
    let updated = room.evolve(&event);
    let finish = Command::Finish {
        ticket,
        snapshot: updated.visitors.to_be_bytes().to_vec(),
        intents: vec![event.total.to_be_bytes().to_vec()],
    };
    assert_eq!(apply(net, via, finish), Outcome::Finished);
}

#[test]
fn device_and_replicas_agree_across_handoff_retries_and_reboot() {
    let mut local = Entity::new(ADDRESS, Room::default());
    let mut net = Network::for_entities([1, 2, 3], 2, 2);
    let worker = Worker { node: 1, boot: 1 };
    let to = Worker { node: 2, boot: 1 };
    let mut previous = None;
    for (seq, command_id, count) in [(1, 42, 3), (2, 45, 2)] {
        let request = Envelope {
            address: ADDRESS,
            command_id,
            payload: Visit(count),
        };
        let enqueue = Command::enqueue(KEY, command_id, request.payload.0.to_be_bytes().to_vec());
        assert_eq!(local.submit(request), Ok(Submission::Committed));
        assert_eq!(apply(&mut net, 1, enqueue.clone()), Outcome::Admitted(seq));
        let owner = previous.unwrap_or_else(|| {
            let Outcome::Owned(owner) = apply(&mut net, 1, Command::Claim { key: KEY, worker })
            else {
                panic!("initial owner");
            };
            owner
        });
        finish_visit(&mut net, owner, seq);

        let ack = |owner| Command::Ack {
            key: KEY,
            owner,
            seq,
            index: 0,
        };
        let current = if seq == 1 {
            assert_eq!(
                apply(
                    &mut net,
                    1,
                    Command::Drain {
                        key: KEY,
                        owner,
                        to
                    }
                ),
                Outcome::Draining
            );
            let activate = Command::Activate {
                key: KEY,
                owner,
                to,
                done: seq,
            };
            let Outcome::Owned(successor) = apply(&mut net, 2, activate) else {
                panic!("successor");
            };
            assert_eq!(
                apply(&mut net, 1, ack(owner)),
                Outcome::Rejected(Rejection::Stale)
            );
            successor
        } else {
            owner
        };
        previous = Some(current);

        // A retry reaches the new owner before publication. Compare the pending
        // facts and snapshots before allowing either host to retire the effect.
        assert_eq!(local.submit(request), Ok(Submission::Duplicate));
        assert_eq!(apply(&mut net, 2, enqueue), Outcome::Duplicate(seq));
        let chat = read(&net, 2);
        assert!(chat.inbox.is_empty());
        assert_eq!(chat.snapshot, local.state().visitors.to_be_bytes());
        assert_eq!(chat.outbox.len(), 1);
        assert_eq!(
            chat.outbox[0].payload,
            local.pending().expect("fact").payload.total.to_be_bytes()
        );
        assert!(local.acknowledge(&ADDRESS, command_id));
        assert_eq!(apply(&mut net, 2, ack(current)), Outcome::Acknowledged);
    }
    net.crash(3);
    net.restart(3);
    for node in [1, 2, 3] {
        let room = read(&net, node);
        assert_eq!(room.snapshot, 5_u32.to_be_bytes());
        assert!(room.inbox.is_empty() && room.outbox.is_empty());
    }
}
