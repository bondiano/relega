//! Discord Voice Gateway v8 and DAVE E2EE protocol types.

use alloc::string::String;
use alloc::vec::Vec;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::generated::gateway_info::VoiceOpcode;

/// Wire envelope for Discord Voice Gateway v8 WebSocket messages.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceGatewayPayload {
    /// Voice gateway opcode.
    pub op: u8,
    /// Optional payload body.
    #[serde(default)]
    pub d: Option<Value>,
    /// Optional voice sequence number (used by Voice Gateway v8 for resume & DAVE).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
}

impl VoiceGatewayPayload {
    /// Decode the numeric opcode into a typed [`VoiceOpcode`].
    #[must_use]
    pub const fn opcode(&self) -> VoiceOpcode {
        VoiceOpcode::from_u8(self.op)
    }
}

/// Transport encryption modes supported by Discord Voice Gateway v8.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum VoiceEncryptionMode {
    /// AEAD AES-256-GCM with RTP header as AAD and 4-byte nonce suffix.
    #[serde(rename = "aead_aes256_gcm_rtpsize")]
    AeadAes256GcmRtpSize,
    /// AEAD XChaCha20-Poly1305 with RTP header as AAD and 4-byte nonce suffix.
    #[serde(rename = "aead_xchacha20_poly1305_rtpsize")]
    AeadXChaCha20Poly1305RtpSize,
}

impl VoiceEncryptionMode {
    /// Wire identifier string negotiated during `SELECT_PROTOCOL`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AeadAes256GcmRtpSize => "aead_aes256_gcm_rtpsize",
            Self::AeadXChaCha20Poly1305RtpSize => "aead_xchacha20_poly1305_rtpsize",
        }
    }
}

/// Voice Gateway v8 `READY` (`op: 2`) payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceReady {
    /// Synchronization Source identifier for outbound RTP packets.
    pub ssrc: u32,
    /// Voice server UDP IP address.
    pub ip: String,
    /// Voice server UDP port.
    pub port: u16,
    /// Supported transport encryption mode names.
    pub modes: Vec<String>,
}

/// Voice Gateway v8 `SESSION_DESCRIPTION` (`op: 4`) payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceSessionDescription {
    /// Negotiated transport encryption mode.
    pub mode: String,
    /// 32-byte transport secret key for AEAD encryption.
    pub secret_key: Vec<u8>,
    /// Negotiated DAVE protocol version (`>= 1` when E2EE is active, `0` when disabled).
    #[serde(default)]
    pub dave_protocol_version: u16,
}

/// DAVE `PREPARE_TRANSITION` (`op: 21`) payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DavePrepareTransition {
    /// Target DAVE protocol version (`0` disables E2EE, `1` enables MLS E2EE).
    pub protocol_version: u16,
    /// Transition identifier acknowledged with `DAVE_TRANSITION_READY` (`op: 23`).
    pub transition_id: u16,
}

/// DAVE `EXECUTE_TRANSITION` (`op: 22`) payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaveExecuteTransition {
    /// Transition identifier to activate.
    pub transition_id: u16,
}

/// DAVE `PREPARE_EPOCH` (`op: 24`) payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DavePrepareEpoch {
    /// Protocol version for the upcoming MLS epoch.
    pub protocol_version: u16,
    /// Epoch number (`1` initiates a fresh MLS group).
    pub epoch: u64,
}
