//! Portable multi-producer messaging contracts and deterministic in-process host (`MSG1`).
//!
//! Runs under `#![no_std]` with `alloc` and zero runtime, network, or storage
//! dependencies. Preserves single-stream [`crate::domain::Envelope`] semantics
//! alongside multi-producer `(target, source, message_id)` deduplication,
//! explicit operation contracts (`Tell`, `Ask`, `Query`, `Publish`, `Subscribe`,
//! `Signal`, `Schedule`), delivery policies, and separate acknowledgment statuses.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::domain::{Address, Aggregate};

/// Current wire/contract format version for [`MessageEnvelope`].
pub const ENVELOPE_VERSION: u16 = 1;

/// Authenticated producer identity scoped independently of connections, gateways,
/// and actor owners.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProducerId(String);

impl ProducerId {
    /// Construct a validated non-empty producer identifier.
    pub fn try_new(id: impl Into<String>) -> Result<Self, MessageError<()>> {
        let id = id.into();
        if id.trim().is_empty() || id.contains('\0') {
            return Err(MessageError::InvalidProducer);
        }
        Ok(Self(id))
    }

    /// Borrow the underlying identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProducerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Verified caller principal supplied by an authenticated transport boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthPrincipal(ProducerId);

impl AuthPrincipal {
    /// Wrap a verified producer identity.
    pub const fn new(producer: ProducerId) -> Self {
        Self(producer)
    }

    /// Borrow the verified producer identity.
    pub const fn producer(&self) -> &ProducerId {
        &self.0
    }
}

/// Monotonic command counter owned by one producer.
///
/// Rejects overflow at `u64::MAX` instead of wrapping or recycling an older ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProducerCounter {
    next: Option<u64>,
}

impl Default for ProducerCounter {
    fn default() -> Self {
        Self::new()
    }
}

impl ProducerCounter {
    /// Start a fresh producer counter at `1`.
    pub const fn new() -> Self {
        Self { next: Some(1) }
    }

    /// Restore a counter from persisted state (`None` means exhausted).
    pub const fn from_next(next: Option<u64>) -> Self {
        Self { next }
    }

    /// Peek at the next ID to be issued without advancing.
    pub const fn peek(&self) -> Option<u64> {
        self.next
    }

    /// Issue the next strictly increasing message ID or fail on exhaustion.
    pub fn next_id(&mut self) -> Result<u64, MessageError<()>> {
        let current = self.next.ok_or(MessageError::CounterExhausted)?;
        self.next = current.checked_add(1);
        Ok(current)
    }
}

/// Durability boundary claimed when admitting an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AdmissionLevel {
    /// Accepted into volatile memory only.
    Memory,
    /// Committed to a single-host durable store (for example SQLite WAL).
    LocalDisk,
    /// Committed to a replicated quorum log.
    Quorum,
}

/// Explicit delivery policy selected per boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeliveryPolicy {
    /// No automatic retry or recovery; bounded queues may coalesce or drop.
    BestEffort,
    /// Persist and retry until acknowledged within retention/budget; duplicates possible.
    AtLeastOnce,
    /// Retry + stable identity + atomic state change + saved outcome.
    EffectivelyOnce,
}

/// Protocol-level operation intent independent of sockets, brokers, and storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Operation {
    /// Fire-and-forget command returning at the declared admission boundary.
    Tell {
        /// Required admission durability level.
        admission: AdmissionLevel,
    },
    /// Command correlating a committed result or typed rejection by message identity.
    Ask,
    /// Read-only view of committed state without mutating or publishing facts.
    Query {
        /// Optional minimum committed revision required by the caller.
        min_revision: Option<u64>,
        /// Whether an explicitly marked stale read is permitted.
        allow_stale: bool,
    },
    /// Append a committed domain fact to an ordered stream.
    Publish,
    /// Resume reading committed facts from a durable subscription cursor.
    Subscribe,
    /// Ephemeral, coalescible, droppable notification (for example typing or presence).
    Signal,
    /// Persist a timed command occurrence routed through normal admission when due.
    Schedule,
}

/// Distinct status evidence across admission, turn completion, and external effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AckStatus {
    /// Input owned by the host at `level` with per-address sequence `seq`.
    Accepted {
        /// Confirmed admission durability boundary.
        level: AdmissionLevel,
        /// Per-address admission sequence.
        seq: u64,
    },
    /// Decision, next state, reply, and intended effects were recorded together.
    Committed {
        /// Completed per-address sequence.
        seq: u64,
    },
    /// A terminal domain refusal was recorded without mutating domain state.
    Rejected {
        /// Completed per-address sequence.
        seq: u64,
    },
    /// Named receiver confirmed one outbound effect.
    Delivered,
    /// Send may have reached the receiver; reconcile before any non-idempotent resend.
    Unknown,
}

/// Permanent identifier of one outbound effect across retries and owner handoffs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EffectId<K> {
    /// Target entity address that produced the effect.
    pub address: Address<K>,
    /// Admitted turn sequence that committed the effect.
    pub seq: u64,
    /// Zero-based index of the effect within that turn.
    pub index: usize,
}

/// Durable resume position for one subscriber on one event stream.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SubscriptionCursor {
    /// Stable subscriber group or consumer name.
    pub subscription: String,
    /// Stream identifier.
    pub stream: String,
    /// Highest contiguously processed stream position (`0` before first event).
    pub position: u64,
}

/// Explicit gap returned when compaction has overtaken a subscriber cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GapReport {
    /// Next position the subscriber requested (`cursor + 1`).
    pub expected_next: u64,
    /// Oldest position still retained in the stream log.
    pub earliest_available: u64,
    /// Latest committed position in the stream.
    pub latest_position: u64,
}

/// Versioned receipt-scope identifier preventing silent mixing of legacy and
/// multi-producer receipt keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReceiptScopeVersion {
    /// Legacy single-stream `(Address, command_id)` local entity scope.
    LegacySingleStream,
    /// Legacy Telegram bot-wide `(bot_id, update_id)` scope.
    LegacyTelegramBot,
    /// Legacy entity partition `(namespace, entity_id, command_id)` scope.
    LegacyEntityPartition,
    /// Multi-producer `(Address, ProducerId, message_id)` v1 scope.
    MultiProducerV1,
}

/// Explicit, validated scope-migration record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReceiptScopeMigration {
    /// Previous scope version.
    pub from: ReceiptScopeVersion,
    /// Target scope version.
    pub to: ReceiptScopeVersion,
    /// Explicit operator/schema migration version bump.
    pub migration_version: u32,
}

/// Versioned multi-producer message envelope carrying immutable identity,
/// operation intent, schema metadata, and optional correlation/causation links.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageEnvelope<K, P> {
    /// Envelope contract version (must equal [`ENVELOPE_VERSION`]).
    pub version: u16,
    /// Stable destination entity address.
    pub target: Address<K>,
    /// Claimed producer identity (verified against [`AuthPrincipal`] on ingress).
    pub source: ProducerId,
    /// Producer-scoped command identifier.
    pub message_id: u64,
    /// Operation semantics.
    pub operation: Operation,
    /// Stable logical payload type name.
    pub payload_type: String,
    /// Payload schema version.
    pub schema_version: u16,
    /// Typed payload.
    pub payload: P,
    /// Optional conversation/request correlation ID (distinct from command identity).
    pub correlation_id: Option<String>,
    /// Optional immediate parent message ID (distinct from command identity).
    pub causation_id: Option<String>,
}

impl<K, P> MessageEnvelope<K, P> {
    /// Construct a version-1 envelope with no correlation or causation metadata.
    pub fn new(
        target: Address<K>,
        source: ProducerId,
        message_id: u64,
        operation: Operation,
        payload_type: impl Into<String>,
        schema_version: u16,
        payload: P,
    ) -> Self {
        Self {
            version: ENVELOPE_VERSION,
            target,
            source,
            message_id,
            operation,
            payload_type: payload_type.into(),
            schema_version,
            payload,
            correlation_id: None,
            causation_id: None,
        }
    }

    /// Attach an optional correlation identifier without affecting deduplication identity.
    #[must_use]
    pub fn with_correlation(mut self, correlation_id: impl Into<String>) -> Self {
        self.correlation_id = Some(correlation_id.into());
        self
    }

    /// Attach an optional causation identifier without affecting deduplication identity.
    #[must_use]
    pub fn with_causation(mut self, causation_id: impl Into<String>) -> Self {
        self.causation_id = Some(causation_id.into());
        self
    }
}

/// Errors produced by [`MessageHost`] and messaging primitives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageError<R> {
    /// Envelope version is unsupported by this host.
    UnsupportedVersion(u16),
    /// Producer identifier was empty or contained invalid characters.
    InvalidProducer,
    /// Producer counter reached `u64::MAX` and cannot recycle IDs.
    CounterExhausted,
    /// Target address failed host target validation.
    InvalidTarget,
    /// Authenticated caller does not match `envelope.source`.
    SpoofedSource,
    /// Attempted to mix receipt scopes without an explicit valid migration.
    AmbiguousUpgrade,
    /// Operation variant does not match the called method.
    WrongOperation,
    /// Requested delivery policy is unsupported by this host.
    UnsupportedPolicy(DeliveryPolicy),
    /// Requested admission durability exceeds this host's capability.
    UnsupportedAdmission(AdmissionLevel),
    /// Address inbox is full for new inputs (existing receipt retries still work).
    QueueFull,
    /// Message identity already exists with different operation, schema, or payload.
    Conflict,
    /// Minimum requested revision is not available yet.
    RevisionUnavailable {
        /// Revision requested by the caller.
        required: u64,
        /// Latest committed revision at this host.
        current: u64,
    },
    /// No receipt exists for the requested `(target, source, message_id)` key.
    NotFound,
    /// Domain aggregate rejected the command.
    Rejected(R),
}

/// Outcome recorded for a completed command in [`MessageHost`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandOutcome<E, R> {
    /// Command succeeded and committed fact `event` at `seq`.
    Committed {
        /// Per-address sequence number.
        seq: u64,
        /// Committed domain fact.
        event: E,
    },
    /// Command was rejected by the domain aggregate without mutating state.
    Rejected {
        /// Per-address sequence number.
        seq: u64,
        /// Typed domain refusal.
        rejection: R,
    },
}

/// Status of an admitted or completed operation returned on status lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperationStatus<E, R> {
    /// Admitted at `seq` and waiting in the address inbox.
    Pending {
        /// Admission durability boundary.
        level: AdmissionLevel,
        /// Per-address sequence number.
        seq: u64,
    },
    /// Completed with either a committed fact or a typed rejection.
    Completed(CommandOutcome<E, R>),
}

/// Receipt returned by [`MessageHost::tell`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TellReceipt {
    /// Confirmed admission level.
    pub level: AdmissionLevel,
    /// Per-address sequence assigned at first admission.
    pub seq: u64,
    /// True if this call matched an existing receipt.
    pub duplicate: bool,
}

/// Receipt returned by [`MessageHost::ask`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskReceipt<E, R> {
    /// Per-address sequence assigned at first admission.
    pub seq: u64,
    /// True if this call returned a previously recorded receipt.
    pub duplicate: bool,
    /// Stored outcome (either committed fact or typed refusal).
    pub outcome: CommandOutcome<E, R>,
    /// Correlation ID carried by the lookup/request.
    pub correlation_id: Option<String>,
    /// Causation ID carried by the lookup/request.
    pub causation_id: Option<String>,
}

/// Result returned by [`MessageHost::query`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryView<S> {
    /// Committed state snapshot (never mutated by a query).
    pub state: S,
    /// Committed revision of `state`.
    pub revision: u64,
    /// Explicitly true when served from a stale read.
    pub stale: bool,
}

/// Bounded coalescing queue for ephemeral [`Operation::Signal`] frames.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignalQueue<K, V> {
    capacity: usize,
    entries: VecDeque<(K, V)>,
    dropped: u64,
    coalesced: u64,
}

impl<K: Eq, V> SignalQueue<K, V> {
    /// Create a bounded signal queue holding at most `capacity` distinct keys.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: VecDeque::new(),
            dropped: 0,
            coalesced: 0,
        }
    }

    /// Enqueue a signal: replaces an existing pending signal with the same key
    /// (coalescing), or drops the oldest pending signal when full.
    pub fn push(&mut self, key: K, value: V) {
        if let Some(existing) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            existing.1 = value;
            self.coalesced += 1;
            return;
        }
        if self.entries.len() >= self.capacity {
            let _ = self.entries.pop_front();
            self.dropped += 1;
        }
        self.entries.push_back((key, value));
    }

    /// Pop the next live signal in FIFO order.
    pub fn pop(&mut self) -> Option<(K, V)> {
        self.entries.pop_front()
    }

    /// Number of currently queued signals.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no signals are queued.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Total older signals dropped due to queue overflow.
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Total older signals replaced by newer signals for the same key.
    pub const fn coalesced(&self) -> u64 {
        self.coalesced
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ImmutableFingerprint<P> {
    operation: Operation,
    payload_type: String,
    schema_version: u16,
    payload: P,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StoredReceipt<P, E, R> {
    seq: u64,
    level: AdmissionLevel,
    fingerprint: ImmutableFingerprint<P>,
    outcome: Option<CommandOutcome<E, R>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingEntry<P> {
    seq: u64,
    source: ProducerId,
    message_id: u64,
    payload: P,
}

type ReceiptMap<A> = BTreeMap<
    (ProducerId, u64),
    StoredReceipt<<A as Aggregate>::Command, <A as Aggregate>::Event, <A as Aggregate>::Rejection>,
>;

struct AdmittedCommand<E, R> {
    seq: u64,
    duplicate: bool,
    existing_outcome: Option<CommandOutcome<E, R>>,
}

type AdmitResult<A> = Result<
    AdmittedCommand<<A as Aggregate>::Event, <A as Aggregate>::Rejection>,
    MessageError<<A as Aggregate>::Rejection>,
>;

/// Result type returned by [`MessageHost::ask`].
pub type AskResult<A> = Result<
    AskReceipt<<A as Aggregate>::Event, <A as Aggregate>::Rejection>,
    MessageError<<A as Aggregate>::Rejection>,
>;

struct EntitySlot<A: Aggregate> {
    state: A,
    revision: u64,
    next_seq: u64,
    inbox: VecDeque<PendingEntry<A::Command>>,
    receipts: ReceiptMap<A>,
    published: Vec<(u64, A::Event)>,
}

impl<A: Aggregate + Default> Default for EntitySlot<A> {
    fn default() -> Self {
        Self {
            state: A::default(),
            revision: 0,
            next_seq: 1,
            inbox: VecDeque::new(),
            receipts: BTreeMap::new(),
            published: Vec::new(),
        }
    }
}

/// Deterministic in-process driver exercising `MSG1` multi-producer identity,
/// `Tell`/`Ask`/`Query`/`Signal`, scope migrations, and full-queue retries.
pub struct MessageHost<K, A: Aggregate> {
    admission_level: AdmissionLevel,
    scope_version: ReceiptScopeVersion,
    migration_version: u32,
    inbox_capacity: usize,
    entities: BTreeMap<Address<K>, EntitySlot<A>>,
    signals: SignalQueue<(Address<K>, String), String>,
    allow_namespace_zero: bool,
}

impl<K, A> MessageHost<K, A>
where
    K: Ord + Clone,
    A: Aggregate + Default + Clone,
    A::Command: Clone + Eq,
    A::Event: Clone,
    A::Rejection: Clone,
{
    /// Create a multi-producer host advertising `admission_level` and bounded
    /// per-address `inbox_capacity` and `signal_capacity`.
    pub fn new(
        admission_level: AdmissionLevel,
        inbox_capacity: usize,
        signal_capacity: usize,
    ) -> Self {
        Self {
            admission_level,
            scope_version: ReceiptScopeVersion::MultiProducerV1,
            migration_version: 1,
            inbox_capacity: inbox_capacity.max(1),
            entities: BTreeMap::new(),
            signals: SignalQueue::new(signal_capacity),
            allow_namespace_zero: false,
        }
    }

    /// Start in a legacy receipt scope to verify explicit scope migration before
    /// accepting multi-producer traffic.
    pub fn with_legacy_scope(
        admission_level: AdmissionLevel,
        legacy_scope: ReceiptScopeVersion,
        inbox_capacity: usize,
        signal_capacity: usize,
    ) -> Self {
        Self {
            scope_version: legacy_scope,
            migration_version: 0,
            ..Self::new(admission_level, inbox_capacity, signal_capacity)
        }
    }

    /// Active receipt scope version of this host.
    pub const fn scope_version(&self) -> ReceiptScopeVersion {
        self.scope_version
    }

    /// Perform an explicit receipt-scope version migration. Rejects ambiguous
    /// or non-advancing upgrades.
    pub fn migrate_scope(
        &mut self,
        migration: ReceiptScopeMigration,
    ) -> Result<(), MessageError<A::Rejection>> {
        if migration.from != self.scope_version
            || migration.to != ReceiptScopeVersion::MultiProducerV1
            || migration.migration_version <= self.migration_version
        {
            return Err(MessageError::AmbiguousUpgrade);
        }
        self.scope_version = migration.to;
        self.migration_version = migration.migration_version;
        Ok(())
    }

    fn validate_envelope(
        &self,
        principal: &AuthPrincipal,
        envelope: &MessageEnvelope<K, A::Command>,
    ) -> Result<(), MessageError<A::Rejection>> {
        if envelope.version != ENVELOPE_VERSION {
            return Err(MessageError::UnsupportedVersion(envelope.version));
        }
        if self.scope_version != ReceiptScopeVersion::MultiProducerV1 {
            return Err(MessageError::AmbiguousUpgrade);
        }
        if !self.allow_namespace_zero && envelope.target.namespace == 0 {
            return Err(MessageError::InvalidTarget);
        }
        if envelope.source != *principal.producer() {
            return Err(MessageError::SpoofedSource);
        }
        if envelope.message_id == 0 {
            return Err(MessageError::InvalidTarget);
        }
        Ok(())
    }

    fn admit_command(
        &mut self,
        principal: &AuthPrincipal,
        envelope: MessageEnvelope<K, A::Command>,
        requested_level: AdmissionLevel,
    ) -> AdmitResult<A> {
        self.validate_envelope(principal, &envelope)?;
        if requested_level > self.admission_level {
            return Err(MessageError::UnsupportedAdmission(requested_level));
        }
        let fingerprint = ImmutableFingerprint {
            operation: envelope.operation,
            payload_type: envelope.payload_type,
            schema_version: envelope.schema_version,
            payload: envelope.payload.clone(),
        };
        let slot = self.entities.entry(envelope.target).or_default();
        let receipt_key = (envelope.source.clone(), envelope.message_id);

        // Receipt lookup happens BEFORE inbox capacity checks so retries succeed even when full.
        if let Some(existing) = slot.receipts.get(&receipt_key) {
            if existing.fingerprint != fingerprint {
                return Err(MessageError::Conflict);
            }
            return Ok(AdmittedCommand {
                seq: existing.seq,
                duplicate: true,
                existing_outcome: existing.outcome.clone(),
            });
        }

        if slot.inbox.len() >= self.inbox_capacity {
            return Err(MessageError::QueueFull);
        }
        let seq = slot.next_seq;
        slot.next_seq = seq.checked_add(1).ok_or(MessageError::CounterExhausted)?;
        slot.receipts.insert(
            receipt_key,
            StoredReceipt {
                seq,
                level: requested_level,
                fingerprint,
                outcome: None,
            },
        );
        slot.inbox.push_back(PendingEntry {
            seq,
            source: envelope.source,
            message_id: envelope.message_id,
            payload: envelope.payload,
        });
        Ok(AdmittedCommand {
            seq,
            duplicate: false,
            existing_outcome: None,
        })
    }

    /// Admit a `Tell` command without forcing immediate execution.
    pub fn tell(
        &mut self,
        principal: &AuthPrincipal,
        envelope: MessageEnvelope<K, A::Command>,
    ) -> Result<TellReceipt, MessageError<A::Rejection>> {
        let Operation::Tell { admission } = envelope.operation else {
            return Err(MessageError::WrongOperation);
        };
        let admitted = self.admit_command(principal, envelope, admission)?;
        Ok(TellReceipt {
            level: admission,
            seq: admitted.seq,
            duplicate: admitted.duplicate,
        })
    }

    /// Admit an `Ask` command, execute up to its turn in FIFO order, and return
    /// the correlated receipt (or previously recorded outcome on retry).
    pub fn ask(
        &mut self,
        principal: &AuthPrincipal,
        envelope: MessageEnvelope<K, A::Command>,
    ) -> AskResult<A> {
        if envelope.operation != Operation::Ask {
            return Err(MessageError::WrongOperation);
        }
        let target = envelope.target.clone();
        let source = envelope.source.clone();
        let message_id = envelope.message_id;
        let correlation_id = envelope.correlation_id.clone();
        let causation_id = envelope.causation_id.clone();

        let admitted = self.admit_command(principal, envelope, self.admission_level)?;
        if let Some(outcome) = admitted.existing_outcome {
            return Ok(AskReceipt {
                seq: admitted.seq,
                duplicate: admitted.duplicate,
                outcome,
                correlation_id,
                causation_id,
            });
        }

        // Process pending inbox entries in FIFO order through `seq`.
        while self.process_next(&target).is_some() {
            if let Some(OperationStatus::Completed(outcome)) =
                self.status(&target, &source, message_id)
            {
                return Ok(AskReceipt {
                    seq: admitted.seq,
                    duplicate: admitted.duplicate,
                    outcome,
                    correlation_id,
                    causation_id,
                });
            }
        }
        Err(MessageError::NotFound)
    }

    /// Process the next queued input for `address` in admission order.
    pub fn process_next(
        &mut self,
        address: &Address<K>,
    ) -> Option<CommandOutcome<A::Event, A::Rejection>> {
        let slot = self.entities.get_mut(address)?;
        let pending = slot.inbox.pop_front()?;
        let outcome = match slot.state.decide(&pending.payload) {
            Ok(event) => {
                slot.state = slot.state.evolve(&event);
                slot.revision += 1;
                slot.published.push((pending.seq, event.clone()));
                CommandOutcome::Committed {
                    seq: pending.seq,
                    event,
                }
            }
            Err(rejection) => CommandOutcome::Rejected {
                seq: pending.seq,
                rejection,
            },
        };
        if let Some(receipt) = slot.receipts.get_mut(&(pending.source, pending.message_id)) {
            receipt.outcome = Some(outcome.clone());
        }
        Some(outcome)
    }

    /// Resolve an admitted or completed operation by its immutable identity.
    pub fn status(
        &self,
        address: &Address<K>,
        source: &ProducerId,
        message_id: u64,
    ) -> Option<OperationStatus<A::Event, A::Rejection>> {
        let slot = self.entities.get(address)?;
        let receipt = slot.receipts.get(&(source.clone(), message_id))?;
        Some(match &receipt.outcome {
            Some(outcome) => OperationStatus::Completed(outcome.clone()),
            None => OperationStatus::Pending {
                level: receipt.level,
                seq: receipt.seq,
            },
        })
    }

    /// Read committed state without mutating state or publishing any facts.
    pub fn query(
        &self,
        address: &Address<K>,
        min_revision: Option<u64>,
        allow_stale: bool,
    ) -> Result<QueryView<A>, MessageError<A::Rejection>> {
        if !self.allow_namespace_zero && address.namespace == 0 {
            return Err(MessageError::InvalidTarget);
        }
        let (state, revision, has_pending) = self.entities.get(address).map_or_else(
            || (A::default(), 0, false),
            |slot| (slot.state.clone(), slot.revision, !slot.inbox.is_empty()),
        );
        if let Some(required) = min_revision
            && revision < required
        {
            return Err(MessageError::RevisionUnavailable {
                required,
                current: revision,
            });
        }
        let is_stale = has_pending;
        if is_stale && !allow_stale {
            return Err(MessageError::RevisionUnavailable {
                required: revision + 1,
                current: revision,
            });
        }
        Ok(QueryView {
            state,
            revision,
            stale: is_stale,
        })
    }

    /// Submit an ephemeral signal that coalesces or drops under overload and
    /// never mutates durable aggregate state.
    pub fn send_signal(
        &mut self,
        principal: &AuthPrincipal,
        address: Address<K>,
        source: &ProducerId,
        signal_kind: impl Into<String>,
        payload: impl Into<String>,
    ) -> Result<(), MessageError<A::Rejection>> {
        if !self.allow_namespace_zero && address.namespace == 0 {
            return Err(MessageError::InvalidTarget);
        }
        if source != principal.producer() {
            return Err(MessageError::SpoofedSource);
        }
        self.signals
            .push((address, signal_kind.into()), payload.into());
        Ok(())
    }

    /// Inspect the bounded signal queue.
    pub const fn signals(&self) -> &SignalQueue<(Address<K>, String), String> {
        &self.signals
    }

    /// Mutably access the bounded signal queue (for draining live signals).
    pub const fn signals_mut(&mut self) -> &mut SignalQueue<(Address<K>, String), String> {
        &mut self.signals
    }

    /// Published committed facts for `address` in admission sequence order.
    pub fn published(&self, address: &Address<K>) -> &[(u64, A::Event)] {
        self.entities
            .get(address)
            .map_or(&[], |slot| slot.published.as_slice())
    }

    /// Number of currently queued unfinished inputs for `address`.
    pub fn pending_len(&self, address: &Address<K>) -> usize {
        self.entities
            .get(address)
            .map_or(0, |slot| slot.inbox.len())
    }
}
