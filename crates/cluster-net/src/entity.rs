//! Replicated [`EntityExecutor`] implementation ([`ClusterAggregate`]) executing any
//! pure [`Aggregate`] over a live [`ClusterNode`] with lossless deterministic entity
//! addressing, multi-shard routing, quorum reads, idempotent receipts, and planned
//! `Drain -> Activate` handoff support.

use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;
use std::time::Duration;

use relega_cluster::{ChatKey, Command, Outcome, Owner, Rejection, Ticket, Worker};
use relega_core::domain::Aggregate;
use relega_storage::{
    BackendErrorKind, CommittedEntry, DurableError, EntityExecutor, StorageError, SubmitOutcome,
};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;

use crate::node::{ClusterError, ClusterNode};
use crate::placement::shard_for_key;

struct EntityBeginGuard {
    node: ClusterNode,
    shard: usize,
    ticket: Option<Ticket>,
    deadline: Duration,
}

impl EntityBeginGuard {
    const fn new(node: ClusterNode, shard: usize, ticket: Ticket, deadline: Duration) -> Self {
        Self {
            node,
            shard,
            ticket: Some(ticket),
            deadline,
        }
    }

    fn take_ticket(&mut self) -> Option<Ticket> {
        self.ticket.take()
    }
}

impl Drop for EntityBeginGuard {
    fn drop(&mut self) {
        let Some(ticket) = self.ticket.take() else {
            return;
        };
        let Ok(handle) = Handle::try_current() else {
            return;
        };
        let node = self.node.clone();
        let shard = self.shard;
        let deadline = self.deadline.min(Duration::from_secs(2));
        handle.spawn(async move {
            let _ = node
                .propose(
                    shard,
                    Command::Fail {
                        ticket,
                        reason: b"entity_turn_cancelled".to_vec(),
                    },
                    deadline,
                )
                .await;
        });
    }
}

const DEFAULT_DEADLINE: Duration = Duration::from_secs(3);

type InitFn<A> = Arc<dyn Fn(&str) -> A + Send + Sync>;
type IntentsFn<A> = Arc<dyn Fn(&<A as Aggregate>::Event) -> Vec<Vec<u8>> + Send + Sync>;
type OnCommittedFn<A> = Arc<dyn Fn(&str, u64, &A, &<A as Aggregate>::Event) + Send + Sync>;

enum ExecutedTurnOutcome<A: Aggregate> {
    Accepted(u64, A, A::Event),
    Rejected(u64, A::Rejection),
}

/// Replicated [`EntityExecutor`] driving a pure JSON-encoded [`Aggregate`] over a live
/// [`ClusterNode`].
///
/// Shares the exact [`EntityExecutor`] contract with single-node `relega_tokio::DurableActors`,
/// allowing services to switch between Memory, SQLite, PostgreSQL, and a 3-voter TCP+mTLS
/// cluster without duplicating domain logic.
pub struct ClusterAggregate<A: Aggregate> {
    node: ClusterNode,
    shard: usize,
    shard_count: usize,
    namespace: u64,
    deadline: Duration,
    init_state: InitFn<A>,
    event_intents: IntentsFn<A>,
    on_committed: Option<OnCommittedFn<A>>,
    marker: PhantomData<fn() -> A>,
}

impl<A: Aggregate> Clone for ClusterAggregate<A> {
    fn clone(&self) -> Self {
        Self {
            node: self.node.clone(),
            shard: self.shard,
            shard_count: self.shard_count,
            namespace: self.namespace,
            deadline: self.deadline,
            init_state: Arc::clone(&self.init_state),
            event_intents: Arc::clone(&self.event_intents),
            on_committed: self.on_committed.clone(),
            marker: PhantomData,
        }
    }
}

impl<A: Aggregate> fmt::Debug for ClusterAggregate<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClusterAggregate")
            .field("shard", &self.shard)
            .field("shard_count", &self.shard_count)
            .field("namespace", &self.namespace)
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

impl<A> ClusterAggregate<A>
where
    A: Aggregate + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Command: Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Event: Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Rejection: Serialize + DeserializeOwned + Send + Sync + 'static,
{
    /// Create a [`ClusterAggregate`] backed by `node` in `namespace` (`shard = 0`, `shard_count = 1`).
    #[must_use]
    pub fn new<Init, Intents>(
        node: ClusterNode,
        namespace: u64,
        init_state: Init,
        event_intents: Intents,
    ) -> Self
    where
        Init: Fn(&str) -> A + Send + Sync + 'static,
        Intents: Fn(&A::Event) -> Vec<Vec<u8>> + Send + Sync + 'static,
    {
        Self {
            node,
            shard: 0,
            shard_count: 1,
            namespace,
            deadline: DEFAULT_DEADLINE,
            init_state: Arc::new(init_state),
            event_intents: Arc::new(event_intents),
            on_committed: None,
            marker: PhantomData,
        }
    }

    /// Create a [`ClusterAggregate`] initializing absent entities with `A::default()`.
    #[must_use]
    pub fn with_default<Intents>(node: ClusterNode, namespace: u64, event_intents: Intents) -> Self
    where
        A: Default,
        Intents: Fn(&A::Event) -> Vec<Vec<u8>> + Send + Sync + 'static,
    {
        Self::new(node, namespace, |_| A::default(), event_intents)
    }

    /// Select a fixed non-zero cluster shard index (sets `shard_count = 1`).
    #[must_use]
    pub const fn shard(mut self, shard: usize) -> Self {
        self.shard = shard;
        self.shard_count = 1;
        self
    }

    /// Route entities deterministically across `0..shard_count` using [`shard_for_key`].
    #[must_use]
    pub const fn with_shard_count(mut self, shard_count: usize) -> Self {
        self.shard_count = if shard_count == 0 { 1 } else { shard_count };
        self
    }

    /// Override the quorum proposal deadline (default 3s).
    #[must_use]
    pub const fn deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// Register a callback invoked whenever this node commits a replicated turn via `Finish`.
    #[must_use]
    pub fn on_committed<F>(mut self, f: F) -> Self
    where
        F: Fn(&str, u64, &A, &A::Event) + Send + Sync + 'static,
    {
        self.on_committed = Some(Arc::new(f));
        self
    }

    /// Borrow the underlying [`ClusterNode`].
    #[must_use]
    pub const fn node(&self) -> &ClusterNode {
        &self.node
    }

    /// Compute the target shard for `entity_key`.
    ///
    /// Uses [`shard_for_key`] modulo `shard_count` for `<= 256` shards and full 64-bit SHA-256
    /// hashing when `shard_count > 256` so clusters can scale beyond 256 shards uniformly.
    #[must_use]
    pub fn shard_for(&self, entity_key: &str) -> usize {
        if self.shard_count <= 1 {
            self.shard
        } else {
            let routing = format!("{}/{entity_key}", self.namespace);
            if self.shard_count <= 256 {
                usize::from(shard_for_key(&routing)) % self.shard_count
            } else {
                let mut hasher = Sha256::new();
                hasher.update(b"shard\0");
                hasher.update(routing.as_bytes());
                let digest = hasher.finalize();
                let h = u64::from_be_bytes([
                    digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6],
                    digest[7],
                ]);
                usize::try_from(h % (self.shard_count as u64)).unwrap_or(0)
            }
        }
    }

    /// Compute the collision-free canonical replicated [`ChatKey`] for `(namespace, entity_key)`.
    ///
    /// Preserves the exact `entity_key` in [`ChatKey::scope`] so distinct entity strings
    /// never collide even if their numeric hash buckets match.
    #[must_use]
    pub fn entity_chat_key(namespace: u64, entity_key: &str) -> ChatKey {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in entity_key.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        let id = i64::try_from(hash & 0x7FFF_FFFF_FFFF_FFFF)
            .unwrap_or(1)
            .max(1);
        ChatKey::canonical(namespace, id, entity_key)
    }

    /// Compute the replicated [`ChatKey`] for `entity_key` in this executor's namespace.
    #[must_use]
    pub fn chat_key(&self, entity_key: &str) -> ChatKey {
        Self::entity_chat_key(self.namespace, entity_key)
    }

    /// Map a caller-supplied string `command_id` to a stable numeric entity receipt ID.
    #[must_use]
    pub fn command_id_i64(command_id: &str) -> i64 {
        if let Ok(n) = command_id.parse::<i64>() {
            return n;
        }
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in command_id.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        i64::try_from(hash & 0x7FFF_FFFF_FFFF_FFFF).unwrap_or(1)
    }

    async fn resolve_local_owner(
        &self,
        shard: usize,
        key: &ChatKey,
        owner_view: Option<(u64, u64, u64)>,
    ) -> Result<Option<Owner>, DurableError> {
        match owner_view {
            Some((node, boot, epoch))
                if node == self.node.worker().node && boot == self.node.worker().boot =>
            {
                Ok(Some(Owner {
                    worker: self.node.worker(),
                    epoch,
                }))
            }
            Some(_) => Ok(None),
            None => match self
                .node
                .propose(
                    shard,
                    Command::Claim {
                        key: key.clone(),
                        worker: self.node.worker(),
                    },
                    self.deadline,
                )
                .await
                .map_err(map_cluster_err)?
            {
                Outcome::Owned(o) if o.worker == self.node.worker() => Ok(Some(o)),
                _ => Ok(None),
            },
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "fenced Claim -> Begin -> decide -> Finish/Fail loop keeps ticket revocation atomic"
    )]
    async fn execute_pending_detailed(
        &self,
        entity_key: &str,
    ) -> Result<Vec<ExecutedTurnOutcome<A>>, DurableError> {
        let shard = self.shard_for(entity_key);
        let key = self.chat_key(entity_key);
        let mut executed = Vec::new();
        loop {
            let Some(view) = self
                .node
                .read_chat_quorum(shard, key.clone(), self.deadline)
                .await
                .map_err(map_cluster_err)?
            else {
                break;
            };
            if view.inbox.is_empty() || view.running || view.draining_to.is_some() {
                break;
            }
            let Some(owner) = self.resolve_local_owner(shard, &key, view.owner).await? else {
                break;
            };

            let seq = view.done.saturating_add(1);
            let Outcome::Begun(ticket) = self
                .node
                .propose(
                    shard,
                    Command::Begin {
                        key: key.clone(),
                        owner,
                        seq,
                    },
                    self.deadline,
                )
                .await
                .map_err(map_cluster_err)?
            else {
                break;
            };
            let mut turn_guard =
                EntityBeginGuard::new(self.node.clone(), shard, ticket, self.deadline);
            if turn_guard.ticket.as_ref().is_some_and(|t| t.seq() != seq) {
                if let Some(t) = turn_guard.take_ticket() {
                    let _ = self
                        .node
                        .propose(
                            shard,
                            Command::Fail {
                                ticket: t,
                                reason: b"sequence_mismatch".to_vec(),
                            },
                            self.deadline,
                        )
                        .await;
                }
                break;
            }

            let current_state: A = if view.snapshot.is_empty() {
                (self.init_state)(entity_key)
            } else {
                match serde_json::from_slice(&view.snapshot) {
                    Ok(s) => s,
                    Err(err) => {
                        if let Some(t) = turn_guard.take_ticket() {
                            let _ = self
                                .node
                                .propose(
                                    shard,
                                    Command::Fail {
                                        ticket: t,
                                        reason: b"state_decode_error".to_vec(),
                                    },
                                    self.deadline,
                                )
                                .await;
                        }
                        return Err(codec_err(err));
                    }
                }
            };
            let command: A::Command = match serde_json::from_slice(&view.inbox[0].1) {
                Ok(cmd) => cmd,
                Err(err) => {
                    if let Some(t) = turn_guard.take_ticket() {
                        let _ = self
                            .node
                            .propose(
                                shard,
                                Command::Fail {
                                    ticket: t,
                                    reason: b"command_decode_error".to_vec(),
                                },
                                self.deadline,
                            )
                            .await;
                    }
                    return Err(codec_err(err));
                }
            };

            match current_state.decide(&command) {
                Ok(fact) => {
                    let next_state = current_state.evolve(&fact);
                    let next_snap = match serde_json::to_vec(&next_state) {
                        Ok(b) => b,
                        Err(err) => {
                            if let Some(t) = turn_guard.take_ticket() {
                                let _ = self
                                    .node
                                    .propose(
                                        shard,
                                        Command::Fail {
                                            ticket: t,
                                            reason: b"state_encode_error".to_vec(),
                                        },
                                        self.deadline,
                                    )
                                    .await;
                            }
                            return Err(codec_err(err));
                        }
                    };
                    let intents = (self.event_intents)(&fact);
                    let Some(ticket) = turn_guard.take_ticket() else {
                        break;
                    };
                    let fin = self
                        .node
                        .propose(
                            shard,
                            Command::Finish {
                                ticket,
                                snapshot: next_snap,
                                intents,
                            },
                            self.deadline,
                        )
                        .await
                        .map_err(map_cluster_err)?;
                    if fin == Outcome::Finished {
                        if let Some(hook) = &self.on_committed {
                            hook(entity_key, seq, &next_state, &fact);
                        }
                        executed.push(ExecutedTurnOutcome::Accepted(seq, next_state, fact));
                    } else {
                        break;
                    }
                }
                Err(rejection) => {
                    let rej_bytes = match serde_json::to_vec(&rejection) {
                        Ok(b) => b,
                        Err(err) => {
                            if let Some(t) = turn_guard.take_ticket() {
                                let _ = self
                                    .node
                                    .propose(
                                        shard,
                                        Command::Fail {
                                            ticket: t,
                                            reason: b"rejection_encode_error".to_vec(),
                                        },
                                        self.deadline,
                                    )
                                    .await;
                            }
                            return Err(codec_err(err));
                        }
                    };
                    let Some(ticket) = turn_guard.take_ticket() else {
                        break;
                    };
                    let fin = self
                        .node
                        .propose(
                            shard,
                            Command::Finish {
                                ticket,
                                snapshot: view.snapshot,
                                intents: vec![rej_bytes],
                            },
                            self.deadline,
                        )
                        .await
                        .map_err(map_cluster_err)?;
                    if fin == Outcome::Finished {
                        executed.push(ExecutedTurnOutcome::Rejected(seq, rejection));
                    } else {
                        break;
                    }
                }
            }
        }
        Ok(executed)
    }

    /// Transfer ownership of `entity_key` from a failed or partitioned owner onto this node
    /// via quorum-fenced `Command::Recover`, incrementing the owner epoch so any late work
    /// from the previous owner is strictly rejected (`A02`).
    pub async fn recover_owner(&self, entity_key: &str) -> Result<Owner, DurableError> {
        let shard = self.shard_for(entity_key);
        let key = self.chat_key(entity_key);
        let Some(view) = self
            .node
            .read_chat_quorum(shard, key.clone(), self.deadline)
            .await
            .map_err(map_cluster_err)?
        else {
            return Err(DurableError::NotFound);
        };
        let Some((node, boot, epoch)) = view.owner else {
            match self
                .node
                .propose(
                    shard,
                    Command::Claim {
                        key,
                        worker: self.node.worker(),
                    },
                    self.deadline,
                )
                .await
                .map_err(map_cluster_err)?
            {
                Outcome::Owned(owner) => return Ok(owner),
                _ => return Err(DurableError::StaleOwner),
            }
        };
        if node == self.node.worker().node && boot == self.node.worker().boot {
            return Ok(Owner {
                worker: self.node.worker(),
                epoch,
            });
        }
        let old_owner = Owner {
            worker: Worker { node, boot },
            epoch,
        };
        match self
            .node
            .propose(
                shard,
                Command::Recover {
                    key,
                    owner: old_owner,
                    to: self.node.worker(),
                    done: view.done,
                },
                self.deadline,
            )
            .await
            .map_err(map_cluster_err)?
        {
            Outcome::Owned(new_owner) => Ok(new_owner),
            Outcome::Rejected(Rejection::Stale) => Err(DurableError::StaleOwner),
            _ => Err(DurableError::Conflict),
        }
    }

    /// Claim ownership if unowned and execute all pending queued turns for `entity_key`
    /// owned by this node.
    ///
    /// Returns without executing when another worker owns the entity or when the entity is
    /// currently draining for planned handoff.
    pub async fn execute_pending(
        &self,
        entity_key: &str,
    ) -> Result<Vec<(u64, A, A::Event)>, DurableError> {
        let items = self.execute_pending_detailed(entity_key).await?;
        Ok(items
            .into_iter()
            .filter_map(|item| match item {
                ExecutedTurnOutcome::Accepted(seq, state, fact) => Some((seq, state, fact)),
                ExecutedTurnOutcome::Rejected(_, _) => None,
            })
            .collect())
    }
}

impl<A> EntityExecutor<A> for ClusterAggregate<A>
where
    A: Aggregate + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Command: Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Event: Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Rejection: Serialize + DeserializeOwned + Send + Sync + 'static,
{
    async fn submit(
        &self,
        entity_key: &str,
        command_id: &str,
        command: A::Command,
    ) -> Result<SubmitOutcome<A::Event, A::Rejection>, DurableError> {
        let shard = self.shard_for(entity_key);
        let key = self.chat_key(entity_key);
        let cmd_id = Self::command_id_i64(command_id);
        let payload = serde_json::to_vec(&command).map_err(codec_err)?;

        let (seq, duplicate) = match self
            .node
            .propose(shard, Command::enqueue(key, cmd_id, payload), self.deadline)
            .await
            .map_err(map_cluster_err)?
        {
            Outcome::Admitted(seq) => (seq, false),
            Outcome::Duplicate(seq) => (seq, true),
            Outcome::Rejected(Rejection::ConflictingUpdate) => return Ok(SubmitOutcome::Conflict),
            Outcome::Rejected(Rejection::Full) => return Err(DurableError::InboxFull),
            Outcome::Rejected(other) => {
                return Err(DurableError::Storage(StorageError::backend(
                    BackendErrorKind::Unavailable,
                    format!("cluster rejected admission: {other:?}"),
                )));
            }
            _ => return Err(map_cluster_err(ClusterError::Unknown)),
        };

        let executed = self.execute_pending_detailed(entity_key).await?;
        for item in executed {
            match item {
                ExecutedTurnOutcome::Accepted(s, _, fact) => {
                    if s == seq {
                        let reply = (self.event_intents)(&fact).into_iter().next();
                        return Ok(SubmitOutcome::Committed {
                            seq,
                            cursor: None,
                            event: Some(fact),
                            reply,
                            duplicate,
                        });
                    }
                }
                ExecutedTurnOutcome::Rejected(s, rejection) => {
                    if s == seq {
                        return Ok(SubmitOutcome::Rejected { rejection });
                    }
                }
            }
        }

        let shard = self.shard_for(entity_key);
        let key = self.chat_key(entity_key);
        if let Some(view) = self
            .node
            .read_chat_quorum(shard, key, self.deadline)
            .await
            .map_err(map_cluster_err)?
        {
            if let Some((_, payloads)) = view.committed.into_iter().find(|(s, _)| *s == seq) {
                let reply = payloads.into_iter().next();
                return Ok(SubmitOutcome::Committed {
                    seq,
                    cursor: None,
                    event: None,
                    reply,
                    duplicate,
                });
            }
            if view.done >= seq {
                return Ok(SubmitOutcome::Committed {
                    seq,
                    cursor: None,
                    event: None,
                    reply: None,
                    duplicate,
                });
            }
        }

        Ok(SubmitOutcome::Pending { seq })
    }

    async fn read_state(&self, entity_key: &str) -> Result<A, DurableError> {
        let shard = self.shard_for(entity_key);
        let key = self.chat_key(entity_key);
        let Some(view) = self
            .node
            .read_chat_quorum(shard, key, self.deadline)
            .await
            .map_err(map_cluster_err)?
        else {
            return Ok((self.init_state)(entity_key));
        };
        if view.snapshot.is_empty() {
            return Ok((self.init_state)(entity_key));
        }
        serde_json::from_slice(&view.snapshot).map_err(codec_err)
    }

    async fn committed_from(
        &self,
        entity_key: &str,
        from_seq: u64,
    ) -> Result<Vec<CommittedEntry>, DurableError> {
        let shard = self.shard_for(entity_key);
        let key = self.chat_key(entity_key);
        let Some(view) = self
            .node
            .read_chat_quorum(shard, key, self.deadline)
            .await
            .map_err(map_cluster_err)?
        else {
            return Ok(Vec::new());
        };
        Ok(view
            .committed
            .into_iter()
            .filter(|(seq, _)| *seq >= from_seq)
            .map(|(seq, payloads)| CommittedEntry { seq, payloads })
            .collect())
    }
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "used directly as a map_err callback"
)]
fn map_cluster_err(err: ClusterError) -> DurableError {
    DurableError::Storage(StorageError::backend(
        BackendErrorKind::Unavailable,
        err.to_string(),
    ))
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "used directly as a map_err callback"
)]
fn codec_err(err: serde_json::Error) -> DurableError {
    DurableError::Storage(StorageError::backend(
        BackendErrorKind::Corruption,
        err.to_string(),
    ))
}
