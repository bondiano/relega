//! Discord Audio & Video End-to-End Encryption (DAVE) protocol bridge, binary Voice Gateway
//! v8 framing (`op: 25..=30`), and DAVE supplemental-data media frame codec (`0xFAFA`).
//!
//! Reference: Discord DAVE Protocol v1 specification (`https://daveprotocol.com/`).

use aes_gcm::aead::AeadInPlace;
use aes_gcm::{Aes128Gcm, KeyInit as _, Nonce as AesNonce};
use relega_discord_types::{ChannelId, UserId, VoiceOpcode};
use subtle::ConstantTimeEq as _;
use thiserror::Error;

use crate::udp::OPUS_SILENCE_FRAME;

/// DAVE Protocol version 1 (`max_dave_protocol_version: 1` in Voice `Identify`).
pub const DAVE_PROTOCOL_VERSION_1: u16 = 1;
/// Two-byte DAVE media frame magic marker (`0xFAFA`) trailing every E2EE media frame.
pub const DAVE_MAGIC_MARKER: [u8; 2] = [0xFA, 0xFA];
/// Truncated AES-128-GCM authentication tag size mandated by DAVE (8 bytes = 64 bits).
pub const DAVE_TRUNCATED_TAG_LEN: usize = 8;

/// Errors produced by DAVE binary framing, media encryption, or MLS state transitions.
#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum DaveError {
    /// Binary Voice Gateway frame was truncated or had an invalid opcode.
    #[error("malformed DAVE binary gateway frame: {0}")]
    InvalidGatewayFrame(String),
    /// Media frame did not carry a valid `0xFAFA` DAVE footer or ULEB128 encoding.
    #[error("malformed DAVE media frame: {0}")]
    InvalidMediaFrame(String),
    /// AES-128-GCM tag verification failed.
    #[error("DAVE media authentication failed")]
    AuthenticationFailed,
    /// MLS commit or welcome could not be verified for the requested transition.
    #[error("DAVE MLS transition {transition_id} rejected: {reason}")]
    InvalidMlsTransition {
        /// Discord Voice Gateway transition ID that failed.
        transition_id: u16,
        /// Human-readable diagnostic reason.
        reason: String,
    },
}

/// Decoded binary frame exchanged over Discord Voice Gateway v8 for DAVE MLS opcodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DaveBinaryFrame {
    /// Server -> Client (`op: 25`): MLS external sender public key & credential.
    ExternalSender {
        /// Voice gateway sequence number.
        seq: u16,
        /// Raw TLS-serialized `ExternalSender` payload.
        payload: Vec<u8>,
    },
    /// Client -> Server (`op: 26`): Client's MLS `KeyPackage`.
    KeyPackage {
        /// Raw TLS-serialized `KeyPackage`.
        payload: Vec<u8>,
    },
    /// Server -> Client (`op: 27`): MLS add/remove proposals batch.
    Proposals {
        /// Voice gateway sequence number.
        seq: u16,
        /// Operation type (`0` = append, `1` = revoke).
        operation_type: u8,
        /// Raw proposal bytes or proposal reference list.
        payload: Vec<u8>,
    },
    /// Client -> Server (`op: 28`): MLS `Commit` + optional `Welcome` bytes.
    CommitWelcome {
        /// Raw commit (and optional welcome) payload.
        payload: Vec<u8>,
    },
    /// Server -> Client (`op: 29`): Announced MLS commit bound to `transition_id`.
    AnnounceCommitTransition {
        /// Voice gateway sequence number.
        seq: u16,
        /// Transition identifier echoed in `op: 23` (`TransitionReady`) or `op: 31`.
        transition_id: u16,
        /// Raw MLS commit bytes.
        commit: Vec<u8>,
    },
    /// Server -> Client (`op: 30`): MLS `Welcome` inviting this client into a group epoch.
    Welcome {
        /// Voice gateway sequence number.
        seq: u16,
        /// Transition identifier echoed in `op: 23` (`TransitionReady`) or `op: 31`.
        transition_id: u16,
        /// Raw MLS welcome bytes.
        welcome: Vec<u8>,
    },
}

impl DaveBinaryFrame {
    /// Decode a server-to-client binary Voice Gateway v8 frame (`[u16 seq][u8 op][payload...]`).
    pub fn decode_server_frame(bytes: &[u8]) -> Result<Self, DaveError> {
        if bytes.len() < 3 {
            return Err(DaveError::InvalidGatewayFrame(String::from(
                "server binary frame shorter than 3 bytes",
            )));
        }
        let seq = u16::from_be_bytes([bytes[0], bytes[1]]);
        let op = bytes[2];
        let body = &bytes[3..];
        match VoiceOpcode::from_u8(op) {
            VoiceOpcode::DaveMlsExternalSender => Ok(Self::ExternalSender {
                seq,
                payload: body.to_vec(),
            }),
            VoiceOpcode::DaveMlsProposals => {
                let (&operation_type, rest) = body.split_first().ok_or_else(|| {
                    DaveError::InvalidGatewayFrame(String::from(
                        "proposals frame missing operation_type byte",
                    ))
                })?;
                Ok(Self::Proposals {
                    seq,
                    operation_type,
                    payload: rest.to_vec(),
                })
            }
            VoiceOpcode::DaveMlsAnnounceCommitTransition => {
                if body.len() < 2 {
                    return Err(DaveError::InvalidGatewayFrame(String::from(
                        "announce commit frame missing transition_id",
                    )));
                }
                let transition_id = u16::from_be_bytes([body[0], body[1]]);
                Ok(Self::AnnounceCommitTransition {
                    seq,
                    transition_id,
                    commit: body[2..].to_vec(),
                })
            }
            VoiceOpcode::DaveMlsWelcome => {
                if body.len() < 2 {
                    return Err(DaveError::InvalidGatewayFrame(String::from(
                        "welcome frame missing transition_id",
                    )));
                }
                let transition_id = u16::from_be_bytes([body[0], body[1]]);
                Ok(Self::Welcome {
                    seq,
                    transition_id,
                    welcome: body[2..].to_vec(),
                })
            }
            _ => Err(DaveError::InvalidGatewayFrame(format!(
                "unexpected server binary opcode {op}"
            ))),
        }
    }

    /// Encode a client-to-server binary Voice Gateway v8 frame (`[u8 op][payload...]`).
    #[must_use]
    pub fn encode_client_frame(&self) -> Option<Vec<u8>> {
        match self {
            Self::KeyPackage { payload } => {
                let mut out = Vec::with_capacity(1 + payload.len());
                out.push(26);
                out.extend_from_slice(payload);
                Some(out)
            }
            Self::CommitWelcome { payload } => {
                let mut out = Vec::with_capacity(1 + payload.len());
                out.push(28);
                out.extend_from_slice(payload);
                Some(out)
            }
            _ => None,
        }
    }
}

/// Pluggable DAVE MLS group session interface driven by [`crate::VoiceGatewayFsm`].
///
/// Implement this trait with an MLS provider (such as `davey` or a custom `OpenMLS` backend)
/// to plug full MLS key agreement into Relega's pure-Rust Voice Gateway v8 state machine.
pub trait DaveSession: Send {
    /// Initialize or reset the MLS group for `(channel_id, self_user_id, protocol_version)` and
    /// return the client's serialized MLS `KeyPackage` (`op: 26`).
    fn reinit_epoch(
        &mut self,
        protocol_version: u16,
        epoch: u64,
        channel_id: ChannelId,
        self_user_id: UserId,
    ) -> Result<Vec<u8>, DaveError>;

    /// Install the voice server's MLS external sender (`op: 25`).
    fn set_external_sender(&mut self, external_sender: &[u8]) -> Result<(), DaveError>;

    /// Process MLS proposals (`op: 27`), optionally returning a `Commit [+ Welcome]` (`op: 28`).
    fn process_proposals(
        &mut self,
        operation_type: u8,
        proposals: &[u8],
    ) -> Result<Option<Vec<u8>>, DaveError>;

    /// Process an announced MLS commit (`op: 29`) staged for `transition_id`.
    fn process_commit(&mut self, transition_id: u16, commit: &[u8]) -> Result<(), DaveError>;

    /// Process an MLS welcome (`op: 30`) staged for `transition_id`.
    fn process_welcome(&mut self, transition_id: u16, welcome: &[u8]) -> Result<(), DaveError>;

    /// Stage an upcoming protocol transition (`op: 21`, including downgrade to version `0`).
    fn prepare_transition(
        &mut self,
        transition_id: u16,
        protocol_version: u16,
    ) -> Result<(), DaveError>;

    /// Activate the staged transition (`op: 22`), swapping active send/receive media ratchets.
    fn execute_transition(&mut self, transition_id: u16) -> Result<(), DaveError>;

    /// Current active DAVE protocol version (`0` = transport-only / passthrough, `1` = E2EE active).
    fn active_protocol_version(&self) -> u16;
}

/// Deterministic in-memory [`DaveSession`] implementation for testing Voice Gateway v8 DAVE
/// upgrade/downgrade/epoch transitions without an external MLS crate.
#[derive(Clone, Debug, Default)]
pub struct StaticKeyDaveSession {
    active_version: u16,
    pending: Option<(u16, u16)>,
    epoch: u64,
    external_sender: Option<Vec<u8>>,
    reject_next_commit: bool,
}

impl StaticKeyDaveSession {
    /// Construct a new test session starting at protocol version `0`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            active_version: 0,
            pending: None,
            epoch: 0,
            external_sender: None,
            reject_next_commit: false,
        }
    }

    /// Force the next commit/welcome to fail so `op: 31` (`DaveMlsInvalidCommitWelcome`) recovery can be tested.
    pub fn reject_next_commit(&mut self) {
        self.reject_next_commit = true;
    }

    /// Return the latest epoch number initialized via `op: 24`.
    #[must_use]
    pub const fn epoch(&self) -> u64 {
        self.epoch
    }
}

impl DaveSession for StaticKeyDaveSession {
    fn reinit_epoch(
        &mut self,
        protocol_version: u16,
        epoch: u64,
        channel_id: ChannelId,
        self_user_id: UserId,
    ) -> Result<Vec<u8>, DaveError> {
        self.epoch = epoch;
        self.pending = Some((0, protocol_version));
        let mut kp = Vec::with_capacity(24);
        kp.extend_from_slice(&protocol_version.to_be_bytes());
        kp.extend_from_slice(&epoch.to_be_bytes());
        kp.extend_from_slice(&channel_id.get().to_be_bytes());
        kp.extend_from_slice(&self_user_id.get().to_be_bytes());
        Ok(kp)
    }

    fn set_external_sender(&mut self, external_sender: &[u8]) -> Result<(), DaveError> {
        self.external_sender = Some(external_sender.to_vec());
        Ok(())
    }

    fn process_proposals(
        &mut self,
        operation_type: u8,
        proposals: &[u8],
    ) -> Result<Option<Vec<u8>>, DaveError> {
        if proposals.is_empty() {
            return Ok(None);
        }
        let mut out = Vec::with_capacity(1 + proposals.len());
        out.push(operation_type);
        out.extend_from_slice(proposals);
        Ok(Some(out))
    }

    fn process_commit(&mut self, transition_id: u16, commit: &[u8]) -> Result<(), DaveError> {
        if self.reject_next_commit || commit.is_empty() {
            self.reject_next_commit = false;
            return Err(DaveError::InvalidMlsTransition {
                transition_id,
                reason: String::from("commit verification failed"),
            });
        }
        self.pending = Some((transition_id, DAVE_PROTOCOL_VERSION_1));
        Ok(())
    }

    fn process_welcome(&mut self, transition_id: u16, welcome: &[u8]) -> Result<(), DaveError> {
        if self.reject_next_commit || welcome.is_empty() {
            self.reject_next_commit = false;
            return Err(DaveError::InvalidMlsTransition {
                transition_id,
                reason: String::from("welcome verification failed"),
            });
        }
        self.pending = Some((transition_id, DAVE_PROTOCOL_VERSION_1));
        Ok(())
    }

    fn prepare_transition(
        &mut self,
        transition_id: u16,
        protocol_version: u16,
    ) -> Result<(), DaveError> {
        self.pending = Some((transition_id, protocol_version));
        Ok(())
    }

    fn execute_transition(&mut self, transition_id: u16) -> Result<(), DaveError> {
        if let Some((pending_id, ver)) = self.pending
            && pending_id == transition_id
        {
            self.active_version = ver;
            self.pending = None;
        }
        Ok(())
    }

    fn active_protocol_version(&self) -> u16 {
        self.active_version
    }
}

/// Parsed DAVE media frame supplemental-data footer (`[tag:8][uleb128 nonce][ranges...][size:1][0xFAFA]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaveSupplementalFooter {
    /// Truncated 8-byte AES-128-GCM tag.
    pub tag: [u8; DAVE_TRUNCATED_TAG_LEN],
    /// Truncated ULEB128 nonce counter.
    pub nonce: u32,
    /// Unencrypted byte `(offset, length)` ranges inside the frame.
    pub unencrypted_ranges: Vec<(u64, u64)>,
}

fn encode_uleb128(mut value: u64, out: &mut Vec<u8>) {
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn decode_uleb128(input: &[u8]) -> Result<(u64, usize), DaveError> {
    let mut result: u64 = 0;
    let mut shift = 0_u32;
    for (idx, &byte) in input.iter().enumerate() {
        if shift >= 64 {
            return Err(DaveError::InvalidMediaFrame(String::from(
                "ULEB128 overflow",
            )));
        }
        result |= u64::from(byte & 0x7F) << shift;
        if (byte & 0x80) == 0 {
            return Ok((result, idx + 1));
        }
        shift += 7;
    }
    Err(DaveError::InvalidMediaFrame(String::from(
        "truncated ULEB128 varint",
    )))
}

/// Pure-Rust DAVE v1 media frame cipher implementing AES-128-GCM with truncated 8-byte tags,
/// ULEB128 nonces, and `0xFAFA` supplemental-data framing for Opus audio.
pub struct DaveMediaCipher {
    key: [u8; 16],
    nonce_counter: u32,
}

impl DaveMediaCipher {
    /// Create a DAVE v1 media cipher from a 16-byte MLS-derived per-sender epoch key.
    #[must_use]
    pub const fn new(key: [u8; 16]) -> Self {
        Self {
            key,
            nonce_counter: 0,
        }
    }

    /// Encrypt an Opus audio frame under DAVE v1.
    ///
    /// Per the DAVE specification, Discord's 3-byte Opus silence frame (`[0xF8, 0xFF, 0xFE]`)
    /// is passed through unencrypted so media servers can still perform comfort silence suppression.
    pub fn encrypt_opus(&mut self, opus_frame: &[u8]) -> Result<Vec<u8>, DaveError> {
        if opus_frame == OPUS_SILENCE_FRAME {
            return Ok(opus_frame.to_vec());
        }
        let nonce_val = self.nonce_counter;
        self.nonce_counter = self.nonce_counter.wrapping_add(1);
        let mut nonce = [0_u8; 12];
        nonce[8..12].copy_from_slice(&nonce_val.to_be_bytes());

        let cipher =
            Aes128Gcm::new_from_slice(&self.key).map_err(|_| DaveError::AuthenticationFailed)?;
        let mut buf = opus_frame.to_vec();
        let full_tag = cipher
            .encrypt_in_place_detached(AesNonce::from_slice(&nonce), &[], &mut buf)
            .map_err(|_| DaveError::AuthenticationFailed)?;

        let mut footer = Vec::with_capacity(16);
        footer.extend_from_slice(&full_tag[..DAVE_TRUNCATED_TAG_LEN]);
        encode_uleb128(u64::from(nonce_val), &mut footer);
        let supp_size = u8::try_from(footer.len() + 3).map_err(|_| {
            DaveError::InvalidMediaFrame(String::from("supplemental data exceeds 255 bytes"))
        })?;
        footer.push(supp_size);
        footer.extend_from_slice(&DAVE_MAGIC_MARKER);

        buf.extend_from_slice(&footer);
        Ok(buf)
    }

    /// Decrypt a DAVE v1 Opus frame, verifying the `0xFAFA` magic marker and 8-byte truncated
    /// AES-128-GCM tag in constant time.
    pub fn decrypt_opus(&self, frame: &[u8]) -> Result<Vec<u8>, DaveError> {
        if frame == OPUS_SILENCE_FRAME {
            return Ok(frame.to_vec());
        }
        let (ciphertext, footer) = Self::split_frame(frame)?;
        let mut nonce = [0_u8; 12];
        nonce[8..12].copy_from_slice(&footer.nonce.to_be_bytes());
        let cipher =
            Aes128Gcm::new_from_slice(&self.key).map_err(|_| DaveError::AuthenticationFailed)?;
        let aes_nonce = AesNonce::from_slice(&nonce);
        // AES-GCM encryption uses AES-CTR which is its own inverse; recover candidate plaintext
        // then recompute the exact authentic 16-byte GHASH tag over the original ciphertext and
        // compare its leading 8 bytes in constant time.
        let mut plaintext = ciphertext.to_vec();
        let _ = cipher
            .encrypt_in_place_detached(aes_nonce, &[], &mut plaintext)
            .map_err(|_| DaveError::AuthenticationFailed)?;
        let mut verify_ct = plaintext.clone();
        let expected_tag = cipher
            .encrypt_in_place_detached(aes_nonce, &[], &mut verify_ct)
            .map_err(|_| DaveError::AuthenticationFailed)?;
        if !bool::from(expected_tag[..DAVE_TRUNCATED_TAG_LEN].ct_eq(&footer.tag)) {
            return Err(DaveError::AuthenticationFailed);
        }
        Ok(plaintext)
    }

    /// Split a DAVE-framed packet into `(ciphertext, parsed_footer)`.
    pub fn split_frame(frame: &[u8]) -> Result<(&[u8], DaveSupplementalFooter), DaveError> {
        if frame.len() < DAVE_TRUNCATED_TAG_LEN + 4 {
            return Err(DaveError::InvalidMediaFrame(String::from(
                "frame too short for DAVE footer",
            )));
        }
        let magic_pos = frame.len() - 2;
        if frame[magic_pos..] != DAVE_MAGIC_MARKER {
            return Err(DaveError::InvalidMediaFrame(String::from(
                "missing 0xFAFA DAVE magic marker",
            )));
        }
        let supp_size = usize::from(frame[magic_pos - 1]);
        if supp_size < DAVE_TRUNCATED_TAG_LEN + 4 || supp_size > frame.len() {
            return Err(DaveError::InvalidMediaFrame(format!(
                "invalid DAVE supplemental size {supp_size}"
            )));
        }
        let supp_start = frame.len() - supp_size;
        let ciphertext = &frame[..supp_start];
        let supp = &frame[supp_start..magic_pos - 1];

        let mut tag = [0_u8; DAVE_TRUNCATED_TAG_LEN];
        tag.copy_from_slice(&supp[..DAVE_TRUNCATED_TAG_LEN]);
        let mut cursor = DAVE_TRUNCATED_TAG_LEN;
        let (nonce_u64, nlen) = decode_uleb128(&supp[cursor..])?;
        let nonce = u32::try_from(nonce_u64).map_err(|_| {
            DaveError::InvalidMediaFrame(String::from("DAVE nonce exceeds 32 bits"))
        })?;
        cursor += nlen;

        let mut unencrypted_ranges = Vec::new();
        while cursor < supp.len() {
            let (range_offset, offset_bytes) = decode_uleb128(&supp[cursor..])?;
            cursor += offset_bytes;
            let (range_len, len_bytes) = decode_uleb128(&supp[cursor..])?;
            cursor += len_bytes;
            unencrypted_ranges.push((range_offset, range_len));
        }

        Ok((
            ciphertext,
            DaveSupplementalFooter {
                tag,
                nonce,
                unencrypted_ranges,
            },
        ))
    }
}
