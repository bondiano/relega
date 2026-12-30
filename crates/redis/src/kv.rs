//! Redis / Valkey implementation of [`relega_storage::KeyValueStore`].
//!
//! Stores an 8-byte big-endian version header inline with every value so Lua 5.1 scripts
//! execute compare-and-set and compare-and-delete atomically without 53-bit float precision
//! loss. Connection drops and command timeouts invalidate the cached multiplexed connection
//! under a monotonic generation counter and surface as `BackendErrorKind::Unavailable` or `Io`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use redis::aio::MultiplexedConnection;
use redis::{AsyncCommands as _, Client, RedisError, Script, Value as RedisValue, cmd};
use relega_storage::{
    BackendErrorKind, CasExpected, CasOutcome, KeyValueStore, ScanPage, StorageError, StoredValue,
    Version,
};
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::timeout;

const HEADER_LEN: usize = 8;

/// Maximum millisecond TTL passed to Redis/Valkey `PX`: exact in Lua 5.1 IEEE-754 doubles
/// (`< 2^53`) and safe against signed `i64` overflow when added to current Unix epoch ms
/// (~142,000 years).
const MAX_TTL_MS: u64 = (1_u64 << 52) - 1;

/// Lua 5.1 helper incrementing an 8-byte big-endian unsigned integer string with exact
/// 64-bit carry propagation (avoids Lua 5.1's 53-bit float precision ceiling).
/// Passes `ARGV[3]` directly to `PX` as a decimal string without `tonumber`.
const LUA_SET_SCRIPT: &str = r"
local function next_ver(cur)
  local b = {0,0,0,0,0,0,0,0}
  if cur and #cur >= 8 then
    b = {string.byte(cur, 1, 8)}
  end
  local carry = 1
  for i = 8, 1, -1 do
    local sum = b[i] + carry
    if sum >= 256 then
      b[i] = sum - 256
      carry = 1
    else
      b[i] = sum
      carry = 0
      break
    end
  end
  return string.char(b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8])
end

local key = KEYS[1]
local val = ARGV[1]
local ttl_mode = tonumber(ARGV[2])

local cur = redis.call('GET', key)
local ver = next_ver(cur)
if ttl_mode == 0 then
  redis.call('DEL', key)
elseif ttl_mode == 1 then
  redis.call('SET', key, ver .. val, 'PX', ARGV[3])
else
  redis.call('SET', key, ver .. val)
end
return ver
";

/// Atomic Lua CAS script (`Absent | Version | Exact`) preserving TTL untouched on conflict,
/// supporting zero-TTL delete (`ttl_mode == 0`), native `PX` TTL (`ttl_mode == 1`, passing
/// `ARGV[5]` directly without `tonumber`), and clearing prior TTL on `None` (`ttl_mode == 2`).
const LUA_CAS_SCRIPT: &str = r"
local function next_ver(cur)
  local b = {0,0,0,0,0,0,0,0}
  if cur and #cur >= 8 then
    b = {string.byte(cur, 1, 8)}
  end
  local carry = 1
  for i = 8, 1, -1 do
    local sum = b[i] + carry
    if sum >= 256 then
      b[i] = sum - 256
      carry = 1
    else
      b[i] = sum
      carry = 0
      break
    end
  end
  return string.char(b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8])
end

local key = KEYS[1]
local exp_kind = tonumber(ARGV[1])
local exp_bytes = ARGV[2]
local next_val = ARGV[3]
local ttl_mode = tonumber(ARGV[4])

local cur = redis.call('GET', key)
local matched = false
if exp_kind == 0 then
  matched = (cur == false)
elseif exp_kind == 1 then
  matched = (cur ~= false and #cur >= 8 and string.sub(cur, 1, 8) == exp_bytes)
elseif exp_kind == 2 then
  matched = (cur ~= false and #cur >= 8 and string.sub(cur, 9) == exp_bytes)
end

if not matched then
  if cur == false then
    return {0, false}
  end
  return {0, cur}
end

local ver = next_ver(cur)
if ttl_mode == 0 then
  redis.call('DEL', key)
elseif ttl_mode == 1 then
  redis.call('SET', key, ver .. next_val, 'PX', ARGV[5])
else
  redis.call('SET', key, ver .. next_val)
end
return {1, ver}
";

/// Atomic Lua compare-and-delete script checking the 8-byte big-endian version header
/// and deleting the key only on exact match without returning stored payloads on mismatch.
const LUA_CAD_SCRIPT: &str = r"
local key = KEYS[1]
local exp_ver = ARGV[1]

local cur = redis.call('GET', key)
if cur ~= false and #cur >= 8 and string.sub(cur, 1, 8) == exp_ver then
  redis.call('DEL', key)
  return 1
end
return 0
";

/// Configuration for [`RedisKvStore`].
#[derive(Clone)]
pub struct RedisConfig {
    /// Redis/Valkey connection URL (credentials are redacted in [`fmt::Debug`]).
    pub url: String,
    /// Optional key prefix isolating keys within a shared Redis/Valkey database.
    pub key_prefix: String,
    /// Maximum time allowed to establish a connection.
    pub connect_timeout: Duration,
    /// Maximum time allowed per individual Redis command.
    pub command_timeout: Duration,
}

impl fmt::Debug for RedisConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedisConfig")
            .field("url", &redact_redis_url(&self.url))
            .field("key_prefix", &self.key_prefix)
            .field("connect_timeout", &self.connect_timeout)
            .field("command_timeout", &self.command_timeout)
            .finish()
    }
}

impl RedisConfig {
    /// Build a configuration targeting `url` with safe 5-second timeouts and empty key prefix.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            key_prefix: String::new(),
            connect_timeout: Duration::from_secs(5),
            command_timeout: Duration::from_secs(5),
        }
    }

    /// Scope every stored key under `prefix`.
    #[must_use]
    pub fn with_key_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.key_prefix = prefix.into();
        self
    }

    /// Override connection and per-command timeouts.
    #[must_use]
    pub const fn with_timeouts(
        mut self,
        connect_timeout: Duration,
        command_timeout: Duration,
    ) -> Self {
        self.connect_timeout = connect_timeout;
        self.command_timeout = command_timeout;
        self
    }
}

/// Async Redis / Valkey [`KeyValueStore`] with native `PX` TTL, atomic Lua CAS, and
/// opaque-cursor `SCAN`.
#[derive(Clone)]
pub struct RedisKvStore {
    inner: Arc<RedisInner>,
}

struct CachedConn {
    generation: u64,
    conn: MultiplexedConnection,
}

struct RedisInner {
    client: Client,
    key_prefix: String,
    connect_timeout: Duration,
    command_timeout: Duration,
    conn: AsyncMutex<Option<CachedConn>>,
    next_generation: AtomicU64,
    set_script: Script,
    cas_script: Script,
    cad_script: Script,
}

impl fmt::Debug for RedisKvStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedisKvStore")
            .field("key_prefix", &self.inner.key_prefix)
            .field("command_timeout", &self.inner.command_timeout)
            .finish_non_exhaustive()
    }
}

impl RedisKvStore {
    /// Connect to a Redis or Valkey server at `url` and verify connectivity with `PING`.
    pub async fn connect(url: impl Into<String>) -> Result<Self, StorageError> {
        Self::connect_with_config(RedisConfig::new(url)).await
    }

    /// Connect using explicit timeouts and key prefix, verifying server reachability via `PING`.
    pub async fn connect_with_config(config: RedisConfig) -> Result<Self, StorageError> {
        if config.key_prefix.contains('\0') {
            return Err(StorageError::InvalidKey);
        }
        let client = Client::open(config.url.as_str()).map_err(map_redis_err)?;
        let store = Self {
            inner: Arc::new(RedisInner {
                client,
                key_prefix: config.key_prefix,
                connect_timeout: config.connect_timeout,
                command_timeout: config.command_timeout,
                conn: AsyncMutex::new(None),
                next_generation: AtomicU64::new(1),
                set_script: Script::new(LUA_SET_SCRIPT),
                cas_script: Script::new(LUA_CAS_SCRIPT),
                cad_script: Script::new(LUA_CAD_SCRIPT),
            }),
        };
        store.ping().await?;
        Ok(store)
    }

    /// Execute `PING` to confirm server health and establish/refresh the connection.
    pub async fn ping(&self) -> Result<String, StorageError> {
        let (conn_gen, mut conn) = self.get_connection().await?;
        self.run_cmd(conn_gen, cmd("PING").query_async(&mut conn))
            .await
    }

    /// Query Redis `INFO server` string (for distinguishing Redis vs Valkey in verification runs).
    pub async fn server_info(&self) -> Result<String, StorageError> {
        let (conn_gen, mut conn) = self.get_connection().await?;
        self.run_cmd(conn_gen, cmd("INFO").arg("server").query_async(&mut conn))
            .await
    }

    pub(crate) fn key_prefix(&self) -> &str {
        &self.inner.key_prefix
    }

    pub(crate) async fn get_connection(
        &self,
    ) -> Result<(u64, MultiplexedConnection), StorageError> {
        let mut guard = self.inner.conn.lock().await;
        if let Some(cached) = guard.as_ref() {
            return Ok((cached.generation, cached.conn.clone()));
        }
        let fresh = timeout(
            self.inner.connect_timeout,
            self.inner.client.get_multiplexed_async_connection(),
        )
        .await
        .map_err(|_| {
            StorageError::backend(
                BackendErrorKind::Unavailable,
                "timed out connecting to Redis/Valkey",
            )
        })?
        .map_err(map_redis_err)?;
        let generation = self.inner.next_generation.fetch_add(1, Ordering::Relaxed);
        *guard = Some(CachedConn {
            generation,
            conn: fresh.clone(),
        });
        Ok((generation, fresh))
    }

    pub(crate) async fn run_cmd<T, F>(&self, generation: u64, fut: F) -> Result<T, StorageError>
    where
        F: Future<Output = Result<T, RedisError>>,
    {
        match run_with_timeout(self.inner.command_timeout, fut).await {
            Ok(Ok(val)) => Ok(val),
            Ok(Err(err)) => {
                self.invalidate_if_connection_error(generation, &err).await;
                Err(map_redis_err(err))
            }
            Err(timeout_err) => {
                self.invalidate_connection(generation).await;
                Err(timeout_err)
            }
        }
    }

    async fn invalidate_if_connection_error(&self, generation: u64, err: &RedisError) {
        if err.is_connection_dropped()
            || err.is_io_error()
            || err.is_connection_refusal()
            || err.is_timeout()
            || err.is_unrecoverable_error()
        {
            self.invalidate_connection(generation).await;
        }
    }

    async fn invalidate_connection(&self, generation: u64) {
        let mut guard = self.inner.conn.lock().await;
        if guard
            .as_ref()
            .is_some_and(|cached| cached.generation == generation)
        {
            *guard = None;
        }
    }

    fn full_key(&self, key: &str) -> Result<String, StorageError> {
        if key.is_empty() || key.contains('\0') {
            return Err(StorageError::InvalidKey);
        }
        Ok(format!("{}{key}", self.inner.key_prefix))
    }

    fn full_prefix(&self, prefix: &str) -> Result<String, StorageError> {
        if prefix.contains('\0') {
            return Err(StorageError::InvalidKey);
        }
        Ok(format!("{}{prefix}", self.inner.key_prefix))
    }
}

impl KeyValueStore for RedisKvStore {
    fn get(&self, key: &str) -> impl Future<Output = Result<Option<Vec<u8>>, StorageError>> + Send {
        let key = key.to_owned();
        async move { Ok(self.get_versioned(&key).await?.map(|sv| sv.value)) }
    }

    fn get_versioned(
        &self,
        key: &str,
    ) -> impl Future<Output = Result<Option<StoredValue>, StorageError>> + Send {
        let key = key.to_owned();
        async move {
            let full = self.full_key(&key)?;
            let (conn_gen, mut conn) = self.get_connection().await?;
            let raw: Option<Vec<u8>> = self
                .run_cmd(conn_gen, conn.get::<_, Option<Vec<u8>>>(&full))
                .await?;
            match raw {
                Some(bytes) => Ok(Some(decode_stored_value(&bytes)?)),
                None => Ok(None),
            }
        }
    }

    fn set(
        &self,
        key: &str,
        value: &[u8],
        ttl: Option<Duration>,
    ) -> impl Future<Output = Result<Version, StorageError>> + Send {
        let key = key.to_owned();
        let value = value.to_vec();
        async move {
            let full = self.full_key(&key)?;
            let (ttl_mode, ttl_ms) = encode_ttl_args(ttl);
            let (conn_gen, mut conn) = self.get_connection().await?;
            let mut inv = self.inner.set_script.prepare_invoke();
            inv.key(&full)
                .arg(value.as_slice())
                .arg(ttl_mode)
                .arg(ttl_ms);
            let ver_bytes: Vec<u8> = self
                .run_cmd(conn_gen, inv.invoke_async::<Vec<u8>>(&mut conn))
                .await?;
            decode_version_bytes(&ver_bytes)
        }
    }

    fn delete(&self, key: &str) -> impl Future<Output = Result<bool, StorageError>> + Send {
        let key = key.to_owned();
        async move {
            let full = self.full_key(&key)?;
            let (conn_gen, mut conn) = self.get_connection().await?;
            let removed: i64 = self.run_cmd(conn_gen, conn.del::<_, i64>(&full)).await?;
            Ok(removed > 0)
        }
    }

    fn compare_and_delete(
        &self,
        key: &str,
        expected: Version,
    ) -> impl Future<Output = Result<bool, StorageError>> + Send {
        let key = key.to_owned();
        async move {
            let full = self.full_key(&key)?;
            let exp_bytes = expected.0.to_be_bytes();
            let (conn_gen, mut conn) = self.get_connection().await?;
            let mut inv = self.inner.cad_script.prepare_invoke();
            inv.key(&full).arg(exp_bytes.as_slice());
            let reply: i64 = self
                .run_cmd(conn_gen, inv.invoke_async::<i64>(&mut conn))
                .await?;
            decode_cad_reply(reply)
        }
    }

    fn compare_and_set(
        &self,
        key: &str,
        expected: CasExpected,
        next: &[u8],
        ttl: Option<Duration>,
    ) -> impl Future<Output = Result<CasOutcome, StorageError>> + Send {
        let key = key.to_owned();
        let next = next.to_vec();
        async move {
            let full = self.full_key(&key)?;
            let (exp_kind, exp_bytes): (u8, Vec<u8>) = match expected {
                CasExpected::Absent => (0, Vec::new()),
                CasExpected::Version(v) => (1, v.0.to_be_bytes().to_vec()),
                CasExpected::Exact(bytes) => (2, bytes),
            };
            let (ttl_mode, ttl_ms) = encode_ttl_args(ttl);
            let (conn_gen, mut conn) = self.get_connection().await?;
            let mut inv = self.inner.cas_script.prepare_invoke();
            inv.key(&full)
                .arg(exp_kind)
                .arg(exp_bytes.as_slice())
                .arg(next.as_slice())
                .arg(ttl_mode)
                .arg(ttl_ms);
            let raw: RedisValue = self
                .run_cmd(conn_gen, inv.invoke_async::<RedisValue>(&mut conn))
                .await?;
            decode_cas_reply(raw)
        }
    }

    fn scan(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> impl Future<Output = Result<ScanPage, StorageError>> + Send {
        let prefix = prefix.to_owned();
        let cursor = cursor.map(str::to_owned);
        async move {
            if limit == 0 {
                return Err(StorageError::InvalidLimit);
            }
            let full_prefix = self.full_prefix(&prefix)?;
            let pattern = format!("{}*", escape_redis_glob(&full_prefix));
            let cur_arg = cursor.as_deref().unwrap_or("0");
            let (conn_gen, mut conn) = self.get_connection().await?;
            let (next_cur, raw_keys): (String, Vec<String>) = self
                .run_cmd(
                    conn_gen,
                    cmd("SCAN")
                        .arg(cur_arg)
                        .arg("MATCH")
                        .arg(&pattern)
                        .arg("COUNT")
                        .arg(limit)
                        .query_async(&mut conn),
                )
                .await?;

            let mut dedup = BTreeSet::new();
            let matching_keys: Vec<String> = raw_keys
                .into_iter()
                .filter(|k| k.starts_with(&full_prefix) && dedup.insert(k.clone()))
                .collect();

            let mut entries = Vec::with_capacity(matching_keys.len());
            if !matching_keys.is_empty() {
                let raw_vals: Vec<Option<Vec<u8>>> = self
                    .run_cmd(
                        conn_gen,
                        cmd("MGET").arg(&matching_keys).query_async(&mut conn),
                    )
                    .await?;
                for (full_key, opt_val) in matching_keys.into_iter().zip(raw_vals) {
                    let Some(raw_bytes) = opt_val else {
                        continue;
                    };
                    let stored = decode_stored_value(&raw_bytes)?;
                    if let Some(stripped) = full_key.strip_prefix(&self.inner.key_prefix) {
                        entries.push((stripped.to_owned(), stored.value));
                    }
                }
            }

            let next_cursor = if next_cur == "0" {
                None
            } else {
                Some(next_cur)
            };
            Ok(ScanPage {
                entries,
                next_cursor,
            })
        }
    }

    fn scan_all(
        &self,
        prefix: &str,
        page_size: usize,
    ) -> impl Future<Output = Result<Vec<(String, Vec<u8>)>, StorageError>> + Send {
        let prefix = prefix.to_owned();
        async move {
            if page_size == 0 {
                return Err(StorageError::InvalidLimit);
            }
            let mut dedup = BTreeMap::new();
            let mut cursor: Option<String> = None;
            loop {
                let page = self.scan(&prefix, cursor.as_deref(), page_size).await?;
                for (k, v) in page.entries {
                    dedup.insert(k, v);
                }
                match page.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => return Ok(dedup.into_iter().collect()),
                }
            }
        }
    }
}

/// Escape Redis `SCAN MATCH` glob metacharacters (`\`, `*`, `?`, `[`, `]`) so literal
/// prefixes containing special characters never act as wildcards.
#[must_use]
pub fn escape_redis_glob(literal: &str) -> String {
    let mut escaped = String::with_capacity(literal.len() + 8);
    for ch in literal.chars() {
        if matches!(ch, '\\' | '*' | '?' | '[' | ']') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

fn redact_redis_url(url: &str) -> String {
    if let Some((scheme, rest)) = url.split_once("://") {
        let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..auth_end];
        if let Some(at_pos) = authority.rfind('@') {
            return format!("{scheme}://<redacted>@{}", &rest[at_pos + 1..]);
        }
    }
    url.to_owned()
}

fn encode_ttl_args(ttl: Option<Duration>) -> (u8, u64) {
    match ttl {
        None => (2, 0),
        Some(d) if d.is_zero() => (0, 0),
        Some(d) => {
            let ms = u64::try_from(d.as_millis())
                .unwrap_or(MAX_TTL_MS)
                .clamp(1, MAX_TTL_MS);
            (1, ms)
        }
    }
}

fn decode_version_bytes(bytes: &[u8]) -> Result<Version, StorageError> {
    if bytes.len() != HEADER_LEN {
        return Err(StorageError::backend(
            BackendErrorKind::Corruption,
            format!("corrupt Redis version header length: {}", bytes.len()),
        ));
    }
    let mut arr = [0_u8; HEADER_LEN];
    arr.copy_from_slice(bytes);
    Ok(Version(u64::from_be_bytes(arr)))
}

fn decode_stored_value(bytes: &[u8]) -> Result<StoredValue, StorageError> {
    if bytes.len() < HEADER_LEN {
        return Err(StorageError::backend(
            BackendErrorKind::Corruption,
            format!("corrupt Redis entry shorter than 8 bytes: {}", bytes.len()),
        ));
    }
    let version = decode_version_bytes(&bytes[..HEADER_LEN])?;
    Ok(StoredValue {
        value: bytes[HEADER_LEN..].to_vec(),
        version,
    })
}

fn decode_cad_reply(reply: i64) -> Result<bool, StorageError> {
    match reply {
        1 => Ok(true),
        0 => Ok(false),
        other => Err(StorageError::backend(
            BackendErrorKind::Corruption,
            format!("unexpected Redis CAD reply: {other}"),
        )),
    }
}

fn decode_cas_reply(value: RedisValue) -> Result<CasOutcome, StorageError> {
    let RedisValue::Array(items) = value else {
        return Err(StorageError::backend(
            BackendErrorKind::Corruption,
            "unexpected non-array reply from Redis CAS script",
        ));
    };
    if items.len() != 2 {
        return Err(StorageError::backend(
            BackendErrorKind::Corruption,
            format!("unexpected Redis CAS reply length: {}", items.len()),
        ));
    }
    let applied = match items[0] {
        RedisValue::Int(1) => true,
        RedisValue::Int(0) => false,
        _ => {
            return Err(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected status flag in Redis CAS reply",
            ));
        }
    };
    if applied {
        let RedisValue::BulkString(ref ver_bytes) = items[1] else {
            return Err(StorageError::backend(
                BackendErrorKind::Corruption,
                "missing version bytes in Redis CAS Applied reply",
            ));
        };
        Ok(CasOutcome::Applied(decode_version_bytes(ver_bytes)?))
    } else {
        match &items[1] {
            RedisValue::Nil | RedisValue::Boolean(false) => Ok(CasOutcome::Conflict(None)),
            RedisValue::BulkString(raw) => {
                Ok(CasOutcome::Conflict(Some(decode_stored_value(raw)?)))
            }
            _ => Err(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected payload in Redis CAS Conflict reply",
            )),
        }
    }
}

async fn run_with_timeout<T, F>(dur: Duration, fut: F) -> Result<T, StorageError>
where
    F: Future<Output = T>,
{
    timeout(dur, fut).await.map_err(|_| {
        StorageError::backend(
            BackendErrorKind::Unavailable,
            "Redis/Valkey command timed out",
        )
    })
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "used directly as Result::map_err callback"
)]
fn map_redis_err(err: RedisError) -> StorageError {
    let kind = if err.is_timeout()
        || err.is_connection_refusal()
        || err.is_connection_dropped()
        || err.is_unrecoverable_error()
    {
        BackendErrorKind::Unavailable
    } else if err.is_io_error() {
        BackendErrorKind::Io
    } else if matches!(err.code(), Some("LOADING" | "BUSY" | "TRYAGAIN")) {
        BackendErrorKind::Busy
    } else {
        BackendErrorKind::Other
    };
    StorageError::backend(kind, err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn glob_escaping_neutralizes_all_redis_wildcards() {
        assert_eq!(
            escape_redis_glob(r"s1:scan_%*?_[abc]\x"),
            r"s1:scan_%\*\?_\[abc\]\\x"
        );
    }

    #[test]
    fn stored_value_header_roundtrip_and_corruption_detection() {
        let mut raw = 42_u64.to_be_bytes().to_vec();
        raw.extend_from_slice(b"hello");
        let sv = decode_stored_value(&raw).expect("valid");
        assert_eq!(sv.version, Version(42));
        assert_eq!(sv.value, b"hello");

        let err = decode_stored_value(&[1, 2, 3]).expect_err("too short");
        assert_eq!(err.backend_kind(), Some(BackendErrorKind::Corruption));
    }

    #[test]
    fn encode_ttl_args_clamps_duration_max_and_sub_millisecond_durations() {
        assert_eq!(encode_ttl_args(None), (2, 0));
        assert_eq!(encode_ttl_args(Some(Duration::ZERO)), (0, 0));
        assert_eq!(encode_ttl_args(Some(Duration::from_nanos(1))), (1, 1));
        assert_eq!(encode_ttl_args(Some(Duration::from_millis(250))), (1, 250));

        let (mode, ms) = encode_ttl_args(Some(Duration::MAX));
        assert_eq!(mode, 1);
        assert_eq!(ms, MAX_TTL_MS);
        assert!(ms < (1_u64 << 53), "must remain exact in Lua 5.1 IEEE-754");
    }

    #[test]
    fn redis_config_debug_redacts_credentials() {
        let cfg = RedisConfig::new("redis://default:super_secret_pw@127.0.0.1:6379/0");
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("super_secret_pw"), "secret leaked: {dbg}");
        assert!(!dbg.contains("default:"), "user leaked: {dbg}");
        assert!(dbg.contains("redis://<redacted>@127.0.0.1:6379/0"), "{dbg}");

        let at_in_pass = RedisConfig::new("rediss://user:p@ssword@redis.internal:6380/2");
        let dbg2 = format!("{at_in_pass:?}");
        assert!(!dbg2.contains("p@ssword"), "secret leaked: {dbg2}");
        assert!(
            dbg2.contains("rediss://<redacted>@redis.internal:6380/2"),
            "{dbg2}"
        );

        let no_auth = RedisConfig::new("redis://127.0.0.1:6379/");
        assert!(format!("{no_auth:?}").contains("redis://127.0.0.1:6379/"));
    }

    #[test]
    fn decode_cad_reply_handles_match_mismatch_and_corruption() {
        assert_eq!(decode_cad_reply(1), Ok(true));
        assert_eq!(decode_cad_reply(0), Ok(false));
        let err = decode_cad_reply(2).expect_err("invalid reply");
        assert_eq!(err.backend_kind(), Some(BackendErrorKind::Corruption));
    }
}
