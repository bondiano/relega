//! Telegram Deep Links (`start`, `startgroup`, `startapp`), alphabet/length checks,
//! URL-safe base64 payload encoding, and `/start` extraction (`E1`: `AC-E1.1`).
//!
//! A decoded payload or ID from a deep link identifies a target only and never grants
//! authorization by itself.

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use relega_types::model::Message;
use thiserror::Error;

use crate::update::parse_command;

/// Telegram maximum length in ASCII characters for a deep link payload (`AC-E1.1`).
pub const MAX_DEEP_LINK_PAYLOAD_LEN: usize = 64;
/// Maximum raw byte length that encodes into 64 unpadded URL-safe base64 characters (`48 * 4 / 3 = 64`).
pub const MAX_ENCODED_RAW_BYTES: usize = 48;

/// Deep-link entry point parameter (`AC-E1.1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeepLinkKind {
    /// Private chat start parameter (`https://t.me/<bot>?start=<payload>`).
    Start,
    /// Add-to-group start parameter (`https://t.me/<bot>?startgroup=<payload>`).
    StartGroup,
    /// Direct Mini App start parameter (`https://t.me/<bot>?startapp=<payload>`).
    StartApp,
}

impl DeepLinkKind {
    /// Query parameter name used in `https://t.me/<bot>?<param>=<payload>`.
    #[must_use]
    pub const fn query_param(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::StartGroup => "startgroup",
            Self::StartApp => "startapp",
        }
    }
}

/// Validation and encoding/decoding failures for Telegram deep links (`AC-E1.1`).
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeepLinkError {
    /// Bot username is empty or contains invalid characters.
    #[error("invalid bot username `{username}`")]
    InvalidBotUsername {
        /// Supplied username.
        username: String,
    },
    /// Deep link payload cannot be empty (`len == 0`).
    #[error("deep link payload must not be empty")]
    EmptyPayload,
    /// Payload exceeds Telegram's 64-character limit (or 48 raw bytes before base64url encoding).
    #[error("deep link payload length {len} exceeds maximum {max}")]
    PayloadTooLong {
        /// Actual length (characters or raw bytes).
        len: usize,
        /// Permitted maximum.
        max: usize,
    },
    /// Payload contains a character outside Telegram's allowed `[A-Za-z0-9_-]` alphabet.
    #[error("deep link payload contains disallowed character `{ch}`")]
    InvalidCharacter {
        /// First invalid character encountered.
        ch: char,
    },
    /// Encoded base64url payload is corrupted (bad length, padding, or non-canonical trailing bits).
    #[error("corrupted base64url deep link payload")]
    CorruptedBase64Url,
    /// Decoded bytes are not valid UTF-8.
    #[error("decoded deep link payload is not valid UTF-8")]
    InvalidUtf8,
}

/// Validate a Telegram bot username (optional leading `@`, 1..=32 ASCII `[A-Za-z0-9_]`).
pub fn validate_bot_username(raw: &str) -> Result<&str, DeepLinkError> {
    let trimmed = raw.strip_prefix('@').unwrap_or(raw);
    let valid = !trimmed.is_empty()
        && trimmed.len() <= 32
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !valid {
        return Err(DeepLinkError::InvalidBotUsername {
            username: raw.to_owned(),
        });
    }
    Ok(trimmed)
}

/// Validate a raw Telegram deep-link payload against Telega/Telegram rules:
/// length `1..=64`, alphabet `[A-Za-z0-9_-]` (`AC-E1.1`).
pub fn validate_payload(payload: &str) -> Result<(), DeepLinkError> {
    if payload.is_empty() {
        return Err(DeepLinkError::EmptyPayload);
    }
    for ch in payload.chars() {
        if !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') {
            return Err(DeepLinkError::InvalidCharacter { ch });
        }
    }
    if payload.len() > MAX_DEEP_LINK_PAYLOAD_LEN {
        return Err(DeepLinkError::PayloadTooLong {
            len: payload.len(),
            max: MAX_DEEP_LINK_PAYLOAD_LEN,
        });
    }
    Ok(())
}

const B64URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Encode `bytes` (`1..=48` bytes) into unpadded RFC 4648 URL-safe base64 (`1..=64` chars) (`AC-E1.1`).
pub fn encode_payload_bytes(bytes: &[u8]) -> Result<String, DeepLinkError> {
    if bytes.is_empty() {
        return Err(DeepLinkError::EmptyPayload);
    }
    if bytes.len() > MAX_ENCODED_RAW_BYTES {
        return Err(DeepLinkError::PayloadTooLong {
            len: bytes.len(),
            max: MAX_ENCODED_RAW_BYTES,
        });
    }
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let (chunks, remainder) = bytes.as_chunks::<3>();
    for &[first, second, third] in chunks {
        let word = (u32::from(first) << 16) | (u32::from(second) << 8) | u32::from(third);
        out.push(B64URL_ALPHABET[((word >> 18) & 0x3f) as usize] as char);
        out.push(B64URL_ALPHABET[((word >> 12) & 0x3f) as usize] as char);
        out.push(B64URL_ALPHABET[((word >> 6) & 0x3f) as usize] as char);
        out.push(B64URL_ALPHABET[(word & 0x3f) as usize] as char);
    }
    if let [first] = remainder {
        let word = u32::from(*first) << 16;
        out.push(B64URL_ALPHABET[((word >> 18) & 0x3f) as usize] as char);
        out.push(B64URL_ALPHABET[((word >> 12) & 0x3f) as usize] as char);
    } else if let [first, second] = remainder {
        let word = (u32::from(*first) << 16) | (u32::from(*second) << 8);
        out.push(B64URL_ALPHABET[((word >> 18) & 0x3f) as usize] as char);
        out.push(B64URL_ALPHABET[((word >> 12) & 0x3f) as usize] as char);
        out.push(B64URL_ALPHABET[((word >> 6) & 0x3f) as usize] as char);
    }
    Ok(out)
}

/// Encode a UTF-8 string (including Unicode) into a valid unpadded base64url deep-link payload (`AC-E1.1`).
pub fn encode_payload_str(value: &str) -> Result<String, DeepLinkError> {
    encode_payload_bytes(value.as_bytes())
}

const fn b64url_val(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

/// Decode an unpadded RFC 4648 URL-safe base64 deep-link payload back to raw bytes (`AC-E1.1`).
///
/// Rejects empty inputs, payloads > 64 chars, invalid characters/padding, length `4k + 1`,
/// and non-canonical trailing bits.
pub fn decode_payload_bytes(encoded: &str) -> Result<Vec<u8>, DeepLinkError> {
    validate_payload(encoded)?;
    let bytes = encoded.as_bytes();
    if bytes.len() % 4 == 1 {
        return Err(DeepLinkError::CorruptedBase64Url);
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let (chunks, remainder) = bytes.as_chunks::<4>();
    for &[c0, c1, c2, c3] in chunks {
        let (Some(v0), Some(v1), Some(v2), Some(v3)) = (
            b64url_val(c0),
            b64url_val(c1),
            b64url_val(c2),
            b64url_val(c3),
        ) else {
            return Err(DeepLinkError::CorruptedBase64Url);
        };
        out.push((v0 << 2) | (v1 >> 4));
        out.push((v1 << 4) | (v2 >> 2));
        out.push((v2 << 6) | v3);
    }
    match remainder {
        [] => {}
        [c0, c1] => {
            let (Some(v0), Some(v1)) = (b64url_val(*c0), b64url_val(*c1)) else {
                return Err(DeepLinkError::CorruptedBase64Url);
            };
            if (v1 & 0x0f) != 0 {
                return Err(DeepLinkError::CorruptedBase64Url);
            }
            out.push((v0 << 2) | (v1 >> 4));
        }
        [c0, c1, c2] => {
            let (Some(v0), Some(v1), Some(v2)) =
                (b64url_val(*c0), b64url_val(*c1), b64url_val(*c2))
            else {
                return Err(DeepLinkError::CorruptedBase64Url);
            };
            if (v2 & 0x03) != 0 {
                return Err(DeepLinkError::CorruptedBase64Url);
            }
            out.push((v0 << 2) | (v1 >> 4));
            out.push((v1 << 4) | (v2 >> 2));
        }
        _ => return Err(DeepLinkError::CorruptedBase64Url),
    }
    Ok(out)
}

/// Decode a base64url deep-link payload back to UTF-8 text (`AC-E1.1`).
pub fn decode_payload_str(encoded: &str) -> Result<String, DeepLinkError> {
    let bytes = decode_payload_bytes(encoded)?;
    String::from_utf8(bytes).map_err(|_| DeepLinkError::InvalidUtf8)
}

/// Validated Telegram deep link (`https://t.me/<bot>?<kind>=<payload>`) (`AC-E1.1`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DeepLink {
    kind: DeepLinkKind,
    bot_username: String,
    payload: String,
    url: String,
}

impl DeepLink {
    /// Build and validate a Telegram deep link for `kind`, `bot_username`, and raw `payload`.
    pub fn new(
        kind: DeepLinkKind,
        bot_username: &str,
        payload: &str,
    ) -> Result<Self, DeepLinkError> {
        let username = validate_bot_username(bot_username)?;
        validate_payload(payload)?;
        let url = format!("https://t.me/{username}?{}={payload}", kind.query_param());
        Ok(Self {
            kind,
            bot_username: username.to_owned(),
            payload: payload.to_owned(),
            url,
        })
    }

    /// Build a `?start=<payload>` deep link (`AC-E1.1`).
    pub fn start(bot_username: &str, payload: &str) -> Result<Self, DeepLinkError> {
        Self::new(DeepLinkKind::Start, bot_username, payload)
    }

    /// Build a `?startgroup=<payload>` deep link (`AC-E1.1`).
    pub fn startgroup(bot_username: &str, payload: &str) -> Result<Self, DeepLinkError> {
        Self::new(DeepLinkKind::StartGroup, bot_username, payload)
    }

    /// Build a `?startapp=<payload>` deep link (`AC-E1.1`).
    pub fn startapp(bot_username: &str, payload: &str) -> Result<Self, DeepLinkError> {
        Self::new(DeepLinkKind::StartApp, bot_username, payload)
    }

    /// Build a deep link with an automatically base64url-encoded binary payload (`1..=48` bytes).
    pub fn encoded_bytes(
        kind: DeepLinkKind,
        bot_username: &str,
        raw_bytes: &[u8],
    ) -> Result<Self, DeepLinkError> {
        let encoded = encode_payload_bytes(raw_bytes)?;
        Self::new(kind, bot_username, &encoded)
    }

    /// Build a deep link with an automatically base64url-encoded UTF-8 string payload.
    pub fn encoded_str(
        kind: DeepLinkKind,
        bot_username: &str,
        raw_text: &str,
    ) -> Result<Self, DeepLinkError> {
        let encoded = encode_payload_str(raw_text)?;
        Self::new(kind, bot_username, &encoded)
    }

    /// Deep link entry kind.
    #[must_use]
    pub const fn kind(&self) -> DeepLinkKind {
        self.kind
    }

    /// Normalized bot username without leading `@`.
    #[must_use]
    pub fn bot_username(&self) -> &str {
        &self.bot_username
    }

    /// Validated payload string.
    #[must_use]
    pub fn payload(&self) -> &str {
        &self.payload
    }

    /// Full `https://t.me/...` URL string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.url
    }
}

impl fmt::Display for DeepLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.url)
    }
}

/// Extract a validated `/start` (or `/start@bot`) deep-link payload using P1 `parse_command` (`AC-E1.1`).
///
/// Returns `None` if the message is not a `/start` command, targets another bot, has no payload,
/// or carries an invalid deep-link payload.
#[must_use]
pub fn extract_start_payload<'a>(
    message: &'a Message,
    bot_username: Option<&str>,
) -> Option<&'a str> {
    let parsed = parse_command(message)?;
    if !parsed.matches_name("start") || !parsed.matches_bot(bot_username) {
        return None;
    }
    let payload = parsed.args.trim();
    validate_payload(payload).ok()?;
    Some(payload)
}
