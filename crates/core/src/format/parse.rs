//! Telegram HTML and `MarkdownV2` parsers into [`StyledText`], plus entity-span reconstruction.

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::mem;

use relega_telegram_types::model::{MessageEntity, User};
use thiserror::Error;

use super::{Segment, StyledText, is_date_time_format, utf16_len};

/// Errors returned while parsing Telegram HTML into [`StyledText`].
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum HtmlParseError {
    /// An opening `<` had no matching `>`.
    #[error("unclosed HTML tag starting at byte {offset}")]
    UnclosedTag {
        /// Byte offset of `<`.
        offset: usize,
    },
    /// A closing tag did not match the currently open tag.
    #[error("mismatched closing tag `</{found}>` at byte {offset}")]
    MismatchedClosingTag {
        /// Tag name encountered in the closing tag.
        found: String,
        /// Byte offset of `</`.
        offset: usize,
    },
    /// One or more opened HTML tags were never closed.
    #[error("unclosed HTML element `<{tag}>`")]
    UnclosedElement {
        /// Tag name that remained open at end of input.
        tag: String,
    },
    /// An attribute value was missing or malformed.
    #[error("invalid attribute `{attribute}` on `<{tag}>` at byte {offset}")]
    InvalidAttribute {
        /// Element name.
        tag: String,
        /// Attribute name.
        attribute: &'static str,
        /// Byte offset of the tag.
        offset: usize,
    },
    /// An unsupported Telegram HTML tag was encountered.
    #[error("unsupported Telegram HTML tag `<{tag}>` at byte {offset}")]
    UnsupportedTag {
        /// Encountered tag name.
        tag: String,
        /// Byte offset of `<`.
        offset: usize,
    },
}

/// Errors returned while parsing Telegram `MarkdownV2` into [`StyledText`].
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum MarkdownParseError {
    /// A formatting delimiter was opened without a matching closing delimiter.
    #[error("unclosed MarkdownV2 delimiter `{delimiter}` starting at byte {offset}")]
    UnclosedDelimiter {
        /// Delimiter string (`*`, `_`, `__`, `~`, `||`, `` ` ``, ```` ``` ````, `[`).
        delimiter: &'static str,
        /// Byte offset where the delimiter opened.
        offset: usize,
    },
    /// A link or media expression had malformed target syntax.
    #[error("invalid MarkdownV2 link target at byte {offset}")]
    InvalidLink {
        /// Byte offset where the link started.
        offset: usize,
    },
    /// A trailing backslash appeared at the end of input.
    #[error("dangling escape backslash at byte {offset}")]
    DanglingEscape {
        /// Byte offset of `\`.
        offset: usize,
    },
}

// ---------------------------------------------------------------------------
// Entity-span reconstruction (`MessageEntity` -> nested `StyledText`)
// ---------------------------------------------------------------------------

/// Reconstruct a nested [`StyledText`] tree from plain text and UTF-16 [`MessageEntity`] spans.
#[must_use]
pub(super) fn from_entities_tree(text: &str, entities: &[MessageEntity]) -> StyledText {
    if text.is_empty() {
        return StyledText::new();
    }
    if entities.is_empty() {
        return StyledText::plain(text);
    }

    // Map UTF-16 code-unit positions to UTF-8 byte indices.
    let total_u16 = utf16_len(text);
    let mut u16_to_byte: Vec<Option<usize>> = vec![None; total_u16 + 1];
    let mut u16_pos = 0_usize;
    for (byte_idx, ch) in text.char_indices() {
        u16_to_byte[u16_pos] = Some(byte_idx);
        u16_pos += ch.len_utf16();
    }
    u16_to_byte[total_u16] = Some(text.len());

    let mut valid: Vec<(usize, usize, usize, &MessageEntity)> = Vec::new();
    for (order, ent) in entities.iter().enumerate() {
        let Ok(start_u16) = usize::try_from(ent.offset) else {
            continue;
        };
        let Ok(len_u16) = usize::try_from(ent.length) else {
            continue;
        };
        let end_u16 = start_u16.saturating_add(len_u16);
        if len_u16 == 0 || end_u16 > total_u16 {
            continue;
        }
        let (Some(start_b), Some(end_b)) = (u16_to_byte[start_u16], u16_to_byte[end_u16]) else {
            continue;
        };
        if start_b < end_b && is_reconstructable_entity(&ent.kind) {
            valid.push((start_b, end_b, order, ent));
        }
    }

    // Outer spans first: ascending start, descending end, original order.
    valid.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    let mut idx = 0_usize;
    let segments = build_entity_range(text, &valid, &mut idx, 0, text.len());
    StyledText::from_segments(segments)
}

fn is_reconstructable_entity(kind: &str) -> bool {
    matches!(
        kind,
        "bold"
            | "italic"
            | "underline"
            | "strikethrough"
            | "spoiler"
            | "code"
            | "pre"
            | "text_link"
            | "text_mention"
            | "mention"
            | "custom_emoji"
            | "date_time"
            | "blockquote"
            | "expandable_blockquote"
    )
}

fn build_entity_range(
    text: &str,
    entities: &[(usize, usize, usize, &MessageEntity)],
    cursor: &mut usize,
    range_start: usize,
    range_end: usize,
) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut pos = range_start;

    while *cursor < entities.len() {
        let (start, end, _, ent) = entities[*cursor];
        if start >= range_end {
            break;
        }
        if start < pos || end > range_end {
            // Skip overlapping malformed span that crosses parent boundary.
            *cursor += 1;
            continue;
        }
        if start > pos {
            out.push(Segment::Plain(text[pos..start].to_owned()));
        }
        *cursor += 1;
        let seg = match ent.kind.as_str() {
            "code" => {
                skip_nested(entities, cursor, end);
                Segment::Code(text[start..end].to_owned())
            }
            "pre" => {
                skip_nested(entities, cursor, end);
                Segment::Pre {
                    code: text[start..end].to_owned(),
                    language: ent.language.clone(),
                }
            }
            "mention" => {
                skip_nested(entities, cursor, end);
                let raw = &text[start..end];
                let clean = raw.strip_prefix('@').unwrap_or(raw);
                if clean.is_empty() {
                    Segment::Plain(raw.to_owned())
                } else {
                    Segment::Mention(clean.to_owned())
                }
            }
            "custom_emoji" => {
                skip_nested(entities, cursor, end);
                if let Some(id) = ent.custom_emoji_id.as_ref() {
                    Segment::CustomEmoji {
                        emoji: text[start..end].to_owned(),
                        id: id.clone(),
                    }
                } else {
                    Segment::Plain(text[start..end].to_owned())
                }
            }
            "date_time" => {
                skip_nested(entities, cursor, end);
                if let Some(unix_time) = ent.unix_time {
                    Segment::DateTime {
                        text: text[start..end].to_owned(),
                        unix_time,
                        format: ent.date_time_format.clone(),
                    }
                } else {
                    Segment::Plain(text[start..end].to_owned())
                }
            }
            other => {
                let children = build_entity_range(text, entities, cursor, start, end);
                wrap_container_entity(other, ent, children)
            }
        };
        out.push(seg);
        pos = end;
    }

    if pos < range_end {
        out.push(Segment::Plain(text[pos..range_end].to_owned()));
    }
    out
}

fn skip_nested(entities: &[(usize, usize, usize, &MessageEntity)], cursor: &mut usize, end: usize) {
    while *cursor < entities.len() && entities[*cursor].0 < end {
        *cursor += 1;
    }
}

fn wrap_container_entity(kind: &str, ent: &MessageEntity, children: Vec<Segment>) -> Segment {
    match kind {
        "bold" => Segment::Bold(children),
        "italic" => Segment::Italic(children),
        "underline" => Segment::Underline(children),
        "strikethrough" => Segment::Strikethrough(children),
        "spoiler" => Segment::Spoiler(children),
        "text_link" => {
            if let Some(url) = ent.url.as_ref() {
                Segment::Link {
                    children,
                    url: url.clone(),
                }
            } else {
                Segment::Plain(flatten_plain(&children))
            }
        }
        "text_mention" => {
            if let Some(user) = ent.user.as_ref() {
                Segment::TextMention {
                    children,
                    user: (**user).clone(),
                }
            } else {
                Segment::Plain(flatten_plain(&children))
            }
        }
        "blockquote" => Segment::Blockquote {
            children,
            expandable: false,
        },
        "expandable_blockquote" => Segment::Blockquote {
            children,
            expandable: true,
        },
        _ => Segment::Plain(flatten_plain(&children)),
    }
}

fn flatten_plain(segments: &[Segment]) -> String {
    let mut out = String::new();
    for seg in segments {
        seg.push_plain_into(&mut out);
    }
    out
}

// ---------------------------------------------------------------------------
// Telegram HTML parser
// ---------------------------------------------------------------------------

enum HtmlFrame {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Spoiler,
    Code,
    Pre {
        language: Option<String>,
    },
    Link {
        url: String,
    },
    TextMention {
        user_id: i64,
    },
    CustomEmoji {
        id: String,
    },
    DateTime {
        unix_time: i64,
        format: Option<String>,
    },
    Blockquote {
        expandable: bool,
    },
}

struct OpenTag {
    raw_name: String,
    frame: HtmlFrame,
    children: Vec<Segment>,
}

/// Parse Telegram HTML markup into a nested [`StyledText`] tree.
///
/// Supports `<b>`/`<strong>`, `<i>`/`<em>`, `<u>`/`<ins>`, `<s>`/`<strike>`/`<del>`,
/// `<tg-spoiler>`, `<span class="tg-spoiler">`, `<code>`, `<pre>`,
/// `<pre><code class="language-...">`, `<a href="...">` (including `tg://user?id=...`),
/// `<tg-emoji emoji-id="...">`, `<tg-time unix="..." format="...">`, `<blockquote>`,
/// and `<blockquote expandable>`.
///
/// # Errors
/// Returns [`HtmlParseError`] if tags are malformed, mismatched, unclosed, or unsupported.
pub fn parse_html(input: &str) -> Result<StyledText, HtmlParseError> {
    let bytes = input.as_bytes();
    let mut stack: Vec<OpenTag> = Vec::new();
    let mut root: Vec<Segment> = Vec::new();
    let mut i = 0_usize;
    let mut text_start = 0_usize;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if i > text_start {
            let decoded = decode_html_entities(&input[text_start..i]);
            push_html_text(&mut stack, &mut root, decoded);
        }

        let tag_start = i;
        let Some(close_rel) = find_tag_close(&input[tag_start + 1..]) else {
            return Err(HtmlParseError::UnclosedTag { offset: tag_start });
        };
        let tag_end = tag_start + 1 + close_rel;
        let inner = input[tag_start + 1..tag_end].trim();

        if let Some(closing_raw) = inner.strip_prefix('/') {
            let closing_name = closing_raw.trim().to_ascii_lowercase();
            let Some(top) = stack.pop() else {
                return Err(HtmlParseError::MismatchedClosingTag {
                    found: closing_name,
                    offset: tag_start,
                });
            };
            if top.raw_name != closing_name {
                return Err(HtmlParseError::MismatchedClosingTag {
                    found: closing_name,
                    offset: tag_start,
                });
            }
            let seg = close_html_frame(top, &mut stack);
            if let Some(seg) = seg {
                push_html_segment(&mut stack, &mut root, seg);
            }
        } else {
            let (tag_name, attrs) = parse_opening_tag(inner);
            if tag_name == "br" {
                push_html_text(&mut stack, &mut root, String::from("\n"));
            } else {
                let open = build_open_tag(&tag_name, &attrs, tag_start, stack.last())?;
                stack.push(open);
            }
        }

        i = tag_end + 1;
        text_start = i;
    }

    if text_start < input.len() {
        let decoded = decode_html_entities(&input[text_start..]);
        push_html_text(&mut stack, &mut root, decoded);
    }

    if let Some(unclosed) = stack.pop() {
        return Err(HtmlParseError::UnclosedElement {
            tag: unclosed.raw_name,
        });
    }

    Ok(StyledText::from_segments(root))
}

fn find_tag_close(rest: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (idx, b) in rest.bytes().enumerate() {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(idx);
        }
    }
    None
}

fn parse_opening_tag(inner: &str) -> (String, Vec<(String, Option<String>)>) {
    let trimmed = inner.trim_end_matches('/').trim();
    let bytes = trimmed.as_bytes();
    let mut i = 0_usize;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let name = trimmed[..i].to_ascii_lowercase();
    let mut attrs = Vec::new();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let key_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let key = trimmed[key_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let val_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let val = decode_html_entities(&trimmed[val_start..i]);
                if i < bytes.len() {
                    i += 1;
                }
                attrs.push((key, Some(val)));
            } else {
                let val_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let val = decode_html_entities(&trimmed[val_start..i]);
                attrs.push((key, Some(val)));
            }
        } else if !key.is_empty() {
            attrs.push((key, None));
        }
    }
    (name, attrs)
}

fn find_attr<'a>(attrs: &'a [(String, Option<String>)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == name)
        .and_then(|(_, v)| v.as_deref())
}

fn has_attr(attrs: &[(String, Option<String>)], name: &str) -> bool {
    attrs.iter().any(|(k, _)| k == name)
}

fn parse_a_frame(
    tag_name: &str,
    attrs: &[(String, Option<String>)],
    offset: usize,
) -> Result<HtmlFrame, HtmlParseError> {
    let Some(href) = find_attr(attrs, "href").filter(|u| !u.is_empty()) else {
        return Err(HtmlParseError::InvalidAttribute {
            tag: tag_name.to_owned(),
            attribute: "href",
            offset,
        });
    };
    if let Some(id_str) = href.strip_prefix("tg://user?id=") {
        if let Ok(user_id) = id_str.parse::<i64>() {
            Ok(HtmlFrame::TextMention { user_id })
        } else {
            Err(HtmlParseError::InvalidAttribute {
                tag: tag_name.to_owned(),
                attribute: "href",
                offset,
            })
        }
    } else {
        Ok(HtmlFrame::Link {
            url: href.to_owned(),
        })
    }
}

fn parse_tg_time_frame(
    tag_name: &str,
    attrs: &[(String, Option<String>)],
    offset: usize,
) -> Result<HtmlFrame, HtmlParseError> {
    let Some(unix_time) = find_attr(attrs, "unix").and_then(|v| v.parse::<i64>().ok()) else {
        return Err(HtmlParseError::InvalidAttribute {
            tag: tag_name.to_owned(),
            attribute: "unix",
            offset,
        });
    };
    let format = match find_attr(attrs, "format") {
        Some(fmt_str) if !fmt_str.is_empty() => {
            if !is_date_time_format(fmt_str) {
                return Err(HtmlParseError::InvalidAttribute {
                    tag: tag_name.to_owned(),
                    attribute: "format",
                    offset,
                });
            }
            Some(fmt_str.to_owned())
        }
        _ => None,
    };
    Ok(HtmlFrame::DateTime { unix_time, format })
}

fn build_open_tag(
    tag_name: &str,
    attrs: &[(String, Option<String>)],
    offset: usize,
    parent: Option<&OpenTag>,
) -> Result<OpenTag, HtmlParseError> {
    let frame = match tag_name {
        "b" | "strong" => HtmlFrame::Bold,
        "i" | "em" => HtmlFrame::Italic,
        "u" | "ins" => HtmlFrame::Underline,
        "s" | "strike" | "del" => HtmlFrame::Strikethrough,
        "tg-spoiler" => HtmlFrame::Spoiler,
        "span" => {
            if find_attr(attrs, "class") == Some("tg-spoiler") {
                HtmlFrame::Spoiler
            } else {
                return Err(HtmlParseError::InvalidAttribute {
                    tag: tag_name.to_owned(),
                    attribute: "class",
                    offset,
                });
            }
        }
        "code" => {
            if let Some(OpenTag {
                frame: HtmlFrame::Pre { .. },
                ..
            }) = parent
            {
                let lang = find_attr(attrs, "class")
                    .and_then(|c| c.strip_prefix("language-"))
                    .filter(|l| !l.is_empty())
                    .map(ToOwned::to_owned);
                HtmlFrame::Pre { language: lang }
            } else {
                HtmlFrame::Code
            }
        }
        "pre" => HtmlFrame::Pre {
            language: find_attr(attrs, "language")
                .filter(|l| !l.is_empty())
                .map(ToOwned::to_owned),
        },
        "a" => parse_a_frame(tag_name, attrs, offset)?,
        "tg-emoji" => {
            let Some(id) = find_attr(attrs, "emoji-id").filter(|id| !id.is_empty()) else {
                return Err(HtmlParseError::InvalidAttribute {
                    tag: tag_name.to_owned(),
                    attribute: "emoji-id",
                    offset,
                });
            };
            HtmlFrame::CustomEmoji { id: id.to_owned() }
        }
        "tg-time" => parse_tg_time_frame(tag_name, attrs, offset)?,
        "blockquote" => HtmlFrame::Blockquote {
            expandable: has_attr(attrs, "expandable"),
        },
        _ => {
            return Err(HtmlParseError::UnsupportedTag {
                tag: tag_name.to_owned(),
                offset,
            });
        }
    };
    Ok(OpenTag {
        raw_name: tag_name.to_owned(),
        frame,
        children: Vec::new(),
    })
}

fn close_html_frame(tag: OpenTag, stack: &mut [OpenTag]) -> Option<Segment> {
    // Handle `<pre><code class="language-rust">...</code></pre>` cleanly by propagating
    // the language up to the enclosing `<pre>` and emitting raw text into `<pre>`.
    if tag.raw_name == "code"
        && let HtmlFrame::Pre { ref language } = tag.frame
        && let Some(OpenTag {
            frame: HtmlFrame::Pre {
                language: parent_lang,
            },
            children: parent_children,
            ..
        }) = stack.last_mut()
    {
        if language.is_some() {
            parent_lang.clone_from(language);
        }
        parent_children.extend(tag.children);
        return None;
    }

    let seg = match tag.frame {
        HtmlFrame::Bold => Segment::Bold(tag.children),
        HtmlFrame::Italic => Segment::Italic(tag.children),
        HtmlFrame::Underline => Segment::Underline(tag.children),
        HtmlFrame::Strikethrough => Segment::Strikethrough(tag.children),
        HtmlFrame::Spoiler => Segment::Spoiler(tag.children),
        HtmlFrame::Code => Segment::Code(flatten_plain(&tag.children)),
        HtmlFrame::Pre { language } => Segment::Pre {
            code: flatten_plain(&tag.children),
            language,
        },
        HtmlFrame::Link { url } => Segment::Link {
            children: tag.children,
            url,
        },
        HtmlFrame::TextMention { user_id } => {
            let label = flatten_plain(&tag.children);
            Segment::TextMention {
                children: tag.children,
                user: User::new(user_id, false, label),
            }
        }
        HtmlFrame::CustomEmoji { id } => Segment::CustomEmoji {
            emoji: flatten_plain(&tag.children),
            id,
        },
        HtmlFrame::DateTime { unix_time, format } => Segment::DateTime {
            text: flatten_plain(&tag.children),
            unix_time,
            format,
        },
        HtmlFrame::Blockquote { expandable } => Segment::Blockquote {
            children: tag.children,
            expandable,
        },
    };
    Some(seg)
}

fn push_html_text(stack: &mut [OpenTag], root: &mut Vec<Segment>, text: String) {
    if text.is_empty() {
        return;
    }
    push_html_segment(stack, root, Segment::Plain(text));
}

fn push_html_segment(stack: &mut [OpenTag], root: &mut Vec<Segment>, segment: Segment) {
    if let Some(top) = stack.last_mut() {
        top.children.push(segment);
    } else {
        root.push(segment);
    }
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let entity = &after[..semi];
            if let Some(decoded) = decode_single_html_entity(entity) {
                out.push(decoded);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn decode_single_html_entity(entity: &str) -> Option<char> {
    match entity {
        "lt" => Some('<'),
        "gt" => Some('>'),
        "amp" => Some('&'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let num = entity.strip_prefix('#')?;
            let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                num.parse::<u32>().ok()?
            };
            char::from_u32(code)
        }
    }
}

// ---------------------------------------------------------------------------
// Telegram MarkdownV2 parser
// ---------------------------------------------------------------------------

/// Parse Telegram `MarkdownV2` markup into a nested [`StyledText`] tree.
///
/// Supports `*bold*`, `_italic_`, `__underline__`, `~strikethrough~`, `||spoiler||`,
/// `` `code` ``, ```` ```lang\ncode``` ````, `[text](url)`, `[text](tg://user?id=...)`,
/// `![emoji](tg://emoji?id=...)`, `![text](tg://time?unix=...&format=...)`,
/// `>blockquote`, and `**>expandable||`.
///
/// # Errors
/// Returns [`MarkdownParseError`] if delimiters, escapes, or link targets are malformed.
pub fn parse_markdown_v2(input: &str) -> Result<StyledText, MarkdownParseError> {
    let (segments, _) = parse_md2_until(input, 0, None, true)?;
    Ok(StyledText::from_segments(segments))
}

#[allow(clippy::too_many_lines)]
fn parse_md2_until(
    input: &str,
    mut pos: usize,
    stop: Option<&'static str>,
    at_line_start_init: bool,
) -> Result<(Vec<Segment>, usize), MarkdownParseError> {
    let bytes = input.as_bytes();
    let mut out: Vec<Segment> = Vec::new();
    let mut plain = String::new();
    let mut at_line_start = at_line_start_init;

    while pos < bytes.len() {
        if let Some(delim) = stop
            && input[pos..].starts_with(delim)
            && !(delim == "_" && input[pos..].starts_with("__"))
        {
            flush_plain(&mut plain, &mut out);
            return Ok((out, pos + delim.len()));
        }

        // Expandable blockquote `**>...||` or regular blockquote `>...` at start of line.
        if at_line_start && stop.is_none() {
            if input[pos..].starts_with("**>") {
                flush_plain(&mut plain, &mut out);
                let (seg, next_pos) = parse_md2_blockquote(input, pos + 2, true)?;
                out.push(seg);
                pos = next_pos;
                at_line_start = pos == 0 || bytes.get(pos.saturating_sub(1)) == Some(&b'\n');
                continue;
            }
            if bytes[pos] == b'>' {
                flush_plain(&mut plain, &mut out);
                let (seg, next_pos) = parse_md2_blockquote(input, pos, false)?;
                out.push(seg);
                pos = next_pos;
                at_line_start = pos == 0 || bytes.get(pos.saturating_sub(1)) == Some(&b'\n');
                continue;
            }
        }

        // Backslash escape.
        if bytes[pos] == b'\\' {
            let Some(ch) = input[pos + 1..].chars().next() else {
                return Err(MarkdownParseError::DanglingEscape { offset: pos });
            };
            plain.push(ch);
            at_line_start = ch == '\n';
            pos += 1 + ch.len_utf8();
            continue;
        }

        // Fenced preformatted block ```` ```lang\ncode``` ````.
        if input[pos..].starts_with("```") {
            flush_plain(&mut plain, &mut out);
            let (seg, next_pos) = parse_md2_pre(input, pos)?;
            out.push(seg);
            pos = next_pos;
            at_line_start = false;
            continue;
        }

        // Inline code `` `code` ``.
        if bytes[pos] == b'`' {
            flush_plain(&mut plain, &mut out);
            let (code, next_pos) = parse_md2_inline_code(input, pos)?;
            out.push(Segment::Code(code));
            pos = next_pos;
            at_line_start = false;
            continue;
        }

        // Custom emoji or date-time media link `![text](tg://...)`.
        if input[pos..].starts_with("![") {
            flush_plain(&mut plain, &mut out);
            let (seg, next_pos) = parse_md2_media_link(input, pos)?;
            out.push(seg);
            pos = next_pos;
            at_line_start = false;
            continue;
        }

        // Link or user text mention `[label](url)`.
        if bytes[pos] == b'[' {
            flush_plain(&mut plain, &mut out);
            let (seg, next_pos) = parse_md2_link(input, pos)?;
            out.push(seg);
            pos = next_pos;
            at_line_start = false;
            continue;
        }

        // Inline nested formatting delimiters.
        if input[pos..].starts_with("__") {
            flush_plain(&mut plain, &mut out);
            let (children, next_pos) = parse_md2_until(input, pos + 2, Some("__"), false)?;
            out.push(Segment::Underline(children));
            pos = next_pos;
            at_line_start = false;
            continue;
        }
        if input[pos..].starts_with("||") {
            flush_plain(&mut plain, &mut out);
            let (children, next_pos) = parse_md2_until(input, pos + 2, Some("||"), false)?;
            out.push(Segment::Spoiler(children));
            pos = next_pos;
            at_line_start = false;
            continue;
        }
        if bytes[pos] == b'*' {
            flush_plain(&mut plain, &mut out);
            let (children, next_pos) = parse_md2_until(input, pos + 1, Some("*"), false)?;
            out.push(Segment::Bold(children));
            pos = next_pos;
            at_line_start = false;
            continue;
        }
        if bytes[pos] == b'_' {
            flush_plain(&mut plain, &mut out);
            let (children, next_pos) = parse_md2_until(input, pos + 1, Some("_"), false)?;
            out.push(Segment::Italic(children));
            pos = next_pos;
            at_line_start = false;
            continue;
        }
        if bytes[pos] == b'~' {
            flush_plain(&mut plain, &mut out);
            let (children, next_pos) = parse_md2_until(input, pos + 1, Some("~"), false)?;
            out.push(Segment::Strikethrough(children));
            pos = next_pos;
            at_line_start = false;
            continue;
        }

        let Some(ch) = input[pos..].chars().next() else {
            break;
        };
        plain.push(ch);
        at_line_start = ch == '\n';
        pos += ch.len_utf8();
    }

    if let Some(delim) = stop {
        return Err(MarkdownParseError::UnclosedDelimiter {
            delimiter: delim,
            offset: pos,
        });
    }

    flush_plain(&mut plain, &mut out);
    Ok((out, pos))
}

fn flush_plain(plain: &mut String, out: &mut Vec<Segment>) {
    if !plain.is_empty() {
        out.push(Segment::Plain(mem::take(plain)));
    }
}

fn parse_md2_inline_code(input: &str, start: usize) -> Result<(String, usize), MarkdownParseError> {
    let bytes = input.as_bytes();
    let mut pos = start + 1;
    let mut code = String::new();
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            let Some(ch) = input[pos + 1..].chars().next() else {
                return Err(MarkdownParseError::DanglingEscape { offset: pos });
            };
            code.push(ch);
            pos += 1 + ch.len_utf8();
            continue;
        }
        if bytes[pos] == b'`' {
            return Ok((code, pos + 1));
        }
        let Some(ch) = input[pos..].chars().next() else {
            break;
        };
        code.push(ch);
        pos += ch.len_utf8();
    }
    Err(MarkdownParseError::UnclosedDelimiter {
        delimiter: "`",
        offset: start,
    })
}

fn parse_md2_pre(input: &str, start: usize) -> Result<(Segment, usize), MarkdownParseError> {
    let mut pos = start + 3;
    let lang_start = pos;
    while pos < input.len() && input.as_bytes()[pos] != b'\n' && !input[pos..].starts_with("```") {
        pos += 1;
    }
    let raw_lang = input[lang_start..pos].trim();
    let language = if raw_lang.is_empty() {
        None
    } else {
        Some(unescape_code(raw_lang))
    };
    if pos < input.len() && input.as_bytes()[pos] == b'\n' {
        pos += 1;
    }
    let bytes = input.as_bytes();
    let mut code = String::new();
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            let Some(ch) = input[pos + 1..].chars().next() else {
                return Err(MarkdownParseError::DanglingEscape { offset: pos });
            };
            code.push(ch);
            pos += 1 + ch.len_utf8();
            continue;
        }
        if input[pos..].starts_with("```") {
            if code.ends_with('\n') {
                code.pop();
            }
            return Ok((Segment::Pre { code, language }, pos + 3));
        }
        let Some(ch) = input[pos..].chars().next() else {
            break;
        };
        code.push(ch);
        pos += ch.len_utf8();
    }
    Err(MarkdownParseError::UnclosedDelimiter {
        delimiter: "```",
        offset: start,
    })
}

fn unescape_code(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(next) = chars.next()
        {
            out.push(next);
            continue;
        }
        out.push(ch);
    }
    out
}

fn parse_md2_url_parens(input: &str, start: usize) -> Result<(String, usize), MarkdownParseError> {
    if !input[start..].starts_with('(') {
        return Err(MarkdownParseError::InvalidLink { offset: start });
    }
    let bytes = input.as_bytes();
    let mut pos = start + 1;
    let mut url = String::new();
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            let Some(ch) = input[pos + 1..].chars().next() else {
                return Err(MarkdownParseError::DanglingEscape { offset: pos });
            };
            url.push(ch);
            pos += 1 + ch.len_utf8();
            continue;
        }
        if bytes[pos] == b')' {
            return Ok((url, pos + 1));
        }
        let Some(ch) = input[pos..].chars().next() else {
            break;
        };
        url.push(ch);
        pos += ch.len_utf8();
    }
    Err(MarkdownParseError::InvalidLink { offset: start })
}

fn parse_md2_link(input: &str, start: usize) -> Result<(Segment, usize), MarkdownParseError> {
    let (children, after_bracket) = parse_md2_until(input, start + 1, Some("]"), false)?;
    let (url, next_pos) = parse_md2_url_parens(input, after_bracket)?;
    if let Some(id_str) = url.strip_prefix("tg://user?id=")
        && let Ok(user_id) = id_str.parse::<i64>()
    {
        let label = flatten_plain(&children);
        return Ok((
            Segment::TextMention {
                children,
                user: User::new(user_id, false, label),
            },
            next_pos,
        ));
    }
    Ok((Segment::Link { children, url }, next_pos))
}

fn parse_md2_media_link(input: &str, start: usize) -> Result<(Segment, usize), MarkdownParseError> {
    let (children, after_bracket) = parse_md2_until(input, start + 2, Some("]"), false)?;
    let (url, next_pos) = parse_md2_url_parens(input, after_bracket)?;
    let label = flatten_plain(&children);
    if let Some(id) = url.strip_prefix("tg://emoji?id=")
        && !id.is_empty()
    {
        return Ok((
            Segment::CustomEmoji {
                emoji: label,
                id: id.to_owned(),
            },
            next_pos,
        ));
    }
    if let Some(query) = url.strip_prefix("tg://time?") {
        let mut unix_time: Option<i64> = None;
        let mut format: Option<String> = None;
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k == "unix" {
                    unix_time = v.parse::<i64>().ok();
                } else if k == "format" && !v.is_empty() {
                    format = Some(v.to_owned());
                }
            }
        }
        if let Some(unix_time) = unix_time {
            return Ok((
                Segment::DateTime {
                    text: label,
                    unix_time,
                    format,
                },
                next_pos,
            ));
        }
    }
    Err(MarkdownParseError::InvalidLink { offset: start })
}

fn parse_md2_blockquote(
    input: &str,
    mut pos: usize,
    expandable: bool,
) -> Result<(Segment, usize), MarkdownParseError> {
    let mut inner = String::new();
    let mut first = true;
    let mut closed_expandable = false;

    while pos < input.len() && input.as_bytes()[pos] == b'>' {
        pos += 1;
        let line_start = pos;
        let line_end = input[pos..].find('\n').map_or(input.len(), |rel| pos + rel);
        let mut line = &input[line_start..line_end];
        if expandable && let Some(stripped) = line.strip_suffix("||") {
            line = stripped;
            closed_expandable = true;
        }
        if !first {
            inner.push('\n');
        }
        first = false;
        inner.push_str(line);
        if line_end < input.len() {
            pos = line_end + 1;
        } else {
            pos = line_end;
        }
        if closed_expandable {
            break;
        }
    }

    if expandable && !closed_expandable {
        return Err(MarkdownParseError::UnclosedDelimiter {
            delimiter: "||",
            offset: pos,
        });
    }

    let (children, _) = parse_md2_until(&inner, 0, None, false)?;
    Ok((
        Segment::Blockquote {
            children,
            expandable,
        },
        pos,
    ))
}

#[allow(dead_code)]
fn _assert_fmt_used() -> String {
    format!("{}", 0)
}
