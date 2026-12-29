//! Fullscreen two-column Hub launcher menu inspired by `flick-lang`'s welcome
//! rail: gradient `RELEGA OBSERVER` wordmark, live section menu with alert
//! counters on the left, and live node manager + section preview on the right.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::{Areas, build_node_chips};
use crate::kit::{
    LOGO_FROM, LOGO_TO, Palette, Tone, clean, format_us, gradient_wordmark, highlight, pane,
    pane_with_right, progress_bar, scrollbar, select,
};
use crate::model::{HubFocus, Model, NodeSlot, Screen};
use crate::mouse::{ClickAction, MouseMap, ScrollPane};

const SPLIT_WIDTH: u16 = 84;

pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let [banner, content] =
        Layout::vertical([Constraint::Length(3), Constraint::Min(6)]).areas(area);

    draw_banner(frame, banner, model, palette, mouse);

    if content.width < SPLIT_WIDTH {
        match model.hub_focus {
            HubFocus::Menu => draw_menu_rail(frame, content, model, palette, mouse, areas),
            HubFocus::Nodes => draw_nodes_panel(frame, content, model, palette, mouse),
        }
        return;
    }

    let [left, right] =
        Layout::horizontal([Constraint::Percentage(46), Constraint::Percentage(54)])
            .spacing(1)
            .areas(content);

    draw_menu_rail(frame, left, model, palette, mouse, areas);

    let [nodes_area, preview_area] =
        Layout::vertical([Constraint::Percentage(48), Constraint::Percentage(52)]).areas(right);
    areas.detail = preview_area;

    draw_nodes_panel(frame, nodes_area, model, palette, mouse);
    draw_section_preview(frame, preview_area, model, palette);
}

fn draw_banner(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &Model,
    palette: Palette,
    mouse: &mut MouseMap,
) {
    let [line0, line1, _spacer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);

    let mut wordmark = vec![Span::styled("◆ ", palette.accent)];
    wordmark.extend(gradient_wordmark(
        "RELEGA OBSERVER",
        LOGO_FROM,
        LOGO_TO,
        palette,
    ));
    wordmark.push(Span::styled(
        format!("  v{}", env!("CARGO_PKG_VERSION")),
        palette.dim,
    ));
    if model.motion_enabled {
        wordmark.push(Span::styled("  · motion", palette.dim));
    }
    frame.render_widget(Line::from(wordmark), line0);

    let right_chips = build_node_chips(model, palette);
    let right_w: usize = right_chips.iter().map(Span::width).sum();
    if right_w + 30 <= usize::from(line0.width) {
        frame.render_widget(Line::from(right_chips).right_aligned(), line0);
    }

    let subtitle = if let Some(node) = model.node() {
        if let Some(err) = &node.last_error {
            Line::from(vec![
                Span::styled("  Offline: ", palette.rose),
                Span::styled(clean(err), palette.dim),
                Span::styled("  (press d for live Demo or a to add node)", palette.amber),
            ])
        } else if node.summary.is_some() {
            Line::from(vec![
                Span::styled(
                    "  Interactive actor, durable & cluster runtime inspector",
                    palette.dim,
                ),
                Span::styled("   ·   ", palette.dim),
                Span::styled(
                    "[Ctrl+P Palette]",
                    palette.amber.add_modifier(Modifier::UNDERLINED),
                ),
            ])
        } else {
            Line::styled(
                "  Connecting to inspect endpoint… (press d for live Demo)",
                palette.dim,
            )
        }
    } else {
        Line::from(vec![
            Span::styled("  No nodes configured — press ", palette.dim),
            Span::styled("d", palette.amber),
            Span::styled(" for Demo sandbox or ", palette.dim),
            Span::styled("a", palette.amber),
            Span::styled(" to connect URL/UDS", palette.dim),
        ])
    };
    frame.render_widget(subtitle, line1);
    if line1.width >= 20 {
        mouse.click(
            Rect::new(line1.x + line1.width.saturating_sub(20), line1.y, 20, 1),
            ClickAction::OpenPalette,
        );
    }
}

fn draw_menu_rail(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.hub_focus == HubFocus::Menu;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusHub(HubFocus::Menu),
    );
    mouse.scroll(area, ScrollPane::HubMenu);

    let right_hint = Line::styled(" Enter / 1-8 ", palette.dim);
    let inner = pane_with_right(frame, area, "Sections", Some(right_hint), focused, palette);

    let total = Screen::TABS.len();
    let row_height = if usize::from(inner.height) > total * 2 {
        2_usize
    } else {
        1_usize
    };
    let visible_items = (usize::from(inner.height) / row_height).max(1);
    let range = model
        .hub_menu
        .viewport(total, u16::try_from(visible_items).unwrap_or(1), true);

    let mut chosen_row = None;
    let mut y = inner.y;
    for idx in range.clone() {
        if y >= inner.bottom() {
            break;
        }
        let screen = Screen::TABS[idx];
        let selected = model.hub_menu.row == idx;
        let row_area = Rect::new(inner.x, y, inner.width, 1);
        mouse.click(row_area, ClickAction::HubOpenSection(screen));

        let (badge_text, badge_tone) = section_badge(model, screen);
        let track = if idx == 0 {
            "╭──●"
        } else if idx + 1 == total {
            "╰──●"
        } else {
            "├──●"
        };
        let pointer = if selected && focused { "▸ " } else { "  " };
        let key_num = idx + 1;

        let mut spans = vec![
            Span::styled(pointer, palette.amber),
            Span::styled(track, palette.tone(badge_tone)),
            Span::raw("  "),
            Span::styled(format!("[{key_num}] "), palette.amber),
            Span::styled(
                format!("{:<10}", screen.name()),
                if selected {
                    palette.accent
                } else {
                    Style::default().add_modifier(Modifier::BOLD)
                },
            ),
        ];

        let used: usize = spans.iter().map(Span::width).sum();
        let avail = usize::from(inner.width);
        let badge_w = Span::raw(badge_text.as_str()).width();
        if used + badge_w + 2 <= avail {
            let pad = avail - used - badge_w;
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(badge_text, palette.tone(badge_tone)));
        }

        let line = select(Line::from(spans), selected && focused, palette);
        frame.render_widget(line, row_area);
        if selected && focused {
            chosen_row = Some(row_area);
            areas.selected = Some(row_area);
        }
        y = y.saturating_add(1);

        if row_height == 2 && y < inner.bottom() {
            let desc_area = Rect::new(inner.x, y, inner.width, 1);
            mouse.click(desc_area, ClickAction::HubOpenSection(screen));
            let connector = if idx + 1 == total { "     " } else { "  │  " };
            let desc = Line::from(vec![
                Span::styled(connector, palette.dim),
                Span::styled(format!("     {}", screen.description()), palette.dim),
            ]);
            frame.render_widget(desc, desc_area);
            y = y.saturating_add(1);
        }
    }

    highlight(frame, chosen_row, palette);
    scrollbar(
        frame,
        area,
        (
            total,
            range.start,
            u16::try_from(visible_items).unwrap_or(1),
        ),
        palette,
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "declarative ratatui renderer for Hub node connections list and quick action bar"
)]
fn draw_nodes_panel(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
) {
    let focused = model.hub_focus == HubFocus::Nodes;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusHub(HubFocus::Nodes),
    );
    mouse.scroll(area, ScrollPane::HubNodes);

    let title = format!("Nodes & Connections ({})", model.nodes.len());
    let inner = pane(frame, area, &title, focused, palette);
    if inner.height < 2 {
        return;
    }

    let [actions_row, list_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);

    // Quick action buttons bar inside Nodes pane
    let add_label = "[a + Add Node]";
    let demo_label = if model.demo_starting {
        "[d … Starting Demo]"
    } else if model.demo_running {
        "[d ■ Stop Demo]"
    } else {
        "[d ★ Launch Demo]"
    };
    let demo_style = if model.demo_running {
        palette.green.add_modifier(Modifier::UNDERLINED)
    } else {
        palette.amber.add_modifier(Modifier::UNDERLINED)
    };
    let add_w = Span::raw(add_label).width();
    let demo_w = Span::raw(demo_label).width();
    mouse.text(actions_row, 0..add_w, ClickAction::OpenAddNode);
    mouse.text(
        actions_row,
        (add_w + 2)..(add_w + 2 + demo_w),
        ClickAction::ToggleDemo,
    );
    frame.render_widget(
        Line::from(vec![
            Span::styled(add_label, palette.accent.add_modifier(Modifier::UNDERLINED)),
            Span::raw("  "),
            Span::styled(demo_label, demo_style),
        ]),
        actions_row,
    );

    if model.nodes.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "No nodes connected. Click [+ Add Node] or [★ Launch Demo].",
                palette.dim,
            )),
            list_area,
        );
        return;
    }

    let total = model.nodes.len();
    let range = model.hub_nodes.viewport(total, list_area.height, true);
    let mut chosen_row = None;

    for (row_area, idx) in list_area.rows().zip(range.clone()) {
        let node = &model.nodes[idx];
        let is_active = idx == model.active_node;
        let is_selected = focused && idx == model.hub_nodes.row;
        if is_selected {
            chosen_row = Some(row_area);
        }

        let remove_width = 4_u16;
        if row_area.width > remove_width + 4 {
            let main_rect = Rect::new(row_area.x, row_area.y, row_area.width - remove_width, 1);
            let del_rect = Rect::new(
                row_area.x + row_area.width - remove_width,
                row_area.y,
                remove_width,
                1,
            );
            mouse.click(main_rect, ClickAction::SelectNode(idx));
            mouse.click(del_rect, ClickAction::RemoveNode(node.id));
        } else {
            mouse.click(row_area, ClickAction::SelectNode(idx));
        }

        let dot = if node.connecting && node.summary.is_none() {
            "○"
        } else {
            "●"
        };
        let marker = if is_active { "▸ " } else { "  " };
        let status_info = if let Some(summary) = &node.summary {
            let rw = if summary.allow_mutations { "RW" } else { "RO" };
            format!(
                "{} · {rw} · {} actors",
                summary.health.status, summary.registry.active_actors
            )
        } else if node.connecting {
            String::from("connecting…")
        } else {
            String::from("offline")
        };

        let mut spans = vec![
            Span::styled(marker, palette.amber),
            Span::styled(dot, palette.tone(node.health_tone())),
            Span::raw(" "),
            Span::styled(
                clean(node.display_name()),
                if is_active {
                    palette.accent
                } else {
                    Style::default()
                },
            ),
            Span::styled(format!("  {status_info}"), palette.dim),
        ];
        if node.is_demo {
            spans.push(Span::styled("  DEMO", palette.amber));
        }

        let used: usize = spans.iter().map(Span::width).sum();
        let avail = usize::from(row_area.width);
        if used + 4 <= avail {
            spans.push(Span::raw(" ".repeat(avail - used - 3)));
            spans.push(Span::styled("[×]", palette.dim));
        }

        frame.render_widget(select(Line::from(spans), is_selected, palette), row_area);
    }

    highlight(frame, chosen_row, palette);
    scrollbar(frame, area, (total, range.start, list_area.height), palette);
}

fn draw_section_preview(frame: &mut Frame<'_>, area: Rect, model: &Model, palette: Palette) {
    let selected_screen = Screen::TABS
        .get(model.hub_menu.row)
        .copied()
        .unwrap_or(Screen::Overview);
    let title = format!("Preview · {}", selected_screen.name());
    let inner = pane(frame, area, &title, false, palette);

    let Some(node) = model.node() else {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "Connect a node or launch Demo to see live telemetry here.",
                palette.dim,
            )),
            inner,
        );
        return;
    };

    let lines = match selected_screen {
        Screen::Hub | Screen::Overview => preview_overview(node, palette),
        Screen::Actors => preview_actors(node, palette),
        Screen::Routes => preview_routes(node, palette),
        Screen::Durable => preview_durable(node, palette),
        Screen::Cluster => preview_cluster(node, palette),
        Screen::Tap => preview_tap(model, palette),
        Screen::Agents => preview_agents(node, palette),
        Screen::Channels => preview_channels(node, palette),
    };
    frame.render_widget(Paragraph::new(lines), inner);
}

fn preview_overview(node: &NodeSlot, palette: Palette) -> Vec<Line<'static>> {
    let Some(s) = &node.summary else {
        return vec![Line::styled("Waiting for /_relega/summary…", palette.dim)];
    };
    let reg = &s.registry;
    let mut lines = vec![Line::from(vec![
        Span::styled("Status  ", palette.dim),
        Span::styled(s.health.status.clone(), palette.tone(node.health_tone())),
        Span::styled(
            format!(
                "   Actors {} active · {} busy · {} quar",
                reg.active_actors, reg.busy_actors, reg.quarantined_keys
            ),
            palette.dim,
        ),
    ])];

    let mut inflight = vec![Span::styled("In-Flight  ", palette.dim)];
    inflight.extend(progress_bar(
        reg.in_flight,
        reg.max_in_flight,
        16,
        Tone::Accent,
        palette,
    ));
    inflight.push(Span::styled(
        format!("  {}/{}", reg.in_flight, reg.max_in_flight),
        palette.dim,
    ));
    lines.push(Line::from(inflight));

    let mut cap = vec![Span::styled("Capacity   ", palette.dim)];
    cap.extend(progress_bar(
        reg.active_actors,
        reg.max_actors,
        16,
        Tone::Ok,
        palette,
    ));
    cap.push(Span::styled(
        format!("  {}/{}", reg.active_actors, reg.max_actors),
        palette.dim,
    ));
    lines.push(Line::from(cap));

    if !reg.stages.is_empty() {
        let top_stages: Vec<String> = reg
            .stages
            .iter()
            .take(4)
            .map(|st| format!("{}({})", st.stage, st.count))
            .collect();
        lines.push(Line::from(vec![
            Span::styled("Stages     ", palette.dim),
            Span::raw(top_stages.join(" · ")),
        ]));
    }
    lines
}

fn preview_actors(node: &NodeSlot, palette: Palette) -> Vec<Line<'static>> {
    let Some(list) = &node.actors else {
        return vec![Line::styled("Waiting for /_relega/actors…", palette.dim)];
    };
    if list.actors.is_empty() {
        return vec![Line::styled(
            "No live actors resident in memory.",
            palette.dim,
        )];
    }
    list.actors
        .iter()
        .take(5)
        .map(|a| {
            let status_tone = if a.quarantined_remaining_ms.is_some() {
                Tone::Error
            } else if a.current_turn_elapsed_ms.is_some() {
                Tone::Warn
            } else {
                Tone::Ok
            };
            Line::from(vec![
                Span::styled("● ", palette.tone(status_tone)),
                Span::styled(format!("{:<16} ", clean(&a.key)), palette.accent),
                Span::styled(
                    format!("{:<14} ", a.stage_name.as_deref().unwrap_or("-")),
                    palette.dim,
                ),
                Span::raw(format!(
                    "q={}  {}",
                    a.mailbox_len,
                    format_us(a.last_turn_us)
                )),
            ])
        })
        .collect()
}

fn preview_routes(node: &NodeSlot, palette: Palette) -> Vec<Line<'static>> {
    let Some(routes) = &node.routes else {
        return vec![Line::styled("Waiting for /_relega/routes…", palette.dim)];
    };
    let mut lines = Vec::new();
    if routes.shadowed.is_empty() {
        lines.push(Line::styled("✓ No shadowed routes detected", palette.green));
    } else {
        for warn in routes.shadowed.iter().take(2) {
            lines.push(Line::from(vec![
                Span::styled(" SHADOWED ", palette.badge(Tone::Warn)),
                Span::raw(" "),
                Span::styled(clean(&warn.shadowed_path), palette.amber),
                Span::styled(format!(" by {}", clean(&warn.earlier_path)), palette.dim),
            ]));
        }
    }
    for hit in routes.heatmap.iter().take(3) {
        lines.push(Line::from(vec![
            Span::styled(format!("{:<24} ", clean(&hit.route)), palette.accent),
            Span::raw(format!("{} hits  ", hit.hits)),
            Span::styled(
                format!("{} err  ", hit.errors),
                if hit.errors > 0 {
                    palette.rose
                } else {
                    palette.dim
                },
            ),
            Span::styled(format!("avg {}", format_us(hit.avg_exec_us)), palette.dim),
        ]));
    }
    lines
}

fn preview_durable(node: &NodeSlot, palette: Palette) -> Vec<Line<'static>> {
    let Some(d) = &node.durable else {
        return vec![Line::styled(
            "No DurableHost attached to this node.",
            palette.dim,
        )];
    };
    let mut lines = vec![Line::from(vec![
        Span::styled("Pending  ", palette.dim),
        Span::raw(format!(
            "inbox {} · outbox {} · schedules {}",
            d.pending_inbox_total, d.pending_outbox_total, d.active_schedules
        )),
    ])];
    if let Some(u) = d.unknown_effects.first() {
        lines.push(Line::from(vec![
            Span::styled(" UNKNOWN ", palette.badge(Tone::Warn)),
            Span::raw(format!(" {} ({})", u.id.address, u.target)),
        ]));
    }
    if let Some(e) = d.exhausted_inboxes.first() {
        lines.push(Line::from(vec![
            Span::styled(" EXHAUSTED ", palette.badge(Tone::Error)),
            Span::raw(format!(" {} seq {}", e.address, e.seq)),
        ]));
    }
    if d.unknown_effects.is_empty() && d.exhausted_inboxes.is_empty() {
        lines.push(Line::styled(
            "✓ No blocked durable effects or inboxes",
            palette.green,
        ));
    }
    lines
}

fn preview_cluster(node: &NodeSlot, palette: Palette) -> Vec<Line<'static>> {
    let Some(c) = &node.cluster else {
        return vec![Line::styled(
            "No ClusterNode attached to this node.",
            palette.dim,
        )];
    };
    vec![
        Line::from(vec![
            Span::styled("Cluster  ", palette.dim),
            Span::styled(clean(&c.cluster_id), palette.accent),
            Span::styled(format!("  node {} ({})", c.node_id, c.role), palette.dim),
        ]),
        Line::from(vec![
            Span::styled("Topology ", palette.dim),
            Span::raw(format!(
                "{} shards · {} SWIM peers",
                c.shards.len(),
                c.peers.len()
            )),
        ]),
    ]
}

fn preview_tap(model: &Model, palette: Palette) -> Vec<Line<'static>> {
    if model.stream_entries.is_empty() {
        return vec![Line::styled("Waiting for live SSE events…", palette.dim)];
    }
    model
        .stream_entries
        .iter()
        .rev()
        .take(5)
        .map(|entry| {
            let tone = if entry.is_alert {
                Tone::Error
            } else if entry.badge == "TAP" {
                Tone::Accent
            } else {
                Tone::Ok
            };
            Line::from(vec![
                Span::styled(format!("[{}] ", entry.badge), palette.tone(tone)),
                Span::styled(format!("{} ", clean(&entry.subject)), palette.accent),
                Span::styled(clean(&entry.summary), palette.dim),
            ])
        })
        .collect()
}

fn preview_agents(node: &NodeSlot, palette: Palette) -> Vec<Line<'static>> {
    let Some(a) = &node.agents else {
        return vec![Line::styled(
            "No AgentInspectBackend attached (InspectHost::with_agent).",
            palette.dim,
        )];
    };
    let hitl = a.runs.iter().filter(|r| r.pending_hitl.is_some()).count();
    let mut lines = vec![Line::from(vec![
        Span::styled("Agent Runs  ", palette.dim),
        Span::styled(
            format!("{} total · {hitl} HITL waiting", a.runs.len()),
            palette.accent,
        ),
        Span::styled(
            format!(" · {} MCP servers", a.mcp_servers.len()),
            palette.dim,
        ),
    ])];
    for run in a.runs.iter().take(4) {
        lines.push(Line::from(vec![
            Span::styled(format!("{} ", clean(&run.run_id)), palette.amber),
            Span::styled(format!("{} ", run.status), palette.dim),
            Span::raw(format!(
                "({} steps, {} tok)",
                run.steps,
                run.input_tokens + run.output_tokens
            )),
        ]));
    }
    lines
}

fn preview_channels(node: &NodeSlot, palette: Palette) -> Vec<Line<'static>> {
    let Some(c) = &node.channels else {
        return vec![Line::styled(
            "No ChannelsInspectBackend attached (InspectHost::with_channels).",
            palette.dim,
        )];
    };
    let mut lines = vec![Line::from(vec![
        Span::styled("Omni Channels  ", palette.dim),
        Span::styled(
            format!(
                "{} channels · {} streams · {} /link",
                c.channels.len(),
                c.streams.len(),
                c.linked_accounts.len()
            ),
            palette.accent,
        ),
    ])];
    for ch in c.channels.iter().take(4) {
        lines.push(Line::from(vec![
            Span::styled(format!("{:<10} ", clean(&ch.channel)), palette.amber),
            Span::raw(format!(
                "{} · {} turns · {} err · lag {}ms",
                ch.status, ch.turns_total, ch.errors_total, ch.lag_ms
            )),
        ]));
    }
    lines
}

fn section_badge(model: &Model, screen: Screen) -> (String, Tone) {
    if screen == Screen::Tap {
        let count = model.stream_entries.len();
        let label = if model.tap_paused {
            format!("PAUSED · {count}")
        } else {
            format!("LIVE · {count}")
        };
        let tone = if model.tap_paused {
            Tone::Warn
        } else if count > 0 {
            Tone::Ok
        } else {
            Tone::Muted
        };
        return (label, tone);
    }
    model
        .node()
        .and_then(|n| n.section_badge(screen))
        .unwrap_or_else(|| (String::from("—"), Tone::Muted))
}
