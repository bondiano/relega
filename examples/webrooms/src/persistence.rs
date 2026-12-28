//! Durable persistence (`MemoryDurableHost` or SQLite WAL `SqliteDurableHost`)
//! and live cluster gateway adapter (`ClusterNode`) for `examples/webrooms`.
//!
//! Only versioned pure domain snapshots (`SNAPSHOT_SCHEMA_VERSION = 1`),
//! idempotent command receipts, and committed event streams are ever persisted —
//! zero socket descriptors or live task handles touch disk.

use std::collections::{BTreeSet, VecDeque};
use std::path::Path;
use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use relega_cluster::{ChatKey, Command, Outcome, Owner, Rejection};
use relega_cluster_net::{ClusterError, ClusterNode};
use relega_core::messaging::{AckStatus, DeliveryPolicy};
use relega_core::scene::Transition;
use relega_room::Profile;
use relega_room::group::{GroupRoom, PrivateDialog, RoomEvent};
#[cfg(feature = "durable")]
use relega_sqlite::SqliteDurableHost;
#[cfg(test)]
use relega_storage::StreamCheckpoint;
use relega_storage::{
    AdmitOutcome, AdmitRequest, BackendErrorKind, DurableActor, DurableError, FactSpec,
    MemoryDurableHost, StorageError, SubscriptionPoll, TurnCommit, TurnCommitKind,
};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::protocol::{CommittedReply, WireGap, WireRoomEvent};

/// Snapshot schema version persisted in durable storage (pure domain state only; zero sockets).
pub(crate) const SNAPSHOT_SCHEMA_VERSION: u32 = 1;

const RECEIPT_TTL: Duration = Duration::from_secs(3600);
const CLUSTER_DEADLINE: Duration = Duration::from_secs(3);
const CLUSTER_PRIVATE_NS: u64 = 200;

/// Serializable pure domain snapshot of [`GroupRoom`] (contains zero socket handles).
#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredRoomV1 {
    schema_version: u32,
    owner: String,
    members: Vec<String>,
    bots: Vec<String>,
    visitors: u32,
    seq: u64,
    history_limit: usize,
    history: Vec<WireRoomEvent>,
    replied_seqs: Vec<u64>,
}

/// Serializable pure domain snapshot of [`Profile`] inside [`PrivateDialog`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
enum StoredProfileV1 {
    Idle,
    Name,
    Confirm { name: String },
    Saved { name: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredPrivateV1 {
    schema_version: u32,
    profile: StoredProfileV1,
    last_seq: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredPrivateReplyV1 {
    user_text: String,
    reply_text: String,
    prompt: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct StoredDirectoryV1 {
    rooms: Vec<String>,
}

/// Outcome of admitting a durable private or room command by caller-assigned `command_id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DurableCommandAdmission {
    /// Freshly admitted on disk at `seq`; caller should execute the turn once.
    Fresh { seq: u64 },
    /// Duplicate of an already-admitted turn still executing; caller joins the pending turn.
    Pending { seq: u64 },
    /// Duplicate of an already-committed turn; caller receives the saved reply without rerunning.
    Committed { seq: u64, reply: Option<String> },
    /// Same `command_id` submitted with mutated payload bytes.
    Conflict,
}

/// Replay plan computed atomically inside the room actor before live subscription.
#[derive(Clone, Debug)]
pub(crate) enum StreamReplayPlan {
    /// No prior cursor requested; start live delivery from `current_cursor`.
    LiveOnly { current_cursor: u64 },
    /// Replay these ordered `(stream_pos, WireRoomEvent)` items before switching to live.
    Replay {
        events: Vec<(u64, WireRoomEvent)>,
        current_cursor: u64,
    },
    /// Requested cursor fell behind the compacted retention window; caller must resync from snapshot.
    Gap { gap: WireGap, current_cursor: u64 },
}

/// Selectable durable host backend: pure-Rust in-memory by default, or SQLite WAL
/// (`SqliteDurableHost`) when built with `--features durable`.
enum HostBackend {
    Memory(MemoryDurableHost),
    #[cfg(feature = "durable")]
    Sqlite(SqliteDurableHost),
}

impl HostBackend {
    fn open(db_path: Option<&Path>) -> Result<Self, DurableError> {
        match db_path {
            None => Ok(Self::Memory(MemoryDurableHost::default())),
            #[cfg(feature = "durable")]
            Some(path) => Ok(Self::Sqlite(SqliteDurableHost::open(path)?)),
            #[cfg(not(feature = "durable"))]
            Some(_) => Err(DurableError::Storage(StorageError::Backend {
                kind: BackendErrorKind::Unavailable,
                detail:
                    "rebuild relega-webrooms with `--features durable` to enable SQLite persistence"
                        .into(),
            })),
        }
    }

    fn actor(&self, address: &str) -> Result<Option<DurableActor>, DurableError> {
        match self {
            Self::Memory(host) => Ok(host.actor(address)),
            #[cfg(feature = "durable")]
            Self::Sqlite(host) => host.actor(address),
        }
    }

    fn claim_owner(
        &self,
        address: &str,
        owner_id: &str,
        epoch: u64,
    ) -> Result<DurableActor, DurableError> {
        match self {
            Self::Memory(host) => {
                host.claim_owner(address, owner_id, epoch)?;
                host.actor(address).ok_or(DurableError::NotFound)
            }
            #[cfg(feature = "durable")]
            Self::Sqlite(host) => host.claim_owner(address, owner_id, epoch),
        }
    }

    fn admit(&self, req: &AdmitRequest) -> Result<AdmitOutcome, DurableError> {
        match self {
            Self::Memory(host) => host.admit(req),
            #[cfg(feature = "durable")]
            Self::Sqlite(host) => host.admit(req),
        }
    }

    fn complete_turn(&self, commit: TurnCommit) -> Result<AckStatus, DurableError> {
        match self {
            Self::Memory(host) => host.complete_turn(commit),
            #[cfg(feature = "durable")]
            Self::Sqlite(host) => host.complete_turn(commit),
        }
    }

    fn register_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        max_in_flight: usize,
    ) -> Result<u64, DurableError> {
        match self {
            Self::Memory(host) => {
                host.register_subscription(sub_id, stream_id, max_in_flight);
                Ok(0)
            }
            #[cfg(feature = "durable")]
            Self::Sqlite(host) => host.register_subscription(sub_id, stream_id, max_in_flight),
        }
    }

    fn resync_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        cursor: u64,
    ) -> Result<(), DurableError> {
        match self {
            Self::Memory(host) => host.resync_subscription(sub_id, stream_id, cursor),
            #[cfg(feature = "durable")]
            Self::Sqlite(host) => host.resync_subscription(sub_id, stream_id, cursor),
        }
    }

    fn read_stream_after(
        &self,
        stream_id: &str,
        after_pos: u64,
        limit: usize,
    ) -> Result<SubscriptionPoll, DurableError> {
        match self {
            Self::Memory(host) => host.read_stream_after(stream_id, after_pos, limit),
            #[cfg(feature = "durable")]
            Self::Sqlite(host) => host.read_stream_after(stream_id, after_pos, limit),
        }
    }

    fn ack_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        cursor: u64,
    ) -> Result<u64, DurableError> {
        match self {
            Self::Memory(host) => host.ack_subscription(sub_id, stream_id, cursor),
            #[cfg(feature = "durable")]
            Self::Sqlite(host) => host.ack_subscription(sub_id, stream_id, cursor),
        }
    }

    #[cfg(test)]
    fn compact_stream(
        &self,
        stream_id: &str,
        retain_from_pos: u64,
        checkpoint: &StreamCheckpoint,
    ) -> Result<(), DurableError> {
        match self {
            Self::Memory(host) => {
                host.compact_stream(stream_id, retain_from_pos, checkpoint.clone());
                Ok(())
            }
            #[cfg(feature = "durable")]
            Self::Sqlite(host) => host.compact_stream(stream_id, retain_from_pos, checkpoint),
        }
    }
}

/// Unified durability layer backing `RoomService` snapshots, command receipts, and stream replay.
pub(crate) struct DurableStore {
    host: Arc<HostBackend>,
    worker_id: String,
    seq_gen: AtomicU64,
    /// Deterministic test hook: pauses private turn execution right AFTER durable admission.
    pause_private_after_admit: AtomicBool,
    admitted_once: AtomicBool,
    admitted_notify: Notify,
    resume_notify: Notify,
}

impl DurableStore {
    pub(crate) fn open(db_path: Option<&Path>) -> Result<Arc<Self>, DurableError> {
        let host = HostBackend::open(db_path)?;
        Ok(Arc::new(Self {
            host: Arc::new(host),
            worker_id: format!("webrooms-{}", process::id()),
            seq_gen: AtomicU64::new(1),
            pause_private_after_admit: AtomicBool::new(false),
            admitted_once: AtomicBool::new(false),
            admitted_notify: Notify::new(),
            resume_notify: Notify::new(),
        }))
    }

    pub(crate) fn next_auto_command_id(&self, prefix: &str) -> String {
        let n = self.seq_gen.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}-{n}")
    }

    #[cfg(test)]
    pub(crate) fn set_pause_private_after_admit(&self, paused: bool) {
        if paused {
            self.admitted_once.store(false, Ordering::SeqCst);
        }
        self.pause_private_after_admit
            .store(paused, Ordering::SeqCst);
        if !paused {
            self.resume_notify.notify_waiters();
        }
    }

    #[cfg(test)]
    pub(crate) async fn wait_private_admitted(&self) {
        loop {
            let notified = self.admitted_notify.notified();
            if self.admitted_once.load(Ordering::SeqCst) {
                return;
            }
            notified.await;
        }
    }

    pub(crate) async fn maybe_pause_after_admit(&self) {
        if self.pause_private_after_admit.load(Ordering::SeqCst) {
            self.admitted_once.store(true, Ordering::SeqCst);
            self.admitted_notify.notify_waiters();
            while self.pause_private_after_admit.load(Ordering::SeqCst) {
                let notified = self.resume_notify.notified();
                if !self.pause_private_after_admit.load(Ordering::SeqCst) {
                    break;
                }
                notified.await;
            }
        }
    }

    fn claim_fresh_epoch(&self, address: &str) -> Result<(u64, u64), DurableError> {
        let existing = self.host.actor(address)?;
        let next_epoch = existing.as_ref().map_or(1, |a| a.owner_epoch + 1);
        let state = self
            .host
            .claim_owner(address, &self.worker_id, next_epoch)?;
        Ok((state.owner_epoch, state.revision))
    }

    /// Load the persisted list of known room IDs across restarts.
    pub(crate) fn load_room_ids(&self) -> Result<Vec<String>, DurableError> {
        let Some(actor) = self.host.actor("meta:rooms")? else {
            return Ok(Vec::new());
        };
        if actor.snapshot.is_empty() {
            return Ok(Vec::new());
        }
        let dir: StoredDirectoryV1 = serde_json::from_slice(&actor.snapshot).map_err(codec_err)?;
        Ok(dir.rooms)
    }

    /// Persist a newly created room ID in the durable directory.
    pub(crate) fn register_room_id(&self, room_id: &str) -> Result<(), DurableError> {
        let mut rooms = self.load_room_ids()?;
        if rooms.iter().any(|r| r == room_id) {
            return Ok(());
        }
        rooms.push(room_id.to_owned());
        let snap = serde_json::to_vec(&StoredDirectoryV1 { rooms }).map_err(codec_err)?;
        let (epoch, rev) = self.claim_fresh_epoch("meta:rooms")?;
        let key = format!(
            "meta:add:{room_id}:{}",
            self.seq_gen.fetch_add(1, Ordering::Relaxed)
        );
        let AdmitOutcome::Accepted { seq, .. } = self.host.admit(&AdmitRequest {
            address: "meta:rooms".into(),
            receipt_key: key,
            codec: "json/v1".into(),
            payload: room_id.as_bytes().to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 1024,
        })?
        else {
            return Ok(());
        };
        let _ = self.host.complete_turn(TurnCommit {
            address: "meta:rooms".into(),
            expected_seq: seq,
            expected_revision: rev,
            owner_id: self.worker_id.clone(),
            owner_epoch: epoch,
            kind: TurnCommitKind::Commit {
                schema_version: SNAPSHOT_SCHEMA_VERSION,
                next_snapshot: snap,
                cached_reply: None,
                operation_key: None,
                facts: vec![],
                effects: vec![],
            },
            receipt_ttl: Some(RECEIPT_TTL),
        })?;
        Ok(())
    }

    /// Load a persisted [`GroupRoom`] snapshot from SQLite if it exists.
    pub(crate) fn load_room(&self, room_id: &str) -> Result<Option<GroupRoom>, DurableError> {
        let addr = room_address(room_id);
        let Some(actor) = self.host.actor(&addr)? else {
            return Ok(None);
        };
        if actor.snapshot.is_empty() {
            return Ok(None);
        }
        let stored: StoredRoomV1 = serde_json::from_slice(&actor.snapshot).map_err(codec_err)?;
        let members: BTreeSet<String> = stored.members.into_iter().collect();
        let bots: BTreeSet<String> = stored.bots.into_iter().collect();
        let history: VecDeque<RoomEvent> = stored
            .history
            .iter()
            .map(WireRoomEvent::to_domain)
            .collect();
        let replied_seqs: VecDeque<u64> = stored.replied_seqs.into();
        Ok(Some(GroupRoom::from_restored(
            stored.owner,
            members,
            bots,
            stored.visitors,
            stored.seq,
            stored.history_limit,
            history,
            replied_seqs,
        )))
    }

    /// Persist initial or updated [`GroupRoom`] snapshot and optional committed [`RoomEvent`]
    /// into the room's resumable event stream atomically.
    pub(crate) fn persist_room_transition(
        &self,
        room_id: &str,
        command_id: &str,
        payload: &[u8],
        next_room: &GroupRoom,
        event: Option<&RoomEvent>,
    ) -> Result<(u64, u64), DurableError> {
        let addr = room_address(room_id);
        let (epoch, rev) = self.claim_fresh_epoch(&addr)?;
        let seq = match self.host.admit(&AdmitRequest {
            address: addr.clone(),
            receipt_key: format!("room:{room_id}:{command_id}"),
            codec: "webrooms/v2".into(),
            payload: payload.to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 2048,
        })? {
            AdmitOutcome::Accepted { seq, .. } => seq,
            AdmitOutcome::Duplicate { seq, .. } => {
                return Ok((seq, self.latest_room_cursor(room_id)?));
            }
        };
        let snap = encode_room_snapshot(next_room)?;
        let facts = match event {
            Some(ev) => {
                let wire = WireRoomEvent::from(ev);
                let fact_bytes = serde_json::to_vec(&wire).map_err(codec_err)?;
                vec![FactSpec {
                    stream_id: room_stream_id(room_id),
                    schema_version: SNAPSHOT_SCHEMA_VERSION,
                    payload: fact_bytes,
                }]
            }
            None => Vec::new(),
        };
        let _ = self.host.complete_turn(TurnCommit {
            address: addr,
            expected_seq: seq,
            expected_revision: rev,
            owner_id: self.worker_id.clone(),
            owner_epoch: epoch,
            kind: TurnCommitKind::Commit {
                schema_version: SNAPSHOT_SCHEMA_VERSION,
                next_snapshot: snap,
                cached_reply: None,
                operation_key: None,
                facts,
                effects: vec![],
            },
            receipt_ttl: Some(RECEIPT_TTL),
        })?;
        let cursor = self.latest_room_cursor(room_id)?;
        Ok((seq, cursor))
    }

    /// Admit a room message command by caller-assigned `command_id`, returning
    /// `Pending`, `Committed`, or `Conflict` on duplicate submissions.
    pub(crate) fn check_room_command_receipt(
        &self,
        room_id: &str,
        user: &str,
        command_id: &str,
        text: &str,
    ) -> Result<DurableCommandAdmission, DurableError> {
        let addr = room_address(room_id);
        let receipt_key = format!("room:{room_id}:user:{user}:cmd:{command_id}");
        let payload = format!("{user}:{text}").into_bytes();
        match self.host.admit(&AdmitRequest {
            address: addr,
            receipt_key,
            codec: "webrooms/room/v2".into(),
            payload,
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 2048,
        }) {
            Ok(AdmitOutcome::Accepted { seq, .. }) => Ok(DurableCommandAdmission::Fresh { seq }),
            Ok(AdmitOutcome::Duplicate {
                seq,
                status,
                cached_outcome,
            }) => match status {
                AckStatus::Accepted { .. } => Ok(DurableCommandAdmission::Pending { seq }),
                AckStatus::Committed { .. }
                | AckStatus::Rejected { .. }
                | AckStatus::Delivered
                | AckStatus::Unknown => Ok(DurableCommandAdmission::Committed {
                    seq,
                    reply: cached_outcome.and_then(|b| String::from_utf8(b).ok()),
                }),
            },
            Err(DurableError::Conflict) => Ok(DurableCommandAdmission::Conflict),
            Err(err) => Err(err),
        }
    }

    /// Complete a previously admitted room command turn atomically with snapshot + stream fact.
    pub(crate) fn complete_room_command(
        &self,
        room_id: &str,
        expected_seq: u64,
        next_room: &GroupRoom,
        event: &RoomEvent,
    ) -> Result<u64, DurableError> {
        let addr = room_address(room_id);
        let (epoch, rev) = self.claim_fresh_epoch(&addr)?;
        let snap = encode_room_snapshot(next_room)?;
        let wire = WireRoomEvent::from(event);
        let fact_bytes = serde_json::to_vec(&wire).map_err(codec_err)?;
        let _ = self.host.complete_turn(TurnCommit {
            address: addr,
            expected_seq,
            expected_revision: rev,
            owner_id: self.worker_id.clone(),
            owner_epoch: epoch,
            kind: TurnCommitKind::Commit {
                schema_version: SNAPSHOT_SCHEMA_VERSION,
                next_snapshot: snap,
                cached_reply: Some(format!("seq={}", event.seq).into_bytes()),
                operation_key: None,
                facts: vec![FactSpec {
                    stream_id: room_stream_id(room_id),
                    schema_version: SNAPSHOT_SCHEMA_VERSION,
                    payload: fact_bytes,
                }],
                effects: vec![],
            },
            receipt_ttl: Some(RECEIPT_TTL),
        })?;
        self.latest_room_cursor(room_id)
    }

    /// Load a persisted [`PrivateDialog`] snapshot for `(room_id, user)` across restarts.
    pub(crate) fn load_private(
        &self,
        room_id: &str,
        user: &str,
    ) -> Result<PrivateDialog, DurableError> {
        let addr = private_address(room_id, user);
        let Some(actor) = self.host.actor(&addr)? else {
            return Ok(PrivateDialog::default());
        };
        if actor.snapshot.is_empty() {
            return Ok(PrivateDialog::default());
        }
        let stored: StoredPrivateV1 = serde_json::from_slice(&actor.snapshot).map_err(codec_err)?;
        let profile = match stored.profile {
            StoredProfileV1::Idle => Profile::Idle,
            StoredProfileV1::Name => Profile::Name,
            StoredProfileV1::Confirm { name } => Profile::Confirm { name },
            StoredProfileV1::Saved { name } => Profile::Saved { name },
        };
        Ok(PrivateDialog::from_profile(profile))
    }

    /// Inspect raw persisted actor snapshot bytes (verifies zero socket descriptors on disk).
    #[cfg(all(test, feature = "durable"))]
    pub(crate) fn raw_private_snapshot_bytes(
        &self,
        room_id: &str,
        user: &str,
    ) -> Result<Option<Vec<u8>>, DurableError> {
        Ok(self
            .host
            .actor(&private_address(room_id, user))?
            .map(|a| a.snapshot))
    }

    /// Transaction 1: Durably admit a private dialog command by `command_id` before executing the turn.
    pub(crate) fn admit_private_command(
        &self,
        room_id: &str,
        user: &str,
        command_id: &str,
        text: &str,
    ) -> Result<DurableCommandAdmission, DurableError> {
        let addr = private_address(room_id, user);
        let receipt_key = format!("priv:{room_id}:{user}:cmd:{command_id}");
        match self.host.admit(&AdmitRequest {
            address: addr,
            receipt_key,
            codec: "webrooms/private/v2".into(),
            payload: text.as_bytes().to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 256,
        }) {
            Ok(AdmitOutcome::Accepted { seq, .. }) => Ok(DurableCommandAdmission::Fresh { seq }),
            Ok(AdmitOutcome::Duplicate {
                seq,
                status,
                cached_outcome,
            }) => match status {
                AckStatus::Accepted { .. } => Ok(DurableCommandAdmission::Pending { seq }),
                AckStatus::Committed { .. }
                | AckStatus::Rejected { .. }
                | AckStatus::Delivered
                | AckStatus::Unknown => {
                    let reply = cached_outcome.and_then(|bytes| {
                        serde_json::from_slice::<StoredPrivateReplyV1>(&bytes)
                            .ok()
                            .map(|r| r.reply_text)
                    });
                    Ok(DurableCommandAdmission::Committed { seq, reply })
                }
            },
            Err(DurableError::Conflict) => Ok(DurableCommandAdmission::Conflict),
            Err(err) => Err(err),
        }
    }

    /// Transaction 2: Atomically commit private dialog snapshot, cached reply receipt, and stream fact.
    pub(crate) fn complete_private_command(
        &self,
        room_id: &str,
        user: &str,
        expected_seq: u64,
        next_dialog: &PrivateDialog,
        user_text: &str,
        reply_text: &str,
    ) -> Result<(), DurableError> {
        let addr = private_address(room_id, user);
        let (epoch, rev) = self.claim_fresh_epoch(&addr)?;
        let stored_profile = match next_dialog.profile() {
            Profile::Idle => StoredProfileV1::Idle,
            Profile::Name => StoredProfileV1::Name,
            Profile::Confirm { name } => StoredProfileV1::Confirm { name: name.clone() },
            Profile::Saved { name } => StoredProfileV1::Saved { name: name.clone() },
        };
        let snap = serde_json::to_vec(&StoredPrivateV1 {
            schema_version: SNAPSHOT_SCHEMA_VERSION,
            profile: stored_profile,
            last_seq: expected_seq,
        })
        .map_err(codec_err)?;
        let reply_record = serde_json::to_vec(&StoredPrivateReplyV1 {
            user_text: user_text.to_owned(),
            reply_text: reply_text.to_owned(),
            prompt: next_dialog.prompt(),
        })
        .map_err(codec_err)?;

        let _ = self.host.complete_turn(TurnCommit {
            address: addr,
            expected_seq,
            expected_revision: rev,
            owner_id: self.worker_id.clone(),
            owner_epoch: epoch,
            kind: TurnCommitKind::Commit {
                schema_version: SNAPSHOT_SCHEMA_VERSION,
                next_snapshot: snap,
                cached_reply: Some(reply_record.clone()),
                operation_key: None,
                facts: vec![FactSpec {
                    stream_id: private_stream_id(room_id, user),
                    schema_version: SNAPSHOT_SCHEMA_VERSION,
                    payload: reply_record,
                }],
                effects: vec![],
            },
            receipt_ttl: Some(RECEIPT_TTL),
        })?;
        Ok(())
    }

    /// Compute the exact resumable stream replay or compaction-gap plan for an authorized subscriber.
    pub(crate) fn plan_room_replay(
        &self,
        sub_id: &str,
        room_id: &str,
        requested_cursor: Option<u64>,
    ) -> Result<StreamReplayPlan, DurableError> {
        let stream_id = room_stream_id(room_id);
        let current_cursor = self.latest_room_cursor(room_id)?;
        let _ = self.host.register_subscription(sub_id, &stream_id, 256)?;

        let Some(cursor) = requested_cursor else {
            return Ok(StreamReplayPlan::LiveOnly { current_cursor });
        };

        // Ensure subscription exists at requested cursor without advancing past client acks.
        self.host.resync_subscription(sub_id, &stream_id, cursor)?;
        match self.host.read_stream_after(&stream_id, cursor, 1024)? {
            SubscriptionPoll::Gap { report, .. } => Ok(StreamReplayPlan::Gap {
                gap: WireGap {
                    expected_next: report.expected_next,
                    earliest_available: report.earliest_available,
                    resync_required: true,
                },
                current_cursor,
            }),
            SubscriptionPoll::Events(batch) => {
                let mut all_events = Vec::with_capacity(batch.len());
                for item in batch {
                    let ev: WireRoomEvent =
                        serde_json::from_slice(&item.payload).map_err(codec_err)?;
                    all_events.push((item.position, ev));
                }
                Ok(StreamReplayPlan::Replay {
                    events: all_events,
                    current_cursor,
                })
            }
        }
    }

    /// Persist a contiguous client cursor acknowledgment for resumable replay.
    pub(crate) fn ack_room_cursor(
        &self,
        sub_id: &str,
        room_id: &str,
        cursor: u64,
    ) -> Result<u64, DurableError> {
        let stream_id = room_stream_id(room_id);
        let _ = self.host.register_subscription(sub_id, &stream_id, 256)?;
        self.host.ack_subscription(sub_id, &stream_id, cursor)
    }

    /// Compact room stream history strictly before `retain_from_pos` with a snapshot checkpoint.
    #[cfg(test)]
    pub(crate) fn compact_room_stream(
        &self,
        room_id: &str,
        retain_from_pos: u64,
        room: &GroupRoom,
    ) -> Result<(), DurableError> {
        let checkpoint = StreamCheckpoint {
            position: retain_from_pos.saturating_sub(1),
            schema_version: SNAPSHOT_SCHEMA_VERSION,
            snapshot: encode_room_snapshot(room)?,
        };
        self.host
            .compact_stream(&room_stream_id(room_id), retain_from_pos, &checkpoint)
    }

    /// Fetch committed room events starting at `from_seq` for disconnected clients.
    pub(crate) fn committed_room_events_from(
        &self,
        room_id: &str,
        from_seq: u64,
    ) -> Result<Vec<CommittedReply>, DurableError> {
        let stream_id = room_stream_id(room_id);
        let events = match self.host.read_stream_after(&stream_id, 0, 1024)? {
            SubscriptionPoll::Events(evs) => evs,
            SubscriptionPoll::Gap { report, .. } => {
                match self.host.read_stream_after(
                    &stream_id,
                    report.earliest_available.saturating_sub(1),
                    1024,
                )? {
                    SubscriptionPoll::Events(evs) => evs,
                    SubscriptionPoll::Gap { .. } => Vec::new(),
                }
            }
        };
        let mut out = Vec::new();
        for item in events {
            let ev: WireRoomEvent = serde_json::from_slice(&item.payload).map_err(codec_err)?;
            if ev.seq >= from_seq {
                let text = serde_json::to_string(&ev).unwrap_or_default();
                out.push(CommittedReply {
                    seq: ev.seq,
                    payloads: vec![text],
                });
            }
        }
        Ok(out)
    }

    /// Fetch committed private bot replies starting at `from_seq` for disconnected clients.
    pub(crate) fn committed_private_replies_from(
        &self,
        room_id: &str,
        user: &str,
        from_seq: u64,
    ) -> Result<Vec<CommittedReply>, DurableError> {
        let stream_id = private_stream_id(room_id, user);
        let SubscriptionPoll::Events(events) = self.host.read_stream_after(&stream_id, 0, 1024)?
        else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for item in events {
            if item.position >= from_seq {
                let rec: StoredPrivateReplyV1 =
                    serde_json::from_slice(&item.payload).map_err(codec_err)?;
                out.push(CommittedReply {
                    seq: item.position,
                    payloads: vec![rec.reply_text],
                });
            }
        }
        Ok(out)
    }

    pub(crate) fn latest_room_cursor(&self, room_id: &str) -> Result<u64, DurableError> {
        match self
            .host
            .read_stream_after(&room_stream_id(room_id), 0, 4096)?
        {
            SubscriptionPoll::Events(events) => Ok(events.last().map_or(0, |e| e.position)),
            SubscriptionPoll::Gap { report, .. } => Ok(report.latest_position),
        }
    }
}

/// Live 3-voter cluster-backed private dialog engine supporting planned ownership handoff
/// across independent WebSocket gateways.
#[derive(Clone)]
pub(crate) struct ClusterPrivateBackend {
    node: ClusterNode,
}

impl ClusterPrivateBackend {
    pub(crate) fn new(node: ClusterNode) -> Self {
        Self { node }
    }

    /// Deterministic replicated entity key for `(room_id, user)` independent of gateway or socket.
    pub(crate) fn chat_key(room_id: &str, user: &str) -> ChatKey {
        // Stable FNV-1a 64-bit hash into positive i64 entity ID.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in room_id.bytes().chain([0xff]).chain(user.bytes()) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        let id = i64::try_from(hash & 0x7FFF_FFFF_FFFF_FFFF)
            .unwrap_or(1)
            .max(1);
        ChatKey::entity(CLUSTER_PRIVATE_NS, id)
    }

    /// Stable numeric command ID mapping for replicated entity receipt deduplication.
    pub(crate) fn command_id_i64(command_id: &str) -> i64 {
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

    /// Admit a private command into the live 3-voter cluster under the entity receipt scope.
    pub(crate) async fn admit(
        &self,
        room_id: &str,
        user: &str,
        command_id: &str,
        text: &str,
    ) -> Result<Result<u64, Rejection>, ClusterError> {
        let key = Self::chat_key(room_id, user);
        let cmd_id = Self::command_id_i64(command_id);
        match self
            .node
            .propose(
                0,
                Command::enqueue(key, cmd_id, text.as_bytes().to_vec()),
                CLUSTER_DEADLINE,
            )
            .await?
        {
            Outcome::Admitted(seq) | Outcome::Duplicate(seq) => Ok(Ok(seq)),
            Outcome::Rejected(rej) => Ok(Err(rej)),
            _ => Err(ClusterError::Unknown),
        }
    }

    /// Claim ownership if unowned and execute all pending queued turns on this gateway's owner.
    pub(crate) async fn execute_pending_turns(
        &self,
        room_id: &str,
        user: &str,
    ) -> Result<Vec<(u64, String, String, String)>, ClusterError> {
        let key = Self::chat_key(room_id, user);
        let mut results = Vec::new();
        loop {
            let Some(view) = self
                .node
                .read_chat_quorum(0, key.clone(), CLUSTER_DEADLINE)
                .await?
            else {
                break;
            };
            if view.inbox.is_empty() {
                break;
            }
            let owner = match view.owner {
                Some((node, boot, epoch))
                    if node == self.node.worker().node && boot == self.node.worker().boot =>
                {
                    Owner {
                        worker: self.node.worker(),
                        epoch,
                    }
                }
                Some(_) => {
                    // Owned by another cluster node (e.g. during Drain/handoff): do not execute here!
                    break;
                }
                None => match self
                    .node
                    .propose(
                        0,
                        Command::Claim {
                            key: key.clone(),
                            worker: self.node.worker(),
                        },
                        CLUSTER_DEADLINE,
                    )
                    .await?
                {
                    Outcome::Owned(o) => o,
                    _ => break,
                },
            };
            let seq = view.done + 1;
            let current_dialog = decode_private_snapshot(&view.snapshot);
            let input_text = String::from_utf8(view.inbox[0].1.clone()).unwrap_or_default();
            let Outcome::Begun(ticket) = self
                .node
                .propose(
                    0,
                    Command::Begin {
                        key: key.clone(),
                        owner,
                        seq,
                    },
                    CLUSTER_DEADLINE,
                )
                .await?
            else {
                break;
            };
            let trimmed = input_text.trim();
            let (next_dialog, reply) = match current_dialog.step(trimmed) {
                Transition::Go(next, reply) => (next, reply),
                Transition::Stay(reply) => (current_dialog, reply),
                Transition::Pass => (
                    current_dialog,
                    String::from("Send /name to get started or /help for commands."),
                ),
            };
            let next_snap = encode_private_snapshot(&next_dialog, seq);
            let fin = self
                .node
                .propose(
                    0,
                    Command::Finish {
                        ticket,
                        snapshot: next_snap,
                        intents: vec![reply.as_bytes().to_vec()],
                    },
                    CLUSTER_DEADLINE,
                )
                .await?;
            if fin == Outcome::Finished {
                results.push((seq, trimmed.to_owned(), reply, next_dialog.prompt()));
            } else {
                break;
            }
        }
        Ok(results)
    }

    /// Read current quorum-committed prompt for `(room_id, user)`.
    pub(crate) async fn prompt(&self, room_id: &str, user: &str) -> String {
        let key = Self::chat_key(room_id, user);
        match self.node.read_chat_quorum(0, key, CLUSTER_DEADLINE).await {
            Ok(Some(view)) => decode_private_snapshot(&view.snapshot).prompt(),
            _ => PrivateDialog::default().prompt(),
        }
    }

    /// Read quorum-committed replies starting at `from_seq` for a disconnected browser.
    pub(crate) async fn committed_replies_from(
        &self,
        room_id: &str,
        user: &str,
        from_seq: u64,
    ) -> Result<Vec<CommittedReply>, ClusterError> {
        let key = Self::chat_key(room_id, user);
        let Some(view) = self.node.read_chat_quorum(0, key, CLUSTER_DEADLINE).await? else {
            return Ok(Vec::new());
        };
        Ok(view
            .committed
            .into_iter()
            .filter(|(seq, _)| *seq >= from_seq)
            .map(|(seq, payloads)| CommittedReply {
                seq,
                payloads: payloads
                    .into_iter()
                    .map(|b| String::from_utf8(b).unwrap_or_default())
                    .collect(),
            })
            .collect())
    }
}

fn room_address(room_id: &str) -> String {
    format!("room:{room_id}")
}

fn private_address(room_id: &str, user: &str) -> String {
    format!("priv:{room_id}:{user}")
}

fn room_stream_id(room_id: &str) -> String {
    format!("stream:room:{room_id}")
}

fn private_stream_id(room_id: &str, user: &str) -> String {
    format!("stream:priv:{room_id}:{user}")
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "used directly as a map_err callback"
)]
fn codec_err(err: serde_json::Error) -> DurableError {
    DurableError::Storage(StorageError::Backend {
        kind: BackendErrorKind::Corruption,
        detail: err.to_string(),
    })
}

fn encode_room_snapshot(room: &GroupRoom) -> Result<Vec<u8>, DurableError> {
    let stored = StoredRoomV1 {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        owner: room.owner().to_owned(),
        members: room.members().iter().cloned().collect(),
        bots: room.bots().iter().cloned().collect(),
        visitors: room.visitors(),
        seq: room.seq(),
        history_limit: room.history_limit(),
        history: room.history().iter().map(WireRoomEvent::from).collect(),
        replied_seqs: room.replied_seqs().iter().copied().collect(),
    };
    serde_json::to_vec(&stored).map_err(codec_err)
}

fn encode_private_snapshot(dialog: &PrivateDialog, seq: u64) -> Vec<u8> {
    let profile = match dialog.profile() {
        Profile::Idle => StoredProfileV1::Idle,
        Profile::Name => StoredProfileV1::Name,
        Profile::Confirm { name } => StoredProfileV1::Confirm { name: name.clone() },
        Profile::Saved { name } => StoredProfileV1::Saved { name: name.clone() },
    };
    serde_json::to_vec(&StoredPrivateV1 {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        profile,
        last_seq: seq,
    })
    .unwrap_or_default()
}

fn decode_private_snapshot(bytes: &[u8]) -> PrivateDialog {
    if bytes.is_empty() {
        return PrivateDialog::default();
    }
    let Ok(stored) = serde_json::from_slice::<StoredPrivateV1>(bytes) else {
        return PrivateDialog::default();
    };
    let profile = match stored.profile {
        StoredProfileV1::Idle => Profile::Idle,
        StoredProfileV1::Name => Profile::Name,
        StoredProfileV1::Confirm { name } => Profile::Confirm { name },
        StoredProfileV1::Saved { name } => Profile::Saved { name },
    };
    PrivateDialog::from_profile(profile)
}
