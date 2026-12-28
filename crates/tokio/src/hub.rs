//! Non-blocking bounded topic fan-out hub with per-user targeting, immediate
//! revocation, slow-consumer eviction, RAII unsubscribe guards, and graceful drain.

use std::collections::HashMap;
use std::fmt;
use std::hash::Hash;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::timeout;

use crate::system::{BoxFuture, SystemComponent};
use crate::telemetry::HealthReport;

/// Default WebSocket close code for revoked access (`4003`).
pub const CLOSE_CODE_REVOKED: u16 = 4003;
/// Default WebSocket close code for slow consumers (`4008`).
pub const CLOSE_CODE_SLOW_CONSUMER: u16 = 4008;
/// Default WebSocket close code for graceful server shutdown (`1001`).
pub const CLOSE_CODE_SHUTDOWN: u16 = 1001;

/// Terminal reason pushed to a live subscriber transport (such as a WebSocket writer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// Subscriber membership or authorization was revoked.
    Revoked,
    /// Subscriber fell behind its bounded outgoing queue or write timeout.
    SlowConsumer,
    /// Server or actor system is shutting down gracefully.
    Shutdown,
    /// Application-defined close code and static reason text.
    Custom {
        /// Wire close code (for example RFC 6455 private `4000..=4999`).
        code: u16,
        /// Short machine-readable close reason.
        reason: &'static str,
    },
}

impl CloseReason {
    /// Numeric wire close code for this reason.
    #[must_use]
    pub const fn code(self) -> u16 {
        match self {
            Self::Revoked => CLOSE_CODE_REVOKED,
            Self::SlowConsumer => CLOSE_CODE_SLOW_CONSUMER,
            Self::Shutdown => CLOSE_CODE_SHUTDOWN,
            Self::Custom { code, .. } => code,
        }
    }

    /// Machine-readable close reason string.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Revoked => "membership_revoked",
            Self::SlowConsumer => "slow_consumer",
            Self::Shutdown => "server_shutting_down",
            Self::Custom { reason, .. } => reason,
        }
    }
}

/// One live subscriber registered in a [`TopicHub`].
pub struct TopicSubscriber<User, Frame> {
    /// Unique connection identifier allocated by [`TopicHub::next_conn_id`].
    pub conn_id: u64,
    /// Authenticated user or principal owning this connection.
    pub user: User,
    /// Bounded outgoing channel fed without blocking the hub or actors.
    pub tx: mpsc::Sender<Frame>,
    /// Terminal close-reason signal observed by the transport writer task.
    pub close_tx: watch::Sender<Option<CloseReason>>,
}

impl<User: Clone, Frame> Clone for TopicSubscriber<User, Frame> {
    fn clone(&self) -> Self {
        Self {
            conn_id: self.conn_id,
            user: self.user.clone(),
            tx: self.tx.clone(),
            close_tx: self.close_tx.clone(),
        }
    }
}

impl<User: fmt::Debug, Frame> fmt::Debug for TopicSubscriber<User, Frame> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TopicSubscriber")
            .field("conn_id", &self.conn_id)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

struct TopicHubInner<Topic, User, Frame> {
    next_conn_id: AtomicU64,
    topics: Mutex<HashMap<Topic, Vec<TopicSubscriber<User, Frame>>>>,
    drained: Notify,
}

/// Non-blocking bounded fan-out hub grouping live connections by `Topic` and `User`.
///
/// Never awaits slow receivers: any subscriber whose bounded channel is full is evicted
/// immediately with [`CloseReason::SlowConsumer`] without stalling healthy peers.
/// Implements [`SystemComponent`] so registering it in [`crate::ActorSystem`] closes all
/// sockets and waits for clean teardown automatically on shutdown.
pub struct TopicHub<Topic, User, Frame> {
    inner: Arc<TopicHubInner<Topic, User, Frame>>,
}

impl<Topic, User, Frame> Clone for TopicHub<Topic, User, Frame> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<Topic, User, Frame> Default for TopicHub<Topic, User, Frame> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Topic, User, Frame> fmt::Debug for TopicHub<Topic, User, Frame> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TopicHub")
            .field("topics", &self.inner.topics.lock().len())
            .finish()
    }
}

/// RAII guard that removes a registered connection from its [`TopicHub`] when dropped.
pub struct SubscriptionGuard<Topic, User, Frame>
where
    Topic: Eq + Hash,
{
    hub: TopicHub<Topic, User, Frame>,
    topic: Topic,
    conn_id: u64,
}

impl<Topic, User, Frame> Drop for SubscriptionGuard<Topic, User, Frame>
where
    Topic: Eq + Hash,
{
    fn drop(&mut self) {
        self.hub.remove(&self.topic, self.conn_id);
    }
}

impl<Topic, User, Frame> TopicHub<Topic, User, Frame> {
    /// Create a fresh empty [`TopicHub`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(TopicHubInner {
                next_conn_id: AtomicU64::new(1),
                topics: Mutex::new(HashMap::new()),
                drained: Notify::new(),
            }),
        }
    }

    /// Allocate a fresh monotonic connection identifier.
    #[must_use]
    pub fn next_conn_id(&self) -> u64 {
        self.inner.next_conn_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Total active subscriptions across all topics.
    #[must_use]
    pub fn total_active(&self) -> usize {
        self.inner.topics.lock().values().map(Vec::len).sum()
    }

    /// Signal every live subscriber across all topics to close cleanly.
    pub fn close_all(&self, reason: CloseReason) {
        let closers: Vec<watch::Sender<Option<CloseReason>>> = {
            let topics = self.inner.topics.lock();
            topics
                .values()
                .flat_map(|subs| subs.iter().map(|s| s.close_tx.clone()))
                .collect()
        };
        for close_tx in closers {
            close_tx.send_replace(Some(reason));
        }
    }

    /// Wait up to `limit` for all active subscriptions to detach cleanly.
    pub async fn wait_drained(&self, limit: Duration) -> bool {
        timeout(limit, async {
            loop {
                let notified = self.inner.drained.notified();
                if self.total_active() == 0 {
                    return;
                }
                notified.await;
            }
        })
        .await
        .is_ok()
    }
}

impl<Topic, User, Frame> TopicHub<Topic, User, Frame>
where
    Topic: Eq + Hash,
{
    /// Register `subscriber` under `topic`.
    pub fn insert(&self, topic: Topic, subscriber: TopicSubscriber<User, Frame>) {
        self.inner
            .topics
            .lock()
            .entry(topic)
            .or_default()
            .push(subscriber);
    }

    /// Register `subscriber` under `topic` and return an RAII guard that removes it on drop.
    #[must_use]
    pub fn attach(
        &self,
        topic: Topic,
        subscriber: TopicSubscriber<User, Frame>,
    ) -> SubscriptionGuard<Topic, User, Frame>
    where
        Topic: Clone,
    {
        let conn_id = subscriber.conn_id;
        self.insert(topic.clone(), subscriber);
        SubscriptionGuard {
            hub: self.clone(),
            topic,
            conn_id,
        }
    }

    /// Remove connection `conn_id` from `topic` if still present.
    pub fn remove(&self, topic: &Topic, conn_id: u64) {
        let empty = {
            let mut topics = self.inner.topics.lock();
            if let Some(subs) = topics.get_mut(topic) {
                subs.retain(|sub| sub.conn_id != conn_id);
                if subs.is_empty() {
                    topics.remove(topic);
                }
            }
            topics.is_empty()
        };
        if empty {
            self.inner.drained.notify_waiters();
        }
    }

    /// Number of active connections subscribed to `topic`.
    #[must_use]
    pub fn active_in_topic(&self, topic: &Topic) -> usize {
        self.inner.topics.lock().get(topic).map_or(0, Vec::len)
    }

    /// Immediately evict every open connection owned by `user` in `topic`.
    pub fn revoke_user(&self, topic: &Topic, user: &User)
    where
        User: PartialEq,
    {
        let mut evicted = Vec::new();
        let empty = {
            let mut topics = self.inner.topics.lock();
            if let Some(subs) = topics.get_mut(topic) {
                let mut kept = Vec::with_capacity(subs.len());
                for sub in subs.drain(..) {
                    if sub.user == *user {
                        evicted.push(sub.close_tx);
                    } else {
                        kept.push(sub);
                    }
                }
                if kept.is_empty() {
                    topics.remove(topic);
                } else {
                    *subs = kept;
                }
            }
            topics.is_empty()
        };
        for close_tx in evicted {
            close_tx.send_replace(Some(CloseReason::Revoked));
        }
        if empty {
            self.inner.drained.notify_waiters();
        }
    }

    /// Fan out `frame` to every subscriber in `topic` without blocking; evict slow readers.
    pub fn broadcast(&self, topic: &Topic, frame: &Frame)
    where
        Frame: Clone,
    {
        let mut slow = Vec::new();
        let empty = {
            let mut topics = self.inner.topics.lock();
            if let Some(subs) = topics.get_mut(topic) {
                let mut kept = Vec::with_capacity(subs.len());
                for sub in subs.drain(..) {
                    match sub.tx.try_send(frame.clone()) {
                        Ok(()) => kept.push(sub),
                        Err(mpsc::error::TrySendError::Full(_)) => {
                            slow.push(sub.close_tx);
                        }
                        Err(mpsc::error::TrySendError::Closed(_)) => {}
                    }
                }
                if kept.is_empty() {
                    topics.remove(topic);
                } else {
                    *subs = kept;
                }
            }
            topics.is_empty()
        };
        for close_tx in slow {
            close_tx.send_replace(Some(CloseReason::SlowConsumer));
        }
        if empty {
            self.inner.drained.notify_waiters();
        }
    }

    /// Deliver `frames` strictly to `user`'s connections in `topic`; evict slow readers.
    pub fn send_to_user(&self, topic: &Topic, user: &User, frames: &[Frame])
    where
        User: PartialEq,
        Frame: Clone,
    {
        let mut slow = Vec::new();
        let empty = {
            let mut topics = self.inner.topics.lock();
            if let Some(subs) = topics.get_mut(topic) {
                let mut kept = Vec::with_capacity(subs.len());
                for sub in subs.drain(..) {
                    if sub.user != *user {
                        kept.push(sub);
                        continue;
                    }
                    let mut delivery = DeliveryOutcome::Ok;
                    for frame in frames {
                        match sub.tx.try_send(frame.clone()) {
                            Ok(()) => {}
                            Err(mpsc::error::TrySendError::Full(_)) => {
                                delivery = DeliveryOutcome::Full;
                                break;
                            }
                            Err(mpsc::error::TrySendError::Closed(_)) => {
                                delivery = DeliveryOutcome::Closed;
                                break;
                            }
                        }
                    }
                    match delivery {
                        DeliveryOutcome::Ok => kept.push(sub),
                        DeliveryOutcome::Full => slow.push(sub.close_tx),
                        DeliveryOutcome::Closed => {}
                    }
                }
                if kept.is_empty() {
                    topics.remove(topic);
                } else {
                    *subs = kept;
                }
            }
            topics.is_empty()
        };
        for close_tx in slow {
            close_tx.send_replace(Some(CloseReason::SlowConsumer));
        }
        if empty {
            self.inner.drained.notify_waiters();
        }
    }
}

enum DeliveryOutcome {
    Ok,
    Full,
    Closed,
}

impl<Topic, User, Frame> SystemComponent for TopicHub<Topic, User, Frame>
where
    Topic: Clone + Eq + Hash + Send + Sync + 'static,
    User: Send + Sync + 'static,
    Frame: Send + Sync + 'static,
{
    fn health(&self, _probe_timeout: Duration) -> BoxFuture<'_, Option<HealthReport>> {
        Box::pin(async { None })
    }

    fn shutdown(&self, grace: Duration) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            self.close_all(CloseReason::Shutdown);
            self.wait_drained(grace).await
        })
    }

    fn live_subscribers(&self) -> usize {
        self.total_active()
    }
}
