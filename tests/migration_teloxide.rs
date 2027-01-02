//! B03 runnable migration example: `teloxide` (`dptree` + `Dialogue` + manual callback parsing)
//! ported to native Relega (`BotCommands` + `CallbackData` + `Router::on_typed_commands` +
//! `InlineKeyboard` + offline `conversation()` test harness).

#![cfg(feature = "std")]

use relega::BotCommands;
use relega::bot::{Bot, Change, Program};
use relega::telegram::keyboard::InlineKeyboard;
use relega::telegram::model::InlineKeyboardMarkup;
use relega::telegram::prelude::{CallbackData, Ctx, Router, State, callback_data};
use relega::telegram::router::Callback;
use relega_testing::conversation;
use relega_testing::mock::{self, MockClient};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct OrderForm {
    order_id: Option<u64>,
    quantity: u32,
    revision: u32,
    confirmed: bool,
}

#[derive(BotCommands)]
enum ShopCmd {
    /// Open or edit an order form (`/order <id>`)
    Order(u64),
    /// Show available commands
    Help,
}

#[derive(Clone, Debug, PartialEq, Eq, CallbackData)]
#[callback(prefix = "shop")]
enum OrderAction {
    Inc { order_id: u64, rev: u32 },
    Confirm { order_id: u64, rev: u32 },
}

fn order_keyboard(order_id: u64, rev: u32) -> Result<InlineKeyboardMarkup, String> {
    InlineKeyboard::builder()
        .callback_data("+1 item", &OrderAction::Inc { order_id, rev })
        .callback_data("Confirm", &OrderAction::Confirm { order_id, rev })
        .build()
        .map_err(|err| err.to_string())
}

async fn handle_cmd(cmd: ShopCmd, ctx: Ctx<MockClient>) -> Result<Change<OrderForm>, String> {
    match cmd {
        ShopCmd::Help => {
            let lines: Vec<String> = ShopCmd::DESCRIPTIONS
                .iter()
                .map(|(name, desc)| format!("/{name} — {desc}"))
                .collect();
            ctx.answer(lines.join("\n"))
                .await
                .map_err(|err| err.to_string())?;
            Ok(Change::Handled)
        }
        ShopCmd::Order(order_id) => {
            let form = OrderForm {
                order_id: Some(order_id),
                quantity: 1,
                revision: 1,
                confirmed: false,
            };
            let kb = order_keyboard(order_id, form.revision)?;
            ctx.answer(format!(
                "Order #{order_id} | qty={} | rev={}",
                form.quantity, form.revision
            ))
            .reply_markup(kb)
            .await
            .map_err(|err| err.to_string())?;
            Ok(Change::Set(form))
        }
    }
}

async fn handle_action(
    cb: Callback<OrderAction>,
    State(mut form): State<OrderForm>,
    ctx: Ctx<MockClient>,
) -> Result<Change<OrderForm>, String> {
    match cb.data {
        OrderAction::Inc { order_id, rev } => {
            if form.order_id != Some(order_id) || form.revision != rev || form.confirmed {
                ctx.answer_callback()
                    .text("Form updated; use the latest card.")
                    .await
                    .map_err(|err| err.to_string())?;
                return Ok(Change::Handled);
            }
            form.quantity += 1;
            form.revision += 1;
            let kb = order_keyboard(order_id, form.revision)?;
            ctx.answer_callback()
                .text(format!("Updated quantity to {}", form.quantity))
                .await
                .map_err(|err| err.to_string())?;
            ctx.answer(format!(
                "Order #{order_id} | qty={} | rev={}",
                form.quantity, form.revision
            ))
            .reply_markup(kb)
            .await
            .map_err(|err| err.to_string())?;
            Ok(Change::Set(form))
        }
        OrderAction::Confirm { order_id, rev } => {
            if form.order_id != Some(order_id) || form.revision != rev || form.confirmed {
                ctx.answer_callback()
                    .text("Order already finalized or stale.")
                    .await
                    .map_err(|err| err.to_string())?;
                return Ok(Change::Handled);
            }
            form.confirmed = true;
            form.revision += 1;
            ctx.answer_callback()
                .text("Confirmed!")
                .await
                .map_err(|err| err.to_string())?;
            ctx.answer(format!(
                "Order #{order_id} confirmed (qty={})",
                form.quantity
            ))
            .await
            .map_err(|err| err.to_string())?;
            Ok(Change::Set(form))
        }
    }
}

#[tokio::test]
async fn b03_teloxide_migration_command_and_first_form_edit_work_offline() {
    let (client, calls) = mock::interactive_client();
    let router = Router::<OrderForm, String, _>::new()
        .on_typed_commands(handle_cmd)
        .on(callback_data::<OrderAction>(), handle_action);
    let bot = Bot::new(client).plugin(router);

    // Verify automatic `setMyCommands` discovery inferred from `handle_cmd`'s argument type.
    let meta = bot.metadata();
    let exported: Vec<&str> = meta
        .commands
        .iter()
        .map(|spec| spec.command.as_str())
        .collect();
    assert_eq!(exported, ["order", "help"]);

    let inc_wire = OrderAction::Inc {
        order_id: 42,
        rev: 1,
    }
    .pack()
    .expect("pack inc");

    let sessions = conversation::<OrderForm>()
        .send("/help")
        .expect_reply("/order — Open or edit an order form (`/order <id>`)\n/help — Show available commands")
        .send("/order 42")
        .expect_reply("Order #42 | qty=1 | rev=1")
        .click("+1 item")
        .expect_reply("Order #42 | qty=2 | rev=2")
        // Replaying the stale revision-1 button must not mutate quantity a second time.
        .send_callback(inc_wire.as_str())
        .expect_state(|s| s.quantity == 2 && s.revision == 2 && !s.confirmed)
        .click("Confirm")
        .expect_reply("Order #42 confirmed (qty=2)")
        .expect_state(|s| s.confirmed && s.quantity == 2 && s.revision == 3)
        .try_run_with(&bot, OrderForm::default, &calls)
        .await
        .expect("teloxide migration flow passes");
    assert!(!sessions.calls.is_empty());
}
