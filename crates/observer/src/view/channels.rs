//! Omni-Channel Runtime screen (`8:Channels`): per-channel health, lag/rate-limits,
//! active coalesced durable streams, and `/link` cross-channel identity bindings.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use relega_inspect_wire::wire::ChannelsSnapshotWire;

use super::Areas;
use super::actors::truncate;
use crate::kit::{Palette, Tone, clean, highlight, pane, pane_with_right, scrollbar, select};
use crate::model::{ChannelsFocus, Model};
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
    let snap_opt = model.node().and_then(|n| n.channels.clone());
    let Some(snap) = snap_opt else {
        let inner = pane(
            frame,
            area,
            "Omni-Channel Transports & Links",
            true,
            palette,
        );
        frame.render_widget(
            Paragraph::new(Line::styled(
                "No ChannelsInspectBackend attached to this node (attach via InspectHost::with_channels).",
                palette.dim,
            )),
            inner,
        );
        return;
    };

    let [hdr_area, mid_area, links_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Percentage(52),
        Constraint::Min(6),
    ])
    .areas(area);

    let active_streams = snap
        .streams
        .iter()
        .filter(|s| !s.finalized && !s.cancelled)
        .count();
    let hdr_inner = pane(frame, hdr_area, "Omni Runtime Topology", false, palette);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("Channels ", palette.dim),
            Span::styled(format!("{}   ", snap.channels.len()), palette.accent),
            Span::styled("Active Streams ", palette.dim),
            Span::styled(
                format!("{active_streams}/{}   ", snap.streams.len()),
                palette.green,
            ),
            Span::styled("Linked Accounts ", palette.dim),
            Span::styled(format!("{}   ", snap.linked_accounts.len()), palette.amber),
            Span::styled("Durable Outbox ", palette.dim),
            Span::styled(
                if snap.durable_enabled {
                    " ON "
                } else {
                    " OFF "
                },
                palette.badge(if snap.durable_enabled {
                    Tone::Ok
                } else {
                    Tone::Muted
                }),
            ),
            Span::raw("   "),
            Span::styled("Cluster ", palette.dim),
            Span::styled(
                if snap.cluster_enabled {
                    " ON "
                } else {
                    " OFF "
                },
                palette.badge(if snap.cluster_enabled {
                    Tone::Ok
                } else {
                    Tone::Muted
                }),
            ),
        ])),
        hdr_inner,
    );

    if mid_area.width < SPLIT_WIDTH {
        match model.channels_focus {
            ChannelsFocus::Channels | ChannelsFocus::Links => {
                draw_channels_table(frame, mid_area, model, &snap, palette, mouse, areas);
            }
            ChannelsFocus::Streams => {
                draw_streams_table(frame, mid_area, model, &snap, palette, mouse, areas);
            }
        }
    } else {
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(52), Constraint::Percentage(48)])
                .areas(mid_area);
        areas.detail = right;
        draw_channels_table(frame, left, model, &snap, palette, mouse, areas);
        draw_streams_table(frame, right, model, &snap, palette, mouse, areas);
    }

    draw_links_table(frame, links_area, model, &snap, palette, mouse, areas);
}

fn draw_channels_table(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    snap: &ChannelsSnapshotWire,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.channels_focus == ChannelsFocus::Channels;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusChannels(ChannelsFocus::Channels),
    );
    mouse.scroll(area, ScrollPane::ChannelsList);

    let inner = pane_with_right(
        frame,
        area,
        &format!("Omni Channels ({})", snap.channels.len()),
        Some(Line::styled(" lag / rate-limits ", palette.dim)),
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
                "  {:<10} {:<9} {:>6} {:>4} {:>5} {:>6} {:>5}",
                "Channel", "Status", "Turns", "Err", "Push", "LagMs", "429s"
            ),
            palette.accent,
        ),
        hdr_area,
    );

    let total = snap.channels.len();
    if total == 0 {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "No Omni channels registered yet.",
                palette.dim,
            )),
            rows_area,
        );
        return;
    }

    let range = model.channels_list.viewport(total, rows_area.height, true);
    let mut chosen = None;
    for (row_area, idx) in rows_area.rows().zip(range.clone()) {
        let ch = &snap.channels[idx];
        let selected = model.channels_list.row == idx;
        if selected && focused {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectChannel(idx));
        let tone = match ch.status.as_str() {
            "healthy" => Tone::Ok,
            "degraded" => Tone::Error,
            _ => Tone::Muted,
        };
        let marker = if selected { "▸ " } else { "  " };
        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::raw(format!("{:<10} ", truncate(&clean(&ch.channel), 10))),
            Span::styled(
                format!("{:<9} ", truncate(&ch.status, 9)),
                palette.tone(tone),
            ),
            Span::raw(format!("{:>6} ", ch.turns_total)),
            Span::styled(
                format!("{:>4} ", ch.errors_total),
                if ch.errors_total > 0 {
                    palette.rose
                } else {
                    palette.dim
                },
            ),
            Span::raw(format!("{:>5} ", ch.pushes_total)),
            Span::styled(
                format!("{:>6} ", ch.lag_ms),
                if ch.lag_ms > 500 {
                    palette.amber
                } else {
                    palette.dim
                },
            ),
            Span::styled(
                format!("{:>5}", ch.rate_limit_hits),
                if ch.rate_limit_hits > 0 {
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

fn draw_streams_table(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    snap: &ChannelsSnapshotWire,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.channels_focus == ChannelsFocus::Streams;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusChannels(ChannelsFocus::Streams),
    );
    mouse.scroll(area, ScrollPane::ChannelsStreams);

    let inner = pane(
        frame,
        area,
        &format!("Coalesced Durable Streams ({})", snap.streams.len()),
        focused,
        palette,
    );
    if inner.height < 2 {
        return;
    }

    let [hdr_area, rows_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);
    let key_w = usize::from(inner.width).saturating_sub(36).clamp(8, 20);
    frame.render_widget(
        Line::styled(
            format!(
                "  {:<12} {:<key_w$} {:<8} {:>4} {:<8}",
                "Stream ID", "Actor Key", "Chan", "Seq", "State"
            ),
            palette.accent,
        ),
        hdr_area,
    );

    let total = snap.streams.len();
    if total == 0 {
        frame.render_widget(
            Paragraph::new(Line::styled("No active durable streams.", palette.dim)),
            rows_area,
        );
        return;
    }

    let range = model
        .channels_streams
        .viewport(total, rows_area.height, true);
    let mut chosen = None;
    for (row_area, idx) in rows_area.rows().zip(range.clone()) {
        let st = &snap.streams[idx];
        let selected = model.channels_streams.row == idx;
        if selected && focused {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectChannelStream(idx));
        let (state_lbl, tone) = if st.cancelled {
            ("CANCEL", Tone::Warn)
        } else if st.finalized {
            ("DONE", Tone::Ok)
        } else {
            ("LIVE", Tone::Accent)
        };
        let marker = if selected { "▸ " } else { "  " };
        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::raw(format!("{:<12} ", truncate(&clean(&st.stream_id), 12))),
            Span::styled(
                format!("{:<key_w$} ", truncate(&clean(&st.key), key_w)),
                palette.dim,
            ),
            Span::raw(format!("{:<8} ", truncate(&st.channel, 8))),
            Span::raw(format!("{:>4} ", st.last_chunk_seq)),
            Span::styled(format!("{state_lbl:<8}"), palette.tone(tone)),
        ]);
        frame.render_widget(select(line, selected && focused, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (total, range.start, rows_area.height), palette);
}

fn draw_links_table(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    snap: &ChannelsSnapshotWire,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.channels_focus == ChannelsFocus::Links;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusChannels(ChannelsFocus::Links),
    );
    mouse.scroll(area, ScrollPane::ChannelsLinks);

    let inner = pane_with_right(
        frame,
        area,
        &format!(
            "/link Cross-Channel Bindings ({})",
            snap.linked_accounts.len()
        ),
        Some(Line::styled(" y:copy account · Enter:actor ", palette.dim)),
        focused,
        palette,
    );
    if inner.height < 2 {
        return;
    }

    let [hdr_area, rows_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);
    let ids_w = usize::from(inner.width).saturating_sub(28).clamp(12, 72);
    frame.render_widget(
        Line::styled(
            format!(
                "  {:<22} {:<ids_w$}",
                "Account Key", "Linked Channel Identities"
            ),
            palette.accent,
        ),
        hdr_area,
    );

    let total = snap.linked_accounts.len();
    if total == 0 {
        frame.render_widget(
            Paragraph::new(Line::styled("No /link bindings recorded yet.", palette.dim)),
            rows_area,
        );
        return;
    }

    let range = model.channels_links.viewport(total, rows_area.height, true);
    let mut chosen = None;
    for (row_area, idx) in rows_area.rows().zip(range.clone()) {
        let link = &snap.linked_accounts[idx];
        let selected = model.channels_links.row == idx;
        if selected && focused {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectLinkedAccount(idx));
        let joined = link.identities.join("  ·  ");
        let marker = if selected { "▸ " } else { "  " };
        let row = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::styled(
                format!("{:<22} ", truncate(&clean(&link.account_id), 22)),
                palette.accent,
            ),
            Span::raw(truncate(&clean(&joined), ids_w)),
        ]);
        frame.render_widget(select(row, selected && focused, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (total, range.start, rows_area.height), palette);
}
