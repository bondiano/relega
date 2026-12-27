//! Cached `getChatMember` role lookups keyed by `(bot_id, chat_id, user_id)` and router group guards (`P3`: `AC-P3.4`).

use std::future::Future;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_client::Execute;
use relega_client::requests::GetChatMember;
use relega_core::bot::Change;
use relega_core::middleware::{MillisClock, MonotonicClock};
use relega_core::roles::{Role, RoleCache, RoleCacheKey, RoleFreshness};
use relega_core::router::{Access, Middleware, Next};

pub use relega_core::roles::RoleTarget;

/// Verified chat role proof issued by [`RoleChecker::check_access`] for `Router::authorize` (`AC-P3.4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleGrant {
    /// Chat where the role was verified.
    pub chat_id: i64,
    /// User whose role was verified.
    pub user_id: i64,
    /// Actual role returned by Telegram `getChatMember` (guaranteed to satisfy `required`).
    pub role: Role,
}

/// Reason a role check or group guard denied access (`AC-P3.4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleDenied {
    /// Chat ID when present on the incoming update.
    pub chat_id: Option<i64>,
    /// User ID when present on the incoming update.
    pub user_id: Option<i64>,
    /// Actual role returned by Telegram, or `None` when the update had no `(chat, user)` pair.
    pub actual: Option<Role>,
    /// Minimum required role.
    pub required: Role,
}

/// Async role checker over `Execute<GetChatMember>` backed by a shared TTL [`RoleCache`] (`AC-P3.4`).
///
/// - Keys entries by `(bot_id, chat_id, user_id)`.
/// - `TTL == Duration::ZERO` disables caching completely.
/// - Telegram errors are **never** cached as roles and **never** grant access.
/// - Concurrent `invalidate()` / `role_fresh()` calls fence older in-flight responses so a
///   stale `getChatMember` reply cannot overwrite a fresher demotion.
/// - Irreversible actions can pass [`RoleFreshness::Fresh`] (or call [`Self::role_fresh`] /
///   [`Self::has_role_fresh`]) to bypass the cache and force a live `getChatMember` check.
#[derive(Clone, Debug)]
pub struct RoleChecker<A, C = MonotonicClock> {
    bot_id: i64,
    api: A,
    clock: C,
    cache: Arc<Mutex<RoleCache>>,
}

impl<A> RoleChecker<A, MonotonicClock> {
    /// Create a role checker for `bot_id` using `api` and a monotonic clock with cache `ttl`.
    /// Passing `Duration::ZERO` disables caching (`AC-P3.4`).
    #[must_use]
    pub fn new(bot_id: i64, api: A, ttl: Duration) -> Self {
        Self::with_clock(bot_id, api, ttl, MonotonicClock::new())
    }
}

impl<A, C> RoleChecker<A, C> {
    /// Create a role checker with an explicit [`MillisClock`] (ideal for frozen/manual clock tests).
    #[must_use]
    pub fn with_clock(bot_id: i64, api: A, ttl: Duration, clock: C) -> Self {
        Self {
            bot_id,
            api,
            clock,
            cache: Arc::new(Mutex::new(RoleCache::new(ttl))),
        }
    }

    /// Share an existing cache across multiple checkers or bots (entries stay isolated by `bot_id`).
    #[must_use]
    pub const fn with_shared_cache(
        bot_id: i64,
        api: A,
        clock: C,
        cache: Arc<Mutex<RoleCache>>,
    ) -> Self {
        Self {
            bot_id,
            api,
            clock,
            cache,
        }
    }

    /// Borrow the underlying shared cache handle.
    #[must_use]
    pub const fn cache(&self) -> &Arc<Mutex<RoleCache>> {
        &self.cache
    }

    /// Invalidate the cached role for `(self.bot_id, chat_id, user_id)` and fence in-flight lookups.
    pub fn invalidate(&self, chat_id: i64, user_id: i64) -> bool {
        let key = RoleCacheKey::new(self.bot_id, chat_id, user_id);
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .invalidate(key)
    }

    /// Build a [`RoleGuardLayer`] (`Middleware`) guarding a `Router` group with `getChatMember` (`AC-P3.4`).
    pub fn guard_layer<S, E, F, Fut>(
        &self,
        required: Role,
        freshness: RoleFreshness,
        on_denied: F,
    ) -> RoleGuardLayer<A, C, F>
    where
        A: Clone,
        C: Clone,
        F: Fn(RoleDenied) -> Fut + Send + Sync + Clone,
        Fut: Future<Output = Result<Change<S>, E>> + Send,
    {
        RoleGuardLayer {
            checker: self.clone(),
            required,
            freshness,
            on_denied,
        }
    }
}

impl<A, C> RoleChecker<A, C>
where
    A: Execute<GetChatMember>,
    C: MillisClock,
{
    /// Resolve the member's [`Role`] using `freshness` (`Cached` or `Fresh`).
    ///
    /// Telegram errors propagate immediately as `Err(A::Error)` and are never cached (`AC-P3.4`).
    /// In-flight lookups are fenced against concurrent `invalidate()` and `Fresh` updates.
    pub async fn role(
        &self,
        chat_id: i64,
        user_id: i64,
        freshness: RoleFreshness,
    ) -> Result<Role, A::Error> {
        let key = RoleCacheKey::new(self.bot_id, chat_id, user_id);
        let (fetched_at, token) = {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            let now = self.clock.now_ms();
            if freshness == RoleFreshness::Cached
                && let Some(cached) = cache.get(key, now)
            {
                return Ok(cached);
            }
            (now, cache.begin_lookup(key))
        };

        let member = self
            .api
            .execute(GetChatMember::new(chat_id, user_id))
            .await?;
        let role = Role::from_chat_member(&member);
        let post_now = self.clock.now_ms();
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        match freshness {
            RoleFreshness::Cached => {
                let _ = cache.insert_if_current(key, role, fetched_at, post_now, token);
            }
            RoleFreshness::Fresh => {
                let _ = cache.insert_fresh(key, role, fetched_at, post_now);
            }
        }
        Ok(role)
    }

    /// Resolve a cached role (falling back to `getChatMember` on miss or `TTL == 0`).
    pub async fn role_cached(&self, chat_id: i64, user_id: i64) -> Result<Role, A::Error> {
        self.role(chat_id, user_id, RoleFreshness::Cached).await
    }

    /// Always query Telegram `getChatMember` directly, bypassing any cached entry (`AC-P3.4`).
    pub async fn role_fresh(&self, chat_id: i64, user_id: i64) -> Result<Role, A::Error> {
        self.role(chat_id, user_id, RoleFreshness::Fresh).await
    }

    /// Check whether `(chat_id, user_id)` satisfies `required` (`Owner` satisfies `Admin`, reverse false).
    pub async fn has_role(
        &self,
        chat_id: i64,
        user_id: i64,
        required: Role,
        freshness: RoleFreshness,
    ) -> Result<bool, A::Error> {
        let actual = self.role(chat_id, user_id, freshness).await?;
        Ok(actual.satisfies(required))
    }

    /// Check `required` role using cache when enabled.
    pub async fn has_role_cached(
        &self,
        chat_id: i64,
        user_id: i64,
        required: Role,
    ) -> Result<bool, A::Error> {
        self.has_role(chat_id, user_id, required, RoleFreshness::Cached)
            .await
    }

    /// Check `required` role with a guaranteed fresh `getChatMember` lookup (for irreversible actions).
    pub async fn has_role_fresh(
        &self,
        chat_id: i64,
        user_id: i64,
        required: Role,
    ) -> Result<bool, A::Error> {
        self.has_role(chat_id, user_id, required, RoleFreshness::Fresh)
            .await
    }

    /// Evaluate an authorization check for `Router::authorize`, returning [`Access<RoleGrant, RoleDenied>`] (`AC-P3.4`).
    ///
    /// Missing `(chat, user)` targets are denied with zero network calls; Telegram errors propagate as `Err`.
    pub async fn check_access(
        &self,
        target: Option<RoleTarget>,
        required: Role,
        freshness: RoleFreshness,
    ) -> Result<Access<RoleGrant, RoleDenied>, A::Error> {
        let Some(RoleTarget { chat_id, user_id }) = target else {
            return Ok(Access::Deny(RoleDenied {
                chat_id: None,
                user_id: None,
                actual: None,
                required,
            }));
        };
        let actual = self.role(chat_id, user_id, freshness).await?;
        if actual.satisfies(required) {
            Ok(Access::Allow(RoleGrant {
                chat_id,
                user_id,
                role: actual,
            }))
        } else {
            Ok(Access::Deny(RoleDenied {
                chat_id: Some(chat_id),
                user_id: Some(user_id),
                actual: Some(actual),
                required,
            }))
        }
    }
}

/// Router [`Middleware`] group guard enforcing a minimum Telegram chat [`Role`] via `getChatMember` (`AC-P3.4`).
///
/// Propagates Telegram API errors as `Err(E)` (never granting access on failure) and runs
/// `on_denied` without calling the inner route when the user lacks `required`.
#[derive(Clone)]
pub struct RoleGuardLayer<A, C, F> {
    checker: RoleChecker<A, C>,
    required: Role,
    freshness: RoleFreshness,
    on_denied: F,
}

impl<S, E, D, A, C, F, Fut> Middleware<S, E, D> for RoleGuardLayer<A, C, F>
where
    S: Send,
    E: Send + From<A::Error>,
    A: Execute<GetChatMember> + Send + Sync,
    A::Error: Send,
    C: MillisClock,
    F: Fn(RoleDenied) -> Fut + Send + Sync,
    Fut: Future<Output = Result<Change<S>, E>> + Send,
{
    type Extracted = Option<RoleTarget>;

    async fn call<N: Next<S, E>>(
        &self,
        target: Option<RoleTarget>,
        next: N,
    ) -> Result<Change<S>, E> {
        match self
            .checker
            .check_access(target, self.required, self.freshness)
            .await
            .map_err(E::from)?
        {
            Access::Allow(_) => next.run().await,
            Access::Deny(denied) => (self.on_denied)(denied).await,
        }
    }
}

/// Convenience builder for [`RoleGuardLayer`] that also allows passing an explicit error type (`AC-P3.4`).
pub fn role_guard<S, E, A, C, F, Fut>(
    checker: RoleChecker<A, C>,
    required: Role,
    freshness: RoleFreshness,
    on_denied: F,
) -> RoleGuardLayer<A, C, F>
where
    S: Send,
    E: Send,
    F: Fn(RoleDenied) -> Fut + Send + Sync + Clone,
    Fut: Future<Output = Result<Change<S>, E>> + Send,
{
    let _ = PhantomData::<(S, E)>;
    RoleGuardLayer {
        checker,
        required,
        freshness,
        on_denied,
    }
}
