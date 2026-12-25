//! Addressed aggregate commands and a bounded, single-writer host for small devices.
//!
//! A worker can run the same pure [aggregate](Aggregate) behind a replicated inbox.
//! In that case the log owns receipts, state and outgoing events. The local
//! [entity](Entity) keeps these in memory for one increasing command stream.

/// Stable identity, independent of the current connection, process or worker.
/// Allocate a distinct namespace for each application and aggregate kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Address<K> {
    /// Application-defined namespace.
    pub namespace: u64,
    /// Instance within this namespace.
    pub id: K,
}

/// A command or the fact it produced. The pair (address, command ID) identifies
/// a delivery across retries, even when two entities use the same counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Envelope<K, T> {
    /// Entity that decides the command or emitted the event.
    pub address: Address<K>,
    /// Stable caller-supplied identifier scoped to the entity.
    pub command_id: i64,
    /// Typed data. Transports own any encoding.
    pub payload: T,
}

/// A state machine that decides one fact or a typed rejection per command.
/// Neither operation performs I/O. Replaying a fact calls only [`Self::evolve`].
pub trait Aggregate: Sized {
    /// A request to change this entity.
    type Command;
    /// The fact to record and publish if accepted.
    type Event;
    /// A domain rule that prevented the change.
    type Rejection;

    /// Validate the request against the current state.
    fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection>;

    /// Compute the next state from a recorded fact.
    #[must_use]
    fn evolve(&self, event: &Self::Event) -> Self;
}

/// Result of accepting a local command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submission {
    /// State and its pending fact were updated together in memory.
    Committed,
    /// Previously committed. No additional event was queued.
    Duplicate,
}

/// Failure to accept an addressed command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitError<R> {
    /// The address does not match this owner.
    WrongAddress,
    /// A previous event is still awaiting acknowledgement.
    Pending,
    /// Older than the most recent receipt. Its result has been retired.
    Stale,
    /// This ID already identifies a different command.
    Conflict,
    /// The aggregate rejected the command. The rejection is cached.
    Rejected(R),
}

struct Receipt<C, R> {
    id: i64,
    command: C,
    outcome: Result<(), R>,
}

/// One in-memory aggregate, one receipt and one outgoing event. No allocation
/// by the host. The producer must assign increasing IDs for each address.
/// A reset loses both the pending event and the receipt. Applications that
/// require recovery should store their own snapshot, receipt and event together.
pub struct Entity<K, A: Aggregate> {
    address: Address<K>,
    state: A,
    last: Option<Receipt<A::Command, A::Rejection>>,
    pending: Option<Envelope<K, A::Event>>,
}

impl<K, A: Aggregate> Entity<K, A> {
    /// Start a fresh delivery stream with a supplied initial state.
    /// Supplying an earlier snapshot leaves the receipt and pending event empty.
    pub const fn new(address: Address<K>, state: A) -> Self {
        Self {
            address,
            state,
            last: None,
            pending: None,
        }
    }

    /// The most recently committed state.
    pub const fn state(&self) -> &A {
        &self.state
    }

    /// Borrow the next publication. Leave it pending if the publisher fails.
    pub const fn pending(&self) -> Option<&Envelope<K, A::Event>> {
        self.pending.as_ref()
    }

    /// Clear only the exact pending publication. A late acknowledgement is harmless.
    #[must_use]
    pub fn acknowledge(&mut self, address: &Address<K>, command_id: i64) -> bool
    where
        K: Eq,
    {
        if self
            .pending
            .as_ref()
            .is_some_and(|event| &event.address == address && event.command_id == command_id)
        {
            self.pending = None;
            true
        } else {
            false
        }
    }

    /// Process one command, or return the most recent result on redelivery.
    /// A new ID cannot displace an unacknowledged event.
    pub fn submit(
        &mut self,
        command: Envelope<K, A::Command>,
    ) -> Result<Submission, SubmitError<A::Rejection>>
    where
        K: Eq,
        A::Command: Eq,
        A::Rejection: Clone,
    {
        let Envelope {
            address,
            command_id: id,
            payload,
        } = command;
        if address != self.address {
            return Err(SubmitError::WrongAddress);
        }
        if let Some(last) = &self.last {
            if id < last.id {
                return Err(SubmitError::Stale);
            }
            if id == last.id {
                if payload != last.command {
                    return Err(SubmitError::Conflict);
                }
                return last
                    .outcome
                    .clone()
                    .map(|()| Submission::Duplicate)
                    .map_err(SubmitError::Rejected);
            }
        }
        if self.pending.is_some() {
            return Err(SubmitError::Pending);
        }
        let outcome = self.state.decide(&payload).map(|event| {
            self.state = self.state.evolve(&event);
            self.pending = Some(Envelope {
                address,
                command_id: id,
                payload: event,
            });
        });
        self.last = Some(Receipt {
            id,
            command: payload,
            outcome: outcome.clone(),
        });
        outcome
            .map(|()| Submission::Committed)
            .map_err(SubmitError::Rejected)
    }
}
