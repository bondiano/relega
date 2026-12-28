//! Universal fuzzy Command Palette overlay (`Ctrl+P` / `:`).

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use super::actors::truncate;
use crate::kit::{Palette, centered_rect, clean, highlight, pane_with_right, scrollbar, select};
use crate::model::{Modal, Model};
use crate::mouse::{ClickAction, MouseMap, ScrollPane};

pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut Model,
    palette: Palette,
    mouse: &mut MouseMap,
) -> Rect {
    let popup = centered_rect(72, 68, area);
    frame.render_widget(Clear, popup);
    mouse.scroll(popup, ScrollPane::Modal);

    let query = match &model.modal {
        Some(Modal::CommandPalette { query, .. }) => query.clone(),
        _ => return popup,
    };
    let items = model.palette_items(&query);
    let total = items.len();

    let inner = pane_with_right(
        frame,
        popup,
        "Command Palette",
        Some(Line::styled(
            format!(" {total} matches · Esc close "),
            palette.dim,
        )),
        true,
        palette,
    );
    if inner.height < 4 {
        return popup;
    }

    let [input_area, sep_area, list_area, hint_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    frame.render_widget(
        Line::from(vec![
            Span::styled("› ", palette.accent),
            Span::raw(clean(&query)),
            Span::styled("▏", palette.amber),
        ]),
        input_area,
    );
    frame.render_widget(
        Line::styled("─".repeat(usize::from(sep_area.width)), palette.dim),
        sep_area,
    );

    if items.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "No matching commands, actors, or routes.",
                palette.dim,
            )),
            list_area,
        );
    } else if let Some(Modal::CommandPalette { cursor, .. }) = &mut model.modal {
        cursor.clamp(total);
        let range = cursor.viewport(total, list_area.height, true);
        let selected_row = cursor.row;
        let mut chosen = None;
        let title_w = usize::from(list_area.width)
            .saturating_sub(36)
            .clamp(16, 36);

        for (row_area, idx) in list_area.rows().zip(range.clone()) {
            let entry = &items[idx];
            let selected = idx == selected_row;
            if selected {
                chosen = Some(row_area);
            }
            mouse.click(row_area, ClickAction::PaletteRow(idx));
            let marker = if selected { "▸ " } else { "  " };
            let line = Line::from(vec![
                Span::styled(marker, palette.amber),
                Span::styled(
                    format!("[{:<8}] ", entry.category),
                    palette.tone(entry.tone),
                ),
                Span::raw(format!(
                    "{:<title_w$} ",
                    truncate(&clean(&entry.title), title_w)
                )),
                Span::styled(clean(&entry.detail), palette.dim),
            ]);
            frame.render_widget(select(line, selected, palette), row_area);
        }

        highlight(frame, chosen, palette);
        scrollbar(
            frame,
            popup,
            (total, range.start, list_area.height),
            palette,
        );
    }

    frame.render_widget(
        Line::from(vec![
            Span::styled("↑↓", palette.amber),
            Span::styled(" navigate  ", palette.dim),
            Span::styled("Enter", palette.amber),
            Span::styled(" execute  ", palette.dim),
            Span::styled("Esc", palette.amber),
            Span::styled(" close", palette.dim),
        ]),
        hint_area,
    );

    popup
}
