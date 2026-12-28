//! Per-update shared turn scope for callback answering, webhook-reply bypass, and typed request facts.

use core::any::{Any, TypeId};
use core::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use crate::bot::Context;
use crate::router::{FromContext, Routable};

#[derive(Default)]
struct TurnScopeInner {
    answered_callback_id: Option<String>,
    webhook_reply_bypass_depth: usize,
    extensions: Vec<(TypeId, Box<dyn Any + Send + Sync>)>,
}

/// Per-update shared state carried by [`Context`] for the duration of a single actor turn.
///
/// Clones point to the same underlying turn state so middleware, plugins, dialogs,
/// and nested subdialogs observe the exact same callback-answer flag,
/// webhook-reply bypass guard, and typed per-update values (such as locale state or
/// early-filter facts).
/// Every constructed handle (including [`Self::default`] and [`Self::detached`]) is backed
/// by a live per-turn cell.
#[derive(Clone)]
pub struct TurnScope {
    inner: Option<Arc<Mutex<TurnScopeInner>>>,
}

impl Default for TurnScope {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for TurnScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TurnScope")
            .field("attached", &self.inner.is_some())
            .finish()
    }
}

/// RAII guard disabling webhook-reply claiming for the enclosed scope so outbound Bot API
/// calls return real `message_id` values (required for live-message dialogs and text streaming).
pub struct WebhookReplyBypassGuard {
    inner: Option<Arc<Mutex<TurnScopeInner>>>,
}

impl fmt::Debug for WebhookReplyBypassGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookReplyBypassGuard")
            .field("attached", &self.inner.is_some())
            .finish()
    }
}

impl Drop for WebhookReplyBypassGuard {
    fn drop(&mut self) {
        if let Some(inner) = &self.inner {
            let mut guard = inner.lock().unwrap_or_else(PoisonError::into_inner);
            guard.webhook_reply_bypass_depth = guard.webhook_reply_bypass_depth.saturating_sub(1);
        }
    }
}

/// RAII claim guard for the single per-turn `answerCallbackQuery` slot.
///
/// Call [`Self::commit`] once `answerCallbackQuery` succeeds. If dropped without committing
/// (due to an API error or future cancellation), the claim is released so a retry or fallback
/// handler in the same turn can still answer the callback query.
pub struct CallbackAnswerClaim {
    inner: Arc<Mutex<TurnScopeInner>>,
    callback_query_id: String,
    committed: bool,
}

impl fmt::Debug for CallbackAnswerClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallbackAnswerClaim")
            .field("callback_query_id", &self.callback_query_id)
            .field("committed", &self.committed)
            .finish_non_exhaustive()
    }
}

impl CallbackAnswerClaim {
    /// Permanently commit this callback answer claim, disarming rollback on drop.
    pub fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for CallbackAnswerClaim {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.answered_callback_id.as_deref() == Some(self.callback_query_id.as_str()) {
            guard.answered_callback_id = None;
        }
    }
}

impl TurnScope {
    /// Create a fresh live scope for one incoming update.
    pub fn new() -> Self {
        Self {
            inner: Some(Arc::new(Mutex::new(TurnScopeInner::default()))),
        }
    }

    /// Create an isolated fresh live scope for a standalone context handle.
    pub fn detached() -> Self {
        Self::new()
    }

    /// Whether this scope is backed by a live per-turn cell.
    #[must_use]
    pub const fn is_attached(&self) -> bool {
        self.inner.is_some()
    }

    /// Record that `callback_query_id` has been answered during this turn.
    pub fn mark_callback_answered(&self, callback_query_id: &str) {
        if let Some(inner) = &self.inner {
            let mut guard = inner.lock().unwrap_or_else(PoisonError::into_inner);
            guard.answered_callback_id = Some(callback_query_id.to_owned());
        }
    }

    /// Returns `true` if `callback_query_id` was already answered during this turn.
    #[must_use]
    pub fn is_callback_answered(&self, callback_query_id: &str) -> bool {
        let Some(inner) = &self.inner else {
            return false;
        };
        let guard = inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.answered_callback_id.as_deref() == Some(callback_query_id)
    }

    /// Atomically claim the single answer slot for `callback_query_id`.
    ///
    /// Returns `true` on the first call for this `callback_query_id` and `false` on any
    /// subsequent attempt during the same turn (preventing duplicate answers across
    /// handlers, dialogs, nested subdialogs, and automatic fallbacks).
    #[must_use]
    pub fn try_claim_callback_answer(&self, callback_query_id: &str) -> bool {
        let Some(inner) = &self.inner else {
            return true;
        };
        let mut guard = inner.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.answered_callback_id.as_deref() == Some(callback_query_id) {
            return false;
        }
        guard.answered_callback_id = Some(callback_query_id.to_owned());
        true
    }

    /// Atomically claim the single answer slot for `callback_query_id` with RAII rollback.
    ///
    /// Returns `Some(claim)` on the first claim for `callback_query_id` and `None` when
    /// another answer already holds or committed the slot during this turn. Call
    /// [`CallbackAnswerClaim::commit`] after `answerCallbackQuery` succeeds; dropping the
    /// guard without committing releases the slot for retry or fallback.
    #[must_use]
    pub fn try_claim_callback_answer_guard(
        &self,
        callback_query_id: &str,
    ) -> Option<CallbackAnswerClaim> {
        let inner = self.inner.as_ref()?;
        let mut guard = inner.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.answered_callback_id.as_deref() == Some(callback_query_id) {
            return None;
        }
        guard.answered_callback_id = Some(callback_query_id.to_owned());
        drop(guard);
        Some(CallbackAnswerClaim {
            inner: Arc::clone(inner),
            callback_query_id: callback_query_id.to_owned(),
            committed: false,
        })
    }

    /// Temporarily bypass webhook-reply claiming so Bot API calls return real `message_id`s
    /// (for example during dialog window creation or text streaming).
    #[must_use]
    pub fn bypass_webhook_reply(&self) -> WebhookReplyBypassGuard {
        if let Some(inner) = &self.inner {
            let mut guard = inner.lock().unwrap_or_else(PoisonError::into_inner);
            guard.webhook_reply_bypass_depth = guard.webhook_reply_bypass_depth.saturating_add(1);
        }
        WebhookReplyBypassGuard {
            inner: self.inner.clone(),
        }
    }

    /// Whether webhook-reply capture is currently bypassed for this turn.
    #[must_use]
    pub fn is_webhook_reply_bypassed(&self) -> bool {
        let Some(inner) = &self.inner else {
            return false;
        };
        let guard = inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.webhook_reply_bypass_depth > 0
    }

    /// Insert a typed per-update value (last write wins for a given type `T`).
    pub fn insert<T: Send + Sync + 'static>(&self, value: T) {
        if let Some(inner) = &self.inner {
            let type_id = TypeId::of::<T>();
            let boxed: Box<dyn Any + Send + Sync> = Box::new(value);
            let mut guard = inner.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((_, slot)) = guard.extensions.iter_mut().find(|(id, _)| *id == type_id) {
                *slot = boxed;
            } else {
                guard.extensions.push((type_id, boxed));
            }
        }
    }

    /// Clone a previously inserted typed per-update value.
    #[must_use]
    pub fn get<T: Clone + Send + Sync + 'static>(&self) -> Option<T> {
        let inner = self.inner.as_ref()?;
        let type_id = TypeId::of::<T>();
        let guard = inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .extensions
            .iter()
            .find(|(id, _)| *id == type_id)
            .and_then(|(_, boxed)| boxed.downcast_ref::<T>())
            .cloned()
    }

    /// Remove and return a previously inserted typed per-update value.
    pub fn remove<T: Send + Sync + 'static>(&self) -> Option<T> {
        let inner = self.inner.as_ref()?;
        let type_id = TypeId::of::<T>();
        let mut guard = inner.lock().unwrap_or_else(PoisonError::into_inner);
        let pos = guard.extensions.iter().position(|(id, _)| *id == type_id)?;
        let (_, boxed) = guard.extensions.swap_remove(pos);
        boxed.downcast::<T>().ok().map(|v| *v)
    }
}

impl<U: Routable, S, D> FromContext<S, D, U> for TurnScope {
    fn from_context(ctx: &Context<'_, S, D, U>, _: &U::Message) -> Self {
        ctx.scope()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_tracks_callback_answer_webhook_bypass_and_typed_extensions() {
        #[derive(Clone, Debug, PartialEq, Eq)]
        struct ReqTag(&'static str);

        let scope = TurnScope::new();
        let clone = scope.clone();

        assert!(!scope.is_callback_answered("q1"));
        assert!(scope.try_claim_callback_answer("q1"));
        assert!(clone.is_callback_answered("q1"));
        assert!(!clone.try_claim_callback_answer("q1"));

        assert!(!scope.is_webhook_reply_bypassed());
        {
            let _g1 = scope.bypass_webhook_reply();
            assert!(clone.is_webhook_reply_bypassed());
            {
                let _g2 = clone.bypass_webhook_reply();
                assert!(scope.is_webhook_reply_bypassed());
            }
            assert!(scope.is_webhook_reply_bypassed());
        }
        assert!(!scope.is_webhook_reply_bypassed());

        scope.insert(ReqTag("first"));
        scope.insert(ReqTag("second"));
        assert_eq!(clone.get::<ReqTag>(), Some(ReqTag("second")));
        assert_eq!(scope.remove::<ReqTag>(), Some(ReqTag("second")));
        assert_eq!(clone.get::<ReqTag>(), None);
    }

    #[test]
    fn default_and_detached_scopes_are_live_and_claim_guard_rolls_back_on_drop() {
        for scope in [TurnScope::default(), TurnScope::detached()] {
            assert!(scope.is_attached());
            let sibling = scope.clone();

            // Uncommitted claim blocks concurrent claim, then releases on drop.
            let claim = scope
                .try_claim_callback_answer_guard("q-retry")
                .expect("first claim");
            assert!(sibling.try_claim_callback_answer_guard("q-retry").is_none());
            drop(claim);

            // After rollback, a retry or fallback can claim and commit.
            let retry = sibling
                .try_claim_callback_answer_guard("q-retry")
                .expect("claim after rollback");
            retry.commit();
            assert!(scope.is_callback_answered("q-retry"));
            assert!(scope.try_claim_callback_answer_guard("q-retry").is_none());
        }
    }
}
