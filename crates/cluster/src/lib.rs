//! Deterministic replication for stateful actors with pipelined Multi-Paxos,
//! quorum `ReadIndex`, Joint Consensus reconfiguration, and snapshot-based compaction.
//!
//! Feed a local replica one [`Event`] at a time. Its [`Action`]s describe work for
//! an external driver. The [`sim`] driver executes the same protocol in virtual time.
//!
//! Use [`sim::Network::for_entities`] for command IDs scoped to one actor address.
//! For Telegram updates with bot-wide IDs, use [`sim::Network::new`].
//! [`Outcome::Admitted`] and [`Outcome::Duplicate`] report the input sequence.
//! [`Command::Finish`] records the snapshot and intended effects. [`Command::Ack`]
//! retires one pending effect. The driver and application supply persistence and
//! receiver evidence. The simulator uses virtual disks and never contacts an external
//! recipient.
//!
//! ```
//! use relega_cluster::sim::Network;
//! use relega_cluster::{ChatKey, Command};
//!
//! let mut net = Network::for_entities([1, 2, 3], 8, 2);
//! let key = ChatKey::entity(10, 20);
//! net.crash(1);
//! net.propose(0, 2, Command::enqueue(key.clone(), 41, b"visit".to_vec()));
//! assert!(net.run(128));
//! assert!(net.disk(0, 1).log().is_empty());
//! net.restart(1);
//! net.sync(0, 1);
//! assert!(net.run(128));
//! let replica = net.replica(0, 1).expect("node 1 restarted");
//! assert_eq!(replica.machine().chat(&key).expect("caught up").inbox[0].0, 41);
//! ```

#![no_std]

extern crate alloc;

mod chat;
pub mod codec;
mod log_replica;
mod protocol;
mod replica;
pub mod sim;

pub use chat::*;
pub use log_replica::LogReplica;
pub use protocol::{
    Action, Ballot, Durable, Event, Message, PartitionSnapshot, Probe, ProposalId, ReadId,
    ReplicaConfig, SnapshotChunk, TimerId, VoterConfig, WalDelta, WriteId,
};
pub use replica::Replica;

/// Stable identity of a machine in one cluster.
pub type NodeId = u64;

/// A process incarnation. The driver must use a fresh boot number on every restart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Worker {
    /// Persistent node identity.
    pub node: NodeId,
    /// Unique boot number for this node.
    pub boot: u64,
}
