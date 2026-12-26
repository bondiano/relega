//! Exercise real scene transitions across independent replicas in virtual time.
//! The worker decodes the snapshot and computes its reply outside the log.

use relega::impl_scene;
use relega::scene::Transition::{Go, Pass, Stay};
use relega_cluster::sim::Network;
use relega_cluster::{
    Action, Chat, ChatKey, Command, NodeId, Outcome, Owner, Rejection, Ticket, Worker,
};

const KEY: ChatKey = ChatKey::new(10, 20);
const A: Worker = Worker { node: 1, boot: 1 };
const B: Worker = Worker { node: 2, boot: 1 };
const C: Worker = Worker { node: 3, boot: 1 };

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Profile {
    #[default]
    Name,
    Confirm(String),
    Saved(String),
}

impl_scene! {
    Profile on &str => String {
        Name => { name => Go(Profile::Confirm(name.into()), format!("Save name {name}?")) },
        Confirm(name) => { "yes" => Go(Profile::Saved(name.clone()), "Done".into()) },
        Saved(name) => { "/name" => Stay(format!("Your name is {name}")) },
    }
}

impl Profile {
    fn decode(snapshot: &[u8]) -> Self {
        match snapshot {
            [] => Self::Name,
            [1, name @ ..] => Self::Confirm(text(name).into()),
            [2, name @ ..] => Self::Saved(text(name).into()),
            _ => panic!("unexpected profile snapshot"),
        }
    }

    fn encode(&self) -> Vec<u8> {
        match self {
            Self::Name => Vec::new(),
            Self::Confirm(name) => [&[1], name.as_bytes()].concat(),
            Self::Saved(name) => [&[2], name.as_bytes()].concat(),
        }
    }
}

fn text(bytes: &[u8]) -> &str {
    str::from_utf8(bytes).expect("UTF-8")
}

struct Fixture {
    net: Network,
    via: NodeId,
}

impl Fixture {
    fn new() -> Self {
        Self {
            net: Network::new([1, 2, 3], 2, 2),
            via: A.node,
        }
    }

    fn state(&self) -> &Chat {
        self.net
            .replica(0, self.via)
            .expect("online voter")
            .machine()
            .chat(&KEY)
            .expect("existing chat")
    }

    fn apply(&mut self, command: &Command) -> Outcome {
        self.net.propose(0, self.via, command.clone());
        assert!(self.net.run(512), "proposal stalled");
        let mut results =
            self.net
                .take_observations()
                .into_iter()
                .filter_map(|(_, worker, action)| {
                    if let Action::Applied {
                        local: true,
                        command: chosen,
                        outcome,
                        ..
                    } = action
                    {
                        assert_eq!(worker.node, self.via);
                        assert_eq!(&chosen, command);
                        Some(outcome)
                    } else {
                        None
                    }
                });
        let result = results.next().expect("local decision");
        assert_eq!(results.next(), None);
        result
    }

    fn replies(&self) -> Vec<(u64, &str)> {
        self.state()
            .outbox
            .iter()
            .map(|intent| {
                assert_eq!(intent.index, 0);
                (intent.seq, text(&intent.payload))
            })
            .collect()
    }

    fn admit(&mut self, update_id: i64, body: &str) -> Result<u64, Rejection> {
        match self.apply(&Command::Admit {
            key: KEY,
            update_id,
            payload: body.as_bytes().to_vec(),
        }) {
            Outcome::Admitted(seq) | Outcome::Duplicate(seq) => Ok(seq),
            Outcome::Rejected(reason) => Err(reason),
            other => panic!("unexpected admission outcome {other:?}"),
        }
    }

    fn begin(&mut self, owner: Owner, seq: u64) -> Option<(Ticket, Command)> {
        let Outcome::Begun(ticket) = self.apply(&Command::Begin {
            key: KEY,
            owner,
            seq,
        }) else {
            return None;
        };
        let state = self.state();
        let profile = Profile::decode(&state.snapshot);
        let input = text(&state.inbox.front().expect("pending input").1);
        let (next, reply) = match profile.step(input) {
            Go(next, reply) => (next, Some(reply)),
            Stay(reply) => (profile, Some(reply)),
            Pass => (profile, None),
        };
        Some((
            ticket.clone(),
            Command::Finish {
                ticket,
                snapshot: next.encode(),
                intents: reply.into_iter().map(String::into_bytes).collect(),
            },
        ))
    }

    fn finish(&mut self, turn: &(Ticket, Command)) -> bool {
        self.apply(&turn.1) == Outcome::Finished
    }

    fn drain(&mut self, owner: Owner, to: Worker) -> bool {
        self.apply(&Command::Drain {
            key: KEY,
            owner,
            to,
        }) == Outcome::Draining
    }

    fn assign(&mut self, command: &Command) -> Option<Owner> {
        match self.apply(command) {
            Outcome::Owned(owner) => Some(owner),
            Outcome::Rejected(Rejection::Stale) => None,
            other => panic!("unexpected assignment outcome {other:?}"),
        }
    }

    fn claim(&mut self, worker: Worker) -> Option<Owner> {
        self.assign(&Command::Claim { key: KEY, worker })
    }

    fn activate(&mut self, owner: Owner, done: u64, to: Worker) -> Option<Owner> {
        self.assign(&Command::Activate {
            key: KEY,
            owner,
            done,
            to,
        })
    }

    fn abort(&mut self, owner: Owner, done: u64) -> Option<Owner> {
        self.assign(&Command::Abort {
            key: KEY,
            owner,
            done,
        })
    }

    fn recover(&mut self, owner: Owner, done: u64, to: Worker) -> Option<Owner> {
        self.assign(&Command::Recover {
            key: KEY,
            owner,
            done,
            to,
        })
    }

    fn fail(&mut self, ticket: Ticket) -> Option<Owner> {
        self.assign(&Command::Fail {
            ticket,
            reason: b"timeout".to_vec(),
        })
    }
}

#[test]
fn handoff_keeps_accepting_and_preserves_the_order_of_the_inbox() {
    let mut chat = Fixture::new();
    assert_eq!(chat.admit(41, "Anya"), Ok(1));
    let a = chat.claim(A).expect("first claim");
    assert_eq!(chat.claim(B), None);
    let name = chat.begin(a, 1).expect("A starts");
    assert!(chat.drain(a, B));
    assert_eq!(chat.activate(a, 0, B), None);
    assert_eq!(chat.admit(55, "yes"), Ok(2));
    chat.via = C.node;
    assert_eq!(chat.admit(55, "yes"), Ok(2)); // lost admission response
    assert_eq!(chat.admit(55, "no"), Err(Rejection::ConflictingUpdate));
    assert_eq!(chat.admit(13, "/name"), Err(Rejection::Full));
    chat.via = A.node;
    assert!(chat.finish(&name));
    assert!(chat.begin(a, 2).is_none());
    assert_eq!(chat.admit(13, "/name"), Ok(3)); // update_id is not the chat sequence
    assert_eq!(chat.activate(a, 0, B), None);
    assert_eq!(chat.activate(a, 1, C), None);
    chat.via = B.node;
    let b = chat.activate(a, 1, B).expect("B ready");
    assert_eq!(chat.abort(a, 1), None); // lost activation response
    assert!(chat.begin(a, 2).is_none());
    assert!(chat.begin(b, 3).is_none());
    for seq in [2, 3] {
        let turn = chat.begin(b, seq).expect("next message");
        assert!(chat.finish(&turn));
    }
    assert_eq!(chat.admit(55, "yes"), Ok(2));
    assert!(chat.begin(b, 4).is_none());
    assert_eq!(
        chat.replies(),
        [
            (1, "Save name Anya?"),
            (2, "Done"),
            (3, "Your name is Anya"),
        ]
    );
}

#[test]
fn a_failed_move_cannot_be_reactivated_by_a_delayed_ready() {
    let mut chat = Fixture::new();
    let a = chat.claim(A).expect("first claim");
    assert!(chat.drain(a, B));
    assert_eq!(chat.admit(1, "Anya"), Ok(1));
    let resumed = chat.abort(a, 0).expect("incompatible B");
    assert!(chat.drain(resumed, B));
    assert_eq!(chat.activate(a, 0, B), None);
    let b = chat.activate(resumed, 0, B).expect("ready");
    assert!(chat.begin(b, 1).is_some());
}

#[test]
fn returning_to_the_same_worker_does_not_restore_an_old_ticket() {
    let mut chat = Fixture::new();
    assert_eq!(chat.admit(41, "Anya"), Ok(1));
    let first = chat.claim(A).expect("first claim");
    let stale = chat.begin(first, 1).expect("slow turn");
    chat.net.isolate(A.node);
    chat.via = B.node;
    let b = chat.recover(first, 0, B).expect("A isolated");
    chat.net.heal();
    chat.net.sync(0, A.node);
    assert!(chat.net.run(128));
    assert!(chat.drain(b, A));
    chat.via = A.node;
    let current = chat.activate(b, 0, A).expect("A back");
    assert!(chat.begin(first, 1).is_none());
    let fresh = chat.begin(current, 1).expect("same event, new epoch");
    assert!(!chat.finish(&stale));
    assert_eq!(chat.state().done, 0);
    assert!(chat.replies().is_empty());
    assert!(chat.finish(&fresh));
}

#[test]
fn failed_turn_cancels_the_move_and_exhaustion_preserves_the_head() {
    let mut chat = Fixture::new();
    assert_eq!(chat.admit(41, "Anya"), Ok(1));
    assert_eq!(chat.admit(55, "yes"), Ok(2));
    let a = chat.claim(A).expect("first claim");
    let slow = chat.begin(a, 1).expect("slow turn");
    assert!(chat.drain(a, B));
    let resumed = chat.fail(slow.0.clone()).expect("timed out");
    assert_eq!(chat.activate(a, 0, B), None);
    let retry = chat.begin(resumed, 1).expect("retry on A");
    assert!(!chat.finish(&slow));
    let paused = chat.fail(retry.0.clone()).expect("failed");
    assert_eq!(
        chat.apply(&Command::Begin {
            key: KEY,
            owner: paused,
            seq: 1,
        }),
        Outcome::Rejected(Rejection::Exhausted)
    );
    assert!(chat.begin(paused, 2).is_none());
    assert_eq!(chat.state().done, 0);
    assert_eq!(
        chat.state().last_failure.as_deref(),
        Some(b"timeout".as_slice())
    );
    assert_eq!(
        chat.state().inbox,
        [
            (41, "Anya".as_bytes().to_vec()),
            (55, "yes".as_bytes().to_vec())
        ]
    );
    assert!(chat.replies().is_empty());
}

#[test]
fn recovery_and_finish_in_either_order_commit_one_transition_and_one_intent() {
    for finish_first in [true, false] {
        for draining in [true, false] {
            let mut chat = Fixture::new();
            assert_eq!(chat.admit(1, "Anya"), Ok(1));
            let a = chat.claim(A).expect("first claim");
            let old = chat.begin(a, 1).expect("original turn");
            if draining {
                assert!(chat.drain(a, B));
            }
            if finish_first {
                assert!(chat.finish(&old));
            }
            chat.net.crash(A.node);
            chat.via = C.node;
            if finish_first {
                assert_eq!(chat.recover(a, 0, C), None);
            }
            let c = chat.recover(a, chat.state().done, C).expect("fence A");
            assert_eq!(chat.recover(a, chat.state().done, B), None);
            if finish_first {
                assert!(chat.begin(c, 1).is_none());
            } else {
                let retry = chat.begin(c, 1).expect("unfinished head");
                assert!(!chat.finish(&old));
                assert!(chat.finish(&retry));
            }
            assert!(!chat.finish(&old));
            assert_eq!(
                Profile::decode(&chat.state().snapshot),
                Profile::Confirm("Anya".into())
            );
            assert_eq!(chat.state().done, 1);
            assert_eq!(chat.replies(), [(1, "Save name Anya?")]);
            let rebooted = chat.net.restart(A.node);
            assert_ne!(rebooted, A);
            chat.net.sync(0, A.node);
            assert!(chat.net.run(512));
            let recovered = chat.net.replica(0, A.node).expect("restarted A");
            assert_eq!(recovered.machine().chat(&KEY), Some(chat.state()));
        }
    }
}

#[test]
fn crashing_during_finish_keeps_the_input_or_the_entire_result() {
    // Restart from the same initial conditions for every cut in the delivery schedule.
    for cut in 0..128 {
        let mut chat = Fixture::new();
        assert_eq!(chat.admit(41, "Anya"), Ok(1));
        let a = chat.claim(A).expect("first claim");
        let turn = chat.begin(a, 1).expect("name input");
        chat.net.propose(0, A.node, turn.1.clone());
        let settled = (0..cut).any(|_| !chat.net.step());
        let acknowledged = chat.net.take_observations().iter().any(|(_, _, action)| {
            matches!(
                action,
                Action::Applied {
                    local: true,
                    outcome: Outcome::Finished,
                    ..
                }
            )
        });
        chat.net.crash(A.node);
        chat.via = B.node;
        assert_eq!(chat.apply(&Command::Barrier), Outcome::Barrier);
        let done = chat.state().done;
        if done == 0 {
            assert!(!acknowledged, "lost a confirmed transition at cut {cut}");
            assert_eq!(chat.state().inbox[0].0, 41);
            assert!(chat.state().snapshot.is_empty());
            assert!(chat.replies().is_empty());
        } else {
            assert_eq!(done, 1);
            assert!(chat.state().inbox.is_empty());
            assert_eq!(
                Profile::decode(&chat.state().snapshot),
                Profile::Confirm("Anya".into())
            );
            assert_eq!(chat.replies(), [(1, "Save name Anya?")]);
        }
        let b = chat.recover(a, done, B).expect("two missed probes");
        if done == 0 {
            let retry = chat.begin(b, 1).expect("same input under B");
            assert!(chat.finish(&retry));
        }
        assert!(!chat.finish(&turn));
        assert_eq!(chat.state().done, 1);
        assert!(chat.state().inbox.is_empty());
        assert_eq!(chat.replies(), [(1, "Save name Anya?")]);
        if settled {
            assert!(acknowledged);
            return;
        }
    }
    panic!("finish never settled within the event budget");
}
