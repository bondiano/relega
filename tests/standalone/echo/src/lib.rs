//! Example 00 Echo bot as a standalone external consumer of `relega` (Bot API 10.5).

use relega::bot::{Bot, Change, Context, Plugin, Program};
use relega::telegram::client::Execute;
use relega::telegram::client::requests::SendMessage;
use relega::telegram::update::parse_command;

/// Assemble the standalone Echo program with a leading passthrough plugin.
///
/// Generic bounds:
/// - `A: Execute<SendMessage> + Send` so the same builder accepts both `MockClient`
///   in tests and `relega::telegram::Telegram` in production, while remaining `Send + Sync`
///   across Tokio actor tasks (`Execute` implies `Sync`).
/// - `A::Error: Send` so plugin handler futures remain `Send`.
pub fn app<A>(api: A) -> impl Program<(), A::Error, A>
where
    A: Execute<SendMessage> + Send,
    A::Error: Send,
{
    Bot::new(api)
        .plugin(Passthrough)
        .plugin(Commands)
        .plugin(Echo)
}

/// Deliberate passthrough plugin ahead of commands and echo to verify chain composition.
struct Passthrough;

impl<E, D: Sync> Plugin<(), E, D> for Passthrough {
    async fn handle(&self, _: Context<'_, (), D>) -> Result<Change<()>, E> {
        Ok(Change::Pass)
    }
}

struct Commands;

impl<A: Execute<SendMessage>> Plugin<(), A::Error, A> for Commands {
    async fn handle(&self, ctx: Context<'_, (), A>) -> Result<Change<()>, A::Error> {
        let Some(message) = ctx.update.message.as_deref() else {
            return Ok(Change::Pass);
        };
        let Some(cmd) = parse_command(message) else {
            return Ok(Change::Pass);
        };
        let reply = if cmd.matches_name("start") {
            "Welcome! Send me any text and I will echo it back."
        } else if cmd.matches_name("help") {
            "Commands: /start, /help. Any other text is echoed."
        } else {
            return Ok(Change::Pass);
        };
        ctx.deps
            .execute(SendMessage::in_context(message, reply))
            .await?;
        Ok(Change::Handled)
    }
}

struct Echo;

impl<A: Execute<SendMessage>> Plugin<(), A::Error, A> for Echo {
    async fn handle(&self, ctx: Context<'_, (), A>) -> Result<Change<()>, A::Error> {
        let Some(message) = ctx.update.message.as_deref() else {
            return Ok(Change::Pass);
        };
        if parse_command(message).is_some() {
            return Ok(Change::Pass);
        }
        let Some(text) = message.text.as_deref() else {
            return Ok(Change::Pass);
        };
        ctx.deps
            .execute(SendMessage::in_context(message, text))
            .await?;
        Ok(Change::Handled)
    }
}
