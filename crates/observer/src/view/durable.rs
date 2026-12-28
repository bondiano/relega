//! Durable & Outbox screen: three focusable scrollable tables (Unknown Outbox
//! Effects, Exhausted Inbox Heads, Stream Subscriptions & Lag) plus a full-width
//! untruncated error detail strip and cross-entity jump into Actors.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use relega_storage::DurableDiagnostics;

use super::Areas;
use super::actors::truncate;
use crate::kit::{Palette, Tone, clean, highlight, pane, pane_with_right, scrollbar, select};
use crate::model::{DurableFocus, Model};
use crate::mouse::{ClickAction, MouseMap, ScrollPane};

const SPLIT_WIDTH: u16 = 92;

pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let diag_opt = model.node().and_then(|n| n.durable.clone());
    let Some(diag) = diag_opt else {
        let inner = pane(frame, area, "Durable Diagnostics", true, palette);
        frame.render_widget(
            Paragraph::new(Line::styled(
                "No DurableHost attached to this node (attach via InspectHost::with_durable).",
                palette.dim,
            )),
            inner,
        );
        return;
    };

    let selected_error = active_error_detail(model, &diag);
    let detail_h = if selected_error.is_some() { 3 } else { 0 };

    let [summary_area, mid_area, sub_area, detail_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Percentage(46),
        Constraint::Min(5),
        Constraint::Length(detail_h),
    ])
    .areas(area);

    let summary_inner = pane(frame, summary_area, "Durable Host Summary", false, palette);
    let summary_line = Line::from(vec![
        Span::styled("Actors ", palette.dim),
        Span::styled(format!("{}   ", diag.actors_count), palette.accent),
        Span::styled("Pending Inbox ", palette.dim),
        Span::raw(format!("{}   ", diag.pending_inbox_total)),
        Span::styled("Pending Outbox ", palette.dim),
        Span::raw(format!("{}   ", diag.pending_outbox_total)),
        Span::styled("Failed Outbox ", palette.dim),
        Span::styled(
            format!("{}   ", diag.failed_outbox_total),
            if diag.failed_outbox_total > 0 {
                palette.rose
            } else {
                palette.green
            },
        ),
        Span::styled("Receipts ", palette.dim),
        Span::raw(format!("{}   ", diag.unpruned_receipts)),
        Span::styled("Schedules ", palette.dim),
        Span::raw(diag.active_schedules.to_string()),
    ]);
    frame.render_widget(Paragraph::new(summary_line), summary_inner);

    if mid_area.width < SPLIT_WIDTH {
        match model.durable_focus {
            DurableFocus::Unknown | DurableFocus::Subscriptions => {
                draw_unknown(frame, mid_area, model, &diag, palette, mouse, areas);
            }
            DurableFocus::Exhausted => {
                draw_exhausted(frame, mid_area, model, &diag, palette, mouse, areas);
            }
        }
    } else {
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
                .areas(mid_area);
        draw_unknown(frame, left, model, &diag, palette, mouse, areas);
        draw_exhausted(frame, right, model, &diag, palette, mouse, areas);
    }

    draw_subscriptions(frame, sub_area, model, &diag, palette, mouse, areas);

    if let Some((subject, err_text)) = selected_error {
        let inner = pane(
            frame,
            detail_area,
            &format!("Full Error · {subject}"),
            false,
            palette,
        );
        frame.render_widget(
            Paragraph::new(Line::styled(clean(&err_text), palette.rose)),
            inner,
        );
    }
}

fn active_error_detail(model: &Model, diag: &DurableDiagnostics) -> Option<(String, String)> {
    match model.durable_focus {
        DurableFocus::Unknown => {
            let u = diag.unknown_effects.get(model.durable_unknown.row)?;
            let err = u.last_error.clone()?;
            Some((format!("{}:{}:{}", u.id.address, u.id.seq, u.id.index), err))
        }
        DurableFocus::Exhausted => {
            let e = diag.exhausted_inboxes.get(model.durable_exhausted.row)?;
            let err = e.last_error.clone()?;
            Some((format!("{}#{}", e.address, e.seq), err))
        }
        DurableFocus::Subscriptions => None,
    }
}

fn draw_unknown(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    diag: &DurableDiagnostics,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.durable_focus == DurableFocus::Unknown;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusDurable(DurableFocus::Unknown),
    );
    mouse.scroll(area, ScrollPane::DurableUnknown);

    let inner = pane_with_right(
        frame,
        area,
        &format!("Unknown Outbox Effects ({})", diag.unknown_effects.len()),
        Some(Line::styled(" r:reconcile · Enter:actor ", palette.dim)),
        focused,
        palette,
    );
    if inner.height < 2 {
        return;
    }

    let [hdr_area, rows_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);
    let err_w = usize::from(inner.width).saturating_sub(42).clamp(8, 36);
    frame.render_widget(
        Line::styled(
            format!(
                "  {:<18} {:<12} {:>3} {:>3} {:<err_w$}",
                "Effect ID", "Target", "Att", "Blk", "Last Error"
            ),
            palette.amber,
        ),
        hdr_area,
    );

    if diag.unknown_effects.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled("✓ No Unknown outbox effects.", palette.green)),
            rows_area,
        );
        return;
    }

    let total = diag.unknown_effects.len();
    let range = model
        .durable_unknown
        .viewport(total, rows_area.height, true);
    let mut chosen = None;

    for (row_area, idx) in rows_area.rows().zip(range.clone()) {
        let u = &diag.unknown_effects[idx];
        let selected = focused && model.durable_unknown.row == idx;
        if selected {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectUnknown(idx));

        let marker = if selected { "▸ " } else { "  " };
        let id_str = truncate(&format!("{}:{}:{}", u.id.address, u.id.seq, u.id.index), 18);
        let tgt_str = truncate(&clean(&u.target), 12);
        let err_str = truncate(u.last_error.as_deref().unwrap_or("-"), err_w);
        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::raw(format!("{id_str:<18} ")),
            Span::styled(format!("{tgt_str:<12} "), palette.accent),
            Span::raw(format!("{:>3} ", u.attempts)),
            Span::styled(
                format!("{:>3} ", u.blocked_count),
                if u.blocked_count > 0 {
                    palette.rose
                } else {
                    palette.dim
                },
            ),
            Span::styled(err_str, palette.dim),
        ]);
        frame.render_widget(select(line, selected, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (total, range.start, rows_area.height), palette);
}

fn draw_exhausted(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    diag: &DurableDiagnostics,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.durable_focus == DurableFocus::Exhausted;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusDurable(DurableFocus::Exhausted),
    );
    mouse.scroll(area, ScrollPane::DurableExhausted);

    let inner = pane_with_right(
        frame,
        area,
        &format!("Exhausted Inboxes ({})", diag.exhausted_inboxes.len()),
        Some(Line::styled(" y:retry head · Enter:actor ", palette.dim)),
        focused,
        palette,
    );
    if inner.height < 2 {
        return;
    }

    let [hdr_area, rows_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);
    let err_w = usize::from(inner.width).saturating_sub(30).clamp(8, 36);
    frame.render_widget(
        Line::styled(
            format!(
                "  {:<14} {:>4} {:>4} {:<err_w$}",
                "Address", "Seq", "Pend", "Error"
            ),
            palette.rose,
        ),
        hdr_area,
    );

    if diag.exhausted_inboxes.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled("✓ No exhausted inbox heads.", palette.green)),
            rows_area,
        );
        return;
    }

    let total = diag.exhausted_inboxes.len();
    let range = model
        .durable_exhausted
        .viewport(total, rows_area.height, true);
    let mut chosen = None;

    for (row_area, idx) in rows_area.rows().zip(range.clone()) {
        let e = &diag.exhausted_inboxes[idx];
        let selected = focused && model.durable_exhausted.row == idx;
        if selected {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectExhausted(idx));

        let marker = if selected { "▸ " } else { "  " };
        let addr = truncate(&clean(&e.address), 14);
        let err = truncate(e.last_error.as_deref().unwrap_or("-"), err_w);
        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::styled(format!("{addr:<14} "), palette.accent),
            Span::raw(format!("{:>4} {:>4} ", e.seq, e.pending_count)),
            Span::styled(err, palette.rose),
        ]);
        frame.render_widget(select(line, selected, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (total, range.start, rows_area.height), palette);
}

fn draw_subscriptions(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    diag: &DurableDiagnostics,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.durable_focus == DurableFocus::Subscriptions;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusDurable(DurableFocus::Subscriptions),
    );
    mouse.scroll(area, ScrollPane::DurableSubscriptions);

    let inner = pane(
        frame,
        area,
        &format!("Stream Subscriptions & Lag ({})", diag.subscriptions.len()),
        focused,
        palette,
    );
    if inner.height < 2 {
        return;
    }

    let [hdr_area, rows_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);
    let sub_w = usize::from(inner.width).saturating_sub(54).clamp(10, 26);
    frame.render_widget(
        Line::styled(
            format!(
                "  {:<sub_w$} {:<14} {:>7} {:>8} {:>7} {:>6} {:<9}",
                "Subscription", "Stream", "Acked", "Earliest", "Latest", "Lag", "Status"
            ),
            palette.accent,
        ),
        hdr_area,
    );

    if diag.subscriptions.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "No stream subscriptions registered.",
                palette.dim,
            )),
            rows_area,
        );
        return;
    }

    let total = diag.subscriptions.len();
    let range = model
        .durable_subscriptions
        .viewport(total, rows_area.height, true);
    let mut chosen = None;

    for (row_area, idx) in rows_area.rows().zip(range.clone()) {
        let s = &diag.subscriptions[idx];
        let selected = focused && model.durable_subscriptions.row == idx;
        if selected {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectSubscription(idx));

        let (st_label, st_tone) = if s.gap_detected {
            ("GAP!", Tone::Error)
        } else if s.lag > 0 {
            ("LAGGING", Tone::Warn)
        } else {
            ("CAUGHT_UP", Tone::Ok)
        };
        let marker = if selected { "▸ " } else { "  " };
        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::raw(format!(
                "{:<sub_w$} ",
                truncate(&clean(&s.subscription_id), sub_w)
            )),
            Span::styled(
                format!("{:<14} ", truncate(&clean(&s.stream_id), 14)),
                palette.dim,
            ),
            Span::raw(format!(
                "{:>7} {:>8} {:>7} {:>6} ",
                s.acked_pos, s.earliest_pos, s.latest_pos, s.lag
            )),
            Span::styled(format!("{st_label:<9}"), palette.tone(st_tone)),
        ]);
        frame.render_widget(select(line, selected, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (total, range.start, rows_area.height), palette);
}
