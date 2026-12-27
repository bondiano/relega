//! Acceptance tests for E1 (`AC-E1.1`–`AC-E1.3`) and E2 (`AC-E2.1`–`AC-E2.5`)
//! exercised end-to-end through Example 10 (`relega-store`).

use std::future::ready;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_client::inline::{InlinePage, InlinePageError, InlineResults};
use relega_client::middleware::GetMeCache;
use relega_client::model::{
    InlineQueryResult, InlineQueryResultArticle, InlineQueryResultsButton, InputMessageContent,
    InputTextMessageContent, LabeledPrice, Message, PreCheckoutQuery, ShippingOption,
    SuccessfulPayment, Update,
};
use relega_client::payments::{
    FiatInvoice, INTERACTIVE_QUEUE_RULE, PaidMediaBuilder, PreCheckoutAnswer, ShippingAnswer,
    StarsInvoice,
};
use relega_client::reply::Reply;
use relega_client::requests::{
    AnswerInlineQuery, AnswerPreCheckoutQuery, AnswerShippingQuery, CreateInvoiceLink, GetMe,
    SendInvoice, SendMessage, SendPaidMedia,
};
use relega_client::target::ChatTarget;
use relega_client::{ClientError, Execute, Request as _};
use relega_core::bot::{Bot, Change, Context, Outcome, Plugin, Program};
use relega_core::deep_link::{
    DeepLink, DeepLinkError, DeepLinkKind, decode_payload_bytes, decode_payload_str,
    encode_payload_bytes, encode_payload_str, extract_start_payload,
};
use relega_core::router::{
    DeepLinkStart, MatchContext, Matcher as _, Router, deep_link_start, deep_link_start_for,
    pre_checkout_query,
};
use relega_core::scope::TurnScope;
use relega_core::session::by_user;
use relega_core::wait::wait_successful_payment;
use relega_sqlite::SqliteDurableHost;
use relega_storage::{EffectStatus, ReconcileAction};
use relega_store::{
    DurableStore, Order, OrderStatus, PaymentTurnOutcome, RefundStatus, StoreDeps, StoreError,
    StoreState, answer_catalog_inline_query, build_fiat_invoice, build_stars_invoice,
    build_stars_invoice_link, get_star_balance, get_star_transactions, send_paid_pack,
    set_star_subscription_canceled, store_plugin,
};
use relega_testing::factory::{self, Factory};
use relega_testing::mock::{
    self, StubAction, bool_response, interactive_response, ok_response, stateful_client, stub,
};
use relega_testing::{complete, conversation};
use relega_tokio::Registry;
use relega_tokio::queue::{QueueConfig, QueueRule, RequestQueue};
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::task::yield_now;
use tokio::time::{Instant, advance};

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-E1.1 deep-links, GetMe cache, alphabet/lengths, and auth-boundary verification"
)]
async fn ac_e1_1_deep_links_start_startgroup_startapp_get_me_alphabet_lengths_and_auth_boundary() {
    // Explicit username for all three link kinds.
    let s1 = DeepLink::new(DeepLinkKind::Start, "Shop_Bot", "a").expect("len 1");
    assert_eq!(s1.as_str(), "https://t.me/Shop_Bot?start=a");
    let sg = DeepLink::new(DeepLinkKind::StartGroup, "@Shop_Bot", "grp_42").expect("startgroup");
    assert_eq!(sg.as_str(), "https://t.me/Shop_Bot?startgroup=grp_42");
    let sa = DeepLink::new(DeepLinkKind::StartApp, "Shop_Bot", "app-9_Z").expect("startapp");
    assert_eq!(sa.as_str(), "https://t.me/Shop_Bot?startapp=app-9_Z");

    // Lengths 0, 1, 64, 65.
    assert_eq!(
        DeepLink::new(DeepLinkKind::Start, "Shop_Bot", ""),
        Err(DeepLinkError::EmptyPayload)
    );
    assert!(DeepLink::new(DeepLinkKind::Start, "Shop_Bot", &"A".repeat(64)).is_ok());
    assert_eq!(
        DeepLink::new(DeepLinkKind::Start, "Shop_Bot", &"A".repeat(65)),
        Err(DeepLinkError::PayloadTooLong { len: 65, max: 64 })
    );

    // Invalid alphabet & Unicode rejected.
    assert!(matches!(
        DeepLink::new(DeepLinkKind::Start, "Shop_Bot", "bad space"),
        Err(DeepLinkError::InvalidCharacter { .. })
    ));
    assert!(matches!(
        DeepLink::new(DeepLinkKind::Start, "Shop_Bot", "привет"),
        Err(DeepLinkError::InvalidCharacter { .. })
    ));

    // Base64url raw byte boundaries: 48 bytes -> 64 chars (OK), 49 bytes -> error.
    let raw48 = vec![0xAB_u8; 48];
    let encoded48 = encode_payload_bytes(&raw48).expect("48 raw bytes");
    assert_eq!(encoded48.len(), 64);
    assert_eq!(decode_payload_bytes(&encoded48).expect("decode 48"), raw48);
    let link48 = DeepLink::encoded_bytes(DeepLinkKind::Start, "Shop_Bot", &raw48).expect("link 48");
    assert_eq!(link48.payload(), encoded48);

    let raw49 = vec![0xCD_u8; 49];
    assert_eq!(
        encode_payload_bytes(&raw49),
        Err(DeepLinkError::PayloadTooLong { len: 49, max: 48 })
    );
    assert_eq!(
        DeepLink::encoded_bytes(DeepLinkKind::Start, "Shop_Bot", &raw49),
        Err(DeepLinkError::PayloadTooLong { len: 49, max: 48 })
    );

    // Unicode encoded payloads round-trip cleanly via base64url (`encode_payload_str` / `DeepLink::encoded_str`).
    let unicode_payload = "Заказ №42 🌊";
    let encoded_uni = encode_payload_str(unicode_payload).expect("unicode fits in 48 UTF-8 bytes");
    assert_eq!(
        decode_payload_str(&encoded_uni).expect("decode unicode"),
        unicode_payload
    );
    let link_uni = DeepLink::encoded_str(DeepLinkKind::Start, "Shop_Bot", unicode_payload)
        .expect("unicode link");
    assert_eq!(link_uni.payload(), encoded_uni);

    // Corrupted base64url input fails cleanly.
    assert_eq!(
        decode_payload_bytes("!!!not_base64!!!"),
        Err(DeepLinkError::InvalidCharacter { ch: '!' })
    );
    assert_eq!(
        decode_payload_bytes("a"),
        Err(DeepLinkError::CorruptedBase64Url)
    );

    // Extraction from `/start@bot payload` vs `/start@other_bot payload`, plus router `deep_link_start*` matchers.
    let f = Factory::default();
    let msg_ok = f.message(1, "/start@Shop_Bot sku_01");
    assert_eq!(
        extract_start_payload(&msg_ok, Some("shop_bot")),
        Some("sku_01")
    );
    let msg_other = f.message(2, "/start@Other_Bot sku_01");
    assert_eq!(extract_start_payload(&msg_other, Some("shop_bot")), None);

    let scope = TurnScope::new();
    let u_plain = f.text(2, "/start sku_01");
    let u_ok = f.text(3, "/start@Shop_Bot sku_01");
    let u_other = f.text(4, "/start@Other_Bot sku_01");
    assert_eq!(
        deep_link_start().extract(&MatchContext::new(&u_plain, &scope)),
        Some(DeepLinkStart(String::from("sku_01")))
    );
    assert_eq!(
        deep_link_start().extract(&MatchContext::new(&u_ok, &scope)),
        None
    );
    assert_eq!(
        deep_link_start_for("Shop_Bot").extract(&MatchContext::new(&u_ok, &scope)),
        Some(DeepLinkStart(String::from("sku_01")))
    );
    assert_eq!(
        deep_link_start_for("Shop_Bot").extract(&MatchContext::new(&u_other, &scope)),
        None
    );

    // `InlinePage::from_window` rejects `usize::MAX` offset overflow instead of looping forever.
    let overflow_items = vec![
        InlineQueryResult::Article(Box::new(InlineQueryResultArticle::new(
            "1",
            "A",
            InputMessageContent::Text(Box::new(InputTextMessageContent::new("a"))),
        ))),
        InlineQueryResult::Article(Box::new(InlineQueryResultArticle::new(
            "2",
            "B",
            InputMessageContent::Text(Box::new(InputTextMessageContent::new("b"))),
        ))),
    ];
    assert!(matches!(
        InlinePage::from_window(overflow_items, &usize::MAX.to_string(), 1),
        Err(InlinePageError::InvalidOffset { .. })
    ));

    // Username resolved via Client::with_get_me_cache (`getMe`).
    let (api, calls) = mock::interactive_client();
    let cached = api.with_get_me_cache(GetMeCache::new());
    let me = cached.execute(GetMe::new()).await.expect("getMe");
    let link_from_me = DeepLink::new(
        DeepLinkKind::StartApp,
        me.username.as_deref().expect("username"),
        "sku_01",
    )
    .expect("from getMe");
    assert_eq!(
        link_from_me.as_str(),
        "https://t.me/mock_bot?startapp=sku_01"
    );
    assert_eq!(calls.len(), 1);

    // Valid SKU in `/start sku_01` previews the item ONLY and never creates/grants an order!
    let (api2, calls2) = mock::interactive_client();
    let state = Arc::new(Mutex::new(StoreState::demo(3)));
    let deps = StoreDeps {
        api: api2,
        state: Arc::clone(&state),
        page_size: 10,
    };
    let bot = Bot::new(deps).plugin(store_plugin());
    conversation()
        .send("/start sku_01")
        .expect_reply_containing("Preview: Digital Pack #1")
        .run_with(&bot, || (), &calls2);
    assert!(
        state.lock().expect("state").orders.is_empty(),
        "deep link alone must never grant purchase or create paid orders"
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-E1.2/AC-E1.3 inline builders, pagination, edge offsets, and chosen_inline_result"
)]
async fn ac_e1_2_and_e1_3_inline_builders_pagination_and_chosen_result() {
    // 1. Ordered builders for article+desc, photo+caption, video, document, location, custom typed.
    let custom = InlineQueryResult::Article(Box::new(InlineQueryResultArticle::new(
        "custom-6",
        "Custom Article",
        InputMessageContent::Text(Box::new(InputTextMessageContent::new("Custom body"))),
    )));
    let results = InlineResults::new()
        .article_with_description("art-1", "Article", "Article desc", "Article text")
        .photo_with_caption(
            "pho-2",
            "https://example.com/p.jpg",
            "https://example.com/t.jpg",
            "Photo caption",
        )
        .video(
            "vid-3",
            "https://example.com/v.mp4",
            "video/mp4",
            "https://example.com/vt.jpg",
            "Demo Video",
        )
        .document(
            "doc-4",
            "Manual",
            "https://example.com/manual.pdf",
            "application/pdf",
        )
        .location("loc-5", 37.7749, -122.4194, "San Francisco")
        .result(custom);
    assert_eq!(results.len(), 6);

    let (api, calls) = mock::interactive_client();
    let req = InlinePage::from_offset(results, "", 10)
        .expect("page")
        .answer("iq-1")
        .personal(true)
        .cache_time(30)
        .button(InlineQueryResultsButton::new("Help").start_parameter("help"))
        .build();
    assert!(api.execute(req).await.expect("answerInlineQuery"));

    let snap = calls.snapshot();
    assert_eq!(snap.len(), 1);
    let body = &snap[0].body;
    assert_eq!(
        body.get("chat_id"),
        None,
        "inline query has no fabricated chat_id"
    );
    assert_eq!(body["is_personal"], true);
    assert_eq!(body["cache_time"], 30);
    assert_eq!(body["button"]["text"], "Help");
    let ids: Vec<&str> = body["results"]
        .as_array()
        .expect("results array")
        .iter()
        .map(|r| r["id"].as_str().expect("id"))
        .collect();
    assert_eq!(
        ids,
        ["art-1", "pho-2", "vid-3", "doc-4", "loc-5", "custom-6"]
    );
    assert_eq!(body["results"][0]["description"], "Article desc");
    assert_eq!(body["results"][1]["caption"], "Photo caption");

    // 2. InlinePage pagination (`AC-E1.3`):
    //    21 items by 10 -> 10, 10, 1 with next_offset = Some("10"), Some("20"), None.
    let make_results = |n: usize| -> Vec<InlineQueryResult> {
        let mut r = InlineResults::new();
        for i in 1..=n {
            r = r.article(format!("r{i}"), format!("Item {i}"), format!("Body {i}"));
        }
        r.into_vec()
    };
    let items_21 = make_results(21);
    let p1 = InlinePage::from_offset(items_21.clone(), "", 10).expect("page 1");
    assert_eq!(p1.items().len(), 10);
    assert_eq!(p1.next_offset(), Some("10"));
    let p2 = InlinePage::from_offset(items_21.clone(), "10", 10).expect("page 2");
    assert_eq!(p2.items().len(), 10);
    assert_eq!(p2.next_offset(), Some("20"));
    let p3 = InlinePage::from_offset(items_21.clone(), "20", 10).expect("page 3");
    assert_eq!(p3.items().len(), 1);
    assert_eq!(p3.next_offset(), None);

    //    20 items by 10 -> 10, 10 with NO next_offset on page 2 (no extra empty fetch!).
    let items_20 = make_results(20);
    let e1 = InlinePage::from_offset(items_20.clone(), "", 10).expect("20 p1");
    assert_eq!(e1.next_offset(), Some("10"));
    let e2 = InlinePage::from_offset(items_20, "10", 10).expect("20 p2");
    assert_eq!(e2.items().len(), 10);
    assert_eq!(e2.next_offset(), None);

    //    Edge cases: garbage, negative, OOB, invalid page_size (0 or >50).
    assert_eq!(
        InlinePage::from_offset(items_21.clone(), "not-a-number", 10),
        Err(InlinePageError::InvalidOffset {
            raw: String::from("not-a-number")
        })
    );
    assert_eq!(
        InlinePage::from_offset(items_21.clone(), "-5", 10),
        Err(InlinePageError::InvalidOffset {
            raw: String::from("-5")
        })
    );
    let oob = InlinePage::from_offset(items_21.clone(), "999", 10).expect("OOB empty final page");
    assert!(oob.items().is_empty());
    assert_eq!(oob.next_offset(), None);
    assert_eq!(
        InlinePage::from_offset(items_21.clone(), "", 0),
        Err(InlinePageError::InvalidPageSize { size: 0, max: 50 })
    );
    assert_eq!(
        InlinePage::from_offset(items_21, "", 51),
        Err(InlinePageError::InvalidPageSize { size: 51, max: 50 })
    );

    //    Through real store router + chosen_inline_result (`AC-E1.2` + `AC-E1.3`).
    let (api_store, calls_store) = mock::interactive_client();
    let state = Arc::new(Mutex::new(StoreState::demo(20))); // 20 XTR + 1 hoodie = 21 items!
    let deps = StoreDeps {
        api: api_store.clone(),
        state: Arc::clone(&state),
        page_size: 10,
    };
    let bot = Bot::new(deps).plugin(store_plugin());
    let f = Factory::default();
    conversation()
        .send_update(f.inline_query_with_offset(1, "", ""))
        .send_update(f.inline_query_with_offset(2, "", "10"))
        .send_update(f.inline_query_with_offset(3, "", "20"))
        .send_update(f.chosen_inline_result(4, "sku_01", ""))
        .run_with(&bot, || (), &calls_store);
    let snap = calls_store.snapshot();
    assert_eq!(snap.len(), 3);
    assert_eq!(
        snap[0].body["results"]
            .as_array()
            .expect("page 0 results")
            .len(),
        10
    );
    assert_eq!(snap[0].body["next_offset"], "10");
    assert_eq!(
        snap[1].body["results"]
            .as_array()
            .expect("page 1 results")
            .len(),
        10
    );
    assert_eq!(snap[1].body["next_offset"], "20");
    assert_eq!(
        snap[2].body["results"]
            .as_array()
            .expect("page 2 results")
            .len(),
        1
    );
    assert_eq!(snap[2].body.get("next_offset"), None);
    assert_eq!(state.lock().expect("state").chosen_results, vec!["sku_01"]);

    // Verify 51-result AnswerInlineQuery is rejected pre-send before transport.
    let too_many = make_results(51);
    let invalid_req = AnswerInlineQuery::new("iq-overflow", too_many);
    assert!(invalid_req.validate().is_err());
    let catalog = state.lock().expect("state").catalog.clone();
    let iq = f.inline_query(9, "").inline_query.expect("inline_query");
    let _ = answer_catalog_inline_query(&api_store, &catalog, &iq, 51)
        .await
        .expect_err("page size 51 rejected");
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-E2.1/AC-E2.2 invoice builders, links, and shipping validation"
)]
async fn ac_e2_1_and_e2_2_invoices_links_and_shipping_validation() {
    let (api, calls) = mock::interactive_client();
    let state = StoreState::demo(1);
    let stars_item = &state.catalog[0];

    // SendInvoice -> Message; CreateInvoiceLink -> String (distinct return types!).
    let send_stars: SendInvoice = build_stars_invoice(42, stars_item, "ord_stars_1");
    let sent_msg: Message = api.execute(send_stars).await.expect("sendInvoice XTR");
    assert_eq!(sent_msg.chat.id, 42);

    let link_req: CreateInvoiceLink = build_stars_invoice_link(stars_item, "ord_stars_1");
    let link_url: String = api.execute(link_req).await.expect("createInvoiceLink XTR");
    assert!(link_url.starts_with("https://t.me/"));

    // Fiat invoice with multi-price minor units, photo, tips, contacts, provider_data, shipping, start_parameter, keyboard.
    let fiat_req = build_fiat_invoice(42, "stripe:test_token", "ord_fiat_1");
    let fiat_msg: Message = api.execute(fiat_req).await.expect("sendInvoice USD");
    assert_eq!(fiat_msg.chat.id, 42);

    let snap = calls.snapshot();
    assert_eq!(snap[0].method, "sendInvoice");
    assert_eq!(snap[0].body["currency"], "XTR");
    assert_eq!(snap[0].body.get("provider_token"), None);
    assert_eq!(
        snap[0].body["prices"].as_array().expect("xtr prices").len(),
        1
    );

    assert_eq!(snap[1].method, "createInvoiceLink");
    assert_eq!(snap[1].body["currency"], "XTR");
    assert_eq!(snap[1].body.get("provider_token"), None);

    assert_eq!(snap[2].method, "sendInvoice");
    assert_eq!(snap[2].body["currency"], "USD");
    assert_eq!(snap[2].body["provider_token"], "stripe:test_token");
    assert_eq!(
        snap[2].body["prices"]
            .as_array()
            .expect("fiat prices")
            .len(),
        2
    );
    assert_eq!(snap[2].body["max_tip_amount"], 2000);
    assert_eq!(
        snap[2].body["suggested_tip_amounts"],
        json!([200, 500, 1000])
    );
    assert_eq!(snap[2].body["need_name"], true);
    assert_eq!(snap[2].body["need_phone_number"], true);
    assert_eq!(snap[2].body["need_email"], true);
    assert_eq!(snap[2].body["need_shipping_address"], true);
    assert_eq!(snap[2].body["is_flexible"], true);
    assert_eq!(snap[2].body["start_parameter"], "hoodie_checkout");
    assert!(snap[2].body["photo_url"].is_string());
    assert!(snap[2].body["provider_data"].is_string());
    assert!(snap[2].body["reply_markup"]["inline_keyboard"].is_array());

    // Pre-send validation rejects invalid XTR invoices (provider_token set or !=1 price) before transport.
    let bad_xtr_token = SendInvoice::new(
        42,
        "Bad",
        "Bad",
        "p",
        "XTR",
        vec![LabeledPrice::new("One", 10)],
    )
    .provider_token("forbidden");
    assert!(matches!(
        api.execute(bad_xtr_token).await,
        Err(ClientError::InvalidRequest { .. })
    ));
    let bad_xtr_multi = SendInvoice::new(
        42,
        "Bad",
        "Bad",
        "p",
        "XTR",
        vec![LabeledPrice::new("A", 5), LabeledPrice::new("B", 5)],
    );
    assert!(matches!(
        api.execute(bad_xtr_multi).await,
        Err(ClientError::InvalidRequest { .. })
    ));
    // Non-positive XTR amount, missing fiat provider_token, and invalid SendPaidMedia also fail pre-send!
    let bad_xtr_zero = SendInvoice::new(
        10,
        "Zero",
        "Zero stars",
        "p0",
        "XTR",
        vec![LabeledPrice::new("Free", 0)],
    );
    assert!(matches!(
        api.execute(bad_xtr_zero).await,
        Err(ClientError::InvalidRequest { .. })
    ));
    let bad_fiat_no_token = SendInvoice::new(
        10,
        "Fiat",
        "Missing token",
        "pf",
        "USD",
        vec![LabeledPrice::new("Item", 500)],
    );
    assert!(matches!(
        api.execute(bad_fiat_no_token).await,
        Err(ClientError::InvalidRequest { .. })
    ));
    let bad_paid_zero = SendPaidMedia::new(10, 0, vec![]);
    assert!(matches!(
        api.execute(bad_paid_zero).await,
        Err(ClientError::InvalidRequest { .. })
    ));
    // FiatInvoice::Debug MUST redact provider_token!
    let secret_fiat = FiatInvoice::new(
        "Item",
        "Desc",
        "p",
        "LIVE_SECRET_PROVIDER_TOKEN",
        "USD",
        vec![LabeledPrice::new("Item", 100)],
    );
    assert!(
        !format!("{secret_fiat:?}").contains("LIVE_SECRET_PROVIDER_TOKEN"),
        "FiatInvoice Debug must redact provider_token"
    );
    assert_eq!(
        calls.len(),
        3,
        "invalid invoices/paid media must not hit transport"
    );

    // Verify `Reply::invoice` and `Reply::paid_media` (`AC-P5.1` M5 extension).
    let reply = Reply::new(&api, ChatTarget::new(10).message_thread_id(55));
    let inv_msg = reply
        .invoice(StarsInvoice::new("Pack", "Desc", "ord_r", "Pack", 25).to_send_invoice(10))
        .await
        .expect("reply invoice");
    assert_eq!(inv_msg.chat.id, 10);
    let pm_msg = reply
        .paid_media(
            PaidMediaBuilder::new(15)
                .photo("ph_1")
                .payload("pm_r")
                .to_request(10),
        )
        .await
        .expect("reply paid media");
    assert_eq!(pm_msg.chat.id, 10);
    assert_eq!(calls.len(), 5);

    // AC-E2.2: Shipping query answers (ok with tariffs vs reject with reason) + pre-send invalid combo rejection.
    assert!(
        ShippingAnswer::ok("sq-empty", vec![]).is_err(),
        "ok: true with empty shipping options must fail pre-send"
    );
    let valid_ship = ShippingAnswer::ok(
        "sq-1",
        vec![ShippingOption::new(
            "std",
            "Standard",
            vec![LabeledPrice::new("Post", 500)],
        )],
    )
    .expect("valid shipping ok");
    assert!(api.execute(valid_ship).await.expect("valid shipping ok"));

    let reject_ship =
        ShippingAnswer::reject("sq-2", "Out of delivery zone").expect("valid rejection");
    assert!(
        api.execute(reject_ship)
            .await
            .expect("valid shipping reject")
    );

    // Invalid combinations rejected pre-send before transport!
    let bad_ship_ok_with_err =
        AnswerShippingQuery::new("sq-3", true).error_message("contradiction");
    assert!(matches!(
        api.execute(bad_ship_ok_with_err).await,
        Err(ClientError::InvalidRequest { .. })
    ));
    let bad_ship_false_no_err = AnswerShippingQuery::new("sq-4", false);
    assert!(matches!(
        api.execute(bad_ship_false_no_err).await,
        Err(ClientError::InvalidRequest { .. })
    ));
    assert_eq!(
        calls.len(),
        7,
        "invalid AnswerShippingQuery must not hit transport"
    );

    // Mutually exclusive PreCheckoutQuery validation too.
    let bad_pcq = AnswerPreCheckoutQuery::new("pcq-bad", true).error_message("nope");
    assert!(matches!(
        api.execute(bad_pcq).await,
        Err(ClientError::InvalidRequest { .. })
    ));
    let bad_pcq2 = AnswerPreCheckoutQuery::new("pcq-bad-2", false);
    assert!(matches!(
        api.execute(bad_pcq2).await,
        Err(ClientError::InvalidRequest { .. })
    ));
    assert_eq!(calls.len(), 7);
}

#[tokio::test(start_paused = true)]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-E2.3 pre_checkout_query priority under true C6 bulk saturation, all 5 validation axes, active wait, and wait expiration"
)]
async fn ac_e2_3_pre_checkout_during_payment_wait_within_10s_under_c6_bulk_saturation() {
    struct PayWaitPlugin<A> {
        payment_seen: Arc<Mutex<Vec<String>>>,
        _api: PhantomData<fn() -> A>,
    }

    impl<A> Plugin<(), StoreError<ClientError<serde_json::Error>>, StoreDeps<A>, Update>
        for PayWaitPlugin<A>
    where
        A: Clone + Send + Sync + 'static,
    {
        fn handle(
            &self,
            ctx: Context<'_, (), StoreDeps<A>, Update>,
        ) -> impl Future<Output = Result<Change<()>, StoreError<ClientError<serde_json::Error>>>> + Send
        {
            if ctx
                .update
                .message
                .as_deref()
                .and_then(|m| m.text.as_deref())
                == Some("/pay")
            {
                let seen = Arc::clone(&self.payment_seen);
                ctx.wait().arm::<StoreError<ClientError<serde_json::Error>>>(
                    wait_successful_payment("ord_fast_1", "XTR", 10)
                        .then(
                            move |payment: SuccessfulPayment,
                                  _next_ctx: Context<'_, (), StoreDeps<A>, Update>| {
                                seen.lock()
                                    .expect("seen")
                                    .push(payment.telegram_payment_charge_id);
                                ready(Ok(Change::Handled))
                            },
                        )
                        .timeout(Duration::from_secs(30)),
                );
                return ready(Ok(Change::Handled));
            }
            ready(Ok(Change::Pass))
        }
    }

    let (mock_api, calls) = mock::interactive_client();
    // Genuine bulk saturation: `bulk` is capped at 2 req/1s while `interactive` gets 10 req/1s
    // (overall_rate 10 req/s). Flooding 24 bulk messages queues >11 seconds of bulk backlog!
    let queue_cfg = QueueConfig::telegram()
        .rules([
            QueueRule::new(INTERACTIVE_QUEUE_RULE, 10, Duration::from_secs(1), 1),
            QueueRule::new("bulk", 2, Duration::from_secs(1), 10),
        ])
        .overall_rate(Some(10))
        .per_chat(None);
    let queued = mock_api.with_transformer(RequestQueue::new(queue_cfg));

    let state = Arc::new(Mutex::new(StoreState::demo(3)));
    {
        let mut st = state.lock().expect("state");
        st.create_pending_order("ord_fast_1", 100, 100, "sku_01");
        // Prepare a second order whose SKU will go out of stock (`stock = 0`) to test availability!
        st.create_pending_order("ord_oos", 100, 100, "sku_02");
        st.catalog[1].stock = 0;
    }

    // Flood 24 Bulk sends into the queue right before checkout (at 2/s this takes >= 11s!).
    let bulk_done = Arc::new(AtomicUsize::new(0));
    let mut bulk_tasks = Vec::new();
    for i in 0..24_i64 {
        let q = queued.clone();
        let done = Arc::clone(&bulk_done);
        bulk_tasks.push(tokio::spawn(async move {
            let res = q
                .execute(SendMessage::new(1000 + i, format!("newsletter #{i}")).with_rule("bulk"))
                .await;
            if res.is_ok() {
                done.fetch_add(1, Ordering::SeqCst);
            }
            res
        }));
    }
    for _ in 0..5 {
        yield_now().await;
    }

    // Exercise the REAL shipped `store_plugin()` mounted alongside `PayWaitPlugin`!
    let payment_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let bot = Bot::new(StoreDeps {
        api: queued.clone(),
        state: Arc::clone(&state),
        page_size: 10,
    })
    .plugin((
        PayWaitPlugin {
            payment_seen: Arc::clone(&payment_seen),
            _api: PhantomData,
        },
        store_plugin(),
    ));
    let actors = Registry::new(bot, || ())
        .session_key(by_user)
        .start()
        .expect("actors");

    let f = Factory {
        user_id: 100,
        chat_id: 100,
        ..Factory::default()
    };

    // Start `/pay` turn (arms non-blocking `wait_successful_payment`).
    assert_eq!(
        actors
            .try_dispatch(f.text(1, "/pay"))
            .expect("admit /pay")
            .await
            .expect("armed"),
        Outcome::Handled
    );

    // Test ALL 5 pre-checkout validation axes: unknown order, wrong buyer, wrong amount,
    // wrong currency, out-of-stock (availability), plus valid approval!
    let bad_order = f.pre_checkout_query(2, "XTR", 10, "ord_unknown");
    let bad_buyer = Factory {
        user_id: 999,
        ..f.clone()
    }
    .pre_checkout_query(3, "XTR", 10, "ord_fast_1");
    let bad_amount = f.pre_checkout_query(4, "XTR", 999, "ord_fast_1");
    let bad_currency = f.pre_checkout_query(5, "USD", 10, "ord_fast_1");
    let bad_stock = f.pre_checkout_query(6, "XTR", 20, "ord_oos");
    let ok_pcq = f.pre_checkout_query(7, "XTR", 10, "ord_fast_1");

    let bad_order_id = bad_order
        .pre_checkout_query
        .as_deref()
        .expect("pcq")
        .id
        .clone();
    let bad_buyer_id = bad_buyer
        .pre_checkout_query
        .as_deref()
        .expect("pcq")
        .id
        .clone();
    let bad_amount_id = bad_amount
        .pre_checkout_query
        .as_deref()
        .expect("pcq")
        .id
        .clone();
    let bad_currency_id = bad_currency
        .pre_checkout_query
        .as_deref()
        .expect("pcq")
        .id
        .clone();
    let bad_stock_id = bad_stock
        .pre_checkout_query
        .as_deref()
        .expect("pcq")
        .id
        .clone();
    let ok_pcq_id = ok_pcq
        .pre_checkout_query
        .as_deref()
        .expect("pcq")
        .id
        .clone();

    let t0 = Instant::now();
    let tickets = [
        actors.try_dispatch(bad_order).expect("bad order"),
        actors.try_dispatch(bad_buyer).expect("bad buyer"),
        actors.try_dispatch(bad_amount).expect("bad amount"),
        actors.try_dispatch(bad_currency).expect("bad currency"),
        actors.try_dispatch(bad_stock).expect("bad stock"),
        actors.try_dispatch(ok_pcq).expect("ok pcq"),
    ];

    // Advance virtual clock only 2 seconds: all 6 interactive pre_checkout answers MUST finish
    // well inside the 10-second window while >= 16 bulk messages are STILL queued behind bulk's 2 req/s cap!
    for _ in 0..20 {
        advance(Duration::from_millis(100)).await;
        yield_now().await;
    }
    for ticket in tickets {
        assert_eq!(ticket.await.expect("pcq done"), Outcome::Handled);
    }
    let pcq_elapsed = t0.elapsed();
    assert!(
        pcq_elapsed < Duration::from_secs(10),
        "pre_checkout_query exceeded 10s deadline under bulk saturation: {pcq_elapsed:?}"
    );
    let completed_bulk = bulk_done.load(Ordering::SeqCst);
    assert!(
        completed_bulk <= 8,
        "bulk tier must STILL be genuinely saturated while interactive pre_checkout finished (bulk completed: {completed_bulk}/24)"
    );

    // Verify all 5 rejection axes returned ok=false with error_message, and #6 approved!
    // Look up by `pre_checkout_query_id` since user 999 runs concurrently with user 100.
    let pcq_calls: Vec<_> = calls
        .snapshot()
        .into_iter()
        .filter(|c| c.method == "answerPreCheckoutQuery")
        .collect();
    assert_eq!(pcq_calls.len(), 6);
    for (qid, expected_sub) in [
        (bad_order_id.as_str(), "unknown order"),
        (bad_buyer_id.as_str(), "another buyer"),
        (bad_amount_id.as_str(), "Amount"),
        (bad_currency_id.as_str(), "Currency"),
        (bad_stock_id.as_str(), "out of stock"),
    ] {
        let call = pcq_calls
            .iter()
            .find(|c| c.body["pre_checkout_query_id"] == qid)
            .expect("matching rejection call");
        assert_eq!(call.body["ok"], false, "qid {qid}");
        let msg = call.body["error_message"].as_str().expect("error_message");
        assert!(
            msg.to_ascii_lowercase()
                .contains(&expected_sub.to_ascii_lowercase()),
            "qid {qid}: expected {expected_sub:?} in {msg:?}"
        );
    }
    let ok_call = pcq_calls
        .iter()
        .find(|c| c.body["pre_checkout_query_id"] == ok_pcq_id)
        .expect("matching ok call");
    assert_eq!(ok_call.body["ok"], true);
    assert_eq!(ok_call.body.get("error_message"), None);

    // Approving pre_checkout_query NEVER fulfilled the order yet!
    assert!(payment_seen.lock().expect("seen").is_empty());

    // 2. AC-E2.4 part 1: Mismatched payload or mismatched amount MUST NOT close the payment wait!
    let wrong_payload = f.successful_payment(8, "XTR", 10, "ord_other", "chg_wrong1", "p1");
    let wrong_amount = f.successful_payment(9, "XTR", 99, "ord_fast_1", "chg_wrong2", "p2");
    assert_eq!(
        actors
            .try_dispatch(wrong_payload)
            .expect("wrong payload")
            .await
            .expect("ok"),
        Outcome::Unmatched
    );
    assert_eq!(
        actors
            .try_dispatch(wrong_amount)
            .expect("wrong amount")
            .await
            .expect("ok"),
        Outcome::Unmatched
    );
    assert!(
        payment_seen.lock().expect("seen").is_empty(),
        "mismatched successful_payment must keep wait open"
    );

    // 3. Matching successful_payment completes the wait!
    let valid_payment = f.successful_payment(10, "XTR", 10, "ord_fast_1", "chg_real_77", "p7");
    assert_eq!(
        actors
            .try_dispatch(valid_payment)
            .expect("valid payment")
            .await
            .expect("ok"),
        Outcome::Handled
    );
    assert_eq!(*payment_seen.lock().expect("seen"), vec!["chg_real_77"]);

    // 4. Payment wait EXPIRATION under virtual clock: arm `/pay`, advance 31s (> 30s timeout),
    //    then deliver a late `successful_payment` -> expired wait does NOT fire!
    assert_eq!(
        actors
            .try_dispatch(f.text(11, "/pay"))
            .expect("arm second wait")
            .await
            .expect("armed"),
        Outcome::Handled
    );
    advance(Duration::from_secs(31)).await;
    yield_now().await;
    let late_payment = f.successful_payment(12, "XTR", 10, "ord_fast_1", "chg_expired", "p12");
    let _ = actors
        .try_dispatch(late_payment)
        .expect("late payment")
        .await
        .expect("ok");
    assert_eq!(
        *payment_seen.lock().expect("seen"),
        vec!["chg_real_77"],
        "expired payment wait must not fire on late payment"
    );

    for t in bulk_tasks {
        t.abort();
    }
    let _ = actors.shutdown(Duration::from_secs(1)).await;
    let _router = Router::<(), (), ()>::new().on(pre_checkout_query, |_: PreCheckoutQuery| async {
        Ok(Change::Handled)
    });
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-E2.4/AC-E2.5 durable SQLite fulfillment, duplicate charge, Unknown outbox, refunds, and paid media"
)]
async fn ac_e2_4_and_e2_5_durable_fulfillment_duplicate_charge_unknown_effect_refunds_and_paid_media()
 {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("store_e2.sqlite3");

    let host = SqliteDurableHost::open(&db_path).expect("open sqlite");
    let store = DurableStore::open(host, "store:main", "worker-1", 1).expect("open store");

    let order = Order {
        payload: String::from("ord_stars_42"),
        buyer_id: 500,
        chat_id: 500,
        sku: String::from("sku_01"),
        currency: String::from("XTR"),
        expected_amount: 100,
        status: OrderStatus::Pending,
    };
    store
        .register_order("ord:create:42", order)
        .expect("register pending order");

    let payment: SuccessfulPayment = serde_json::from_value(json!({
        "currency": "XTR",
        "total_amount": 100,
        "invoice_payload": "ord_stars_42",
        "telegram_payment_charge_id": "tg_charge_999",
        "provider_payment_charge_id": "prov_999"
    }))
    .expect("payment");

    // 1. Foreign buyer / wrong amount leave order Pending!
    let foreign = store
        .process_successful_payment(100, 999, &payment)
        .expect("foreign");
    assert_eq!(
        foreign,
        PaymentTurnOutcome::Mismatch {
            reason: "foreign_buyer"
        }
    );
    let mut wrong_amt = payment.clone();
    wrong_amt.total_amount = 50;
    let amt_mismatch = store
        .process_successful_payment(101, 500, &wrong_amt)
        .expect("amt mismatch");
    assert_eq!(
        amt_mismatch,
        PaymentTurnOutcome::Mismatch {
            reason: "amount_mismatch"
        }
    );
    assert_eq!(store.load_snapshot().expect("snap").fulfillment_count, 0);

    // 2. First valid delivery (update_id = 200) commits fulfillment + notification intent atomically!
    let first = store
        .process_successful_payment(200, 500, &payment)
        .expect("fulfill");
    let effect_id = match first {
        PaymentTurnOutcome::Fulfilled {
            payload,
            charge_id,
            effect_id,
        } => {
            assert_eq!(payload, "ord_stars_42");
            assert_eq!(charge_id, "tg_charge_999");
            effect_id
        }
        other => panic!("expected Fulfilled, got {other:?}"),
    };

    // 3. Second delivery of the SAME charge_id under a DIFFERENT update_id (201) ->
    //    exact-once fulfillment (count stays 1, still only 1 outbox notification)!
    let dup = store
        .process_successful_payment(201, 500, &payment)
        .expect("duplicate charge under second update_id");
    assert_eq!(
        dup,
        PaymentTurnOutcome::DuplicateCharge {
            charge_id: String::from("tg_charge_999")
        }
    );
    let snap = store.load_snapshot().expect("snap");
    assert_eq!(snap.fulfillment_count, 1);
    assert_eq!(
        snap.orders["ord_stars_42"].status,
        OrderStatus::Paid {
            charge_id: String::from("tg_charge_999")
        }
    );
    assert_eq!(
        store
            .host()
            .outbox_for("store:main")
            .expect("effects")
            .len(),
        1,
        "duplicate charge must not enqueue a second notification effect"
    );

    // 4a. Restart AFTER recording receipt and BEFORE sending notification (`AC-E2.4`):
    //     notification stays Pending across restart, then delivers cleanly (or enters Unknown on drop)!
    drop(store);
    let reopened_before_send = SqliteDurableHost::open(&db_path).expect("reopen before send");
    let store_pre =
        DurableStore::open(reopened_before_send, "store:main", "worker-1b", 2).expect("reclaim 1b");
    let pending_before_send = store_pre
        .host()
        .outbox_for("store:main")
        .expect("outbox before send");
    assert_eq!(pending_before_send.len(), 1);
    assert_eq!(pending_before_send[0].status, EffectStatus::Pending);

    // 4b. Notification response dropped -> ONLY effect enters EffectStatus::Unknown;
    //     order remains Paid after restart & replay!
    let (drop_api, drop_calls) = stub()
        .on_method("sendMessage", StubAction::DropConnection)
        .build();
    let eff_status = store_pre
        .dispatch_next_notification(&drop_api)
        .await
        .expect("dispatch dropped");
    assert_eq!(eff_status, Some(EffectStatus::Unknown));
    assert_eq!(drop_calls.len(), 1);
    drop(store_pre);

    // Restart SQLite host & replay same charge_id under update_id = 202.
    let reopened = SqliteDurableHost::open(&db_path).expect("reopen sqlite");
    let store2 = DurableStore::open(reopened, "store:main", "worker-2", 3).expect("reclaim");
    let after_restart = store2.load_snapshot().expect("snap after restart");
    assert_eq!(after_restart.fulfillment_count, 1);
    assert_eq!(
        after_restart.orders["ord_stars_42"].status,
        OrderStatus::Paid {
            charge_id: String::from("tg_charge_999")
        }
    );
    let effects_after = store2.host().outbox_for("store:main").expect("effects");
    assert_eq!(effects_after.len(), 1);
    assert_eq!(Some(effects_after[0].id.clone()), effect_id);
    assert_eq!(effects_after[0].status, EffectStatus::Unknown);

    let replay = store2
        .process_successful_payment(202, 500, &payment)
        .expect("replay after restart");
    assert_eq!(
        replay,
        PaymentTurnOutcome::DuplicateCharge {
            charge_id: String::from("tg_charge_999")
        }
    );
    assert_eq!(store2.load_snapshot().expect("snap").fulfillment_count, 1);

    // Operator reconciles the ambiguous notification outbox effect so subsequent store effects can proceed.
    assert_eq!(
        store2
            .host()
            .reconcile_unknown(
                &effects_after[0].id,
                ReconcileAction::ConfirmDelivered,
                true
            )
            .expect("reconcile notification"),
        EffectStatus::Delivered
    );

    // 5. AC-E2.5: Balance, history, repeated Stars refund seeing current status, subscriptions,
    //    and sendPaidMedia + purchased_paid_media payload binding!
    let (ops_api, ops_calls) = stateful_client(|call, index| match call.method {
        "getMyStarBalance" => ok_response(json!({ "amount": 2500, "nanostar_amount": 50 })),
        "getStarTransactions" => ok_response(json!({
            "transactions": [{
                "id": "tx_1",
                "amount": 100,
                "date": 1_700_000_000,
                "source": {
                    "type": "user",
                    "transaction_type": "invoice_payment",
                    "user": { "id": 500, "is_bot": false, "first_name": "Buyer" },
                    "invoice_payload": "ord_stars_42"
                }
            }]
        })),
        "refundStarPayment" | "editUserStarSubscription" => bool_response(),
        _ => interactive_response(call, index),
    });

    let balance = get_star_balance(&ops_api).await.expect("balance");
    assert_eq!(balance.amount, 2500);

    let history = get_star_transactions(&ops_api, Some(0), Some(10))
        .await
        .expect("history");
    assert_eq!(history.transactions.len(), 1);
    assert_eq!(history.transactions[0].id, "tx_1");

    // First refund completes via Telegram; repeated refund observes AlreadyRefunded without calling Telegram again!
    let r1 = store2
        .refund_stars(&ops_api, "ref:1", 500, "tg_charge_999")
        .await
        .expect("refund 1");
    assert_eq!(r1, RefundStatus::Completed);
    let r2 = store2
        .refund_stars(&ops_api, "ref:2", 500, "tg_charge_999")
        .await
        .expect("refund 2");
    assert_eq!(r2, RefundStatus::AlreadyRefunded);
    let refund_api_calls = ops_calls
        .snapshot()
        .into_iter()
        .filter(|c| c.method == "refundStarPayment")
        .count();
    assert_eq!(
        refund_api_calls, 1,
        "repeated refund must observe persisted status"
    );
    assert_eq!(
        store2.load_snapshot().expect("snap").orders["ord_stars_42"].status,
        OrderStatus::Refunded {
            charge_id: String::from("tg_charge_999")
        }
    );

    // Lost response on `refundStarPayment`: commits intent BEFORE sending, transitions to
    // `RefundStatus::Unknown`, and repeated refund observes `Unknown` with ZERO second RPC!
    let (drop_ref_api, drop_ref_calls) = stub()
        .on_method("refundStarPayment", StubAction::DropConnection)
        .build();
    let unk1 = store2
        .refund_stars(&drop_ref_api, "ref:unk:1", 500, "tg_charge_lost")
        .await
        .expect("unknown refund");
    assert_eq!(unk1, RefundStatus::Unknown);
    let unk2 = store2
        .refund_stars(&drop_ref_api, "ref:unk:2", 500, "tg_charge_lost")
        .await
        .expect("repeat observes unknown");
    assert_eq!(unk2, RefundStatus::Unknown);
    assert_eq!(
        drop_ref_calls.len(),
        1,
        "lost-response refund must NOT issue a blind second refundStarPayment"
    );

    // Stars subscription management.
    assert!(
        set_star_subscription_canceled(&ops_api, 500, "tg_sub_1", true)
            .await
            .expect("cancel sub")
    );

    // Paid media send + `purchased_paid_media` payload binding.
    let paid_msg = send_paid_pack(
        &ops_api,
        500,
        50,
        "photo_secret_file_id",
        "pack_vip_2026",
        "VIP Album",
    )
    .await
    .expect("sendPaidMedia");
    assert_eq!(paid_msg.chat.id, 500);
    let send_paid_call = ops_calls
        .snapshot()
        .into_iter()
        .find(|c| c.method == "sendPaidMedia")
        .expect("sendPaidMedia recorded");
    assert_eq!(send_paid_call.body["star_count"], 50);
    assert_eq!(send_paid_call.body["payload"], "pack_vip_2026");

    // Verify purchased_paid_media routes and binds the exact payload!
    let (pm_api, pm_calls) = mock::interactive_client();
    let pm_state = Arc::new(Mutex::new(StoreState::demo(1)));
    let pm_bot = Bot::new(StoreDeps {
        api: pm_api,
        state: Arc::clone(&pm_state),
        page_size: 10,
    })
    .plugin(store_plugin());
    let f = Factory {
        user_id: 500,
        chat_id: 500,
        ..Factory::default()
    };
    conversation()
        .send_update(f.purchased_paid_media(900, "pack_vip_2026"))
        .run_with(&pm_bot, || (), &pm_calls);
    assert_eq!(
        pm_state.lock().expect("state").unlocked_media,
        vec![(500, String::from("pack_vip_2026"))]
    );

    // Silence unused imports if any helper is verified directly.
    let _: Value = json!({
        "bot": factory::bot(1).id,
        "paid_builder_star_count": PaidMediaBuilder::new(5).photo("p").to_request(1).star_count,
        "stars_builder": StarsInvoice::new("T", "D", "P", "L", 1).to_invoice_link().currency,
        "pcq_approve": PreCheckoutAnswer::ok("id").ok,
    });
    let _ = complete(async { 1 });
}
