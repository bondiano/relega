//! Ordered inline-result builders and strict offset pagination (`E1`: `AC-E1.2`, `AC-E1.3`).
//!
//! `answerInlineQuery` never fabricates a `chat_id` and enforces Telegram's 50-result limit.

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::{IntoIter, Vec};

use relega_types::model::{
    InlineQueryResult, InlineQueryResultArticle, InlineQueryResultDocument,
    InlineQueryResultLocation, InlineQueryResultPhoto, InlineQueryResultVideo,
    InlineQueryResultsButton, InputMessageContent, InputTextMessageContent,
};
use thiserror::Error;

use crate::requests::AnswerInlineQuery;
use crate::validate::MAX_INLINE_RESULTS;

/// Validation failures for [`InlinePage`] offset and page size (`AC-E1.3`).
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum InlinePageError {
    /// Incoming `inline_query.offset` was negative or non-numeric garbage.
    #[error("invalid inline pagination offset `{raw}`")]
    InvalidOffset {
        /// Raw offset string supplied in the query.
        raw: String,
    },
    /// Page size was `0` or exceeded Telegram's 50-result limit (`MAX_INLINE_RESULTS`).
    #[error("inline page size {size} must be in 1..={max}")]
    InvalidPageSize {
        /// Requested page size.
        size: usize,
        /// Telegram maximum (`50`).
        max: usize,
    },
}

/// Ordered builder for heterogeneous [`InlineQueryResult`] lists (`AC-E1.2`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InlineResults {
    items: Vec<InlineQueryResult>,
}

impl InlineResults {
    /// Start an empty inline results list.
    #[must_use]
    pub const fn new() -> Self {
        Self { items: Vec::new() }
    }

    /// Append an [`InlineQueryResultArticle`] carrying plain text content.
    #[must_use]
    pub fn article(
        self,
        id: impl Into<String>,
        title: impl Into<String>,
        message_text: impl Into<String>,
    ) -> Self {
        let content =
            InputMessageContent::Text(Box::new(InputTextMessageContent::new(message_text.into())));
        self.result(InlineQueryResult::Article(Box::new(
            InlineQueryResultArticle::new(id.into(), title.into(), content),
        )))
    }

    /// Append an [`InlineQueryResultArticle`] with a preview description (`AC-E1.2`).
    #[must_use]
    pub fn article_with_description(
        self,
        id: impl Into<String>,
        title: impl Into<String>,
        description: impl Into<String>,
        message_text: impl Into<String>,
    ) -> Self {
        let content =
            InputMessageContent::Text(Box::new(InputTextMessageContent::new(message_text.into())));
        let article = InlineQueryResultArticle::new(id.into(), title.into(), content)
            .description(description.into());
        self.result(InlineQueryResult::Article(Box::new(article)))
    }

    /// Append an [`InlineQueryResultPhoto`] by URL (`AC-E1.2`).
    #[must_use]
    pub fn photo(
        self,
        id: impl Into<String>,
        photo_url: impl Into<String>,
        thumbnail_url: impl Into<String>,
    ) -> Self {
        self.result(InlineQueryResult::Photo(Box::new(
            InlineQueryResultPhoto::new(id.into(), photo_url.into(), thumbnail_url.into()),
        )))
    }

    /// Append an [`InlineQueryResultPhoto`] with a caption (`AC-E1.2`).
    #[must_use]
    pub fn photo_with_caption(
        self,
        id: impl Into<String>,
        photo_url: impl Into<String>,
        thumbnail_url: impl Into<String>,
        caption: impl Into<String>,
    ) -> Self {
        let photo = InlineQueryResultPhoto::new(id.into(), photo_url.into(), thumbnail_url.into())
            .caption(caption.into());
        self.result(InlineQueryResult::Photo(Box::new(photo)))
    }

    /// Append an [`InlineQueryResultVideo`] (`AC-E1.2`).
    #[must_use]
    pub fn video(
        self,
        id: impl Into<String>,
        video_url: impl Into<String>,
        mime_type: impl Into<String>,
        thumbnail_url: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        self.result(InlineQueryResult::Video(Box::new(
            InlineQueryResultVideo::new(
                id.into(),
                video_url.into(),
                mime_type.into(),
                thumbnail_url.into(),
                title.into(),
            ),
        )))
    }

    /// Append an [`InlineQueryResultDocument`] (`AC-E1.2`).
    #[must_use]
    pub fn document(
        self,
        id: impl Into<String>,
        title: impl Into<String>,
        document_url: impl Into<String>,
        mime_type: impl Into<String>,
    ) -> Self {
        self.result(InlineQueryResult::Document(Box::new(
            InlineQueryResultDocument::new(
                id.into(),
                title.into(),
                document_url.into(),
                mime_type.into(),
            ),
        )))
    }

    /// Append an [`InlineQueryResultLocation`] (`AC-E1.2`).
    #[must_use]
    pub fn location(
        self,
        id: impl Into<String>,
        latitude: f64,
        longitude: f64,
        title: impl Into<String>,
    ) -> Self {
        self.result(InlineQueryResult::Location(Box::new(
            InlineQueryResultLocation::new(id.into(), latitude, longitude, title.into()),
        )))
    }

    /// Append any arbitrary typed [`InlineQueryResult`] (`AC-E1.2`).
    #[must_use]
    pub fn result(mut self, result: InlineQueryResult) -> Self {
        self.items.push(result);
        self
    }

    /// Number of results added so far.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether zero results have been added.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Consume the builder into an ordered `Vec<InlineQueryResult>`.
    #[must_use]
    pub fn into_vec(self) -> Vec<InlineQueryResult> {
        self.items
    }
}

impl IntoIterator for InlineResults {
    type Item = InlineQueryResult;
    type IntoIter = IntoIter<InlineQueryResult>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

/// One paginated slice of inline results ready to build [`AnswerInlineQuery`] (`AC-E1.3`).
#[derive(Clone, Debug, PartialEq)]
pub struct InlinePage {
    items: Vec<InlineQueryResult>,
    offset: usize,
    next_offset: Option<String>,
}

impl InlinePage {
    /// Strictly parse a Telegram `inline_query.offset` string (`AC-E1.3`).
    ///
    /// Empty string `""` maps to `0`. Negative numbers, signs, whitespace-only non-empty
    /// strings, or arbitrary garbage return [`InlinePageError::InvalidOffset`].
    pub fn parse_offset(raw: &str) -> Result<usize, InlinePageError> {
        if raw.is_empty() {
            return Ok(0);
        }
        if !raw.bytes().all(|b| b.is_ascii_digit()) {
            return Err(InlinePageError::InvalidOffset {
                raw: raw.to_owned(),
            });
        }
        raw.parse::<usize>()
            .map_err(|_| InlinePageError::InvalidOffset {
                raw: raw.to_owned(),
            })
    }

    /// Paginate an ordered collection starting at `offset` with `page_size` (`1..=50`) (`AC-E1.3`).
    ///
    /// - 21 items with `page_size = 10` yields pages of `10` (`next_offset = Some("10")`),
    ///   `10` (`next_offset = Some("20")`), and `1` (`next_offset = None`).
    /// - Exactly 20 items with `page_size = 10` yields `10` (`Some("10")`) and `10` (`None`)
    ///   with no trailing fetch.
    /// - Out-of-bounds valid numeric offsets yield an empty final page with `next_offset = None`.
    /// - Garbage/negative offsets return [`InlinePageError::InvalidOffset`].
    /// - `page_size == 0` or `page_size > 50` returns [`InlinePageError::InvalidPageSize`].
    pub fn from_offset(
        items: impl IntoIterator<Item = InlineQueryResult>,
        offset: &str,
        page_size: usize,
    ) -> Result<Self, InlinePageError> {
        if page_size == 0 || page_size > MAX_INLINE_RESULTS {
            return Err(InlinePageError::InvalidPageSize {
                size: page_size,
                max: MAX_INLINE_RESULTS,
            });
        }
        let start = Self::parse_offset(offset)?;
        let mut iter = items.into_iter().skip(start);
        let mut page = Vec::with_capacity(page_size);
        for _ in 0..page_size {
            let Some(item) = iter.next() else {
                break;
            };
            page.push(item);
        }
        let has_more = !page.is_empty() && iter.next().is_some();
        let next_offset = if has_more {
            let next =
                start
                    .checked_add(page.len())
                    .ok_or_else(|| InlinePageError::InvalidOffset {
                        raw: offset.to_owned(),
                    })?;
            Some(next.to_string())
        } else {
            None
        };
        Ok(Self {
            items: page,
            offset: start,
            next_offset,
        })
    }

    /// Build a page from a pre-fetched window (e.g. a database query fetching `page_size + 1` rows).
    pub fn from_window(
        mut fetched: Vec<InlineQueryResult>,
        offset: &str,
        page_size: usize,
    ) -> Result<Self, InlinePageError> {
        if page_size == 0 || page_size > MAX_INLINE_RESULTS {
            return Err(InlinePageError::InvalidPageSize {
                size: page_size,
                max: MAX_INLINE_RESULTS,
            });
        }
        let start = Self::parse_offset(offset)?;
        let has_more = fetched.len() > page_size;
        fetched.truncate(page_size);
        let next_offset = if has_more {
            let next =
                start
                    .checked_add(fetched.len())
                    .ok_or_else(|| InlinePageError::InvalidOffset {
                        raw: offset.to_owned(),
                    })?;
            Some(next.to_string())
        } else {
            None
        };
        Ok(Self {
            items: fetched,
            offset: start,
            next_offset,
        })
    }

    /// Items in this page (guaranteed `<= 50`).
    #[must_use]
    pub fn items(&self) -> &[InlineQueryResult] {
        &self.items
    }

    /// Starting numeric offset of this page.
    #[must_use]
    pub const fn offset(&self) -> usize {
        self.offset
    }

    /// Next pagination offset, or `None` on the final/empty page.
    #[must_use]
    pub fn next_offset(&self) -> Option<&str> {
        self.next_offset.as_deref()
    }

    /// Start building an [`AnswerInlineQuery`] request from this page (`AC-E1.2`, `AC-E1.3`).
    #[must_use]
    pub fn answer(self, inline_query_id: impl Into<String>) -> InlineAnswerBuilder {
        InlineAnswerBuilder {
            request: {
                let mut req = AnswerInlineQuery::new(inline_query_id.into(), self.items);
                if let Some(next) = self.next_offset {
                    req = req.next_offset(next);
                }
                req
            },
        }
    }
}

/// Fluent builder finishing an [`AnswerInlineQuery`] from an [`InlinePage`] (`AC-E1.2`).
#[derive(Clone, Debug, PartialEq)]
pub struct InlineAnswerBuilder {
    request: AnswerInlineQuery,
}

impl InlineAnswerBuilder {
    /// Mark whether results are personal to the querying user (`is_personal`).
    #[must_use]
    pub fn personal(mut self, is_personal: bool) -> Self {
        self.request = self.request.is_personal(is_personal);
        self
    }

    /// Set Telegram server-side result cache duration in seconds (`cache_time`).
    #[must_use]
    pub fn cache_time(mut self, seconds: i64) -> Self {
        self.request = self.request.cache_time(seconds);
        self
    }

    /// Attach a button shown above inline query results (`button`).
    #[must_use]
    pub fn button(mut self, button: InlineQueryResultsButton) -> Self {
        self.request = self.request.button(button);
        self
    }

    /// Finalize into the generated [`AnswerInlineQuery`] request (contains no `chat_id`).
    #[must_use]
    pub fn build(self) -> AnswerInlineQuery {
        self.request
    }
}

impl From<InlineAnswerBuilder> for AnswerInlineQuery {
    fn from(builder: InlineAnswerBuilder) -> Self {
        builder.build()
    }
}
