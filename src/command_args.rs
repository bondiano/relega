//! Typed command-argument usage replies (`AC-P2.5`).

use alloc::string::String;

use relega_client::Execute;
use relega_client::requests::SendMessage;
use relega_core::bot::Change;
use relega_core::router::{CommandArgsError, Handler, Res};
use relega_types::target::ChatTarget;

/// Build a zero-allocation error handler for [`relega_core::router::Router::on_result`]
/// that replies with a usage hint when typed command argument parsing fails without
/// mutating the session (`AC-P2.5`).
///
/// Requires `D: Provides<A>` where `A: Execute<SendMessage> + Clone + Send + Sync + 'static`.
/// Preserves normalized reply targeting (`chat_id`, forum `message_thread_id`, and
/// `business_connection_id`) via [`SendMessage::to_target`] and returns `Change::Handled`.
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
