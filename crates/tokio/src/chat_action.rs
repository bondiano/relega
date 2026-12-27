//! Repeating Telegram chat actions (`typing`, `upload_photo`, ...) with immediate fire,
//! configurable interval (default 4 s), topic/business preservation, and deterministic stop (`P7`: `AC-P7.4`).

use std::fmt;
use std::marker::PhantomData;
use std::time::Duration;

use relega_client::Execute;
use relega_client::chat_action::{ChatAction, DEFAULT_CHAT_ACTION_INTERVAL};
use relega_client::model::Update;
use relega_client::requests::SendChatAction;
use relega_client::target::ChatTarget;
use relega_core::bot::{Change, Provides};
use relega_core::router::{Middleware, Next, Res};
use relega_core::update::UpdateView;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::sleep;

/// RAII handle keeping a Telegram chat action alive at a fixed interval (`AC-P7.4`).
///
/// The first `sendChatAction` executes immediately during [`Self::start`] (before returning).
/// Subsequent ticks run on a background Tokio task every `interval` (default 4 s) preserving
/// `message_thread_id` and `business_connection_id`.
///
/// Dropping this guard — on handler success, error, cancellation, timeout, panic, or actor
/// exit — immediately signals the background loop to stop and aborts any pending timer.
pub struct ChatActionGuard {
    cancel: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

impl fmt::Debug for ChatActionGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatActionGuard")
            .field("active", &self.task.is_some())
            .finish_non_exhaustive()
    }
}

impl ChatActionGuard {
    /// Send `action` to `target` immediately and repeat every `interval` until dropped (`AC-P7.4`).
    ///
    /// A zero `interval` sends the action once immediately without spawning a repeat task.
    /// Any `sendChatAction` error is ignored so an indicator failure never blocks the handler.
    pub async fn start<A>(
        api: A,
        target: ChatTarget,
        action: ChatAction,
        interval: Duration,
    ) -> Self
    where
        A: Execute<SendChatAction> + Clone + Send + 'static,
    {
        let _ = api.execute(action.request_for(&target)).await;
        let (cancel, mut rx) = watch::channel(false);
        let task = if interval.is_zero() {
            None
        } else {
            Some(tokio::spawn(async move {
                loop {
                    tokio::select! {
                        biased;
                        _ = rx.changed() => break,
                        () = sleep(interval) => {
                            if *rx.borrow() {
                                break;
                            }
                            let _ = api.execute(action.request_for(&target)).await;
                        }
                    }
                }
            }))
        };
        Self { cancel, task }
    }

    /// Start a repeating `"typing"` indicator with the Telega 4-second default interval.
    pub async fn typing<A>(api: A, target: ChatTarget) -> Self
    where
        A: Execute<SendChatAction> + Clone + Send + 'static,
    {
        Self::start(
            api,
            target,
            ChatAction::Typing,
            DEFAULT_CHAT_ACTION_INTERVAL,
        )
        .await
    }

    /// Stop the repeating task immediately and await its quiescence.
    pub async fn stop(mut self) {
        let _ = self.cancel.send(true);
        if let Some(handle) = self.task.take() {
            handle.abort();
            let _ = handle.await;
        }
    }
}

impl Drop for ChatActionGuard {
    fn drop(&mut self) {
        let _ = self.cancel.send(true);
        if let Some(handle) = self.task.take() {
            handle.abort();
        }
    }
}

/// Router [`Middleware`] running a repeating [`ChatAction`] for the duration of a matched
/// Telegram route (`AC-P3.2`, `AC-P7.4`).
///
/// Extracts `Res<A>` (where `D: Provides<A>` and `A: Execute<SendChatAction> + Clone`) and
/// `Option<ChatTarget>` from the matched update. Chatless updates skip sending chat actions.
#[derive(Clone)]
pub struct ChatActionLayer<A> {
    action: ChatAction,
    interval: Duration,
    _api: PhantomData<fn() -> A>,
}

impl<A> fmt::Debug for ChatActionLayer<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatActionLayer")
            .field("action", &self.action)
            .field("interval", &self.interval)
            .finish()
    }
}

impl<A> ChatActionLayer<A> {
    /// Create a layer repeating `action` with the default 4-second Telega interval.
    #[must_use]
    pub const fn new(action: ChatAction) -> Self {
        Self {
            action,
            interval: DEFAULT_CHAT_ACTION_INTERVAL,
            _api: PhantomData,
        }
    }

    /// Override the repeat interval.
    #[must_use]
    pub const fn interval(mut self, interval: Duration) -> Self {
        self.interval = interval;
        self
    }
}

/// Create a `"typing"` middleware layer using the default 4-second interval (`AC-P3.2`, `AC-P7.4`).
#[must_use]
pub const fn typing_layer<A>() -> ChatActionLayer<A> {
    ChatActionLayer::new(ChatAction::Typing)
}

/// Create a middleware layer for any [`ChatAction`] (`AC-P7.4`).
#[must_use]
pub const fn chat_action_layer<A>(action: ChatAction, interval: Duration) -> ChatActionLayer<A> {
    ChatActionLayer::new(action).interval(interval)
}

impl<S, E, D, A> Middleware<S, E, D> for ChatActionLayer<A>
where
    S: Send,
    E: Send,
    D: Provides<A>,
    A: Execute<SendChatAction> + Clone + Send + Sync + 'static,
{
    type Extracted = (Res<A>, Option<ChatTarget>);

    async fn call<N: Next<S, E>>(
        &self,
        (Res(api), target): (Res<A>, Option<ChatTarget>),
        next: N,
    ) -> Result<Change<S>, E> {
        let guard = match target {
            Some(chat_target) => {
                Some(ChatActionGuard::start(api, chat_target, self.action, self.interval).await)
            }
            None => None,
        };
        let outcome = next.run().await;
        if let Some(guard) = guard {
            guard.stop().await;
        }
        outcome
    }
}

/// Extract a [`ChatTarget`] from a Telegram `Update` if one exists.
#[must_use]
pub fn chat_target_of(update: &Update) -> Option<ChatTarget> {
    UpdateView::parse(update).ok()?.chat_target()
}
