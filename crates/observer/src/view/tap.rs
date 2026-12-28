//! Live Tap & Runtime Events SSE viewer screen: scrollable event feed with
//! soft auto-follow (`LIVE` / `SCROLL` / `PAUSED`), syntax-highlighted
//! scrollable JSON payload inspector, OSC 52 copy, and actor cross-links.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::Areas;
use crate::kit::{
    Palette, Tone, clean, highlight, highlight_json, pane_with_right, scrollbar, select,
};
use crate::model::{Model, TapFocus};
use crate::mouse::{ClickAction, MouseMap, ScrollPane};

const SPLIT_WIDTH: u16 = 88;

pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    if area.width < SPLIT_WIDTH {
        areas.detail = area;
        match model.tap_focus {
            TapFocus::Events => draw_events(frame, area, model, palette, mouse, areas),
            TapFocus::Payload => draw_payload(frame, area, model, palette, mouse),
        }
        return;
    }

    let [left, right] =
        Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)]).areas(area);
    areas.detail = right;

    draw_events(frame, left, model, palette, mouse, areas);
    draw_payload(frame, right, model, palette, mouse);
}

fn draw_events(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.tap_focus == TapFocus::Events;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusTap(TapFocus::Events),
    );
    mouse.scroll(area, ScrollPane::TapEvents);

    let mode_label = match &model.tap_target {
        Some(key) => format!("Actor Tap · {}", clean(key)),
        None => String::from("Global Runtime Events"),
    };
    let (status_tag, status_tone) = if model.tap_paused {
        ("PAUSED", Tone::Error)
    } else if model.tap_follow {
        ("LIVE", Tone::Ok)
    } else {
        ("SCROLL", Tone::Warn)
    };
    let filter_tag = if model.tap_filter.is_empty() {
        "*"
    } else {
        model.tap_filter.as_str()
    };
    let right = Line::from(vec![
        Span::raw(" "),
        Span::styled(format!(" {status_tag} "), palette.badge(status_tone)),
        Span::styled(format!(" filter:{} ", clean(filter_tag)), palette.dim),
    ]);

    let filtered: Vec<_> = model.filtered_stream().into_iter().cloned().collect();
    let total = filtered.len();
    let inner = pane_with_right(
        frame,
        area,
        &format!("{mode_label} ({total})"),
        Some(right),
        focused,
        palette,
    );

    if filtered.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled("Waiting for live SSE events…", palette.dim)),
            inner,
        );
        return;
    }

    let range = model.tap_events.viewport(total, inner.height, true);
    let mut chosen = None;

    for (row_area, idx) in inner.rows().zip(range.clone()) {
        let entry = &filtered[idx];
        let selected = model.tap_events.row == idx;
        if selected && focused {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectStream(idx));

        let badge_tone = if entry.is_alert {
            Tone::Error
        } else if entry.badge == "TAP" {
            Tone::Accent
        } else if entry.badge == "INFO" {
            Tone::Muted
        } else {
            Tone::Ok
        };
        let marker = if selected { "▸ " } else { "  " };
        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::styled(format!("[{}] ", entry.badge), palette.tone(badge_tone)),
            Span::styled(
                format!("{} ", clean(&entry.subject)),
                if entry.is_alert {
                    palette.amber
                } else {
                    palette.accent
                },
            ),
            Span::styled(clean(&entry.summary), palette.dim),
        ]);
        frame.render_widget(select(line, selected && focused, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (total, range.start, inner.height), palette);
}

fn draw_payload(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
) {
    let focused = model.tap_focus == TapFocus::Payload;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusTap(TapFocus::Payload),
    );
    mouse.click(area, ClickAction::FocusTap(TapFocus::Payload));
    mouse.scroll(area, ScrollPane::TapPayload);

    let detail_text = model
        .filtered_stream()
        .get(model.tap_events.row)
        .map(|entry| entry.detail.clone());

    let inner = pane_with_right(
        frame,
        area,
        "Event Payload",
        Some(Line::styled(" y:copy · Enter:actor ", palette.dim)),
        focused,
        palette,
    );

    let Some(text) = detail_text else {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "Select an event to inspect its syntax-highlighted JSON payload.",
                palette.dim,
            )),
            inner,
        );
        return;
    };

    let highlighted = highlight_json(&text, palette);
    let total = highlighted.len();
    let range = model.tap_payload.viewport(total, inner.height, false);
    let visible: Vec<Line<'static>> = highlighted
        .into_iter()
        .skip(range.start)
        .take(range.len())
        .collect();
    frame.render_widget(
        Paragraph::new(visible).scroll((0, model.tap_payload.column)),
        inner,
    );
    scrollbar(frame, area, (total, range.start, inner.height), palette);
}
