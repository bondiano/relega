//! Turn-scoped Telegram callback answering helpers integrating [`relega_core::scope::TurnScope`]
//! with [`relega_telegram_client::reply`].
//!
//! Every helper claims the per-turn `answerCallbackQuery` slot in [`TurnScope`] before issuing
//! the API call, guaranteeing each callback query is answered at most once across handlers,
//! dialog windows, and automatic fallbacks.

use ::core::fmt;
use ::core::marker::PhantomData;
use alloc::string::String;

use relega_core::bot::{Change, Context, Plugin, Provides};
use relega_core::metadata::PluginMeta;
use relega_core::router::{FromContext, Middleware, Next, Res};
use relega_core::scope::TurnScope;
use relega_telegram_client::Execute;
use relega_telegram_client::middleware::{
    CallbackAnswerTracker, CallbackAnswerWatch, HasCallbackAnswerTracker,
};
use relega_telegram_client::reply::{answer_alert, answer_quietly, answer_toast};
use relega_telegram_client::requests::AnswerCallbackQuery;
use relega_telegram_types::model::Update;

use super::ctx::DefaultClient;

/// Answer `callback_query_id` with a toast notification, claiming the single per-turn answer slot
/// in `scope`.
///
/// Returns `Ok(false)` without issuing a duplicate API call if `callback_query_id` was already
/// claimed during this turn. If `answerCallbackQuery` fails or the future is dropped before
/// completing, the claim is released automatically so a retry or fallback can still answer.
pub async fn answer_toast_scoped<A>(
    api: &A,
    scope: &TurnScope,
    callback_query_id: &str,
    text: impl Into<String>,
) -> Result<bool, A::Error>
where
    A: Execute<AnswerCallbackQuery>,
{
    let Some(claim) = scope.try_claim_callback_answer_guard(callback_query_id) else {
        return Ok(false);
    };
    let ok = answer_toast(api, callback_query_id, text).await?;
    claim.commit();
    Ok(ok)
}

/// Answer `callback_query_id` with a modal alert, claiming the single per-turn answer slot
/// in `scope`.
///
/// Returns `Ok(false)` without issuing a duplicate API call if `callback_query_id` was already
/// claimed during this turn. If `answerCallbackQuery` fails or the future is dropped before
/// completing, the claim is released automatically.
pub async fn answer_alert_scoped<A>(
    api: &A,
    scope: &TurnScope,
    callback_query_id: &str,
    text: impl Into<String>,
) -> Result<bool, A::Error>
where
    A: Execute<AnswerCallbackQuery>,
{
    let Some(claim) = scope.try_claim_callback_answer_guard(callback_query_id) else {
        return Ok(false);
    };
    let ok = answer_alert(api, callback_query_id, text).await?;
    claim.commit();
    Ok(ok)
}

/// Answer `callback_query_id` quietly, claiming the single per-turn answer slot in `scope`.
///
/// Returns `Ok(false)` without issuing a duplicate API call if `callback_query_id` was already
/// claimed during this turn. If `answerCallbackQuery` fails or the future is dropped before
/// completing, the claim is released automatically.
pub async fn answer_quietly_scoped<A>(
    api: &A,
    scope: &TurnScope,
    callback_query_id: &str,
) -> Result<bool, A::Error>
where
    A: Execute<AnswerCallbackQuery>,
{
    let Some(claim) = scope.try_claim_callback_answer_guard(callback_query_id) else {
        return Ok(false);
    };
    let ok = answer_quietly(api, callback_query_id).await?;
    claim.commit();
    Ok(ok)
}

/// Answer `callback_query_id` quietly only if no manual toast, alert, or quiet answer already ran
/// during this turn (including inside dialog callbacks and nested subdialogs).
///
/// Returns `Ok(true)` if an automatic answer was sent, or `Ok(false)` if suppressed because
/// the query had already been claimed. If `answerCallbackQuery` fails or the future is dropped
/// before completing, the claim is released automatically.
pub async fn answer_callback_once<A>(
    api: &A,
    scope: &TurnScope,
    callback_query_id: &str,
) -> Result<bool, A::Error>
where
    A: Execute<AnswerCallbackQuery>,
{
    let Some(claim) = scope.try_claim_callback_answer_guard(callback_query_id) else {
        return Ok(false);
    };
    let _ = answer_quietly(api, callback_query_id).await?;
    claim.commit();
    Ok(true)
}

/// Policy controlling whether [`CallbackAnswerLayer`] auto-answers when the inner handler
/// returns `Err(e)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum AnswerOnError {
    /// Answer quietly even when the handler fails so Telegram stops the button spinner,
    /// while preserving and returning the original handler error.
    #[default]
    Answer,
    /// Skip automatic answering when the handler returns `Err(e)`.
    Skip,
}

/// Internal per-turn callback context extracted by [`CallbackAnswerLayer`].
#[doc(hidden)]
#[derive(Debug)]
pub struct CallbackTurn {
    callback_query_id: Option<String>,
    scope: TurnScope,
}

impl<S, D> FromContext<S, D, Update> for CallbackTurn {
    fn from_context(ctx: &Context<'_, S, D, Update>, update: &Update) -> Self {
        Self {
            callback_query_id: update.callback_query.as_deref().map(|q| q.id.clone()),
            scope: ctx.scope(),
        }
    }
}

/// Opt-in router [`Middleware`] that automatically answers unhandled `CallbackQuery`
/// spinners once a matched route finishes.
///
/// Works in hybrid mode:
/// 1. When configured with [`Self::with_tracker`], observes direct `AnswerCallbackQuery`
///    calls made through the tracked [`relega_telegram_client::Client`].
/// 2. Always checks [`TurnScope`] so calls made via [`answer_toast_scoped`],
///    [`answer_alert_scoped`], [`answer_quietly_scoped`], [`answer_callback_once`],
///    or dialog windows are never answered twice.
/// 3. Never auto-answers when a handler returns [`Change::Pass`] (letting downstream
///    plugins handle the callback).
/// 4. Preserves the handler's exact `Result<Change<S>, E>` even if fallback answering fails.
#[derive(Clone)]
pub struct CallbackAnswerLayer<A> {
    api: A,
    tracker: Option<CallbackAnswerTracker>,
    text: Option<String>,
    on_error: AnswerOnError,
}

impl<A> fmt::Debug for CallbackAnswerLayer<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallbackAnswerLayer")
            .field("has_tracker", &self.tracker.is_some())
            .field("has_text", &self.text.is_some())
            .field("on_error", &self.on_error)
            .finish_non_exhaustive()
    }
}

impl<A> CallbackAnswerLayer<A> {
    /// Create a [`CallbackAnswerLayer`] using `api` to send fallback answers.
    #[must_use]
    pub const fn new(api: A) -> Self {
        Self {
            api,
            tracker: None,
            text: None,
            on_error: AnswerOnError::Answer,
        }
    }

    /// Create a [`CallbackAnswerLayer`] using `api`, automatically adopting any built-in
    /// [`CallbackAnswerTracker`] attached to `api`.
    #[must_use]
    pub fn from_client(api: A) -> Self
    where
        A: HasCallbackAnswerTracker,
    {
        let tracker = api.callback_answer_tracker();
        Self {
            api,
            tracker,
            text: None,
            on_error: AnswerOnError::Answer,
        }
    }

    /// Attach a [`CallbackAnswerTracker`] installed on the bot's client so direct
    /// `api.execute(AnswerCallbackQuery::new(...))` calls also suppress auto-answering.
    #[must_use]
    pub fn with_tracker(mut self, tracker: CallbackAnswerTracker) -> Self {
        self.tracker = Some(tracker);
        self
    }

    /// Send a default toast message instead of a silent empty answer when auto-answering.
    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// Configure behavior when the inner handler returns `Err(e)`.
    #[must_use]
    pub const fn on_error(mut self, policy: AnswerOnError) -> Self {
        self.on_error = policy;
        self
    }
}

/// Build a [`CallbackAnswerLayer`] for `Router::layer(...)`, automatically picking up
/// any built-in [`CallbackAnswerTracker`] on `api`.
#[must_use]
pub fn callback_answer_layer<A: HasCallbackAnswerTracker>(api: A) -> CallbackAnswerLayer<A> {
    CallbackAnswerLayer::from_client(api)
}

/// Zero-argument router [`Middleware`] that automatically answers unhandled
/// `CallbackQuery` spinners using `Res<A>` from the bot's dependencies (`D: Provides<A>`).
///
/// Automatically reads any built-in [`CallbackAnswerTracker`] on `A` (enabled by default
/// on `telegram(...)` and test clients) and coordinates with [`TurnScope`] so explicit
/// `ctx.answer_toast(...)` or direct `api.execute(AnswerCallbackQuery::new(...))` calls
/// are never duplicated.
#[derive(Clone)]
pub struct AutoCallbackAnswer<A = DefaultClient> {
    text: Option<String>,
    on_error: AnswerOnError,
    _api: PhantomData<fn() -> A>,
}

impl<A> Default for AutoCallbackAnswer<A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A> fmt::Debug for AutoCallbackAnswer<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AutoCallbackAnswer")
            .field("has_text", &self.text.is_some())
            .field("on_error", &self.on_error)
            .finish_non_exhaustive()
    }
}

impl<A> AutoCallbackAnswer<A> {
    /// Create a zero-argument automatic callback-answer middleware layer.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            text: None,
            on_error: AnswerOnError::Answer,
            _api: PhantomData,
        }
    }

    /// Send a default toast message instead of a silent empty answer when auto-answering.
    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// Configure behavior when the inner handler returns `Err(e)`.
    #[must_use]
    pub const fn on_error(mut self, policy: AnswerOnError) -> Self {
        self.on_error = policy;
        self
    }
}

/// Build a zero-argument [`AutoCallbackAnswer`] middleware for the default client (`Telegram`).
#[must_use]
pub const fn auto_callback_answer() -> AutoCallbackAnswer<DefaultClient> {
    AutoCallbackAnswer::new()
}

/// Build a zero-argument [`AutoCallbackAnswer`] middleware for an explicit client type `A`.
#[must_use]
pub const fn auto_callback_answer_on<A>() -> AutoCallbackAnswer<A> {
    AutoCallbackAnswer::new()
}

async fn finish_callback_answer<A>(
    api: &A,
    turn: &CallbackTurn,
    watch: Option<CallbackAnswerWatch>,
    text: Option<&str>,
    should_answer: bool,
) where
    A: Execute<AnswerCallbackQuery>,
{
    let Some(callback_query_id) = &turn.callback_query_id else {
        return;
    };
    if !should_answer {
        return;
    }
    if watch.as_ref().is_some_and(CallbackAnswerWatch::is_answered) {
        turn.scope.mark_callback_answered(callback_query_id);
        return;
    }
    if let Some(toast) = text {
        let _ = answer_toast_scoped(api, &turn.scope, callback_query_id, toast).await;
    } else {
        let _ = answer_callback_once(api, &turn.scope, callback_query_id).await;
    }
}

fn should_auto_answer<S, E>(outcome: &Result<Change<S>, E>, on_error: AnswerOnError) -> bool {
    match outcome {
        Ok(Change::Pass) => false,
        Ok(_) => true,
        Err(_) => on_error == AnswerOnError::Answer,
    }
}

impl<S, E, D, A> Middleware<S, E, D, Update> for AutoCallbackAnswer<A>
where
    S: Send,
    E: Send,
    D: Provides<A>,
    A: Execute<AnswerCallbackQuery> + HasCallbackAnswerTracker + Clone + Send + Sync,
{
    type Extracted = (CallbackTurn, Res<A>);

    async fn call<N: Next<S, E>>(
        &self,
        (turn, Res(api)): (CallbackTurn, Res<A>),
        next: N,
    ) -> Result<Change<S>, E> {
        let Some(callback_query_id) = turn.callback_query_id.clone() else {
            return next.run().await;
        };
        let watch = api
            .callback_answer_tracker()
            .map(|tracker| tracker.watch(callback_query_id));
        let outcome = next.run().await;
        let should_answer = should_auto_answer(&outcome, self.on_error);
        finish_callback_answer(&api, &turn, watch, self.text.as_deref(), should_answer).await;
        outcome
    }
}

/// Plugin wrapper that automatically answers handled `callback_query` updates after the inner
/// plugin finishes, using `D: Provides<A>` and any built-in [`CallbackAnswerTracker`] on `A`.
pub struct AutoCallbackAnswerPlugin<P, A = DefaultClient> {
    inner: P,
    text: Option<String>,
    on_error: AnswerOnError,
    _api: PhantomData<fn() -> A>,
}

impl<P: fmt::Debug, A> fmt::Debug for AutoCallbackAnswerPlugin<P, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AutoCallbackAnswerPlugin")
            .field("inner", &self.inner)
            .field("has_text", &self.text.is_some())
            .field("on_error", &self.on_error)
            .finish()
    }
}

impl<P, A> AutoCallbackAnswerPlugin<P, A> {
    /// Wrap `inner` with automatic callback answering.
    #[must_use]
    pub const fn new(inner: P) -> Self {
        Self {
            inner,
            text: None,
            on_error: AnswerOnError::Answer,
            _api: PhantomData,
        }
    }

    /// Send a default toast message instead of a silent answer when auto-answering.
    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// Configure behavior when the inner plugin returns `Err(e)`.
    #[must_use]
    pub const fn on_error(mut self, policy: AnswerOnError) -> Self {
        self.on_error = policy;
        self
    }
}

impl<S, E, D, P, A> Plugin<S, E, D, Update> for AutoCallbackAnswerPlugin<P, A>
where
    S: Send + Sync,
    E: Send,
    D: Provides<A> + Sync,
    P: Plugin<S, E, D, Update>,
    A: Execute<AnswerCallbackQuery> + HasCallbackAnswerTracker + Clone + Send + Sync,
{
    async fn handle(&self, ctx: Context<'_, S, D, Update>) -> Result<Change<S>, E> {
        let turn = CallbackTurn::from_context(&ctx, ctx.update);
        let Some(callback_query_id) = turn.callback_query_id.clone() else {
            return self.inner.handle(ctx).await;
        };
        let api = ctx.deps.provide().clone();
        let watch = api
            .callback_answer_tracker()
            .map(|tracker| tracker.watch(callback_query_id));
        let outcome = self.inner.handle(ctx).await;
        let should_answer = should_auto_answer(&outcome, self.on_error);
        finish_callback_answer(&api, &turn, watch, self.text.as_deref(), should_answer).await;
        outcome
    }

    fn metadata(&self) -> PluginMeta {
        self.inner.metadata()
    }
}

impl<S, E, D, A> Middleware<S, E, D, Update> for CallbackAnswerLayer<A>
where
    S: Send,
    E: Send,
    A: Execute<AnswerCallbackQuery> + Send + Sync,
{
    type Extracted = CallbackTurn;

    async fn call<N: Next<S, E>>(&self, turn: CallbackTurn, next: N) -> Result<Change<S>, E> {
        let Some(callback_query_id) = turn.callback_query_id else {
            return next.run().await;
        };
        let watch = self
            .tracker
            .as_ref()
            .map(|tracker| tracker.watch(callback_query_id.clone()));

        let outcome = next.run().await;
        let should_answer = match &outcome {
            Ok(Change::Pass) => false,
            Ok(_) => true,
            Err(_) => self.on_error == AnswerOnError::Answer,
        };
        if !should_answer {
            return outcome;
        }
        if watch.as_ref().is_some_and(CallbackAnswerWatch::is_answered) {
            turn.scope.mark_callback_answered(&callback_query_id);
            return outcome;
        }
        if let Some(text) = &self.text {
            let _ =
                answer_toast_scoped(&self.api, &turn.scope, &callback_query_id, text.clone()).await;
        } else {
            let _ = answer_callback_once(&self.api, &turn.scope, &callback_query_id).await;
        }
        outcome
    }
}
