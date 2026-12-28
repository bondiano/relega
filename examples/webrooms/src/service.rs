//! Room service orchestrating durable room actors, private dialog actors (local or
//! live 3-voter cluster via `DynEntityExecutor`), pluggable bot participants,
//! ephemeral typing/presence actors (`#[actor]` + `SignalQueue`), `TopicHub`,
//! and unified `ActorSystem` health/inspection/shutdown.

use std::error::Error;
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use relega_axum::ws::InitialFrames;
use relega_cluster_net::{ClusterAggregate, ClusterNode};
use relega_room::group::{
    Author, DEFAULT_HISTORY_LIMIT, EventKind, GroupCommand, GroupFact, GroupRefusal, GroupRoom,
    PrivateCommand, PrivateDialog, PrivateFact, RoomEvent,
};
#[cfg(feature = "durable")]
use relega_sqlite::SqliteDurableHost;
#[cfg(not(feature = "durable"))]
use relega_storage::{BackendErrorKind, StorageError};
use relega_storage::{
    DurableError, DynDurableHost, DynEntityExecutor, EntityExecutor, MemoryDurableHost,
    SubmitOutcome,
};
use relega_tokio::{
    ActorSystem, CloseReason, DurableActors, DurableActorsConfig, StreamReplayPlan, TopicHub,
    TopicSubscriber,
};

use crate::auth::AuthStore;
use crate::bots::{RoomParticipant, default_participants};
use crate::presence::{PresenceActorRef, start_presence_actors};
use crate::protocol::{
    CommittedReply, PrivateRole, RoomSummary, Scope, ServerFrame, SignalKind, WireGap,
    WireReceiptStatus,
};

pub(crate) const CLUSTER_PRIVATE_NS: u64 = 200;

/// Optional async lifecycle hook injected via [`Config::after_private_admit`] (DI/IoC),
/// invoked strictly after durable Tx1 admission of a private dialog command.
pub(crate) type AfterAdmitHook =
    Arc<dyn Fn(&str, u64) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// Runtime configuration for [`RoomService`] and the WebSocket server.
#[derive(Clone)]
pub(crate) struct Config {
    pub(crate) outgoing_queue_capacity: usize,
    pub(crate) write_timeout: Duration,
    pub(crate) history_limit: usize,
    pub(crate) room_mailbox_capacity: usize,
    pub(crate) max_in_flight: usize,
    pub(crate) shutdown_grace: Duration,
    /// Optional inactivity timeout auto-cancelling unfinished private `/name` dialogs.
    pub(crate) private_inactivity_timeout: Option<Duration>,
    /// Optional SQLite database file path enabling restart-safe snapshots, receipts, and replay.
    pub(crate) db_path: Option<PathBuf>,
    /// Optional live cluster node routing private dialogs across multi-gateway handoff.
    pub(crate) cluster_node: Option<ClusterNode>,
    /// Optional post-admission hook injected for local durable private dialog executors.
    pub(crate) after_private_admit: Option<AfterAdmitHook>,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("outgoing_queue_capacity", &self.outgoing_queue_capacity)
            .field("write_timeout", &self.write_timeout)
            .field("history_limit", &self.history_limit)
            .field("room_mailbox_capacity", &self.room_mailbox_capacity)
            .field("max_in_flight", &self.max_in_flight)
            .field("shutdown_grace", &self.shutdown_grace)
            .field(
                "private_inactivity_timeout",
                &self.private_inactivity_timeout,
            )
            .field("db_path", &self.db_path)
            .field("has_cluster_node", &self.cluster_node.is_some())
            .field(
                "has_after_private_admit",
                &self.after_private_admit.is_some(),
            )
            .finish()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            outgoing_queue_capacity: 32,
            write_timeout: Duration::from_secs(5),
            history_limit: DEFAULT_HISTORY_LIMIT,
            room_mailbox_capacity: 64,
            max_in_flight: 256,
            shutdown_grace: Duration::from_secs(5),
            private_inactivity_timeout: Some(Duration::from_secs(300)),
            db_path: None,
            cluster_node: None,
            after_private_admit: None,
        }
    }
}

/// Application error returned by [`RoomService`] operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RoomTurnError {
    NotFound,
    Refusal(GroupRefusal),
    Storage(String),
}

impl fmt::Display for RoomTurnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("room not found"),
            Self::Refusal(refusal) => write!(f, "room refused command: {refusal:?}"),
            Self::Storage(msg) => write!(f, "storage error: {msg}"),
        }
    }
}

impl Error for RoomTurnError {}

/// Durable command receipt returned to WebSocket callers for `command_id`-tagged commands.
#[derive(Clone, Debug)]
pub(crate) struct CommandReceipt {
    pub(crate) status: WireReceiptStatus,
    pub(crate) seq: Option<u64>,
    pub(crate) reply: Option<String>,
    pub(crate) detail: Option<String>,
}

/// Application service coordinating auth, durable room actors, private dialogs,
/// presence signals, bounded `TopicHub` fan-out, and unified `ActorSystem` lifecycle.
pub(crate) struct RoomService {
    config: Config,
    auth: Arc<AuthStore>,
    hub: TopicHub<Arc<str>, Arc<str>, ServerFrame>,
    rooms: DurableActors<GroupRoom>,
    private: DynEntityExecutor<PrivateDialog>,
    presence: PresenceActorRef,
    participants: Arc<Vec<Box<dyn RoomParticipant>>>,
    system: ActorSystem,
}

impl RoomService {
    /// Start all actor pools, wire durable or cluster backends, register components into
    /// [`ActorSystem`], and seed the default `"lobby"` room on first boot.
    pub(crate) async fn start(config: Config) -> Result<Arc<Self>, Box<dyn Error + Send + Sync>> {
        let auth = Arc::new(AuthStore::with_users(&["alice", "bob", "charlie"]));
        let host = open_durable_host(config.db_path.as_deref())?;
        let hub: TopicHub<Arc<str>, Arc<str>, ServerFrame> = TopicHub::new();
        let participants = default_participants();

        let rooms = build_room_actors(
            host.clone(),
            &config,
            hub.clone(),
            Arc::clone(&participants),
        )?;
        let (private, private_local) = build_private_backend(host, &config, hub.clone())?;
        let presence = start_presence_actors(hub.clone())?;

        // Order matters on shutdown: close WebSocket hub first, then drain actor registries.
        let system = ActorSystem::new();
        system
            .register("ws_hub", hub.clone())
            .register("rooms", rooms.clone())
            .register("presence", presence.actors().clone());
        if let Some(local) = private_local {
            system.register("private_dialogs", local);
        }

        let service = Arc::new(Self {
            config,
            auth,
            hub,
            rooms,
            private,
            presence,
            participants,
            system,
        });

        // Pre-seed "lobby" only on first boot (never overwrite restored state after restart).
        if !service.room_exists("lobby").await {
            let _ = service.create_room("lobby", "alice").await?;
            let _ = service.add_member("lobby", "alice", "bob").await?;
        }

        Ok(service)
    }

    pub(crate) fn config(&self) -> &Config {
        &self.config
    }

    pub(crate) fn auth(&self) -> &AuthStore {
        &self.auth
    }

    pub(crate) fn hub(&self) -> &TopicHub<Arc<str>, Arc<str>, ServerFrame> {
        &self.hub
    }

    pub(crate) fn system(&self) -> &ActorSystem {
        &self.system
    }

    pub(crate) async fn presence_stats(&self, room_id: &str) -> Result<(u64, u64), RoomTurnError> {
        self.presence
            .stats(Arc::from(room_id))
            .await
            .map_err(|err| RoomTurnError::Storage(err.to_string()))
    }

    pub(crate) async fn room_exists(&self, room_id: &str) -> bool {
        self.rooms.exists(room_id).await.unwrap_or(false)
    }

    /// Create a room owned by `owner` with all registered bot participants.
    pub(crate) async fn create_room(
        &self,
        room_id: &str,
        owner: &str,
    ) -> Result<RoomSummary, RoomTurnError> {
        let bots = self.participants.iter().map(|p| p.id().to_owned());
        let initial = GroupRoom::with_bots(owner.to_owned(), bots, self.config.history_limit);
        let created = self
            .rooms
            .seed_if_absent(room_id, &initial)
            .await
            .map_err(|e| RoomTurnError::Storage(e.to_string()))?;
        if !created {
            return Err(RoomTurnError::Refusal(GroupRefusal::AlreadyMember));
        }
        Ok(RoomSummary::from_room(room_id, &initial))
    }

    /// List all rooms that `user` is currently a member of.
    pub(crate) async fn list_rooms_for(&self, user: &str) -> Vec<RoomSummary> {
        let Ok(ids) = self.rooms.list_keys().await else {
            return Vec::new();
        };
        let mut visible = Vec::new();
        for room_id in ids {
            if let Ok(room) = self.rooms.read_state(&room_id).await
                && room.is_member(user)
            {
                visible.push(RoomSummary::from_room(&room_id, &room));
            }
        }
        visible
    }

    pub(crate) async fn room_summary(&self, room_id: &str) -> Result<RoomSummary, RoomTurnError> {
        if !self.room_exists(room_id).await {
            return Err(RoomTurnError::NotFound);
        }
        let room_name = room_id.to_owned();
        self.rooms
            .with_state_serialized(room_id, move |room, _| {
                RoomSummary::from_room(&room_name, room)
            })
            .await
            .map_err(|e| RoomTurnError::Storage(e.to_string()))
    }

    pub(crate) async fn check_member(
        &self,
        room_id: &str,
        user: &str,
    ) -> Result<bool, RoomTurnError> {
        if !self.room_exists(room_id).await {
            return Err(RoomTurnError::NotFound);
        }
        let user_owned = user.to_owned();
        self.rooms
            .with_state_serialized(room_id, move |room, _| room.is_member(&user_owned))
            .await
            .map_err(|e| RoomTurnError::Storage(e.to_string()))
    }

    /// Atomically authorize membership, attach `subscriber` to `TopicHub`, and compute
    /// two-phase `InitialFrames` (snapshot + all missed replay events strictly before live).
    pub(crate) async fn attach_ws_subscriber(
        &self,
        room_id: &Arc<str>,
        user: &Arc<str>,
        sub_id: &str,
        last_cursor: Option<u64>,
        subscriber: TopicSubscriber<Arc<str>, ServerFrame>,
    ) -> Result<InitialFrames<ServerFrame>, CloseReason> {
        let private_prompt = self
            .private
            .read_state(&private_key(room_id, user))
            .await
            .map_or_else(|_| PrivateDialog::default().prompt(), |d| d.prompt());

        let hub = self.hub.clone();
        let room_arc = Arc::clone(room_id);
        let user_arc = Arc::clone(user);
        let attached = self
            .rooms
            .with_state_serialized(room_id, move |room, live_cursor| {
                if !room.is_member(&user_arc) {
                    return Err(CloseReason::Revoked);
                }
                hub.insert(room_arc, subscriber);
                Ok((room.clone(), live_cursor))
            })
            .await
            .map_err(|_| CloseReason::Shutdown)??;

        let (room_snapshot, live_cursor) = attached;
        let plan = self
            .rooms
            .plan_replay(sub_id, room_id, last_cursor)
            .await
            .map_err(|_| CloseReason::Shutdown)?;

        let (gap, missed) = match plan {
            StreamReplayPlan::LiveOnly { .. } => (None, Vec::new()),
            StreamReplayPlan::Gap { report, .. } => (
                Some(WireGap {
                    expected_next: report.expected_next,
                    earliest_available: report.earliest_available,
                    resync_required: true,
                }),
                Vec::new(),
            ),
            StreamReplayPlan::Replay { events, .. } => {
                // Only include events up to `live_cursor`; anything newer is already queued in `hub`.
                let filtered = events
                    .into_iter()
                    .filter(|(pos, _)| *pos <= live_cursor)
                    .collect();
                (None, filtered)
            }
        };

        let mut frames = Vec::with_capacity(1 + missed.len());
        frames.push(ServerFrame::joined(
            room_id,
            user,
            &room_snapshot,
            private_prompt,
            live_cursor,
            gap,
        ));
        for (pos, fact) in missed {
            frames.push(ServerFrame::room_event(room_id, &fact.event, pos, true));
        }

        Ok(InitialFrames {
            frames,
            dedup_cursor: Some(live_cursor),
        })
    }

    pub(crate) async fn ack_cursor(
        &self,
        sub_id: &str,
        room_id: &str,
        cursor: u64,
    ) -> Result<u64, RoomTurnError> {
        self.rooms
            .ack_cursor(sub_id, room_id, cursor)
            .await
            .map_err(|e| RoomTurnError::Storage(e.to_string()))
    }

    pub(crate) async fn compact_room_stream(
        &self,
        room_id: &str,
        retain_from_pos: u64,
    ) -> Result<(), RoomTurnError> {
        self.rooms
            .compact_stream(room_id, retain_from_pos)
            .await
            .map_err(|e| RoomTurnError::Storage(e.to_string()))
    }

    pub(crate) async fn add_member(
        &self,
        room_id: &str,
        actor: &str,
        member: &str,
    ) -> Result<GroupFact, RoomTurnError> {
        self.submit_room_command(
            room_id,
            None,
            GroupCommand::AddMember {
                actor: actor.to_owned(),
                member: member.to_owned(),
            },
        )
        .await
        .map(|(fact, _)| fact)
    }

    pub(crate) async fn revoke_member(
        &self,
        room_id: &str,
        actor: &str,
        member: &str,
    ) -> Result<GroupFact, RoomTurnError> {
        self.submit_room_command(
            room_id,
            None,
            GroupCommand::RevokeMember {
                actor: actor.to_owned(),
                member: member.to_owned(),
            },
        )
        .await
        .map(|(fact, _)| fact)
    }

    pub(crate) async fn send_room_message(
        &self,
        room_id: &str,
        sender: &str,
        command_id: Option<String>,
        text: String,
    ) -> Result<Option<CommandReceipt>, RoomTurnError> {
        let scoped_id = command_id
            .as_deref()
            .map(|cid| format!("user:{sender}:{cid}"));
        self.submit_room_command(
            room_id,
            scoped_id,
            GroupCommand::SendMessage {
                sender: sender.to_owned(),
                text,
            },
        )
        .await
        .map(|(_, receipt)| receipt)
    }

    async fn submit_room_command(
        &self,
        room_id: &str,
        command_id: Option<String>,
        command: GroupCommand,
    ) -> Result<(GroupFact, Option<CommandReceipt>), RoomTurnError> {
        if !self.room_exists(room_id).await {
            return Err(RoomTurnError::NotFound);
        }
        let explicit = command_id.is_some();
        let effective_id = command_id.unwrap_or_else(|| self.rooms.next_command_id("sys"));
        let outcome = self
            .rooms
            .submit(room_id, &effective_id, command)
            .await
            .map_err(|e| RoomTurnError::Storage(e.to_string()))?;

        match outcome {
            SubmitOutcome::Committed {
                seq, event, reply, ..
            } => {
                let reply_str = reply.and_then(|b| String::from_utf8(b).ok());
                let fact = event.unwrap_or_else(|| {
                    let parsed_seq = reply_str
                        .as_deref()
                        .and_then(|s| s.strip_prefix("seq="))
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(seq);
                    placeholder_fact(parsed_seq)
                });
                let receipt = explicit.then_some(CommandReceipt {
                    status: WireReceiptStatus::Committed,
                    seq: Some(fact.event.seq),
                    reply: reply_str,
                    detail: None,
                });
                Ok((fact, receipt))
            }
            SubmitOutcome::Pending { seq } => Ok((
                placeholder_fact(seq),
                Some(CommandReceipt {
                    status: WireReceiptStatus::Accepted,
                    seq: Some(seq),
                    reply: None,
                    detail: None,
                }),
            )),
            SubmitOutcome::Conflict => Ok((
                placeholder_fact(0),
                Some(CommandReceipt {
                    status: WireReceiptStatus::Conflict,
                    seq: None,
                    reply: None,
                    detail: Some(String::from("mutated payload for existing command_id")),
                }),
            )),
            SubmitOutcome::Rejected { rejection } => Err(RoomTurnError::Refusal(rejection)),
        }
    }

    /// Authorize membership before submitting to the isolated `(room_id, user)` private dialog.
    ///
    /// Identical execution path for Memory, SQLite, PostgreSQL, and 3-voter mTLS cluster!
    pub(crate) async fn send_private_message(
        &self,
        room_id: &str,
        user: &str,
        command_id: Option<String>,
        text: String,
    ) -> Result<Option<CommandReceipt>, RoomTurnError> {
        if !self.check_member(room_id, user).await? {
            return Err(RoomTurnError::Refusal(GroupRefusal::NotMember));
        }
        let explicit = command_id.is_some();
        let effective_id = command_id.unwrap_or_else(|| self.rooms.next_command_id("priv"));
        let key = private_key(room_id, user);
        let outcome = self
            .private
            .submit(&key, &effective_id, PrivateCommand::Input { text })
            .await
            .map_err(|e| RoomTurnError::Storage(e.to_string()))?;

        match outcome {
            SubmitOutcome::Committed {
                seq, event, reply, ..
            } => {
                let reply_text = event
                    .map(|f| f.reply_text)
                    .or_else(|| reply.and_then(|b| String::from_utf8(b).ok()));
                Ok(explicit.then_some(CommandReceipt {
                    status: WireReceiptStatus::Committed,
                    seq: Some(seq),
                    reply: reply_text,
                    detail: None,
                }))
            }
            SubmitOutcome::Pending { seq } => Ok(Some(CommandReceipt {
                status: WireReceiptStatus::Accepted,
                seq: Some(seq),
                reply: None,
                detail: Some(String::from("joined pending turn")),
            })),
            SubmitOutcome::Conflict => Ok(Some(CommandReceipt {
                status: WireReceiptStatus::Conflict,
                seq: None,
                reply: None,
                detail: Some(String::from("mutated payload for existing command_id")),
            })),
            SubmitOutcome::Rejected { rejection } => Ok(Some(CommandReceipt {
                status: WireReceiptStatus::Rejected,
                seq: None,
                reply: None,
                detail: Some(format!("{rejection:?}")),
            })),
        }
    }

    /// Dispatch a `BestEffort` ephemeral presence/typing signal to `PresenceActor`.
    pub(crate) fn send_signal(&self, room_id: &Arc<str>, user: &Arc<str>, kind: SignalKind) {
        match kind {
            SignalKind::Typing { active } => {
                let _ = self
                    .presence
                    .set_typing(Arc::clone(room_id), Arc::clone(user), active);
            }
        }
    }

    /// Fetch committed room events or private replies starting at `from_seq` for authorized members.
    pub(crate) async fn committed_events_for(
        &self,
        room_id: &str,
        user: &str,
        scope: Scope,
        from_seq: u64,
    ) -> Result<Vec<CommittedReply>, RoomTurnError> {
        if !self.check_member(room_id, user).await? {
            return Err(RoomTurnError::Refusal(GroupRefusal::NotMember));
        }
        match scope {
            Scope::Room => {
                let facts = self
                    .rooms
                    .stream_events_after(room_id, 0)
                    .await
                    .map_err(|e| RoomTurnError::Storage(e.to_string()))?;
                Ok(facts
                    .into_iter()
                    .filter(|(_, fact)| fact.event.seq >= from_seq)
                    .map(|(_, fact)| CommittedReply {
                        seq: fact.event.seq,
                        payloads: vec![serde_json::to_string(&fact.event).unwrap_or_default()],
                    })
                    .collect())
            }
            Scope::Private => {
                let entries = self
                    .private
                    .committed_from(&private_key(room_id, user), from_seq)
                    .await
                    .map_err(|e| RoomTurnError::Storage(e.to_string()))?;
                Ok(entries
                    .into_iter()
                    .map(|entry| {
                        let payloads = entry
                            .payloads
                            .into_iter()
                            .map(|bytes| {
                                serde_json::from_slice::<PrivateFact>(&bytes).map_or_else(
                                    |_| String::from_utf8(bytes).unwrap_or_default(),
                                    |f| f.reply_text,
                                )
                            })
                            .collect();
                        CommittedReply {
                            seq: entry.seq,
                            payloads,
                        }
                    })
                    .collect())
            }
        }
    }

    /// Gracefully shut down the WebSocket hub and every actor registry via [`ActorSystem`].
    pub(crate) async fn shutdown(&self) -> bool {
        self.system.shutdown(self.config.shutdown_grace).await
    }
}

pub(crate) fn private_key(room_id: &str, user: &str) -> String {
    format!("{room_id}:{user}")
}

fn open_durable_host(db_path: Option<&Path>) -> Result<DynDurableHost, DurableError> {
    match db_path {
        None => Ok(DynDurableHost::new(MemoryDurableHost::default())),
        #[cfg(feature = "durable")]
        Some(path) => Ok(DynDurableHost::new(SqliteDurableHost::open(path)?)),
        #[cfg(not(feature = "durable"))]
        Some(_) => Err(DurableError::Storage(StorageError::Backend {
            kind: BackendErrorKind::Unavailable,
            detail:
                "rebuild relega-webrooms with `--features durable` to enable SQLite persistence"
                    .into(),
        })),
    }
}

fn build_room_actors(
    host: DynDurableHost,
    config: &Config,
    hub: TopicHub<Arc<str>, Arc<str>, ServerFrame>,
    participants: Arc<Vec<Box<dyn RoomParticipant>>>,
) -> Result<DurableActors<GroupRoom>, Box<dyn Error + Send + Sync>> {
    let cfg = DurableActorsConfig {
        mailbox_capacity: config.room_mailbox_capacity,
        max_in_flight: config.max_in_flight,
        max_actors: 256,
        flight_recorder: 32,
        ..DurableActorsConfig::default()
    };

    let actors = DurableActors::<GroupRoom>::builder(host, |_| Err(DurableError::NotFound))
        .config(cfg)
        .namespace("room")
        .reply_extractor(|fact: &GroupFact| Some(format!("seq={}", fact.event.seq).into_bytes()))
        .on_committed(move |ctx| {
            let room_arc: Arc<str> = Arc::from(ctx.key());
            if let EventKind::MemberRevoked { user } = &ctx.event().event.kind {
                let user_arc: Arc<str> = Arc::from(user.as_str());
                hub.revoke_user(&room_arc, &user_arc);
            }
            let frame = ServerFrame::room_event(ctx.key(), &ctx.event().event, ctx.cursor(), false);
            hub.broadcast(&room_arc, &frame);
            for bot in participants.iter() {
                bot.on_committed(&ctx);
            }
        })
        .start()?;
    Ok(actors)
}

pub(crate) fn private_cluster_aggregate(node: ClusterNode) -> ClusterAggregate<PrivateDialog> {
    ClusterAggregate::<PrivateDialog>::with_default(node, CLUSTER_PRIVATE_NS, |fact| {
        vec![fact.reply_text.as_bytes().to_vec()]
    })
}

type PrivateBackendPair = (
    DynEntityExecutor<PrivateDialog>,
    Option<DurableActors<PrivateDialog>>,
);

fn build_private_backend(
    host: DynDurableHost,
    config: &Config,
    hub: TopicHub<Arc<str>, Arc<str>, ServerFrame>,
) -> Result<PrivateBackendPair, Box<dyn Error + Send + Sync>> {
    if let Some(node) = config.cluster_node.clone() {
        let cluster =
            private_cluster_aggregate(node).on_committed(move |entity_key, seq, _dialog, fact| {
                emit_private_frames(&hub, entity_key, seq, fact);
            });
        let exec = DynEntityExecutor::new(cluster);
        return Ok((exec, None));
    }

    let cfg = DurableActorsConfig {
        mailbox_capacity: 32,
        max_in_flight: config.max_in_flight,
        max_actors: 1024,
        flight_recorder: 32,
        ..DurableActorsConfig::default()
    };

    let inactivity = config.private_inactivity_timeout;
    let mut builder = DurableActors::<PrivateDialog>::builder_default(host)
        .config(cfg)
        .namespace("priv")
        .track_scene_stage()
        .reply_extractor(|fact: &PrivateFact| Some(fact.reply_text.as_bytes().to_vec()));
    if let Some(hook) = config.after_private_admit.clone() {
        builder = builder.after_admit_hook(move |key, seq| hook(key, seq));
    }
    let local = builder
        .on_committed(move |ctx| {
            emit_private_frames(&hub, ctx.key(), ctx.seq(), ctx.event());
            if let Some(delay) = inactivity {
                if ctx.state().is_in_progress() {
                    ctx.schedule_command("inactivity", delay, PrivateCommand::Timeout);
                } else {
                    ctx.cancel_timer("inactivity");
                }
            }
        })
        .start()?;

    let exec = DynEntityExecutor::new(local.clone());
    Ok((exec, Some(local)))
}

fn emit_private_frames(
    hub: &TopicHub<Arc<str>, Arc<str>, ServerFrame>,
    entity_key: &str,
    seq: u64,
    fact: &PrivateFact,
) {
    let Some((room_id, user)) = entity_key.split_once(':') else {
        return;
    };
    let room_arc: Arc<str> = Arc::from(room_id);
    let user_arc: Arc<str> = Arc::from(user);
    let mut frames = Vec::with_capacity(2);
    if fact.user_text != "[timeout]" {
        frames.push(ServerFrame::private(
            room_id,
            PrivateRole::User,
            fact.user_text.clone(),
            fact.prompt.clone(),
            seq,
            None,
            false,
        ));
    }
    frames.push(ServerFrame::private(
        room_id,
        PrivateRole::Bot,
        fact.reply_text.clone(),
        fact.prompt.clone(),
        seq,
        None,
        false,
    ));
    hub.send_to_user(&room_arc, &user_arc, &frames);
}

fn placeholder_fact(seq: u64) -> GroupFact {
    GroupFact {
        event: RoomEvent {
            seq,
            author: Author::System,
            kind: EventKind::Message {
                text: String::new(),
                in_reply_to: None,
            },
        },
        visited: None,
    }
}
