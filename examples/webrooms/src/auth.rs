//! Local session authentication via `HttpOnly` cookies and `Authorization: Bearer`.
//!
//! Tokens are never read from URL query parameters and never printed in logs or
//! `Debug` output.

use std::collections::hash_map::RandomState;
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::fs::File;
use std::hash::{BuildHasher, Hasher};
use std::io::Read;
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicU64, Ordering},
};

use axum::http::header::{AUTHORIZATION, COOKIE, ORIGIN};
use axum::http::{HeaderMap, StatusCode};

/// Cookie name holding the opaque authenticated session token.
pub(crate) const SESSION_COOKIE: &str = "relega_session";

/// Opaque session token whose `Debug` output is always redacted.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct SecretToken(String);

impl SecretToken {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// In-memory session store for local authenticated rooms.
pub(crate) struct AuthStore {
    users: BTreeSet<Arc<str>>,
    sessions: Mutex<HashMap<SecretToken, Arc<str>>>,
    counter: AtomicU64,
}

impl AuthStore {
    pub(crate) fn with_users(usernames: &[&str]) -> Self {
        let users = usernames.iter().map(|&name| Arc::from(name)).collect();
        Self {
            users,
            sessions: Mutex::new(HashMap::new()),
            counter: AtomicU64::new(1),
        }
    }

    pub(crate) fn has_user(&self, username: &str) -> bool {
        self.users.contains(username)
    }

    pub(crate) fn users(&self) -> Vec<String> {
        self.users.iter().map(ToString::to_string).collect()
    }

    /// Issue a fresh opaque session token for an existing user.
    pub(crate) fn login(&self, username: &str) -> Option<(Arc<str>, SecretToken)> {
        let user = self.users.get(username).cloned()?;
        let token = self.generate_token();
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(token.clone(), Arc::clone(&user));
        Some((user, token))
    }

    /// Revoke the session token presented in the request headers, if any.
    pub(crate) fn logout(&self, headers: &HeaderMap) -> bool {
        let Some(token) = extract_token(headers) else {
            return false;
        };
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&SecretToken(token))
            .is_some()
    }

    /// Authenticate a request from `Authorization: Bearer` or `HttpOnly` cookie.
    pub(crate) fn authenticate(&self, headers: &HeaderMap) -> Result<Arc<str>, StatusCode> {
        let token = extract_token(headers).ok_or(StatusCode::UNAUTHORIZED)?;
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&SecretToken(token))
            .cloned()
            .ok_or(StatusCode::UNAUTHORIZED)
    }

    fn generate_token(&self) -> SecretToken {
        let mut bytes = [0_u8; 24];
        if let Ok(mut urandom) = File::open("/dev/urandom")
            && urandom.read_exact(&mut bytes).is_ok()
        {
            return SecretToken(encode_hex(&bytes));
        }
        // Portable fallback using OS-seeded RandomState + monotonic counter.
        let seq = self.counter.fetch_add(1, Ordering::Relaxed);
        for chunk in bytes.as_chunks_mut::<8>().0 {
            let mut hasher = RandomState::new().build_hasher();
            hasher.write_u64(seq);
            chunk.copy_from_slice(&hasher.finish().to_ne_bytes());
        }
        SecretToken(encode_hex(&bytes))
    }
}

/// Build the `Set-Cookie` header value for an authenticated session.
pub(crate) fn session_cookie_header(token: &SecretToken) -> String {
    format!(
        "{SESSION_COOKIE}={}; HttpOnly; SameSite=Strict; Path=/",
        token.as_str()
    )
}

/// Build a `Set-Cookie` header value that clears the session cookie.
pub(crate) fn clear_cookie_header() -> String {
    format!("{SESSION_COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0")
}

/// Reject cross-site browser requests before upgrade or state mutation.
pub(crate) fn verify_origin(headers: &HeaderMap, port: u16) -> Result<(), StatusCode> {
    if let Some(origin) = headers.get(ORIGIN)
        && origin != format!("http://127.0.0.1:{port}").as_str()
        && origin != format!("http://localhost:{port}").as_str()
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}

/// Validate room and user identifiers accepted over HTTP/WS paths.
pub(crate) fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn extract_token(headers: &HeaderMap) -> Option<String> {
    if let Some(value) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok())
        && let Some(bearer) = value.strip_prefix("Bearer ")
    {
        let token = bearer.trim();
        if !token.is_empty() {
            return Some(token.to_owned());
        }
    }
    if let Some(cookie_header) = headers.get(COOKIE).and_then(|v| v.to_str().ok()) {
        for part in cookie_header.split(';') {
            let trimmed = part.trim();
            if let Some(value) = trimmed.strip_prefix(&format!("{SESSION_COOKIE}="))
                && !value.is_empty()
            {
                return Some(value.to_owned());
            }
        }
    }
    None
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}
