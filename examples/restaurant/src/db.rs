//! Domain database backed by `S1` [`KeyValueStore`] and `S3` [`OperationLedger`].
//!
//! All profile and booking commits run under unique operational keys **before**
//! dialog completion so single-booking guarantees never depend on `on_done` (`AC-D2.6`).

use std::collections::BTreeMap;
use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use relega_storage::{DedupError, KeyValueStore, OperationLedger, StorageError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::i18n::Locale;

static DB_INSTANCE_NONCE: AtomicU64 = AtomicU64::new(1);

/// Persisted guest profile scoped to one `(bot_key, session_key)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuestProfile {
    /// Bot/application namespace key.
    pub bot_key: String,
    /// Owning user/session key.
    pub session_key: String,
    /// Unique `S3` operation key guarding this profile registration.
    pub operation_key: String,
    /// Guest display name.
    pub name: String,
    /// Guest phone number.
    pub phone: String,
    /// Guest email address.
    pub email: String,
    /// Preferred UI locale.
    pub locale: Locale,
}

/// Seating zone inside the restaurant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Zone {
    /// Outdoor terrace.
    Terrace,
    /// Main dining hall.
    Hall,
    /// Private VIP room.
    Vip,
}

impl Zone {
    /// Stable wire/widget identifier for this seating zone (`AC-E3.4`).
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Terrace => "terrace",
            Self::Hall => "hall",
            Self::Vip => "vip",
        }
    }

    /// Translation key under `[zone]` in `locales/*.toml`.
    #[must_use]
    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::Terrace => "zone.terrace",
            Self::Hall => "zone.hall",
            Self::Vip => "zone.vip",
        }
    }

    /// Parse a zone ID case-insensitively.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "terrace" => Some(Self::Terrace),
            "hall" => Some(Self::Hall),
            "vip" => Some(Self::Vip),
            _ => None,
        }
    }
}

/// Persisted table booking committed under a unique `S3` operational key (`AC-D2.6`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookingRecord {
    /// Unique booking identifier derived from the dialog instance.
    pub booking_id: String,
    /// Unique `S3` operation key guaranteeing at-most-once booking creation.
    pub operation_key: String,
    /// Bot/application namespace key.
    pub bot_key: String,
    /// Owning user/session key (isolated per participant).
    pub session_key: String,
    /// Registered guest name.
    pub guest_name: String,
    /// Booking date (`YYYY-MM-DD`).
    pub date: String,
    /// Booking time slot (`HH:MM`).
    pub time_slot: String,
    /// Number of guests (`1..=12`).
    pub guests: u8,
    /// Chosen seating zone.
    pub zone: Zone,
    /// Stable extra option IDs (language-independent in DB, `AC-E3.4`).
    #[serde(default)]
    pub extras: Vec<String>,
    /// Optional cake delivery address collected via the embedded `delivery_address` subdialog.
    #[serde(default)]
    pub delivery_address: Option<String>,
    /// Booking lifecycle status (`"confirmed"`).
    pub status: String,
}

/// Errors returned by [`RestaurantDb`].
#[derive(Debug, Error)]
pub enum DbError {
    /// Underlying key-value store failure.
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    /// S3 operational-key ledger failure.
    #[error("operation ledger error: {0}")]
    Dedup(#[from] DedupError),
    /// JSON serialization/deserialization error.
    #[error("serialization error: {0}")]
    Codec(String),
}

/// Domain repository for restaurant profiles, bookings, and user locale preferences.
#[derive(Clone, Debug)]
pub struct RestaurantDb<B> {
    store: B,
    ledger: OperationLedger<B>,
    instance_nonce: u64,
    booking_seq: Arc<AtomicU64>,
}

impl<B: Clone> RestaurantDb<B> {
    /// Wrap any `S1` [`KeyValueStore`] as the restaurant domain database.
    pub fn new(store: B) -> Self {
        let ledger = OperationLedger::new(store.clone());
        let instance_nonce = DB_INSTANCE_NONCE.fetch_add(1, Ordering::Relaxed);
        Self {
            store,
            ledger,
            instance_nonce,
            booking_seq: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Borrow the underlying key-value store.
    pub const fn store(&self) -> &B {
        &self.store
    }

    /// Mint a unique `booking_id` for a new booking dialog instance.
    ///
    /// Combines a nanosecond timestamp, OS process ID, per-instance nonce, and a shared
    /// monotonic sequence counter so successive `/book` sessions for the same
    /// `(bot_key, session_key)` never share an `S3` operational key (even across restarts),
    /// while retries of the same dialog instance reuse its persisted `booking_id`.
    #[must_use]
    pub fn next_booking_id(&self, bot_key: &str, session_key: &str) -> String {
        let seq = self.booking_seq.fetch_add(1, Ordering::Relaxed);
        let ts_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let pid = process::id();
        format!(
            "book:{}:{bot_key}:{}:{session_key}:{ts_nanos:x}-{pid:x}-{}-{seq}",
            bot_key.len(),
            session_key.len(),
            self.instance_nonce,
        )
    }
}

fn profile_key(bot_key: &str, session_key: &str) -> String {
    format!(
        "rest:profile:{}:{bot_key}:{}:{session_key}",
        bot_key.len(),
        session_key.len()
    )
}

fn locale_key(bot_key: &str, session_key: &str) -> String {
    format!(
        "rest:locale:{}:{bot_key}:{}:{session_key}",
        bot_key.len(),
        session_key.len()
    )
}

fn booking_key(bot_key: &str, session_key: &str, booking_id: &str) -> String {
    format!(
        "rest:booking:{}:{bot_key}:{}:{session_key}:{booking_id}",
        bot_key.len(),
        session_key.len()
    )
}

fn booking_prefix(bot_key: &str, session_key: &str) -> String {
    format!(
        "rest:booking:{}:{bot_key}:{}:{session_key}:",
        bot_key.len(),
        session_key.len()
    )
}

fn booking_op_prefix(bot_key: &str, session_key: &str) -> String {
    format!(
        "op:booking_confirm:book:{}:{bot_key}:{}:{session_key}:",
        bot_key.len(),
        session_key.len()
    )
}

impl<B: KeyValueStore + Clone> RestaurantDb<B> {
    /// Persist a user's chosen UI locale (`AC-E3.4`).
    pub async fn set_locale(
        &self,
        bot_key: &str,
        session_key: &str,
        locale: Locale,
    ) -> Result<(), DbError> {
        let key = locale_key(bot_key, session_key);
        self.store.set(&key, locale.code().as_bytes(), None).await?;
        Ok(())
    }

    /// Load a user's stored UI locale override, if any.
    pub async fn locale_for(
        &self,
        bot_key: &str,
        session_key: &str,
    ) -> Result<Option<Locale>, DbError> {
        let key = locale_key(bot_key, session_key);
        let Some(bytes) = self.store.get(&key).await? else {
            return Ok(None);
        };
        let raw = String::from_utf8_lossy(&bytes);
        Ok(Some(Locale::from_code(&raw)))
    }

    /// Commit a guest profile at most once under `profile.operation_key` (`S3`).
    ///
    /// **Eventual-repair invariant:** [`OperationLedger::commit_once`] writes the
    /// authoritative `op:<operation_key>` ledger row first, followed by the secondary
    /// `rest:profile:...` lookup key. If a process crashes between the two writes,
    /// retrying `commit_profile_once` replays the already-committed ledger bytes into
    /// the secondary key idempotently, and [`Self::profile_for`] also lazily repairs a
    /// missing secondary index row whenever the authoritative `op:` key exists.
    ///
    /// Returns `(committed_profile, already_existed)`.
    pub async fn commit_profile_once(
        &self,
        profile: &GuestProfile,
    ) -> Result<(GuestProfile, bool), DbError> {
        let payload = serde_json::to_vec(profile).map_err(|e| DbError::Codec(e.to_string()))?;
        let (stored_bytes, existed) = self
            .ledger
            .commit_once(&profile.operation_key, &payload)
            .await?;
        let committed: GuestProfile =
            serde_json::from_slice(&stored_bytes).map_err(|e| DbError::Codec(e.to_string()))?;
        let key = profile_key(&committed.bot_key, &committed.session_key);
        let _ = self.store.set(&key, &stored_bytes, None).await?;
        Ok((committed, existed))
    }

    /// Load the guest profile belonging exclusively to `(bot_key, session_key)`.
    ///
    /// Lazily repairs the secondary `rest:profile:...` index row if the authoritative
    /// `op:guest_register:...` `S3` ledger record already committed prior to a crash.
    pub async fn profile_for(
        &self,
        bot_key: &str,
        session_key: &str,
    ) -> Result<Option<GuestProfile>, DbError> {
        let key = profile_key(bot_key, session_key);
        if let Some(bytes) = self.store.get(&key).await? {
            let profile =
                serde_json::from_slice(&bytes).map_err(|e| DbError::Codec(e.to_string()))?;
            return Ok(Some(profile));
        }
        let op_key = format!("op:guest_register:{bot_key}:{session_key}");
        let Some(bytes) = self.store.get(&op_key).await? else {
            return Ok(None);
        };
        let profile: GuestProfile =
            serde_json::from_slice(&bytes).map_err(|e| DbError::Codec(e.to_string()))?;
        if profile.bot_key != bot_key || profile.session_key != session_key {
            return Ok(None);
        }
        let _ = self.store.set(&key, &bytes, None).await?;
        Ok(Some(profile))
    }

    /// Commit a table booking at most once under `booking.operation_key` (`S3`).
    ///
    /// **Eventual-repair invariant:** [`OperationLedger::commit_once`] commits the
    /// authoritative `op:<operation_key>` ledger row first, then updates the secondary
    /// `rest:booking:...` index key. If a process crashes between those two writes,
    /// retrying `commit_booking_once` repairs the index key idempotently with the
    /// original committed bytes, and both [`Self::bookings_for`] and
    /// [`Self::booking_by_operation_key`] lazily repair any missing index row on read.
    ///
    /// Returns `(committed_booking, already_existed)`.
    pub async fn commit_booking_once(
        &self,
        booking: &BookingRecord,
    ) -> Result<(BookingRecord, bool), DbError> {
        let payload = serde_json::to_vec(booking).map_err(|e| DbError::Codec(e.to_string()))?;
        let (stored_bytes, existed) = self
            .ledger
            .commit_once(&booking.operation_key, &payload)
            .await?;
        let committed: BookingRecord =
            serde_json::from_slice(&stored_bytes).map_err(|e| DbError::Codec(e.to_string()))?;
        let key = booking_key(
            &committed.bot_key,
            &committed.session_key,
            &committed.booking_id,
        );
        let _ = self.store.set(&key, &stored_bytes, None).await?;
        Ok((committed, existed))
    }

    /// List bookings belonging exclusively to `(bot_key, session_key)`.
    ///
    /// Lazily repairs any missing secondary index key when an authoritative
    /// `op:booking_confirm:...` ledger record for `(bot_key, session_key)` exists.
    pub async fn bookings_for(
        &self,
        bot_key: &str,
        session_key: &str,
    ) -> Result<Vec<BookingRecord>, DbError> {
        let prefix = booking_prefix(bot_key, session_key);
        let rows = self.store.scan_all(&prefix, 64).await?;
        let mut by_id: BTreeMap<String, BookingRecord> = BTreeMap::new();
        for (_, bytes) in rows {
            let rec: BookingRecord =
                serde_json::from_slice(&bytes).map_err(|e| DbError::Codec(e.to_string()))?;
            by_id.insert(rec.booking_id.clone(), rec);
        }

        let op_prefix = booking_op_prefix(bot_key, session_key);
        let ledger_rows = self.store.scan_all(&op_prefix, 64).await?;
        for (_, bytes) in ledger_rows {
            let rec: BookingRecord =
                serde_json::from_slice(&bytes).map_err(|e| DbError::Codec(e.to_string()))?;
            if rec.bot_key == bot_key
                && rec.session_key == session_key
                && !by_id.contains_key(&rec.booking_id)
            {
                let idx_key = booking_key(&rec.bot_key, &rec.session_key, &rec.booking_id);
                let _ = self.store.set(&idx_key, &bytes, None).await?;
                by_id.insert(rec.booking_id.clone(), rec);
            }
        }

        Ok(by_id.into_values().collect())
    }

    /// Look up a committed booking status directly by its `S3` `operation_key` (`AC-D2.6`).
    ///
    /// Lazily repairs the secondary `rest:booking:...` index key if absent.
    pub async fn booking_by_operation_key(
        &self,
        operation_key: &str,
    ) -> Result<Option<BookingRecord>, DbError> {
        let key = format!("op:{operation_key}");
        let Some(bytes) = self.store.get(&key).await? else {
            return Ok(None);
        };
        let rec: BookingRecord =
            serde_json::from_slice(&bytes).map_err(|e| DbError::Codec(e.to_string()))?;
        let idx_key = booking_key(&rec.bot_key, &rec.session_key, &rec.booking_id);
        if self.store.get(&idx_key).await?.is_none() {
            let _ = self.store.set(&idx_key, &bytes, None).await?;
        }
        Ok(Some(rec))
    }
}
