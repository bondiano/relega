//! Discord `OAuth2` authorization URL builder, RFC 7636 PKCE (`S256`), and token exchange forms.

use std::fmt::{self, Write as _};

use relega_discord_types::ApplicationId;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

/// Official Discord `OAuth2` authorization endpoint.
pub const DISCORD_OAUTH2_AUTHORIZE_URL: &str = "https://discord.com/oauth2/authorize";
/// Official Discord `OAuth2` token exchange endpoint (`POST`, `application/x-www-form-urlencoded`).
pub const DISCORD_OAUTH2_TOKEN_URL: &str = "https://discord.com/api/v10/oauth2/token";

/// Errors produced by `OAuth2` PKCE or token exchange validation.
#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum OAuth2Error {
    /// RFC 7636 requires a PKCE `code_verifier` between 43 and 128 unreserved characters.
    #[error("PKCE code_verifier must be 43..=128 RFC 7636 unreserved characters")]
    InvalidPkceVerifier,
    /// Required `OAuth2` field was empty.
    #[error("OAuth2 field `{0}` cannot be empty")]
    EmptyField(&'static str),
}

/// RFC 7636 PKCE `S256` challenge pair derived from a caller-generated `code_verifier`.
#[derive(Clone, PartialEq, Eq)]
pub struct PkceChallenge {
    verifier: String,
    challenge: String,
}

impl fmt::Debug for PkceChallenge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PkceChallenge")
            .field("verifier", &"[REDACTED]")
            .field("challenge", &self.challenge)
            .field("method", &"S256")
            .finish()
    }
}

impl PkceChallenge {
    /// Raw `code_verifier` sent in the token exchange request.
    #[must_use]
    pub fn verifier(&self) -> &str {
        &self.verifier
    }

    /// URL-safe Base64 (no padding) `SHA-256(verifier)` sent in the authorize URL.
    #[must_use]
    pub fn challenge(&self) -> &str {
        &self.challenge
    }

    /// PKCE challenge method (`"S256"`).
    #[must_use]
    pub const fn method(&self) -> &'static str {
        "S256"
    }
}

/// Validate `verifier` per RFC 7636 and compute its `S256` PKCE challenge.
pub fn pkce_s256_challenge(verifier: impl Into<String>) -> Result<PkceChallenge, OAuth2Error> {
    let verifier = verifier.into();
    let valid_len = (43..=128).contains(&verifier.len());
    let valid_chars = verifier
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'));
    if !valid_len || !valid_chars {
        return Err(OAuth2Error::InvalidPkceVerifier);
    }
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = base64url_no_pad(&digest);
    Ok(PkceChallenge {
        verifier,
        challenge,
    })
}

/// Build a Discord `OAuth2` authorization URL with optional `state` and PKCE `S256` challenge.
#[must_use]
pub fn build_authorize_url(
    client_id: ApplicationId,
    redirect_uri: &str,
    scopes: &[&str],
    state: Option<&str>,
    pkce: Option<&PkceChallenge>,
) -> String {
    let mut pairs: Vec<(&str, String)> = vec![
        ("client_id", client_id.to_string()),
        ("response_type", String::from("code")),
        ("redirect_uri", redirect_uri.to_owned()),
        ("scope", scopes.join(" ")),
    ];
    if let Some(st) = state {
        pairs.push(("state", st.to_owned()));
    }
    if let Some(p) = pkce {
        pairs.push(("code_challenge", p.challenge().to_owned()));
        pairs.push(("code_challenge_method", p.method().to_owned()));
    }
    let query: Vec<String> = pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={}", percent_encode(&v)))
        .collect();
    format!("{DISCORD_OAUTH2_AUTHORIZE_URL}?{}", query.join("&"))
}

/// Supported `OAuth2` grant payloads for Discord Embedded Apps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OAuth2Grant {
    /// Exchange an authorization `code` returned by `discordSdk.commands.authorize`.
    AuthorizationCode {
        /// One-time `OAuth2` authorization code.
        code: String,
        /// Optional redirect URI matching the authorize call (omit for Embedded App SDK if unused).
        redirect_uri: Option<String>,
        /// Optional PKCE `code_verifier` matching the `S256` challenge.
        code_verifier: Option<String>,
    },
    /// Refresh an expiring access token.
    RefreshToken {
        /// Previously issued refresh token.
        refresh_token: String,
    },
}

/// Wire-ready Discord `OAuth2` token exchange form builder (client secrets redacted in `Debug`).
#[derive(Clone)]
pub struct OAuth2TokenExchange {
    client_id: ApplicationId,
    client_secret: String,
    grant: OAuth2Grant,
}

impl fmt::Debug for OAuth2TokenExchange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuth2TokenExchange")
            .field("client_id", &self.client_id)
            .field("client_secret", &"[REDACTED]")
            .field("grant", &self.grant)
            .finish()
    }
}

impl OAuth2TokenExchange {
    /// Create a token exchange payload for `client_id` and `client_secret`.
    pub fn new(
        client_id: ApplicationId,
        client_secret: impl Into<String>,
        grant: OAuth2Grant,
    ) -> Result<Self, OAuth2Error> {
        let client_secret = client_secret.into();
        if client_secret.is_empty() {
            return Err(OAuth2Error::EmptyField("client_secret"));
        }
        if let OAuth2Grant::AuthorizationCode { code, .. } = &grant
            && code.is_empty()
        {
            return Err(OAuth2Error::EmptyField("code"));
        } else if let OAuth2Grant::RefreshToken { refresh_token } = &grant
            && refresh_token.is_empty()
        {
            return Err(OAuth2Error::EmptyField("refresh_token"));
        }
        Ok(Self {
            client_id,
            client_secret,
            grant,
        })
    }

    /// Encode as `application/x-www-form-urlencoded` body bytes for `POST /api/v10/oauth2/token`.
    #[must_use]
    pub fn to_form_urlencoded(&self) -> String {
        let mut fields = vec![
            ("client_id", self.client_id.to_string()),
            ("client_secret", self.client_secret.clone()),
        ];
        match &self.grant {
            OAuth2Grant::AuthorizationCode {
                code,
                redirect_uri,
                code_verifier,
            } => {
                fields.push(("grant_type", String::from("authorization_code")));
                fields.push(("code", code.clone()));
                if let Some(uri) = redirect_uri {
                    fields.push(("redirect_uri", uri.clone()));
                }
                if let Some(v) = code_verifier {
                    fields.push(("code_verifier", v.clone()));
                }
            }
            OAuth2Grant::RefreshToken { refresh_token } => {
                fields.push(("grant_type", String::from("refresh_token")));
                fields.push(("refresh_token", refresh_token.clone()));
            }
        }
        fields
            .into_iter()
            .map(|(k, v)| format!("{k}={}", percent_encode(&v)))
            .collect::<Vec<_>>()
            .join("&")
    }
}

/// Decoded Discord `OAuth2` token exchange response.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuth2TokenResponse {
    /// `OAuth2` bearer access token passed back to `discordSdk.commands.authenticate`.
    pub access_token: String,
    /// Token type (normally `"Bearer"`).
    pub token_type: String,
    /// Lifetime in seconds.
    pub expires_in: u64,
    /// Optional refresh token.
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// Space-delimited granted `OAuth2` scopes.
    pub scope: String,
}

impl fmt::Debug for OAuth2TokenResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuth2TokenResponse")
            .field("access_token", &"[REDACTED]")
            .field("token_type", &self.token_type)
            .field("expires_in", &self.expires_in)
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("scope", &self.scope)
            .finish()
    }
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn base64url_no_pad(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(char::from(TABLE[((triple >> 18) & 0x3F) as usize]));
        out.push(char::from(TABLE[((triple >> 12) & 0x3F) as usize]));
        if chunk.len() > 1 {
            out.push(char::from(TABLE[((triple >> 6) & 0x3F) as usize]));
        }
        if chunk.len() > 2 {
            out.push(char::from(TABLE[(triple & 0x3F) as usize]));
        }
    }
    out
}
