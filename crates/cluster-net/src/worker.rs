//! Unified cluster worker host bridging [`ClusterNode`] with pure [`Aggregate`]
//! state machines and async [`Program`] handlers via [`ClusterOutboxCollector`].

use std::fmt;
use std::mem;
use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_cluster::{ChatKey, Command, Outcome, Owner, Ticket, Worker};
use relega_core::bot::{Change, Context, Program};
use relega_core::domain::Aggregate;
use relega_core::middleware::CatchUnwind;
use relega_core::router::{FromContext, Routable};
use relega_core::scope::TurnScope;
use serde::{Serialize, de::DeserializeOwned};
use thiserror::Error;

use crate::node::{ClusterError, ClusterNode};

/// Thread-safe handle seeded into [`TurnScope`] by [`ClusterWorkerHost::step_program`]
/// so async handlers record outbound intent payloads committed atomically in [`Command::Finish`].
#[derive(Clone, Default)]
pub struct ClusterOutboxCollector {
    intents: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl fmt::Debug for ClusterOutboxCollector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let len = self
            .intents
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        f.debug_struct("ClusterOutboxCollector")
            .field("intents", &len)
            .finish()
    }
}

impl ClusterOutboxCollector {
    /// Create a fresh empty collector.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Extract [`ClusterOutboxCollector`] from `scope`, if running inside [`ClusterWorkerHost`].
    #[must_use]
    pub fn from_scope(scope: &TurnScope) -> Option<Self> {
        scope.get::<Self>()
    }

    /// Record one serialized outbound intent payload to commit atomically with `Finish`.
    pub fn record_intent(&self, payload: Vec<u8>) {
        self.intents
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(payload);
    }

    /// Record a JSON-serialized outbound intent payload.
    ///
    /// # Errors
    /// Returns serialization error string if `value` cannot be encoded as JSON.
    pub fn record_json_intent<T: Serialize>(&self, value: &T) -> Result<(), String> {
        let bytes = serde_json::to_vec(value).map_err(|err| err.to_string())?;
        self.record_intent(bytes);
        Ok(())
    }

    /// Drain all collected intent payloads in exact submission order.
    #[must_use]
    pub fn take_all(&self) -> Vec<Vec<u8>> {
        let mut guard = self.intents.lock().unwrap_or_else(PoisonError::into_inner);
        mem::take(&mut *guard)
    }
}

impl<S, D, U> FromContext<S, D, U> for ClusterOutboxCollector
where
    U: Routable,
{
    fn from_context(ctx: &Context<'_, S, D, U>, _: &U::Message) -> Self {
        ctx.scope_ref()
            .get::<Self>()
            .expect("ClusterOutboxCollector was not seeded in TurnScope; run via ClusterWorkerHost")
    }
}

/// Errors returned by [`ClusterWorkerHost`] operations.
#[derive(Debug, Error)]
pub enum ClusterWorkerError {
    /// Underlying cluster transport, quorum, or proposal error.
    #[error(transparent)]
    Cluster(#[from] ClusterError),
    /// State or event JSON serialization/deserialization failed.
    #[error("worker codec error: {0}")]
    Codec(String),
}

/// Outcome of executing one cluster inbox turn via [`ClusterWorkerHost`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClusterStep {
    /// Chat has no pending inbox entries or is currently owned by another worker / draining.
    Idle,
    /// Turn succeeded and committed snapshot + intents atomically via `Command::Finish`.
    Finished {
        /// Completed inbox sequence number.
        seq: u64,
        /// Number of outbound intents committed in this turn.
        intents: usize,
    },
    /// Turn failed or panicked and was revoked via `Command::Fail` with a safe diagnostic reason.
    Failed {
        /// Failed inbox sequence number.
        seq: u64,
        /// Redacted diagnostic cause recorded on the chat.
        reason: String,
    },
}

/// High-level cluster worker host eliminating `Claim -> Begin -> dispatch -> Finish/Fail`
/// boilerplate over a live [`ClusterNode`].
#[derive(Clone, Debug)]
pub struct ClusterWorkerHost {
    node: ClusterNode,
    deadline: Duration,
}

impl ClusterWorkerHost {
    /// Wrap `node` with a default quorum proposal `deadline`.
    #[must_use]
    pub const fn new(node: ClusterNode, deadline: Duration) -> Self {
        Self { node, deadline }
    }

    /// Borrow the underlying [`ClusterNode`].
    #[must_use]
    pub const fn node(&self) -> &ClusterNode {
        &self.node
    }

    async fn claim_and_begin(
        &self,
        shard: usize,
        key: &ChatKey,
    ) -> Result<Option<(Ticket, Vec<u8>, Vec<u8>)>, ClusterWorkerError> {
        let Some(view) = self
            .node
            .read_chat_quorum(shard, key.clone(), self.deadline)
            .await?
        else {
            return Ok(None);
        };
        if view.inbox.is_empty() || view.running || view.draining_to.is_some() {
            return Ok(None);
        }

        let owner = match view.owner {
            Some((node_id, boot, epoch)) => {
                let current = Owner {
                    worker: Worker {
                        node: node_id,
                        boot,
                    },
                    epoch,
                };
                if current.worker != self.node.worker() {
                    return Ok(None);
                }
                current
            }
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
                .await?
            {
                Outcome::Owned(claimed) if claimed.worker == self.node.worker() => claimed,
                _ => return Ok(None),
            },
        };

        let next_seq = view.done.saturating_add(1);
        let Outcome::Begun(ticket) = self
            .node
            .propose(
                shard,
                Command::Begin {
                    key: key.clone(),
                    owner,
                    seq: next_seq,
                },
                self.deadline,
            )
            .await?
        else {
            return Ok(None);
        };

        let (_, payload) = view.inbox[0].clone();
        Ok(Some((ticket, view.snapshot, payload)))
    }

    async fn fail_turn(
        &self,
        shard: usize,
        ticket: Ticket,
        reason: &'static str,
    ) -> Result<ClusterStep, ClusterWorkerError> {
        let seq = ticket.seq();
        let _ = self
            .node
            .propose(
                shard,
                Command::Fail {
                    ticket,
                    reason: reason.as_bytes().to_vec(),
                },
                self.deadline,
            )
            .await?;
        Ok(ClusterStep::Failed {
            seq,
            reason: String::from(reason),
        })
    }

    /// Execute one head turn for `(shard, key)` using a pure JSON-encoded [`Aggregate`].
    ///
    /// Pure `decide` / `evolve` performs zero I/O; domain rejections commit unchanged state
    /// with a serialized rejection intent, while codec errors invoke `Command::Fail`.
    ///
    /// # Errors
    /// Propagates [`ClusterWorkerError`] on quorum or serialization failure.
    pub async fn step_aggregate<A, F>(
        &self,
        shard: usize,
        key: &ChatKey,
        init_state: impl FnOnce() -> A,
        event_intents: F,
    ) -> Result<ClusterStep, ClusterWorkerError>
    where
        A: Aggregate + Serialize + DeserializeOwned,
        A::Command: DeserializeOwned,
        A::Event: Serialize,
        A::Rejection: Serialize,
        F: FnOnce(&A::Event) -> Vec<Vec<u8>>,
    {
        let Some((ticket, snapshot_bytes, input_bytes)) = self.claim_and_begin(shard, key).await?
        else {
            return Ok(ClusterStep::Idle);
        };
        let seq = ticket.seq();

        let state: A = if snapshot_bytes.is_empty() {
            init_state()
        } else if let Ok(decoded) = serde_json::from_slice(&snapshot_bytes) {
            decoded
        } else {
            return self.fail_turn(shard, ticket, "state_decode_error").await;
        };

        let Ok(command) = serde_json::from_slice::<A::Command>(&input_bytes) else {
            return self.fail_turn(shard, ticket, "command_decode_error").await;
        };

        let (next_snapshot, intents) = match state.decide(&command) {
            Ok(event) => {
                let next = state.evolve(&event);
                let snap = serde_json::to_vec(&next)
                    .map_err(|err| ClusterWorkerError::Codec(err.to_string()))?;
                (snap, event_intents(&event))
            }
            Err(rejection) => {
                let rej_bytes = serde_json::to_vec(&rejection)
                    .map_err(|err| ClusterWorkerError::Codec(err.to_string()))?;
                (snapshot_bytes, vec![rej_bytes])
            }
        };
        let count = intents.len();
        let _ = self
            .node
            .propose(
                shard,
                Command::Finish {
                    ticket,
                    snapshot: next_snapshot,
                    intents,
                },
                self.deadline,
            )
            .await?;
        Ok(ClusterStep::Finished {
            seq,
            intents: count,
        })
    }

    /// Execute one head turn for `(shard, key)` using an async [`Program`] with a
    /// [`ClusterOutboxCollector`] seeded into [`TurnScope`] and panic isolation via [`CatchUnwind`].
    ///
    /// # Errors
    /// Propagates [`ClusterWorkerError`] on quorum or serialization failure.
    pub async fn step_program<P, S, E, D, M, Out>(
        &self,
        shard: usize,
        key: &ChatKey,
        program: &P,
        init_state: impl FnOnce() -> S,
    ) -> Result<ClusterStep, ClusterWorkerError>
    where
        P: Program<S, E, D, M, Out>,
        S: Serialize + DeserializeOwned + Send + Sync,
        E: Send,
        D: Sync,
        M: DeserializeOwned + Send + Sync,
        Out: Serialize + Send,
    {
        let Some((ticket, snapshot_bytes, input_bytes)) = self.claim_and_begin(shard, key).await?
        else {
            return Ok(ClusterStep::Idle);
        };
        let seq = ticket.seq();

        let state: S = if snapshot_bytes.is_empty() {
            init_state()
        } else if let Ok(decoded) = serde_json::from_slice(&snapshot_bytes) {
            decoded
        } else {
            return self.fail_turn(shard, ticket, "state_decode_error").await;
        };

        let Ok(event) = serde_json::from_slice::<M>(&input_bytes) else {
            return self.fail_turn(shard, ticket, "event_decode_error").await;
        };

        let collector = ClusterOutboxCollector::new();
        let scope = TurnScope::new();
        scope.insert(collector.clone());

        let ctx = Context::with_scope_ref(&state, program.dependencies(), &event, &scope);
        let fut = program.dispatch_in(ctx);
        let pinned = pin!(fut);
        match CatchUnwind::new(pinned).await {
            Ok(Ok(change)) => {
                let next_state_opt = match change {
                    Change::Pass | Change::Handled | Change::Reply(_) => None,
                    Change::Set(next) | Change::SetAndReply(next, _) => Some(next),
                };
                let next_snapshot = match next_state_opt {
                    Some(next) => serde_json::to_vec(&next)
                        .map_err(|err| ClusterWorkerError::Codec(err.to_string()))?,
                    None => serde_json::to_vec(&state)
                        .map_err(|err| ClusterWorkerError::Codec(err.to_string()))?,
                };
                let intents = collector.take_all();
                let count = intents.len();
                let _ = self
                    .node
                    .propose(
                        shard,
                        Command::Finish {
                            ticket,
                            snapshot: next_snapshot,
                            intents,
                        },
                        self.deadline,
                    )
                    .await?;
                Ok(ClusterStep::Finished {
                    seq,
                    intents: count,
                })
            }
            Ok(Err(_)) => {
                let _ = self
                    .node
                    .propose(
                        shard,
                        Command::Fail {
                            ticket,
                            reason: b"handler_error".to_vec(),
                        },
                        self.deadline,
                    )
                    .await?;
                Ok(ClusterStep::Failed {
                    seq,
                    reason: String::from("handler_error"),
                })
            }
            Err(_) => {
                let _ = self
                    .node
                    .propose(
                        shard,
                        Command::Fail {
                            ticket,
                            reason: b"handler_panic".to_vec(),
                        },
                        self.deadline,
                    )
                    .await?;
                Ok(ClusterStep::Failed {
                    seq,
                    reason: String::from("handler_panic"),
                })
            }
        }
    }
}
