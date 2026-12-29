//! End-to-end tests for `relega-omni`:
//! - `#[derive(OmniCommands)]` (quoted & multi-word rest arguments)
//! - `#[derive(OmniForm)]` (short/multiline/optional/`Select` fields, validators, Telegram linear runner)
//! - `omni_dialog!` state-machine DSL (`window`, `view`, `back`, payload actions, `on form`, `on text`, `@<rev>`)
//! - `OmniBot` interruption semantics (top-level commands, `/link`, `/cancel`, stale buttons)
//! - `IdentityLinker` single-use tokens, per-key turn serialization, and pub/sub turn updates

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_core::bot::Provides;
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
        .on_form::<ShippingForm, _, _>(|mut state, ctx, form| async move {
            state.shipping_recipient = Some(form.recipient);
            state.shipping_speed = Some(form.speed);
            state.shipping_comment = form.comment;
            ctx.open_dialog::<CheckoutFlow>();
            state
        })
        .on_command(|mut state, ctx, cmd| async move {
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
            state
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

// ---------------------------------------------------------------------------
// Wave 1: Async DI + Grants + DurableHost + Coalesced Streams + Push + BgManager + Media/Reactions
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct PricingService {
    currency: String,
}

#[derive(Clone, Debug)]
struct AppDeps {
    pricing: PricingService,
}

impl Provides<PricingService> for AppDeps {
    fn provide(&self) -> &PricingService {
        &self.pricing
    }
}

struct AdminProof {
    actor: String,
}

#[derive(Debug, PartialEq, Eq, OmniCommands)]
enum OpsCmd {
    /// Open async dashboard dialog
    Dash,
    /// Admin-only stream report
    Report,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct OpsState {
    banner: String,
    media_count: usize,
    reactions: Vec<(String, bool)>,
    authorized_by: Option<String>,
}

omni_dialog! {
    OpsDialog for OpsState {
        id: "ops",
        deps: AppDeps,
        initial: Home,

        window Home("home") {
            view async: |state, ctx, ui| {
                let pricing = ctx.res::<PricingService>();
                tokio::task::yield_now().await;
                ui.title(format!("Ops ({})", pricing.0.currency))
                    .text(format!("Banner: {}", state.banner))
                    .buttons(|row| {
                        row.primary(OpsDialogAction::HomeRefresh, "Refresh");
                    });
            };
            on async action Refresh("ref") => |state, ctx| {
                let pricing = ctx.provide::<PricingService>();
                tokio::task::yield_now().await;
                state.banner = format!("refreshed-{}", pricing.currency);
                OmniNav::stay()
            };
        }
    }
}

#[derive(Default)]
struct RecordingPushSink {
    delivered: Mutex<Vec<(OmniChannel, String, usize)>>,
}

impl relega_omni::OmniPushSink for RecordingPushSink {
    fn deliver_push<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> relega_omni::OmniFuture<'a, Result<(), String>> {
        let ch = peer.channel();
        let conv = peer.conversation_id.clone();
        let len = replies.len();
        self.delivered.lock().expect("lock").push((ch, conv, len));
        Box::pin(async move { Ok(()) })
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end Wave 1 integration test verifying DI, Grants, DurableHost, streams, push, BgManager, and media/reactions"
)]
async fn wave1_async_di_grants_durable_streams_push_bg_manager_and_media_work() {
    use relega_flow::{BgManager, BgUpdateMode};
    use relega_omni::{OmniAttachment, OmniStreamConfig, PushTarget};
    use relega_storage::{DynDurableHost, FileIdCache, MemoryDurableHost, SystemClock};

    let deps = AppDeps {
        pricing: PricingService {
            currency: String::from("EUR"),
        },
    };

    let bot = OmniBot::<OpsState, OpsCmd, AppDeps>::with_deps(deps)
        .dialog_with_deps(OpsDialog)
        .on_command_authorized(
            |_st, ctx, cmd| {
                let allowed =
                    !matches!(cmd, OpsCmd::Report) || ctx.peer().user == ChannelUserId::Telegram(1);
                let who = ctx.peer().user.canonical_id();
                async move { allowed.then_some(AdminProof { actor: who }) }
            },
            |st, ctx, _cmd| async move {
                ctx.reply("Access denied");
                st
            },
            |mut st, ctx, cmd, grant| async move {
                let pricing = ctx.res::<PricingService>();
                st.authorized_by = Some(grant.get().actor.clone());
                match cmd {
                    OpsCmd::Dash => {
                        ctx.open_dialog::<OpsDialog>();
                    }
                    OpsCmd::Report => {
                        ctx.stream_chunks(
                            "rep-1",
                            [
                                String::from("Revenue: "),
                                String::from("42 "),
                                pricing.0.currency.clone(),
                            ],
                            OmniStreamConfig {
                                max_batch_bytes: 4,
                                ..OmniStreamConfig::default()
                            },
                            ChannelOptions::default(),
                        );
                    }
                }
                st
            },
        )
        .on_media(|mut st, ctx, attachments, caption| async move {
            st.media_count += attachments.len();
            ctx.reply(format!(
                "media={} cap={}",
                st.media_count,
                caption.unwrap_or_default()
            ));
            st
        })
        .on_reaction(|mut st, ctx, _msg_id, emoji, added| async move {
            st.reactions.push((emoji.clone(), added));
            ctx.toast(format!("react:{emoji}:{added}"));
            st
        });

    let kv = MemoryStore::default();
    let durable = MemoryDurableHost::new(SystemClock);
    let file_cache = FileIdCache::new(kv.clone());
    let rt = Arc::new(
        OmniRuntime::new(bot, kv)
            .with_durable_host(DynDurableHost::new(durable.clone()), "omni-node-1", 1)
            .with_file_cache(file_cache),
    );

    let tg_sink = Arc::new(RecordingPushSink::default());
    let dc_sink = Arc::new(RecordingPushSink::default());
    rt.register_push_sink(OmniChannel::Telegram, tg_sink.clone());
    rt.register_push_sink(OmniChannel::Discord, dc_sink.clone());

    let admin_tg = ChannelPeer::telegram(10, 1);
    let guest_dc = ChannelPeer::discord(Some(5), 60, 2);

    // 1. Unauthorized user denied on /report
    let denied = rt
        .dispatch(guest_dc.clone(), OmniEvent::from_text("/report"), None)
        .await
        .expect("guest report");
    assert_eq!(denied.replies[0].to_web_json()["plain"], "Access denied");

    // 2. Authorized admin opens async DI dialog (`OpsDialog` with `view async:` and `Res<PricingService>`)
    let dash = rt
        .dispatch(admin_tg.clone(), OmniEvent::from_text("/dash"), None)
        .await
        .expect("admin dash");
    let OmniReply::Screen(screen) = &dash.replies[0] else {
        panic!("expected OpsDialog screen");
    };
    assert_eq!(screen.title, "Ops (EUR)");
    assert_eq!(dash.state.state.authorized_by.as_deref(), Some("tg:1"));

    // 3. Async action click in OpsDialog
    let rev1 = dash.state.dialog.as_ref().expect("dlg").revision;
    let refreshed = rt
        .dispatch(
            admin_tg.clone(),
            OmniEvent::from_action_id(format!("ops:home:ref@{rev1}")),
            None,
        )
        .await
        .expect("async refresh");
    assert_eq!(refreshed.state.state.banner, "refreshed-EUR");
    let rev2 = refreshed.state.dialog.as_ref().expect("dlg").revision;
    assert_eq!(rev2, rev1 + 1);

    // 4. BgManager proactive live-dialog update strictly through actor FIFO mailbox (bumps @rev!)
    let bg = BgManager::new(Arc::clone(&rt));
    let bg_res = bg
        .patch_state(
            refreshed.key.to_string(),
            Some("ops"),
            json!({ "banner": "bg-updated" }),
            BgUpdateMode::EditInPlace,
        )
        .await
        .expect("bg patch");
    assert!(bg_res.applied);
    assert_eq!(bg_res.new_revision, Some(rev2 + 1));
    let loaded_after_bg = rt.load_state(&refreshed.key).await.expect("load after bg");
    assert_eq!(loaded_after_bg.state.banner, "bg-updated");
    assert_eq!(
        tg_sink.delivered.lock().expect("lock").len(),
        1,
        "BgManager must proactively deliver the updated live dialog screen to the active channel"
    );

    // 5. Coalesced durable stream via DurableHost outbox
    let rep = rt
        .dispatch(admin_tg.clone(), OmniEvent::from_text("/report"), None)
        .await
        .expect("admin report");
    let OmniReply::Stream(spec) = &rep.replies[0] else {
        panic!("expected OmniReply::Stream");
    };
    assert_eq!(spec.final_text(), "Revenue: 42 EUR");
    assert!(spec.frames.len() >= 2);
    let addr = rep.key.storage_key();
    let pending = durable.outbox_for(&addr);
    assert!(
        pending.iter().any(|e| e.idempotent),
        "coalesced draft frames must be marked idempotent=true in DurableHost outbox"
    );

    // 6. Media & Reaction events
    let media_turn = rt
        .dispatch(
            admin_tg.clone(),
            OmniEvent::Media {
                attachments: vec![OmniAttachment::photo_bytes("chart.png", vec![1, 2, 3])],
                caption: Some(String::from("Q4")),
                thread_id: None,
            },
            None,
        )
        .await
        .expect("media");
    assert_eq!(media_turn.state.state.media_count, 1);

    let react_turn = rt
        .dispatch(
            admin_tg.clone(),
            OmniEvent::Reaction {
                message_id: String::from("42"),
                emoji: String::from("🔥"),
                added: true,
            },
            None,
        )
        .await
        .expect("reaction");
    assert_eq!(
        react_turn.state.state.reactions,
        vec![(String::from("🔥"), true)]
    );

    // 7. Link Discord peer and verify PushTarget::AllLinked & LastActive proactive FIFO push
    let link_res = rt
        .dispatch(admin_tg.clone(), OmniEvent::from_text("/link"), None)
        .await
        .expect("link");
    let code = link_res.replies[0].to_web_json()["plain"]
        .as_str()
        .expect("plain")
        .split_whitespace()
        .find(|w| w.starts_with("RLG-"))
        .expect("code")
        .to_owned();
    let linked_dc = rt
        .dispatch(
            guest_dc.clone(),
            OmniEvent::from_text(format!("/link {code}")),
            None,
        )
        .await
        .expect("link dc");
    assert_eq!(linked_dc.key, link_res.key);

    let pushed_last = rt
        .push(
            linked_dc.key.clone(),
            PushTarget::LastActive,
            vec![OmniReply::Text {
                text: OmniRichText::plain("Alert: CPU high"),
                options: ChannelOptions::default(),
            }],
        )
        .await
        .expect("push last active");
    assert_eq!(
        pushed_last
            .iter()
            .map(ChannelPeer::channel)
            .collect::<Vec<_>>(),
        vec![OmniChannel::Discord]
    );

    let pushed_all = rt
        .push(
            linked_dc.key.clone(),
            PushTarget::AllLinked,
            vec![OmniReply::Text {
                text: OmniRichText::plain("Broadcast"),
                options: ChannelOptions::default(),
            }],
        )
        .await
        .expect("push all linked");
    assert_eq!(pushed_all.len(), 2);
    assert_eq!(tg_sink.delivered.lock().expect("lock").len(), 2);
    assert_eq!(dc_sink.delivered.lock().expect("lock").len(), 2);

    // 8. Telemetry snapshot reflects channels, streams, linked accounts, and durable flag
    let snap = rt.channels_snapshot();
    assert!(snap.durable_enabled);
    assert!(!snap.streams.is_empty());
    assert!(!snap.linked_accounts.is_empty());
}
