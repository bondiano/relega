//! Shared visual kit for `relega-observer`: Relega Relay-Blue light/dark-safe
//! palette, rounded panes, one-line clickable header, key chips, scrollbars,
//! mouse capture guard, `tachyonfx` transitions, OSC 52 clipboard copy, fuzzy
//! matching, and lightweight JSON/Rust syntax highlighters.

use std::fmt::Debug;
#[cfg(feature = "native")]
use std::io::{self, Write as _};
use std::ops::Range;
#[cfg(feature = "native")]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ratatui::Frame;
use ratatui::buffer::Cell;
#[cfg(feature = "native")]
use ratatui::crossterm::event::{DisableMouseCapture, EnableMouseCapture};
#[cfg(feature = "native")]
use ratatui::crossterm::execute;
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Padding, Scrollbar, ScrollbarOrientation, ScrollbarState,
};
use tachyonfx::{
    CellFilter, Duration as FxDuration, Effect, EffectManager, Interpolation, Motion, fx,
};

/// Primary Relega Relay-Blue accent (`#8db4ff`).
pub const RELAY_BLUE: Color = Color::Rgb(141, 180, 255);
/// Secondary deep blue for gradients and informational tags (`#5b9dff`).
pub const COBALT: Color = Color::Rgb(91, 157, 255);
/// Warm amber for key hints, active underlines, warnings, and jump sweeps (`#ffc20e`).
pub const AMBER: Color = Color::Rgb(255, 194, 14);
/// Crisp emerald for healthy nodes, OK statuses, and JSON strings (`#35c986`).
pub const GREEN: Color = Color::Rgb(53, 201, 134);
/// Vivid rose for errors, quarantine, panics, and `[REDACTED]` badges (`#ff79a8`).
pub const ROSE: Color = Color::Rgb(255, 121, 168);
/// Soft violet for keywords, types, and metadata highlights (`#b7a5ff`).
pub const VIOLET: Color = Color::Rgb(183, 165, 255);

/// Gradient start for the `RELEGA` wordmark.
pub const LOGO_FROM: (u8, u8, u8) = (141, 180, 255);
/// Gradient end for the `RELEGA` wordmark.
pub const LOGO_TO: (u8, u8, u8) = (183, 165, 255);

const SELECTED_BG: Color = Color::Rgb(36, 56, 98);
const SELECTED_FG: Color = Color::Rgb(242, 246, 255);
const BADGE_FG: Color = Color::Rgb(16, 22, 34);

/// Semantic badge tone for live counters and alerts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Neutral muted indicator.
    Muted,
    /// Relay-Blue informational accent.
    Accent,
    /// Healthy / success green.
    Ok,
    /// Warning / busy amber.
    Warn,
    /// Alert / error / quarantine rose.
    Error,
}

/// Complete style palette supporting both true-color terminals (light and dark
/// backgrounds via `Color::Reset` body text) and `NO_COLOR` monochrome mode.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// Whether color output is enabled.
    pub color: bool,
    /// Primary Relega Relay-Blue bold accent.
    pub accent: Style,
    /// Secondary Cobalt bold accent.
    pub cobalt: Style,
    /// Warm Amber bold accent (keys, active tab underline, warnings).
    pub amber: Style,
    /// Healthy Green bold accent.
    pub green: Style,
    /// Alert Rose bold accent.
    pub rose: Style,
    /// Violet bold accent (keywords, types).
    pub violet: Style,
    /// Subtle dimmed metadata text.
    pub dim: Style,
    /// Highlighted row text style (brings own bg + fg for light/dark readability).
    pub selected: Style,
    /// Highlighted row background fill across remaining pane columns.
    pub row: Style,
}

impl Palette {
    /// Construct a palette for color or `NO_COLOR` monochrome rendering.
    #[must_use]
    pub fn new(color: bool) -> Self {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let shade = |c: Color| if color { bold.fg(c) } else { bold };
        let reversed = Style::default().add_modifier(Modifier::REVERSED);
        Self {
            color,
            accent: shade(RELAY_BLUE),
            cobalt: shade(COBALT),
            amber: shade(AMBER),
            green: shade(GREEN),
            rose: shade(ROSE),
            violet: shade(VIOLET),
            dim: Style::default().add_modifier(Modifier::DIM),
            selected: if color {
                Style::default()
                    .bg(SELECTED_BG)
                    .fg(SELECTED_FG)
                    .add_modifier(Modifier::BOLD)
            } else {
                reversed.add_modifier(Modifier::BOLD)
            },
            row: if color {
                Style::default().bg(SELECTED_BG)
            } else {
                reversed
            },
        }
    }

    /// Foreground style for a semantic [`Tone`].
    #[must_use]
    pub const fn tone(self, tone: Tone) -> Style {
        match tone {
            Tone::Muted => self.dim,
            Tone::Accent => self.accent,
            Tone::Ok => self.green,
            Tone::Warn => self.amber,
            Tone::Error => self.rose,
        }
    }

    /// High-contrast solid pill badge style for a semantic [`Tone`].
    #[must_use]
    pub fn badge(self, tone: Tone) -> Style {
        if !self.color {
            return Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD);
        }
        let bg = match tone {
            Tone::Muted => Color::DarkGray,
            Tone::Accent => RELAY_BLUE,
            Tone::Ok => GREEN,
            Tone::Warn => AMBER,
            Tone::Error => ROSE,
        };
        Style::default()
            .fg(BADGE_FG)
            .bg(bg)
            .add_modifier(Modifier::BOLD)
    }
}

/// Column spans returned by [`header`] so [`crate::mouse::MouseMap`] can attach
/// exact click targets to the brand mark, every tab, and the right-hand node chip.
#[derive(Clone, Debug, Default)]
pub struct HeaderLayout {
    /// Column range of the `◆ RELEGA` home/hub button.
    pub brand: Range<usize>,
    /// Column ranges of each rendered tab label.
    pub tabs: Vec<Range<usize>>,
    /// Column range of the right-aligned node status chip, if drawn.
    pub right: Option<Range<usize>>,
}

/// One tab descriptor for the top one-line navigation header.
#[derive(Clone, Debug)]
pub struct HeaderTab<'a> {
    /// Tab title text (e.g. `"1:Overview"`).
    pub label: &'a str,
    /// Optional status dot tone when the tab has active alerts.
    pub dot: Option<Tone>,
}

/// Render a rounded pane whose border and title brighten when `active`,
/// returning the padded inner content [`Rect`].
pub fn pane(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    active: bool,
    palette: Palette,
) -> Rect {
    pane_with_right(frame, area, title, None, active, palette)
}

/// Render a rounded pane with an optional right-aligned title tag.
pub fn pane_with_right(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    right_title: Option<Line<'_>>,
    active: bool,
    palette: Palette,
) -> Rect {
    let (border, title_style) = if active {
        (palette.accent, palette.accent)
    } else {
        (palette.dim, Style::default())
    };
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .padding(Padding::horizontal(1))
        .title(Line::styled(format!(" {title} "), title_style));
    if let Some(right) = right_title {
        block = block.title_top(right.right_aligned());
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}

/// Render the sleek one-line `flick-lang`-style header:
/// `◆ RELEGA  1:Overview │ 2:Actors │ ...        ● node · RW`
pub fn header(
    frame: &mut Frame<'_>,
    area: Rect,
    brand: &str,
    tabs: &[HeaderTab<'_>],
    active: Option<usize>,
    chips: Vec<Span<'static>>,
    palette: Palette,
) -> HeaderLayout {
    let span_width = |spans: &[Span<'_>]| spans.iter().map(Span::width).sum::<usize>();
    let brand_text = format!("◆ {brand}");
    let brand_width = Span::raw(brand_text.as_str()).width();
    let mut spans = vec![Span::styled(brand_text, palette.accent), Span::raw("  ")];
    let mut layout = HeaderLayout {
        brand: 0..brand_width,
        tabs: Vec::new(),
        right: None,
    };

    let tabs_needed: usize = tabs
        .iter()
        .map(|tab| tab.label.len() + if tab.dot.is_some() { 2 } else { 0 } + 3)
        .sum();
    let total_width = usize::from(area.width);
    if span_width(&spans) + tabs_needed + 18 <= total_width {
        for (idx, tab) in tabs.iter().enumerate() {
            if idx > 0 {
                spans.push(Span::styled(" │ ", palette.dim));
            }
            let start = span_width(&spans);
            let style = if active == Some(idx) {
                palette.amber.add_modifier(Modifier::UNDERLINED)
            } else {
                palette.dim
            };
            spans.push(Span::styled(tab.label.to_owned(), style));
            if let Some(dot_tone) = tab.dot {
                spans.push(Span::styled("•", palette.tone(dot_tone)));
            }
            let end = span_width(&spans);
            layout.tabs.push(start..end);
        }
    } else if let Some(idx) = active
        && let Some(tab) = tabs.get(idx)
    {
        let start = span_width(&spans);
        spans.push(Span::styled(
            tab.label.to_owned(),
            palette.amber.add_modifier(Modifier::UNDERLINED),
        ));
        let end = span_width(&spans);
        layout.tabs.push(start..end);
    }

    let left_width = span_width(&spans);
    let room = total_width.saturating_sub(left_width);
    frame.render_widget(Line::from(spans), area);

    let chips_width = span_width(&chips);
    if chips_width > 0 && chips_width + 2 <= room {
        let start = total_width.saturating_sub(chips_width);
        layout.right = Some(start..total_width);
        frame.render_widget(Line::from(chips).right_aligned(), area);
    }
    layout
}

/// Format `"key label  key2 label2"` hints with bright amber keys and dim labels.
#[must_use]
pub fn chips(text: &str, palette: Palette) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for (idx, hint) in text.split("  ").filter(|h| !h.is_empty()).enumerate() {
        if idx > 0 {
            spans.push(Span::raw("  "));
        }
        let (key, label) = hint.split_once(' ').unwrap_or((hint, ""));
        spans.push(Span::styled(key.to_owned(), palette.amber));
        if !label.is_empty() {
            spans.push(Span::styled(format!(" {label}"), palette.dim));
        }
    }
    spans
}

/// Render an inline proportional bar `━━━─── 68%` in the `flick-lang` metrics style.
#[must_use]
pub fn progress_bar(
    part: usize,
    whole: usize,
    width: usize,
    fill_tone: Tone,
    palette: Palette,
) -> Vec<Span<'static>> {
    let clamped_width = width.max(4);
    let filled = part
        .saturating_mul(clamped_width)
        .checked_div(whole)
        .unwrap_or(0)
        .min(clamped_width);
    let percent = part
        .saturating_mul(100)
        .checked_div(whole)
        .unwrap_or(0)
        .min(100);
    vec![
        Span::styled("━".repeat(filled), palette.tone(fill_tone)),
        Span::styled("─".repeat(clamped_width - filled), palette.dim),
        Span::styled(format!(" {percent:>3}%"), palette.dim),
    ]
}

/// Stretch a selected row's background fill across the entire pane width.
pub fn highlight(frame: &mut Frame<'_>, row: Option<Rect>, palette: Palette) {
    if let Some(row) = row {
        frame.buffer_mut().set_style(row, palette.row);
    }
}

/// Style a [`Line`] as selected when `active` is true.
#[must_use]
pub fn select(line: Line<'_>, active: bool, palette: Palette) -> Line<'_> {
    if active {
        line.style(palette.selected)
    } else {
        line
    }
}

/// Render a vertical scrollbar thumb `┃` on the right border of a pane when `len > shown`.
pub fn scrollbar(
    frame: &mut Frame<'_>,
    pane_area: Rect,
    (len, top, shown): (usize, usize, u16),
    palette: Palette,
) {
    let shown = usize::from(shown);
    if len <= shown || pane_area.height < 3 {
        return;
    }
    let mut state = ScrollbarState::new(len.saturating_sub(shown))
        .viewport_content_length(shown)
        .position(top);
    frame.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(None)
            .thumb_symbol("┃")
            .thumb_style(palette.accent.remove_modifier(Modifier::DIM)),
        pane_area.inner(Margin::new(0, 1)),
        &mut state,
    );
}

/// Build a horizontal gradient wordmark span list (plain bold when color is disabled).
#[must_use]
pub fn gradient_wordmark(
    text: &str,
    from: (u8, u8, u8),
    to: (u8, u8, u8),
    palette: Palette,
) -> Vec<Span<'static>> {
    let count = text.chars().count().saturating_sub(1).max(1);
    text.chars()
        .enumerate()
        .map(|(idx, ch)| {
            let style = if palette.color {
                Style::default()
                    .fg(gradient_color(from, to, idx, count))
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().add_modifier(Modifier::BOLD)
            };
            Span::styled(ch.to_string(), style)
        })
        .collect()
}

/// Interpolate linearly between two RGB colors at `step / steps`.
#[must_use]
pub fn gradient_color(from: (u8, u8, u8), to: (u8, u8, u8), step: usize, steps: usize) -> Color {
    let mix = |a: u8, b: u8| {
        let a = i64::from(a);
        let b = i64::from(b);
        let step = i64::try_from(step).unwrap_or(0);
        let steps = i64::try_from(steps.max(1)).unwrap_or(1);
        u8::try_from((a + (b - a) * step / steps).clamp(0, 255)).unwrap_or(u8::MAX)
    };
    Color::Rgb(mix(from.0, to.0), mix(from.1, to.1), mix(from.2, to.2))
}

/// Sanitize a single-line string for safe terminal output (collapses breaks and control chars).
#[must_use]
pub fn clean(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '\t' | '\r' | '\n' => ' ',
            ch if ch.is_control() => '\u{FFFD}',
            ch => ch,
        })
        .collect()
}

/// Sanitize multi-line text while preserving `\n` line breaks.
#[must_use]
pub fn terminal_text(text: &str) -> String {
    text.chars()
        .filter_map(|ch| match ch {
            '\n' => Some(ch),
            '\t' => Some(' '),
            '\r' => None,
            ch if ch.is_control() => Some('\u{FFFD}'),
            _ => Some(ch),
        })
        .collect()
}

/// Format microseconds into a compact human-readable duration (`420us`, `12.4ms`, `1.2s`).
#[must_use]
pub fn format_us(us: u64) -> String {
    if us < 1_000 {
        format!("{us}us")
    } else if us < 1_000_000 {
        let ms = us / 1_000;
        let tenths = (us % 1_000) / 100;
        format!("{ms}.{tenths}ms")
    } else {
        let secs = us / 1_000_000;
        let tenths = (us % 1_000_000) / 100_000;
        format!("{secs}.{tenths}s")
    }
}

/// Format uptime milliseconds into `42s`, `12m 04s`, or `3h 14m`.
#[must_use]
pub fn format_uptime(ms: u64) -> String {
    let secs = ms / 1_000;
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3_600 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h {:02}m", secs / 3_600, (secs % 3_600) / 60)
    }
}

/// Format byte counts as `512 B`, `24 KiB`, or `1.4 MiB`.
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1_024 {
        format!("{bytes} B")
    } else if bytes < 1_024 * 1_024 {
        format!("{} KiB", bytes / 1_024)
    } else {
        let mib = bytes / (1_024 * 1_024);
        let tenths = ((bytes % (1_024 * 1_024)) * 10) / (1_024 * 1_024);
        format!("{mib}.{tenths} MiB")
    }
}

/// Compute a centered popup rectangle using `(percent_x, percent_y)` clamped to minimum bounds.
#[must_use]
pub fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let width = ((u32::from(area.width) * u32::from(percent_x)) / 100)
        .max(24)
        .min(u32::from(area.width));
    let height = ((u32::from(area.height) * u32::from(percent_y)) / 100)
        .max(8)
        .min(u32::from(area.height));
    let width = u16::try_from(width).unwrap_or(area.width);
    let height = u16::try_from(height).unwrap_or(area.height);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width, height)
}

/// Copy `text` to the host clipboard via the terminal OSC 52 escape sequence.
#[cfg(feature = "native")]
pub fn copy_osc52(text: &str) -> io::Result<()> {
    let encoded = base64_encode(text.as_bytes());
    let mut stdout = io::stdout();
    write!(stdout, "\x1b]52;c;{encoded}\x07")?;
    stdout.flush()
}

/// Minimal RFC 4648 base64 encoder for OSC 52 clipboard payloads (zero extra deps).
#[must_use]
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map_or(0, u32::from);
        let b2 = chunk.get(2).copied().map_or(0, u32::from);
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(char::from(TABLE[((triple >> 18) & 0x3f) as usize]));
        out.push(char::from(TABLE[((triple >> 12) & 0x3f) as usize]));
        if chunk.len() > 1 {
            out.push(char::from(TABLE[((triple >> 6) & 0x3f) as usize]));
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(char::from(TABLE[(triple & 0x3f) as usize]));
        } else {
            out.push('=');
        }
    }
    out
}

/// Score a fuzzy subsequence match of `query` against `candidate` (higher is better).
/// Returns `Some(0)` for an empty query and `None` when not all characters match in order.
#[must_use]
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Some(0);
    }
    let hay: Vec<char> = candidate.to_ascii_lowercase().chars().collect();
    let mut score = 0_i32;
    let mut prev_match: Option<usize> = None;
    let mut cursor = 0_usize;

    for ch in needle.chars() {
        let pos = hay[cursor..].iter().position(|&c| c == ch)?;
        let abs = cursor + pos;
        score += 10;
        if abs == 0 {
            score += 24;
        } else if matches!(hay[abs - 1], ' ' | '/' | ':' | '-' | '_' | '.' | '>' | '(') {
            score += 16;
        }
        if prev_match == Some(abs.saturating_sub(1)) {
            score += 12;
        }
        let gap = i32::try_from(pos).unwrap_or(50).min(20);
        score -= gap;
        prev_match = Some(abs);
        cursor = abs + 1;
    }

    let length_penalty = i32::try_from(hay.len()).unwrap_or(200) / 8;
    Some(score - length_penalty)
}

/// Highlight a single line of JSON text with Relega palette colors and `[REDACTED]` emphasis.
#[must_use]
pub fn highlight_json_line(line: &str, palette: Palette) -> Line<'static> {
    let clean_line = clean(line);
    if !palette.color {
        return Line::raw(clean_line);
    }
    let chars: Vec<char> = clean_line.chars().collect();
    let len = chars.len();
    let mut i = 0_usize;
    let mut spans: Vec<Span<'static>> = Vec::new();

    while i < len {
        let ch = chars[i];
        if ch.is_whitespace() {
            let start = i;
            while i < len && chars[i].is_whitespace() {
                i += 1;
            }
            spans.push(Span::raw(chars[start..i].iter().collect::<String>()));
            continue;
        }
        if ch == '"' {
            let start = i;
            i += 1;
            while i < len {
                if chars[i] == '\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if chars[i] == '"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            let mut look = i;
            while look < len && chars[look].is_whitespace() {
                look += 1;
            }
            let is_key = look < len && chars[look] == ':';
            let style = if is_key {
                palette.accent.remove_modifier(Modifier::BOLD)
            } else if token == "\"[REDACTED]\"" {
                palette.rose
            } else {
                palette.green.remove_modifier(Modifier::BOLD)
            };
            spans.push(Span::styled(token, style));
            continue;
        }
        if matches!(ch, '{' | '}' | '[' | ']' | ':' | ',') {
            spans.push(Span::styled(ch.to_string(), palette.dim));
            i += 1;
            continue;
        }
        if ch == '-' || ch.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len
                && (chars[i].is_ascii_digit() || matches!(chars[i], '.' | 'e' | 'E' | '+' | '-'))
            {
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            spans.push(Span::styled(
                token,
                palette.amber.remove_modifier(Modifier::BOLD),
            ));
            continue;
        }
        if ch.is_ascii_alphabetic() {
            let start = i;
            while i < len && chars[i].is_ascii_alphabetic() {
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            let style = if matches!(token.as_str(), "true" | "false" | "null") {
                palette.violet.remove_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            spans.push(Span::styled(token, style));
            continue;
        }
        spans.push(Span::raw(ch.to_string()));
        i += 1;
    }
    Line::from(spans)
}

/// Highlight multi-line JSON text into styled [`Line`]s.
#[must_use]
pub fn highlight_json(text: &str, palette: Palette) -> Vec<Line<'static>> {
    text.lines()
        .map(|line| highlight_json_line(line, palette))
        .collect()
}

/// Highlight a single line of generated Rust reproducer code.
#[must_use]
pub fn highlight_rust_line(line: &str, palette: Palette) -> Line<'static> {
    let clean_line = clean(line);
    if !palette.color {
        return Line::raw(clean_line);
    }
    let trimmed = clean_line.trim_start();
    if trimmed.starts_with("//") {
        return Line::styled(clean_line, palette.dim);
    }
    if trimmed.starts_with("#[") {
        return Line::styled(clean_line, palette.amber.remove_modifier(Modifier::BOLD));
    }

    let chars: Vec<char> = clean_line.chars().collect();
    let len = chars.len();
    let mut i = 0_usize;
    let mut spans: Vec<Span<'static>> = Vec::new();

    while i < len {
        let ch = chars[i];
        if ch == '/' && i + 1 < len && chars[i + 1] == '/' {
            spans.push(Span::styled(
                chars[i..].iter().collect::<String>(),
                palette.dim,
            ));
            break;
        }
        if ch == '"' {
            let start = i;
            i += 1;
            while i < len {
                if chars[i] == '\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if chars[i] == '"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            spans.push(Span::styled(
                chars[start..i].iter().collect::<String>(),
                palette.green.remove_modifier(Modifier::BOLD),
            ));
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < len && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let is_macro = i < len && chars[i] == '!';
            if is_macro {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let style = if is_macro {
                palette.amber.remove_modifier(Modifier::BOLD)
            } else if is_rust_keyword(&word) {
                palette.violet
            } else if word.chars().next().is_some_and(char::is_uppercase) {
                palette.accent.remove_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            spans.push(Span::styled(word, style));
            continue;
        }
        if ch.is_ascii_digit() {
            let start = i;
            while i < len && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            spans.push(Span::styled(
                chars[start..i].iter().collect::<String>(),
                palette.amber.remove_modifier(Modifier::BOLD),
            ));
            continue;
        }
        spans.push(Span::raw(ch.to_string()));
        i += 1;
    }
    Line::from(spans)
}

fn is_rust_keyword(word: &str) -> bool {
    matches!(
        word,
        "as" | "async"
            | "await"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "else"
            | "enum"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "use"
            | "where"
            | "while"
    )
}

/// RAII mouse-capture guard that nests safely and restores mouse reporting on drop.
#[cfg(feature = "native")]
#[derive(Debug)]
pub struct MouseGuard {
    active: bool,
}

#[cfg(feature = "native")]
static MOUSE_CAPTURES: AtomicUsize = AtomicUsize::new(0);

#[cfg(feature = "native")]
impl MouseGuard {
    /// Enable terminal mouse capture if not already enabled by an enclosing guard.
    pub fn enter() -> io::Result<Self> {
        if MOUSE_CAPTURES.fetch_add(1, Ordering::AcqRel) == 0
            && let Err(err) = execute!(io::stdout(), EnableMouseCapture)
        {
            MOUSE_CAPTURES.fetch_sub(1, Ordering::AcqRel);
            return Err(err);
        }
        Ok(Self { active: true })
    }

    /// Release this guard and disable mouse capture when the last guard exits.
    pub fn restore(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        if MOUSE_CAPTURES.fetch_sub(1, Ordering::AcqRel) == 1 {
            execute!(io::stdout(), DisableMouseCapture)?;
        }
        Ok(())
    }
}

#[cfg(feature = "native")]
impl Drop for MouseGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = self.restore();
        }
    }
}

/// Keyed `tachyonfx` effect manager: a new effect in a slot cleanly replaces the
/// one currently playing there. Disabled cleanly in `NO_COLOR` / `--no-motion`.
pub struct Transitions<K: Clone + Debug + Default + Ord + 'static> {
    effects: EffectManager<K>,
    enabled: bool,
}

impl<K: Clone + Debug + Default + Ord + 'static> Transitions<K> {
    /// Create a transition manager with animation playback enabled or disabled.
    #[must_use]
    pub fn new(enabled: bool) -> Self {
        Self {
            effects: EffectManager::default(),
            enabled,
        }
    }

    /// Return whether transitions are currently enabled.
    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Toggle animation playback at runtime (clearing active effects when disabled).
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.effects = EffectManager::default();
        }
    }

    /// Return `true` while any effect still has frames remaining.
    #[must_use]
    pub fn running(&self) -> bool {
        self.enabled && self.effects.is_running()
    }

    /// Start (or replace) a transition in `slot` restricted to `area`.
    pub fn play(&mut self, slot: K, effect: Effect, area: Rect) {
        if self.enabled && area.area() > 0 {
            let effect = self.effects.unique(slot, effect.with_area(area));
            self.effects.add_effect(effect);
        }
    }

    /// Apply this frame's slice of every active transition over the drawn buffer.
    pub fn render(&mut self, frame: &mut Frame<'_>, elapsed: Duration) {
        if !self.enabled {
            return;
        }
        let fx_elapsed =
            FxDuration::from_millis(u32::try_from(elapsed.as_millis()).unwrap_or(u32::MAX));
        let area = frame.area();
        self.effects
            .process_effects(fx_elapsed, frame.buffer_mut(), area);
    }
}

/// Colored tokens fade in smoothly while preserving light/dark terminal defaults.
#[must_use]
pub fn fade_colored(ms: u32) -> Effect {
    fx::fade_from_fg(Color::Rgb(84, 96, 122), (ms, Interpolation::QuadOut))
        .with_filter(own_colors())
}

/// Sweep a highlight from left to right across a jump destination row.
#[must_use]
pub fn sweep(ms: u32) -> Effect {
    fx::sweep_in(
        Motion::LeftToRight,
        12,
        0,
        AMBER,
        (ms, Interpolation::QuadOut),
    )
}

/// Flash colored status text bright, then settle back.
#[must_use]
pub fn flash(ms: u32) -> Effect {
    fx::fade_from_fg(Color::Rgb(245, 240, 215), (ms, Interpolation::QuadOut))
        .with_filter(own_colors())
}

/// Flash alert / error status text in rose, then settle back.
#[must_use]
pub fn flash_alert(ms: u32) -> Effect {
    fx::fade_from_fg(ROSE, (ms, Interpolation::QuadOut)).with_filter(own_colors())
}

/// Only color-fade cells that explicitly set their own foreground color so default
/// terminal text stays identical on both light and dark themes.
fn own_colors() -> CellFilter {
    CellFilter::eval_cell(|cell: &Cell| cell.fg != Color::Reset)
}

#[cfg(test)]
mod tests {
    use super::{
        Palette, base64_encode, format_bytes, format_uptime, format_us, fuzzy_score,
        highlight_json_line,
    };

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn fuzzy_ranks_prefix_above_scattered_subsequence() {
        let prefix = fuzzy_score("act", "Actors").expect("prefix match");
        let scattered = fuzzy_score("act", "Auto Compact Table").expect("subsequence match");
        assert!(prefix > scattered, "prefix={prefix} scattered={scattered}");
        assert!(fuzzy_score("zzz", "Actors").is_none());
    }

    #[test]
    fn formatters_cover_ranges() {
        assert_eq!(format_us(450), "450us");
        assert_eq!(format_us(12_400), "12.4ms");
        assert_eq!(format_us(2_300_000), "2.3s");
        assert_eq!(format_uptime(42_000), "42s");
        assert_eq!(format_uptime(125_000), "2m 05s");
        assert_eq!(format_uptime(3_720_000), "1h 02m");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(24 * 1024), "24 KiB");
        assert_eq!(format_bytes(1_572_864), "1.5 MiB");
    }

    #[test]
    fn json_highlighter_marks_redacted_and_keys() {
        let palette = Palette::new(true);
        let line = highlight_json_line("  \"payment_token\": \"[REDACTED]\"", palette);
        assert!(
            line.spans
                .iter()
                .any(|s| s.content == "\"[REDACTED]\"" && s.style == palette.rose)
        );
        assert!(line.spans.iter().any(|s| s.content == "\"payment_token\""));
    }
}
