//! Optional SQLite durable adapter behind `--features durable`.
//!
//! Persists versioned [`Profile`] snapshots, idempotent command receipts keyed by
//! Discord event ID, and non-idempotent outbound Discord send effects in
//! [`SqliteDurableHost`], keeping command commitment orthogonal to remote delivery.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_core::messaging::{AckStatus, DeliveryPolicy};
use relega_core::scene::Transition;
use relega_sqlite::SqliteDurableHost;
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableEffectId, DurableError, EffectStatus, OutboxRecord,
    OutboxSpec, ReconcileAction, TurnCommit, TurnCommitKind,
};
use serde::{Deserialize, Serialize};

use crate::adapter::AdapterError;
use crate::events::{DiscordEvent, OutboundReply, ReplyButtons};
use crate::key::DiscordSessionKey;
use crate::profile::Profile;
use crate::sender::{DiscordSender, SendError};

/// Snapshot schema version persisted to SQLite in durable mode.
///
/// Only pure [`Profile`] domain state is serialized; sockets, tokens, and
/// Gateway handles never touch disk.
pub const PROFILE_SCHEMA_VERSION: u32 = 1;

const RECEIPT_TTL: Duration = Duration::from_secs(3600);
const RETRY_BACKOFF: Duration = Duration::from_secs(2);
const MAX_DELIVERY_ATTEMPTS: u32 = 3;
const DURABLE_INBOX_CAPACITY: usize = 64;

impl From<DurableError> for AdapterError {
    fn from(err: DurableError) -> Self {
        match err {
            DurableError::Conflict => Self::Conflict,
            other => Self::Durable(other.to_string()),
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

/// Orthogonal outbound delivery status reported independently of command commitment.
///
/// A command may be durably committed while its outbound Discord reply is still
/// pending, retry-scheduled, failed, or [`DeliveryReport::Unknown`].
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

/// Result of handling a [`DiscordEvent`] through [`DurableDiscordAdapter`].
///
/// Distinguishes a freshly committed turn from an idempotent replay of an
/// already-admitted `event_id`.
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

/// Durable SQLite-backed Discord adapter powered by [`SqliteDurableHost`].
///
/// Separates durable command receipts from outbound Discord delivery effects so
/// replaying an original event after reconnect or restart returns the recorded
/// command outcome without running a second turn, while a lost HTTP response
/// after a remote Discord send remains independently visible as
/// [`EffectStatus::Unknown`] and blocks automatic duplicate sends until
/// explicit authorized reconciliation.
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

    /// Admits, commits, and attempts to deliver one [`DiscordEvent`].
    ///
    /// Replaying the same `event_id` with identical payload returns
    /// [`DurableCommandOutcome::Replayed`] without executing a second scene turn
    /// or queuing a duplicate outbox send. Replaying the same `event_id` with a
    /// different input or destination returns [`AdapterError::Conflict`].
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

    /// Explicitly reconcile an [`EffectStatus::Unknown`] effect after verifying remote Discord state.
    ///
    /// Fails unless `authorized` is `true`, ensuring automated retries cannot clear
    /// ambiguous delivery state without operator confirmation.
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
    // keeps an uncertain send in `EffectStatus::Unknown` instead of auto-duplicating messages.
    Ok(vec![OutboxSpec {
        target: event.reply_target.destination_label(),
        payload: effect_bytes,
        idempotent: false,
    }])
}
