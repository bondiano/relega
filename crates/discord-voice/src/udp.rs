//! Discord Voice UDP IP Discovery, RTP packet framing, Opus packetizer, and AEAD
//! transport encryption (`aead_xchacha20_poly1305_rtpsize` & `aead_aes256_gcm_rtpsize`).

use std::net::{IpAddr, SocketAddr};
use std::str;

use aes_gcm::aead::{Aead as _, Payload as AesPayload};
use aes_gcm::{Aes256Gcm, KeyInit as _, Nonce as AesNonce};
use chacha20poly1305::aead::{Aead as _, KeyInit as _, Payload as ChaChaPayload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use thiserror::Error;

use crate::fsm::VoiceTransportMode;

/// Fixed byte length of a Discord UDP IP Discovery request/response packet.
pub const IP_DISCOVERY_PACKET_LEN: usize = 74;
/// Fixed base RTP header length in bytes (without CSRC or extension words).
pub const RTP_HEADER_LEN: usize = 12;
/// Standard Opus 20ms frame sample count at 48 kHz.
pub const OPUS_FRAME_SAMPLES: u32 = 960;
/// Discord Opus silence frame sent 5 times after stopping audio playback to avoid interpolation artifacts.
pub const OPUS_SILENCE_FRAME: [u8; 3] = [0xF8, 0xFF, 0xFE];
/// Discord Opus RTP payload type (`0x78` = 120).
pub const OPUS_PAYLOAD_TYPE: u8 = 0x78;

/// Errors returned by Discord UDP IP Discovery encoding/decoding.
#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum UdpDiscoveryError {
    /// Response packet was not 74 bytes long.
    #[error("invalid IP discovery packet length: {0} (expected 74)")]
    InvalidLength(usize),
    /// Packet type field did not equal `0x0002` (Response).
    #[error("unexpected IP discovery packet type: {0:#06x}")]
    UnexpectedType(u16),
    /// Address field did not contain a valid null-terminated UTF-8 IP address.
    #[error("invalid IP address in discovery response: {0}")]
    InvalidAddress(String),
}

/// Encode a 74-byte Discord UDP IP Discovery request for `ssrc`.
#[must_use]
pub fn encode_ip_discovery_request(ssrc: u32) -> [u8; IP_DISCOVERY_PACKET_LEN] {
    let mut pkt = [0_u8; IP_DISCOVERY_PACKET_LEN];
    // Type = 0x0001 (Request), Length = 70
    pkt[0..2].copy_from_slice(&1_u16.to_be_bytes());
    pkt[2..4].copy_from_slice(&70_u16.to_be_bytes());
    pkt[4..8].copy_from_slice(&ssrc.to_be_bytes());
    pkt
}

/// Decode a 74-byte Discord UDP IP Discovery response into `(ssrc, external_addr)`.
pub fn decode_ip_discovery_response(packet: &[u8]) -> Result<(u32, SocketAddr), UdpDiscoveryError> {
    if packet.len() != IP_DISCOVERY_PACKET_LEN {
        return Err(UdpDiscoveryError::InvalidLength(packet.len()));
    }
    let kind = u16::from_be_bytes([packet[0], packet[1]]);
    if kind != 2 {
        return Err(UdpDiscoveryError::UnexpectedType(kind));
    }
    let ssrc = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
    let ip_slice = &packet[8..72];
    let end = ip_slice
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(ip_slice.len());
    let ip_str = str::from_utf8(&ip_slice[..end])
        .map_err(|_| UdpDiscoveryError::InvalidAddress(String::from("non-UTF-8 IP field")))?;
    let ip: IpAddr = ip_str
        .parse()
        .map_err(|_| UdpDiscoveryError::InvalidAddress(ip_str.to_owned()))?;
    let port = u16::from_be_bytes([packet[72], packet[73]]);
    Ok((ssrc, SocketAddr::new(ip, port)))
}

/// Errors produced by RTP AEAD encryption/decryption.
#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum VoiceTransportError {
    /// Incoming UDP packet is too short to hold an RTP header, auth tag, and 4-byte nonce suffix.
    #[error("voice UDP packet too short ({0} bytes)")]
    PacketTooShort(usize),
    /// RTP header extension length exceeds packet bounds.
    #[error("malformed RTP header extension")]
    MalformedExtension,
    /// AEAD authentication or encryption failed.
    #[error("AEAD voice packet authentication failed")]
    CryptoFailed,
}

/// Decoded RTP audio packet header and plaintext Opus/DAVE payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RtpPacket {
    /// RTP payload type (normally [`OPUS_PAYLOAD_TYPE`]).
    pub payload_type: u8,
    /// 16-bit wrapping RTP sequence number.
    pub sequence: u16,
    /// 32-bit wrapping RTP timestamp (48 kHz sample clock).
    pub timestamp: u32,
    /// 32-bit synchronization source identifier.
    pub ssrc: u32,
    /// Optional raw RFC 5285 extension payload (profile + length + words).
    pub extension: Option<Vec<u8>>,
    /// Plaintext audio payload (Opus frame or DAVE-encrypted Opus frame).
    pub payload: Vec<u8>,
}

/// Stateful RTP AEAD cipher implementing Discord's `aead_xchacha20_poly1305_rtpsize`
/// and `aead_aes256_gcm_rtpsize` transport modes.
pub struct UdpTransportCipher {
    mode: VoiceTransportMode,
    secret_key: [u8; 32],
    nonce_counter: u32,
    rtp_sequence: u16,
    rtp_timestamp: u32,
    ssrc: u32,
}

impl UdpTransportCipher {
    /// Create a transport cipher initialized with Discord's 32-byte `SessionDescription` key.
    #[must_use]
    pub const fn new(mode: VoiceTransportMode, secret_key: [u8; 32], ssrc: u32) -> Self {
        Self {
            mode,
            secret_key,
            nonce_counter: 0,
            rtp_sequence: 0,
            rtp_timestamp: 0,
            ssrc,
        }
    }

    /// Active AEAD transport mode.
    #[must_use]
    pub const fn mode(&self) -> VoiceTransportMode {
        self.mode
    }

    /// Encrypt one 20ms Opus (or DAVE-wrapped Opus) audio frame into a wire-ready Discord UDP packet,
    /// advancing RTP sequence, RTP timestamp (`+960`), and the 32-bit monotonic nonce counter.
    pub fn seal_opus_frame(&mut self, opus_frame: &[u8]) -> Result<Vec<u8>, VoiceTransportError> {
        let seq = self.rtp_sequence;
        let ts = self.rtp_timestamp;
        self.rtp_sequence = self.rtp_sequence.wrapping_add(1);
        self.rtp_timestamp = self.rtp_timestamp.wrapping_add(OPUS_FRAME_SAMPLES);
        self.seal_packet(OPUS_PAYLOAD_TYPE, seq, ts, None, opus_frame)
    }

    /// Produce 5 consecutive encrypted Opus silence frames (`[0xF8, 0xFF, 0xFE]`) for clean stream stop.
    pub fn seal_silence_burst(&mut self) -> Result<[Vec<u8>; 5], VoiceTransportError> {
        let f0 = self.seal_opus_frame(&OPUS_SILENCE_FRAME)?;
        let f1 = self.seal_opus_frame(&OPUS_SILENCE_FRAME)?;
        let f2 = self.seal_opus_frame(&OPUS_SILENCE_FRAME)?;
        let f3 = self.seal_opus_frame(&OPUS_SILENCE_FRAME)?;
        let f4 = self.seal_opus_frame(&OPUS_SILENCE_FRAME)?;
        Ok([f0, f1, f2, f3, f4])
    }

    /// Seal an RTP packet using Discord's `rtpsize` layout:
    /// `unencrypted RTP header (+ 4-byte ext header) || AEAD(ext_body || payload) || 4-byte nonce`.
    pub fn seal_packet(
        &mut self,
        payload_type: u8,
        sequence: u16,
        timestamp: u32,
        extension: Option<&[u8]>,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, VoiceTransportError> {
        let nonce_val = self.nonce_counter;
        self.nonce_counter = self.nonce_counter.wrapping_add(1);
        let nonce_suffix = nonce_val.to_be_bytes();

        let has_ext = extension.is_some();
        let mut header = Vec::with_capacity(RTP_HEADER_LEN + 4);
        header.push(if has_ext { 0x90 } else { 0x80 });
        header.push(payload_type & 0x7F);
        header.extend_from_slice(&sequence.to_be_bytes());
        header.extend_from_slice(&timestamp.to_be_bytes());
        header.extend_from_slice(&self.ssrc.to_be_bytes());

        // Per Discord `rtpsize` spec, if an RFC 5285 extension is present, its first 4 bytes
        // (profile + length) remain unencrypted in AAD while extension data bytes are encrypted.
        let mut to_encrypt = Vec::with_capacity(plaintext.len() + extension.map_or(0, <[u8]>::len));
        if let Some(ext) = extension {
            if ext.len() < 4 || !ext.len().is_multiple_of(4) {
                return Err(VoiceTransportError::MalformedExtension);
            }
            header.extend_from_slice(&ext[..4]);
            to_encrypt.extend_from_slice(&ext[4..]);
        }
        to_encrypt.extend_from_slice(plaintext);

        let ciphertext = self.encrypt_raw(&header, &to_encrypt, nonce_suffix)?;
        let mut out = Vec::with_capacity(header.len() + ciphertext.len() + 4);
        out.extend_from_slice(&header);
        out.extend_from_slice(&ciphertext);
        out.extend_from_slice(&nonce_suffix);
        Ok(out)
    }

    /// Decrypt and authenticate a received Discord `rtpsize` UDP voice packet.
    pub fn open_packet(&self, packet: &[u8]) -> Result<RtpPacket, VoiceTransportError> {
        // Minimum: 12-byte RTP header + 16-byte AEAD tag + 4-byte nonce suffix = 32 bytes.
        if packet.len() < RTP_HEADER_LEN + 16 + 4 {
            return Err(VoiceTransportError::PacketTooShort(packet.len()));
        }
        let first = packet[0];
        let csrc_count = usize::from(first & 0x0F);
        let has_ext = (first & 0x10) != 0;
        let payload_type = packet[1] & 0x7F;
        let sequence = u16::from_be_bytes([packet[2], packet[3]]);
        let timestamp = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
        let ssrc = u32::from_be_bytes([packet[8], packet[9], packet[10], packet[11]]);

        let base_hdr_len = RTP_HEADER_LEN + csrc_count * 4;
        let aad_len = if has_ext {
            base_hdr_len + 4
        } else {
            base_hdr_len
        };
        if packet.len() < aad_len + 16 + 4 {
            return Err(VoiceTransportError::PacketTooShort(packet.len()));
        }

        let aad = &packet[..aad_len];
        let nonce_start = packet.len() - 4;
        let ciphertext = &packet[aad_len..nonce_start];
        let nonce_suffix = [
            packet[nonce_start],
            packet[nonce_start + 1],
            packet[nonce_start + 2],
            packet[nonce_start + 3],
        ];

        let mut decrypted = self.decrypt_raw(aad, ciphertext, nonce_suffix)?;
        let (extension, payload) = if has_ext {
            let ext_words = usize::from(u16::from_be_bytes([
                packet[base_hdr_len + 2],
                packet[base_hdr_len + 3],
            ]));
            let ext_body_len = ext_words * 4;
            if decrypted.len() < ext_body_len {
                return Err(VoiceTransportError::MalformedExtension);
            }
            let mut ext = Vec::with_capacity(4 + ext_body_len);
            ext.extend_from_slice(&packet[base_hdr_len..base_hdr_len + 4]);
            ext.extend_from_slice(&decrypted[..ext_body_len]);
            let rest = decrypted.split_off(ext_body_len);
            (Some(ext), rest)
        } else {
            (None, decrypted)
        };

        Ok(RtpPacket {
            payload_type,
            sequence,
            timestamp,
            ssrc,
            extension,
            payload,
        })
    }

    fn encrypt_raw(
        &self,
        aad: &[u8],
        plaintext: &[u8],
        nonce_suffix: [u8; 4],
    ) -> Result<Vec<u8>, VoiceTransportError> {
        match self.mode {
            VoiceTransportMode::AeadXChaCha20Poly1305RtpSize => {
                let cipher = XChaCha20Poly1305::new_from_slice(&self.secret_key)
                    .map_err(|_| VoiceTransportError::CryptoFailed)?;
                let mut nonce = [0_u8; 24];
                nonce[..4].copy_from_slice(&nonce_suffix);
                let xnonce = XNonce::from(nonce);
                cipher
                    .encrypt(
                        &xnonce,
                        ChaChaPayload {
                            msg: plaintext,
                            aad,
                        },
                    )
                    .map_err(|_| VoiceTransportError::CryptoFailed)
            }
            VoiceTransportMode::AeadAes256GcmRtpSize => {
                let cipher = Aes256Gcm::new_from_slice(&self.secret_key)
                    .map_err(|_| VoiceTransportError::CryptoFailed)?;
                let mut nonce = [0_u8; 12];
                nonce[..4].copy_from_slice(&nonce_suffix);
                cipher
                    .encrypt(
                        AesNonce::from_slice(&nonce),
                        AesPayload {
                            msg: plaintext,
                            aad,
                        },
                    )
                    .map_err(|_| VoiceTransportError::CryptoFailed)
            }
        }
    }

    fn decrypt_raw(
        &self,
        aad: &[u8],
        ciphertext: &[u8],
        nonce_suffix: [u8; 4],
    ) -> Result<Vec<u8>, VoiceTransportError> {
        match self.mode {
            VoiceTransportMode::AeadXChaCha20Poly1305RtpSize => {
                let cipher = XChaCha20Poly1305::new_from_slice(&self.secret_key)
                    .map_err(|_| VoiceTransportError::CryptoFailed)?;
                let mut nonce = [0_u8; 24];
                nonce[..4].copy_from_slice(&nonce_suffix);
                let xnonce = XNonce::from(nonce);
                cipher
                    .decrypt(
                        &xnonce,
                        ChaChaPayload {
                            msg: ciphertext,
                            aad,
                        },
                    )
                    .map_err(|_| VoiceTransportError::CryptoFailed)
            }
            VoiceTransportMode::AeadAes256GcmRtpSize => {
                let cipher = Aes256Gcm::new_from_slice(&self.secret_key)
                    .map_err(|_| VoiceTransportError::CryptoFailed)?;
                let mut nonce = [0_u8; 12];
                nonce[..4].copy_from_slice(&nonce_suffix);
                cipher
                    .decrypt(
                        AesNonce::from_slice(&nonce),
                        AesPayload {
                            msg: ciphertext,
                            aad,
                        },
                    )
                    .map_err(|_| VoiceTransportError::CryptoFailed)
            }
        }
    }
}
