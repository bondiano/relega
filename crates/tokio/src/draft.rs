//! Out-of-band cancellation registry for Bot API 10.5 native draft streaming.
//!
//! In `by_chat` actor mode, a handler awaiting [`relega_telegram_client::stream::stream_draft`] holds
//! the chat actor's turn until streaming finishes. Registering [`DraftRegistry`] on
//! [`crate::Registry::with_draft_registry`] hooks `stopped_message_generation` updates in
//! pre-actor ingress (before the actor mailbox), cancelling the active draft immediately
//! without deadlocking on the streaming turn.

use std::collections::HashMap;
use std::fmt;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use relega_telegram_client::model::MessageGenerationStopped;
use relega_telegram_client::stream::{CancelSignal, DraftConfig, DraftTarget};
use tokio::sync::Notify;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct DraftKey {
    chat: i64,
    thread: Option<i64>,
    draft: i64,
}

#[derive(Debug, Default)]
struct DraftSignalInner {
    cancelled: AtomicBool,
    notify: Notify,
}

impl DraftSignalInner {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// How [`crate::Registry::with_draft_registry_mode`] routes `stopped_message_generation`
/// updates after signalling a matching active draft.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum DraftStopDispatch {
    /// Consume updates that cancelled a tracked draft so they do not occupy actor mailboxes
    /// (`EarlyAction::Stop`); unmatched updates still continue to normal routing.
    #[default]
    ConsumeMatched,
    /// Signal matching active drafts in pre-actor ingress and also forward every
    /// `stopped_message_generation` update into normal actor routing.
    ForwardAll,
}

/// Cloneable handle to an active draft's [`CancelSignal`].
#[derive(Clone, Debug)]
pub struct DraftCancelSignal {
    inner: Arc<DraftSignalInner>,
}

impl DraftCancelSignal {
    /// Programmatically cancel this draft outside of Telegram updates.
    pub fn cancel(&self) {
        self.inner.cancel();
    }
}

impl CancelSignal for DraftCancelSignal {
    fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }

    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            loop {
                let notified = self.inner.notify.notified();
                if self.inner.is_cancelled() {
                    return;
                }
                notified.await;
                if self.inner.is_cancelled() {
                    return;
                }
            }
        })
    }
}

#[derive(Default)]
struct DraftRegistryInner {
    next_id: AtomicI64,
    active: Mutex<HashMap<DraftKey, Arc<DraftSignalInner>>>,
}

/// Registry coordinating active `sendMessageDraft` / `sendRichMessageDraft` streams with
/// pre-actor `stopped_message_generation` updates.
#[derive(Clone, Default)]
pub struct DraftRegistry {
    inner: Arc<DraftRegistryInner>,
}

impl fmt::Debug for DraftRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let active = self
            .inner
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        f.debug_struct("DraftRegistry")
            .field("active", &active)
            .finish()
    }
}

/// RAII lease representing one live draft registered in a [`DraftRegistry`].
///
/// Automatically unregisters from [`DraftRegistry`] on [`Drop`].
pub struct ActiveDraft {
    registry: DraftRegistry,
    key: DraftKey,
    signal: Arc<DraftSignalInner>,
}

impl fmt::Debug for ActiveDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActiveDraft")
            .field("chat_id", &self.key.chat)
            .field("message_thread_id", &self.key.thread)
            .field("draft_id", &self.key.draft)
            .field("cancelled", &self.signal.is_cancelled())
            .finish_non_exhaustive()
    }
}

impl ActiveDraft {
    /// Non-zero `draft_id` allocated for this draft.
    #[must_use]
    pub const fn draft_id(&self) -> i64 {
        self.key.draft
    }

    /// Destination [`DraftTarget`] for this draft.
    #[must_use]
    pub const fn target(&self) -> DraftTarget {
        DraftTarget {
            chat_id: self.key.chat,
            message_thread_id: self.key.thread,
        }
    }

    /// Build a [`DraftConfig`] pre-populated with this draft's `draft_id`.
    #[must_use]
    pub fn config(&self) -> DraftConfig {
        DraftConfig::with_draft_id(self.key.draft)
    }

    /// Obtain a [`DraftCancelSignal`] implementing [`CancelSignal`] for `stream_draft`.
    #[must_use]
    pub fn signal(&self) -> DraftCancelSignal {
        DraftCancelSignal {
            inner: Arc::clone(&self.signal),
        }
    }

    /// Returns `true` if `stopped_message_generation` (or manual cancel) fired for this draft.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.signal.is_cancelled()
    }
}

impl Drop for ActiveDraft {
    fn drop(&mut self) {
        let mut map = self
            .registry
            .inner
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(current) = map.get(&self.key)
            && Arc::ptr_eq(current, &self.signal)
        {
            map.remove(&self.key);
        }
    }
}

impl DraftRegistry {
    /// Create a fresh empty [`DraftRegistry`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Allocate the next monotonic non-zero `draft_id`.
    #[must_use]
    pub fn next_draft_id(&self) -> i64 {
        loop {
            let prev = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
            let candidate = prev.wrapping_add(1);
            if candidate != 0 {
                return candidate;
            }
        }
    }

    /// Register a new active draft for `target` with a fresh non-zero `draft_id`.
    #[must_use]
    pub fn start(&self, target: DraftTarget) -> ActiveDraft {
        let draft_id = self.next_draft_id();
        self.start_with_id(target, draft_id)
    }

    /// Register a new active draft for `target` using an explicit `draft_id` (`0` becomes `1`).
    #[must_use]
    pub fn start_with_id(&self, target: DraftTarget, draft_id: i64) -> ActiveDraft {
        let draft_id = if draft_id == 0 { 1 } else { draft_id };
        let key = DraftKey {
            chat: target.chat_id,
            thread: target.message_thread_id,
            draft: draft_id,
        };
        let signal = Arc::new(DraftSignalInner::default());
        self.inner
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, Arc::clone(&signal));
        ActiveDraft {
            registry: self.clone(),
            key,
            signal,
        }
    }

    /// Cancel the active draft referenced by a Telegram [`MessageGenerationStopped`] update.
    ///
    /// Returns `true` if a live draft was matched and signalled.
    pub fn stop(&self, stopped: &MessageGenerationStopped) -> bool {
        let exact_key = DraftKey {
            chat: stopped.chat.id,
            thread: stopped.message_thread_id,
            draft: stopped.draft_id,
        };
        let signal = {
            let map = self
                .inner
                .active
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            map.get(&exact_key).cloned().or_else(|| {
                if stopped.message_thread_id.is_some() {
                    map.get(&DraftKey {
                        chat: stopped.chat.id,
                        thread: None,
                        draft: stopped.draft_id,
                    })
                    .cloned()
                } else {
                    None
                }
            })
        };
        if let Some(signal) = signal {
            signal.cancel();
            true
        } else {
            false
        }
    }

    /// Number of currently active tracked drafts.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.inner
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use relega_core::bot::{Bot, Change, Context, Outcome, Plugin, Program};
    use relega_core::router::{Router, Text, text};
    use relega_telegram_client::model::Update;
    use relega_telegram_client::stream::{DraftStopReason, DraftTarget, stream_draft};
    use relega_testing::factory::{Factory, raw_update};
    use relega_testing::mock::{self, MockClient};
    use serde_json::json;
    use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};
    use tokio::task::yield_now;
    use tokio::time::timeout;

    use crate::{DraftRegistry, MpscChunkStream, Registry, TokioStreamClock, by_chat};

    #[derive(Clone)]
    struct StreamDeps {
        api: MockClient,
        drafts: DraftRegistry,
        rx: Arc<AsyncMutex<Option<mpsc::Receiver<String>>>>,
        started: Arc<AsyncMutex<Option<oneshot::Sender<i64>>>>,
    }

    struct StreamPlugin;

    impl Plugin<(), String, StreamDeps> for StreamPlugin {
        async fn handle(&self, ctx: Context<'_, (), StreamDeps>) -> Result<Change<()>, String> {
            let Some(msg) = ctx.update.message.as_deref() else {
                return Ok(Change::Pass);
            };
            let target = DraftTarget::new(msg.chat.id);
            let active = ctx.deps.drafts.start(target);
            let draft_id = active.draft_id();
            if let Some(tx) = ctx.deps.started.lock().await.take() {
                let _ = tx.send(draft_id);
            }
            let rx = ctx.deps.rx.lock().await.take().expect("rx once");
            let clock = TokioStreamClock::new();
            let cfg = active.config().throttle_ms(0);
            let res = stream_draft(
                &ctx.deps.api,
                target,
                MpscChunkStream::new(rx),
                &clock,
                &active.signal(),
                &cfg,
            )
            .await
            .map_err(|e| e.to_string())?;
            assert_eq!(res.stop_reason, DraftStopReason::Stopped);
            assert_eq!(res.text, "Partial answer");
            assert_eq!(res.messages.len(), 1);
            Ok(Change::Handled)
        }
    }

    #[tokio::test]
    async fn stopped_message_generation_cancels_by_chat_draft_without_deadlock() {
        let (client, calls) = mock::interactive_client();
        let drafts = DraftRegistry::new();
        let (chunk_tx, chunk_rx) = mpsc::channel::<String>(4);
        let (started_tx, started_rx) = oneshot::channel::<i64>();

        let deps = StreamDeps {
            api: client,
            drafts: drafts.clone(),
            rx: Arc::new(AsyncMutex::new(Some(chunk_rx))),
            started: Arc::new(AsyncMutex::new(Some(started_tx))),
        };

        let program = Bot::new(deps).plugin(StreamPlugin);
        let actors = Registry::new(program, || ())
            .session_key(by_chat)
            .with_draft_registry(drafts.clone())
            .start()
            .expect("start");

        // Program metadata includes `stopped_message_generation`.
        let factory = Factory {
            chat_id: 777,
            ..Factory::default()
        };
        let prompt_ticket = actors
            .try_dispatch(factory.text(1, "write an essay"))
            .expect("admit prompt");

        let draft_id = timeout(Duration::from_secs(2), started_rx)
            .await
            .expect("draft started")
            .expect("draft id");

        chunk_tx
            .send(String::from("Partial answer"))
            .await
            .expect("send chunk");
        for _ in 0..8 {
            yield_now().await;
        }
        assert_eq!(drafts.active_count(), 1);

        // Deliver `stopped_message_generation` for the SAME chat while the `by_chat` actor is
        // still blocked awaiting `chunk_rx` (chunk_tx is NOT dropped!).
        let stop_update: Update = raw_update(
            2,
            json!({
                "stopped_message_generation": {
                    "chat": { "id": 777, "type": "private" },
                    "draft_id": draft_id
                }
            }),
        );
        let stop_ticket = actors.try_dispatch(stop_update).expect("admit stop");
        let _ = stop_ticket.await.expect("stop ticket");

        // Prompt turn must finish immediately without deadlocking on `chunk_tx`!
        let outcome = timeout(Duration::from_secs(2), prompt_ticket)
            .await
            .expect("prompt must stop without deadlock")
            .expect("prompt ok");
        assert_eq!(outcome, Outcome::Handled);
        assert_eq!(drafts.active_count(), 0);
        drop(chunk_tx);

        let snap = calls.snapshot();
        assert_eq!(snap[0].method, "sendMessageDraft");
        assert_eq!(snap[0].body["draft_id"], draft_id);
        assert_eq!(snap[0].body["can_stop"], true);
        assert_eq!(snap[0].body["text"], "Partial answer");
        assert_eq!(snap[1].method, "sendMessage");
        assert_eq!(snap[1].body["text"], "Partial answer");

        // Verify metadata narrowing also registers `stopped_message_generation`.
        let narrowed = Bot::new(())
            .plugin(Router::<(), (), ()>::new().on(text, |_: Text| async { Ok(Change::Handled) }));
        let narrowed_actors = Registry::new(narrowed, || ())
            .with_draft_registry(DraftRegistry::new())
            .start()
            .expect("narrowed");
        let meta = narrowed_actors.program_metadata();
        assert!(
            format!("{meta:?}").contains("StoppedMessageGeneration"),
            "expected StoppedMessageGeneration in {meta:?}"
        );
    }
}
