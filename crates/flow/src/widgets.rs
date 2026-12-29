//! Transport-agnostic managed widget engine shared across Telegram (`dialog!`),
//! Discord Components V2 (`discord_dialog!`), and `relega-omni` (`omni_dialog!`).
//!
//! Covers all 9 widget kinds with zero channel or runtime dependencies:
//! 1. [`PortableWidget::Counter`] — bounded integer stepper (`-` / `N` / `+`)
//! 2. [`PortableWidget::Radio`] — single-choice persisted selection
//! 3. [`PortableWidget::MultiSelect`] — multi-choice persisted selection with min/max bounds
//! 4. [`PortableWidget::Select`] — one-shot grid selection
//! 5. [`PortableWidget::PagedSelect`] — paginated one-shot grid selection
//! 6. [`PortableWidget::Pager`] — standalone page navigation (`‹  2/5  ›`)
//! 7. [`PortableWidget::ListGroup`] — per-item action rows
//! 8. [`PortableWidget::Calendar`] — pure-Rust Gregorian date picker (`YYYY-MM-DD`)
//! 9. [`PortableWidget::Custom`] — pluggable custom button/state widget

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Selectable item offered by `Select`, `Radio`, `MultiSelect`, `PagedSelect`, and `ListGroup`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortableSelectItem {
    /// Stable wire identifier carried inside widget action payloads.
    pub id: String,
    /// Visible label presented to the user.
    pub label: String,
}

impl PortableSelectItem {
    /// Construct a selectable item.
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
        }
    }
}

/// Visual labels used while rendering portable widgets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableWidgetLabels {
    /// Prefix for a selected `Radio` option.
    pub radio_checked: String,
    /// Prefix for an unselected `Radio` option.
    pub radio_unchecked: String,
    /// Prefix for a selected `MultiSelect` option.
    pub multi_checked: String,
    /// Prefix for an unselected `MultiSelect` option.
    pub multi_unchecked: String,
    /// Label for previous-page / previous-month button.
    pub prev: String,
    /// Label for next-page / next-month button.
    pub next: String,
    /// Label for decrement button in `Counter`.
    pub minus: String,
    /// Label for increment button in `Counter`.
    pub plus: String,
    /// Two-letter Monday-first weekday headers for `Calendar`.
    pub weekdays: [String; 7],
}

impl Default for PortableWidgetLabels {
    fn default() -> Self {
        Self {
            radio_checked: String::from("● "),
            radio_unchecked: String::from("○ "),
            multi_checked: String::from("☑ "),
            multi_unchecked: String::from("☐ "),
            prev: String::from("‹"),
            next: String::from("›"),
            minus: String::from("−"),
            plus: String::from("+"),
            weekdays: [
                String::from("Mo"),
                String::from("Tu"),
                String::from("We"),
                String::from("Th"),
                String::from("Fr"),
                String::from("Sa"),
                String::from("Su"),
            ],
        }
    }
}

/// Serializable key-value state backing all managed widgets in a live dialog session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortableWidgetStore {
    /// Flat `"<widget_id>:<field>" -> "<value>"` map persisted alongside dialog state.
    #[serde(default)]
    pub entries: BTreeMap<String, String>,
}

impl PortableWidgetStore {
    /// Construct an empty widget store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn key(widget_id: &str, field: &str) -> String {
        format!("{widget_id}:{field}")
    }

    /// Read a raw field value for `widget_id`.
    #[must_use]
    pub fn get(&self, widget_id: &str, field: &str) -> Option<&str> {
        self.entries
            .get(&Self::key(widget_id, field))
            .map(String::as_str)
    }

    /// Write a raw field value for `widget_id`.
    pub fn set(&mut self, widget_id: &str, field: &str, value: impl Into<String>) {
        let _ = self
            .entries
            .insert(Self::key(widget_id, field), value.into());
    }

    /// Remove a single field for `widget_id`.
    pub fn remove(&mut self, widget_id: &str, field: &str) {
        let _ = self.entries.remove(&Self::key(widget_id, field));
    }

    /// Remove every persisted field belonging to `widget_id`.
    pub fn clear_widget(&mut self, widget_id: &str) {
        let prefix = format!("{widget_id}:");
        self.entries.retain(|k, _| !k.starts_with(&prefix));
    }

    /// Read the current integer value of a `Counter` widget (falling back to `default`).
    #[must_use]
    pub fn counter(&self, widget_id: &str, default: i64) -> i64 {
        self.get(widget_id, "count")
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(default)
    }

    /// Read the selected item ID of a `Radio` widget.
    #[must_use]
    pub fn radio(&self, widget_id: &str) -> Option<&str> {
        self.get(widget_id, "value")
    }

    /// Read the selected item IDs of a `MultiSelect` widget in sorted order.
    #[must_use]
    pub fn multiselect(&self, widget_id: &str) -> Vec<String> {
        let Some(raw) = self.get(widget_id, "values") else {
            return Vec::new();
        };
        serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
    }

    /// Read the current 0-based page index of a `Pager` or `PagedSelect` widget.
    #[must_use]
    pub fn page(&self, widget_id: &str, default: usize) -> usize {
        self.get(widget_id, "page")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(default)
    }

    /// Read the selected Gregorian date `(year, month, day)` of a `Calendar` widget.
    #[must_use]
    pub fn calendar_date(&self, widget_id: &str) -> Option<(i32, u8, u8)> {
        self.get(widget_id, "date").and_then(parse_iso_date)
    }

    /// Read the currently displayed `(year, month)` page of a `Calendar` widget.
    #[must_use]
    pub fn calendar_view(&self, widget_id: &str, default: (i32, u8)) -> (i32, u8) {
        self.get(widget_id, "view")
            .and_then(parse_year_month)
            .unwrap_or(default)
    }
}

/// Visual hint for a rendered portable widget button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PortableButtonStyle {
    /// Highlighted primary action button.
    Primary,
    /// Neutral secondary action button.
    #[default]
    Secondary,
    /// Positive / active selected toggle button.
    Success,
}

/// Single interactive or inert button emitted by a rendered widget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PortableWidgetButton {
    /// Clickable widget action encoded as `<dialog_id>:w:<widget_id>:<cmd>[:<arg>]@<rev>`.
    Action {
        /// Fenced wire action ID.
        action_id: String,
        /// Visible button text.
        label: String,
        /// Preferred visual style.
        style: PortableButtonStyle,
    },
    /// Non-interactive indicator button (e.g. current page `2/5` or weekday header).
    Noop {
        /// Visible inert text.
        label: String,
    },
}

/// Native dropdown select menu representation (used by Discord Components V2 / Web).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableSelectMenu {
    /// Fenced custom ID (`<dialog_id>:w:<widget_id>:menu@<rev>`).
    pub custom_id: String,
    /// Placeholder text when nothing is selected.
    pub placeholder: String,
    /// Selectable `(value, label, is_default)` options (at most 25 for Discord).
    pub options: Vec<(String, String, bool)>,
    /// Minimum selections required.
    pub min_values: u8,
    /// Maximum selections allowed.
    pub max_values: u8,
}

/// Rendered channel-agnostic view of one or more widgets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortableWidgetView {
    /// Rows of interactive / inert buttons.
    pub rows: Vec<Vec<PortableWidgetButton>>,
    /// Optional native dropdown menus (emitted by `Radio` / `MultiSelect` / `Select` when
    /// rendered for Discord Components V2 or Web; Telegram renders `rows` directly).
    pub select_menus: Vec<PortableSelectMenu>,
}

/// Custom widget render callback type.
pub type CustomWidgetRenderFn = Arc<
    dyn Fn(&str, &PortableWidgetStore, u64, &str) -> Vec<Vec<PortableWidgetButton>> + Send + Sync,
>;
/// Custom widget event callback type returning `true` if state changed.
pub type CustomWidgetEventFn =
    Arc<dyn Fn(&mut PortableWidgetStore, &str, Option<&str>) -> bool + Send + Sync>;

/// Unified specification of all 9 portable dialog widgets.
#[derive(Clone)]
pub enum PortableWidget {
    /// Bounded integer stepper (`−`, value, `+`).
    Counter {
        /// Stable widget ID.
        id: String,
        /// Minimum allowed value.
        min: i64,
        /// Maximum allowed value.
        max: i64,
        /// Increment/decrement step (`>= 1`).
        step: i64,
        /// Initial value before first interaction.
        initial: i64,
    },
    /// Single-choice persisted radio selector.
    Radio {
        /// Stable widget ID.
        id: String,
        /// Offered choices.
        items: Vec<PortableSelectItem>,
        /// Optional visual default item ID.
        default: Option<String>,
        /// Optional placeholder when rendered as a native Discord `StringSelect`.
        placeholder: Option<String>,
    },
    /// Multi-choice persisted toggle selector with optional min/max selection bounds.
    MultiSelect {
        /// Stable widget ID.
        id: String,
        /// Offered choices.
        items: Vec<PortableSelectItem>,
        /// Minimum selected items enforced when toggling off.
        min_selected: usize,
        /// Optional maximum selected items enforced when toggling on.
        max_selected: Option<usize>,
        /// Optional placeholder when rendered as a native Discord `StringSelect`.
        placeholder: Option<String>,
    },
    /// One-shot item grid emitting [`PortableWidgetOutcome::selected_item`].
    Select {
        /// Stable widget ID.
        id: String,
        /// Offered items.
        items: Vec<PortableSelectItem>,
        /// Buttons per row (`1..=5`).
        columns: usize,
    },
    /// Paginated one-shot item grid combining `Select` and `Pager`.
    PagedSelect {
        /// Stable widget ID.
        id: String,
        /// Full item list.
        items: Vec<PortableSelectItem>,
        /// Items displayed per page (`>= 1`).
        page_size: usize,
        /// Buttons per row (`1..=5`).
        columns: usize,
    },
    /// Standalone page navigator (`‹`, `page/total`, `›`).
    Pager {
        /// Stable widget ID.
        id: String,
        /// Items per page (`>= 1`).
        page_size: usize,
        /// Total item count.
        total_items: usize,
        /// Initial 0-based page.
        initial_page: usize,
    },
    /// Item rows where every item has one or more labeled action buttons.
    ListGroup {
        /// Stable widget ID.
        id: String,
        /// Items to display.
        items: Vec<PortableSelectItem>,
        /// Action `(action_cmd, label_prefix)` pairs rendered per item.
        actions: Vec<(String, String)>,
    },
    /// Pure-Rust Gregorian calendar widget supporting month navigation and date bounds.
    Calendar {
        /// Stable widget ID.
        id: String,
        /// Initial `(year, month)` shown before navigation.
        initial_view: (i32, u8),
        /// Optional inclusive minimum date `(year, month, day)`.
        min_date: Option<(i32, u8, u8)>,
        /// Optional inclusive maximum date `(year, month, day)`.
        max_date: Option<(i32, u8, u8)>,
    },
    /// Custom pluggable widget (9th widget kind).
    Custom {
        /// Stable widget ID.
        id: String,
        /// Custom renderer callback.
        render: CustomWidgetRenderFn,
        /// Custom event handler callback.
        on_event: CustomWidgetEventFn,
    },
}

impl fmt::Debug for PortableWidget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PortableWidget")
            .field("id", &self.id())
            .finish_non_exhaustive()
    }
}

/// Parsed incoming widget click or select-menu submission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedWidgetAction {
    /// Dialog ID prefix before `:w:`.
    pub dialog_id: String,
    /// Target widget identifier.
    pub widget_id: String,
    /// Widget command (`inc`, `dec`, `pick`, `toggle`, `prev`, `next`, `menu`, `date`, or custom).
    pub cmd: String,
    /// Optional command argument (item ID, ISO date, etc.).
    pub arg: Option<String>,
    /// Embedded screen revision after `@`.
    pub rev: u64,
}

/// Result of applying a widget interaction to a [`PortableWidgetStore`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortableWidgetOutcome {
    /// Whether the widget matched the incoming `widget_id`.
    pub matched: bool,
    /// Whether persisted widget state changed (indicating the screen should re-render).
    pub changed: bool,
    /// One-shot item selected (`Select` / `PagedSelect`) or `(action_cmd, item_id)` (`ListGroup`).
    pub selected_item: Option<String>,
    /// Per-item action triggered in `ListGroup` (`(action_cmd, item_id)`).
    pub list_action: Option<(String, String)>,
    /// Selected Gregorian date from `Calendar` (`(year, month, day)`).
    pub selected_date: Option<(i32, u8, u8)>,
}

/// Encode a fenced widget action ID: `<dialog_id>:w:<widget_id>:<cmd>[:<arg>]@<rev>`.
#[must_use]
pub fn encode_portable_widget_action(
    dialog_id: &str,
    widget_id: &str,
    cmd: &str,
    arg: Option<&str>,
    rev: u64,
) -> String {
    match arg {
        Some(a) => format!("{dialog_id}:w:{widget_id}:{cmd}:{a}@{rev}"),
        None => format!("{dialog_id}:w:{widget_id}:{cmd}@{rev}"),
    }
}

/// Decode a fenced widget action ID (`<dialog_id>:w:<widget_id>:<cmd>[:<arg>]@<rev>`).
#[must_use]
pub fn parse_portable_widget_action(raw: &str) -> Option<ParsedWidgetAction> {
    let (head, rev_str) = raw.rsplit_once('@')?;
    let rev = rev_str.parse::<u64>().ok()?;
    let (dialog_id, rest) = head.split_once(":w:")?;
    if dialog_id.is_empty() {
        return None;
    }
    let mut parts = rest.splitn(3, ':');
    let widget_id = parts.next()?;
    let cmd = parts.next()?;
    if widget_id.is_empty() || cmd.is_empty() {
        return None;
    }
    let arg = parts.next().map(str::to_owned);
    Some(ParsedWidgetAction {
        dialog_id: dialog_id.to_owned(),
        widget_id: widget_id.to_owned(),
        cmd: cmd.to_owned(),
        arg,
        rev,
    })
}

impl PortableWidget {
    /// Stable widget identifier.
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Counter { id, .. }
            | Self::Radio { id, .. }
            | Self::MultiSelect { id, .. }
            | Self::Select { id, .. }
            | Self::PagedSelect { id, .. }
            | Self::Pager { id, .. }
            | Self::ListGroup { id, .. }
            | Self::Calendar { id, .. }
            | Self::Custom { id, .. } => id,
        }
    }

    /// Render this widget into transport-agnostic button rows and optional native select menus.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "renders all 9 built-in portable widgets into unified buttons and select menus"
    )]
    pub fn render(
        &self,
        dialog_id: &str,
        rev: u64,
        store: &PortableWidgetStore,
        labels: &PortableWidgetLabels,
    ) -> PortableWidgetView {
        let mut out = PortableWidgetView::default();
        match self {
            Self::Counter {
                id,
                min,
                max,
                initial,
                ..
            } => {
                let current = store.counter(id, *initial).clamp(*min, *max);
                let dec_btn = if current > *min {
                    PortableWidgetButton::Action {
                        action_id: encode_portable_widget_action(dialog_id, id, "dec", None, rev),
                        label: labels.minus.clone(),
                        style: PortableButtonStyle::Secondary,
                    }
                } else {
                    PortableWidgetButton::Noop {
                        label: String::from("·"),
                    }
                };
                let inc_btn = if current < *max {
                    PortableWidgetButton::Action {
                        action_id: encode_portable_widget_action(dialog_id, id, "inc", None, rev),
                        label: labels.plus.clone(),
                        style: PortableButtonStyle::Secondary,
                    }
                } else {
                    PortableWidgetButton::Noop {
                        label: String::from("·"),
                    }
                };
                out.rows.push(vec![
                    dec_btn,
                    PortableWidgetButton::Noop {
                        label: current.to_string(),
                    },
                    inc_btn,
                ]);
            }
            Self::Radio {
                id,
                items,
                default,
                placeholder,
            } => {
                let active = store.radio(id).or(default.as_deref());
                for item in items {
                    let selected = active == Some(item.id.as_str());
                    let mark = if selected {
                        &labels.radio_checked
                    } else {
                        &labels.radio_unchecked
                    };
                    out.rows.push(vec![PortableWidgetButton::Action {
                        action_id: encode_portable_widget_action(
                            dialog_id,
                            id,
                            "pick",
                            Some(&item.id),
                            rev,
                        ),
                        label: format!("{mark}{}", item.label),
                        style: if selected {
                            PortableButtonStyle::Success
                        } else {
                            PortableButtonStyle::Secondary
                        },
                    }]);
                }
                if !items.is_empty() && items.len() <= 25 {
                    out.select_menus.push(PortableSelectMenu {
                        custom_id: encode_portable_widget_action(dialog_id, id, "menu", None, rev),
                        placeholder: placeholder
                            .clone()
                            .unwrap_or_else(|| String::from("Select one option")),
                        options: items
                            .iter()
                            .map(|it| {
                                (
                                    it.id.clone(),
                                    it.label.clone(),
                                    active == Some(it.id.as_str()),
                                )
                            })
                            .collect(),
                        min_values: 1,
                        max_values: 1,
                    });
                }
            }
            Self::MultiSelect {
                id,
                items,
                min_selected,
                max_selected,
                placeholder,
            } => {
                let chosen = store.multiselect(id);
                for item in items {
                    let selected = chosen.iter().any(|x| x == &item.id);
                    let mark = if selected {
                        &labels.multi_checked
                    } else {
                        &labels.multi_unchecked
                    };
                    out.rows.push(vec![PortableWidgetButton::Action {
                        action_id: encode_portable_widget_action(
                            dialog_id,
                            id,
                            "toggle",
                            Some(&item.id),
                            rev,
                        ),
                        label: format!("{mark}{}", item.label),
                        style: if selected {
                            PortableButtonStyle::Success
                        } else {
                            PortableButtonStyle::Secondary
                        },
                    }]);
                }
                if !items.is_empty() && items.len() <= 25 {
                    let max_v = max_selected.unwrap_or(items.len()).min(items.len()).min(25);
                    let min_v = (*min_selected).min(max_v);
                    out.select_menus.push(PortableSelectMenu {
                        custom_id: encode_portable_widget_action(dialog_id, id, "menu", None, rev),
                        placeholder: placeholder
                            .clone()
                            .unwrap_or_else(|| String::from("Select options")),
                        options: items
                            .iter()
                            .map(|it| {
                                (
                                    it.id.clone(),
                                    it.label.clone(),
                                    chosen.iter().any(|x| x == &it.id),
                                )
                            })
                            .collect(),
                        min_values: u8::try_from(min_v).unwrap_or(0),
                        max_values: u8::try_from(max_v).unwrap_or(1).max(1),
                    });
                }
            }
            Self::Select { id, items, columns } => {
                let cols = (*columns).clamp(1, 5);
                for chunk in items.chunks(cols) {
                    let row = chunk
                        .iter()
                        .map(|item| PortableWidgetButton::Action {
                            action_id: encode_portable_widget_action(
                                dialog_id,
                                id,
                                "pick",
                                Some(&item.id),
                                rev,
                            ),
                            label: item.label.clone(),
                            style: PortableButtonStyle::Primary,
                        })
                        .collect();
                    out.rows.push(row);
                }
            }
            Self::PagedSelect {
                id,
                items,
                page_size,
                columns,
            } => {
                let size = (*page_size).max(1);
                let pages = page_count(items.len(), size);
                let page = clamp_page(store.page(id, 0), pages);
                let start = page.saturating_mul(size);
                let slice = items
                    .get(start..items.len().min(start.saturating_add(size)))
                    .unwrap_or(&[]);
                let cols = (*columns).clamp(1, 5);
                for chunk in slice.chunks(cols) {
                    let row = chunk
                        .iter()
                        .map(|item| PortableWidgetButton::Action {
                            action_id: encode_portable_widget_action(
                                dialog_id,
                                id,
                                "pick",
                                Some(&item.id),
                                rev,
                            ),
                            label: item.label.clone(),
                            style: PortableButtonStyle::Primary,
                        })
                        .collect();
                    out.rows.push(row);
                }
                if pages > 1 {
                    out.rows
                        .push(render_pager_row(dialog_id, id, page, pages, rev, labels));
                }
            }
            Self::Pager {
                id,
                page_size,
                total_items,
                initial_page,
            } => {
                let pages = page_count(*total_items, (*page_size).max(1));
                if pages > 1 {
                    let page = clamp_page(store.page(id, *initial_page), pages);
                    out.rows
                        .push(render_pager_row(dialog_id, id, page, pages, rev, labels));
                }
            }
            Self::ListGroup { id, items, actions } => {
                for item in items {
                    let mut row = Vec::new();
                    for (act_cmd, prefix) in actions.iter().take(5) {
                        row.push(PortableWidgetButton::Action {
                            action_id: encode_portable_widget_action(
                                dialog_id,
                                id,
                                act_cmd,
                                Some(&item.id),
                                rev,
                            ),
                            label: format!("{prefix}{}", item.label),
                            style: PortableButtonStyle::Secondary,
                        });
                    }
                    if !row.is_empty() {
                        out.rows.push(row);
                    }
                }
            }
            Self::Calendar {
                id,
                initial_view,
                min_date,
                max_date,
            } => {
                let (year, month) = store.calendar_view(id, *initial_view);
                let selected = store.calendar_date(id);
                out.rows.extend(render_calendar_rows(
                    dialog_id, id, year, month, selected, *min_date, *max_date, rev, labels,
                ));
            }
            Self::Custom { id, render, .. } => {
                out.rows.extend(render(id, store, rev, dialog_id));
            }
        }
        out
    }

    /// Apply a button click (`cmd`, `arg`) or native select menu submission (`menu_values`)
    /// to `store`, validating against offered items, bounds, and date constraints.
    #[expect(
        clippy::too_many_lines,
        reason = "handles state transitions for all 9 widget kinds with strict validation"
    )]
    pub fn apply_event(
        &self,
        store: &mut PortableWidgetStore,
        cmd: &str,
        arg: Option<&str>,
        menu_values: &[String],
    ) -> PortableWidgetOutcome {
        let mut out = PortableWidgetOutcome {
            matched: true,
            ..PortableWidgetOutcome::default()
        };
        match self {
            Self::Counter {
                id,
                min,
                max,
                step,
                initial,
            } => {
                let cur = store.counter(id, *initial).clamp(*min, *max);
                let delta = (*step).max(1);
                let next = match cmd {
                    "inc" => cur.saturating_add(delta).min(*max),
                    "dec" => cur.saturating_sub(delta).max(*min),
                    _ => cur,
                };
                if next != cur || store.get(id, "count").is_none() {
                    store.set(id, "count", next.to_string());
                    out.changed = true;
                }
            }
            Self::Radio { id, items, .. } => {
                let picked = if cmd == "menu" {
                    menu_values.first().map(String::as_str)
                } else if cmd == "pick" {
                    arg
                } else {
                    None
                };
                if let Some(val) = picked
                    && items.iter().any(|it| it.id == val)
                    && store.radio(id) != Some(val)
                {
                    store.set(id, "value", val);
                    out.changed = true;
                    out.selected_item = Some(val.to_owned());
                }
            }
            Self::MultiSelect {
                id,
                items,
                min_selected,
                max_selected,
                ..
            } => {
                if cmd == "menu" {
                    let mut valid: Vec<String> = menu_values
                        .iter()
                        .filter(|v| items.iter().any(|it| &it.id == *v))
                        .cloned()
                        .collect();
                    valid.sort();
                    valid.dedup();
                    let ok_min = valid.len() >= *min_selected;
                    let ok_max = max_selected.is_none_or(|m| valid.len() <= m);
                    if ok_min
                        && ok_max
                        && valid != store.multiselect(id)
                        && let Ok(encoded) = serde_json::to_string(&valid)
                    {
                        store.set(id, "values", encoded);
                        out.changed = true;
                    }
                } else if cmd == "toggle"
                    && let Some(val) = arg
                    && items.iter().any(|it| it.id == val)
                {
                    let mut cur = store.multiselect(id);
                    if let Some(pos) = cur.iter().position(|x| x == val) {
                        if cur.len() > *min_selected {
                            let _ = cur.remove(pos);
                            if let Ok(encoded) = serde_json::to_string(&cur) {
                                store.set(id, "values", encoded);
                                out.changed = true;
                            }
                        }
                    } else if max_selected.is_none_or(|m| cur.len() < m) {
                        cur.push(val.to_owned());
                        cur.sort();
                        if let Ok(encoded) = serde_json::to_string(&cur) {
                            store.set(id, "values", encoded);
                            out.changed = true;
                        }
                    }
                }
            }
            Self::Select { items, .. } => {
                if cmd == "pick"
                    && let Some(val) = arg
                    && items.iter().any(|it| it.id == val)
                {
                    out.changed = true;
                    out.selected_item = Some(val.to_owned());
                }
            }
            Self::PagedSelect {
                id,
                items,
                page_size,
                ..
            } => {
                let pages = page_count(items.len(), (*page_size).max(1));
                let cur = clamp_page(store.page(id, 0), pages);
                if cmd == "prev" && cur > 0 {
                    store.set(id, "page", (cur - 1).to_string());
                    out.changed = true;
                } else if cmd == "next" && cur + 1 < pages {
                    store.set(id, "page", (cur + 1).to_string());
                    out.changed = true;
                } else if cmd == "pick"
                    && let Some(val) = arg
                    && items.iter().any(|it| it.id == val)
                {
                    out.changed = true;
                    out.selected_item = Some(val.to_owned());
                }
            }
            Self::Pager {
                id,
                page_size,
                total_items,
                initial_page,
            } => {
                let pages = page_count(*total_items, (*page_size).max(1));
                let cur = clamp_page(store.page(id, *initial_page), pages);
                if cmd == "prev" && cur > 0 {
                    store.set(id, "page", (cur - 1).to_string());
                    out.changed = true;
                } else if cmd == "next" && cur + 1 < pages {
                    store.set(id, "page", (cur + 1).to_string());
                    out.changed = true;
                }
            }
            Self::ListGroup { items, actions, .. } => {
                if let Some(val) = arg
                    && items.iter().any(|it| it.id == val)
                    && actions.iter().any(|(a, _)| a == cmd)
                {
                    out.changed = true;
                    out.list_action = Some((cmd.to_owned(), val.to_owned()));
                }
            }
            Self::Calendar {
                id,
                initial_view,
                min_date,
                max_date,
            } => {
                let (year, month) = store.calendar_view(id, *initial_view);
                if cmd == "prev" {
                    let (ny, nm) = shift_month(year, month, -1);
                    store.set(id, "view", format!("{ny:04}-{nm:02}"));
                    out.changed = true;
                } else if cmd == "next" {
                    let (ny, nm) = shift_month(year, month, 1);
                    store.set(id, "view", format!("{ny:04}-{nm:02}"));
                    out.changed = true;
                } else if cmd == "date"
                    && let Some(raw_date) = arg
                    && let Some(parsed) = parse_iso_date(raw_date)
                    && date_in_bounds(parsed, *min_date, *max_date)
                {
                    store.set(
                        id,
                        "date",
                        format!("{:04}-{:02}-{:02}", parsed.0, parsed.1, parsed.2),
                    );
                    out.changed = true;
                    out.selected_date = Some(parsed);
                }
            }
            Self::Custom { on_event, .. } => {
                out.changed = on_event(store, cmd, arg);
            }
        }
        out
    }
}

/// Ordered collection of widgets attached to a single dialog window.
#[derive(Clone, Debug, Default)]
pub struct PortableWidgetSet {
    widgets: Vec<PortableWidget>,
}

impl PortableWidgetSet {
    /// Create an empty widget set.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            widgets: Vec::new(),
        }
    }

    /// Add one [`PortableWidget`] to this window.
    #[must_use]
    pub fn push(mut self, widget: PortableWidget) -> Self {
        self.widgets.push(widget);
        self
    }

    /// Borrow all attached widgets.
    #[must_use]
    pub fn widgets(&self) -> &[PortableWidget] {
        &self.widgets
    }

    /// Render every widget in order into a combined [`PortableWidgetView`].
    #[must_use]
    pub fn render(
        &self,
        dialog_id: &str,
        rev: u64,
        store: &PortableWidgetStore,
        labels: &PortableWidgetLabels,
    ) -> PortableWidgetView {
        let mut combined = PortableWidgetView::default();
        for w in &self.widgets {
            let v = w.render(dialog_id, rev, store, labels);
            combined.rows.extend(v.rows);
            combined.select_menus.extend(v.select_menus);
        }
        combined
    }

    /// Dispatch a parsed widget action (`action_id` and optional Discord `menu_values`) to
    /// the matching widget inside this set.
    pub fn handle_action(
        &self,
        dialog_id: &str,
        current_rev: u64,
        raw_action_id: &str,
        menu_values: &[String],
        store: &mut PortableWidgetStore,
    ) -> Option<PortableWidgetOutcome> {
        let parsed = parse_portable_widget_action(raw_action_id)?;
        if parsed.dialog_id != dialog_id || parsed.rev != current_rev {
            return None;
        }
        let widget = self.widgets.iter().find(|w| w.id() == parsed.widget_id)?;
        Some(widget.apply_event(store, &parsed.cmd, parsed.arg.as_deref(), menu_values))
    }
}

const fn page_count(total_items: usize, page_size: usize) -> usize {
    if total_items == 0 {
        1
    } else {
        total_items.div_ceil(page_size)
    }
}

const fn clamp_page(page: usize, pages: usize) -> usize {
    if pages == 0 {
        0
    } else if page >= pages {
        pages - 1
    } else {
        page
    }
}

fn render_pager_row(
    dialog_id: &str,
    id: &str,
    page: usize,
    pages: usize,
    rev: u64,
    labels: &PortableWidgetLabels,
) -> Vec<PortableWidgetButton> {
    let prev = if page > 0 {
        PortableWidgetButton::Action {
            action_id: encode_portable_widget_action(dialog_id, id, "prev", None, rev),
            label: labels.prev.clone(),
            style: PortableButtonStyle::Secondary,
        }
    } else {
        PortableWidgetButton::Noop {
            label: String::from("·"),
        }
    };
    let next = if page + 1 < pages {
        PortableWidgetButton::Action {
            action_id: encode_portable_widget_action(dialog_id, id, "next", None, rev),
            label: labels.next.clone(),
            style: PortableButtonStyle::Secondary,
        }
    } else {
        PortableWidgetButton::Noop {
            label: String::from("·"),
        }
    };
    vec![
        prev,
        PortableWidgetButton::Noop {
            label: format!("{}/{pages}", page + 1),
        },
        next,
    ]
}

#[expect(
    clippy::too_many_arguments,
    reason = "pure Gregorian calendar month grid renderer"
)]
fn render_calendar_rows(
    dialog_id: &str,
    id: &str,
    year: i32,
    month: u8,
    selected: Option<(i32, u8, u8)>,
    min_date: Option<(i32, u8, u8)>,
    max_date: Option<(i32, u8, u8)>,
    rev: u64,
    labels: &PortableWidgetLabels,
) -> Vec<Vec<PortableWidgetButton>> {
    let mut rows = Vec::new();
    rows.push(vec![
        PortableWidgetButton::Action {
            action_id: encode_portable_widget_action(dialog_id, id, "prev", None, rev),
            label: labels.prev.clone(),
            style: PortableButtonStyle::Secondary,
        },
        PortableWidgetButton::Noop {
            label: format!("{year:04}-{month:02}"),
        },
        PortableWidgetButton::Action {
            action_id: encode_portable_widget_action(dialog_id, id, "next", None, rev),
            label: labels.next.clone(),
            style: PortableButtonStyle::Secondary,
        },
    ]);

    let days = days_in_month(year, month);
    let first_dow = monday_weekday(year, month, 1);
    let mut current_row = Vec::with_capacity(7);
    for _ in 0..first_dow {
        current_row.push(PortableWidgetButton::Noop {
            label: String::from(" "),
        });
    }
    for day in 1..=days {
        let tuple = (year, month, day);
        let in_bounds = date_in_bounds(tuple, min_date, max_date);
        let is_selected = selected == Some(tuple);
        let label = if is_selected {
            format!("[{day}]")
        } else {
            day.to_string()
        };
        if in_bounds {
            let iso = format!("{year:04}-{month:02}-{day:02}");
            current_row.push(PortableWidgetButton::Action {
                action_id: encode_portable_widget_action(dialog_id, id, "date", Some(&iso), rev),
                label,
                style: if is_selected {
                    PortableButtonStyle::Success
                } else {
                    PortableButtonStyle::Secondary
                },
            });
        } else {
            current_row.push(PortableWidgetButton::Noop {
                label: String::from("·"),
            });
        }
        if current_row.len() == 7 {
            rows.push(current_row);
            current_row = Vec::with_capacity(7);
        }
    }
    if !current_row.is_empty() {
        while current_row.len() < 7 {
            current_row.push(PortableWidgetButton::Noop {
                label: String::from(" "),
            });
        }
        rows.push(current_row);
    }
    rows
}

const fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

const fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Sakamoto's algorithm converted to Monday = 0 .. Sunday = 6.
const fn monday_weekday(year: i32, month: u8, day: u8) -> usize {
    const TABLE: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if month < 3 { year - 1 } else { year };
    let m = (month as usize).saturating_sub(1);
    let m_off = if m < 12 { TABLE[m] } else { 0 };
    let sun0 = (y + y / 4 - y / 100 + y / 400 + m_off + day as i32).rem_euclid(7);
    match (sun0 + 6).rem_euclid(7) {
        0 => 0,
        1 => 1,
        2 => 2,
        3 => 3,
        4 => 4,
        5 => 5,
        _ => 6,
    }
}

const fn shift_month(year: i32, month: u8, delta: i32) -> (i32, u8) {
    let total = year * 12 + (month as i32 - 1) + delta;
    let ny = total.div_euclid(12);
    let nm = match total.rem_euclid(12) {
        0 => 1,
        1 => 2,
        2 => 3,
        3 => 4,
        4 => 5,
        5 => 6,
        6 => 7,
        7 => 8,
        8 => 9,
        9 => 10,
        10 => 11,
        _ => 12,
    };
    (ny, nm)
}

fn parse_year_month(raw: &str) -> Option<(i32, u8)> {
    let (y, m) = raw.split_once('-')?;
    let year = y.parse::<i32>().ok()?;
    let month = m.parse::<u8>().ok()?;
    (1..=12).contains(&month).then_some((year, month))
}

fn parse_iso_date(raw: &str) -> Option<(i32, u8, u8)> {
    let mut parts = raw.split('-');
    let year = parts.next()?.parse::<i32>().ok()?;
    let month = parts.next()?.parse::<u8>().ok()?;
    let day = parts.next()?.parse::<u8>().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) {
        return None;
    }
    let max_d = days_in_month(year, month);
    (1..=max_d).contains(&day).then_some((year, month, day))
}

const fn date_in_bounds(
    date: (i32, u8, u8),
    min_date: Option<(i32, u8, u8)>,
    max_date: Option<(i32, u8, u8)>,
) -> bool {
    if let Some(min) = min_date
        && (date.0 < min.0
            || (date.0 == min.0 && date.1 < min.1)
            || (date.0 == min.0 && date.1 == min.1 && date.2 < min.2))
    {
        return false;
    }
    if let Some(max) = max_date
        && (date.0 > max.0
            || (date.0 == max.0 && date.1 > max.1)
            || (date.0 == max.0 && date.1 == max.1 && date.2 > max.2))
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "exercises all 9 portable widget kinds in a single cohesive scenario"
    )]
    fn all_nine_portable_widgets_render_and_transition_deterministically() {
        let mut store = PortableWidgetStore::new();
        let labels = PortableWidgetLabels::default();

        let set = PortableWidgetSet::new()
            .push(PortableWidget::Counter {
                id: String::from("qty"),
                min: 1,
                max: 5,
                step: 1,
                initial: 2,
            })
            .push(PortableWidget::Radio {
                id: String::from("size"),
                items: vec![
                    PortableSelectItem::new("s", "Small"),
                    PortableSelectItem::new("l", "Large"),
                ],
                default: Some(String::from("s")),
                placeholder: None,
            })
            .push(PortableWidget::MultiSelect {
                id: String::from("top"),
                items: vec![
                    PortableSelectItem::new("milk", "Milk"),
                    PortableSelectItem::new("ice", "Ice"),
                ],
                min_selected: 0,
                max_selected: Some(2),
                placeholder: None,
            })
            .push(PortableWidget::Select {
                id: String::from("quick"),
                items: vec![PortableSelectItem::new("go", "Go")],
                columns: 2,
            })
            .push(PortableWidget::PagedSelect {
                id: String::from("cat"),
                items: vec![
                    PortableSelectItem::new("a", "A"),
                    PortableSelectItem::new("b", "B"),
                    PortableSelectItem::new("c", "C"),
                ],
                page_size: 2,
                columns: 2,
            })
            .push(PortableWidget::Pager {
                id: String::from("pg"),
                page_size: 10,
                total_items: 25,
                initial_page: 0,
            })
            .push(PortableWidget::ListGroup {
                id: String::from("tasks"),
                items: vec![PortableSelectItem::new("t1", "Task 1")],
                actions: vec![(String::from("del"), String::from("Delete "))],
            })
            .push(PortableWidget::Calendar {
                id: String::from("cal"),
                initial_view: (2026, 2),
                min_date: Some((2026, 2, 10)),
                max_date: Some((2026, 3, 5)),
            })
            .push(PortableWidget::Custom {
                id: String::from("cust"),
                render: Arc::new(|id, _st, rev, dlg| {
                    vec![vec![PortableWidgetButton::Action {
                        action_id: encode_portable_widget_action(dlg, id, "ping", None, rev),
                        label: String::from("Ping"),
                        style: PortableButtonStyle::Primary,
                    }]]
                }),
                on_event: Arc::new(|st, cmd, _arg| {
                    if cmd == "ping" {
                        st.set("cust", "pong", "1");
                        return true;
                    }
                    false
                }),
            });

        let view = set.render("dlg", 1, &store, &labels);
        assert!(!view.rows.is_empty());
        assert_eq!(view.select_menus.len(), 2); // Radio + MultiSelect

        // 1. Counter inc
        let r = set
            .handle_action("dlg", 1, "dlg:w:qty:inc@1", &[], &mut store)
            .expect("counter");
        assert!(r.changed);
        assert_eq!(store.counter("qty", 2), 3);

        // 2. Radio pick + forged rejection
        let r = set
            .handle_action("dlg", 1, "dlg:w:size:pick:l@1", &[], &mut store)
            .expect("radio");
        assert_eq!(r.selected_item.as_deref(), Some("l"));
        let forged = set
            .handle_action("dlg", 1, "dlg:w:size:pick:hacked@1", &[], &mut store)
            .expect("forged");
        assert!(!forged.changed);

        // 3. MultiSelect menu submission
        let r = set
            .handle_action(
                "dlg",
                1,
                "dlg:w:top:menu@1",
                &[String::from("milk"), String::from("ice")],
                &mut store,
            )
            .expect("multi");
        assert!(r.changed);
        assert_eq!(
            store.multiselect("top"),
            vec![String::from("ice"), String::from("milk")]
        );

        // 4. Select & PagedSelect & Pager
        let r = set
            .handle_action("dlg", 1, "dlg:w:quick:pick:go@1", &[], &mut store)
            .expect("select");
        assert_eq!(r.selected_item.as_deref(), Some("go"));
        let _ = set.handle_action("dlg", 1, "dlg:w:cat:next@1", &[], &mut store);
        assert_eq!(store.page("cat", 0), 1);
        let _ = set.handle_action("dlg", 1, "dlg:w:pg:next@1", &[], &mut store);
        assert_eq!(store.page("pg", 0), 1);

        // 5. ListGroup
        let r = set
            .handle_action("dlg", 1, "dlg:w:tasks:del:t1@1", &[], &mut store)
            .expect("list_group");
        assert_eq!(
            r.list_action,
            Some((String::from("del"), String::from("t1")))
        );

        // 6. Calendar bounds + month shift + selection
        let oob = set
            .handle_action("dlg", 1, "dlg:w:cal:date:2026-02-01@1", &[], &mut store)
            .expect("cal oob");
        assert!(!oob.changed);
        let _ = set.handle_action("dlg", 1, "dlg:w:cal:next@1", &[], &mut store);
        assert_eq!(store.calendar_view("cal", (2026, 2)), (2026, 3));
        let picked = set
            .handle_action("dlg", 1, "dlg:w:cal:date:2026-03-04@1", &[], &mut store)
            .expect("cal ok");
        assert_eq!(picked.selected_date, Some((2026, 3, 4)));

        // 7. Custom widget
        let cust = set
            .handle_action("dlg", 1, "dlg:w:cust:ping@1", &[], &mut store)
            .expect("custom");
        assert!(cust.changed);
        assert_eq!(store.get("cust", "pong"), Some("1"));
    }
}
