//! Offline conversation tests for Relega programs.
//!
//! Use [`conversation()`] for a script, [`factory::Factory`] for individual
//! updates, and [`mock`] for an isolated recording Bot API client.
//!
//! ```
//! use relega_core::bot::{Bot, Outcome};
//! use relega_testing::conversation;
//!
//! // Even an empty program has the same typed boundary as a bot with plugins.
//! conversation()
//!     .send("/unknown")
//!     .expect_outcome(Outcome::Unmatched)
//!     .expect_no_calls()
//!     .run(Bot::<(), (), _>::new, || ());
//! ```

#[cfg(feature = "agent")]
pub mod agent;
pub mod boundary;
mod check;
pub mod contracts;
mod conversation;
#[cfg(feature = "dialog")]
pub mod dialog_driver;
#[cfg(feature = "discord")]
pub mod discord;
#[cfg(feature = "agent")]
pub mod eval;
pub mod factory;
mod gate;
#[cfg(feature = "dialog")]
pub mod graph;
pub mod mock;
#[cfg(feature = "omni")]
pub mod omni;
pub mod render;
#[cfg(feature = "tokio")]
pub mod rig;
pub mod topology;

use std::pin::pin;
use std::task::{Context as TaskContext, Poll, Waker};

use relega_core::bot::{Change, Context, Plugin};

#[cfg(feature = "agent")]
pub use agent::{
    AgentConversation, McpMock, ScriptedLlm, agent_conversation, agent_conversation_with_host,
    mcp_mock,
};
pub use conversation::{
    AlbumPhoto, ButtonHandle, ButtonSlot, Conversation, Failure, Report, conversation,
};
#[cfg(feature = "dialog")]
pub use dialog_driver::{DialogDriver, DriverError, RenderedButton, media_client, text_client};
#[cfg(feature = "discord")]
pub use discord::{
    DiscordConversation, DiscordMockTransport, RecordedDiscordTurn, discord_conversation,
};
#[cfg(feature = "agent")]
pub use eval::{
    EvalCase, EvalCaseResult, EvalDataset, EvalFuture, EvalJudge, EvalReport, EvalSuite,
    EvalTrajectory, JudgeScore, LlmEvalJudge,
};
pub use gate::{Gate, Pause, WaitEntered};
#[cfg(feature = "omni")]
pub use omni::{OmniConversation, RecordedOmniTurn, omni_conversation};
#[cfg(feature = "tokio")]
pub use rig::{
    PendingTurn, PollHarness, Rig, RigBuilder, TurnReport, UpdateFeed, rig, rig_with,
    rig_with_loader,
};

/// Build a [`Context`] for testing a single [`Plugin`] in isolation without a `Bot` or actor.
pub fn context<'a, S, D, M>(session: &'a S, deps: &'a D, update: &'a M) -> Context<'a, S, D, M> {
    Context::new(session, deps, update)
}

/// Drive a single [`Plugin`] turn synchronously in isolation.
///
/// For async plugins that suspend, await [`call_plugin`] on your runtime instead.
#[track_caller]
pub fn run_plugin<S, E, D, M>(
    plugin: &impl Plugin<S, E, D, M>,
    session: &S,
    deps: &D,
    update: &M,
) -> Result<Change<S>, E> {
    complete(plugin.handle(context(session, deps, update)))
}

/// Drive a single [`Plugin`] turn asynchronously in isolation without an actor registry.
pub async fn call_plugin<S, E, D, M>(
    plugin: &impl Plugin<S, E, D, M>,
    session: &S,
    deps: &D,
    update: &M,
) -> Result<Change<S>, E> {
    plugin.handle(context(session, deps, update)).await
}

/// Poll an immediate test future once. For effects that can wait, drive
/// [`Conversation::try_run_with`] on your application's async runtime.
#[track_caller]
pub fn complete<T>(future: impl Future<Output = T>) -> T {
    let Poll::Ready(value) = pin!(future).poll(&mut TaskContext::from_waker(Waker::noop())) else {
        panic!("test future returned Pending, use try_run_with(...).await on an async runtime");
    };
    value
}
