//! Deterministic navigation graph export for flows and dialogs.
//!
//! - [`of_flow`] / [`of_flow_metadata`] builds the declarative skeleton of a
//!   [`Flow`] purely from metadata without running any handler or effect.
//! - [`of_dialog`] / [`of_dialog_probing`] probes dialog windows, widgets, text
//!   handlers, and subdialog transitions against fixed sample states and an
//!   isolated context, tracking traversal limits (`truncated`) and unreachable
//!   windows (`unreached`).
//! - [`to_dot`] and [`to_mermaid`] render byte-deterministic Graphviz DOT and
//!   Mermaid flowcharts.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;

use relega_core::metadata::{AppMetadata, EdgeOrigin, EdgeResolution};
use relega_core::translate::Translator;
use relega_flow::dialog::Dialog;
use relega_flow::dialog::engine::{CompiledDialog, ErasedWindow, SUB_SEPARATOR};
use relega_flow::dialog::types::{
    ActionEvent, DialogAction, DialogApi, DialogButton, DialogCtx, Labels, RenderCtx,
    WidgetEventCtx, WidgetRenderCtx, WidgetResult, WidgetStore,
};
use relega_flow::{DeclaredTarget, Flow, FlowGraphMetadata, StepId};

const ENTRY_ID: &str = "__entry";
const DONE_ID: &str = "__done";
const BACK_ID: &str = "__back";
const COMPLETE_ID: &str = "__complete";
const CANCEL_ID: &str = "__cancel";
const MAX_MERGED_LABELS: usize = 4;
const DEFAULT_MAX_PROBES: usize = 1024;
const MAX_SUBFLOW_DEPTH: usize = 3;

/// Renderer-independent navigation graph with deterministically sorted nodes,
/// deduplicated and merged edges, probe-limit truncation flag, and unreachable
/// node diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Graph {
    /// Dialog or flow name.
    pub name: String,
    /// Deterministically sorted graph nodes.
    pub nodes: Vec<Node>,
    /// Deterministically sorted, deduplicated and merged graph edges.
    pub edges: Vec<Edge>,
    /// `true` when probing hit the configured `max_probes` bound before exhausting all combinations.
    pub truncated: bool,
    /// Non-entry window/step node IDs unreachable from `__entry` along discovered edges.
    pub unreached: Vec<String>,
}

/// One node in a [`Graph`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// Stable node identifier.
    pub id: String,
    /// Human-readable label shown in DOT/Mermaid output.
    pub label: String,
    /// Structural role of the node.
    pub kind: NodeKind,
    /// Optional subgraph cluster name (subdialog or subflow namespace).
    pub group: Option<String>,
}

/// Role of a [`Node`] in a navigation graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NodeKind {
    /// Synthetic entry marker.
    Entry,
    /// Regular dialog window or flow step.
    Step,
    /// Dialog window accepting text input (`on_text`).
    Input,
    /// Flow step with no declared outgoing edges (transitions hidden inside handler).
    Opaque,
    /// Synthetic terminal marker (`done`, `back`, `complete`, `cancel`, subflow `return`).
    Terminal,
    /// External URL or `WebApp` target outside the bot.
    External,
}

/// One directed edge in a [`Graph`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    /// Source node ID.
    pub from: String,
    /// Destination node ID.
    pub to: String,
    /// Merged sorted edge label(s).
    pub label: String,
    /// Provenance of the edge.
    pub kind: EdgeKind,
}

/// How an [`Edge`] was discovered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EdgeKind {
    /// Declared statically in the builder (guaranteed to exist regardless of state).
    Declared,
    /// Discovered by probing pure renders/handlers with sample states and texts.
    Probed,
    /// Runtime history-dependent transition (`Back`).
    Unknown,
}

/// Default sample texts fed to `on_text` windows during [`of_dialog`].
#[must_use]
pub fn default_texts() -> Vec<String> {
    vec![String::from("sample")]
}

/// Build a deterministic module/architecture [`Graph`] directly from Telegram-independent
/// [`AppMetadata`], reusing [`to_dot`] and [`to_mermaid`] for arbitrary applications (`X04`).
///
/// Strictly separates `Declared` (contract), `Extracted` (static code/routes), and `Observed`
/// (trace) edges, and marks any [`EdgeResolution::Dynamic`] link with [`EdgeKind::Unknown`]
/// (dashed style in DOT/Mermaid) so unresolved runtime wiring is never hidden.
#[must_use]
pub fn of_app_metadata(meta: &AppMetadata) -> Graph {
    let mut node_map: BTreeMap<String, Node> = BTreeMap::new();
    for owner in &meta.owners {
        let id = format!("owner:{}", owner.name);
        node_map.insert(
            id.clone(),
            Node {
                id,
                label: format!("Owner: {} (ns={})", owner.name, owner.namespace),
                kind: NodeKind::Step,
                group: Some(String::from("owners")),
            },
        );
    }

    let mut edges: Vec<Edge> = Vec::with_capacity(meta.edges.len());
    for app_edge in &meta.edges {
        for endpoint in [&app_edge.from, &app_edge.to] {
            node_map
                .entry(endpoint.clone())
                .or_insert_with(|| classify_app_node(endpoint));
        }
        let origin_tag = match app_edge.origin {
            EdgeOrigin::Declared => "declared",
            EdgeOrigin::Extracted => "extracted",
            EdgeOrigin::Observed => "observed",
        };
        let (kind, label) = match &app_edge.resolution {
            EdgeResolution::Static => {
                let edge_kind = match app_edge.origin {
                    EdgeOrigin::Declared => EdgeKind::Declared,
                    EdgeOrigin::Extracted | EdgeOrigin::Observed => EdgeKind::Probed,
                };
                (edge_kind, format!("[{origin_tag}] {}", app_edge.label))
            }
            EdgeResolution::Dynamic { reason } => (
                EdgeKind::Unknown,
                format!("[{origin_tag}/dynamic: {reason}] {}", app_edge.label),
            ),
        };
        edges.push(Edge {
            from: app_edge.from.clone(),
            to: app_edge.to.clone(),
            label,
            kind,
        });
    }

    edges.sort_by(|a, b| {
        (&a.from, &a.to, &a.label, a.kind).cmp(&(&b.from, &b.to, &b.label, b.kind))
    });
    edges.dedup();

    let mut nodes: Vec<Node> = node_map.into_values().collect();
    nodes.sort_by(|a, b| (node_rank(a.kind), &a.id).cmp(&(node_rank(b.kind), &b.id)));

    Graph {
        name: meta.app_name.clone(),
        nodes,
        edges,
        truncated: false,
        unreached: Vec::new(),
    }
}

fn classify_app_node(id: &str) -> Node {
    if let Some(rest) = id.strip_prefix("owner:") {
        Node {
            id: id.to_owned(),
            label: format!("Owner: {rest}"),
            kind: NodeKind::Step,
            group: Some(String::from("owners")),
        }
    } else if let Some(rest) = id.strip_prefix("command:") {
        Node {
            id: id.to_owned(),
            label: format!("Command: {rest}"),
            kind: NodeKind::Input,
            group: Some(String::from("sources")),
        }
    } else if let Some(rest) = id.strip_prefix("route:") {
        Node {
            id: id.to_owned(),
            label: format!("Route: {rest}"),
            kind: NodeKind::Entry,
            group: Some(String::from("sources")),
        }
    } else if let Some(rest) = id.strip_prefix("event:") {
        Node {
            id: id.to_owned(),
            label: format!("Event: {rest}"),
            kind: NodeKind::Step,
            group: Some(String::from("events")),
        }
    } else if let Some(rest) = id.strip_prefix("effect:") {
        Node {
            id: id.to_owned(),
            label: format!("Effect: {rest}"),
            kind: NodeKind::External,
            group: Some(String::from("effects")),
        }
    } else if let Some(rest) = id.strip_prefix("adapter:") {
        Node {
            id: id.to_owned(),
            label: format!("Adapter: {rest}"),
            kind: NodeKind::External,
            group: Some(String::from("effects")),
        }
    } else {
        Node {
            id: id.to_owned(),
            label: id.to_owned(),
            kind: NodeKind::Step,
            group: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Dialog graph probing
// ---------------------------------------------------------------------------

/// Probe a [`Dialog`] using its initial state, [`default_texts`], and the default probe limit.
pub async fn of_dialog<State, A, D, E>(
    dialog: &Dialog<State, A, D, E>,
    ctx: &DialogCtx<A, D>,
) -> Graph
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    of_dialog_probing(dialog, ctx, &[], &default_texts(), DEFAULT_MAX_PROBES).await
}

/// Probe a [`Dialog`] across its initial state plus `states`, feeding `texts` to text windows,
/// bounded by `max_probes`.
///
/// Cycles terminate cleanly without hanging; hitting `max_probes` sets [`Graph::truncated`] to
/// `true`, and windows unreachable from `__entry` along discovered edges are listed in
/// [`Graph::unreached`].
pub async fn of_dialog_probing<State, A, D, E>(
    dialog: &Dialog<State, A, D, E>,
    ctx: &DialogCtx<A, D>,
    states: &[State],
    texts: &[String],
    max_probes: usize,
) -> Graph
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let compiled = dialog.compiled();
    let labels = (compiled.labels)(ctx);
    let translator = compiled.translator_for(ctx);
    let mut parent_states = vec![(compiled.initial_encoded)(ctx)];
    for st in states {
        let encoded = dialog.encode_state(st);
        if !parent_states.contains(&encoded) {
            parent_states.push(encoded);
        }
    }

    let (own_windows, sub_windows) = partition_windows(compiled);
    let mut budget = ProbeBudget::new(max_probes);
    let mut own_transitions = Vec::new();
    for win in &own_windows {
        probe_window(
            ctx,
            &labels,
            translator,
            win,
            &parent_states,
            texts,
            &mut budget,
            &mut own_transitions,
        )
        .await;
    }

    let mut all_discovered = own_transitions.clone();
    let sub_transitions = probe_subdialogs(
        compiled,
        ctx,
        &labels,
        translator,
        &sub_windows,
        texts,
        &mut budget,
        &mut all_discovered,
    )
    .await;

    let mut result_transitions = Vec::new();
    probe_sub_results(
        compiled,
        ctx,
        &all_discovered,
        &mut budget,
        &mut result_transitions,
    )
    .await;

    let mut transitions = own_transitions;
    transitions.extend(sub_transitions);
    transitions.extend(result_transitions);

    let (nodes, edges) = assemble_dialog_graph(compiled, &transitions);
    finish_graph(compiled.id.clone(), nodes, edges, budget.truncated)
}

type WindowList<'a, A, D, E> = Vec<&'a ErasedWindow<A, D, E>>;

fn partition_windows<A, D, E>(
    compiled: &CompiledDialog<A, D, E>,
) -> (WindowList<'_, A, D, E>, WindowList<'_, A, D, E>) {
    let mut own_windows = Vec::new();
    let mut sub_windows = Vec::new();
    for (id, win) in &compiled.windows {
        if split_namespace(id).0.is_none() {
            own_windows.push(win);
        } else {
            sub_windows.push(win);
        }
    }
    (own_windows, sub_windows)
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal graph probing helper threads shared context, labels, translator, and budget"
)]
async fn probe_subdialogs<A, D, E>(
    compiled: &CompiledDialog<A, D, E>,
    ctx: &DialogCtx<A, D>,
    labels: &Labels,
    translator: Option<&dyn Translator>,
    sub_windows: &[&ErasedWindow<A, D, E>],
    texts: &[String],
    budget: &mut ProbeBudget,
    all_discovered: &mut Vec<Transition>,
) -> Vec<Transition>
where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let mut probed: BTreeSet<(String, String)> = BTreeSet::new();
    let mut sub_transitions = Vec::new();
    let max_passes = compiled.subs.len().saturating_add(sub_windows.len());
    for _ in 0..=max_passes {
        let mut made_progress = false;
        for win in sub_windows {
            let Some(ns) = split_namespace(&win.id).0 else {
                continue;
            };
            let fresh_states: Vec<String> =
                sub_states_for(compiled, ctx, &win.id, ns, all_discovered)
                    .into_iter()
                    .filter(|st| probed.insert((win.id.clone(), st.clone())))
                    .collect();
            if fresh_states.is_empty() {
                continue;
            }
            made_progress = true;
            let start_len = sub_transitions.len();
            probe_window(
                ctx,
                labels,
                translator,
                win,
                &fresh_states,
                texts,
                budget,
                &mut sub_transitions,
            )
            .await;
            all_discovered.extend_from_slice(&sub_transitions[start_len..]);
        }
        if !made_progress || budget.truncated {
            break;
        }
    }
    sub_transitions
}

fn assemble_dialog_graph<A, D, E>(
    compiled: &CompiledDialog<A, D, E>,
    transitions: &[Transition],
) -> (Vec<Node>, Vec<Edge>) {
    let starters = sub_starters(transitions);
    let mut edges = vec![Edge {
        from: String::from(ENTRY_ID),
        to: compiled.initial.clone(),
        label: String::from("start"),
        kind: EdgeKind::Declared,
    }];
    for tr in transitions {
        edges.extend(edges_of_transition(tr, compiled, &starters));
    }
    for win in compiled.windows.values() {
        for widget in &win.widgets {
            for target in &widget.goto_targets {
                edges.push(Edge {
                    from: win.id.clone(),
                    to: target.clone(),
                    label: format!("widget:{}", widget.id),
                    kind: EdgeKind::Declared,
                });
            }
        }
    }
    let mut nodes = vec![Node {
        id: String::from(ENTRY_ID),
        label: compiled.id.clone(),
        kind: NodeKind::Entry,
        group: None,
    }];
    for win in compiled.windows.values() {
        let (group, label) = split_namespace(&win.id);
        let kind = if win.on_text.is_some() {
            NodeKind::Input
        } else {
            NodeKind::Step
        };
        nodes.push(Node {
            id: win.id.clone(),
            label: label.to_owned(),
            kind,
            group: group.map(ToOwned::to_owned),
        });
    }
    (nodes, edges)
}

#[derive(Clone, Debug)]
struct ProbeBudget {
    remaining: usize,
    truncated: bool,
}

impl ProbeBudget {
    const fn new(limit: usize) -> Self {
        Self {
            remaining: limit,
            truncated: false,
        }
    }

    const fn consume(&mut self) -> bool {
        if self.remaining == 0 {
            self.truncated = true;
            return false;
        }
        self.remaining -= 1;
        true
    }
}

#[derive(Clone, Debug)]
enum Transition {
    ToWindow {
        from: String,
        to: String,
        label: String,
        state: String,
    },
    SelfLoop {
        from: String,
        label: String,
    },
    ToDone {
        from: String,
        label: String,
        state: String,
    },
    ToBack {
        from: String,
        label: String,
    },
    ToSub {
        from: String,
        sub_id: String,
        label: String,
        args: BTreeMap<String, String>,
        state: String,
    },
    ToExternal {
        from: String,
        url: String,
        label: String,
    },
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal graph probing helper threads shared context, labels, translator, and budget"
)]
async fn probe_window<A, D, E>(
    ctx: &DialogCtx<A, D>,
    labels: &Labels,
    translator: Option<&dyn Translator>,
    window: &ErasedWindow<A, D, E>,
    states: &[String],
    texts: &[String],
    budget: &mut ProbeBudget,
    out: &mut Vec<Transition>,
) where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let namespace = split_namespace(&window.id).0.map(ToOwned::to_owned);
    for state in states {
        if !budget.consume() {
            return;
        }
        let rctx = RenderCtx::for_test(&ctx.locale, labels)
            .with_namespace(namespace.clone())
            .with_optional_translator(translator);
        let Ok(rendered) = (window.load_and_render)(state, ctx, &rctx).await else {
            continue;
        };

        let mut buttons: Vec<DialogButton> = rendered.buttons.into_iter().flatten().collect();
        for widget in &window.widgets {
            let store = WidgetStore::new();
            let wctx = WidgetRenderCtx {
                state,
                store: &store,
                labels,
                locale: &ctx.locale,
                translator,
            };
            buttons.extend(widget.render_rows(&wctx, ctx).into_iter().flatten());
        }

        for btn in buttons {
            if !budget.consume() {
                return;
            }
            probe_button(ctx, labels, translator, window, state, btn, out).await;
        }

        if let Some(on_text) = &window.on_text {
            for text in texts {
                if !budget.consume() {
                    return;
                }
                if let Ok(action) = (on_text)(state.clone(), text.clone(), ctx).await {
                    collect_action_transitions(&window.id, "text", action, out);
                }
            }
        }
    }
}

async fn probe_button<A, D, E>(
    ctx: &DialogCtx<A, D>,
    labels: &Labels,
    translator: Option<&dyn Translator>,
    window: &ErasedWindow<A, D, E>,
    state: &str,
    button: DialogButton,
    out: &mut Vec<Transition>,
) where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    match button {
        DialogButton::Action { action_id, .. } => {
            probe_action(
                ctx, labels, translator, window, state, &action_id, None, out,
            )
            .await;
        }
        DialogButton::ActionArg { action_id, arg, .. } => {
            probe_action(
                ctx,
                labels,
                translator,
                window,
                state,
                &action_id,
                Some(&arg),
                out,
            )
            .await;
        }
        DialogButton::Url { text, url } | DialogButton::WebApp { text, url } => {
            out.push(Transition::ToExternal {
                from: window.id.clone(),
                url,
                label: text,
            });
        }
        DialogButton::Noop { .. } => {}
        DialogButton::Back { .. } => {
            out.push(Transition::ToBack {
                from: window.id.clone(),
                label: String::from("back"),
            });
        }
        DialogButton::Goto { target, label, .. } => {
            let resolved = match split_namespace(&window.id).0 {
                Some(ns) => format!("{ns}{SUB_SEPARATOR}{target}"),
                None => target.clone(),
            };
            out.push(Transition::ToWindow {
                from: window.id.clone(),
                to: resolved,
                label: label.unwrap_or(target),
                state: state.to_owned(),
            });
        }
        DialogButton::StartSub { sub_id, label, .. } => {
            let resolved = match split_namespace(&window.id).0 {
                Some(ns) => format!("{ns}{SUB_SEPARATOR}{sub_id}"),
                None => sub_id.clone(),
            };
            out.push(Transition::ToSub {
                from: window.id.clone(),
                sub_id: resolved,
                label: label.unwrap_or(sub_id),
                args: BTreeMap::new(),
                state: state.to_owned(),
            });
        }
        DialogButton::Done { label, .. } => {
            out.push(Transition::ToDone {
                from: window.id.clone(),
                label: label.unwrap_or_else(|| String::from("done")),
                state: state.to_owned(),
            });
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal graph probing helper threads shared context, labels, translator, and output"
)]
async fn probe_action<A, D, E>(
    ctx: &DialogCtx<A, D>,
    labels: &Labels,
    translator: Option<&dyn Translator>,
    window: &ErasedWindow<A, D, E>,
    state: &str,
    action_id: &str,
    arg: Option<&str>,
    out: &mut Vec<Transition>,
) where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    if let Some((widget_id, cmd)) = parse_widget_action_id(action_id) {
        if let Some(widget) = window.widgets.iter().find(|w| w.id == widget_id) {
            let wctx = WidgetEventCtx {
                state: state.to_owned(),
                store: WidgetStore::new(),
                labels,
                ctx,
                translator,
            };
            match (widget.on_event)(wctx, cmd, arg).await {
                Ok(WidgetResult::StoreUpdated(_) | WidgetResult::StateUpdated(_)) => {
                    out.push(Transition::SelfLoop {
                        from: window.id.clone(),
                        label: format!("widget:{widget_id}"),
                    });
                }
                Ok(WidgetResult::Emit(action)) => {
                    let lbl = format!("{widget_id}:{cmd}");
                    collect_action_transitions(&window.id, &lbl, action, out);
                }
                Err(_) => {}
            }
        }
    } else {
        let ev = ActionEvent {
            action_id: action_id.to_owned(),
            arg: arg.map(ToOwned::to_owned),
        };
        if let Ok(action) = (window.on_action)(state.to_owned(), ev, ctx).await {
            collect_action_transitions(&window.id, action_id, action, out);
        }
    }
}

fn parse_widget_action_id(action_id: &str) -> Option<(&str, &str)> {
    let rest = action_id.strip_prefix("w:")?;
    let (widget_id, cmd) = rest.split_once(':')?;
    (!widget_id.is_empty() && !cmd.is_empty()).then_some((widget_id, cmd))
}

fn collect_action_transitions(
    from: &str,
    label: &str,
    action: DialogAction<String>,
    out: &mut Vec<Transition>,
) {
    match action {
        DialogAction::Stay(_) | DialogAction::Reject { .. } => out.push(Transition::SelfLoop {
            from: from.to_owned(),
            label: label.to_owned(),
        }),
        DialogAction::Goto { window_id, state } => out.push(Transition::ToWindow {
            from: from.to_owned(),
            to: window_id,
            label: label.to_owned(),
            state,
        }),
        DialogAction::Back(_) => out.push(Transition::ToBack {
            from: from.to_owned(),
            label: label.to_owned(),
        }),
        DialogAction::Done(state) => out.push(Transition::ToDone {
            from: from.to_owned(),
            label: label.to_owned(),
            state,
        }),
        DialogAction::StartSub {
            sub_id,
            args,
            state,
        } => out.push(Transition::ToSub {
            from: from.to_owned(),
            sub_id,
            label: label.to_owned(),
            args,
            state,
        }),
        DialogAction::Shown { action, .. } => {
            collect_action_transitions(from, label, *action, out);
        }
    }
}

fn sub_states_for<A, D, E>(
    compiled: &CompiledDialog<A, D, E>,
    ctx: &DialogCtx<A, D>,
    win_id: &str,
    sub_id: &str,
    transitions: &[Transition],
) -> Vec<String> {
    let Some(sub) = compiled.subs.get(sub_id) else {
        return Vec::new();
    };
    let mut states = Vec::new();
    for tr in transitions {
        if let Transition::ToSub {
            sub_id: found,
            args,
            state,
            ..
        } = tr
            && found == sub_id
        {
            let init = (sub.init)(ctx, state, args);
            if !states.contains(&init) {
                states.push(init);
            }
        } else if let Transition::ToWindow { to, state, .. } = tr
            && to == win_id
            && !states.contains(state)
        {
            states.push(state.clone());
        }
    }
    if states.is_empty() && !sub_id.contains(SUB_SEPARATOR) {
        let initial_parent = (compiled.initial_encoded)(ctx);
        states.push((sub.init)(ctx, &initial_parent, &BTreeMap::new()));
    }
    states
}

async fn probe_sub_results<A, D, E>(
    compiled: &CompiledDialog<A, D, E>,
    ctx: &DialogCtx<A, D>,
    transitions: &[Transition],
    budget: &mut ProbeBudget,
    out: &mut Vec<Transition>,
) where
    A: DialogApi + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    let mut done_states_by_sub: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for tr in transitions {
        if let Transition::ToDone { from, state, .. } = tr
            && let Some(ns) = split_namespace(from).0
        {
            let entry = done_states_by_sub.entry(ns.to_owned()).or_default();
            if !entry.contains(state) {
                entry.push(state.clone());
            }
        }
    }

    let mut seen: BTreeSet<(&str, &str, &str, String)> = BTreeSet::new();
    for tr in transitions {
        let Transition::ToSub {
            from,
            sub_id,
            args,
            state,
            ..
        } = tr
        else {
            continue;
        };
        let Some(sub) = compiled.subs.get(sub_id) else {
            continue;
        };
        let Some(window) = compiled.windows.get(from) else {
            continue;
        };
        let Some(handler) = window.on_sub_result.get(sub_id) else {
            continue;
        };
        let candidate_sub_states = match done_states_by_sub.get(sub_id) {
            Some(done_states) if !done_states.is_empty() => done_states.clone(),
            _ => vec![(sub.init)(ctx, state, args)],
        };
        for sub_state in candidate_sub_states {
            if !seen.insert((
                from.as_str(),
                sub_id.as_str(),
                state.as_str(),
                sub_state.clone(),
            )) {
                continue;
            }
            if !budget.consume() {
                return;
            }
            if let Ok(action) = (handler)(state.clone(), sub_state, ctx).await {
                let lbl = format!("{sub_id} result");
                collect_action_transitions(from, &lbl, action, out);
            }
        }
    }
}

fn sub_starters(transitions: &[Transition]) -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for tr in transitions {
        if let Transition::ToSub { from, sub_id, .. } = tr {
            let entry = map.entry(sub_id.clone()).or_default();
            if !entry.contains(from) {
                entry.push(from.clone());
            }
        }
    }
    map
}

fn edges_of_transition<A, D, E>(
    tr: &Transition,
    compiled: &CompiledDialog<A, D, E>,
    starters: &BTreeMap<String, Vec<String>>,
) -> Vec<Edge> {
    match tr {
        Transition::ToWindow {
            from, to, label, ..
        } => vec![Edge {
            from: from.clone(),
            to: to.clone(),
            label: label.clone(),
            kind: EdgeKind::Probed,
        }],
        Transition::SelfLoop { from, label } => vec![Edge {
            from: from.clone(),
            to: from.clone(),
            label: label.clone(),
            kind: EdgeKind::Probed,
        }],
        Transition::ToBack { from, label } => vec![Edge {
            from: from.clone(),
            to: String::from(BACK_ID),
            label: label.clone(),
            kind: EdgeKind::Unknown,
        }],
        Transition::ToExternal { from, url, label } => vec![Edge {
            from: from.clone(),
            to: format!("__url:{url}"),
            label: label.clone(),
            kind: EdgeKind::Declared,
        }],
        Transition::ToSub {
            from,
            sub_id,
            label,
            ..
        } => compiled.subs.get(sub_id).map_or_else(Vec::new, |sub| {
            vec![Edge {
                from: from.clone(),
                to: sub.initial.clone(),
                label: format!("{label} ▸ {sub_id}"),
                kind: EdgeKind::Declared,
            }]
        }),
        Transition::ToDone { from, label, .. } => {
            let returns = split_namespace(from)
                .0
                .and_then(|ns| starters.get(ns))
                .cloned()
                .unwrap_or_default();
            if returns.is_empty() {
                vec![Edge {
                    from: from.clone(),
                    to: String::from(DONE_ID),
                    label: label.clone(),
                    kind: EdgeKind::Probed,
                }]
            } else {
                returns
                    .into_iter()
                    .map(|parent| Edge {
                        from: from.clone(),
                        to: parent,
                        label: format!("{label} ▸ return"),
                        kind: EdgeKind::Probed,
                    })
                    .collect()
            }
        }
    }
}

fn split_namespace(id: &str) -> (Option<&str>, &str) {
    match id.rsplit_once(SUB_SEPARATOR) {
        Some((ns, leaf)) => (Some(ns), leaf),
        None => (None, id),
    }
}

// ---------------------------------------------------------------------------
// Declarative Flow graph
// ---------------------------------------------------------------------------

/// Build the declarative navigation graph of a [`Flow`] without executing any
/// step handler or side effect.
///
/// Steps without declared outgoing transitions are classified as [`NodeKind::Opaque`].
#[must_use]
pub fn of_flow<Step, D, Ctx, E, Out>(flow: &Flow<Step, D, Ctx, E, Out>) -> Graph
where
    Step: StepId,
{
    of_flow_metadata(&flow.graph_metadata())
}

/// Build the declarative navigation graph directly from [`FlowGraphMetadata`].
///
/// Expands nested subflows up to depth 3, setting [`Graph::truncated`] when
/// deeper subflows are present.
#[must_use]
pub fn of_flow_metadata(meta: &FlowGraphMetadata) -> Graph {
    let (mut nodes, mut edges, truncated) = metadata_graph(meta, "", None, MAX_SUBFLOW_DEPTH);
    nodes.insert(
        0,
        Node {
            id: String::from(ENTRY_ID),
            label: meta.name.clone(),
            kind: NodeKind::Entry,
            group: None,
        },
    );
    edges.insert(
        0,
        Edge {
            from: String::from(ENTRY_ID),
            to: meta.initial_step.clone(),
            label: String::from("start"),
            kind: EdgeKind::Declared,
        },
    );
    finish_graph(meta.name.clone(), nodes, edges, truncated)
}

fn metadata_graph(
    meta: &FlowGraphMetadata,
    prefix: &str,
    group_name: Option<&str>,
    depth: usize,
) -> (Vec<Node>, Vec<Edge>, bool) {
    let group = group_name.map(ToOwned::to_owned);
    let mut nodes: Vec<Node> = meta
        .steps
        .iter()
        .map(|step| Node {
            id: format!("{prefix}{step}"),
            label: step.clone(),
            kind: NodeKind::Step,
            group: group.clone(),
        })
        .collect();

    let mut edges = Vec::new();
    collect_metadata_edges(meta, prefix, &mut edges);

    let mut truncated = false;
    if depth == 0 {
        truncated = !meta.subflows.is_empty();
    } else {
        let mut name_counts: BTreeMap<&str, usize> = BTreeMap::new();
        for (trigger, sub_meta, _) in &meta.subflows {
            if !trigger.is_empty() {
                *name_counts.entry(sub_meta.name.as_str()).or_insert(0) += 1;
            }
        }
        let mut site_counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        for (trigger, sub_meta, return_step) in &meta.subflows {
            if trigger.is_empty() {
                continue;
            }
            let duplicate_name = name_counts
                .get(sub_meta.name.as_str())
                .copied()
                .unwrap_or(0)
                > 1;
            let site_occ = {
                let entry = site_counts
                    .entry((trigger.as_str(), sub_meta.name.as_str()))
                    .or_insert(0);
                *entry += 1;
                *entry
            };
            let sub_scope = if duplicate_name {
                if site_occ > 1 {
                    format!("{}@{trigger}#{site_occ}", sub_meta.name)
                } else {
                    format!("{}@{trigger}", sub_meta.name)
                }
            } else {
                sub_meta.name.clone()
            };
            let sub_prefix = format!("{prefix}{sub_scope}.");
            let sub_group = if prefix.is_empty() {
                sub_scope
            } else {
                format!("{prefix}{sub_scope}")
            };
            let (sub_nodes, sub_edges, sub_truncated) =
                metadata_graph(sub_meta, &sub_prefix, Some(&sub_group), depth - 1);
            truncated |= sub_truncated;
            nodes.push(Node {
                id: format!("{sub_prefix}__return"),
                label: String::from("return"),
                kind: NodeKind::Terminal,
                group: Some(sub_group),
            });
            nodes.extend(sub_nodes);
            edges.extend(sub_edges);
            edges.push(Edge {
                from: format!("{prefix}{trigger}"),
                to: format!("{sub_prefix}{}", sub_meta.initial_step),
                label: format!("subflow {}", sub_meta.name),
                kind: EdgeKind::Declared,
            });
            edges.push(Edge {
                from: format!("{sub_prefix}__return"),
                to: format!("{prefix}{return_step}"),
                label: String::from("return"),
                kind: EdgeKind::Declared,
            });
        }
    }

    for node in &mut nodes {
        if node.kind == NodeKind::Step && !edges.iter().any(|e| e.from == node.id) {
            node.kind = NodeKind::Opaque;
        }
    }
    (nodes, edges, truncated)
}

fn collect_metadata_edges(meta: &FlowGraphMetadata, prefix: &str, edges: &mut Vec<Edge>) {
    for (from, targets, fallback) in &meta.conditionals {
        for (idx, target) in targets.iter().enumerate() {
            edges.push(Edge {
                from: format!("{prefix}{from}"),
                to: format!("{prefix}{target}"),
                label: format!("if #{}", idx + 1),
                kind: EdgeKind::Declared,
            });
        }
        edges.push(Edge {
            from: format!("{prefix}{from}"),
            to: format!("{prefix}{fallback}"),
            label: String::from("else"),
            kind: EdgeKind::Declared,
        });
    }

    for parallel in &meta.parallels {
        for step in &parallel.steps {
            edges.push(Edge {
                from: format!("{prefix}{}", parallel.trigger_step),
                to: format!("{prefix}{step}"),
                label: String::from("parallel"),
                kind: EdgeKind::Declared,
            });
            edges.push(Edge {
                from: format!("{prefix}{step}"),
                to: format!("{prefix}{}", parallel.join_step),
                label: String::from("join"),
                kind: EdgeKind::Declared,
            });
        }
    }

    for declared in &meta.declared_transitions {
        for target in &declared.targets {
            match target {
                DeclaredTarget::ToStep(step) => edges.push(Edge {
                    from: format!("{prefix}{}", declared.from),
                    to: format!("{prefix}{step}"),
                    label: String::from("next"),
                    kind: EdgeKind::Declared,
                }),
                DeclaredTarget::ToComplete => {
                    let target = if prefix.is_empty() {
                        String::from(COMPLETE_ID)
                    } else {
                        format!("{prefix}__return")
                    };
                    edges.push(Edge {
                        from: format!("{prefix}{}", declared.from),
                        to: target,
                        label: String::from("complete"),
                        kind: EdgeKind::Declared,
                    });
                }
                DeclaredTarget::ToCancel => edges.push(Edge {
                    from: format!("{prefix}{}", declared.from),
                    to: String::from(CANCEL_ID),
                    label: String::from("cancel"),
                    kind: EdgeKind::Declared,
                }),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Normalization & reachability
// ---------------------------------------------------------------------------

fn finish_graph(name: String, mut nodes: Vec<Node>, edges: Vec<Edge>, truncated: bool) -> Graph {
    let edges = drop_covered_declarations(merge_edges(edges));
    nodes.extend(synthetic_nodes(&edges));

    let mut seen = BTreeSet::new();
    nodes.retain(|n| seen.insert(n.id.clone()));

    nodes.sort_by(|left, right| {
        node_rank(left.kind)
            .cmp(&node_rank(right.kind))
            .then_with(|| {
                left.group
                    .as_deref()
                    .unwrap_or("")
                    .cmp(right.group.as_deref().unwrap_or(""))
            })
            .then_with(|| left.id.cmp(&right.id))
    });

    let reachable = compute_reachable(&edges);
    let unreached: Vec<String> = nodes
        .iter()
        .filter(|n| {
            matches!(n.kind, NodeKind::Step | NodeKind::Input | NodeKind::Opaque)
                && !reachable.contains(&n.id)
        })
        .map(|n| n.id.clone())
        .collect();

    Graph {
        name,
        nodes,
        edges,
        truncated,
        unreached,
    }
}

fn compute_reachable(edges: &[Edge]) -> BTreeSet<String> {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    visited.insert(String::from(ENTRY_ID));
    queue.push_back(String::from(ENTRY_ID));

    while let Some(curr) = queue.pop_front() {
        for edge in edges {
            if edge.from == curr && visited.insert(edge.to.clone()) {
                queue.push_back(edge.to.clone());
            }
        }
    }
    visited
}

fn drop_covered_declarations(edges: Vec<Edge>) -> Vec<Edge> {
    let probed_pairs: BTreeSet<(&str, &str)> = edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Probed)
        .map(|e| (e.from.as_str(), e.to.as_str()))
        .collect();
    let keep: Vec<bool> = edges
        .iter()
        .map(|e| {
            e.kind != EdgeKind::Declared
                || !probed_pairs.contains(&(e.from.as_str(), e.to.as_str()))
        })
        .collect();
    edges
        .into_iter()
        .zip(keep)
        .filter_map(|(edge, k)| k.then_some(edge))
        .collect()
}

fn merge_edges(edges: Vec<Edge>) -> Vec<Edge> {
    let mut grouped: BTreeMap<(String, String, EdgeKind), BTreeSet<String>> = BTreeMap::new();
    for edge in edges {
        let entry = grouped.entry((edge.from, edge.to, edge.kind)).or_default();
        if !edge.label.is_empty() {
            entry.insert(edge.label);
        }
    }
    let mut merged: Vec<Edge> = grouped
        .into_iter()
        .map(|((from, to, kind), labels)| Edge {
            from,
            to,
            label: join_labels(&labels),
            kind,
        })
        .collect();
    merged.sort_by(|left, right| {
        left.from
            .cmp(&right.from)
            .then_with(|| left.to.cmp(&right.to))
            .then_with(|| left.label.cmp(&right.label))
    });
    merged
}

fn join_labels(labels: &BTreeSet<String>) -> String {
    if labels.len() > MAX_MERGED_LABELS {
        let head = labels
            .iter()
            .take(MAX_MERGED_LABELS)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        format!("{head}…")
    } else {
        labels.iter().cloned().collect::<Vec<_>>().join(", ")
    }
}

fn synthetic_nodes(edges: &[Edge]) -> Vec<Node> {
    let mut out = Vec::new();
    for edge in edges {
        match edge.to.as_str() {
            DONE_ID => out.push(Node {
                id: String::from(DONE_ID),
                label: String::from("done"),
                kind: NodeKind::Terminal,
                group: None,
            }),
            BACK_ID => out.push(Node {
                id: String::from(BACK_ID),
                label: String::from("back"),
                kind: NodeKind::Terminal,
                group: None,
            }),
            COMPLETE_ID => out.push(Node {
                id: String::from(COMPLETE_ID),
                label: String::from("complete"),
                kind: NodeKind::Terminal,
                group: None,
            }),
            CANCEL_ID => out.push(Node {
                id: String::from(CANCEL_ID),
                label: String::from("cancel"),
                kind: NodeKind::Terminal,
                group: None,
            }),
            other => {
                if let Some(url) = other.strip_prefix("__url:") {
                    out.push(Node {
                        id: other.to_owned(),
                        label: url.to_owned(),
                        kind: NodeKind::External,
                        group: None,
                    });
                }
            }
        }
    }
    out
}

const fn node_rank(kind: NodeKind) -> u8 {
    match kind {
        NodeKind::Entry => 0,
        NodeKind::Step | NodeKind::Input | NodeKind::Opaque => 1,
        NodeKind::Terminal => 2,
        NodeKind::External => 3,
    }
}

// ---------------------------------------------------------------------------
// DOT & Mermaid renderers
// ---------------------------------------------------------------------------

/// Render a [`Graph`] as deterministic Graphviz DOT, escaping labels, grouping
/// subdialog/subflow clusters, styling unreachable nodes, and emitting
/// `// unreached:` and `// truncated:` annotations when applicable.
#[must_use]
pub fn to_dot(graph: &Graph) -> String {
    let unreached_set: BTreeSet<&str> = graph.unreached.iter().map(String::as_str).collect();
    let mut out = format!(
        "digraph \"{}\" {{\n  rankdir=LR;\n  node [shape=box, style=rounded, fontname=\"Helvetica\"];\n  edge [fontname=\"Helvetica\", fontsize=10];\n\n",
        dot_escape(&graph.name)
    );

    let (grouped, plain): (Vec<&Node>, Vec<&Node>) =
        graph.nodes.iter().partition(|n| n.group.is_some());

    for node in &plain {
        let _ = writeln!(
            out,
            "  {}",
            dot_node(node, unreached_set.contains(node.id.as_str()))
        );
    }

    for (name, cluster_nodes) in group_by_name(&grouped) {
        let escaped = dot_escape(&name);
        let _ = writeln!(
            out,
            "  subgraph \"cluster_{escaped}\" {{\n    label=\"{escaped}\";\n    style=dashed;\n    color=\"#999999\";"
        );
        for node in cluster_nodes {
            let _ = writeln!(
                out,
                "    {}",
                dot_node(node, unreached_set.contains(node.id.as_str()))
            );
        }
        out.push_str("  }\n");
    }

    for edge in &graph.edges {
        let _ = writeln!(
            out,
            "  \"{}\" -> \"{}\" [label=\"{}\"{}];",
            dot_escape(&edge.from),
            dot_escape(&edge.to),
            dot_escape(&edge.label),
            dot_edge_style(edge.kind),
        );
    }
    if !graph.unreached.is_empty() {
        let listed = graph
            .unreached
            .iter()
            .map(|id| dot_escape(id))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "  // unreached: {listed}");
    }
    if graph.truncated {
        out.push_str("  // truncated: probe limit reached\n");
    }
    out.push_str("}\n");
    out
}

/// Render a [`Graph`] as a deterministic Mermaid `flowchart LR`, assigning safe
/// synthetic node IDs, escaping pipe/newline characters, styling unreachable nodes,
/// and emitting `%% unreached:` and `%% truncated:` annotations when applicable.
#[must_use]
pub fn to_mermaid(graph: &Graph) -> String {
    let mut ids: BTreeMap<&str, String> = BTreeMap::new();
    for node in &graph.nodes {
        let next = ids.len();
        ids.entry(node.id.as_str())
            .or_insert_with(|| format!("n{next}"));
    }
    for edge in &graph.edges {
        for endpoint in [edge.from.as_str(), edge.to.as_str()] {
            let next = ids.len();
            ids.entry(endpoint).or_insert_with(|| format!("n{next}"));
        }
    }

    let mut out = String::from("flowchart LR\n");
    let (grouped, plain): (Vec<&Node>, Vec<&Node>) =
        graph.nodes.iter().partition(|n| n.group.is_some());

    for node in &plain {
        let _ = writeln!(out, "  {}", mermaid_node(node, short_id(&ids, &node.id)));
    }

    for (idx, (name, cluster_nodes)) in group_by_name(&grouped).into_iter().enumerate() {
        let _ = writeln!(out, "  subgraph g{idx}[\"{}\"]", mermaid_escape(&name));
        for node in cluster_nodes {
            let _ = writeln!(out, "    {}", mermaid_node(node, short_id(&ids, &node.id)));
        }
        out.push_str("  end\n");
    }

    for edge in &graph.edges {
        let arrow = if edge.kind == EdgeKind::Unknown {
            " -.->"
        } else {
            " -->"
        };
        if edge.label.is_empty() {
            let _ = writeln!(
                out,
                "  {}{arrow} {}",
                short_id(&ids, &edge.from),
                short_id(&ids, &edge.to)
            );
        } else {
            let _ = writeln!(
                out,
                "  {}{arrow}|\"{}\"| {}",
                short_id(&ids, &edge.from),
                mermaid_escape(&edge.label),
                short_id(&ids, &edge.to)
            );
        }
    }

    if !graph.unreached.is_empty() {
        let listed = graph
            .unreached
            .iter()
            .map(|id| mermaid_escape(id))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "  %% unreached: {listed}");
        let unreached_ids: Vec<&str> = graph
            .unreached
            .iter()
            .filter_map(|id| ids.get(id.as_str()).map(String::as_str))
            .collect();
        if !unreached_ids.is_empty() {
            out.push_str("  classDef unreached stroke-dasharray: 5 5,stroke:#cc4444;\n");
            let _ = writeln!(out, "  class {} unreached", unreached_ids.join(","));
        }
    }
    if graph.truncated {
        out.push_str("  %% truncated: probe limit reached\n");
    }
    out
}

fn short_id<'a>(ids: &'a BTreeMap<&str, String>, id: &str) -> &'a str {
    ids.get(id).map_or("n_unknown", String::as_str)
}

fn dot_node(node: &Node, is_unreached: bool) -> String {
    format!(
        "\"{}\" [label=\"{}\"{}];",
        dot_escape(&node.id),
        dot_escape(&node.label),
        dot_node_style(node.kind, is_unreached),
    )
}

const fn dot_node_style(kind: NodeKind, is_unreached: bool) -> &'static str {
    if is_unreached {
        return match kind {
            NodeKind::Input => {
                ", style=\"rounded,filled,dashed\", fillcolor=\"#eef6ec\", color=\"#cc4444\""
            }
            NodeKind::Step | NodeKind::Opaque => ", style=\"rounded,dashed\", color=\"#cc4444\"",
            NodeKind::Entry => ", shape=circle, style=filled, fillcolor=\"#d9e8ff\"",
            NodeKind::Terminal => ", shape=doublecircle, style=filled, fillcolor=\"#f2f2f2\"",
            NodeKind::External => ", shape=note, color=\"#999999\"",
        };
    }
    match kind {
        NodeKind::Entry => ", shape=circle, style=filled, fillcolor=\"#d9e8ff\"",
        NodeKind::Step => "",
        NodeKind::Input => ", style=\"rounded,filled\", fillcolor=\"#eef6ec\"",
        NodeKind::Opaque => ", style=\"rounded,dashed\", color=\"#999999\"",
        NodeKind::Terminal => ", shape=doublecircle, style=filled, fillcolor=\"#f2f2f2\"",
        NodeKind::External => ", shape=note, color=\"#999999\"",
    }
}

const fn dot_edge_style(kind: EdgeKind) -> &'static str {
    match kind {
        EdgeKind::Declared => "",
        EdgeKind::Probed => ", color=\"#555555\"",
        EdgeKind::Unknown => ", style=dashed, color=\"#999999\"",
    }
}

fn dot_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

fn mermaid_node(node: &Node, id: &str) -> String {
    let label = format!("\"{}\"", mermaid_escape(&node.label));
    match node.kind {
        NodeKind::Entry | NodeKind::Terminal => format!("{id}([{label}])"),
        NodeKind::Input => format!("{id}[/{label}/]"),
        NodeKind::External => format!("{id}>{label}]"),
        NodeKind::Step | NodeKind::Opaque => format!("{id}[{label}]"),
    }
}

fn mermaid_escape(value: &str) -> String {
    value
        .replace('"', "#quot;")
        .replace('|', "#124;")
        .replace(['\r', '\n'], " ")
}

fn group_by_name<'a>(nodes: &[&'a Node]) -> Vec<(String, Vec<&'a Node>)> {
    let mut map: BTreeMap<String, Vec<&'a Node>> = BTreeMap::new();
    for &node in nodes {
        let key = node.group.clone().unwrap_or_default();
        map.entry(key).or_default().push(node);
    }
    map.into_iter().collect()
}
