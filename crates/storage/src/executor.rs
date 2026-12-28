//! Backend-agnostic durable aggregate execution contract (`EntityExecutor`) and
//! type-erased [`DynEntityExecutor`].
//!
//! Implemented by both single-node durable actors (`relega_tokio::DurableActors`
//! over Memory, SQLite, or PostgreSQL) and replicated consensus clusters
//! (`relega_cluster_net::ClusterAggregate`), allowing application services to switch
//! durability backends without duplicating domain or transport logic.

use std::any::Any;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use relega_core::domain::Aggregate;
use serde::{Deserialize, Serialize};

use crate::durable::DurableError;

/// Outcome of submitting an idempotent command to an [`EntityExecutor`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubmitOutcome<E, R> {
    /// Command was durably admitted at `seq` and is awaiting execution (for example
    /// while an in-flight turn is paused or during a planned cluster ownership drain).
    Pending {
        /// Assigned per-entity sequence number.
        seq: u64,
    },
    /// Command completed and committed atomically at `seq` (either freshly or via
    /// saved idempotent receipt replay).
    Committed {
        /// Committed per-entity sequence number.
        seq: u64,
        /// Monotonic stream position when backed by a durable event stream.
        cursor: Option<u64>,
        /// Committed domain fact (present on fresh execution or when cached).
        event: Option<E>,
        /// Optional cached serialized/text reply payload returned on duplicate retries.
        reply: Option<Vec<u8>>,
        /// True when satisfied from an existing receipt without re-executing.
        duplicate: bool,
    },
    /// Domain aggregate refused the command without mutating state.
    Rejected {
        /// Typed domain refusal.
        rejection: R,
    },
    /// Same `command_id` was previously submitted with different command payload bytes.
    Conflict,
}

/// One committed sequence entry returned by [`EntityExecutor::committed_from`] for
/// disconnected clients catching up by sequence number.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommittedEntry {
    /// Committed per-entity sequence number.
    pub seq: u64,
    /// Committed payloads (facts or replies) recorded for `seq`.
    pub payloads: Vec<Vec<u8>>,
}

/// Unified async execution contract for durable stateful [`Aggregate`] entities.
///
/// Implemented by both local `relega_tokio::DurableActors` (Memory/SQLite/Postgres)
/// and replicated `relega_cluster_net::ClusterAggregate` (live 3-voter TCP+mTLS).
pub trait EntityExecutor<A: Aggregate>: Send + Sync {
    /// Submit an idempotent command for `entity_key` scoped by caller-assigned `command_id`.
    fn submit(
        &self,
        entity_key: &str,
        command_id: &str,
        command: A::Command,
    ) -> impl Future<Output = Result<SubmitOutcome<A::Event, A::Rejection>, DurableError>> + Send;

    /// Read the latest committed aggregate state for `entity_key`.
    fn read_state(&self, entity_key: &str) -> impl Future<Output = Result<A, DurableError>> + Send;

    /// Fetch committed sequence entries starting at `from_seq` (inclusive) for `entity_key`.
    fn committed_from(
        &self,
        entity_key: &str,
        from_seq: u64,
    ) -> impl Future<Output = Result<Vec<CommittedEntry>, DurableError>> + Send;
}

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
type SubmitResult<A> =
    Result<SubmitOutcome<<A as Aggregate>::Event, <A as Aggregate>::Rejection>, DurableError>;

trait ErasedEntityExecutor<A: Aggregate>: Send + Sync {
    fn submit<'a>(
        &'a self,
        entity_key: &'a str,
        command_id: &'a str,
        command: A::Command,
    ) -> BoxFuture<'a, SubmitResult<A>>;

    fn read_state<'a>(&'a self, entity_key: &'a str) -> BoxFuture<'a, Result<A, DurableError>>;

    fn committed_from<'a>(
        &'a self,
        entity_key: &'a str,
        from_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<CommittedEntry>, DurableError>>;
}

impl<A, X> ErasedEntityExecutor<A> for X
where
    A: Aggregate + Send + Sync + 'static,
    A::Command: Send + 'static,
    A::Event: Send + 'static,
    A::Rejection: Send + 'static,
    X: EntityExecutor<A>,
{
    fn submit<'a>(
        &'a self,
        entity_key: &'a str,
        command_id: &'a str,
        command: A::Command,
    ) -> BoxFuture<'a, SubmitResult<A>> {
        Box::pin(EntityExecutor::submit(
            self, entity_key, command_id, command,
        ))
    }

    fn read_state<'a>(&'a self, entity_key: &'a str) -> BoxFuture<'a, Result<A, DurableError>> {
        Box::pin(EntityExecutor::read_state(self, entity_key))
    }

    fn committed_from<'a>(
        &'a self,
        entity_key: &'a str,
        from_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<CommittedEntry>, DurableError>> {
        Box::pin(EntityExecutor::committed_from(self, entity_key, from_seq))
    }
}

/// Cheaply cloneable, type-erased [`EntityExecutor`] hiding whether execution runs on
/// local Memory/SQLite/PostgreSQL actors or a live replicated cluster.
pub struct DynEntityExecutor<A: Aggregate> {
    inner: Arc<dyn ErasedEntityExecutor<A>>,
}

impl<A: Aggregate> Clone for DynEntityExecutor<A> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<A: Aggregate> fmt::Debug for DynEntityExecutor<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynEntityExecutor").finish_non_exhaustive()
    }
}

impl<A> DynEntityExecutor<A>
where
    A: Aggregate + Send + Sync + 'static,
    A::Command: Send + 'static,
    A::Event: Send + 'static,
    A::Rejection: Send + 'static,
{
    /// Erase any [`EntityExecutor<A>`] behind a cloneable [`DynEntityExecutor<A>`].
    #[must_use]
    pub fn new<X: EntityExecutor<A> + 'static>(executor: X) -> Self {
        let any: &dyn Any = &executor;
        if let Some(existing) = any.downcast_ref::<Self>() {
            return existing.clone();
        }
        Self {
            inner: Arc::new(executor),
        }
    }
}

impl<A> EntityExecutor<A> for DynEntityExecutor<A>
where
    A: Aggregate + Send + Sync + 'static,
    A::Command: Send + 'static,
    A::Event: Send + 'static,
    A::Rejection: Send + 'static,
{
    async fn submit(
        &self,
        entity_key: &str,
        command_id: &str,
        command: A::Command,
    ) -> Result<SubmitOutcome<A::Event, A::Rejection>, DurableError> {
        self.inner.submit(entity_key, command_id, command).await
    }

    async fn read_state(&self, entity_key: &str) -> Result<A, DurableError> {
        self.inner.read_state(entity_key).await
    }

    async fn committed_from(
        &self,
        entity_key: &str,
        from_seq: u64,
    ) -> Result<Vec<CommittedEntry>, DurableError> {
        self.inner.committed_from(entity_key, from_seq).await
    }
}
