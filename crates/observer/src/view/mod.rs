//! Pure MVU view layer: [`draw`] renders the entire frame from [`Model`],
//! returning both clickable/scrollable regions ([`MouseMap`]) and transition
//! target areas ([`Areas`]) for [`crate::motion::Motion`].

mod actors;
mod agents;
mod channels;
mod cluster;
mod durable;
mod hub;
mod modals;
mod overview;
mod palette;
mod routes;
mod tap;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::kit::{HeaderTab, Palette, Tone, chips, clean, format_uptime, header};
use crate::model::{Modal, Model, Screen};
use crate::mouse::{ClickAction, MouseMap};

/// Frame regions tracked by [`crate::motion::Motion`] for targeted `tachyonfx` effects.
#[derive(Clone, Copy, Debug, Default)]
pub struct Areas {
    /// Main screen body rectangle (target for screen/node `coalesce` transitions).
    pub body: Rect,
    /// Detail or preview pane (target for `fade_colored` on selection change).
    pub detail: Rect,
    /// Highlighted destination row (target for `sweep_in` on cross-link or `Backspace` jumps).
    pub selected: Option<Rect>,
    /// Bottom status/toast line (target for `flash` / `flash_alert`).
    pub toast: Rect,
    /// Active overlay modal popup rectangle, if any.
    pub modal: Option<Rect>,
}

/// Output of rendering one frame: hit-test map for mouse events and regions for transitions.
#[derive(Clone, Debug, Default)]
pub struct Drawn {
    /// Clickable and scrollable regions for the next terminal event.
    pub mouse: MouseMap,
    /// Visual regions for [`crate::motion::Motion`].
    pub areas: Areas,
}

/// Render the entire `relega-observer` frame from `model`.
#[must_use]
pub fn draw(frame: &mut Frame<'_>, model: &mut Model) -> Drawn {
    let mut mouse = MouseMap::default();
    let mut areas = Areas::default();
    let area = frame.area();
    let palette = Palette::new(model.color_enabled);

    let footer_height = match area.width {
        0..=52 => 3,
        53..=95 => 2,
        _ => 1,
    };

    if area.height < 8 + footer_height || area.width < 28 {
        frame.render_widget(
            Line::styled("◆ RELEGA  ·  Resize terminal  ·  q Quit", palette.accent),
            area,
        );
        return Drawn { mouse, areas };
    }

    if model.screen == Screen::Hub {
        let [body, toast_area, footer_area] = Layout::vertical([
            Constraint::Min(6),
            Constraint::Length(1),
            Constraint::Length(footer_height),
        ])
        .areas(area);
        areas.body = body;
        areas.toast = toast_area;
        hub::draw(frame, body, model, palette, &mut mouse, &mut areas);
        draw_toast_line(frame, toast_area, model, palette);
        draw_footer(frame, footer_area, model, palette, &mut mouse);
    } else {
        let [top, body, toast_area, footer_area] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(6),
            Constraint::Length(1),
            Constraint::Length(footer_height),
        ])
        .areas(area);
        areas.body = body;
        areas.toast = toast_area;

        draw_header(frame, top, model, palette, &mut mouse);
        match model.screen {
            Screen::Hub => {}
            Screen::Overview => overview::draw(frame, body, model, palette, &mut mouse, &mut areas),
            Screen::Actors => actors::draw(frame, body, model, palette, &mut mouse, &mut areas),
            Screen::Routes => routes::draw(frame, body, model, palette, &mut mouse, &mut areas),
            Screen::Durable => durable::draw(frame, body, model, palette, &mut mouse, &mut areas),
            Screen::Cluster => cluster::draw(frame, body, model, palette, &mut mouse, &mut areas),
            Screen::Tap => tap::draw(frame, body, model, palette, &mut mouse, &mut areas),
            Screen::Agents => agents::draw(frame, body, model, palette, &mut mouse, &mut areas),
            Screen::Channels => channels::draw(frame, body, model, palette, &mut mouse, &mut areas),
        }
        draw_toast_line(frame, toast_area, model, palette);
        draw_footer(frame, footer_area, model, palette, &mut mouse);
    }

    if let Some(modal) = model.modal.as_mut() {
        let popup = match modal {
            Modal::CommandPalette { .. } => palette::draw(frame, area, model, palette, &mut mouse),
            _ => modals::draw(frame, area, modal, palette, &mut mouse),
        };
        areas.modal = Some(popup);
    }

    Drawn { mouse, areas }
}

fn draw_header(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &Model,
    palette: Palette,
    mouse: &mut MouseMap,
) {
    let tabs: Vec<HeaderTab<'_>> = Screen::TABS
        .iter()
        .map(|&screen| HeaderTab {
            label: screen.tab_label(),
            dot: model.node().and_then(|n| n.header_alert_dot(screen)),
        })
        .collect();

    let right_chips = build_node_chips(model, palette);
    let layout = header(
        frame,
        area,
        "RELEGA",
        &tabs,
        model.screen.tab_index(),
        right_chips,
        palette,
    );

    mouse.text(area, layout.brand, ClickAction::GoHub);
    if layout.tabs.len() == Screen::TABS.len() {
        for (cols, &screen) in layout.tabs.into_iter().zip(Screen::TABS.iter()) {
            mouse.text(area, cols, ClickAction::GoScreen(screen));
        }
    } else if let Some(cols) = layout.tabs.into_iter().next() {
        mouse.text(area, cols, ClickAction::OpenPalette);
    }
    if let Some(cols) = layout.right {
        let action = if model.nodes.len() > 1 {
            ClickAction::NextNode
        } else {
            ClickAction::GoHub
        };
        mouse.text(area, cols, action);
    }
}

pub(super) fn build_node_chips(model: &Model, palette: Palette) -> Vec<Span<'static>> {
    let Some(node) = model.node() else {
        return vec![Span::styled("○ no nodes", palette.dim)];
    };
    let tone = node.health_tone();
    let dot = if node.connecting && node.summary.is_none() {
        "○"
    } else {
        "●"
    };
    let mut spans = vec![
        Span::styled(dot, palette.tone(tone)),
        Span::raw(" "),
        Span::styled(clean(node.display_name()), palette.accent),
    ];
    if model.nodes.len() > 1 {
        spans.push(Span::styled(
            format!(" ({}/{})", model.active_node + 1, model.nodes.len()),
            palette.dim,
        ));
    }
    if let Some(summary) = &node.summary {
        let (mode_txt, mode_tone) = if summary.allow_mutations {
            (" RW ", Tone::Warn)
        } else {
            (" RO ", Tone::Ok)
        };
        spans.push(Span::raw(" "));
        spans.push(Span::styled(mode_txt, palette.badge(mode_tone)));
        spans.push(Span::styled(
            format!(" · up {}", format_uptime(summary.uptime_ms)),
            palette.dim,
        ));
    } else if node.connecting {
        spans.push(Span::styled(" · connecting…", palette.dim));
    } else {
        spans.push(Span::styled(" · offline", palette.rose));
    }
    spans
}

fn draw_toast_line(frame: &mut Frame<'_>, area: Rect, model: &Model, palette: Palette) {
    if let Some(toast) = &model.toast {
        let tag = match toast.tone {
            Tone::Ok => " OK ",
            Tone::Warn => " WARN ",
            Tone::Error => " ERR ",
            Tone::Accent | Tone::Muted => " INFO ",
        };
        let line = Line::from(vec![
            Span::styled(tag, palette.badge(toast.tone)),
            Span::raw(" "),
            Span::styled(clean(&toast.message), palette.tone(toast.tone)),
        ]);
        frame.render_widget(line, area);
        return;
    }

    let hint = if !model.history.is_empty() {
        Line::from(vec![
            Span::styled("Backspace", palette.amber),
            Span::styled(
                format!(" previous location ({} in history)", model.history.len()),
                palette.dim,
            ),
            Span::styled("   ·   ", palette.dim),
            Span::styled("Ctrl+P", palette.amber),
            Span::styled(" command palette", palette.dim),
        ])
    } else if model.screen == Screen::Hub {
        Line::from(vec![
            Span::styled("Enter", palette.amber),
            Span::styled(" open section   ", palette.dim),
            Span::styled("d", palette.amber),
            Span::styled(
                if model.demo_running {
                    " stop demo   "
                } else {
                    " launch demo   "
                },
                palette.dim,
            ),
            Span::styled("a", palette.amber),
            Span::styled(" add URL/UDS   ", palette.dim),
            Span::styled("Ctrl+P", palette.amber),
            Span::styled(" palette", palette.dim),
        ])
    } else {
        Line::from(vec![
            Span::styled("Tab", palette.amber),
            Span::styled(" switch pane   ", palette.dim),
            Span::styled("Esc", palette.amber),
            Span::styled(" hub menu   ", palette.dim),
            Span::styled("Ctrl+P", palette.amber),
            Span::styled(" palette", palette.dim),
        ])
    };
    frame.render_widget(hint, area);
}

fn draw_footer(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &Model,
    palette: Palette,
    mouse: &mut MouseMap,
) {
    let screen_hints = match model.screen {
        Screen::Hub => {
            "↑↓ select  Enter open  Tab nodes/menu  a add node  d demo  m motion  Ctrl+P palette  ? help  q quit"
        }
        Screen::Overview => {
            "Tab pane  ↑↓ select  Enter jump  [ ] node  r refresh  y copy  Esc hub  Ctrl+P palette  ? help  q quit"
        }
        Screen::Actors => {
            "Tab pane  ↑↓ move  s sort  f filter  / search  p edit  e $EDITOR  i inject  t tap  x repro  y copy  R/E/U/c ops"
        }
        Screen::Routes => {
            "Tab pane  ↑↓ select  s sort heatmap  Enter actors  y copy  r refresh  Esc hub  Ctrl+P palette  q quit"
        }
        Screen::Durable => {
            "Tab pane  ↑↓ select  r reconcile  y retry head  Enter actor  c copy  R refresh  Esc hub  q quit"
        }
        Screen::Cluster => {
            "Tab pane  ↑↓ select  C compact  D drain  V voters  S sync  x repro  a peer  y copy  r refresh  Esc hub"
        }
        Screen::Tap => {
            "Tab pane  Space pause  g global  G tail  / filter  x clear  Enter actor  y copy trace/json  Esc hub"
        }
        Screen::Agents => {
            "Tab pane  ↑↓ select  a HITL approve  x HITL reject  f fork/replay  Enter actor  y copy trace_id  r refresh  Esc hub"
        }
        Screen::Channels => {
            "Tab pane  ↑↓ select  Enter actor  y copy  r refresh  Esc hub  Ctrl+P palette  ? help  q quit"
        }
    };

    let all_chips = chips(screen_hints, palette);
    let lines = wrap_spans(all_chips, usize::from(area.width), usize::from(area.height));
    frame.render_widget(Paragraph::new(lines), area);

    // Make the right edge of the footer open Command Palette on click.
    if area.width >= 20 {
        let palette_btn = Rect::new(area.x + area.width.saturating_sub(16), area.y, 16, 1);
        mouse.click(palette_btn, ClickAction::OpenPalette);
    }
}

fn wrap_spans(spans: Vec<Span<'static>>, width: usize, max_lines: usize) -> Vec<Line<'static>> {
    if width == 0 || max_lines <= 1 {
        return vec![Line::from(spans)];
    }
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut current: Vec<Span<'static>> = Vec::new();
    let mut current_w = 0_usize;

    for span in spans {
        let w = span.width();
        if current_w > 0 && current_w + w > width && lines.len() + 1 < max_lines {
            lines.push(Line::from(current));
            current = Vec::new();
            current_w = 0;
            if span.content.trim().is_empty() {
                continue;
            }
        }
        current_w += w;
        current.push(span);
    }
    if !current.is_empty() {
        lines.push(Line::from(current));
    }
    lines
}
