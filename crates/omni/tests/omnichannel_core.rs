//! End-to-end tests for `relega-omni`: `OmniCommands`, `omni_dialog!`, `IdentityLinker`,
//! portable rich text / screens / forms, per-channel options, and cross-channel state handoff.

use std::future::{Future, ready};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_omni::{
    ChannelOptions, ChannelPeer, ChannelUserId, IdentityLinker, LinkError, OmniActor, OmniButton,
    OmniChannel, OmniCommand, OmniCommands, OmniCtx, OmniEvent, OmniForm, OmniKey, OmniReply,
    OmniRichText, OmniRuntime, OmniScreen, omni_dialog,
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
    /// Show current cart
    Cart,
}

omni_dialog! {
    CheckoutFlow {
        id: "chk",
        step Review {
            title: "Review Order",
            action Pay("pay", "Pay Now"),
            action Clear("clr", "Clear"),
        },
        step Done {
            title: "Order Confirmed",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct CartState {
    items: Vec<(String, u32)>,
    paid: bool,
    rev: u64,
    last_channel: Option<OmniChannel>,
}

struct ShopActor;

impl OmniActor for ShopActor {
    type State = CartState;

    fn handle(
        &self,
        state: &mut Self::State,
        ctx: &OmniCtx,
        event: OmniEvent,
    ) -> impl Future<Output = ()> + Send {
        state.last_channel = Some(ctx.channel());
        if let Some(Ok(cmd)) = event.parse_command::<ShopCmd>() {
            match cmd {
                ShopCmd::Add { item, qty } => {
                    let count = qty.unwrap_or(1);
                    state.items.push((item.clone(), count));
                    state.rev += 1;
                    let screen = CheckoutFlow::render_screen(
                        CheckoutFlowStep::Review,
                        &format!(
                            "Cart has {} item(s): added {count}x {item}",
                            state.items.len()
                        ),
                        state.rev,
                    )
                    .with_options(
                        ChannelOptions::new()
                            .with_telegram(|t| t.disable_notification = true)
                            .with_discord(|d| {
                                d.ephemeral = true;
                                d.accent_color = Some(0x00_AA55);
                            })
                            .with_web(|w| w.event_tag = Some(String::from("cart_updated"))),
                    );
                    ctx.screen(screen);
                }
                ShopCmd::Cart => {
                    ctx.reply(format!("items={} paid={}", state.items.len(), state.paid));
                }
            }
            return ready(());
        }
        if let OmniEvent::Action { action_id, .. } = event
            && let Some((CheckoutFlowAction::ReviewPay, rev)) =
                CheckoutFlowAction::decode_fenced(&action_id)
        {
            if rev != state.rev {
                ctx.reply("Stale button revision ignored");
                return ready(());
            }
            state.paid = true;
            state.rev += 1;
            ctx.screen(CheckoutFlow::render_screen(
                CheckoutFlowStep::Done,
                "Payment captured across all linked channels!",
                state.rev,
            ));
        }
        ready(())
    }
}

#[test]
fn omni_commands_rich_text_screens_forms_and_dialog_macros_work() {
    assert_eq!(ShopCmd::command_specs().len(), 2);
    assert_eq!(
        ShopCmd::parse_slash_text("/add@mybot espresso 2").expect("tg slash"),
        ShopCmd::Add {
            item: String::from("espresso"),
            qty: Some(2),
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

    let form = OmniForm::new("fb", "Feedback").field("msg", "Message", true, true);
    assert!(
        form.render_telegram_prompt(0)
            .expect("prompt")
            .contains("Feedback")
    );
    assert_eq!(form.render_web_json()["kind"], "form");

    assert_eq!(
        CheckoutFlowAction::decode_fenced("chk:Review:pay@4"),
        Some((CheckoutFlowAction::ReviewPay, 4))
    );
    assert!(CheckoutFlow::to_mermaid().contains("stateDiagram-v2"));
}

#[tokio::test]
async fn identity_linker_is_single_use_and_shares_state_across_telegram_discord_and_web() {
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
    // Replay of the same one-time code MUST fail!
    assert!(matches!(
        linker.complete_link(&tok.code, &web_u).await,
        Err(LinkError::InvalidOrExpiredCode)
    ));

    // Fresh runtime end-to-end: start on Telegram, /link to Discord & Web, keep exact state!
    let rt = OmniRuntime::new(ShopActor, MemoryStore::default());
    let tg = ChannelPeer::telegram(10, 100);
    let dc = ChannelPeer::discord(Some(50), 60, 200);
    let web = ChannelPeer::web("room-1", "alice");

    // 1. Add item on Telegram
    let t1 = rt
        .dispatch(
            tg.clone(),
            OmniEvent::from_text("/add espresso 2"),
            Some(json!({"update_id": 1})),
        )
        .await
        .expect("tg add");
    assert_eq!(t1.state.items, vec![(String::from("espresso"), 2)]);
    assert!(matches!(t1.key, OmniKey::PerChannel { .. }));

    // 2. Run /link on Telegram -> migrates per-channel cart to LinkedAccount & emits code
    let link_out = rt
        .dispatch(tg.clone(), OmniEvent::from_text("/link"), None)
        .await
        .expect("tg /link");
    let code = match &link_out.replies[0] {
        OmniReply::Text { text, .. } => text
            .to_plain_text()
            .split_whitespace()
            .find(|w| w.starts_with("RLG-"))
            .expect("RLG code")
            .to_owned(),
        other => panic!("unexpected reply: {other:?}"),
    };

    // 3. Complete /link <code> on Discord -> Discord immediately sees Telegram's cart!
    let dc_link = rt
        .dispatch(
            dc.clone(),
            OmniEvent::from_text(format!("/link {code}")),
            None,
        )
        .await
        .expect("dc /link");
    assert_eq!(dc_link.key, link_out.key);
    assert_eq!(dc_link.state.items, vec![(String::from("espresso"), 2)]);

    // 4. Click Pay button on Discord -> mutates the SAME shared LinkedAccount state!
    let pay_turn = rt
        .dispatch(
            dc.clone(),
            OmniEvent::from_action_id("chk:Review:pay@1"),
            None,
        )
        .await
        .expect("dc pay");
    assert!(pay_turn.state.paid);

    // 5. Link Web too and check /cart -> Web sees paid=true from Discord & espresso from Telegram!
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
    assert_eq!(web_turn.state.items.len(), 1);
    assert!(web_turn.state.paid);
    assert_eq!(
        web_turn.replies[0].to_web_json()["plain"],
        "items=1 paid=true"
    );
}
