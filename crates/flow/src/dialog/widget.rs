//! Built-in managed keyboard widgets for dialogs (`D5`: `AC-D5.1`, `AC-D5.2`).
//!
//! Includes all 8 built-in widgets (`pager`, `select`, `radio`, `multiselect`,
//! `paged_select`, `list_group`, `counter`, zero-dependency Gregorian `calendar`)
//! alongside custom [`KeyboardWidget`] support (9 widget kinds total).

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::dialog::types::{
    ActionEvent, DialogAction, DialogButton, DialogCtx, KeyboardWidget, Labels, WidgetEventCtx,
    WidgetRenderCtx, WidgetResult, WidgetStore, WindowId,
};
use crate::engine::FlowFuture;

const PAGE_KEY: &str = "page";
const VALUE_KEY: &str = "value";
const VALUES_KEY: &str = "values";
const COUNTER_KEY: &str = "count";
const CALENDAR_VIEW_KEY: &str = "view";

/// Selectable item offered by `select`, `radio`, `multiselect`, `paged_select`, and `list_group`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectItem {
    /// Stable identifier carried inside callback data.
    pub id: String,
    /// Localized visible button label.
    pub label: String,
}

impl SelectItem {
    /// Construct a selectable item.
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
        }
    }
}

/// One action button repeated for every row of a [`list_group`] widget.
#[derive(Clone)]
pub struct ItemAction {
    /// Action identifier encoded into `w:<widget_id>:<action_id>`.
    pub id: String,
    /// Pure label builder derived from each [`SelectItem`].
    pub label: Arc<dyn Fn(&SelectItem) -> String + Send + Sync>,
}

impl ItemAction {
    /// Construct a per-item button action.
    pub fn new<F>(id: impl Into<String>, label: F) -> Self
    where
        F: Fn(&SelectItem) -> String + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: Arc::new(label),
        }
    }
}

impl fmt::Debug for ItemAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ItemAction")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// Encode a widget action ID (`w:<widget_id>:<cmd>`).
#[must_use]
pub fn widget_action_id(widget_id: &str, cmd: &str) -> String {
    format!("w:{widget_id}:{cmd}")
}

/// Encode a widget static action sample including a representative argument (`w:<widget_id>:<cmd>:<arg>`),
/// used during build-time 64-byte budget checks (`AC-D5.3`).
#[must_use]
pub fn widget_action_id_with_arg(widget_id: &str, cmd: &str, arg: &str) -> String {
    format!("w:{widget_id}:{cmd}:{arg}")
}

/// Parse a widget [`ActionEvent`] arriving as `action_id == "w"` with `arg == Some("<id>:<cmd>[:<arg>]")`.
#[must_use]
pub fn parse_widget_event(event: &ActionEvent) -> Option<(String, String, Option<String>)> {
    if event.action_id != "w" {
        return None;
    }
    let rest = event.arg.as_deref()?;
    let mut parts = rest.splitn(3, ':');
    let widget_id = parts.next()?;
    let cmd = parts.next()?;
    if widget_id.is_empty() || cmd.is_empty() {
        return None;
    }
    let arg = parts.next().map(ToOwned::to_owned);
    Some((widget_id.to_owned(), cmd.to_owned(), arg))
}

// ---------------------------------------------------------------------------
// 1. Pager (`AC-D5.1`)
// ---------------------------------------------------------------------------

/// Page navigation widget (`‹  2/5  ›`). Hidden automatically when all items fit on one page.
pub fn pager<State, A, D, E, TotalFn>(
    id: impl Into<String>,
    page_size: usize,
    total: TotalFn,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    TotalFn: Fn(&State) -> usize + Send + Sync + 'static,
{
    pager_with_initial(id, page_size, 0, total)
}

/// Page navigation widget starting on `initial_page` (0-based, clamped to valid page range)
/// until the user navigates (`AC-D5.1`, `AC-D5.2`).
pub fn pager_with_initial<State, A, D, E, TotalFn>(
    id: impl Into<String>,
    page_size: usize,
    initial_page: usize,
    total: TotalFn,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    TotalFn: Fn(&State) -> usize + Send + Sync + 'static,
{
    let id = id.into();
    let total = Arc::new(total);
    let id_render = id.clone();
    let total_render = Arc::clone(&total);
    let total_event = Arc::clone(&total);
    let static_actions = vec![widget_action_id(&id, "prev"), widget_action_id(&id, "next")];

    KeyboardWidget {
        id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, State>| {
            let pages = page_count((total_render)(wctx.state), page_size);
            let page = clamp_page(current_page_or(wctx.store, initial_page), pages);
            pager_row(&id_render, page, pages, wctx.labels)
        }),
        render_with_ctx: None,
        on_event: Arc::new(move |wctx: WidgetEventCtx<'_, State, A, D>, cmd, _arg| {
            let pages = page_count((total_event)(&wctx.state), page_size);
            let next_store = turn_page(&wctx.store, cmd, pages, initial_page);
            Box::pin(async move { Ok(WidgetResult::StoreUpdated(next_store)) })
        }),
        goto_targets: Vec::new(),
        static_actions,
    }
}

/// Read the current 0-based page from a `pager` or `paged_select` [`WidgetStore`].
#[must_use]
pub fn current_page(store: &WidgetStore) -> usize {
    current_page_or(store, 0)
}

/// Read the current 0-based page from a `pager` or `paged_select` [`WidgetStore`],
/// falling back to `default_page` before the user navigates.
#[must_use]
pub fn current_page_or(store: &WidgetStore, default_page: usize) -> usize {
    store
        .get(PAGE_KEY)
        .and_then(|raw| raw.parse::<usize>().ok())
        .unwrap_or(default_page)
}

// ---------------------------------------------------------------------------
// 2. Select (`AC-D5.1`)
// ---------------------------------------------------------------------------

/// One-shot item grid calling `on_selected` when an offered item is pressed.
///
/// Forged or removed item IDs are ignored without mutating state.
pub fn select<State, A, D, E, ItemsFn, OnSelected>(
    id: impl Into<String>,
    items: ItemsFn,
    columns: usize,
    on_selected: OnSelected,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    ItemsFn: Fn(&State, &str) -> Vec<SelectItem> + Send + Sync + 'static,
    OnSelected: for<'a> Fn(
            State,
            String,
            &'a DialogCtx<A, D>,
        ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
        + Send
        + Sync
        + 'static,
{
    let id = id.into();
    let items = Arc::new(items);
    let on_selected = Arc::new(on_selected);
    let id_render = id.clone();
    let items_render = Arc::clone(&items);
    let static_actions = vec![widget_action_id_with_arg(&id, "pick", "x")];

    KeyboardWidget {
        id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, State>| {
            let offered = (items_render)(wctx.state, wctx.locale);
            item_grid(&offered, &id_render, columns)
        }),
        render_with_ctx: None,
        on_event: Arc::new(move |wctx: WidgetEventCtx<'_, State, A, D>, cmd, arg| {
            let items = Arc::clone(&items);
            let on_selected = Arc::clone(&on_selected);
            let cmd = cmd.to_owned();
            let arg = arg.map(ToOwned::to_owned);
            Box::pin(async move {
                pick_or_ignore(
                    wctx,
                    &cmd,
                    arg.as_deref(),
                    items.as_ref(),
                    on_selected.as_ref(),
                )
                .await
            })
        }),
        goto_targets: Vec::new(),
        static_actions,
    }
}

// ---------------------------------------------------------------------------
// 3. Radio (`AC-D5.1`)
// ---------------------------------------------------------------------------

/// Single-choice radio list persisted in the widget store (`labels.checked` / `labels.unchecked`).
///
/// `default` is a visual pre-selection only; [`radio_value`] stays `None` until the user picks.
/// Forged or removed item IDs are ignored without mutating the store.
pub fn radio<State, A, D, E, ItemsFn>(
    id: impl Into<String>,
    items: ItemsFn,
    default: Option<String>,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    ItemsFn: Fn(&State, &str) -> Vec<SelectItem> + Send + Sync + 'static,
{
    let id = id.into();
    let items = Arc::new(items);
    let id_render = id.clone();
    let items_render = Arc::clone(&items);
    let static_actions = vec![widget_action_id_with_arg(&id, "pick", "x")];

    KeyboardWidget {
        id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, State>| {
            let selected = radio_value(wctx.store).or(default.as_deref());
            let offered = (items_render)(wctx.state, wctx.locale);
            offered
                .into_iter()
                .map(|item| {
                    let mark = if selected == Some(item.id.as_str()) {
                        &wctx.labels.checked
                    } else {
                        &wctx.labels.unchecked
                    };
                    vec![DialogButton::action_arg(
                        format!("{mark}{}", item.label),
                        widget_action_id(&id_render, "pick"),
                        item.id,
                    )]
                })
                .collect()
        }),
        render_with_ctx: None,
        on_event: Arc::new(move |wctx: WidgetEventCtx<'_, State, A, D>, cmd, arg| {
            let next_store = if cmd == "pick"
                && let Some(item_id) = arg
                && (items)(&wctx.state, &wctx.ctx.locale)
                    .iter()
                    .any(|it| it.id == item_id)
            {
                wctx.store.set(VALUE_KEY, item_id)
            } else {
                wctx.store
            };
            Box::pin(async move { Ok(WidgetResult::StoreUpdated(next_store)) })
        }),
        goto_targets: Vec::new(),
        static_actions,
    }
}

/// Read the picked item ID from a [`radio`] widget store (`None` until first press).
#[must_use]
pub fn radio_value(store: &WidgetStore) -> Option<&str> {
    store.get(VALUE_KEY)
}

// ---------------------------------------------------------------------------
// 4. Multiselect (`AC-D5.1`)
// ---------------------------------------------------------------------------

/// Multi-choice checkbox widget with `min`/`max` bounds and a conditional confirmation button.
///
/// Toggling above `max`, toggling unoffered IDs, or pressing `done` when the selection count
/// is outside `min..=max` does not mutate data or navigate. Selections whose items were
/// removed from the current catalog are filtered out automatically so they neither trap a
/// `max` slot nor get submitted on `done`.
pub fn multiselect<State, A, D, E, ItemsFn>(
    id: impl Into<String>,
    items: ItemsFn,
    min: usize,
    max: usize,
    done_window: impl WindowId,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    ItemsFn: Fn(&State, &str) -> Vec<SelectItem> + Send + Sync + 'static,
{
    multiselect_with_initial(id, items, min, max, Vec::new(), done_window)
}

/// Multi-choice checkbox widget pre-seeded with `initial_selected` item IDs until the user
/// modifies or confirms the selection (`AC-D5.1`, `AC-D5.2`).
pub fn multiselect_with_initial<State, A, D, E, ItemsFn>(
    id: impl Into<String>,
    items: ItemsFn,
    min: usize,
    max: usize,
    initial_selected: Vec<String>,
    done_window: impl WindowId,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    ItemsFn: Fn(&State, &str) -> Vec<SelectItem> + Send + Sync + 'static,
{
    let id = id.into();
    let done_window = done_window.into_window_wire_name();
    let items = Arc::new(items);
    let initial = Arc::new(initial_selected);
    let id_render = id.clone();
    let id_event = id.clone();
    let items_render = Arc::clone(&items);
    let initial_render = Arc::clone(&initial);
    let initial_event = Arc::clone(&initial);
    let done_event = done_window.clone();
    let static_actions = vec![
        widget_action_id_with_arg(&id, "tgl", "x"),
        widget_action_id(&id, "done"),
    ];

    KeyboardWidget {
        id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, State>| {
            let offered = (items_render)(wctx.state, wctx.locale);
            let selected = offered_multiselect_values(wctx.store, &initial_render, &offered);
            render_multiselect_rows(&id_render, offered, &selected, min, max, wctx.labels)
        }),
        render_with_ctx: None,
        on_event: Arc::new(move |wctx: WidgetEventCtx<'_, State, A, D>, cmd, arg| {
            let done_target = done_event.clone();
            let has_initial = !initial_event.is_empty();
            let result = match (cmd, arg) {
                ("tgl", Some(item_id)) => {
                    let offered = (items)(&wctx.state, &wctx.ctx.locale);
                    if offered.iter().any(|it| it.id == item_id) {
                        let next_store = toggle_multiselect(
                            &wctx.store,
                            &initial_event,
                            &offered,
                            item_id,
                            max,
                            has_initial,
                        );
                        WidgetResult::StoreUpdated(next_store)
                    } else {
                        WidgetResult::StoreUpdated(wctx.store)
                    }
                }
                ("done", _) => {
                    let offered = (items)(&wctx.state, &wctx.ctx.locale);
                    let valid = offered_multiselect_values(&wctx.store, &initial_event, &offered);
                    let cleaned = store_multiselect_values(&wctx.store, &valid, has_initial);
                    if within_bounds(valid.len(), min, max) {
                        if cleaned != wctx.store {
                            wctx.ctx.set_current_window_widget_store(&id_event, cleaned);
                        }
                        WidgetResult::Emit(DialogAction::goto(done_target, wctx.state))
                    } else {
                        WidgetResult::StoreUpdated(cleaned)
                    }
                }
                _ => WidgetResult::StoreUpdated(wctx.store),
            };
            Box::pin(async move { Ok(result) })
        }),
        goto_targets: vec![done_window],
        static_actions,
    }
}

/// Read the ordered list of selected item IDs from a [`multiselect`] widget store.
#[must_use]
pub fn multiselect_values(store: &WidgetStore) -> Vec<String> {
    store
        .get(VALUES_KEY)
        .and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok())
        .unwrap_or_default()
}

/// Read the ordered list of selected item IDs from a [`multiselect`] widget store,
/// falling back to `initial` when no explicit selection has been persisted yet.
#[must_use]
pub fn multiselect_values_or(store: &WidgetStore, initial: &[String]) -> Vec<String> {
    match store.get(VALUES_KEY) {
        Some(raw) => serde_json::from_str::<Vec<String>>(raw).unwrap_or_default(),
        None => initial.to_vec(),
    }
}

fn render_multiselect_rows(
    widget_id: &str,
    offered: Vec<SelectItem>,
    selected: &[String],
    min: usize,
    max: usize,
    labels: &Labels,
) -> Vec<Vec<DialogButton>> {
    let mut rows: Vec<Vec<DialogButton>> = offered
        .into_iter()
        .map(|item| {
            let mark = if selected.iter().any(|s| s == &item.id) {
                &labels.checkbox_on
            } else {
                &labels.checkbox_off
            };
            vec![DialogButton::action_arg(
                format!("{mark}{}", item.label),
                widget_action_id(widget_id, "tgl"),
                item.id,
            )]
        })
        .collect();
    if within_bounds(selected.len(), min, max) {
        rows.push(vec![DialogButton::action(
            labels.done.clone(),
            widget_action_id(widget_id, "done"),
        )]);
    }
    rows
}

fn offered_multiselect_values(
    store: &WidgetStore,
    initial: &[String],
    offered: &[SelectItem],
) -> Vec<String> {
    let raw = multiselect_values_or(store, initial);
    let mut out = Vec::with_capacity(raw.len());
    for id in raw {
        if offered.iter().any(|it| it.id == id) && !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

fn store_multiselect_values(
    store: &WidgetStore,
    values: &[String],
    has_initial: bool,
) -> WidgetStore {
    if values.is_empty() && !has_initial {
        return if store.get(VALUES_KEY).is_some() {
            store.remove(VALUES_KEY)
        } else {
            store.clone()
        };
    }
    let encoded = serde_json::to_string(values).unwrap_or_else(|_| String::from("[]"));
    if store.get(VALUES_KEY) == Some(encoded.as_str()) {
        return store.clone();
    }
    store.set(VALUES_KEY, encoded)
}

fn toggle_multiselect(
    store: &WidgetStore,
    initial: &[String],
    offered: &[SelectItem],
    item_id: &str,
    max: usize,
    has_initial: bool,
) -> WidgetStore {
    let mut values = offered_multiselect_values(store, initial, offered);
    if let Some(pos) = values.iter().position(|v| v == item_id) {
        values.remove(pos);
    } else if values.len() < max {
        values.push(item_id.to_owned());
    } else {
        // Already at `max` with valid offered items; only persist if stale removed items were pruned.
        return store_multiselect_values(store, &values, has_initial);
    }
    store_multiselect_values(store, &values, has_initial)
}

const fn within_bounds(count: usize, min: usize, max: usize) -> bool {
    min <= count && count <= max
}

// ---------------------------------------------------------------------------
// 5. Paged Select (`AC-D5.1`)
// ---------------------------------------------------------------------------

/// Combined [`select`] and [`pager`] widget slicing items by `page_size` and rendering
/// the pager row only when more than one page exists.
pub fn paged_select<State, A, D, E, ItemsFn, OnSelected>(
    id: impl Into<String>,
    items: ItemsFn,
    page_size: usize,
    columns: usize,
    on_selected: OnSelected,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    ItemsFn: Fn(&State, &str) -> Vec<SelectItem> + Send + Sync + 'static,
    OnSelected: for<'a> Fn(
            State,
            String,
            &'a DialogCtx<A, D>,
        ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
        + Send
        + Sync
        + 'static,
{
    paged_select_with_initial(id, items, page_size, columns, 0, on_selected)
}

/// Combined [`select`] and [`pager`] widget starting on `initial_page` (0-based, clamped)
/// until the user navigates (`AC-D5.1`, `AC-D5.2`).
pub fn paged_select_with_initial<State, A, D, E, ItemsFn, OnSelected>(
    id: impl Into<String>,
    items: ItemsFn,
    page_size: usize,
    columns: usize,
    initial_page: usize,
    on_selected: OnSelected,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    ItemsFn: Fn(&State, &str) -> Vec<SelectItem> + Send + Sync + 'static,
    OnSelected: for<'a> Fn(
            State,
            String,
            &'a DialogCtx<A, D>,
        ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
        + Send
        + Sync
        + 'static,
{
    let id = id.into();
    let items = Arc::new(items);
    let on_selected = Arc::new(on_selected);
    let id_render = id.clone();
    let items_render = Arc::clone(&items);
    let static_actions = vec![
        widget_action_id_with_arg(&id, "pick", "x"),
        widget_action_id(&id, "prev"),
        widget_action_id(&id, "next"),
    ];

    KeyboardWidget {
        id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, State>| {
            let all = (items_render)(wctx.state, wctx.locale);
            let effective_size = page_size.max(1);
            let pages = page_count(all.len(), effective_size);
            let page = clamp_page(current_page_or(wctx.store, initial_page), pages);
            let slice: Vec<SelectItem> = all
                .into_iter()
                .skip(page.saturating_mul(effective_size))
                .take(effective_size)
                .collect();
            let mut rows = item_grid(&slice, &id_render, columns);
            rows.extend(pager_row(&id_render, page, pages, wctx.labels));
            rows
        }),
        render_with_ctx: None,
        on_event: Arc::new(move |wctx: WidgetEventCtx<'_, State, A, D>, cmd, arg| {
            let items = Arc::clone(&items);
            let on_selected = Arc::clone(&on_selected);
            let cmd = cmd.to_owned();
            let arg = arg.map(ToOwned::to_owned);
            Box::pin(async move {
                if cmd == "pick" {
                    pick_or_ignore(
                        wctx,
                        &cmd,
                        arg.as_deref(),
                        items.as_ref(),
                        on_selected.as_ref(),
                    )
                    .await
                } else {
                    let all_len = (items)(&wctx.state, &wctx.ctx.locale).len();
                    let pages = page_count(all_len, page_size.max(1));
                    Ok(WidgetResult::StoreUpdated(turn_page(
                        &wctx.store,
                        &cmd,
                        pages,
                        initial_page,
                    )))
                }
            })
        }),
        goto_targets: Vec::new(),
        static_actions,
    }
}

// ---------------------------------------------------------------------------
// 6. List Group (`AC-D5.1`)
// ---------------------------------------------------------------------------

/// Renders one row of [`ItemAction`] buttons per offered item (for example `Open | Delete`).
///
/// Unknown action IDs or unoffered/removed item IDs are ignored without mutating state.
/// Action IDs are validated by `DialogBuilder::build` (non-empty, no `:` or `@`, no duplicates).
pub fn list_group<State, A, D, E, ItemsFn, OnAction>(
    id: impl Into<String>,
    items: ItemsFn,
    actions: Vec<ItemAction>,
    on_action: OnAction,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    ItemsFn: Fn(&State, &str) -> Vec<SelectItem> + Send + Sync + 'static,
    OnAction: for<'a> Fn(
            State,
            String,
            String,
            &'a DialogCtx<A, D>,
        ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
        + Send
        + Sync
        + 'static,
{
    let id = id.into();
    let static_actions = actions
        .iter()
        .map(|a| widget_action_id_with_arg(&id, &a.id, "x"))
        .collect();
    let items = Arc::new(items);
    let actions = Arc::new(actions);
    let on_action = Arc::new(on_action);
    let id_render = id.clone();
    let items_render = Arc::clone(&items);
    let actions_render = Arc::clone(&actions);

    KeyboardWidget {
        id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, State>| {
            (items_render)(wctx.state, wctx.locale)
                .into_iter()
                .map(|item| {
                    actions_render
                        .iter()
                        .map(|act| {
                            DialogButton::action_arg(
                                (act.label)(&item),
                                widget_action_id(&id_render, &act.id),
                                item.id.clone(),
                            )
                        })
                        .collect()
                })
                .collect()
        }),
        render_with_ctx: None,
        on_event: Arc::new(move |wctx: WidgetEventCtx<'_, State, A, D>, cmd, arg| {
            let items = Arc::clone(&items);
            let actions = Arc::clone(&actions);
            let on_action = Arc::clone(&on_action);
            let cmd = cmd.to_owned();
            let arg = arg.map(ToOwned::to_owned);
            Box::pin(async move {
                let known = actions.iter().any(|a| a.id == cmd);
                if known
                    && let Some(item_id) = arg
                    && (items)(&wctx.state, &wctx.ctx.locale)
                        .iter()
                        .any(|it| it.id == item_id)
                {
                    let action = (on_action)(wctx.state, cmd, item_id, wctx.ctx).await?;
                    Ok(WidgetResult::Emit(action))
                } else {
                    Ok(WidgetResult::StoreUpdated(wctx.store))
                }
            })
        }),
        goto_targets: Vec::new(),
        static_actions,
    }
}

// ---------------------------------------------------------------------------
// 7. Counter (`AC-D5.1`)
// ---------------------------------------------------------------------------

/// Numeric stepper widget (`−  2  +`) clamped strictly within `min..=max`.
///
/// Out-of-bounds presses leave the stored value untouched.
pub fn counter<State, A, D, E>(
    id: impl Into<String>,
    min: i64,
    max: i64,
    step: i64,
    initial: i64,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let id = id.into();
    let (low, high) = if min <= max { (min, max) } else { (max, min) };
    let step = step.saturating_abs().max(1);
    let id_render = id.clone();
    let static_actions = vec![widget_action_id(&id, "dec"), widget_action_id(&id, "inc")];

    KeyboardWidget {
        id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, State>| {
            let value = counter_value(wctx.store, initial).clamp(low, high);
            vec![vec![
                DialogButton::action(
                    wctx.labels.decrement.clone(),
                    widget_action_id(&id_render, "dec"),
                ),
                DialogButton::noop(value.to_string()),
                DialogButton::action(
                    wctx.labels.increment.clone(),
                    widget_action_id(&id_render, "inc"),
                ),
            ]]
        }),
        render_with_ctx: None,
        on_event: Arc::new(move |wctx: WidgetEventCtx<'_, State, A, D>, cmd, _arg| {
            let current = counter_value(&wctx.store, initial).clamp(low, high);
            let next_store = match cmd {
                "dec" => {
                    let clamped = current.saturating_sub(step).clamp(low, high);
                    if clamped == current {
                        wctx.store
                    } else {
                        wctx.store.set(COUNTER_KEY, clamped.to_string())
                    }
                }
                "inc" => {
                    let clamped = current.saturating_add(step).clamp(low, high);
                    if clamped == current {
                        wctx.store
                    } else {
                        wctx.store.set(COUNTER_KEY, clamped.to_string())
                    }
                }
                _ => wctx.store,
            };
            Box::pin(async move { Ok(WidgetResult::StoreUpdated(next_store)) })
        }),
        goto_targets: Vec::new(),
        static_actions,
    }
}

/// Read the integer value from a [`counter`] widget store, falling back to `default`.
#[must_use]
pub fn counter_value(store: &WidgetStore, default: i64) -> i64 {
    store
        .get(COUNTER_KEY)
        .and_then(|raw| raw.parse::<i64>().ok())
        .unwrap_or(default)
}

// ---------------------------------------------------------------------------
// 8. Zero-dependency Gregorian Calendar (`AC-D5.1`)
// ---------------------------------------------------------------------------

/// Validated proleptic Gregorian calendar date (`YYYY-MM-DD`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CalendarDate {
    /// Four-digit calendar year.
    pub year: i32,
    /// Month number (`1..=12`).
    pub month: u8,
    /// Day of month (`1..=days_in_month(year, month)`).
    pub day: u8,
}

impl CalendarDate {
    /// Construct a validated Gregorian date (`None` for invalid months or leap-year mismatches).
    #[must_use]
    pub const fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        if month < 1 || month > 12 {
            return None;
        }
        let max_day = days_in_month(year, month);
        if day < 1 || day > max_day {
            return None;
        }
        Some(Self { year, month, day })
    }

    /// Parse a strict `YYYY-MM-DD` date string (exact 4-2-2 ASCII digits, no signs),
    /// validating leap-year boundaries (`AC-D5.1`).
    #[must_use]
    pub fn parse_iso(raw: &str) -> Option<Self> {
        let [y0, y1, y2, y3, b'-', m0, m1, b'-', d0, d1] = raw.as_bytes() else {
            return None;
        };
        let digits = [y0, y1, y2, y3, m0, m1, d0, d1];
        if !digits.iter().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let y = i32::from(y0 - b'0') * 1000
            + i32::from(y1 - b'0') * 100
            + i32::from(y2 - b'0') * 10
            + i32::from(y3 - b'0');
        let m = (m0 - b'0') * 10 + (m1 - b'0');
        let d = (d0 - b'0') * 10 + (d1 - b'0');
        Self::new(y, m, d)
    }

    /// Format as `YYYY-MM-DD`.
    #[must_use]
    pub fn to_iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// Whether `self` falls inclusively within `[from, to]`.
    #[must_use]
    pub const fn is_within(self, from: Self, to: Self) -> bool {
        let ge_from = self.year > from.year
            || (self.year == from.year
                && (self.month > from.month || (self.month == from.month && self.day >= from.day)));
        let le_to = self.year < to.year
            || (self.year == to.year
                && (self.month < to.month || (self.month == to.month && self.day <= to.day)));
        ge_from && le_to
    }
}

impl fmt::Display for CalendarDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

/// Proleptic Gregorian leap-year check (`2024 -> true`, `2025 -> false`, `2000 -> true`, `1900 -> false`).
#[must_use]
pub const fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Number of days in Gregorian `(year, month)` (`month` in `1..=12`).
#[must_use]
pub const fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// ISO weekday column index for `(year, month, day)` where Monday = `0` and Sunday = `6`.
#[must_use]
pub fn weekday_index(year: i32, month: u8, day: u8) -> usize {
    let year_i64 = i64::from(year);
    let month_i64 = i64::from(month);
    let day_i64 = i64::from(day);
    let (adj_year, adj_month) = if month_i64 < 3 {
        (year_i64 - 1, month_i64 + 12)
    } else {
        (year_i64, month_i64)
    };
    let year_of_century = adj_year.rem_euclid(100);
    let century = adj_year.div_euclid(100);
    let zeller = (day_i64
        + (13 * (adj_month + 1)) / 5
        + year_of_century
        + year_of_century / 4
        + century / 4
        + 5 * century)
        .rem_euclid(7);
    // Zeller: 0 = Saturday -> shift so 0 = Monday.
    usize::try_from((zeller + 5) % 7).unwrap_or(0)
}

/// Month-grid date picker bounded by `[from, to]` with month paging (`AC-D5.1`).
///
/// Rejects forged or invalid day payloads (for example Feb 29 on a non-leap year or
/// dates outside `[from, to]`) without mutating state or calling `on_picked`.
pub fn calendar<State, A, D, E, OnPicked>(
    id: impl Into<String>,
    from: CalendarDate,
    to: CalendarDate,
    on_picked: OnPicked,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    OnPicked: for<'a> Fn(
            State,
            CalendarDate,
            &'a DialogCtx<A, D>,
        ) -> FlowFuture<'a, Result<DialogAction<State>, E>>
        + Send
        + Sync
        + 'static,
{
    let id = id.into();
    let on_picked = Arc::new(on_picked);
    let id_render = id.clone();
    let static_actions = vec![
        widget_action_id(&id, "prev"),
        widget_action_id(&id, "next"),
        widget_action_id_with_arg(&id, "day", "0000-00-00"),
    ];

    KeyboardWidget {
        id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, State>| {
            let (year, month) = viewed_month(wctx.store, from, to);
            let month_idx = usize::from(month.saturating_sub(1)).min(11);
            let month_name = &wctx.labels.months[month_idx];
            let header = vec![
                DialogButton::action(
                    wctx.labels.prev.clone(),
                    widget_action_id(&id_render, "prev"),
                ),
                DialogButton::noop(format!("{month_name} {year}")),
                DialogButton::action(
                    wctx.labels.next.clone(),
                    widget_action_id(&id_render, "next"),
                ),
            ];
            let weekdays: Vec<DialogButton> = wctx
                .labels
                .weekdays
                .iter()
                .map(|wd| DialogButton::noop(wd.clone()))
                .collect();

            let mut rows = vec![header, weekdays];
            rows.extend(calendar_day_rows(&id_render, year, month, from, to));
            rows
        }),
        render_with_ctx: None,
        on_event: Arc::new(move |wctx: WidgetEventCtx<'_, State, A, D>, cmd, arg| {
            let on_picked = Arc::clone(&on_picked);
            let cmd = cmd.to_owned();
            let arg = arg.map(ToOwned::to_owned);
            Box::pin(async move {
                let (year, month) = viewed_month(&wctx.store, from, to);
                match (cmd.as_str(), arg.as_deref()) {
                    ("prev", _) => Ok(WidgetResult::StoreUpdated(shift_month(
                        &wctx.store,
                        year,
                        month,
                        -1,
                        from,
                        to,
                    ))),
                    ("next", _) => Ok(WidgetResult::StoreUpdated(shift_month(
                        &wctx.store,
                        year,
                        month,
                        1,
                        from,
                        to,
                    ))),
                    ("day", Some(raw)) => {
                        if let Some(date) = CalendarDate::parse_iso(raw)
                            && date.is_within(from, to)
                        {
                            let action = (on_picked)(wctx.state, date, wctx.ctx).await?;
                            Ok(WidgetResult::Emit(action))
                        } else {
                            Ok(WidgetResult::StoreUpdated(wctx.store))
                        }
                    }
                    _ => Ok(WidgetResult::StoreUpdated(wctx.store)),
                }
            })
        }),
        goto_targets: Vec::new(),
        static_actions,
    }
}

fn viewed_month(store: &WidgetStore, from: CalendarDate, to: CalendarDate) -> (i32, u8) {
    let parsed = store.get(CALENDAR_VIEW_KEY).and_then(|raw| {
        let (y, m) = raw.rsplit_once('-')?;
        let year = y.parse::<i32>().ok()?;
        let month = m.parse::<u8>().ok()?;
        (1..=12).contains(&month).then_some((year, month))
    });
    let (year, month) = parsed.unwrap_or((from.year, from.month));
    let first = month_ordinal(from.year, from.month);
    let last = month_ordinal(to.year, to.month).max(first);
    let clamped = month_ordinal(year, month).clamp(first, last);
    from_month_ordinal(clamped)
}

fn shift_month(
    store: &WidgetStore,
    year: i32,
    month: u8,
    delta: i64,
    from: CalendarDate,
    to: CalendarDate,
) -> WidgetStore {
    let first = month_ordinal(from.year, from.month);
    let last = month_ordinal(to.year, to.month).max(first);
    let current = month_ordinal(year, month);
    let next = current.saturating_add(delta).clamp(first, last);
    if next == current {
        return store.clone();
    }
    let (ny, nm) = from_month_ordinal(next);
    store.set(CALENDAR_VIEW_KEY, format!("{ny}-{nm}"))
}

fn month_ordinal(year: i32, month: u8) -> i64 {
    i64::from(year) * 12 + i64::from(month) - 1
}

fn from_month_ordinal(ordinal: i64) -> (i32, u8) {
    let clamped_year = ordinal
        .div_euclid(12)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    let year = i32::try_from(clamped_year).unwrap_or(0);
    let month = u8::try_from(ordinal.rem_euclid(12) + 1).unwrap_or(1);
    (year, month)
}

fn calendar_day_rows(
    widget_id: &str,
    year: i32,
    month: u8,
    from: CalendarDate,
    to: CalendarDate,
) -> Vec<Vec<DialogButton>> {
    let blank = DialogButton::noop(" ");
    let leading = weekday_index(year, month, 1);
    let total_days = days_in_month(year, month);

    let mut cells = Vec::with_capacity(leading + usize::from(total_days));
    for _ in 0..leading {
        cells.push(blank.clone());
    }
    for day in 1..=total_days {
        if let Some(date) = CalendarDate::new(year, month, day)
            && date.is_within(from, to)
        {
            cells.push(DialogButton::action_arg(
                day.to_string(),
                widget_action_id(widget_id, "day"),
                date.to_iso(),
            ));
        } else {
            cells.push(blank.clone());
        }
    }
    cells.chunks(7).map(<[DialogButton]>::to_vec).collect()
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn item_grid(items: &[SelectItem], widget_id: &str, columns: usize) -> Vec<Vec<DialogButton>> {
    if items.is_empty() {
        return Vec::new();
    }
    let cols = columns.max(1);
    let buttons: Vec<DialogButton> = items
        .iter()
        .map(|item| {
            DialogButton::action_arg(
                item.label.clone(),
                widget_action_id(widget_id, "pick"),
                item.id.clone(),
            )
        })
        .collect();
    buttons.chunks(cols).map(<[DialogButton]>::to_vec).collect()
}

async fn pick_or_ignore<State, A, D, E, ItemsFn, OnSelected>(
    wctx: WidgetEventCtx<'_, State, A, D>,
    cmd: &str,
    arg: Option<&str>,
    items: &ItemsFn,
    on_selected: &OnSelected,
) -> Result<WidgetResult<State>, E>
where
    ItemsFn: Fn(&State, &str) -> Vec<SelectItem>,
    OnSelected: for<'a> Fn(
        State,
        String,
        &'a DialogCtx<A, D>,
    ) -> FlowFuture<'a, Result<DialogAction<State>, E>>,
{
    if cmd == "pick"
        && let Some(item_id) = arg
        && (items)(&wctx.state, &wctx.ctx.locale)
            .iter()
            .any(|it| it.id == item_id)
    {
        let action = (on_selected)(wctx.state, item_id.to_owned(), wctx.ctx).await?;
        Ok(WidgetResult::Emit(action))
    } else {
        Ok(WidgetResult::StoreUpdated(wctx.store))
    }
}

const fn page_count(total: usize, page_size: usize) -> usize {
    if total == 0 || page_size == 0 {
        return 1;
    }
    total.div_ceil(page_size)
}

const fn clamp_page(page: usize, pages: usize) -> usize {
    let max_idx = pages.saturating_sub(1);
    if page > max_idx { max_idx } else { page }
}

fn turn_page(store: &WidgetStore, cmd: &str, pages: usize, initial_page: usize) -> WidgetStore {
    let current = clamp_page(current_page_or(store, initial_page), pages);
    let next = match cmd {
        "prev" => current.saturating_sub(1),
        "next" => clamp_page(current.saturating_add(1), pages),
        _ => current,
    };
    if next == current {
        return store.clone();
    }
    store.set(PAGE_KEY, next.to_string())
}

fn pager_row(
    widget_id: &str,
    page: usize,
    pages: usize,
    labels: &Labels,
) -> Vec<Vec<DialogButton>> {
    if pages <= 1 {
        return Vec::new();
    }
    let info = labels
        .page_info
        .replace("{current}", &(page + 1).to_string())
        .replace("{total}", &pages.to_string());
    vec![vec![
        DialogButton::action(labels.prev.clone(), widget_action_id(widget_id, "prev")),
        DialogButton::noop(info),
        DialogButton::action(labels.next.clone(), widget_action_id(widget_id, "next")),
    ]]
}

// ---------------------------------------------------------------------------
// State-bound, synchronous, and context-aware widget builders
// ---------------------------------------------------------------------------

/// Numeric stepper widget (`−  2  +`) bound directly to a field on `State`.
///
/// Reads the current value via `get` and writes clamped changes directly back via `set`,
/// keeping `State` as the single source of truth without manual `WidgetStore` reads.
pub fn counter_for<State, A, D, E, Get, Set>(
    id: impl Into<String>,
    min: i64,
    max: i64,
    step: i64,
    get: Get,
    set: Set,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    Get: Fn(&State) -> i64 + Send + Sync + 'static,
    Set: Fn(&mut State, i64) + Send + Sync + 'static,
{
    let id = id.into();
    let (low, high) = if min <= max { (min, max) } else { (max, min) };
    let step = step.saturating_abs().max(1);
    let get = Arc::new(get);
    let set = Arc::new(set);
    let get_render = Arc::clone(&get);
    let id_render = id.clone();
    let static_actions = vec![widget_action_id(&id, "dec"), widget_action_id(&id, "inc")];

    KeyboardWidget {
        id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, State>| {
            let value = (get_render)(wctx.state).clamp(low, high);
            vec![vec![
                DialogButton::action(
                    wctx.labels.decrement.clone(),
                    widget_action_id(&id_render, "dec"),
                ),
                DialogButton::noop(value.to_string()),
                DialogButton::action(
                    wctx.labels.increment.clone(),
                    widget_action_id(&id_render, "inc"),
                ),
            ]]
        }),
        render_with_ctx: None,
        on_event: Arc::new(
            move |mut wctx: WidgetEventCtx<'_, State, A, D>, cmd, _arg| {
                let current = (get)(&wctx.state).clamp(low, high);
                let next = match cmd {
                    "dec" => current.saturating_sub(step).clamp(low, high),
                    "inc" => current.saturating_add(step).clamp(low, high),
                    _ => current,
                };
                if next != current {
                    (set)(&mut wctx.state, next);
                }
                let updated = wctx.state;
                Box::pin(async move { Ok(WidgetResult::StateUpdated(updated)) })
            },
        ),
        goto_targets: Vec::new(),
        static_actions,
    }
}

/// Single-choice radio widget bound directly to a field on `State`.
///
/// `items` receives [`WidgetRenderCtx`] (providing `wctx.t(...)` and `wctx.locale`).
/// Forged or removed item IDs are ignored without mutating `State`.
pub fn radio_for<State, A, D, E, ItemsFn, Get, Set>(
    id: impl Into<String>,
    items: ItemsFn,
    get: Get,
    set: Set,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    ItemsFn: Fn(&WidgetRenderCtx<'_, State>) -> Vec<SelectItem> + Send + Sync + 'static,
    Get: Fn(&State) -> Option<String> + Send + Sync + 'static,
    Set: Fn(&mut State, &str) + Send + Sync + 'static,
{
    let id = id.into();
    let items = Arc::new(items);
    let get = Arc::new(get);
    let set = Arc::new(set);
    let id_render = id.clone();
    let items_render = Arc::clone(&items);
    let get_render = Arc::clone(&get);
    let static_actions = vec![widget_action_id_with_arg(&id, "pick", "x")];

    KeyboardWidget {
        id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, State>| {
            let selected = (get_render)(wctx.state);
            let offered = (items_render)(wctx);
            offered
                .into_iter()
                .map(|item| {
                    let mark = if selected.as_deref() == Some(item.id.as_str()) {
                        &wctx.labels.checked
                    } else {
                        &wctx.labels.unchecked
                    };
                    vec![DialogButton::action_arg(
                        format!("{mark}{}", item.label),
                        widget_action_id(&id_render, "pick"),
                        item.id,
                    )]
                })
                .collect()
        }),
        render_with_ctx: None,
        on_event: Arc::new(move |mut wctx: WidgetEventCtx<'_, State, A, D>, cmd, arg| {
            let offered = (items)(&wctx.render_ctx());
            if cmd == "pick"
                && let Some(item_id) = arg
                && offered.iter().any(|it| it.id == item_id)
            {
                (set)(&mut wctx.state, item_id);
            }
            let updated = wctx.state;
            Box::pin(async move { Ok(WidgetResult::StateUpdated(updated)) })
        }),
        goto_targets: Vec::new(),
        static_actions,
    }
}

/// Multi-choice checkbox widget bound directly to a `Vec<String>` selection on `State`.
///
/// Prunes removed items automatically, enforces `min..=max` bounds, and transitions to
/// `done_window` when `done` is pressed with a valid count.
pub fn multiselect_for<State, A, D, E, ItemsFn, Get, Set>(
    id: impl Into<String>,
    items: ItemsFn,
    min: usize,
    max: usize,
    done_window: impl WindowId,
    get: Get,
    set: Set,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    ItemsFn: Fn(&WidgetRenderCtx<'_, State>) -> Vec<SelectItem> + Send + Sync + 'static,
    Get: Fn(&State) -> &[String] + Send + Sync + 'static,
    Set: Fn(&mut State, Vec<String>) + Send + Sync + 'static,
{
    let id = id.into();
    let done_window = done_window.into_window_wire_name();
    let items = Arc::new(items);
    let get = Arc::new(get);
    let set = Arc::new(set);
    let id_render = id.clone();
    let items_render = Arc::clone(&items);
    let get_render = Arc::clone(&get);
    let done_event = done_window.clone();
    let static_actions = vec![
        widget_action_id_with_arg(&id, "tgl", "x"),
        widget_action_id(&id, "done"),
    ];

    KeyboardWidget {
        id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, State>| {
            let offered = (items_render)(wctx);
            let selected = filter_offered_ids((get_render)(wctx.state), &offered);
            render_multiselect_rows(&id_render, offered, &selected, min, max, wctx.labels)
        }),
        render_with_ctx: None,
        on_event: Arc::new(move |mut wctx: WidgetEventCtx<'_, State, A, D>, cmd, arg| {
            let offered = (items)(&wctx.render_ctx());
            let mut values = filter_offered_ids((get)(&wctx.state), &offered);
            let result = match (cmd, arg) {
                ("tgl", Some(item_id)) => {
                    if offered.iter().any(|it| it.id == item_id) {
                        if let Some(pos) = values.iter().position(|v| v == item_id) {
                            values.remove(pos);
                        } else if values.len() < max {
                            values.push(item_id.to_owned());
                        }
                        (set)(&mut wctx.state, values);
                    }
                    WidgetResult::StateUpdated(wctx.state)
                }
                ("done", _) => {
                    let count = values.len();
                    (set)(&mut wctx.state, values);
                    if within_bounds(count, min, max) {
                        WidgetResult::Emit(DialogAction::goto(done_event.as_str(), wctx.state))
                    } else {
                        WidgetResult::StateUpdated(wctx.state)
                    }
                }
                _ => WidgetResult::StateUpdated(wctx.state),
            };
            Box::pin(async move { Ok(result) })
        }),
        goto_targets: vec![done_window],
        static_actions,
    }
}

fn filter_offered_ids(raw: &[String], offered: &[SelectItem]) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len());
    for id in raw {
        if offered.iter().any(|it| it.id == *id) && !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}

/// Synchronous one-shot item grid without `Box::pin`, receiving [`WidgetRenderCtx`] for `items`.
pub fn select_sync<State, A, D, E, ItemsFn, OnSelected>(
    id: impl Into<String>,
    items: ItemsFn,
    columns: usize,
    on_selected: OnSelected,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    ItemsFn: Fn(&WidgetRenderCtx<'_, State>) -> Vec<SelectItem> + Send + Sync + 'static,
    OnSelected: Fn(State, String) -> DialogAction<State> + Send + Sync + 'static,
{
    let id = id.into();
    let items = Arc::new(items);
    let on_selected = Arc::new(on_selected);
    let id_render = id.clone();
    let items_render = Arc::clone(&items);
    let static_actions = vec![widget_action_id_with_arg(&id, "pick", "x")];

    KeyboardWidget {
        id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, State>| {
            let offered = (items_render)(wctx);
            item_grid(&offered, &id_render, columns)
        }),
        render_with_ctx: None,
        on_event: Arc::new(move |wctx: WidgetEventCtx<'_, State, A, D>, cmd, arg| {
            let offered = (items)(&wctx.render_ctx());
            let result = if cmd == "pick"
                && let Some(item_id) = arg
                && offered.iter().any(|it| it.id == item_id)
            {
                WidgetResult::Emit((on_selected)(wctx.state, item_id.to_owned()))
            } else {
                WidgetResult::StoreUpdated(wctx.store)
            };
            Box::pin(async move { Ok(result) })
        }),
        goto_targets: Vec::new(),
        static_actions,
    }
}

/// Synchronous paged item grid without `Box::pin`, receiving [`WidgetRenderCtx`] for `items`.
pub fn paged_select_sync<State, A, D, E, ItemsFn, OnSelected>(
    id: impl Into<String>,
    items: ItemsFn,
    page_size: usize,
    columns: usize,
    on_selected: OnSelected,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    ItemsFn: Fn(&WidgetRenderCtx<'_, State>) -> Vec<SelectItem> + Send + Sync + 'static,
    OnSelected: Fn(State, String) -> DialogAction<State> + Send + Sync + 'static,
{
    let id = id.into();
    let items = Arc::new(items);
    let on_selected = Arc::new(on_selected);
    let id_render = id.clone();
    let items_render = Arc::clone(&items);
    let static_actions = vec![
        widget_action_id_with_arg(&id, "pick", "x"),
        widget_action_id(&id, "prev"),
        widget_action_id(&id, "next"),
    ];

    KeyboardWidget {
        id,
        render: Arc::new(move |wctx: &WidgetRenderCtx<'_, State>| {
            let all = (items_render)(wctx);
            render_paged_select_rows(
                &all,
                &id_render,
                page_size,
                columns,
                wctx.store,
                wctx.labels,
            )
        }),
        render_with_ctx: None,
        on_event: Arc::new(move |wctx: WidgetEventCtx<'_, State, A, D>, cmd, arg| {
            let all = (items)(&wctx.render_ctx());
            let result = handle_paged_select_sync_event(
                wctx,
                cmd,
                arg,
                &all,
                page_size,
                on_selected.as_ref(),
            );
            Box::pin(async move { Ok(result) })
        }),
        goto_targets: Vec::new(),
        static_actions,
    }
}

/// Paged item grid reading live items from `&DialogCtx<A, D>` (such as a live DB or catalog)
/// without capturing external `Arc`/`Mutex` handles into the widget closure.
pub fn paged_select_ctx<State, A, D, E, ItemsFn, OnSelected>(
    id: impl Into<String>,
    items: ItemsFn,
    page_size: usize,
    columns: usize,
    on_selected: OnSelected,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    ItemsFn: Fn(&State, &DialogCtx<A, D>, &WidgetRenderCtx<'_, State>) -> Vec<SelectItem>
        + Send
        + Sync
        + 'static,
    OnSelected: Fn(State, String) -> DialogAction<State> + Send + Sync + 'static,
{
    let id = id.into();
    let items = Arc::new(items);
    let on_selected = Arc::new(on_selected);
    let id_render = id.clone();
    let items_render = Arc::clone(&items);
    let static_actions = vec![
        widget_action_id_with_arg(&id, "pick", "x"),
        widget_action_id(&id, "prev"),
        widget_action_id(&id, "next"),
    ];

    KeyboardWidget {
        id,
        render: Arc::new(|_| Vec::new()),
        render_with_ctx: Some(Arc::new(
            move |wctx: &WidgetRenderCtx<'_, State>, ctx: &DialogCtx<A, D>| {
                let all = (items_render)(wctx.state, ctx, wctx);
                render_paged_select_rows(
                    &all,
                    &id_render,
                    page_size,
                    columns,
                    wctx.store,
                    wctx.labels,
                )
            },
        )),
        on_event: Arc::new(move |wctx: WidgetEventCtx<'_, State, A, D>, cmd, arg| {
            let rctx = wctx.render_ctx();
            let all = (items)(&wctx.state, wctx.ctx, &rctx);
            let result = handle_paged_select_sync_event(
                wctx,
                cmd,
                arg,
                &all,
                page_size,
                on_selected.as_ref(),
            );
            Box::pin(async move { Ok(result) })
        }),
        goto_targets: Vec::new(),
        static_actions,
    }
}

fn render_paged_select_rows(
    all: &[SelectItem],
    widget_id: &str,
    page_size: usize,
    columns: usize,
    store: &WidgetStore,
    labels: &Labels,
) -> Vec<Vec<DialogButton>> {
    let effective_size = page_size.max(1);
    let pages = page_count(all.len(), effective_size);
    let page = clamp_page(current_page(store), pages);
    let slice: Vec<SelectItem> = all
        .iter()
        .skip(page.saturating_mul(effective_size))
        .take(effective_size)
        .cloned()
        .collect();
    let mut rows = item_grid(&slice, widget_id, columns);
    rows.extend(pager_row(widget_id, page, pages, labels));
    rows
}

fn handle_paged_select_sync_event<State, A, D>(
    wctx: WidgetEventCtx<'_, State, A, D>,
    cmd: &str,
    arg: Option<&str>,
    all: &[SelectItem],
    page_size: usize,
    on_selected: &impl Fn(State, String) -> DialogAction<State>,
) -> WidgetResult<State> {
    if cmd == "pick" {
        if let Some(item_id) = arg
            && all.iter().any(|it| it.id == item_id)
        {
            WidgetResult::Emit((on_selected)(wctx.state, item_id.to_owned()))
        } else {
            WidgetResult::StoreUpdated(wctx.store)
        }
    } else {
        let pages = page_count(all.len(), page_size.max(1));
        WidgetResult::StoreUpdated(turn_page(&wctx.store, cmd, pages, 0))
    }
}
