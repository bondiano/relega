//! Typed command-argument usage replies for [`relega_core::router::Router::on_result`]
//! and middleware handling [`CommandArgsError`] propagated from [`relega_core::router::Router::on`].

use ::core::error::Error;
use ::core::fmt;
use ::core::marker::PhantomData;
use alloc::string::{String, ToString};

use relega_core::bot::{Change, Provides};
use relega_core::router::{CommandArgsError, Handler, Middleware, Next, Res};
use relega_telegram_client::Execute;
use relega_telegram_client::requests::SendMessage;
use relega_telegram_types::model::Update;
use relega_telegram_types::target::ChatTarget;

use super::ctx::{BotError, DefaultClient};

/// Build an error handler for [`relega_core::router::Router::on_result`] that
/// replies with a formatted usage hint when typed command argument parsing fails.
///
/// Leaves session state untouched by returning [`Change::Handled`]. Requires
/// `D: Provides<A>` where `A: Execute<SendMessage> + Clone + Send + Sync + 'static`.
/// Preserves normalized reply targeting (`chat_id`, forum `message_thread_id`, and
/// `business_connection_id`) via [`SendMessage::to_target`]; if the update has no
/// [`ChatTarget`], no message is sent and `Ok(Change::Handled)` is returned.
///
/// When `Deps` is a custom struct wrapping a client (so `Deps` provides both `Self`
/// and `A`), specify the client type via `usage_reply::<_, Telegram, _>(...)`.
pub fn usage_reply<S, A, F>(
    format_usage: F,
) -> impl Handler<
    CommandArgsError,
    (),
    (Res<A>, Option<ChatTarget>),
    (),
    Output = Result<Change<S>, A::Error>,
> + Clone
where
    S: Send + 'static,
    A: Execute<SendMessage> + Clone + Send + Sync + 'static,
    A::Error: Send + 'static,
    F: Fn(&CommandArgsError) -> String + Send + Sync + Clone + 'static,
{
    move |err: CommandArgsError, Res(api): Res<A>, target: Option<ChatTarget>| {
        let hint = format_usage(&err);
        async move {
            if let Some(chat) = target {
                let _ = api.execute(SendMessage::to_target(&chat, hint)).await?;
            }
            Ok(Change::Handled)
        }
    }
}

/// Router [`Middleware`] catching [`CommandArgsError`] propagated through [`BotError`]
/// (for example when using `Router::on(bot_commands::<Cmd>(), handler)` without a second
/// error callback) and replying with a formatted usage hint without mutating session state.
///
/// Any error that is not a [`CommandArgsError`] is forwarded unchanged.
pub struct CommandUsageLayer<A, F> {
    format_usage: F,
    _api: PhantomData<fn() -> A>,
}

impl<A, F: Clone> Clone for CommandUsageLayer<A, F> {
    fn clone(&self) -> Self {
        Self {
            format_usage: self.format_usage.clone(),
            _api: PhantomData,
        }
    }
}

impl<A, F> fmt::Debug for CommandUsageLayer<A, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandUsageLayer").finish_non_exhaustive()
    }
}

/// Build a [`CommandUsageLayer`] for the default client (`Telegram`) using a custom formatter.
#[must_use]
pub fn command_usage_layer<F>(format_usage: F) -> CommandUsageLayer<DefaultClient, F>
where
    F: Fn(&CommandArgsError) -> String + Send + Sync + Clone + 'static,
{
    CommandUsageLayer {
        format_usage,
        _api: PhantomData,
    }
}

/// Build a [`CommandUsageLayer`] for an explicit client type `A` using a custom formatter.
#[must_use]
pub fn command_usage_layer_on<A, F>(format_usage: F) -> CommandUsageLayer<A, F>
where
    F: Fn(&CommandArgsError) -> String + Send + Sync + Clone + 'static,
{
    CommandUsageLayer {
        format_usage,
        _api: PhantomData,
    }
}

/// Build a [`CommandUsageLayer`] for the default client (`Telegram`) replying with
/// `err.to_string()`.
#[must_use]
pub fn default_command_usage_layer()
-> CommandUsageLayer<DefaultClient, fn(&CommandArgsError) -> String> {
    CommandUsageLayer {
        format_usage: CommandArgsError::to_string,
        _api: PhantomData,
    }
}

/// Build a [`CommandUsageLayer`] for an explicit client type `A` replying with
/// `err.to_string()`.
#[must_use]
pub fn default_command_usage_layer_on<A>() -> CommandUsageLayer<A, fn(&CommandArgsError) -> String>
{
    CommandUsageLayer {
        format_usage: CommandArgsError::to_string,
        _api: PhantomData,
    }
}

impl<S, D, A, F> Middleware<S, BotError, D, Update> for CommandUsageLayer<A, F>
where
    S: Send,
    D: Provides<A>,
    A: Execute<SendMessage> + Clone + Send + Sync + 'static,
    A::Error: Error + Send + Sync + 'static,
    F: Fn(&CommandArgsError) -> String + Send + Sync,
{
    type Extracted = (Res<A>, Option<ChatTarget>);

    async fn call<N: Next<S, BotError>>(
        &self,
        (Res(api), target): (Res<A>, Option<ChatTarget>),
        next: N,
    ) -> Result<Change<S>, BotError> {
        match next.run().await {
            Ok(change) => Ok(change),
            Err(err) => {
                if let Some(cmd_err) = err.downcast_ref::<CommandArgsError>() {
                    if let Some(chat) = target {
                        let hint = (self.format_usage)(cmd_err);
                        let _ = api.execute(SendMessage::to_target(&chat, hint)).await?;
                    }
                    Ok(Change::Handled)
                } else {
                    Err(err)
                }
            }
        }
    }
}
