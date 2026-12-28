//! Reusable short `wait` matchers, miss policy, and single-owner wait slots.
//!
//! All declarative [`WaitSpec`] matchers, [`TextPattern`], [`WaitNumber`],
//! [`is_valid_email`], and [`ChoiceSpec`] work under `#![no_std]` with `alloc`.
//! With the `std` feature enabled, handlers arm or cancel short in-memory waits
//! via `WaitHandle` (from `Context::wait` or as a `FromContext` extractor)
//! without ever blocking the actor's receive loop.

#[cfg(feature = "telegram")]
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;
use core::str::FromStr;

#[cfg(feature = "std")]
use core::any::Any;
#[cfg(feature = "std")]
use core::error::Error as CoreError;
#[cfg(feature = "std")]
use core::future::Future;
#[cfg(feature = "std")]
use core::pin::Pin;
#[cfg(feature = "std")]
use core::sync::atomic::{AtomicBool, Ordering};
#[cfg(feature = "std")]
use core::time::Duration;
#[cfg(feature = "std")]
use std::sync::{Arc, Mutex, PoisonError};

#[cfg(feature = "telegram")]
use relega_telegram_types::model::{
    Audio, CallbackQuery, InlineKeyboardButton, InlineKeyboardMarkup, Message, PhotoSize,
    SuccessfulPayment, Update, Video, Voice,
};
#[cfg(feature = "telegram")]
use relega_telegram_types::update_info::UpdateEvent;

#[cfg(feature = "std")]
use crate::bot::{Change, Context, DefaultEvent, Program};
#[cfg(feature = "telegram")]
use crate::router::Command;
#[cfg(feature = "std")]
use crate::scope::TurnScope;
#[cfg(feature = "telegram")]
use crate::update::{UpdateView, parse_command};

/// Monotonic per-actor identifier assigned to each armed short `wait`.
///
/// Late timeout notifications carry the [`WaitAttemptId`] of the attempt that
/// scheduled them so they can never cancel a newer wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WaitAttemptId(pub u64);

impl WaitAttemptId {
    /// Raw monotonic counter value.
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

/// Zero-dependency text pattern used by `wait_hears` and `wait_callback_matching`.
pub enum TextPattern {
    /// Case-sensitive exact string match.
    Exact(String),
    /// Matches if the input equals any candidate string.
    OneOf(Vec<String>),
    /// Matches inputs starting with the prefix.
    Prefix(String),
    /// Matches inputs ending with the suffix.
    Suffix(String),
    /// Matches inputs containing the substring.
    Contains(String),
    /// Glob wildcard pattern supporting `*` (any sequence of chars) and `?` (single char).
    Wildcard(String),
    /// Caller-supplied predicate (for example a compiled regex closure).
    Custom(Box<dyn Fn(&str) -> bool + Send + Sync>),
}

impl fmt::Debug for TextPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exact(value) => f.debug_tuple("Exact").field(value).finish(),
            Self::OneOf(values) => f.debug_tuple("OneOf").field(values).finish(),
            Self::Prefix(value) => f.debug_tuple("Prefix").field(value).finish(),
            Self::Suffix(value) => f.debug_tuple("Suffix").field(value).finish(),
            Self::Contains(value) => f.debug_tuple("Contains").field(value).finish(),
            Self::Wildcard(value) => f.debug_tuple("Wildcard").field(value).finish(),
            Self::Custom(_) => f.write_str("Custom(..)"),
        }
    }
}

impl TextPattern {
    /// Match exact text.
    pub fn exact(value: impl Into<String>) -> Self {
        Self::Exact(value.into())
    }

    /// Match any of the supplied texts.
    pub fn one_of(values: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self::OneOf(values.into_iter().map(Into::into).collect())
    }

    /// Match a prefix.
    pub fn prefix(value: impl Into<String>) -> Self {
        Self::Prefix(value.into())
    }

    /// Match a suffix.
    pub fn suffix(value: impl Into<String>) -> Self {
        Self::Suffix(value.into())
    }

    /// Match a substring.
    pub fn contains(value: impl Into<String>) -> Self {
        Self::Contains(value.into())
    }

    /// Match a wildcard pattern (`*` matches 0+ chars, `?` matches 1 char).
    pub fn wildcard(value: impl Into<String>) -> Self {
        Self::Wildcard(value.into())
    }

    /// Match using an arbitrary pure predicate.
    pub fn custom(predicate: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        Self::Custom(Box::new(predicate))
    }

    /// Test whether `input` satisfies this pattern.
    #[must_use]
    pub fn matches(&self, input: &str) -> bool {
        match self {
            Self::Exact(expected) => input == expected,
            Self::OneOf(values) => values.iter().any(|v| v == input),
            Self::Prefix(prefix) => input.starts_with(prefix.as_str()),
            Self::Suffix(suffix) => input.ends_with(suffix.as_str()),
            Self::Contains(needle) => input.contains(needle.as_str()),
            Self::Wildcard(pattern) => wildcard_matches(pattern, input),
            Self::Custom(predicate) => predicate(input),
        }
    }
}

fn wildcard_matches(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let chars: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0_usize, 0_usize);
    let mut star_pat: Option<usize> = None;
    let mut star_pos = 0_usize;

    while t < chars.len() {
        if p < pat.len() && (pat[p] == '?' || pat[p] == chars[t]) {
            p += 1;
            t += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star_pat = Some(p);
            star_pos = t;
            p += 1;
        } else if let Some(sp) = star_pat {
            p = sp + 1;
            star_pos += 1;
            t = star_pos;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }
    p == pat.len()
}

/// Numeric types accepted by `wait_number`.
///
/// Floating-point implementations reject `NaN` and infinities.
pub trait WaitNumber: FromStr + PartialOrd + Send + Sync + 'static {
    /// Returns `false` for non-finite numbers such as `NaN` or `±inf`.
    fn is_finite_number(&self) -> bool {
        true
    }
}

macro_rules! impl_int_wait_number {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl WaitNumber for $ty {}
        )+
    };
}

impl_int_wait_number!(
    i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize
);

impl WaitNumber for f32 {
    fn is_finite_number(&self) -> bool {
        self.is_finite()
    }
}

impl WaitNumber for f64 {
    fn is_finite_number(&self) -> bool {
        self.is_finite()
    }
}

/// Parse a trimmed numeric string within inclusive `[min, max]` bounds.
pub fn parse_bounded_number<T: WaitNumber>(
    input: &str,
    min: Option<&T>,
    max: Option<&T>,
) -> Option<T> {
    let value = input.trim().parse::<T>().ok()?;
    if !value.is_finite_number() {
        return None;
    }
    if min.is_some_and(|lo| value < *lo) {
        return None;
    }
    if max.is_some_and(|hi| value > *hi) {
        return None;
    }
    Some(value)
}

/// Pure-Rust email format check matching `^[^\s@]+@[^\s@]+\.[^\s@]+$`.
#[must_use]
pub fn is_valid_email(input: &str) -> bool {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = trimmed.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.contains('@') {
        return false;
    }
    let Some((host, tld)) = domain.rsplit_once('.') else {
        return false;
    };
    !host.is_empty()
        && !tld.is_empty()
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
}

/// Validate and trim a phone string (optional leading `+`, ASCII digits, spaces,
/// hyphens, or parentheses, containing 7..=15 digits).
#[must_use]
pub fn parse_phone(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let valid_chars = trimmed.chars().enumerate().all(|(i, c)| {
        c.is_ascii_digit() || matches!(c, ' ' | '-' | '(' | ')') || (i == 0 && c == '+')
    });
    let digit_count = trimmed.chars().filter(char::is_ascii_digit).count();
    (valid_chars && (7..=15).contains(&digit_count)).then(|| String::from(trimmed))
}

/// Pure-Rust phone number format check matching [`parse_phone`].
#[must_use]
pub fn is_valid_phone(raw: &str) -> bool {
    parse_phone(raw).is_some()
}

/// Command matched by [`wait_commands`].
#[cfg(feature = "telegram")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedCommand {
    /// Matched command name without leading `/` or `@username`.
    pub name: String,
    /// Optional `@username` target present in the command token.
    pub bot_username: Option<String>,
    /// Everything after the command token with leading whitespace trimmed.
    pub args: String,
}

/// Callback query matched by [`wait_callback`] or [`wait_callback_matching`].
#[cfg(feature = "telegram")]
#[derive(Debug, Clone, PartialEq)]
pub struct CallbackInput {
    /// Telegram `callback_query.id` for `answerCallbackQuery`.
    pub id: String,
    /// Callback data payload.
    pub data: String,
    /// Full callback query object.
    pub query: Box<CallbackQuery>,
}

/// Photo matched by [`wait_photo`].
#[cfg(feature = "telegram")]
#[derive(Debug, Clone, PartialEq)]
pub struct PhotoInput {
    /// Largest supplied photo `file_id`.
    pub file_id: String,
    /// All photo sizes supplied by Telegram.
    pub sizes: Vec<PhotoSize>,
}

/// One labeled option inside a [`ChoiceSpec`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceOption<T> {
    /// Button text displayed to the user.
    pub label: String,
    /// Domain value returned when this option is selected.
    pub value: T,
}

impl<T> ChoiceOption<T> {
    /// Construct a labeled choice option.
    pub fn new(label: impl Into<String>, value: T) -> Self {
        Self {
            label: label.into(),
            value,
        }
    }
}

/// Pure, runtime-agnostic choice specification mapping button indices to domain values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceSpec<T> {
    prefix: String,
    options: Vec<ChoiceOption<T>>,
}

impl<T> ChoiceSpec<T> {
    /// Build a choice specification using the default `"choice"` callback prefix.
    pub fn new(options: impl IntoIterator<Item = (impl Into<String>, T)>) -> Self {
        Self {
            prefix: String::from("choice"),
            options: options
                .into_iter()
                .map(|(label, value)| ChoiceOption::new(label, value))
                .collect(),
        }
    }

    /// Build a choice specification from explicit [`ChoiceOption`] values.
    pub fn from_options(options: Vec<ChoiceOption<T>>) -> Self {
        Self {
            prefix: String::from("choice"),
            options,
        }
    }

    /// Override the callback payload prefix (`"<prefix>:<index>"`).
    #[must_use]
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    /// Borrow the callback prefix.
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// Borrow configured options.
    pub fn options(&self) -> &[ChoiceOption<T>] {
        &self.options
    }

    /// Encode the canonical callback data for option `index`.
    pub fn callback_data(&self, index: usize) -> Option<String> {
        (index < self.options.len()).then(|| format!("{}:{index}", self.prefix))
    }

    /// Decode and validate a callback payload, returning `(index, value)`.
    ///
    /// Foreign prefixes, non-canonical indices (such as `"choice:01"` or `"+0"`),
    /// and out-of-range indices return `None`.
    pub fn resolve_callback(&self, data: &str) -> Option<(usize, T)>
    where
        T: Clone,
    {
        let prefix = self.prefix.as_str();
        let rest = data.strip_prefix(prefix)?.strip_prefix(':')?;
        let index: usize = rest.parse().ok()?;
        if index.to_string() != rest {
            return None;
        }
        let option = self.options.get(index)?;
        Some((index, option.value.clone()))
    }

    /// Build a single-column Telegram inline keyboard for these options.
    #[cfg(feature = "telegram")]
    pub fn inline_keyboard(&self) -> InlineKeyboardMarkup {
        self.inline_keyboard_columns(1)
    }

    /// Build a multi-column Telegram inline keyboard for these options.
    #[cfg(feature = "telegram")]
    pub fn inline_keyboard_columns(&self, columns: usize) -> InlineKeyboardMarkup {
        let width = columns.max(1);
        let mut rows = Vec::new();
        let mut current = Vec::with_capacity(width);
        for (index, option) in self.options.iter().enumerate() {
            current.push(
                InlineKeyboardButton::new(option.label.clone())
                    .callback_data(format!("{}:{index}", self.prefix)),
            );
            if current.len() == width {
                rows.push(current);
                current = Vec::with_capacity(width);
            }
        }
        if !current.is_empty() {
            rows.push(current);
        }
        InlineKeyboardMarkup::new(rows)
    }
}

/// Domain value produced when a user picks an option from [`wait_choice`].
#[cfg(feature = "telegram")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceSelection<T> {
    /// Selected domain value.
    pub value: T,
    /// Zero-based index of the chosen option.
    pub index: usize,
    /// Telegram `callback_query.id` for answering the button click.
    pub callback_query_id: String,
}

/// Telegram bypass classifier: fresh commands, `shipping_query`, and
/// `pre_checkout_query` pass through to the router unless consumed by the wait itself.
#[cfg(feature = "telegram")]
#[must_use]
pub fn telegram_wait_bypass(update: &Update) -> bool {
    let Ok(view) = UpdateView::parse(update) else {
        return false;
    };
    match view.event() {
        UpdateEvent::ShippingQuery(_) | UpdateEvent::PreCheckoutQuery(_) => true,
        UpdateEvent::Message(msg) => parse_command(msg).is_some(),
        _ => false,
    }
}

/// Declarative event extractor reusable across pure `#![no_std]` scenes and
/// continuation-based short waits.
pub struct WaitSpec<M, T, F = fn(&M) -> Option<T>> {
    extract: F,
    bypass: fn(&M) -> bool,
    marker: PhantomData<fn(&M) -> Option<T>>,
}

impl<M, T, F> fmt::Debug for WaitSpec<M, T, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WaitSpec").finish_non_exhaustive()
    }
}

impl<M, T, F> WaitSpec<M, T, F>
where
    F: Fn(&M) -> Option<T> + Send + Sync + 'static,
{
    /// Construct a wait specification with a custom extractor and bypass predicate.
    pub const fn new(extract: F, bypass: fn(&M) -> bool) -> Self {
        Self {
            extract,
            bypass,
            marker: PhantomData,
        }
    }

    /// Override which non-matching events bypass this wait and reach the router.
    #[must_use]
    pub const fn bypass_when(mut self, bypass: fn(&M) -> bool) -> Self {
        self.bypass = bypass;
        self
    }

    /// Evaluate the specification synchronously against one incoming event.
    #[must_use]
    pub fn evaluate(&self, event: &M) -> Option<T> {
        (self.extract)(event)
    }

    /// Test whether a non-matching event should bypass this wait to the router.
    #[must_use]
    pub fn should_bypass(&self, event: &M) -> bool {
        (self.bypass)(event)
    }

    /// Refine this specification with an additional predicate on the extracted value.
    pub fn filter<P>(
        self,
        predicate: P,
    ) -> WaitSpec<M, T, impl Fn(&M) -> Option<T> + Send + Sync + 'static>
    where
        M: 'static,
        T: 'static,
        P: Fn(&T) -> bool + Send + Sync + 'static,
    {
        let extract = self.extract;
        WaitSpec::new(
            move |event| extract(event).filter(|value| predicate(value)),
            self.bypass,
        )
    }

    /// Transform and optionally reject the extracted value.
    pub fn filter_map<U, Map>(
        self,
        map: Map,
    ) -> WaitSpec<M, U, impl Fn(&M) -> Option<U> + Send + Sync + 'static>
    where
        M: 'static,
        T: 'static,
        U: 'static,
        Map: Fn(T) -> Option<U> + Send + Sync + 'static,
    {
        let extract = self.extract;
        WaitSpec::new(move |event| extract(event).and_then(&map), self.bypass)
    }

    /// Attach a continuation producing a [`WaitPlan`] ready to arm on [`WaitHandle::arm`].
    ///
    /// Accepts `async fn(T, Context<'_, S, D, M>) -> Result<Change<S>, E>`, closures
    /// returning `'static` futures (such as `ready(...)` or owned `async move`), and
    /// closures returning `Box::pin(async move { ... })` that borrow `ctx`.
    #[cfg(feature = "std")]
    pub fn then<S, E, D, C>(self, continuation: C) -> WaitPlan<S, E, D, M>
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
        T: Send + 'static,
        C: for<'a> WaitCallback<'a, T, S, E, D, M, ()> + Send + 'static,
    {
        self.then_reply(continuation)
    }

    /// Attach a continuation returning a typed reply `R` via [`Change::Reply`] or
    /// [`Change::SetAndReply`].
    #[cfg(feature = "std")]
    pub fn then_reply<S, E, D, R, C>(self, continuation: C) -> WaitPlan<S, E, D, M, R>
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
        R: Send + 'static,
        T: Send + 'static,
        C: for<'a> WaitCallback<'a, T, S, E, D, M, R> + Send + 'static,
    {
        WaitPlan {
            runner: Box::new(FnOnceWaitRunner {
                extract: self.extract,
                continuation,
                marker: PhantomData,
            }),
            miss: None,
            bypass: self.bypass,
            timeout: None,
            deadline_ms: None,
        }
    }
}

/// Wait for any portable application event (cloned).
pub fn any_event<M: Clone + 'static>()
-> WaitSpec<M, M, impl Fn(&M) -> Option<M> + Send + Sync + 'static> {
    WaitSpec::new(|event: &M| Some(event.clone()), |_| false)
}

/// Wait for any portable application event satisfying `predicate`.
pub fn predicate<M: Clone + 'static>(
    check: impl Fn(&M) -> bool + Send + Sync + 'static,
) -> WaitSpec<M, M, impl Fn(&M) -> Option<M> + Send + Sync + 'static> {
    WaitSpec::new(
        move |event: &M| check(event).then(|| event.clone()),
        |_| false,
    )
}

/// Wait for any portable application event extracted by `extract`.
pub fn matching<M: 'static, T: 'static>(
    extract: impl Fn(&M) -> Option<T> + Send + Sync + 'static,
) -> WaitSpec<M, T, impl Fn(&M) -> Option<T> + Send + Sync + 'static> {
    WaitSpec::new(extract, |_| false)
}

// ---------------------------------------------------------------------------
// Telegram wait constructors
// ---------------------------------------------------------------------------

#[cfg(feature = "telegram")]
fn fresh_message(update: &Update) -> Option<&Message> {
    match UpdateView::parse(update).ok()?.event() {
        UpdateEvent::Message(msg) => Some(msg),
        _ => None,
    }
}

#[cfg(feature = "telegram")]
fn plain_message_text(update: &Update) -> Option<&str> {
    let msg = fresh_message(update)?;
    if parse_command(msg).is_some() {
        return None;
    }
    msg.text.as_deref()
}

/// Wait for any Telegram [`Update`].
#[cfg(feature = "telegram")]
pub fn wait_any() -> WaitSpec<Update, Update, impl Fn(&Update) -> Option<Update> + Send + Sync> {
    WaitSpec::new(|update: &Update| Some(update.clone()), telegram_wait_bypass)
}

/// Wait for a specific Telegram command (leading `/` optional).
#[cfg(feature = "telegram")]
pub fn wait_command(
    name: impl Into<String>,
) -> WaitSpec<Update, Command, impl Fn(&Update) -> Option<Command> + Send + Sync> {
    let expected = name.into().trim_start_matches('/').to_owned();
    WaitSpec::new(
        move |update: &Update| {
            let msg = fresh_message(update)?;
            let parsed = parse_command(msg)?;
            (parsed.matches_name(&expected) && parsed.matches_bot(None)).then(|| Command {
                args: parsed.args.to_owned(),
            })
        },
        telegram_wait_bypass,
    )
}

/// Wait for a specific Telegram command addressed bare or to `bot_username`.
#[cfg(feature = "telegram")]
pub fn wait_command_for(
    name: impl Into<String>,
    bot_username: impl Into<String>,
) -> WaitSpec<Update, Command, impl Fn(&Update) -> Option<Command> + Send + Sync> {
    let expected = name.into().trim_start_matches('/').to_owned();
    let bot = bot_username.into().trim_start_matches('@').to_owned();
    WaitSpec::new(
        move |update: &Update| {
            let msg = fresh_message(update)?;
            let parsed = parse_command(msg)?;
            (parsed.matches_name(&expected) && parsed.matches_bot(Some(&bot))).then(|| Command {
                args: parsed.args.to_owned(),
            })
        },
        telegram_wait_bypass,
    )
}

/// Wait for any command in `names` (leading `/` optional on each entry).
#[cfg(feature = "telegram")]
pub fn wait_commands(
    names: impl IntoIterator<Item = impl Into<String>>,
) -> WaitSpec<Update, MatchedCommand, impl Fn(&Update) -> Option<MatchedCommand> + Send + Sync> {
    let expected: Vec<String> = names
        .into_iter()
        .map(|n| n.into().trim_start_matches('/').to_owned())
        .collect();
    WaitSpec::new(
        move |update: &Update| {
            let msg = fresh_message(update)?;
            let parsed = parse_command(msg)?;
            (parsed.matches_bot(None) && expected.iter().any(|name| parsed.matches_name(name)))
                .then(|| MatchedCommand {
                    name: parsed.name.to_owned(),
                    bot_username: parsed.bot_username.map(ToOwned::to_owned),
                    args: parsed.args.to_owned(),
                })
        },
        telegram_wait_bypass,
    )
}

/// Wait for any command in `names` addressed bare or to `bot_username`.
#[cfg(feature = "telegram")]
pub fn wait_commands_for(
    names: impl IntoIterator<Item = impl Into<String>>,
    bot_username: impl Into<String>,
) -> WaitSpec<Update, MatchedCommand, impl Fn(&Update) -> Option<MatchedCommand> + Send + Sync> {
    let expected: Vec<String> = names
        .into_iter()
        .map(|n| n.into().trim_start_matches('/').to_owned())
        .collect();
    let bot = bot_username.into().trim_start_matches('@').to_owned();
    WaitSpec::new(
        move |update: &Update| {
            let msg = fresh_message(update)?;
            let parsed = parse_command(msg)?;
            (parsed.matches_bot(Some(&bot))
                && expected.iter().any(|name| parsed.matches_name(name)))
            .then(|| MatchedCommand {
                name: parsed.name.to_owned(),
                bot_username: parsed.bot_username.map(ToOwned::to_owned),
                args: parsed.args.to_owned(),
            })
        },
        telegram_wait_bypass,
    )
}

/// Wait for a plain text message without a leading command entity.
#[cfg(feature = "telegram")]
pub fn wait_text() -> WaitSpec<Update, String, impl Fn(&Update) -> Option<String> + Send + Sync> {
    WaitSpec::new(
        |update: &Update| plain_message_text(update).map(ToOwned::to_owned),
        telegram_wait_bypass,
    )
}

/// Wait for a plain text message matching `pattern`.
#[cfg(feature = "telegram")]
pub fn wait_hears(
    pattern: TextPattern,
) -> WaitSpec<Update, String, impl Fn(&Update) -> Option<String> + Send + Sync> {
    WaitSpec::new(
        move |update: &Update| {
            let text = plain_message_text(update)?;
            pattern.matches(text).then(|| text.to_owned())
        },
        telegram_wait_bypass,
    )
}

/// Wait for any non-command fresh Telegram [`Message`] (including text, media, and captions).
///
/// Commands and `edited_message` updates are excluded so commands pass through to the
/// router.
#[cfg(feature = "telegram")]
pub fn wait_message() -> WaitSpec<Update, Message, impl Fn(&Update) -> Option<Message> + Send + Sync>
{
    WaitSpec::new(
        |update: &Update| {
            let msg = fresh_message(update)?;
            parse_command(msg).is_none().then(|| msg.clone())
        },
        telegram_wait_bypass,
    )
}

/// Wait for any callback query carrying callback `data`.
#[cfg(feature = "telegram")]
pub fn wait_callback()
-> WaitSpec<Update, CallbackInput, impl Fn(&Update) -> Option<CallbackInput> + Send + Sync> {
    WaitSpec::new(
        |update: &Update| {
            let query = UpdateView::parse(update).ok()?.callback_query()?;
            let data = query.data.as_deref()?;
            Some(CallbackInput {
                id: query.id.clone(),
                data: data.to_owned(),
                query: Box::new(query.clone()),
            })
        },
        telegram_wait_bypass,
    )
}

/// Wait for a callback query whose `data` matches `pattern`.
#[cfg(feature = "telegram")]
pub fn wait_callback_matching(
    pattern: TextPattern,
) -> WaitSpec<Update, CallbackInput, impl Fn(&Update) -> Option<CallbackInput> + Send + Sync> {
    WaitSpec::new(
        move |update: &Update| {
            let query = UpdateView::parse(update).ok()?.callback_query()?;
            let data = query.data.as_deref()?;
            pattern.matches(data).then(|| CallbackInput {
                id: query.id.clone(),
                data: data.to_owned(),
                query: Box::new(query.clone()),
            })
        },
        telegram_wait_bypass,
    )
}

/// Wait for a Telegram photo message with at least one size.
#[cfg(feature = "telegram")]
pub fn wait_photo()
-> WaitSpec<Update, PhotoInput, impl Fn(&Update) -> Option<PhotoInput> + Send + Sync> {
    WaitSpec::new(
        |update: &Update| {
            let msg = fresh_message(update)?;
            let sizes = msg.photo.as_ref()?;
            let largest = sizes.last()?;
            Some(PhotoInput {
                file_id: largest.file_id.clone(),
                sizes: sizes.clone(),
            })
        },
        telegram_wait_bypass,
    )
}

/// Wait for a Telegram audio message.
#[cfg(feature = "telegram")]
pub fn wait_audio() -> WaitSpec<Update, Audio, impl Fn(&Update) -> Option<Audio> + Send + Sync> {
    WaitSpec::new(
        |update: &Update| fresh_message(update)?.audio.as_deref().cloned(),
        telegram_wait_bypass,
    )
}

/// Wait for a Telegram video message.
#[cfg(feature = "telegram")]
pub fn wait_video() -> WaitSpec<Update, Video, impl Fn(&Update) -> Option<Video> + Send + Sync> {
    WaitSpec::new(
        |update: &Update| fresh_message(update)?.video.as_deref().cloned(),
        telegram_wait_bypass,
    )
}

/// Wait for a Telegram voice message.
#[cfg(feature = "telegram")]
pub fn wait_voice() -> WaitSpec<Update, Voice, impl Fn(&Update) -> Option<Voice> + Send + Sync> {
    WaitSpec::new(
        |update: &Update| fresh_message(update)?.voice.as_deref().cloned(),
        telegram_wait_bypass,
    )
}

/// Wait for a numeric plain-text reply within inclusive `[min, max]` bounds.
#[cfg(feature = "telegram")]
pub fn wait_number<T: WaitNumber>(
    min: Option<T>,
    max: Option<T>,
) -> WaitSpec<Update, T, impl Fn(&Update) -> Option<T> + Send + Sync> {
    WaitSpec::new(
        move |update: &Update| {
            let text = plain_message_text(update)?;
            parse_bounded_number(text, min.as_ref(), max.as_ref())
        },
        telegram_wait_bypass,
    )
}

/// Wait for a valid email address in a plain-text message.
#[cfg(feature = "telegram")]
pub fn wait_email() -> WaitSpec<Update, String, impl Fn(&Update) -> Option<String> + Send + Sync> {
    WaitSpec::new(
        |update: &Update| {
            let text = plain_message_text(update)?.trim();
            is_valid_email(text).then(|| text.to_owned())
        },
        telegram_wait_bypass,
    )
}

/// Wait for a callback selecting one option from `spec`, returning its domain value.
#[cfg(feature = "telegram")]
pub fn wait_choice<T: Clone + Send + Sync + 'static>(
    spec: ChoiceSpec<T>,
) -> WaitSpec<
    Update,
    ChoiceSelection<T>,
    impl Fn(&Update) -> Option<ChoiceSelection<T>> + Send + Sync,
> {
    WaitSpec::new(
        move |update: &Update| {
            let query = UpdateView::parse(update).ok()?.callback_query()?;
            let data = query.data.as_deref()?;
            let (index, value) = spec.resolve_callback(data)?;
            Some(ChoiceSelection {
                value,
                index,
                callback_query_id: query.id.clone(),
            })
        },
        telegram_wait_bypass,
    )
}

/// Wait for a Telegram update satisfying a custom predicate.
#[cfg(feature = "telegram")]
pub fn wait_for(
    check: impl Fn(&Update) -> bool + Send + Sync + 'static,
) -> WaitSpec<Update, Update, impl Fn(&Update) -> Option<Update> + Send + Sync> {
    WaitSpec::new(
        move |update: &Update| check(update).then(|| update.clone()),
        telegram_wait_bypass,
    )
}

/// Wait for a Telegram update mapped by a custom extractor.
#[cfg(feature = "telegram")]
pub fn wait_for_map<T: 'static>(
    extract: impl Fn(&Update) -> Option<T> + Send + Sync + 'static,
) -> WaitSpec<Update, T, impl Fn(&Update) -> Option<T> + Send + Sync> {
    WaitSpec::new(extract, telegram_wait_bypass)
}

/// Wait for a `successful_payment` matching exact `expected_payload`, `expected_currency`,
/// and `expected_total_amount`.
///
/// Foreign orders, mismatched payloads, or wrong amounts do not match and leave the wait open
/// while `shipping_query` and `pre_checkout_query` bypass to the router as usual.
#[cfg(feature = "telegram")]
pub fn wait_successful_payment(
    expected_payload: impl Into<String>,
    expected_currency: impl Into<String>,
    expected_total_amount: i64,
) -> WaitSpec<Update, SuccessfulPayment, impl Fn(&Update) -> Option<SuccessfulPayment> + Send + Sync>
{
    let expected_payload = expected_payload.into();
    let expected_currency = expected_currency.into();
    WaitSpec::new(
        move |update: &Update| {
            let payment = fresh_message(update)?.successful_payment.as_deref()?;
            let matches = payment.invoice_payload == expected_payload
                && payment.currency.eq_ignore_ascii_case(&expected_currency)
                && payment.total_amount == expected_total_amount;
            matches.then(|| payment.clone())
        },
        telegram_wait_bypass,
    )
}

// ---------------------------------------------------------------------------
// Single-owner continuation slot & turn directive (`std` feature)
// ---------------------------------------------------------------------------

/// Turn-scoped wait control borrowed by [`crate::bot::Context`].
///
/// Zero-sized when `feature = "std"` is disabled.
#[derive(Clone, Copy)]
pub(crate) struct WaitScope<'a> {
    #[cfg(feature = "std")]
    cell: Option<&'a Arc<TurnWaitCell>>,
    #[cfg(not(feature = "std"))]
    marker: PhantomData<&'a ()>,
}

impl WaitScope<'_> {
    pub(crate) const fn detached() -> Self {
        Self {
            #[cfg(feature = "std")]
            cell: None,
            #[cfg(not(feature = "std"))]
            marker: PhantomData,
        }
    }

    #[cfg(feature = "std")]
    pub(crate) const fn attached(cell: &Arc<TurnWaitCell>) -> WaitScope<'_> {
        WaitScope { cell: Some(cell) }
    }

    #[cfg(feature = "std")]
    pub(crate) fn handle_with_scope<S, D, M>(self, scope: &TurnScope) -> WaitHandle<S, D, M> {
        if let Some(cell) = self.cell {
            return WaitHandle {
                cell: Some(Arc::clone(cell)),
                attached: true,
                marker: PhantomData,
            };
        }
        if scope.is_attached() {
            let cell = if let Some(existing) = scope.get::<DetachedWaitCell>() {
                existing.0
            } else {
                let fresh = Arc::new(TurnWaitCell::new_detached());
                scope.insert(DetachedWaitCell(Arc::clone(&fresh)));
                fresh
            };
            return WaitHandle {
                cell: Some(cell),
                attached: false,
                marker: PhantomData,
            };
        }
        WaitHandle {
            cell: None,
            attached: false,
            marker: PhantomData,
        }
    }

    #[cfg(feature = "std")]
    pub(crate) fn map_armed_error<S, E, T, D, M, R, F>(self, map: &Arc<F>)
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        T: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
        R: Send + 'static,
        F: Fn(E) -> T + Send + Sync + 'static,
    {
        if let Some(cell) = self.cell {
            cell.map_armed_error::<S, E, T, D, M, R, F>(map);
        }
    }
}

#[cfg(feature = "std")]
type BoxedTurnFuture<'a, S, E, R = ()> =
    Pin<Box<dyn Future<Output = Result<Change<S, R>, E>> + Send + 'a>>;

#[cfg(feature = "std")]
type WaitRunnerMarker<M, T, S, D, E, R> = PhantomData<fn(M, T, S, D) -> Result<R, E>>;

#[cfg(feature = "std")]
enum WaitMatch<'a, S, E, D, M, R = ()> {
    Matched(BoxedTurnFuture<'a, S, E, R>),
    Missed(Box<dyn WaitRunner<S, E, D, M, R>>),
}

#[cfg(feature = "std")]
trait WaitRunner<S, E, D, M, R = ()>: Send {
    fn step(self: Box<Self>, ctx: Context<'_, S, D, M>) -> WaitMatch<'_, S, E, D, M, R>;
}

#[cfg(feature = "std")]
trait MissRunner<S, E, D, M, R = ()>: Send + Sync {
    fn run<'a>(&self, ctx: Context<'a, S, D, M>) -> BoxedTurnFuture<'a, S, E, R>;
}

/// Higher-ranked continuation callback accepted by [`WaitSpec::then`].
#[cfg(feature = "std")]
pub trait WaitCallback<'a, T, S: 'a, E, D: 'a, M: 'a, R = ()>: Send {
    /// Future returned by this continuation.
    type Fut: Future<Output = Result<Change<S, R>, E>> + Send + 'a;

    /// Invoke the continuation once with the extracted value and turn context.
    fn call(self, value: T, ctx: Context<'a, S, D, M>) -> Self::Fut;
}

#[cfg(feature = "std")]
impl<'a, T, S: 'a, E, D: 'a, M: 'a, R, F, Fut> WaitCallback<'a, T, S, E, D, M, R> for F
where
    F: FnOnce(T, Context<'a, S, D, M>) -> Fut + Send,
    Fut: Future<Output = Result<Change<S, R>, E>> + Send + 'a,
{
    type Fut = Fut;

    fn call(self, value: T, ctx: Context<'a, S, D, M>) -> Self::Fut {
        self(value, ctx)
    }
}

/// Higher-ranked miss-policy callback accepted by [`WaitPlan::on_miss`].
#[cfg(feature = "std")]
pub trait MissCallback<'a, S: 'a, E, D: 'a, M: 'a, R = ()>: Send + Sync {
    /// Future returned by this miss handler.
    type Fut: Future<Output = Result<Change<S, R>, E>> + Send + 'a;

    /// Invoke the miss handler when unexpected regular input arrives.
    fn call(&self, ctx: Context<'a, S, D, M>) -> Self::Fut;
}

#[cfg(feature = "std")]
impl<'a, S: 'a, E, D: 'a, M: 'a, R, F, Fut> MissCallback<'a, S, E, D, M, R> for F
where
    F: Fn(Context<'a, S, D, M>) -> Fut + Send + Sync,
    Fut: Future<Output = Result<Change<S, R>, E>> + Send + 'a,
{
    type Fut = Fut;

    fn call(&self, ctx: Context<'a, S, D, M>) -> Self::Fut {
        self(ctx)
    }
}

#[cfg(feature = "std")]
struct FnOnceWaitRunner<M, T, F, C, S, E, D, R> {
    extract: F,
    continuation: C,
    marker: WaitRunnerMarker<M, T, S, D, E, R>,
}

#[cfg(feature = "std")]
impl<M, T, F, C, S, E, D, R> WaitRunner<S, E, D, M, R> for FnOnceWaitRunner<M, T, F, C, S, E, D, R>
where
    M: Send + Sync + 'static,
    T: Send + 'static,
    F: Fn(&M) -> Option<T> + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    R: Send + 'static,
    C: for<'a> WaitCallback<'a, T, S, E, D, M, R> + Send + 'static,
{
    fn step(self: Box<Self>, ctx: Context<'_, S, D, M>) -> WaitMatch<'_, S, E, D, M, R> {
        match (self.extract)(ctx.update) {
            Some(value) => WaitMatch::Matched(Box::pin(self.continuation.call(value, ctx))),
            None => WaitMatch::Missed(self),
        }
    }
}

#[cfg(feature = "std")]
type MissRunnerMarker<S, E, D, M, R> = fn(S, D, M) -> Result<R, E>;

#[cfg(feature = "std")]
struct FnMissRunner<F, S, E, D, M, R> {
    handler: F,
    marker: PhantomData<MissRunnerMarker<S, E, D, M, R>>,
}

#[cfg(feature = "std")]
impl<F, S, E, D, M, R> MissRunner<S, E, D, M, R> for FnMissRunner<F, S, E, D, M, R>
where
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    R: Send + 'static,
    F: for<'a> MissCallback<'a, S, E, D, M, R> + Send + Sync + 'static,
{
    fn run<'a>(&self, ctx: Context<'a, S, D, M>) -> BoxedTurnFuture<'a, S, E, R> {
        Box::pin(self.handler.call(ctx))
    }
}

#[cfg(feature = "std")]
#[derive(Clone)]
struct DetachedWaitCell(Arc<TurnWaitCell>);

#[cfg(feature = "std")]
struct MappedWaitRunner<S, E, T, D, M, R, F> {
    inner: Box<dyn WaitRunner<S, E, D, M, R>>,
    map: Arc<F>,
    marker: PhantomData<fn(E) -> T>,
}

#[cfg(feature = "std")]
impl<S, E, T, D, M, R, F> WaitRunner<S, T, D, M, R> for MappedWaitRunner<S, E, T, D, M, R, F>
where
    S: Send + Sync + 'static,
    E: Send + 'static,
    T: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    R: Send + 'static,
    F: Fn(E) -> T + Send + Sync + 'static,
{
    fn step(self: Box<Self>, ctx: Context<'_, S, D, M>) -> WaitMatch<'_, S, T, D, M, R> {
        let Self { inner, map, .. } = *self;
        let wait_scope = ctx.wait;
        match inner.step(ctx) {
            WaitMatch::Matched(fut) => WaitMatch::Matched(Box::pin(async move {
                let result = fut.await.map_err(|err| (map)(err));
                if result.is_ok() {
                    wait_scope.map_armed_error::<S, E, T, D, M, R, F>(&map);
                }
                result
            })),
            WaitMatch::Missed(inner) => WaitMatch::Missed(Box::new(MappedWaitRunner {
                inner,
                map,
                marker: PhantomData,
            })),
        }
    }
}

#[cfg(feature = "std")]
struct MappedMissRunner<S, E, T, D, M, R, F> {
    inner: Arc<dyn MissRunner<S, E, D, M, R>>,
    map: Arc<F>,
    marker: PhantomData<fn(E) -> T>,
}

#[cfg(feature = "std")]
impl<S, E, T, D, M, R, F> MissRunner<S, T, D, M, R> for MappedMissRunner<S, E, T, D, M, R, F>
where
    S: Send + Sync + 'static,
    E: Send + 'static,
    T: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    R: Send + 'static,
    F: Fn(E) -> T + Send + Sync + 'static,
{
    fn run<'a>(&self, ctx: Context<'a, S, D, M>) -> BoxedTurnFuture<'a, S, T, R> {
        let map = Arc::clone(&self.map);
        let wait_scope = ctx.wait;
        let fut = self.inner.run(ctx);
        Box::pin(async move {
            let result = fut.await.map_err(|err| (map)(err));
            if result.is_ok() {
                wait_scope.map_armed_error::<S, E, T, D, M, R, F>(&map);
            }
            result
        })
    }
}

/// Configured short `wait` ready to be armed on an actor via [`WaitHandle::arm`].
#[cfg(feature = "std")]
pub struct WaitPlan<S, E, D, M = DefaultEvent, R = ()> {
    runner: Box<dyn WaitRunner<S, E, D, M, R>>,
    miss: Option<Arc<dyn MissRunner<S, E, D, M, R>>>,
    bypass: fn(&M) -> bool,
    timeout: Option<Duration>,
    deadline_ms: Option<u64>,
}

#[cfg(feature = "std")]
impl<S, E, D, M, R> fmt::Debug for WaitPlan<S, E, D, M, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WaitPlan")
            .field("has_miss_handler", &self.miss.is_some())
            .field("timeout", &self.timeout)
            .field("deadline_ms", &self.deadline_ms)
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "std")]
impl<S, E, D, M, R> WaitPlan<S, E, D, M, R>
where
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    R: Send + 'static,
{
    /// Attach an optional miss-policy handler that runs on unexpected
    /// regular input while keeping the wait active.
    ///
    /// Events matching the wait's bypass rule (for Telegram: commands,
    /// `shipping_query`, `pre_checkout_query`) reach the router **before** this
    /// handler is consulted.
    #[must_use]
    pub fn on_miss<F>(mut self, handler: F) -> Self
    where
        F: for<'a> MissCallback<'a, S, E, D, M, R> + Send + Sync + 'static,
    {
        self.miss = Some(Arc::new(FnMissRunner {
            handler,
            marker: PhantomData,
        }));
        self
    }

    /// Set a relative expiration timeout enforced by runtime timers (`relega-tokio`).
    #[must_use]
    pub const fn timeout(mut self, delay: Duration) -> Self {
        self.timeout = Some(delay);
        self
    }

    /// Set an absolute millisecond deadline checked lazily on [`crate::bot::Actor::receive_at`].
    #[must_use]
    pub const fn deadline_ms(mut self, deadline_ms: u64) -> Self {
        self.deadline_ms = Some(deadline_ms);
        self
    }

    /// Override which non-matching events bypass this wait and reach the router.
    #[must_use]
    pub const fn bypass_when(mut self, bypass: fn(&M) -> bool) -> Self {
        self.bypass = bypass;
        self
    }

    fn map_error<T, F>(self, map: Arc<F>) -> WaitPlan<S, T, D, M, R>
    where
        T: Send + 'static,
        F: Fn(E) -> T + Send + Sync + 'static,
    {
        WaitPlan {
            runner: Box::new(MappedWaitRunner {
                inner: self.runner,
                map: Arc::clone(&map),
                marker: PhantomData,
            }),
            miss: self.miss.map(|inner| {
                let mapped: Arc<dyn MissRunner<S, T, D, M, R>> = Arc::new(MappedMissRunner {
                    inner,
                    map,
                    marker: PhantomData,
                });
                mapped
            }),
            bypass: self.bypass,
            timeout: self.timeout,
            deadline_ms: self.deadline_ms,
        }
    }
}

#[cfg(feature = "std")]
struct RawArmedWait {
    plan: Box<dyn Any + Send>,
    timeout: Option<Duration>,
    deadline_ms: Option<u64>,
}

#[cfg(feature = "std")]
enum RawWaitDirective {
    Arm(RawArmedWait),
    Cancel,
}

/// Error returned by [`WaitHandle::try_arm`] when arming a short `wait` is disallowed.
#[cfg(feature = "std")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitArmError {
    /// Handle came from a detached [`Context::new`] with no owning actor turn.
    Detached,
    /// Persistent flow step is executing; short in-memory waits are forbidden.
    ForbiddenInPersistentStep,
}

#[cfg(feature = "std")]
impl fmt::Display for WaitArmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Detached => f.write_str("wait handle is detached from any actor turn"),
            Self::ForbiddenInPersistentStep => {
                f.write_str("short in-memory wait cannot be armed inside a persistent flow step")
            }
        }
    }
}

#[cfg(feature = "std")]
impl CoreError for WaitArmError {}

/// RAII guard installed while a persistent flow step executes.
///
/// While active, any attempt to arm a short in-memory wait via [`WaitHandle::arm`]
/// or [`WaitHandle::try_arm`] is rejected and recorded so the persistent flow engine
/// can diagnose it as an error without installing a volatile wait.
#[cfg(feature = "std")]
pub struct PersistentStepGuard {
    cell: Option<Arc<TurnWaitCell>>,
}

#[cfg(feature = "std")]
impl fmt::Debug for PersistentStepGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PersistentStepGuard")
            .field("attached", &self.cell.is_some())
            .finish()
    }
}

#[cfg(feature = "std")]
impl PersistentStepGuard {
    /// Returns `true` if code inside this persistent step attempted to arm a short `wait`.
    #[must_use]
    pub fn take_violation(&self) -> bool {
        self.cell
            .as_ref()
            .is_some_and(|cell| cell.take_forbidden_arm_violation())
    }
}

#[cfg(feature = "std")]
impl Drop for PersistentStepGuard {
    fn drop(&mut self) {
        if let Some(cell) = &self.cell {
            cell.exit_persistent_step();
        }
    }
}

#[cfg(feature = "std")]
#[derive(Default)]
struct TurnWaitState {
    directive: Option<RawWaitDirective>,
    stashed_wait: Option<ActiveWait>,
    persistent_depth: usize,
    forbidden_arm_violation: bool,
}

/// Turn-local shared cell collecting `arm` / `cancel` directives emitted during one turn.
#[cfg(feature = "std")]
pub struct TurnWaitCell {
    attached: bool,
    touched: AtomicBool,
    has_stashed: AtomicBool,
    state: Mutex<TurnWaitState>,
}

#[cfg(feature = "std")]
impl Default for TurnWaitCell {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "std")]
impl fmt::Debug for TurnWaitCell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TurnWaitCell")
            .field("attached", &self.attached)
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "std")]
impl TurnWaitCell {
    /// Create an empty turn directive cell.
    pub fn new() -> Self {
        Self {
            attached: true,
            touched: AtomicBool::new(false),
            has_stashed: AtomicBool::new(false),
            state: Mutex::new(TurnWaitState::default()),
        }
    }

    fn new_detached() -> Self {
        Self {
            attached: false,
            touched: AtomicBool::new(false),
            has_stashed: AtomicBool::new(false),
            state: Mutex::new(TurnWaitState::default()),
        }
    }

    fn try_arm_raw(&self, raw: RawArmedWait) -> Result<(), WaitArmError> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.touched.store(true, Ordering::Release);
        if guard.persistent_depth > 0 {
            guard.forbidden_arm_violation = true;
            return Err(WaitArmError::ForbiddenInPersistentStep);
        }
        if !self.attached {
            return Err(WaitArmError::Detached);
        }
        guard.directive = Some(RawWaitDirective::Arm(raw));
        Ok(())
    }

    fn set_cancel(&self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.touched.store(true, Ordering::Release);
        guard.directive = Some(RawWaitDirective::Cancel);
    }

    #[inline]
    fn take(&self) -> Option<RawWaitDirective> {
        if !self.touched.load(Ordering::Acquire) {
            return None;
        }
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.directive.take()
    }

    fn stash_wait(&self, wait: ActiveWait) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.stashed_wait = Some(wait);
        self.has_stashed.store(true, Ordering::Release);
        self.touched.store(true, Ordering::Release);
    }

    #[inline]
    fn take_stashed_wait(&self) -> Option<ActiveWait> {
        if !self.has_stashed.load(Ordering::Acquire) {
            return None;
        }
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.has_stashed.store(false, Ordering::Release);
        guard.stashed_wait.take()
    }

    fn enter_persistent_step(&self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.touched.store(true, Ordering::Release);
        if guard.persistent_depth == 0 {
            guard.forbidden_arm_violation = false;
        }
        guard.persistent_depth = guard.persistent_depth.saturating_add(1);
    }

    fn exit_persistent_step(&self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.persistent_depth = guard.persistent_depth.saturating_sub(1);
        if guard.persistent_depth == 0 {
            guard.forbidden_arm_violation = false;
        }
    }

    fn take_forbidden_arm_violation(&self) -> bool {
        if !self.touched.load(Ordering::Acquire) {
            return false;
        }
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let violated = guard.forbidden_arm_violation;
        guard.forbidden_arm_violation = false;
        violated
    }

    /// Clear any uncommitted directive and stashed wait left in the cell.
    #[inline]
    pub fn clear(&self) {
        if !self.touched.load(Ordering::Acquire) {
            return;
        }
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.directive = None;
        guard.stashed_wait = None;
        guard.persistent_depth = 0;
        guard.forbidden_arm_violation = false;
        self.has_stashed.store(false, Ordering::Release);
        self.touched.store(false, Ordering::Release);
    }

    fn map_armed_error<S, E, T, D, M, R, F>(&self, map: &Arc<F>)
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        T: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
        R: Send + 'static,
        F: Fn(E) -> T + Send + Sync + 'static,
    {
        if !self.touched.load(Ordering::Acquire) {
            return;
        }
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(RawWaitDirective::Arm(raw)) = guard.directive.take() else {
            return;
        };
        let timeout = raw.timeout;
        let deadline_ms = raw.deadline_ms;
        match raw.plan.downcast::<WaitPlan<S, E, D, M, R>>() {
            Ok(plan) => {
                let mapped = plan.map_error(Arc::clone(map));
                guard.directive = Some(RawWaitDirective::Arm(RawArmedWait {
                    plan: Box::new(mapped),
                    timeout,
                    deadline_ms,
                }));
            }
            Err(original) => {
                guard.directive = Some(RawWaitDirective::Arm(RawArmedWait {
                    plan: original,
                    timeout,
                    deadline_ms,
                }));
            }
        }
    }
}

/// Turn-scoped handle for arming or cancelling a short in-memory `wait`.
///
/// Typed with the actor's `(S, D, M)` so arming a wait with mismatched session,
/// dependency, or event types is rejected at compile time. Obtain from
/// [`crate::bot::Context::wait`] in any [`crate::bot::Plugin`], or declare
/// `WaitHandle<S, D>` as a [`crate::router::FromContext`] handler parameter.
#[cfg(feature = "std")]
pub struct WaitHandle<S, D, M = DefaultEvent> {
    cell: Option<Arc<TurnWaitCell>>,
    attached: bool,
    marker: PhantomData<fn(S, D, M)>,
}

#[cfg(feature = "std")]
impl<S, D, M> Clone for WaitHandle<S, D, M> {
    fn clone(&self) -> Self {
        Self {
            cell: self.cell.clone(),
            attached: self.attached,
            marker: PhantomData,
        }
    }
}

#[cfg(feature = "std")]
impl<S, D, M> fmt::Debug for WaitHandle<S, D, M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WaitHandle")
            .field("attached", &self.attached)
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "std")]
impl<S, D, M> WaitHandle<S, D, M> {
    /// Fallibly arm `plan` for the next event arriving at this actor.
    ///
    /// # Errors
    /// Returns [`WaitArmError::Detached`] if the handle was created outside an actor turn
    /// or [`WaitArmError::ForbiddenInPersistentStep`] if invoked inside a persistent flow step.
    pub fn try_arm<E>(&self, plan: WaitPlan<S, E, D, M>) -> Result<(), WaitArmError>
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
    {
        self.try_arm_reply(plan)
    }

    /// Fallibly arm a typed-reply `plan` (`R != ()`) for the next event arriving at this actor.
    ///
    /// # Errors
    /// Returns [`WaitArmError::Detached`] if the handle was created outside an actor turn
    /// or [`WaitArmError::ForbiddenInPersistentStep`] if invoked inside a persistent flow step.
    pub fn try_arm_reply<E, R>(&self, plan: WaitPlan<S, E, D, M, R>) -> Result<(), WaitArmError>
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
        R: Send + 'static,
    {
        let Some(cell) = &self.cell else {
            return Err(WaitArmError::Detached);
        };
        let timeout = plan.timeout;
        let deadline_ms = plan.deadline_ms;
        cell.try_arm_raw(RawArmedWait {
            plan: Box::new(plan),
            timeout,
            deadline_ms,
        })
    }

    /// Arm `plan` for the next event arriving at this actor.
    ///
    /// Returns immediately without blocking the actor; the directive takes effect
    /// only if the current turn completes with `Ok(_)`. When called inside a
    /// persistent flow step, the short wait is NOT installed and the violation is
    /// recorded for [`PersistentStepGuard::take_violation`].
    pub fn arm<E>(&self, plan: WaitPlan<S, E, D, M>)
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
    {
        let _ = self.try_arm(plan);
    }

    /// Arm a typed-reply `plan` (`R != ()`) for the next event arriving at this actor.
    pub fn arm_reply<E, R>(&self, plan: WaitPlan<S, E, D, M, R>)
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
        R: Send + 'static,
    {
        let _ = self.try_arm_reply(plan);
    }

    /// Enter a RAII guard forbidding short waits for the duration of a persistent flow step.
    #[must_use]
    pub fn enter_persistent_step(&self) -> PersistentStepGuard {
        if let Some(cell) = &self.cell {
            cell.enter_persistent_step();
        }
        PersistentStepGuard {
            cell: self.cell.clone(),
        }
    }

    /// Cancel any currently armed short `wait` on this actor when the turn succeeds.
    pub fn cancel(&self) {
        if self.attached
            && let Some(cell) = &self.cell
        {
            cell.set_cancel();
        }
    }

    /// Whether this handle is attached to an active actor turn.
    #[must_use]
    pub const fn is_attached(&self) -> bool {
        self.attached
    }
}

/// Active armed wait entry held by a single actor owner.
#[cfg(feature = "std")]
pub struct ActiveWait {
    attempt_id: WaitAttemptId,
    raw: RawArmedWait,
}

#[cfg(feature = "std")]
impl ActiveWait {
    /// Monotonic attempt identifier assigned when this wait was armed.
    #[must_use]
    pub const fn attempt_id(&self) -> WaitAttemptId {
        self.attempt_id
    }
}

#[cfg(feature = "std")]
impl fmt::Debug for ActiveWait {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActiveWait")
            .field("attempt_id", &self.attempt_id)
            .field("timeout", &self.raw.timeout)
            .field("deadline_ms", &self.raw.deadline_ms)
            .finish()
    }
}

/// Classification of how an actor turn interacted with an active wait.
#[cfg(feature = "std")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitStepKind {
    /// No wait was active for this turn.
    NoWait,
    /// The active wait matched the incoming update and ran its continuation.
    Matched,
    /// The incoming update bypassed the wait and ran through the normal program.
    Bypassed,
    /// The incoming update missed the wait and ran the wait's optional miss handler.
    MissedHandled,
    /// The incoming update missed the wait and had no miss handler (`Outcome::Unmatched`).
    MissedUnhandled,
}

/// Result of settling the actor's [`WaitSlot`] after one completed turn.
#[cfg(feature = "std")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitSettlement {
    /// No wait transition occurred.
    Unchanged,
    /// A new short wait was armed (displacing any previous wait).
    Armed {
        /// Monotonic attempt ID assigned to the newly armed wait.
        attempt_id: WaitAttemptId,
        /// Optional relative timeout configured on the wait.
        timeout: Option<Duration>,
    },
    /// The active wait matched and completed without arming a follow-up wait.
    Completed {
        /// Attempt ID of the completed wait.
        attempt_id: WaitAttemptId,
    },
    /// The active wait was cancelled from inside a handler.
    Cancelled {
        /// Attempt ID of the cancelled wait, if one was active.
        attempt_id: Option<WaitAttemptId>,
    },
}

/// Single-owner state machine managing an actor's active short `wait`.
///
/// Embedded inside [`crate::bot::Actor`] and reused directly by `relega-tokio`
/// actor tasks so direct tests and live Tokio registries obey identical rules.
#[cfg(feature = "std")]
pub struct WaitSlot {
    active: Option<ActiveWait>,
    next_attempt: u64,
    cell: Option<Arc<TurnWaitCell>>,
    reusable: Option<Arc<TurnWaitCell>>,
}

#[cfg(feature = "std")]
impl Default for WaitSlot {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "std")]
impl fmt::Debug for WaitSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WaitSlot")
            .field("active", &self.active)
            .field("next_attempt", &self.next_attempt)
            .field("has_turn_cell", &self.cell.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "std")]
impl WaitSlot {
    /// Construct an empty wait slot with zero allocations.
    pub const fn new() -> Self {
        Self {
            active: None,
            next_attempt: 0,
            cell: None,
            reusable: None,
        }
    }

    /// Currently active wait attempt ID, if any.
    #[must_use]
    pub const fn active_attempt(&self) -> Option<WaitAttemptId> {
        match &self.active {
            Some(entry) => Some(entry.attempt_id),
            None => None,
        }
    }

    /// Whether a short `wait` is currently armed.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Lazily expire the active wait if `now_ms >= deadline_ms`, returning its attempt ID.
    pub fn expire_if_due(&mut self, now_ms: u64) -> Option<WaitAttemptId> {
        if let Some(entry) = &self.active
            && entry.raw.deadline_ms.is_some_and(|dl| now_ms >= dl)
        {
            let expired = self.active.take().map(|e| e.attempt_id);
            return expired;
        }
        None
    }

    /// Expire only if the currently active wait matches `attempt_id`.
    ///
    /// Returns `true` if that exact attempt was active and removed, or `false`
    /// if it was already completed, cancelled, or displaced by a newer attempt.
    pub fn expire_attempt(&mut self, attempt_id: WaitAttemptId) -> bool {
        if self
            .active
            .as_ref()
            .is_some_and(|entry| entry.attempt_id == attempt_id)
        {
            self.active = None;
            true
        } else {
            false
        }
    }

    /// Cancel any active wait immediately (external cancel by key).
    ///
    /// Returns `true` if an active wait was cancelled.
    pub fn cancel(&mut self) -> bool {
        self.active.take().is_some()
    }

    /// Prepare `(active_attempt, turn_cell, expired_attempt)` before executing one turn.
    ///
    /// Allocates a fresh [`TurnWaitCell`] isolated to this turn and pre-stashes any
    /// active wait inside it so cancelling or timing out the turn before its first poll
    /// cannot lose the wait.
    pub fn prepare_turn(
        &mut self,
        now_ms: Option<u64>,
    ) -> (
        Option<WaitAttemptId>,
        Arc<TurnWaitCell>,
        Option<WaitAttemptId>,
    ) {
        let expired = now_ms.and_then(|now| self.expire_if_due(now));
        let cell = match self.reusable.take() {
            Some(cell) if Arc::strong_count(&cell) == 1 => {
                cell.clear();
                cell
            }
            _ => Arc::new(TurnWaitCell::new()),
        };
        let active_attempt = self.active.as_ref().map(ActiveWait::attempt_id);
        if let Some(active) = self.active.take() {
            cell.stash_wait(active);
        }
        self.cell = Some(Arc::clone(&cell));
        (active_attempt, cell, expired)
    }

    /// Commit or discard wait directives after one turn finishes.
    pub fn settle_turn(
        &mut self,
        succeeded: bool,
        previous_attempt: Option<WaitAttemptId>,
        returned_wait: Option<ActiveWait>,
        step_kind: WaitStepKind,
    ) -> WaitSettlement {
        let cell = self.cell.take();
        let directive = cell.as_deref().and_then(TurnWaitCell::take);
        let stashed = cell.as_deref().and_then(TurnWaitCell::take_stashed_wait);
        if let Some(cell) = cell
            && Arc::strong_count(&cell) == 1
        {
            cell.clear();
            self.reusable = Some(cell);
        }
        let preserved_wait = returned_wait.or(stashed);
        if !succeeded {
            // Failed, timed-out, or panicked turn never commits a new wait or cancel.
            // Preserve an unmatched wait that was merely bypassed or missed (even when
            // the turn task was aborted on timeout or panicked mid-dispatch).
            if let Some(wait) = preserved_wait {
                self.active = Some(wait);
            }
            return WaitSettlement::Unchanged;
        }

        match directive {
            Some(RawWaitDirective::Cancel) => {
                // Explicit in-handler cancellation clears any active wait permanently.
                self.active = None;
                WaitSettlement::Cancelled {
                    attempt_id: previous_attempt,
                }
            }
            Some(RawWaitDirective::Arm(raw)) => {
                self.next_attempt = self.next_attempt.saturating_add(1);
                let attempt_id = WaitAttemptId(self.next_attempt);
                let timeout = raw.timeout;
                self.active = Some(ActiveWait { attempt_id, raw });
                WaitSettlement::Armed {
                    attempt_id,
                    timeout,
                }
            }
            None => {
                if let Some(wait) = preserved_wait {
                    self.active = Some(wait);
                    WaitSettlement::Unchanged
                } else if step_kind == WaitStepKind::Matched
                    && let Some(attempt_id) = previous_attempt
                {
                    self.active = None;
                    WaitSettlement::Completed { attempt_id }
                } else {
                    WaitSettlement::Unchanged
                }
            }
        }
    }
}

#[cfg(feature = "std")]
fn restore_active_wait<S, E, D, M, R>(
    attempt_id: WaitAttemptId,
    runner: Box<dyn WaitRunner<S, E, D, M, R>>,
    miss: Option<Arc<dyn MissRunner<S, E, D, M, R>>>,
    bypass: fn(&M) -> bool,
    timeout: Option<Duration>,
    deadline_ms: Option<u64>,
) -> ActiveWait
where
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    R: Send + 'static,
{
    ActiveWait {
        attempt_id,
        raw: RawArmedWait {
            plan: Box::new(WaitPlan {
                runner,
                miss,
                bypass,
                timeout,
                deadline_ms,
            }),
            timeout,
            deadline_ms,
        },
    }
}

/// Execute one actor turn against any pre-stashed wait in `cell` and `program`,
/// enforcing matcher, bypass, and miss-policy evaluation order.
#[cfg(feature = "std")]
pub async fn run_turn_with_wait<S, E, D, M, R>(
    cell: Arc<TurnWaitCell>,
    session: &S,
    program: &impl Program<S, E, D, M, R>,
    update: &M,
) -> (Result<Change<S, R>, E>, Option<ActiveWait>, WaitStepKind)
where
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    R: Send + 'static,
{
    let scope = TurnScope::new();
    run_turn_with_wait_in_scope(cell, session, program, update, &scope).await
}

/// Execute one actor turn using a borrowed pre-seeded [`TurnScope`] (carrying early-filter facts or assembled albums).
#[cfg(feature = "std")]
pub async fn run_turn_with_wait_in_scope<S, E, D, M, R>(
    cell: Arc<TurnWaitCell>,
    session: &S,
    program: &impl Program<S, E, D, M, R>,
    update: &M,
    turn_scope: &TurnScope,
) -> (Result<Change<S, R>, E>, Option<ActiveWait>, WaitStepKind)
where
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    R: Send + 'static,
{
    let ctx = Context::with_wait_and_scope_ref(
        session,
        program.dependencies(),
        update,
        WaitScope::attached(&cell),
        turn_scope,
    );

    let Some(entry) = cell.take_stashed_wait() else {
        let result = program.dispatch_in(ctx).await;
        return (result, None, WaitStepKind::NoWait);
    };

    let attempt_id = entry.attempt_id;
    let timeout = entry.raw.timeout;
    let deadline_ms = entry.raw.deadline_ms;

    let Ok(plan) = entry.raw.plan.downcast::<WaitPlan<S, E, D, M, R>>() else {
        // Program types changed across turns (only possible in ad-hoc unit tests);
        // drop the incompatible continuation rather than panicking and route normally.
        let result = program.dispatch_in(ctx).await;
        return (result, None, WaitStepKind::NoWait);
    };

    let WaitPlan {
        runner,
        miss,
        bypass,
        ..
    } = *plan;

    match runner.step(ctx) {
        WaitMatch::Matched(fut) => (fut.await, None, WaitStepKind::Matched),
        WaitMatch::Missed(runner) => {
            if (bypass)(update) {
                // Re-stash the active wait synchronously BEFORE awaiting the bypassed
                // handler so turn_timeout, panic, or task abort cannot lose it.
                // `WaitSlot::settle_turn` is the sole consumer of `stashed_wait` afterward.
                let restored =
                    restore_active_wait(attempt_id, runner, miss, bypass, timeout, deadline_ms);
                cell.stash_wait(restored);
                let bypass_ctx = Context::with_wait_and_scope_ref(
                    session,
                    program.dependencies(),
                    update,
                    WaitScope::attached(&cell),
                    turn_scope,
                );
                let result = program.dispatch_in(bypass_ctx).await;
                (result, None, WaitStepKind::Bypassed)
            } else if let Some(miss_runner) = miss {
                let restored = restore_active_wait(
                    attempt_id,
                    runner,
                    Some(Arc::clone(&miss_runner)),
                    bypass,
                    timeout,
                    deadline_ms,
                );
                cell.stash_wait(restored);
                let miss_ctx = Context::with_wait_and_scope_ref(
                    session,
                    program.dependencies(),
                    update,
                    WaitScope::attached(&cell),
                    turn_scope,
                );
                let result = miss_runner.run(miss_ctx).await;
                (result, None, WaitStepKind::MissedHandled)
            } else {
                // Unexpected ordinary input stays unhandled and does NOT fall through
                // to lower plugins.
                let restored =
                    restore_active_wait(attempt_id, runner, None, bypass, timeout, deadline_ms);
                cell.stash_wait(restored);
                (Ok(Change::Pass), None, WaitStepKind::MissedUnhandled)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn text_patterns_and_wildcards_match_accurately() {
        assert!(TextPattern::exact("yes").matches("yes"));
        assert!(!TextPattern::exact("yes").matches("YES"));
        assert!(TextPattern::one_of(["yes", "да"]).matches("да"));
        assert!(!TextPattern::one_of(["yes", "да"]).matches("no"));
        assert!(TextPattern::prefix("ord:").matches("ord:42"));
        assert!(TextPattern::suffix(".jpg").matches("photo.jpg"));
        assert!(TextPattern::contains("table").matches("book table 3"));
        assert!(TextPattern::wildcard("ord-*-?").matches("ord-2026-a"));
        assert!(!TextPattern::wildcard("ord-*-?").matches("ord-2026-ab"));
        assert!(TextPattern::custom(|s| s.len() == 4).matches("1234"));
    }

    #[test]
    fn bounded_number_respects_inclusive_bounds_and_rejects_non_finite() {
        assert_eq!(
            parse_bounded_number::<i64>("1", Some(&1), Some(&10)),
            Some(1)
        );
        assert_eq!(
            parse_bounded_number::<i64>(" 10 ", Some(&1), Some(&10)),
            Some(10)
        );
        assert_eq!(parse_bounded_number::<i64>("0", Some(&1), Some(&10)), None);
        assert_eq!(parse_bounded_number::<i64>("11", Some(&1), Some(&10)), None);
        assert_eq!(parse_bounded_number::<f64>("NaN", None, None), None);
        assert_eq!(parse_bounded_number::<f64>("inf", None, None), None);
        assert_eq!(
            parse_bounded_number::<f64>("3.5", Some(&3.5), Some(&4.0)),
            Some(3.5)
        );
    }

    #[test]
    fn email_validator_accepts_valid_and_rejects_malformed() {
        assert!(is_valid_email("guest@example.com"));
        assert!(is_valid_email("  a.b+1@sub.domain.org  "));
        assert!(!is_valid_email(""));
        assert!(!is_valid_email("no-at-sign.com"));
        assert!(!is_valid_email("@example.com"));
        assert!(!is_valid_email("a@example"));
        assert!(!is_valid_email("a@example."));
        assert!(!is_valid_email("a@.example.com"));
        assert!(!is_valid_email("a@b..com"));
        assert!(!is_valid_email("a@b@c.com"));
        assert!(!is_valid_email("a b@c.com"));
    }

    #[test]
    fn choice_spec_rejects_foreign_prefix_non_canonical_and_out_of_range() {
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum Color {
            Red,
            Blue,
        }
        let spec = ChoiceSpec::new([("Red", Color::Red), ("Blue", Color::Blue)]);
        assert_eq!(spec.callback_data(0).as_deref(), Some("choice:0"));
        assert_eq!(spec.callback_data(2), None);
        assert_eq!(spec.resolve_callback("choice:0"), Some((0, Color::Red)));
        assert_eq!(spec.resolve_callback("choice:1"), Some((1, Color::Blue)));
        assert_eq!(spec.resolve_callback("choice:2"), None);
        assert_eq!(spec.resolve_callback("choice:01"), None);
        assert_eq!(spec.resolve_callback("choice:+0"), None);
        assert_eq!(spec.resolve_callback("other:0"), None);
    }

    #[cfg(feature = "std")]
    #[test]
    fn persistent_step_guard_clears_stale_violations_and_works_on_detached_context() {
        use core::future::ready;

        let make_plan = || {
            any_event::<u8>()
                .then(|_: u8, _: Context<'_, (), (), u8>| ready(Ok::<_, ()>(Change::Handled)))
        };

        // 1. Detached `Context::new` has a live scope: normal `try_arm` returns `Detached`,
        // while `try_arm` inside `enter_persistent_step` returns `ForbiddenInPersistentStep`
        // and records a violation observable via `PersistentStepGuard::take_violation`.
        let ctx = Context::new(&(), &(), &1_u8);
        let handle = ctx.wait();
        assert!(!handle.is_attached());
        assert_eq!(handle.try_arm(make_plan()), Err(WaitArmError::Detached));

        let guard1 = ctx.wait().enter_persistent_step();
        assert_eq!(
            handle.try_arm(make_plan()),
            Err(WaitArmError::ForbiddenInPersistentStep)
        );
        // Drop guard1 WITHOUT calling `take_violation`: violation MUST NOT leak into guard2!
        drop(guard1);

        let guard2 = ctx.wait().enter_persistent_step();
        assert!(!guard2.take_violation());
        assert_eq!(
            handle.try_arm(make_plan()),
            Err(WaitArmError::ForbiddenInPersistentStep)
        );
        assert!(guard2.take_violation());
        assert!(!guard2.take_violation());
        drop(guard2);

        // Nested persistent guards preserve inner violation for outer guard.
        let outer = ctx.wait().enter_persistent_step();
        {
            let _inner = ctx.wait().enter_persistent_step();
            assert_eq!(
                handle.try_arm(make_plan()),
                Err(WaitArmError::ForbiddenInPersistentStep)
            );
        }
        assert!(outer.take_violation());
        drop(outer);

        // Outside persistent step, detached handle returns `Detached` again.
        assert_eq!(handle.try_arm(make_plan()), Err(WaitArmError::Detached));
    }

    #[cfg(feature = "std")]
    #[test]
    fn wait_slot_isolates_turn_cells_across_turns() {
        use core::future::ready;

        let mut slot = WaitSlot::new();
        let (prev1, cell1, _) = slot.prepare_turn(None);
        assert_eq!(prev1, None);
        let stale_handle =
            WaitScope::attached(&cell1).handle_with_scope::<(), (), u8>(&TurnScope::new());
        assert!(stale_handle.is_attached());
        stale_handle.arm(
            any_event::<u8>()
                .then(|_: u8, _: Context<'_, (), (), u8>| ready(Ok::<_, ()>(Change::Handled))),
        );
        let settled1 = slot.settle_turn(true, prev1, None, WaitStepKind::NoWait);
        assert!(matches!(settled1, WaitSettlement::Armed { .. }));

        // Turn 2 gets a distinct TurnWaitCell; mutations on Turn 1's stale handle cannot touch Turn 2.
        let (prev2, cell2, _) = slot.prepare_turn(None);
        assert_eq!(prev2, Some(WaitAttemptId(1)));
        assert!(!Arc::ptr_eq(&cell1, &cell2));
        stale_handle.cancel();
        let _stale_guard = stale_handle.enter_persistent_step();
        let settled2 = slot.settle_turn(false, prev2, None, WaitStepKind::NoWait);
        assert_eq!(settled2, WaitSettlement::Unchanged);
        assert_eq!(slot.active_attempt(), Some(WaitAttemptId(1)));
    }
}
