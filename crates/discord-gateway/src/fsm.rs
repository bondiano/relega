//! Deterministic Sans-I/O Discord Gateway v10 finite state machine.

use std::collections::VecDeque;
use std::env::consts::OS;
use std::fmt;

use relega_discord_types::gateway::{
    GatewayHello, GatewayIdentify, GatewayPayload, GatewayReady, GatewayResume, IdentifyProperties,
    ShardId,
};
use relega_discord_types::{
    GATEWAY_VERSION, GatewayCloseCode, GatewayDispatchKind, GatewayIntents, GatewayOpcode,
};
use serde_json::{Value, json};
use thiserror::Error;

use crate::compress::TransportCompression;

/// Default Discord Gateway v10 WebSocket endpoint.
pub const DEFAULT_GATEWAY_URL: &str = "wss://gateway.discord.gg";
/// Official Discord outbound Gateway command cap (120 events per 60 seconds).
pub const DEFAULT_OUTBOUND_LIMIT_PER_MIN: usize = 120;
/// Sliding window for outbound Gateway command limiting (60 seconds).
pub const OUTBOUND_WINDOW_MS: u64 = 60_000;
/// Slots reserved exclusively for `HEARTBEAT` frames so user commands never starve keepalive.
pub const DEFAULT_HEARTBEAT_RESERVE: usize = 4;

/// Configuration for heartbeat slot reservation in the 120/60s outbound limiter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeartbeatReserve {
    /// Total outbound command budget per 60 seconds (default: 120).
    pub limit_per_minute: usize,
    /// Number of slots reserved exclusively for heartbeats (default: 4).
    pub reserved_for_heartbeat: usize,
}

impl Default for HeartbeatReserve {
    fn default() -> Self {
        Self {
            limit_per_minute: DEFAULT_OUTBOUND_LIMIT_PER_MIN,
            reserved_for_heartbeat: DEFAULT_HEARTBEAT_RESERVE,
        }
    }
}

/// Configuration for one Discord Gateway v10 shard.
#[derive(Clone)]
pub struct ShardConfig {
    token: String,
    /// Requested Gateway intents bitmask.
    pub intents: GatewayIntents,
    /// Shard identity `[id, total]`.
    pub shard: ShardId,
    /// Initial gateway base URL (defaults to [`DEFAULT_GATEWAY_URL`]).
    pub gateway_url: String,
    /// Transport compression mode (`zlib-stream`, `zstd-stream`, or `None`).
    pub compression: TransportCompression,
    /// Optional `large_threshold` (`50..=250`).
    pub large_threshold: Option<u8>,
    /// Client identification properties sent in `IDENTIFY`.
    pub properties: IdentifyProperties,
    /// Outbound 120/60s rate-limit reservation.
    pub outbound_limit: HeartbeatReserve,
    /// Deterministic jitter permille (`1..=999`) for the first heartbeat delay after `HELLO`.
    pub initial_jitter_permille: u16,
}

impl fmt::Debug for ShardConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShardConfig")
            .field("intents", &self.intents)
            .field("shard", &self.shard)
            .field("gateway_url", &self.gateway_url)
            .field("compression", &self.compression)
            .finish_non_exhaustive()
    }
}

impl ShardConfig {
    /// Create a single-shard configuration for `token` and `intents`.
    #[must_use]
    pub fn new(token: impl Into<String>, intents: GatewayIntents) -> Self {
        Self {
            token: token.into(),
            intents,
            shard: ShardId::SINGLE,
            gateway_url: DEFAULT_GATEWAY_URL.to_owned(),
            compression: TransportCompression::default(),
            large_threshold: None,
            properties: IdentifyProperties {
                os: OS.to_owned(),
                browser: "relega".to_owned(),
                device: "relega".to_owned(),
            },
            outbound_limit: HeartbeatReserve::default(),
            initial_jitter_permille: 500,
        }
    }

    /// Assign an explicit [`ShardId`].
    #[must_use]
    pub const fn with_shard(mut self, shard: ShardId) -> Self {
        self.shard = shard;
        self
    }

    /// Override the initial gateway URL (useful for local mock WebSocket tests).
    #[must_use]
    pub fn with_gateway_url(mut self, url: impl Into<String>) -> Self {
        self.gateway_url = url.into();
        self
    }

    /// Select transport compression (`None`, `ZlibStream`, or `ZstdStream`).
    #[must_use]
    pub const fn with_compression(mut self, compression: TransportCompression) -> Self {
        self.compression = compression;
        self
    }

    /// Override deterministic first-heartbeat jitter permille (`1..=999`).
    #[must_use]
    pub const fn with_jitter_permille(mut self, permille: u16) -> Self {
        self.initial_jitter_permille = permille;
        self
    }
}

/// Current lifecycle phase of a [`ShardFsm`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShardState {
    /// Disconnected and ready to open a WebSocket connection.
    Disconnected,
    /// Socket opened; waiting for `HELLO` (`op: 10`).
    AwaitingHello,
    /// Sent `IDENTIFY`; waiting for `READY` dispatch.
    Identifying,
    /// Sent `RESUME`; waiting for `RESUMED` dispatch.
    Resuming,
    /// Fully active session receiving dispatches.
    Connected,
    /// Terminated permanently after a non-recoverable Discord close code.
    FatalClosed(GatewayCloseCode),
}

/// Reason the FSM requested a WebSocket reconnect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconnectReason {
    /// No `HEARTBEAT_ACK` received before the next heartbeat deadline.
    ZombieConnection,
    /// Discord sent `RECONNECT` (`op: 7`).
    ServerRequested,
    /// Discord sent `INVALID_SESSION` (`op: 9`).
    InvalidSession,
    /// WebSocket closed with a reconnectable close code.
    SocketClosed(Option<GatewayCloseCode>),
}

/// High-level event delivered to bot consumers from a Gateway shard.
#[derive(Clone, Debug, PartialEq)]
pub enum GatewayEvent {
    /// Session established with `READY`.
    Ready(Box<GatewayReady>),
    /// Prior session successfully resumed (`RESUMED`).
    Resumed,
    /// Any Discord Gateway dispatch event (`op: 0`).
    Dispatch {
        /// Parsed dispatch event kind (all 79 v10 events + `Unknown`).
        kind: GatewayDispatchKind,
        /// Sequence number `s`.
        seq: u64,
        /// Raw JSON dispatch payload `d`.
        data: Value,
    },
    /// Heartbeat round-trip latency measurement in milliseconds.
    HeartbeatAck {
        /// Elapsed milliseconds between sending `HEARTBEAT` and receiving `HEARTBEAT_ACK`.
        latency_ms: u64,
    },
}

/// Effect emitted by [`ShardFsm`] for the I/O driver to execute.
#[derive(Clone, Debug, PartialEq)]
pub enum GatewayAction {
    /// Transmit a JSON text frame over the WebSocket.
    SendText(String),
    /// Request an `IDENTIFY` rate-limit slot from [`crate::ShardCoordinator`] before sending.
    WaitIdentifySlot,
    /// Schedule the next heartbeat timer tick `delay_ms` milliseconds from now.
    ScheduleHeartbeat {
        /// Milliseconds until the driver must invoke [`ShardFsm::on_heartbeat_tick`].
        delay_ms: u64,
    },
    /// Close the current WebSocket and reconnect (after `delay_ms`) to `url`.
    Reconnect {
        /// Target WebSocket URL (`resume_gateway_url` when `resume == true`).
        url: String,
        /// Whether to send `RESUME` instead of `IDENTIFY` after the next `HELLO`.
        resume: bool,
        /// Backoff delay in milliseconds before dialing again.
        delay_ms: u64,
        /// Diagnostic cause.
        reason: ReconnectReason,
    },
    /// Deliver an event to the application layer.
    Emit(GatewayEvent),
    /// Terminate the shard permanently because Discord returned a fatal close code.
    Fatal(GatewayError),
}

/// Errors produced by the Gateway FSM or WebSocket driver.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum GatewayError {
    /// Discord closed the WebSocket with a non-recoverable close code (e.g. `4004`, `4014`).
    #[error("fatal Discord Gateway close code: {0:?}")]
    FatalClose(GatewayCloseCode),
    /// Gateway payload could not be parsed as JSON.
    #[error("malformed Discord Gateway payload: {0}")]
    MalformedPayload(String),
    /// Outbound 120 commands / 60 seconds Gateway rate limit is temporarily saturated.
    #[error("Discord Gateway outbound command rate limit exceeded (retry in {wait_ms} ms)")]
    OutboundRateLimited {
        /// Milliseconds until an outbound command slot frees up.
        wait_ms: u64,
    },
    /// Underlying WebSocket transport error.
    #[error("Discord Gateway WebSocket error: {0}")]
    WebSocket(String),
}

/// Pure Sans-I/O state machine for a single Discord Gateway v10 shard.
#[derive(Clone, Debug)]
pub struct ShardFsm {
    config: ShardConfig,
    state: ShardState,
    session_id: Option<String>,
    resume_gateway_url: Option<String>,
    last_seq: Option<u64>,
    heartbeat_interval_ms: Option<u64>,
    awaiting_ack: bool,
    last_heartbeat_sent_ms: Option<u64>,
    pending_identify: bool,
    outbound_sent_ms: VecDeque<u64>,
}

impl ShardFsm {
    /// Initialize a fresh disconnected shard state machine.
    #[must_use]
    pub const fn new(config: ShardConfig) -> Self {
        Self {
            config,
            state: ShardState::Disconnected,
            session_id: None,
            resume_gateway_url: None,
            last_seq: None,
            heartbeat_interval_ms: None,
            awaiting_ack: false,
            last_heartbeat_sent_ms: None,
            pending_identify: false,
            outbound_sent_ms: VecDeque::new(),
        }
    }

    /// Return current [`ShardState`].
    #[must_use]
    pub const fn state(&self) -> ShardState {
        self.state
    }

    /// Return the configured [`ShardId`].
    #[must_use]
    pub const fn shard_id(&self) -> ShardId {
        self.config.shard
    }

    /// Return the last observed dispatch sequence number (`s`).
    #[must_use]
    pub const fn last_seq(&self) -> Option<u64> {
        self.last_seq
    }

    /// Return the active session ID if a session has been established.
    #[must_use]
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// Return `true` when the shard has session credentials needed to send `RESUME`.
    #[must_use]
    pub const fn can_resume_session(&self) -> bool {
        self.session_id.is_some() && self.last_seq.is_some()
    }

    /// Build the full WebSocket dial URL with `?v=10&encoding=json` (and optional `&compress=...`).
    #[must_use]
    pub fn connect_url(&self) -> String {
        let base = if self.can_resume_session() {
            self.resume_gateway_url
                .as_deref()
                .unwrap_or(&self.config.gateway_url)
        } else {
            &self.config.gateway_url
        };
        format_gateway_url(base, self.config.compression)
    }

    /// Notify the FSM that the WebSocket connection has opened.
    pub fn on_connected(&mut self) {
        self.state = ShardState::AwaitingHello;
        self.awaiting_ack = false;
        self.pending_identify = false;
    }

    /// Process one decoded JSON Gateway payload at monotonic timestamp `now_ms`.
    #[expect(
        clippy::too_many_lines,
        reason = "handles every Gateway v10 opcode transition in one state machine step"
    )]
    pub fn on_payload(&mut self, payload: GatewayPayload, now_ms: u64) -> Vec<GatewayAction> {
        let mut actions = Vec::new();
        match payload.opcode() {
            GatewayOpcode::Hello => {
                let Some(raw_d) = payload.d else {
                    actions.push(GatewayAction::Fatal(GatewayError::MalformedPayload(
                        "HELLO missing `d`".to_owned(),
                    )));
                    return actions;
                };
                let hello: GatewayHello = match serde_json::from_value(raw_d) {
                    Ok(h) => h,
                    Err(err) => {
                        actions.push(GatewayAction::Fatal(GatewayError::MalformedPayload(
                            err.to_string(),
                        )));
                        return actions;
                    }
                };
                self.heartbeat_interval_ms = Some(hello.heartbeat_interval);
                self.awaiting_ack = false;
                let jitter = u64::from(self.config.initial_jitter_permille.clamp(1, 999));
                let first_delay = hello.heartbeat_interval.saturating_mul(jitter) / 1_000;
                actions.push(GatewayAction::ScheduleHeartbeat {
                    delay_ms: first_delay.max(1),
                });

                if let (Some(session_id), Some(seq)) = (&self.session_id, self.last_seq) {
                    let resume = GatewayResume {
                        token: self.config.token.clone(),
                        session_id: session_id.clone(),
                        seq,
                    };
                    let frame = json!({
                        "op": GatewayOpcode::Resume.as_u8(),
                        "d": resume,
                    })
                    .to_string();
                    self.state = ShardState::Resuming;
                    self.record_outbound(now_ms);
                    actions.push(GatewayAction::SendText(frame));
                } else {
                    self.state = ShardState::Identifying;
                    self.pending_identify = true;
                    actions.push(GatewayAction::WaitIdentifySlot);
                }
            }
            GatewayOpcode::Heartbeat => {
                actions.push(self.build_heartbeat_action(now_ms));
            }
            GatewayOpcode::HeartbeatAck => {
                self.awaiting_ack = false;
                let latency_ms = self
                    .last_heartbeat_sent_ms
                    .map_or(0, |sent| now_ms.saturating_sub(sent));
                actions.push(GatewayAction::Emit(GatewayEvent::HeartbeatAck {
                    latency_ms,
                }));
            }
            GatewayOpcode::Dispatch => {
                if let Some(seq) = payload.s {
                    self.last_seq = Some(seq);
                }
                let seq = self.last_seq.unwrap_or(0);
                let Some(kind) = payload.dispatch_kind() else {
                    return actions;
                };
                let data = payload.d.unwrap_or(Value::Null);
                if matches!(kind, GatewayDispatchKind::Ready) {
                    if let Ok(ready) = serde_json::from_value::<GatewayReady>(data.clone()) {
                        self.session_id = Some(ready.session_id.clone());
                        self.resume_gateway_url = Some(ready.resume_gateway_url.clone());
                        self.state = ShardState::Connected;
                        actions.push(GatewayAction::Emit(GatewayEvent::Ready(Box::new(ready))));
                    }
                } else if matches!(kind, GatewayDispatchKind::Resumed) {
                    self.state = ShardState::Connected;
                    actions.push(GatewayAction::Emit(GatewayEvent::Resumed));
                }
                actions.push(GatewayAction::Emit(GatewayEvent::Dispatch {
                    kind,
                    seq,
                    data,
                }));
            }
            GatewayOpcode::Reconnect => {
                let resume = self.can_resume_session();
                let url = self.connect_url();
                self.state = ShardState::Disconnected;
                actions.push(GatewayAction::Reconnect {
                    url,
                    resume,
                    delay_ms: 500,
                    reason: ReconnectReason::ServerRequested,
                });
            }
            GatewayOpcode::InvalidSession => {
                let resumable = payload.d.and_then(|v| v.as_bool()).unwrap_or(false);
                if !resumable {
                    self.clear_session();
                }
                let resume = resumable && self.can_resume_session();
                let url = self.connect_url();
                self.state = ShardState::Disconnected;
                actions.push(GatewayAction::Reconnect {
                    url,
                    resume,
                    delay_ms: if resumable { 500 } else { 2_500 },
                    reason: ReconnectReason::InvalidSession,
                });
            }
            _ => {}
        }
        actions
    }

    /// Called by the driver once [`crate::ShardCoordinator`] grants an `IDENTIFY` slot.
    pub fn on_identify_slot_granted(&mut self, now_ms: u64) -> Vec<GatewayAction> {
        if !self.pending_identify {
            return Vec::new();
        }
        self.pending_identify = false;
        let identify = GatewayIdentify {
            token: self.config.token.clone(),
            intents: self.config.intents,
            properties: self.config.properties.clone(),
            shard: Some(self.config.shard.as_pair()),
            large_threshold: self.config.large_threshold,
            compress: Some(false),
        };
        let frame = json!({
            "op": GatewayOpcode::Identify.as_u8(),
            "d": identify,
        })
        .to_string();
        self.record_outbound(now_ms);
        vec![GatewayAction::SendText(frame)]
    }

    /// Called when the scheduled heartbeat timer fires at `now_ms`.
    pub fn on_heartbeat_tick(&mut self, now_ms: u64) -> Vec<GatewayAction> {
        if self.awaiting_ack {
            // Missed ACK -> zombie connection; reconnect and resume!
            let resume = self.can_resume_session();
            let url = self.connect_url();
            self.state = ShardState::Disconnected;
            self.awaiting_ack = false;
            return vec![GatewayAction::Reconnect {
                url,
                resume,
                delay_ms: 250,
                reason: ReconnectReason::ZombieConnection,
            }];
        }
        let mut actions = vec![self.build_heartbeat_action(now_ms)];
        if let Some(interval) = self.heartbeat_interval_ms {
            actions.push(GatewayAction::ScheduleHeartbeat { delay_ms: interval });
        }
        actions
    }

    /// Handle WebSocket closure (with optional Discord close code `4000..=4014`).
    pub fn on_closed(&mut self, code: Option<u16>) -> Vec<GatewayAction> {
        let parsed = code.map(GatewayCloseCode::from_u16);
        if let Some(cc) = parsed {
            if !cc.should_reconnect() {
                self.clear_session();
                self.state = ShardState::FatalClosed(cc);
                return vec![GatewayAction::Fatal(GatewayError::FatalClose(cc))];
            }
            if !cc.can_resume() {
                self.clear_session();
            }
        }
        let resume = self.can_resume_session();
        let url = self.connect_url();
        self.state = ShardState::Disconnected;
        self.awaiting_ack = false;
        self.pending_identify = false;
        vec![GatewayAction::Reconnect {
            url,
            resume,
            delay_ms: 1_000,
            reason: ReconnectReason::SocketClosed(parsed),
        }]
    }

    /// Enqueue an outbound Gateway command (e.g. `PRESENCE_UPDATE`, `VOICE_STATE_UPDATE`,
    /// `REQUEST_GUILD_MEMBERS`) subject to Discord's 120/60s rate limit while preserving
    /// reserved heartbeat headroom.
    pub fn prepare_outbound_command(
        &mut self,
        opcode: GatewayOpcode,
        data: &Value,
        now_ms: u64,
    ) -> Result<GatewayAction, GatewayError> {
        self.prune_outbound(now_ms);
        let max_user = self
            .config
            .outbound_limit
            .limit_per_minute
            .saturating_sub(self.config.outbound_limit.reserved_for_heartbeat);
        if self.outbound_sent_ms.len() >= max_user {
            let wait_ms = self.outbound_sent_ms.front().map_or(1_000, |&oldest| {
                oldest
                    .saturating_add(OUTBOUND_WINDOW_MS)
                    .saturating_sub(now_ms)
                    .max(1)
            });
            return Err(GatewayError::OutboundRateLimited { wait_ms });
        }
        self.record_outbound(now_ms);
        let frame = json!({
            "op": opcode.as_u8(),
            "d": data,
        })
        .to_string();
        Ok(GatewayAction::SendText(frame))
    }

    fn build_heartbeat_action(&mut self, now_ms: u64) -> GatewayAction {
        self.awaiting_ack = true;
        self.last_heartbeat_sent_ms = Some(now_ms);
        self.record_outbound(now_ms);
        let frame = json!({
            "op": GatewayOpcode::Heartbeat.as_u8(),
            "d": self.last_seq,
        })
        .to_string();
        GatewayAction::SendText(frame)
    }

    fn clear_session(&mut self) {
        self.session_id = None;
        self.resume_gateway_url = None;
        self.last_seq = None;
    }

    fn prune_outbound(&mut self, now_ms: u64) {
        let cutoff = now_ms.saturating_sub(OUTBOUND_WINDOW_MS);
        while self
            .outbound_sent_ms
            .front()
            .is_some_and(|&ts| ts <= cutoff)
        {
            self.outbound_sent_ms.pop_front();
        }
    }

    fn record_outbound(&mut self, now_ms: u64) {
        self.prune_outbound(now_ms);
        self.outbound_sent_ms.push_back(now_ms);
    }
}

fn format_gateway_url(base: &str, compression: TransportCompression) -> String {
    let mut url = if base.contains('?') {
        format!("{base}&v={GATEWAY_VERSION}&encoding=json")
    } else {
        let trimmed = base.trim_end_matches('/');
        format!("{trimmed}/?v={GATEWAY_VERSION}&encoding=json")
    };
    if let Some(param) = compression.query_param() {
        url.push_str("&compress=");
        url.push_str(param);
    }
    url
}
