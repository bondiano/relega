//! Offline-verified Telegram Store bot demonstrating deep links, paginated
//! inline search, Telegram Stars and fiat invoices, priority-queued
//! `pre_checkout_query` validation, SQLite durable idempotent fulfillment,
//! Stars post-payment operations, and paid media.

use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_client::inline::{InlinePage, InlinePageError, InlineResults};
use relega_client::model::{
    ChosenInlineResult, InlineKeyboardButton, InlineKeyboardMarkup, InlineQuery,
    InlineQueryResultsButton, LabeledPrice, Message, PaidMediaPurchased, PreCheckoutQuery,
    ShippingOption, ShippingQuery, StarAmount, StarTransactions, SuccessfulPayment, Update,
};
use relega_client::payments::{
    FiatInvoice, PaidMediaBuilder, PreCheckoutAnswer, ShippingAnswer, StarsInvoice,
};
use relega_client::requests::{
    AnswerInlineQuery, AnswerPreCheckoutQuery, AnswerShippingQuery, CreateInvoiceLink,
    EditUserStarSubscription, GetMyStarBalance, GetStarTransactions, RefundStarPayment,
    SendInvoice, SendMessage, SendPaidMedia,
};
use relega_client::{ClientError, Execute, Outcome as ClientOutcome, WithRule};
use relega_core::bot::{Change, Context, Plugin, Provides};
use relega_core::command::CommandArgsError;
use relega_core::deep_link::{DeepLink, DeepLinkError, DeepLinkKind};
use relega_core::messaging::DeliveryPolicy;
use relega_core::router::{
    FromContext, Res, Router, bot_commands, chosen_inline_result, inline_query, pre_checkout_query,
    purchased_paid_media, shipping_query, successful_payment,
};
use relega_macros::BotCommands;
use relega_sqlite::SqliteDurableHost;
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableEffectId, DurableError, EffectStatus, OutboxSpec,
    TurnCommit, TurnCommitKind,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

/// One item in the Store catalog (used by both inline search and checkout).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogItem {
    /// Stable product SKU (also safe for Telegram deep-link payloads).
    pub sku: String,
    /// Human-readable title.
    pub title: String,
    /// Short description shown in inline results and invoices.
    pub description: String,
    /// Currency (`"XTR"` for Stars or ISO-4217 such as `"USD"`).
    pub currency: String,
    /// Price in minor units (or Stars for `"XTR"`).
    pub price: i64,
    /// Remaining units in stock.
    pub stock: u32,
}

/// Lifecycle state of an order tracked by the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrderStatus {
    /// Invoice sent, awaiting payment (not yet fulfilled even after `pre_checkout_query` approval).
    Pending,
    /// Paid via `successful_payment` and fulfilled exactly once.
    Paid {
        /// Telegram payment charge identifier (`telegram_payment_charge_id`).
        charge_id: String,
    },
    /// Stars payment refunded.
    Refunded {
        /// Original Telegram charge identifier.
        charge_id: String,
    },
}

/// Order record stored in the store state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    /// Unique order payload sent inside `invoice_payload`.
    pub payload: String,
    /// Buyer Telegram user ID.
    pub buyer_id: i64,
    /// Target chat ID for payment notifications.
    pub chat_id: i64,
    /// Purchased SKU.
    pub sku: String,
    /// Currency (`"XTR"` or fiat ISO-4217).
    pub currency: String,
    /// Expected `total_amount` in minor units (or Stars).
    pub expected_amount: i64,
    /// Current fulfillment status.
    pub status: OrderStatus,
}

/// Durable snapshot persisted atomically by [`SqliteDurableHost`], recording
/// orders, fulfilled charge IDs, paid-media unlocks, and refund states.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableStoreSnapshot {
    /// Orders indexed by `invoice_payload`.
    pub orders: BTreeMap<String, Order>,
    /// Set of already-fulfilled `telegram_payment_charge_id`s guaranteeing idempotent fulfillment.
    pub fulfilled_charges: BTreeSet<String>,
    /// Total number of fulfillments performed (asserted `== 1` even under duplicate deliveries).
    pub fulfillment_count: u64,
    /// Paid-media purchases keyed by `paid_media_payload` -> buyer `user_id`s.
    pub paid_media_unlocks: BTreeMap<String, Vec<i64>>,
    /// Refund status indexed by `telegram_payment_charge_id`.
    pub refunds: BTreeMap<String, RefundStatus>,
}

/// Persisted status of a Stars refund operation guarding against duplicate `refundStarPayment` calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RefundStatus {
    /// Refund intent durably committed and waiting for outbox dispatch.
    Pending,
    /// Refund succeeded at Telegram.
    Completed,
    /// Refund was previously completed; repeated calls observe this status without re-refunding.
    AlreadyRefunded,
    /// Refund was dispatched but its network response was lost; reconciliation is required
    /// before any retry (never issues a blind duplicate `refundStarPayment`).
    Unknown,
}

/// Outcome of processing a `successful_payment` turn durably in SQLite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaymentTurnOutcome {
    /// Order fulfilled and notification intent persisted atomically in one transaction.
    Fulfilled {
        /// Order payload that was paid.
        payload: String,
        /// Charge ID recorded.
        charge_id: String,
        /// Outbox effect identifier for the notification intent.
        effect_id: Option<DurableEffectId>,
    },
    /// Duplicate `telegram_payment_charge_id` (even under a new `update_id`) committed as an
    /// idempotent no-op without re-fulfilling or duplicating notifications.
    DuplicateCharge {
        /// Already-fulfilled charge ID.
        charge_id: String,
    },
    /// Payment did not match any pending order for this buyer/payload/amount.
    Mismatch {
        /// Reason the payment was ignored.
        reason: &'static str,
    },
}

/// Errors produced by Store operations.
#[derive(Debug, Error)]
pub enum StoreError<E> {
    /// Bot API execution error.
    #[error("Bot API error: {0}")]
    Api(#[source] E),
    /// Invalid inline pagination query offset or page size.
    #[error(transparent)]
    InlinePage(#[from] InlinePageError),
    /// Invalid deep-link construction.
    #[error(transparent)]
    DeepLink(#[from] DeepLinkError),
    /// Durable SQLite storage error.
    #[error("durable store error: {0}")]
    Durable(#[from] DurableError),
    /// Snapshot serialization error.
    #[error("snapshot codec error: {0}")]
    Codec(#[from] serde_json::Error),
    /// Requested SKU or order was not found.
    #[error("store item not found: {0}")]
    NotFound(String),
}

/// In-memory order and catalog state for synchronous pre-checkout / shipping / inline routes.
#[derive(Clone, Debug, Default)]
pub struct StoreState {
    /// Available catalog items in display order.
    pub catalog: Vec<CatalogItem>,
    /// Active pending/paid orders indexed by `invoice_payload`.
    pub orders: BTreeMap<String, Order>,
    /// Recorded `chosen_inline_result` IDs for analytics tests.
    pub chosen_results: Vec<String>,
    /// Recorded `purchased_paid_media` `(user_id, payload)` pairs.
    pub unlocked_media: Vec<(i64, String)>,
}

impl StoreState {
    /// Construct a demo store with `stars_items` Stars catalog items (`sku_01`..=`sku_N`) plus a
    /// physical USD item (`"hoodie"`).
    #[must_use]
    pub fn demo(stars_items: usize) -> Self {
        let mut catalog = Vec::with_capacity(stars_items + 1);
        for idx in 1..=stars_items {
            catalog.push(CatalogItem {
                sku: format!("sku_{idx:02}"),
                title: format!("Digital Pack #{idx}"),
                description: format!("Instant digital pack #{idx} for Telegram Stars"),
                currency: String::from("XTR"),
                price: i64::try_from(idx * 10).unwrap_or(10),
                stock: 5,
            });
        }
        catalog.push(CatalogItem {
            sku: String::from("hoodie"),
            title: String::from("Relega Hoodie"),
            description: String::from("Heavyweight cotton hoodie with tracked shipping"),
            currency: String::from("USD"),
            price: 4900,
            stock: 3,
        });
        Self {
            catalog,
            orders: BTreeMap::new(),
            chosen_results: Vec::new(),
            unlocked_media: Vec::new(),
        }
    }

    /// Create a new pending order for `buyer_id` and `sku`.
    pub fn create_pending_order(
        &mut self,
        payload: impl Into<String>,
        buyer_id: i64,
        chat_id: i64,
        sku: &str,
    ) -> Option<Order> {
        let item = self.catalog.iter().find(|i| i.sku == sku)?;
        let payload = payload.into();
        let order = Order {
            payload: payload.clone(),
            buyer_id,
            chat_id,
            sku: item.sku.clone(),
            currency: item.currency.clone(),
            expected_amount: item.price,
            status: OrderStatus::Pending,
        };
        self.orders.insert(payload, order.clone());
        Some(order)
    }

    /// Validate a `pre_checkout_query` against all five checkout invariants:
    /// pending order existence, buyer ownership, currency, total amount, and item stock.
    ///
    /// # Errors
    /// Returns a human-readable rejection reason if any check fails.
    pub fn validate_pre_checkout(&self, query: &PreCheckoutQuery) -> Result<(), &'static str> {
        let Some(order) = self.orders.get(&query.invoice_payload) else {
            return Err("Unknown order payload");
        };
        if order.status != OrderStatus::Pending {
            return Err("Order is no longer pending");
        }
        if order.buyer_id != query.from.id {
            return Err("Order belongs to another buyer");
        }
        if order.currency != query.currency {
            return Err("Currency mismatch");
        }
        if order.expected_amount != query.total_amount {
            return Err("Total amount mismatch");
        }
        let in_stock = self
            .catalog
            .iter()
            .find(|i| i.sku == order.sku)
            .is_some_and(|i| i.stock > 0);
        if !in_stock {
            return Err("Item is out of stock");
        }
        Ok(())
    }

    /// Build a Telegram deep link (`start`, `startgroup`, or `startapp`) to a product SKU.
    ///
    /// A valid product or order ID in a deep link selects a read-only preview and
    /// NEVER grants purchase, fulfillment, or admin rights.
    ///
    /// # Errors
    /// Returns [`DeepLinkError`] if `bot_username` or `sku` violates Telegram deep-link rules.
    pub fn product_deep_link(
        bot_username: &str,
        kind: DeepLinkKind,
        sku: &str,
    ) -> Result<DeepLink, DeepLinkError> {
        DeepLink::new(kind, bot_username, sku)
    }
}

/// Build an XTR Stars [`SendInvoice`] (single labeled price, no `provider_token`, returning `Message`).
#[must_use]
pub fn build_stars_invoice(
    chat_id: i64,
    item: &CatalogItem,
    payload: impl Into<String>,
) -> SendInvoice {
    StarsInvoice::new(
        &item.title,
        &item.description,
        payload,
        &item.title,
        item.price,
    )
    .start_parameter(format!("buy_{}", item.sku))
    .to_send_invoice(chat_id)
}

/// Build an XTR Stars [`CreateInvoiceLink`] (single labeled price, no `provider_token`, returning a URL `String`).
#[must_use]
pub fn build_stars_invoice_link(
    item: &CatalogItem,
    payload: impl Into<String>,
) -> CreateInvoiceLink {
    StarsInvoice::new(
        &item.title,
        &item.description,
        payload,
        &item.title,
        item.price,
    )
    .to_invoice_link()
}

/// Build a full-featured fiat [`SendInvoice`] (multi-price minor units, photo, tips, contact
/// fields, provider data, flexible shipping, `start_parameter`, and inline keyboard).
#[must_use]
pub fn build_fiat_invoice(
    chat_id: i64,
    provider_token: impl Into<String>,
    payload: impl Into<String>,
) -> SendInvoice {
    let kb = InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::new("Pay $54.00").pay(true),
    ]]);
    FiatInvoice::new(
        "Relega Hoodie",
        "Heavyweight cotton hoodie",
        payload,
        provider_token,
        "USD",
        vec![
            LabeledPrice::new("Hoodie", 4900),
            LabeledPrice::new("Packaging", 500),
        ],
    )
    .tips(2000, [200, 500, 1000])
    .start_parameter("hoodie_checkout")
    .provider_data(r#"{"receipt":{"email":"buyer@example.com"}}"#)
    .photo(
        "https://example.com/hoodie.png",
        Some(120_000),
        Some(800),
        Some(800),
    )
    .require_name()
    .require_phone(true)
    .require_email(true)
    .require_shipping(true)
    .keyboard(kb)
    .to_send_invoice(chat_id)
}

/// Answer an [`InlineQuery`] with paginated [`CatalogItem`] articles using [`InlinePage`].
///
/// Enforces Telegram's 50-result page cap, validates numeric offsets strictly,
/// and omits `next_offset` on exact-multiple final pages to avoid empty follow-up queries.
///
/// # Errors
/// Returns [`StoreError::InlinePage`] on invalid offset/page size or [`StoreError::Api`] on transport error.
pub async fn answer_catalog_inline_query<A>(
    api: &A,
    items: &[CatalogItem],
    query: &InlineQuery,
    page_size: usize,
) -> Result<bool, StoreError<A::Error>>
where
    A: Execute<AnswerInlineQuery>,
{
    let needle = query.query.trim().to_ascii_lowercase();
    let mut results = InlineResults::new();
    for item in items.iter().filter(|item| {
        needle.is_empty()
            || item.title.to_ascii_lowercase().contains(&needle)
            || item.sku.to_ascii_lowercase().contains(&needle)
    }) {
        results = results.article_with_description(
            &item.sku,
            &item.title,
            &item.description,
            format!("{} — {} {}", item.title, item.price, item.currency),
        );
    }
    let page = InlinePage::from_offset(results, &query.offset, page_size)?;
    let req = page
        .answer(query.id.clone())
        .personal(true)
        .cache_time(15)
        .button(InlineQueryResultsButton::new("Open Store").start_parameter("catalog"))
        .build();
    api.execute(req).await.map_err(StoreError::Api)
}

/// Answer a [`ShippingQuery`] with US shipping options or an explicit rejection reason
/// on the high-priority interactive queue lane.
///
/// # Errors
/// Returns [`StoreError::Api`] on Bot API failure.
pub async fn handle_shipping_query<A>(
    api: &A,
    query: &ShippingQuery,
) -> Result<bool, StoreError<A::Error>>
where
    A: Execute<WithRule<AnswerShippingQuery>>,
{
    let req = if query.shipping_address.country_code == "US" {
        ShippingAnswer::ok_interactive(
            query.id.clone(),
            vec![
                ShippingOption::new(
                    "standard",
                    "Standard Ground",
                    vec![LabeledPrice::new("Shipping", 500)],
                ),
                ShippingOption::new(
                    "express",
                    "Express Overnight",
                    vec![LabeledPrice::new("Express", 1500)],
                ),
            ],
        )
        .expect("static non-empty shipping options")
    } else {
        ShippingAnswer::reject_interactive(
            query.id.clone(),
            "Shipping is currently available to US addresses only",
        )
        .expect("static non-empty rejection reason")
    };
    api.execute(req).await.map_err(StoreError::Api)
}

/// Validate and answer a [`PreCheckoutQuery`] using mutually exclusive approve/reject
/// on the high-priority interactive queue lane so answers beat bulk backlogs inside
/// Telegram's 10-second checkout window.
///
/// Approving `pre_checkout_query` NEVER fulfills the order — fulfillment happens ONLY on
/// a matching `successful_payment`.
///
/// # Errors
/// Returns [`StoreError::Api`] on Bot API failure.
pub async fn handle_pre_checkout<A>(
    api: &A,
    state: &StoreState,
    query: &PreCheckoutQuery,
) -> Result<bool, StoreError<A::Error>>
where
    A: Execute<WithRule<AnswerPreCheckoutQuery>>,
{
    let req = match state.validate_pre_checkout(query) {
        Ok(()) => PreCheckoutAnswer::ok_interactive(query.id.clone()),
        Err(reason) => PreCheckoutAnswer::reject_interactive(query.id.clone(), reason)
            .expect("static non-empty rejection reason"),
    };
    api.execute(req).await.map_err(StoreError::Api)
}

/// Durable SQLite store coordinator guaranteeing idempotent fulfillment,
/// atomic notification intent, and safe Stars refund tracking across duplicate
/// deliveries, lost HTTP responses, and process restarts.
pub struct DurableStore {
    host: SqliteDurableHost,
    address: String,
    owner_id: String,
    owner_epoch: u64,
}

impl DurableStore {
    /// Open or attach a [`DurableStore`] on `host` under `address`.
    ///
    /// # Errors
    /// Returns [`DurableError`] if claiming ownership fails.
    pub fn open(
        host: SqliteDurableHost,
        address: impl Into<String>,
        owner_id: impl Into<String>,
        owner_epoch: u64,
    ) -> Result<Self, DurableError> {
        let address = address.into();
        let owner_id = owner_id.into();
        let _ = host.claim_owner(&address, &owner_id, owner_epoch)?;
        Ok(Self {
            host,
            address,
            owner_id,
            owner_epoch,
        })
    }

    /// Borrow the underlying [`SqliteDurableHost`].
    #[must_use]
    pub const fn host(&self) -> &SqliteDurableHost {
        &self.host
    }

    /// Load the current committed [`DurableStoreSnapshot`].
    ///
    /// # Errors
    /// Returns [`StoreError::Durable`] or [`StoreError::Codec`].
    pub fn load_snapshot(&self) -> Result<DurableStoreSnapshot, StoreError<Infallible>> {
        let Some(actor) = self.host.actor(&self.address)? else {
            return Ok(DurableStoreSnapshot::default());
        };
        if actor.snapshot.is_empty() {
            return Ok(DurableStoreSnapshot::default());
        }
        Ok(serde_json::from_slice(&actor.snapshot)?)
    }

    /// Persist an initial pending order into the durable snapshot via an admitted control turn.
    ///
    /// # Errors
    /// Returns [`StoreError::Durable`] or [`StoreError::Codec`].
    pub fn register_order(
        &self,
        receipt_key: &str,
        order: Order,
    ) -> Result<(), StoreError<Infallible>> {
        let admitted = self.host.admit(&AdmitRequest {
            address: self.address.clone(),
            receipt_key: receipt_key.to_owned(),
            codec: "store/order/v1".into(),
            payload: serde_json::to_vec(&order)?,
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 64,
        })?;
        let seq = match admitted {
            AdmitOutcome::Accepted { seq, .. } => seq,
            AdmitOutcome::Duplicate { .. } => return Ok(()),
        };
        let actor = self
            .host
            .actor(&self.address)?
            .ok_or_else(|| StoreError::NotFound(self.address.clone()))?;
        let mut snap = self.load_snapshot()?;
        snap.orders.insert(order.payload.clone(), order);
        let _ = self.host.complete_turn(TurnCommit {
            address: self.address.clone(),
            expected_seq: seq,
            expected_revision: actor.revision,
            owner_id: self.owner_id.clone(),
            owner_epoch: self.owner_epoch,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: serde_json::to_vec(&snap)?,
                cached_reply: None,
                operation_key: None,
                facts: vec![],
                effects: vec![],
            },
            receipt_ttl: Some(Duration::from_secs(3600)),
        })?;
        Ok(())
    }

    fn commit_payment_turn(
        &self,
        seq: u64,
        revision: u64,
        snap: &DurableStoreSnapshot,
        cached_reply: Option<Vec<u8>>,
        operation_key: Option<(String, Vec<u8>)>,
        effects: Vec<OutboxSpec>,
    ) -> Result<(), StoreError<Infallible>> {
        let _ = self.host.complete_turn(TurnCommit {
            address: self.address.clone(),
            expected_seq: seq,
            expected_revision: revision,
            owner_id: self.owner_id.clone(),
            owner_epoch: self.owner_epoch,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: serde_json::to_vec(snap)?,
                cached_reply,
                operation_key,
                facts: vec![],
                effects,
            },
            receipt_ttl: Some(Duration::from_secs(3600)),
        })?;
        Ok(())
    }

    /// Process a `successful_payment` inside an atomic durable SQLite turn.
    ///
    /// - Foreign buyer, unknown payload, or mismatched currency/amount leaves the order pending
    ///   and returns [`PaymentTurnOutcome::Mismatch`].
    /// - Re-delivering the same `telegram_payment_charge_id` (even under a DIFFERENT `update_id`!)
    ///   commits an idempotent no-op turn without re-fulfilling or duplicating notifications.
    /// - First valid payment commits BOTH the `Paid` order + `fulfilled_charges` AND the outbound
    ///   notification intent (`OutboxSpec`) atomically in a single SQLite transaction.
    ///
    /// # Errors
    /// Returns [`StoreError::Durable`] or [`StoreError::Codec`].
    pub fn process_successful_payment(
        &self,
        update_id: i64,
        buyer_id: i64,
        payment: &SuccessfulPayment,
    ) -> Result<PaymentTurnOutcome, StoreError<Infallible>> {
        let receipt_key = format!("tg:store:{update_id}");
        let admitted = self.host.admit(&AdmitRequest {
            address: self.address.clone(),
            receipt_key,
            codec: "store/payment/v1".into(),
            payload: serde_json::to_vec(payment)?,
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 64,
        })?;
        let seq = match admitted {
            AdmitOutcome::Accepted { seq, .. } => seq,
            AdmitOutcome::Duplicate { .. } => {
                return Ok(PaymentTurnOutcome::DuplicateCharge {
                    charge_id: payment.telegram_payment_charge_id.clone(),
                });
            }
        };

        let actor = self
            .host
            .actor(&self.address)?
            .ok_or_else(|| StoreError::NotFound(self.address.clone()))?;
        let mut snap = self.load_snapshot()?;
        let charge_id = payment.telegram_payment_charge_id.clone();

        if snap.fulfilled_charges.contains(&charge_id) {
            self.commit_payment_turn(
                seq,
                actor.revision,
                &snap,
                Some(b"duplicate_charge_noop".to_vec()),
                None,
                vec![],
            )?;
            return Ok(PaymentTurnOutcome::DuplicateCharge { charge_id });
        }

        let mismatch_reason = match snap.orders.get(&payment.invoice_payload) {
            None => Some("unknown_order"),
            Some(order) if order.buyer_id != buyer_id => Some("foreign_buyer"),
            Some(order) if order.currency != payment.currency => Some("currency_mismatch"),
            Some(order) if order.expected_amount != payment.total_amount => Some("amount_mismatch"),
            Some(order) if order.status != OrderStatus::Pending => Some("not_pending"),
            Some(_) => None,
        };
        if let Some(reason) = mismatch_reason {
            self.commit_payment_turn(seq, actor.revision, &snap, None, None, vec![])?;
            return Ok(PaymentTurnOutcome::Mismatch { reason });
        }

        let order = snap
            .orders
            .get_mut(&payment.invoice_payload)
            .expect("verified above");
        let chat_id = order.chat_id;
        let sku = order.sku.clone();
        order.status = OrderStatus::Paid {
            charge_id: charge_id.clone(),
        };
        snap.fulfilled_charges.insert(charge_id.clone());
        snap.fulfillment_count += 1;

        let notification_payload = serde_json::to_vec(&json!({
            "chat_id": chat_id,
            "text": format!("Order fulfilled: {sku} (charge {charge_id})")
        }))?;
        self.commit_payment_turn(
            seq,
            actor.revision,
            &snap,
            Some(b"fulfilled".to_vec()),
            Some((format!("charge:{charge_id}"), b"fulfilled".to_vec())),
            vec![OutboxSpec {
                target: "telegram:sendMessage".into(),
                payload: notification_payload,
                idempotent: false,
            }],
        )?;

        let effects = self.host.outbox_for(&self.address)?;
        let effect_id = effects.last().map(|e| e.id.clone());
        Ok(PaymentTurnOutcome::Fulfilled {
            payload: payment.invoice_payload.clone(),
            charge_id,
            effect_id,
        })
    }

    /// Execute the next pending outbound notification effect, transitioning ONLY the outbox
    /// effect to [`EffectStatus::Unknown`] if Telegram drops the response while leaving the
    /// committed `Paid` order intact.
    ///
    /// # Errors
    /// Returns [`DurableError`] on SQLite failure.
    pub async fn dispatch_next_notification<A, X>(
        &self,
        api: &A,
    ) -> Result<Option<EffectStatus>, DurableError>
    where
        A: Execute<SendMessage, Error = ClientError<X>>,
    {
        let Some(effect) =
            self.host
                .claim_next_effect(&self.address, &self.owner_id, self.owner_epoch)?
        else {
            return Ok(None);
        };
        let Ok(body) = serde_json::from_slice::<Value>(&effect.payload) else {
            let status = self.host.mark_effect_retry_or_fail(
                &effect.id,
                &self.owner_id,
                self.owner_epoch,
                "invalid outbox payload",
                None,
                1,
            )?;
            return Ok(Some(status));
        };
        let (Some(chat_id), Some(text)) = (body["chat_id"].as_i64(), body["text"].as_str()) else {
            let status = self.host.mark_effect_retry_or_fail(
                &effect.id,
                &self.owner_id,
                self.owner_epoch,
                "outbox notification payload missing required chat_id or text",
                None,
                1,
            )?;
            return Ok(Some(status));
        };
        let text = text.to_owned();
        match api.execute(SendMessage::new(chat_id, text)).await {
            Ok(_) => {
                self.host
                    .mark_effect_delivered(&effect.id, &self.owner_id, self.owner_epoch)?;
                Ok(Some(EffectStatus::Delivered))
            }
            Err(err) if err.outcome() == ClientOutcome::Unknown => {
                self.host.mark_effect_unknown(
                    &effect.id,
                    &self.owner_id,
                    self.owner_epoch,
                    "notification response lost (ambiguous outcome)",
                )?;
                Ok(Some(EffectStatus::Unknown))
            }
            Err(err) => {
                let status = self.host.mark_effect_retry_or_fail(
                    &effect.id,
                    &self.owner_id,
                    self.owner_epoch,
                    &err.to_string(),
                    None,
                    1,
                )?;
                Ok(Some(status))
            }
        }
    }

    /// Record a Stars refund intent and its non-idempotent outbox effect atomically in SQLite
    /// BEFORE calling `refundStarPayment`, then dispatch the effect.
    ///
    /// - Repeated calls after completion observe [`RefundStatus::AlreadyRefunded`] without re-sending.
    /// - If the `refundStarPayment` response is lost (`ClientOutcome::Unknown`), the outbox effect
    ///   and refund state transition to [`RefundStatus::Unknown`] so retries never blindly double-refund.
    ///
    /// # Errors
    /// Returns [`StoreError`] on Bot API or storage failure.
    pub async fn refund_stars<A, X>(
        &self,
        api: &A,
        receipt_key: &str,
        user_id: i64,
        charge_id: &str,
    ) -> Result<RefundStatus, StoreError<ClientError<X>>>
    where
        A: Execute<RefundStarPayment, Error = ClientError<X>>,
    {
        // Consult durable outbox first so an in-flight `Unknown` or `Delivered` refund effect
        // is observed authoritatively without issuing a duplicate `refundStarPayment` RPC.
        if let Some(status) = self.outbox_refund_status(charge_id)? {
            return Ok(status);
        }
        let snap = self.load_snapshot().map_err(|e| match e {
            StoreError::Durable(d) => StoreError::Durable(d),
            StoreError::Codec(c) => StoreError::Codec(c),
            _ => StoreError::NotFound(charge_id.to_owned()),
        })?;
        if let Some(&existing) = snap.refunds.get(charge_id) {
            return Ok(match existing {
                RefundStatus::Completed | RefundStatus::AlreadyRefunded => {
                    RefundStatus::AlreadyRefunded
                }
                RefundStatus::Unknown => RefundStatus::Unknown,
                RefundStatus::Pending => {
                    return self.dispatch_pending_refund(api, charge_id).await;
                }
            });
        }

        // Step 1: Durably commit refund intent + outbox effect BEFORE any external Telegram RPC.
        let admitted = self.host.admit(&AdmitRequest {
            address: self.address.clone(),
            receipt_key: receipt_key.to_owned(),
            codec: "store/refund/v1".into(),
            payload: charge_id.as_bytes().to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 64,
        })?;
        if let AdmitOutcome::Accepted { seq, .. } = admitted {
            let actor = self
                .host
                .actor(&self.address)?
                .ok_or_else(|| StoreError::NotFound(self.address.clone()))?;
            let mut updated = self.load_snapshot().map_err(|e| match e {
                StoreError::Durable(d) => StoreError::Durable(d),
                StoreError::Codec(c) => StoreError::Codec(c),
                _ => StoreError::NotFound(charge_id.to_owned()),
            })?;
            updated
                .refunds
                .insert(charge_id.to_owned(), RefundStatus::Pending);
            let outbox_payload = serde_json::to_vec(&json!({
                "user_id": user_id,
                "charge_id": charge_id,
            }))?;
            let _ = self.host.complete_turn(TurnCommit {
                address: self.address.clone(),
                expected_seq: seq,
                expected_revision: actor.revision,
                owner_id: self.owner_id.clone(),
                owner_epoch: self.owner_epoch,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: serde_json::to_vec(&updated)?,
                    cached_reply: None,
                    operation_key: Some((format!("refund:{charge_id}"), b"pending".to_vec())),
                    facts: vec![],
                    effects: vec![OutboxSpec {
                        target: String::from("refund_stars"),
                        payload: outbox_payload,
                        idempotent: false,
                    }],
                },
                receipt_ttl: Some(Duration::from_secs(3600)),
            })?;
        }

        // Step 2: Execute the durably recorded refund intent from the outbox.
        self.dispatch_pending_refund(api, charge_id).await
    }

    fn outbox_refund_status<E>(
        &self,
        charge_id: &str,
    ) -> Result<Option<RefundStatus>, StoreError<E>> {
        for record in self.host.outbox_for(&self.address)? {
            if record.target == "refund_stars"
                && serde_json::from_slice::<Value>(&record.payload)
                    .ok()
                    .and_then(|v| v["charge_id"].as_str().map(|s| s == charge_id))
                    .unwrap_or(false)
            {
                match record.status {
                    EffectStatus::Unknown => return Ok(Some(RefundStatus::Unknown)),
                    EffectStatus::Delivered => return Ok(Some(RefundStatus::AlreadyRefunded)),
                    EffectStatus::Pending | EffectStatus::Claimed | EffectStatus::Failed => {}
                }
            }
        }
        Ok(None)
    }

    async fn dispatch_pending_refund<A, X>(
        &self,
        api: &A,
        charge_id: &str,
    ) -> Result<RefundStatus, StoreError<ClientError<X>>>
    where
        A: Execute<RefundStarPayment, Error = ClientError<X>>,
    {
        let Some(effect) =
            self.host
                .claim_next_effect(&self.address, &self.owner_id, self.owner_epoch)?
        else {
            if let Some(status) = self.outbox_refund_status(charge_id)? {
                return Ok(status);
            }
            let snap = self.load_snapshot().map_err(|e| match e {
                StoreError::Durable(d) => StoreError::Durable(d),
                StoreError::Codec(c) => StoreError::Codec(c),
                _ => StoreError::NotFound(charge_id.to_owned()),
            })?;
            return Ok(snap
                .refunds
                .get(charge_id)
                .copied()
                .unwrap_or(RefundStatus::Pending));
        };
        let body: Value = serde_json::from_slice(&effect.payload)?;
        let (Some(user_id), Some(cid)) = (body["user_id"].as_i64(), body["charge_id"].as_str())
        else {
            let _ = self.host.mark_effect_retry_or_fail(
                &effect.id,
                &self.owner_id,
                self.owner_epoch,
                "invalid refund outbox payload",
                None,
                1,
            )?;
            return Err(StoreError::NotFound(String::from(
                "invalid refund outbox payload",
            )));
        };

        match api
            .execute(RefundStarPayment::new(user_id, cid.to_owned()))
            .await
        {
            Ok(true) => {
                self.host
                    .mark_effect_delivered(&effect.id, &self.owner_id, self.owner_epoch)?;
                self.record_refund_status(cid, RefundStatus::Completed)?;
                Ok(RefundStatus::Completed)
            }
            Ok(false) => {
                let _ = self.host.mark_effect_retry_or_fail(
                    &effect.id,
                    &self.owner_id,
                    self.owner_epoch,
                    "Telegram rejected refundStarPayment",
                    None,
                    1,
                )?;
                Err(StoreError::NotFound(format!(
                    "Telegram rejected refund for {cid}"
                )))
            }
            Err(err) if err.outcome() == ClientOutcome::Unknown => {
                self.host.mark_effect_unknown(
                    &effect.id,
                    &self.owner_id,
                    self.owner_epoch,
                    "refundStarPayment response lost (ambiguous outcome)",
                )?;
                Ok(RefundStatus::Unknown)
            }
            Err(err) => {
                let _ = self.host.mark_effect_retry_or_fail(
                    &effect.id,
                    &self.owner_id,
                    self.owner_epoch,
                    &err.to_string(),
                    None,
                    1,
                )?;
                Err(StoreError::Api(err))
            }
        }
    }

    fn record_refund_status<E>(
        &self,
        charge_id: &str,
        status: RefundStatus,
    ) -> Result<(), StoreError<E>> {
        let admitted = self.host.admit(&AdmitRequest {
            address: self.address.clone(),
            receipt_key: format!("refund-status:{charge_id}:{status:?}"),
            codec: "store/refund-status/v1".into(),
            payload: charge_id.as_bytes().to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 64,
        })?;
        if let AdmitOutcome::Accepted { seq, .. } = admitted {
            let actor = self
                .host
                .actor(&self.address)?
                .ok_or_else(|| StoreError::NotFound(self.address.clone()))?;
            let mut updated = self.load_snapshot().map_err(|e| match e {
                StoreError::Durable(d) => StoreError::Durable(d),
                StoreError::Codec(c) => StoreError::Codec(c),
                _ => StoreError::NotFound(charge_id.to_owned()),
            })?;
            updated.refunds.insert(charge_id.to_owned(), status);
            if status == RefundStatus::Completed {
                for order in updated.orders.values_mut() {
                    if matches!(&order.status, OrderStatus::Paid { charge_id: cid } if cid == charge_id)
                    {
                        order.status = OrderStatus::Refunded {
                            charge_id: charge_id.to_owned(),
                        };
                    }
                }
            }
            let _ = self.host.complete_turn(TurnCommit {
                address: self.address.clone(),
                expected_seq: seq,
                expected_revision: actor.revision,
                owner_id: self.owner_id.clone(),
                owner_epoch: self.owner_epoch,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: serde_json::to_vec(&updated)?,
                    cached_reply: None,
                    operation_key: None,
                    facts: vec![],
                    effects: vec![],
                },
                receipt_ttl: Some(Duration::from_secs(3600)),
            })?;
        }
        Ok(())
    }
}

/// Fetch the bot's current Telegram Stars balance.
///
/// # Errors
/// Returns the underlying [`Execute`] error.
pub async fn get_star_balance<A>(api: &A) -> Result<StarAmount, A::Error>
where
    A: Execute<GetMyStarBalance>,
{
    api.execute(GetMyStarBalance::new()).await
}

/// Fetch paginated Telegram Stars transaction history.
///
/// # Errors
/// Returns the underlying [`Execute`] error.
pub async fn get_star_transactions<A>(
    api: &A,
    offset: Option<i64>,
    limit: Option<i64>,
) -> Result<StarTransactions, A::Error>
where
    A: Execute<GetStarTransactions>,
{
    let mut req = GetStarTransactions::new();
    if let Some(off) = offset {
        req = req.offset(off);
    }
    if let Some(lim) = limit {
        req = req.limit(lim);
    }
    api.execute(req).await
}

/// Cancel or re-enable a user's Telegram Stars subscription by charge ID.
///
/// # Errors
/// Returns the underlying [`Execute`] error.
pub async fn set_star_subscription_canceled<A>(
    api: &A,
    user_id: i64,
    charge_id: impl Into<String>,
    is_canceled: bool,
) -> Result<bool, A::Error>
where
    A: Execute<EditUserStarSubscription>,
{
    api.execute(EditUserStarSubscription::new(
        user_id,
        charge_id.into(),
        is_canceled,
    ))
    .await
}

/// Send a paid media bundle bound to `payload` so subsequent `purchased_paid_media`
/// updates correlate unambiguously back to the unlocked item.
///
/// # Errors
/// Returns the underlying [`Execute`] error.
pub async fn send_paid_pack<A>(
    api: &A,
    chat_id: i64,
    star_count: i64,
    photo_file_id: impl Into<String>,
    payload: impl Into<String>,
    caption: impl Into<String>,
) -> Result<Message, A::Error>
where
    A: Execute<SendPaidMedia>,
{
    let req = PaidMediaBuilder::new(star_count)
        .photo(photo_file_id)
        .payload(payload)
        .caption(caption)
        .to_request(chat_id);
    api.execute(req).await
}

/// Shared dependencies for the Store router plugin.
#[derive(Clone)]
pub struct StoreDeps<A> {
    /// Bot API client (may be wrapped in `relega_tokio::queue::QueuedClient` for interactive priority).
    pub api: A,
    /// Shared catalog/order state.
    pub state: Arc<Mutex<StoreState>>,
    /// Configured inline page size.
    pub page_size: usize,
}

impl<A> Provides<StoreDeps<A>> for StoreDeps<A> {
    fn provide(&self) -> &StoreDeps<A> {
        self
    }
}

struct IncomingMsg(Option<Message>);

impl<A: Sync> FromContext<(), StoreDeps<A>, Update> for IncomingMsg {
    fn from_context(_ctx: &Context<'_, (), StoreDeps<A>, Update>, update: &Update) -> Self {
        Self(update.message.as_deref().cloned())
    }
}

async fn handle_successful_payment<A, E>(
    payment: SuccessfulPayment,
    deps: StoreDeps<A>,
    msg: Option<Message>,
) -> Result<Change<()>, StoreError<E>>
where
    A: Execute<SendMessage, Error = E>,
{
    let Some(msg) = msg else {
        return Ok(Change::Pass);
    };
    let buyer_id = msg.from.as_deref().map_or(0, |u| u.id);
    let paid_text = {
        let mut st = deps.state.lock().expect("store state");
        let matching = st.orders.get(&payment.invoice_payload).is_some_and(|o| {
            o.buyer_id == buyer_id
                && o.currency.eq_ignore_ascii_case(&payment.currency)
                && o.expected_amount == payment.total_amount
                && matches!(o.status, OrderStatus::Pending)
        });
        if matching {
            if let Some(order) = st.orders.get_mut(&payment.invoice_payload) {
                order.status = OrderStatus::Paid {
                    charge_id: payment.telegram_payment_charge_id.clone(),
                };
            }
            Some(format!(
                "Payment received for order {} (charge {})",
                payment.invoice_payload, payment.telegram_payment_charge_id
            ))
        } else {
            None
        }
    };
    if let Some(text) = paid_text {
        let _ = deps
            .api
            .execute(SendMessage::in_context(&msg, text))
            .await
            .map_err(StoreError::Api)?;
    }
    Ok(Change::Handled)
}

/// Typed slash commands supported by the Relega Store bot.
#[derive(BotCommands, Clone, Debug, PartialEq, Eq)]
#[command(crate = relega_core)]
pub enum StoreCommand {
    /// Open the store or preview a catalog SKU from a deep link
    #[command(rest)]
    Start(Option<String>),
}

async fn handle_store_command<A, E>(
    cmd: StoreCommand,
    Res(deps): Res<StoreDeps<A>>,
    IncomingMsg(msg): IncomingMsg,
) -> Result<Change<()>, StoreError<E>>
where
    A: Execute<SendMessage, Error = E>,
{
    let Some(msg) = msg else {
        return Ok(Change::Pass);
    };
    let reply = match cmd {
        StoreCommand::Start(None) => {
            String::from("Welcome to Relega Store! Use inline mode or /buy.")
        }
        // Deep-link payload selects a read-only catalog preview ONLY — never grants purchase or admin rights.
        StoreCommand::Start(Some(sku)) => {
            let found = deps
                .state
                .lock()
                .expect("store state")
                .catalog
                .iter()
                .find(|i| i.sku == sku)
                .map(|i| format!("Preview: {} ({} {})", i.title, i.price, i.currency));
            found.unwrap_or_else(|| format!("Unknown catalog item: {sku}"))
        }
    };
    let _ = deps
        .api
        .execute(SendMessage::in_context(&msg, reply))
        .await
        .map_err(StoreError::Api)?;
    Ok(Change::Handled)
}

async fn handle_store_command_error<A, E>(
    err: CommandArgsError,
    Res(deps): Res<StoreDeps<A>>,
    IncomingMsg(msg): IncomingMsg,
) -> Result<Change<()>, StoreError<E>>
where
    A: Execute<SendMessage, Error = E>,
{
    let Some(msg) = msg else {
        return Ok(Change::Pass);
    };
    let _ = deps
        .api
        .execute(SendMessage::in_context(&msg, err.to_string()))
        .await
        .map_err(StoreError::Api)?;
    Ok(Change::Handled)
}

/// Build the unified Store [`Plugin`] handling [`StoreCommand`] (`/start`), inline queries,
/// `chosen_inline_result`, `shipping_query`, interactive-priority `pre_checkout_query`,
/// `successful_payment`, and `purchased_paid_media`.
pub fn store_plugin<A, E>() -> impl Plugin<(), StoreError<E>, StoreDeps<A>, Update>
where
    A: Execute<SendMessage, Error = E>
        + Execute<AnswerInlineQuery, Error = E>
        + Execute<WithRule<AnswerShippingQuery>, Error = E>
        + Execute<WithRule<AnswerPreCheckoutQuery>, Error = E>
        + Clone
        + Send
        + Sync
        + 'static,
    E: Send + 'static,
{
    Router::new()
        .named("store")
        .on_result(
            bot_commands::<StoreCommand>(),
            handle_store_command,
            handle_store_command_error,
        )
        .on(
            inline_query,
            |query: InlineQuery, Res(deps): Res<StoreDeps<A>>| async move {
                let items = deps.state.lock().expect("store state").catalog.clone();
                let _ =
                    answer_catalog_inline_query(&deps.api, &items, &query, deps.page_size).await?;
                Ok(Change::Handled)
            },
        )
        .on(
            chosen_inline_result,
            |chosen: ChosenInlineResult, Res(deps): Res<StoreDeps<A>>| async move {
                deps.state
                    .lock()
                    .expect("store state")
                    .chosen_results
                    .push(chosen.result_id);
                Ok(Change::Handled)
            },
        )
        .on(
            shipping_query,
            |query: ShippingQuery, Res(deps): Res<StoreDeps<A>>| async move {
                let _ = handle_shipping_query(&deps.api, &query).await?;
                Ok(Change::Handled)
            },
        )
        .on(
            pre_checkout_query,
            |query: PreCheckoutQuery, Res(deps): Res<StoreDeps<A>>| async move {
                let snapshot = deps.state.lock().expect("store state").clone();
                let _ = handle_pre_checkout(&deps.api, &snapshot, &query).await?;
                Ok(Change::Handled)
            },
        )
        .on(
            successful_payment,
            |payment: SuccessfulPayment,
             Res(deps): Res<StoreDeps<A>>,
             IncomingMsg(msg): IncomingMsg| async move {
                handle_successful_payment(payment, deps, msg).await
            },
        )
        .on(
            purchased_paid_media,
            |ev: PaidMediaPurchased, Res(deps): Res<StoreDeps<A>>| async move {
                deps.state
                    .lock()
                    .expect("store state")
                    .unlocked_media
                    .push((ev.from.id, ev.paid_media_payload));
                Ok(Change::Handled)
            },
        )
}
