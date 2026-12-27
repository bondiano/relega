//! Runnable Bella Vista Restaurant Telegram bot using SQLite persistence,
//! RU/EN localization, `#[derive(BotCommands)]`, `DialogApp` live-message dialogs,
//! and long polling.
//!
//! Run with `BOT_TOKEN=<token> cargo run -p relega-restaurant` (optional
//! `RESTAURANT_DB=bella-vista.sqlite`).

use std::env;
use std::error::Error;

use relega_client::{DynClient, Execute};
use relega_core::bot::{Bot, Program};
use relega_core::command::CommandArgsError;
use relega_core::scope::TurnScope;
use relega_flow::dialog::types::DialogCtx;
use relega_flow::dialog::{DialogApp, DialogHandle};
use relega_flow::{CommandOutcome, FlowError};
use relega_i18n::telegram::resolve_telegram_locale;
use relega_reqwest::telegram;
use relega_restaurant::db::RestaurantDb;
use relega_restaurant::dialogs::{
    Booking, Menu, Registration, RestaurantCtx, RestaurantDeps, RestaurantError, booking_dialog,
    menu_dialog, open_bookings_list, registration_dialog, switch_language,
};
use relega_restaurant::i18n::{Locale, RestaurantCommand, startup_commands};
use relega_sqlite::SqliteStore;
use relega_storage::SystemClock;
use relega_tokio::{Polling, Registry};
use relega_types::model::Update;
use relega_types::update_info::UpdateKind;
use tokio::signal::ctrl_c;

const BOT_KEY: &str = "bella-vista";

type RestaurantDialogs = DialogHandle<DynClient, RestaurantDeps, RestaurantError>;

#[derive(Clone)]
struct BotAppDeps {
    api: DynClient,
    restaurant: RestaurantDeps,
}

impl BotAppDeps {
    async fn dialog_ctx(
        &self,
        update: &Update,
        scope: TurnScope,
        session_key: &str,
    ) -> Option<RestaurantCtx> {
        let stored = self
            .restaurant
            .db
            .locale_for(BOT_KEY, session_key)
            .await
            .ok()
            .flatten()
            .map(Locale::code);
        let locale = resolve_telegram_locale(&self.restaurant.i18n, stored, update);
        DialogCtx::from_update(
            self.api.clone(),
            self.restaurant.clone(),
            update,
            scope,
            locale,
            BOT_KEY,
        )
    }
}

async fn handle_command(
    cmd: RestaurantCommand,
    ctx: RestaurantCtx,
    dialogs: RestaurantDialogs,
) -> Result<CommandOutcome, FlowError<RestaurantError>> {
    match cmd {
        RestaurantCommand::Start | RestaurantCommand::Menu => {
            dialogs.start_spec::<Menu>(&ctx).await?;
        }
        RestaurantCommand::Register => {
            dialogs.start_spec::<Registration>(&ctx).await?;
        }
        RestaurantCommand::Book => {
            dialogs.start_spec::<Booking>(&ctx).await?;
        }
        RestaurantCommand::Cancel => {
            let _ = dialogs.cancel_all(&ctx).await?;
        }
        RestaurantCommand::Bookings => {
            let loc = Locale::from_code(&ctx.locale);
            let text =
                open_bookings_list(&ctx.deps.db, &ctx.deps.i18n, BOT_KEY, &ctx.session_key, loc)
                    .await
                    .map_err(|err| FlowError::Step(RestaurantError::Db(err)))?;
            let _ = ctx
                .send_text(text)
                .await
                .map_err(|err| FlowError::Step(RestaurantError::Api(err.to_string())))?;
        }
        RestaurantCommand::Lang(requested) => {
            let target = requested.unwrap_or_else(|| Locale::from_code(&ctx.locale).toggle());
            let _ = switch_language(dialogs.registry(), &ctx, target).await?;
        }
    }
    Ok(CommandOutcome::Handled)
}

async fn handle_command_error(
    err: CommandArgsError,
    ctx: RestaurantCtx,
    _dialogs: RestaurantDialogs,
) -> Result<CommandOutcome, FlowError<RestaurantError>> {
    let _ = ctx
        .send_text(err.to_string())
        .await
        .map_err(|api_err| FlowError::Step(RestaurantError::Api(api_err.to_string())))?;
    Ok(CommandOutcome::Handled)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let token = env::var("BOT_TOKEN")?;
    let db_path = env::var("RESTAURANT_DB").unwrap_or_else(|_| String::from("bella-vista.sqlite"));

    let api = telegram(token)?;
    let store = SqliteStore::open(&db_path)?;
    let db = RestaurantDb::new(store.clone());
    let restaurant = RestaurantDeps::new(db);

    for req in startup_commands(&restaurant.i18n) {
        let _ = api.execute(req).await?;
    }

    let dialogs = DialogApp::with_kv(store, SystemClock, BOT_KEY)
        .dialog(&registration_dialog())?
        .dialog(&menu_dialog())?
        .dialog(&booking_dialog())?
        .build();

    let dialog_plugin = dialogs
        .plugin(
            |deps: BotAppDeps, update, scope, _bot, session_key| async move {
                deps.dialog_ctx(&update, scope, &session_key).await
            },
        )
        .on_commands_with_error(handle_command, handle_command_error);

    let program = Bot::new(BotAppDeps {
        api: api.clone().into_dyn(),
        restaurant,
    })
    .plugin(dialog_plugin);

    let actors = Registry::new(program, || ()).start()?;
    let mut running = Polling::new(api, actors)
        .allowed_updates([UpdateKind::Message, UpdateKind::CallbackQuery])
        .on_start(|me| println!("Bella Vista Restaurant bot polling as {}", me.first_name))
        .start()?;

    tokio::select! {
        outcome = running.wait() => outcome?,
        signal = ctrl_c() => {
            running.stop();
            running.wait().await?;
            signal?;
        }
    }
    Ok(())
}
