//! Telegram Login Widget parsing and cryptographic verification (`SHA256(bot_token)` + HMAC-SHA256).
//!
//! Enforces the same compile-time trust boundary as Mini App [`crate::InitData`]:
//! - [`LoginWidgetData::parse_query`] or [`LoginWidgetData::from_pairs`] decodes untrusted
//!   fields into an **unverified** [`LoginWidgetData`].
//! - Only [`LoginWidgetVerifier::verify`] / [`LoginWidgetVerifier::verify_at`] can promote
//!   it into a [`VerifiedLoginWidget`] proof after validating the HMAC-SHA256 digest and
//!   [`VerifyPolicy`] freshness/skew bounds.
//! - Bot tokens, raw fields, and hashes are redacted via `secrecy`.

use std::collections::BTreeMap;
use std::fmt;

use hmac::{KeyInit as _, Mac as _};
use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;

use crate::{
    HmacSha256, InitDataError, VerifyError, VerifyPolicy, current_unix_secs, decode_hex_32,
    percent_decode,
};

/// Decoded user identity fields carried by a Telegram Login Widget callback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginWidgetFields {
    /// Unique Telegram user identifier.
    pub id: i64,
    /// User's first name.
    pub first_name: String,
    /// Optional last name.
    pub last_name: Option<String>,
    /// Optional Telegram username without `@`.
    pub username: Option<String>,
    /// Optional URL of the user's profile photo.
    pub photo_url: Option<String>,
    /// Unix timestamp (seconds) when the user authorized login.
    pub auth_date: i64,
}

/// Parsed but **unverified** Telegram Login Widget payload.
///
/// Must be verified with [`LoginWidgetVerifier`] before trusting user identity.
#[derive(Clone)]
pub struct LoginWidgetData {
    fields: LoginWidgetFields,
    pairs: BTreeMap<String, SecretString>,
    hash: Option<SecretString>,
}

impl fmt::Debug for LoginWidgetData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginWidgetData")
            .field("verified", &false)
            .field("id", &self.fields.id)
            .field("auth_date", &self.fields.auth_date)
            .field("has_hash", &self.hash.is_some())
            .finish_non_exhaustive()
    }
}

impl LoginWidgetData {
    /// Parse a raw URL query string (`"id=...&first_name=...&auth_date=...&hash=..."`,
    /// with optional leading `?`) without verifying its cryptographic digest.
    ///
    /// # Errors
    /// Returns [`InitDataError`] on empty input, malformed pairs, duplicate keys, or invalid fields.
    pub fn parse_query(raw: &str) -> Result<Self, InitDataError> {
        let trimmed = raw.trim().strip_prefix('?').unwrap_or(raw.trim());
        if trimmed.is_empty() {
            return Err(InitDataError::Empty);
        }
        let mut pairs = Vec::new();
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
            pairs.push((key, value));
        }
        Self::from_pairs(pairs)
    }

    /// Construct an unverified [`LoginWidgetData`] from decoded `(key, value)` pairs
    /// (for example from an HTTP framework query map).
    ///
    /// # Errors
    /// Returns [`InitDataError`] on empty input, duplicate keys, or missing/invalid required fields.
    pub fn from_pairs<K, V>(pairs: impl IntoIterator<Item = (K, V)>) -> Result<Self, InitDataError>
    where
        K: Into<String>,
        V: Into<String>,
    {
        let mut map: BTreeMap<String, String> = BTreeMap::new();
        for (k, v) in pairs {
            let key = k.into();
            if key.is_empty() {
                return Err(InitDataError::MalformedPair);
            }
            if map.insert(key.clone(), v.into()).is_some() {
                return Err(InitDataError::DuplicateField { field: key });
            }
        }
        if map.is_empty() {
            return Err(InitDataError::Empty);
        }

        let id = map
            .get("id")
            .ok_or(InitDataError::InvalidField { field: "id" })?
            .parse::<i64>()
            .map_err(|_| InitDataError::InvalidField { field: "id" })?;

        let first_name = map
            .get("first_name")
            .filter(|s| !s.is_empty())
            .cloned()
            .ok_or(InitDataError::InvalidField {
                field: "first_name",
            })?;

        let auth_date = map
            .get("auth_date")
            .ok_or(InitDataError::MissingAuthDate)?
            .parse::<i64>()
            .map_err(|_| InitDataError::InvalidField { field: "auth_date" })?;

        let fields = LoginWidgetFields {
            id,
            first_name,
            last_name: map.get("last_name").cloned(),
            username: map.get("username").cloned(),
            photo_url: map.get("photo_url").cloned(),
            auth_date,
        };
        let hash = map.get("hash").cloned().map(SecretString::from);
        let redacted_pairs = map
            .into_iter()
            .map(|(k, v)| (k, SecretString::from(v)))
            .collect();

        Ok(Self {
            fields,
            pairs: redacted_pairs,
            hash,
        })
    }

    /// Inspect decoded unverified fields (never trust for authentication before verification).
    #[must_use]
    pub const fn fields(&self) -> &LoginWidgetFields {
        &self.fields
    }

    /// Whether the payload included a `hash` field.
    #[must_use]
    pub const fn has_hash(&self) -> bool {
        self.hash.is_some()
    }

    fn data_check_string(&self) -> String {
        let mut out = String::new();
        let mut first = true;
        for (k, v) in &self.pairs {
            if k == "hash" {
                continue;
            }
            if !first {
                out.push('\n');
            }
            first = false;
            out.push_str(k);
            out.push('=');
            out.push_str(v.expose_secret());
        }
        out
    }
}

/// Cryptographically verified Telegram Login Widget payload.
///
/// Has no public constructor; can only be obtained from [`LoginWidgetVerifier`].
#[derive(Clone, PartialEq, Eq)]
pub struct VerifiedLoginWidget {
    fields: LoginWidgetFields,
}

impl fmt::Debug for VerifiedLoginWidget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerifiedLoginWidget")
            .field("id", &self.fields.id)
            .field("auth_date", &self.fields.auth_date)
            .finish_non_exhaustive()
    }
}

impl VerifiedLoginWidget {
    /// Verified user fields.
    #[must_use]
    pub const fn fields(&self) -> &LoginWidgetFields {
        &self.fields
    }

    /// Verified Telegram user ID.
    #[must_use]
    pub const fn user_id(&self) -> i64 {
        self.fields.id
    }

    /// Verified user's first name.
    #[must_use]
    pub fn first_name(&self) -> &str {
        &self.fields.first_name
    }

    /// Verified user's last name, if present.
    #[must_use]
    pub fn last_name(&self) -> Option<&str> {
        self.fields.last_name.as_deref()
    }

    /// Verified username without `@`, if present.
    #[must_use]
    pub fn username(&self) -> Option<&str> {
        self.fields.username.as_deref()
    }

    /// Verified profile photo URL, if present.
    #[must_use]
    pub fn photo_url(&self) -> Option<&str> {
        self.fields.photo_url.as_deref()
    }

    /// Verified `auth_date` Unix timestamp in seconds.
    #[must_use]
    pub const fn auth_date(&self) -> i64 {
        self.fields.auth_date
    }
}

/// Official Telegram Login Widget HMAC-SHA256 verifier using `SHA256(bot_token)` as key.
#[derive(Clone)]
pub struct LoginWidgetVerifier {
    bot_token: SecretString,
}

impl fmt::Debug for LoginWidgetVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginWidgetVerifier")
            .field("bot_token", &"[REDACTED]")
            .finish()
    }
}

impl LoginWidgetVerifier {
    /// Construct a verifier bound to `bot_token` (stored redacted via `secrecy`).
    #[must_use]
    pub fn new(bot_token: impl Into<String>) -> Self {
        Self {
            bot_token: SecretString::from(bot_token.into()),
        }
    }

    /// Verify a parsed [`LoginWidgetData`] against the current system clock and `policy`.
    ///
    /// # Errors
    /// Returns [`VerifyError`] on invalid HMAC digest or expired/future `auth_date`.
    pub fn verify(
        &self,
        data: &LoginWidgetData,
        policy: VerifyPolicy,
    ) -> Result<VerifiedLoginWidget, VerifyError> {
        self.verify_at(data, current_unix_secs(), policy)
    }

    /// Verify a parsed [`LoginWidgetData`] at an explicit Unix timestamp `now_unix_secs`.
    ///
    /// # Errors
    /// Returns [`VerifyError`] on empty token, missing/invalid hash, digest mismatch, or policy violation.
    pub fn verify_at(
        &self,
        data: &LoginWidgetData,
        now_unix_secs: i64,
        policy: VerifyPolicy,
    ) -> Result<VerifiedLoginWidget, VerifyError> {
        let token = self.bot_token.expose_secret();
        if token.is_empty() {
            return Err(VerifyError::EmptyBotToken);
        }
        let provided_hex = data.hash.as_ref().ok_or(VerifyError::MissingHash)?;
        let provided_bytes = decode_hex_32(provided_hex.expose_secret())?;

        let secret_key = Sha256::digest(token.as_bytes());
        let mut mac =
            HmacSha256::new_from_slice(&secret_key).map_err(|_| VerifyError::EmptyBotToken)?;
        mac.update(data.data_check_string().as_bytes());
        let expected = mac.finalize().into_bytes();

        if !bool::from(expected.as_slice().ct_eq(&provided_bytes)) {
            return Err(VerifyError::InvalidSignature);
        }
        policy.validate_timestamp(data.fields.auth_date, now_unix_secs)?;

        Ok(VerifiedLoginWidget {
            fields: data.fields.clone(),
        })
    }

    /// Parse a raw query string and verify it against the current system clock and `policy`.
    ///
    /// # Errors
    /// Returns [`VerifyError`] on parse, cryptographic, or freshness failure.
    pub fn parse_and_verify(
        &self,
        raw_query: &str,
        policy: VerifyPolicy,
    ) -> Result<VerifiedLoginWidget, VerifyError> {
        self.parse_and_verify_at(raw_query, current_unix_secs(), policy)
    }

    /// Parse a raw query string and verify it at explicit `now_unix_secs` against `policy`.
    ///
    /// # Errors
    /// Returns [`VerifyError`] on parse, cryptographic, or freshness failure.
    pub fn parse_and_verify_at(
        &self,
        raw_query: &str,
        now_unix_secs: i64,
        policy: VerifyPolicy,
    ) -> Result<VerifiedLoginWidget, VerifyError> {
        let data = LoginWidgetData::parse_query(raw_query)?;
        self.verify_at(&data, now_unix_secs, policy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn sign_widget(token: &str, pairs: &[(&str, &str)]) -> String {
        let mut sorted: BTreeMap<&str, &str> = pairs.iter().copied().collect();
        sorted.remove("hash");
        let check: String = sorted
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("\n");
        let secret = Sha256::digest(token.as_bytes());
        let mut mac = HmacSha256::new_from_slice(&secret).expect("hmac");
        mac.update(check.as_bytes());
        let bytes = mac.finalize().into_bytes();
        let mut hex = String::with_capacity(64);
        for b in bytes {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
        }
        hex
    }

    #[test]
    fn verifies_valid_login_widget_and_rejects_tampering_or_expiry() {
        let token = "123456:TEST_LOGIN_SECRET";
        let pairs = [
            ("id", "42"),
            ("first_name", "Anya"),
            ("username", "anya_dev"),
            ("auth_date", "1700000000"),
        ];
        let hash = sign_widget(token, &pairs);
        let query =
            format!("?id=42&first_name=Anya&username=anya_dev&auth_date=1700000000&hash={hash}");

        let verifier = LoginWidgetVerifier::new(token);
        assert!(!format!("{verifier:?}").contains(token));

        let checked = verifier
            .parse_and_verify_at(&query, 1_700_000_060, VerifyPolicy::new(300))
            .expect("valid login widget");
        assert_eq!(checked.user_id(), 42);
        assert_eq!(checked.first_name(), "Anya");
        assert_eq!(checked.username(), Some("anya_dev"));
        assert_eq!(checked.auth_date(), 1_700_000_000);

        // Expired payload fails freshness check.
        let expired = verifier
            .parse_and_verify_at(&query, 1_700_000_500, VerifyPolicy::new(300))
            .expect_err("expired");
        assert!(matches!(expired, VerifyError::Expired { .. }));

        // Tampered field fails HMAC verification.
        let tampered = query.replace("first_name=Anya", "first_name=Mallory");
        let bad_sig = verifier
            .parse_and_verify_at(&tampered, 1_700_000_060, VerifyPolicy::new(300))
            .expect_err("tampered");
        assert_eq!(bad_sig, VerifyError::InvalidSignature);

        // Duplicate key fails parsing.
        let dup = format!("{query}&id=99");
        assert!(matches!(
            LoginWidgetData::parse_query(&dup),
            Err(InitDataError::DuplicateField { .. })
        ));
    }
}
