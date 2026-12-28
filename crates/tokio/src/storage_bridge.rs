//! Opt-in bridges connecting `relega-tokio` ([`crate::broadcast::BroadcastCheckpointStore`]
//! and [`crate::jobs::ScheduleBackend`]) to any [`relega_storage::KeyValueStore`]
//! (SQLite, PostgreSQL, Redis/Valkey, or in-memory).
//!
//! Enabled via `feature = "storage"` on `relega-tokio`.

use std::collections::BTreeSet;
#[cfg(feature = "telegram")]
use std::pin::Pin;
#[cfg(feature = "telegram")]
use std::time::Duration;

#[cfg(feature = "telegram")]
use relega_storage::{CasExpected, CasOutcome};
use relega_storage::{
    Clock, KeyValueStore, KvScheduleStore, LatePolicy, MissedRunPolicy, Recurrence, ScheduleSpec,
    SystemClock,
};

#[cfg(feature = "telegram")]
use crate::broadcast::{BroadcastCheckpoint, BroadcastCheckpointStore};
use crate::jobs::{ScheduleBackend, ScheduledJob};

#[cfg(feature = "telegram")]
const BROADCAST_LOCK_PREFIX: &str = "relega:broadcast:lock:";
#[cfg(feature = "telegram")]
const BROADCAST_CKPT_PREFIX: &str = "relega:broadcast:ckpt:";

/// [`BroadcastCheckpointStore`] backed by any [`KeyValueStore`] using atomic CAS locking.
///
/// Lock keys are written with `CasExpected::Absent` (optionally carrying a lease TTL so
/// crashed workers recover automatically), and `release` verifies lock ownership before
/// deleting the key.
#[cfg(feature = "telegram")]
#[derive(Clone, Debug)]
pub struct KvBroadcastCheckpointStore<B> {
    store: B,
    lock_ttl: Option<Duration>,
}

#[cfg(feature = "telegram")]
impl<B> KvBroadcastCheckpointStore<B> {
    /// Wrap a [`KeyValueStore`] with a default 5-minute lock lease TTL.
    #[must_use]
    pub const fn new(store: B) -> Self {
        Self {
            store,
            lock_ttl: Some(Duration::from_mins(5)),
        }
    }

    /// Override (or disable with `None`) the lock key TTL.
    #[must_use]
    pub const fn lock_ttl(mut self, ttl: Option<Duration>) -> Self {
        self.lock_ttl = ttl;
        self
    }

    /// Borrow the underlying [`KeyValueStore`].
    #[must_use]
    pub const fn store(&self) -> &B {
        &self.store
    }

    fn lock_key(broadcast_id: &str) -> String {
        format!("{BROADCAST_LOCK_PREFIX}{broadcast_id}")
    }

    fn ckpt_key(broadcast_id: &str) -> String {
        format!("{BROADCAST_CKPT_PREFIX}{broadcast_id}")
    }
}

#[cfg(feature = "telegram")]
impl<B: KeyValueStore + 'static> BroadcastCheckpointStore for KvBroadcastCheckpointStore<B> {
    fn try_lock<'a>(
        &'a self,
        broadcast_id: &'a str,
        owner: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, String>> + Send + 'a>> {
        let key = Self::lock_key(broadcast_id);
        let ttl = self.lock_ttl;
        Box::pin(async move {
            let outcome = self
                .store
                .compare_and_set(&key, CasExpected::Absent, owner.as_bytes(), ttl)
                .await
                .map_err(|err| err.to_string())?;
            Ok(matches!(outcome, CasOutcome::Applied(_)))
        })
    }

    fn load<'a>(
        &'a self,
        broadcast_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<BroadcastCheckpoint>, String>> + Send + 'a>>
    {
        let key = Self::ckpt_key(broadcast_id);
        Box::pin(async move {
            let Some(bytes) = self.store.get(&key).await.map_err(|err| err.to_string())? else {
                return Ok(None);
            };
            let ckpt: BroadcastCheckpoint =
                serde_json::from_slice(&bytes).map_err(|err| err.to_string())?;
            Ok(Some(ckpt))
        })
    }

    fn save<'a>(
        &'a self,
        broadcast_id: &'a str,
        checkpoint: &'a BroadcastCheckpoint,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        let key = Self::ckpt_key(broadcast_id);
        Box::pin(async move {
            let bytes = serde_json::to_vec(checkpoint).map_err(|err| err.to_string())?;
            let _ = self
                .store
                .set(&key, &bytes, None)
                .await
                .map_err(|err| err.to_string())?;
            Ok(())
        })
    }

    fn release<'a>(
        &'a self,
        broadcast_id: &'a str,
        owner: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        let key = Self::lock_key(broadcast_id);
        Box::pin(async move {
            if let Some(current) = self.store.get(&key).await.map_err(|err| err.to_string())?
                && current.as_slice() == owner.as_bytes()
            {
                let _ = self
                    .store
                    .delete(&key)
                    .await
                    .map_err(|err| err.to_string())?;
            }
            Ok(())
        })
    }
}

/// [`ScheduleBackend`] backed by [`relega_storage::KvScheduleStore`] over any [`KeyValueStore`].
#[derive(Clone, Debug)]
pub struct KvScheduleBackend<B, C = SystemClock> {
    inner: KvScheduleStore<B, C>,
}

impl<B> KvScheduleBackend<B, SystemClock> {
    /// Wrap `store` using [`SystemClock`].
    #[must_use]
    pub const fn new(store: B) -> Self {
        Self {
            inner: KvScheduleStore::with_clock(store, SystemClock),
        }
    }
}

impl<B, C> KvScheduleBackend<B, C> {
    /// Wrap `store` with a custom [`Clock`] (such as `relega_storage::ManualClock`).
    #[must_use]
    pub const fn with_clock(store: B, clock: C) -> Self {
        Self {
            inner: KvScheduleStore::with_clock(store, clock),
        }
    }

    /// Borrow the inner [`KvScheduleStore`].
    #[must_use]
    pub const fn inner(&self) -> &KvScheduleStore<B, C> {
        &self.inner
    }
}

impl<B, C> ScheduleBackend for KvScheduleBackend<B, C>
where
    B: KeyValueStore + 'static,
    C: Clock + 'static,
{
    fn now_ms(&self) -> u64 {
        self.inner.now_ms()
    }

    async fn upsert_job(
        &self,
        job_id: &str,
        target_key: &str,
        handler_name: &str,
        payload: &[u8],
        due_at_ms: u64,
        interval_ms: Option<u64>,
    ) -> Result<u64, String> {
        let recurrence = match interval_ms {
            Some(interval) => Recurrence::Every {
                interval_ms: interval.max(1),
            },
            None => Recurrence::OneShot,
        };
        let spec = ScheduleSpec {
            schedule_id: job_id.to_owned(),
            target_address: target_key.to_owned(),
            handler_name: handler_name.to_owned(),
            codec: String::from("raw-v1"),
            payload: payload.to_vec(),
            due_at_ms,
            recurrence,
            late_policy: LatePolicy::FireImmediately,
            missed_policy: MissedRunPolicy::Skip,
            inbox_capacity: 1,
        };
        let record = self
            .inner
            .upsert_schedule(&spec)
            .await
            .map_err(|err| err.to_string())?;
        Ok(record.generation)
    }

    async fn cancel_job(&self, job_id: &str) -> Result<bool, String> {
        self.inner
            .cancel_schedule(job_id)
            .await
            .map_err(|err| err.to_string())
    }

    async fn list_pending(&self) -> Result<Vec<ScheduledJob>, String> {
        let records = self
            .inner
            .list_pending_schedules()
            .await
            .map_err(|err| err.to_string())?;
        Ok(records
            .into_iter()
            .map(|rec| ScheduledJob {
                job_id: rec.schedule_id,
                generation: rec.generation,
                target_key: rec.target_address,
                handler_name: rec.handler_name,
                payload: rec.payload,
                next_run_ms: rec.next_run_ms,
                interval_ms: match rec.recurrence {
                    Recurrence::OneShot => None,
                    Recurrence::Every { interval_ms } => Some(interval_ms),
                },
            })
            .collect())
    }

    async fn claim_due(
        &self,
        job_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
        known_handlers: &BTreeSet<String>,
    ) -> Result<Vec<ScheduledJob>, String> {
        let due = self
            .inner
            .claim_due(
                job_id,
                expected_generation,
                expected_next_run_ms,
                known_handlers,
            )
            .await
            .map_err(|err| err.to_string())?;
        Ok(due
            .into_iter()
            .map(|occ| ScheduledJob {
                job_id: occ.schedule_id,
                generation: occ.generation,
                target_key: occ.target_address,
                handler_name: occ.handler_name,
                payload: occ.payload,
                next_run_ms: occ.scheduled_for_ms,
                interval_ms: None,
            })
            .collect())
    }
}
