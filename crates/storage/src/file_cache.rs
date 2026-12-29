//! Cross-channel persistent + bounded in-RAM LRU [`FileIdCache`] keyed by
//! `(channel, bot_id, logical_key | sha256)` with TTL and transparent stale-`file_id`
//! invalidation and re-upload retry.
//!
//! Shared by Telegram `dialog!` media transitions, `relega-omni` `OmniAttachment`
//! uploads, Discord media reuse, and bulk broadcasts without adding external hash
//! dependencies to `relega-storage`.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::clock::{Clock, SystemClock};
use crate::kv::{BackendErrorKind, KeyValueStore, StorageError};

/// Lookup key identifying a media asset either by logical application name or by content SHA-256.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MediaCacheKey {
    /// Explicit logical key supplied by the application (e.g. `"menu_banner_v2"`).
    Logical(String),
    /// Lowercase hex SHA-256 digest of the raw media bytes.
    Sha256(String),
}

impl MediaCacheKey {
    /// Build a logical media cache key.
    #[must_use]
    pub fn logical(key: impl Into<String>) -> Self {
        Self::Logical(key.into())
    }

    /// Compute the FIPS 180-4 SHA-256 digest of `bytes` in pure safe Rust.
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self::Sha256(sha256_hex(bytes))
    }

    /// Stable wire suffix (`"log:<key>"` or `"sha256:<hex>"`).
    #[must_use]
    pub fn wire_suffix(&self) -> String {
        match self {
            Self::Logical(k) => format!("log:{k}"),
            Self::Sha256(h) => format!("sha256:{h}"),
        }
    }
}

/// Scoped cache key isolating cached file IDs across channels and bot accounts.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FileIdCacheKey {
    /// Channel label (e.g. `"telegram"`, `"discord"`, `"web"`).
    pub channel: String,
    /// Bot account or application identifier (isolating multi-bot deployments).
    pub bot_id: String,
    /// Logical key or SHA-256 content hash.
    pub media: MediaCacheKey,
}

impl FileIdCacheKey {
    /// Construct a scoped cache key for `(channel, bot_id, media)`.
    #[must_use]
    pub fn new(
        channel: impl Into<String>,
        bot_id: impl Into<String>,
        media: MediaCacheKey,
    ) -> Self {
        Self {
            channel: channel.into(),
            bot_id: bot_id.into(),
            media,
        }
    }

    /// Construct a cache key hashed directly from raw media bytes.
    #[must_use]
    pub fn from_bytes(channel: impl Into<String>, bot_id: impl Into<String>, bytes: &[u8]) -> Self {
        Self::new(channel, bot_id, MediaCacheKey::from_bytes(bytes))
    }

    fn storage_key(&self, namespace: &str) -> String {
        format!(
            "{namespace}:{}:{}:{}",
            self.channel,
            self.bot_id,
            self.media.wire_suffix()
        )
    }
}

/// Persisted cached remote `file_id` entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedFileEntry {
    /// Remote channel file identifier (e.g. Telegram `file_id` or CDN attachment URL).
    pub file_id: String,
    /// Optional MIME content type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// Timestamp when cached in epoch milliseconds.
    pub cached_at_ms: u64,
    /// Optional expiration timestamp in epoch milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
}

impl CachedFileEntry {
    fn is_expired(&self, now_ms: u64) -> bool {
        self.expires_at_ms.is_some_and(|exp| now_ms >= exp)
    }
}

/// Configuration for [`FileIdCache`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileIdCacheConfig {
    /// Storage key namespace prefix (default `"file_id_cache"`).
    pub namespace: String,
    /// Optional TTL applied to cached `file_id` records (default 7 days).
    pub ttl: Option<Duration>,
    /// Maximum entries kept in the fast in-memory LRU tier (default 1024; `0` disables RAM tier).
    pub max_ram_entries: usize,
}

impl Default for FileIdCacheConfig {
    fn default() -> Self {
        Self {
            namespace: String::from("file_id_cache"),
            ttl: Some(Duration::from_hours(168)),
            max_ram_entries: 1024,
        }
    }
}

#[derive(Default)]
struct RamLru {
    entries: BTreeMap<String, CachedFileEntry>,
    order: VecDeque<String>,
}

impl RamLru {
    fn get(&mut self, key: &str, now_ms: u64) -> Option<CachedFileEntry> {
        let entry = self.entries.get(key)?.clone();
        if entry.is_expired(now_ms) {
            self.remove(key);
            return None;
        }
        self.touch(key);
        Some(entry)
    }

    fn insert(&mut self, key: String, entry: CachedFileEntry, cap: usize) {
        if cap == 0 {
            return;
        }
        if self.entries.contains_key(&key) {
            self.entries.insert(key.clone(), entry);
            self.touch(&key);
            return;
        }
        while self.entries.len() >= cap {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, entry);
    }

    fn remove(&mut self, key: &str) {
        self.entries.remove(key);
        self.order.retain(|k| k != key);
    }

    fn touch(&mut self, key: &str) {
        self.order.retain(|k| k != key);
        self.order.push_back(key.to_owned());
    }
}

/// Two-tier (bounded RAM LRU + persistent [`KeyValueStore`]) cache for channel `file_id`s
/// with automatic stale-`file_id` invalidation and fresh-upload fallback.
#[derive(Clone)]
pub struct FileIdCache<S, C = SystemClock> {
    store: S,
    clock: C,
    config: FileIdCacheConfig,
    ram: Arc<Mutex<RamLru>>,
}

impl<S: KeyValueStore> FileIdCache<S, SystemClock> {
    /// Create a [`FileIdCache`] over `store` with default TTL and LRU settings.
    #[must_use]
    pub fn new(store: S) -> Self {
        Self::with_config_and_clock(store, FileIdCacheConfig::default(), SystemClock)
    }

    /// Create a [`FileIdCache`] with custom configuration.
    #[must_use]
    pub fn with_config(store: S, config: FileIdCacheConfig) -> Self {
        Self::with_config_and_clock(store, config, SystemClock)
    }
}

impl<S: KeyValueStore, C: Clock> FileIdCache<S, C> {
    /// Create a [`FileIdCache`] with explicit [`FileIdCacheConfig`] and [`Clock`].
    #[must_use]
    pub fn with_config_and_clock(store: S, config: FileIdCacheConfig, clock: C) -> Self {
        Self {
            store,
            clock,
            config,
            ram: Arc::new(Mutex::new(RamLru::default())),
        }
    }

    /// Look up a non-expired cached `file_id` (checks RAM LRU first, then `KeyValueStore`).
    pub async fn get(&self, key: &FileIdCacheKey) -> Result<Option<String>, StorageError> {
        let storage_key = key.storage_key(&self.config.namespace);
        let now_ms = self.clock.now_ms();
        {
            let mut ram = self.ram.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(hit) = ram.get(&storage_key, now_ms) {
                return Ok(Some(hit.file_id));
            }
        }
        let Some(raw) = self.store.get(&storage_key).await? else {
            return Ok(None);
        };
        let Ok(entry) = serde_json::from_slice::<CachedFileEntry>(&raw) else {
            let _ = self.store.delete(&storage_key).await;
            return Ok(None);
        };
        if entry.is_expired(now_ms) {
            let _ = self.store.delete(&storage_key).await;
            return Ok(None);
        }
        let file_id = entry.file_id.clone();
        self.ram
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(storage_key, entry, self.config.max_ram_entries);
        Ok(Some(file_id))
    }

    /// Persist `file_id` under `key` in both the RAM LRU and backing [`KeyValueStore`].
    pub async fn put(
        &self,
        key: &FileIdCacheKey,
        file_id: impl Into<String>,
        content_type: Option<String>,
    ) -> Result<(), StorageError> {
        let storage_key = key.storage_key(&self.config.namespace);
        let now_ms = self.clock.now_ms();
        let ttl_ms = self
            .config
            .ttl
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        let entry = CachedFileEntry {
            file_id: file_id.into(),
            content_type,
            cached_at_ms: now_ms,
            expires_at_ms: ttl_ms.map(|ms| now_ms.saturating_add(ms)),
        };
        let encoded = serde_json::to_vec(&entry)
            .map_err(|e| StorageError::backend(BackendErrorKind::Io, e.to_string()))?;
        self.store
            .set(&storage_key, &encoded, self.config.ttl)
            .await?;
        self.ram
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(storage_key, entry, self.config.max_ram_entries);
        Ok(())
    }

    /// Remove a stale or revoked `file_id` from both RAM and backing storage.
    pub async fn invalidate(&self, key: &FileIdCacheKey) -> Result<(), StorageError> {
        let storage_key = key.storage_key(&self.config.namespace);
        self.ram
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&storage_key);
        let _ = self.store.delete(&storage_key).await?;
        Ok(())
    }

    /// Send using a cached `file_id` when available; if the remote platform rejects the
    /// cached ID (`is_stale(&err) == true`), invalidate it and transparently re-upload via
    /// `upload_fresh`, caching the newly returned `file_id` on success.
    pub async fn send_or_upload<
        R,
        E,
        SendCached,
        SendCachedFut,
        UploadFresh,
        UploadFreshFut,
        IsStale,
    >(
        &self,
        key: &FileIdCacheKey,
        content_type: Option<String>,
        send_cached: SendCached,
        upload_fresh: UploadFresh,
        is_stale: IsStale,
    ) -> Result<R, E>
    where
        SendCached: FnOnce(String) -> SendCachedFut,
        SendCachedFut: Future<Output = Result<R, E>>,
        UploadFresh: FnOnce() -> UploadFreshFut,
        UploadFreshFut: Future<Output = Result<(R, Option<String>), E>>,
        IsStale: Fn(&E) -> bool,
    {
        if let Ok(Some(cached_id)) = self.get(key).await {
            match send_cached(cached_id).await {
                Ok(res) => return Ok(res),
                Err(err) if is_stale(&err) => {
                    let _ = self.invalidate(key).await;
                }
                Err(err) => return Err(err),
            }
        }
        let (res, fresh_id) = upload_fresh().await?;
        if let Some(new_id) = fresh_id {
            let _ = self.put(key, new_id, content_type).await;
        }
        Ok(res)
    }

    /// Number of entries currently resident in the RAM LRU tier.
    #[must_use]
    pub fn ram_len(&self) -> usize {
        self.ram
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .len()
    }
}

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

/// Pure safe Rust FIPS 180-4 SHA-256 returning lowercase 64-char hex.
#[expect(
    clippy::many_single_char_names,
    reason = "matches standard FIPS 180-4 SHA-256 working variables a..h"
)]
#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0_u32; 64];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        let _ = write!(hex, "{word:08x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::clock::ManualClock;
    use crate::kv::MemoryStore;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[tokio::test]
    async fn file_id_cache_hits_ram_kv_expires_and_reuploads_on_stale_rejection() {
        let clock = ManualClock::new(1_000);
        let store = MemoryStore::new(clock.clone());
        let cfg = FileIdCacheConfig {
            namespace: String::from("fc"),
            ttl: Some(Duration::from_secs(10)),
            max_ram_entries: 2,
        };
        let cache = FileIdCache::with_config_and_clock(store.clone(), cfg.clone(), clock.clone());
        let key = FileIdCacheKey::from_bytes("telegram", "bot1", b"png-bytes");

        let uploads = AtomicUsize::new(0);
        let res: String = cache
            .send_or_upload(
                &key,
                Some(String::from("image/png")),
                |id| async move { Ok::<_, String>(format!("cached:{id}")) },
                || async {
                    let n = uploads.fetch_add(1, Ordering::SeqCst) + 1;
                    Ok((format!("uploaded:{n}"), Some(format!("AgAC_id_{n}"))))
                },
                |err: &String| err.contains("wrong file identifier"),
            )
            .await
            .expect("initial upload");
        assert_eq!(res, "uploaded:1");
        assert_eq!(uploads.load(Ordering::SeqCst), 1);

        // Second send uses cached file_id without re-uploading.
        let res2: String = cache
            .send_or_upload(
                &key,
                None,
                |id| async move { Ok::<_, String>(format!("cached:{id}")) },
                || async {
                    uploads.fetch_add(1, Ordering::SeqCst);
                    Ok((String::from("should_not_run"), None))
                },
                |err: &String| err.contains("wrong file identifier"),
            )
            .await
            .expect("cached hit");
        assert_eq!(res2, "cached:AgAC_id_1");
        assert_eq!(uploads.load(Ordering::SeqCst), 1);

        // Stale file_id error invalidates cache and transparently uploads fresh bytes.
        let res3: String = cache
            .send_or_upload(
                &key,
                None,
                |_stale| async move {
                    Err::<String, _>(String::from("Bad Request: wrong file identifier"))
                },
                || async {
                    let n = uploads.fetch_add(1, Ordering::SeqCst) + 1;
                    Ok((format!("uploaded:{n}"), Some(format!("AgAC_id_{n}"))))
                },
                |err: &String| err.contains("wrong file identifier"),
            )
            .await
            .expect("transparent reupload");
        assert_eq!(res3, "uploaded:2");
        assert_eq!(
            cache.get(&key).await.expect("get"),
            Some(String::from("AgAC_id_2"))
        );

        // TTL expiry evicts the entry.
        clock.advance(Duration::from_secs(11));
        assert_eq!(cache.get(&key).await.expect("expired"), None);

        // LRU cap evicts oldest entry cleanly.
        let k1 = FileIdCacheKey::new("telegram", "bot1", MediaCacheKey::logical("a"));
        let k2 = FileIdCacheKey::new("telegram", "bot1", MediaCacheKey::logical("b"));
        let k3 = FileIdCacheKey::new("telegram", "bot1", MediaCacheKey::logical("c"));
        cache.put(&k1, "f1", None).await.expect("p1");
        cache.put(&k2, "f2", None).await.expect("p2");
        cache.put(&k3, "f3", None).await.expect("p3");
        assert_eq!(cache.ram_len(), 2);
        // k1 still readable via KV fallback on fresh instance sharing store.
        let cold = FileIdCache::with_config_and_clock(store, cfg, clock);
        assert_eq!(
            cold.get(&k1).await.expect("kv hit"),
            Some(String::from("f1"))
        );
    }
}
