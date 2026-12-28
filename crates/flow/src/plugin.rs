//! Telegram [`relega_core::bot::Plugin`] adapter for persistent [`crate::Flow`] instances.

use std::marker::PhantomData;
use std::sync::Arc;

use relega_core::bot::{Change, Context, Plugin};
use relega_core::metadata::PluginMeta;
use relega_core::update::UpdateView;
use relega_storage::{Clock, SessionCodec};
use relega_telegram_types::model::Update;
use relega_telegram_types::update_info::UpdateKind;

use crate::engine::{Flow, FlowEngine, FlowError, FlowOutcome, FlowTarget, StepGuardFactory};
use crate::instance::{WaitInput, canonical_session_key};
use crate::step::FlowStep;
use crate::store::FlowStore;

type PluginMarker<Step, Data, Out> = PhantomData<fn() -> (Step, Data, Out)>;

/// Telegram [`Plugin`] driving one persistent [`Flow`] triggered by a command and
/// resuming active instances automatically on matching updates.
pub struct FlowPlugin<Step, Data, Deps, Err, Out, Codec, Store, Clk, InitData> {
    bot_key: String,
    bot_username: Option<String>,
    trigger_command: String,
    flow: Arc<Flow<Step, Data, Deps, Err, Out, Codec>>,
    engine: Arc<FlowEngine<Store, Clk>>,
    initial_data: InitData,
    marker: PluginMarker<Step, Data, Out>,
}

impl<Step, Data, Deps, Err, Out, Codec, Store, Clk, InitData>
    FlowPlugin<Step, Data, Deps, Err, Out, Codec, Store, Clk, InitData>
{
    /// Attach `flow` to a bot pipeline under `bot_key`, starting on `/trigger_command`.
    pub fn on_command(
        bot_key: impl Into<String>,
        trigger_command: impl Into<String>,
        flow: Arc<Flow<Step, Data, Deps, Err, Out, Codec>>,
        engine: Arc<FlowEngine<Store, Clk>>,
        initial_data: InitData,
    ) -> Self
    where
        InitData: Fn(&Update) -> Data + Send + Sync + 'static,
    {
        Self {
            bot_key: bot_key.into(),
            bot_username: None,
            trigger_command: trigger_command.into().trim_start_matches('/').to_owned(),
            flow,
            engine,
            initial_data,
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

impl<S, Step, Data, Deps, Err, Out, Codec, Store, Clk, InitData>
    Plugin<S, FlowError<Err>, Deps, Update>
    for FlowPlugin<Step, Data, Deps, Err, Out, Codec, Store, Clk, InitData>
where
    S: Sync + 'static,
    Step: FlowStep,
    Data: Clone + Send + Sync + 'static,
    Deps: Send + Sync + 'static,
    Err: Send + 'static,
    Out: Send + 'static,
    Codec: SessionCodec<Data> + 'static,
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
    InitData: Fn(&Update) -> Data + Send + Sync + 'static,
{
    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kinds([UpdateKind::Message, UpdateKind::CallbackQuery])
    }

    async fn handle(&self, ctx: Context<'_, S, Deps, Update>) -> Result<Change<S>, FlowError<Err>> {
        let Ok(view) = UpdateView::parse(ctx.update) else {
            return Ok(Change::Pass);
        };
        let session_key = canonical_session_key(&view.session_key());
        let target = FlowTarget {
            bot_key: &self.bot_key,
            session_key: &session_key,
        };
        let wait_handle = ctx.wait();
        let make_guard = move || wait_handle.enter_persistent_step();
        let guard: &StepGuardFactory<'_> = &make_guard;

        if let Some(cmd) = view.command() {
            if !cmd.matches_bot(self.bot_username.as_deref()) {
                return Ok(Change::Pass);
            }
            if cmd.matches_name(&self.trigger_command) {
                let data = (self.initial_data)(ctx.update);
                let _ = self
                    .engine
                    .start_with_guard(&self.flow, ctx.deps, target, data, Some(guard))
                    .await?;
                return Ok(Change::Handled);
            }
        }

        let Some(input) = WaitInput::from_update_for_bot(ctx.update, self.bot_username.as_deref())
        else {
            return Ok(Change::Pass);
        };
        let delivery_id = format!("tg:{}:{}", self.bot_key, view.update_id());
        let outcome = self
            .engine
            .resume_with_guard(
                &self.flow,
                ctx.deps,
                target,
                delivery_id,
                input,
                Some(guard),
            )
            .await?;

        match outcome {
            FlowOutcome::Ignored => Ok(Change::Pass),
            _ => Ok(Change::Handled),
        }
    }
}
