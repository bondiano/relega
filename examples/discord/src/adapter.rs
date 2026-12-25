//! Live actor host (`Registry::keyed`) and durable SQLite adapter (`S7`/`MSG2`) for Discord.
//!
//! Both modes run the exact shared [`Profile::step`] state machine used by Telegram
//! (`tests/scenes.rs`) and WebSocket (`examples/webchat/src/tests.rs`), while keeping
//! Gateway sessions, reply targeting, credentials, and HTTP delivery outside `relega-core`.

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_core::bot::{Bot, Change, Context, Outcome, Plugin, Program};
use relega_core::messaging::{AckStatus, DeliveryPolicy};
use relega_core::scene::Transition;
use relega_sqlite::SqliteDurableHost;
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableEffectId, DurableError, EffectStatus, OutboxRecord,
    OutboxSpec, ReconcileAction, TurnCommit, TurnCommitKind,
};
use relega_tokio::{Actors, Initialize, Registry, RejectReason, Rejected, Ticket, TurnError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::events::{DiscordEvent, OutboundReply, ReplyButtons};
use crate::key::DiscordSessionKey;
use crate::profile::Profile;
use crate::sender::{DiscordSender, SendError};

/// Snapshot schema version persisted to SQLite in durable mode (`AC-A5.4`).
pub const PROFILE_SCHEMA_VERSION: u32 = 1;

const RECEIPT_TTL: Duration = Duration::from_secs(3600);
const RETRY_BACKOFF: Duration = Duration::from_secs(2);
const MAX_DELIVERY_ATTEMPTS: u32 = 3;
const DURABLE_INBOX_CAPACITY: usize = 64;

/// Errors returned by live or durable Discord adapter operations.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum AdapterError {
    /// Outbound Discord send failed.
    #[error(transparent)]
    Send(#[from] SendError),
    /// Actor registry rejected submission (overloaded, shutting down, or quarantined).
    #[error("actor registry rejected event: {0:?}")]
    Rejected(RejectReason),
    /// Actor registry failed to deliver event outcome.
    #[error("actor dispatch failed: {0}")]
    Dispatch(String),
    /// Same Discord event ID was replayed with different content or target.
    #[error("conflicting payload for existing Discord event ID")]
    Conflict,
    /// Durable storage or outbox operation failed.
    #[error("durable host error: {0}")]
    Durable(String),
    /// Serialization or schema mismatch in persisted profile snapshot.
    #[error("invalid persisted profile snapshot: {0}")]
    Snapshot(String),
    /// Clean shutdown exceeded its drain budget.
    #[error("shutdown error: {0}")]
    Shutdown(String),
}

impl From<DurableError> for AdapterError {
    fn from(err: DurableError) -> Self {
        match err {
            DurableError::Conflict => Self::Conflict,
            other => Self::Durable(other.to_string()),
        }
    }
}

struct LiveDeps<S> {
    sender: Arc<S>,
}

struct DiscordProfilePlugin;

impl<S: DiscordSender> Plugin<Profile, SendError, LiveDeps<S>, DiscordEvent>
    for DiscordProfilePlugin
{
    async fn handle(
        &self,
        ctx: Context<'_, Profile, LiveDeps<S>, DiscordEvent>,
    ) -> Result<Change<Profile>, SendError> {
        let input = ctx.update.scene_input.trim();
        let (next_state, reply_text) = match ctx.session.step(input) {
            Transition::Go(next, text) => (Some(next), text),
            Transition::Stay(text) => (None, text),
            Transition::Pass => return Ok(Change::Pass),
        };
        let buttons = match next_state.as_ref().unwrap_or(ctx.session) {
            Profile::Confirm { .. } => ReplyButtons::ConfirmYesNo,
            Profile::Idle | Profile::Name | Profile::Saved { .. } => ReplyButtons::None,
        };
        let outbound = OutboundReply {
            target: ctx.update.reply_target.clone(),
            text: reply_text,
            buttons,
        };
        ctx.deps.sender.send(&outbound).await?;
        Ok(match next_state {
            Some(next) => Change::Set(next),
            None => Change::Handled,
        })
    }
}

const SHUTDOWN_DRAIN: Duration = Duration::from_secs(3);

type BoxedFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

trait DiscordActorBus: Send + Sync {
    fn try_dispatch(
        &self,
        event: DiscordEvent,
    ) -> Result<Ticket<SendError>, Rejected<DiscordEvent>>;

    fn session<'a>(
        &'a self,
        key: &'a DiscordSessionKey,
    ) -> BoxedFuture<'a, Result<Option<Profile>, RejectReason>>;

    fn shutdown(&self, grace: Duration) -> BoxedFuture<'_, bool>;
}

impl<P, I, R, D> DiscordActorBus
    for Actors<
        Registry<P, I, R, DiscordEvent>,
        DiscordSessionKey,
        Profile,
        SendError,
        D,
        DiscordEvent,
    >
where
    P: Program<Profile, SendError, D, DiscordEvent> + 'static,
    I: Initialize<DiscordSessionKey, Profile, SendError> + 'static,
    R: Fn(&DiscordEvent) -> Option<DiscordSessionKey> + Send + Sync + 'static,
    D: 'static,
{
    fn try_dispatch(
        &self,
        event: DiscordEvent,
    ) -> Result<Ticket<SendError>, Rejected<DiscordEvent>> {
        Actors::try_dispatch(self, event)
    }

    fn session<'a>(
        &'a self,
        key: &'a DiscordSessionKey,
    ) -> BoxedFuture<'a, Result<Option<Profile>, RejectReason>> {
        Box::pin(Actors::session(self, key))
    }

    fn shutdown(&self, grace: Duration) -> BoxedFuture<'_, bool> {
        Box::pin(Actors::shutdown(self, grace))
    }
}

/// Live in-memory actor host backed by `relega_tokio::Registry::keyed` (`AC-A5.1`..`AC-A5.3`).
#[derive(Clone)]
pub struct DiscordHost {
    bus: Arc<dyn DiscordActorBus>,
}

impl DiscordHost {
    /// Start a live `Registry::keyed` host executing [`Profile::step`] per [`DiscordSessionKey`].
    pub fn new<S: DiscordSender>(sender: Arc<S>) -> Result<Self, AdapterError> {
        let program = Bot::new(LiveDeps { sender }).plugin(DiscordProfilePlugin);
        let actors = Registry::keyed(program, Profile::default, |event: &DiscordEvent| {
            Some(event.key.clone())
        })
        .start()
        .map_err(|err| AdapterError::Dispatch(err.to_string()))?;
        Ok(Self {
            bus: Arc::new(actors),
        })
    }

    /// Open a Gateway adapter session attached to this live actor host.
    ///
    /// Dropping and recreating a [`GatewayConnection`] simulates a Discord Gateway
    /// reconnect while all live actors retain their state (`AC-A5.3`).
    pub fn connect_gateway(&self, session_tag: impl Into<String>) -> GatewayConnection {
        GatewayConnection {
            session_tag: session_tag.into(),
            bus: Arc::clone(&self.bus),
        }
    }

    /// Read the current committed [`Profile`] snapshot for `key` if active.
    pub async fn session(&self, key: &DiscordSessionKey) -> Option<Profile> {
        self.bus.session(key).await.ok().flatten()
    }

    /// Gracefully drain active turns and stop the actor registry.
    pub async fn shutdown(&self) -> Result<(), AdapterError> {
        if self.bus.shutdown(SHUTDOWN_DRAIN).await {
            Ok(())
        } else {
            Err(AdapterError::Shutdown(
                "actor registry did not finish draining before deadline".into(),
            ))
        }
    }
}

/// Ephemeral Gateway connection handle referencing a live [`DiscordHost`] (`AC-A5.3`).
#[derive(Clone)]
pub struct GatewayConnection {
    session_tag: String,
    bus: Arc<dyn DiscordActorBus>,
}

impl GatewayConnection {
    /// Diagnostic label for this Gateway connection instance.
    pub fn session_tag(&self) -> &str {
        &self.session_tag
    }

    /// Dispatch one mapped [`DiscordEvent`] through the live keyed actor registry.
    pub async fn dispatch(&self, event: DiscordEvent) -> Result<Outcome, AdapterError> {
        let ticket = self
            .bus
            .try_dispatch(event)
            .map_err(|rejected| AdapterError::Rejected(rejected.reason))?;
        match ticket.await {
            Ok(outcome) => Ok(outcome),
            Err(TurnError::Handler(err)) => Err(AdapterError::Send(err)),
            Err(other) => Err(AdapterError::Dispatch(other.to_string())),
        }
    }
}

/// Versioned durable representation of [`Profile`] (contains zero sockets or credentials).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StoredProfileV1 {
    schema_version: u32,
    state: StoredProfileState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
enum StoredProfileState {
    Idle,
    Name,
    Confirm { name: String },
    Saved { name: String },
}

impl From<&Profile> for StoredProfileV1 {
    fn from(profile: &Profile) -> Self {
        let state = match profile {
            Profile::Idle => StoredProfileState::Idle,
            Profile::Name => StoredProfileState::Name,
            Profile::Confirm { name } => StoredProfileState::Confirm { name: name.clone() },
            Profile::Saved { name } => StoredProfileState::Saved { name: name.clone() },
        };
        Self {
            schema_version: PROFILE_SCHEMA_VERSION,
            state,
        }
    }
}

impl TryFrom<StoredProfileV1> for Profile {
    type Error = AdapterError;

    fn try_from(value: StoredProfileV1) -> Result<Self, Self::Error> {
        if value.schema_version != PROFILE_SCHEMA_VERSION {
            return Err(AdapterError::Snapshot(format!(
                "unsupported schema_version {}",
                value.schema_version
            )));
        }
        Ok(match value.state {
            StoredProfileState::Idle => Self::Idle,
            StoredProfileState::Name => Self::Name,
            StoredProfileState::Confirm { name } => Self::Confirm { name },
            StoredProfileState::Saved { name } => Self::Saved { name },
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CanonicalDiscordPayload {
    scene_input: String,
    reply_target: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedCommandReply {
    reply: Option<String>,
    outcome: String,
}

/// Orthogonal outbound delivery status reported independently of command commitment (`AC-A5.4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryReport {
    /// Scene did not emit a reply for this input.
    NoReply,
    /// Outbox effect was delivered and acknowledged by Discord.
    Delivered(DurableEffectId),
    /// Remote send response was lost; effect is persisted as `Unknown` and blocks auto-resends.
    Unknown(DurableEffectId),
    /// Delivery is paused behind an earlier unresolved `Unknown` effect.
    BlockedByUnknown(DurableEffectId),
    /// Retryable Discord failure recorded with bounded backoff.
    RetryScheduled(DurableEffectId),
    /// Permanent Discord error recorded as `Failed`.
    Failed(DurableEffectId),
}

/// Result of handling a [`DiscordEvent`] through [`DurableDiscordAdapter`] (`AC-A5.4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DurableCommandOutcome {
    /// Fresh command committed atomically to SQLite alongside its outbox effect.
    Executed {
        /// Assigned per-key inbox sequence number.
        seq: u64,
        /// Reply text produced by `Profile::step` (if matched).
        reply: Option<String>,
        /// Independent outbound delivery outcome for the queued Discord send.
        delivery: DeliveryReport,
    },
    /// Original `event_id` was replayed after reconnect or restart; returns the recorded outcome
    /// without executing a second scene turn.
    Replayed {
        /// Original per-key inbox sequence number.
        seq: u64,
        /// Recorded receipt status (`Committed` / `Accepted` / `Rejected`).
        status: AckStatus,
        /// Recorded reply text from the original turn.
        reply: Option<String>,
    },
}

/// Durable SQLite-backed Discord adapter (`S7`/`MSG2`, `AC-A5.4`).
///
/// Separates durable command receipts from outbound Discord delivery effects so
/// replaying an original event after reconnect returns the recorded command outcome,
/// while a lost response after a remote Discord send remains independently visible
/// as [`EffectStatus::Unknown`] without auto-resending duplicates.
#[derive(Clone)]
pub struct DurableDiscordAdapter<S> {
    host: SqliteDurableHost,
    sender: Arc<S>,
    owner_id: String,
    owner_epoch: u64,
    claimed_addresses: Arc<Mutex<BTreeSet<String>>>,
}

impl<S: DiscordSender> DurableDiscordAdapter<S> {
    /// Create a durable adapter pinned to `owner_id` and fencing `owner_epoch`.
    pub fn new(
        host: SqliteDurableHost,
        sender: Arc<S>,
        owner_id: impl Into<String>,
        owner_epoch: u64,
    ) -> Self {
        Self {
            host,
            sender,
            owner_id: owner_id.into(),
            owner_epoch,
            claimed_addresses: Arc::new(Mutex::new(BTreeSet::new())),
        }
    }

    fn ensure_owner(&self, address: &str) -> Result<(), AdapterError> {
        let already = self
            .claimed_addresses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(address);
        if already {
            return Ok(());
        }
        self.host
            .claim_owner(address, &self.owner_id, self.owner_epoch)?;
        self.claimed_addresses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(address.to_owned());
        Ok(())
    }

    /// Read the currently committed durable [`Profile`] for `key`.
    pub fn profile(&self, key: &DiscordSessionKey) -> Result<Profile, AdapterError> {
        let address = key.durable_address();
        let Some(actor) = self.host.actor(&address)? else {
            return Ok(Profile::Idle);
        };
        if actor.snapshot.is_empty() {
            return Ok(Profile::Idle);
        }
        let stored: StoredProfileV1 = serde_json::from_slice(&actor.snapshot)
            .map_err(|err| AdapterError::Snapshot(err.to_string()))?;
        Profile::try_from(stored)
    }

    /// Admits, commits, and attempts to deliver one [`DiscordEvent`] (`AC-A5.4`).
    pub async fn handle_event(
        &self,
        event: &DiscordEvent,
    ) -> Result<DurableCommandOutcome, AdapterError> {
        let address = event.key.durable_address();
        self.ensure_owner(&address)?;

        let canonical = CanonicalDiscordPayload {
            scene_input: event.scene_input.clone(),
            reply_target: event.reply_target.destination_label(),
        };
        let payload = serde_json::to_vec(&canonical)
            .map_err(|err| AdapterError::Snapshot(err.to_string()))?;
        let receipt_key = format!("{address}:{}", event.event_id);

        let admitted = self.host.admit(&AdmitRequest {
            address: address.clone(),
            receipt_key,
            codec: "discord-event-v1".to_owned(),
            payload,
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: DURABLE_INBOX_CAPACITY,
        })?;

        let seq = match admitted {
            AdmitOutcome::Duplicate {
                seq,
                status,
                cached_outcome,
            } => {
                let reply = cached_outcome
                    .as_deref()
                    .and_then(|bytes| serde_json::from_slice::<CachedCommandReply>(bytes).ok())
                    .and_then(|cached| cached.reply);
                return Ok(DurableCommandOutcome::Replayed { seq, status, reply });
            }
            AdmitOutcome::Accepted { seq, .. } => seq,
        };

        let actor = self
            .host
            .actor(&address)?
            .ok_or_else(|| AdapterError::Durable("actor missing after claim_owner".into()))?;
        let current = if actor.snapshot.is_empty() {
            Profile::Idle
        } else {
            let stored: StoredProfileV1 = serde_json::from_slice(&actor.snapshot)
                .map_err(|err| AdapterError::Snapshot(err.to_string()))?;
            Profile::try_from(stored)?
        };

        let (next_profile, reply_text, outcome_label) = match current.step(event.scene_input.trim())
        {
            Transition::Go(next, text) => (next, Some(text), "changed"),
            Transition::Stay(text) => (current, Some(text), "handled"),
            Transition::Pass => (current, None, "unmatched"),
        };

        let effects = build_outbox_effects(event, &next_profile, reply_text.as_deref())?;

        let next_snapshot = serde_json::to_vec(&StoredProfileV1::from(&next_profile))
            .map_err(|err| AdapterError::Snapshot(err.to_string()))?;
        let cached_reply = serde_json::to_vec(&CachedCommandReply {
            reply: reply_text.clone(),
            outcome: outcome_label.to_owned(),
        })
        .map_err(|err| AdapterError::Snapshot(err.to_string()))?;

        self.host.complete_turn(TurnCommit {
            address: address.clone(),
            expected_seq: seq,
            expected_revision: actor.revision,
            owner_id: self.owner_id.clone(),
            owner_epoch: self.owner_epoch,
            kind: TurnCommitKind::Commit {
                schema_version: PROFILE_SCHEMA_VERSION,
                next_snapshot,
                cached_reply: Some(cached_reply),
                operation_key: None,
                facts: Vec::new(),
                effects,
            },
            receipt_ttl: Some(RECEIPT_TTL),
        })?;

        let delivery = if reply_text.is_some() {
            self.deliver_next_effect(&address).await?
        } else {
            DeliveryReport::NoReply
        };

        Ok(DurableCommandOutcome::Executed {
            seq,
            reply: reply_text,
            delivery,
        })
    }

    /// Attempt to claim and deliver the head pending outbox effect for `key`.
    pub async fn deliver_pending(
        &self,
        key: &DiscordSessionKey,
    ) -> Result<DeliveryReport, AdapterError> {
        let address = key.durable_address();
        self.ensure_owner(&address)?;
        self.deliver_next_effect(&address).await
    }

    async fn deliver_next_effect(&self, address: &str) -> Result<DeliveryReport, AdapterError> {
        let record = match self
            .host
            .claim_next_effect(address, &self.owner_id, self.owner_epoch)
        {
            Ok(Some(rec)) => rec,
            Ok(None) => return Ok(DeliveryReport::NoReply),
            Err(DurableError::BlockedByUnknown(id)) => {
                return Ok(DeliveryReport::BlockedByUnknown(id));
            }
            Err(other) => return Err(other.into()),
        };

        let outbound: OutboundReply = serde_json::from_slice(&record.payload)
            .map_err(|err| AdapterError::Snapshot(err.to_string()))?;

        match self.sender.send(&outbound).await {
            Ok(()) => {
                self.host
                    .mark_effect_delivered(&record.id, &self.owner_id, self.owner_epoch)?;
                Ok(DeliveryReport::Delivered(record.id))
            }
            Err(SendError::ResponseLost(cause)) => {
                self.host.mark_effect_unknown(
                    &record.id,
                    &self.owner_id,
                    self.owner_epoch,
                    &cause,
                )?;
                Ok(DeliveryReport::Unknown(record.id))
            }
            Err(SendError::Retryable(cause)) => {
                let status = self.host.mark_effect_retry_or_fail(
                    &record.id,
                    &self.owner_id,
                    self.owner_epoch,
                    &cause,
                    Some(RETRY_BACKOFF),
                    MAX_DELIVERY_ATTEMPTS,
                )?;
                if status == EffectStatus::Failed {
                    Ok(DeliveryReport::Failed(record.id))
                } else {
                    Ok(DeliveryReport::RetryScheduled(record.id))
                }
            }
            Err(SendError::Permanent(cause)) => {
                self.host.mark_effect_retry_or_fail(
                    &record.id,
                    &self.owner_id,
                    self.owner_epoch,
                    &cause,
                    None,
                    1,
                )?;
                Ok(DeliveryReport::Failed(record.id))
            }
        }
    }

    /// Inspect all persisted outbox records for `key` (including `Unknown` sends).
    pub fn outbox_for(&self, key: &DiscordSessionKey) -> Result<Vec<OutboxRecord>, AdapterError> {
        Ok(self.host.outbox_for(&key.durable_address())?)
    }

    /// Explicitly reconcile an `Unknown` effect after checking remote Discord state (`AC-A5.4`).
    pub fn reconcile_unknown(
        &self,
        id: &DurableEffectId,
        action: ReconcileAction,
        authorized: bool,
    ) -> Result<EffectStatus, AdapterError> {
        Ok(self.host.reconcile_unknown(id, action, authorized)?)
    }
}

fn build_outbox_effects(
    event: &DiscordEvent,
    next_profile: &Profile,
    reply_text: Option<&str>,
) -> Result<Vec<OutboxSpec>, AdapterError> {
    let Some(text) = reply_text else {
        return Ok(Vec::new());
    };
    let buttons = match next_profile {
        Profile::Confirm { .. } => ReplyButtons::ConfirmYesNo,
        Profile::Idle | Profile::Name | Profile::Saved { .. } => ReplyButtons::None,
    };
    let outbound = OutboundReply {
        target: event.reply_target.clone(),
        text: text.to_owned(),
        buttons,
    };
    let effect_bytes =
        serde_json::to_vec(&outbound).map_err(|err| AdapterError::Snapshot(err.to_string()))?;
    // Discord sends do not deduplicate arbitrarily by our effect ID, so `idempotent: false`
    // ensures an uncertain send stays `Unknown` instead of auto-duplicating messages (`AC-A5.4`).
    Ok(vec![OutboxSpec {
        target: event.reply_target.destination_label(),
        payload: effect_bytes,
        idempotent: false,
    }])
}
