//! Multi-flow registry, re-entry policies, conflict resolution, background refresh,
//! and Telegram [`relega_core::bot::Plugin`] integration (`D3`: `AC-D3.1`–`AC-D3.4`).

use std::collections::BTreeMap;
#[cfg(feature = "telegram")]
use std::future::Future;
#[cfg(feature = "telegram")]
use std::marker::PhantomData;
use std::sync::Arc;

#[cfg(feature = "telegram")]
use relega_core::bot::{Change, Context, Plugin};
#[cfg(feature = "telegram")]
use relega_core::scope::TurnScope;
#[cfg(feature = "telegram")]
use relega_core::update::UpdateView;
use relega_core::wait::PersistentStepGuard;
#[cfg(feature = "telegram")]
use relega_core::wait::WaitHandle;
use relega_storage::{Clock, CodecError, SessionCodec};
#[cfg(feature = "telegram")]
use relega_types::model::Update;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::engine::{
    Flow, FlowEngine, FlowError, FlowFuture, FlowOutcome, FlowTarget, StepGuardFactory,
};
#[cfg(feature = "telegram")]
use crate::instance::canonical_session_key;
use crate::instance::{EnvelopeHeader, FlowCodecError, WaitInput};
use crate::step::StepId;
use crate::store::{FlowStore, SaveOutcome};

/// Policy governing what happens when a flow is started while an instance for the
/// same `(bot_key, session_key, flow_name)` is already active (`AC-D3.1`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReentryPolicy {
    /// Keep the active instance and re-run its current step with `Pending` (Telega default).
    #[default]
    ResumeExisting,
    /// Cancel the existing instance (running cancel/exit hooks) and start a fresh instance.
    RestartFresh,
    /// Leave the active instance untouched and return [`FlowError::AlreadyActive`].
    RejectIfActive,
}

/// Trigger predicate used by [`FlowRegistry`] to auto-start a registered flow (`AC-D3.1`).
pub enum FlowTrigger {
    /// Start on slash command `/name` (leading `/` is stripped automatically).
    Command(String),
    /// Start whenever `matcher(&input)` returns `true`.
    Matcher(Arc<dyn Fn(&WaitInput) -> bool + Send + Sync>),
    /// Never triggered automatically; started explicitly via [`FlowRegistry::call_flow`].
    CallableOnly,
}

impl FlowTrigger {
    /// Command trigger matching `/name` (case-insensitive command name).
    pub fn command(name: impl Into<String>) -> Self {
        Self::Command(name.into().trim_start_matches('/').to_ascii_lowercase())
    }

    /// Command trigger matching any of the supplied command names or aliases
    /// (case-insensitive, leading `/` stripped).
    pub fn commands<I, S>(names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut normalized: Vec<String> = names
            .into_iter()
            .map(|name| name.into().trim_start_matches('/').to_ascii_lowercase())
            .filter(|name| !name.is_empty())
            .collect();
        match normalized.len() {
            0 => Self::CallableOnly,
            1 => Self::Command(normalized.pop().unwrap_or_default()),
            _ => Self::matcher(move |input| {
                matches!(
                    input,
                    WaitInput::Command { name, .. }
                        if normalized.iter().any(|expected| name.eq_ignore_ascii_case(expected))
                )
            }),
        }
    }

    /// Custom matcher trigger matching any incoming [`WaitInput`].
    pub fn matcher<F>(f: F) -> Self
    where
        F: Fn(&WaitInput) -> bool + Send + Sync + 'static,
    {
        Self::Matcher(Arc::new(f))
    }

    fn matches(&self, input: &WaitInput) -> bool {
        match self {
            Self::Command(expected) => matches!(
                input,
                WaitInput::Command { name, .. } if name.eq_ignore_ascii_case(expected)
            ),
            Self::Matcher(pred) => pred(input),
            Self::CallableOnly => false,
        }
    }
}

/// Callback filter predicate narrowing which callback payloads a flow accepts (`AC-D3.2`).
pub type CallbackFilterFn = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Fallback handler invoked when a callback matches no active waiting flow (for example
/// buttons belonging to an already-finished dialog, `AC-D3.2`, `AC-D4.4`).
pub type OrphanCallbackHandlerFn<Ctx, E> =
    Arc<dyn for<'a> Fn(&'a Ctx, &'a str, &'a str) -> FlowFuture<'a, Result<(), E>> + Send + Sync>;

/// Callback extracting a per-step [`PersistentStepGuard`] from `Ctx` (`AC-D3.4`).
pub type StepGuardFn<Ctx> = Arc<dyn Fn(&Ctx) -> PersistentStepGuard + Send + Sync>;

/// Observable outcome of [`FlowRegistry::dispatch_input`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DispatchOutcome {
    /// One registered flow consumed the update (started or resumed).
    Consumed {
        /// Flow name that consumed the update.
        flow_name: String,
    },
    /// A registered cancel command cancelled one or more active user flows.
    Cancelled {
        /// Number of active flows cancelled.
        count: usize,
    },
    /// No active flow claimed the callback, and an orphan callback handler handled it.
    OrphanCallbackHandled,
    /// No trigger, waiting flow, or orphan handler matched; event passes onward (`AC-D3.3`).
    Ignored,
}

enum ErasedOutcome {
    Consumed,
    TimedOut,
    Ignored,
}

trait ErasedRegisteredFlow<Store, Clk, Ctx, E>: Send + Sync {
    fn flow_name(&self) -> &str;
    fn data_version(&self) -> u32;
    fn validate_data_value(&self, version: u32, raw: Value) -> Result<(), FlowCodecError>;
    fn start<'a>(
        &'a self,
        engine: &'a FlowEngine<Store, Clk>,
        ctx: &'a Ctx,
        target: FlowTarget<'a>,
        initial_override: Option<Value>,
        must_be_absent: bool,
        step_guard: Option<&'a StepGuardFactory<'a>>,
    ) -> FlowFuture<'a, Result<ErasedOutcome, FlowError<E>>>;
    fn refresh<'a>(
        &'a self,
        engine: &'a FlowEngine<Store, Clk>,
        ctx: &'a Ctx,
        target: FlowTarget<'a>,
        step_guard: Option<&'a StepGuardFactory<'a>>,
    ) -> FlowFuture<'a, Result<bool, FlowError<E>>>;
    fn resume<'a>(
        &'a self,
        engine: &'a FlowEngine<Store, Clk>,
        ctx: &'a Ctx,
        target: FlowTarget<'a>,
        delivery_id: String,
        input: WaitInput,
        step_guard: Option<&'a StepGuardFactory<'a>>,
    ) -> FlowFuture<'a, Result<ErasedOutcome, FlowError<E>>>;
    fn cancel<'a>(
        &'a self,
        engine: &'a FlowEngine<Store, Clk>,
        ctx: &'a Ctx,
        target: FlowTarget<'a>,
        reply: Option<String>,
    ) -> FlowFuture<'a, Result<bool, FlowError<E>>>;
    fn expire_if_expired<'a>(
        &'a self,
        engine: &'a FlowEngine<Store, Clk>,
        ctx: &'a Ctx,
        target: FlowTarget<'a>,
    ) -> FlowFuture<'a, Result<bool, FlowError<E>>>;
}

struct TypedFlowAdapter<Step, D, Ctx, E, Out, C, InitFn> {
    flow: Arc<Flow<Step, D, Ctx, E, Out, C>>,
    initial_data: InitFn,
}

impl<Store, Clk, Step, D, Ctx, E, Out, C, InitFn> ErasedRegisteredFlow<Store, Clk, Ctx, E>
    for TypedFlowAdapter<Step, D, Ctx, E, Out, C, InitFn>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    Step: StepId,
    D: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
    C: SessionCodec<D> + 'static,
    InitFn: Fn(&Ctx) -> D + Send + Sync + 'static,
{
    fn flow_name(&self) -> &str {
        self.flow.name()
    }

    fn data_version(&self) -> u32 {
        C::CURRENT_VERSION
    }

    fn validate_data_value(&self, version: u32, raw: Value) -> Result<(), FlowCodecError> {
        let _ = self
            .flow
            .codec()
            .decode_version(version, raw)
            .map_err(FlowCodecError::DataCodec)?;
        Ok(())
    }

    fn start<'a>(
        &'a self,
        engine: &'a FlowEngine<Store, Clk>,
        ctx: &'a Ctx,
        target: FlowTarget<'a>,
        initial_override: Option<Value>,
        must_be_absent: bool,
        step_guard: Option<&'a StepGuardFactory<'a>>,
    ) -> FlowFuture<'a, Result<ErasedOutcome, FlowError<E>>> {
        Box::pin(async move {
            let data = match initial_override {
                Some(raw) => serde_json::from_value(raw)
                    .map_err(|err| FlowError::Subflow(format!("invalid initial data: {err}")))?,
                None => (self.initial_data)(ctx),
            };
            let outcome = if must_be_absent {
                engine
                    .start_if_absent_with_guard(&self.flow, ctx, target, data, step_guard)
                    .await?
            } else {
                engine
                    .start_with_guard(&self.flow, ctx, target, data, step_guard)
                    .await?
            };
            Ok(match outcome {
                FlowOutcome::Ignored => ErasedOutcome::Ignored,
                FlowOutcome::TimedOut { .. } => ErasedOutcome::TimedOut,
                _ => ErasedOutcome::Consumed,
            })
        })
    }

    fn refresh<'a>(
        &'a self,
        engine: &'a FlowEngine<Store, Clk>,
        ctx: &'a Ctx,
        target: FlowTarget<'a>,
        step_guard: Option<&'a StepGuardFactory<'a>>,
    ) -> FlowFuture<'a, Result<bool, FlowError<E>>> {
        Box::pin(async move {
            let outcome = engine
                .refresh_with_guard(&self.flow, ctx, target, step_guard)
                .await?;
            Ok(matches!(
                outcome,
                Some(
                    FlowOutcome::Waiting { .. }
                        | FlowOutcome::Completed { .. }
                        | FlowOutcome::Cancelled { .. }
                        | FlowOutcome::Exited { .. }
                        | FlowOutcome::AtBeginning { .. }
                )
            ))
        })
    }

    fn resume<'a>(
        &'a self,
        engine: &'a FlowEngine<Store, Clk>,
        ctx: &'a Ctx,
        target: FlowTarget<'a>,
        delivery_id: String,
        input: WaitInput,
        step_guard: Option<&'a StepGuardFactory<'a>>,
    ) -> FlowFuture<'a, Result<ErasedOutcome, FlowError<E>>> {
        Box::pin(async move {
            let outcome = engine
                .resume_with_guard(&self.flow, ctx, target, delivery_id, input, step_guard)
                .await?;
            Ok(match outcome {
                FlowOutcome::Ignored => ErasedOutcome::Ignored,
                FlowOutcome::TimedOut { .. } => ErasedOutcome::TimedOut,
                _ => ErasedOutcome::Consumed,
            })
        })
    }

    fn cancel<'a>(
        &'a self,
        engine: &'a FlowEngine<Store, Clk>,
        ctx: &'a Ctx,
        target: FlowTarget<'a>,
        reply: Option<String>,
    ) -> FlowFuture<'a, Result<bool, FlowError<E>>> {
        Box::pin(async move {
            let outcome = engine
                .cancel(&self.flow, ctx, target.bot_key, target.session_key, reply)
                .await?;
            Ok(!matches!(outcome, FlowOutcome::Ignored))
        })
    }

    fn expire_if_expired<'a>(
        &'a self,
        engine: &'a FlowEngine<Store, Clk>,
        ctx: &'a Ctx,
        target: FlowTarget<'a>,
    ) -> FlowFuture<'a, Result<bool, FlowError<E>>> {
        Box::pin(async move {
            engine
                .expire_if_expired(&self.flow, ctx, target.bot_key, target.session_key)
                .await
        })
    }
}

struct RegisteredEntry<Store, Clk, Ctx, E> {
    adapter: Arc<dyn ErasedRegisteredFlow<Store, Clk, Ctx, E>>,
    trigger: FlowTrigger,
    reentry: ReentryPolicy,
    callback_filter: Option<CallbackFilterFn>,
}

struct OrphanCallbackEntry<Ctx, E> {
    matches: CallbackFilterFn,
    handler: OrphanCallbackHandlerFn<Ctx, E>,
}

/// Multi-flow registry managing triggers, re-entry policies, conflict resolution,
/// background updates, and cancellation across heterogeneous persistent flows (`D3`).
pub struct FlowRegistry<Store, Clk, Ctx, E> {
    engine: Arc<FlowEngine<Store, Clk>>,
    bot_key: String,
    entries: Vec<RegisteredEntry<Store, Clk, Ctx, E>>,
    by_name: BTreeMap<String, usize>,
    cancel_commands: Vec<String>,
    orphan_callbacks: Vec<OrphanCallbackEntry<Ctx, E>>,
    step_guard: Option<StepGuardFn<Ctx>>,
}

impl<Store, Clk, Ctx, E> FlowRegistry<Store, Clk, Ctx, E>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
{
    /// Create an empty registry bound to `engine` and `bot_key`.
    pub fn new(engine: Arc<FlowEngine<Store, Clk>>, bot_key: impl Into<String>) -> Self {
        Self {
            engine,
            bot_key: bot_key.into(),
            entries: Vec::new(),
            by_name: BTreeMap::new(),
            cancel_commands: Vec::new(),
            orphan_callbacks: Vec::new(),
            step_guard: None,
        }
    }

    /// Configure a per-step guard factory forbidding short in-memory waits inside
    /// persistent steps executed through `call_flow`, `refresh_flow`, or `dispatch_input`
    /// (`AC-D3.4`).
    pub fn with_step_guard<F>(&mut self, guard: F) -> &mut Self
    where
        F: Fn(&Ctx) -> PersistentStepGuard + Send + Sync + 'static,
    {
        self.step_guard = Some(Arc::new(guard));
        self
    }

    /// Borrow the underlying [`FlowEngine`].
    #[must_use]
    pub fn engine(&self) -> &Arc<FlowEngine<Store, Clk>> {
        &self.engine
    }

    /// Borrow the configured `bot_key`.
    #[must_use]
    pub fn bot_key(&self) -> &str {
        &self.bot_key
    }

    /// Register `flow` with `trigger` and default [`ReentryPolicy::ResumeExisting`].
    pub fn register<Step, D, Out, C, InitFn>(
        &mut self,
        flow: Arc<Flow<Step, D, Ctx, E, Out, C>>,
        trigger: FlowTrigger,
        initial_data: InitFn,
    ) -> &mut Self
    where
        Step: StepId,
        D: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
        Out: Send + 'static,
        C: SessionCodec<D> + 'static,
        InitFn: Fn(&Ctx) -> D + Send + Sync + 'static,
    {
        self.register_with(
            flow,
            trigger,
            ReentryPolicy::ResumeExisting,
            None,
            initial_data,
        )
    }

    /// Register `flow` callable programmatically via [`Self::call_flow`] with no automatic trigger.
    pub fn register_callable<Step, D, Out, C, InitFn>(
        &mut self,
        flow: Arc<Flow<Step, D, Ctx, E, Out, C>>,
        initial_data: InitFn,
    ) -> &mut Self
    where
        Step: StepId,
        D: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
        Out: Send + 'static,
        C: SessionCodec<D> + 'static,
        InitFn: Fn(&Ctx) -> D + Send + Sync + 'static,
    {
        self.register_with(
            flow,
            FlowTrigger::CallableOnly,
            ReentryPolicy::ResumeExisting,
            None,
            initial_data,
        )
    }

    /// Register `flow` with explicit trigger, [`ReentryPolicy`], and optional callback filter.
    pub fn register_with<Step, D, Out, C, InitFn>(
        &mut self,
        flow: Arc<Flow<Step, D, Ctx, E, Out, C>>,
        trigger: FlowTrigger,
        reentry: ReentryPolicy,
        callback_filter: Option<CallbackFilterFn>,
        initial_data: InitFn,
    ) -> &mut Self
    where
        Step: StepId,
        D: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
        Out: Send + 'static,
        C: SessionCodec<D> + 'static,
        InitFn: Fn(&Ctx) -> D + Send + Sync + 'static,
    {
        let name = flow.name().to_owned();
        let adapter: Arc<dyn ErasedRegisteredFlow<Store, Clk, Ctx, E>> =
            Arc::new(TypedFlowAdapter { flow, initial_data });
        let entry = RegisteredEntry {
            adapter,
            trigger,
            reentry,
            callback_filter,
        };
        if let Some(&idx) = self.by_name.get(&name) {
            self.entries[idx] = entry;
        } else {
            let idx = self.entries.len();
            self.entries.push(entry);
            self.by_name.insert(name, idx);
        }
        self
    }

    /// Override the [`ReentryPolicy`] for an already-registered flow (`AC-D3.1`).
    pub fn with_reentry(&mut self, flow_name: &str, policy: ReentryPolicy) -> &mut Self {
        if let Some(&idx) = self.by_name.get(flow_name) {
            self.entries[idx].reentry = policy;
        }
        self
    }

    /// Fallibly override the [`ReentryPolicy`] for an already-registered flow, returning
    /// [`FlowError::UnknownFlow`] if `flow_name` is not registered (`AC-D3.1`).
    pub fn try_with_reentry(
        &mut self,
        flow_name: &str,
        policy: ReentryPolicy,
    ) -> Result<&mut Self, FlowError<E>> {
        let Some(&idx) = self.by_name.get(flow_name) else {
            return Err(FlowError::UnknownFlow(flow_name.to_owned()));
        };
        self.entries[idx].reentry = policy;
        Ok(self)
    }

    /// Attach a per-flow callback filter predicate without altering sibling flows (`AC-D3.2`, `AC-D3.3`).
    pub fn with_callback_filter<F>(&mut self, flow_name: &str, filter: F) -> &mut Self
    where
        F: Fn(&str) -> bool + Send + Sync + 'static,
    {
        if let Some(&idx) = self.by_name.get(flow_name) {
            self.entries[idx].callback_filter = Some(Arc::new(filter));
        }
        self
    }

    /// Fallibly attach a per-flow callback filter predicate, returning
    /// [`FlowError::UnknownFlow`] if `flow_name` is not registered (`AC-D3.2`, `AC-D3.3`).
    pub fn try_with_callback_filter<F>(
        &mut self,
        flow_name: &str,
        filter: F,
    ) -> Result<&mut Self, FlowError<E>>
    where
        F: Fn(&str) -> bool + Send + Sync + 'static,
    {
        let Some(&idx) = self.by_name.get(flow_name) else {
            return Err(FlowError::UnknownFlow(flow_name.to_owned()));
        };
        self.entries[idx].callback_filter = Some(Arc::new(filter));
        Ok(self)
    }

    /// Register a slash command (e.g. `"cancel"`) that cancels all active user flows (`AC-D3.1`).
    pub fn register_cancel_command(&mut self, command: impl Into<String>) -> &mut Self {
        let cmd = command.into().trim_start_matches('/').to_ascii_lowercase();
        if !self.cancel_commands.contains(&cmd) {
            self.cancel_commands.push(cmd);
        }
        self
    }

    /// Register an orphan callback fallback handler for finished/closed flows (`AC-D3.2`, `AC-D4.4`).
    pub fn with_orphan_callback_handler<M, H>(&mut self, matches: M, handler: H) -> &mut Self
    where
        M: Fn(&str) -> bool + Send + Sync + 'static,
        H: for<'a> Fn(&'a Ctx, &'a str, &'a str) -> FlowFuture<'a, Result<(), E>>
            + Send
            + Sync
            + 'static,
    {
        self.orphan_callbacks.push(OrphanCallbackEntry {
            matches: Arc::new(matches),
            handler: Arc::new(handler),
        });
        self
    }

    /// Explicitly start or re-enter a registered flow by `flow_name` (`AC-D3.1`).
    ///
    /// Returns [`FlowError::UnknownFlow`] if `flow_name` is not registered.
    /// Honors the flow's configured [`ReentryPolicy`].
    pub async fn call_flow(
        &self,
        ctx: &Ctx,
        session_key: &str,
        flow_name: &str,
        initial_override: Option<Value>,
    ) -> Result<DispatchOutcome, FlowError<E>> {
        let Some(&idx) = self.by_name.get(flow_name) else {
            return Err(FlowError::UnknownFlow(flow_name.to_owned()));
        };
        let make_guard = self.step_guard.as_ref().map(|f| move || f(ctx));
        let guard_ref: Option<&StepGuardFactory<'_>> =
            make_guard.as_ref().map(|g| -> &StepGuardFactory<'_> { g });
        self.start_entry(
            ctx,
            session_key,
            &self.entries[idx],
            initial_override,
            guard_ref,
        )
        .await
    }

    /// Re-render an active flow from a background task or caller without resetting state (`AC-D3.1`, `D4`).
    ///
    /// Returns `Ok(false)` when no live (unexpired) instance exists for `flow_name`.
    pub async fn refresh_flow(
        &self,
        ctx: &Ctx,
        session_key: &str,
        flow_name: &str,
    ) -> Result<bool, FlowError<E>> {
        let Some(&idx) = self.by_name.get(flow_name) else {
            return Err(FlowError::UnknownFlow(flow_name.to_owned()));
        };
        let make_guard = self.step_guard.as_ref().map(|f| move || f(ctx));
        let guard_ref: Option<&StepGuardFactory<'_>> =
            make_guard.as_ref().map(|g| -> &StepGuardFactory<'_> { g });
        self.entries[idx]
            .adapter
            .refresh(&self.engine, ctx, self.target(session_key), guard_ref)
            .await
    }

    /// Atomically mutate the persisted JSON `data` of an active flow from a background task (`AC-D3.1`).
    ///
    /// Validates flow registration, envelope version, `data_version`, and patched JSON schema
    /// before persisting under CAS. Returns `Ok(true)` if an active unexpired instance was
    /// patched and saved, `Ok(false)` if no active instance existed.
    pub async fn mutate_active_flow<F>(
        &self,
        session_key: &str,
        flow_name: &str,
        patch: F,
    ) -> Result<bool, FlowError<E>>
    where
        F: FnOnce(&mut Value),
    {
        let Some(&idx) = self.by_name.get(flow_name) else {
            return Err(FlowError::UnknownFlow(flow_name.to_owned()));
        };
        let entry = &self.entries[idx];
        let Some(stored) = self
            .engine
            .store()
            .load_raw(&self.bot_key, session_key, flow_name)
            .await?
        else {
            return Ok(false);
        };
        let header = EnvelopeHeader::decode(&stored.bytes)?;
        let mut envelope: Value = serde_json::from_slice(&stored.bytes)
            .map_err(|err| FlowCodecError::CorruptJson(err.to_string()))?;
        let data_version = envelope
            .get("data_version")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| {
                FlowCodecError::CorruptJson("missing or invalid integer `data_version`".into())
            })?;
        let max_data_version = entry.adapter.data_version();
        if data_version > max_data_version {
            return Err(FlowError::Codec(FlowCodecError::DataCodec(
                CodecError::UnsupportedFutureVersion {
                    found: data_version,
                    max_supported: max_data_version,
                },
            )));
        }
        let now = self.engine.clock().now_ms();
        if header.is_expired(now) {
            return Ok(false);
        }
        let Some(data_field) = envelope.get_mut("data") else {
            return Err(FlowError::Codec(FlowCodecError::CorruptJson(
                "missing `data` field in flow envelope".into(),
            )));
        };
        patch(data_field);
        entry
            .adapter
            .validate_data_value(data_version, data_field.clone())?;
        if let Some(obj) = envelope.as_object_mut() {
            obj.insert(String::from("updated_at_ms"), Value::from(now));
        }
        let encoded =
            serde_json::to_vec(&envelope).map_err(|err| FlowCodecError::Encode(err.to_string()))?;
        match self
            .engine
            .store()
            .save_raw(
                &self.bot_key,
                session_key,
                flow_name,
                Some(stored.version),
                &encoded,
            )
            .await?
        {
            SaveOutcome::Saved(_) => Ok(true),
            SaveOutcome::Conflict => Err(FlowError::Conflict),
        }
    }

    /// Cancel one specific active flow instance, running its `on_cancel` + `on_exit` hooks (`AC-D3.1`).
    pub async fn cancel_instance(
        &self,
        ctx: &Ctx,
        session_key: &str,
        flow_name: &str,
        reply: Option<String>,
    ) -> Result<bool, FlowError<E>> {
        let Some(&idx) = self.by_name.get(flow_name) else {
            return Err(FlowError::UnknownFlow(flow_name.to_owned()));
        };
        self.entries[idx]
            .adapter
            .cancel(&self.engine, ctx, self.target(session_key), reply)
            .await
    }

    /// Delete one specific active flow instance without running hooks (`AC-D3.1`).
    pub async fn cancel_instance_silent(
        &self,
        session_key: &str,
        flow_name: &str,
    ) -> Result<bool, FlowError<E>> {
        Ok(self
            .engine
            .cancel_silent(&self.bot_key, session_key, flow_name)
            .await?)
    }

    /// Cancel all active flows for `session_key`, running hooks for registered flows (`AC-D3.1`).
    ///
    /// Attempts to cancel every active flow even if an earlier flow's hook fails or hits a
    /// concurrent `Conflict`, surfacing the first non-conflict error after all remaining flows
    /// have been cancelled. Returns the number of cancelled instances when all succeed.
    pub async fn cancel_user_flows(
        &self,
        ctx: &Ctx,
        session_key: &str,
        reply: Option<String>,
    ) -> Result<usize, FlowError<E>> {
        let active = self
            .engine
            .store()
            .list_for_session(&self.bot_key, session_key)
            .await?;
        let mut count = 0_usize;
        let mut first_err: Option<FlowError<E>> = None;
        for (flow_name, _) in active {
            let res = if let Some(&idx) = self.by_name.get(&flow_name) {
                self.entries[idx]
                    .adapter
                    .cancel(&self.engine, ctx, self.target(session_key), reply.clone())
                    .await
            } else {
                self.engine
                    .cancel_silent(&self.bot_key, session_key, &flow_name)
                    .await
                    .map_err(FlowError::Store)
            };
            match res {
                Ok(true) => count += 1,
                Ok(false) | Err(FlowError::Conflict) => {}
                Err(err) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(count)
    }

    /// Delete all active flows for `session_key` without running hooks (`AC-D3.1`).
    pub async fn cancel_user_flows_silent(&self, session_key: &str) -> Result<usize, FlowError<E>> {
        let active = self
            .engine
            .store()
            .list_for_session(&self.bot_key, session_key)
            .await?;
        let mut count = 0_usize;
        for (flow_name, _) in active {
            if self
                .engine
                .cancel_silent(&self.bot_key, session_key, &flow_name)
                .await?
            {
                count += 1;
            }
        }
        Ok(count)
    }

    /// Dispatch one incoming [`WaitInput`] through cancel commands, triggers, active wait
    /// conflict resolution (`updated_at_ms` DESC, `flow_name` ASC), and orphan callback handlers
    /// (`AC-D3.1`, `AC-D3.2`, `AC-D3.3`).
    pub async fn dispatch_input(
        &self,
        ctx: &Ctx,
        session_key: &str,
        delivery_id: impl Into<String>,
        input: WaitInput,
    ) -> Result<DispatchOutcome, FlowError<E>> {
        self.dispatch_input_with_guard(ctx, session_key, delivery_id, input, None)
            .await
    }

    pub(crate) async fn dispatch_input_with_guard(
        &self,
        ctx: &Ctx,
        session_key: &str,
        delivery_id: impl Into<String>,
        input: WaitInput,
        override_guard: Option<&StepGuardFactory<'_>>,
    ) -> Result<DispatchOutcome, FlowError<E>> {
        let configured_guard = if override_guard.is_none() {
            self.step_guard.as_ref().map(|f| move || f(ctx))
        } else {
            None
        };
        let step_guard: Option<&StepGuardFactory<'_>> = if let Some(guard) = override_guard {
            Some(guard)
        } else {
            configured_guard
                .as_ref()
                .map(|g| -> &StepGuardFactory<'_> { g })
        };

        // 1. Cancel commands cancel all active flows for this user when any are active.
        if let WaitInput::Command { name, .. } = &input
            && self
                .cancel_commands
                .iter()
                .any(|cmd| cmd.eq_ignore_ascii_case(name))
        {
            let cancelled = self.cancel_user_flows(ctx, session_key, None).await?;
            return if cancelled > 0 {
                Ok(DispatchOutcome::Cancelled { count: cancelled })
            } else {
                Ok(DispatchOutcome::Ignored)
            };
        }

        // 2. Registered start triggers (Command / Matcher).
        for entry in &self.entries {
            if entry.trigger.matches(&input) {
                return self
                    .start_entry(ctx, session_key, entry, None, step_guard)
                    .await;
            }
        }

        // 3. Auto-resume waiting flows for this session with deterministic conflict resolution:
        //    newest `updated_at_ms` wins; ties break deterministically by ascending `flow_name`.
        //    Expired candidates are cleaned up (`on_timeout` + `on_exit`) and yield to the next.
        let delivery_id = delivery_id.into();
        if let Some(outcome) = self
            .dispatch_waiting_candidates(ctx, session_key, &delivery_id, &input, step_guard)
            .await?
        {
            return Ok(outcome);
        }

        // 4. Orphan callback handlers (e.g., stale button press on a closed dialog, `AC-D3.2`).
        //    Run OUTSIDE persistent-step guard so orphan handlers are never falsely rejected.
        if let WaitInput::Callback { id, data } = &input {
            for orphan in &self.orphan_callbacks {
                if (orphan.matches)(data) {
                    (orphan.handler)(ctx, id, data)
                        .await
                        .map_err(FlowError::Hook)?;
                    return Ok(DispatchOutcome::OrphanCallbackHandled);
                }
            }
        }

        Ok(DispatchOutcome::Ignored)
    }

    async fn dispatch_waiting_candidates(
        &self,
        ctx: &Ctx,
        session_key: &str,
        delivery_id: &str,
        input: &WaitInput,
        step_guard: Option<&StepGuardFactory<'_>>,
    ) -> Result<Option<DispatchOutcome>, FlowError<E>> {
        let active = self
            .engine
            .store()
            .list_for_session(&self.bot_key, session_key)
            .await?;

        let mut candidates: Vec<(EnvelopeHeader, usize)> = Vec::new();
        for (flow_name, bytes) in active {
            let Some(&idx) = self.by_name.get(&flow_name) else {
                continue;
            };
            // Fail closed on corrupt or unsupported future envelopes for registered flows!
            let header = EnvelopeHeader::decode(&bytes)?;
            candidates.push((header, idx));
        }

        candidates.sort_by(|(a, _), (b, _)| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.flow_name.cmp(&b.flow_name))
        });

        let now = self.engine.clock().now_ms();
        let target = self.target(session_key);
        for (header, idx) in candidates {
            let entry = &self.entries[idx];
            if header.is_expired(now) {
                // Clean up expired candidate and yield to the next candidate (`AC-D3.2`).
                let _ = entry
                    .adapter
                    .expire_if_expired(&self.engine, ctx, target)
                    .await?;
                continue;
            }
            if let WaitInput::Callback { data, .. } = input
                && let Some(filter) = &entry.callback_filter
                && !filter(data)
            {
                continue;
            }
            let Some(wait_kind) = &header.wait_kind else {
                continue;
            };
            if !wait_kind.accepts(input) {
                continue;
            }
            let outcome = entry
                .adapter
                .resume(
                    &self.engine,
                    ctx,
                    target,
                    delivery_id.to_owned(),
                    input.clone(),
                    step_guard,
                )
                .await?;
            match outcome {
                ErasedOutcome::Consumed => {
                    return Ok(Some(DispatchOutcome::Consumed {
                        flow_name: header.flow_name,
                    }));
                }
                ErasedOutcome::TimedOut | ErasedOutcome::Ignored => {}
            }
        }
        Ok(None)
    }

    async fn start_entry(
        &self,
        ctx: &Ctx,
        session_key: &str,
        entry: &RegisteredEntry<Store, Clk, Ctx, E>,
        initial_override: Option<Value>,
        step_guard: Option<&StepGuardFactory<'_>>,
    ) -> Result<DispatchOutcome, FlowError<E>> {
        let flow_name = entry.adapter.flow_name();
        let target = self.target(session_key);
        let existing = self
            .engine
            .store()
            .load_raw(&self.bot_key, session_key, flow_name)
            .await?;

        if let Some(stored) = existing {
            let now = self.engine.clock().now_ms();
            let header = EnvelopeHeader::decode(&stored.bytes)?;
            if header.is_expired(now) {
                let _ = entry
                    .adapter
                    .expire_if_expired(&self.engine, ctx, target)
                    .await?;
            } else {
                match entry.reentry {
                    ReentryPolicy::ResumeExisting => {
                        let refreshed = entry
                            .adapter
                            .refresh(&self.engine, ctx, target, step_guard)
                            .await?;
                        if refreshed {
                            return Ok(DispatchOutcome::Consumed {
                                flow_name: flow_name.to_owned(),
                            });
                        }
                    }
                    ReentryPolicy::RestartFresh => {
                        let _ = entry
                            .adapter
                            .cancel(&self.engine, ctx, target, None)
                            .await?;
                    }
                    ReentryPolicy::RejectIfActive => {
                        return Err(FlowError::AlreadyActive {
                            flow_name: flow_name.to_owned(),
                        });
                    }
                }
            }
        }

        let must_be_absent = entry.reentry == ReentryPolicy::RejectIfActive;
        let outcome = match entry
            .adapter
            .start(
                &self.engine,
                ctx,
                target,
                initial_override,
                must_be_absent,
                step_guard,
            )
            .await
        {
            Ok(outcome) => outcome,
            Err(FlowError::Conflict) if must_be_absent => {
                return Err(FlowError::AlreadyActive {
                    flow_name: flow_name.to_owned(),
                });
            }
            Err(err) => return Err(err),
        };
        Ok(match outcome {
            ErasedOutcome::Consumed => DispatchOutcome::Consumed {
                flow_name: flow_name.to_owned(),
            },
            ErasedOutcome::TimedOut | ErasedOutcome::Ignored => DispatchOutcome::Ignored,
        })
    }

    fn target<'a>(&'a self, session_key: &'a str) -> FlowTarget<'a> {
        FlowTarget {
            bot_key: &self.bot_key,
            session_key,
        }
    }
}

/// Owned Telegram turn context passed into [`FlowRegistryPlugin`] flows (`AC-D3.3`, `AC-D3.4`).
#[cfg(feature = "telegram")]
#[derive(Clone)]
pub struct TelegramFlowCtx<S, D> {
    /// Cloned actor session snapshot for this turn.
    pub session: S,
    /// Cloned shared bot dependencies (`Arc` / cheap client handle).
    pub deps: D,
    /// Incoming Telegram [`Update`].
    pub update: Update,
    /// Per-turn shared [`TurnScope`].
    pub scope: TurnScope,
    /// Actor [`WaitHandle`] guarded against short waits inside persistent steps.
    pub wait: WaitHandle<S, D, Update>,
    /// Bot namespace key.
    pub bot_key: String,
    /// Canonical session key for this update.
    pub session_key: String,
    /// Incoming chat ID, if present on the update.
    pub chat_id: Option<i64>,
    /// Incoming sender user ID, if present on the update.
    pub user_id: Option<i64>,
}

/// Telegram [`Plugin`] driving a [`FlowRegistry`] with attachment-order
/// `Change::Pass` discipline (`AC-D3.3`) and per-step RAII short-wait diagnostics (`AC-D3.4`).
#[cfg(feature = "telegram")]
pub struct FlowRegistryPlugin<Store, Clk, S, D, Ctx, E, MakeCtx> {
    registry: Arc<FlowRegistry<Store, Clk, Ctx, E>>,
    make_ctx: MakeCtx,
    bot_username: Option<String>,
    marker: PhantomData<fn() -> (S, D)>,
}

#[cfg(feature = "telegram")]
impl<Store, Clk, S, D, Ctx, E, MakeCtx> FlowRegistryPlugin<Store, Clk, S, D, Ctx, E, MakeCtx> {
    /// Wrap `registry` with a custom context builder mapping a Telegram `Context` to `Ctx`.
    pub const fn new(registry: Arc<FlowRegistry<Store, Clk, Ctx, E>>, make_ctx: MakeCtx) -> Self {
        Self {
            registry,
            make_ctx,
            bot_username: None,
            marker: PhantomData,
        }
    }

    /// Configure the bot's Telegram username so `/cmd@username` commands are accepted while
    /// `/cmd@other_bot` commands are ignored.
    #[must_use]
    pub fn with_bot_username(mut self, username: impl Into<String>) -> Self {
        self.bot_username = Some(username.into());
        self
    }
}

#[cfg(feature = "telegram")]
impl<Store, Clk, S, D, Ctx, E, MakeCtx> Plugin<S, FlowError<E>, D, Update>
    for FlowRegistryPlugin<Store, Clk, S, D, Ctx, E, MakeCtx>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    S: Sync + 'static,
    D: Send + Sync + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    MakeCtx: Fn(&Context<'_, S, D, Update>, &str, &str) -> Ctx + Send + Sync + 'static,
{
    fn handle(
        &self,
        ctx: Context<'_, S, D, Update>,
    ) -> impl Future<Output = Result<Change<S>, FlowError<E>>> + Send {
        let registry = Arc::clone(&self.registry);
        let Ok(view) = UpdateView::parse(ctx.update) else {
            return Box::pin(async { Ok(Change::Pass) })
                as FlowFuture<'_, Result<Change<S>, FlowError<E>>>;
        };
        let session_key = canonical_session_key(&view.session_key());
        let Some(input) = WaitInput::from_update_for_bot(ctx.update, self.bot_username.as_deref())
        else {
            return Box::pin(async { Ok(Change::Pass) });
        };
        let delivery_id = format!("tg:{}:{}", registry.bot_key(), view.update_id());
        let flow_ctx = (self.make_ctx)(&ctx, registry.bot_key(), &session_key);
        let wait_handle = ctx.wait();

        Box::pin(async move {
            let make_guard = move || wait_handle.enter_persistent_step();
            let guard: &StepGuardFactory<'_> = &make_guard;
            let outcome = registry
                .dispatch_input_with_guard(&flow_ctx, &session_key, delivery_id, input, Some(guard))
                .await?;
            match outcome {
                DispatchOutcome::Ignored => Ok(Change::Pass),
                DispatchOutcome::Consumed { .. }
                | DispatchOutcome::Cancelled { .. }
                | DispatchOutcome::OrphanCallbackHandled => Ok(Change::Handled),
            }
        })
    }
}
