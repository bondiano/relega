//! Minimal production-ready Telegram bot starter built with Relega.
//!
//! Run with:
//! `BOT_TOKEN=123456:ABC... cargo run`

use relega::telegram::prelude::*;
use tracing_subscriber::EnvFilter;

#[derive(BotCommands, Debug)]
enum Cmd {
    /// Start the bot
    Start,
    /// Show current click count
    Stats,
}

#[derive(CallbackData, Debug, Clone, PartialEq, Eq)]
#[callback(prefix = "counter")]
enum CounterAction {
    Inc,
    Reset,
}

#[derive(Clone, Default)]
struct Session {
    clicks: u64,
}

fn counter_keyboard() -> Result<InlineKeyboardMarkup, KeyboardError> {
    InlineKeyboard::builder()
        .callback_data("+1", &CounterAction::Inc)
        .callback_data("Reset", &CounterAction::Reset)
        .adjust([2])
        .build()
}

async fn on_command(cmd: Cmd, ctx: Ctx, State(session): State<Session>) -> BotResult<Session> {
    let body = match cmd {
        Cmd::Start => text!["Welcome! Clicks so far: ", bold(session.clicks.to_string())],
        Cmd::Stats => text!["Your click count: ", bold(session.clicks.to_string())],
    };
    ctx.answer(body).keyboard(counter_keyboard()?).await?;
    Ok(Change::Handled)
}

async fn on_action(
    cb: Callback<CounterAction>,
    ctx: Ctx,
    State(mut session): State<Session>,
) -> BotResult<Session> {
    match cb.data {
        CounterAction::Inc => session.clicks += 1,
        CounterAction::Reset => session.clicks = 0,
    }
    ctx.edit_text(text!["Clicks: ", bold(session.clicks.to_string())])
        .keyboard(counter_keyboard()?)
        .await?;
    Ok(Change::Set(session))
}

#[tokio::main]
async fn main() -> Result<(), BotError> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let router = Router::new()
        .on(bot_commands::<Cmd>(), on_command)
        .on(callback_data::<CounterAction>(), on_action)
        .layer(default_command_usage_layer());

    polling_from_env_with_session(router, Session::default)?
        .defaults(ClientDefaults::new().parse_mode(ParseMode::Html))
        .sync_commands()
        .auto_answer_callbacks()
        .on_start(|me| tracing::info!(username = ?me.username, "bot started"))
        .run()
        .await
}
