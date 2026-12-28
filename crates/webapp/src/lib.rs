//! Telegram Mini Apps (`WebApp`) `initData` parsing, cryptographic verification,
//! and `answerWebAppQuery` helpers.
//!
//! The trust boundary is enforced by the Rust type system:
//! - [`InitData::parse`] decodes raw query-string payloads into an **unverified** [`InitData`].
//! - Only [`BotSecretVerifier::verify_at`] / [`BotSecretVerifier::verify`] or
//!   [`ThirdPartyVerifier::verify_at`] / [`ThirdPartyVerifier::verify`] can promote an
//!   [`InitData`] into a [`VerifiedInitData`].
//! - Protected handlers and [`answer_web_app_query`] accept [`VerifiedInitData`], so passing
//!   an unverified [`InitData`] fails to compile.
//! - Bot tokens, raw `initData` strings, `hash`, and `signature` values are held in
//!   redacted fields and never appear in `Debug`, `Display`, error messages, or tracing
//!   events.

use std::collections::BTreeMap;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signature, VerifyingKey};
use hmac::{Hmac, KeyInit as _, Mac as _};
use relega_client::Execute;
use relega_client::requests::AnswerWebAppQuery;
use relega_types::model::{InlineQueryResult, SentWebAppMessage};
use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq as _;
use thiserror::Error;
use tracing::{debug, warn};

type HmacSha256 = Hmac<Sha256>;

/// Official Telegram production Ed25519 public key for third-party Mini App validation.
///
/// Hex: `e7bf03a2fa4602af4580703d88dda5bb59f32ed8b02a56c187fe7d34caed242d`.
pub const TELEGRAM_PROD_PUBLIC_KEY: [u8; 32] = [
    0xe7, 0xbf, 0x03, 0xa2, 0xfa, 0x46, 0x02, 0xaf, 0x45, 0x80, 0x70, 0x3d, 0x88, 0xdd, 0xa5, 0xbb,
    0x59, 0xf3, 0x2e, 0xd8, 0xb0, 0x2a, 0x56, 0xc1, 0x87, 0xfe, 0x7d, 0x34, 0xca, 0xed, 0x24, 0x2d,
];

/// Official Telegram test-environment Ed25519 public key for third-party Mini App validation.
///
/// Hex: `40055058a4ee38156a06562e52eece92a771bcd8346a8c4615cb7376eddf72ec`.
pub const TELEGRAM_TEST_PUBLIC_KEY: [u8; 32] = [
    0x40, 0x05, 0x50, 0x58, 0xa4, 0xee, 0x38, 0x15, 0x6a, 0x06, 0x56, 0x2e, 0x52, 0xee, 0xce, 0x92,
    0xa7, 0x71, 0xbc, 0xd8, 0x34, 0x6a, 0x8c, 0x46, 0x15, 0xcb, 0x73, 0x76, 0xed, 0xdf, 0x72, 0xec,
];

/// Telegram Mini App environment governing third-party Ed25519 signature verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WebAppEnvironment {
    /// Production Telegram servers.
    Production,
    /// Telegram test DC servers.
    Test,
}

impl WebAppEnvironment {
    /// Official 32-byte Ed25519 public key for this Telegram environment.
    #[must_use]
    pub const fn public_key_bytes(self) -> [u8; 32] {
        match self {
            Self::Production => TELEGRAM_PROD_PUBLIC_KEY,
            Self::Test => TELEGRAM_TEST_PUBLIC_KEY,
        }
    }
}

/// Typed `user` or `receiver` object embedded inside Telegram Mini App `initData`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebAppUser {
    /// Unique Telegram user identifier.
    pub id: i64,
    /// `true` if this user is a bot (only present on `receiver`).
    #[serde(default)]
    pub is_bot: Option<bool>,
    /// User's first name.
    pub first_name: String,
    /// Optional last name.
    #[serde(default)]
    pub last_name: Option<String>,
    /// Optional Telegram username without `@`.
    #[serde(default)]
    pub username: Option<String>,
    /// Optional IETF language tag.
    #[serde(default)]
    pub language_code: Option<String>,
    /// `true` if this user has Telegram Premium.
    #[serde(default)]
    pub is_premium: Option<bool>,
    /// `true` if this user added the bot to the attachment menu.
    #[serde(default)]
    pub added_to_attachment_menu: Option<bool>,
    /// `true` if this user allowed the bot to message them.
    #[serde(default)]
    pub allows_write_to_pm: Option<bool>,
    /// Optional URL of the user's profile photo.
    #[serde(default)]
    pub photo_url: Option<String>,
}

/// Typed `chat` object embedded inside Telegram Mini App `initData`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebAppChat {
    /// Unique Telegram chat identifier.
    pub id: i64,
    /// Chat type (`"group"`, `"supergroup"`, `"channel"`).
    #[serde(rename = "type")]
    pub chat_type: String,
    /// Chat title.
    pub title: String,
    /// Optional chat username without `@`.
    #[serde(default)]
    pub username: Option<String>,
    /// Optional URL of the chat's profile photo.
    #[serde(default)]
    pub photo_url: Option<String>,
}

/// Typed decoded payload fields shared between unverified [`InitData`] and [`VerifiedInitData`].
#[derive(Clone, PartialEq, Eq)]
pub struct InitDataFields {
    /// Unique identifier for the Mini App session, used with `answerWebAppQuery`.
    pub query_id: Option<String>,
    /// User who opened the Mini App.
    pub user: Option<WebAppUser>,
    /// Chat peer in attachment-menu private launches.
    pub receiver: Option<WebAppUser>,
    /// Group, supergroup, or channel from which the Mini App was opened.
    pub chat: Option<WebAppChat>,
    /// Type of chat (`"sender"`, `"private"`, `"group"`, `"supergroup"`, `"channel"`).
    pub chat_type: Option<String>,
    /// Global chat identifier matching Telegram's `chat_instance`.
    pub chat_instance: Option<String>,
    /// Optional `startapp` deep-link payload passed when launching the Mini App.
    pub start_param: Option<String>,
    /// Optional cooldown in seconds before `answerWebAppQuery` may be called.
    pub can_send_after: Option<i64>,
    /// Unix timestamp (seconds) when the Mini App was opened.
    pub auth_date: i64,
}

impl fmt::Debug for InitDataFields {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InitDataFields")
            .field("has_query_id", &self.query_id.is_some())
            .field("user_id", &self.user.as_ref().map(|u| u.id))
            .field("receiver_id", &self.receiver.as_ref().map(|u| u.id))
            .field("chat_id", &self.chat.as_ref().map(|c| c.id))
            .field("chat_type", &self.chat_type)
            .field("has_chat_instance", &self.chat_instance.is_some())
            .field("has_start_param", &self.start_param.is_some())
            .field("can_send_after", &self.can_send_after)
            .field("auth_date", &self.auth_date)
            .finish()
    }
}

/// Errors produced when parsing raw Telegram Mini App `initData`.
///
/// Never includes raw `initData`, tokens, hashes, or signatures in formatted output.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum InitDataError {
    /// Input query string was empty.
    #[error("initData payload is empty")]
    Empty,
    /// A query pair lacked `=` or had an empty key.
    #[error("initData contains a malformed key-value pair")]
    MalformedPair,
    /// A percent-encoded sequence was invalid or non-UTF-8.
    #[error("initData contains invalid percent-encoding")]
    InvalidEncoding,
    /// The same key appeared more than once in `initData`.
    #[error("initData contains a duplicate field: {field}")]
    DuplicateField {
        /// Repeated field name.
        field: String,
    },
    /// The required `auth_date` field was absent.
    #[error("initData is missing required field `auth_date`")]
    MissingAuthDate,
    /// A typed field (`auth_date`, `can_send_after`, `user`, `receiver`, or `chat`) failed to decode.
    #[error("initData field `{field}` has an invalid value")]
    InvalidField {
        /// Name of the field that failed validation/JSON decoding.
        field: &'static str,
    },
}

/// Parsed but **unverified** Telegram Mini App `initData`.
///
/// Cannot be converted into [`VerifiedInitData`] without cryptographic verification via
/// [`BotSecretVerifier`] or [`ThirdPartyVerifier`].
#[derive(Clone)]
pub struct InitData {
    fields: InitDataFields,
    /// Decoded non-secret key-value pairs stored privately for canonical check-string signing.
    pairs: Vec<(String, SecretString)>,
    hash: Option<SecretString>,
    signature: Option<SecretString>,
}

impl fmt::Debug for InitData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InitData")
            .field("verified", &false)
            .field("fields", &self.fields)
            .field("has_hash", &self.hash.is_some())
            .field("has_signature", &self.signature.is_some())
            .finish_non_exhaustive()
    }
}

impl InitData {
    /// Parse a raw URL-encoded Telegram Mini App `initData` string without verifying its
    /// cryptographic signature.
    ///
    /// # Errors
    /// Returns [`InitDataError`] without echoing any raw secret or payload bytes.
    pub fn parse(raw: &str) -> Result<Self, InitDataError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(InitDataError::Empty);
        }

        let mut map: BTreeMap<String, String> = BTreeMap::new();
        for segment in trimmed.split('&') {
            if segment.is_empty() {
                return Err(InitDataError::MalformedPair);
            }
            let (raw_k, raw_v) = segment
                .split_once('=')
                .ok_or(InitDataError::MalformedPair)?;
            let key = percent_decode(raw_k)?;
            if key.is_empty() {
                return Err(InitDataError::MalformedPair);
            }
            let value = percent_decode(raw_v)?;
            if map.insert(key.clone(), value).is_some() {
                return Err(InitDataError::DuplicateField { field: key });
            }
        }

        let auth_date = map
            .get("auth_date")
            .ok_or(InitDataError::MissingAuthDate)?
            .parse::<i64>()
            .map_err(|_| InitDataError::InvalidField { field: "auth_date" })?;

        let can_send_after = match map.get("can_send_after") {
            Some(v) => Some(v.parse::<i64>().map_err(|_| InitDataError::InvalidField {
                field: "can_send_after",
            })?),
            None => None,
        };

        let user = match map.get("user") {
            Some(raw_user) => Some(
                serde_json::from_str::<WebAppUser>(raw_user)
                    .map_err(|_| InitDataError::InvalidField { field: "user" })?,
            ),
            None => None,
        };

        let receiver = match map.get("receiver") {
            Some(raw_receiver) => Some(
                serde_json::from_str::<WebAppUser>(raw_receiver)
                    .map_err(|_| InitDataError::InvalidField { field: "receiver" })?,
            ),
            None => None,
        };

        let chat = match map.get("chat") {
            Some(raw_chat) => Some(
                serde_json::from_str::<WebAppChat>(raw_chat)
                    .map_err(|_| InitDataError::InvalidField { field: "chat" })?,
            ),
            None => None,
        };

        let fields = InitDataFields {
            query_id: map.get("query_id").cloned(),
            user,
            receiver,
            chat,
            chat_type: map.get("chat_type").cloned(),
            chat_instance: map.get("chat_instance").cloned(),
            start_param: map.get("start_param").cloned(),
            can_send_after,
            auth_date,
        };

        let hash = map.get("hash").cloned().map(SecretString::from);
        let signature = map.get("signature").cloned().map(SecretString::from);
        let pairs = map
            .into_iter()
            .map(|(k, v)| (k, SecretString::from(v)))
            .collect();

        Ok(Self {
            fields,
            pairs,
            hash,
            signature,
        })
    }

    /// Inspect decoded unverified fields (for diagnostics or pre-routing only — NEVER trust
    /// for authorization until verified into [`VerifiedInitData`]).
    #[must_use]
    pub const fn fields(&self) -> &InitDataFields {
        &self.fields
    }

    /// Whether the raw payload carried an HMAC-SHA256 `hash` field.
    #[must_use]
    pub const fn has_hash(&self) -> bool {
        self.hash.is_some()
    }

    /// Whether the raw payload carried an Ed25519 `signature` field.
    #[must_use]
    pub const fn has_signature(&self) -> bool {
        self.signature.is_some()
    }

    /// Build the canonical `data_check_string` for official bot-secret HMAC verification
    /// (every field except `"hash"`, sorted alphabetically by key, joined with `'\n'`).
    fn bot_secret_check_string(&self) -> String {
        let mut out = String::new();
        for (key, value) in &self.pairs {
            if key == "hash" {
                continue;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(key);
            out.push('=');
            out.push_str(value.expose_secret());
        }
        out
    }

    /// Build the canonical `data_check_string` for third-party Ed25519 verification
    /// (`"{bot_id}:WebAppData\n"` followed by every field except `"hash"` and `"signature"`,
    /// sorted alphabetically by key, joined with `'\n'`).
    fn third_party_check_string(&self, bot_id: i64) -> String {
        let mut out = format!("{bot_id}:WebAppData");
        for (key, value) in &self.pairs {
            if key == "hash" || key == "signature" {
                continue;
            }
            out.push('\n');
            out.push_str(key);
            out.push('=');
            out.push_str(value.expose_secret());
        }
        out
    }
}

/// Verification mode that produced a [`VerifiedInitData`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VerificationMode {
    /// Verified using the bot token HMAC-SHA256 derivation (`"WebAppData"`).
    BotSecret,
    /// Verified using Telegram's Ed25519 third-party signature for `bot_id` and `environment`.
    ThirdParty {
        /// Target bot identifier bound into the signed prefix.
        bot_id: i64,
        /// Telegram environment whose public key validated the signature.
        environment: WebAppEnvironment,
    },
}

/// Cryptographically verified Telegram Mini App `initData`.
///
/// This type has no public constructor: the ONLY way to obtain a `VerifiedInitData` is
/// through [`BotSecretVerifier`] or [`ThirdPartyVerifier`].
#[derive(Clone, PartialEq, Eq)]
pub struct VerifiedInitData {
    fields: InitDataFields,
    mode: VerificationMode,
}

impl fmt::Debug for VerifiedInitData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerifiedInitData")
            .field("verified", &true)
            .field("mode", &self.mode)
            .field("fields", &self.fields)
            .finish()
    }
}

impl VerifiedInitData {
    /// All verified structured fields.
    #[must_use]
    pub const fn fields(&self) -> &InitDataFields {
        &self.fields
    }

    /// Mode under which this payload was verified.
    #[must_use]
    pub const fn mode(&self) -> VerificationMode {
        self.mode
    }

    /// Verified Telegram user who opened the Mini App, if present.
    #[must_use]
    pub const fn user(&self) -> Option<&WebAppUser> {
        self.fields.user.as_ref()
    }

    /// Verified receiver user, if present.
    #[must_use]
    pub const fn receiver(&self) -> Option<&WebAppUser> {
        self.fields.receiver.as_ref()
    }

    /// Verified chat object, if present.
    #[must_use]
    pub const fn chat(&self) -> Option<&WebAppChat> {
        self.fields.chat.as_ref()
    }

    /// Verified `auth_date` Unix timestamp in seconds.
    #[must_use]
    pub const fn auth_date(&self) -> i64 {
        self.fields.auth_date
    }

    /// Verified `query_id` for `answerWebAppQuery`, if present.
    #[must_use]
    pub fn query_id(&self) -> Option<&str> {
        self.fields.query_id.as_deref()
    }

    /// Verified `start_param` deep-link payload, if present.
    #[must_use]
    pub fn start_param(&self) -> Option<&str> {
        self.fields.start_param.as_deref()
    }

    /// Verified `chat_type`, if present.
    #[must_use]
    pub fn chat_type(&self) -> Option<&str> {
        self.fields.chat_type.as_deref()
    }

    /// Verified `chat_instance`, if present.
    #[must_use]
    pub fn chat_instance(&self) -> Option<&str> {
        self.fields.chat_instance.as_deref()
    }

    /// Verified `can_send_after`, if present.
    #[must_use]
    pub const fn can_send_after(&self) -> Option<i64> {
        self.fields.can_send_after
    }
}

/// Freshness and clock-skew policy enforced during `initData` verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifyPolicy {
    /// Maximum allowed age (`now - auth_date <= max_age_secs`). Default: 86,400 s (24 h).
    pub max_age_secs: i64,
    /// Maximum allowed future clock skew (`auth_date <= now + max_future_skew_secs`). Default: 0 s.
    pub max_future_skew_secs: i64,
}

impl Default for VerifyPolicy {
    fn default() -> Self {
        Self {
            max_age_secs: 86_400,
            max_future_skew_secs: 0,
        }
    }
}

impl VerifyPolicy {
    /// Construct a policy allowing payloads up to `max_age_secs` old (inclusive) and zero future skew.
    #[must_use]
    pub const fn new(max_age_secs: i64) -> Self {
        Self {
            max_age_secs,
            max_future_skew_secs: 0,
        }
    }

    /// Override maximum allowed future clock skew in seconds (inclusive).
    #[must_use]
    pub const fn max_future_skew_secs(mut self, skew: i64) -> Self {
        self.max_future_skew_secs = skew;
        self
    }

    fn validate_timestamp(self, auth_date: i64, now_unix_secs: i64) -> Result<(), VerifyError> {
        if self.max_age_secs < 0 || self.max_future_skew_secs < 0 {
            return Err(VerifyError::InvalidPolicy);
        }
        let max_allowed = now_unix_secs.saturating_add(self.max_future_skew_secs);
        if auth_date > max_allowed {
            return Err(VerifyError::AuthDateInFuture {
                auth_date,
                now: now_unix_secs,
            });
        }
        let age = now_unix_secs.saturating_sub(auth_date);
        if age > self.max_age_secs {
            return Err(VerifyError::Expired {
                auth_date,
                now: now_unix_secs,
                max_age_secs: self.max_age_secs,
            });
        }
        Ok(())
    }
}

/// Cryptographic and freshness verification errors.
///
/// Never exposes bot secrets, raw `initData`, expected hashes, or raw signatures.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum VerifyError {
    /// Parsing the raw string failed before verification.
    #[error(transparent)]
    Parse(#[from] InitDataError),
    /// The verification policy had a negative age or skew bound.
    #[error("verification policy bounds must be non-negative")]
    InvalidPolicy,
    /// Bot token was empty.
    #[error("bot token must not be empty")]
    EmptyBotToken,
    /// Bot-secret verification requires a `hash` field.
    #[error("initData is missing required `hash` field")]
    MissingHash,
    /// Third-party verification requires a `signature` field.
    #[error("initData is missing required `signature` field")]
    MissingSignature,
    /// `hash` (hex) or `signature` (base64url) was not syntactically valid.
    #[error("initData signature encoding is invalid")]
    InvalidSignatureEncoding,
    /// The HMAC-SHA256 digest or Ed25519 signature did not match.
    #[error("initData cryptographic signature verification failed")]
    InvalidSignature,
    /// `auth_date` is older than allowed by [`VerifyPolicy`].
    #[error("initData has expired (auth_date={auth_date}, now={now}, max_age_secs={max_age_secs})")]
    Expired {
        /// Timestamp from `initData`.
        auth_date: i64,
        /// Verification clock timestamp.
        now: i64,
        /// Configured maximum age in seconds.
        max_age_secs: i64,
    },
    /// `auth_date` is further in the future than allowed by [`VerifyPolicy`].
    #[error("initData auth_date is in the future (auth_date={auth_date}, now={now})")]
    AuthDateInFuture {
        /// Timestamp from `initData`.
        auth_date: i64,
        /// Verification clock timestamp.
        now: i64,
    },
    /// The supplied Ed25519 public key bytes did not form a valid curve point.
    #[error("invalid Ed25519 public key")]
    InvalidPublicKey,
}

impl VerifyError {
    const fn kind(&self) -> &'static str {
        match self {
            Self::Parse(_) => "parse",
            Self::InvalidPolicy => "invalid_policy",
            Self::EmptyBotToken => "empty_bot_token",
            Self::MissingHash => "missing_hash",
            Self::MissingSignature => "missing_signature",
            Self::InvalidSignatureEncoding => "invalid_signature_encoding",
            Self::InvalidSignature => "invalid_signature",
            Self::Expired { .. } => "expired",
            Self::AuthDateInFuture { .. } => "auth_date_in_future",
            Self::InvalidPublicKey => "invalid_public_key",
        }
    }
}

/// Official Telegram `bot-secret` HMAC-SHA256 verifier.
///
/// Derives the secret key as `HMAC-SHA256("WebAppData", bot_token)` and checks the
/// payload's `hash` in constant time before validating [`VerifyPolicy`].
#[derive(Clone)]
pub struct BotSecretVerifier {
    bot_token: SecretString,
}

impl fmt::Debug for BotSecretVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BotSecretVerifier")
            .field("bot_token", &"[REDACTED]")
            .finish()
    }
}

impl BotSecretVerifier {
    /// Construct a verifier bound to `bot_token` (stored redacted via `secrecy`).
    #[must_use]
    pub fn new(bot_token: impl Into<SecretString>) -> Self {
        Self {
            bot_token: bot_token.into(),
        }
    }

    /// Verify an already-parsed [`InitData`] against the system clock and `policy`.
    ///
    /// # Errors
    /// Returns [`VerifyError`] if signature verification or freshness checks fail.
    pub fn verify(
        &self,
        init_data: &InitData,
        policy: VerifyPolicy,
    ) -> Result<VerifiedInitData, VerifyError> {
        self.verify_at(init_data, current_unix_secs(), policy)
    }

    /// Parse and verify a raw `initData` query string against an explicit Unix timestamp
    /// `now_unix_secs` (suitable for deterministic or frozen-clock tests).
    ///
    /// # Errors
    /// Returns [`VerifyError`] on parse, cryptographic, or freshness failure.
    pub fn parse_and_verify_at(
        &self,
        raw: &str,
        now_unix_secs: i64,
        policy: VerifyPolicy,
    ) -> Result<VerifiedInitData, VerifyError> {
        let parsed = InitData::parse(raw)?;
        self.verify_at(&parsed, now_unix_secs, policy)
    }

    /// Verify a parsed [`InitData`] at an explicit Unix timestamp `now_unix_secs`.
    ///
    /// # Errors
    /// Returns [`VerifyError`] on missing/invalid `hash`, HMAC mismatch, or timestamp policy failure.
    pub fn verify_at(
        &self,
        init_data: &InitData,
        now_unix_secs: i64,
        policy: VerifyPolicy,
    ) -> Result<VerifiedInitData, VerifyError> {
        let result = self.verify_inner(init_data, now_unix_secs, policy);
        match &result {
            Ok(verified) => {
                debug!(
                    mode = "bot_secret",
                    auth_date = verified.auth_date(),
                    "verified Mini App initData"
                );
            }
            Err(err) => {
                warn!(
                    mode = "bot_secret",
                    error_kind = err.kind(),
                    "rejected Mini App initData"
                );
            }
        }
        result
    }

    fn verify_inner(
        &self,
        init_data: &InitData,
        now_unix_secs: i64,
        policy: VerifyPolicy,
    ) -> Result<VerifiedInitData, VerifyError> {
        let token = self.bot_token.expose_secret();
        if token.is_empty() {
            return Err(VerifyError::EmptyBotToken);
        }
        let provided_hex = init_data
            .hash
            .as_ref()
            .ok_or(VerifyError::MissingHash)?
            .expose_secret();
        let provided_bytes = decode_hex_32(provided_hex)?;

        let mut secret_mac = HmacSha256::new_from_slice(b"WebAppData")
            .expect("HMAC accepts keys of arbitrary length");
        secret_mac.update(token.as_bytes());
        let secret_key = secret_mac.finalize().into_bytes();

        let check_string = init_data.bot_secret_check_string();
        let mut data_mac =
            HmacSha256::new_from_slice(&secret_key).expect("HMAC accepts keys of arbitrary length");
        data_mac.update(check_string.as_bytes());
        let expected_bytes = data_mac.finalize().into_bytes();

        if !bool::from(expected_bytes.as_slice().ct_eq(&provided_bytes)) {
            return Err(VerifyError::InvalidSignature);
        }

        policy.validate_timestamp(init_data.fields.auth_date, now_unix_secs)?;

        Ok(VerifiedInitData {
            fields: init_data.fields.clone(),
            mode: VerificationMode::BotSecret,
        })
    }
}

/// Telegram third-party Ed25519 verifier bound to a specific `bot_id` and
/// [`WebAppEnvironment`].
///
/// Verifies strict Ed25519 signatures over `"{bot_id}:WebAppData\n..."` using the
/// environment's official Telegram public key (or a test key via [`Self::with_public_key_bytes`])
/// before validating [`VerifyPolicy`].
#[derive(Clone)]
pub struct ThirdPartyVerifier {
    bot_id: i64,
    environment: WebAppEnvironment,
    public_key: VerifyingKey,
}

impl fmt::Debug for ThirdPartyVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThirdPartyVerifier")
            .field("bot_id", &self.bot_id)
            .field("environment", &self.environment)
            .finish_non_exhaustive()
    }
}

impl ThirdPartyVerifier {
    /// Construct a verifier using Telegram's official Ed25519 public key for `environment`.
    #[must_use]
    pub fn new(bot_id: i64, environment: WebAppEnvironment) -> Self {
        let public_key = VerifyingKey::from_bytes(&environment.public_key_bytes())
            .expect("official Telegram Ed25519 public key is valid");
        Self {
            bot_id,
            environment,
            public_key,
        }
    }

    /// Construct a verifier with an explicit 32-byte Ed25519 public key (useful for
    /// deterministic offline test vectors simulating production vs test environments).
    ///
    /// # Errors
    /// Returns [`VerifyError::InvalidPublicKey`] if `public_key_bytes` is not a valid Ed25519 point.
    pub fn with_public_key_bytes(
        bot_id: i64,
        environment: WebAppEnvironment,
        public_key_bytes: [u8; 32],
    ) -> Result<Self, VerifyError> {
        let public_key = VerifyingKey::from_bytes(&public_key_bytes)
            .map_err(|_| VerifyError::InvalidPublicKey)?;
        Ok(Self {
            bot_id,
            environment,
            public_key,
        })
    }

    /// Bot ID bound to this verifier.
    #[must_use]
    pub const fn bot_id(&self) -> i64 {
        self.bot_id
    }

    /// Telegram environment bound to this verifier.
    #[must_use]
    pub const fn environment(&self) -> WebAppEnvironment {
        self.environment
    }

    /// Verify a parsed [`InitData`] against the system clock and `policy`.
    ///
    /// # Errors
    /// Returns [`VerifyError`] on signature or freshness failure.
    pub fn verify(
        &self,
        init_data: &InitData,
        policy: VerifyPolicy,
    ) -> Result<VerifiedInitData, VerifyError> {
        self.verify_at(init_data, current_unix_secs(), policy)
    }

    /// Parse and verify a raw `initData` string at an explicit Unix timestamp `now_unix_secs`.
    ///
    /// # Errors
    /// Returns [`VerifyError`] on parse, signature, or freshness failure.
    pub fn parse_and_verify_at(
        &self,
        raw: &str,
        now_unix_secs: i64,
        policy: VerifyPolicy,
    ) -> Result<VerifiedInitData, VerifyError> {
        let parsed = InitData::parse(raw)?;
        self.verify_at(&parsed, now_unix_secs, policy)
    }

    /// Verify a parsed [`InitData`] at an explicit Unix timestamp `now_unix_secs`.
    ///
    /// # Errors
    /// Returns [`VerifyError`] on missing/invalid `signature`, Ed25519 mismatch, wrong `bot_id`,
    /// wrong environment key, or timestamp policy failure.
    pub fn verify_at(
        &self,
        init_data: &InitData,
        now_unix_secs: i64,
        policy: VerifyPolicy,
    ) -> Result<VerifiedInitData, VerifyError> {
        let result = self.verify_inner(init_data, now_unix_secs, policy);
        match &result {
            Ok(verified) => {
                debug!(
                    mode = "third_party",
                    bot_id = self.bot_id,
                    environment = ?self.environment,
                    auth_date = verified.auth_date(),
                    "verified third-party Mini App initData"
                );
            }
            Err(err) => {
                warn!(
                    mode = "third_party",
                    bot_id = self.bot_id,
                    environment = ?self.environment,
                    error_kind = err.kind(),
                    "rejected third-party Mini App initData"
                );
            }
        }
        result
    }

    fn verify_inner(
        &self,
        init_data: &InitData,
        now_unix_secs: i64,
        policy: VerifyPolicy,
    ) -> Result<VerifiedInitData, VerifyError> {
        let sig_encoded = init_data
            .signature
            .as_ref()
            .ok_or(VerifyError::MissingSignature)?
            .expose_secret();
        let sig_bytes = decode_base64url_64(sig_encoded)?;
        let signature = Signature::from_bytes(&sig_bytes);

        let check_string = init_data.third_party_check_string(self.bot_id);
        self.public_key
            .verify_strict(check_string.as_bytes(), &signature)
            .map_err(|_| VerifyError::InvalidSignature)?;

        policy.validate_timestamp(init_data.fields.auth_date, now_unix_secs)?;

        Ok(VerifiedInitData {
            fields: init_data.fields.clone(),
            mode: VerificationMode::ThirdParty {
                bot_id: self.bot_id,
                environment: self.environment,
            },
        })
    }
}

/// Errors returned by [`answer_web_app_query`].
#[derive(Debug, Error)]
pub enum WebAppQueryError<E> {
    /// The verified `initData` did not include a `query_id` (for example Mini App launched via
    /// keyboard button rather than inline/menu button).
    #[error("verified initData does not contain a `query_id`")]
    MissingQueryId,
    /// Executing `answerWebAppQuery` via the Bot API client failed.
    #[error("answerWebAppQuery failed: {0}")]
    Api(#[source] E),
}

/// Answer a verified Mini App query via `answerWebAppQuery`, returning Telegram's typed
/// [`SentWebAppMessage`].
///
/// Accepting `&VerifiedInitData` enforces at compile time that unverified [`InitData`]
/// cannot trigger Bot API replies.
///
/// # Errors
/// Returns [`WebAppQueryError::MissingQueryId`] if `verified` has no `query_id`, or
/// [`WebAppQueryError::Api`] if the Bot API request fails.
pub async fn answer_web_app_query<A>(
    api: &A,
    verified: &VerifiedInitData,
    result: InlineQueryResult,
) -> Result<SentWebAppMessage, WebAppQueryError<A::Error>>
where
    A: Execute<AnswerWebAppQuery>,
{
    let query_id = verified
        .query_id()
        .filter(|id| !id.is_empty())
        .ok_or(WebAppQueryError::MissingQueryId)?;
    api.execute(AnswerWebAppQuery::new(query_id, result))
        .await
        .map_err(WebAppQueryError::Api)
}

fn current_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn percent_decode(input: &str) -> Result<String, InitDataError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err(InitDataError::InvalidEncoding);
                }
                let hi = hex_nibble(bytes[i + 1]).ok_or(InitDataError::InvalidEncoding)?;
                let lo = hex_nibble(bytes[i + 2]).ok_or(InitDataError::InvalidEncoding)?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| InitDataError::InvalidEncoding)
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_hex_32(hex: &str) -> Result<[u8; 32], VerifyError> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return Err(VerifyError::InvalidSignatureEncoding);
    }
    let mut out = [0u8; 32];
    let (pairs, _) = bytes.as_chunks::<2>();
    for (idx, &[hi_ch, lo_ch]) in pairs.iter().enumerate() {
        let hi = hex_nibble(hi_ch).ok_or(VerifyError::InvalidSignatureEncoding)?;
        let lo = hex_nibble(lo_ch).ok_or(VerifyError::InvalidSignatureEncoding)?;
        out[idx] = (hi << 4) | lo;
    }
    Ok(out)
}

const fn base64url_value(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

fn decode_base64url_64(encoded: &str) -> Result<[u8; 64], VerifyError> {
    // A 64-byte Ed25519 signature is exactly 86 unpadded base64url characters,
    // or 88 characters with canonical "==" padding. Validate bounds before decoding.
    let bytes = match encoded.as_bytes() {
        b if b.len() == 86 => b,
        b if b.len() == 88 && b[86] == b'=' && b[87] == b'=' => &b[..86],
        _ => return Err(VerifyError::InvalidSignatureEncoding),
    };
    let mut out = [0u8; 64];
    let mut pos = 0_usize;
    let (chunks, remainder) = bytes.as_chunks::<4>();
    for &[c0, c1, c2, c3] in chunks {
        let v0 = base64url_value(c0).ok_or(VerifyError::InvalidSignatureEncoding)?;
        let v1 = base64url_value(c1).ok_or(VerifyError::InvalidSignatureEncoding)?;
        let v2 = base64url_value(c2).ok_or(VerifyError::InvalidSignatureEncoding)?;
        let v3 = base64url_value(c3).ok_or(VerifyError::InvalidSignatureEncoding)?;
        let word =
            (u32::from(v0) << 18) | (u32::from(v1) << 12) | (u32::from(v2) << 6) | u32::from(v3);
        out[pos] = ((word >> 16) & 0xFF) as u8;
        out[pos + 1] = ((word >> 8) & 0xFF) as u8;
        out[pos + 2] = (word & 0xFF) as u8;
        pos += 3;
    }
    let [c0, c1] = *remainder else {
        return Err(VerifyError::InvalidSignatureEncoding);
    };
    let v0 = base64url_value(c0).ok_or(VerifyError::InvalidSignatureEncoding)?;
    let v1 = base64url_value(c1).ok_or(VerifyError::InvalidSignatureEncoding)?;
    if (v1 & 0x0F) != 0 {
        return Err(VerifyError::InvalidSignatureEncoding);
    }
    out[pos] = (v0 << 2) | (v1 >> 4);
    Ok(out)
}
