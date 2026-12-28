//! Replicated [`EntityExecutor`] implementation ([`ClusterAggregate`]) executing any
//! pure [`Aggregate`] over a live [`ClusterNode`] with deterministic entity addressing,
//! quorum reads, idempotent receipts, and planned `Drain -> Activate` handoff support.

use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;
use std::time::Duration;

use relega_cluster::{ChatKey, Command, Outcome, Owner, Rejection};
use relega_core::domain::Aggregate;
use relega_storage::{
    BackendErrorKind, CommittedEntry, DurableError, EntityExecutor, StorageError, SubmitOutcome,
};
use serde::{Serialize, de::DeserializeOwned};

use crate::node::{ClusterError, ClusterNode};

const DEFAULT_DEADLINE: Duration = Duration::from_secs(3);

type InitFn<A> = Arc<dyn Fn(&str) -> A + Send + Sync>;
type IntentsFn<A> = Arc<dyn Fn(&<A as Aggregate>::Event) -> Vec<Vec<u8>> + Send + Sync>;
type OnCommittedFn<A> = Arc<dyn Fn(&str, u64, &A, &<A as Aggregate>::Event) + Send + Sync>;

/// Replicated [`EntityExecutor`] driving a pure JSON-encoded [`Aggregate`] over a live
/// [`ClusterNode`].
///
/// Shares the exact [`EntityExecutor`] contract with single-node `relega_tokio::DurableActors`,
/// allowing services to switch between Memory, SQLite, PostgreSQL, and a 3-voter TCP+mTLS
/// cluster without duplicating domain logic.
pub struct ClusterAggregate<A: Aggregate> {
    node: ClusterNode,
    shard: usize,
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
    /// Create a [`ClusterAggregate`] backed by `node` in `namespace` (`shard = 0`).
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

    /// Select a non-zero cluster shard index.
    #[must_use]
    pub const fn shard(mut self, shard: usize) -> Self {
        self.shard = shard;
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

    /// Compute the deterministic replicated [`ChatKey`] for `(namespace, entity_key)`.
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
        ChatKey::entity(namespace, id)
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
                    self.shard,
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

    /// Claim ownership if unowned and execute all pending queued turns for `entity_key`
    /// owned by this node.
    ///
    /// Returns without executing when another worker owns the entity or when the entity is
    /// currently draining for planned handoff.
    pub async fn execute_pending(
        &self,
        entity_key: &str,
    ) -> Result<Vec<(u64, A, A::Event)>, DurableError> {
        let key = self.chat_key(entity_key);
        let mut executed = Vec::new();
        loop {
            let Some(view) = self
                .node
                .read_chat_quorum(self.shard, key.clone(), self.deadline)
                .await
                .map_err(map_cluster_err)?
            else {
                break;
            };
            if view.inbox.is_empty() || view.running || view.draining_to.is_some() {
                break;
            }
            let Some(owner) = self.resolve_local_owner(&key, view.owner).await? else {
                break;
            };

            let seq = view.done.saturating_add(1);
            let current_state: A = if view.snapshot.is_empty() {
                (self.init_state)(entity_key)
            } else {
                serde_json::from_slice(&view.snapshot).map_err(codec_err)?
            };
            let command: A::Command =
                serde_json::from_slice(&view.inbox[0].1).map_err(codec_err)?;

            let Outcome::Begun(ticket) = self
                .node
                .propose(
                    self.shard,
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

            match current_state.decide(&command) {
                Ok(fact) => {
                    let next_state = current_state.evolve(&fact);
                    let next_snap = serde_json::to_vec(&next_state).map_err(codec_err)?;
                    let intents = (self.event_intents)(&fact);
                    let fin = self
                        .node
                        .propose(
                            self.shard,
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
                        executed.push((seq, next_state, fact));
                    } else {
                        break;
                    }
                }
                Err(rejection) => {
                    let rej_bytes = serde_json::to_vec(&rejection).map_err(codec_err)?;
                    let _ = self
                        .node
                        .propose(
                            self.shard,
                            Command::Finish {
                                ticket,
                                snapshot: view.snapshot,
                                intents: vec![rej_bytes],
                            },
                            self.deadline,
                        )
                        .await
                        .map_err(map_cluster_err)?;
                }
            }
        }
        Ok(executed)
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
        let key = self.chat_key(entity_key);
        let cmd_id = Self::command_id_i64(command_id);
        let payload = serde_json::to_vec(&command).map_err(codec_err)?;

        let (seq, duplicate) = match self
            .node
            .propose(
                self.shard,
                Command::enqueue(key, cmd_id, payload),
                self.deadline,
            )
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

        let executed = self.execute_pending(entity_key).await?;
        if let Some((_, _, fact)) = executed.into_iter().find(|(s, _, _)| *s == seq) {
            let reply = (self.event_intents)(&fact).into_iter().next();
            return Ok(SubmitOutcome::Committed {
                seq,
                cursor: None,
                event: Some(fact),
                reply,
                duplicate,
            });
        }

        let committed = self.committed_from(entity_key, seq).await?;
        if let Some(entry) = committed.into_iter().find(|c| c.seq == seq) {
            let reply = entry.payloads.into_iter().next();
            return Ok(SubmitOutcome::Committed {
                seq,
                cursor: None,
                event: None,
                reply,
                duplicate,
            });
        }

        Ok(SubmitOutcome::Pending { seq })
    }

    async fn read_state(&self, entity_key: &str) -> Result<A, DurableError> {
        let key = self.chat_key(entity_key);
        let Some(view) = self
            .node
            .read_chat_quorum(self.shard, key, self.deadline)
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
        let key = self.chat_key(entity_key);
        let Some(view) = self
            .node
            .read_chat_quorum(self.shard, key, self.deadline)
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
