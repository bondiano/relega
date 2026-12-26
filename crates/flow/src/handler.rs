//! Reusable built-in step handlers for text prompts, validation with retry hints,
//! callbacks, and auto-continuing messages (`AC-D2.2`).

use std::sync::Arc;

use crate::engine::{FlowFuture, StepDecision};
use crate::instance::{FlowInstance, WaitInput, WaitKind};
use crate::step::StepId;

type PromptFn<D, Ctx, E> = Arc<
    dyn for<'a> Fn(&'a Ctx, &'a FlowInstance<D>) -> FlowFuture<'a, Result<(), E>> + Send + Sync,
>;

type HintFn<D, Ctx, E> = Arc<
    dyn for<'a> Fn(&'a Ctx, &'a FlowInstance<D>, &'a str, u32) -> FlowFuture<'a, Result<(), E>>
        + Send
        + Sync,
>;

type FilterFn = Arc<dyn Fn(&str) -> bool + Send + Sync>;
type ValidateFn<Parsed> = Arc<dyn Fn(&str) -> Result<Parsed, String> + Send + Sync>;
type ApplyFn<D, Parsed> = Arc<dyn Fn(&mut D, Parsed) + Send + Sync>;
/// Boxed future returned by reusable step handlers.
pub type StepFuture<'a, Step, D, Out, E> = FlowFuture<'a, Result<StepDecision<Step, D, Out>, E>>;

/// Builder for a validated text-input flow step supporting prompt, filter,
/// validator, attempt counter, retry hint, max attempts, and per-wait timeout (`AC-D2.2`).
#[must_use]
pub struct TextStep<Step, D, Ctx, E, Parsed = String> {
    prompt: PromptFn<D, Ctx, E>,
    filter: Option<FilterFn>,
    validate: ValidateFn<Parsed>,
    hint: Option<HintFn<D, Ctx, E>>,
    apply: ApplyFn<D, Parsed>,
    next_step: Step,
    max_attempts: Option<(u32, String)>,
    timeout_ms: Option<u64>,
}

impl<Step, D, Ctx, E> TextStep<Step, D, Ctx, E, String>
where
    Step: StepId,
    D: Send + Sync + 'static,
    Ctx: Sync + 'static,
    E: Send + 'static,
{
    /// Create a plain text prompt step that trims nothing and writes directly into `D`.
    pub fn new<P, A>(prompt: P, apply: A, next_step: Step) -> Self
    where
        P: for<'a> Fn(&'a Ctx, &'a FlowInstance<D>) -> FlowFuture<'a, Result<(), E>>
            + Send
            + Sync
            + 'static,
        A: Fn(&mut D, String) + Send + Sync + 'static,
    {
        Self {
            prompt: Arc::new(prompt),
            filter: None,
            validate: Arc::new(|raw| Ok(raw.to_owned())),
            hint: None,
            apply: Arc::new(apply),
            next_step,
            max_attempts: None,
            timeout_ms: None,
        }
    }
}

impl<Step, D, Ctx, E, Parsed> TextStep<Step, D, Ctx, E, Parsed>
where
    Step: StepId,
    D: Send + Sync + 'static,
    Ctx: Sync + 'static,
    E: Send + 'static,
    Parsed: Send + 'static,
{
    /// Create a validated text step converting raw input into `Parsed` or returning a hint string.
    pub fn validated<P, V, A>(prompt: P, validate: V, apply: A, next_step: Step) -> Self
    where
        P: for<'a> Fn(&'a Ctx, &'a FlowInstance<D>) -> FlowFuture<'a, Result<(), E>>
            + Send
            + Sync
            + 'static,
        V: Fn(&str) -> Result<Parsed, String> + Send + Sync + 'static,
        A: Fn(&mut D, Parsed) + Send + Sync + 'static,
    {
        Self {
            prompt: Arc::new(prompt),
            filter: None,
            validate: Arc::new(validate),
            hint: None,
            apply: Arc::new(apply),
            next_step,
            max_attempts: None,
            timeout_ms: None,
        }
    }

    /// Reject inputs failing `filter` before running the validator (keeps waiting on step).
    pub fn filter<F>(mut self, filter: F) -> Self
    where
        F: Fn(&str) -> bool + Send + Sync + 'static,
    {
        self.filter = Some(Arc::new(filter));
        self
    }

    /// Callback invoked with `(ctx, instance, hint_message, attempt_count)` on validation failure.
    pub fn on_hint<H>(mut self, hint: H) -> Self
    where
        H: for<'a> Fn(&'a Ctx, &'a FlowInstance<D>, &'a str, u32) -> FlowFuture<'a, Result<(), E>>
            + Send
            + Sync
            + 'static,
    {
        self.hint = Some(Arc::new(hint));
        self
    }

    /// Cancel the flow with `cancel_message` once failed validation attempts reach `limit`.
    pub fn max_attempts(mut self, limit: u32, cancel_message: impl Into<String>) -> Self {
        self.max_attempts = Some((limit.max(1), cancel_message.into()));
        self
    }

    /// Configure a per-wait timeout in milliseconds.
    pub const fn timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = Some(timeout_ms);
        self
    }

    /// Convert this builder into a handler closure suitable for [`crate::FlowBuilder::step`].
    pub fn build<Out: Send + 'static>(
        self,
    ) -> impl for<'a> Fn(&'a Ctx, FlowInstance<D>) -> StepFuture<'a, Step, D, Out, E>
    + Send
    + Sync
    + 'static {
        let prompt = self.prompt;
        let filter = self.filter;
        let validate = self.validate;
        let hint = self.hint;
        let apply = self.apply;
        let next_step = self.next_step;
        let max_attempts = self.max_attempts;
        let timeout_ms = self.timeout_ms;

        move |ctx: &Ctx, mut instance: FlowInstance<D>| {
            let prompt = Arc::clone(&prompt);
            let filter = filter.clone();
            let validate = Arc::clone(&validate);
            let hint = hint.clone();
            let apply = Arc::clone(&apply);
            let next_step = next_step.clone();
            let max_attempts = max_attempts.clone();

            Box::pin(async move {
                match instance.scratch.input.clone() {
                    WaitInput::Pending => {
                        (prompt)(ctx, &instance).await?;
                        Ok(park_wait(instance, WaitKind::Text, timeout_ms))
                    }
                    WaitInput::Text(raw) => {
                        if let Some(check) = &filter
                            && !check(&raw)
                        {
                            let attempts = instance
                                .scratch
                                .record_attempt(Some("input rejected by filter".into()));
                            if let Some((limit, cancel_msg)) = max_attempts
                                && attempts >= limit
                            {
                                return Ok(StepDecision::cancel_with_message(instance, cancel_msg));
                            }
                            if let Some(hint_fn) = &hint {
                                (hint_fn)(ctx, &instance, "input rejected by filter", attempts)
                                    .await?;
                            }
                            return Ok(park_wait(instance, WaitKind::Text, timeout_ms));
                        }
                        match (validate)(&raw) {
                            Ok(parsed) => {
                                (apply)(&mut instance.data, parsed);
                                Ok(StepDecision::next(instance, next_step.clone()))
                            }
                            Err(reason) => {
                                let attempts =
                                    instance.scratch.record_attempt(Some(reason.clone()));
                                if let Some((limit, cancel_msg)) = max_attempts
                                    && attempts >= limit
                                {
                                    return Ok(StepDecision::cancel_with_message(
                                        instance, cancel_msg,
                                    ));
                                }
                                if let Some(hint_fn) = &hint {
                                    (hint_fn)(ctx, &instance, &reason, attempts).await?;
                                }
                                Ok(park_wait(instance, WaitKind::Text, timeout_ms))
                            }
                        }
                    }
                    _ => Ok(park_wait(instance, WaitKind::Text, timeout_ms)),
                }
            }) as FlowFuture<'_, Result<StepDecision<Step, D, Out>, E>>
        }
    }
}

/// Build an auto-continuing message step that runs `send_message` and immediately
/// advances to `next_step` without waiting (`AC-D2.2`).
pub fn message_step<Step, D, Ctx, E, Out, F>(
    send_message: F,
    next_step: Step,
) -> impl for<'a> Fn(&'a Ctx, FlowInstance<D>) -> StepFuture<'a, Step, D, Out, E> + Send + Sync + 'static
where
    Step: StepId,
    D: Send + Sync + 'static,
    Ctx: Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
    F: for<'a> Fn(&'a Ctx, &'a FlowInstance<D>) -> FlowFuture<'a, Result<(), E>>
        + Send
        + Sync
        + 'static,
{
    let send = Arc::new(send_message);
    move |ctx: &Ctx, instance: FlowInstance<D>| {
        let send = Arc::clone(&send);
        let next_step = next_step.clone();
        Box::pin(async move {
            (send)(ctx, &instance).await?;
            Ok(StepDecision::next(instance, next_step))
        }) as FlowFuture<'_, Result<StepDecision<Step, D, Out>, E>>
    }
}

/// Build a callback-button step waiting exclusively for [`WaitKind::Callback`] (`AC-D2.2`).
pub fn callback_step<Step, D, Ctx, E, Out, P, Handle>(
    prefix: Option<String>,
    timeout_ms: Option<u64>,
    prompt: P,
    on_callback: Handle,
) -> impl for<'a> Fn(&'a Ctx, FlowInstance<D>) -> StepFuture<'a, Step, D, Out, E> + Send + Sync + 'static
where
    Step: StepId,
    D: Send + Sync + 'static,
    Ctx: Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
    P: for<'a> Fn(&'a Ctx, &'a FlowInstance<D>) -> FlowFuture<'a, Result<(), E>>
        + Send
        + Sync
        + 'static,
    Handle: for<'a> Fn(
            &'a Ctx,
            FlowInstance<D>,
            String,
            String,
        ) -> FlowFuture<'a, Result<StepDecision<Step, D, Out>, E>>
        + Send
        + Sync
        + 'static,
{
    let prompt = Arc::new(prompt);
    let on_callback = Arc::new(on_callback);
    let kind = WaitKind::Callback { prefix };
    move |ctx: &Ctx, instance: FlowInstance<D>| {
        let prompt = Arc::clone(&prompt);
        let on_callback = Arc::clone(&on_callback);
        let kind = kind.clone();
        Box::pin(async move {
            match instance.scratch.input.clone() {
                WaitInput::Pending => {
                    (prompt)(ctx, &instance).await?;
                    Ok(park_wait(instance, kind, timeout_ms))
                }
                WaitInput::Callback { id, data } => (on_callback)(ctx, instance, id, data).await,
                _ => Ok(park_wait(instance, kind, timeout_ms)),
            }
        }) as FlowFuture<'_, Result<StepDecision<Step, D, Out>, E>>
    }
}

const fn park_wait<Step, D, Out>(
    instance: FlowInstance<D>,
    kind: WaitKind,
    timeout_ms: Option<u64>,
) -> StepDecision<Step, D, Out> {
    match timeout_ms {
        Some(ms) => StepDecision::wait_with_timeout(instance, kind, ms),
        None => StepDecision::wait(instance, kind),
    }
}
