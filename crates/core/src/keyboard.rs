//! Reply/inline keyboard builders and typed 64-byte callback payload codecs.
//!
//! Works under `#![no_std]` with `alloc` when `feature = "telegram"` is enabled.

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::{self, Write as _};
use core::marker::PhantomData;
use core::mem;
use core::ops::Range;
use core::str::FromStr;

use relega_telegram_types::model::{
    CopyTextButton, DisabledButton, ForceReply, InlineKeyboardButton, InlineKeyboardMarkup,
    KeyboardButton, KeyboardButtonPollType, KeyboardButtonRequestChat, KeyboardButtonRequestUsers,
    ReplyKeyboardMarkup, ReplyKeyboardRemove, WebAppInfo,
};
use thiserror::Error;

/// Telegram Bot API maximum UTF-8 byte length for inline `callback_data`.
pub const TELEGRAM_MAX_CALLBACK_DATA_BYTES: usize = 64;

/// Validation and decoding errors produced by keyboard builders and [`CallbackCodec`].
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyboardError {
    /// Grid column width must be at least 1.
    #[error("keyboard grid column width must be greater than zero")]
    ZeroColumns,
    /// Pagination page size must be at least 1.
    #[error("pagination page size must be greater than zero")]
    ZeroPageSize,
    /// Callback data payload cannot be empty.
    #[error("callback_data cannot be empty (must be 1..=64 UTF-8 bytes)")]
    CallbackDataEmpty,
    /// Callback data payload exceeded Telegram's 64-byte UTF-8 limit.
    #[error("callback_data is {bytes} UTF-8 bytes, exceeding Telegram's {max}-byte limit")]
    CallbackDataTooLong {
        /// Encoded byte length.
        bytes: usize,
        /// Telegram limit (`64`).
        max: usize,
    },
    /// Codec namespace or delimiter was empty or ambiguous.
    #[error("invalid callback codec namespace or delimiter")]
    InvalidCodecConfig,
    /// Incoming callback payload started with another handler's prefix.
    #[error("callback payload does not match expected prefix")]
    ForeignPrefix,
    /// Incoming callback payload matched this prefix but failed value decoding.
    #[error("invalid callback payload under matching prefix")]
    InvalidPayload,
}

fn chunk_grid<T>(items: Vec<T>, columns: usize) -> Result<Vec<Vec<T>>, KeyboardError> {
    if columns == 0 {
        return Err(KeyboardError::ZeroColumns);
    }
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let mut rows = Vec::with_capacity(items.len().div_ceil(columns));
    let mut iter = items.into_iter();
    while !iter.as_slice().is_empty() {
        let take = columns.min(iter.len());
        rows.push(iter.by_ref().take(take).collect());
    }
    Ok(rows)
}

fn adjust_rows<T>(
    items: Vec<T>,
    sizes: impl IntoIterator<Item = usize>,
) -> Result<Vec<Vec<T>>, KeyboardError> {
    let mut pattern: Vec<usize> = Vec::new();
    for size in sizes {
        if size == 0 {
            return Err(KeyboardError::ZeroColumns);
        }
        pattern.push(size);
    }
    if items.is_empty() {
        return Ok(Vec::new());
    }
    if pattern.is_empty() {
        return Ok(vec![items]);
    }
    let last = *pattern.last().unwrap_or(&1);
    let mut rows = Vec::new();
    let mut iter = items.into_iter();
    let mut idx = 0_usize;
    while !iter.as_slice().is_empty() {
        let width = pattern.get(idx).copied().unwrap_or(last);
        let take = width.min(iter.len());
        rows.push(iter.by_ref().take(take).collect());
        idx = idx.saturating_add(1);
    }
    Ok(rows)
}

/// 1-indexed pagination math helper for inline keyboards (`InlineKeyboardBuilder::pagination`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pagination {
    items: usize,
    per_page: usize,
    current: usize,
}

impl Pagination {
    /// Create a paginator for `items` with `per_page` items per page (clamping `0` to `1`).
    #[must_use]
    pub fn new(items: usize, per_page: usize) -> Self {
        Self {
            items,
            per_page: per_page.max(1),
            current: 1,
        }
    }

    /// Fallible constructor returning [`KeyboardError::ZeroPageSize`] when `per_page == 0`.
    pub fn try_new(items: usize, per_page: usize) -> Result<Self, KeyboardError> {
        if per_page == 0 {
            return Err(KeyboardError::ZeroPageSize);
        }
        Ok(Self::new(items, per_page))
    }

    /// Select the active 1-indexed page, clamped into `1..=self.pages()`.
    #[must_use]
    pub fn page(mut self, page: usize) -> Self {
        self.current = page.clamp(1, self.pages());
        self
    }

    /// Total number of pages (always at least `1`).
    #[must_use]
    pub const fn pages(&self) -> usize {
        let count = self.items.div_ceil(self.per_page);
        if count == 0 { 1 } else { count }
    }

    /// Active 1-indexed page number.
    #[must_use]
    pub const fn current(&self) -> usize {
        self.current
    }

    /// Half-open slice index range for the items on the current page.
    #[must_use]
    pub fn range(&self) -> Range<usize> {
        let start = self.current.saturating_sub(1).saturating_mul(self.per_page);
        start..start.saturating_add(self.per_page).min(self.items)
    }

    /// Previous 1-indexed page number, or `None` on page 1.
    #[must_use]
    pub fn previous_page(&self) -> Option<usize> {
        self.current.checked_sub(1).filter(|page| *page > 0)
    }

    /// Next 1-indexed page number, or `None` on the last page.
    #[must_use]
    pub fn next_page(&self) -> Option<usize> {
        let next = self.current.checked_add(1)?;
        (next <= self.pages()).then_some(next)
    }
}

/// Validate Telegram's `1..=64` UTF-8 byte limit on `callback_data`.
pub fn validate_callback_data(payload: &str) -> Result<(), KeyboardError> {
    let bytes = payload.len();
    if bytes == 0 {
        return Err(KeyboardError::CallbackDataEmpty);
    }
    if bytes > TELEGRAM_MAX_CALLBACK_DATA_BYTES {
        return Err(KeyboardError::CallbackDataTooLong {
            bytes,
            max: TELEGRAM_MAX_CALLBACK_DATA_BYTES,
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Reply Keyboards
// ---------------------------------------------------------------------------

/// Reply keyboard builder producing [`ReplyKeyboardMarkup`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReplyKeyboard {
    rows: Vec<Vec<KeyboardButton>>,
    is_persistent: Option<bool>,
    resize_keyboard: Option<bool>,
    one_time_keyboard: Option<bool>,
    input_field_placeholder: Option<String>,
    selective: Option<bool>,
}

impl ReplyKeyboard {
    /// Wrap explicit button rows.
    #[must_use]
    pub const fn new(rows: Vec<Vec<KeyboardButton>>) -> Self {
        Self {
            rows,
            is_persistent: None,
            resize_keyboard: None,
            one_time_keyboard: None,
            input_field_placeholder: None,
            selective: None,
        }
    }

    /// Build a single-button reply keyboard.
    #[must_use]
    pub fn single(button: KeyboardButton) -> Self {
        Self::new(vec![vec![button]])
    }

    /// Build a single-row reply keyboard.
    #[must_use]
    pub fn row(buttons: impl IntoIterator<Item = KeyboardButton>) -> Self {
        let row: Vec<KeyboardButton> = buttons.into_iter().collect();
        if row.is_empty() {
            Self::new(Vec::new())
        } else {
            Self::new(vec![row])
        }
    }

    /// Lay out `buttons` in a grid of `columns` width (`columns == 0` returns [`KeyboardError::ZeroColumns`]).
    pub fn grid(
        buttons: impl IntoIterator<Item = KeyboardButton>,
        columns: usize,
    ) -> Result<Self, KeyboardError> {
        let rows = chunk_grid(buttons.into_iter().collect(), columns)?;
        Ok(Self::new(rows))
    }

    /// Start a fluent row-by-row reply keyboard builder.
    #[must_use]
    pub const fn builder() -> ReplyKeyboardBuilder {
        ReplyKeyboardBuilder::new()
    }

    /// Request clients to hide the keyboard immediately after one press.
    #[must_use]
    pub const fn one_time(mut self, enabled: bool) -> Self {
        self.one_time_keyboard = Some(enabled);
        self
    }

    /// Request clients to always show the keyboard when the regular keyboard is hidden.
    #[must_use]
    pub const fn persistent(mut self, enabled: bool) -> Self {
        self.is_persistent = Some(enabled);
        self
    }

    /// Request clients to vertically resize the keyboard for optimal fit.
    #[must_use]
    pub const fn resized(mut self, enabled: bool) -> Self {
        self.resize_keyboard = Some(enabled);
        self
    }

    /// Show the keyboard only to specific users.
    #[must_use]
    pub const fn selective(mut self, enabled: bool) -> Self {
        self.selective = Some(enabled);
        self
    }

    /// Placeholder text shown in the input field while this keyboard is active.
    #[must_use]
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.input_field_placeholder = Some(text.into());
        self
    }

    /// Borrow configured button rows.
    #[must_use]
    pub fn rows(&self) -> &[Vec<KeyboardButton>] {
        &self.rows
    }

    /// Returns `true` if `text` matches any button label in this reply keyboard.
    #[must_use]
    pub fn matches_text(&self, text: &str) -> bool {
        self.rows.iter().flatten().any(|button| button.text == text)
    }

    /// Convert into a Bot API [`ReplyKeyboardMarkup`].
    #[must_use]
    pub fn to_markup(self) -> ReplyKeyboardMarkup {
        let mut markup = ReplyKeyboardMarkup::new(self.rows);
        if let Some(v) = self.is_persistent {
            markup = markup.is_persistent(v);
        }
        if let Some(v) = self.resize_keyboard {
            markup = markup.resize_keyboard(v);
        }
        if let Some(v) = self.one_time_keyboard {
            markup = markup.one_time_keyboard(v);
        }
        if let Some(v) = self.input_field_placeholder {
            markup = markup.input_field_placeholder(v);
        }
        if let Some(v) = self.selective {
            markup = markup.selective(v);
        }
        markup
    }
}

impl From<ReplyKeyboard> for ReplyKeyboardMarkup {
    fn from(value: ReplyKeyboard) -> Self {
        value.to_markup()
    }
}

/// Fluent row-by-row builder for [`ReplyKeyboard`].
#[derive(Clone, Debug, Default)]
pub struct ReplyKeyboardBuilder {
    rows: Vec<Vec<KeyboardButton>>,
    current: Vec<KeyboardButton>,
}

impl ReplyKeyboardBuilder {
    /// Start an empty builder.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            rows: Vec::new(),
            current: Vec::new(),
        }
    }

    /// Append a custom [`KeyboardButton`] to the current row.
    #[must_use]
    pub fn button(mut self, button: KeyboardButton) -> Self {
        self.current.push(button);
        self
    }

    /// Append a plain text button to the current row.
    #[must_use]
    pub fn text(self, label: impl Into<String>) -> Self {
        self.button(text_button(label))
    }

    /// Append a contact-request button to the current row.
    #[must_use]
    pub fn contact(self, label: impl Into<String>) -> Self {
        self.button(contact_button(label))
    }

    /// Append a location-request button to the current row.
    #[must_use]
    pub fn location(self, label: impl Into<String>) -> Self {
        self.button(location_button(label))
    }

    /// Append a poll-request button to the current row.
    #[must_use]
    pub fn poll(self, label: impl Into<String>, poll_type: Option<&str>) -> Self {
        self.button(poll_button(label, poll_type))
    }

    /// Append a users-request button to the current row.
    #[must_use]
    pub fn users(self, label: impl Into<String>, request: KeyboardButtonRequestUsers) -> Self {
        self.button(users_button(label, request))
    }

    /// Append a chat-request button to the current row.
    #[must_use]
    pub fn chat(self, label: impl Into<String>, request: KeyboardButtonRequestChat) -> Self {
        self.button(chat_button(label, request))
    }

    /// Append a `WebApp` launch button to the current row.
    #[must_use]
    pub fn web_app(self, label: impl Into<String>, url: impl Into<String>) -> Self {
        self.button(web_app_button(label, url))
    }

    /// Finalize the current row and begin a new row.
    #[must_use]
    pub fn next_row(mut self) -> Self {
        if !self.current.is_empty() {
            self.rows.push(mem::take(&mut self.current));
        }
        self
    }

    /// Build the completed [`ReplyKeyboard`].
    #[must_use]
    pub fn build(mut self) -> ReplyKeyboard {
        if !self.current.is_empty() {
            self.rows.push(self.current);
        }
        ReplyKeyboard::new(self.rows)
    }
}

/// Plain text reply [`KeyboardButton`].
#[must_use]
pub fn text_button(label: impl Into<String>) -> KeyboardButton {
    KeyboardButton::new(label)
}

/// Contact-request reply [`KeyboardButton`].
#[must_use]
pub fn contact_button(label: impl Into<String>) -> KeyboardButton {
    KeyboardButton::new(label).request_contact(true)
}

/// Location-request reply [`KeyboardButton`].
#[must_use]
pub fn location_button(label: impl Into<String>) -> KeyboardButton {
    KeyboardButton::new(label).request_location(true)
}

/// Poll-request reply [`KeyboardButton`].
#[must_use]
pub fn poll_button(label: impl Into<String>, poll_type: Option<&str>) -> KeyboardButton {
    let mut spec = KeyboardButtonPollType::new();
    if let Some(kind) = poll_type {
        spec = spec.kind(kind);
    }
    KeyboardButton::new(label).request_poll(spec)
}

/// Users-request reply [`KeyboardButton`].
#[must_use]
pub fn users_button(
    label: impl Into<String>,
    request: KeyboardButtonRequestUsers,
) -> KeyboardButton {
    KeyboardButton::new(label).request_users(request)
}

/// Chat-request reply [`KeyboardButton`].
#[must_use]
pub fn chat_button(label: impl Into<String>, request: KeyboardButtonRequestChat) -> KeyboardButton {
    KeyboardButton::new(label).request_chat(request)
}

/// `WebApp` reply [`KeyboardButton`].
#[must_use]
pub fn web_app_button(label: impl Into<String>, url: impl Into<String>) -> KeyboardButton {
    KeyboardButton::new(label).web_app(WebAppInfo::new(url))
}

/// Construct a [`ReplyKeyboardRemove`] hiding the active reply keyboard.
#[must_use]
pub fn hide_keyboard(selective: bool) -> ReplyKeyboardRemove {
    let remove = ReplyKeyboardRemove::new(true);
    if selective {
        remove.selective(true)
    } else {
        remove
    }
}

/// Construct a [`ForceReply`] prompting the user to reply to this message.
#[must_use]
pub fn force_reply(placeholder: Option<&str>, selective: bool) -> ForceReply {
    let mut reply = ForceReply::new(true);
    if let Some(text) = placeholder {
        reply = reply.input_field_placeholder(text);
    }
    if selective {
        reply = reply.selective(true);
    }
    reply
}

// ---------------------------------------------------------------------------
// Inline Keyboards
// ---------------------------------------------------------------------------

/// Inline keyboard builder producing [`InlineKeyboardMarkup`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InlineKeyboard {
    rows: Vec<Vec<InlineKeyboardButton>>,
}

impl InlineKeyboard {
    /// Wrap explicit button rows.
    #[must_use]
    pub const fn new(rows: Vec<Vec<InlineKeyboardButton>>) -> Self {
        Self { rows }
    }

    /// Build a single-button inline keyboard.
    #[must_use]
    pub fn single(button: InlineKeyboardButton) -> Self {
        Self::new(vec![vec![button]])
    }

    /// Build a single-row inline keyboard.
    #[must_use]
    pub fn row(buttons: impl IntoIterator<Item = InlineKeyboardButton>) -> Self {
        let row: Vec<InlineKeyboardButton> = buttons.into_iter().collect();
        if row.is_empty() {
            Self::new(Vec::new())
        } else {
            Self::new(vec![row])
        }
    }

    /// Lay out `buttons` in a grid of `columns` width (`columns == 0` returns [`KeyboardError::ZeroColumns`]).
    pub fn grid(
        buttons: impl IntoIterator<Item = InlineKeyboardButton>,
        columns: usize,
    ) -> Result<Self, KeyboardError> {
        let rows = chunk_grid(buttons.into_iter().collect(), columns)?;
        Ok(Self::new(rows))
    }

    /// Reflow all buttons across rows using `sizes`, repeating the final width for remaining buttons.
    pub fn adjust(self, sizes: impl IntoIterator<Item = usize>) -> Result<Self, KeyboardError> {
        let flat: Vec<InlineKeyboardButton> = self.rows.into_iter().flatten().collect();
        Ok(Self::new(adjust_rows(flat, sizes)?))
    }

    /// Start a fluent row-by-row inline keyboard builder.
    #[must_use]
    pub const fn builder() -> InlineKeyboardBuilder {
        InlineKeyboardBuilder::new()
    }

    /// Borrow configured button rows.
    #[must_use]
    pub fn rows(&self) -> &[Vec<InlineKeyboardButton>] {
        &self.rows
    }

    /// Convert into a Bot API [`InlineKeyboardMarkup`].
    #[must_use]
    pub fn to_markup(self) -> InlineKeyboardMarkup {
        InlineKeyboardMarkup::new(self.rows)
    }
}

impl From<InlineKeyboard> for InlineKeyboardMarkup {
    fn from(value: InlineKeyboard) -> Self {
        value.to_markup()
    }
}

/// Fluent row-by-row builder for inline keyboards with deferred validation.
///
/// Button methods stay chainable without per-button `?`; any callback payload or layout
/// validation error is surfaced once from [`Self::build`] or [`Self::build_keyboard`].
#[derive(Clone, Debug, Default)]
pub struct InlineKeyboardBuilder {
    rows: Vec<Vec<InlineKeyboardButton>>,
    current: Vec<InlineKeyboardButton>,
    error: Option<KeyboardError>,
}

impl InlineKeyboardBuilder {
    /// Start an empty builder.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            rows: Vec::new(),
            current: Vec::new(),
            error: None,
        }
    }

    fn record_error(&mut self, err: KeyboardError) {
        if self.error.is_none() {
            self.error = Some(err);
        }
    }

    /// Append a custom [`InlineKeyboardButton`] to the current row.
    #[must_use]
    pub fn button(mut self, button: InlineKeyboardButton) -> Self {
        self.current.push(button);
        self
    }

    /// Append multiple buttons into the current row.
    #[must_use]
    pub fn buttons(mut self, buttons: impl IntoIterator<Item = InlineKeyboardButton>) -> Self {
        self.current.extend(buttons);
        self
    }

    /// Push a complete row of buttons, closing any open current row first.
    #[must_use]
    pub fn row(mut self, buttons: impl IntoIterator<Item = InlineKeyboardButton>) -> Self {
        if !self.current.is_empty() {
            self.rows.push(mem::take(&mut self.current));
        }
        let row: Vec<InlineKeyboardButton> = buttons.into_iter().collect();
        if !row.is_empty() {
            self.rows.push(row);
        }
        self
    }

    /// Append a validated callback button encoded via `codec`.
    ///
    /// Any encoding or 64-byte budget error is captured and returned by [`Self::build`].
    #[must_use]
    pub fn callback<T>(
        mut self,
        label: impl Into<String>,
        codec: &CallbackCodec<T>,
        value: &T,
    ) -> Self {
        match inline_callback(label, codec, value) {
            Ok(btn) => self.current.push(btn),
            Err(err) => self.record_error(err),
        }
        self
    }

    /// Append a validated callback button encoded via a [`CallbackData`] type.
    ///
    /// Any encoding or 64-byte budget error is captured and returned by [`Self::build`].
    #[must_use]
    pub fn callback_data<T: CallbackData>(mut self, label: impl Into<String>, value: &T) -> Self {
        match inline_callback_data(label, value) {
            Ok(btn) => self.current.push(btn),
            Err(err) => self.record_error(err),
        }
        self
    }

    /// Append a validated raw callback button (checking the 1..=64-byte Telegram limit).
    ///
    /// Any validation error is captured and returned by [`Self::build`].
    #[must_use]
    pub fn raw_callback(mut self, label: impl Into<String>, data: impl Into<String>) -> Self {
        match inline_raw_callback(label, data) {
            Ok(btn) => self.current.push(btn),
            Err(err) => self.record_error(err),
        }
        self
    }

    /// Append a URL button.
    #[must_use]
    pub fn url(self, label: impl Into<String>, url: impl Into<String>) -> Self {
        self.button(inline_url(label, url))
    }

    /// Append a `WebApp` button.
    #[must_use]
    pub fn web_app(self, label: impl Into<String>, url: impl Into<String>) -> Self {
        self.button(inline_web_app(label, url))
    }

    /// Append a switch-inline-query button targeting another chat.
    #[must_use]
    pub fn switch_inline_query(self, label: impl Into<String>, query: impl Into<String>) -> Self {
        self.button(inline_switch_query(label, query))
    }

    /// Append a switch-inline-query button targeting the current chat.
    #[must_use]
    pub fn switch_inline_query_current_chat(
        self,
        label: impl Into<String>,
        query: impl Into<String>,
    ) -> Self {
        self.button(inline_switch_query_current_chat(label, query))
    }

    /// Append a clipboard copy-text button.
    #[must_use]
    pub fn copy_text(self, label: impl Into<String>, text: impl Into<String>) -> Self {
        self.button(inline_copy_text(label, text))
    }

    /// Append an inert disabled button (`DisabledButton`).
    #[must_use]
    pub fn disabled(self, label: impl Into<String>) -> Self {
        self.button(inline_disabled(label))
    }

    /// Finalize the current row and begin a new row.
    #[must_use]
    pub fn next_row(mut self) -> Self {
        if !self.current.is_empty() {
            self.rows.push(mem::take(&mut self.current));
        }
        self
    }

    /// Reflow all buttons accumulated so far according to row widths `sizes`,
    /// repeating the last width for any remaining buttons (for example `.adjust([2, 1])`).
    ///
    /// A zero width records [`KeyboardError::ZeroColumns`] and surfaces from [`Self::build`].
    #[must_use]
    pub fn adjust(mut self, sizes: impl IntoIterator<Item = usize>) -> Self {
        if !self.current.is_empty() {
            self.rows.push(mem::take(&mut self.current));
        }
        let flat: Vec<InlineKeyboardButton> =
            mem::take(&mut self.rows).into_iter().flatten().collect();
        match adjust_rows(flat, sizes) {
            Ok(rows) => self.rows = rows,
            Err(err) => self.record_error(err),
        }
        self
    }

    /// Append a pagination navigation row (`‹ prev` / `next ›`) encoded via `T: CallbackData`.
    ///
    /// Emits nothing when `pagination` has only one page. Any payload error is captured
    /// and surfaced from [`Self::build`].
    #[must_use]
    pub fn pagination<T: CallbackData>(
        mut self,
        pagination: Pagination,
        make_data: impl Fn(usize) -> T,
    ) -> Self {
        if !self.current.is_empty() {
            self.rows.push(mem::take(&mut self.current));
        }
        let mut nav = Vec::new();
        if let Some(prev) = pagination.previous_page() {
            match inline_callback_data(format!("‹ {prev}"), &make_data(prev)) {
                Ok(btn) => nav.push(btn),
                Err(err) => self.record_error(err),
            }
        }
        if let Some(next) = pagination.next_page() {
            match inline_callback_data(format!("{next} ›"), &make_data(next)) {
                Ok(btn) => nav.push(btn),
                Err(err) => self.record_error(err),
            }
        }
        if !nav.is_empty() {
            self.rows.push(nav);
        }
        self
    }

    /// Build the validated [`InlineKeyboard`], surfacing the first validation error if any.
    pub fn build_keyboard(mut self) -> Result<InlineKeyboard, KeyboardError> {
        if let Some(err) = self.error {
            return Err(err);
        }
        if !self.current.is_empty() {
            self.rows.push(self.current);
        }
        Ok(InlineKeyboard::new(self.rows))
    }

    /// Build the validated Bot API [`InlineKeyboardMarkup`] directly.
    pub fn build(self) -> Result<InlineKeyboardMarkup, KeyboardError> {
        Ok(self.build_keyboard()?.to_markup())
    }
}

/// Build an inline callback button from a typed [`CallbackCodec`], validating the 64-byte limit.
pub fn inline_callback<T>(
    label: impl Into<String>,
    codec: &CallbackCodec<T>,
    value: &T,
) -> Result<InlineKeyboardButton, KeyboardError> {
    let payload = codec.pack(value)?;
    Ok(InlineKeyboardButton::new(label).callback_data(payload))
}

/// Build an inline callback button from any [`CallbackData`] type, validating Telegram's
/// 64-byte UTF-8 limit and separator safety.
pub fn inline_callback_data<T: CallbackData>(
    label: impl Into<String>,
    value: &T,
) -> Result<InlineKeyboardButton, KeyboardError> {
    let payload = value.pack()?;
    Ok(InlineKeyboardButton::new(label).callback_data(payload))
}

/// Build an inline callback button from a raw payload, validating Telegram's 1..=64-byte limit.
pub fn inline_raw_callback(
    label: impl Into<String>,
    data: impl Into<String>,
) -> Result<InlineKeyboardButton, KeyboardError> {
    let payload = data.into();
    validate_callback_data(&payload)?;
    Ok(InlineKeyboardButton::new(label).callback_data(payload))
}

/// Build an inline URL button.
#[must_use]
pub fn inline_url(label: impl Into<String>, url: impl Into<String>) -> InlineKeyboardButton {
    InlineKeyboardButton::new(label).url(url)
}

/// Build an inline `WebApp` button.
#[must_use]
pub fn inline_web_app(label: impl Into<String>, url: impl Into<String>) -> InlineKeyboardButton {
    InlineKeyboardButton::new(label).web_app(WebAppInfo::new(url))
}

/// Build an inline `switch_inline_query` button (opens chat picker).
#[must_use]
pub fn inline_switch_query(
    label: impl Into<String>,
    query: impl Into<String>,
) -> InlineKeyboardButton {
    InlineKeyboardButton::new(label).switch_inline_query(query)
}

/// Build an inline `switch_inline_query_current_chat` button.
#[must_use]
pub fn inline_switch_query_current_chat(
    label: impl Into<String>,
    query: impl Into<String>,
) -> InlineKeyboardButton {
    InlineKeyboardButton::new(label).switch_inline_query_current_chat(query)
}

/// Build an inline clipboard `copy_text` button.
#[must_use]
pub fn inline_copy_text(label: impl Into<String>, text: impl Into<String>) -> InlineKeyboardButton {
    InlineKeyboardButton::new(label).copy_text(CopyTextButton::new(text))
}

/// Build an inert disabled inline button (`DisabledButton`).
#[must_use]
pub fn inline_disabled(label: impl Into<String>) -> InlineKeyboardButton {
    InlineKeyboardButton::new(label).disabled(DisabledButton::new())
}

// ---------------------------------------------------------------------------
// Typed Callback Data Codec
// ---------------------------------------------------------------------------

type SerializeFn<T> = fn(&T) -> String;
type DeserializeFn<T> = fn(&str) -> Option<T>;

/// Namespace-scoped callback payload codec enforcing Telegram's 1..=64 UTF-8 byte limit
/// and exact literal prefix isolation.
pub struct CallbackCodec<T> {
    namespace: String,
    delimiter: String,
    serialize: SerializeFn<T>,
    deserialize: DeserializeFn<T>,
    marker: PhantomData<fn(&T) -> T>,
}

impl<T> Clone for CallbackCodec<T> {
    fn clone(&self) -> Self {
        Self {
            namespace: self.namespace.clone(),
            delimiter: self.delimiter.clone(),
            serialize: self.serialize,
            deserialize: self.deserialize,
            marker: PhantomData,
        }
    }
}

impl<T> fmt::Debug for CallbackCodec<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallbackCodec")
            .field("namespace", &self.namespace)
            .field("delimiter", &self.delimiter)
            .finish_non_exhaustive()
    }
}

impl<T> CallbackCodec<T> {
    /// Create a typed codec with the default `":"` delimiter.
    ///
    /// # Errors
    /// Returns [`KeyboardError::InvalidCodecConfig`] if `namespace` is empty or contains `":"`.
    pub fn try_new(
        namespace: impl Into<String>,
        serialize: SerializeFn<T>,
        deserialize: DeserializeFn<T>,
    ) -> Result<Self, KeyboardError> {
        Self::try_with_delimiter(namespace, ":", serialize, deserialize)
    }

    /// Create a typed codec with a custom literal delimiter.
    ///
    /// # Errors
    /// Returns [`KeyboardError::InvalidCodecConfig`] if `namespace` or `delimiter` is empty
    /// or `namespace` contains `delimiter`.
    pub fn try_with_delimiter(
        namespace: impl Into<String>,
        delimiter: impl Into<String>,
        serialize: SerializeFn<T>,
        deserialize: DeserializeFn<T>,
    ) -> Result<Self, KeyboardError> {
        let namespace = namespace.into();
        let delimiter = delimiter.into();
        if namespace.is_empty() || delimiter.is_empty() || namespace.contains(delimiter.as_str()) {
            return Err(KeyboardError::InvalidCodecConfig);
        }
        Ok(Self {
            namespace,
            delimiter,
            serialize,
            deserialize,
            marker: PhantomData,
        })
    }

    /// Borrow the codec's namespace identifier.
    #[must_use]
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// Borrow the codec's literal delimiter.
    #[must_use]
    pub fn delimiter(&self) -> &str {
        &self.delimiter
    }

    /// Exact literal prefix (`"<namespace><delimiter>"`) carried by every encoded payload.
    #[must_use]
    pub fn prefix(&self) -> String {
        format!("{}{}", self.namespace, self.delimiter)
    }

    /// Literal prefix check (special regex or wildcard characters have no special meaning).
    #[must_use]
    pub fn matches_prefix(&self, raw: &str) -> bool {
        raw.strip_prefix(self.namespace.as_str())
            .and_then(|rest| rest.strip_prefix(self.delimiter.as_str()))
            .is_some()
    }

    /// Encode `value` into a validated `1..=64`-byte callback payload.
    pub fn pack(&self, value: &T) -> Result<String, KeyboardError> {
        let encoded = format!(
            "{}{}{}",
            self.namespace,
            self.delimiter,
            (self.serialize)(value)
        );
        validate_callback_data(&encoded)?;
        Ok(encoded)
    }

    /// Decode `raw`, returning [`KeyboardError::ForeignPrefix`] when another prefix owns it
    /// or [`KeyboardError::InvalidPayload`] when the value under our prefix is malformed.
    pub fn unpack(&self, raw: &str) -> Result<T, KeyboardError> {
        let Some(rest) = raw
            .strip_prefix(self.namespace.as_str())
            .and_then(|s| s.strip_prefix(self.delimiter.as_str()))
        else {
            return Err(KeyboardError::ForeignPrefix);
        };
        (self.deserialize)(rest).ok_or(KeyboardError::InvalidPayload)
    }
}

impl CallbackCodec<String> {
    /// Codec for arbitrary `String` payloads under `namespace`.
    pub fn string(namespace: impl Into<String>) -> Result<Self, KeyboardError> {
        Self::try_new(namespace, String::clone, |s| Some(s.to_owned()))
    }
}

impl CallbackCodec<i64> {
    /// Codec for signed 64-bit integers under `namespace`.
    pub fn int(namespace: impl Into<String>) -> Result<Self, KeyboardError> {
        Self::try_new(namespace, i64::to_string, |s| s.parse::<i64>().ok())
    }
}

impl CallbackCodec<bool> {
    /// Codec for boolean payloads (`"true"` / `"false"`) under `namespace`.
    pub fn boolean(namespace: impl Into<String>) -> Result<Self, KeyboardError> {
        Self::try_new(
            namespace,
            |&b| String::from(if b { "true" } else { "false" }),
            |s| match s {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            },
        )
    }
}

// ---------------------------------------------------------------------------
// Derivable CallbackData trait & writer/reader primitives
// ---------------------------------------------------------------------------

/// Owned callback payload string validated to fit within Telegram's 64-byte UTF-8 limit.
pub type CallbackString = String;

/// Statically typed, prefix-isolated callback payload (typically derived via `#[derive(CallbackData)]`).
///
/// Unlike [`CallbackCodec`], which binds runtime closures for ad-hoc encoding, `CallbackData`
/// associates a unique [`Self::PREFIX`] and [`Self::SEPARATOR`] directly with a Rust struct or
/// enum so handlers can match it with `router::callback_data::<T>()` and render buttons with
/// [`inline_callback_data`].
pub trait CallbackData: Sized + Send + Sync + 'static {
    /// Non-empty literal prefix isolating this type from other callback handlers.
    const PREFIX: &'static str;

    /// Non-empty literal field separator (defaults to `":"`).
    const SEPARATOR: &'static str = ":";

    /// Encode this value into a validated 1..=64 UTF-8 byte callback string.
    ///
    /// # Errors
    /// Returns [`KeyboardError::InvalidCodecConfig`] for invalid prefix/separator config,
    /// [`KeyboardError::InvalidPayload`] if a field contains or overlaps [`Self::SEPARATOR`],
    /// or [`KeyboardError::CallbackDataTooLong`] if the encoded payload exceeds 64 UTF-8 bytes.
    fn pack(&self) -> Result<CallbackString, KeyboardError>;

    /// Decode `raw` when it belongs to [`Self::PREFIX`].
    ///
    /// Returns `Ok(None)` when `raw` belongs to another prefix (so routing continues cleanly),
    /// `Ok(Some(value))` when decoded, or `Err(KeyboardError::InvalidPayload)` when `raw`
    /// starts with [`Self::PREFIX`] but has malformed or extra fields.
    ///
    /// # Errors
    /// Returns [`KeyboardError::InvalidCodecConfig`] or [`KeyboardError::InvalidPayload`].
    fn unpack(raw: &str) -> Result<Option<Self>, KeyboardError>;
}

fn has_separator_collision(component: &str, separator: &str) -> bool {
    let trailing = format!("{component}{separator}");
    if trailing.find(separator) != Some(component.len()) {
        return true;
    }
    let leading = format!("{separator}{component}");
    leading.rfind(separator) != Some(0)
}

fn validate_callback_config(prefix: &str, separator: &str) -> Result<(), KeyboardError> {
    if prefix.is_empty() || separator.is_empty() || has_separator_collision(prefix, separator) {
        return Err(KeyboardError::InvalidCodecConfig);
    }
    Ok(())
}

/// Incremental serializer used by `#[derive(CallbackData)]` and custom [`CallbackData`] impls.
#[derive(Clone, Debug)]
pub struct CallbackDataWriter {
    buf: String,
    separator: &'static str,
}

impl CallbackDataWriter {
    /// Begin packing a payload under `prefix` and `separator`.
    ///
    /// # Errors
    /// Returns [`KeyboardError::InvalidCodecConfig`] if `prefix` or `separator` is empty
    /// or overlaps.
    pub fn new(prefix: &'static str, separator: &'static str) -> Result<Self, KeyboardError> {
        validate_callback_config(prefix, separator)?;
        let mut buf = String::with_capacity(TELEGRAM_MAX_CALLBACK_DATA_BYTES);
        buf.push_str(prefix);
        Ok(Self { buf, separator })
    }

    /// Append one formatted field value after validating separator isolation.
    ///
    /// # Errors
    /// Returns [`KeyboardError::InvalidPayload`] if the formatted field contains or overlaps
    /// the configured separator.
    pub fn push<T: fmt::Display + ?Sized>(&mut self, value: &T) -> Result<(), KeyboardError> {
        let mut segment = String::new();
        let _ = write!(segment, "{value}");
        if has_separator_collision(&segment, self.separator) {
            return Err(KeyboardError::InvalidPayload);
        }
        self.buf.push_str(self.separator);
        self.buf.push_str(&segment);
        Ok(())
    }

    /// Validate Telegram's 1..=64 UTF-8 byte limit and return the packed string.
    ///
    /// # Errors
    /// Returns [`KeyboardError::CallbackDataEmpty`] or [`KeyboardError::CallbackDataTooLong`].
    pub fn finish(self) -> Result<CallbackString, KeyboardError> {
        validate_callback_data(&self.buf)?;
        Ok(self.buf)
    }
}

/// Incremental parser used by `#[derive(CallbackData)]` and custom [`CallbackData`] impls.
#[derive(Clone, Debug)]
pub struct CallbackDataReader<'a> {
    rest: Option<&'a str>,
    separator: &'static str,
}

impl<'a> CallbackDataReader<'a> {
    /// Match `raw` against `prefix` + `separator`.
    ///
    /// Returns `Ok(None)` when `raw` belongs to another prefix.
    ///
    /// # Errors
    /// Returns [`KeyboardError::InvalidCodecConfig`] if `prefix` or `separator` is invalid.
    pub fn new(
        raw: &'a str,
        prefix: &'static str,
        separator: &'static str,
    ) -> Result<Option<Self>, KeyboardError> {
        validate_callback_config(prefix, separator)?;
        if raw == prefix {
            return Ok(Some(Self {
                rest: None,
                separator,
            }));
        }
        let Some(after_prefix) = raw.strip_prefix(prefix) else {
            return Ok(None);
        };
        let Some(rest) = after_prefix.strip_prefix(separator) else {
            return Ok(None);
        };
        Ok(Some(Self {
            rest: Some(rest),
            separator,
        }))
    }

    /// Read the next raw field segment.
    ///
    /// # Errors
    /// Returns [`KeyboardError::InvalidPayload`] if no further segments remain.
    pub fn next_raw(&mut self) -> Result<&'a str, KeyboardError> {
        let rest = self.rest.take().ok_or(KeyboardError::InvalidPayload)?;
        if let Some(pos) = rest.find(self.separator) {
            let head = &rest[..pos];
            self.rest = Some(&rest[pos + self.separator.len()..]);
            Ok(head)
        } else {
            Ok(rest)
        }
    }

    /// Read and parse the next field segment using [`FromStr`].
    ///
    /// # Errors
    /// Returns [`KeyboardError::InvalidPayload`] when missing or unparseable.
    pub fn parse<T: FromStr>(&mut self) -> Result<T, KeyboardError> {
        let raw = self.next_raw()?;
        raw.parse::<T>().map_err(|_| KeyboardError::InvalidPayload)
    }

    /// Assert that no trailing unconsumed segments remain.
    ///
    /// # Errors
    /// Returns [`KeyboardError::InvalidPayload`] if extra segments are present.
    pub fn finish(self) -> Result<(), KeyboardError> {
        if self.rest.is_some() {
            return Err(KeyboardError::InvalidPayload);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn grid_width_zero_returns_error_and_builders_cover_all_button_kinds() {
        assert_eq!(
            ReplyKeyboard::grid([text_button("A")], 0),
            Err(KeyboardError::ZeroColumns)
        );
        assert_eq!(
            InlineKeyboard::grid([inline_url("Docs", "https://example.com")], 0),
            Err(KeyboardError::ZeroColumns)
        );

        let reply = ReplyKeyboard::builder()
            .text("Order")
            .contact("Share phone")
            .location("Share GPS")
            .next_row()
            .poll("Create quiz", Some("quiz"))
            .users("Pick user", KeyboardButtonRequestUsers::new(1))
            .chat("Pick chat", KeyboardButtonRequestChat::new(2, false))
            .web_app("Mini App", "https://app.example.com")
            .build()
            .one_time(true)
            .persistent(true)
            .resized(true)
            .selective(true)
            .placeholder("Type here");
        assert!(reply.matches_text("Order"));
        assert!(!reply.matches_text("Unknown"));
        let markup = reply.to_markup();
        assert_eq!(markup.keyboard.len(), 2);
        assert_eq!(markup.one_time_keyboard, Some(true));
        assert_eq!(markup.is_persistent, Some(true));
        assert_eq!(markup.resize_keyboard, Some(true));
        assert_eq!(markup.selective, Some(true));
        assert_eq!(markup.input_field_placeholder.as_deref(), Some("Type here"));

        let inline = InlineKeyboard::builder()
            .raw_callback("Ok", "act:ok")
            .url("Site", "https://example.com")
            .web_app("App", "https://app.example.com")
            .next_row()
            .switch_inline_query("Share", "q")
            .switch_inline_query_current_chat("Search", "q2")
            .copy_text("Copy", "CODE42")
            .disabled("Locked")
            .build()
            .expect("valid inline keyboard");
        assert_eq!(inline.inline_keyboard.len(), 2);
        assert!(inline.inline_keyboard[1][3].disabled.is_some());

        let adjusted = InlineKeyboard::builder()
            .url("1", "https://example.com/1")
            .url("2", "https://example.com/2")
            .url("3", "https://example.com/3")
            .url("4", "https://example.com/4")
            .adjust([2, 1])
            .build()
            .expect("valid adjusted keyboard");
        assert_eq!(adjusted.inline_keyboard.len(), 3);
        assert_eq!(adjusted.inline_keyboard[0].len(), 2);
        assert_eq!(adjusted.inline_keyboard[1].len(), 1);
        assert_eq!(adjusted.inline_keyboard[2].len(), 1);

        let invalid = InlineKeyboard::builder()
            .raw_callback("Bad", "")
            .url("Still chained", "https://example.com")
            .build();
        assert_eq!(invalid, Err(KeyboardError::CallbackDataEmpty));

        let pag = Pagination::new(5, 2).page(2);
        assert_eq!(pag.pages(), 3);
        assert_eq!(pag.range(), 2..4);
        assert_eq!(pag.previous_page(), Some(1));
        assert_eq!(pag.next_page(), Some(3));
    }

    #[test]
    fn callback_codec_enforces_exact_utf8_bytes_with_cyrillic_and_literal_prefixes() {
        // Raw boundary: 0, 1, 64, 65 bytes.
        assert_eq!(
            validate_callback_data(""),
            Err(KeyboardError::CallbackDataEmpty)
        );
        assert_eq!(validate_callback_data("a"), Ok(()));
        // 32 Cyrillic chars = 64 UTF-8 bytes -> OK.
        let cyr64 = "Я".repeat(32);
        assert_eq!(cyr64.len(), 64);
        assert_eq!(validate_callback_data(&cyr64), Ok(()));
        // 32 Cyrillic chars + 1 ASCII byte = 65 UTF-8 bytes -> TooLong.
        let cyr65 = format!("{cyr64}!");
        assert_eq!(
            validate_callback_data(&cyr65),
            Err(KeyboardError::CallbackDataTooLong { bytes: 65, max: 64 })
        );

        let str_codec = CallbackCodec::string("a.*").expect("special regex chars stay literal");
        let packed = str_codec.pack(&String::from("привет")).expect("pack");
        assert_eq!(packed, "a.*:привет");
        assert_eq!(str_codec.unpack(&packed), Ok(String::from("привет")));
        // Regex metacharacters in namespace must NOT match `aXX:foo`.
        assert_eq!(
            str_codec.unpack("aXX:foo"),
            Err(KeyboardError::ForeignPrefix)
        );

        let int_codec = CallbackCodec::int("page").expect("int codec");
        assert_eq!(int_codec.unpack("page:42"), Ok(42));
        assert_eq!(
            int_codec.unpack("page:oops"),
            Err(KeyboardError::InvalidPayload)
        );
        assert_eq!(
            int_codec.unpack("other:42"),
            Err(KeyboardError::ForeignPrefix)
        );

        let bool_codec = CallbackCodec::boolean("flag").expect("bool codec");
        assert_eq!(bool_codec.unpack("flag:true"), Ok(true));
        assert_eq!(bool_codec.unpack("flag:false"), Ok(false));
        assert_eq!(
            bool_codec.unpack("flag:1"),
            Err(KeyboardError::InvalidPayload)
        );
    }

    #[test]
    fn grid_handles_large_column_width_without_overallocating() {
        let empty = ReplyKeyboard::grid(Vec::new(), usize::MAX).expect("empty grid");
        assert!(empty.rows().is_empty());

        let single = InlineKeyboard::grid([inline_url("A", "https://example.com")], usize::MAX)
            .expect("single grid");
        assert_eq!(single.rows().len(), 1);
        assert_eq!(single.rows()[0].len(), 1);

        let multi = ReplyKeyboard::grid([text_button("1"), text_button("2"), text_button("3")], 2)
            .expect("2-col grid");
        assert_eq!(multi.rows().len(), 2);
        assert_eq!(multi.rows()[0].len(), 2);
        assert_eq!(multi.rows()[1].len(), 1);
    }
}
