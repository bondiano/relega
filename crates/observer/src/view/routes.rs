//! Routes & Live Heatmap screen: shadowed-route linter banner, selectable &
//! scrollable static route tree, and sortable live latency heatmap with
//! cross-entity jump into Actors.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use relega_inspect_wire::wire::RoutesResponse;

use super::Areas;
use super::actors::truncate;
use crate::kit::{
    Palette, Tone, clean, format_us, highlight, pane, pane_with_right, progress_bar, scrollbar,
    select,
};
use crate::model::{Model, RoutesFocus};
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
    let routes_opt = model.node().and_then(|n| n.routes.clone());
    let Some(routes) = routes_opt else {
        let inner = pane(frame, area, "Routes", true, palette);
        frame.render_widget(
            Paragraph::new(Line::styled("Loading routes topology…", palette.dim)),
            inner,
        );
        return;
    };

    let warn_h = if routes.shadowed.is_empty() {
        3
    } else {
        u16::try_from(routes.shadowed.len().min(5) + 2).unwrap_or(7)
    };
    let [linter_area, main_area] =
        Layout::vertical([Constraint::Length(warn_h), Constraint::Min(6)]).areas(area);

    // Shadow linter banner
    let linter_inner = pane(frame, linter_area, "Route Linter", false, palette);
    let warn_lines: Vec<Line<'static>> = if routes.shadowed.is_empty() {
        vec![Line::styled(
            "✓ No statically shadowed routes detected.",
            palette.green,
        )]
    } else {
        routes
            .shadowed
            .iter()
            .take(5)
            .map(|w| {
                Line::from(vec![
                    Span::styled(" SHADOWED ", palette.badge(Tone::Warn)),
                    Span::raw(" "),
                    Span::styled(
                        format!("#{} `{}`", w.shadowed_index, clean(&w.shadowed_path)),
                        palette.rose,
                    ),
                    Span::raw(format!(
                        " masked by #{} `{}` ",
                        w.earlier_index,
                        clean(&w.earlier_path)
                    )),
                    Span::styled(format!("({})", clean(&w.reason)), palette.dim),
                ])
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(warn_lines), linter_inner);

    if main_area.width < SPLIT_WIDTH {
        match model.routes_focus {
            RoutesFocus::Tree => {
                draw_route_tree(frame, main_area, model, &routes, palette, mouse, areas);
            }
            RoutesFocus::Heatmap => draw_heatmap(frame, main_area, model, palette, mouse, areas),
        }
    } else {
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(52), Constraint::Percentage(48)])
                .areas(main_area);
        draw_route_tree(frame, left, model, &routes, palette, mouse, areas);
        draw_heatmap(frame, right, model, palette, mouse, areas);
    }
}

fn draw_route_tree(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    routes: &RoutesResponse,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.routes_focus == RoutesFocus::Tree;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusRoutes(RoutesFocus::Tree),
    );
    mouse.scroll(area, ScrollPane::RoutesTree);

    let inner = pane_with_right(
        frame,
        area,
        &format!("Static Route Tree ({})", routes.routes.len()),
        Some(Line::styled(
            " G=guard A=auth C=catch O=opaque ",
            palette.dim,
        )),
        focused,
        palette,
    );
    if inner.height < 2 {
        return;
    }

    let [hdr_area, rows_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);
    let path_w = usize::from(inner.width).saturating_sub(28).clamp(12, 36);
    frame.render_widget(
        Line::styled(
            format!(
                "  {:<3} {:<path_w$} {:<11} {:<5} {:>3}",
                "#", "Path", "Stage", "Flags", "Lay"
            ),
            palette.accent,
        ),
        hdr_area,
    );

    let shadowed: Vec<usize> = routes.shadowed.iter().map(|w| w.shadowed_index).collect();
    let total = routes.routes.len();
    let range = model.routes_tree.viewport(total, rows_area.height, true);
    let mut chosen = None;

    for (row_area, idx) in rows_area.rows().zip(range.clone()) {
        let r = &routes.routes[idx];
        let selected = focused && model.routes_tree.row == idx;
        if selected {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectRoute(idx));

        let mut flags = String::new();
        if r.has_guard {
            flags.push('G');
        }
        if r.has_auth {
            flags.push('A');
        }
        if r.is_catch_all {
            flags.push('C');
        }
        if r.is_opaque {
            flags.push('O');
        }
        if flags.is_empty() {
            flags.push('-');
        }

        let display = if r.path.is_empty() {
            r.handler.as_str()
        } else {
            r.path.as_str()
        };
        let is_shadowed = shadowed.contains(&r.index);
        let path_style = if is_shadowed {
            palette.amber
        } else {
            Style::default()
        };
        let marker = if selected { "▸ " } else { "  " };
        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::styled(format!("{:<3} ", r.index), palette.dim),
            Span::styled(
                format!("{:<path_w$} ", truncate(&clean(display), path_w)),
                path_style,
            ),
            Span::styled(
                format!("{:<11} ", truncate(r.stage.as_deref().unwrap_or("*"), 11)),
                palette.dim,
            ),
            Span::styled(format!("{flags:<5} "), palette.cobalt),
            Span::styled(format!("{:>3}", r.layers), palette.dim),
        ]);
        frame.render_widget(select(line, selected, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (total, range.start, rows_area.height), palette);
}

fn draw_heatmap(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.routes_focus == RoutesFocus::Heatmap;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusRoutes(RoutesFocus::Heatmap),
    );
    mouse.scroll(area, ScrollPane::RoutesHeatmap);

    let sorted: Vec<_> = model.sorted_heatmap().into_iter().cloned().collect();
    let inner = pane_with_right(
        frame,
        area,
        "Live Route Heatmap",
        Some(Line::styled(
            format!(" sort:{} [s] · Enter: actors ", model.heatmap_sort.label()),
            palette.dim,
        )),
        focused,
        palette,
    );
    if inner.height < 2 {
        return;
    }

    let [hdr_area, rows_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);
    let show_bar = inner.width >= 54;
    let route_w = usize::from(inner.width)
        .saturating_sub(if show_bar { 42 } else { 29 })
        .clamp(10, 28);
    frame.render_widget(
        Line::styled(
            format!(
                "  {:<route_w$} {:>6} {:>4} {:>7} {:>7}",
                "Route", "Hits", "Err", "Avg", "Max"
            ),
            palette.accent,
        ),
        hdr_area,
    );

    if sorted.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled("No route hits recorded yet.", palette.dim)),
            rows_area,
        );
        return;
    }

    let max_hits = sorted
        .iter()
        .map(|h| usize::try_from(h.hits).unwrap_or(usize::MAX))
        .max()
        .unwrap_or(1)
        .max(1);
    let total = sorted.len();
    let range = model.routes_heatmap.viewport(total, rows_area.height, true);
    let mut chosen = None;

    for (row_area, idx) in rows_area.rows().zip(range.clone()) {
        let h = &sorted[idx];
        let selected = focused && model.routes_heatmap.row == idx;
        if selected {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectHeatmap(idx));

        let marker = if selected { "▸ " } else { "  " };
        let mut spans = vec![
            Span::styled(marker, palette.amber),
            Span::raw(format!(
                "{:<route_w$} ",
                truncate(&clean(&h.route), route_w)
            )),
            Span::styled(format!("{:>6} ", h.hits), palette.accent),
            Span::styled(
                format!("{:>4} ", h.errors),
                if h.errors > 0 {
                    palette.rose
                } else {
                    palette.dim
                },
            ),
            Span::styled(format!("{:>7} ", format_us(h.avg_exec_us)), palette.dim),
            Span::styled(format!("{:>7}", format_us(h.max_exec_us)), palette.amber),
        ];
        if show_bar {
            spans.push(Span::raw(" "));
            let hits_usize = usize::try_from(h.hits).unwrap_or(usize::MAX);
            let bar_tone = if h.errors > 0 { Tone::Warn } else { Tone::Ok };
            spans.extend(progress_bar(hits_usize, max_hits, 6, bar_tone, palette));
        }
        frame.render_widget(select(Line::from(spans), selected, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (total, range.start, rows_area.height), palette);
}
