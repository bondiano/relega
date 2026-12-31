//! Unified durable actor runners bridging [`DurableHost`] with pure [`Aggregate`]
//! state machines and async [`Program`] handlers via [`OutboxCollector`].

use std::collections::VecDeque;
use std::fmt;
use std::marker::PhantomData;
use std::mem;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use cbor4ii::serde as cbor_serde;
use parking_lot::Mutex;
use relega_core::bot::{Change, Context, Program};
use relega_core::domain::Aggregate;
use relega_core::messaging::AckStatus;
use relega_core::middleware::CatchUnwind;
use relega_core::router::{FromContext, Routable};
use relega_core::scope::TurnScope;
use relega_storage::durable::{
    DurableError, DurableHost, FactSpec, OutboxSpec, TurnCommit, TurnCommitKind, TurnFailure,
};
use relega_storage::schedule::ScheduleOp;
use rustc_hash::FxHashMap;
use serde::{Serialize, de::DeserializeOwned};

/// Accumulated side-effect intents recorded during one durable [`Program`] turn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollectedTurnOutputs {
    /// Durable domain facts appended to event streams on commit.
    pub facts: Vec<FactSpec>,
    /// Ordered outbound outbox effects inserted atomically on commit.
    pub effects: Vec<OutboxSpec>,
    /// Optional unique domain operation key guarded atomically on commit.
    pub operation_key: Option<(String, Vec<u8>)>,
    /// Schedule mutations applied atomically on commit.
    pub schedule_ops: Vec<ScheduleOp>,
}

/// Thread-safe handle seeded into [`TurnScope`] by [`ProgramDurableRunner`] so async
/// handlers record durable facts, outbox effects, and schedule ops instead of issuing
/// unlogged direct I/O during turn execution.
#[derive(Clone, Default)]
pub struct OutboxCollector {
    inner: Arc<Mutex<CollectedTurnOutputs>>,
}

impl fmt::Debug for OutboxCollector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let guard = self.inner.lock();
        f.debug_struct("OutboxCollector")
            .field("facts", &guard.facts.len())
            .field("effects", &guard.effects.len())
            .field("has_operation_key", &guard.operation_key.is_some())
            .field("schedule_ops", &guard.schedule_ops.len())
            .finish()
    }
}

impl OutboxCollector {
    /// Create a new empty collector.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Extract the active [`OutboxCollector`] from `scope`, if running inside a durable runner.
    #[must_use]
    pub fn from_scope(scope: &TurnScope) -> Option<Self> {
        scope.get::<Self>()
    }

    /// Record an ordered outbound effect to be persisted atomically with the turn commit.
    pub fn record_effect(&self, effect: OutboxSpec) {
        self.inner.lock().effects.push(effect);
    }

    /// Record a committed domain fact to be appended to a durable stream on commit.
    pub fn record_fact(&self, fact: FactSpec) {
        self.inner.lock().facts.push(fact);
    }

    /// Guard a unique domain operation key atomically inside Transaction 2.
    pub fn set_operation_key(&self, key: impl Into<String>, value: Vec<u8>) {
        self.inner.lock().operation_key = Some((key.into(), value));
    }

    /// Record a durable schedule mutation to execute atomically on commit.
    pub fn record_schedule_op(&self, op: ScheduleOp) {
        self.inner.lock().schedule_ops.push(op);
    }

    /// Drain all recorded outputs for atomic submission in `TurnCommit`.
    #[must_use]
    pub fn take_all(&self) -> CollectedTurnOutputs {
        let mut guard = self.inner.lock();
        mem::take(&mut *guard)
    }
}

impl<S, D, U> FromContext<S, D, U> for OutboxCollector
where
    U: Routable,
{
    fn from_context(ctx: &Context<'_, S, D, U>, _: &U::Message) -> Self {
        ctx.scope_ref()
            .get::<Self>()
            .expect("OutboxCollector was not seeded in TurnScope; run via ProgramDurableRunner")
    }
}

/// Serialization codec shared by [`AggregateRunner`] and [`ProgramDurableRunner`].
pub trait DurableCodec<S, M, R = ()>: Send + Sync + 'static {
    /// Encode actor state `S` into durable snapshot bytes.
    fn encode_state(&self, state: &S) -> Result<Vec<u8>, String>;
    /// Decode actor state `S` from persisted snapshot bytes.
    fn decode_state(&self, bytes: &[u8]) -> Result<S, String>;
    /// Decode an incoming command/event `M` from persisted inbox payload bytes.
    fn decode_event(&self, bytes: &[u8]) -> Result<M, String>;
    /// Encode an optional reply or rejection `R` for receipt caching.
    fn encode_output(&self, output: &R) -> Result<Vec<u8>, String>;
}

/// Default JSON codec backed by `serde_json`.
#[derive(Clone, Copy, Debug, Default)]
pub struct JsonDurableCodec;

impl<S, M, R> DurableCodec<S, M, R> for JsonDurableCodec
where
    S: Serialize + DeserializeOwned,
    M: DeserializeOwned,
    R: Serialize,
{
    fn encode_state(&self, state: &S) -> Result<Vec<u8>, String> {
        serde_json::to_vec(state).map_err(|err| format!("encode state failed: {err}"))
    }

    fn decode_state(&self, bytes: &[u8]) -> Result<S, String> {
        serde_json::from_slice(bytes).map_err(|err| format!("decode state failed: {err}"))
    }

    fn decode_event(&self, bytes: &[u8]) -> Result<M, String> {
        serde_json::from_slice(bytes).map_err(|err| format!("decode event failed: {err}"))
    }

    fn encode_output(&self, output: &R) -> Result<Vec<u8>, String> {
        serde_json::to_vec(output).map_err(|err| format!("encode output failed: {err}"))
    }
}

/// Compact binary CBOR codec backed by `cbor4ii::serde`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CborDurableCodec;

impl<S, M, R> DurableCodec<S, M, R> for CborDurableCodec
where
    S: Serialize + DeserializeOwned,
    M: DeserializeOwned,
    R: Serialize,
{
    fn encode_state(&self, state: &S) -> Result<Vec<u8>, String> {
        cbor_serde::to_vec(Vec::new(), state)
            .map_err(|err| format!("cbor encode state failed: {err}"))
    }

    fn decode_state(&self, bytes: &[u8]) -> Result<S, String> {
        cbor_serde::from_slice(bytes).map_err(|err| format!("cbor decode state failed: {err}"))
    }

    fn decode_event(&self, bytes: &[u8]) -> Result<M, String> {
        cbor_serde::from_slice(bytes).map_err(|err| format!("cbor decode event failed: {err}"))
    }

    fn encode_output(&self, output: &R) -> Result<Vec<u8>, String> {
        cbor_serde::to_vec(Vec::new(), output)
            .map_err(|err| format!("cbor encode output failed: {err}"))
    }
}

/// Default bounded capacity of the in-memory hot actor state cache in durable runners.
pub const DEFAULT_STATE_CACHE_CAPACITY: usize = 4_096;

/// Execution policy shared across durable actor runners.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DurableRunnerConfig {
    /// Application schema version stamped on persisted actor snapshots.
    pub schema_version: u32,
    /// Application schema version stamped on persisted domain facts.
    pub event_schema_version: u32,
    /// Optional prefix prepended to entity addresses when deriving fact stream IDs.
    pub stream_prefix: String,
    /// Optional TTL for retaining completed admission receipts.
    pub receipt_ttl: Option<Duration>,
    /// Maximum execution attempts before pausing an inbox head as `exhausted`.
    pub max_attempts: u32,
    /// Backoff delay between failed turn execution attempts.
    pub retry_backoff: Duration,
    /// Maximum number of hot `(revision, owner_epoch, completed_seq, Arc<S>)` entries
    /// cached in RAM to avoid repeated `host.actor()` reads and snapshot deserialization.
    /// Set to `0` to disable caching.
    pub state_cache_capacity: usize,
}

impl Default for DurableRunnerConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            event_schema_version: 1,
            stream_prefix: String::from("stream:"),
            receipt_ttl: Some(Duration::from_secs(3_600)),
            max_attempts: 5,
            retry_backoff: Duration::from_millis(250),
            state_cache_capacity: DEFAULT_STATE_CACHE_CAPACITY,
        }
    }
}

struct CachedActorState<S> {
    revision: u64,
    owner_epoch: u64,
    completed_seq: u64,
    generation: u64,
    state: Arc<S>,
}

struct StateCacheInner<S> {
    entries: FxHashMap<String, CachedActorState<S>>,
    order: VecDeque<(String, u64)>,
    next_gen: u64,
}

/// Bounded in-memory cache mapping `address -> (revision, owner_epoch, completed_seq, Arc<S>)`.
///
/// Entries are only trusted when both `owner_epoch` matches and `completed_seq + 1 == head.seq`;
/// any fencing conflict or sequence mismatch immediately invalidates the address.
struct StateCache<S> {
    capacity: usize,
    inner: Mutex<StateCacheInner<S>>,
}

impl<S> StateCache<S> {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            inner: Mutex::new(StateCacheInner {
                entries: FxHashMap::default(),
                order: VecDeque::new(),
                next_gen: 0,
            }),
        }
    }

    fn get(&self, address: &str, owner_epoch: u64, head_seq: u64) -> Option<(Arc<S>, u64)> {
        if self.capacity == 0 {
            return None;
        }
        let guard = self.inner.lock();
        let entry = guard.entries.get(address)?;
        if entry.owner_epoch == owner_epoch && entry.completed_seq.saturating_add(1) == head_seq {
            Some((Arc::clone(&entry.state), entry.revision))
        } else {
            None
        }
    }

    fn put(
        &self,
        address: &str,
        revision: u64,
        owner_epoch: u64,
        completed_seq: u64,
        state: Arc<S>,
    ) {
        if self.capacity == 0 {
            return;
        }
        let mut guard = self.inner.lock();
        guard.next_gen = guard.next_gen.wrapping_add(1);
        let generation = guard.next_gen;

        let is_new = !guard.entries.contains_key(address);
        if is_new && guard.entries.len() >= self.capacity {
            while let Some((evict_key, evict_gen)) = guard.order.pop_front() {
                if guard
                    .entries
                    .get(&evict_key)
                    .is_some_and(|e| e.generation == evict_gen)
                {
                    guard.entries.remove(&evict_key);
                    break;
                }
            }
        }

        guard.entries.insert(
            address.to_owned(),
            CachedActorState {
                revision,
                owner_epoch,
                completed_seq,
                generation,
                state,
            },
        );
        guard.order.push_back((address.to_owned(), generation));

        // Periodically compact stale ring tokens after repeated hot-key updates.
        if guard.order.len() > self.capacity.saturating_mul(4).max(64) {
            let mut compacted = VecDeque::with_capacity(guard.entries.len());
            for (k, entry) in &guard.entries {
                compacted.push_back((k.clone(), entry.generation));
            }
            guard.order = compacted;
        }
    }

    fn invalidate(&self, address: &str) {
        if self.capacity == 0 {
            return;
        }
        self.inner.lock().entries.remove(address);
    }

    fn clear(&self) {
        let mut guard = self.inner.lock();
        guard.entries.clear();
        guard.order.clear();
    }

    fn len(&self) -> usize {
        self.inner.lock().entries.len()
    }
}

/// Outcome of executing one inbox head step on a durable runner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DurableStep {
    /// Inbox for this address is currently empty.
    Idle,
    /// Head entry has exhausted its retry budget and awaits manual operator intervention.
    Exhausted {
        /// Inbox sequence number of the paused head entry.
        seq: u64,
    },
    /// Turn succeeded and Transaction 2 committed atomically.
    Committed {
        /// Committed inbox sequence number.
        seq: u64,
        /// Resulting durable receipt status.
        status: AckStatus,
    },
    /// Pure aggregate returned a terminal domain rejection cached in the receipt.
    Rejected {
        /// Rejected inbox sequence number.
        seq: u64,
    },
    /// Transient failure or panic recorded on the head entry with bounded backoff.
    Retried {
        /// Head inbox sequence number.
        seq: u64,
        /// Updated attempt counter.
        attempts: u32,
        /// Whether this failure exhausted `max_attempts`.
        exhausted: bool,
    },
}

type EventEncoder<Ev> = Arc<dyn Fn(&Ev) -> Result<Vec<u8>, String> + Send + Sync>;
type EffectMapper<Ev> = Arc<dyn Fn(&str, u64, &Ev) -> Vec<OutboxSpec> + Send + Sync>;

/// Strict pure-domain runner over any [`DurableHost`].
///
/// Drives `peek_head -> Aggregate::decide -> Aggregate::evolve -> complete_turn`
/// with zero I/O inside domain code, persisting snapshots, domain facts, cached
/// rejections, and deterministic outbox effects atomically in Transaction 2.
pub struct AggregateRunner<H, A, C = JsonDurableCodec>
where
    A: Aggregate,
{
    host: Arc<H>,
    codec: C,
    init_state: Arc<dyn Fn(&str) -> A + Send + Sync>,
    encode_event: EventEncoder<A::Event>,
    effect_mapper: Option<EffectMapper<A::Event>>,
    config: DurableRunnerConfig,
    state_cache: StateCache<A>,
}

impl<H, A, C> fmt::Debug for AggregateRunner<H, A, C>
where
    A: Aggregate,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AggregateRunner")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl<H, A> AggregateRunner<H, A, JsonDurableCodec>
where
    H: DurableHost,
    A: Aggregate + Default + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Command: DeserializeOwned + Send + Sync + 'static,
    A::Event: Serialize + Send + Sync + 'static,
    A::Rejection: Serialize + Send + Sync + 'static,
{
    /// Construct a JSON-encoded [`AggregateRunner`] using `A::default()` for brand-new addresses.
    #[must_use]
    pub fn json(host: Arc<H>) -> Self {
        Self::new(
            host,
            JsonDurableCodec,
            |_| A::default(),
            |event| serde_json::to_vec(event).map_err(|err| format!("encode event failed: {err}")),
        )
    }
}

impl<H, A> AggregateRunner<H, A, CborDurableCodec>
where
    H: DurableHost,
    A: Aggregate + Default + Serialize + DeserializeOwned + Send + Sync + 'static,
    A::Command: DeserializeOwned + Send + Sync + 'static,
    A::Event: Serialize + Send + Sync + 'static,
    A::Rejection: Serialize + Send + Sync + 'static,
{
    /// Construct a CBOR-encoded [`AggregateRunner`] using `A::default()` for brand-new addresses.
    #[must_use]
    pub fn cbor(host: Arc<H>) -> Self {
        Self::new(
            host,
            CborDurableCodec,
            |_| A::default(),
            |event| {
                cbor_serde::to_vec(Vec::new(), event)
                    .map_err(|err| format!("cbor encode event failed: {err}"))
            },
        )
    }
}

impl<H, A, C> AggregateRunner<H, A, C>
where
    H: DurableHost,
    A: Aggregate + Send + Sync + 'static,
    A::Command: Send + Sync + 'static,
    A::Event: Send + Sync + 'static,
    A::Rejection: Send + Sync + 'static,
    C: DurableCodec<A, A::Command, A::Rejection>,
{
    /// Construct an [`AggregateRunner`] with custom codec, state initializer, and event encoder.
    #[must_use]
    pub fn new<Init, EncEv>(host: Arc<H>, codec: C, init_state: Init, encode_event: EncEv) -> Self
    where
        Init: Fn(&str) -> A + Send + Sync + 'static,
        EncEv: Fn(&A::Event) -> Result<Vec<u8>, String> + Send + Sync + 'static,
    {
        let config = DurableRunnerConfig::default();
        let state_cache = StateCache::new(config.state_cache_capacity);
        Self {
            host,
            codec,
            init_state: Arc::new(init_state),
            encode_event: Arc::new(encode_event),
            effect_mapper: None,
            config,
            state_cache,
        }
    }

    /// Override runner configuration.
    #[must_use]
    pub fn with_config(mut self, config: DurableRunnerConfig) -> Self {
        self.state_cache = StateCache::new(config.state_cache_capacity);
        self.config = config;
        self
    }

    /// Evict a single address from the in-memory hot state cache.
    pub fn invalidate_cache(&self, address: &str) {
        self.state_cache.invalidate(address);
    }

    /// Clear all entries from the in-memory hot state cache.
    pub fn clear_cache(&self) {
        self.state_cache.clear();
    }

    /// Current number of cached actor states in RAM.
    #[must_use]
    pub fn cache_len(&self) -> usize {
        self.state_cache.len()
    }

    /// Derive deterministic [`OutboxSpec`] effects from each committed `A::Event`.
    #[must_use]
    pub fn with_effects<F>(mut self, mapper: F) -> Self
    where
        F: Fn(&str, u64, &A::Event) -> Vec<OutboxSpec> + Send + Sync + 'static,
    {
        self.effect_mapper = Some(Arc::new(mapper));
        self
    }

    /// Borrow the backing [`DurableHost`].
    #[must_use]
    pub fn host(&self) -> &H {
        &self.host
    }

    /// Execute at most one head inbox entry for `address` under fenced `(owner_id, owner_epoch)`.
    ///
    /// # Errors
    /// Propagates [`DurableError`] from storage/ownership checks.
    #[expect(
        clippy::too_many_lines,
        reason = "drives cache-aware state lookup, pure Aggregate decide/evolve, and Transaction 2 commit"
    )]
    pub async fn step_address(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<DurableStep, DurableError> {
        let Some(head) = self.host.peek_head(address).await? else {
            return Ok(DurableStep::Idle);
        };
        if head.exhausted {
            return Ok(DurableStep::Exhausted { seq: head.seq });
        }

        let Ok(command) = self.codec.decode_event(&head.payload) else {
            return self
                .record_failure(
                    address,
                    head.seq,
                    owner_id,
                    owner_epoch,
                    "command_decode_error",
                )
                .await;
        };

        for attempt in 0..2 {
            let (state, expected_revision, from_cache) = if attempt == 0
                && let Some((cached_state, cached_rev)) =
                    self.state_cache.get(address, owner_epoch, head.seq)
            {
                (cached_state, cached_rev, true)
            } else {
                let actor_row = self.host.actor(address).await?;
                match actor_row {
                    Some(row) if !row.snapshot.is_empty() => {
                        if let Ok(decoded) = self.codec.decode_state(&row.snapshot) {
                            (Arc::new(decoded), row.revision, false)
                        } else {
                            self.state_cache.invalidate(address);
                            return self
                                .record_failure(
                                    address,
                                    head.seq,
                                    owner_id,
                                    owner_epoch,
                                    "state_decode_error",
                                )
                                .await;
                        }
                    }
                    Some(row) => (Arc::new((self.init_state)(address)), row.revision, false),
                    None => (Arc::new((self.init_state)(address)), 0, false),
                }
            };

            match state.decide(&command) {
                Ok(event) => {
                    let next_state = state.evolve(&event);
                    let Ok(next_snapshot) = self.codec.encode_state(&next_state) else {
                        return self
                            .record_failure(
                                address,
                                head.seq,
                                owner_id,
                                owner_epoch,
                                "state_encode_error",
                            )
                            .await;
                    };
                    let Ok(event_bytes) = (self.encode_event)(&event) else {
                        return self
                            .record_failure(
                                address,
                                head.seq,
                                owner_id,
                                owner_epoch,
                                "event_encode_error",
                            )
                            .await;
                    };
                    let effects = self
                        .effect_mapper
                        .as_ref()
                        .map_or_else(Vec::new, |map| map(address, head.seq, &event));
                    let fact = FactSpec {
                        stream_id: self.host.actor_stream_id(
                            address,
                            format!("{}{address}", self.config.stream_prefix),
                        ),
                        schema_version: self.config.event_schema_version,
                        payload: event_bytes,
                    };
                    match self
                        .host
                        .complete_turn(TurnCommit {
                            address: address.to_owned(),
                            expected_seq: head.seq,
                            expected_revision,
                            owner_id: owner_id.to_owned(),
                            owner_epoch,
                            kind: TurnCommitKind::Commit {
                                schema_version: self.config.schema_version,
                                next_snapshot,
                                cached_reply: None,
                                operation_key: None,
                                facts: vec![fact],
                                effects,
                            },
                            receipt_ttl: self.config.receipt_ttl,
                        })
                        .await
                    {
                        Ok(status) => {
                            self.state_cache.put(
                                address,
                                expected_revision.saturating_add(1),
                                owner_epoch,
                                head.seq,
                                Arc::new(next_state),
                            );
                            return Ok(DurableStep::Committed {
                                seq: head.seq,
                                status,
                            });
                        }
                        Err(DurableError::SequenceMismatch) if from_cache && attempt == 0 => {
                            self.state_cache.invalidate(address);
                        }
                        Err(err) => {
                            if matches!(
                                err,
                                DurableError::StaleOwner | DurableError::SequenceMismatch
                            ) {
                                self.state_cache.invalidate(address);
                            }
                            return Err(err);
                        }
                    }
                }
                Err(rejection) => {
                    let Ok(cached_rejection) = self.codec.encode_output(&rejection) else {
                        return self
                            .record_failure(
                                address,
                                head.seq,
                                owner_id,
                                owner_epoch,
                                "rejection_encode_error",
                            )
                            .await;
                    };
                    match self
                        .host
                        .complete_turn(TurnCommit {
                            address: address.to_owned(),
                            expected_seq: head.seq,
                            expected_revision,
                            owner_id: owner_id.to_owned(),
                            owner_epoch,
                            kind: TurnCommitKind::Reject { cached_rejection },
                            receipt_ttl: self.config.receipt_ttl,
                        })
                        .await
                    {
                        Ok(_) => {
                            self.state_cache.put(
                                address,
                                expected_revision,
                                owner_epoch,
                                head.seq,
                                state,
                            );
                            return Ok(DurableStep::Rejected { seq: head.seq });
                        }
                        Err(DurableError::SequenceMismatch) if from_cache && attempt == 0 => {
                            self.state_cache.invalidate(address);
                        }
                        Err(err) => {
                            if matches!(
                                err,
                                DurableError::StaleOwner | DurableError::SequenceMismatch
                            ) {
                                self.state_cache.invalidate(address);
                            }
                            return Err(err);
                        }
                    }
                }
            }
        }
        unreachable!("loop returns on attempt 1")
    }

    /// Process up to `max_steps` consecutive queued inbox entries for `address`.
    ///
    /// Stops early on [`DurableStep::Idle`], [`DurableStep::Exhausted`], or [`DurableStep::Retried`].
    ///
    /// # Errors
    /// Propagates [`DurableError`] from storage/ownership checks.
    pub async fn drain_address(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
        max_steps: usize,
    ) -> Result<Vec<DurableStep>, DurableError> {
        let mut steps = Vec::new();
        for _ in 0..max_steps {
            let step = self.step_address(address, owner_id, owner_epoch).await?;
            let keep_going = matches!(
                step,
                DurableStep::Committed { .. } | DurableStep::Rejected { .. }
            );
            steps.push(step);
            if !keep_going {
                break;
            }
        }
        Ok(steps)
    }

    async fn record_failure(
        &self,
        address: &str,
        seq: u64,
        owner_id: &str,
        owner_epoch: u64,
        cause: &str,
    ) -> Result<DurableStep, DurableError> {
        let updated = self
            .host
            .record_turn_failure(&TurnFailure {
                address,
                expected_seq: seq,
                owner_id,
                owner_epoch,
                safe_cause: cause,
                backoff: self.config.retry_backoff,
                max_attempts: self.config.max_attempts,
            })
            .await?;
        Ok(DurableStep::Retried {
            seq,
            attempts: updated.attempts,
            exhausted: updated.exhausted,
        })
    }
}

type ProgramMarker<S, E, D, M, Out> = PhantomData<fn() -> (S, E, D, M, Out)>;

/// Async [`Program`] runner over any [`DurableHost`].
///
/// Seeds an [`OutboxCollector`] into [`TurnScope`] before calling `Program::dispatch`,
/// catches panics safely with zero `unsafe`, and atomically commits the resulting state,
/// cached reply, facts, outbox effects, and schedule ops in Transaction 2.
pub struct ProgramDurableRunner<H, P, S, E, D, M, Out = (), C = JsonDurableCodec> {
    host: Arc<H>,
    program: Arc<P>,
    codec: C,
    init_state: Arc<dyn Fn(&str) -> S + Send + Sync>,
    config: DurableRunnerConfig,
    state_cache: StateCache<S>,
    marker: ProgramMarker<S, E, D, M, Out>,
}

impl<H, P, S, E, D, M, Out, C> fmt::Debug for ProgramDurableRunner<H, P, S, E, D, M, Out, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProgramDurableRunner")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl<H, P, S, E, D, M, Out> ProgramDurableRunner<H, P, S, E, D, M, Out, JsonDurableCodec>
where
    H: DurableHost,
    P: Program<S, E, D, M, Out> + 'static,
    S: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: DeserializeOwned + Send + Sync + 'static,
    Out: Serialize + Send + 'static,
{
    /// Construct a JSON-encoded [`ProgramDurableRunner`] initializing new addresses via `S::default()`.
    #[must_use]
    pub fn json(host: Arc<H>, program: P) -> Self {
        Self::new(host, program, JsonDurableCodec, |_| S::default())
    }
}

impl<H, P, S, E, D, M, Out> ProgramDurableRunner<H, P, S, E, D, M, Out, CborDurableCodec>
where
    H: DurableHost,
    P: Program<S, E, D, M, Out> + 'static,
    S: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: DeserializeOwned + Send + Sync + 'static,
    Out: Serialize + Send + 'static,
{
    /// Construct a CBOR-encoded [`ProgramDurableRunner`] initializing new addresses via `S::default()`.
    #[must_use]
    pub fn cbor(host: Arc<H>, program: P) -> Self {
        Self::new(host, program, CborDurableCodec, |_| S::default())
    }
}

impl<H, P, S, E, D, M, Out, C> ProgramDurableRunner<H, P, S, E, D, M, Out, C>
where
    H: DurableHost,
    P: Program<S, E, D, M, Out> + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
    C: DurableCodec<S, M, Out>,
{
    /// Construct a [`ProgramDurableRunner`] with custom codec and state initializer.
    #[must_use]
    pub fn new<Init>(host: Arc<H>, program: P, codec: C, init_state: Init) -> Self
    where
        Init: Fn(&str) -> S + Send + Sync + 'static,
    {
        let config = DurableRunnerConfig::default();
        let state_cache = StateCache::new(config.state_cache_capacity);
        Self {
            host,
            program: Arc::new(program),
            codec,
            init_state: Arc::new(init_state),
            config,
            state_cache,
            marker: PhantomData,
        }
    }

    /// Override runner configuration.
    #[must_use]
    pub fn with_config(mut self, config: DurableRunnerConfig) -> Self {
        self.state_cache = StateCache::new(config.state_cache_capacity);
        self.config = config;
        self
    }

    /// Evict a single address from the in-memory hot state cache.
    pub fn invalidate_cache(&self, address: &str) {
        self.state_cache.invalidate(address);
    }

    /// Clear all entries from the in-memory hot state cache.
    pub fn clear_cache(&self) {
        self.state_cache.clear();
    }

    /// Current number of cached actor states in RAM.
    #[must_use]
    pub fn cache_len(&self) -> usize {
        self.state_cache.len()
    }

    /// Borrow the backing [`DurableHost`].
    #[must_use]
    pub fn host(&self) -> &H {
        &self.host
    }

    /// Execute at most one head inbox entry for `address` under fenced `(owner_id, owner_epoch)`.
    ///
    /// # Errors
    /// Propagates [`DurableError`] from storage/ownership checks.
    #[expect(
        clippy::too_many_lines,
        reason = "loads state, runs panic-caught Program dispatch with OutboxCollector, and commits Transaction 2"
    )]
    pub async fn step_address(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<DurableStep, DurableError> {
        let Some(head) = self.host.peek_head(address).await? else {
            return Ok(DurableStep::Idle);
        };
        if head.exhausted {
            return Ok(DurableStep::Exhausted { seq: head.seq });
        }

        let (state, expected_revision) = if let Some((cached_state, cached_rev)) =
            self.state_cache.get(address, owner_epoch, head.seq)
        {
            (cached_state, cached_rev)
        } else {
            let actor_row = self.host.actor(address).await?;
            match actor_row {
                Some(row) if !row.snapshot.is_empty() => {
                    if let Ok(decoded) = self.codec.decode_state(&row.snapshot) {
                        (Arc::new(decoded), row.revision)
                    } else {
                        self.state_cache.invalidate(address);
                        return self
                            .record_failure(
                                address,
                                head.seq,
                                owner_id,
                                owner_epoch,
                                "state_decode_error",
                            )
                            .await;
                    }
                }
                Some(row) => (Arc::new((self.init_state)(address)), row.revision),
                None => (Arc::new((self.init_state)(address)), 0),
            }
        };

        let Ok(event) = self.codec.decode_event(&head.payload) else {
            return self
                .record_failure(
                    address,
                    head.seq,
                    owner_id,
                    owner_epoch,
                    "event_decode_error",
                )
                .await;
        };

        let collector = OutboxCollector::new();
        let scope = TurnScope::new();
        scope.insert(collector.clone());

        let ctx =
            Context::with_scope_ref(state.as_ref(), self.program.dependencies(), &event, &scope);
        let dispatch_fut = self.program.dispatch_in(ctx);
        let pinned = pin!(dispatch_fut);
        let turn_result = CatchUnwind::new(pinned).await;

        match turn_result {
            Ok(Ok(change)) => {
                let (next_state_arc, reply_opt) = match change {
                    Change::Pass | Change::Handled => (Arc::clone(&state), None),
                    Change::Set(next) => (Arc::new(next), None),
                    Change::Reply(reply) => (Arc::clone(&state), Some(reply)),
                    Change::SetAndReply(next, reply) => (Arc::new(next), Some(reply)),
                };
                let Ok(next_snapshot) = self.codec.encode_state(&next_state_arc) else {
                    return self
                        .record_failure(
                            address,
                            head.seq,
                            owner_id,
                            owner_epoch,
                            "state_encode_error",
                        )
                        .await;
                };
                let cached_reply = match reply_opt {
                    Some(reply) => match self.codec.encode_output(&reply) {
                        Ok(bytes) => Some(bytes),
                        Err(_) => {
                            return self
                                .record_failure(
                                    address,
                                    head.seq,
                                    owner_id,
                                    owner_epoch,
                                    "reply_encode_error",
                                )
                                .await;
                        }
                    },
                    None => None,
                };
                let collected = collector.take_all();
                let status = match self
                    .host
                    .complete_turn_guarded(
                        TurnCommit {
                            address: address.to_owned(),
                            expected_seq: head.seq,
                            expected_revision,
                            owner_id: owner_id.to_owned(),
                            owner_epoch,
                            kind: TurnCommitKind::Commit {
                                schema_version: self.config.schema_version,
                                next_snapshot,
                                cached_reply,
                                operation_key: collected.operation_key,
                                facts: collected.facts,
                                effects: collected.effects,
                            },
                            receipt_ttl: self.config.receipt_ttl,
                        },
                        &collected.schedule_ops,
                        None,
                    )
                    .await
                {
                    Ok(status) => status,
                    Err(err) => {
                        if matches!(
                            err,
                            DurableError::StaleOwner | DurableError::SequenceMismatch
                        ) {
                            self.state_cache.invalidate(address);
                        }
                        return Err(err);
                    }
                };
                self.state_cache.put(
                    address,
                    expected_revision.saturating_add(1),
                    owner_epoch,
                    head.seq,
                    next_state_arc,
                );
                Ok(DurableStep::Committed {
                    seq: head.seq,
                    status,
                })
            }
            Ok(Err(_)) => {
                self.state_cache.invalidate(address);
                self.record_failure(address, head.seq, owner_id, owner_epoch, "handler_error")
                    .await
            }
            Err(_) => {
                self.state_cache.invalidate(address);
                self.record_failure(address, head.seq, owner_id, owner_epoch, "handler_panic")
                    .await
            }
        }
    }

    /// Process up to `max_steps` consecutive queued inbox entries for `address`.
    ///
    /// # Errors
    /// Propagates [`DurableError`] from storage/ownership checks.
    pub async fn drain_address(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
        max_steps: usize,
    ) -> Result<Vec<DurableStep>, DurableError> {
        let mut steps = Vec::new();
        for _ in 0..max_steps {
            let step = self.step_address(address, owner_id, owner_epoch).await?;
            let keep_going = matches!(step, DurableStep::Committed { .. });
            steps.push(step);
            if !keep_going {
                break;
            }
        }
        Ok(steps)
    }

    async fn record_failure(
        &self,
        address: &str,
        seq: u64,
        owner_id: &str,
        owner_epoch: u64,
        cause: &str,
    ) -> Result<DurableStep, DurableError> {
        let updated = self
            .host
            .record_turn_failure(&TurnFailure {
                address,
                expected_seq: seq,
                owner_id,
                owner_epoch,
                safe_cause: cause,
                backoff: self.config.retry_backoff,
                max_attempts: self.config.max_attempts,
            })
            .await?;
        Ok(DurableStep::Retried {
            seq,
            attempts: updated.attempts,
            exhausted: updated.exhausted,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::future::{Future, ready};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use relega_core::bot::{Bot, Change, Context, Plugin};
    use relega_core::messaging::DeliveryPolicy;
    use relega_storage::{
        AdmitDueReport, AdmitOutcome, AdmitRequest, CompactionReport, DueOccurrence, DurableActor,
        DurableDiagnostics, DurableEffectId, DurableReceipt, EffectStatus, InboxEntry,
        MemoryDurableHost, OutboxRecord, ReconcileAction, ReplaySnapshot, RetentionPolicy,
        ScheduleRecord, ScheduleSpec, StreamEvent, StreamRevisionGuard, SubscriptionPoll,
        VerifiedCheckpoint,
    };
    use serde::{Deserialize, Serialize};

    use super::*;

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct CounterAgg {
        value: i64,
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    enum CounterCmd {
        Add(i64),
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct Added(i64);

    impl Aggregate for CounterAgg {
        type Command = CounterCmd;
        type Event = Added;
        type Rejection = String;

        fn decide(&self, cmd: &Self::Command) -> Result<Self::Event, Self::Rejection> {
            match *cmd {
                CounterCmd::Add(n) if n > 0 => Ok(Added(n)),
                CounterCmd::Add(_) => Err(String::from("non_positive")),
            }
        }

        fn evolve(&self, event: &Self::Event) -> Self {
            Self {
                value: self.value + event.0,
            }
        }
    }

    struct CountingHost {
        inner: MemoryDurableHost,
        actor_reads: AtomicUsize,
    }

    impl CountingHost {
        fn new() -> Self {
            Self {
                inner: MemoryDurableHost::default(),
                actor_reads: AtomicUsize::new(0),
            }
        }
    }

    impl DurableHost for CountingHost {
        fn claim_owner(
            &self,
            address: &str,
            owner_id: &str,
            epoch: u64,
        ) -> impl Future<Output = Result<DurableActor, DurableError>> + Send {
            DurableHost::claim_owner(&self.inner, address, owner_id, epoch)
        }

        fn admit(
            &self,
            req: &AdmitRequest,
        ) -> impl Future<Output = Result<AdmitOutcome, DurableError>> + Send {
            DurableHost::admit(&self.inner, req)
        }

        fn peek_head(
            &self,
            address: &str,
        ) -> impl Future<Output = Result<Option<InboxEntry>, DurableError>> + Send {
            DurableHost::peek_head(&self.inner, address)
        }

        fn actor(
            &self,
            address: &str,
        ) -> impl Future<Output = Result<Option<DurableActor>, DurableError>> + Send {
            self.actor_reads.fetch_add(1, Ordering::Relaxed);
            DurableHost::actor(&self.inner, address)
        }

        fn list_actor_addresses(
            &self,
            prefix: &str,
        ) -> impl Future<Output = Result<Vec<String>, DurableError>> + Send {
            DurableHost::list_actor_addresses(&self.inner, prefix)
        }

        fn receipt(
            &self,
            receipt_key: &str,
        ) -> impl Future<Output = Result<Option<DurableReceipt>, DurableError>> + Send {
            DurableHost::receipt(&self.inner, receipt_key)
        }

        fn complete_turn_guarded(
            &self,
            commit: TurnCommit,
            schedule_ops: &[ScheduleOp],
            stream_guard: Option<&StreamRevisionGuard>,
        ) -> impl Future<Output = Result<AckStatus, DurableError>> + Send {
            DurableHost::complete_turn_guarded(&self.inner, commit, schedule_ops, stream_guard)
        }

        fn record_turn_failure(
            &self,
            failure: &TurnFailure<'_>,
        ) -> impl Future<Output = Result<InboxEntry, DurableError>> + Send {
            DurableHost::record_turn_failure(&self.inner, failure)
        }

        fn manual_retry_head(
            &self,
            address: &str,
            authorized: bool,
        ) -> impl Future<Output = Result<InboxEntry, DurableError>> + Send {
            DurableHost::manual_retry_head(&self.inner, address, authorized)
        }

        fn claim_next_effect(
            &self,
            address: &str,
            owner_id: &str,
            owner_epoch: u64,
        ) -> impl Future<Output = Result<Option<OutboxRecord>, DurableError>> + Send {
            DurableHost::claim_next_effect(&self.inner, address, owner_id, owner_epoch)
        }

        fn mark_effect_delivered(
            &self,
            id: &DurableEffectId,
            owner_id: &str,
            owner_epoch: u64,
        ) -> impl Future<Output = Result<(), DurableError>> + Send {
            DurableHost::mark_effect_delivered(&self.inner, id, owner_id, owner_epoch)
        }

        fn mark_effect_unknown(
            &self,
            id: &DurableEffectId,
            owner_id: &str,
            owner_epoch: u64,
            safe_cause: &str,
        ) -> impl Future<Output = Result<(), DurableError>> + Send {
            DurableHost::mark_effect_unknown(&self.inner, id, owner_id, owner_epoch, safe_cause)
        }

        fn mark_effect_retry_or_fail(
            &self,
            id: &DurableEffectId,
            owner_id: &str,
            owner_epoch: u64,
            safe_cause: &str,
            retry_after: Option<Duration>,
            max_attempts: u32,
        ) -> impl Future<Output = Result<EffectStatus, DurableError>> + Send {
            DurableHost::mark_effect_retry_or_fail(
                &self.inner,
                id,
                owner_id,
                owner_epoch,
                safe_cause,
                retry_after,
                max_attempts,
            )
        }

        fn reconcile_unknown(
            &self,
            id: &DurableEffectId,
            action: ReconcileAction,
            authorized: bool,
        ) -> impl Future<Output = Result<EffectStatus, DurableError>> + Send {
            DurableHost::reconcile_unknown(&self.inner, id, action, authorized)
        }

        fn outbox_for(
            &self,
            address: &str,
        ) -> impl Future<Output = Result<Vec<OutboxRecord>, DurableError>> + Send {
            DurableHost::outbox_for(&self.inner, address)
        }

        fn confirm_source_offset(
            &self,
            source_stream: &str,
            confirmed_offset: i64,
        ) -> impl Future<Output = Result<(), DurableError>> + Send {
            DurableHost::confirm_source_offset(&self.inner, source_stream, confirmed_offset)
        }

        fn confirmed_source_offset(
            &self,
            source_stream: &str,
        ) -> impl Future<Output = Result<i64, DurableError>> + Send {
            DurableHost::confirmed_source_offset(&self.inner, source_stream)
        }

        fn prune_completed_receipts(
            &self,
        ) -> impl Future<Output = Result<usize, DurableError>> + Send {
            DurableHost::prune_completed_receipts(&self.inner)
        }

        fn register_subscription(
            &self,
            sub_id: &str,
            stream_id: &str,
            max_in_flight: usize,
        ) -> impl Future<Output = Result<u64, DurableError>> + Send {
            DurableHost::register_subscription(&self.inner, sub_id, stream_id, max_in_flight)
        }

        fn poll_subscription(
            &self,
            sub_id: &str,
            stream_id: &str,
            limit: usize,
        ) -> impl Future<Output = Result<SubscriptionPoll, DurableError>> + Send {
            DurableHost::poll_subscription(&self.inner, sub_id, stream_id, limit)
        }

        fn ack_subscription(
            &self,
            sub_id: &str,
            stream_id: &str,
            position: u64,
        ) -> impl Future<Output = Result<u64, DurableError>> + Send {
            DurableHost::ack_subscription(&self.inner, sub_id, stream_id, position)
        }

        fn resync_subscription(
            &self,
            sub_id: &str,
            stream_id: &str,
            checkpoint_pos: u64,
        ) -> impl Future<Output = Result<(), DurableError>> + Send {
            DurableHost::resync_subscription(&self.inner, sub_id, stream_id, checkpoint_pos)
        }

        fn read_stream_after(
            &self,
            stream_id: &str,
            after_pos: u64,
            limit: usize,
        ) -> impl Future<Output = Result<SubscriptionPoll, DurableError>> + Send {
            DurableHost::read_stream_after(&self.inner, stream_id, after_pos, limit)
        }

        fn stream_revision(
            &self,
            stream_id: &str,
        ) -> impl Future<Output = Result<u64, DurableError>> + Send {
            DurableHost::stream_revision(&self.inner, stream_id)
        }

        fn install_staging_checkpoint(
            &self,
            stream_id: &str,
            position: u64,
            schema_version: u32,
            snapshot: Vec<u8>,
        ) -> impl Future<Output = Result<VerifiedCheckpoint, DurableError>> + Send {
            DurableHost::install_staging_checkpoint(
                &self.inner,
                stream_id,
                position,
                schema_version,
                snapshot,
            )
        }

        fn verify_and_promote_checkpoint<F>(
            &self,
            stream_id: &str,
            generation: u64,
            verify_snapshot: F,
        ) -> impl Future<Output = Result<VerifiedCheckpoint, DurableError>> + Send
        where
            F: Fn(u32, &[u8]) -> Result<(), String> + Send,
        {
            DurableHost::verify_and_promote_checkpoint(
                &self.inner,
                stream_id,
                generation,
                verify_snapshot,
            )
        }

        fn prune_stream_with_policy(
            &self,
            stream_id: &str,
            retain_from_pos: u64,
            policy: RetentionPolicy,
        ) -> impl Future<Output = Result<CompactionReport, DurableError>> + Send {
            DurableHost::prune_stream_with_policy(&self.inner, stream_id, retain_from_pos, policy)
        }

        fn load_checkpoints(
            &self,
            stream_id: &str,
        ) -> impl Future<Output = Result<Vec<VerifiedCheckpoint>, DurableError>> + Send {
            DurableHost::load_checkpoints(&self.inner, stream_id)
        }

        fn load_stream_range(
            &self,
            stream_id: &str,
        ) -> impl Future<Output = Result<(u64, u64, Vec<StreamEvent>), DurableError>> + Send
        {
            DurableHost::load_stream_range(&self.inner, stream_id)
        }

        fn load_replay_snapshot(
            &self,
            stream_id: &str,
        ) -> impl Future<Output = Result<ReplaySnapshot, DurableError>> + Send {
            DurableHost::load_replay_snapshot(&self.inner, stream_id)
        }

        fn upsert_schedule(
            &self,
            spec: &ScheduleSpec,
        ) -> impl Future<Output = Result<ScheduleRecord, DurableError>> + Send {
            DurableHost::upsert_schedule(&self.inner, spec)
        }

        fn cancel_schedule(
            &self,
            schedule_id: &str,
        ) -> impl Future<Output = Result<bool, DurableError>> + Send {
            DurableHost::cancel_schedule(&self.inner, schedule_id)
        }

        fn schedule(
            &self,
            schedule_id: &str,
        ) -> impl Future<Output = Result<Option<ScheduleRecord>, DurableError>> + Send {
            DurableHost::schedule(&self.inner, schedule_id)
        }

        fn list_pending_schedules(
            &self,
        ) -> impl Future<Output = Result<Vec<ScheduleRecord>, DurableError>> + Send {
            DurableHost::list_pending_schedules(&self.inner)
        }

        fn claim_due_s4(
            &self,
            schedule_id: &str,
            expected_generation: u64,
            expected_next_run_ms: u64,
        ) -> impl Future<Output = Result<Vec<DueOccurrence>, DurableError>> + Send {
            DurableHost::claim_due_s4(
                &self.inner,
                schedule_id,
                expected_generation,
                expected_next_run_ms,
            )
        }

        fn admit_due_msg5(
            &self,
            known_handlers: Option<&BTreeSet<String>>,
        ) -> impl Future<Output = Result<AdmitDueReport, DurableError>> + Send {
            DurableHost::admit_due_msg5(&self.inner, known_handlers)
        }

        fn durable_diagnostics(
            &self,
        ) -> impl Future<Output = Result<DurableDiagnostics, DurableError>> + Send {
            DurableHost::durable_diagnostics(&self.inner)
        }
    }

    #[tokio::test]
    async fn cbor_codec_and_hot_state_cache_skip_actor_reads_and_invalidate_on_epoch_change() {
        let host = Arc::new(CountingHost::new());
        let runner = AggregateRunner::<_, CounterAgg, _>::cbor(Arc::clone(&host));
        host.claim_owner("c:1", "w1", 1).await.expect("claim");

        for i in 1..=4_i64 {
            let payload = cbor_serde::to_vec(Vec::new(), &CounterCmd::Add(i)).expect("cbor");
            host.admit(&AdmitRequest {
                address: String::from("c:1"),
                receipt_key: format!("rk:{i}"),
                codec: String::from("cbor"),
                payload,
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 16,
            })
            .await
            .expect("admit");
        }

        let steps = runner
            .drain_address("c:1", "w1", 1, 4)
            .await
            .expect("drain");
        assert_eq!(steps.len(), 4);
        // Only the very first turn read `host.actor("c:1")`; turns 2..=4 hit RAM state cache!
        assert_eq!(host.actor_reads.load(Ordering::Relaxed), 1);
        assert_eq!(runner.cache_len(), 1);

        // Epoch transfer invalidates cached entry -> forces reload on next turn.
        host.claim_owner("c:1", "w2", 2).await.expect("claim 2");
        let payload5 = cbor_serde::to_vec(Vec::new(), &CounterCmd::Add(5)).expect("cbor");
        host.admit(&AdmitRequest {
            address: String::from("c:1"),
            receipt_key: String::from("rk:5"),
            codec: String::from("cbor"),
            payload: payload5,
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .await
        .expect("admit 5");

        // Stale epoch 1 fails with StaleOwner and evicts cache entry.
        let err = runner
            .step_address("c:1", "w1", 1)
            .await
            .expect_err("stale owner");
        assert_eq!(err, DurableError::StaleOwner);
        assert_eq!(runner.cache_len(), 0);

        // New owner epoch 2 reloads from storage and commits value 1+2+3+4+5 = 15.
        let fifth = runner.step_address("c:1", "w2", 2).await.expect("step 5");
        assert!(matches!(fifth, DurableStep::Committed { seq: 5, .. }));
        assert_eq!(host.actor_reads.load(Ordering::Relaxed), 2);

        let row = host.inner.actor("c:1").expect("row");
        let decoded: CounterAgg = <CborDurableCodec as DurableCodec<
            CounterAgg,
            CounterCmd,
            String,
        >>::decode_state(&CborDurableCodec, &row.snapshot)
        .expect("decode cbor");
        assert_eq!(decoded.value, 15);
    }

    struct IncPlugin;

    impl Plugin<CounterAgg, (), (), CounterCmd, i64> for IncPlugin {
        fn handle(
            &self,
            ctx: Context<'_, CounterAgg, (), CounterCmd>,
        ) -> impl Future<Output = Result<Change<CounterAgg, i64>, ()>> + Send {
            let CounterCmd::Add(n) = *ctx.update;
            let next = CounterAgg {
                value: ctx.session.value + n,
            };
            let v = next.value;
            ready(Ok(Change::SetAndReply(next, v)))
        }
    }

    #[tokio::test]
    async fn program_durable_runner_cbor_and_bounded_state_cache_eviction() {
        let host = Arc::new(CountingHost::new());
        let cfg = DurableRunnerConfig {
            state_cache_capacity: 2,
            ..DurableRunnerConfig::default()
        };
        let runner = ProgramDurableRunner::cbor(Arc::clone(&host), Bot::new(()).plugin(IncPlugin))
            .with_config(cfg);

        for addr in ["p:1", "p:2", "p:3"] {
            host.claim_owner(addr, "w1", 1).await.expect("claim");
            let payload = cbor_serde::to_vec(Vec::new(), &CounterCmd::Add(7)).expect("cbor");
            host.admit(&AdmitRequest {
                address: addr.to_owned(),
                receipt_key: format!("rk:{addr}:1"),
                codec: String::from("cbor"),
                payload,
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 8,
            })
            .await
            .expect("admit");
            let step = runner.step_address(addr, "w1", 1).await.expect("step");
            assert!(matches!(step, DurableStep::Committed { seq: 1, .. }));
        }
        assert_eq!(runner.cache_len(), 2);

        // Second turn on hot address "p:3" hits cache with zero extra host.actor() calls!
        let before = host.actor_reads.load(Ordering::Relaxed);
        let payload = cbor_serde::to_vec(Vec::new(), &CounterCmd::Add(3)).expect("cbor");
        host.admit(&AdmitRequest {
            address: String::from("p:3"),
            receipt_key: String::from("rk:p:3:2"),
            codec: String::from("cbor"),
            payload,
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .await
        .expect("admit 2");
        let step = runner.step_address("p:3", "w1", 1).await.expect("step 2");
        assert!(matches!(step, DurableStep::Committed { seq: 2, .. }));
        assert_eq!(host.actor_reads.load(Ordering::Relaxed), before);
    }
}
