//! Type-safe builders for Telegram invoices (Stars `XTR` & fiat), shipping answers,
//! pre-checkout answers (with interactive priority-lane tagging), and paid media.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use relega_telegram_types::ChatId;
use relega_telegram_types::model::{
    InlineKeyboardMarkup, InputPaidMedia, InputPaidMediaPhoto, InputPaidMediaVideo, LabeledPrice,
    ShippingOption,
};
use relega_telegram_types::target::ChatTarget;
use thiserror::Error;

use crate::files::WithRule;
use crate::requests::{
    AnswerPreCheckoutQuery, AnswerShippingQuery, CreateInvoiceLink, SendInvoice, SendPaidMedia,
};
use crate::{Request, validate};

/// Validation failure returned by typed payment answer builders before dispatch.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("{reason}")]
pub struct PaymentValidationError {
    reason: &'static str,
}

impl PaymentValidationError {
    pub(crate) const fn new(reason: &'static str) -> Self {
        Self { reason }
    }

    /// Human-readable reason explaining why the payment answer failed pre-send validation.
    #[must_use]
    pub const fn reason(&self) -> &'static str {
        self.reason
    }
}

/// Default high-priority request-queue rule name for 10-second shipping and pre-checkout responses.
pub const INTERACTIVE_QUEUE_RULE: &str = "interactive";

/// Telegram Stars (`XTR`) invoice builder.
///
/// Enforces Telegram's Stars contract by construction: currency is fixed to `"XTR"`,
/// `provider_token` is always omitted, and exactly one [`LabeledPrice`] is included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StarsInvoice {
    title: String,
    description: String,
    payload: String,
    price: LabeledPrice,
    start_parameter: Option<String>,
    photo_url: Option<String>,
    photo_size: Option<i64>,
    photo_width: Option<i64>,
    photo_height: Option<i64>,
    reply_markup: Option<InlineKeyboardMarkup>,
}

impl StarsInvoice {
    /// Start a Telegram Stars (`XTR`) invoice with a single labeled star amount.
    #[must_use]
    pub fn new(
        title: impl Into<String>,
        description: impl Into<String>,
        payload: impl Into<String>,
        price_label: impl Into<String>,
        stars: i64,
    ) -> Self {
        Self {
            title: title.into(),
            description: description.into(),
            payload: payload.into(),
            price: LabeledPrice::new(price_label.into(), stars),
            start_parameter: None,
            photo_url: None,
            photo_size: None,
            photo_width: None,
            photo_height: None,
            reply_markup: None,
        }
    }

    /// Deep-linking parameter (`start_parameter`).
    #[must_use]
    pub fn start_parameter(mut self, param: impl Into<String>) -> Self {
        self.start_parameter = Some(param.into());
        self
    }

    /// Attach a product preview photo URL and optional dimensions.
    #[must_use]
    pub fn photo(
        mut self,
        url: impl Into<String>,
        size: Option<i64>,
        width: Option<i64>,
        height: Option<i64>,
    ) -> Self {
        self.photo_url = Some(url.into());
        self.photo_size = size;
        self.photo_width = width;
        self.photo_height = height;
        self
    }

    /// Attach a custom inline keyboard (first button must be a Pay button).
    #[must_use]
    pub fn keyboard(mut self, markup: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(markup);
        self
    }

    /// Build a [`SendInvoice`] request returning `Message`.
    #[must_use]
    pub fn to_send_invoice(self, chat_id: impl Into<ChatId>) -> SendInvoice {
        let mut req = SendInvoice::new(
            chat_id,
            self.title,
            self.description,
            self.payload,
            "XTR",
            vec![self.price],
        );
        req.start_parameter = self.start_parameter;
        req.photo_url = self.photo_url;
        req.photo_size = self.photo_size;
        req.photo_width = self.photo_width;
        req.photo_height = self.photo_height;
        req.reply_markup = self.reply_markup;
        req
    }

    /// Build a [`SendInvoice`] addressed to a normalized [`ChatTarget`].
    #[must_use]
    pub fn to_target(self, target: &ChatTarget) -> SendInvoice {
        let mut req = self.to_send_invoice(target.chat_id.clone());
        req.message_thread_id = target.message_thread_id;
        req.direct_messages_topic_id = target.direct_messages_topic_id;
        req
    }

    /// Build a [`CreateInvoiceLink`] request returning `String` URL.
    #[must_use]
    pub fn to_invoice_link(self) -> CreateInvoiceLink {
        let mut req = CreateInvoiceLink::new(
            self.title,
            self.description,
            self.payload,
            "XTR",
            vec![self.price],
        );
        req.photo_url = self.photo_url;
        req.photo_size = self.photo_size;
        req.photo_width = self.photo_width;
        req.photo_height = self.photo_height;
        req
    }
}

/// Standard fiat payment-provider invoice builder.
///
/// Custom [`fmt::Debug`] redacts `provider_token` so payment credentials never leak into logs.
#[derive(Clone, PartialEq, Eq)]
pub struct FiatInvoice {
    title: String,
    description: String,
    payload: String,
    provider_token: String,
    currency: String,
    prices: Vec<LabeledPrice>,
    max_tip_amount: Option<i64>,
    suggested_tip_amounts: Option<Vec<i64>>,
    start_parameter: Option<String>,
    provider_data: Option<String>,
    photo_url: Option<String>,
    photo_size: Option<i64>,
    photo_width: Option<i64>,
    photo_height: Option<i64>,
    need_name: Option<bool>,
    need_phone_number: Option<bool>,
    need_email: Option<bool>,
    need_shipping_address: Option<bool>,
    send_phone_number_to_provider: Option<bool>,
    send_email_to_provider: Option<bool>,
    is_flexible: Option<bool>,
    reply_markup: Option<InlineKeyboardMarkup>,
}

impl fmt::Debug for FiatInvoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FiatInvoice")
            .field("title", &self.title)
            .field("description", &self.description)
            .field("payload", &self.payload)
            .field("provider_token", &"[REDACTED]")
            .field("currency", &self.currency)
            .field("prices", &self.prices)
            .field("max_tip_amount", &self.max_tip_amount)
            .field("suggested_tip_amounts", &self.suggested_tip_amounts)
            .field("start_parameter", &self.start_parameter)
            .field("provider_data", &self.provider_data)
            .field("photo_url", &self.photo_url)
            .field("photo_size", &self.photo_size)
            .field("photo_width", &self.photo_width)
            .field("photo_height", &self.photo_height)
            .field("need_name", &self.need_name)
            .field("need_phone_number", &self.need_phone_number)
            .field("need_email", &self.need_email)
            .field("need_shipping_address", &self.need_shipping_address)
            .field(
                "send_phone_number_to_provider",
                &self.send_phone_number_to_provider,
            )
            .field("send_email_to_provider", &self.send_email_to_provider)
            .field("is_flexible", &self.is_flexible)
            .field("reply_markup", &self.reply_markup)
            .finish()
    }
}

impl FiatInvoice {
    /// Start a standard fiat invoice with `currency` (ISO 4217), `provider_token`,
    /// and a list of [`LabeledPrice`] items in minor units.
    #[must_use]
    pub fn new(
        title: impl Into<String>,
        description: impl Into<String>,
        payload: impl Into<String>,
        provider_token: impl Into<String>,
        currency: impl Into<String>,
        prices: impl IntoIterator<Item = LabeledPrice>,
    ) -> Self {
        Self {
            title: title.into(),
            description: description.into(),
            payload: payload.into(),
            provider_token: provider_token.into(),
            currency: currency.into(),
            prices: prices.into_iter().collect(),
            max_tip_amount: None,
            suggested_tip_amounts: None,
            start_parameter: None,
            provider_data: None,
            photo_url: None,
            photo_size: None,
            photo_width: None,
            photo_height: None,
            need_name: None,
            need_phone_number: None,
            need_email: None,
            need_shipping_address: None,
            send_phone_number_to_provider: None,
            send_email_to_provider: None,
            is_flexible: None,
            reply_markup: None,
        }
    }

    /// Configure optional tip limits in minor currency units.
    #[must_use]
    pub fn tips(mut self, max_tip_amount: i64, suggested: impl IntoIterator<Item = i64>) -> Self {
        self.max_tip_amount = Some(max_tip_amount);
        self.suggested_tip_amounts = Some(suggested.into_iter().collect());
        self
    }

    /// Set deep-linking `start_parameter`.
    #[must_use]
    pub fn start_parameter(mut self, param: impl Into<String>) -> Self {
        self.start_parameter = Some(param.into());
        self
    }

    /// Attach JSON-serialized `provider_data` forwarded to the payment provider.
    #[must_use]
    pub fn provider_data(mut self, json: impl Into<String>) -> Self {
        self.provider_data = Some(json.into());
        self
    }

    /// Attach a product preview photo URL and optional dimensions.
    #[must_use]
    pub fn photo(
        mut self,
        url: impl Into<String>,
        size: Option<i64>,
        width: Option<i64>,
        height: Option<i64>,
    ) -> Self {
        self.photo_url = Some(url.into());
        self.photo_size = size;
        self.photo_width = width;
        self.photo_height = height;
        self
    }

    /// Request buyer contact fields (`name`, `phone`, `email`, `shipping_address`).
    #[must_use]
    pub const fn require_name(mut self) -> Self {
        self.need_name = Some(true);
        self
    }

    /// Request buyer phone number (and optionally forward it to the payment provider).
    #[must_use]
    pub const fn require_phone(mut self, send_to_provider: bool) -> Self {
        self.need_phone_number = Some(true);
        self.send_phone_number_to_provider = Some(send_to_provider);
        self
    }

    /// Request buyer email address (and optionally forward it to the payment provider).
    #[must_use]
    pub const fn require_email(mut self, send_to_provider: bool) -> Self {
        self.need_email = Some(true);
        self.send_email_to_provider = Some(send_to_provider);
        self
    }

    /// Request shipping address and enable flexible shipping queries.
    #[must_use]
    pub const fn require_shipping(mut self, flexible: bool) -> Self {
        self.need_shipping_address = Some(true);
        self.is_flexible = Some(flexible);
        self
    }

    /// Attach a custom inline keyboard.
    #[must_use]
    pub fn keyboard(mut self, markup: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(markup);
        self
    }

    /// Build a [`SendInvoice`] request returning `Message`.
    #[must_use]
    pub fn to_send_invoice(self, chat_id: impl Into<ChatId>) -> SendInvoice {
        let mut req = SendInvoice::new(
            chat_id,
            self.title,
            self.description,
            self.payload,
            self.currency,
            self.prices,
        )
        .provider_token(self.provider_token);
        req.max_tip_amount = self.max_tip_amount;
        req.suggested_tip_amounts = self.suggested_tip_amounts;
        req.start_parameter = self.start_parameter;
        req.provider_data = self.provider_data;
        req.photo_url = self.photo_url;
        req.photo_size = self.photo_size;
        req.photo_width = self.photo_width;
        req.photo_height = self.photo_height;
        req.need_name = self.need_name;
        req.need_phone_number = self.need_phone_number;
        req.need_email = self.need_email;
        req.need_shipping_address = self.need_shipping_address;
        req.send_phone_number_to_provider = self.send_phone_number_to_provider;
        req.send_email_to_provider = self.send_email_to_provider;
        req.is_flexible = self.is_flexible;
        req.reply_markup = self.reply_markup;
        req
    }

    /// Build a [`SendInvoice`] addressed to a normalized [`ChatTarget`].
    #[must_use]
    pub fn to_target(self, target: &ChatTarget) -> SendInvoice {
        let mut req = self.to_send_invoice(target.chat_id.clone());
        req.message_thread_id = target.message_thread_id;
        req.direct_messages_topic_id = target.direct_messages_topic_id;
        req
    }

    /// Build a [`CreateInvoiceLink`] request returning `String` URL.
    #[must_use]
    pub fn to_invoice_link(self) -> CreateInvoiceLink {
        let mut req = CreateInvoiceLink::new(
            self.title,
            self.description,
            self.payload,
            self.currency,
            self.prices,
        )
        .provider_token(self.provider_token);
        req.max_tip_amount = self.max_tip_amount;
        req.suggested_tip_amounts = self.suggested_tip_amounts;
        req.provider_data = self.provider_data;
        req.photo_url = self.photo_url;
        req.photo_size = self.photo_size;
        req.photo_width = self.photo_width;
        req.photo_height = self.photo_height;
        req.need_name = self.need_name;
        req.need_phone_number = self.need_phone_number;
        req.need_email = self.need_email;
        req.need_shipping_address = self.need_shipping_address;
        req.send_phone_number_to_provider = self.send_phone_number_to_provider;
        req.send_email_to_provider = self.send_email_to_provider;
        req.is_flexible = self.is_flexible;
        req
    }
}

/// Mutually exclusive shipping query response builder enforcing non-empty options on approval
/// and a non-empty error message on rejection.
pub struct ShippingAnswer;

impl ShippingAnswer {
    /// Approve shipping with one or more concrete priced [`ShippingOption`]s.
    ///
    /// # Errors
    /// Returns [`PaymentValidationError`] if `options` is empty.
    pub fn ok(
        shipping_query_id: impl Into<String>,
        options: impl IntoIterator<Item = ShippingOption>,
    ) -> Result<AnswerShippingQuery, PaymentValidationError> {
        let req = AnswerShippingQuery::new(shipping_query_id.into(), true)
            .shipping_options(options.into_iter().collect());
        validate::shipping_query(
            req.ok,
            req.shipping_options.as_deref(),
            req.error_message.as_deref(),
        )
        .map_err(PaymentValidationError::new)?;
        Ok(req)
    }

    /// Reject shipping with a human-readable `reason` (validated non-empty before sending).
    ///
    /// # Errors
    /// Returns [`PaymentValidationError`] if `reason` is empty or whitespace-only.
    pub fn reject(
        shipping_query_id: impl Into<String>,
        reason: impl Into<String>,
    ) -> Result<AnswerShippingQuery, PaymentValidationError> {
        let req =
            AnswerShippingQuery::new(shipping_query_id.into(), false).error_message(reason.into());
        validate::shipping_query(
            req.ok,
            req.shipping_options.as_deref(),
            req.error_message.as_deref(),
        )
        .map_err(PaymentValidationError::new)?;
        Ok(req)
    }

    /// Approve shipping tagged for the high-priority interactive request-queue lane.
    ///
    /// # Errors
    /// Returns [`PaymentValidationError`] if `options` is empty.
    pub fn ok_interactive(
        shipping_query_id: impl Into<String>,
        options: impl IntoIterator<Item = ShippingOption>,
    ) -> Result<WithRule<AnswerShippingQuery>, PaymentValidationError> {
        Ok(Self::ok(shipping_query_id, options)?.with_rule(INTERACTIVE_QUEUE_RULE))
    }

    /// Reject shipping tagged for the high-priority interactive request-queue lane.
    ///
    /// # Errors
    /// Returns [`PaymentValidationError`] if `reason` is empty or whitespace-only.
    pub fn reject_interactive(
        shipping_query_id: impl Into<String>,
        reason: impl Into<String>,
    ) -> Result<WithRule<AnswerShippingQuery>, PaymentValidationError> {
        Ok(Self::reject(shipping_query_id, reason)?.with_rule(INTERACTIVE_QUEUE_RULE))
    }
}

/// Mutually exclusive `pre_checkout_query` response builder enforcing a non-empty error
/// message on rejection.
pub struct PreCheckoutAnswer;

impl PreCheckoutAnswer {
    /// Approve checkout (note: per Telegram Stars contract, this does NOT yet authorize fulfillment).
    #[must_use]
    pub fn ok(pre_checkout_query_id: impl Into<String>) -> AnswerPreCheckoutQuery {
        AnswerPreCheckoutQuery::new(pre_checkout_query_id.into(), true)
    }

    /// Decline checkout with a human-readable `reason` (validated non-empty before sending).
    ///
    /// # Errors
    /// Returns [`PaymentValidationError`] if `reason` is empty or whitespace-only.
    pub fn reject(
        pre_checkout_query_id: impl Into<String>,
        reason: impl Into<String>,
    ) -> Result<AnswerPreCheckoutQuery, PaymentValidationError> {
        let req = AnswerPreCheckoutQuery::new(pre_checkout_query_id.into(), false)
            .error_message(reason.into());
        validate::pre_checkout_query(req.ok, req.error_message.as_deref())
            .map_err(PaymentValidationError::new)?;
        Ok(req)
    }

    /// Approve checkout on the high-priority interactive request-queue lane (10-second SLA).
    #[must_use]
    pub fn ok_interactive(
        pre_checkout_query_id: impl Into<String>,
    ) -> WithRule<AnswerPreCheckoutQuery> {
        Self::ok(pre_checkout_query_id).with_rule(INTERACTIVE_QUEUE_RULE)
    }

    /// Decline checkout on the high-priority interactive request-queue lane (10-second SLA).
    ///
    /// # Errors
    /// Returns [`PaymentValidationError`] if `reason` is empty or whitespace-only.
    pub fn reject_interactive(
        pre_checkout_query_id: impl Into<String>,
        reason: impl Into<String>,
    ) -> Result<WithRule<AnswerPreCheckoutQuery>, PaymentValidationError> {
        Ok(Self::reject(pre_checkout_query_id, reason)?.with_rule(INTERACTIVE_QUEUE_RULE))
    }
}

/// Builder for `sendPaidMedia` requests with optional developer payload binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaidMediaBuilder {
    star_count: i64,
    media: Vec<InputPaidMedia>,
    payload: Option<String>,
    caption: Option<String>,
    reply_markup: Option<InlineKeyboardMarkup>,
}

impl PaidMediaBuilder {
    /// Start a paid-media bundle priced in Telegram Stars (`star_count`).
    #[must_use]
    pub const fn new(star_count: i64) -> Self {
        Self {
            star_count,
            media: Vec::new(),
            payload: None,
            caption: None,
            reply_markup: None,
        }
    }

    /// Add a paid photo by `file_id`, URL, or `attach://` key.
    #[must_use]
    pub fn photo(mut self, media: impl Into<String>) -> Self {
        self.media
            .push(InputPaidMedia::Photo(InputPaidMediaPhoto::new(
                media.into(),
            )));
        self
    }

    /// Add a paid video by `file_id`, URL, or `attach://` key.
    #[must_use]
    pub fn video(mut self, media: impl Into<String>) -> Self {
        self.media
            .push(InputPaidMedia::Video(Box::new(InputPaidMediaVideo::new(
                media.into(),
            ))));
        self
    }

    /// Attach a custom [`InputPaidMedia`] item.
    #[must_use]
    pub fn item(mut self, item: InputPaidMedia) -> Self {
        self.media.push(item);
        self
    }

    /// Bind an opaque developer `payload` echoed back in `purchased_paid_media`.
    #[must_use]
    pub fn payload(mut self, payload: impl Into<String>) -> Self {
        self.payload = Some(payload.into());
        self
    }

    /// Set optional paid media caption.
    #[must_use]
    pub fn caption(mut self, caption: impl Into<String>) -> Self {
        self.caption = Some(caption.into());
        self
    }

    /// Attach an inline keyboard.
    #[must_use]
    pub fn keyboard(mut self, markup: InlineKeyboardMarkup) -> Self {
        self.reply_markup = Some(markup);
        self
    }

    /// Build [`SendPaidMedia`] targeting `chat_id`.
    #[must_use]
    pub fn to_request(self, chat_id: impl Into<ChatId>) -> SendPaidMedia {
        let mut req = SendPaidMedia::new(chat_id, self.star_count, self.media);
        req.payload = self.payload;
        req.caption = self.caption;
        req.reply_markup = self.reply_markup.map(Into::into);
        req
    }

    /// Build [`SendPaidMedia`] addressed to a normalized [`ChatTarget`].
    #[must_use]
    pub fn to_target(self, target: &ChatTarget) -> SendPaidMedia {
        let mut req = self.to_request(target.chat_id.clone());
        req.business_connection_id
            .clone_from(&target.business_connection_id);
        req.message_thread_id = target.message_thread_id;
        req.direct_messages_topic_id = target.direct_messages_topic_id;
        req
    }
}
