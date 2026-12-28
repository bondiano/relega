//! Overview screen: compact fleet KPIs, clickable alert bar, inline capacity
//! bars, sparklines with live/peak values, interactive Stage Funnel, and
//! clickable Admin Audit Log.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Sparkline};

use super::Areas;
use crate::kit::{
    Palette, Tone, clean, format_us, highlight, pane, pane_with_right, progress_bar, scrollbar,
    select,
};
use crate::model::{Model, OverviewFocus, Screen};
use crate::mouse::{ClickAction, MouseMap, ScrollPane};

const SPLIT_WIDTH: u16 = 86;

#[expect(
    clippy::too_many_lines,
    reason = "declarative ratatui layout rendering KPIs, alerts, capacity bars, sparklines, stage funnel, and audit feed"
)]
pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let Some(node) = model.node() else {
        let inner = pane(frame, area, "Overview", true, palette);
        frame.render_widget(
            Paragraph::new("No nodes configured. Press Esc to return to Hub."),
            inner,
        );
        return;
    };
    let Some(summary) = node.summary.clone() else {
        let msg = node
            .last_error
            .as_deref()
            .unwrap_or("Connecting to relega-inspect…");
        let inner = pane(frame, area, "Overview", true, palette);
        frame.render_widget(Paragraph::new(clean(msg)), inner);
        return;
    };

    let alerts = collect_alerts(model);
    let alert_h = u16::from(!alerts.is_empty());

    let [alerts_area, top_row, mid_row, bottom_row] = Layout::vertical([
        Constraint::Length(alert_h),
        Constraint::Length(4),
        Constraint::Length(5),
        Constraint::Min(6),
    ])
    .areas(area);

    if !alerts.is_empty() {
        draw_alert_strip(frame, alerts_area, &alerts, palette, mouse);
    }

    // Row 0: KPI strip
    let reg = &summary.registry;
    let durable_str = node.durable.as_ref().map_or_else(
        || String::from("not attached"),
        |d| {
            format!(
                "{} unk · {} exh",
                d.unknown_effects.len(),
                d.exhausted_inboxes.len()
            )
        },
    );
    let durable_tone = node.durable.as_ref().map_or(Tone::Muted, |d| {
        if !d.unknown_effects.is_empty() || !d.exhausted_inboxes.is_empty() {
            Tone::Error
        } else {
            Tone::Ok
        }
    });

    if top_row.width >= 96 {
        let kpis = Layout::horizontal([
            Constraint::Ratio(1, 5),
            Constraint::Ratio(1, 5),
            Constraint::Ratio(1, 5),
            Constraint::Ratio(1, 5),
            Constraint::Ratio(1, 5),
        ])
        .areas::<5>(top_row);
        draw_kpi(
            frame,
            kpis[0],
            "Actors",
            &format!("{} active", reg.active_actors),
            Tone::Ok,
            palette,
        );
        draw_kpi(
            frame,
            kpis[1],
            "Busy / Queue",
            &format!(
                "{} busy · {} q (max {})",
                reg.busy_actors, reg.total_queued_turns, reg.max_queue_depth
            ),
            if reg.max_queue_depth > 4 {
                Tone::Warn
            } else {
                Tone::Accent
            },
            palette,
        );
        draw_kpi(
            frame,
            kpis[2],
            "Quarantined",
            &format!("{} keys", reg.quarantined_keys),
            if reg.quarantined_keys > 0 {
                Tone::Error
            } else {
                Tone::Ok
            },
            palette,
        );
        draw_kpi(
            frame,
            kpis[3],
            "Waits & Timers",
            &format!("{} waits · {} timers", reg.active_waits, reg.active_timers),
            Tone::Accent,
            palette,
        );
        draw_kpi(
            frame,
            kpis[4],
            "Durable",
            &durable_str,
            durable_tone,
            palette,
        );
    } else {
        let kpis = Layout::horizontal([
            Constraint::Ratio(1, 3),
            Constraint::Ratio(1, 3),
            Constraint::Ratio(1, 3),
        ])
        .areas::<3>(top_row);
        draw_kpi(
            frame,
            kpis[0],
            "Actors",
            &format!("{} act · {} busy", reg.active_actors, reg.busy_actors),
            Tone::Ok,
            palette,
        );
        draw_kpi(
            frame,
            kpis[1],
            "Quar / Queue",
            &format!(
                "{} quar · {} q",
                reg.quarantined_keys, reg.total_queued_turns
            ),
            if reg.quarantined_keys > 0 {
                Tone::Error
            } else {
                Tone::Accent
            },
            palette,
        );
        draw_kpi(
            frame,
            kpis[2],
            "Durable",
            &durable_str,
            durable_tone,
            palette,
        );
    }

    // Row 1: Capacity bars + Sparklines
    let [cap_area, turns_area, lat_area] = Layout::horizontal([
        Constraint::Percentage(40),
        Constraint::Percentage(30),
        Constraint::Percentage(30),
    ])
    .areas(mid_row);

    let cap_inner = pane(frame, cap_area, "Capacity", false, palette);
    let bar_w = usize::from(cap_inner.width).saturating_sub(24).clamp(6, 22);
    let inflight_tone = if reg.max_in_flight > 0 && reg.in_flight * 5 >= reg.max_in_flight * 4 {
        Tone::Error
    } else {
        Tone::Accent
    };
    let actor_tone = if reg.max_actors > 0 && reg.active_actors * 20 >= reg.max_actors * 17 {
        Tone::Warn
    } else {
        Tone::Ok
    };
    let mut l0 = vec![Span::styled("In-Flight  ", palette.dim)];
    l0.extend(progress_bar(
        reg.in_flight,
        reg.max_in_flight,
        bar_w,
        inflight_tone,
        palette,
    ));
    l0.push(Span::styled(
        format!("  {}/{}", reg.in_flight, reg.max_in_flight),
        palette.dim,
    ));

    let mut l1 = vec![Span::styled("Actors     ", palette.dim)];
    l1.extend(progress_bar(
        reg.active_actors,
        reg.max_actors,
        bar_w,
        actor_tone,
        palette,
    ));
    l1.push(Span::styled(
        format!("  {}/{}", reg.active_actors, reg.max_actors),
        palette.dim,
    ));
    frame.render_widget(
        Paragraph::new(vec![Line::from(l0), Line::from(l1)]),
        cap_inner,
    );

    let turns_data: Vec<u64> = node.turns_history.iter().copied().collect();
    let turns_last = turns_data.last().copied().unwrap_or(0);
    let turns_peak = turns_data.iter().copied().max().unwrap_or(0);
    let turns_inner = pane_with_right(
        frame,
        turns_area,
        "Turns / Poll",
        Some(Line::styled(
            format!(" now {turns_last} · max {turns_peak} "),
            palette.dim,
        )),
        false,
        palette,
    );
    frame.render_widget(
        Sparkline::default().data(&turns_data).style(palette.green),
        turns_inner,
    );

    let lat_data: Vec<u64> = node.latency_history.iter().copied().collect();
    let lat_last = lat_data.last().copied().unwrap_or(0);
    let lat_peak = lat_data.iter().copied().max().unwrap_or(0);
    let lat_inner = pane_with_right(
        frame,
        lat_area,
        "Max Turn Latency",
        Some(Line::styled(
            format!(" {} · peak {} ", format_us(lat_last), format_us(lat_peak)),
            palette.dim,
        )),
        false,
        palette,
    );
    frame.render_widget(
        Sparkline::default().data(&lat_data).style(palette.amber),
        lat_inner,
    );

    // Row 2: Interactive Stage Funnel & Admin Audit Log
    if bottom_row.width < SPLIT_WIDTH {
        match model.overview_focus {
            OverviewFocus::Stages => {
                draw_stage_funnel(frame, bottom_row, model, palette, mouse, areas);
            }
            OverviewFocus::Audit => {
                draw_audit_log(frame, bottom_row, model, palette, mouse, areas);
            }
        }
    } else {
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(48), Constraint::Percentage(52)])
                .areas(bottom_row);
        draw_stage_funnel(frame, left, model, palette, mouse, areas);
        draw_audit_log(frame, right, model, palette, mouse, areas);
    }
}

fn collect_alerts(model: &Model) -> Vec<(String, Tone, Screen)> {
    let mut alerts = Vec::new();
    let Some(node) = model.node() else {
        return alerts;
    };
    if let Some(s) = &node.summary
        && s.registry.quarantined_keys > 0
    {
        alerts.push((
            format!("{} quarantined", s.registry.quarantined_keys),
            Tone::Error,
            Screen::Actors,
        ));
    }
    if let Some(r) = &node.routes
        && !r.shadowed.is_empty()
    {
        alerts.push((
            format!("{} shadowed route(s)", r.shadowed.len()),
            Tone::Warn,
            Screen::Routes,
        ));
    }
    if let Some(d) = &node.durable {
        let total = d.unknown_effects.len() + d.exhausted_inboxes.len();
        if total > 0 {
            alerts.push((
                format!("{total} durable blocker(s)"),
                Tone::Error,
                Screen::Durable,
            ));
        }
    }
    if let Some(c) = &node.cluster {
        let degraded = c.peers.iter().filter(|p| p.state != "Alive").count();
        if degraded > 0 {
            alerts.push((
                format!("{degraded} degraded peer(s)"),
                Tone::Warn,
                Screen::Cluster,
            ));
        }
    }
    alerts
}

fn draw_alert_strip(
    frame: &mut Frame<'_>,
    area: Rect,
    alerts: &[(String, Tone, Screen)],
    palette: Palette,
    mouse: &mut MouseMap,
) {
    let mut spans = vec![
        Span::styled(" ALERTS ", palette.badge(Tone::Error)),
        Span::raw(" "),
    ];
    let mut col = spans.iter().map(Span::width).sum::<usize>();
    for (idx, (label, tone, target)) in alerts.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::raw("  "));
            col += 2;
        }
        let chip = format!("● {label} →");
        let w = Span::raw(chip.as_str()).width();
        mouse.text(area, col..(col + w), ClickAction::OverviewAlert(*target));
        spans.push(Span::styled(chip, palette.tone(*tone)));
        col += w;
    }
    frame.render_widget(Line::from(spans), area);
}

fn draw_kpi(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    value: &str,
    tone: Tone,
    palette: Palette,
) {
    let inner = pane(frame, area, title, false, palette);
    frame.render_widget(
        Paragraph::new(Line::styled(clean(value), palette.tone(tone))),
        inner,
    );
}

fn draw_stage_funnel(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.overview_focus == OverviewFocus::Stages;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusOverview(OverviewFocus::Stages),
    );
    mouse.scroll(area, ScrollPane::OverviewStages);

    let stages = model
        .node()
        .and_then(|n| n.summary.as_ref())
        .map(|s| s.registry.stages.clone())
        .unwrap_or_default();

    let inner = pane_with_right(
        frame,
        area,
        "Live Stage Funnel",
        Some(Line::styled(" Enter: filter actors ", palette.dim)),
        focused,
        palette,
    );
    if stages.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled("No stages projected yet.", palette.dim)),
            inner,
        );
        return;
    }

    let total_count: usize = stages.iter().map(|s| s.count).sum::<usize>().max(1);
    let range = model
        .overview_stages
        .viewport(stages.len(), inner.height, true);
    let bar_w = usize::from(inner.width).saturating_sub(28).clamp(6, 24);
    let mut chosen = None;

    for (row_area, idx) in inner.rows().zip(range.clone()) {
        let st = &stages[idx];
        let selected = focused && model.overview_stages.row == idx;
        if selected {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::OverviewStage(idx));
        let marker = if selected { "▸ " } else { "  " };
        let mut spans = vec![
            Span::styled(marker, palette.amber),
            Span::styled(format!("{:<16} ", clean(&st.stage)), palette.accent),
        ];
        spans.extend(progress_bar(
            st.count,
            total_count,
            bar_w,
            Tone::Accent,
            palette,
        ));
        spans.push(Span::styled(format!("  ({})", st.count), palette.dim));
        frame.render_widget(select(Line::from(spans), selected, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(
        frame,
        area,
        (stages.len(), range.start, inner.height),
        palette,
    );
}

fn draw_audit_log(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.overview_focus == OverviewFocus::Audit;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusOverview(OverviewFocus::Audit),
    );
    mouse.scroll(area, ScrollPane::OverviewAudit);

    let audit = model.node().map(|n| n.audit.clone()).unwrap_or_default();
    let inner = pane_with_right(
        frame,
        area,
        "Admin Audit Log",
        Some(Line::styled(" Enter: inspect target ", palette.dim)),
        focused,
        palette,
    );
    if audit.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "No admin mutations recorded yet.",
                palette.dim,
            )),
            inner,
        );
        return;
    }

    let len = audit.len();
    let range = model.overview_audit.viewport(len, inner.height, true);
    let mut chosen = None;

    for (row_area, idx) in inner.rows().zip(range.clone()) {
        let entry = &audit[len - 1 - idx];
        let selected = focused && model.overview_audit.row == idx;
        if selected {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::OverviewAudit(idx));
        let tone = match entry.outcome.as_str() {
            "ok" => Tone::Ok,
            "denied" | "conflict" => Tone::Warn,
            _ => Tone::Error,
        };
        let marker = if selected { "▸ " } else { "  " };
        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::styled(format!("#{} ", entry.seq), palette.dim),
            Span::styled(format!("[{}] ", entry.outcome), palette.tone(tone)),
            Span::raw(format!("{} ", clean(&entry.action))),
            Span::styled(clean(&entry.target), palette.accent),
            Span::styled(format!(" — {}", clean(&entry.detail)), palette.dim),
        ]);
        frame.render_widget(select(line, selected, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (len, range.start, inner.height), palette);
}
