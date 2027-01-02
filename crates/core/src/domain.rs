//! Addressed aggregate commands and a bounded, single-writer host for small devices.
//!
//! A worker can run the same pure [aggregate](Aggregate) behind a replicated inbox.
//! In that case the log owns receipts, state and outgoing events. The local
//! [entity](Entity) keeps these in memory for one increasing command stream.
//!
//! ## Architectural contracts
//!
//! Every domain modeled with [`Aggregate`] declares an explicit [`DomainContract`]:
//! - a single authoritative **data owner** keyed by [`Address`];
//! - typed **commands**, immutable **events**, and deterministic **rejections**;
//! - **allowed effects** ([`EffectClass`]) emitted only after fact commit (never inside `decide`
//!   or `evolve`);
//! - verifiable **invariants** with concrete counterexamples covering [`ContractViolationKind::Model`],
//!   [`ContractViolationKind::DistributedExecution`], and [`ContractViolationKind::DataAccess`].
//!
//! See `docs/architecture/example-contracts.md` for the two reference contracts
//! (**Support Case** and **Room Reservation**) verified in `crates/core/tests/domain_contracts.rs`.

/// Allowed side-effect boundary attached to a committed domain event.
///
/// [`Aggregate::decide`] and [`Aggregate::evolve`] remain pure (no I/O, no wall-clock reads,
/// no cross-entity queries). Effects execute only after the resulting fact is durably committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EffectClass {
    /// No external effect beyond recording the fact and updating the owning aggregate's state.
    PureStateOnly,
    /// Enqueue an idempotent, fenced delivery job into the aggregate's committed outbox.
    CommittedOutboxJob,
    /// Schedule or cancel a durable revision-guarded timer addressed back to the same aggregate.
    DurableRevisionTimer,
    /// Publish an immutable domain fact for asynchronous read-model projections or sagas.
    DomainFactPublication,
}

/// Axis along which an architectural contract can be violated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContractViolationKind {
    /// Violates a domain state, role, visibility, or transition invariant inside `decide`/`evolve`.
    Model,
    /// Violates single-writer ownership, fencing, idempotency, retry, or stale-timer ordering.
    DistributedExecution,
    /// Violates tenant/organization isolation, owner-only writes, or atomic storage boundaries.
    DataAccess,
}

/// Concrete counterexample demonstrating what a compliant host or aggregate must reject.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContractCounterexample {
    /// Failure axis covered by this counterexample.
    pub kind: ContractViolationKind,
    /// Short stable identifier for traceability in specs and tests.
    pub id: &'static str,
    /// Forbidden scenario and expected rejection or isolation behavior.
    pub scenario: &'static str,
}

/// Static architectural contract describing one [`Aggregate`] family.
///
/// Usable in `#![no_std]` code without heap allocation so runtime metadata and boundary
/// verifiers can inspect declared owners, commands, events, effects, invariants, and
/// required counterexamples directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DomainContract {
    /// Stable contract name (for example `"support.case"` or `"booking.room"`).
    pub name: &'static str,
    /// Distinct [`Address::namespace`] owned exclusively by this aggregate family.
    pub namespace: u64,
    /// Authoritative data owner description (key shape and single-writer boundary).
    pub data_owner: &'static str,
    /// Named command variants accepted by `decide`.
    pub commands: &'static [&'static str],
    /// Named immutable fact variants emitted by `decide` and replayed by `evolve`.
    pub events: &'static [&'static str],
    /// Post-commit side-effect classes permitted for this aggregate.
    pub allowed_effects: &'static [EffectClass],
    /// Domain, execution, and data-access invariants enforced by this contract.
    pub invariants: &'static [&'static str],
    /// Canonical end-to-end success outcome.
    pub success_outcome: &'static str,
    /// Counterexamples covering model, distributed execution, and data access.
    pub counterexamples: &'static [ContractCounterexample],
}

impl DomainContract {
    /// Returns `true` when the contract declares non-empty commands, events, invariants,
    /// and at least one counterexample for every [`ContractViolationKind`].
    #[must_use]
    pub fn has_complete_counterexample_coverage(&self) -> bool {
        if self.name.is_empty()
            || self.data_owner.is_empty()
            || self.commands.is_empty()
            || self.events.is_empty()
            || self.allowed_effects.is_empty()
            || self.invariants.is_empty()
            || self.success_outcome.is_empty()
        {
            return false;
        }
        let has_model = self
            .counterexamples
            .iter()
            .any(|c| c.kind == ContractViolationKind::Model);
        let has_dist = self
            .counterexamples
            .iter()
            .any(|c| c.kind == ContractViolationKind::DistributedExecution);
        let has_data = self
            .counterexamples
            .iter()
            .any(|c| c.kind == ContractViolationKind::DataAccess);
        has_model && has_dist && has_data
    }
}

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
