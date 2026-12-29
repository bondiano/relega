//! Cluster Topology screen: local node header, focusable & scrollable
//! Consensus Shards table with selected-shard breakdown, SWIM Peers list with
//! quick-connect, and proportional Ownership Distribution bars.

use std::collections::BTreeMap;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use relega_inspect_wire::ClusterTopology;

use super::Areas;
use super::actors::truncate;
use crate::kit::{
    Palette, Tone, clean, format_bytes, highlight, pane, pane_with_right, progress_bar, scrollbar,
    select,
};
use crate::model::{ClusterFocus, Model};
use crate::mouse::{ClickAction, MouseMap, ScrollPane};

const SPLIT_WIDTH: u16 = 90;

pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let topo_opt = model.node().and_then(|n| n.cluster.clone());
    let Some(topo) = topo_opt else {
        let inner = pane(frame, area, "Cluster Topology", true, palette);
        frame.render_widget(
            Paragraph::new(Line::styled(
                "No ClusterNode attached to this node (attach via InspectHost::with_cluster).",
                palette.dim,
            )),
            inner,
        );
        return;
    };

    let [hdr_area, shards_area, bottom_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Percentage(48),
        Constraint::Min(7),
    ])
    .areas(area);

    let hdr_inner = pane(frame, hdr_area, "Local Cluster Node", false, palette);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("Cluster ", palette.dim),
            Span::styled(clean(&topo.cluster_id), palette.accent),
            Span::styled(
                format!(
                    "   Node {} (boot {})   Role {}   Listen {}",
                    topo.node_id, topo.boot_id, topo.role, topo.listen_addr
                ),
                palette.dim,
            ),
        ])),
        hdr_inner,
    );

    draw_shards(frame, shards_area, model, &topo, palette, mouse, areas);

    if bottom_area.width < SPLIT_WIDTH {
        draw_peers(frame, bottom_area, model, &topo, palette, mouse, areas);
    } else {
        let [peers_area, own_area] =
            Layout::horizontal([Constraint::Percentage(58), Constraint::Percentage(42)])
                .areas(bottom_area);
        draw_peers(frame, peers_area, model, &topo, palette, mouse, areas);
        draw_ownership(frame, own_area, &topo, palette);
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "declarative ratatui renderer for consensus shards table and selected-shard breakdown"
)]
fn draw_shards(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    topo: &ClusterTopology,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.cluster_focus == ClusterFocus::Shards;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusCluster(ClusterFocus::Shards),
    );
    mouse.scroll(area, ScrollPane::ClusterShards);

    let inner = pane_with_right(
        frame,
        area,
        &format!("Consensus Shards ({})", topo.shards.len()),
        Some(Line::styled(
            " C:compact · D:drain · V:voters · S:sync · x:repro ",
            palette.dim,
        )),
        focused,
        palette,
    );
    if inner.height < 3 {
        return;
    }

    let detail_h =
        u16::from(topo.shards.get(model.cluster_shards.row).is_some() && inner.height >= 4);
    let [hdr_area, rows_area, detail_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(detail_h),
    ])
    .areas(inner);

    frame.render_widget(
        Line::styled(
            format!(
                "  {:<5} {:<12} {:>5} {:<11} {:<8} {:<10} {:>8} {}",
                "Shard", "Base..Last", "Log", "Leader", "Ctrl/Adm", "Chats", "Disk", "Voters"
            ),
            palette.accent,
        ),
        hdr_area,
    );

    let total = topo.shards.len();
    let range = model.cluster_shards.viewport(total, rows_area.height, true);
    let mut chosen = None;

    for (row_area, idx) in rows_area.rows().zip(range.clone()) {
        let s = &topo.shards[idx];
        let selected = focused && model.cluster_shards.row == idx;
        if selected {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectShard(idx));

        let leader_str = s.steady_leader.map_or_else(
            || String::from("-"),
            |(cnt, node)| format!("b{cnt}@n{node}"),
        );
        let voters_str = s
            .voters
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let voters_disp = if s.is_joint_config {
            format!("JOINT({voters_str})")
        } else {
            voters_str
        };
        let marker = if selected { "▸ " } else { "  " };
        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::raw(format!("{:<5} ", s.shard)),
            Span::styled(
                format!("{:<12} ", format!("{}..{}", s.base_slot, s.last_slot)),
                palette.dim,
            ),
            Span::raw(format!("{:>5} ", s.log_len)),
            Span::styled(
                format!("{leader_str:<11} "),
                if s.steady_leader.is_some() {
                    palette.green
                } else {
                    palette.dim
                },
            ),
            Span::raw(format!(
                "{:<8} {:<10} ",
                format!("{}/{}", s.control_queue_len, s.admit_queue_len),
                format!("{}({})", s.chats_count, s.draining_chats)
            )),
            Span::styled(format!("{:>8} ", format_bytes(s.disk_bytes)), palette.dim),
            Span::styled(
                voters_disp,
                if s.is_joint_config {
                    palette.amber
                } else {
                    palette.dim
                },
            ),
        ]);
        frame.render_widget(select(line, selected, palette), row_area);
    }

    if detail_h > 0
        && let Some(s) = topo.shards.get(model.cluster_shards.row)
    {
        frame.render_widget(
            Line::from(vec![
                Span::styled(format!("  Shard {} detail: ", s.shard), palette.accent),
                Span::styled(
                    format!(
                        "cfg v{} · inbox {} · outbox {} · receipts {} · active_proposal={}",
                        s.config_version,
                        s.total_inbox,
                        s.total_outbox,
                        s.receipt_count,
                        s.has_active_proposal
                    ),
                    palette.dim,
                ),
            ]),
            detail_area,
        );
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (total, range.start, rows_area.height), palette);
}

fn draw_peers(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    topo: &ClusterTopology,
    palette: Palette,
    mouse: &mut MouseMap,
    areas: &mut Areas,
) {
    let focused = model.cluster_focus == ClusterFocus::Peers;
    mouse.click(
        Rect::new(area.x, area.y, area.width, 1),
        ClickAction::FocusCluster(ClusterFocus::Peers),
    );
    mouse.scroll(area, ScrollPane::ClusterPeers);

    let inner = pane_with_right(
        frame,
        area,
        &format!("SWIM Peers ({})", topo.peers.len()),
        Some(Line::styled(" a/Enter: connect peer ", palette.dim)),
        focused,
        palette,
    );
    if inner.height < 2 {
        return;
    }

    let [hdr_area, rows_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);
    let addr_w = usize::from(inner.width).saturating_sub(38).clamp(12, 26);
    frame.render_widget(
        Line::styled(
            format!(
                "  {:<5} {:<5} {:<8} {:<9} {:<addr_w$} {:>4}",
                "Node", "Boot", "Role", "State", "Addr", "Cap"
            ),
            palette.accent,
        ),
        hdr_area,
    );

    let total = topo.peers.len();
    let range = model.cluster_peers.viewport(total, rows_area.height, true);
    let mut chosen = None;

    for (row_area, idx) in rows_area.rows().zip(range.clone()) {
        let p = &topo.peers[idx];
        let selected = focused && model.cluster_peers.row == idx;
        if selected {
            chosen = Some(row_area);
            areas.selected = Some(row_area);
        }
        mouse.click(row_area, ClickAction::SelectPeer(idx));

        let st_tone = match p.state.as_str() {
            "Alive" => Tone::Ok,
            "Suspect" | "Draining" => Tone::Warn,
            _ => Tone::Error,
        };
        let marker = if selected { "▸ " } else { "  " };
        let line = Line::from(vec![
            Span::styled(marker, palette.amber),
            Span::raw(format!(
                "{:<5} {:<5} {:<8} ",
                p.node_id,
                p.boot_id,
                truncate(&p.role, 8)
            )),
            Span::styled(
                format!("{:<9} ", truncate(&p.state, 9)),
                palette.tone(st_tone),
            ),
            Span::styled(
                format!("{:<addr_w$} ", truncate(&clean(&p.addr), addr_w)),
                palette.dim,
            ),
            Span::raw(format!("{:>4}", p.free_capacity)),
        ]);
        frame.render_widget(select(line, selected, palette), row_area);
    }

    highlight(frame, chosen, palette);
    scrollbar(frame, area, (total, range.start, rows_area.height), palette);
}

fn draw_ownership(frame: &mut Frame<'_>, area: Rect, topo: &ClusterTopology, palette: Palette) {
    let inner = pane(frame, area, "Ownership Distribution", false, palette);
    let mut totals: BTreeMap<u64, usize> = BTreeMap::new();
    for s in &topo.shards {
        for (&node_id, &count) in &s.ownership_by_node {
            *totals.entry(node_id).or_insert(0) += count;
        }
    }
    if totals.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled("No owned entities reported.", palette.dim)),
            inner,
        );
        return;
    }

    let sum: usize = totals.values().copied().sum::<usize>().max(1);
    let bar_w = usize::from(inner.width).saturating_sub(24).clamp(6, 20);
    let lines: Vec<Line<'static>> = totals
        .into_iter()
        .map(|(node_id, count)| {
            let mut spans = vec![Span::styled(
                format!("  node-{node_id:<4} "),
                palette.accent,
            )];
            spans.extend(progress_bar(count, sum, bar_w, Tone::Ok, palette));
            spans.push(Span::styled(format!("  ({count})"), palette.dim));
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}
