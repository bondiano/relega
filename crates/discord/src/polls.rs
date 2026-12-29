//! Typed Discord API v10 Polls DSL (`PollBuilder` -> [`PollCreateRequest`]).
//!
//! Validates Discord's hard poll limits before hitting the network:
//! - Question length: `1..=300` characters
//! - Answers count: `1..=10`, each answer text `1..=55` characters
//! - Duration: `1..=768` hours (up to 32 days, default 24 hours)

use relega_discord_types::Snowflake;
use relega_discord_types::models::{
    PollAnswerCreateRequest, PollCreateRequest, PollEmojiCreateRequest, PollLayoutTypes, PollMedia,
    PollMediaCreateRequest,
};
use thiserror::Error;

/// Maximum UTF-8 character count of a Discord poll question.
pub const MAX_POLL_QUESTION_CHARS: usize = 300;
/// Maximum UTF-8 character count of a single Discord poll answer.
pub const MAX_POLL_ANSWER_CHARS: usize = 55;
/// Maximum number of answers allowed on a Discord poll.
pub const MAX_POLL_ANSWERS: usize = 10;
/// Minimum poll duration in hours.
pub const MIN_POLL_DURATION_HOURS: u16 = 1;
/// Maximum poll duration in hours (32 days = 768 hours).
pub const MAX_POLL_DURATION_HOURS: u16 = 768;

/// Validation errors returned by [`PollBuilder::build`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum PollBuildError {
    /// Poll question was empty or exceeded 300 characters.
    #[error("Discord poll question must be 1..={MAX_POLL_QUESTION_CHARS} characters")]
    InvalidQuestion,
    /// Poll had zero answers or more than 10 answers.
    #[error("Discord poll must contain between 1 and {MAX_POLL_ANSWERS} answers (got {0})")]
    InvalidAnswerCount(usize),
    /// A specific answer text was empty or exceeded 55 characters.
    #[error("Discord poll answer #{index} text must be 1..={MAX_POLL_ANSWER_CHARS} characters")]
    InvalidAnswerText {
        /// 0-based answer index.
        index: usize,
    },
    /// Poll duration was outside Discord's 1..=768 hours (32 days) range.
    #[error(
        "Discord poll duration must be {MIN_POLL_DURATION_HOURS}..={MAX_POLL_DURATION_HOURS} hours (got {0})"
    )]
    InvalidDuration(u16),
}

/// Optional emoji attached to a Discord poll answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PollEmojiDraft {
    /// Standard Unicode emoji (e.g. `"☕"`, `"🔥"`).
    Unicode(String),
    /// Guild custom emoji by Snowflake ID.
    Custom {
        /// Custom emoji Snowflake ID.
        id: Snowflake,
        /// Optional emoji name.
        name: Option<String>,
        /// Whether the custom emoji is animated.
        animated: bool,
    },
}

impl PollEmojiDraft {
    fn into_request(self) -> PollEmojiCreateRequest {
        match self {
            Self::Unicode(name) => PollEmojiCreateRequest {
                animated: None,
                id: None,
                name: Some(name),
            },
            Self::Custom { id, name, animated } => PollEmojiCreateRequest {
                animated: Some(animated),
                id: Some(id),
                name,
            },
        }
    }
}

/// One candidate answer configured on [`PollBuilder`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollAnswerDraft {
    /// Visible answer text (`1..=55` chars).
    pub text: String,
    /// Optional Unicode or custom guild emoji.
    pub emoji: Option<PollEmojiDraft>,
}

/// Ergonomic validated builder for Discord API v10 native Polls ([`PollCreateRequest`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollBuilder {
    question: String,
    answers: Vec<PollAnswerDraft>,
    duration_hours: u16,
    allow_multiselect: bool,
}

impl PollBuilder {
    /// Start a new Discord poll with `question` (defaults to 24h duration, single choice).
    #[must_use]
    pub fn new(question: impl Into<String>) -> Self {
        Self {
            question: question.into(),
            answers: Vec::new(),
            duration_hours: 24,
            allow_multiselect: false,
        }
    }

    /// Add a text-only poll answer.
    #[must_use]
    pub fn answer(mut self, text: impl Into<String>) -> Self {
        self.answers.push(PollAnswerDraft {
            text: text.into(),
            emoji: None,
        });
        self
    }

    /// Add a poll answer decorated with a Unicode emoji (e.g. `"🚀"`).
    #[must_use]
    pub fn answer_with_emoji(
        mut self,
        text: impl Into<String>,
        unicode_emoji: impl Into<String>,
    ) -> Self {
        self.answers.push(PollAnswerDraft {
            text: text.into(),
            emoji: Some(PollEmojiDraft::Unicode(unicode_emoji.into())),
        });
        self
    }

    /// Add a poll answer decorated with a custom guild emoji Snowflake.
    #[must_use]
    pub fn answer_with_custom_emoji(
        mut self,
        text: impl Into<String>,
        emoji_id: impl Into<Snowflake>,
        name: Option<String>,
        animated: bool,
    ) -> Self {
        self.answers.push(PollAnswerDraft {
            text: text.into(),
            emoji: Some(PollEmojiDraft::Custom {
                id: emoji_id.into(),
                name,
                animated,
            }),
        });
        self
    }

    /// Set how many hours the poll stays open (`1..=768` hours / up to 32 days).
    #[must_use]
    pub const fn duration_hours(mut self, hours: u16) -> Self {
        self.duration_hours = hours;
        self
    }

    /// Allow voters to pick multiple answers simultaneously.
    #[must_use]
    pub const fn allow_multiselect(mut self, enabled: bool) -> Self {
        self.allow_multiselect = enabled;
        self
    }

    /// Validate all Discord limits and build the wire [`PollCreateRequest`].
    pub fn build(self) -> Result<PollCreateRequest, PollBuildError> {
        let q_len = self.question.trim().chars().count();
        if q_len == 0 || q_len > MAX_POLL_QUESTION_CHARS {
            return Err(PollBuildError::InvalidQuestion);
        }
        if self.answers.is_empty() || self.answers.len() > MAX_POLL_ANSWERS {
            return Err(PollBuildError::InvalidAnswerCount(self.answers.len()));
        }
        if !(MIN_POLL_DURATION_HOURS..=MAX_POLL_DURATION_HOURS).contains(&self.duration_hours) {
            return Err(PollBuildError::InvalidDuration(self.duration_hours));
        }
        let mut req_answers = Vec::with_capacity(self.answers.len());
        for (index, ans) in self.answers.into_iter().enumerate() {
            let len = ans.text.trim().chars().count();
            if len == 0 || len > MAX_POLL_ANSWER_CHARS {
                return Err(PollBuildError::InvalidAnswerText { index });
            }
            req_answers.push(PollAnswerCreateRequest {
                poll_media: PollMediaCreateRequest {
                    emoji: ans.emoji.map(PollEmojiDraft::into_request),
                    text: Some(ans.text),
                },
            });
        }
        Ok(PollCreateRequest {
            allow_multiselect: Some(self.allow_multiselect),
            answers: req_answers,
            duration: Some(i64::from(self.duration_hours)),
            layout_type: Some(PollLayoutTypes::Default),
            question: PollMedia {
                emoji: None,
                text: Some(self.question),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn poll_builder_validates_limits_and_builds_wire_request() {
        let req = PollBuilder::new("Which transport should we benchmark next?")
            .answer_with_emoji("QUIC", "⚡")
            .answer("WebSockets")
            .duration_hours(48)
            .allow_multiselect(true)
            .build()
            .expect("valid poll");
        assert_eq!(req.answers.len(), 2);
        assert_eq!(req.duration, Some(48));
        assert_eq!(req.allow_multiselect, Some(true));
        assert_eq!(
            req.question.text.as_deref(),
            Some("Which transport should we benchmark next?")
        );

        assert_eq!(
            PollBuilder::new("").answer("A").build(),
            Err(PollBuildError::InvalidQuestion)
        );
        assert_eq!(
            PollBuilder::new("Q").build(),
            Err(PollBuildError::InvalidAnswerCount(0))
        );
        assert_eq!(
            PollBuilder::new("Q")
                .answer("A")
                .duration_hours(999)
                .build(),
            Err(PollBuildError::InvalidDuration(999))
        );
    }
}
