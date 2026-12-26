//! Telegram [`relega_core::bot::Plugin`] adapter for persistent [`crate::Flow`] instances (`D2`).

use std::marker::PhantomData;
use std::sync::Arc;

use relega_core::bot::{Change, Context, Plugin};
use relega_core::update::UpdateView;
use relega_storage::{Clock, SessionCodec};
use relega_types::model::Update;

use crate::engine::{Flow, FlowEngine, FlowError, FlowOutcome};
use crate::instance::{WaitInput, canonical_session_key};
use crate::step::FlowStep;
use crate::store::FlowStore;

type PluginMarker<Step, Data, Out> = PhantomData<fn() -> (Step, Data, Out)>;

/// Telegram [`Plugin`] driving one persistent [`Flow`] triggered by a command and
/// resuming active instances automatically on matching updates.
pub struct FlowPlugin<Step, Data, Deps, Err, Out, Codec, Store, Clk, InitData> {
    bot_key: String,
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
            trigger_command: trigger_command.into().trim_start_matches('/').to_owned(),
            flow,
            engine,
            initial_data,
            marker: PhantomData,
        }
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
    async fn handle(&self, ctx: Context<'_, S, Deps, Update>) -> Result<Change<S>, FlowError<Err>> {
        let Ok(view) = UpdateView::parse(ctx.update) else {
            return Ok(Change::Pass);
        };
        let session_key = canonical_session_key(&view.session_key());

        if let Some(cmd) = view.command()
            && cmd.matches_name(&self.trigger_command)
            && cmd.matches_bot(None)
        {
            let data = (self.initial_data)(ctx.update);
            let _ = self
                .engine
                .start(&self.flow, ctx.deps, &self.bot_key, &session_key, data)
                .await?;
            return Ok(Change::Handled);
        }

        let Some(input) = WaitInput::from_update(ctx.update) else {
            return Ok(Change::Pass);
        };
        let delivery_id = format!("tg:{}:{}", self.bot_key, view.update_id());
        let outcome = self
            .engine
            .resume(
                &self.flow,
                ctx.deps,
                &self.bot_key,
                &session_key,
                delivery_id,
                input,
            )
            .await?;

        match outcome {
            FlowOutcome::Ignored => Ok(Change::Pass),
            _ => Ok(Change::Handled),
        }
    }
}
