//! Structured rich-text formatting (`StyledText`), nested composition (`text![]`),
//! HTML / `MarkdownV2` parsing and rendering, UTF-16 entity generation, and lossless
//! 4096-unit message splitting.
//!
//! Works under `#![no_std]` with `alloc` when `feature = "telegram"` is enabled.

mod parse;

use alloc::borrow::{Cow, ToOwned};
#[cfg(all(test, not(feature = "std")))]
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::{self, Write as _};

use relega_types::model::{Message, MessageEntity, User};
pub use relega_types::{ParseMode, RenderedText};
use thiserror::Error;

pub use parse::{HtmlParseError, MarkdownParseError, parse_html, parse_markdown_v2};

/// Telegram Bot API message text limit in UTF-16 code units.
pub const TELEGRAM_MAX_TEXT_UTF16: usize = 4096;

/// Errors returned while splitting formatted text across Telegram's UTF-16 chunk limit.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum SplitError {
    /// `max_units` was too small to fit a single character (for example `0`, or `1` with an emoji).
    #[error("split limit {max_units} UTF-16 code units is too small for the next character")]
    LimitTooSmall {
        /// Configured chunk limit in UTF-16 code units.
        max_units: usize,
    },
}

/// Telegram HTML escaping, parsing, and rendering helpers.
pub mod html {
    pub use super::{HtmlParseError, escape_html as escape, parse_html as parse};
    use alloc::string::String;

    use super::StyledText;

    /// Render a [`StyledText`] document as Telegram HTML markup.
    #[must_use]
    pub fn render(text: &StyledText) -> String {
        text.to_html()
    }
}

/// Telegram `MarkdownV2` escaping, parsing, and rendering helpers.
pub mod markdown_v2 {
    pub use super::{
        MarkdownParseError, escape_markdown_code as escape_code, escape_markdown_url as escape_url,
        escape_markdown_v2 as escape, parse_markdown_v2 as parse,
    };
    use alloc::string::String;

    use super::StyledText;

    /// Render a [`StyledText`] document as Telegram `MarkdownV2` markup.
    #[must_use]
    pub fn render(text: &StyledText) -> String {
        text.to_markdown_v2()
    }
}

/// Compose a [`StyledText`] document from mixed string and styled fragments.
///
/// ```
/// use relega_core::format::{bold, italic, StyledText};
/// use relega_core::text;
///
/// let msg: StyledText = text!["Hello, ", bold(text!["world ", italic("!")])];
/// assert_eq!(msg.to_html(), "Hello, <b>world <i>!</i></b>");
/// ```
#[macro_export]
macro_rules! text {
    ($($part:expr),* $(,)?) => {
        $crate::format::StyledText::concat([$($crate::format::StyledText::from($part)),*])
    };
}

pub use crate::text;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Segment {
    Plain(String),
    Bold(Vec<Self>),
    Italic(Vec<Self>),
    Underline(Vec<Self>),
    Strikethrough(Vec<Self>),
    Spoiler(Vec<Self>),
    Code(String),
    Pre {
        code: String,
        language: Option<String>,
    },
    Link {
        children: Vec<Self>,
        url: String,
    },
    TextMention {
        children: Vec<Self>,
        user: User,
    },
    Mention(String),
    CustomEmoji {
        emoji: String,
        id: String,
    },
    DateTime {
        text: String,
        unix_time: i64,
        format: Option<String>,
    },
    Blockquote {
        children: Vec<Self>,
        expandable: bool,
    },
}

impl Segment {
    pub(crate) fn is_effectively_empty(&self) -> bool {
        match self {
            Self::Plain(t) | Self::Code(t) | Self::Mention(t) => t.is_empty(),
            Self::Pre { code, .. } => code.is_empty(),
            Self::CustomEmoji { emoji, .. } => emoji.is_empty(),
            Self::DateTime { text, .. } => text.is_empty(),
            Self::Bold(c)
            | Self::Italic(c)
            | Self::Underline(c)
            | Self::Strikethrough(c)
            | Self::Spoiler(c)
            | Self::Link { children: c, .. }
            | Self::TextMention { children: c, .. }
            | Self::Blockquote { children: c, .. } => c.iter().all(Self::is_effectively_empty),
        }
    }

    pub(crate) fn push_plain_into(&self, out: &mut String) {
        match self {
            Self::Plain(t) | Self::Code(t) => out.push_str(t),
            Self::Pre { code, .. } => out.push_str(code),
            Self::CustomEmoji { emoji, .. } => out.push_str(emoji),
            Self::DateTime { text, .. } => out.push_str(text),
            Self::Mention(username) => {
                if !username.is_empty() {
                    out.push('@');
                    out.push_str(username);
                }
            }
            Self::Bold(c)
            | Self::Italic(c)
            | Self::Underline(c)
            | Self::Strikethrough(c)
            | Self::Spoiler(c)
            | Self::Link { children: c, .. }
            | Self::TextMention { children: c, .. }
            | Self::Blockquote { children: c, .. } => {
                for child in c {
                    child.push_plain_into(out);
                }
            }
        }
    }
}

/// Composable nested Telegram formatted text rendering cleanly to HTML, Markdown,
/// `MarkdownV2`, or escape-free plain text with UTF-16 [`MessageEntity`] spans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyledText {
    segments: Vec<Segment>,
    parse_mode: ParseMode,
}

impl Default for StyledText {
    fn default() -> Self {
        Self::new()
    }
}

impl StyledText {
    /// Create an empty styled-text document defaulting to [`ParseMode::Html`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            segments: Vec::new(),
            parse_mode: ParseMode::Html,
        }
    }

    pub(crate) const fn from_segments(segments: Vec<Segment>) -> Self {
        Self {
            segments,
            parse_mode: ParseMode::Html,
        }
    }

    pub(crate) fn segments(&self) -> &[Segment] {
        &self.segments
    }

    /// Create a plain-text document with [`ParseMode::Html`] default.
    #[must_use]
    pub fn plain(text: impl Into<String>) -> Self {
        Self::new().text(text)
    }

    /// Concatenate a sequence of styled fragments into a single [`StyledText`].
    #[must_use]
    pub fn concat<T: Into<Self>>(parts: impl IntoIterator<Item = T>) -> Self {
        let mut out = Self::new();
        for part in parts {
            out.segments.extend(part.into().segments);
        }
        out
    }

    /// Reconstruct a nested [`StyledText`] from plain text and UTF-16 [`MessageEntity`] spans.
    #[must_use]
    pub fn from_entities(text: &str, entities: &[MessageEntity]) -> Self {
        parse::from_entities_tree(text, entities)
    }

    /// Select the default [`ParseMode`] used by [`Self::render`].
    #[must_use]
    pub const fn with_mode(mut self, mode: ParseMode) -> Self {
        self.parse_mode = mode;
        self
    }

    /// Currently configured [`ParseMode`].
    #[must_use]
    pub const fn mode(&self) -> ParseMode {
        self.parse_mode
    }

    /// Returns `true` if no segments have been appended.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// Extract the unformatted plain text content of this document.
    #[must_use]
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for seg in &self.segments {
            seg.push_plain_into(&mut out);
        }
        out
    }

    /// Measure the plain text length in Telegram UTF-16 code units.
    #[must_use]
    pub fn utf16_len(&self) -> usize {
        utf16_len(&self.plain_text())
    }

    /// Append plain text (escaped automatically when rendered with a parse mode).
    #[must_use]
    pub fn text(mut self, value: impl Into<String>) -> Self {
        let s = value.into();
        if !s.is_empty() {
            self.segments.push(Segment::Plain(s));
        }
        self
    }

    /// Append bold content (supports nested [`StyledText`]).
    #[must_use]
    pub fn bold(mut self, value: impl Into<Self>) -> Self {
        self.segments.push(Segment::Bold(value.into().segments));
        self
    }

    /// Append italic content (supports nested [`StyledText`]).
    #[must_use]
    pub fn italic(mut self, value: impl Into<Self>) -> Self {
        self.segments.push(Segment::Italic(value.into().segments));
        self
    }

    /// Append underlined content (supports nested [`StyledText`]).
    #[must_use]
    pub fn underline(mut self, value: impl Into<Self>) -> Self {
        self.segments
            .push(Segment::Underline(value.into().segments));
        self
    }

    /// Append strikethrough content (supports nested [`StyledText`]).
    #[must_use]
    pub fn strikethrough(mut self, value: impl Into<Self>) -> Self {
        self.segments
            .push(Segment::Strikethrough(value.into().segments));
        self
    }

    /// Append spoiler content (supports nested [`StyledText`]).
    #[must_use]
    pub fn spoiler(mut self, value: impl Into<Self>) -> Self {
        self.segments.push(Segment::Spoiler(value.into().segments));
        self
    }

    /// Append inline monospace code.
    #[must_use]
    pub fn code(mut self, value: impl Into<String>) -> Self {
        self.segments.push(Segment::Code(value.into()));
        self
    }

    /// Append a fenced/preformatted code block with optional syntax `language`.
    #[must_use]
    pub fn pre(mut self, code: impl Into<String>, language: Option<impl Into<String>>) -> Self {
        self.segments.push(Segment::Pre {
            code: code.into(),
            language: language.map(Into::into),
        });
        self
    }

    /// Append an inline hyperlink (supports nested styled link text).
    #[must_use]
    pub fn link(mut self, label: impl Into<Self>, url: impl Into<String>) -> Self {
        self.segments.push(Segment::Link {
            children: label.into().segments,
            url: url.into(),
        });
        self
    }

    /// Append an inline user mention (`tg://user?id=...`) with a full [`User`] value.
    #[must_use]
    pub fn text_mention(mut self, label: impl Into<Self>, user: User) -> Self {
        self.segments.push(Segment::TextMention {
            children: label.into().segments,
            user,
        });
        self
    }

    /// Append an inline user mention (`tg://user?id=<user_id>`) by numeric user ID.
    #[must_use]
    pub fn mention_user(mut self, label: impl Into<Self>, user_id: i64) -> Self {
        let styled = label.into();
        let fallback_name = styled.plain_text();
        self.segments.push(Segment::TextMention {
            children: styled.segments,
            user: User::new(user_id, false, fallback_name),
        });
        self
    }

    /// Append a `@username` mention (leading `@` is normalized automatically).
    #[must_use]
    pub fn mention(mut self, username: impl Into<String>) -> Self {
        let raw = username.into();
        let clean = match raw.strip_prefix('@') {
            Some(stripped) => stripped.to_owned(),
            None => raw,
        };
        if !clean.is_empty() {
            self.segments.push(Segment::Mention(clean));
        }
        self
    }

    /// Append a Telegram custom emoji span.
    #[must_use]
    pub fn custom_emoji(mut self, emoji: impl Into<String>, id: impl Into<String>) -> Self {
        self.segments.push(Segment::CustomEmoji {
            emoji: emoji.into(),
            id: id.into(),
        });
        self
    }

    /// Append a Telegram `<tg-time>` / `date_time` entity span.
    #[must_use]
    pub fn date_time(
        mut self,
        text: impl Into<String>,
        unix_time: i64,
        format: Option<impl Into<String>>,
    ) -> Self {
        self.segments.push(Segment::DateTime {
            text: text.into(),
            unix_time,
            format: format.map(Into::into),
        });
        self
    }

    /// Append a blockquote section (supports nested [`StyledText`]).
    #[must_use]
    pub fn blockquote(mut self, value: impl Into<Self>) -> Self {
        self.segments.push(Segment::Blockquote {
            children: value.into().segments,
            expandable: false,
        });
        self
    }

    /// Append an expandable blockquote section (supports nested [`StyledText`]).
    #[must_use]
    pub fn expandable_blockquote(mut self, value: impl Into<Self>) -> Self {
        self.segments.push(Segment::Blockquote {
            children: value.into().segments,
            expandable: true,
        });
        self
    }

    /// Append a single `\n` line break.
    #[must_use]
    pub fn line_break(mut self) -> Self {
        self.segments.push(Segment::Plain(String::from("\n")));
        self
    }

    /// Append all segments from another [`StyledText`] fragment.
    #[must_use]
    pub fn push(mut self, other: impl Into<Self>) -> Self {
        self.segments.extend(other.into().segments);
        self
    }

    /// Render to Telegram HTML markup.
    #[must_use]
    pub fn to_html(&self) -> String {
        let mut out = String::with_capacity(estimate_segments_len(&self.segments));
        for seg in &self.segments {
            write_segment_html(seg, &mut out);
        }
        out
    }

    /// Render to legacy Telegram Markdown markup.
    #[must_use]
    pub fn to_markdown(&self) -> String {
        let mut out = String::with_capacity(estimate_segments_len(&self.segments));
        for seg in &self.segments {
            write_segment_markdown(seg, &mut out);
        }
        out
    }

    /// Render to Telegram `MarkdownV2` markup.
    #[must_use]
    pub fn to_markdown_v2(&self) -> String {
        let mut out = String::with_capacity(estimate_segments_len(&self.segments));
        for seg in &self.segments {
            write_segment_markdown_v2(seg, &mut out);
        }
        out
    }

    /// Render according to the configured [`ParseMode`], returning `(text, parse_mode)`.
    #[must_use]
    pub fn render(&self) -> (String, ParseMode) {
        let rendered = match self.parse_mode {
            ParseMode::Html => self.to_html(),
            ParseMode::Markdown => self.to_markdown(),
            ParseMode::MarkdownV2 => self.to_markdown_v2(),
        };
        (rendered, self.parse_mode)
    }

    /// Render as [`RenderedText::ParseMode`] using the configured [`ParseMode`].
    #[must_use]
    pub fn to_rendered_parse_mode(&self) -> RenderedText {
        let (text, parse_mode) = self.render();
        RenderedText::ParseMode { text, parse_mode }
    }

    /// Render as escape-free plain text plus exact UTF-16 [`MessageEntity`] spans.
    ///
    /// Empty spans emit no entity. Nested styles emit outer-before-inner spans.
    #[must_use]
    pub fn to_entities(&self) -> (String, Vec<MessageEntity>) {
        let mut plain = String::with_capacity(estimate_segments_len(&self.segments));
        let mut entities = Vec::with_capacity(self.segments.len());
        let mut offset_u16 = 0_usize;
        collect_entities(&self.segments, &mut offset_u16, &mut plain, &mut entities);
        (plain, entities)
    }

    /// Render as [`RenderedText::Entities`], guaranteeing `parse_mode` is absent.
    #[must_use]
    pub fn to_rendered_entities(&self) -> RenderedText {
        let (text, entities) = self.to_entities();
        RenderedText::Entities { text, entities }
    }

    /// Split this document into plain-text + [`MessageEntity`] chunks of at most
    /// `max_units` UTF-16 code units, recalculating all entity ranges.
    pub fn split_entities(
        &self,
        max_units: usize,
    ) -> Result<Vec<(String, Vec<MessageEntity>)>, SplitError> {
        let (text, entities) = self.to_entities();
        split_formatted_utf16_owned(text, entities, max_units)
    }
}

impl<T: Into<Self>> FromIterator<T> for StyledText {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self::concat(iter)
    }
}

impl<T: Into<Self>> Extend<T> for StyledText {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        for item in iter {
            self.segments.extend(item.into().segments);
        }
    }
}

impl From<&str> for StyledText {
    fn from(value: &str) -> Self {
        Self::plain(value)
    }
}

impl From<String> for StyledText {
    fn from(value: String) -> Self {
        Self::plain(value)
    }
}

impl From<&String> for StyledText {
    fn from(value: &String) -> Self {
        Self::plain(value.as_str())
    }
}

impl From<Cow<'_, str>> for StyledText {
    fn from(value: Cow<'_, str>) -> Self {
        Self::plain(value.into_owned())
    }
}

impl From<char> for StyledText {
    fn from(value: char) -> Self {
        Self::plain(value.to_string())
    }
}

impl From<&Self> for StyledText {
    fn from(value: &Self) -> Self {
        value.clone()
    }
}

impl From<StyledText> for RenderedText {
    fn from(value: StyledText) -> Self {
        value.to_rendered_entities()
    }
}

impl From<&StyledText> for RenderedText {
    fn from(value: &StyledText) -> Self {
        value.to_rendered_entities()
    }
}

impl fmt::Display for StyledText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (text, _) = self.render();
        f.write_str(&text)
    }
}

// ---------------------------------------------------------------------------
// Incoming `Message` reverse-formatting extension
// ---------------------------------------------------------------------------

/// Extract formatted content (`text` + `entities` or `caption` + `caption_entities`)
/// from an incoming Bot API [`Message`].
pub trait MessageTextExt {
    /// Reconstruct a nested [`StyledText`] tree from this message's text or caption.
    fn to_styled_text(&self) -> StyledText;

    /// Render this message's text or caption with its entities as Telegram HTML.
    fn to_html(&self) -> String {
        self.to_styled_text().to_html()
    }

    /// Render this message's text or caption with its entities as Telegram `MarkdownV2`.
    fn to_markdown_v2(&self) -> String {
        self.to_styled_text().to_markdown_v2()
    }
}

impl MessageTextExt for Message {
    fn to_styled_text(&self) -> StyledText {
        if let Some(text) = self.text.as_deref() {
            let entities = self.entities.as_deref().unwrap_or(&[]);
            StyledText::from_entities(text, entities)
        } else if let Some(caption) = self.caption.as_deref() {
            let entities = self.caption_entities.as_deref().unwrap_or(&[]);
            StyledText::from_entities(caption, entities)
        } else {
            StyledText::new()
        }
    }
}

// ---------------------------------------------------------------------------
// Composable `StyledText` constructors (usable directly in `text![...]`)
// ---------------------------------------------------------------------------

/// Wrap `content` in bold formatting.
#[must_use]
pub fn bold(content: impl Into<StyledText>) -> StyledText {
    StyledText::new().bold(content)
}

/// Wrap `content` in italic formatting.
#[must_use]
pub fn italic(content: impl Into<StyledText>) -> StyledText {
    StyledText::new().italic(content)
}

/// Wrap `content` in underline formatting.
#[must_use]
pub fn underline(content: impl Into<StyledText>) -> StyledText {
    StyledText::new().underline(content)
}

/// Wrap `content` in strikethrough formatting.
#[must_use]
pub fn strikethrough(content: impl Into<StyledText>) -> StyledText {
    StyledText::new().strikethrough(content)
}

/// Wrap `content` in spoiler formatting.
#[must_use]
pub fn spoiler(content: impl Into<StyledText>) -> StyledText {
    StyledText::new().spoiler(content)
}

/// Format `text` as inline monospace code.
#[must_use]
pub fn code(text: impl Into<String>) -> StyledText {
    StyledText::new().code(text)
}

/// Format `code` as a preformatted block with optional `language`.
#[must_use]
pub fn pre(code: impl Into<String>, language: Option<impl Into<String>>) -> StyledText {
    StyledText::new().pre(code, language)
}

/// Format a hyperlink with styled `label`.
#[must_use]
pub fn link(label: impl Into<StyledText>, url: impl Into<String>) -> StyledText {
    StyledText::new().link(label, url)
}

/// Format an inline `tg://user?id=...` user mention using a [`User`].
#[must_use]
pub fn text_mention(label: impl Into<StyledText>, user: User) -> StyledText {
    StyledText::new().text_mention(label, user)
}

/// Format an inline `tg://user?id=<user_id>` mention by numeric user ID.
#[must_use]
pub fn mention_user(label: impl Into<StyledText>, user_id: i64) -> StyledText {
    StyledText::new().mention_user(label, user_id)
}

/// Format a `@username` mention.
#[must_use]
pub fn mention(username: impl Into<String>) -> StyledText {
    StyledText::new().mention(username)
}

/// Format a Telegram custom emoji span.
#[must_use]
pub fn custom_emoji(emoji: impl Into<String>, id: impl Into<String>) -> StyledText {
    StyledText::new().custom_emoji(emoji, id)
}

/// Format a Telegram `date_time` (`<tg-time>`) span.
#[must_use]
pub fn date_time(
    text: impl Into<String>,
    unix_time: i64,
    format: Option<impl Into<String>>,
) -> StyledText {
    StyledText::new().date_time(text, unix_time, format)
}

/// Wrap `content` in a blockquote.
#[must_use]
pub fn blockquote(content: impl Into<StyledText>) -> StyledText {
    StyledText::new().blockquote(content)
}

/// Wrap `content` in an expandable blockquote.
#[must_use]
pub fn expandable_blockquote(content: impl Into<StyledText>) -> StyledText {
    StyledText::new().expandable_blockquote(content)
}

/// Check whether `format` is a valid Telegram `date_time_format` string
/// (`"r"`, or non-empty subset of `"w"`, `"d"`/`"D"`, `"t"`/`"T"`).
#[must_use]
pub fn is_date_time_format(format: &str) -> bool {
    if format == "r" {
        return true;
    }
    if format.is_empty() {
        return false;
    }
    let mut seen_w = false;
    let mut seen_d = false;
    let mut seen_t = false;
    for b in format.bytes() {
        match b {
            b'w' if !seen_w => seen_w = true,
            b'd' | b'D' if !seen_d => seen_d = true,
            b't' | b'T' if !seen_t => seen_t = true,
            _ => return false,
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Escapers
// ---------------------------------------------------------------------------

/// Escape `&`, `<`, `>`, and `"` for Telegram HTML parse mode.
#[must_use]
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    write_escaped_html(text, &mut out);
    out
}

fn write_escaped_html(text: &str, out: &mut String) {
    let bytes = text.as_bytes();
    let mut last = 0;
    for (idx, &b) in bytes.iter().enumerate() {
        let repl = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            _ => continue,
        };
        if idx > last {
            out.push_str(&text[last..idx]);
        }
        out.push_str(repl);
        last = idx + 1;
    }
    if last < bytes.len() {
        out.push_str(&text[last..]);
    }
}

/// Escape special characters for legacy Telegram Markdown parse mode.
#[must_use]
pub fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    write_escaped_markdown(text, &mut out);
    out
}

fn write_escaped_markdown(text: &str, out: &mut String) {
    let bytes = text.as_bytes();
    let mut last = 0;
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(b, b'\\' | b'_' | b'*' | b'[' | b']' | b'(' | b')' | b'`') {
            if idx > last {
                out.push_str(&text[last..idx]);
            }
            out.push('\\');
            out.push(char::from(b));
            last = idx + 1;
        }
    }
    if last < bytes.len() {
        out.push_str(&text[last..]);
    }
}

/// Escape only `\` and `` ` `` inside Markdown / `MarkdownV2` `code` and `pre` blocks.
#[must_use]
pub fn escape_markdown_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    write_escaped_markdown_code(text, &mut out);
    out
}

fn write_escaped_markdown_code(text: &str, out: &mut String) {
    let bytes = text.as_bytes();
    let mut last = 0;
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(b, b'\\' | b'`') {
            if idx > last {
                out.push_str(&text[last..idx]);
            }
            out.push('\\');
            out.push(char::from(b));
            last = idx + 1;
        }
    }
    if last < bytes.len() {
        out.push_str(&text[last..]);
    }
}

/// Escape only `\` and `)` inside the `(...)` URL slot of `MarkdownV2` links.
#[must_use]
pub fn escape_markdown_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    write_escaped_markdown_url(url, &mut out);
    out
}

fn write_escaped_markdown_url(url: &str, out: &mut String) {
    let bytes = url.as_bytes();
    let mut last = 0;
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(b, b'\\' | b')') {
            if idx > last {
                out.push_str(&url[last..idx]);
            }
            out.push('\\');
            out.push(char::from(b));
            last = idx + 1;
        }
    }
    if last < bytes.len() {
        out.push_str(&url[last..]);
    }
}

/// Escape all 18 Telegram `MarkdownV2` reserved characters plus backslash.
#[must_use]
pub fn escape_markdown_v2(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    write_escaped_markdown_v2(text, &mut out);
    out
}

fn write_escaped_markdown_v2(text: &str, out: &mut String) {
    let bytes = text.as_bytes();
    let mut last = 0;
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(
            b,
            b'\\'
                | b'_'
                | b'*'
                | b'['
                | b']'
                | b'('
                | b')'
                | b'~'
                | b'`'
                | b'>'
                | b'#'
                | b'+'
                | b'-'
                | b'='
                | b'|'
                | b'{'
                | b'}'
                | b'.'
                | b'!'
        ) {
            if idx > last {
                out.push_str(&text[last..idx]);
            }
            out.push('\\');
            out.push(char::from(b));
            last = idx + 1;
        }
    }
    if last < bytes.len() {
        out.push_str(&text[last..]);
    }
}

fn write_escaped_markdown_v2_language(language: &str, out: &mut String) {
    for ch in language.chars() {
        if ch == '\r' || ch == '\n' || ch.is_whitespace() {
            continue;
        }
        if matches!(ch, '\\' | '`') {
            out.push('\\');
        }
        out.push(ch);
    }
}

fn estimate_segments_len(segments: &[Segment]) -> usize {
    let mut total = 0_usize;
    for seg in segments {
        total = total.saturating_add(match seg {
            Segment::Plain(t) | Segment::Code(t) | Segment::Mention(t) => t.len() + 8,
            Segment::Pre { code, language } => {
                code.len() + language.as_ref().map_or(0, String::len) + 24
            }
            Segment::CustomEmoji { emoji, id } => emoji.len() + id.len() + 32,
            Segment::DateTime { text, format, .. } => {
                text.len() + format.as_ref().map_or(0, String::len) + 32
            }
            Segment::Link { children, url } => estimate_segments_len(children) + url.len() + 16,
            Segment::Bold(c)
            | Segment::Italic(c)
            | Segment::Underline(c)
            | Segment::Strikethrough(c)
            | Segment::Spoiler(c)
            | Segment::TextMention { children: c, .. }
            | Segment::Blockquote { children: c, .. } => estimate_segments_len(c) + 16,
        });
    }
    total
}

// ---------------------------------------------------------------------------
// Recursive HTML / Markdown / MarkdownV2 / Entity renderers
// ---------------------------------------------------------------------------

fn write_children_html(children: &[Segment], out: &mut String) {
    for child in children {
        write_segment_html(child, out);
    }
}

fn write_wrapped_html(open: &str, children: &[Segment], close: &str, out: &mut String) {
    if children.iter().all(Segment::is_effectively_empty) {
        return;
    }
    out.push_str(open);
    write_children_html(children, out);
    out.push_str(close);
}

fn write_segment_html(segment: &Segment, out: &mut String) {
    match segment {
        Segment::Plain(text) => write_escaped_html(text, out),
        Segment::Bold(children) => write_wrapped_html("<b>", children, "</b>", out),
        Segment::Italic(children) => write_wrapped_html("<i>", children, "</i>", out),
        Segment::Underline(children) => write_wrapped_html("<u>", children, "</u>", out),
        Segment::Strikethrough(children) => write_wrapped_html("<s>", children, "</s>", out),
        Segment::Spoiler(children) => {
            write_wrapped_html("<tg-spoiler>", children, "</tg-spoiler>", out);
        }
        Segment::Code(text) => {
            if !text.is_empty() {
                out.push_str("<code>");
                write_escaped_html(text, out);
                out.push_str("</code>");
            }
        }
        Segment::Pre { code, language } => {
            if code.is_empty() {
                return;
            }
            if let Some(lang) = language {
                out.push_str("<pre><code class=\"language-");
                write_escaped_html(lang, out);
                out.push_str("\">");
                write_escaped_html(code, out);
                out.push_str("</code></pre>");
            } else {
                out.push_str("<pre>");
                write_escaped_html(code, out);
                out.push_str("</pre>");
            }
        }
        Segment::Link { children, url } => {
            if children.iter().all(Segment::is_effectively_empty) {
                return;
            }
            out.push_str("<a href=\"");
            write_escaped_html(url, out);
            out.push_str("\">");
            write_children_html(children, out);
            out.push_str("</a>");
        }
        Segment::TextMention { children, user } => {
            if children.iter().all(Segment::is_effectively_empty) {
                return;
            }
            let _ = write!(out, "<a href=\"tg://user?id={}\">", user.id);
            write_children_html(children, out);
            out.push_str("</a>");
        }
        Segment::Mention(username) => {
            if !username.is_empty() {
                out.push('@');
                write_escaped_html(username, out);
            }
        }
        Segment::CustomEmoji { emoji, id } => {
            if emoji.is_empty() {
                return;
            }
            out.push_str("<tg-emoji emoji-id=\"");
            write_escaped_html(id, out);
            out.push_str("\">");
            write_escaped_html(emoji, out);
            out.push_str("</tg-emoji>");
        }
        Segment::DateTime {
            text,
            unix_time,
            format,
        } => {
            if text.is_empty() {
                return;
            }
            let _ = write!(out, "<tg-time unix=\"{unix_time}\"");
            if let Some(fmt_str) = format.as_deref().filter(|f| !f.is_empty()) {
                out.push_str(" format=\"");
                write_escaped_html(fmt_str, out);
                out.push('"');
            }
            out.push('>');
            write_escaped_html(text, out);
            out.push_str("</tg-time>");
        }
        Segment::Blockquote {
            children,
            expandable,
        } => {
            let open = if *expandable {
                "<blockquote expandable>"
            } else {
                "<blockquote>"
            };
            write_wrapped_html(open, children, "</blockquote>", out);
        }
    }
}

fn write_children_markdown(children: &[Segment], out: &mut String) {
    for child in children {
        write_segment_markdown(child, out);
    }
}

fn write_segment_markdown(segment: &Segment, out: &mut String) {
    match segment {
        Segment::Plain(text)
        | Segment::CustomEmoji { emoji: text, .. }
        | Segment::DateTime { text, .. } => {
            write_escaped_markdown(text, out);
        }
        Segment::Underline(children)
        | Segment::Strikethrough(children)
        | Segment::Spoiler(children)
        | Segment::Blockquote { children, .. } => {
            write_children_markdown(children, out);
        }
        Segment::Bold(children) => {
            if !children.iter().all(Segment::is_effectively_empty) {
                out.push('*');
                write_children_markdown(children, out);
                out.push('*');
            }
        }
        Segment::Italic(children) => {
            if !children.iter().all(Segment::is_effectively_empty) {
                out.push('_');
                write_children_markdown(children, out);
                out.push('_');
            }
        }
        Segment::Code(text) => {
            if !text.is_empty() {
                out.push('`');
                write_escaped_markdown_code(text, out);
                out.push('`');
            }
        }
        Segment::Pre { code, .. } => {
            if !code.is_empty() {
                out.push_str("```\n");
                write_escaped_markdown_code(code, out);
                out.push_str("\n```");
            }
        }
        Segment::Link { children, url } => {
            if children.iter().all(Segment::is_effectively_empty) {
                return;
            }
            out.push('[');
            write_children_markdown(children, out);
            out.push_str("](");
            write_escaped_markdown_url(url, out);
            out.push(')');
        }
        Segment::TextMention { children, user } => {
            if children.iter().all(Segment::is_effectively_empty) {
                return;
            }
            out.push('[');
            write_children_markdown(children, out);
            let _ = write!(out, "](tg://user?id={})", user.id);
        }
        Segment::Mention(username) => {
            if !username.is_empty() {
                out.push('@');
                write_escaped_markdown(username, out);
            }
        }
    }
}

fn write_children_markdown_v2(children: &[Segment], out: &mut String) {
    for child in children {
        write_segment_markdown_v2(child, out);
    }
}

fn write_wrapped_md2(open: &str, children: &[Segment], close: &str, out: &mut String) {
    if children.iter().all(Segment::is_effectively_empty) {
        return;
    }
    // Disambiguate adjacent `_` / `__` delimiters (`_` directly before `__` or after `__`).
    if out.ends_with('_') && open.starts_with('_') {
        out.push('\r');
    }
    out.push_str(open);
    write_children_markdown_v2(children, out);
    if out.ends_with('_') && close.starts_with('_') {
        out.push('\r');
    }
    out.push_str(close);
}

fn write_segment_markdown_v2(segment: &Segment, out: &mut String) {
    match segment {
        Segment::Plain(text) => write_escaped_markdown_v2(text, out),
        Segment::Bold(children) => write_wrapped_md2("*", children, "*", out),
        Segment::Italic(children) => write_wrapped_md2("_", children, "_", out),
        Segment::Underline(children) => write_wrapped_md2("__", children, "__", out),
        Segment::Strikethrough(children) => write_wrapped_md2("~", children, "~", out),
        Segment::Spoiler(children) => write_wrapped_md2("||", children, "||", out),
        Segment::Code(text) => {
            if !text.is_empty() {
                out.push('`');
                write_escaped_markdown_code(text, out);
                out.push('`');
            }
        }
        Segment::Pre { code, language } => {
            if code.is_empty() {
                return;
            }
            out.push_str("```");
            if let Some(lang) = language {
                write_escaped_markdown_v2_language(lang, out);
            }
            out.push('\n');
            write_escaped_markdown_code(code, out);
            out.push_str("\n```");
        }
        Segment::Link { children, url } => {
            if children.iter().all(Segment::is_effectively_empty) {
                return;
            }
            out.push('[');
            write_children_markdown_v2(children, out);
            out.push_str("](");
            write_escaped_markdown_url(url, out);
            out.push(')');
        }
        Segment::TextMention { children, user } => {
            if children.iter().all(Segment::is_effectively_empty) {
                return;
            }
            out.push('[');
            write_children_markdown_v2(children, out);
            let _ = write!(out, "](tg://user?id={})", user.id);
        }
        Segment::Mention(username) => {
            if !username.is_empty() {
                out.push('@');
                write_escaped_markdown_v2(username, out);
            }
        }
        Segment::CustomEmoji { emoji, id } => {
            if emoji.is_empty() {
                return;
            }
            out.push_str("![");
            write_escaped_markdown_v2(emoji, out);
            out.push_str("](tg://emoji?id=");
            write_escaped_markdown_url(id, out);
            out.push(')');
        }
        Segment::DateTime {
            text,
            unix_time,
            format,
        } => {
            if text.is_empty() {
                return;
            }
            out.push_str("![");
            write_escaped_markdown_v2(text, out);
            let _ = write!(out, "](tg://time?unix={unix_time}");
            if let Some(fmt_str) = format.as_deref().filter(|f| !f.is_empty()) {
                out.push_str("&format=");
                write_escaped_markdown_url(fmt_str, out);
            }
            out.push(')');
        }
        Segment::Blockquote {
            children,
            expandable,
        } => write_blockquote_markdown_v2(children, *expandable, out),
    }
}

fn write_blockquote_markdown_v2(children: &[Segment], expandable: bool, out: &mut String) {
    if children.iter().all(Segment::is_effectively_empty) {
        return;
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if expandable {
        out.push_str("**");
    }
    let mut inner = String::with_capacity(estimate_segments_len(children));
    write_children_markdown_v2(children, &mut inner);
    for (idx, line) in inner.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push('>');
        out.push_str(line);
    }
    if expandable {
        out.push_str("||");
    }
}

fn make_entity(kind: &str, offset_u16: usize, length_u16: usize) -> MessageEntity {
    MessageEntity::new(
        kind.to_string(),
        i64::try_from(offset_u16).unwrap_or(i64::MAX),
        i64::try_from(length_u16).unwrap_or(i64::MAX),
    )
}

fn collect_nested_entity(
    kind: &str,
    children: &[Segment],
    decorate: impl FnOnce(MessageEntity) -> MessageEntity,
    offset_u16: &mut usize,
    plain: &mut String,
    entities: &mut Vec<MessageEntity>,
) {
    let start_u16 = *offset_u16;
    let insert_idx = entities.len();
    collect_entities(children, offset_u16, plain, entities);
    let len_u16 = offset_u16.saturating_sub(start_u16);
    if len_u16 > 0 {
        let entity = decorate(make_entity(kind, start_u16, len_u16));
        entities.insert(insert_idx, entity);
    }
}

fn push_leaf_entity(
    text: &str,
    offset_u16: &mut usize,
    plain: &mut String,
    entities: &mut Vec<MessageEntity>,
    build: impl FnOnce(usize, usize) -> MessageEntity,
) {
    let len = utf16_len(text);
    if len > 0 {
        entities.push(build(*offset_u16, len));
    }
    plain.push_str(text);
    *offset_u16 = offset_u16.saturating_add(len);
}

fn collect_entities(
    segments: &[Segment],
    offset_u16: &mut usize,
    plain: &mut String,
    entities: &mut Vec<MessageEntity>,
) {
    for segment in segments {
        match segment {
            Segment::Plain(text) => {
                plain.push_str(text);
                *offset_u16 = offset_u16.saturating_add(utf16_len(text));
            }
            Segment::Bold(c)
            | Segment::Italic(c)
            | Segment::Underline(c)
            | Segment::Strikethrough(c)
            | Segment::Spoiler(c) => {
                let kind = match segment {
                    Segment::Bold(_) => "bold",
                    Segment::Italic(_) => "italic",
                    Segment::Underline(_) => "underline",
                    Segment::Strikethrough(_) => "strikethrough",
                    _ => "spoiler",
                };
                collect_nested_entity(kind, c, |e| e, offset_u16, plain, entities);
            }
            Segment::Code(text) => {
                push_leaf_entity(text, offset_u16, plain, entities, |o, l| {
                    make_entity("code", o, l)
                });
            }
            Segment::Pre { code, language } => {
                push_leaf_entity(code, offset_u16, plain, entities, |o, l| {
                    let mut ent = make_entity("pre", o, l);
                    if let Some(lang) = language {
                        ent = ent.language(lang.clone());
                    }
                    ent
                });
            }
            Segment::Link { children, url } => {
                let url = url.clone();
                collect_nested_entity(
                    "text_link",
                    children,
                    move |e| e.url(url),
                    offset_u16,
                    plain,
                    entities,
                );
            }
            Segment::TextMention { children, user } => {
                let user = user.clone();
                collect_nested_entity(
                    "text_mention",
                    children,
                    move |e| e.user(user),
                    offset_u16,
                    plain,
                    entities,
                );
            }
            Segment::Mention(username) if !username.is_empty() => {
                let len = 1_usize.saturating_add(utf16_len(username));
                entities.push(make_entity("mention", *offset_u16, len));
                plain.push('@');
                plain.push_str(username);
                *offset_u16 = offset_u16.saturating_add(len);
            }
            Segment::Mention(_) => {}
            Segment::CustomEmoji { emoji, id } => {
                push_leaf_entity(emoji, offset_u16, plain, entities, |o, l| {
                    make_entity("custom_emoji", o, l).custom_emoji_id(id.clone())
                });
            }
            Segment::DateTime {
                text,
                unix_time,
                format,
            } => {
                push_leaf_entity(text, offset_u16, plain, entities, |o, l| {
                    let mut ent = make_entity("date_time", o, l).unix_time(*unix_time);
                    if let Some(fmt_str) = format {
                        ent = ent.date_time_format(fmt_str.clone());
                    }
                    ent
                });
            }
            Segment::Blockquote {
                children,
                expandable,
            } => {
                let kind = if *expandable {
                    "expandable_blockquote"
                } else {
                    "blockquote"
                };
                collect_nested_entity(kind, children, |e| e, offset_u16, plain, entities);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// UTF-16 measurement and lossless chunk splitting
// ---------------------------------------------------------------------------

/// Measure `text` length in Telegram UTF-16 code units (`🌊` = 2).
#[must_use]
pub fn utf16_len(text: &str) -> usize {
    if text.is_ascii() {
        return text.len();
    }
    let mut units = 0_usize;
    for &b in text.as_bytes() {
        // Every UTF-8 scalar starts with a non-continuation byte (`(b & 0xC0) != 0x80`),
        // contributing 1 UTF-16 code unit; 4-byte scalars (`b >= 0xF0`, U+10000..=U+10FFFF)
        // encode as a surrogate pair and contribute 1 additional UTF-16 code unit.
        units += usize::from((b & 0xC0) != 0x80) + usize::from(b >= 0xF0);
    }
    units
}

/// Split `text` losslessly into chunks of at most `max_units` UTF-16 code units.
///
/// Prefers splitting right after the last `\n` within the limit, then after the last
/// whitespace character, then at the last valid scalar value boundary (never splitting
/// a UTF-16 surrogate pair). Concatenating all returned chunks reproduces `text` verbatim.
///
/// # Errors
/// Returns [`SplitError::LimitTooSmall`] if `max_units` cannot hold the next character.
pub fn split_text_utf16(text: &str, max_units: usize) -> Result<Vec<String>, SplitError> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    if utf16_len(text) <= max_units {
        return Ok(vec![text.to_string()]);
    }

    let mut chunks = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let (split_byte, _) = find_utf16_split(rest, max_units)?;
        let (head, tail) = rest.split_at(split_byte);
        chunks.push(head.to_string());
        rest = tail;
    }
    Ok(chunks)
}

fn split_text_utf16_with_ranges(
    text: &str,
    max_units: usize,
) -> Result<Vec<(String, usize, usize)>, SplitError> {
    let mut ranges = Vec::new();
    let mut rest = text;
    let mut start_u16 = 0_usize;
    while !rest.is_empty() {
        let (split_byte, chunk_u16) = find_utf16_split(rest, max_units)?;
        let (head, tail) = rest.split_at(split_byte);
        let end_u16 = start_u16.saturating_add(chunk_u16);
        ranges.push((head.to_string(), start_u16, end_u16));
        start_u16 = end_u16;
        rest = tail;
    }
    Ok(ranges)
}

/// Split plain `text` with UTF-16 [`MessageEntity`] annotations into chunks of at most
/// `max_units` UTF-16 code units, recalculating entity offsets and lengths for every chunk.
///
/// Entities spanning a chunk boundary are split cleanly across the adjacent chunks.
///
/// # Errors
/// Returns [`SplitError::LimitTooSmall`] if `max_units` cannot fit the next character.
pub fn split_formatted_utf16(
    text: &str,
    entities: &[MessageEntity],
    max_units: usize,
) -> Result<Vec<(String, Vec<MessageEntity>)>, SplitError> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let total_u16 = utf16_len(text);
    let ranges = if total_u16 <= max_units {
        vec![(text.to_string(), 0_usize, total_u16)]
    } else {
        split_text_utf16_with_ranges(text, max_units)?
    };
    let mut per_chunk: Vec<Vec<MessageEntity>> = vec![Vec::new(); ranges.len()];

    for entity in entities {
        let Ok(ent_start) = usize::try_from(entity.offset) else {
            continue;
        };
        let Ok(ent_len) = usize::try_from(entity.length) else {
            continue;
        };
        let ent_end = ent_start.saturating_add(ent_len);
        if ent_end <= ent_start {
            continue;
        }
        let first = ranges.partition_point(|(_, _, end)| *end <= ent_start);
        for idx in first..ranges.len() {
            let (_, chunk_start, chunk_end) = ranges[idx];
            if chunk_start >= ent_end {
                break;
            }
            let overlap_start = ent_start.max(chunk_start);
            let overlap_end = ent_end.min(chunk_end);
            if overlap_end > overlap_start {
                let mut adjusted = entity.clone();
                adjusted.offset = i64::try_from(overlap_start - chunk_start).unwrap_or(i64::MAX);
                adjusted.length = i64::try_from(overlap_end - overlap_start).unwrap_or(i64::MAX);
                per_chunk[idx].push(adjusted);
            }
        }
    }

    Ok(ranges
        .into_iter()
        .zip(per_chunk)
        .map(|((chunk, _, _), chunk_entities)| (chunk, chunk_entities))
        .collect())
}

fn split_formatted_utf16_owned(
    text: String,
    entities: Vec<MessageEntity>,
    max_units: usize,
) -> Result<Vec<(String, Vec<MessageEntity>)>, SplitError> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    if utf16_len(&text) <= max_units {
        return Ok(vec![(text, entities)]);
    }
    let ranges = split_text_utf16_with_ranges(&text, max_units)?;
    let mut per_chunk: Vec<Vec<MessageEntity>> = vec![Vec::new(); ranges.len()];

    for mut entity in entities {
        let Ok(ent_start) = usize::try_from(entity.offset) else {
            continue;
        };
        let Ok(ent_len) = usize::try_from(entity.length) else {
            continue;
        };
        let ent_end = ent_start.saturating_add(ent_len);
        if ent_end <= ent_start {
            continue;
        }
        let first = ranges.partition_point(|(_, _, end)| *end <= ent_start);
        if first >= ranges.len() || ranges[first].1 >= ent_end {
            continue;
        }
        let mut last = first;
        while last + 1 < ranges.len() && ranges[last + 1].1 < ent_end {
            last += 1;
        }
        for idx in first..last {
            let (_, chunk_start, chunk_end) = ranges[idx];
            let overlap_start = ent_start.max(chunk_start);
            let overlap_end = ent_end.min(chunk_end);
            if overlap_end > overlap_start {
                let mut adjusted = entity.clone();
                adjusted.offset = i64::try_from(overlap_start - chunk_start).unwrap_or(i64::MAX);
                adjusted.length = i64::try_from(overlap_end - overlap_start).unwrap_or(i64::MAX);
                per_chunk[idx].push(adjusted);
            }
        }
        let (_, chunk_start, chunk_end) = ranges[last];
        let overlap_start = ent_start.max(chunk_start);
        let overlap_end = ent_end.min(chunk_end);
        if overlap_end > overlap_start {
            entity.offset = i64::try_from(overlap_start - chunk_start).unwrap_or(i64::MAX);
            entity.length = i64::try_from(overlap_end - overlap_start).unwrap_or(i64::MAX);
            per_chunk[last].push(entity);
        }
    }

    Ok(ranges
        .into_iter()
        .zip(per_chunk)
        .map(|((chunk, _, _), chunk_entities)| (chunk, chunk_entities))
        .collect())
}

fn find_utf16_split(text: &str, max_units: usize) -> Result<(usize, usize), SplitError> {
    if max_units == 0 {
        return Err(SplitError::LimitTooSmall { max_units });
    }
    let mut units = 0_usize;
    let mut last_fit_end = 0_usize;
    let mut last_fit_units = 0_usize;
    let mut last_newline: Option<(usize, usize)> = None;
    let mut last_whitespace: Option<(usize, usize)> = None;

    for (idx, ch) in text.char_indices() {
        let ch_units = ch.len_utf16();
        if units.saturating_add(ch_units) > max_units {
            break;
        }
        units = units.saturating_add(ch_units);
        let end = idx + ch.len_utf8();
        last_fit_end = end;
        last_fit_units = units;
        if ch == '\n' {
            last_newline = Some((end, units));
        }
        if ch.is_whitespace() {
            last_whitespace = Some((end, units));
        }
    }

    if last_fit_end == 0 {
        return Err(SplitError::LimitTooSmall { max_units });
    }
    if last_fit_end == text.len() {
        return Ok((last_fit_end, last_fit_units));
    }
    Ok(last_newline
        .or(last_whitespace)
        .unwrap_or((last_fit_end, last_fit_units)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn styled_text_renders_all_modes_and_escapes_distinctly() {
        let doc = StyledText::new()
            .bold("Done")
            .text(" 🌊 <x&y> ")
            .italic("it")
            .underline("u")
            .strikethrough("s")
            .spoiler("sp")
            .code(r"a`b\c_d")
            .pre("fn main() { `x` }", Some("rust"))
            .link("Open", "https://example.com/a(b)?x=1-2")
            .mention("alice_bot")
            .custom_emoji("🔥", "5368324170671202286")
            .line_break()
            .blockquote("quoted > line")
            .bold("");

        let html = doc.to_html();
        assert!(html.contains("<b>Done</b>"));
        assert!(html.contains("&lt;x&amp;y&gt;"));
        assert!(html.contains("<pre><code class=\"language-rust\">"));
        assert!(html.contains("<blockquote>quoted &gt; line</blockquote>"));

        let md2 = doc.to_markdown_v2();
        assert!(md2.contains(r"`a\`b\\c_d`"));
        assert!(md2.contains(r"[Open](https://example.com/a(b\)?x=1-2)"));

        let (plain, entities) = doc.to_entities();
        assert_eq!(utf16_len("🌊"), 2);
        assert!(entities.iter().all(|e| e.length > 0));
        let it_entity = entities
            .iter()
            .find(|e| e.kind == "italic")
            .expect("italic");
        assert_eq!(it_entity.offset, 14);
        assert_eq!(it_entity.length, 2);
        assert!(plain.contains("🌊 <x&y>"));
    }

    #[test]
    fn nested_text_macro_entities_and_date_time_text_mention_work() {
        let nested = text![
            "Hi ",
            bold(text![italic("Anna"), " ", mention_user("profile", 42)]),
            " at ",
            date_time("noon", 1_700_000_000, Some("wDT")),
        ];
        assert_eq!(
            nested.to_html(),
            "Hi <b><i>Anna</i> <a href=\"tg://user?id=42\">profile</a></b> at <tg-time unix=\"1700000000\" format=\"wDT\">noon</tg-time>"
        );
        assert_eq!(
            nested.to_markdown_v2(),
            "Hi *_Anna_ [profile](tg://user?id=42)* at ![noon](tg://time?unix=1700000000&format=wDT)"
        );

        let (plain, entities) = nested.to_entities();
        assert_eq!(plain, "Hi Anna profile at noon");
        assert_eq!(entities.len(), 4);
        assert_eq!(entities[0].kind, "bold");
        assert_eq!((entities[0].offset, entities[0].length), (3, 12));
        assert_eq!(entities[1].kind, "italic");
        assert_eq!((entities[1].offset, entities[1].length), (3, 4));
        assert_eq!(entities[2].kind, "text_mention");
        assert_eq!(entities[2].user.as_ref().map(|u| u.id), Some(42));
        assert_eq!(entities[3].kind, "date_time");
        assert_eq!(entities[3].unix_time, Some(1_700_000_000));
        assert_eq!(entities[3].date_time_format.as_deref(), Some("wDT"));
    }

    #[test]
    fn html_and_markdown_v2_round_trip_and_message_text_ext() {
        let parsed_html = html::parse(
            "Hello <b>world <i>nested</i></b> <a href=\"tg://user?id=7\">Bob</a> <tg-time unix=\"100\" format=\"r\">soon</tg-time>",
        )
        .expect("parse html");
        assert_eq!(
            parsed_html.to_html(),
            "Hello <b>world <i>nested</i></b> <a href=\"tg://user?id=7\">Bob</a> <tg-time unix=\"100\" format=\"r\">soon</tg-time>"
        );

        let parsed_md =
            markdown_v2::parse(r"Hi *_nested_* [link](https://example.com/a\)b) `x\`y`")
                .expect("parse md2");
        assert_eq!(
            parsed_md.to_html(),
            "Hi <b><i>nested</i></b> <a href=\"https://example.com/a)b\">link</a> <code>x`y</code>"
        );

        let (plain, entities) = parsed_html.to_entities();
        let rebuilt = StyledText::from_entities(&plain, &entities);
        assert_eq!(rebuilt.to_html(), parsed_html.to_html());
        assert_eq!(rebuilt.to_markdown_v2(), parsed_html.to_markdown_v2());
    }

    #[test]
    fn utf16_splitting_reconstructs_losslessly_at_4095_4096_4097_and_emoji_boundary() {
        for len in [4095_usize, 4096, 4097] {
            let input = "a".repeat(len);
            let chunks = split_text_utf16(&input, TELEGRAM_MAX_TEXT_UTF16).expect("split");
            assert_eq!(chunks.concat(), input);
            assert!(
                chunks
                    .iter()
                    .all(|c| utf16_len(c) <= TELEGRAM_MAX_TEXT_UTF16)
            );
            if len <= 4096 {
                assert_eq!(chunks.len(), 1);
            } else {
                assert_eq!(chunks.len(), 2);
            }
        }

        let boundary = format!("{}🌊tail", "x".repeat(4095));
        let chunks = split_text_utf16(&boundary, TELEGRAM_MAX_TEXT_UTF16).expect("emoji split");
        assert_eq!(chunks.len(), 2);
        assert_eq!(utf16_len(&chunks[0]), 4095);
        assert!(chunks[1].starts_with('🌊'));
        assert_eq!(chunks.concat(), boundary);

        let doc = StyledText::new().bold(format!("{}🌊{}", "a".repeat(4094), "b".repeat(10)));
        let formatted_chunks = doc.split_entities(TELEGRAM_MAX_TEXT_UTF16).expect("split");
        assert_eq!(formatted_chunks.len(), 2);
        assert_eq!(formatted_chunks[0].1.len(), 1);
        assert_eq!(formatted_chunks[0].1[0].offset, 0);
        assert_eq!(formatted_chunks[0].1[0].length, 4096);
        assert_eq!(formatted_chunks[1].1.len(), 1);
        assert_eq!(formatted_chunks[1].1[0].offset, 0);
        assert_eq!(formatted_chunks[1].1[0].length, 10);
    }

    #[test]
    fn escaping_guards_fence_language_custom_emoji_midline_blockquote_and_empty_spans() {
        let pre_inject = StyledText::new().pre("let x = 1;", Some("rust\r\n```*evil*\\`"));
        let md2_pre = pre_inject.to_markdown_v2();
        assert_eq!(md2_pre, "```rust\\`\\`\\`*evil*\\\\\\`\nlet x = 1;\n```");

        let emoji_doc = StyledText::new().custom_emoji("*_emoji_", "123)injected\\x");
        assert_eq!(
            emoji_doc.to_markdown_v2(),
            r"![\*\_emoji\_](tg://emoji?id=123\)injected\\x)"
        );
        assert_eq!(emoji_doc.to_markdown(), r"\*\_emoji\_");

        let mid_quote = StyledText::new().text("Intro:").blockquote("quoted");
        assert_eq!(mid_quote.to_markdown_v2(), "Intro:\n>quoted");
        let mid_exp = StyledText::new()
            .text("Intro:")
            .expandable_blockquote("a\nb");
        assert_eq!(mid_exp.to_markdown_v2(), "Intro:\n**>a\n>b||");
        let start_quote = StyledText::new().blockquote("top");
        assert_eq!(start_quote.to_markdown_v2(), ">top");

        let empties = StyledText::new()
            .bold("")
            .italic("")
            .underline("")
            .strikethrough("")
            .spoiler("")
            .code("")
            .pre("", Some("rust"))
            .link("", "https://example.com")
            .mention("")
            .mention("@")
            .custom_emoji("", "123")
            .blockquote("")
            .expandable_blockquote("");
        assert_eq!(empties.to_html(), "");
        assert_eq!(empties.to_markdown(), "");
        assert_eq!(empties.to_markdown_v2(), "");
        assert_eq!(empties.to_entities(), (String::new(), Vec::new()));

        let combined = StyledText::new()
            .bold("Hi ")
            .push(StyledText::new().italic("there"));
        assert_eq!(combined.to_html(), "<b>Hi </b><i>there</i>");
    }

    #[test]
    fn utf16_splitting_prefers_newline_then_whitespace_then_boundary() {
        let header = format!("Header\n{}", "x".repeat(4096));
        let chunks = split_text_utf16(&header, TELEGRAM_MAX_TEXT_UTF16).expect("header split");
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0], "Header\n");
        assert_eq!(chunks[1], "x".repeat(4096));
        assert_eq!(chunks.concat(), header);

        let nl_vs_sp = format!(
            "{}\n{} {}",
            "a".repeat(999),
            "b".repeat(1999),
            "c".repeat(2000)
        );
        let chunks2 = split_text_utf16(&nl_vs_sp, TELEGRAM_MAX_TEXT_UTF16).expect("nl wins");
        assert_eq!(chunks2.len(), 2);
        assert_eq!(utf16_len(&chunks2[0]), 1000);
        assert!(chunks2[0].ends_with('\n'));
        assert_eq!(chunks2.concat(), nl_vs_sp);

        assert_eq!(
            split_text_utf16("a", 0),
            Err(SplitError::LimitTooSmall { max_units: 0 })
        );
        assert_eq!(
            split_text_utf16("🌊", 1),
            Err(SplitError::LimitTooSmall { max_units: 1 })
        );
    }
}
