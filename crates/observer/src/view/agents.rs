//! Durable AI Agents screen (`7:Agents`): active and HITL-paused agent runs,
//! step-by-step `ReAct` trace, token/cost budget gauges, direct HITL Approve/Reject
//! controls when `allow_mutations = true`, and attached MCP server health table.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use relega_inspect_wire::wire::{AgentRunSummaryWire, AgentsSnapshotWire};

use super::Areas;
use super::actors::truncate;
use crate::kit::{
    Palette, Tone, clean, highlight, pane, pane_with_right, progress_bar, scrollbar, select,
};
use crate::model::{AgentsFocus, Model};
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
    let snap_opt = model.node().and_then(|n| n.agents.clone());
    let Some(snap) = snap_opt else {
        let inner = pane(frame, area, "Durable AI Agents & MCP", true, palette);
        frame.render_widget(
            Paragraph::new(Line::styled(
                "No AgentInspectBackend attached to this node (attach via InspectHost::with_agent).",
                palette.dim,
            )),
            inner,
        );
        return;
    };

    let allow_mutations = model
        .node()
        .and_then(|n| n.summary.as_ref())
        .is_some_and(|s| s.allow_mutations);

    let [kpi_area, body_area] =
        Layout::vertical([Constraint::Length(3), Constraint::Min(8)]).areas(area);

    draw_kpi_bar(frame, kpi_area, &snap, allow_mutations, palette);

    if body_area.width < SPLIT_WIDTH {
        areas.detail = body_area;
        match model.agents_focus {
            AgentsFocus::Runs => {
                draw_runs_table(frame, body_area, model, &snap, palette, mouse, areas);
            }
            AgentsFocus::Trace => {
                draw_trace_panel(
                    frame,
                    body_area,
                    model,
                    &snap,
                    allow_mutations,
                    palette,
                    mouse,
                    areas,
                );
            }
            AgentsFocus::Mcp => {
                draw_mcp_table(frame, body_area, model, &snap, palette, mouse, areas);
            }
        }
        return;
    }

    let [left_area, right_area] =
        Layout::horizontal([Constraint::Percentage(46), Constraint::Percentage(54)])
            .areas(body_area);
    let [trace_area, mcp_area] =
        Layout::vertical([Constraint::Percentage(65), Constraint::Min(6)]).areas(right_area);
    areas.detail = trace_area;

    draw_runs_table(frame, left_area, model, &snap, palette, mouse, areas);
    draw_trace_panel(
        frame,
        trace_area,
        model,
        &snap,
        allow_mutations,
        palette,
        mouse,
        areas,
    );
    draw_mcp_table(frame, mcp_area, model, &snap, palette, mouse, areas);
}

fn draw_kpi_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    snap: &AgentsSnapshotWire,
    allow_mutations: bool,
    palette: Palette,
) {
    let inner = pane(frame, area, "Agents Fleet & Budgets", false, palette);
    let awaiting_hitl = snap
        .runs
        .iter()
        .filter(|r| r.pending_hitl.is_some() || r.status == "awaiting_approval")
        .count();
    let unknown = snap
        .runs
        .iter()
        .filter(|r| r.status == "blocked_by_unknown")
        .count();
    let total_tokens: u64 = snap
        .runs
        .iter()
        .map(|r| r.input_tokens.saturating_add(r.output_tokens))
        .sum();
    let total_cost_micro: u64 = snap.runs.iter().map(|r| r.cost_microdollars).sum();
    let mcp_ok = snap
        .mcp_servers
        .iter()
        .filter(|s| s.status == "connected")
        .count();

    let line = Line::from(vec![
        Span::styled("Runs ", palette.dim),
        Span::styled(format!("{}   ", snap.runs.len()), palette.accent),
        Span::styled("HITL Waiting ", palette.dim),
        Span::styled(
            format!("{awaiting_hitl}   "),
            if awaiting_hitl > 0 {
                palette.amber
            } else {
                palette.green
            },
        ),
        Span::styled("Unknown ", palette.dim),
        Span::styled(
            format!("{unknown}   "),
            if unknown > 0 {
                palette.rose
            } else {
                palette.dim
            },
        ),
        Span::styled("Tokens ", palette.dim),
        Span::raw(format!("{total_tokens}   ")),
        Span::styled("Cost ", palette.dim),
        Span::raw(format!(
            "${:.4}   ",
            f64::from(u32::try_from(total_cost_micro).unwrap_or(u32::MAX)) / 1_000_000.0
        )),
        Span::styled("MCP ", palette.dim),
        Span::styled(
            format!("{mcp_ok}/{}   ", snap.mcp_servers.len()),
            if mcp_ok == snap.mcp_servers.len() {
                palette.green
            } else {
                palette.amber
            },
        ),
        Span::styled(
            if allow_mutations {
                " HITL RW "
            } else {
                " HITL RO "
            },
            palette.badge(if allow_mutations {
                Tone::Warn
            } else {
                Tone::Ok
            }),
        ),
    ]);
    frame.render_widget(Paragraph::new(line), inner);
}

fn draw_runs_table(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    snap: &AgentsSnapshotWire,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.agents_focus == AgentsFocus::Runs;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusAgents(AgentsFocus::Runs),
    );
    mouse.scroll(area, ScrollPane::AgentsRuns);

    let inner = pane_with_right(
        frame,
        area,
        &format!("Agent Runs ({})", snap.runs.len()),
        Some(Line::styled(
            " a:approve · x:reject · f:fork · y:trace ",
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
    let id_w = usize::from(inner.width).saturating_sub(36).clamp(8, 22);
    frame.render_widget(
        Line::styled(
            format!(
                "  {:<id_w$} {:<11} {:>5} {:>7} {:>6}",
                "Run ID", "Status", "Steps", "Tokens", "HITL"
            ),
            palette.accent,
        ),
        hdr_area,
    );

    let total = snap.runs.len();
    if total == 0 {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "No active or recorded agent runs.",
                palette.dim,
            )),
            rows_area,
        );
        return;
    }

    let range = model.agents_runs.viewport(total, rows_area.height, true);
    let mut chosen = None;
    for (row_area, idx) in rows_area.rows().zip(range.clone()) {
        let run = &snap.runs[idx];
        let selected = model.agents_runs.row == idx;
        if selected && focused {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectAgentRun(idx));

        let tone = status_tone(&run.status);
        let tokens = run.input_tokens.saturating_add(run.output_tokens);
        let hitl_lbl = if run.pending_hitl.is_some() {
            "WAIT"
        } else {
            "—"
        };
        let marker = if selected { "▸ " } else { "  " };
        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::raw(format!("{:<id_w$} ", truncate(&clean(&run.run_id), id_w))),
            Span::styled(
                format!("{:<11} ", truncate(&run.status, 11)),
                palette.tone(tone),
            ),
            Span::styled(
                format!("{:>2}/{:<2} ", run.steps, run.max_steps),
                palette.dim,
            ),
            Span::raw(format!("{tokens:>7} ")),
            Span::styled(
                format!("{hitl_lbl:>6}"),
                if run.pending_hitl.is_some() {
                    palette.amber
                } else {
                    palette.dim
                },
            ),
        ]);
        frame.render_widget(select(line, selected && focused, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (total, range.start, rows_area.height), palette);
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "declarative ratatui renderer for selected run budget gauges, HITL approval banner, and ReAct step trace"
)]
fn draw_trace_panel(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    snap: &AgentsSnapshotWire,
    allow_mutations: bool,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.agents_focus == AgentsFocus::Trace;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusAgents(AgentsFocus::Trace),
    );
    mouse.scroll(area, ScrollPane::AgentsTrace);

    let Some(run) = snap.runs.get(model.agents_runs.row) else {
        let inner = pane(frame, area, "ReAct Trace & Budget", focused, palette);
        frame.render_widget(
            Paragraph::new(Line::styled(
                "Select an agent run to inspect its ReAct steps, token budget, and HITL gate.",
                palette.dim,
            )),
            inner,
        );
        return;
    };

    let title = format!(
        "ReAct Trace · {} ({})",
        clean(&run.run_id),
        clean(&run.model)
    );
    let inner = pane_with_right(
        frame,
        area,
        &title,
        Some(Line::styled(
            run.trace_id.as_deref().map_or_else(
                || String::from(" no trace_id "),
                |t| format!(" trace:{} ", truncate(t, 12)),
            ),
            palette.dim,
        )),
        focused,
        palette,
    );
    if inner.height < 5 {
        return;
    }

    let hitl_h = u16::from(run.pending_hitl.is_some()) * 3;
    let [budget_area, hitl_area, trace_hdr, trace_rows] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(hitl_h),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(inner);

    draw_run_budget(frame, budget_area, run, palette);

    if let Some(hitl) = &run.pending_hitl {
        let hint = if allow_mutations {
            "a:Approve  x:Reject"
        } else {
            "read-only node (enable allow_mutations)"
        };
        let hitl_lines = vec![
            Line::from(vec![
                Span::styled(" HITL PENDING ", palette.badge(Tone::Warn)),
                Span::raw(" "),
                Span::styled(clean(&hitl.tool_name), palette.accent),
                Span::styled(
                    format!(
                        " @rev{}  target={}  [{hint}]",
                        hitl.revision,
                        clean(&hitl.target)
                    ),
                    palette.amber,
                ),
            ]),
            Line::from(vec![
                Span::styled("Args: ", palette.dim),
                Span::raw(truncate(
                    &clean(&hitl.args_preview),
                    usize::from(hitl_area.width).saturating_sub(8),
                )),
            ]),
        ];
        frame.render_widget(Paragraph::new(hitl_lines), hitl_area);
    }

    let sum_w = usize::from(trace_rows.width)
        .saturating_sub(36)
        .clamp(10, 42);
    frame.render_widget(
        Line::styled(
            format!(
                "  {:<14} {:<6} {:<sum_w$} {:>7}",
                "Step ID", "Kind", "Summary", "Tokens"
            ),
            palette.accent,
        ),
        trace_hdr,
    );

    let total = run.trace.len();
    if total == 0 {
        frame.render_widget(
            Paragraph::new(Line::styled("No steps recorded yet.", palette.dim)),
            trace_rows,
        );
        return;
    }

    let range = model.agents_trace.viewport(total, trace_rows.height, true);
    let mut chosen = None;
    for (row_area, idx) in trace_rows.rows().zip(range.clone()) {
        let step = &run.trace[idx];
        let selected = model.agents_trace.row == idx;
        if selected && focused {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectAgentStep(idx));
        let step_tone = status_tone(&step.status);
        let tok = step.input_tokens.saturating_add(step.output_tokens);
        let marker = if selected { "▸ " } else { "  " };
        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::styled(
                format!("{:<14} ", truncate(&clean(&step.step_id), 14)),
                palette.dim,
            ),
            Span::styled(
                format!("{:<6} ", truncate(&step.kind, 6)),
                palette.tone(step_tone),
            ),
            Span::raw(format!(
                "{:<sum_w$} ",
                truncate(&clean(&step.summary), sum_w)
            )),
            Span::styled(format!("{tok:>7}"), palette.dim),
        ]);
        frame.render_widget(select(line, selected && focused, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(
        frame,
        area,
        (total, range.start, trace_rows.height),
        palette,
    );
}

fn draw_run_budget(frame: &mut Frame<'_>, area: Rect, run: &AgentRunSummaryWire, palette: Palette) {
    let used_tok = run.input_tokens.saturating_add(run.output_tokens);
    let max_tok = run.max_tokens.max(1);
    let max_cost = run.max_cost_microdollars.max(1);

    let mut steps_line = vec![Span::styled("Steps  ", palette.dim)];
    steps_line.extend(progress_bar(
        run.steps as usize,
        run.max_steps.max(1) as usize,
        14,
        Tone::Accent,
        palette,
    ));
    steps_line.push(Span::styled(
        format!(
            " {}/{}   Actor: {}",
            run.steps,
            run.max_steps,
            clean(&run.actor_key)
        ),
        palette.dim,
    ));

    let mut tok_line = vec![Span::styled("Tokens ", palette.dim)];
    tok_line.extend(progress_bar(
        usize::try_from(used_tok).unwrap_or(usize::MAX),
        usize::try_from(max_tok).unwrap_or(usize::MAX),
        14,
        if used_tok.saturating_mul(10) >= max_tok.saturating_mul(8) {
            Tone::Warn
        } else {
            Tone::Ok
        },
        palette,
    ));
    tok_line.push(Span::styled(
        format!(
            " {used_tok}/{max_tok} (in {} / out {})",
            run.input_tokens, run.output_tokens
        ),
        palette.dim,
    ));

    let mut cost_line = vec![Span::styled("Budget ", palette.dim)];
    cost_line.extend(progress_bar(
        usize::try_from(run.cost_microdollars).unwrap_or(usize::MAX),
        usize::try_from(max_cost).unwrap_or(usize::MAX),
        14,
        Tone::Ok,
        palette,
    ));
    cost_line.push(Span::styled(
        format!(
            " ${:.4}/${:.4}",
            f64::from(u32::try_from(run.cost_microdollars).unwrap_or(u32::MAX)) / 1_000_000.0,
            f64::from(u32::try_from(max_cost).unwrap_or(u32::MAX)) / 1_000_000.0
        ),
        palette.dim,
    ));

    frame.render_widget(
        Paragraph::new(vec![
            Line::from(steps_line),
            Line::from(tok_line),
            Line::from(cost_line),
        ]),
        area,
    );
}

fn draw_mcp_table(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    snap: &AgentsSnapshotWire,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.agents_focus == AgentsFocus::Mcp;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusAgents(AgentsFocus::Mcp),
    );
    mouse.scroll(area, ScrollPane::AgentsMcp);

    let inner = pane(
        frame,
        area,
        &format!("MCP Servers ({})", snap.mcp_servers.len()),
        focused,
        palette,
    );
    if inner.height < 2 {
        return;
    }

    let [hdr_area, rows_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);
    frame.render_widget(
        Line::styled(
            format!(
                "  {:<16} {:<16} {:<12} {:>6} {:>10}",
                "Server", "Transport", "Status", "Tools", "HITL-Gated"
            ),
            palette.accent,
        ),
        hdr_area,
    );

    let total = snap.mcp_servers.len();
    if total == 0 {
        frame.render_widget(
            Paragraph::new(Line::styled("No MCP servers connected.", palette.dim)),
            rows_area,
        );
        return;
    }

    let range = model.agents_mcp.viewport(total, rows_area.height, true);
    let mut chosen = None;
    for (row_area, idx) in rows_area.rows().zip(range.clone()) {
        let srv = &snap.mcp_servers[idx];
        let selected = model.agents_mcp.row == idx;
        if selected && focused {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectMcpServer(idx));
        let tone = if srv.status == "connected" {
            Tone::Ok
        } else if srv.status == "degraded" {
            Tone::Warn
        } else {
            Tone::Error
        };
        let marker = if selected { "▸ " } else { "  " };
        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::raw(format!("{:<16} ", truncate(&clean(&srv.name), 16))),
            Span::styled(
                format!("{:<16} ", truncate(&srv.transport, 16)),
                palette.dim,
            ),
            Span::styled(
                format!("{:<12} ", truncate(&srv.status, 12)),
                palette.tone(tone),
            ),
            Span::raw(format!("{:>6} ", srv.tools_count)),
            Span::styled(format!("{:>10}", srv.hitl_gated_tools), palette.amber),
        ]);
        frame.render_widget(select(line, selected && focused, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (total, range.start, rows_area.height), palette);
}

fn status_tone(status: &str) -> Tone {
    match status {
        "completed" | "approved" | "connected" => Tone::Ok,
        "awaiting_approval" | "pending" | "running" => Tone::Warn,
        "blocked_by_unknown" | "failed" | "budget_exceeded" | "rejected" => Tone::Error,
        _ => Tone::Muted,
    }
}
