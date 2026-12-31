//! Bifrost-style opaque replicated-log facade over [`Replica`].
//!
//! Provides a clean `#![no_std]` zero-dependency consensus log interface for external
//! materialized state engines (such as `relega-cluster-store` backed by `redb`) while
//! sharing the exact same pipelined Multi-Paxos, `ReadIndex`, `LeaderLease`, Joint
//! Consensus reconfiguration, and snapshot compaction core as [`Replica`].

use alloc::vec::Vec;

use crate::{
    Action, Ballot, Command, Durable, Event, NodeId, ProposalId, ReadId, Replica, ReplicaConfig,
    VoterConfig, Worker,
};

/// Replicated consensus log over opaque application command bytes (`Command::OpaqueLog`),
/// delegating consensus, pipelining, `ReadIndex`, and reconfiguration directly to [`Replica`].
pub struct LogReplica {
    inner: Replica,
}

impl LogReplica {
    /// Open a [`LogReplica`] from durable disk state using default [`ReplicaConfig`].
    #[must_use]
    pub fn open(worker: Worker, disk: Durable) -> Self {
        Self {
            inner: Replica::open(worker, disk),
        }
    }

    /// Open a [`LogReplica`] from durable disk state with explicit [`ReplicaConfig`].
    #[must_use]
    pub fn open_with_config(worker: Worker, disk: Durable, config: ReplicaConfig) -> Self {
        Self {
            inner: Replica::open_with_config(worker, disk, config),
        }
    }

    /// Propose an opaque serialized log entry (assigned a fresh unique [`ProposalId`]).
    pub fn propose_opaque(
        &mut self,
        namespace: u64,
        payload: Vec<u8>,
    ) -> (ProposalId, Vec<Action>) {
        let proposal_id = self.inner.allocate_proposal_id();
        let actions = self.inner.step(Event::ProposeWithId {
            proposal_id,
            command: Command::OpaqueLog { namespace, payload },
        });
        (proposal_id, actions)
    }

    /// Request a linearizable quorum `ReadIndex` barrier (zero WAL writes, zero `fsync`).
    pub fn read_index(&mut self, read_id: ReadId) -> Vec<Action> {
        self.inner.step(Event::ReadIndex(read_id))
    }

    /// Advance any protocol [`Event`] through the underlying [`Replica`].
    pub fn step(&mut self, event: Event) -> Vec<Action> {
        self.inner.step(event)
    }

    /// Step down and transfer steady-state leadership to `target`.
    pub fn transfer_leadership(&mut self, target: NodeId) -> Vec<Action> {
        self.inner.step(Event::TransferLeadership(target))
    }

    /// Compact committed log slots up to `up_to_slot` inclusive.
    pub fn compact(&mut self, up_to_slot: u64) -> Vec<Action> {
        self.inner.step(Event::Compact(up_to_slot))
    }

    /// Active steady-state leader ballot, if this replica holds leadership.
    #[must_use]
    pub const fn steady_leader(&self) -> Option<Ballot> {
        self.inner.steady_leader()
    }

    /// Advisory hint of the most recently observed steady leader node ID.
    #[must_use]
    pub const fn leader_hint(&self) -> Option<NodeId> {
        self.inner.leader_hint()
    }

    /// Highest committed slot durable on this replica.
    #[must_use]
    pub fn last_slot(&self) -> u64 {
        self.inner.last_slot()
    }

    /// Active dynamic [`VoterConfig`].
    #[must_use]
    pub fn config(&self) -> &VoterConfig {
        self.inner.config()
    }

    /// Borrow the underlying [`Replica`].
    #[must_use]
    pub const fn inner(&self) -> &Replica {
        &self.inner
    }

    /// Mutably borrow the underlying [`Replica`].
    pub const fn inner_mut(&mut self) -> &mut Replica {
        &mut self.inner
    }
}
