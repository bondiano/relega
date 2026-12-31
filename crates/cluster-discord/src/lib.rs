//! Cluster Discord Gateway and HTTP Interactions ingress + replicated outbox bridge over
//! [`relega_cluster_net::ClusterNode`] (zero Telegram dependencies).

use std::borrow::Cow;
use std::fmt::{Display, Write as _};
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use relega_cluster::{ChatKey, Command, Outcome, Owner, Rejection, Ticket};
use relega_cluster_net::{
    ClusterError, ClusterNode, DeliveryError, DeliveryId, DeliveryOutcome, EffectReceiver,
    ExternalDeliveryWorker, ReconcileRequest, Reconciliation, ReconciliationAuth, shard_for_key,
};
use relega_discord_client::{MajorParam, PreparedRequest, Request, RequestBody, Transport};
use relega_discord_types::{
    ApplicationId, AuthMode, ChannelId, GuildId, HttpMethod, Snowflake, UserId,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// Canonical key isolation mode for mapping Discord events onto cluster [`ChatKey`]s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DiscordKeyMode {
    /// Isolate by `(guild_or_dm, channel, user)` (default).
    #[default]
    GuildChannelUser,
    /// Share one actor across all users in a channel (or DM).
    Channel,
    /// Share one actor across an entire guild (falls back to channel in DMs).
    Guild,
    /// Follow a single Discord user across every guild and DM.
    User,
}

/// Identifying coordinates of an inbound Discord event (Gateway dispatch or HTTP Interaction).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordClusterEvent {
    /// Monotonic Snowflake / event identifier used as the cluster deduplication key (`update_id`).
    ///
    /// Note: Discord Snowflakes fit in `u64` with the top bit zero until year ~2154; we mask into
    /// positive `i64` deterministically via `id & 0x7FFF_FFFF_FFFF_FFFF`.
    pub event_id: u64,
    /// Optional guild Snowflake (`None` in DMs).
    pub guild_id: Option<GuildId>,
    /// Channel Snowflake hosting the event.
    pub channel_id: ChannelId,
    /// Optional parent thread Snowflake when isolating forum/thread discussions.
    pub thread_id: Option<ChannelId>,
    /// Acting Discord user Snowflake.
    pub user_id: UserId,
    /// Event kind label (e.g. `"INTERACTION_CREATE"`, `"MESSAGE_CREATE"`).
    pub kind: String,
    /// Raw Discord JSON payload delivered to the actor turn handler.
    pub payload: Value,
}

impl DiscordClusterEvent {
    /// Positive `i64` deduplication identifier derived deterministically from `self.event_id`.
    #[must_use]
    pub const fn dedup_id(&self) -> i64 {
        (self.event_id & 0x7FFF_FFFF_FFFF_FFFF).cast_signed()
    }
}

/// Losslessly map `(application_id, event, mode)` to a versioned cluster [`ChatKey`].
#[must_use]
pub fn discord_event_to_chat_key(
    application_id: ApplicationId,
    event: &DiscordClusterEvent,
    mode: DiscordKeyMode,
) -> ChatKey {
    let app = application_id.get();
    let (primary, scope) = match mode {
        DiscordKeyMode::GuildChannelUser => {
            let mut s = String::from("v1:dc:");
            if let Some(gid) = event.guild_id {
                let _ = write!(s, "g:{gid}:");
            } else {
                s.push_str("dm:");
            }
            if let Some(tid) = event.thread_id {
                let _ = write!(s, "t:{tid}:");
            }
            let _ = write!(s, "c:{}:u:{}", event.channel_id, event.user_id);
            (event.channel_id.get().cast_signed(), s)
        }
        DiscordKeyMode::Channel => {
            let mut s = String::from("v1:dc:ch:");
            if let Some(tid) = event.thread_id {
                let _ = write!(s, "t:{tid}:");
            }
            let _ = write!(s, "{}", event.channel_id);
            (event.channel_id.get().cast_signed(), s)
        }
        DiscordKeyMode::Guild => {
            if let Some(gid) = event.guild_id {
                (gid.get().cast_signed(), format!("v1:dc:guild:{gid}"))
            } else {
                (
                    event.channel_id.get().cast_signed(),
                    format!("v1:dc:dm:{}", event.channel_id),
                )
            }
        }
        DiscordKeyMode::User => (
            event.user_id.get().cast_signed(),
            format!("v1:dc:user:{}", event.user_id),
        ),
    };
    ChatKey::canonical(app, primary, scope)
}

/// Format a cluster [`ChatKey`] as its canonical routing string `"{bot}/{chat}/{scope}"`.
#[must_use]
pub fn canonical_chat_key_string(key: &ChatKey) -> String {
    format!("{}/{}/{}", key.bot, key.chat, key.scope)
}

/// Compute the deterministic partition shard index for `key`.
#[must_use]
pub fn shard_for_chat_key(key: &ChatKey, default_shard: usize, shard_count: usize) -> usize {
    if shard_count <= 1 {
        default_shard
    } else {
        usize::from(shard_for_key(&canonical_chat_key_string(key))) % shard_count
    }
}

/// Outcome of admitting a Discord event into a Relega Multi-Paxos cluster partition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscordIngressOutcome {
    /// New event committed to the replicated inbox.
    Accepted,
    /// Confirmed duplicate `event_id` (safe to acknowledge HTTP 200 / drop without re-running).
    Duplicate,
    /// Target chat inbox is at capacity (caller should apply backpressure / HTTP 503).
    Full,
    /// Quorum timeout or uncertain write outcome.
    Unknown,
}

/// Cluster ingress bridge admitting Discord Gateway dispatches and HTTP Interactions onto
/// [`ClusterNode`] via [`Command::Admit`].
#[derive(Clone, Debug)]
pub struct ClusterDiscordIngress {
    node: ClusterNode,
    application_id: ApplicationId,
    default_shard: usize,
    shard_count: usize,
    deadline: Duration,
    key_mode: DiscordKeyMode,
}

impl ClusterDiscordIngress {
    /// Create a Discord ingress bridge targeting `node` for `application_id`.
    ///
    /// Note: The backing [`ClusterNode`] should run with `NodeConfig::entity_scope = false`
    /// so `(application_id, event_id)` Snowflake receipts deduplicate across the bot partition.
    #[must_use]
    pub const fn new(
        node: ClusterNode,
        application_id: ApplicationId,
        default_shard: usize,
        deadline: Duration,
    ) -> Self {
        Self {
            node,
            application_id,
            default_shard,
            shard_count: 1,
            deadline,
            key_mode: DiscordKeyMode::GuildChannelUser,
        }
    }

    /// Configure multi-shard deterministic partitioning across `shard_count` Multi-Paxos groups.
    #[must_use]
    pub const fn with_shard_count(mut self, shard_count: usize) -> Self {
        self.shard_count = shard_count;
        self
    }

    /// Configure the [`DiscordKeyMode`] used to derive [`ChatKey`]s.
    #[must_use]
    pub const fn with_key_mode(mut self, mode: DiscordKeyMode) -> Self {
        self.key_mode = mode;
        self
    }

    /// Derive the deterministic `(ChatKey, shard)` pair for `event`.
    #[must_use]
    pub fn route_event(&self, event: &DiscordClusterEvent) -> (ChatKey, usize) {
        let key = discord_event_to_chat_key(self.application_id, event, self.key_mode);
        let shard = shard_for_chat_key(&key, self.default_shard, self.shard_count);
        (key, shard)
    }

    /// Propose [`Command::Admit`] for `event` and map the cluster outcome into [`DiscordIngressOutcome`].
    pub async fn admit(
        &self,
        event: &DiscordClusterEvent,
    ) -> Result<(ChatKey, DiscordIngressOutcome), ClusterDiscordError> {
        let (key, shard) = self.route_event(event);
        let payload = serde_json::to_vec(event)?;
        let res = self
            .node
            .propose(
                shard,
                Command::Admit {
                    key: key.clone(),
                    update_id: event.dedup_id(),
                    payload,
                },
                self.deadline,
            )
            .await;
        match res {
            Ok(Outcome::Admitted(_)) => Ok((key, DiscordIngressOutcome::Accepted)),
            Ok(Outcome::Duplicate(_)) => Ok((key, DiscordIngressOutcome::Duplicate)),
            Ok(Outcome::Rejected(Rejection::Full)) => Ok((key, DiscordIngressOutcome::Full)),
            Ok(_) => Ok((key, DiscordIngressOutcome::Unknown)),
            Err(ClusterError::Unknown | ClusterError::AdmissionBackpressure) => {
                Ok((key, DiscordIngressOutcome::Unknown))
            }
            Err(err) => Err(ClusterDiscordError::Cluster(err)),
        }
    }
}

/// Serializable outbound Discord REST intent stored in the replicated outbox log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordOutboundIntent {
    /// Generated `OpenAPI` `operationId` (e.g. `"create_message"`).
    pub operation_id: String,
    /// HTTP verb (`"GET"`, `"POST"`, `"PUT"`, `"PATCH"`, `"DELETE"`).
    pub method: String,
    /// Route template for per-route rate-limit bucketing.
    pub route_template: String,
    /// Concrete API v10 path (starts with `/`).
    pub path: String,
    /// Optional query parameters.
    #[serde(default)]
    pub query: Vec<(String, String)>,
    /// Optional JSON request body.
    #[serde(default)]
    pub body_json: Option<Value>,
    /// Whether the Discord operation is idempotent (`false` for `create_message`, etc.).
    pub is_idempotent: bool,
    /// Optional `X-Audit-Log-Reason` header value.
    #[serde(default)]
    pub audit_log_reason: Option<String>,
}

impl DiscordOutboundIntent {
    /// Convert any typed generated Discord REST [`Request`] into a durable [`DiscordOutboundIntent`].
    pub fn from_request<R: Request>(request: R) -> Result<Self, ClusterDiscordError> {
        let prep = request.prepare()?;
        let body_json = match prep.body {
            RequestBody::Empty => None,
            RequestBody::Json(bytes) => Some(serde_json::from_slice::<Value>(&bytes)?),
            RequestBody::Form(_) | RequestBody::Multipart { .. } => {
                return Err(ClusterDiscordError::InvalidIntent(format!(
                    "operation `{}` requires non-JSON body unsupported in JSON outbox intent",
                    prep.operation_id
                )));
            }
        };
        Ok(Self {
            operation_id: prep.operation_id.to_owned(),
            method: prep.method.as_str().to_owned(),
            route_template: prep.route_template.into_owned(),
            path: prep.path,
            query: prep
                .query
                .into_iter()
                .map(|(k, v)| (k.into_owned(), v))
                .collect(),
            body_json,
            is_idempotent: prep.is_idempotent,
            audit_log_reason: prep.audit_log_reason,
        })
    }

    fn to_prepared_request(&self) -> Result<PreparedRequest, String> {
        let method = match self.method.as_str() {
            "GET" => HttpMethod::Get,
            "POST" => HttpMethod::Post,
            "PUT" => HttpMethod::Put,
            "PATCH" => HttpMethod::Patch,
            "DELETE" => HttpMethod::Delete,
            other => return Err(format!("unsupported HTTP method `{other}`")),
        };
        let body = match &self.body_json {
            Some(v) => RequestBody::Json(
                serde_json::to_vec(v).map_err(|e| format!("failed to encode intent body: {e}"))?,
            ),
            None => RequestBody::Empty,
        };
        let major_param = extract_major_param(&self.path);
        Ok(PreparedRequest {
            operation_id: "cluster_discord_intent",
            method,
            route_template: Cow::Owned(self.route_template.clone()),
            path: self.path.clone(),
            query: self
                .query
                .iter()
                .map(|(k, v)| (Cow::Owned(k.clone()), v.clone()))
                .collect(),
            major_param,
            auth: AuthMode::Bot,
            is_idempotent: self.is_idempotent,
            audit_log_reason: self.audit_log_reason.clone(),
            body,
        })
    }
}

fn extract_major_param(path: &str) -> MajorParam {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    if segs.len() >= 2
        && let Ok(id) = segs[1].parse::<u64>()
    {
        match segs[0] {
            "channels" => return MajorParam::Channel(Snowflake::new(id)),
            "guilds" => return MajorParam::Guild(Snowflake::new(id)),
            "webhooks" => {
                return MajorParam::Webhook {
                    id: Snowflake::new(id),
                    token: segs.get(2).map(|s| (*s).to_owned()),
                };
            }
            _ => {}
        }
    }
    MajorParam::None
}

/// [`EffectReceiver`] executing replicated [`DiscordOutboundIntent`]s over any
/// [`relega_discord_client::Transport`].
///
/// Reports `supports_dedup() == false` because Discord REST endpoints such as `create_message`
/// do not provide idempotency keys; uncertain transport failures transition cleanly into
/// `Unknown` for explicit operator reconciliation via [`ClusterDiscordWorker::reconcile_unknown_effect`].
#[derive(Clone, Debug)]
pub struct DiscordRestReceiver<T> {
    transport: T,
}

impl<T> DiscordRestReceiver<T> {
    /// Wrap a Discord REST [`Transport`] (e.g. `ReqwestTransport` or a mock transport).
    #[must_use]
    pub const fn new(transport: T) -> Self {
        Self { transport }
    }
}

impl<T: Transport> EffectReceiver for DiscordRestReceiver<T>
where
    T::Error: Display,
{
    fn supports_dedup(&self) -> bool {
        false
    }

    fn supports_dedup_for_payload(&self, payload: &[u8]) -> bool {
        serde_json::from_slice::<DiscordOutboundIntent>(payload)
            .is_ok_and(|intent| intent.is_idempotent)
    }

    fn deliver(
        &self,
        _id: DeliveryId,
        payload: &[u8],
    ) -> impl Future<Output = DeliveryOutcome> + Send {
        let parsed = serde_json::from_slice::<DiscordOutboundIntent>(payload);
        async move {
            let intent = match parsed {
                Ok(intent) => intent,
                Err(err) => {
                    return DeliveryOutcome::Rejected(format!(
                        "invalid Discord outbound intent JSON: {err}"
                    ));
                }
            };
            let prepared = match intent.to_prepared_request() {
                Ok(req) => req,
                Err(err) => return DeliveryOutcome::Rejected(err),
            };
            match self.transport.send(prepared).await {
                Ok(raw) if (200..300).contains(&raw.status) => DeliveryOutcome::Confirmed,
                Ok(raw) if raw.status >= 500 => DeliveryOutcome::ResponseLost(format!(
                    "{}: Discord server error {}",
                    intent.operation_id, raw.status
                )),
                Ok(raw) => DeliveryOutcome::Rejected(format!(
                    "{}: Discord API error {}",
                    intent.operation_id, raw.status
                )),
                Err(err) => DeliveryOutcome::ResponseLost(format!(
                    "{}: transport error: {err}",
                    intent.operation_id
                )),
            }
        }
    }
}

/// Errors returned by [`ClusterDiscordIngress`] and [`ClusterDiscordWorker`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ClusterDiscordError {
    /// Cluster proposal or quorum read failed.
    #[error("cluster error: {0}")]
    Cluster(#[from] ClusterError),
    /// Outbox external delivery failed or hit `Unknown`.
    #[error("external delivery error: {0}")]
    Delivery(#[from] DeliveryError),
    /// Serialization/deserialization error.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    /// Outbound Discord request cannot be encoded as a cluster intent.
    #[error("invalid Discord outbound intent: {0}")]
    InvalidIntent(String),
    /// Actor turn handler returned an error (revoked via `Command::Fail`).
    #[error("Discord turn handler failed: {0}")]
    HandlerFailed(String),
    /// Head turn exhausted its retry budget (`Rejection::Exhausted`).
    #[error("Discord turn retry budget exhausted for {key:?} at seq {seq}")]
    TurnExhausted {
        /// Chat key whose turn exhausted retries.
        key: ChatKey,
        /// Sequence number that could not begin.
        seq: u64,
    },
}

/// Summary of one replicated Discord turn committed via [`Command::Finish`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutedDiscordTurn {
    /// Fencing owner authority that committed the turn.
    pub owner: Owner,
    /// Completed turn sequence number.
    pub seq: u64,
    /// Processed Discord Snowflake event ID.
    pub event_id: u64,
    /// Number of outbound Discord REST intents committed atomically.
    pub committed_intents: usize,
}

/// Epoch-fenced cluster worker executing replicated Discord turns and draining outbound REST
/// intents strictly through [`ExternalDeliveryWorker`] and [`Command::Ack`].
#[derive(Clone, Debug)]
pub struct ClusterDiscordWorker {
    node: ClusterNode,
    shard: usize,
    deadline: Duration,
}

impl ClusterDiscordWorker {
    /// Bind a worker to `node` and partition `shard`.
    #[must_use]
    pub const fn new(node: ClusterNode, shard: usize, deadline: Duration) -> Self {
        Self {
            node,
            shard,
            deadline,
        }
    }

    /// Bind a worker to the deterministic shard hosting `key`.
    #[must_use]
    pub fn for_key(
        node: ClusterNode,
        key: &ChatKey,
        default_shard: usize,
        shard_count: usize,
        deadline: Duration,
    ) -> Self {
        Self {
            node,
            shard: shard_for_chat_key(key, default_shard, shard_count),
            deadline,
        }
    }

    /// Partition shard targeted by this worker.
    #[must_use]
    pub const fn shard(&self) -> usize {
        self.shard
    }

    async fn resolve_owner(
        &self,
        key: &ChatKey,
        existing_owner: Option<(u64, u64, u64)>,
    ) -> Result<Option<Owner>, ClusterDiscordError> {
        match existing_owner {
            Some((node_id, boot, epoch))
                if node_id == self.node.worker().node && boot == self.node.worker().boot =>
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
                .await?
            {
                Outcome::Owned(owner) => Ok(Some(owner)),
                _ => Ok(None),
            },
        }
    }

    async fn revoke_turn(
        &self,
        ticket: Ticket,
        reason: Vec<u8>,
    ) -> Result<(), ClusterDiscordError> {
        self.node
            .propose(self.shard, Command::Fail { ticket, reason }, self.deadline)
            .await?;
        Ok(())
    }

    /// Claim ownership of `key` if unowned, decode the head queued [`DiscordClusterEvent`]
    /// BEFORE proposing [`Command::Begin`], invoke `handler`, and atomically commit the updated
    /// snapshot and outbound intents via [`Command::Finish`].
    pub async fn run_next_turn_fallible<F>(
        &self,
        key: &ChatKey,
        mut handler: F,
    ) -> Result<Option<ExecutedDiscordTurn>, ClusterDiscordError>
    where
        F: FnMut(
            &[u8],
            &DiscordClusterEvent,
        ) -> Result<(Vec<u8>, Vec<DiscordOutboundIntent>), String>,
    {
        let Some(view) = self
            .node
            .read_chat_quorum(self.shard, key.clone(), self.deadline)
            .await?
        else {
            return Ok(None);
        };
        let Some((_, raw_event)) = view.inbox.first() else {
            return Ok(None);
        };
        if let Some((node_id, boot, _)) = view.owner
            && (node_id != self.node.worker().node || boot != self.node.worker().boot)
        {
            return Ok(None);
        }

        // Decode BEFORE `Command::Begin` so malformed payloads never wedge `chat.running`.
        let event: DiscordClusterEvent = serde_json::from_slice(raw_event)?;
        let Some(owner) = self.resolve_owner(key, view.owner).await? else {
            return Ok(None);
        };
        let seq = view.done + 1;
        let ticket = match self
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
            .await?
        {
            Outcome::Begun(ticket) => ticket,
            Outcome::Rejected(Rejection::Exhausted) => {
                return Err(ClusterDiscordError::TurnExhausted {
                    key: key.clone(),
                    seq,
                });
            }
            _ => return Ok(None),
        };

        let outcome = catch_unwind(AssertUnwindSafe(|| handler(&view.snapshot, &event)));
        let (next_snapshot, outbound) = match outcome {
            Ok(Ok(res)) => res,
            Ok(Err(reason)) => {
                self.revoke_turn(ticket, reason.as_bytes().to_vec()).await?;
                return Err(ClusterDiscordError::HandlerFailed(reason));
            }
            Err(_) => {
                self.revoke_turn(ticket, b"handler_panic".to_vec()).await?;
                return Err(ClusterDiscordError::HandlerFailed(String::from(
                    "handler panicked",
                )));
            }
        };

        let mut encoded_intents = Vec::with_capacity(outbound.len());
        for intent in &outbound {
            match serde_json::to_vec(intent) {
                Ok(bytes) => encoded_intents.push(bytes),
                Err(err) => {
                    self.revoke_turn(
                        ticket,
                        format!("Discord intent serialization failed: {err}").into_bytes(),
                    )
                    .await?;
                    return Err(ClusterDiscordError::Json(err));
                }
            }
        }

        let finished = self
            .node
            .propose(
                self.shard,
                Command::Finish {
                    ticket,
                    snapshot: next_snapshot,
                    intents: encoded_intents,
                },
                self.deadline,
            )
            .await?;
        if finished != Outcome::Finished {
            return Ok(None);
        }
        Ok(Some(ExecutedDiscordTurn {
            owner,
            seq,
            event_id: event.event_id,
            committed_intents: outbound.len(),
        }))
    }

    /// Async fallible turn runner with panic isolation (`catch_unwind`) and automatic
    /// `Command::Fail` revocation on error or panic.
    pub async fn run_next_turn_async<F, Fut>(
        &self,
        key: &ChatKey,
        handler: F,
    ) -> Result<Option<ExecutedDiscordTurn>, ClusterDiscordError>
    where
        F: FnOnce(Vec<u8>, DiscordClusterEvent) -> Fut,
        Fut: Future<Output = Result<(Vec<u8>, Vec<DiscordOutboundIntent>), String>>,
    {
        let Some(view) = self
            .node
            .read_chat_quorum(self.shard, key.clone(), self.deadline)
            .await?
        else {
            return Ok(None);
        };
        let Some((_, raw_event)) = view.inbox.first() else {
            return Ok(None);
        };
        if let Some((node_id, boot, _)) = view.owner
            && (node_id != self.node.worker().node || boot != self.node.worker().boot)
        {
            return Ok(None);
        }
        let event: DiscordClusterEvent = serde_json::from_slice(raw_event)?;
        let Some(owner) = self.resolve_owner(key, view.owner).await? else {
            return Ok(None);
        };
        let seq = view.done + 1;
        let ticket = match self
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
            .await?
        {
            Outcome::Begun(ticket) => ticket,
            Outcome::Rejected(Rejection::Exhausted) => {
                return Err(ClusterDiscordError::TurnExhausted {
                    key: key.clone(),
                    seq,
                });
            }
            _ => return Ok(None),
        };

        let fut = handler(view.snapshot, event.clone());
        let outcome = CatchUnwindFuture::new(Box::pin(fut)).await;
        let (next_snapshot, outbound) = match outcome {
            Ok(Ok(res)) => res,
            Ok(Err(reason)) => {
                self.revoke_turn(ticket, reason.as_bytes().to_vec()).await?;
                return Err(ClusterDiscordError::HandlerFailed(reason));
            }
            Err(()) => {
                self.revoke_turn(ticket, b"handler_panic".to_vec()).await?;
                return Err(ClusterDiscordError::HandlerFailed(String::from(
                    "async handler panicked",
                )));
            }
        };

        let mut encoded_intents = Vec::with_capacity(outbound.len());
        for intent in &outbound {
            match serde_json::to_vec(intent) {
                Ok(bytes) => encoded_intents.push(bytes),
                Err(err) => {
                    self.revoke_turn(
                        ticket,
                        format!("Discord intent serialization failed: {err}").into_bytes(),
                    )
                    .await?;
                    return Err(ClusterDiscordError::Json(err));
                }
            }
        }
        let finished = self
            .node
            .propose(
                self.shard,
                Command::Finish {
                    ticket,
                    snapshot: next_snapshot,
                    intents: encoded_intents,
                },
                self.deadline,
            )
            .await?;
        if finished != Outcome::Finished {
            return Ok(None);
        }
        Ok(Some(ExecutedDiscordTurn {
            owner,
            seq,
            event_id: event.event_id,
            committed_intents: outbound.len(),
        }))
    }

    /// Infallible convenience wrapper over [`Self::run_next_turn_fallible`].
    pub async fn run_next_turn<F>(
        &self,
        key: &ChatKey,
        mut handler: F,
    ) -> Result<Option<ExecutedDiscordTurn>, ClusterDiscordError>
    where
        F: FnMut(&[u8], &DiscordClusterEvent) -> (Vec<u8>, Vec<DiscordOutboundIntent>),
    {
        self.run_next_turn_fallible(key, |snap, ev| Ok(handler(snap, ev)))
            .await
    }

    /// Drain all pending outbox intents for `key` through `delivery` and `Command::Ack`.
    pub async fn drain_outbox<R: EffectReceiver>(
        &self,
        key: &ChatKey,
        owner: Owner,
        delivery: &ExternalDeliveryWorker,
        receiver: &R,
    ) -> Result<Vec<DeliveryId>, ClusterDiscordError> {
        let mut acked = Vec::new();
        while let Some(id) = delivery
            .dispatch_head(
                &self.node,
                self.shard,
                key.clone(),
                owner,
                receiver,
                self.deadline,
            )
            .await?
        {
            acked.push(id);
        }
        Ok(acked)
    }

    /// Reconcile an `Unknown` non-idempotent Discord outbox delivery after operator inspection.
    pub async fn reconcile_unknown_effect(
        &self,
        delivery: &ExternalDeliveryWorker,
        id: DeliveryId,
        owner: Owner,
        decision: Reconciliation,
        auth: ReconciliationAuth,
    ) -> Result<(), ClusterDiscordError> {
        delivery
            .reconcile_unknown(
                &self.node,
                ReconcileRequest {
                    shard: self.shard,
                    id,
                    owner,
                    decision,
                    auth,
                },
                self.deadline,
            )
            .await?;
        Ok(())
    }
}

struct CatchUnwindFuture<F> {
    inner: Pin<Box<F>>,
}

impl<F> CatchUnwindFuture<F> {
    const fn new(inner: Pin<Box<F>>) -> Self {
        Self { inner }
    }
}

impl<F: Future> Future for CatchUnwindFuture<F> {
    type Output = Result<F::Output, ()>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match catch_unwind(AssertUnwindSafe(|| self.inner.as_mut().poll(cx))) {
            Ok(Poll::Ready(v)) => Poll::Ready(Ok(v)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(_) => Poll::Ready(Err(())),
        }
    }
}
