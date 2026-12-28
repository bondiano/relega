//! Shared by the real bot, the conversation DSL and loopback HTTP tests.

use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_telegram_client::{Execute, requests::SendMessage};

pub(crate) fn app<A>(api: A) -> impl Program<(), A::Error, A>
where
    A: Execute<SendMessage> + Send,
    A::Error: Send,
{
    Bot::new(api).plugin(Echo)
}

struct Echo;

impl<A: Execute<SendMessage>> Plugin<(), A::Error, A> for Echo {
    async fn handle(&self, ctx: Context<'_, (), A>) -> Result<Change<()>, A::Error> {
        let Some(message) = ctx.update.message.as_deref() else {
            return Ok(Change::Pass);
        };
        let Some(text) = message.text.as_deref() else {
            return Ok(Change::Pass);
        };
        ctx.deps
            .execute(SendMessage::in_context(message, text))
            .await?;
        Ok(Change::Handled)
    }
}
