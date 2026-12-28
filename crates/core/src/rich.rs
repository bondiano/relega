//! Ergonomic builder for Bot API 10.x [`InputRichMessage`] blocks (`sendRichMessage` /
//! `sendRichMessageDraft`), converting nested [`StyledText`] into [`relega_telegram_types::model::RichText`].
//!
//! Works under `#![no_std]` with `alloc` when `feature = "telegram"` is enabled.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use relega_telegram_types::model::{
    InputMediaDocument, InputMediaPhoto, InputRichBlock, InputRichBlockBlockQuotation,
    InputRichBlockButtons, InputRichBlockDetails, InputRichBlockDivider, InputRichBlockDocument,
    InputRichBlockExpandableBlockQuotation, InputRichBlockFooter, InputRichBlockList,
    InputRichBlockListItem, InputRichBlockMathematicalExpression, InputRichBlockParagraph,
    InputRichBlockPhoto, InputRichBlockPreformatted, InputRichBlockPullQuotation,
    InputRichBlockSectionHeading, InputRichBlockTable, InputRichBlockThinking, InputRichMessage,
    RichBlockTableCell, RichMessageButton, RichText as ModelRichText, RichTextBold, RichTextCode,
    RichTextCustomEmoji, RichTextDateTime, RichTextItalic, RichTextMention, RichTextSpoiler,
    RichTextStrikethrough, RichTextTextMention, RichTextUnderline, RichTextUrl,
};

use crate::format::{Segment, StyledText};
use crate::keyboard::{KeyboardError, validate_callback_data};

const TOP_HEADING: i64 = 1;
const SECOND_HEADING: i64 = 2;

/// Convert a nested [`StyledText`] into Telegram's Bot API 10.x [`ModelRichText`] tree.
#[must_use]
pub fn to_rich_text(styled: impl Into<StyledText>) -> ModelRichText {
    let styled = styled.into();
    segments_to_rich_text(styled.segments())
}

fn segments_to_rich_text(segments: &[Segment]) -> ModelRichText {
    let mut parts: Vec<ModelRichText> = Vec::new();
    for seg in segments {
        if let Some(node) = segment_to_rich_text(seg) {
            parts.push(node);
        }
    }
    collapse_rich_text(parts)
}

fn collapse_rich_text(mut parts: Vec<ModelRichText>) -> ModelRichText {
    match parts.len() {
        0 => ModelRichText::Plain(String::new()),
        1 => parts.remove(0),
        _ => ModelRichText::Group(parts),
    }
}

fn segment_to_rich_text(segment: &Segment) -> Option<ModelRichText> {
    if segment.is_effectively_empty() {
        return None;
    }
    Some(match segment {
        Segment::Plain(text) => ModelRichText::Plain(text.clone()),
        Segment::Bold(children) => {
            ModelRichText::Bold(Box::new(RichTextBold::new(segments_to_rich_text(children))))
        }
        Segment::Italic(children) => ModelRichText::Italic(Box::new(RichTextItalic::new(
            segments_to_rich_text(children),
        ))),
        Segment::Underline(children) => ModelRichText::Underline(Box::new(RichTextUnderline::new(
            segments_to_rich_text(children),
        ))),
        Segment::Strikethrough(children) => ModelRichText::Strikethrough(Box::new(
            RichTextStrikethrough::new(segments_to_rich_text(children)),
        )),
        Segment::Spoiler(children) => ModelRichText::Spoiler(Box::new(RichTextSpoiler::new(
            segments_to_rich_text(children),
        ))),
        Segment::Code(code) | Segment::Pre { code, .. } => ModelRichText::Code(Box::new(
            RichTextCode::new(ModelRichText::Plain(code.clone())),
        )),
        Segment::Link { children, url } => ModelRichText::Url(Box::new(RichTextUrl::new(
            segments_to_rich_text(children),
            url.clone(),
        ))),
        Segment::TextMention { children, user } => ModelRichText::TextMention(Box::new(
            RichTextTextMention::new(segments_to_rich_text(children), user.clone()),
        )),
        Segment::Mention(username) => ModelRichText::Mention(Box::new(RichTextMention::new(
            ModelRichText::Plain(format!("@{username}")),
            username.clone(),
        ))),
        Segment::CustomEmoji { emoji, id } => ModelRichText::CustomEmoji(Box::new(
            RichTextCustomEmoji::new(id.clone(), emoji.clone()),
        )),
        Segment::DateTime {
            text,
            unix_time,
            format,
        } => ModelRichText::DateTime(Box::new(RichTextDateTime::new(
            ModelRichText::Plain(text.clone()),
            *unix_time,
            format.clone().unwrap_or_default(),
        ))),
        Segment::Blockquote { children, .. } => segments_to_rich_text(children),
    })
}

/// Build a validated callback button for [`RichMessage::buttons`].
///
/// # Errors
/// Returns [`KeyboardError`] if `callback_data` is empty or exceeds Telegram's 64-byte UTF-8 limit.
pub fn callback_button(
    label: impl Into<StyledText>,
    callback_data: impl Into<String>,
) -> Result<RichMessageButton, KeyboardError> {
    let data = callback_data.into();
    validate_callback_data(&data)?;
    Ok(RichMessageButton::new(to_rich_text(label)).callback_data(data))
}

/// Build a URL button for [`RichMessage::buttons`].
#[must_use]
pub fn url_button(label: impl Into<StyledText>, url: impl Into<String>) -> RichMessageButton {
    RichMessageButton::new(to_rich_text(label)).url(url)
}

fn paragraph_block(text: impl Into<StyledText>) -> InputRichBlock {
    InputRichBlock::Paragraph(Box::new(InputRichBlockParagraph::new(to_rich_text(text))))
}

fn list_item(text: impl Into<StyledText>) -> InputRichBlockListItem {
    InputRichBlockListItem::new(vec![paragraph_block(text)])
}

fn table_cell(text: impl Into<StyledText>, is_header: bool) -> RichBlockTableCell {
    let cell = RichBlockTableCell::new("left", "top").text(to_rich_text(text));
    if is_header {
        cell.is_header(true)
    } else {
        cell
    }
}

/// Composable builder for Bot API 10.x [`InputRichMessage`] block documents.
///
/// Use with `relega_telegram_client::requests::SendRichMessage` or `SendRichMessageDraft`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RichMessage {
    blocks: Vec<InputRichBlock>,
    is_rtl: Option<bool>,
    skip_entity_detection: Option<bool>,
}

impl RichMessage {
    /// Start an empty rich message.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            blocks: Vec::new(),
            is_rtl: None,
            skip_entity_detection: None,
        }
    }

    /// Number of top-level blocks currently added.
    #[must_use]
    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    /// Returns `true` if no blocks have been added.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Append any raw [`InputRichBlock`].
    #[must_use]
    pub fn block(mut self, block: InputRichBlock) -> Self {
        self.blocks.push(block);
        self
    }

    /// Append a `<p>` paragraph block.
    #[must_use]
    pub fn paragraph(self, text: impl Into<StyledText>) -> Self {
        self.block(paragraph_block(text))
    }

    /// Append a top-level `<h1>` heading block.
    #[must_use]
    pub fn heading(self, text: impl Into<StyledText>) -> Self {
        self.heading_sized(TOP_HEADING, text)
    }

    /// Append a secondary `<h2>` heading block.
    #[must_use]
    pub fn subheading(self, text: impl Into<StyledText>) -> Self {
        self.heading_sized(SECOND_HEADING, text)
    }

    /// Append a heading block with explicit size (`1..=6`, clamped to `1..=6`).
    #[must_use]
    pub fn heading_sized(self, size: i64, text: impl Into<StyledText>) -> Self {
        let clamped = size.clamp(1, 6);
        self.block(InputRichBlock::SectionHeading(Box::new(
            InputRichBlockSectionHeading::new(to_rich_text(text), clamped),
        )))
    }

    /// Append a preformatted code block without a language hint.
    #[must_use]
    pub fn code(self, code: impl Into<String>) -> Self {
        self.block(InputRichBlock::Preformatted(Box::new(
            InputRichBlockPreformatted::new(ModelRichText::Plain(code.into())),
        )))
    }

    /// Append a preformatted code block with a syntax `language`.
    #[must_use]
    pub fn code_in(self, language: impl Into<String>, code: impl Into<String>) -> Self {
        self.block(InputRichBlock::Preformatted(Box::new(
            InputRichBlockPreformatted::new(ModelRichText::Plain(code.into())).language(language),
        )))
    }

    /// Append a bulleted list block.
    #[must_use]
    pub fn list<T: Into<StyledText>>(self, items: impl IntoIterator<Item = T>) -> Self {
        let list_items: Vec<InputRichBlockListItem> = items.into_iter().map(list_item).collect();
        self.block(InputRichBlock::List(InputRichBlockList::new(list_items)))
    }

    /// Append a decimal numbered (`1, 2, 3...`) list block.
    #[must_use]
    pub fn numbered_list<T: Into<StyledText>>(self, items: impl IntoIterator<Item = T>) -> Self {
        let list_items: Vec<InputRichBlockListItem> = items
            .into_iter()
            .map(|text| list_item(text).kind("1"))
            .collect();
        self.block(InputRichBlock::List(InputRichBlockList::new(list_items)))
    }

    /// Append a checklist block of `(checked, text)` pairs.
    #[must_use]
    pub fn checklist<T: Into<StyledText>>(
        self,
        items: impl IntoIterator<Item = (bool, T)>,
    ) -> Self {
        let list_items: Vec<InputRichBlockListItem> = items
            .into_iter()
            .map(|(checked, text)| list_item(text).has_checkbox(true).is_checked(checked))
            .collect();
        self.block(InputRichBlock::List(InputRichBlockList::new(list_items)))
    }

    /// Append a table with an optional header row (pass an empty header to omit it).
    #[must_use]
    pub fn table<H, R, C>(
        self,
        header: impl IntoIterator<Item = H>,
        rows: impl IntoIterator<Item = R>,
    ) -> Self
    where
        H: Into<StyledText>,
        R: IntoIterator<Item = C>,
        C: Into<StyledText>,
    {
        let header_row: Vec<RichBlockTableCell> = header
            .into_iter()
            .map(|text| table_cell(text, true))
            .collect();
        let mut cells: Vec<Vec<RichBlockTableCell>> = Vec::new();
        if !header_row.is_empty() {
            cells.push(header_row);
        }
        for row in rows {
            cells.push(
                row.into_iter()
                    .map(|text| table_cell(text, false))
                    .collect(),
            );
        }
        self.block(InputRichBlock::Table(Box::new(InputRichBlockTable::new(
            cells,
        ))))
    }

    /// Append a styled table block with borders, striping, compactness, or caption options.
    #[must_use]
    pub fn table_block(self, table: InputRichBlockTable) -> Self {
        self.block(InputRichBlock::Table(Box::new(table)))
    }

    /// Append a block quotation containing a single paragraph.
    #[must_use]
    pub fn quote(self, text: impl Into<StyledText>) -> Self {
        self.block(InputRichBlock::BlockQuotation(Box::new(
            InputRichBlockBlockQuotation::new(vec![paragraph_block(text)]),
        )))
    }

    /// Append a block quotation with an attribution `credit`.
    #[must_use]
    pub fn quote_by(self, text: impl Into<StyledText>, credit: impl Into<StyledText>) -> Self {
        self.block(InputRichBlock::BlockQuotation(Box::new(
            InputRichBlockBlockQuotation::new(vec![paragraph_block(text)])
                .credit(to_rich_text(credit)),
        )))
    }

    /// Append an expandable block quotation containing nested rich blocks.
    #[must_use]
    pub fn expandable_quote(self, body: Self) -> Self {
        self.block(InputRichBlock::ExpandableBlockQuotation(Box::new(
            InputRichBlockExpandableBlockQuotation::new(body.blocks),
        )))
    }

    /// Append an expandable block quotation with an attribution `credit`.
    #[must_use]
    pub fn expandable_quote_by(self, body: Self, credit: impl Into<StyledText>) -> Self {
        self.block(InputRichBlock::ExpandableBlockQuotation(Box::new(
            InputRichBlockExpandableBlockQuotation::new(body.blocks).credit(to_rich_text(credit)),
        )))
    }

    /// Append a centered pull quotation.
    #[must_use]
    pub fn pull_quote(self, text: impl Into<StyledText>) -> Self {
        self.block(InputRichBlock::PullQuotation(Box::new(
            InputRichBlockPullQuotation::new(to_rich_text(text)),
        )))
    }

    /// Append a centered pull quotation with an attribution `credit`.
    #[must_use]
    pub fn pull_quote_by(self, text: impl Into<StyledText>, credit: impl Into<StyledText>) -> Self {
        self.block(InputRichBlock::PullQuotation(Box::new(
            InputRichBlockPullQuotation::new(to_rich_text(text)).credit(to_rich_text(credit)),
        )))
    }

    /// Append a LaTeX mathematical expression block.
    #[must_use]
    pub fn formula(self, expression: impl Into<String>) -> Self {
        self.block(InputRichBlock::MathematicalExpression(
            InputRichBlockMathematicalExpression::new(expression),
        ))
    }

    /// Append a row of 1..=8 [`RichMessageButton`] controls.
    #[must_use]
    pub fn buttons(self, buttons: impl IntoIterator<Item = RichMessageButton>) -> Self {
        self.block(InputRichBlock::Buttons(InputRichBlockButtons::new(
            buttons.into_iter().collect(),
        )))
    }

    /// Append a photo block referencing a `file_id`, URL, or `attach://<name>`.
    #[must_use]
    pub fn photo(self, media: impl Into<String>) -> Self {
        self.block(InputRichBlock::Photo(Box::new(InputRichBlockPhoto::new(
            InputMediaPhoto::new(media),
        ))))
    }

    /// Append a document block referencing a `file_id`, URL, or `attach://<name>`.
    #[must_use]
    pub fn document(self, media: impl Into<String>) -> Self {
        self.block(InputRichBlock::Document(Box::new(
            InputRichBlockDocument::new(InputMediaDocument::new(media)),
        )))
    }

    /// Append a collapsible `<details>` disclosure block.
    #[must_use]
    pub fn details(self, summary: impl Into<StyledText>, body: Self) -> Self {
        self.block(InputRichBlock::Details(Box::new(
            InputRichBlockDetails::new(to_rich_text(summary), body.blocks),
        )))
    }

    /// Append a horizontal `<hr/>` divider block.
    #[must_use]
    pub fn divider(self) -> Self {
        self.block(InputRichBlock::Divider(InputRichBlockDivider::new()))
    }

    /// Append a `<footer>` block.
    #[must_use]
    pub fn footer(self, text: impl Into<StyledText>) -> Self {
        self.block(InputRichBlock::Footer(Box::new(InputRichBlockFooter::new(
            to_rich_text(text),
        ))))
    }

    /// Append a `<tg-thinking>` placeholder block (valid for `sendRichMessageDraft`).
    #[must_use]
    pub fn thinking(self, text: impl Into<StyledText>) -> Self {
        self.block(InputRichBlock::Thinking(Box::new(
            InputRichBlockThinking::new(to_rich_text(text)),
        )))
    }

    /// Render the rich message right-to-left.
    #[must_use]
    pub const fn is_rtl(mut self, enabled: bool) -> Self {
        self.is_rtl = Some(enabled);
        self
    }

    /// Skip automatic Telegram entity detection in plain text segments.
    #[must_use]
    pub const fn skip_entity_detection(mut self, skip: bool) -> Self {
        self.skip_entity_detection = Some(skip);
        self
    }

    /// Consume this builder into a Bot API [`InputRichMessage`].
    #[must_use]
    pub fn build(self) -> InputRichMessage {
        let mut msg = InputRichMessage::new().blocks(self.blocks);
        if let Some(rtl) = self.is_rtl {
            msg = msg.is_rtl(rtl);
        }
        if let Some(skip) = self.skip_entity_detection {
            msg = msg.skip_entity_detection(skip);
        }
        msg
    }
}

impl From<RichMessage> for InputRichMessage {
    fn from(message: RichMessage) -> Self {
        message.build()
    }
}

/// Convert an owned [`RichMessage`] blocks slice into a [`String`] summary (useful in tests).
#[must_use]
pub fn rich_block_count(message: &RichMessage) -> usize {
    message.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{bold, code, custom_emoji, italic, link, spoiler, text};
    use pretty_assertions::assert_eq;

    #[test]
    fn styled_text_converts_nested_formatting_into_model_rich_text() {
        assert_eq!(
            to_rich_text("plain"),
            ModelRichText::Plain(String::from("plain"))
        );
        let nested = to_rich_text(text!["Total: ", bold(italic("ok"))]);
        assert_eq!(
            nested,
            ModelRichText::Group(vec![
                ModelRichText::Plain(String::from("Total: ")),
                ModelRichText::Bold(Box::new(RichTextBold::new(ModelRichText::Italic(
                    Box::new(RichTextItalic::new(ModelRichText::Plain(String::from(
                        "ok"
                    ))))
                ))))
            ])
        );
        let mixed = to_rich_text(text![
            link("site", "https://example.com"),
            " ",
            code("x"),
            " ",
            spoiler("s"),
            " ",
            custom_emoji("🔥", "5368324170671202286")
        ]);
        let ModelRichText::Group(items) = mixed else {
            panic!("expected Group");
        };
        assert_eq!(items.len(), 7);
        assert!(matches!(items[0], ModelRichText::Url(_)));
        assert!(matches!(items[2], ModelRichText::Code(_)));
        assert!(matches!(items[4], ModelRichText::Spoiler(_)));
        assert!(matches!(items[6], ModelRichText::CustomEmoji(_)));
    }

    #[test]
    fn rich_message_builds_blocks_tables_lists_details_and_buttons() {
        let btn_yes = callback_button("Yes", "confirm:1").expect("valid callback");
        let btn_url = url_button("Docs", "https://example.com");
        assert!(callback_button("Too long", "x".repeat(65)).is_err());

        let msg = RichMessage::new()
            .heading("Report")
            .subheading("Summary")
            .paragraph(text!["Status: ", bold("green")])
            .list(["one", "two"])
            .numbered_list(["first"])
            .checklist([(true, "done"), (false, "todo")])
            .table(["Item", "Price"], [["Coffee", "200"], ["Tea", "150"]])
            .quote_by("Quoted", italic("Author"))
            .expandable_quote_by(RichMessage::new().paragraph("Long details"), "Source")
            .formula("E = mc^2")
            .code_in("rust", "fn main() {}")
            .buttons([btn_yes, btn_url])
            .photo("photo-1")
            .document("doc-1")
            .details("More", RichMessage::new().paragraph("Hidden"))
            .divider()
            .footer("Footer")
            .thinking("Analyzing...");

        assert_eq!(msg.len(), 18);
        let built = msg.build();
        let blocks = built.blocks.expect("blocks");
        assert_eq!(blocks.len(), 18);
        assert!(matches!(blocks[0], InputRichBlock::SectionHeading(ref h) if h.size == 1));
        assert!(matches!(blocks[1], InputRichBlock::SectionHeading(ref h) if h.size == 2));
        assert!(matches!(blocks[6], InputRichBlock::Table(ref t) if t.cells.len() == 3));
        assert!(matches!(
            blocks[8],
            InputRichBlock::ExpandableBlockQuotation(_)
        ));
        assert!(matches!(
            blocks[9],
            InputRichBlock::MathematicalExpression(_)
        ));
        assert!(matches!(blocks[11], InputRichBlock::Buttons(ref b) if b.buttons.len() == 2));
        assert!(matches!(blocks[12], InputRichBlock::Photo(_)));
        assert!(matches!(blocks[13], InputRichBlock::Document(_)));
        assert!(matches!(blocks[14], InputRichBlock::Details(_)));
        assert!(matches!(blocks[17], InputRichBlock::Thinking(_)));
    }
}
