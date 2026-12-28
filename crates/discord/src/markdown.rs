//! Discord Markdown escaping, timestamp formatting, and 2000/4000-character message splitting.

use std::mem;

/// Discord dynamic `<t:UNIX:STYLE>` timestamp display styles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimestampStyle {
    /// Short time (`16:20`).
    ShortTime,
    /// Long time (`16:20:30`).
    LongTime,
    /// Short date (`20/04/2021`).
    ShortDate,
    /// Long date (`20 April 2021`).
    LongDate,
    /// Short date/time (`20 April 2021 16:20`).
    ShortDateTime,
    /// Long date/time (`Tuesday, 20 April 2021 16:20`).
    LongDateTime,
    /// Relative time (`2 months ago` / `in 5 minutes`).
    Relative,
}

impl TimestampStyle {
    /// Single-character Discord style flag.
    #[must_use]
    pub const fn code(self) -> char {
        match self {
            Self::ShortTime => 't',
            Self::LongTime => 'T',
            Self::ShortDate => 'd',
            Self::LongDate => 'D',
            Self::ShortDateTime => 'f',
            Self::LongDateTime => 'F',
            Self::Relative => 'R',
        }
    }

    /// Format a Unix timestamp (seconds) into a Discord `<t:ts:style>` token.
    #[must_use]
    pub fn format(self, unix_seconds: i64) -> String {
        format!("<t:{unix_seconds}:{}>", self.code())
    }
}

/// Escape Discord Markdown metacharacters in untrusted user text.
#[must_use]
pub fn escape_markdown(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(
            ch,
            '\\' | '*' | '_' | '~' | '`' | '|' | '>' | '[' | ']' | '(' | ')' | '#' | '@'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Split a long Discord message into UTF-8 chunks of at most `max_chars` characters,
/// preferring newline boundaries and preserving readability.
#[must_use]
pub fn split_message(text: &str, max_chars: usize) -> Vec<String> {
    if max_chars == 0 || text.is_empty() {
        return Vec::new();
    }
    if text.chars().count() <= max_chars {
        return vec![text.to_owned()];
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_len = 0_usize;

    for line in text.split_inclusive('\n') {
        let line_chars = line.chars().count();
        if line_chars > max_chars {
            if !current.is_empty() {
                chunks.push(mem::take(&mut current));
                current_len = 0;
            }
            let mut slice = String::new();
            let mut slice_len = 0_usize;
            for ch in line.chars() {
                if slice_len == max_chars {
                    chunks.push(mem::take(&mut slice));
                    slice_len = 0;
                }
                slice.push(ch);
                slice_len += 1;
            }
            if !slice.is_empty() {
                current = slice;
                current_len = slice_len;
            }
            continue;
        }
        if current_len + line_chars > max_chars && !current.is_empty() {
            chunks.push(mem::take(&mut current));
            current_len = 0;
        }
        current.push_str(line);
        current_len += line_chars;
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn escapes_formats_timestamps_and_splits_messages() {
        assert_eq!(
            escape_markdown("**hi** @everyone"),
            r"\*\*hi\*\* \@everyone"
        );
        assert_eq!(
            TimestampStyle::Relative.format(1_700_000_000),
            "<t:1700000000:R>"
        );
        let chunks = split_message("line1\nline2\nline3\n", 10);
        assert_eq!(chunks, vec!["line1\n", "line2\n", "line3\n"]);
    }
}
