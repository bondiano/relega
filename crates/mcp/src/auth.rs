//! Zero-leak per-user MCP client credentials, constant-time MCP server Bearer/OAuth
//! authentication, and recursive JSON secret redaction for `relega_inspect_actor`.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, PoisonError, RwLock};

use relega_omni::OmniKey;
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::Value;
use subtle::ConstantTimeEq as _;

use crate::McpError;
use crate::oauth::OAuth2JwksValidator;

/// Boxed `Send` future used across async MCP traits.
pub type McpFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Ephemeral per-user MCP credentials resolved strictly at tool-execution time.
///
/// Intentionally does **not** implement `serde::Serialize` and redacts all secret
/// fields in `Debug` output so OAuth/Bearer tokens can never be persisted into
/// `StepJournal`, `AgentRunState`, or `relega-inspect` payloads.
#[derive(Clone, Default)]
pub struct McpCredentials {
    /// Optional `OAuth2` / Bearer token sent as `Authorization: Bearer <token>`.
    pub bearer_token: Option<SecretString>,
    /// Optional additional secret HTTP headers (e.g. `X-Api-Key`).
    pub headers: BTreeMap<String, SecretString>,
}

impl McpCredentials {
    /// Construct credentials carrying a single Bearer / `OAuth2` access token.
    #[must_use]
    pub fn bearer(token: impl Into<String>) -> Self {
        Self {
            bearer_token: Some(SecretString::from(token.into())),
            headers: BTreeMap::new(),
        }
    }

    /// Attach an additional secret HTTP header.
    #[must_use]
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers
            .insert(name.into(), SecretString::from(value.into()));
        self
    }

    /// Borrow the raw bearer token strictly when constructing an outbound transport request.
    #[must_use]
    pub fn expose_bearer(&self) -> Option<&str> {
        self.bearer_token.as_ref().map(SecretString::expose_secret)
    }

    /// Iterate over `(header_name, secret_value)` pairs strictly at outbound request time.
    pub fn expose_headers(&self) -> impl Iterator<Item = (&str, &str)> {
        self.headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.expose_secret()))
    }
}

impl fmt::Debug for McpCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let header_keys: Vec<&str> = self.headers.keys().map(String::as_str).collect();
        f.debug_struct("McpCredentials")
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("header_names", &header_keys)
            .finish()
    }
}

/// Async provider resolving per-user `OAuth2` / Bearer credentials at MCP tool invocation time.
///
/// Relega calls [`CredentialProvider::resolve`] right before sending a live MCP tool call
/// and drops the returned [`McpCredentials`] immediately afterward without storing it in
/// any durable snapshot or journal.
pub trait CredentialProvider: Send + Sync {
    /// Resolve credentials for `(actor_key, server_name)`.
    fn resolve<'a>(
        &'a self,
        actor_key: &'a OmniKey,
        server_name: &'a str,
    ) -> McpFuture<'a, Result<Option<McpCredentials>, McpError>>;
}

/// No-op credential provider returning `Ok(None)` for unauthenticated local servers.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoCredentials;

impl CredentialProvider for NoCredentials {
    fn resolve<'a>(
        &'a self,
        _actor_key: &'a OmniKey,
        _server_name: &'a str,
    ) -> McpFuture<'a, Result<Option<McpCredentials>, McpError>> {
        Box::pin(async { Ok(None) })
    }
}

/// Thread-safe in-memory per-user credential store keyed by `(actor_key.storage_key(), server_name)`.
#[derive(Clone, Debug, Default)]
pub struct PerUserCredentialStore {
    entries: Arc<RwLock<BTreeMap<(String, String), McpCredentials>>>,
}

impl PerUserCredentialStore {
    /// Create an empty per-user credential store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Store or replace credentials for `(actor_key, server_name)`.
    pub fn set(
        &self,
        actor_key: &OmniKey,
        server_name: impl Into<String>,
        credentials: McpCredentials,
    ) {
        let mut guard = self.entries.write().unwrap_or_else(PoisonError::into_inner);
        guard.insert((actor_key.storage_key(), server_name.into()), credentials);
    }

    /// Revoke credentials for `(actor_key, server_name)`.
    pub fn remove(&self, actor_key: &OmniKey, server_name: &str) -> bool {
        let mut guard = self.entries.write().unwrap_or_else(PoisonError::into_inner);
        guard
            .remove(&(actor_key.storage_key(), server_name.to_owned()))
            .is_some()
    }
}

impl CredentialProvider for PerUserCredentialStore {
    fn resolve<'a>(
        &'a self,
        actor_key: &'a OmniKey,
        server_name: &'a str,
    ) -> McpFuture<'a, Result<Option<McpCredentials>, McpError>> {
        let key = (actor_key.storage_key(), server_name.to_owned());
        let found = {
            let guard = self.entries.read().unwrap_or_else(PoisonError::into_inner);
            guard.get(&key).cloned()
        };
        Box::pin(async move { Ok(found) })
    }
}

/// Custom async `OAuth2` / JWT token validator for [`crate::server::RelegaMcpServer`].
pub trait BearerTokenValidator: Send + Sync {
    /// Validate a presented Bearer token, returning an authenticated subject label on success.
    fn validate<'a>(&'a self, token: &'a str) -> McpFuture<'a, Result<String, McpError>>;
}

/// Authentication policy for [`crate::server::RelegaMcpServer`] HTTP endpoints.
#[derive(Clone)]
pub enum McpServerAuth {
    /// Verify `Authorization: Bearer <token>` against static tokens in constant time.
    BearerTokens(Vec<SecretString>),
    /// Delegate token verification to a custom `OAuth2` / JWT validator.
    Custom(Arc<dyn BearerTokenValidator>),
    /// Explicitly disable HTTP authentication (recommended only for local loopback / stdio).
    AllowUnauthenticated,
}

impl fmt::Debug for McpServerAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BearerTokens(tokens) => f
                .debug_tuple("BearerTokens")
                .field(&format!("[{} redacted tokens]", tokens.len()))
                .finish(),
            Self::Custom(_) => f.write_str("Custom(<validator>)"),
            Self::AllowUnauthenticated => f.write_str("AllowUnauthenticated"),
        }
    }
}

impl McpServerAuth {
    /// Construct constant-time static Bearer token authentication.
    #[must_use]
    pub fn bearer(token: impl Into<String>) -> Self {
        Self::BearerTokens(vec![SecretString::from(token.into())])
    }

    /// Construct OAuth 2.1 JWKS/JWT Bearer authentication.
    #[must_use]
    pub fn oauth2_jwks(validator: OAuth2JwksValidator) -> Self {
        Self::Custom(Arc::new(validator))
    }

    /// Authenticate an `Authorization` header value (`"Bearer <token>"`).
    pub async fn verify_authorization(&self, header: Option<&str>) -> Result<String, McpError> {
        match self {
            Self::AllowUnauthenticated => Ok(String::from("local")),
            Self::BearerTokens(allowed) => {
                let Some(token) = extract_bearer_token(header) else {
                    return Err(McpError::Unauthorized(String::from(
                        "missing or malformed Authorization: Bearer header",
                    )));
                };
                let token_bytes = token.as_bytes();
                let mut matched = false;
                for candidate in allowed {
                    let cand_bytes = candidate.expose_secret().as_bytes();
                    if cand_bytes.len() == token_bytes.len()
                        && bool::from(cand_bytes.ct_eq(token_bytes))
                    {
                        matched = true;
                    }
                }
                if matched {
                    Ok(String::from("bearer"))
                } else {
                    Err(McpError::Unauthorized(String::from("invalid bearer token")))
                }
            }
            Self::Custom(validator) => {
                let Some(token) = extract_bearer_token(header) else {
                    return Err(McpError::Unauthorized(String::from(
                        "missing or malformed Authorization: Bearer header",
                    )));
                };
                validator.validate(token).await
            }
        }
    }
}

fn extract_bearer_token(header: Option<&str>) -> Option<&str> {
    let raw = header?.trim();
    let rest = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))?;
    let trimmed = rest.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

const SENSITIVE_KEY_MARKERS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "api_key",
    "apikey",
    "authorization",
    "cookie",
    "credential",
    "private_key",
    "access_key",
    "refresh_key",
    "session_key",
    "bearer",
];

/// Recursively scrub sensitive fields from a JSON actor state snapshot before exposing it
/// over `relega_inspect_actor`.
pub fn redact_sensitive_json(value: &mut Value) {
    if let Value::Object(map) = value {
        for (k, v) in map.iter_mut() {
            let lower = k.to_ascii_lowercase();
            if SENSITIVE_KEY_MARKERS.iter().any(|m| lower.contains(m)) {
                *v = Value::String(String::from("[REDACTED]"));
            } else {
                redact_sensitive_json(v);
            }
        }
    } else if let Value::Array(items) = value {
        for item in items {
            redact_sensitive_json(item);
        }
    }
}
