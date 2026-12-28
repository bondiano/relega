//! Domain database backed by [`KeyValueStore`] and [`OperationLedger`].
//!
//! All profile and booking commits execute under unique operational keys
//! **before** dialog completion so at-most-once booking guarantees hold even if
//! the process aborts before `on_done` or dialog deletion completes.

use std::collections::BTreeMap;
use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use relega_flow::RadioChoice;
use relega_flow::dialog::RadioChoice as _;
use relega_storage::{
    DedupError, DynKeyValueStore, KeyValueStore, OperationLedger, StorageError, scoped_key,
};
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
    /// Unique operational key guarding idempotent profile creation in [`OperationLedger`].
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
#[derive(RadioChoice, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Zone {
    /// Outdoor terrace.
    #[choice("terrace", label = "zone.terrace")]
    Terrace,
    /// Main dining hall.
    #[choice("hall", label = "zone.hall")]
    Hall,
    /// Private VIP room.
    #[choice("vip", label = "zone.vip")]
    Vip,
}

impl Zone {
    /// Stable, locale-independent wire and widget identifier for this seating zone.
    #[must_use]
    pub fn id(self) -> &'static str {
        self.choice_id()
    }

    /// Translation key under `[zone]` in `locales/*.toml`.
    #[must_use]
    pub fn i18n_key(self) -> &'static str {
        self.choice_label_key()
    }

    /// Parse a zone ID case-insensitively.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Self::from_choice_id(raw.trim().to_ascii_lowercase().as_str())
    }
}

/// Persisted table booking committed at most once under a unique [`OperationLedger`] key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookingRecord {
    /// Unique booking identifier derived from the dialog instance.
    pub booking_id: String,
    /// Unique operational key guaranteeing at-most-once booking creation across retries and crashes.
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
    /// Stable, language-independent extra option IDs persisted in the database so
    /// live locale switches re-render selections without losing or corrupting stored values.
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
    /// Operational-key ledger failure.
    #[error("operation ledger error: {0}")]
    Dedup(#[from] DedupError),
    /// JSON serialization/deserialization error.
    #[error("serialization error: {0}")]
    Codec(String),
}

/// Domain repository for restaurant profiles, bookings, and user locale preferences.
#[derive(Clone, Debug)]
pub struct RestaurantDb {
    store: DynKeyValueStore,
    ledger: OperationLedger<DynKeyValueStore>,
    instance_nonce: u64,
    booking_seq: Arc<AtomicU64>,
}

impl RestaurantDb {
    /// Wrap any [`KeyValueStore`] as the restaurant domain database.
    pub fn new<B: KeyValueStore + 'static>(store: B) -> Self {
        let store = DynKeyValueStore::new(store);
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
    #[must_use]
    pub const fn store(&self) -> &DynKeyValueStore {
        &self.store
    }

    /// Mint a unique `booking_id` for a new booking dialog instance.
    ///
    /// Combines a nanosecond timestamp, OS process ID, per-instance nonce, and a shared
    /// monotonic sequence counter so successive `/book` sessions never share an
    /// operational key (even across restarts), while retries of the same dialog instance
    /// reuse its persisted `booking_id`.
    #[must_use]
    pub fn next_booking_id(&self, bot_key: &str, session_key: &str) -> String {
        let seq = self.booking_seq.fetch_add(1, Ordering::Relaxed);
        let ts_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let pid = process::id();
        let prefix = scoped_key("book", &[bot_key, session_key]);
        format!(
            "{prefix}:{ts_nanos:x}-{pid:x}-{}-{seq}",
            self.instance_nonce
        )
    }
}

fn profile_key(bot_key: &str, session_key: &str) -> String {
    scoped_key("rest:profile", &[bot_key, session_key])
}

fn locale_key(bot_key: &str, session_key: &str) -> String {
    scoped_key("rest:locale", &[bot_key, session_key])
}

fn booking_prefix(bot_key: &str, session_key: &str) -> String {
    format!("{}:", scoped_key("rest:booking", &[bot_key, session_key]))
}

fn booking_key(bot_key: &str, session_key: &str, booking_id: &str) -> String {
    format!("{}{booking_id}", booking_prefix(bot_key, session_key))
}

fn booking_op_prefix(bot_key: &str, session_key: &str) -> String {
    format!(
        "op:booking_confirm:{}:",
        scoped_key("book", &[bot_key, session_key])
    )
}

impl RestaurantDb {
    /// Persist a user's chosen UI locale override across sessions and restarts.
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
        let Some(bytes) = self.store.get(&locale_key(bot_key, session_key)).await? else {
            return Ok(None);
        };
        Ok(Some(Locale::from_code(&String::from_utf8_lossy(&bytes))))
    }

    /// Commit a guest profile at most once under `profile.operation_key`.
    ///
    /// **Eventual-repair invariant:** commits the authoritative `op:<operation_key>` ledger
    /// row first, then writes the secondary `rest:profile:...` lookup key. Both retries and
    /// [`Self::profile_for`] lazily repair a missing secondary row after a mid-write crash.
    pub async fn commit_profile_once(
        &self,
        profile: &GuestProfile,
    ) -> Result<(GuestProfile, bool), DbError> {
        let (committed, existed) = self
            .ledger
            .commit_json_once(&profile.operation_key, profile)
            .await?;
        let bytes = serde_json::to_vec(&committed).map_err(|e| DbError::Codec(e.to_string()))?;
        let key = profile_key(&committed.bot_key, &committed.session_key);
        let _ = self.store.set(&key, &bytes, None).await?;
        Ok((committed, existed))
    }

    /// Load the guest profile belonging exclusively to `(bot_key, session_key)`.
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
        let op_key = format!("guest_register:{bot_key}:{session_key}");
        let Some(profile) = self.ledger.get_json::<GuestProfile>(&op_key).await? else {
            return Ok(None);
        };
        if profile.bot_key != bot_key || profile.session_key != session_key {
            return Ok(None);
        }
        let bytes = serde_json::to_vec(&profile).map_err(|e| DbError::Codec(e.to_string()))?;
        let _ = self.store.set(&key, &bytes, None).await?;
        Ok(Some(profile))
    }

    /// Commit a table booking at most once under `booking.operation_key`.
    ///
    /// **Eventual-repair invariant:** commits the authoritative `op:<operation_key>` ledger
    /// row first, then updates the secondary `rest:booking:...` index key. Both retries and
    /// read helpers ([`Self::bookings_for`], [`Self::booking_by_operation_key`]) lazily repair
    /// missing index rows after a mid-write crash.
    pub async fn commit_booking_once(
        &self,
        booking: &BookingRecord,
    ) -> Result<(BookingRecord, bool), DbError> {
        let (committed, existed) = self
            .ledger
            .commit_json_once(&booking.operation_key, booking)
            .await?;
        let bytes = serde_json::to_vec(&committed).map_err(|e| DbError::Codec(e.to_string()))?;
        let key = booking_key(
            &committed.bot_key,
            &committed.session_key,
            &committed.booking_id,
        );
        let _ = self.store.set(&key, &bytes, None).await?;
        Ok((committed, existed))
    }

    /// List bookings belonging exclusively to `(bot_key, session_key)`.
    pub async fn bookings_for(
        &self,
        bot_key: &str,
        session_key: &str,
    ) -> Result<Vec<BookingRecord>, DbError> {
        let rows = self
            .store
            .scan_all(&booking_prefix(bot_key, session_key), 64)
            .await?;
        let mut by_id: BTreeMap<String, BookingRecord> = BTreeMap::new();
        for (_, bytes) in rows {
            let rec: BookingRecord =
                serde_json::from_slice(&bytes).map_err(|e| DbError::Codec(e.to_string()))?;
            by_id.insert(rec.booking_id.clone(), rec);
        }

        let ledger_rows = self
            .store
            .scan_all(&booking_op_prefix(bot_key, session_key), 64)
            .await?;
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

    /// Look up a committed booking directly by its [`OperationLedger`] `operation_key`,
    /// lazily repairing the secondary `rest:booking:...` index if a crash interrupted the write.
    pub async fn booking_by_operation_key(
        &self,
        operation_key: &str,
    ) -> Result<Option<BookingRecord>, DbError> {
        let Some(rec) = self.ledger.get_json::<BookingRecord>(operation_key).await? else {
            return Ok(None);
        };
        let idx_key = booking_key(&rec.bot_key, &rec.session_key, &rec.booking_id);
        if self.store.get(&idx_key).await?.is_none() {
            let bytes = serde_json::to_vec(&rec).map_err(|e| DbError::Codec(e.to_string()))?;
            let _ = self.store.set(&idx_key, &bytes, None).await?;
        }
        Ok(Some(rec))
    }
}
