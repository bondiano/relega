//! Reply/inline keyboard builders and typed 64-byte callback payload codecs (`P6`: `AC-P6.1`, `AC-P6.2`).
//!
//! Works under `#![no_std]` with `alloc` when `feature = "telegram"` is enabled.

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;
use core::mem;

use relega_types::model::{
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
    /// Grid column width must be at least 1 (`AC-P6.1`).
    #[error("keyboard grid column width must be greater than zero")]
    ZeroColumns,
    /// Callback data payload cannot be empty (`AC-P6.2`).
    #[error("callback_data cannot be empty (must be 1..=64 UTF-8 bytes)")]
    CallbackDataEmpty,
    /// Callback data payload exceeded Telegram's 64-byte UTF-8 limit (`AC-P6.2`).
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

/// Validate Telegram's `1..=64` UTF-8 byte limit on `callback_data` (`AC-P6.2`).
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
// Reply Keyboards (`AC-P6.1`)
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

    /// Returns `true` if `text` matches any button label in this reply keyboard (`AC-P6.1`).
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
// Inline Keyboards (`AC-P6.1`)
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

/// Fluent row-by-row builder for [`InlineKeyboard`].
#[derive(Clone, Debug, Default)]
pub struct InlineKeyboardBuilder {
    rows: Vec<Vec<InlineKeyboardButton>>,
    current: Vec<InlineKeyboardButton>,
}

impl InlineKeyboardBuilder {
    /// Start an empty builder.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            rows: Vec::new(),
            current: Vec::new(),
        }
    }

    /// Append a custom [`InlineKeyboardButton`] to the current row.
    #[must_use]
    pub fn button(mut self, button: InlineKeyboardButton) -> Self {
        self.current.push(button);
        self
    }

    /// Append a validated callback button encoded via `codec`.
    pub fn callback<T>(
        self,
        label: impl Into<String>,
        codec: &CallbackCodec<T>,
        value: &T,
    ) -> Result<Self, KeyboardError> {
        Ok(self.button(inline_callback(label, codec, value)?))
    }

    /// Append a validated raw callback button (checking the 1..=64-byte Telegram limit).
    pub fn raw_callback(
        self,
        label: impl Into<String>,
        data: impl Into<String>,
    ) -> Result<Self, KeyboardError> {
        Ok(self.button(inline_raw_callback(label, data)?))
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

    /// Build the completed [`InlineKeyboard`].
    #[must_use]
    pub fn build(mut self) -> InlineKeyboard {
        if !self.current.is_empty() {
            self.rows.push(self.current);
        }
        InlineKeyboard::new(self.rows)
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
// Typed Callback Data Codec (`AC-P6.2`)
// ---------------------------------------------------------------------------

type SerializeFn<T> = fn(&T) -> String;
type DeserializeFn<T> = fn(&str) -> Option<T>;

/// Namespace-scoped callback payload codec enforcing Telegram's 1..=64 UTF-8 byte limit
/// and exact literal prefix isolation (`AC-P6.2`).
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

    /// Encode `value` into a validated `1..=64`-byte callback payload (`AC-P6.2`).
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
            .expect("ok")
            .url("Site", "https://example.com")
            .web_app("App", "https://app.example.com")
            .next_row()
            .switch_inline_query("Share", "q")
            .switch_inline_query_current_chat("Search", "q2")
            .copy_text("Copy", "CODE42")
            .disabled("Locked")
            .build()
            .to_markup();
        assert_eq!(inline.inline_keyboard.len(), 2);
        assert!(inline.inline_keyboard[1][3].disabled.is_some());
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
