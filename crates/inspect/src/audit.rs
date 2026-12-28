//! Bounded in-memory and `tracing` audit log for admin mutation attempts.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use tracing::info;

use crate::wire::AuditEntry;

pub(crate) fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Thread-safe bounded audit ring buffer recording every admin mutation attempt.
pub(crate) struct AuditLog {
    capacity: usize,
    next_seq: AtomicU64,
    entries: Mutex<VecDeque<AuditEntry>>,
}

impl AuditLog {
    pub(crate) fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            next_seq: AtomicU64::new(1),
            entries: Mutex::new(VecDeque::with_capacity(cap.min(256))),
        }
    }

    pub(crate) fn record(
        &self,
        action: &str,
        target: &str,
        actor_revision: Option<u64>,
        outcome: &str,
        detail: impl Into<String>,
    ) {
        let detail = detail.into();
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let entry = AuditEntry {
            seq,
            timestamp_ms: now_epoch_ms(),
            action: action.to_owned(),
            target: target.to_owned(),
            actor_revision,
            outcome: outcome.to_owned(),
            detail: detail.clone(),
        };
        info!(
            target: "relega_inspect::audit",
            seq,
            action,
            target,
            actor_revision,
            outcome,
            detail = %detail,
            "admin inspect mutation"
        );
        let mut guard = self.entries.lock();
        if guard.len() >= self.capacity {
            let _ = guard.pop_front();
        }
        guard.push_back(entry);
    }

    pub(crate) fn snapshot(&self, limit: usize) -> Vec<AuditEntry> {
        let guard = self.entries.lock();
        let take = limit.max(1);
        let skip = guard.len().saturating_sub(take);
        guard.iter().skip(skip).cloned().collect()
    }
}
