//! Structured rich-text formatting, escaping, UTF-16 entity generation, and lossless
//! 4096-unit message splitting (`P5`: `AC-P5.2`, `AC-P5.3`).
//!
//! Works under `#![no_std]` with `alloc` when `feature = "telegram"` is enabled.

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use relega_types::model::MessageEntity;
pub use relega_types::{ParseMode, RenderedText};
use thiserror::Error;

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

#[derive(Clone, Debug, PartialEq, Eq)]
enum Segment {
    Plain(String),
    Bold(String),
    Italic(String),
    Underline(String),
    Strikethrough(String),
    Spoiler(String),
    Code(String),
    Pre {
        code: String,
        language: Option<String>,
    },
    Link {
        text: String,
        url: String,
    },
    Mention(String),
    CustomEmoji {
        emoji: String,
        id: String,
    },
    Blockquote {
        text: String,
        expandable: bool,
    },
}

/// Composable formatted Telegram document rendering cleanly to HTML, Markdown,
/// `MarkdownV2`, or escape-free plain text with UTF-16 [`MessageEntity`] spans (`AC-P5.2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RichText {
    segments: Vec<Segment>,
    parse_mode: ParseMode,
}

impl Default for RichText {
    fn default() -> Self {
        Self::new()
    }
}

impl RichText {
    /// Create an empty rich-text document defaulting to [`ParseMode::Html`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            segments: Vec::new(),
            parse_mode: ParseMode::Html,
        }
    }

    /// Create a plain-text document with [`ParseMode::Html`] default.
    #[must_use]
    pub fn plain(text: impl Into<String>) -> Self {
        Self::new().text(text)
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

    /// Append plain text (escaped automatically when rendered with a parse mode).
    #[must_use]
    pub fn text(mut self, value: impl Into<String>) -> Self {
        self.segments.push(Segment::Plain(value.into()));
        self
    }

    /// Append bold text.
    #[must_use]
    pub fn bold(mut self, value: impl Into<String>) -> Self {
        self.segments.push(Segment::Bold(value.into()));
        self
    }

    /// Append italic text.
    #[must_use]
    pub fn italic(mut self, value: impl Into<String>) -> Self {
        self.segments.push(Segment::Italic(value.into()));
        self
    }

    /// Append underlined text.
    #[must_use]
    pub fn underline(mut self, value: impl Into<String>) -> Self {
        self.segments.push(Segment::Underline(value.into()));
        self
    }

    /// Append strikethrough text.
    #[must_use]
    pub fn strikethrough(mut self, value: impl Into<String>) -> Self {
        self.segments.push(Segment::Strikethrough(value.into()));
        self
    }

    /// Append spoiler text.
    #[must_use]
    pub fn spoiler(mut self, value: impl Into<String>) -> Self {
        self.segments.push(Segment::Spoiler(value.into()));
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

    /// Append an inline hyperlink.
    #[must_use]
    pub fn link(mut self, text: impl Into<String>, url: impl Into<String>) -> Self {
        self.segments.push(Segment::Link {
            text: text.into(),
            url: url.into(),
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

    /// Append a blockquote section.
    #[must_use]
    pub fn blockquote(mut self, value: impl Into<String>) -> Self {
        self.segments.push(Segment::Blockquote {
            text: value.into(),
            expandable: false,
        });
        self
    }

    /// Append an expandable blockquote section.
    #[must_use]
    pub fn expandable_blockquote(mut self, value: impl Into<String>) -> Self {
        self.segments.push(Segment::Blockquote {
            text: value.into(),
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

    /// Append all segments from another [`RichText`] document.
    #[must_use]
    pub fn push(mut self, other: Self) -> Self {
        self.segments.extend(other.segments);
        self
    }

    /// Render to HTML markup.
    #[must_use]
    pub fn to_html(&self) -> String {
        let mut out = String::new();
        for seg in &self.segments {
            write_segment_html(seg, &mut out);
        }
        out
    }

    /// Render to legacy Markdown markup.
    #[must_use]
    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        for seg in &self.segments {
            write_segment_markdown(seg, &mut out);
        }
        out
    }

    /// Render to `MarkdownV2` markup.
    #[must_use]
    pub fn to_markdown_v2(&self) -> String {
        let mut out = String::new();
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

    /// Render as escape-free plain text plus exact UTF-16 [`MessageEntity`] spans (`AC-P5.2`).
    ///
    /// Empty spans emit no entity.
    #[must_use]
    pub fn to_entities(&self) -> (String, Vec<MessageEntity>) {
        let mut plain = String::new();
        let mut entities = Vec::new();
        let mut offset_u16 = 0_usize;
        collect_entities(&self.segments, &mut offset_u16, &mut plain, &mut entities);
        (plain, entities)
    }

    /// Render as [`RenderedText::Entities`], guaranteeing `parse_mode` is absent (`AC-P5.2`).
    #[must_use]
    pub fn to_rendered_entities(&self) -> RenderedText {
        let (text, entities) = self.to_entities();
        RenderedText::Entities { text, entities }
    }

    /// Split this document into plain-text + [`MessageEntity`] chunks of at most
    /// `max_units` UTF-16 code units, recalculating all entity ranges (`AC-P5.3`).
    pub fn split_entities(
        &self,
        max_units: usize,
    ) -> Result<Vec<(String, Vec<MessageEntity>)>, SplitError> {
        let (text, entities) = self.to_entities();
        split_formatted_utf16(&text, &entities, max_units)
    }
}

impl From<&str> for RichText {
    fn from(value: &str) -> Self {
        Self::plain(value)
    }
}

impl From<String> for RichText {
    fn from(value: String) -> Self {
        Self::plain(value)
    }
}

impl fmt::Display for RichText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (text, _) = self.render();
        f.write_str(&text)
    }
}

// ---------------------------------------------------------------------------
// Shorthand HTML formatters & escapers (Telega parity + AC-P5.2)
// ---------------------------------------------------------------------------

/// Format `text` as HTML bold.
#[must_use]
pub fn bold(text: &str) -> String {
    format!("<b>{}</b>", escape_html(text))
}

/// Format `text` as HTML italic.
#[must_use]
pub fn italic(text: &str) -> String {
    format!("<i>{}</i>", escape_html(text))
}

/// Format `text` as HTML underline.
#[must_use]
pub fn underline(text: &str) -> String {
    format!("<u>{}</u>", escape_html(text))
}

/// Format `text` as HTML strikethrough.
#[must_use]
pub fn strikethrough(text: &str) -> String {
    format!("<s>{}</s>", escape_html(text))
}

/// Format `text` as HTML spoiler.
#[must_use]
pub fn spoiler(text: &str) -> String {
    format!("<tg-spoiler>{}</tg-spoiler>", escape_html(text))
}

/// Format `text` as HTML inline code.
#[must_use]
pub fn code(text: &str) -> String {
    format!("<code>{}</code>", escape_html(text))
}

/// Format `code` as an HTML preformatted block with optional `language`.
#[must_use]
pub fn pre(code: &str, language: Option<&str>) -> String {
    match language {
        Some(lang) => format!(
            "<pre><code class=\"language-{}\">{}</code></pre>",
            escape_html(lang),
            escape_html(code)
        ),
        None => format!("<pre>{}</pre>", escape_html(code)),
    }
}

/// Format an HTML hyperlink.
#[must_use]
pub fn link(text: &str, url: &str) -> String {
    format!("<a href=\"{}\">{}</a>", escape_html(url), escape_html(text))
}

/// Format an HTML `@username` mention.
#[must_use]
pub fn mention(username: &str) -> String {
    let clean = username.strip_prefix('@').unwrap_or(username);
    format!("@{}", escape_html(clean))
}

/// Escape `&`, `<`, `>`, and `"` for Telegram HTML parse mode.
#[must_use]
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Escape special characters for legacy Telegram Markdown parse mode.
#[must_use]
pub fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '_' | '*' | '[' | ']' | '(' | ')' | '`') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Escape only `\` and `` ` `` inside Markdown / `MarkdownV2` `code` and `pre` blocks (`AC-P5.2`).
#[must_use]
pub fn escape_markdown_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '`') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Escape only `\` and `)` inside the `(...)` URL slot of `MarkdownV2` links (`AC-P5.2`).
#[must_use]
pub fn escape_markdown_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for ch in url.chars() {
        if matches!(ch, '\\' | ')') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Escape all 18 Telegram `MarkdownV2` reserved characters plus backslash.
#[must_use]
pub fn escape_markdown_v2(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '_'
                | '*'
                | '['
                | ']'
                | '('
                | ')'
                | '~'
                | '`'
                | '>'
                | '#'
                | '+'
                | '-'
                | '='
                | '|'
                | '{'
                | '}'
                | '.'
                | '!'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn escape_markdown_v2_language(language: &str) -> String {
    let mut out = String::with_capacity(language.len());
    for ch in language.chars() {
        if ch == '\r' || ch == '\n' || ch.is_whitespace() {
            continue;
        }
        if matches!(ch, '\\' | '`') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn push_wrapped(out: &mut String, open: &str, text: &str, escape: fn(&str) -> String, close: &str) {
    if text.is_empty() {
        return;
    }
    out.push_str(open);
    out.push_str(&escape(text));
    out.push_str(close);
}

fn write_segment_html(segment: &Segment, out: &mut String) {
    match segment {
        Segment::Plain(text) => out.push_str(&escape_html(text)),
        Segment::Bold(text) => push_wrapped(out, "<b>", text, escape_html, "</b>"),
        Segment::Italic(text) => push_wrapped(out, "<i>", text, escape_html, "</i>"),
        Segment::Underline(text) => push_wrapped(out, "<u>", text, escape_html, "</u>"),
        Segment::Strikethrough(text) => push_wrapped(out, "<s>", text, escape_html, "</s>"),
        Segment::Spoiler(text) => {
            push_wrapped(out, "<tg-spoiler>", text, escape_html, "</tg-spoiler>");
        }
        Segment::Code(text) => push_wrapped(out, "<code>", text, escape_html, "</code>"),
        Segment::Pre { code, language } => {
            if code.is_empty() {
                return;
            }
            if let Some(lang) = language {
                out.push_str("<pre><code class=\"language-");
                out.push_str(&escape_html(lang));
                out.push_str("\">");
                out.push_str(&escape_html(code));
                out.push_str("</code></pre>");
            } else {
                out.push_str("<pre>");
                out.push_str(&escape_html(code));
                out.push_str("</pre>");
            }
        }
        Segment::Link { text, url } => {
            if text.is_empty() {
                return;
            }
            out.push_str("<a href=\"");
            out.push_str(&escape_html(url));
            out.push_str("\">");
            out.push_str(&escape_html(text));
            out.push_str("</a>");
        }
        Segment::Mention(username) => push_wrapped(out, "@", username, escape_html, ""),
        Segment::CustomEmoji { emoji, id } => {
            if emoji.is_empty() {
                return;
            }
            out.push_str("<tg-emoji emoji-id=\"");
            out.push_str(&escape_html(id));
            out.push_str("\">");
            out.push_str(&escape_html(emoji));
            out.push_str("</tg-emoji>");
        }
        Segment::Blockquote { text, expandable } => {
            let open = if *expandable {
                "<blockquote expandable>"
            } else {
                "<blockquote>"
            };
            push_wrapped(out, open, text, escape_html, "</blockquote>");
        }
    }
}

fn write_segment_markdown(segment: &Segment, out: &mut String) {
    match segment {
        Segment::Plain(text)
        | Segment::Underline(text)
        | Segment::Strikethrough(text)
        | Segment::Spoiler(text)
        | Segment::Blockquote { text, .. }
        | Segment::CustomEmoji { emoji: text, .. } => {
            push_wrapped(out, "", text, escape_markdown, "");
        }
        Segment::Bold(text) => push_wrapped(out, "*", text, escape_markdown, "*"),
        Segment::Italic(text) => push_wrapped(out, "_", text, escape_markdown, "_"),
        Segment::Code(text) => push_wrapped(out, "`", text, escape_markdown_code, "`"),
        Segment::Pre { code, .. } => {
            push_wrapped(out, "```\n", code, escape_markdown_code, "\n```");
        }
        Segment::Link { text, url } => {
            if text.is_empty() {
                return;
            }
            out.push('[');
            out.push_str(&escape_markdown(text));
            out.push_str("](");
            out.push_str(&escape_markdown_url(url));
            out.push(')');
        }
        Segment::Mention(username) => push_wrapped(out, "@", username, escape_markdown, ""),
    }
}

fn write_segment_markdown_v2(segment: &Segment, out: &mut String) {
    match segment {
        Segment::Plain(text) => out.push_str(&escape_markdown_v2(text)),
        Segment::Bold(text) => push_wrapped(out, "*", text, escape_markdown_v2, "*"),
        Segment::Italic(text) => push_wrapped(out, "_", text, escape_markdown_v2, "_"),
        Segment::Underline(text) => push_wrapped(out, "__", text, escape_markdown_v2, "__"),
        Segment::Strikethrough(text) => push_wrapped(out, "~", text, escape_markdown_v2, "~"),
        Segment::Spoiler(text) => push_wrapped(out, "||", text, escape_markdown_v2, "||"),
        Segment::Code(text) => push_wrapped(out, "`", text, escape_markdown_code, "`"),
        Segment::Pre { code, language } => {
            if code.is_empty() {
                return;
            }
            out.push_str("```");
            if let Some(lang) = language {
                out.push_str(&escape_markdown_v2_language(lang));
            }
            out.push('\n');
            out.push_str(&escape_markdown_code(code));
            out.push_str("\n```");
        }
        Segment::Link { text, url } => {
            if text.is_empty() {
                return;
            }
            out.push('[');
            out.push_str(&escape_markdown_v2(text));
            out.push_str("](");
            out.push_str(&escape_markdown_url(url));
            out.push(')');
        }
        Segment::Mention(username) => push_wrapped(out, "@", username, escape_markdown_v2, ""),
        Segment::CustomEmoji { emoji, id } => {
            if emoji.is_empty() {
                return;
            }
            out.push_str("![");
            out.push_str(&escape_markdown_v2(emoji));
            out.push_str("](tg://emoji?id=");
            out.push_str(&escape_markdown_url(id));
            out.push(')');
        }
        Segment::Blockquote { text, expandable } => {
            if text.is_empty() {
                return;
            }
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            if *expandable {
                out.push_str("**");
            }
            for (idx, line) in text.split('\n').enumerate() {
                if idx > 0 {
                    out.push('\n');
                }
                out.push('>');
                out.push_str(&escape_markdown_v2(line));
            }
            if *expandable {
                out.push_str("||");
            }
        }
    }
}

fn make_entity(kind: &str, offset_u16: usize, length_u16: usize) -> MessageEntity {
    MessageEntity::new(
        kind.to_string(),
        i64::try_from(offset_u16).unwrap_or(i64::MAX),
        i64::try_from(length_u16).unwrap_or(i64::MAX),
    )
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
            Segment::Bold(text) => push_simple_entity("bold", text, offset_u16, plain, entities),
            Segment::Italic(text) => {
                push_simple_entity("italic", text, offset_u16, plain, entities);
            }
            Segment::Underline(text) => {
                push_simple_entity("underline", text, offset_u16, plain, entities);
            }
            Segment::Strikethrough(text) => {
                push_simple_entity("strikethrough", text, offset_u16, plain, entities);
            }
            Segment::Spoiler(text) => {
                push_simple_entity("spoiler", text, offset_u16, plain, entities);
            }
            Segment::Code(text) => push_simple_entity("code", text, offset_u16, plain, entities),
            Segment::Pre { code, language } => {
                let len = utf16_len(code);
                if len > 0 {
                    let mut ent = make_entity("pre", *offset_u16, len);
                    if let Some(lang) = language {
                        ent = ent.language(lang.clone());
                    }
                    entities.push(ent);
                }
                plain.push_str(code);
                *offset_u16 = offset_u16.saturating_add(len);
            }
            Segment::Link { text, url } => {
                let len = utf16_len(text);
                if len > 0 {
                    entities.push(make_entity("text_link", *offset_u16, len).url(url.clone()));
                }
                plain.push_str(text);
                *offset_u16 = offset_u16.saturating_add(len);
            }
            Segment::Mention(username) => {
                if username.is_empty() {
                    continue;
                }
                let full = format!("@{username}");
                let len = utf16_len(&full);
                entities.push(make_entity("mention", *offset_u16, len));
                plain.push_str(&full);
                *offset_u16 = offset_u16.saturating_add(len);
            }
            Segment::CustomEmoji { emoji, id } => {
                let len = utf16_len(emoji);
                if len > 0 {
                    entities.push(
                        make_entity("custom_emoji", *offset_u16, len).custom_emoji_id(id.clone()),
                    );
                }
                plain.push_str(emoji);
                *offset_u16 = offset_u16.saturating_add(len);
            }
            Segment::Blockquote { text, expandable } => {
                let kind = if *expandable {
                    "expandable_blockquote"
                } else {
                    "blockquote"
                };
                push_simple_entity(kind, text, offset_u16, plain, entities);
            }
        }
    }
}

fn push_simple_entity(
    kind: &str,
    text: &str,
    offset_u16: &mut usize,
    plain: &mut String,
    entities: &mut Vec<MessageEntity>,
) {
    let len = utf16_len(text);
    if len > 0 {
        entities.push(make_entity(kind, *offset_u16, len));
    }
    plain.push_str(text);
    *offset_u16 = offset_u16.saturating_add(len);
}

// ---------------------------------------------------------------------------
// UTF-16 measurement and lossless chunk splitting (`AC-P5.3`)
// ---------------------------------------------------------------------------

/// Measure `text` length in Telegram UTF-16 code units (`🌊` = 2).
#[must_use]
pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// Split `text` losslessly into chunks of at most `max_units` UTF-16 code units (`AC-P5.3`).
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
        let split_byte = find_utf16_split_byte(rest, max_units)?;
        let (head, tail) = rest.split_at(split_byte);
        chunks.push(head.to_string());
        rest = tail;
    }
    Ok(chunks)
}

/// Split plain `text` with UTF-16 [`MessageEntity`] annotations into chunks of at most
/// `max_units` UTF-16 code units, recalculating entity offsets and lengths for every chunk
/// (`AC-P5.3`).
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
    let chunks = split_text_utf16(text, max_units)?;
    let mut out = Vec::with_capacity(chunks.len());
    let mut chunk_start_u16 = 0_usize;

    for chunk in chunks {
        let chunk_len_u16 = utf16_len(&chunk);
        let chunk_end_u16 = chunk_start_u16.saturating_add(chunk_len_u16);
        let mut chunk_entities = Vec::new();

        for entity in entities {
            let Ok(ent_start) = usize::try_from(entity.offset) else {
                continue;
            };
            let Ok(ent_len) = usize::try_from(entity.length) else {
                continue;
            };
            let ent_end = ent_start.saturating_add(ent_len);
            let overlap_start = ent_start.max(chunk_start_u16);
            let overlap_end = ent_end.min(chunk_end_u16);
            if overlap_end > overlap_start {
                let mut adjusted = entity.clone();
                adjusted.offset =
                    i64::try_from(overlap_start - chunk_start_u16).unwrap_or(i64::MAX);
                adjusted.length = i64::try_from(overlap_end - overlap_start).unwrap_or(i64::MAX);
                chunk_entities.push(adjusted);
            }
        }

        out.push((chunk, chunk_entities));
        chunk_start_u16 = chunk_end_u16;
    }

    Ok(out)
}

fn find_utf16_split_byte(text: &str, max_units: usize) -> Result<usize, SplitError> {
    if max_units == 0 {
        return Err(SplitError::LimitTooSmall { max_units });
    }
    let mut units = 0_usize;
    let mut last_fit_end = 0_usize;
    let mut last_newline_end: Option<usize> = None;
    let mut last_whitespace_end: Option<usize> = None;

    for (idx, ch) in text.char_indices() {
        let ch_units = ch.len_utf16();
        if units.saturating_add(ch_units) > max_units {
            break;
        }
        units = units.saturating_add(ch_units);
        let end = idx + ch.len_utf8();
        last_fit_end = end;
        if ch == '\n' {
            last_newline_end = Some(end);
        }
        if ch.is_whitespace() {
            last_whitespace_end = Some(end);
        }
    }

    if last_fit_end == 0 {
        return Err(SplitError::LimitTooSmall { max_units });
    }
    if last_fit_end == text.len() {
        return Ok(last_fit_end);
    }
    Ok(last_newline_end
        .or(last_whitespace_end)
        .unwrap_or(last_fit_end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn rich_text_renders_all_modes_and_escapes_distinctly() {
        let doc = RichText::new()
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
            .bold(""); // empty span emits no entity

        let html = doc.to_html();
        assert!(html.contains("<b>Done</b>"));
        assert!(html.contains("&lt;x&amp;y&gt;"));
        assert!(html.contains("<pre><code class=\"language-rust\">"));
        assert!(html.contains("<blockquote>quoted &gt; line</blockquote>"));

        let md2 = doc.to_markdown_v2();
        // Code escapes only ` and \, NOT _!
        assert!(md2.contains(r"`a\`b\\c_d`"));
        // URL escapes ) and \, NOT - or . or =!
        assert!(md2.contains(r"[Open](https://example.com/a(b\)?x=1-2)"));

        let (plain, entities) = doc.to_entities();
        assert_eq!(utf16_len("🌊"), 2);
        // Empty bold span produced zero entities.
        assert!(entities.iter().all(|e| e.length > 0));
        // `Done` is offset 0 len 4; ` 🌊 <x&y> ` is 1 + 2 + 1 + 5 + 1 = 10 -> `it` starts at 14!
        let it_entity = entities
            .iter()
            .find(|e| e.kind == "italic")
            .expect("italic");
        assert_eq!(it_entity.offset, 14);
        assert_eq!(it_entity.length, 2);
        assert!(plain.contains("🌊 <x&y>"));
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

        // Emoji (2 UTF-16 code units) sitting right on the 4095..4097 boundary must NOT split!
        let boundary = format!("{}🌊tail", "x".repeat(4095));
        let chunks = split_text_utf16(&boundary, TELEGRAM_MAX_TEXT_UTF16).expect("emoji split");
        assert_eq!(chunks.len(), 2);
        assert_eq!(utf16_len(&chunks[0]), 4095);
        assert!(chunks[1].starts_with('🌊'));
        assert_eq!(chunks.concat(), boundary);

        // Formatted chunk split recalculates entity offsets cleanly across chunks.
        let doc = RichText::new().bold(format!("{}🌊{}", "a".repeat(4094), "b".repeat(10)));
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
        // Pre language injection cannot break out of MarkdownV2 code fence.
        let pre_inject = RichText::new().pre("let x = 1;", Some("rust\r\n```*evil*\\`"));
        let md2_pre = pre_inject.to_markdown_v2();
        assert_eq!(md2_pre, "```rust\\`\\`\\`*evil*\\\\\\`\nlet x = 1;\n```");

        // CustomEmoji escapes id in MarkdownV2 URL slot and emoji in legacy Markdown.
        let emoji_doc = RichText::new().custom_emoji("*_emoji_", "123)injected\\x");
        assert_eq!(
            emoji_doc.to_markdown_v2(),
            r"![\*\_emoji\_](tg://emoji?id=123\)injected\\x)"
        );
        assert_eq!(emoji_doc.to_markdown(), r"\*\_emoji\_");

        // Mid-line blockquote inserts leading newline; start-of-text and post-newline do not.
        let mid_quote = RichText::new().text("Intro:").blockquote("quoted");
        assert_eq!(mid_quote.to_markdown_v2(), "Intro:\n>quoted");
        let mid_exp = RichText::new().text("Intro:").expandable_blockquote("a\nb");
        assert_eq!(mid_exp.to_markdown_v2(), "Intro:\n**>a\n>b||");
        let start_quote = RichText::new().blockquote("top");
        assert_eq!(start_quote.to_markdown_v2(), ">top");

        // Empty spans never emit empty markup tags or stray `@` mentions.
        let empties = RichText::new()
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

        // `push` flattens segments directly.
        let combined = RichText::new()
            .bold("Hi ")
            .push(RichText::new().italic("there"));
        assert_eq!(combined.to_html(), "<b>Hi </b><i>there</i>");
    }

    #[test]
    fn utf16_splitting_prefers_newline_then_whitespace_then_boundary() {
        // Newline near the start still takes precedence over hard boundary.
        let header = format!("Header\n{}", "x".repeat(4096));
        let chunks = split_text_utf16(&header, TELEGRAM_MAX_TEXT_UTF16).expect("header split");
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0], "Header\n");
        assert_eq!(chunks[1], "x".repeat(4096));
        assert_eq!(chunks.concat(), header);

        // Newline at 1000 wins over later space at 3000.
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

        // Limit too small for zero or surrogate pair returns SplitError::LimitTooSmall.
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
