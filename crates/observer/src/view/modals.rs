//! Centered overlay modals for Help, Search, Add Node, scrollable JSON State
//! Editor, Synthetic Event Injection, Durable Reconciliation, Rust Reproducer,
//! and Confirmation Dialogs.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Wrap};
use relega_inspect_wire::wire::PatchMode;

use crate::kit::{
    Palette, Tone, centered_rect, clean, highlight, highlight_json_line, highlight_rust_line, pane,
    pane_with_right, scrollbar, select,
};
use crate::model::{AddNodeField, Modal, SearchTarget};
use crate::mouse::{ClickAction, MouseMap, ScrollPane};

/// Draw the active non-palette overlay modal and return its popup [`Rect`].
#[expect(
    clippy::too_many_lines,
    reason = "declarative modal overlay renderer across all interactive dialog variants"
)]
pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    modal: &mut Modal,
    palette: Palette,
    mouse: &mut MouseMap,
) -> Rect {
    match modal {
        Modal::Help { scroll } => {
            let popup = centered_rect(72, 76, area);
            frame.render_widget(Clear, popup);
            mouse.scroll(popup, ScrollPane::Modal);
            let inner = pane_with_right(
                frame,
                popup,
                "Keyboard Shortcuts",
                Some(Line::styled(" ↑↓ scroll · Esc close ", palette.dim)),
                true,
                palette,
            );
            let lines = help_lines(palette);
            let total = lines.len();
            let range = scroll.viewport(total, inner.height, false);
            let visible: Vec<Line<'static>> = lines
                .into_iter()
                .skip(range.start)
                .take(range.len())
                .collect();
            frame.render_widget(Paragraph::new(visible), inner);
            scrollbar(frame, popup, (total, range.start, inner.height), palette);
            popup
        }
        Modal::Search { target, buffer } => {
            let popup = centered_rect(58, 20, area);
            frame.render_widget(Clear, popup);
            let title = match target {
                SearchTarget::Tap => "Filter Live Tap",
                SearchTarget::Actors => "Search Actors (key / stage / route)",
            };
            let inner = pane_with_right(
                frame,
                popup,
                title,
                Some(Line::styled(" Enter apply · Esc cancel ", palette.dim)),
                true,
                palette,
            );
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("/ ", palette.accent),
                    Span::raw(clean(buffer)),
                    Span::styled("▏", palette.amber),
                ])),
                inner,
            );
            popup
        }
        Modal::AddNode {
            url,
            token,
            field,
            error,
        } => {
            let popup = centered_rect(64, 34, area);
            frame.render_widget(Clear, popup);
            let inner = pane_with_right(
                frame,
                popup,
                "Add Inspect Node",
                Some(Line::styled(
                    " Tab field · Enter connect · Esc cancel ",
                    palette.dim,
                )),
                true,
                palette,
            );
            let url_active = *field == AddNodeField::Url;
            let token_active = *field == AddNodeField::Token;
            let masked_token = if token.is_empty() {
                String::new()
            } else {
                "•".repeat(token.chars().count())
            };
            let mut lines = vec![
                Line::styled(
                    "Connect to any HTTP URL (http://127.0.0.1:9091) or Unix socket (/tmp/inspect.sock).",
                    palette.dim,
                ),
                Line::default(),
                Line::from(vec![
                    Span::styled(
                        if url_active {
                            "▸ Endpoint: "
                        } else {
                            "  Endpoint: "
                        },
                        if url_active {
                            palette.accent
                        } else {
                            palette.dim
                        },
                    ),
                    Span::raw(clean(url)),
                    if url_active {
                        Span::styled("▏", palette.amber)
                    } else {
                        Span::raw("")
                    },
                ]),
                Line::from(vec![
                    Span::styled(
                        if token_active {
                            "▸ Token:    "
                        } else {
                            "  Token:    "
                        },
                        if token_active {
                            palette.accent
                        } else {
                            palette.dim
                        },
                    ),
                    Span::raw(masked_token),
                    if token_active {
                        Span::styled("▏", palette.amber)
                    } else {
                        Span::raw("")
                    },
                ]),
                Line::default(),
            ];
            if let Some(err) = error {
                lines.push(Line::styled(format!("Error: {}", clean(err)), palette.rose));
            } else {
                lines.push(Line::styled(
                    "Stored in memory for this session only (not written to disk).",
                    palette.dim,
                ));
            }
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
            popup
        }
        Modal::Confirm { title, prompt, .. } => {
            let popup = centered_rect(56, 24, area);
            frame.render_widget(Clear, popup);
            let inner = pane(frame, popup, title, true, palette);
            let [msg_area, btn_area] =
                Layout::vertical([Constraint::Min(2), Constraint::Length(1)]).areas(inner);
            frame.render_widget(
                Paragraph::new(clean(prompt)).wrap(Wrap { trim: true }),
                msg_area,
            );
            let yes_txt = " [y / Enter] Confirm ";
            let no_txt = " [n / Esc] Cancel ";
            let yes_w = Span::raw(yes_txt).width();
            let no_w = Span::raw(no_txt).width();
            mouse.text(btn_area, 0..yes_w, ClickAction::ConfirmYes);
            mouse.text(
                btn_area,
                (yes_w + 3)..(yes_w + 3 + no_w),
                ClickAction::CloseModal,
            );
            frame.render_widget(
                Line::from(vec![
                    Span::styled(yes_txt, palette.badge(Tone::Warn)),
                    Span::raw("   "),
                    Span::styled(no_txt, palette.dim),
                ]),
                btn_area,
            );
            popup
        }
        Modal::Reconcile { effect, selected } => {
            let popup = centered_rect(64, 34, area);
            frame.render_widget(Clear, popup);
            let title = format!(
                "Reconcile {}:{}:{}",
                effect.id.address, effect.id.seq, effect.id.index
            );
            let inner = pane_with_right(
                frame,
                popup,
                &title,
                Some(Line::styled(" Enter apply · Esc cancel ", palette.dim)),
                true,
                palette,
            );
            let options = [
                (
                    "ConfirmDelivered",
                    "Receiver confirmed delivery — unblock dependent effects",
                ),
                (
                    "RequeuePending",
                    "Verified absent at receiver — reset to Pending for resend",
                ),
                (
                    "MarkFailed",
                    "Mark permanently Failed — unblock subsequent effects",
                ),
            ];
            let mut chosen = None;
            for (row_area, (idx, (name, desc))) in inner.rows().zip(options.iter().enumerate()) {
                let is_sel = idx == *selected;
                if is_sel {
                    chosen = Some(row_area);
                }
                mouse.click(row_area, ClickAction::ReconcileOption(idx));
                let marker = if is_sel { "▸ " } else { "  " };
                let line = Line::from(vec![
                    Span::styled(marker, palette.amber),
                    Span::styled(format!("{name:<18} "), palette.accent),
                    Span::styled(*desc, palette.dim),
                ]);
                frame.render_widget(select(line, is_sel, palette), row_area);
            }
            highlight(frame, chosen, palette);
            popup
        }
        Modal::Reproducer {
            title,
            code,
            scroll,
        } => {
            let popup = centered_rect(84, 82, area);
            frame.render_widget(Clear, popup);
            mouse.scroll(popup, ScrollPane::Modal);
            let inner = pane_with_right(
                frame,
                popup,
                title,
                Some(Line::styled(
                    " ↑↓ scroll · y copy · Esc close ",
                    palette.dim,
                )),
                true,
                palette,
            );
            let lines: Vec<Line<'static>> = code
                .lines()
                .map(|line| highlight_rust_line(line, palette))
                .collect();
            let total = lines.len();
            let range = scroll.viewport(total, inner.height, false);
            let visible: Vec<Line<'static>> = lines
                .into_iter()
                .skip(range.start)
                .take(range.len())
                .collect();
            frame.render_widget(Paragraph::new(visible).scroll((0, scroll.column)), inner);
            scrollbar(frame, popup, (total, range.start, inner.height), palette);
            popup
        }
        Modal::InjectEvent {
            key,
            buffer,
            high_priority,
            validation_error,
        } => {
            let popup = centered_rect(70, 32, area);
            frame.render_widget(Clear, popup);
            let inner = pane_with_right(
                frame,
                popup,
                "Inject Synthetic Event",
                Some(Line::styled(
                    " Enter send · Tab prio · Esc cancel ",
                    palette.dim,
                )),
                true,
                palette,
            );
            let (prio_label, prio_tone) = if *high_priority {
                (" HIGH ", Tone::Warn)
            } else {
                (" NORMAL ", Tone::Ok)
            };
            let status_line = match validation_error {
                Some(err) => Line::styled(format!("Invalid JSON: {}", clean(err)), palette.rose),
                None => Line::styled(
                    "✓ Valid JSON — press Enter to inject into actor mailbox",
                    palette.green,
                ),
            };
            let mut input_line = highlight_json_line(buffer, palette);
            input_line.spans.push(Span::styled("▏", palette.amber));
            let lines = vec![
                Line::from(vec![
                    Span::styled("Target ", palette.dim),
                    Span::styled(clean(key), palette.accent),
                    Span::styled("   Priority ", palette.dim),
                    Span::styled(prio_label, palette.badge(prio_tone)),
                ]),
                Line::default(),
                input_line,
                Line::default(),
                status_line,
            ];
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
            popup
        }
        Modal::StateEditor {
            key,
            revision,
            lines,
            row,
            col,
            scroll_top,
            scroll_left,
            mode,
            validation_error,
        } => {
            let popup = centered_rect(80, 82, area);
            frame.render_widget(Clear, popup);
            mouse.scroll(popup, ScrollPane::Modal);

            let [editor_area, status_area] =
                Layout::vertical([Constraint::Min(6), Constraint::Length(3)]).areas(popup);

            let mode_str = match mode {
                PatchMode::Replace => "REPLACE",
                PatchMode::Merge => "MERGE (RFC 7396)",
            };
            let title = format!(
                "State Editor · {} (rev {}) [{mode_str}]",
                clean(key),
                revision
            );
            let inner = pane_with_right(
                frame,
                editor_area,
                &title,
                Some(Line::styled(
                    " Ctrl+S save · Ctrl+M mode · Ctrl+F format · Esc cancel ",
                    palette.dim,
                )),
                true,
                palette,
            );

            let visible_rows = usize::from(inner.height.max(1));
            if *row >= scroll_top.saturating_add(visible_rows) {
                *scroll_top = row.saturating_add(1).saturating_sub(visible_rows);
            }
            if *row < *scroll_top {
                *scroll_top = *row;
            }
            let text_width = usize::from(inner.width).saturating_sub(7).max(8);
            if *col >= scroll_left.saturating_add(text_width) {
                *scroll_left = col.saturating_add(1).saturating_sub(text_width);
            }
            if *col < *scroll_left {
                *scroll_left = *col;
            }

            let end = (*scroll_top + visible_rows).min(lines.len());
            let mut rendered = Vec::with_capacity(end.saturating_sub(*scroll_top));
            for (r_idx, text) in lines.iter().enumerate().take(end).skip(*scroll_top) {
                if r_idx == *row {
                    let chars: Vec<char> = text.chars().collect();
                    let view_start = (*scroll_left).min(chars.len());
                    let rel_col = col.saturating_sub(view_start).min(chars.len() - view_start);
                    let before: String = chars[view_start..view_start + rel_col].iter().collect();
                    let after: String = chars[view_start + rel_col..].iter().collect();
                    let mut spans =
                        vec![Span::styled(format!("{:>3} │ ", r_idx + 1), palette.accent)];
                    spans.extend(highlight_json_line(&before, palette).spans);
                    spans.push(Span::styled("█", palette.amber));
                    spans.extend(highlight_json_line(&after, palette).spans);
                    rendered.push(Line::from(spans));
                } else {
                    let sliced: String = text.chars().skip(*scroll_left).collect();
                    let mut spans = vec![Span::styled(format!("{:>3} │ ", r_idx + 1), palette.dim)];
                    spans.extend(highlight_json_line(&sliced, palette).spans);
                    rendered.push(Line::from(spans));
                }
            }
            frame.render_widget(Paragraph::new(rendered), inner);
            scrollbar(
                frame,
                editor_area,
                (lines.len(), *scroll_top, inner.height),
                palette,
            );

            let status_inner = pane_with_right(
                frame,
                status_area,
                "Validation",
                Some(Line::styled(
                    format!(
                        " Ln {}, Col {} · {} lines ",
                        *row + 1,
                        *col + 1,
                        lines.len()
                    ),
                    palette.dim,
                )),
                false,
                palette,
            );
            let footer_line = match validation_error {
                Some(err) => Line::styled(format!("JSON Error: {}", clean(err)), palette.rose),
                None => Line::styled(
                    "✓ Valid JSON — Ctrl+S commits with optimistic expected_revision",
                    palette.green,
                ),
            };
            frame.render_widget(Paragraph::new(footer_line), status_inner);
            popup
        }
        Modal::ReconfigureVoters {
            shard,
            current_voters,
            known_peers,
            buffer,
            error,
        } => {
            let popup = centered_rect(68, 36, area);
            frame.render_widget(Clear, popup);
            let title = format!("Reconfigure Voters · Shard {shard}");
            let inner = pane_with_right(
                frame,
                popup,
                &title,
                Some(Line::styled(" Enter confirm · Esc cancel ", palette.dim)),
                true,
                palette,
            );
            let current_str = current_voters
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let peers_str = known_peers
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let status_line = match error {
                Some(err) => Line::styled(format!("Error: {}", clean(err)), palette.rose),
                None => Line::styled(
                    "Runs two-phase Joint Consensus (ReconfigureJoint -> ReconfigureFinalize).",
                    palette.dim,
                ),
            };
            let lines = vec![
                Line::from(vec![
                    Span::styled("Current voters: ", palette.dim),
                    Span::styled(current_str, palette.accent),
                ]),
                Line::from(vec![
                    Span::styled("Known SWIM peers: ", palette.dim),
                    Span::styled(peers_str, palette.green),
                ]),
                Line::default(),
                Line::from(vec![
                    Span::styled("▸ Target voters: ", palette.accent),
                    Span::raw(clean(buffer)),
                    Span::styled("▏", palette.amber),
                ]),
                Line::default(),
                status_line,
            ];
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
            popup
        }
        Modal::CommandPalette { .. } => centered_rect(72, 68, area),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "complete keyboard shortcut reference across all 8 observer screens"
)]
fn help_lines(palette: Palette) -> Vec<Line<'static>> {
    let heading = |name: &'static str| Line::styled(name, palette.accent);
    let row = |keys: &'static str, desc: &'static str| {
        Line::from(vec![
            Span::styled(format!("  {keys:<22}"), palette.amber),
            Span::raw(desc),
        ])
    };
    vec![
        heading("Global & Navigation"),
        row(
            "0 / Esc / ◆ RELEGA",
            "Open or return to the Hub launcher menu",
        ),
        row(
            "1..8 / header click",
            "Switch to Overview, Actors, Routes, Durable, Cluster, Tap, Agents, Channels",
        ),
        row(
            "Ctrl+P / :",
            "Open universal fuzzy Command Palette (screens, nodes, actors, routes, actions)",
        ),
        row(
            "Tab / Shift+Tab",
            "Switch focus between panes inside the current screen",
        ),
        row(
            "Backspace",
            "Return to previous location in navigation history",
        ),
        row("[ / ]", "Switch active connected node"),
        row(
            "j/k, ↑/↓, PgUp/PgDn",
            "Move selection or scroll focused pane (mouse wheel also works)",
        ),
        row(
            "y",
            "Copy focused value (JSON state, payload, route, key) via OSC 52",
        ),
        row("r", "Force immediate refresh of the active node"),
        row("q / Ctrl+C", "Quit relega-observer"),
        Line::default(),
        heading("Hub Menu"),
        row("Enter", "Open selected section or switch to selected node"),
        row(
            "a / +",
            "Add a new HTTP URL or Unix domain socket inspect node",
        ),
        row("d", "Launch or stop the live in-process Demo sandbox"),
        row("x / Delete", "Remove selected node from session list"),
        row("m", "Toggle tachyonfx transition animations"),
        Line::default(),
        heading("Actors Screen"),
        row(
            "s / f / /",
            "Cycle sort column / filter preset / substring search",
        ),
        row(
            "p",
            "Open scrollable syntax-highlighted JSON State Editor (Ctrl+S, Ctrl+M, Ctrl+F)",
        ),
        row(
            "e",
            "Edit actor JSON state in external $EDITOR (optimistic revision)",
        ),
        row("i", "Inject synthetic JSON event into actor mailbox"),
        row("t", "Jump to targeted Live SSE Tap for selected actor"),
        row(
            "x",
            "Preview syntax-highlighted Rust reproducer (press y to copy)",
        ),
        row(
            "R / E / U / c",
            "Reset state / Evict / Unquarantine / Cancel short wait",
        ),
        Line::default(),
        heading("Routes, Durable, Cluster & Live Tap"),
        row(
            "Routes: s / Enter",
            "Cycle heatmap sort / jump to Actors filtered by route",
        ),
        row(
            "Durable: r / y / c",
            "Reconcile Unknown effect / Retry exhausted head / Copy error",
        ),
        row(
            "Cluster: C / D / V / S / x / a",
            "Compact / Drain-Undrain / Reconfigure voters / Sync / Reproducer / Connect peer",
        ),
        row(
            "Tap: Space / g / G",
            "Pause stream / Global events / Jump to tail & resume LIVE follow (y copies trace_id)",
        ),
        row(
            "Agents: a / x / y",
            "Approve / Reject pending HITL tool call (RW mode) / Copy OTel trace_id",
        ),
        row(
            "Channels: Enter / y",
            "Jump to stream or linked actor / Copy channel, stream, or /link account ID",
        ),
    ]
}
