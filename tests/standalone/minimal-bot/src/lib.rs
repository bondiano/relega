//! Minimal-feature Telegram bot consumer (`default-features = false`):
//! zero HTTP adapters, zero Tokio, zero SQLite, static type inference across modules.

use relega::bot::{Bot, Change, Context, Plugin, Program, Provides};
use relega::telegram::client::Execute;
use relega::telegram::client::requests::SendMessage;
use relega::telegram::update::parse_command;

/// Minimal session state owned per actor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CounterSession {
    /// Count of greetings issued.
    pub greets: u32,
}

/// Application services supplied to plugins.
pub struct Services<A> {
    /// Telegram API capability.
    pub api: A,
    /// Help text service.
    pub help: HelpText,
}

/// Typed help-text dependency resolved through [`Provides`].
pub struct HelpText(pub &'static str);

impl<A> Provides<HelpText> for Services<A> {
    fn provide(&self) -> &HelpText {
        &self.help
    }
}

struct Greet;

impl<A: Execute<SendMessage>> Plugin<CounterSession, A::Error, Services<A>> for Greet {
    async fn handle(
        &self,
        ctx: Context<'_, CounterSession, Services<A>>,
    ) -> Result<Change<CounterSession>, A::Error> {
        let Some(msg) = ctx.update.message.as_deref() else {
            return Ok(Change::Pass);
        };
        let Some(cmd) = parse_command(msg) else {
            return Ok(Change::Pass);
        };
        if !cmd.matches_name("greet") {
            return Ok(Change::Pass);
        }
        let next = CounterSession {
            greets: ctx.session.greets + 1,
        };
        ctx.deps
            .api
            .execute(SendMessage::in_context(
                msg,
                format!("Hello #{}", next.greets),
            ))
            .await?;
        Ok(Change::Set(next))
    }
}

struct Help;

impl<S: Sync, A: Execute<SendMessage>> Plugin<S, A::Error, Services<A>> for Help {
    async fn handle(&self, ctx: Context<'_, S, Services<A>>) -> Result<Change<S>, A::Error> {
        let Some(msg) = ctx.update.message.as_deref() else {
            return Ok(Change::Pass);
        };
        let Some(cmd) = parse_command(msg) else {
            return Ok(Change::Pass);
        };
        if !cmd.matches_name("help") {
            return Ok(Change::Pass);
        }
        let HelpText(text) = ctx.deps.provide();
        ctx.deps
            .api
            .execute(SendMessage::in_context(msg, *text))
            .await?;
        Ok(Change::Handled)
    }
}

/// Assemble a minimal-feature bot composing two plugins without spelling chain types.
pub fn minimal_app<A>(api: A) -> impl Program<CounterSession, A::Error, Services<A>>
where
    A: Execute<SendMessage> + Send,
    A::Error: Send,
{
    Bot::new(Services {
        api,
        help: HelpText("Commands: /greet, /help"),
    })
    .plugin((Greet, Help))
}
