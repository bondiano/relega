//! Per-update shared turn scope for callback answering, webhook-reply bypass,
//! route diagnostics, hop-depth tracking, and typed request facts.

use core::any::{Any, TypeId};
use core::fmt;
use core::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::bot::Context;
use crate::router::{FromContext, Routable, RouteMatch};

#[derive(Default)]
struct TurnScopeInner {
    answered_callback_id: Option<String>,
    route_match: Option<RouteMatch>,
    traceparent: Option<String>,
    extensions: Vec<(TypeId, Box<dyn Any + Send + Sync>)>,
}

#[derive(Default)]
struct TurnScopeSlot {
    webhook_reply_bypass_depth: AtomicUsize,
    hop_depth: AtomicU16,
    seeded: OnceLock<()>,
    inner: Mutex<TurnScopeInner>,
}

type ScopeSeeder = Arc<dyn Fn(&TurnScope) + Send + Sync>;

/// Per-update shared state carried by [`Context`] for the duration of a single actor turn.
///
/// Backing storage is allocated lazily on the first mutation, typed lookup with a
/// lazy seeder, or owned clone, so turns that never touch scope extensions, callback
/// claims, or route diagnostics incur zero heap allocations and zero mutex acquisitions.
///
/// Clones point to the same underlying turn state so middleware, plugins, dialogs,
/// and nested subdialogs observe the exact same callback-answer flag,
/// webhook-reply bypass guard, route match, hop depth, and typed per-update values.
pub struct TurnScope {
    slot: OnceLock<Arc<TurnScopeSlot>>,
    seeder: Option<ScopeSeeder>,
    track_routes: bool,
}

impl Clone for TurnScope {
    fn clone(&self) -> Self {
        let arc = Arc::clone(self.materialize());
        let cloned = OnceLock::new();
        let _ = cloned.set(arc);
        Self {
            slot: cloned,
            seeder: self.seeder.clone(),
            track_routes: self.track_routes,
        }
    }
}

impl Default for TurnScope {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for TurnScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TurnScope")
            .field("attached", &true)
            .field("allocated", &self.slot.get().is_some())
            .field("track_routes", &self.track_routes)
            .finish_non_exhaustive()
    }
}

/// RAII guard disabling webhook-reply claiming for the enclosed scope so outbound Bot API
/// calls return real `message_id` values (required for live-message dialogs and text streaming).
pub struct WebhookReplyBypassGuard {
    slot: Arc<TurnScopeSlot>,
}

impl fmt::Debug for WebhookReplyBypassGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookReplyBypassGuard")
            .field("attached", &true)
            .finish()
    }
}

impl Drop for WebhookReplyBypassGuard {
    fn drop(&mut self) {
        self.slot
            .webhook_reply_bypass_depth
            .fetch_sub(1, Ordering::AcqRel);
    }
}

/// RAII claim guard for the single per-turn `answerCallbackQuery` slot.
///
/// Call [`Self::commit`] once `answerCallbackQuery` succeeds. If dropped without committing
/// (due to an API error or future cancellation), the claim is released so a retry or fallback
/// handler in the same turn can still answer the callback query.
pub struct CallbackAnswerClaim {
    slot: Arc<TurnScopeSlot>,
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
        let mut guard = self
            .slot
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if guard.answered_callback_id.as_deref() == Some(self.callback_query_id.as_str()) {
            guard.answered_callback_id = None;
        }
    }
}

impl TurnScope {
    /// Create a fresh live scope for one incoming update with zero upfront allocation.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slot: OnceLock::new(),
            seeder: None,
            track_routes: true,
        }
    }

    /// Create a fresh live scope with explicit route-match diagnostic recording control.
    ///
    /// When `track_routes` is `false`, [`crate::router::Router`] skips building and storing
    /// [`RouteMatch`] on matched leaves so hot turns incur zero route-label allocations.
    #[must_use]
    pub const fn with_route_tracking(track_routes: bool) -> Self {
        Self {
            slot: OnceLock::new(),
            seeder: None,
            track_routes,
        }
    }

    /// Create an isolated fresh live scope for a standalone context handle.
    #[must_use]
    pub const fn detached() -> Self {
        Self::new()
    }

    /// Whether [`crate::router::Router`] should record [`RouteMatch`] diagnostics into this scope.
    #[inline]
    #[must_use]
    pub const fn tracks_routes(&self) -> bool {
        self.track_routes
    }

    /// Enable or disable [`RouteMatch`] diagnostic recording for this scope.
    #[inline]
    pub const fn set_track_routes(&mut self, enabled: bool) {
        self.track_routes = enabled;
    }

    /// Attach a lazy seeder invoked at most once on the first missing typed extension lookup.
    ///
    /// Never runs eagerly during `set_route_match`, callback-answer claims, or `materialize`.
    pub fn set_lazy_seeder(&mut self, seeder: Arc<dyn Fn(&Self) + Send + Sync>) {
        self.seeder = Some(seeder);
    }

    #[inline]
    fn materialize(&self) -> &Arc<TurnScopeSlot> {
        self.slot.get_or_init(|| Arc::new(TurnScopeSlot::default()))
    }

    #[inline]
    fn ensure_seeded(&self) -> Option<&Arc<TurnScopeSlot>> {
        let seeder = self.seeder.as_ref()?;
        let slot = self.materialize();
        slot.seeded.get_or_init(|| seeder(self));
        Some(slot)
    }

    /// Whether this scope is backed by a live per-turn cell.
    #[must_use]
    pub const fn is_attached(&self) -> bool {
        true
    }

    /// Current actor-to-actor dispatch hop depth (`0` for external ingress).
    #[must_use]
    pub fn hop_depth(&self) -> u16 {
        self.slot
            .get()
            .map_or(0, |slot| slot.hop_depth.load(Ordering::Relaxed))
    }

    /// Set the actor-to-actor dispatch hop depth for this turn.
    pub fn set_hop_depth(&self, depth: u16) {
        if depth == 0 && self.slot.get().is_none() {
            return;
        }
        self.materialize().hop_depth.store(depth, Ordering::Relaxed);
    }

    /// Record the selected [`RouteMatch`] directly without boxing into `extensions`.
    pub fn set_route_match(&self, route: RouteMatch) {
        let mut guard = self
            .materialize()
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.route_match = Some(route);
    }

    /// Read the selected [`RouteMatch`] for this turn, if a router leaf matched.
    #[must_use]
    pub fn route_match(&self) -> Option<RouteMatch> {
        let slot = self.slot.get()?;
        let guard = slot.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.route_match.clone()
    }

    /// Attach a W3C `traceparent` header (`00-<32hex>-<16hex>-<2hex>`) to this turn scope
    /// for end-to-end correlation across `DurableHost`, `ClusterNode`, `relega-agent`,
    /// `relega-mcp`, Flight Recorder, and `relega-otel` without pulling OpenTelemetry into
    /// `relega-core`.
    pub fn set_traceparent(&self, traceparent: impl Into<String>) {
        let mut guard = self
            .materialize()
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.traceparent = Some(traceparent.into());
    }

    /// Read the W3C `traceparent` attached to this turn, if any.
    #[must_use]
    pub fn traceparent(&self) -> Option<String> {
        let slot = self.slot.get()?;
        let guard = slot.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.traceparent.clone()
    }

    /// Extract the 32-hex W3C `trace_id` segment from the attached `traceparent`, if valid.
    #[must_use]
    pub fn trace_id(&self) -> Option<String> {
        let tp = self.traceparent()?;
        extract_w3c_trace_id(&tp).map(str::to_owned)
    }

    /// Record that `callback_query_id` has been answered during this turn.
    pub fn mark_callback_answered(&self, callback_query_id: &str) {
        let mut guard = self
            .materialize()
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.answered_callback_id = Some(callback_query_id.to_owned());
    }

    /// Returns `true` if `callback_query_id` was already answered during this turn.
    #[must_use]
    pub fn is_callback_answered(&self, callback_query_id: &str) -> bool {
        let Some(slot) = self.slot.get() else {
            return false;
        };
        let guard = slot.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.answered_callback_id.as_deref() == Some(callback_query_id)
    }

    /// Atomically claim the single answer slot for `callback_query_id`.
    ///
    /// Returns `true` on the first call for this `callback_query_id` and `false` on any
    /// subsequent attempt during the same turn (preventing duplicate answers across
    /// handlers, dialogs, nested subdialogs, and automatic fallbacks).
    #[must_use]
    pub fn try_claim_callback_answer(&self, callback_query_id: &str) -> bool {
        let mut guard = self
            .materialize()
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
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
        let slot = self.materialize();
        let mut guard = slot.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.answered_callback_id.as_deref() == Some(callback_query_id) {
            return None;
        }
        guard.answered_callback_id = Some(callback_query_id.to_owned());
        drop(guard);
        Some(CallbackAnswerClaim {
            slot: Arc::clone(slot),
            callback_query_id: callback_query_id.to_owned(),
            committed: false,
        })
    }

    /// Temporarily bypass webhook-reply claiming so Bot API calls return real `message_id`s
    /// (for example during dialog window creation or text streaming).
    #[must_use]
    pub fn bypass_webhook_reply(&self) -> WebhookReplyBypassGuard {
        let slot = self.materialize();
        slot.webhook_reply_bypass_depth
            .fetch_add(1, Ordering::AcqRel);
        WebhookReplyBypassGuard {
            slot: Arc::clone(slot),
        }
    }

    /// Whether webhook-reply capture is currently bypassed for this turn.
    #[must_use]
    pub fn is_webhook_reply_bypassed(&self) -> bool {
        self.slot
            .get()
            .is_some_and(|slot| slot.webhook_reply_bypass_depth.load(Ordering::Acquire) > 0)
    }

    /// Insert a typed per-update value (last write wins for a given type `T`).
    pub fn insert<T: Send + Sync + 'static>(&self, value: T) {
        let type_id = TypeId::of::<T>();
        let mut guard = self
            .materialize()
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if type_id == TypeId::of::<RouteMatch>() {
            let boxed: Box<dyn Any + Send + Sync> = Box::new(value);
            if let Ok(rm) = boxed.downcast::<RouteMatch>() {
                guard.route_match = Some(*rm);
                return;
            }
            return;
        }
        let boxed: Box<dyn Any + Send + Sync> = Box::new(value);
        if let Some((_, slot)) = guard.extensions.iter_mut().find(|(id, _)| *id == type_id) {
            *slot = boxed;
        } else {
            guard.extensions.push((type_id, boxed));
        }
    }

    /// Clone a previously inserted typed per-update value.
    #[must_use]
    pub fn get<T: Clone + Send + Sync + 'static>(&self) -> Option<T> {
        let type_id = TypeId::of::<T>();
        if type_id == TypeId::of::<RouteMatch>() {
            let slot = self.slot.get()?;
            let guard = slot.inner.lock().unwrap_or_else(PoisonError::into_inner);
            return guard
                .route_match
                .as_ref()
                .and_then(|rm| (rm as &dyn Any).downcast_ref::<T>())
                .cloned();
        }
        if let Some(slot) = self.slot.get() {
            let guard = slot.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(found) = guard
                .extensions
                .iter()
                .find(|(id, _)| *id == type_id)
                .and_then(|(_, boxed)| boxed.downcast_ref::<T>())
                .cloned()
            {
                return Some(found);
            }
            if slot.seeded.get().is_some() || self.seeder.is_none() {
                return None;
            }
        }
        let slot = self.ensure_seeded()?;
        let guard = slot.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .extensions
            .iter()
            .find(|(id, _)| *id == type_id)
            .and_then(|(_, boxed)| boxed.downcast_ref::<T>())
            .cloned()
    }

    /// Remove and return a previously inserted typed per-update value.
    pub fn remove<T: Send + Sync + 'static>(&self) -> Option<T> {
        let slot = self.slot.get()?;
        let type_id = TypeId::of::<T>();
        let mut guard = slot.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if type_id == TypeId::of::<RouteMatch>() {
            let rm = guard.route_match.take()?;
            let boxed: Box<dyn Any + Send + Sync> = Box::new(rm);
            return boxed.downcast::<T>().ok().map(|v| *v);
        }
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

/// Extract the 32-character lowercase hex `trace_id` from a W3C `traceparent` string
/// (`"00-<32hex>-<16hex>-<2hex>"`).
#[must_use]
pub fn extract_w3c_trace_id(traceparent: &str) -> Option<&str> {
    let mut parts = traceparent.trim().split('-');
    let version = parts.next()?;
    let trace_id = parts.next()?;
    let span_id = parts.next()?;
    let flags = parts.next()?;
    if parts.next().is_some()
        || version.len() != 2
        || trace_id.len() != 32
        || span_id.len() != 16
        || flags.len() != 2
    {
        return None;
    }
    let valid_hex = |s: &str| s.bytes().all(|b| b.is_ascii_hexdigit());
    if valid_hex(version)
        && valid_hex(trace_id)
        && valid_hex(span_id)
        && valid_hex(flags)
        && !trace_id.bytes().all(|b| b == b'0')
    {
        Some(trace_id)
    } else {
        None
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

    #[test]
    fn lazy_scope_skips_allocation_until_mutated_or_cloned() {
        let scope = TurnScope::new();
        assert!(scope.slot.get().is_none());
        assert!(!scope.is_callback_answered("q1"));
        assert!(!scope.is_webhook_reply_bypassed());
        assert_eq!(scope.hop_depth(), 0);
        assert!(scope.route_match().is_none());
        assert!(scope.get::<u64>().is_none());
        // Still unallocated after all read queries!
        assert!(scope.slot.get().is_none());
    }

    #[test]
    fn lazy_seeder_skips_route_match_callbacks_and_existing_extensions() {
        use core::sync::atomic::{AtomicUsize, Ordering};

        #[derive(Clone, Debug, PartialEq, Eq)]
        struct PreExisting(u32);
        #[derive(Clone, Debug, PartialEq, Eq)]
        struct Seeded(u32);

        let seed_calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&seed_calls);

        let mut scope = TurnScope::with_route_tracking(true);
        scope.set_lazy_seeder(Arc::new(move |s: &TurnScope| {
            counter.fetch_add(1, Ordering::Relaxed);
            s.insert(Seeded(77));
        }));

        scope.set_route_match(RouteMatch {
            group_path: vec![String::from("g")],
            leaf: Some(String::from("leaf")),
            handler: "h",
        });
        assert!(scope.try_claim_callback_answer("cb1"));
        let _bypass = scope.bypass_webhook_reply();
        scope.set_hop_depth(2);
        scope.insert(PreExisting(9));
        assert_eq!(scope.get::<PreExisting>(), Some(PreExisting(9)));
        assert_eq!(
            seed_calls.load(Ordering::Relaxed),
            0,
            "route_match, callbacks, bypass, and existing extensions must not trigger seeder"
        );

        let cloned = scope.clone();
        assert_eq!(cloned.get::<Seeded>(), Some(Seeded(77)));
        assert_eq!(scope.get::<Seeded>(), Some(Seeded(77)));
        assert_eq!(
            seed_calls.load(Ordering::Relaxed),
            1,
            "seeder must run at most once across clones"
        );
    }
}
