//! End-to-end tests for `relega-omni`:
//! - `#[derive(OmniCommands)]` (quoted & multi-word rest arguments)
//! - `#[derive(OmniForm)]` (short/multiline/optional/`Select` fields, validators, Telegram linear runner)
//! - `omni_dialog!` state-machine DSL (`window`, `view`, `back`, payload actions, `on form`, `on text`, `@<rev>`)
//! - `OmniBot` interruption semantics (top-level commands, `/link`, `/cancel`, stale buttons)
//! - `IdentityLinker` single-use tokens, per-key turn serialization, and pub/sub turn updates

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_omni::form::OmniFormSpec as _;
use relega_omni::{
    ChannelOptions, ChannelPeer, ChannelUserId, IdentityLinker, LinkError, OmniBot, OmniButton,
    OmniChannel, OmniCommand, OmniCommands, OmniEvent, OmniForm, OmniKey, OmniNav, OmniReply,
    OmniRichText, OmniRuntime, OmniScreen, OmniSelectOption, omni_dialog,
};
use relega_storage::MemoryStore;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, PartialEq, Eq, OmniCommands)]
enum ShopCmd {
    /// Add an item to the shared cross-channel cart
    Add {
        /// Item SKU
        item: String,
        /// Optional quantity
        qty: Option<u32>,
    },
    /// Attach a freeform delivery note
    Note {
        /// Multi-word delivery instruction
        text: String,
    },
    /// Show current cart
    Cart,
    /// Open checkout form
    Checkout,
}

fn non_empty(val: &str) -> bool {
    !val.trim().is_empty()
}

#[derive(Clone, Debug, PartialEq, Eq, OmniForm)]
#[omni_form(id = "shipping", title = "Shipping Details")]
struct ShippingForm {
    #[field(label = "Recipient", validate = non_empty, err = "Recipient is required")]
    recipient: String,
    #[field(
        label = "Speed",
        select = [("std", "Standard"), ("exp", "Express")]
    )]
    speed: String,
    #[field(label = "Comment", multiline)]
    comment: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct CartState {
    items: Vec<(String, u32)>,
    note: Option<String>,
    shipping_recipient: Option<String>,
    shipping_speed: Option<String>,
    shipping_comment: Option<String>,
    paid: bool,
    last_channel: Option<OmniChannel>,
}

omni_dialog! {
    CheckoutFlow for CartState {
        id: "chk",
        initial: Review,

        window Review("rev") {
            view: |state, _ctx, ui| {
                ui.title("Review Order")
                    .body(OmniRichText::plain(format!(
                        "Cart has {} item(s)",
                        state.items.len()
                    )))
                    .buttons(|row| {
                        row.primary(CheckoutFlowAction::ReviewPay, "Pay Now")
                            .primary(CheckoutFlowAction::ReviewShip, "Shipping")
                            .primary(CheckoutFlowAction::ReviewRemove(0), "Drop First");
                    })
                    .options(
                        ChannelOptions::new()
                            .with_telegram(|t| t.disable_notification = true)
                            .with_discord(|d| {
                                d.ephemeral = true;
                                d.accent_color = Some(0x00_AA55);
                            })
                            .with_web(|w| w.event_tag = Some(String::from("cart_updated"))),
                    );
            };
            on action Pay("pay") => |state, ctx| {
                state.last_channel = Some(ctx.channel());
                state.paid = true;
                OmniNav::goto(CheckoutFlowStep::Done)
            };
            on action Ship("ship") => |_state, ctx| {
                OmniNav::form::<ShippingForm>(ctx)
            };
            on action Remove("rm", idx: usize) => |state, _ctx, idx| {
                if idx < state.items.len() {
                    let _ = state.items.remove(idx);
                }
                OmniNav::stay()
            };
            on form ShippingForm => |state, ctx, form| {
                state.last_channel = Some(ctx.channel());
                state.shipping_recipient = Some(form.recipient);
                state.shipping_speed = Some(form.speed);
                state.shipping_comment = form.comment;
                OmniNav::stay_with_notice("Shipping saved")
            };
        }

        window Done("done") {
            back;
            view: |_state, _ctx, ui| {
                ui.title("Order Confirmed")
                    .text("Payment captured across all linked channels!");
            };
        }
    }
}

fn build_shop_bot() -> OmniBot<CartState, ShopCmd> {
    OmniBot::new()
        .dialog(CheckoutFlow)
        .on_form::<ShippingForm>(|state, ctx, form| {
            state.shipping_recipient = Some(form.recipient);
            state.shipping_speed = Some(form.speed);
            state.shipping_comment = form.comment;
            ctx.open_dialog::<CheckoutFlow>();
        })
        .on_command(|state, ctx, cmd| {
            state.last_channel = Some(ctx.channel());
            match cmd {
                ShopCmd::Add { item, qty } => {
                    let count = qty.unwrap_or(1);
                    state.items.push((item, count));
                    ctx.open_dialog::<CheckoutFlow>();
                }
                ShopCmd::Note { text } => {
                    state.note = Some(text);
                    ctx.reply("Note saved");
                }
                ShopCmd::Cart => {
                    ctx.reply(format!("items={} paid={}", state.items.len(), state.paid));
                }
                ShopCmd::Checkout => {
                    ctx.open_form::<ShippingForm>();
                }
            }
        })
}

#[test]
fn omni_commands_quoted_and_rest_args_and_portable_ui_work() {
    assert_eq!(ShopCmd::command_specs().len(), 4);
    assert_eq!(
        ShopCmd::parse_slash_text("/add@mybot espresso 2").expect("tg slash"),
        ShopCmd::Add {
            item: String::from("espresso"),
            qty: Some(2),
        }
    );
    assert_eq!(
        ShopCmd::parse_slash_text("/add \"iced latte\" 3").expect("quoted arg"),
        ShopCmd::Add {
            item: String::from("iced latte"),
            qty: Some(3),
        }
    );
    assert_eq!(
        ShopCmd::parse_slash_text("/note Leave at the front door please").expect("rest string"),
        ShopCmd::Note {
            text: String::from("Leave at the front door please"),
        }
    );
    assert_eq!(
        ShopCmd::parse_omni("add", &[(String::from("item"), String::from("latte"))])
            .expect("discord named"),
        ShopCmd::Add {
            item: String::from("latte"),
            qty: None,
        }
    );

    let rich = OmniRichText::new()
        .push_bold("A < B")
        .push_plain(" & ")
        .push_code("*code*");
    assert_eq!(
        rich.to_telegram_html(),
        "<b>A &lt; B</b> &amp; <code>*code*</code>"
    );
    assert_eq!(rich.to_discord_markdown(), "**A < B** & `*code*`");
    assert_eq!(rich.to_plain_text(), "A < B & *code*");

    let screen = OmniScreen::new("Desk", rich).row(vec![OmniButton::primary("ok", "OK")]);
    let web = screen.render_web_json();
    assert_eq!(web["kind"], "screen");
    assert_eq!(web["title"], "Desk");

    let form = OmniForm::new("fb", "Feedback")
        .field("msg", "Message", true, true)
        .select_field(
            "prio",
            "Priority",
            true,
            vec![OmniSelectOption::new("high", "High")],
        );
    assert!(
        form.render_telegram_prompt(0)
            .expect("prompt")
            .contains("Feedback")
    );
    assert_eq!(form.render_web_json()["kind"], "form");
    assert_eq!(
        form.render_web_json()["fields"][1]["kind"]["type"],
        "select"
    );

    assert_eq!(
        CheckoutFlowAction::decode_fenced("chk:rev:pay@4"),
        Some((CheckoutFlowAction::ReviewPay, 4))
    );
    assert_eq!(
        CheckoutFlowAction::decode_fenced("chk:rev:rm:7@2"),
        Some((CheckoutFlowAction::ReviewRemove(7), 2))
    );
    assert!(CheckoutFlow::to_mermaid().contains("stateDiagram-v2"));
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "sequential end-to-end journey across Telegram, Discord, and Web"
)]
async fn identity_linker_dialog_back_stale_and_telegram_linear_form_work_end_to_end() {
    let store = MemoryStore::default();

    // Verify atomic single-use link token behavior directly
    let linker = IdentityLinker::new(store.clone());
    let tg_u = ChannelUserId::Telegram(100);
    let dc_u = ChannelUserId::Discord(200);
    let web_u = ChannelUserId::Web(String::from("alice"));
    let tok = linker
        .begin_link(&tg_u, Duration::from_secs(60))
        .await
        .expect("begin");
    let acc = linker
        .complete_link(&tok.code, &dc_u)
        .await
        .expect("link dc");
    assert_eq!(acc, tok.account_id);
    assert!(matches!(
        linker.complete_link(&tok.code, &web_u).await,
        Err(LinkError::InvalidOrExpiredCode)
    ));

    // Full OmniBot runtime with pub/sub observer
    let rt = Arc::new(OmniRuntime::new(build_shop_bot(), MemoryStore::default()));
    let observed_updates = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&observed_updates);
    rt.subscribe(move |_| {
        counter.fetch_add(1, Ordering::Relaxed);
    });

    let tg = ChannelPeer::telegram(10, 100);
    let dc = ChannelPeer::discord(Some(50), 60, 200);
    let web = ChannelPeer::web("room-1", "alice");

    // 1. Add item on Telegram -> opens CheckoutFlow Review screen at revision 1
    let t1 = rt
        .dispatch(
            tg.clone(),
            OmniEvent::from_text("/add espresso 2"),
            Some(json!({"update_id": 1})),
        )
        .await
        .expect("tg add");
    assert_eq!(t1.state.state.items, vec![(String::from("espresso"), 2)]);
    assert!(matches!(t1.key, OmniKey::PerChannel { .. }));
    assert!(matches!(t1.replies[0], OmniReply::Screen(_)));

    // 2. Open ShippingForm on Telegram -> automatically runs step-by-step (1/3 -> 2/3 Select -> 3/3 Skip)
    let f_start = rt
        .dispatch(
            tg.clone(),
            OmniEvent::from_action_id("chk:rev:ship@1"),
            None,
        )
        .await
        .expect("tg form start");
    assert!(f_start.state.pending_form.is_some());
    let OmniReply::Screen(step1) = &f_start.replies[0] else {
        panic!("expected Telegram linear form step 1 screen");
    };
    assert!(step1.title.contains("(1/3)"));

    // 2a. /link mid-form MUST NOT cancel the active Telegram form!
    let link_out = rt
        .dispatch(tg.clone(), OmniEvent::from_text("/link"), None)
        .await
        .expect("tg /link mid-form");
    assert!(link_out.state.pending_form.is_some());
    let code = match &link_out.replies[0] {
        OmniReply::Text { text, .. } => text
            .to_plain_text()
            .split_whitespace()
            .find(|w| w.starts_with("RLG-"))
            .expect("RLG code")
            .to_owned(),
        other => panic!("unexpected reply: {other:?}"),
    };

    // 2b. Validation failure re-prompts step 1 cleanly
    let invalid = rt
        .dispatch(tg.clone(), OmniEvent::from_text("   "), None)
        .await
        .expect("tg invalid step 1");
    assert_eq!(
        invalid.state.pending_form.as_ref().map(|p| p.field_index),
        Some(0)
    );
    assert!(
        invalid
            .state
            .pending_form
            .as_ref()
            .and_then(|p| p.step_error.as_ref())
            .is_some()
    );

    // 2c. Enter valid recipient -> advances to step 2/3 (Select buttons!)
    let step2 = rt
        .dispatch(tg.clone(), OmniEvent::from_text("Alex"), None)
        .await
        .expect("tg step 1 valid");
    assert_eq!(
        step2.state.pending_form.as_ref().map(|p| p.field_index),
        Some(1)
    );

    // 2d. Tap Select option 1 ("exp" = Express) -> advances to step 3/3 (Optional multiline)
    let step3 = rt
        .dispatch(tg.clone(), OmniEvent::from_action_id("__of:s:1:1"), None)
        .await
        .expect("tg step 2 select");
    assert_eq!(
        step3.state.pending_form.as_ref().map(|p| p.field_index),
        Some(2)
    );

    // 2e. Tap Skip on optional field -> completes form and dispatches into dialog's `on form`!
    let done_form = rt
        .dispatch(tg.clone(), OmniEvent::from_action_id("__of:k:2"), None)
        .await
        .expect("tg step 3 skip");
    assert!(done_form.state.pending_form.is_none());
    assert_eq!(
        done_form.state.state.shipping_recipient.as_deref(),
        Some("Alex")
    );
    assert_eq!(done_form.state.state.shipping_speed.as_deref(), Some("exp"));
    assert_eq!(done_form.state.state.shipping_comment, None);
    assert!(matches!(done_form.replies[0], OmniReply::Notice { .. }));
    assert!(matches!(done_form.replies[1], OmniReply::Screen(_)));

    // 3. Complete /link on Discord -> shares exact state & dialog revision!
    let dc_link = rt
        .dispatch(
            dc.clone(),
            OmniEvent::from_text(format!("/link {code}")),
            None,
        )
        .await
        .expect("dc /link");
    assert_eq!(dc_link.key, link_out.key);
    assert_eq!(dc_link.state.state.shipping_speed.as_deref(), Some("exp"));
    let live_rev = dc_link
        .state
        .dialog
        .as_ref()
        .expect("active dialog")
        .revision;

    // 3a. Clicking a stale @1 button emits Notice toast + refreshes live screen!
    let stale = rt
        .dispatch(dc.clone(), OmniEvent::from_action_id("chk:rev:pay@1"), None)
        .await
        .expect("stale click");
    assert!(!stale.state.state.paid);
    assert!(matches!(stale.replies[0], OmniReply::Notice { .. }));
    assert!(matches!(stale.replies[1], OmniReply::Screen(_)));

    // 3b. Clicking Pay with live rev transitions to Done with automatic Back button!
    let pay_turn = rt
        .dispatch(
            dc.clone(),
            OmniEvent::from_action_id(format!("chk:rev:pay@{live_rev}")),
            None,
        )
        .await
        .expect("dc pay");
    assert!(pay_turn.state.state.paid);
    let done_rev = pay_turn
        .state
        .dialog
        .as_ref()
        .expect("done dialog")
        .revision;

    // 3c. Clicking automatic Back button pops back to Review!
    let back_turn = rt
        .dispatch(
            dc.clone(),
            OmniEvent::from_action_id(format!("chk:__back@{done_rev}")),
            None,
        )
        .await
        .expect("dc back");
    assert_eq!(
        back_turn
            .state
            .dialog
            .as_ref()
            .map(|d| d.step_wire.as_str()),
        Some("rev")
    );

    // 4. Opening ShippingForm on Discord emits raw OmniReply::Form (for Modals V2), NOT TG steps
    let rev_now = back_turn.state.dialog.as_ref().expect("dlg").revision;
    let dc_modal = rt
        .dispatch(
            dc.clone(),
            OmniEvent::from_action_id(format!("chk:rev:ship@{rev_now}")),
            None,
        )
        .await
        .expect("dc modal");
    assert!(matches!(dc_modal.replies[0], OmniReply::Form(ref f) if f.id == ShippingForm::FORM_ID));

    // 5. Link Web and verify /cart sees everything + pub/sub observed every turn
    let tok2 = rt
        .linker()
        .begin_link(&dc.user, Duration::from_secs(60))
        .await
        .expect("begin web link");
    rt.linker()
        .complete_link(&tok2.code, &web.user)
        .await
        .expect("complete web link");

    let web_turn = rt
        .dispatch(web, OmniEvent::from_text("/cart"), None)
        .await
        .expect("web cart");
    assert_eq!(web_turn.key, link_out.key);
    assert_eq!(
        web_turn.replies[0].to_web_json()["plain"],
        "items=1 paid=true"
    );
    assert!(observed_updates.load(Ordering::Relaxed) >= 10);

    // 6. Top-level command interrupts an active Telegram form cleanly
    let _ = rt
        .dispatch(tg.clone(), OmniEvent::from_text("/checkout"), None)
        .await
        .expect("tg /checkout");
    let interrupted = rt
        .dispatch(tg, OmniEvent::from_text("/cart"), None)
        .await
        .expect("tg /cart interrupts form");
    assert!(interrupted.state.pending_form.is_none());
    assert_eq!(
        interrupted.replies[0].to_web_json()["plain"],
        "items=1 paid=true"
    );
}
