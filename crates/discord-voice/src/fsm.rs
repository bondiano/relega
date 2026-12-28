//! Sans-I/O Discord Voice Gateway v8 state machine with DAVE E2EE opcodes `21..=31`,
//! v8 `seq_ack` heartbeating, AEAD mode negotiation, and close-code recovery.

use std::net::SocketAddr;
use std::time::Duration;

use relega_discord_types::{ChannelId, GuildId, UserId, VoiceCloseCode, VoiceOpcode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

use crate::dave::{DAVE_PROTOCOL_VERSION_1, DaveBinaryFrame, DaveError, DaveSession};

/// Discord Voice Gateway v8 URL query suffix.
pub const VOICE_GATEWAY_VERSION_QUERY: &str = "?v=8";

/// AEAD transport encryption modes supported by Discord Voice v8 (deprecated `xsalsa20_*` modes
/// are intentionally excluded and rejected).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VoiceTransportMode {
    /// `aead_xchacha20_poly1305_rtpsize` (preferred default).
    AeadXChaCha20Poly1305RtpSize,
    /// `aead_aes256_gcm_rtpsize` (hardware AES-NI accelerated).
    AeadAes256GcmRtpSize,
}

impl VoiceTransportMode {
    /// Discord wire mode name sent in `SelectProtocol`.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::AeadXChaCha20Poly1305RtpSize => "aead_xchacha20_poly1305_rtpsize",
            Self::AeadAes256GcmRtpSize => "aead_aes256_gcm_rtpsize",
        }
    }

    /// Parse a Discord wire mode string. Returns `None` for legacy/unknown modes.
    #[must_use]
    pub fn from_wire(s: &str) -> Option<Self> {
        match s {
            "aead_xchacha20_poly1305_rtpsize" => Some(Self::AeadXChaCha20Poly1305RtpSize),
            "aead_aes256_gcm_rtpsize" => Some(Self::AeadAes256GcmRtpSize),
            _ => None,
        }
    }

    /// Negotiate the best supported AEAD mode advertised in Voice `Ready.modes`.
    #[must_use]
    pub fn negotiate(offered: &[String]) -> Option<Self> {
        if offered
            .iter()
            .any(|m| m == Self::AeadXChaCha20Poly1305RtpSize.wire_name())
        {
            return Some(Self::AeadXChaCha20Poly1305RtpSize);
        }
        if offered
            .iter()
            .any(|m| m == Self::AeadAes256GcmRtpSize.wire_name())
        {
            return Some(Self::AeadAes256GcmRtpSize);
        }
        None
    }
}

/// Discord Voice `Speaking` bitflags (`op: 5`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SpeakingFlags(u8);

impl SpeakingFlags {
    /// Not speaking.
    pub const NONE: Self = Self(0);
    /// Normal transmission of voice audio (`1 << 0`).
    pub const MICROPHONE: Self = Self(1 << 0);
    /// Transmission of context audio for video (`1 << 1`).
    pub const SOUNDSHARE: Self = Self(1 << 1);
    /// Priority speaker (`1 << 2`).
    pub const PRIORITY: Self = Self(1 << 2);

    /// Raw wire bitmask.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }
}

/// Configuration for one guild Voice Gateway v8 connection.
#[derive(Clone, Debug)]
pub struct VoiceGatewayConfig {
    /// Guild snowflake (`server_id`).
    pub server_id: GuildId,
    /// Target voice channel snowflake (used for DAVE MLS group initialization).
    pub channel_id: ChannelId,
    /// Bot user snowflake (`user_id`).
    pub user_id: UserId,
    /// Voice session ID received from Discord Gateway `VOICE_STATE_UPDATE`.
    pub session_id: String,
    /// Voice token received from Discord Gateway `VOICE_SERVER_UPDATE`.
    pub token: String,
    /// Voice WebSocket endpoint host (e.g. `"rotterdam1234.discord.media"`).
    pub endpoint: String,
    /// Maximum supported DAVE protocol version (`1` = DAVE E2EE enabled, `0` = legacy transport only).
    pub max_dave_protocol_version: u16,
}

impl VoiceGatewayConfig {
    /// Format the Voice Gateway v8 WebSocket URL (`wss://<endpoint>/?v=8`).
    #[must_use]
    pub fn websocket_url(&self) -> String {
        let host = self
            .endpoint
            .trim()
            .trim_start_matches("wss://")
            .trim_start_matches("ws://")
            .trim_end_matches('/');
        format!("wss://{host}/{VOICE_GATEWAY_VERSION_QUERY}")
    }
}

/// Current phase of [`VoiceGatewayFsm`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoicePhase {
    /// Waiting for Voice `Hello` (`op: 8`).
    AwaitingHello,
    /// Sent `Identify` (`op: 0`) or `Resume` (`op: 7`), waiting for `Ready` (`op: 2`) or `Resumed` (`op: 9`).
    Identifying,
    /// Received `Ready` (`op: 2`), performing UDP IP discovery before `SelectProtocol` (`op: 1`).
    AwaitingIpDiscovery,
    /// Sent `SelectProtocol` (`op: 1`), waiting for `SessionDescription` (`op: 4`).
    AwaitingSessionDescription,
    /// Voice UDP transport + DAVE session active and ready for media.
    Connected,
    /// Terminal fatal close (e.g. `4017 DaveRequired` or `4014 Disconnected`).
    Closed,
}

/// Recovery policy derived from a Discord Voice Gateway WebSocket close code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceCloseAction {
    /// Reconnect and send `Resume` (`op: 7`).
    Resume,
    /// Reconnect with a fresh `Identify` (`op: 0`) using updated voice credentials.
    Reidentify,
    /// Channel disconnected / kicked (`4014`): do not reconnect automatically.
    Disconnected,
    /// Fatal: voice channel mandates DAVE E2EE (`4017`).
    FatalDaveRequired,
    /// Unrecoverable protocol/auth error.
    Fatal(u16),
}

/// Outbound command emitted by [`VoiceGatewayFsm`] for the driver to execute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceCommand {
    /// Send a UTF-8 JSON text frame on the Voice WebSocket.
    SendText(String),
    /// Send a raw binary DAVE MLS frame (`op: 26` or `op: 28`) on the Voice WebSocket.
    SendBinary(Vec<u8>),
    /// Schedule the periodic Voice heartbeat timer.
    SetHeartbeatInterval(Duration),
    /// Perform 74-byte UDP IP Discovery against `(voice_addr, ssrc)` and report via
    /// [`VoiceGatewayFsm::on_ip_discovered`].
    PerformIpDiscovery {
        /// Discord voice server UDP address (`ip:port`).
        voice_addr: SocketAddr,
        /// Assigned SSRC.
        ssrc: u32,
    },
    /// Close and reconnect the Voice WebSocket (zombied heartbeat or recoverable close).
    Reconnect {
        /// Whether to send `Resume` (`true`) or fresh `Identify` (`false`).
        resume: bool,
    },
}

/// High-level events yielded to the application by [`VoiceGatewayFsm`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceEvent {
    /// UDP transport session is established with negotiated AEAD mode and 32-byte key.
    SessionReady {
        /// Negotiated AEAD mode.
        mode: VoiceTransportMode,
        /// 32-byte AEAD transport key.
        secret_key: [u8; 32],
        /// Assigned SSRC.
        ssrc: u32,
        /// Initial DAVE protocol version (`0` or `1`).
        dave_protocol_version: u16,
    },
    /// Voice session resumed cleanly (`op: 9`).
    Resumed,
    /// DAVE protocol version changed (upgrade to `1` or downgrade to `0`).
    DaveProtocolChanged {
        /// Active DAVE protocol version after executing `transition_id`.
        protocol_version: u16,
        /// Transition identifier that completed.
        transition_id: u16,
    },
    /// Remote user changed speaking state (`op: 5`).
    UserSpeaking {
        /// User snowflake.
        user_id: UserId,
        /// Remote SSRC.
        ssrc: u32,
        /// Speaking bitmask.
        speaking: u8,
    },
    /// Remote user disconnected from the voice channel (`op: 13`).
    ClientDisconnected {
        /// User snowflake.
        user_id: UserId,
    },
}

/// Errors produced while driving [`VoiceGatewayFsm`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum VoiceError {
    /// Incoming JSON text payload was malformed.
    #[error("invalid Voice Gateway JSON payload: {0}")]
    Json(#[from] serde_json::Error),
    /// Server offered no supported AEAD transport encryption mode.
    #[error("voice server offered no supported AEAD transport encryption modes")]
    NoSupportedAeadMode,
    /// Server returned an invalid `secret_key` length or UDP endpoint address.
    #[error("invalid voice session parameter: {0}")]
    InvalidSessionData(String),
    /// DAVE binary framing or MLS session failure.
    #[error("DAVE error: {0}")]
    Dave(#[from] DaveError),
}

/// Sans-I/O Discord Voice Gateway v8 state machine with DAVE E2EE orchestration.
pub struct VoiceGatewayFsm<D: DaveSession> {
    config: VoiceGatewayConfig,
    dave: D,
    phase: VoicePhase,
    last_seq: Option<i64>,
    heartbeat_nonce: u64,
    awaiting_ack: bool,
    ssrc: Option<u32>,
    chosen_mode: Option<VoiceTransportMode>,
    can_resume: bool,
}

impl<D: DaveSession> VoiceGatewayFsm<D> {
    /// Construct a fresh Voice Gateway v8 state machine with a [`DaveSession`] provider.
    #[must_use]
    pub const fn new(config: VoiceGatewayConfig, dave: D) -> Self {
        Self {
            config,
            dave,
            phase: VoicePhase::AwaitingHello,
            last_seq: None,
            heartbeat_nonce: 1,
            awaiting_ack: false,
            ssrc: None,
            chosen_mode: None,
            can_resume: false,
        }
    }

    /// Current FSM phase.
    #[must_use]
    pub const fn phase(&self) -> VoicePhase {
        self.phase
    }

    /// Borrow the underlying [`DaveSession`].
    #[must_use]
    pub const fn dave(&self) -> &D {
        &self.dave
    }

    /// Mutably borrow the underlying [`DaveSession`].
    pub const fn dave_mut(&mut self) -> &mut D {
        &mut self.dave
    }

    /// Last acknowledged Voice Gateway v8 sequence number (`seq_ack`).
    #[must_use]
    pub const fn last_seq(&self) -> Option<i64> {
        self.last_seq
    }

    /// Feed a UTF-8 JSON text frame received from the Discord Voice WebSocket.
    pub fn on_text_frame(
        &mut self,
        text: &str,
    ) -> Result<(Vec<VoiceCommand>, Vec<VoiceEvent>), VoiceError> {
        let payload: Value = serde_json::from_str(text)?;
        if let Some(seq) = payload.get("seq").and_then(Value::as_i64) {
            self.last_seq = Some(seq);
        }
        let op_raw = payload
            .get("op")
            .and_then(Value::as_u64)
            .and_then(|v| u8::try_from(v).ok())
            .ok_or_else(|| VoiceError::InvalidSessionData(String::from("missing op")))?;
        let data = payload.get("d").unwrap_or(&Value::Null);
        let mut cmds = Vec::new();
        let mut events = Vec::new();

        match VoiceOpcode::from_u8(op_raw) {
            VoiceOpcode::Hello => self.handle_hello(data, &mut cmds)?,
            VoiceOpcode::Ready => self.handle_ready(data, &mut cmds)?,
            VoiceOpcode::SessionDescription => {
                self.handle_session_description(data, &mut cmds, &mut events)?;
            }
            VoiceOpcode::HeartbeatAck => {
                self.awaiting_ack = false;
            }
            VoiceOpcode::Resumed => {
                self.phase = VoicePhase::Connected;
                events.push(VoiceEvent::Resumed);
            }
            VoiceOpcode::Speaking => {
                if let (Some(uid), Some(ssrc), Some(speaking)) = (
                    data.get("user_id")
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse::<u64>().ok()),
                    data.get("ssrc").and_then(Value::as_u64),
                    data.get("speaking").and_then(Value::as_u64),
                ) {
                    events.push(VoiceEvent::UserSpeaking {
                        user_id: UserId::new(uid),
                        ssrc: u32::try_from(ssrc).unwrap_or(0),
                        speaking: u8::try_from(speaking).unwrap_or(0),
                    });
                }
            }
            VoiceOpcode::ClientDisconnect => {
                if let Some(uid) = data
                    .get("user_id")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    events.push(VoiceEvent::ClientDisconnected {
                        user_id: UserId::new(uid),
                    });
                }
            }
            VoiceOpcode::DavePrepareTransition => {
                let transition_id = parse_u16_field(data, "transition_id")?;
                let protocol_version = parse_u16_field(data, "protocol_version")?;
                self.dave
                    .prepare_transition(transition_id, protocol_version)?;
                if transition_id != 0 {
                    cmds.push(VoiceCommand::SendText(
                        json!({
                            "op": 23,
                            "d": { "transition_id": transition_id }
                        })
                        .to_string(),
                    ));
                }
            }
            VoiceOpcode::DaveExecuteTransition => {
                let transition_id = parse_u16_field(data, "transition_id")?;
                self.dave.execute_transition(transition_id)?;
                events.push(VoiceEvent::DaveProtocolChanged {
                    protocol_version: self.dave.active_protocol_version(),
                    transition_id,
                });
            }
            VoiceOpcode::DavePrepareEpoch => {
                let protocol_version = parse_u16_field(data, "protocol_version")?;
                let epoch = data
                    .get("epoch")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| VoiceError::InvalidSessionData(String::from("missing epoch")))?;
                if epoch == 1 {
                    let kp = self.dave.reinit_epoch(
                        protocol_version,
                        epoch,
                        self.config.channel_id,
                        self.config.user_id,
                    )?;
                    if let Some(bin) =
                        (DaveBinaryFrame::KeyPackage { payload: kp }).encode_client_frame()
                    {
                        cmds.push(VoiceCommand::SendBinary(bin));
                    }
                }
            }
            _ => {}
        }

        Ok((cmds, events))
    }

    /// Feed a binary DAVE MLS WebSocket frame (`op: 25, 27, 29, 30`) from Discord Voice Gateway v8.
    pub fn on_binary_frame(&mut self, bytes: &[u8]) -> Result<Vec<VoiceCommand>, VoiceError> {
        let frame = DaveBinaryFrame::decode_server_frame(bytes)?;
        let mut cmds = Vec::new();
        match frame {
            DaveBinaryFrame::ExternalSender { seq, payload } => {
                self.last_seq = Some(i64::from(seq));
                self.dave.set_external_sender(&payload)?;
            }
            DaveBinaryFrame::Proposals {
                seq,
                operation_type,
                payload,
            } => {
                self.last_seq = Some(i64::from(seq));
                if let Some(commit_welcome) =
                    self.dave.process_proposals(operation_type, &payload)?
                    && let Some(bin) = (DaveBinaryFrame::CommitWelcome {
                        payload: commit_welcome,
                    })
                    .encode_client_frame()
                {
                    cmds.push(VoiceCommand::SendBinary(bin));
                }
            }
            DaveBinaryFrame::AnnounceCommitTransition {
                seq,
                transition_id,
                commit,
            } => {
                self.last_seq = Some(i64::from(seq));
                if self.dave.process_commit(transition_id, &commit).is_ok() {
                    if transition_id != 0 {
                        cmds.push(VoiceCommand::SendText(
                            json!({ "op": 23, "d": { "transition_id": transition_id } })
                                .to_string(),
                        ));
                    }
                } else {
                    cmds.push(VoiceCommand::SendText(
                        json!({ "op": 31, "d": { "transition_id": transition_id } }).to_string(),
                    ));
                    let kp = self.dave.reinit_epoch(
                        DAVE_PROTOCOL_VERSION_1,
                        1,
                        self.config.channel_id,
                        self.config.user_id,
                    )?;
                    if let Some(bin) =
                        (DaveBinaryFrame::KeyPackage { payload: kp }).encode_client_frame()
                    {
                        cmds.push(VoiceCommand::SendBinary(bin));
                    }
                }
            }
            DaveBinaryFrame::Welcome {
                seq,
                transition_id,
                welcome,
            } => {
                self.last_seq = Some(i64::from(seq));
                if self.dave.process_welcome(transition_id, &welcome).is_ok() {
                    if transition_id != 0 {
                        cmds.push(VoiceCommand::SendText(
                            json!({ "op": 23, "d": { "transition_id": transition_id } })
                                .to_string(),
                        ));
                    }
                } else {
                    cmds.push(VoiceCommand::SendText(
                        json!({ "op": 31, "d": { "transition_id": transition_id } }).to_string(),
                    ));
                    let kp = self.dave.reinit_epoch(
                        DAVE_PROTOCOL_VERSION_1,
                        1,
                        self.config.channel_id,
                        self.config.user_id,
                    )?;
                    if let Some(bin) =
                        (DaveBinaryFrame::KeyPackage { payload: kp }).encode_client_frame()
                    {
                        cmds.push(VoiceCommand::SendBinary(bin));
                    }
                }
            }
            DaveBinaryFrame::KeyPackage { .. } | DaveBinaryFrame::CommitWelcome { .. } => {}
        }
        Ok(cmds)
    }

    /// Notify the FSM that UDP IP Discovery resolved our external `addr`, emitting `SelectProtocol` (`op: 1`).
    pub fn on_ip_discovered(
        &mut self,
        external_addr: SocketAddr,
    ) -> Result<VoiceCommand, VoiceError> {
        let mode = self.chosen_mode.ok_or(VoiceError::NoSupportedAeadMode)?;
        self.phase = VoicePhase::AwaitingSessionDescription;
        let payload = json!({
            "op": 1,
            "d": {
                "protocol": "udp",
                "data": {
                    "address": external_addr.ip().to_string(),
                    "port": external_addr.port(),
                    "mode": mode.wire_name(),
                }
            }
        });
        Ok(VoiceCommand::SendText(payload.to_string()))
    }

    /// Drive a heartbeat tick. If the previous heartbeat was never acknowledged, emits a zombie reconnect.
    pub fn on_heartbeat_tick(&mut self) -> VoiceCommand {
        if self.awaiting_ack {
            self.phase = VoicePhase::AwaitingHello;
            self.awaiting_ack = false;
            return VoiceCommand::Reconnect {
                resume: self.can_resume,
            };
        }
        let nonce = self.heartbeat_nonce;
        self.heartbeat_nonce = self.heartbeat_nonce.wrapping_add(1);
        self.awaiting_ack = true;
        let seq_ack = self.last_seq.unwrap_or(-1);
        VoiceCommand::SendText(
            json!({
                "op": 3,
                "d": {
                    "t": nonce,
                    "seq_ack": seq_ack,
                }
            })
            .to_string(),
        )
    }

    /// Build a Voice `Speaking` (`op: 5`) command for the currently negotiated SSRC.
    #[must_use]
    pub fn speaking_command(&self, flags: SpeakingFlags, delay_ms: u32) -> Option<VoiceCommand> {
        let ssrc = self.ssrc?;
        Some(VoiceCommand::SendText(
            json!({
                "op": 5,
                "d": {
                    "speaking": flags.bits(),
                    "delay": delay_ms,
                    "ssrc": ssrc,
                }
            })
            .to_string(),
        ))
    }

    /// Classify a Discord Voice WebSocket close code into a [`VoiceCloseAction`].
    pub fn on_close(&mut self, code: u16) -> VoiceCloseAction {
        let action = match VoiceCloseCode::from_u16(code) {
            VoiceCloseCode::DaveRequired => VoiceCloseAction::FatalDaveRequired,
            VoiceCloseCode::Disconnected => VoiceCloseAction::Disconnected,
            VoiceCloseCode::SessionNoLongerValid | VoiceCloseCode::SessionTimeout => {
                self.can_resume = false;
                VoiceCloseAction::Reidentify
            }
            VoiceCloseCode::VoiceServerCrashed | VoiceCloseCode::FailedToDecodePayload => {
                VoiceCloseAction::Resume
            }
            VoiceCloseCode::Unknown(_) if code < 4000 => VoiceCloseAction::Resume,
            _ => VoiceCloseAction::Fatal(code),
        };
        match action {
            VoiceCloseAction::Resume | VoiceCloseAction::Reidentify => {
                self.phase = VoicePhase::AwaitingHello;
                self.awaiting_ack = false;
            }
            VoiceCloseAction::Disconnected
            | VoiceCloseAction::FatalDaveRequired
            | VoiceCloseAction::Fatal(_) => {
                self.phase = VoicePhase::Closed;
            }
        }
        action
    }

    fn handle_hello(
        &mut self,
        data: &Value,
        cmds: &mut Vec<VoiceCommand>,
    ) -> Result<(), VoiceError> {
        let interval_ms = data
            .get("heartbeat_interval")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                VoiceError::InvalidSessionData(String::from("missing heartbeat_interval"))
            })?;
        cmds.push(VoiceCommand::SetHeartbeatInterval(Duration::from_millis(
            interval_ms,
        )));

        self.phase = VoicePhase::Identifying;
        self.awaiting_ack = false;
        if self.can_resume {
            cmds.push(VoiceCommand::SendText(
                json!({
                    "op": 7,
                    "d": {
                        "server_id": self.config.server_id.to_string(),
                        "session_id": self.config.session_id,
                        "token": self.config.token,
                        "seq_ack": self.last_seq.unwrap_or(-1),
                    }
                })
                .to_string(),
            ));
        } else {
            cmds.push(VoiceCommand::SendText(
                json!({
                    "op": 0,
                    "d": {
                        "server_id": self.config.server_id.to_string(),
                        "user_id": self.config.user_id.to_string(),
                        "session_id": self.config.session_id,
                        "token": self.config.token,
                        "max_dave_protocol_version": self.config.max_dave_protocol_version,
                    }
                })
                .to_string(),
            ));
        }
        Ok(())
    }

    fn handle_ready(
        &mut self,
        data: &Value,
        cmds: &mut Vec<VoiceCommand>,
    ) -> Result<(), VoiceError> {
        let ssrc_u64 = data
            .get("ssrc")
            .and_then(Value::as_u64)
            .ok_or_else(|| VoiceError::InvalidSessionData(String::from("missing ssrc")))?;
        let ssrc = u32::try_from(ssrc_u64)
            .map_err(|_| VoiceError::InvalidSessionData(String::from("ssrc overflow")))?;
        let ip_str = data
            .get("ip")
            .and_then(Value::as_str)
            .ok_or_else(|| VoiceError::InvalidSessionData(String::from("missing ip")))?;
        let port_u64 = data
            .get("port")
            .and_then(Value::as_u64)
            .ok_or_else(|| VoiceError::InvalidSessionData(String::from("missing port")))?;
        let port = u16::try_from(port_u64)
            .map_err(|_| VoiceError::InvalidSessionData(String::from("port overflow")))?;
        let ip = ip_str
            .parse()
            .map_err(|_| VoiceError::InvalidSessionData(format!("invalid ip `{ip_str}`")))?;

        let modes: Vec<String> = data
            .get("modes")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let chosen =
            VoiceTransportMode::negotiate(&modes).ok_or(VoiceError::NoSupportedAeadMode)?;

        self.ssrc = Some(ssrc);
        self.chosen_mode = Some(chosen);
        self.phase = VoicePhase::AwaitingIpDiscovery;
        cmds.push(VoiceCommand::PerformIpDiscovery {
            voice_addr: SocketAddr::new(ip, port),
            ssrc,
        });
        Ok(())
    }

    fn handle_session_description(
        &mut self,
        data: &Value,
        cmds: &mut Vec<VoiceCommand>,
        events: &mut Vec<VoiceEvent>,
    ) -> Result<(), VoiceError> {
        let mode_str = data
            .get("mode")
            .and_then(Value::as_str)
            .ok_or_else(|| VoiceError::InvalidSessionData(String::from("missing mode")))?;
        let mode =
            VoiceTransportMode::from_wire(mode_str).ok_or(VoiceError::NoSupportedAeadMode)?;

        let key_arr = data
            .get("secret_key")
            .and_then(Value::as_array)
            .ok_or_else(|| VoiceError::InvalidSessionData(String::from("missing secret_key")))?;
        if key_arr.len() != 32 {
            return Err(VoiceError::InvalidSessionData(format!(
                "expected 32-byte secret_key, got {}",
                key_arr.len()
            )));
        }
        let mut secret_key = [0_u8; 32];
        for (slot, val) in secret_key.iter_mut().zip(key_arr) {
            let b = val
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or_else(|| {
                    VoiceError::InvalidSessionData(String::from("secret_key byte out of range"))
                })?;
            *slot = b;
        }

        let dave_version = data
            .get("dave_protocol_version")
            .and_then(Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .unwrap_or(0);

        if dave_version > 0 {
            let kp = self.dave.reinit_epoch(
                dave_version,
                1,
                self.config.channel_id,
                self.config.user_id,
            )?;
            if let Some(bin) = (DaveBinaryFrame::KeyPackage { payload: kp }).encode_client_frame() {
                cmds.push(VoiceCommand::SendBinary(bin));
            }
        }

        let ssrc = self.ssrc.unwrap_or(0);
        self.phase = VoicePhase::Connected;
        self.can_resume = true;
        events.push(VoiceEvent::SessionReady {
            mode,
            secret_key,
            ssrc,
            dave_protocol_version: dave_version,
        });
        Ok(())
    }
}

fn parse_u16_field(data: &Value, name: &str) -> Result<u16, VoiceError> {
    data.get(name)
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok())
        .ok_or_else(|| VoiceError::InvalidSessionData(format!("missing or invalid `{name}`")))
}
