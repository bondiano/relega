//! Actors screen: sortable/filterable live actors table paired with a
//! focusable, scrollable syntax-highlighted JSON state viewer and Flight
//! Recorder turn history. Adapts cleanly to narrow terminals.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::Areas;
use crate::kit::{
    Palette, Tone, clean, format_us, highlight, highlight_json, pane, pane_with_right, scrollbar,
    select,
};
use crate::model::{ActorsFocus, Model};
use crate::mouse::{ClickAction, MouseMap, ScrollPane};

const SPLIT_WIDTH: u16 = 96;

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
        match model.actors_focus {
            ActorsFocus::List => draw_actor_table(frame, area, model, palette, mouse, areas),
            ActorsFocus::State | ActorsFocus::Recorder => {
                draw_actor_detail(frame, area, model, palette, mouse, areas);
            }
        }
        return;
    }

    let [left, right] =
        Layout::horizontal([Constraint::Percentage(49), Constraint::Percentage(51)]).areas(area);
    areas.detail = right;

    draw_actor_table(frame, left, model, palette, mouse, areas);
    draw_actor_detail(frame, right, model, palette, mouse, areas);
}

fn draw_actor_table(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.actors_focus == ActorsFocus::List;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusActors(ActorsFocus::List),
    );
    mouse.scroll(area, ScrollPane::ActorsList);

    let search = if model.actor_search.is_empty() {
        "*"
    } else {
        model.actor_search.as_str()
    };
    let actors_opt = model.node().and_then(|n| n.actors.clone());
    let count_str = actors_opt.as_ref().map_or_else(
        || String::from("…"),
        |list| format!("{}/{}", list.actors.len(), list.total),
    );
    let title = format!("Actors ({count_str})");
    let right = Line::styled(
        format!(
            " sort:{} · filter:{} · q:{} ",
            model.actor_sort.as_query(),
            model.actor_filter.label(),
            clean(search)
        ),
        palette.dim,
    );
    let inner = pane_with_right(frame, area, &title, Some(right), focused, palette);
    if inner.height < 2 {
        return;
    }

    let Some(list) = actors_opt else {
        frame.render_widget(
            Paragraph::new(Line::styled("Loading actors…", palette.dim)),
            inner,
        );
        return;
    };

    let [hdr_area, rows_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);

    let key_w = usize::from(inner.width).saturating_sub(42).clamp(12, 26);
    let hdr = Line::styled(
        format!(
            "  {:<key_w$} {:<12} {:>5} {:>5} {:>3} {:>7} {:<4}",
            "Key", "Stage", "Q", "Turns", "Err", "Last", "Stat"
        ),
        palette.accent,
    );
    frame.render_widget(hdr, hdr_area);

    if list.actors.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled("No actors match current filter.", palette.dim)),
            rows_area,
        );
        return;
    }

    let total = list.actors.len();
    let range = model.actors_list.viewport(total, rows_area.height, true);
    let mut chosen = None;

    for (row_area, idx) in rows_area.rows().zip(range.clone()) {
        let actor = &list.actors[idx];
        let selected = model.actors_list.row == idx;
        if selected && focused {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectActor(idx));

        let (status_label, status_tone) = if actor.quarantined_remaining_ms.is_some() {
            ("QUAR", Tone::Error)
        } else if actor.current_turn_elapsed_ms.is_some() {
            ("BUSY", Tone::Warn)
        } else if actor.active_wait_attempt.is_some() {
            ("WAIT", Tone::Accent)
        } else {
            ("IDLE", Tone::Ok)
        };
        let marker = if selected { "▸ " } else { "  " };
        let key_txt = truncate(&clean(&actor.key), key_w);
        let stage_txt = truncate(actor.stage_name.as_deref().unwrap_or("-"), 12);
        let q_txt = format!("{}/{}", actor.mailbox_len, actor.mailbox_capacity);
        let errs = actor.errors_total + actor.panics_total;
        let lat_txt = format_us(actor.last_turn_us);

        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::raw(format!("{key_txt:<key_w$} ")),
            Span::styled(format!("{stage_txt:<12} "), palette.dim),
            Span::raw(format!("{q_txt:>5} {:>5} ", actor.turns_total)),
            Span::styled(
                format!("{errs:>3} "),
                if errs > 0 { palette.rose } else { palette.dim },
            ),
            Span::styled(format!("{lat_txt:>7} "), palette.dim),
            Span::styled(format!("{status_label:<4}"), palette.tone(status_tone)),
        ]);
        frame.render_widget(select(line, selected && focused, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (total, range.start, rows_area.height), palette);
}

#[expect(
    clippy::too_many_lines,
    reason = "declarative layout for actor metadata, syntax-highlighted JSON state, and Flight Recorder table"
)]
fn draw_actor_detail(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let detail_opt = model.node().and_then(|n| n.actor_detail.clone());
    let Some(detail) = detail_opt else {
        let inner = pane(frame, area, "Actor Inspector", false, palette);
        frame.render_widget(
            Paragraph::new(Line::styled(
                "Select an actor row with ↑/↓ or click to inspect redacted JSON state & Flight Recorder.",
                palette.dim,
            )),
            inner,
        );
        return;
    };

    let [meta_area, state_area, rec_area] = Layout::vertical([
        Constraint::Length(4),
        Constraint::Percentage(48),
        Constraint::Min(6),
    ])
    .areas(area);

    // Metadata strip
    let a = &detail.actor;
    let meta_inner = pane(frame, meta_area, "Actor Metadata", false, palette);
    let meta_lines = vec![
        Line::from(vec![
            Span::styled(clean(&a.key), palette.accent),
            Span::styled(format!("  rev {}", a.revision), palette.amber),
            Span::styled(
                format!("  stage {}", a.stage_name.as_deref().unwrap_or("<none>")),
                palette.green,
            ),
            Span::styled(
                format!("  q {}/{}", a.mailbox_len, a.mailbox_capacity),
                palette.dim,
            ),
            Span::styled(
                format!(
                    "  wait {}",
                    a.active_wait_attempt
                        .map_or_else(|| String::from("-"), |id| format!("#{id}"))
                ),
                palette.dim,
            ),
        ]),
        Line::from(vec![
            Span::styled("Route ", palette.dim),
            Span::styled(a.current_route.as_deref().unwrap_or("-"), palette.amber),
            Span::styled(
                format!(
                    "   turns {} (err {}, panic {}, restarts {})   exec {} · wait {}",
                    a.turns_total,
                    a.errors_total,
                    a.panics_total,
                    a.restarts_in_window,
                    format_us(a.last_turn_us),
                    format_us(a.last_queue_wait_us)
                ),
                palette.dim,
            ),
        ]),
    ];
    frame.render_widget(Paragraph::new(meta_lines), meta_inner);

    // State JSON pane (syntax-highlighted + scrollable + copyable)
    let state_focused = model.actors_focus == ActorsFocus::State;
    mouse.click(
        Rect::new(state_area.x, state_area.y, state_area.width, 1),
        ClickAction::FocusActors(ActorsFocus::State),
    );
    mouse.click(state_area, ClickAction::FocusActors(ActorsFocus::State));
    mouse.scroll(state_area, ScrollPane::ActorsState);

    let state_right = if detail.state_editable {
        Line::styled(" p:edit · e:$EDITOR · R:reset · y:copy ", palette.dim)
    } else {
        Line::styled(" read-only · y:copy ", palette.dim)
    };
    let state_inner = pane_with_right(
        frame,
        state_area,
        &format!("State JSON · rev {}", a.revision),
        Some(state_right),
        state_focused,
        palette,
    );
    let state_json =
        serde_json::to_string_pretty(&detail.state).unwrap_or_else(|_| String::from("null"));
    let highlighted = highlight_json(&state_json, palette);
    let total_json = highlighted.len();
    let range = model
        .actors_state
        .viewport(total_json, state_inner.height, false);
    let visible_lines: Vec<Line<'static>> = highlighted
        .into_iter()
        .skip(range.start)
        .take(range.len())
        .collect();
    frame.render_widget(
        Paragraph::new(visible_lines).scroll((0, model.actors_state.column)),
        state_inner,
    );
    scrollbar(
        frame,
        state_area,
        (total_json, range.start, state_inner.height),
        palette,
    );

    // Flight Recorder pane (latest first, selectable + cross-link to Routes)
    let rec_focused = model.actors_focus == ActorsFocus::Recorder;
    mouse.click(
        Rect::new(rec_area.x, rec_area.y, rec_area.width, 1),
        ClickAction::FocusActors(ActorsFocus::Recorder),
    );
    mouse.scroll(rec_area, ScrollPane::ActorsRecorder);

    let rec_inner = pane_with_right(
        frame,
        rec_area,
        &format!("Flight Recorder ({})", detail.flight_recorder.len()),
        Some(Line::styled(
            " Enter: route · x:repro · y:trace/copy ",
            palette.dim,
        )),
        rec_focused,
        palette,
    );
    if rec_inner.height < 2 {
        return;
    }

    let [rec_hdr, rec_rows] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(rec_inner);
    let route_w = usize::from(rec_inner.width).saturating_sub(49).clamp(8, 22);
    frame.render_widget(
        Line::styled(
            format!(
                "  {:<4} {:<route_w$} {:<11} {:<10} {:<8} {:>7}",
                "#", "Route", "Outcome", "Stage", "Trace", "Exec"
            ),
            palette.accent,
        ),
        rec_hdr,
    );

    let len = detail.flight_recorder.len();
    if len == 0 {
        frame.render_widget(
            Paragraph::new(Line::styled("No turn records captured yet.", palette.dim)),
            rec_rows,
        );
        return;
    }

    let range = model.actors_recorder.viewport(len, rec_rows.height, true);
    let mut chosen_rec = None;
    for (row_area, idx) in rec_rows.rows().zip(range.clone()) {
        let rec = &detail.flight_recorder[len - 1 - idx];
        let selected = rec_focused && model.actors_recorder.row == idx;
        if selected {
            chosen_rec = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectRecorder(idx));
        let outcome_tone = if rec.error_kind.is_some() {
            Tone::Error
        } else if rec.admin_edit || rec.injected {
            Tone::Warn
        } else {
            Tone::Ok
        };
        let stage_txt = match (&rec.stage_before, &rec.stage_after) {
            (Some(b), Some(after)) if b != after => format!("{b}→{after}"),
            (_, Some(after)) => after.clone(),
            _ => String::from("-"),
        };
        let route_txt = truncate(rec.route_path.as_deref().unwrap_or("-"), route_w);
        let stage_short = truncate(&stage_txt, 10);
        let outcome_short = truncate(&rec.outcome, 11);
        let trace_short = rec
            .trace_id
            .as_deref()
            .map_or_else(|| String::from("-"), |tid| tid.chars().take(8).collect());
        let marker = if selected { "▸ " } else { "  " };

        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::styled(format!("{:<4} ", rec.seq), palette.dim),
            Span::raw(format!("{route_txt:<route_w$} ")),
            Span::styled(format!("{outcome_short:<11} "), palette.tone(outcome_tone)),
            Span::styled(format!("{stage_short:<10} "), palette.dim),
            Span::styled(format!("{trace_short:<8} "), palette.accent),
            Span::styled(format!("{:>7}", format_us(rec.exec_us)), Style::default()),
        ]);
        frame.render_widget(select(line, selected, palette), row_area);
    }

    highlight(frame, chosen_rec, palette);
    scrollbar(
        frame,
        rec_area,
        (len, range.start, rec_rows.height),
        palette,
    );
}

pub(super) fn truncate(input: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = input.chars().count();
    if count <= max_chars {
        input.to_owned()
    } else if max_chars == 1 {
        String::from("…")
    } else {
        let mut out: String = input.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    }
}
