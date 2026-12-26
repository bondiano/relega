//! Domain database backed by `S1` [`KeyValueStore`] and `S3` [`OperationLedger`].
//!
//! All profile and booking commits run under unique operational keys **before**
//! flow completion so single-booking guarantees never depend on `on_complete` (`AC-D2.6`).

use relega_storage::{DedupError, KeyValueStore, OperationLedger, StorageError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::i18n::Locale;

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
    /// Parse a zone name case-insensitively.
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
    /// Unique booking identifier derived from the flow instance.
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

/// Domain repository for restaurant profiles and bookings (`AC-D2.6`).
#[derive(Clone, Debug)]
pub struct RestaurantDb<B> {
    store: B,
    ledger: OperationLedger<B>,
}

impl<B: Clone> RestaurantDb<B> {
    /// Wrap any `S1` [`KeyValueStore`] as the restaurant domain database.
    pub fn new(store: B) -> Self {
        let ledger = OperationLedger::new(store.clone());
        Self { store, ledger }
    }

    /// Borrow the underlying key-value store.
    pub const fn store(&self) -> &B {
        &self.store
    }
}

fn profile_key(bot_key: &str, session_key: &str) -> String {
    format!(
        "rest:profile:{}:{bot_key}:{}:{session_key}",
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

impl<B: KeyValueStore + Clone> RestaurantDb<B> {
    /// Commit a guest profile at most once under `profile.operation_key` (`S3`).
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
        self.store.set(&key, &stored_bytes, None).await?;
        Ok((committed, existed))
    }

    /// Load the guest profile belonging exclusively to `(bot_key, session_key)`.
    pub async fn profile_for(
        &self,
        bot_key: &str,
        session_key: &str,
    ) -> Result<Option<GuestProfile>, DbError> {
        let key = profile_key(bot_key, session_key);
        let Some(bytes) = self.store.get(&key).await? else {
            return Ok(None);
        };
        let profile = serde_json::from_slice(&bytes).map_err(|e| DbError::Codec(e.to_string()))?;
        Ok(Some(profile))
    }

    /// Commit a table booking at most once under `booking.operation_key` (`S3`).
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
        self.store.set(&key, &stored_bytes, None).await?;
        Ok((committed, existed))
    }

    /// List bookings belonging exclusively to `(bot_key, session_key)`.
    pub async fn bookings_for(
        &self,
        bot_key: &str,
        session_key: &str,
    ) -> Result<Vec<BookingRecord>, DbError> {
        let prefix = booking_prefix(bot_key, session_key);
        let rows = self.store.scan_all(&prefix, 64).await?;
        let mut out = Vec::with_capacity(rows.len());
        for (_, bytes) in rows {
            let rec: BookingRecord =
                serde_json::from_slice(&bytes).map_err(|e| DbError::Codec(e.to_string()))?;
            out.push(rec);
        }
        Ok(out)
    }

    /// Look up a committed booking status directly by its `S3` `operation_key` (`AC-D2.6`).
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
        Ok(Some(rec))
    }
}
