//! Live Tokio actor pool backed by any [`DurableHost`] (`MemoryDurableHost`,
//! `SqliteDurableHost`, `PostgresDurableHost` via [`DynDurableHost`]).
//!
//! Combines the full sharded `Registry` actor runtime (in-RAM state cache, cached
//! `owner_epoch` per key, `SelfHandle`, `ActorTimers`, `Scene` stage tracking,
//! health probes, and flight recorder) with two-transaction durable turns (`admit`
//! → `Aggregate::decide`/`evolve` → `complete_turn`), resumable stream replay, and
//! [`EntityExecutor`].

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_core::domain::Aggregate;
use relega_core::messaging::{AckStatus, DeliveryPolicy, GapReport};
use relega_core::scene::Scene;
use relega_core::scope::TurnScope;
use relega_storage::{
    AdmitOutcome, AdmitRequest, BackendErrorKind, CommittedEntry, DurableError, DurableHost,
    DynDurableHost, EntityExecutor, FactSpec, RetentionPolicy, StorageError, SubmitOutcome,
    SubscriberRetentionMode, SubscriptionPoll, TurnCommit, TurnCommitKind,
};
use serde::{Serialize, de::DeserializeOwned};
use thiserror::Error;
use tokio::sync::oneshot;

use crate::lifecycle::{ActorTimers, AskError, SelfHandle};
use crate::registry::{ConfigError, Initialize, Registry, TurnError};
use crate::system::{BoxFuture, ComponentInspectorSnapshot, DynActors, SystemComponent};
use crate::telemetry::HealthReport;

/// Where an entity's command loop executes, kept orthogonal to where its durable state lives (`A05`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ExecutionPlacement {
    /// Commands execute on a local in-process Tokio [`DurableActors`] pool.
    InProcessTokio,
    /// Commands execute across replicated cluster nodes with quorum consensus ownership.
    ReplicatedCluster,
}

/// Declarative per-entity storage tier selected by business contract (`A05`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntityStorageKind {
    /// Volatile in-RAM host (`MemoryDurableHost`); never survives process restart.
    EphemeralMemory,
    /// Single-node file-backed SQLite (`WAL` + `PRAGMA synchronous = FULL`).
    LocalSqlite,
    /// Single-primary server database (`PostgresDurableHost`).
    ServerPostgres,
    /// External key-value store (`RedisStore`); KV-only without two-transaction `DurableHost`.
    ServerRedis,
    /// Multi-node quorum-replicated cluster storage (`ClusterDurableHost` / `ClusterAggregate`).
    ClusterQuorum,
}

/// Honest, non-negotiable capability matrix reported by each [`EntityStorageKind`] (`A05`).
#[expect(
    clippy::struct_excessive_bools,
    reason = "declarative five-dimension capability matrix for storage tier validation"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageCapabilities {
    /// Persisted state and receipts survive process restart.
    pub survives_restart: bool,
    /// Supports atomic outbox insertion and fenced pre-send delivery claims.
    pub durable_outbox: bool,
    /// Supports durable persisted schedules surviving owner restarts.
    pub durable_timers: bool,
    /// Replicates writes across a multi-node quorum and rejects writes without quorum.
    pub replicated_quorum: bool,
    /// Supports two-transaction `DurableHost` turns (`admit` + `complete_turn`).
    pub transactional_turns: bool,
}

impl EntityStorageKind {
    /// Stable lowercase label used in diagnostics, logs, and topology comparisons.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EphemeralMemory => "ephemeral_memory",
            Self::LocalSqlite => "local_sqlite",
            Self::ServerPostgres => "server_postgres",
            Self::ServerRedis => "server_redis",
            Self::ClusterQuorum => "cluster_quorum",
        }
    }

    /// Return the exact durability and execution guarantees provided by this storage tier.
    #[must_use]
    pub const fn capabilities(self) -> StorageCapabilities {
        match self {
            Self::EphemeralMemory => StorageCapabilities {
                survives_restart: false,
                durable_outbox: false,
                durable_timers: false,
                replicated_quorum: false,
                transactional_turns: true,
            },
            Self::LocalSqlite | Self::ServerPostgres => StorageCapabilities {
                survives_restart: true,
                durable_outbox: true,
                durable_timers: true,
                replicated_quorum: false,
                transactional_turns: true,
            },
            Self::ServerRedis => StorageCapabilities {
                survives_restart: true,
                durable_outbox: false,
                durable_timers: false,
                replicated_quorum: false,
                transactional_turns: false,
            },
            Self::ClusterQuorum => StorageCapabilities {
                survives_restart: true,
                durable_outbox: true,
                durable_timers: true,
                replicated_quorum: true,
                transactional_turns: true,
            },
        }
    }
}

/// Minimum guarantees an entity type requires from its chosen [`EntityStorageKind`] (`A05`).
#[expect(
    clippy::struct_excessive_bools,
    reason = "declarative five-dimension requirement matrix checked against StorageCapabilities"
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RequiredStorageGuarantees {
    /// Entity state and receipts must survive process restart.
    pub survives_restart: bool,
    /// Entity requires atomic outbox persistence with fenced delivery claims.
    pub durable_outbox: bool,
    /// Entity requires persisted schedules that survive owner crashes.
    pub durable_timers: bool,
    /// Entity requires multi-node quorum replication.
    pub replicated_quorum: bool,
    /// Entity requires transactional two-phase turns (`DurableHost`).
    pub transactional_turns: bool,
}

impl RequiredStorageGuarantees {
    /// Ephemeral entity contract (only transactional turn execution in RAM; restart loss allowed).
    #[must_use]
    pub const fn ephemeral() -> Self {
        Self {
            survives_restart: false,
            durable_outbox: false,
            durable_timers: false,
            replicated_quorum: false,
            transactional_turns: true,
        }
    }

    /// Single-node or primary-database durable contract (survives restart, outbox, and timers).
    #[must_use]
    pub const fn local_durable() -> Self {
        Self {
            survives_restart: true,
            durable_outbox: true,
            durable_timers: true,
            replicated_quorum: false,
            transactional_turns: true,
        }
    }

    /// Multi-node cluster durable contract requiring quorum replication.
    #[must_use]
    pub const fn replicated_durable() -> Self {
        Self {
            survives_restart: true,
            durable_outbox: true,
            durable_timers: true,
            replicated_quorum: true,
            transactional_turns: true,
        }
    }
}

/// Declarative per-entity binding between entity type, execution placement, storage tier,
/// and required guarantees (`A05`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntityStorageSpec {
    /// Logical entity type name (e.g. `"booking.room"`, `"support.case"`).
    pub entity_type: String,
    /// Where entity turns execute.
    pub placement: ExecutionPlacement,
    /// Backing storage tier chosen for this entity type.
    pub storage: EntityStorageKind,
    /// Minimum durability and consistency guarantees checked before the first event.
    pub required: RequiredStorageGuarantees,
}

/// Error returned when an [`EntityStorageSpec`] requests unsupported guarantees, an
/// incompatible placement, or a backend that has not been explicitly configured (`A05`).
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum StorageSelectionError {
    /// Chosen storage tier cannot satisfy one or more required entity guarantees.
    #[error(
        "entity `{entity_type}` requires guarantees {missing_guarantees:?} unsupported by storage `{}`",
        storage.as_str()
    )]
    UnsupportedGuarantee {
        /// Entity type name.
        entity_type: String,
        /// Requested storage tier.
        storage: EntityStorageKind,
        /// Specific guarantees missing on `storage`.
        missing_guarantees: Vec<&'static str>,
    },
    /// Chosen execution placement cannot pair with the chosen storage tier.
    #[error(
        "entity `{entity_type}` cannot pair placement `{placement:?}` with storage `{}`",
        storage.as_str()
    )]
    IncompatiblePlacement {
        /// Entity type name.
        entity_type: String,
        /// Requested execution placement.
        placement: ExecutionPlacement,
        /// Requested storage tier.
        storage: EntityStorageKind,
    },
    /// Requested storage tier was not explicitly registered (never falls back silently to memory).
    #[error(
        "storage `{}` is not configured in EntityHostCatalog for entity `{entity_type}` (silent fallback to memory is forbidden)",
        storage.as_str()
    )]
    BackendNotConfigured {
        /// Entity type name.
        entity_type: String,
        /// Unconfigured storage tier.
        storage: EntityStorageKind,
    },
}

impl EntityStorageSpec {
    /// Create a new per-entity storage specification.
    #[must_use]
    pub fn new(
        entity_type: impl Into<String>,
        placement: ExecutionPlacement,
        storage: EntityStorageKind,
        required: RequiredStorageGuarantees,
    ) -> Self {
        Self {
            entity_type: entity_type.into(),
            placement,
            storage,
            required,
        }
    }

    /// Validate placement compatibility and required guarantees BEFORE processing any event.
    pub fn validate(&self) -> Result<(), StorageSelectionError> {
        if self.placement == ExecutionPlacement::ReplicatedCluster
            && self.storage != EntityStorageKind::ClusterQuorum
        {
            return Err(StorageSelectionError::IncompatiblePlacement {
                entity_type: self.entity_type.clone(),
                placement: self.placement,
                storage: self.storage,
            });
        }
        let caps = self.storage.capabilities();
        let mut missing = Vec::new();
        if self.required.survives_restart && !caps.survives_restart {
            missing.push("survives_restart");
        }
        if self.required.durable_outbox && !caps.durable_outbox {
            missing.push("durable_outbox");
        }
        if self.required.durable_timers && !caps.durable_timers {
            missing.push("durable_timers");
        }
        if self.required.replicated_quorum && !caps.replicated_quorum {
            missing.push("replicated_quorum");
        }
        if self.required.transactional_turns && !caps.transactional_turns {
            missing.push("transactional_turns");
        }
        if !missing.is_empty() {
            return Err(StorageSelectionError::UnsupportedGuarantee {
                entity_type: self.entity_type.clone(),
                storage: self.storage,
                missing_guarantees: missing,
            });
        }
        Ok(())
    }
}

/// Explicit catalog of configured [`DynDurableHost`] backends keyed by [`EntityStorageKind`] (`A05`).
///
/// Never installs an implicit in-memory fallback: requesting an unconfigured tier fails fast
/// with [`StorageSelectionError::BackendNotConfigured`].
#[derive(Clone, Default)]
pub struct EntityHostCatalog {
    hosts: BTreeMap<EntityStorageKind, DynDurableHost>,
}

impl fmt::Debug for EntityHostCatalog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntityHostCatalog")
            .field("configured_tiers", &self.hosts.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl EntityHostCatalog {
    /// Create an empty catalog with zero configured backends.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Explicitly register a [`DynDurableHost`] for `kind`.
    #[must_use]
    pub fn with_host(mut self, kind: EntityStorageKind, host: impl Into<DynDurableHost>) -> Self {
        self.hosts.insert(kind, host.into());
        self
    }

    /// Register or replace a [`DynDurableHost`] for `kind` in place.
    pub fn register(&mut self, kind: EntityStorageKind, host: impl Into<DynDurableHost>) {
        self.hosts.insert(kind, host.into());
    }

    /// Validate `spec` and resolve its explicitly configured [`DynDurableHost`].
    pub fn resolve_host(
        &self,
        spec: &EntityStorageSpec,
    ) -> Result<DynDurableHost, StorageSelectionError> {
        spec.validate()?;
        self.hosts.get(&spec.storage).cloned().ok_or_else(|| {
            StorageSelectionError::BackendNotConfigured {
                entity_type: spec.entity_type.clone(),
                storage: spec.storage,
            }
        })
    }

    /// Validate `spec`, resolve its configured host (never silently falling back to memory),
    /// and construct a [`DurableActorsBuilder`] for `A` without touching `Aggregate::decide`/`evolve`.
    pub fn build_durable_actors<A, F>(
        &self,
        spec: &EntityStorageSpec,
        init_state: F,
    ) -> Result<DurableActorsBuilder<A>, StorageSelectionError>
    where
        A: Aggregate + Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
        A::Command: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
        A::Event: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
        A::Rejection: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
        F: Fn(&str) -> Result<A, DurableError> + Send + Sync + 'static,
    {
        let host = self.resolve_host(spec)?;
        Ok(DurableActors::builder(host, init_state).namespace(&spec.entity_type))
    }
}

/// Configuration for [`DurableActors`].
#[derive(Clone, Debug)]
pub struct DurableActorsConfig {
    /// Prefix prepended to entity keys to form `DurableHost` actor addresses (e.g. `"room:"`).
    pub address_prefix: String,
    /// Prefix prepended to entity keys to form durable stream IDs (e.g. `"stream:room:"`).
    pub stream_prefix: String,
    /// Prefix prepended to receipt keys (e.g. `"rcpt:room:"`).
    pub receipt_prefix: String,
    /// Application schema version stamped on persisted snapshots and facts.
    pub schema_version: u32,
    /// Completed receipt retention TTL.
    pub receipt_ttl: Option<Duration>,
    /// Per-address durable inbox capacity passed to `AdmitRequest`.
    pub inbox_capacity: usize,
    /// Per-key live actor mailbox capacity.
    pub mailbox_capacity: usize,
    /// Global in-flight turn limit.
    pub max_in_flight: usize,
    /// Maximum live actors retained in RAM.
    pub max_actors: usize,
    /// Optional idle eviction timeout (`None` disables eviction).
    pub idle_timeout: Option<Duration>,
    /// Per-actor flight recorder capacity (`0` disables).
    pub flight_recorder: usize,
    /// Fenced owner identifier stamped on `claim_owner` / `complete_turn`.
    pub worker_id: String,
}

impl Default for DurableActorsConfig {
    fn default() -> Self {
        Self {
            address_prefix: String::from("actor:"),
            stream_prefix: String::from("stream:"),
            receipt_prefix: String::from("rcpt:"),
            schema_version: 1,
            receipt_ttl: Some(Duration::from_secs(3_600)),
            inbox_capacity: 1024,
            mailbox_capacity: 64,
            max_in_flight: 256,
            max_actors: 1024,
            idle_timeout: None,
            flight_recorder: 32,
            worker_id: format!("worker-{}", process::id()),
        }
    }
}

/// Atomic stream replay plan returned by [`DurableActors::plan_replay`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamReplayPlan<E> {
    /// No cursor requested; start live delivery at `current_cursor`.
    LiveOnly {
        /// Current stream head position.
        current_cursor: u64,
    },
    /// Replay `events` in ascending stream-position order strictly before switching to live.
    Replay {
        /// `(stream_pos, decoded_event)` pairs strictly after the requested cursor.
        events: Vec<(u64, E)>,
        /// Current stream head position.
        current_cursor: u64,
    },
    /// Requested cursor fell behind the compacted retention window; caller must resync from snapshot.
    Gap {
        /// Retention gap bounds.
        report: GapReport,
        /// Current stream head position.
        current_cursor: u64,
    },
}

/// Turn-local handle passed to [`DurableActorsBuilder::on_committed`], enabling
/// follow-up durable commands (`tell_command`) and keyed actor timers (`schedule_command` /
/// `cancel_timer`) directly on the committing actor without exposing internal message types.
pub struct CommitContext<'a, A: Aggregate> {
    key: &'a str,
    state: &'a A,
    event: &'a A::Event,
    seq: u64,
    cursor: u64,
    scope: &'a TurnScope,
    tell_fn: &'a dyn Fn(A::Command),
    schedule_fn: &'a dyn Fn(String, Duration, A::Command),
    cancel_fn: &'a dyn Fn(String),
}

impl<'a, A: Aggregate> CommitContext<'a, A> {
    /// Entity key of the committing actor.
    #[must_use]
    pub const fn key(&self) -> &'a str {
        self.key
    }

    /// Newly committed aggregate state.
    #[must_use]
    pub const fn state(&self) -> &'a A {
        self.state
    }

    /// Newly committed domain fact.
    #[must_use]
    pub const fn event(&self) -> &'a A::Event {
        self.event
    }

    /// Per-entity committed sequence number.
    #[must_use]
    pub const fn seq(&self) -> u64 {
        self.seq
    }

    /// Monotonic durable stream cursor assigned to this fact.
    #[must_use]
    pub const fn cursor(&self) -> u64 {
        self.cursor
    }

    /// Borrow the active turn's [`TurnScope`].
    #[must_use]
    pub const fn scope(&self) -> &'a TurnScope {
        self.scope
    }

    /// Enqueue a follow-up durable command on this same actor via [`SelfHandle::tell`].
    ///
    /// Bounded automatically by `Registry::max_hop_depth`.
    pub fn tell_command(&self, command: A::Command) {
        (self.tell_fn)(command);
    }

    /// Arm (or replace/debounce) an in-memory [`ActorTimers`] timer on this actor that
    /// dispatches `command` through the durable turn pipeline after `delay`.
    pub fn schedule_command(
        &self,
        timer_key: impl Into<String>,
        delay: Duration,
        command: A::Command,
    ) {
        (self.schedule_fn)(timer_key.into(), delay, command);
    }

    /// Cancel a previously armed timer under `timer_key`.
    pub fn cancel_timer(&self, timer_key: impl Into<String>) {
        (self.cancel_fn)(timer_key.into());
    }
}

type InitStateFn<A> = Arc<dyn Fn(&str) -> Result<A, DurableError> + Send + Sync>;
type ReplyExtractorFn<A> = Arc<dyn Fn(&<A as Aggregate>::Event) -> Option<Vec<u8>> + Send + Sync>;
type OnCommittedFn<A> = Arc<dyn Fn(CommitContext<'_, A>) + Send + Sync>;
type StageExtractorFn<A> = Arc<dyn Fn(&A) -> Option<String> + Send + Sync>;
type AfterAdmitHook =
    Arc<dyn Fn(&str, u64) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

#[derive(Clone)]
struct DurableSession<A> {
    state: A,
    owner_epoch: u64,
    revision: u64,
    stream_cursor: u64,
}

type InspectCallback<A> = Arc<Mutex<Option<Box<dyn FnOnce(&A, u64) + Send>>>>;

enum DurableAction<A: Aggregate> {
    ExecuteAdmitted {
        seq: u64,
        receipt_key: String,
        command: A::Command,
    },
    InternalCommand {
        command: A::Command,
    },
    Inspect {
        callback: InspectCallback<A>,
    },
    Compact {
        retain_from_pos: u64,
    },
}

struct DurableMsg<A: Aggregate> {
    key: String,
    action: DurableAction<A>,
}

enum DurableReply<A: Aggregate> {
    Submit(SubmitOutcome<A::Event, A::Rejection>),
    Unit,
}

#[derive(Clone)]
struct DurableDeps<A: Aggregate> {
    init_state: InitStateFn<A>,
    host: DynDurableHost,
    config: DurableActorsConfig,
    seq_gen: Arc<AtomicU64>,
    reply_extractor: Option<ReplyExtractorFn<A>>,
    on_committed: Option<OnCommittedFn<A>>,
}

impl<A: Aggregate> DurableDeps<A> {
    fn address(&self, key: &str) -> String {
        format!("{}{key}", self.config.address_prefix)
    }

    fn stream_id(&self, key: &str) -> String {
        self.host.actor_stream_id(
            &self.address(key),
            format!("{}{key}", self.config.stream_prefix),
        )
    }

    fn receipt_key(&self, key: &str, command_id: &str) -> String {
        format!("{}{key}:{command_id}", self.config.receipt_prefix)
    }

    fn next_auto_id(&self) -> String {
        let n = self.seq_gen.fetch_add(1, Ordering::Relaxed);
        format!("auto-{n}")
    }
}

impl<A> Initialize<String, DurableSession<A>, DurableError> for DurableDeps<A>
where
    A: Aggregate + DeserializeOwned + Send + Sync + 'static,
{
    async fn initialize(&self, key: String) -> Result<DurableSession<A>, DurableError> {
        let addr = self.address(&key);
        let stream_id = self.stream_id(&key);
        let existing = self.host.actor(&addr).await?;
        let next_epoch = existing
            .as_ref()
            .map_or(1, |row| row.owner_epoch.saturating_add(1));
        let claimed = self
            .host
            .claim_owner(&addr, &self.config.worker_id, next_epoch)
            .await?;
        // The previous owner may commit between actor() and claim_owner(). Always
        // take the snapshot and its revision from the same atomic claim.
        let state = if claimed.snapshot.is_empty() {
            (self.init_state)(&key)?
        } else {
            serde_json::from_slice(&claimed.snapshot).map_err(codec_err)?
        };
        let stream_cursor = self.host.stream_revision(&stream_id).await?;

        Ok(DurableSession {
            state,
            owner_epoch: claimed.owner_epoch,
            revision: claimed.revision,
            stream_cursor,
        })
    }
}

struct DurablePlugin<A>(PhantomData<fn() -> A>);

impl<A> DurablePlugin<A>
where
    A: Aggregate + Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Command: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Event: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Rejection: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
{
    async fn execute_turn(
        ctx: &Context<'_, DurableSession<A>, DurableDeps<A>, DurableMsg<A>>,
        target_seq: u64,
        receipt_key: &str,
        command: &A::Command,
    ) -> Result<Change<DurableSession<A>, DurableReply<A>>, DurableError> {
        let addr = ctx.deps.address(&ctx.update.key);
        let mut session = ctx.session.clone();

        // Drain any earlier admitted inbox entries strictly in FIFO `seq` order so
        // concurrent admissions and crash-after-Tx1 restarts never hit SequenceMismatch.
        while let Some(head) = ctx.deps.host.peek_head(&addr).await? {
            if head.seq >= target_seq {
                break;
            }
            if head.codec != "json/v1" {
                return Err(DurableError::SequenceMismatch);
            }
            let earlier: A::Command = serde_json::from_slice(&head.payload).map_err(codec_err)?;
            let _ = Self::commit_one(ctx, &mut session, head.seq, &earlier).await?;
        }

        let outcome = match ctx.deps.host.peek_head(&addr).await? {
            Some(head) if head.seq == target_seq => {
                Self::commit_one(ctx, &mut session, target_seq, command).await?
            }
            _ => {
                Self::outcome_from_receipt(ctx, receipt_key, target_seq, session.stream_cursor)
                    .await?
            }
        };

        Ok(Change::SetAndReply(session, DurableReply::Submit(outcome)))
    }

    async fn outcome_from_receipt(
        ctx: &Context<'_, DurableSession<A>, DurableDeps<A>, DurableMsg<A>>,
        receipt_key: &str,
        seq: u64,
        stream_cursor: u64,
    ) -> Result<SubmitOutcome<A::Event, A::Rejection>, DurableError> {
        if let Some(rcpt) = ctx.deps.host.receipt(receipt_key).await? {
            if matches!(rcpt.status, AckStatus::Rejected { .. })
                && let Some(ref bytes) = rcpt.cached_outcome
                && let Ok(rejection) = serde_json::from_slice::<A::Rejection>(bytes)
            {
                return Ok(SubmitOutcome::Rejected { rejection });
            }
            return Ok(SubmitOutcome::Committed {
                seq,
                cursor: Some(stream_cursor),
                event: None,
                reply: rcpt.cached_outcome,
                duplicate: false,
            });
        }
        Ok(SubmitOutcome::Committed {
            seq,
            cursor: Some(stream_cursor),
            event: None,
            reply: None,
            duplicate: false,
        })
    }

    async fn commit_one(
        ctx: &Context<'_, DurableSession<A>, DurableDeps<A>, DurableMsg<A>>,
        session: &mut DurableSession<A>,
        seq: u64,
        command: &A::Command,
    ) -> Result<SubmitOutcome<A::Event, A::Rejection>, DurableError> {
        let key = &ctx.update.key;
        let addr = ctx.deps.address(key);
        let stream_id = ctx.deps.stream_id(key);

        let mut refreshed = false;
        let decision = loop {
            let (kind, decision) = match session.state.decide(command) {
                Ok(fact) => {
                    let next_state = session.state.evolve(&fact);
                    let cached_reply = ctx
                        .deps
                        .reply_extractor
                        .as_ref()
                        .and_then(|extract| extract(&fact));
                    let kind = TurnCommitKind::Commit {
                        schema_version: ctx.deps.config.schema_version,
                        next_snapshot: serde_json::to_vec(&next_state).map_err(codec_err)?,
                        cached_reply: cached_reply.clone(),
                        operation_key: None,
                        facts: vec![FactSpec {
                            stream_id: stream_id.clone(),
                            schema_version: ctx.deps.config.schema_version,
                            payload: serde_json::to_vec(&fact).map_err(codec_err)?,
                        }],
                        effects: Vec::new(),
                    };
                    (kind, Ok((next_state, fact, cached_reply)))
                }
                Err(rejection) => (
                    TurnCommitKind::Reject {
                        cached_rejection: serde_json::to_vec(&rejection).map_err(codec_err)?,
                    },
                    Err(rejection),
                ),
            };
            let commit = TurnCommit {
                address: addr.clone(),
                expected_seq: seq,
                expected_revision: session.revision,
                owner_id: ctx.deps.config.worker_id.clone(),
                owner_epoch: session.owner_epoch,
                kind,
                receipt_ttl: ctx.deps.config.receipt_ttl,
            };
            match ctx.deps.host.complete_turn(commit).await {
                Ok(_) => break decision,
                Err(DurableError::StaleOwner | DurableError::SequenceMismatch) if !refreshed => {
                    // Both a fact and a refusal depend on the snapshot. Discard
                    // the old decision and try once against the newly claimed state.
                    *session = ctx.deps.initialize(key.clone()).await?;
                    refreshed = true;
                }
                Err(err) => return Err(err),
            }
        };
        let (next_state, fact, cached_reply) = match decision {
            Ok(accepted) => accepted,
            Err(rejection) => return Ok(SubmitOutcome::Rejected { rejection }),
        };
        let next_cursor = ctx.deps.host.stream_revision(&stream_id).await?;
        session.state = next_state;
        session.revision = session.revision.saturating_add(1);
        session.stream_cursor = next_cursor;
        Self::fire_on_committed(ctx, &session.state, &fact, seq, next_cursor);
        Ok(SubmitOutcome::Committed {
            seq,
            cursor: Some(next_cursor),
            event: Some(fact),
            reply: cached_reply,
            duplicate: false,
        })
    }

    fn fire_on_committed(
        ctx: &Context<'_, DurableSession<A>, DurableDeps<A>, DurableMsg<A>>,
        state: &A,
        fact: &A::Event,
        seq: u64,
        cursor: u64,
    ) {
        let Some(hook) = &ctx.deps.on_committed else {
            return;
        };
        let key = &ctx.update.key;
        let scope = ctx.scope_ref();
        let self_handle =
            SelfHandle::<String, DurableMsg<A>, DurableError, DurableReply<A>>::from_scope(scope);
        let timers = ActorTimers::<DurableMsg<A>>::from_scope(scope);
        let key_owned = key.clone();
        let tell_fn = |cmd: A::Command| {
            if let Some(handle) = &self_handle {
                let _ = handle.tell(DurableMsg {
                    key: key_owned.clone(),
                    action: DurableAction::InternalCommand { command: cmd },
                });
            }
        };
        let key_for_timer = key.clone();
        let schedule_fn = |timer_key: String, delay: Duration, cmd: A::Command| {
            if let Some(t) = &timers {
                let _ = t.send_after(
                    timer_key,
                    delay,
                    DurableMsg {
                        key: key_for_timer.clone(),
                        action: DurableAction::InternalCommand { command: cmd },
                    },
                );
            }
        };
        let cancel_fn = |timer_key: String| {
            if let Some(t) = &timers {
                let _ = t.cancel(timer_key);
            }
        };
        hook(CommitContext {
            key,
            state,
            event: fact,
            seq,
            cursor,
            scope,
            tell_fn: &tell_fn,
            schedule_fn: &schedule_fn,
            cancel_fn: &cancel_fn,
        });
    }
}

impl<A> Plugin<DurableSession<A>, DurableError, DurableDeps<A>, DurableMsg<A>, DurableReply<A>>
    for DurablePlugin<A>
where
    A: Aggregate + Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Command: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Event: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Rejection: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
{
    async fn handle(
        &self,
        ctx: Context<'_, DurableSession<A>, DurableDeps<A>, DurableMsg<A>>,
    ) -> Result<Change<DurableSession<A>, DurableReply<A>>, DurableError> {
        match &ctx.update.action {
            DurableAction::ExecuteAdmitted {
                seq,
                receipt_key,
                command,
            } => Self::execute_turn(&ctx, *seq, receipt_key, command).await,
            DurableAction::InternalCommand { command } => {
                let key = &ctx.update.key;
                let auto_id = ctx.deps.next_auto_id();
                let receipt_key = ctx.deps.receipt_key(key, &auto_id);
                let payload = serde_json::to_vec(command).map_err(codec_err)?;
                let admit = ctx
                    .deps
                    .host
                    .admit(&AdmitRequest {
                        address: ctx.deps.address(key),
                        receipt_key: receipt_key.clone(),
                        codec: String::from("json/v1"),
                        payload,
                        policy: DeliveryPolicy::EffectivelyOnce,
                        source_id: None,
                        source_stream: None,
                        inbox_capacity: ctx.deps.config.inbox_capacity,
                    })
                    .await?;
                let AdmitOutcome::Accepted { seq, .. } = admit else {
                    return Ok(Change::Reply(DurableReply::Unit));
                };
                Self::execute_turn(&ctx, seq, &receipt_key, command).await
            }
            DurableAction::Inspect { callback } => {
                if let Some(cb) = callback.lock().take() {
                    cb(&ctx.session.state, ctx.session.stream_cursor);
                }
                Ok(Change::Reply(DurableReply::Unit))
            }
            DurableAction::Compact { retain_from_pos } => {
                let stream_id = ctx.deps.stream_id(&ctx.update.key);
                let snapshot = serde_json::to_vec(&ctx.session.state).map_err(codec_err)?;
                let cp_pos = retain_from_pos.saturating_sub(1);
                let staged = ctx
                    .deps
                    .host
                    .install_staging_checkpoint(
                        &stream_id,
                        cp_pos,
                        ctx.deps.config.schema_version,
                        snapshot,
                    )
                    .await?;
                let _ = ctx
                    .deps
                    .host
                    .verify_and_promote_checkpoint(&stream_id, staged.generation, |_, _| Ok(()))
                    .await?;
                let _ = ctx
                    .deps
                    .host
                    .prune_stream_with_policy(
                        &stream_id,
                        *retain_from_pos,
                        RetentionPolicy {
                            audit_retain_from: None,
                            subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
                            prune_batch_size: 1024,
                        },
                    )
                    .await?;
                Ok(Change::Reply(DurableReply::Unit))
            }
        }
    }
}

/// Builder configuring a [`DurableActors`] pool before starting its backing [`Registry`].
pub struct DurableActorsBuilder<A: Aggregate> {
    host: DynDurableHost,
    init_state: InitStateFn<A>,
    config: DurableActorsConfig,
    reply_extractor: Option<ReplyExtractorFn<A>>,
    on_committed: Option<OnCommittedFn<A>>,
    stage_extractor: Option<StageExtractorFn<A>>,
    after_admit_hook: Option<AfterAdmitHook>,
}

impl<A: Aggregate> fmt::Debug for DurableActorsBuilder<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DurableActorsBuilder")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl<A> DurableActorsBuilder<A>
where
    A: Aggregate + Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Command: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Event: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Rejection: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
{
    /// Override configuration values.
    #[must_use]
    pub fn config(mut self, config: DurableActorsConfig) -> Self {
        self.config = config;
        self
    }

    /// Set the address, stream, and receipt prefixes derived from a single logical namespace.
    #[must_use]
    pub fn namespace(mut self, name: &str) -> Self {
        self.config.address_prefix = format!("{name}:");
        self.config.stream_prefix = format!("stream:{name}:");
        self.config.receipt_prefix = format!("rcpt:{name}:");
        self
    }

    /// Extract cached reply bytes from each committed fact (returned on duplicate retries).
    #[must_use]
    pub fn reply_extractor<F>(mut self, f: F) -> Self
    where
        F: Fn(&A::Event) -> Option<Vec<u8>> + Send + Sync + 'static,
    {
        self.reply_extractor = Some(Arc::new(f));
        self
    }

    /// Register a callback invoked inside the live actor immediately after Transaction 2 commits.
    #[must_use]
    pub fn on_committed<F>(mut self, f: F) -> Self
    where
        F: Fn(CommitContext<'_, A>) + Send + Sync + 'static,
    {
        self.on_committed = Some(Arc::new(f));
        self
    }

    /// Project a stage label from `A` for live stage funnels and Flight Recorder.
    #[must_use]
    pub fn stage_projector<F>(mut self, f: F) -> Self
    where
        F: Fn(&A) -> Option<String> + Send + Sync + 'static,
    {
        self.stage_extractor = Some(Arc::new(f));
        self
    }

    /// Automatically track `Scene::stage_name()` for live stage funnels.
    #[must_use]
    pub fn track_scene_stage(self) -> Self
    where
        A: Scene,
    {
        self.stage_projector(|state| {
            let name = state.stage_name();
            (!name.is_empty()).then(|| name.to_owned())
        })
    }

    /// Optional async hook invoked strictly AFTER Transaction 1 (`admit`) succeeds and BEFORE
    /// dispatching the turn to the live actor (useful for deterministic pause/retry testing).
    #[must_use]
    pub fn after_admit_hook<F, Fut>(mut self, f: F) -> Self
    where
        F: Fn(&str, u64) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.after_admit_hook = Some(Arc::new(move |key, seq| Box::pin(f(key, seq))));
        self
    }

    /// Start the backing sharded Tokio [`Registry`] and return a cloneable [`DurableActors`] handle.
    pub fn start(self) -> Result<DurableActors<A>, ConfigError> {
        let seq_gen = Arc::new(AtomicU64::new(1));
        let deps = DurableDeps {
            init_state: Arc::clone(&self.init_state),
            host: self.host.clone(),
            config: self.config.clone(),
            seq_gen: Arc::clone(&seq_gen),
            reply_extractor: self.reply_extractor,
            on_committed: self.on_committed,
        };
        let program = Bot::new(deps.clone()).plugin(DurablePlugin::<A>(PhantomData));
        let mut reg =
            Registry::keyed_with_init(program, deps, |msg: &DurableMsg<A>| Some(msg.key.clone()))
                .mailbox_capacity(self.config.mailbox_capacity)
                .max_in_flight(self.config.max_in_flight)
                .max_actors(self.config.max_actors)
                .idle_timeout(self.config.idle_timeout)
                .flight_recorder(self.config.flight_recorder);
        if let Some(stage_fn) = self.stage_extractor {
            reg = reg.stage_projector::<DurableSession<A>, _>(move |sess| stage_fn(&sess.state));
        }
        let actors = reg.start()?.erased();
        Ok(DurableActors {
            host: self.host,
            config: self.config,
            init_state: self.init_state,
            seq_gen,
            actors,
            after_admit_hook: self.after_admit_hook,
        })
    }
}

/// Live Tokio actor pool backed by [`DynDurableHost`], implementing [`EntityExecutor`]
/// and [`SystemComponent`].
pub struct DurableActors<A: Aggregate> {
    host: DynDurableHost,
    config: DurableActorsConfig,
    init_state: InitStateFn<A>,
    seq_gen: Arc<AtomicU64>,
    actors: DynActors<String, DurableMsg<A>, DurableError, DurableReply<A>>,
    after_admit_hook: Option<AfterAdmitHook>,
}

impl<A: Aggregate> Clone for DurableActors<A> {
    fn clone(&self) -> Self {
        Self {
            host: self.host.clone(),
            config: self.config.clone(),
            init_state: Arc::clone(&self.init_state),
            seq_gen: Arc::clone(&self.seq_gen),
            actors: self.actors.clone(),
            after_admit_hook: self.after_admit_hook.clone(),
        }
    }
}

impl<A: Aggregate> fmt::Debug for DurableActors<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DurableActors")
            .field("address_prefix", &self.config.address_prefix)
            .field("actors", &self.actors)
            .finish_non_exhaustive()
    }
}

impl<A> DurableActors<A>
where
    A: Aggregate + Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Command: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Event: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Rejection: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
{
    /// Begin building a [`DurableActors`] pool with a fallible initial-state loader for new keys.
    pub fn builder<F>(host: impl Into<DynDurableHost>, init_state: F) -> DurableActorsBuilder<A>
    where
        F: Fn(&str) -> Result<A, DurableError> + Send + Sync + 'static,
    {
        DurableActorsBuilder {
            host: host.into(),
            init_state: Arc::new(init_state),
            config: DurableActorsConfig::default(),
            reply_extractor: None,
            on_committed: None,
            stage_extractor: None,
            after_admit_hook: None,
        }
    }

    /// Begin building a [`DurableActors`] pool initializing new keys with `A::default()`.
    pub fn builder_default(host: impl Into<DynDurableHost>) -> DurableActorsBuilder<A>
    where
        A: Default,
    {
        Self::builder(host, |_| Ok(A::default()))
    }

    /// Borrow the underlying [`DynDurableHost`].
    #[must_use]
    pub const fn host(&self) -> &DynDurableHost {
        &self.host
    }

    /// Generate a fresh unique command ID for auto-identified system commands.
    #[must_use]
    pub fn next_command_id(&self, prefix: &str) -> String {
        let n = self.seq_gen.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}-{n}")
    }

    /// Persist `initial_state` under `entity_key` if no persisted snapshot exists yet.
    ///
    /// Returns `Ok(true)` if newly created, or `Ok(false)` if an actor already existed.
    pub async fn seed_if_absent(
        &self,
        entity_key: &str,
        initial_state: &A,
    ) -> Result<bool, DurableError> {
        let addr = self.address(entity_key);
        if let Some(existing) = self.host.actor(&addr).await?
            && !existing.snapshot.is_empty()
        {
            return Ok(false);
        }
        let next_epoch = self
            .host
            .actor(&addr)
            .await?
            .map_or(1, |row| row.owner_epoch + 1);
        let claimed = self
            .host
            .claim_owner(&addr, &self.config.worker_id, next_epoch)
            .await?;
        let init_cmd = self.next_command_id("seed");
        let AdmitOutcome::Accepted { seq, .. } = self
            .host
            .admit(&AdmitRequest {
                address: addr.clone(),
                receipt_key: self.receipt_key(entity_key, &init_cmd),
                codec: String::from("json/seed"),
                payload: b"seed".to_vec(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: self.config.inbox_capacity,
            })
            .await?
        else {
            return Ok(false);
        };
        let snapshot = serde_json::to_vec(initial_state).map_err(codec_err)?;
        let _ = self
            .host
            .complete_turn(TurnCommit {
                address: addr,
                expected_seq: seq,
                expected_revision: claimed.revision,
                owner_id: self.config.worker_id.clone(),
                owner_epoch: claimed.owner_epoch,
                kind: TurnCommitKind::Commit {
                    schema_version: self.config.schema_version,
                    next_snapshot: snapshot,
                    cached_reply: None,
                    operation_key: None,
                    facts: Vec::new(),
                    effects: Vec::new(),
                },
                receipt_ttl: self.config.receipt_ttl,
            })
            .await?;
        Ok(true)
    }

    /// List all persisted entity keys belonging to this pool in lexicographical order.
    pub async fn list_keys(&self) -> Result<Vec<String>, DurableError> {
        let addrs = self
            .host
            .list_actor_addresses(&self.config.address_prefix)
            .await?;
        Ok(addrs
            .into_iter()
            .filter_map(|addr| {
                addr.strip_prefix(&self.config.address_prefix)
                    .map(ToOwned::to_owned)
            })
            .collect())
    }

    /// Check whether a persisted snapshot exists for `entity_key`.
    pub async fn exists(&self, entity_key: &str) -> Result<bool, DurableError> {
        Ok(self
            .host
            .actor(&self.address(entity_key))
            .await?
            .is_some_and(|row| !row.snapshot.is_empty()))
    }

    /// Inspect raw persisted snapshot bytes for `entity_key` (useful for verification tests).
    pub async fn raw_snapshot(&self, entity_key: &str) -> Result<Option<Vec<u8>>, DurableError> {
        Ok(self
            .host
            .actor(&self.address(entity_key))
            .await?
            .map(|row| row.snapshot))
    }

    /// Run a strictly FIFO-serialized read closure inside the live actor for `entity_key`,
    /// receiving both the current committed `&A` and its latest stream cursor.
    pub async fn with_state_serialized<R, F>(
        &self,
        entity_key: &str,
        f: F,
    ) -> Result<R, DurableError>
    where
        R: Send + 'static,
        F: FnOnce(&A, u64) -> R + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let callback: InspectCallback<A> =
            Arc::new(Mutex::new(Some(Box::new(move |state, cur| {
                let _ = tx.send(f(state, cur));
            }))));
        let _ = self
            .actors
            .ask(DurableMsg {
                key: entity_key.to_owned(),
                action: DurableAction::Inspect { callback },
            })
            .await
            .map_err(map_ask_err)?;
        rx.await.map_err(|_| {
            DurableError::Storage(StorageError::backend(
                BackendErrorKind::Unavailable,
                "durable actor stopped before completing inspection",
            ))
        })
    }

    /// Compute the resumable stream replay or compaction-gap plan for `(sub_id, entity_key)`.
    pub async fn plan_replay(
        &self,
        sub_id: &str,
        entity_key: &str,
        requested_cursor: Option<u64>,
    ) -> Result<StreamReplayPlan<A::Event>, DurableError> {
        let stream_id = self.stream_id(entity_key);
        let current_cursor = self.host.stream_revision(&stream_id).await?;
        let _ = self
            .host
            .register_subscription(sub_id, &stream_id, 256)
            .await?;

        let Some(cursor) = requested_cursor else {
            return Ok(StreamReplayPlan::LiveOnly { current_cursor });
        };

        self.host
            .resync_subscription(sub_id, &stream_id, cursor)
            .await?;
        match self
            .host
            .read_stream_after(&stream_id, cursor, 4096)
            .await?
        {
            SubscriptionPoll::Gap { report, .. } => Ok(StreamReplayPlan::Gap {
                report,
                current_cursor,
            }),
            SubscriptionPoll::Events(batch) => {
                let mut events = Vec::with_capacity(batch.len());
                for item in batch {
                    let ev: A::Event = serde_json::from_slice(&item.payload).map_err(codec_err)?;
                    events.push((item.position, ev));
                }
                Ok(StreamReplayPlan::Replay {
                    events,
                    current_cursor,
                })
            }
        }
    }

    /// Persist a contiguous subscriber cursor acknowledgment.
    pub async fn ack_cursor(
        &self,
        sub_id: &str,
        entity_key: &str,
        cursor: u64,
    ) -> Result<u64, DurableError> {
        let stream_id = self.stream_id(entity_key);
        let _ = self
            .host
            .register_subscription(sub_id, &stream_id, 256)
            .await?;
        self.host.ack_subscription(sub_id, &stream_id, cursor).await
    }

    /// Compact the durable event stream for `entity_key` strictly before `retain_from_pos`
    /// using verified two-phase checkpoint promotion inside the live actor.
    pub async fn compact_stream(
        &self,
        entity_key: &str,
        retain_from_pos: u64,
    ) -> Result<(), DurableError> {
        let _ = self
            .actors
            .ask(DurableMsg {
                key: entity_key.to_owned(),
                action: DurableAction::Compact { retain_from_pos },
            })
            .await
            .map_err(map_ask_err)?;
        Ok(())
    }

    /// Fetch decoded stream events starting from `after_pos` (`0` reads from earliest retained).
    pub async fn stream_events_after(
        &self,
        entity_key: &str,
        after_pos: u64,
    ) -> Result<Vec<(u64, A::Event)>, DurableError> {
        let stream_id = self.stream_id(entity_key);
        let raw = match self
            .host
            .read_stream_after(&stream_id, after_pos, 4096)
            .await?
        {
            SubscriptionPoll::Events(evs) => evs,
            SubscriptionPoll::Gap { report, .. } => {
                match self
                    .host
                    .read_stream_after(
                        &stream_id,
                        report.earliest_available.saturating_sub(1),
                        4096,
                    )
                    .await?
                {
                    SubscriptionPoll::Events(evs) => evs,
                    SubscriptionPoll::Gap { .. } => Vec::new(),
                }
            }
        };
        let mut out = Vec::with_capacity(raw.len());
        for item in raw {
            let ev: A::Event = serde_json::from_slice(&item.payload).map_err(codec_err)?;
            out.push((item.position, ev));
        }
        Ok(out)
    }

    fn address(&self, key: &str) -> String {
        format!("{}{key}", self.config.address_prefix)
    }

    fn stream_id(&self, key: &str) -> String {
        self.host.actor_stream_id(
            &self.address(key),
            format!("{}{key}", self.config.stream_prefix),
        )
    }

    fn receipt_key(&self, key: &str, command_id: &str) -> String {
        format!("{}{key}:{command_id}", self.config.receipt_prefix)
    }
}

impl<A> EntityExecutor<A> for DurableActors<A>
where
    A: Aggregate + Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Command: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Event: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Rejection: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
{
    async fn submit(
        &self,
        entity_key: &str,
        command_id: &str,
        command: A::Command,
    ) -> Result<SubmitOutcome<A::Event, A::Rejection>, DurableError> {
        let receipt_key = self.receipt_key(entity_key, command_id);
        let payload = serde_json::to_vec(&command).map_err(codec_err)?;
        let admit = self
            .host
            .admit(&AdmitRequest {
                address: self.address(entity_key),
                receipt_key: receipt_key.clone(),
                codec: String::from("json/v1"),
                payload,
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: self.config.inbox_capacity,
            })
            .await;

        let seq = match admit {
            Ok(AdmitOutcome::Accepted { seq, .. }) => seq,
            Ok(AdmitOutcome::Duplicate {
                seq,
                status: AckStatus::Accepted { .. },
                ..
            }) => {
                return Ok(SubmitOutcome::Pending { seq });
            }
            Ok(AdmitOutcome::Duplicate {
                status: AckStatus::Rejected { .. },
                cached_outcome: Some(bytes),
                ..
            }) => {
                if let Ok(rejection) = serde_json::from_slice::<A::Rejection>(&bytes) {
                    return Ok(SubmitOutcome::Rejected { rejection });
                }
                return Ok(SubmitOutcome::Committed {
                    seq: 0,
                    cursor: None,
                    event: None,
                    reply: Some(bytes),
                    duplicate: true,
                });
            }
            Ok(AdmitOutcome::Duplicate {
                seq,
                cached_outcome,
                ..
            }) => {
                return Ok(SubmitOutcome::Committed {
                    seq,
                    cursor: None,
                    event: None,
                    reply: cached_outcome,
                    duplicate: true,
                });
            }
            Err(DurableError::Conflict) => return Ok(SubmitOutcome::Conflict),
            Err(err) => return Err(err),
        };

        if let Some(hook) = &self.after_admit_hook {
            hook(entity_key, seq).await;
        }

        let reply = self
            .actors
            .ask(DurableMsg {
                key: entity_key.to_owned(),
                action: DurableAction::ExecuteAdmitted {
                    seq,
                    receipt_key,
                    command,
                },
            })
            .await
            .map_err(map_ask_err)?;

        match reply {
            DurableReply::Submit(outcome) => Ok(outcome),
            DurableReply::Unit => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Unavailable,
                "unexpected empty reply from durable actor",
            ))),
        }
    }

    async fn read_state(&self, entity_key: &str) -> Result<A, DurableError> {
        let addr = self.address(entity_key);
        match self.host.actor(&addr).await? {
            Some(row) if !row.snapshot.is_empty() => {
                serde_json::from_slice(&row.snapshot).map_err(codec_err)
            }
            _ => (self.init_state)(entity_key),
        }
    }

    async fn committed_from(
        &self,
        entity_key: &str,
        from_seq: u64,
    ) -> Result<Vec<CommittedEntry>, DurableError> {
        let stream_id = self.stream_id(entity_key);
        let raw = match self.host.read_stream_after(&stream_id, 0, 4096).await? {
            SubscriptionPoll::Events(evs) => evs,
            SubscriptionPoll::Gap { report, .. } => {
                match self
                    .host
                    .read_stream_after(
                        &stream_id,
                        report.earliest_available.saturating_sub(1),
                        4096,
                    )
                    .await?
                {
                    SubscriptionPoll::Events(evs) => evs,
                    SubscriptionPoll::Gap { .. } => Vec::new(),
                }
            }
        };
        Ok(raw
            .into_iter()
            .filter(|item| item.position >= from_seq)
            .map(|item| CommittedEntry {
                seq: item.position,
                payloads: vec![item.payload],
            })
            .collect())
    }
}

impl<A> SystemComponent for DurableActors<A>
where
    A: Aggregate + Send + Sync + 'static,
    A::Command: Send + Sync + 'static,
    A::Event: Send + Sync + 'static,
    A::Rejection: Send + Sync + 'static,
{
    fn health(&self, probe_timeout: Duration) -> BoxFuture<'_, Option<HealthReport>> {
        SystemComponent::health(&self.actors, probe_timeout)
    }

    fn shutdown(&self, grace: Duration) -> BoxFuture<'_, bool> {
        SystemComponent::shutdown(&self.actors, grace)
    }

    fn inspect(&self, name: &str, top_limit: usize) -> Option<ComponentInspectorSnapshot> {
        SystemComponent::inspect(&self.actors, name, top_limit)
    }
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

fn map_ask_err(err: AskError<DurableError>) -> DurableError {
    match err {
        AskError::Turn(
            TurnError::Initialize(e) | TurnError::Handler(e) | TurnError::CommitHook(e),
        ) => e,
        other => DurableError::Storage(StorageError::backend(
            BackendErrorKind::Unavailable,
            other.to_string(),
        )),
    }
}
