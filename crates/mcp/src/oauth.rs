//! OAuth 2.1 authorization primitives for MCP (RFC 9728 Protected Resource Metadata,
//! RFC 7636 PKCE `S256`, and JWKS/JWT `EdDSA` + `HS256` token verification).

use std::collections::BTreeMap;
use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher as _, Hasher as _};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use hmac::{Hmac, KeyInit as _, Mac as _};
use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;
use tokio::sync::RwLock;

use crate::McpError;
use crate::auth::{BearerTokenValidator, McpFuture};

type HmacSha256 = Hmac<Sha256>;

static PKCE_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Well-known HTTP route for RFC 9728 OAuth 2.0 Protected Resource Metadata.
pub const WELL_KNOWN_OAUTH_PROTECTED_RESOURCE: &str = "/.well-known/oauth-protected-resource";

/// RFC 9728 OAuth 2.0 Protected Resource Metadata advertised by an MCP HTTP server at
/// `GET /.well-known/oauth-protected-resource` and linked from `401 WWW-Authenticate` headers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthProtectedResourceMetadata {
    /// Canonical resource identifier URI (e.g. `"https://mcp.example.com/mcp"`).
    pub resource: String,
    /// Trusted OAuth 2.1 authorization server issuer URLs.
    pub authorization_servers: Vec<String>,
    /// Supported OAuth scopes advertised to MCP clients.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes_supported: Vec<String>,
    /// Supported bearer token transport methods (defaults to `["header"]`).
    #[serde(default = "default_bearer_methods")]
    pub bearer_methods_supported: Vec<String>,
    /// Optional human-readable documentation URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_documentation: Option<String>,
}

fn default_bearer_methods() -> Vec<String> {
    vec![String::from("header")]
}

impl OAuthProtectedResourceMetadata {
    /// Construct RFC 9728 metadata for `resource` with one or more `authorization_servers`.
    #[must_use]
    pub fn new(resource: impl Into<String>, authorization_servers: Vec<String>) -> Self {
        Self {
            resource: resource.into(),
            authorization_servers,
            scopes_supported: Vec::new(),
            bearer_methods_supported: default_bearer_methods(),
            resource_documentation: None,
        }
    }

    /// Advertise supported OAuth scopes.
    #[must_use]
    pub fn with_scopes(mut self, scopes: Vec<String>) -> Self {
        self.scopes_supported = scopes;
        self
    }

    /// Attach an optional documentation URL.
    #[must_use]
    pub fn with_documentation(mut self, url: impl Into<String>) -> Self {
        self.resource_documentation = Some(url.into());
        self
    }

    /// Format an RFC 9728 `WWW-Authenticate` header pointing clients at the metadata endpoint.
    #[must_use]
    pub fn www_authenticate_header(&self, metadata_url: &str) -> String {
        if self.scopes_supported.is_empty() {
            format!("Bearer resource_metadata=\"{metadata_url}\"")
        } else {
            let scope = self.scopes_supported.join(" ");
            format!("Bearer resource_metadata=\"{metadata_url}\", scope=\"{scope}\"")
        }
    }
}

/// RFC 7636 PKCE `S256` challenge pair for OAuth 2.1 MCP clients.
#[derive(Clone)]
pub struct PkceChallenge {
    verifier: SecretString,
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
    /// Generate a fresh RFC 7636 PKCE `S256` verifier/challenge pair.
    #[must_use]
    pub fn generate() -> Self {
        let mut seed = Vec::with_capacity(64);
        let now_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos());
        seed.extend_from_slice(&now_nanos.to_le_bytes());
        seed.extend_from_slice(
            &PKCE_COUNTER
                .fetch_add(1, Ordering::Relaxed)
                .to_le_bytes(),
        );
        for _ in 0..4 {
            let mut hasher = RandomState::new().build_hasher();
            hasher.write(&seed);
            seed.extend_from_slice(&hasher.finish().to_le_bytes());
        }
        let digest = Sha256::digest(&seed);
        let verifier = base64url_encode(&digest);
        Self::from_verifier(verifier).unwrap_or_else(|_| {
            // 32 SHA-256 bytes encode to 43 base64url chars, always inside RFC 7636 [43, 128].
            let fallback = base64url_encode(&[0x5Au8; 32]);
            let challenge = base64url_encode(&Sha256::digest(fallback.as_bytes()));
            Self {
                verifier: SecretString::from(fallback),
                challenge,
            }
        })
    }

    /// Construct a PKCE `S256` challenge from an explicit RFC 7636 `code_verifier` (43..=128 chars).
    pub fn from_verifier(verifier: impl Into<String>) -> Result<Self, McpError> {
        let raw = verifier.into();
        if !(43..=128).contains(&raw.len())
            || !raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
        {
            return Err(McpError::InvalidArgs(String::from(
                "PKCE code_verifier must be 43..=128 RFC 7636 unreserved ASCII characters",
            )));
        }
        let challenge = base64url_encode(&Sha256::digest(raw.as_bytes()));
        Ok(Self {
            verifier: SecretString::from(raw),
            challenge,
        })
    }

    /// Expose the secret `code_verifier` strictly when redeeming the OAuth authorization code.
    #[must_use]
    pub fn expose_verifier(&self) -> &str {
        self.verifier.expose_secret()
    }

    /// Public `S256` `code_challenge` sent in the OAuth authorization request.
    #[must_use]
    pub fn code_challenge(&self) -> &str {
        &self.challenge
    }

    /// Always `"S256"` per OAuth 2.1.
    #[must_use]
    pub const fn code_challenge_method(&self) -> &'static str {
        "S256"
    }

    /// Build a complete OAuth 2.1 + RFC 8707 authorization URL including `code_challenge=S256`.
    #[must_use]
    pub fn build_authorize_url(
        &self,
        authorization_endpoint: &str,
        client_id: &str,
        redirect_uri: &str,
        scopes: &[&str],
        state: &str,
        resource: Option<&str>,
    ) -> String {
        let sep = if authorization_endpoint.contains('?') {
            '&'
        } else {
            '?'
        };
        let mut url = format!(
            "{authorization_endpoint}{sep}response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&state={}",
            percent_encode_query(client_id),
            percent_encode_query(redirect_uri),
            percent_encode_query(&self.challenge),
            percent_encode_query(state),
        );
        if !scopes.is_empty() {
            let joined = scopes.join(" ");
            url.push_str("&scope=");
            url.push_str(&percent_encode_query(&joined));
        }
        if let Some(res) = resource {
            url.push_str("&resource=");
            url.push_str(&percent_encode_query(res));
        }
        url
    }
}

/// JSON Web Key entry (RFC 7517) supporting `EdDSA` (`Ed25519` `OKP`) and `HS256` (`oct`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jwk {
    /// Key type (`"OKP"` for Ed25519, `"oct"` for symmetric HMAC).
    pub kty: String,
    /// Optional key identifier matched against JWT header `kid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kid: Option<String>,
    /// Optional algorithm hint (`"EdDSA"` or `"HS256"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alg: Option<String>,
    /// Optional public key use (`"sig"`).
    #[serde(rename = "use", default, skip_serializing_if = "Option::is_none")]
    pub key_use: Option<String>,
    /// Curve name for `OKP` keys (`"Ed25519"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crv: Option<String>,
    /// Base64URL-encoded 32-byte Ed25519 public key for `OKP` keys.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<String>,
    /// Base64URL-encoded symmetric key material for `oct` (`HS256`) keys.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k: Option<String>,
}

impl Jwk {
    /// Build an `EdDSA` (`OKP`/`Ed25519`) public JWK from an `ed25519_dalek::VerifyingKey`.
    #[must_use]
    pub fn from_ed25519_verifying_key(kid: impl Into<String>, key: &VerifyingKey) -> Self {
        Self {
            kty: String::from("OKP"),
            kid: Some(kid.into()),
            alg: Some(String::from("EdDSA")),
            key_use: Some(String::from("sig")),
            crv: Some(String::from("Ed25519")),
            x: Some(base64url_encode(key.as_bytes())),
            k: None,
        }
    }

    /// Build a symmetric `HS256` (`oct`) JWK from raw secret bytes.
    #[must_use]
    pub fn from_hs256_secret(kid: impl Into<String>, secret: &[u8]) -> Self {
        Self {
            kty: String::from("oct"),
            kid: Some(kid.into()),
            alg: Some(String::from("HS256")),
            key_use: Some(String::from("sig")),
            crv: None,
            x: None,
            k: Some(base64url_encode(secret)),
        }
    }
}

/// JSON Web Key Set document (`{"keys": [...]}`) per RFC 7517.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JwkSet {
    /// Keys advertised by the authorization server.
    pub keys: Vec<Jwk>,
}

impl JwkSet {
    /// Construct a `JwkSet` from an iterator of [`Jwk`]s.
    #[must_use]
    pub fn new(keys: impl IntoIterator<Item = Jwk>) -> Self {
        Self {
            keys: keys.into_iter().collect(),
        }
    }
}

/// Decoded JWT payload claims inspected by [`OAuth2JwksValidator`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JwtClaims {
    /// Subject (`sub`).
    #[serde(default)]
    pub sub: Option<String>,
    /// Issuer (`iss`).
    #[serde(default)]
    pub iss: Option<String>,
    /// Audience (`aud`, single string or array of strings).
    #[serde(default)]
    pub aud: Option<Value>,
    /// Expiration time (Unix seconds).
    #[serde(default)]
    pub exp: Option<u64>,
    /// Not-before time (Unix seconds).
    #[serde(default)]
    pub nbf: Option<u64>,
    /// Issued-at time (Unix seconds).
    #[serde(default)]
    pub iat: Option<u64>,
    /// Space-delimited OAuth scopes (`scope`).
    #[serde(default)]
    pub scope: Option<String>,
    /// Array-form OAuth scopes (`scp`, used by Entra ID / Okta).
    #[serde(default)]
    pub scp: Option<Vec<String>>,
    /// Any additional custom claims.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl JwtClaims {
    /// Check whether `aud` contains `expected`.
    #[must_use]
    pub fn matches_audience(&self, expected: &str) -> bool {
        match &self.aud {
            Some(Value::String(s)) => s == expected,
            Some(Value::Array(arr)) => arr.iter().any(|v| v.as_str() == Some(expected)),
            _ => false,
        }
    }

    /// Collect all granted scopes from `scope` (space-delimited) and `scp` (array).
    #[must_use]
    pub fn granted_scopes(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(raw) = &self.scope {
            for s in raw.split_whitespace() {
                out.push(s.to_owned());
            }
        }
        if let Some(arr) = &self.scp {
            out.extend(arr.iter().cloned());
        }
        out
    }
}

/// Validation policy enforced by [`OAuth2JwksValidator`].
#[derive(Clone, Debug)]
pub struct OAuth2JwksConfig {
    /// Expected JWT `iss` claim (when `Some`, tokens with a mismatched issuer are rejected).
    pub issuer: Option<String>,
    /// Expected JWT `aud` claim (typically the MCP resource URI).
    pub audience: Option<String>,
    /// Required OAuth scopes that MUST all be present in `scope`/`scp`.
    pub required_scopes: Vec<String>,
    /// Allowed clock skew leeway in seconds for `exp` / `nbf` (default `30`).
    pub clock_skew_secs: u64,
    /// JWKS cache TTL in seconds when fetching from a remote `jwks_uri` (default `300`).
    pub cache_ttl_secs: u64,
}

impl Default for OAuth2JwksConfig {
    fn default() -> Self {
        Self {
            issuer: None,
            audience: None,
            required_scopes: Vec::new(),
            clock_skew_secs: 30,
            cache_ttl_secs: 300,
        }
    }
}

impl OAuth2JwksConfig {
    /// Require an exact `iss` claim.
    #[must_use]
    pub fn with_issuer(mut self, issuer: impl Into<String>) -> Self {
        self.issuer = Some(issuer.into());
        self
    }

    /// Require an `aud` claim matching `audience`.
    #[must_use]
    pub fn with_audience(mut self, audience: impl Into<String>) -> Self {
        self.audience = Some(audience.into());
        self
    }

    /// Require all listed OAuth scopes.
    #[must_use]
    pub fn with_required_scopes(mut self, scopes: Vec<String>) -> Self {
        self.required_scopes = scopes;
        self
    }

    /// Override clock skew leeway in seconds.
    #[must_use]
    pub const fn with_clock_skew_secs(mut self, secs: u64) -> Self {
        self.clock_skew_secs = secs;
        self
    }

    /// Override remote JWKS cache TTL in seconds.
    #[must_use]
    pub const fn with_cache_ttl_secs(mut self, secs: u64) -> Self {
        self.cache_ttl_secs = secs;
        self
    }
}

enum JwksSource {
    Static(JwkSet),
    #[cfg(any(feature = "client", feature = "server"))]
    Remote {
        url: String,
        client: reqwest::Client,
        cache: RwLock<Option<(JwkSet, Instant)>>,
    },
}

/// OAuth 2.1 JWT validator verifying `EdDSA` (`Ed25519`) and `HS256` signatures against a static
/// or refreshable remote JWKS endpoint plus `exp`, `nbf`, `iss`, `aud`, and `scope` claims.
pub struct OAuth2JwksValidator {
    source: JwksSource,
    config: OAuth2JwksConfig,
}

impl OAuth2JwksValidator {
    /// Construct a validator backed by an inline [`JwkSet`] (offline-friendly).
    #[must_use]
    pub fn from_static_jwks(jwks: JwkSet, config: OAuth2JwksConfig) -> Self {
        Self {
            source: JwksSource::Static(jwks),
            config,
        }
    }

    /// Construct a validator that fetches and caches a remote JWKS JSON document over HTTP(S),
    /// automatically refreshing when TTL expires or an unseen `kid` appears.
    #[cfg(any(feature = "client", feature = "server"))]
    pub fn from_jwks_url(
        jwks_url: impl Into<String>,
        config: OAuth2JwksConfig,
    ) -> Result<Self, McpError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|err| McpError::Transport(format!("build JWKS reqwest client: {err}")))?;
        Ok(Self {
            source: JwksSource::Remote {
                url: jwks_url.into(),
                client,
                cache: RwLock::new(None),
            },
            config,
        })
    }

    /// Validate a raw compact JWT (`header.payload.signature`) and return verified [`JwtClaims`].
    pub async fn validate_jwt(&self, token: &str) -> Result<JwtClaims, McpError> {
        let mut parts = token.split('.');
        let (Some(header_b64), Some(payload_b64), Some(sig_b64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(McpError::Unauthorized(String::from(
                "malformed compact JWT (expected 3 dot-separated segments)",
            )));
        };

        let header_bytes = base64url_decode(header_b64)
            .map_err(|err| McpError::Unauthorized(format!("invalid JWT header encoding: {err}")))?;
        let header: JwtHeader = serde_json::from_slice(&header_bytes)
            .map_err(|err| McpError::Unauthorized(format!("invalid JWT header JSON: {err}")))?;

        if header.alg != "EdDSA" && header.alg != "HS256" {
            return Err(McpError::Unauthorized(format!(
                "unsupported JWT algorithm `{}` (expected EdDSA or HS256)",
                header.alg
            )));
        }

        let sig_bytes = base64url_decode(sig_b64).map_err(|err| {
            McpError::Unauthorized(format!("invalid JWT signature encoding: {err}"))
        })?;
        let signing_input = format!("{header_b64}.{payload_b64}");

        let jwks = self.load_jwks(header.kid.as_deref()).await?;
        verify_signature_against_jwks(&jwks, &header, signing_input.as_bytes(), &sig_bytes)?;

        let payload_bytes = base64url_decode(payload_b64).map_err(|err| {
            McpError::Unauthorized(format!("invalid JWT payload encoding: {err}"))
        })?;
        let claims: JwtClaims = serde_json::from_slice(&payload_bytes)
            .map_err(|err| McpError::Unauthorized(format!("invalid JWT claims JSON: {err}")))?;

        validate_claims(&claims, &self.config)?;
        Ok(claims)
    }

    async fn load_jwks(&self, wanted_kid: Option<&str>) -> Result<JwkSet, McpError> {
        match &self.source {
            JwksSource::Static(set) => Ok(set.clone()),
            #[cfg(any(feature = "client", feature = "server"))]
            JwksSource::Remote { url, client, cache } => {
                let ttl = Duration::from_secs(self.config.cache_ttl_secs.max(1));
                {
                    let guard = cache.read().await;
                    if let Some((set, fetched_at)) = guard.as_ref()
                        && fetched_at.elapsed() < ttl
                    {
                        let has_kid = wanted_kid.is_none_or(|kid| {
                            set.keys.iter().any(|k| k.kid.as_deref() == Some(kid))
                        });
                        if has_kid {
                            return Ok(set.clone());
                        }
                    }
                }
                let resp = client.get(url).send().await.map_err(|err| {
                    McpError::Unauthorized(format!("failed to fetch JWKS from `{url}`: {err}"))
                })?;
                if !resp.status().is_success() {
                    return Err(McpError::Unauthorized(format!(
                        "JWKS endpoint `{url}` returned HTTP {}",
                        resp.status()
                    )));
                }
                let body = resp.bytes().await.map_err(|err| {
                    McpError::Unauthorized(format!("failed reading JWKS body: {err}"))
                })?;
                let parsed: JwkSet = serde_json::from_slice(&body)
                    .map_err(|err| McpError::Unauthorized(format!("invalid JWKS JSON: {err}")))?;
                let mut guard = cache.write().await;
                *guard = Some((parsed.clone(), Instant::now()));
                Ok(parsed)
            }
        }
    }
}

impl BearerTokenValidator for OAuth2JwksValidator {
    fn validate<'a>(&'a self, token: &'a str) -> McpFuture<'a, Result<String, McpError>> {
        Box::pin(async move {
            let claims = self.validate_jwt(token).await?;
            Ok(claims.sub.unwrap_or_else(|| String::from("oauth2")))
        })
    }
}

#[derive(Deserialize)]
struct JwtHeader {
    alg: String,
    #[serde(default)]
    kid: Option<String>,
}

fn verify_signature_against_jwks(
    jwks: &JwkSet,
    header: &JwtHeader,
    signing_input: &[u8],
    sig_bytes: &[u8],
) -> Result<(), McpError> {
    let candidates: Vec<&Jwk> = jwks
        .keys
        .iter()
        .filter(|jwk| match (&header.kid, &jwk.kid) {
            (Some(want), Some(have)) => want == have,
            (Some(_), None) => false,
            (None, _) => true,
        })
        .collect();
    if candidates.is_empty() {
        return Err(McpError::Unauthorized(String::from(
            "no matching JWK found for token kid",
        )));
    }
    for jwk in candidates {
        if verify_single_jwk(jwk, &header.alg, signing_input, sig_bytes) {
            return Ok(());
        }
    }
    Err(McpError::Unauthorized(String::from(
        "JWT cryptographic signature verification failed",
    )))
}

fn verify_single_jwk(jwk: &Jwk, alg: &str, signing_input: &[u8], sig_bytes: &[u8]) -> bool {
    if alg == "EdDSA" {
        if jwk.kty != "OKP" || jwk.crv.as_deref() != Some("Ed25519") {
            return false;
        }
        let Some(x_b64) = jwk.x.as_deref() else {
            return false;
        };
        let Ok(pk_bytes) = base64url_decode(x_b64) else {
            return false;
        };
        let Ok(pk_arr): Result<[u8; 32], _> = pk_bytes.try_into() else {
            return false;
        };
        let Ok(verifying_key) = VerifyingKey::from_bytes(&pk_arr) else {
            return false;
        };
        let Ok(sig_arr): Result<[u8; 64], _> = sig_bytes.try_into() else {
            return false;
        };
        let signature = Signature::from_bytes(&sig_arr);
        verifying_key.verify_strict(signing_input, &signature).is_ok()
    } else if alg == "HS256" {
        if jwk.kty != "oct" {
            return false;
        }
        let Some(k_b64) = jwk.k.as_deref() else {
            return false;
        };
        let Ok(secret) = base64url_decode(k_b64) else {
            return false;
        };
        let Ok(mut mac) = HmacSha256::new_from_slice(&secret) else {
            return false;
        };
        mac.update(signing_input);
        let expected = mac.finalize().into_bytes();
        expected.len() == sig_bytes.len() && bool::from(expected.as_slice().ct_eq(sig_bytes))
    } else {
        false
    }
}

fn validate_claims(claims: &JwtClaims, cfg: &OAuth2JwksConfig) -> Result<(), McpError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());

    let Some(exp) = claims.exp else {
        return Err(McpError::Unauthorized(String::from(
            "JWT missing required `exp` claim",
        )));
    };
    if now > exp.saturating_add(cfg.clock_skew_secs) {
        return Err(McpError::Unauthorized(String::from("JWT has expired")));
    }
    if let Some(nbf) = claims.nbf
        && now.saturating_add(cfg.clock_skew_secs) < nbf
    {
        return Err(McpError::Unauthorized(String::from(
            "JWT is not yet valid (`nbf`)",
        )));
    }
    if let Some(expected_iss) = &cfg.issuer
        && claims.iss.as_deref() != Some(expected_iss.as_str())
    {
        return Err(McpError::Unauthorized(String::from("JWT `iss` mismatch")));
    }
    if let Some(expected_aud) = &cfg.audience
        && !claims.matches_audience(expected_aud)
    {
        return Err(McpError::Unauthorized(String::from("JWT `aud` mismatch")));
    }
    if !cfg.required_scopes.is_empty() {
        let granted = claims.granted_scopes();
        for required in &cfg.required_scopes {
            if !granted.iter().any(|g| g == required) {
                return Err(McpError::Unauthorized(format!(
                    "JWT missing required OAuth scope `{required}`"
                )));
            }
        }
    }
    Ok(())
}

/// Sign a compact RFC 7519 JWT using `EdDSA` (`Ed25519`).
pub fn sign_eddsa_jwt(
    kid: Option<&str>,
    claims: &JwtClaims,
    signing_key: &SigningKey,
) -> Result<String, McpError> {
    let mut header = json!({ "alg": "EdDSA", "typ": "JWT" });
    if let Some(k) = kid
        && let Some(obj) = header.as_object_mut()
    {
        obj.insert(String::from("kid"), Value::String(k.to_owned()));
    }
    let header_b64 = base64url_encode(&serde_json::to_vec(&header)?);
    let payload_b64 = base64url_encode(&serde_json::to_vec(claims)?);
    let signing_input = format!("{header_b64}.{payload_b64}");
    let sig = signing_key.sign(signing_input.as_bytes());
    let sig_b64 = base64url_encode(&sig.to_bytes());
    Ok(format!("{signing_input}.{sig_b64}"))
}

/// Sign a compact RFC 7519 JWT using `HS256`.
pub fn sign_hs256_jwt(
    kid: Option<&str>,
    claims: &JwtClaims,
    secret: &[u8],
) -> Result<String, McpError> {
    let mut header = json!({ "alg": "HS256", "typ": "JWT" });
    if let Some(k) = kid
        && let Some(obj) = header.as_object_mut()
    {
        obj.insert(String::from("kid"), Value::String(k.to_owned()));
    }
    let header_b64 = base64url_encode(&serde_json::to_vec(&header)?);
    let payload_b64 = base64url_encode(&serde_json::to_vec(claims)?);
    let signing_input = format!("{header_b64}.{payload_b64}");
    let mut mac = HmacSha256::new_from_slice(secret)
        .map_err(|err| McpError::InvalidArgs(format!("invalid HS256 key: {err}")))?;
    mac.update(signing_input.as_bytes());
    let sig_b64 = base64url_encode(&mac.finalize().into_bytes());
    Ok(format!("{signing_input}.{sig_b64}"))
}

const B64URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Encode bytes using unpadded URL-safe Base64 (RFC 4648 §5).
#[must_use]
pub fn base64url_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, rem) = input.as_chunks::<3>();
    for &[a, b, c] in chunks {
        let n = (u32::from(a) << 16) | (u32::from(b) << 8) | u32::from(c);
        out.push(B64URL_ALPHABET[((n >> 18) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 12) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 6) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[(n & 0x3F) as usize] as char);
    }
    if rem.len() == 2 {
        let n = (u32::from(rem[0]) << 16) | (u32::from(rem[1]) << 8);
        out.push(B64URL_ALPHABET[((n >> 18) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 12) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 6) & 0x3F) as usize] as char);
    } else if rem.len() == 1 {
        let n = u32::from(rem[0]) << 16;
        out.push(B64URL_ALPHABET[((n >> 18) & 0x3F) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 12) & 0x3F) as usize] as char);
    }
    out
}

/// Decode unpadded (or padded) URL-safe Base64 (RFC 4648 §5).
pub fn base64url_decode(input: &str) -> Result<Vec<u8>, String> {
    let trimmed = input.trim_end_matches('=');
    let mut vals = Vec::with_capacity(trimmed.len());
    for byte in trimmed.bytes() {
        let v = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return Err(format!("invalid base64url byte 0x{byte:02x}")),
        };
        vals.push(v);
    }
    if vals.len() % 4 == 1 {
        return Err(String::from("invalid base64url length"));
    }
    let mut out = Vec::with_capacity((vals.len() * 3) / 4);
    let (chunks, rem) = vals.as_chunks::<4>();
    for &[a, b, c, d] in chunks {
        out.push((a << 2) | (b >> 4));
        out.push((b << 4) | (c >> 2));
        out.push((c << 6) | d);
    }
    if rem.len() == 3 {
        out.push((rem[0] << 2) | (rem[1] >> 4));
        out.push((rem[1] << 4) | (rem[2] >> 2));
    } else if rem.len() == 2 {
        out.push((rem[0] << 2) | (rem[1] >> 4));
    }
    Ok(out)
}

fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            let hi = char::from_digit(u32::from(b >> 4), 16)
                .unwrap_or('0')
                .to_ascii_uppercase();
            let lo = char::from_digit(u32::from(b & 0x0F), 16)
                .unwrap_or('0')
                .to_ascii_uppercase();
            out.push('%');
            out.push(hi);
            out.push(lo);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_s256_matches_rfc7636_and_builds_authorize_url() {
        // RFC 7636 Appendix B test vector
        let pkce = PkceChallenge::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")
            .expect("valid verifier");
        assert_eq!(
            pkce.code_challenge(),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let url = pkce.build_authorize_url(
            "https://auth.example.com/authorize",
            "relega-client",
            "http://127.0.0.1:8787/cb",
            &["mcp:read", "mcp:tools"],
            "st-42",
            Some("https://mcp.example.com/mcp"),
        );
        assert!(url.contains("code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("resource=https%3A%2F%2Fmcp.example.com%2Fmcp"));
        assert!(!format!("{pkce:?}").contains(pkce.expose_verifier()));
    }

    #[tokio::test]
    async fn eddsa_and_hs256_jwks_validation_enforces_sig_exp_iss_aud_scopes() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_secs();
        let signing = SigningKey::from_bytes(&[7u8; 32]);
        let jwk_ed = Jwk::from_ed25519_verifying_key("ed-1", &signing.verifying_key());
        let hs_secret = b"super-secret-hs256-key-32-bytes!";
        let jwk_hs = Jwk::from_hs256_secret("hs-1", hs_secret);

        let validator = OAuth2JwksValidator::from_static_jwks(
            JwkSet::new([jwk_ed, jwk_hs]),
            OAuth2JwksConfig::default()
                .with_issuer("https://auth.example.com")
                .with_audience("https://mcp.example.com/mcp")
                .with_required_scopes(vec![String::from("mcp:read")]),
        );

        let valid_claims = JwtClaims {
            sub: Some(String::from("alice")),
            iss: Some(String::from("https://auth.example.com")),
            aud: Some(Value::String(String::from("https://mcp.example.com/mcp"))),
            exp: Some(now + 600),
            scope: Some(String::from("mcp:read mcp:write")),
            ..JwtClaims::default()
        };

        let ed_jwt = sign_eddsa_jwt(Some("ed-1"), &valid_claims, &signing).expect("sign ed");
        let subject = validator.validate(&ed_jwt).await.expect("eddsa valid");
        assert_eq!(subject, "alice");

        let hs_jwt = sign_hs256_jwt(Some("hs-1"), &valid_claims, hs_secret).expect("sign hs");
        let subject_hs = validator.validate(&hs_jwt).await.expect("hs256 valid");
        assert_eq!(subject_hs, "alice");

        // Wrong scope -> rejected
        let mut missing_scope = valid_claims.clone();
        missing_scope.scope = Some(String::from("other:scope"));
        let bad_scope_jwt =
            sign_eddsa_jwt(Some("ed-1"), &missing_scope, &signing).expect("sign scope");
        assert!(validator.validate(&bad_scope_jwt).await.is_err());

        // Expired -> rejected
        let mut expired = valid_claims;
        expired.exp = Some(now.saturating_sub(120));
        let exp_jwt = sign_eddsa_jwt(Some("ed-1"), &expired, &signing).expect("sign exp");
        assert!(validator.validate(&exp_jwt).await.is_err());
    }
}
