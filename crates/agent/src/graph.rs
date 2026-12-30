//! Durable multi-agent workflow & DAG composition (`GraphBuilder<S>`, `GraphRunner<S, H>`)
//! built directly over [`DurableHost`], [`relega_storage::StepJournal`], and [`relega_storage::AwakeableRegistry`].
//!
//! Supported nodes and edges:
//! - **Nodes:** `Agent` (delegating to any [`DurableAgentRunner`]), `RustFn` (0-token deterministic
//!   step), `HumanGate` (durable `Awakeable` checkpoint), `Parallel` (true concurrent `JoinSet`
//!   fan-out with deterministic branch merge), and `MapReduce` (dynamic fan-out + ordered reducer).
//! - **Edges:** `Sequential`, `Conditional` (deterministic Rust predicate), and `LlmRouter`
//!   (validated model-chosen branch memoized in `StepJournal`), guarded by `max_node_visits`.
//! - **Parallel HITL:** Completed branches inside `Parallel` / `MapReduce` persist immediately to
//!   `StepJournal` and never re-execute; suspended branches surface in
//!   [`GraphOutcome::AwaitingApproval`] and merge deterministically once all approvals resolve.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use relega_core::messaging::DeliveryPolicy;
use relega_omni::{ChannelPeer, OmniKey};
use relega_storage::{
    AdmitOutcome, AdmitRequest, AwakeableId, DurableError, DurableExecutionEnvelope, DurableHost,
    ExecutionError, ExecutionStatus, TurnCommit, TurnCommitKind,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::hitl::{ApprovalStatus, ApprovalTarget, PendingApproval};
use crate::media::PromptCachePolicy;
use crate::provider::{ChatMessage, LlmProvider, LlmRequest, ProviderError};
use crate::runner::{AgentError, AgentTurnOutcome, DurableAgentRunner};

/// Durable codec tag for graph workflow turns on [`DurableHost`].
pub const GRAPH_TURN_CODEC: &str = "relega.agent.graph.v1";
/// Current persisted schema version of [`GraphRunState`].
pub const GRAPH_SCHEMA_VERSION: u32 = 1;
/// Default maximum total node executions per graph run (cycle guard).
pub const DEFAULT_MAX_NODE_VISITS: u32 = 32;
/// Default concurrency cap for `Parallel` and `MapReduce` fan-out.
pub const DEFAULT_GRAPH_CONCURRENCY: usize = 8;

/// Boxed `Send` future used across graph node executors.
pub type GraphFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Errors returned while validating or executing a [`CompiledGraph`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum GraphError {
    /// Graph definition failed structural validation during `build()`.
    #[error("invalid graph definition: {0}")]
    InvalidGraph(String),
    /// Cycle guard exceeded `max_node_visits`.
    #[error("graph exceeded max_node_visits ({limit}) at node `{node_id}`")]
    MaxVisitsExceeded {
        /// Node that tripped the cycle cap.
        node_id: String,
        /// Configured ceiling.
        limit: u32,
    },
    /// Underlying durable host storage error.
    #[error("durable host error: {0}")]
    Durable(#[from] DurableError),
    /// Step journal or awakeable error.
    #[error("durable execution error: {0}")]
    Execution(#[from] ExecutionError),
    /// Child `DurableAgentRunner` failed.
    #[error("child agent error: {0}")]
    Agent(#[from] AgentError),
    /// LLM router edge failed.
    #[error("LLM router error: {0}")]
    Provider(#[from] ProviderError),
    /// Serialization / state codec error.
    #[error("graph codec error: {0}")]
    Codec(String),
    /// Referenced run or approval ID was not found.
    #[error("graph run or approval not found: {0}")]
    NotFound(String),
    /// User-defined node or reducer returned an error.
    #[error("graph node `{node_id}` failed: {message}")]
    NodeFailed {
        /// Failing node identifier.
        node_id: String,
        /// Diagnostic message.
        message: String,
    },
}

/// Lifecycle status of a persisted durable graph run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphRunStatus {
    /// Actively advancing through nodes.
    Running,
    /// Suspended awaiting one or more HITL approvals (`HumanGate`, `Agent`, or parallel branches).
    AwaitingApproval,
    /// Completed cleanly at a terminal node.
    Completed,
    /// Halted due to error or cycle guard.
    Failed,
}

/// Identifies which node or parallel branch owns a suspended [`GraphPendingApproval`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum ApprovalScope {
    /// Top-level `HumanGate` node.
    HumanGate {
        /// Graph node ID.
        node_id: String,
        /// Durable awakeable token.
        awakeable_id: AwakeableId,
    },
    /// Single top-level `Agent` node.
    AgentNode {
        /// Graph node ID.
        node_id: String,
        /// Deterministic child `DurableAgentRunner` run ID.
        child_run_id: String,
    },
    /// One branch inside a `Parallel` fan-out node.
    ParallelBranch {
        /// Owning `Parallel` node ID.
        node_id: String,
        /// Declared branch ID.
        branch_id: String,
        /// Deterministic child `DurableAgentRunner` run ID.
        child_run_id: String,
    },
    /// One item worker inside a `MapReduce` fan-out node.
    MapItem {
        /// Owning `MapReduce` node ID.
        node_id: String,
        /// Zero-based item index.
        item_index: usize,
        /// Deterministic child `DurableAgentRunner` run ID.
        child_run_id: String,
    },
}

/// One active HITL approval ticket blocking a durable graph run (or one branch inside a parallel barrier).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphPendingApproval {
    /// Unique approval ID passed back to [`GraphRunner::decide_approval`].
    pub approval_id: String,
    /// Scope identifying which node / branch / map item owns this ticket.
    pub scope: ApprovalScope,
    /// Underlying HITL approval metadata & rendered screen coordinates.
    pub ticket: PendingApproval,
}

/// Execution trace record for one completed or suspended graph node visit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphNodeTrace {
    /// Visit index (`0`, `1`, ...).
    pub visit: u32,
    /// Node identifier.
    pub node_id: String,
    /// Node category (`"rust_fn"`, `"agent"`, `"human_gate"`, `"parallel"`, `"map_reduce"`).
    pub kind: String,
    /// Outcome (`"completed"`, `"awaiting_approval"`, `"replayed"`).
    pub status: String,
}

/// Persisted durable graph run state stored inside [`DurableExecutionEnvelope`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphRunState<S> {
    /// Unique durable graph run identifier.
    pub run_id: String,
    /// Logical graph identifier (`CompiledGraph::graph_id`).
    pub graph_id: String,
    /// Originating channel peer.
    pub peer: ChannelPeer,
    /// Current lifecycle status.
    pub status: GraphRunStatus,
    /// Next node ID to execute (`None` once completed).
    pub current_node: Option<String>,
    /// Total node visits performed so far (enforces `max_node_visits`).
    pub visits: u32,
    /// Current shared typed workflow state `S`.
    pub state: S,
    /// Active HITL approvals blocking progress (supports multiple concurrent parallel branches).
    #[serde(default)]
    pub pending_approvals: Vec<GraphPendingApproval>,
    /// Ordered node execution trace.
    #[serde(default)]
    pub trace: Vec<GraphNodeTrace>,
    /// Monotonic receipt sequence counter preventing rapid sub-ms commit collisions.
    #[serde(default)]
    pub receipt_seq: u64,
}

/// Outcome returned by [`GraphRunner::start_or_resume`], [`GraphRunner::resume`], or
/// [`GraphRunner::decide_approval`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GraphOutcome<S> {
    /// Graph reached a terminal edge cleanly.
    Completed {
        /// Graph run ID.
        run_id: String,
        /// Final workflow state `S`.
        state: S,
        /// Ordered node execution trace.
        trace: Vec<GraphNodeTrace>,
    },
    /// Graph paused awaiting human approval on a `HumanGate`, `Agent`, `Parallel`, or `MapReduce` branch.
    AwaitingApproval {
        /// Graph run ID.
        run_id: String,
        /// Active approval tickets (one or more when parallel branches pause simultaneously).
        pending: Vec<GraphPendingApproval>,
        /// Workflow state snapshot at suspension.
        state: S,
    },
}

/// Outcome of executing one child agent (or branch worker).
#[derive(Clone, Debug)]
pub enum BranchExecOutcome {
    /// Branch completed with a serializable JSON value merged into shared state `S`.
    Completed(Value),
    /// Branch suspended awaiting HITL approval inside a child `DurableAgentRunner`.
    AwaitingApproval {
        /// Child agent run ID.
        child_run_id: String,
        /// Child pending HITL ticket.
        ticket: Box<PendingApproval>,
    },
}

/// Object-safe bridge allowing any [`DurableAgentRunner`] (regardless of LLM provider type `P`)
/// to participate as a graph node, parallel branch, or map-reduce worker.
pub trait GraphAgentBridge: Send + Sync {
    /// Start or resume a child durable agent run with `prompt`.
    fn start_or_resume<'a>(
        &'a self,
        child_run_id: &'a str,
        peer: ChannelPeer,
        prompt: String,
    ) -> GraphFuture<'a, Result<AgentTurnOutcome, AgentError>>;

    /// Deliver an approval decision to a suspended child durable agent run.
    fn decide_approval<'a>(
        &'a self,
        child_run_id: &'a str,
        approval_id: &'a str,
        approver_peer: ChannelPeer,
        approved: bool,
        edited_args: Option<Value>,
        approver_roles: &'a [String],
    ) -> GraphFuture<'a, Result<AgentTurnOutcome, AgentError>>;
}

impl<P, H> GraphAgentBridge for DurableAgentRunner<P, H>
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
{
    fn start_or_resume<'a>(
        &'a self,
        child_run_id: &'a str,
        peer: ChannelPeer,
        prompt: String,
    ) -> GraphFuture<'a, Result<AgentTurnOutcome, AgentError>> {
        let key = OmniKey::per_channel(&peer);
        Box::pin(async move {
            DurableAgentRunner::start_or_resume(self, child_run_id, &key, peer, prompt, None).await
        })
    }

    fn decide_approval<'a>(
        &'a self,
        child_run_id: &'a str,
        approval_id: &'a str,
        approver_peer: ChannelPeer,
        approved: bool,
        edited_args: Option<Value>,
        approver_roles: &'a [String],
    ) -> GraphFuture<'a, Result<AgentTurnOutcome, AgentError>> {
        let roles = approver_roles.to_vec();
        Box::pin(async move {
            DurableAgentRunner::decide_approval(
                self,
                child_run_id,
                approval_id,
                None,
                &approver_peer,
                None,
                &roles,
                approved,
                edited_args,
                None,
            )
            .await
            .map(|(_ticket, outcome)| outcome)
        })
    }
}

type RustNodeFn<S> = Arc<dyn Fn(&mut S) -> GraphFuture<'_, Result<(), GraphError>> + Send + Sync>;
type PromptFn<S> = Arc<dyn Fn(&S) -> String + Send + Sync>;
type AgentOutputMergeFn<S> = Arc<dyn Fn(&mut S, String) -> Result<(), GraphError> + Send + Sync>;
type BranchMergeFn<S> = Arc<dyn Fn(&mut S, Value) -> Result<(), GraphError> + Send + Sync>;
type GateDecisionFn<S> =
    Arc<dyn Fn(&mut S, bool, Option<Value>) -> Result<(), GraphError> + Send + Sync>;
type ConditionalEdgeFn<S> = Arc<dyn Fn(&S) -> Option<String> + Send + Sync>;
type ItemsFn<S> = Arc<dyn Fn(&S) -> Vec<Value> + Send + Sync>;
type ReduceFn<S> = Arc<dyn Fn(&mut S, Vec<Value>) -> Result<(), GraphError> + Send + Sync>;
type ParallelRustFn<S> =
    Arc<dyn Fn(S) -> GraphFuture<'static, Result<Value, GraphError>> + Send + Sync>;
type MapRustFn<S> =
    Arc<dyn Fn(S, Value) -> GraphFuture<'static, Result<Value, GraphError>> + Send + Sync>;
type MapPromptFn<S> = Arc<dyn Fn(&S, &Value) -> String + Send + Sync>;

/// Specification for a top-level `Agent` node delegating to a [`GraphAgentBridge`].
pub struct AgentNodeSpec<S> {
    /// Child durable agent runner bridge.
    pub agent: Arc<dyn GraphAgentBridge>,
    /// Builds the prompt fed into the specialist agent from shared state `S`.
    pub prompt_fn: PromptFn<S>,
    /// Merges the specialist agent's final answer string back into shared state `S`.
    pub merge_fn: AgentOutputMergeFn<S>,
}

/// Specification for a native `HumanGate` node pausing on a durable `Awakeable`.
pub struct HumanGateSpec<S> {
    /// Renders the approval description/prompt from shared state `S`.
    pub prompt_fn: PromptFn<S>,
    /// Required approver authorization target.
    pub target: ApprovalTarget,
    /// Durable timeout in milliseconds.
    pub timeout_ms: u64,
    /// Allow operator/user to edit JSON payload before approving.
    pub allow_edit_args: bool,
    /// Deterministic state mutation invoked with `(state, approved, edited_payload)`.
    pub on_decision: GateDecisionFn<S>,
}

/// Execution body of one branch inside a [`ParallelNodeSpec`].
pub enum ParallelBranchKind<S> {
    /// Pure async Rust worker taking a cloned snapshot of `S` and returning a JSON value.
    RustFn(ParallelRustFn<S>),
    /// Specialist durable agent runner (may independently suspend on HITL!).
    Agent {
        /// Child agent bridge.
        agent: Arc<dyn GraphAgentBridge>,
        /// Prompt builder from shared state snapshot `S`.
        prompt_fn: PromptFn<S>,
    },
}

/// One named concurrent branch inside a `Parallel` fan-out node.
pub struct ParallelBranch<S> {
    /// Unique branch identifier within the owning `Parallel` node.
    pub branch_id: String,
    /// Execution body (Rust worker or child `DurableAgentRunner`).
    pub kind: ParallelBranchKind<S>,
    /// Deterministic merge function applying this branch's JSON result into shared state `S`.
    pub merge_fn: BranchMergeFn<S>,
}

/// Specification for a true concurrent `Parallel` fan-out/fan-in node.
pub struct ParallelNodeSpec<S> {
    /// Branches executed concurrently via `JoinSet` and merged in declared order `0..N`.
    pub branches: Vec<ParallelBranch<S>>,
    /// Concurrency cap (defaults to [`DEFAULT_GRAPH_CONCURRENCY`]).
    pub max_concurrency: usize,
}

/// Worker strategy for one item inside a [`MapReduceNodeSpec`].
pub enum MapWorkerKind<S> {
    /// Pure async Rust worker taking `(state_snapshot, item_value)`.
    RustFn(MapRustFn<S>),
    /// Specialist durable agent runner taking a prompt built from `(state_snapshot, item_value)`
    /// (may independently suspend on HITL!).
    Agent {
        /// Child agent bridge.
        agent: Arc<dyn GraphAgentBridge>,
        /// Builds the per-item prompt from `(&S, &Value)`.
        prompt_fn: MapPromptFn<S>,
    },
}

/// Specification for a dynamic `MapReduce` fan-out/fan-in node.
pub struct MapReduceNodeSpec<S> {
    /// Extracts the ordered list of work items from shared state `S` (memoized in `StepJournal`).
    pub items_fn: ItemsFn<S>,
    /// Per-item worker executed concurrently via `JoinSet`.
    pub worker: MapWorkerKind<S>,
    /// Deterministic reducer merging ordered item outputs `0..len` back into `S`.
    pub reducer: ReduceFn<S>,
    /// Concurrency cap (defaults to [`DEFAULT_GRAPH_CONCURRENCY`]).
    pub max_concurrency: usize,
}

/// Specification for an LLM-chosen conditional routing edge memoized in `StepJournal`.
pub struct LlmRouterEdgeSpec<S> {
    /// LLM provider performing routing classification.
    pub provider: Arc<dyn LlmProvider>,
    /// Target model identifier.
    pub model: String,
    /// Prompt builder summarizing state `S` for the router LLM.
    pub prompt_fn: PromptFn<S>,
    /// Whitelisted destination node IDs (plus optional terminal `"END"`).
    pub allowed_targets: Vec<String>,
    /// Fallback target when LLM emits an unexpected token.
    pub default_target: Option<String>,
}

enum GraphNode<S> {
    RustFn(RustNodeFn<S>),
    Agent(AgentNodeSpec<S>),
    HumanGate(HumanGateSpec<S>),
    Parallel(ParallelNodeSpec<S>),
    MapReduce(MapReduceNodeSpec<S>),
}

enum GraphEdge<S> {
    Sequential(String),
    Conditional(ConditionalEdgeFn<S>),
    LlmRouter(LlmRouterEdgeSpec<S>),
}

/// Declarative builder for a validated [`CompiledGraph<S>`].
pub struct GraphBuilder<S> {
    graph_id: String,
    entry_node: String,
    max_node_visits: u32,
    nodes: BTreeMap<String, GraphNode<S>>,
    edges: BTreeMap<String, GraphEdge<S>>,
}

impl<S> fmt::Debug for GraphBuilder<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GraphBuilder")
            .field("graph_id", &self.graph_id)
            .field("entry_node", &self.entry_node)
            .field("max_node_visits", &self.max_node_visits)
            .field("nodes", &self.nodes.keys().collect::<Vec<_>>())
            .field("edge_count", &self.edges.len())
            .finish()
    }
}

impl<S> GraphBuilder<S>
where
    S: Clone + Default + Serialize + DeserializeOwned + Send + Sync + 'static,
{
    /// Start building a durable multi-agent graph with `graph_id` and `entry_node`.
    #[must_use]
    pub fn new(graph_id: impl Into<String>, entry_node: impl Into<String>) -> Self {
        Self {
            graph_id: graph_id.into(),
            entry_node: entry_node.into(),
            max_node_visits: DEFAULT_MAX_NODE_VISITS,
            nodes: BTreeMap::new(),
            edges: BTreeMap::new(),
        }
    }

    /// Override the maximum total node visits allowed per run (cycle guard; default: `32`).
    #[must_use]
    pub const fn max_node_visits(mut self, max_visits: u32) -> Self {
        self.max_node_visits = max_visits;
        self
    }

    /// Add a 0-token deterministic Rust function node.
    #[must_use]
    pub fn node_fn<F>(mut self, id: impl Into<String>, func: F) -> Self
    where
        F: Fn(&mut S) -> GraphFuture<'_, Result<(), GraphError>> + Send + Sync + 'static,
    {
        self.nodes
            .insert(id.into(), GraphNode::RustFn(Arc::new(func)));
        self
    }

    /// Add a specialist [`DurableAgentRunner`] node.
    #[must_use]
    pub fn node_agent(mut self, id: impl Into<String>, spec: AgentNodeSpec<S>) -> Self {
        self.nodes.insert(id.into(), GraphNode::Agent(spec));
        self
    }

    /// Add a durable `HumanGate` (`Awakeable`) checkpoint node.
    #[must_use]
    pub fn node_human_gate(mut self, id: impl Into<String>, spec: HumanGateSpec<S>) -> Self {
        self.nodes.insert(id.into(), GraphNode::HumanGate(spec));
        self
    }

    /// Add a concurrent `Parallel` fan-out / deterministic fan-in node.
    #[must_use]
    pub fn node_parallel(mut self, id: impl Into<String>, spec: ParallelNodeSpec<S>) -> Self {
        self.nodes.insert(id.into(), GraphNode::Parallel(spec));
        self
    }

    /// Add a dynamic `MapReduce` fan-out / deterministic reducer node.
    #[must_use]
    pub fn node_map_reduce(mut self, id: impl Into<String>, spec: MapReduceNodeSpec<S>) -> Self {
        self.nodes.insert(id.into(), GraphNode::MapReduce(spec));
        self
    }

    /// Add a deterministic sequential edge `from -> to`.
    #[must_use]
    pub fn edge(mut self, from: impl Into<String>, to: impl Into<String>) -> Self {
        self.edges
            .insert(from.into(), GraphEdge::Sequential(to.into()));
        self
    }

    /// Add a deterministic Rust conditional edge (`None` terminates the graph cleanly).
    #[must_use]
    pub fn conditional_edge<F>(mut self, from: impl Into<String>, router: F) -> Self
    where
        F: Fn(&S) -> Option<String> + Send + Sync + 'static,
    {
        self.edges
            .insert(from.into(), GraphEdge::Conditional(Arc::new(router)));
        self
    }

    /// Add an LLM-chosen routing edge validated against `allowed_targets` and memoized in `StepJournal`.
    #[must_use]
    pub fn llm_router_edge(mut self, from: impl Into<String>, spec: LlmRouterEdgeSpec<S>) -> Self {
        self.edges.insert(from.into(), GraphEdge::LlmRouter(spec));
        self
    }

    /// Validate structural graph invariants and freeze into a [`CompiledGraph<S>`].
    ///
    /// # Errors
    /// Returns [`GraphError::InvalidGraph`] if entry/target nodes are missing or parallel specs are empty.
    pub fn build(self) -> Result<CompiledGraph<S>, GraphError> {
        if self.graph_id.trim().is_empty() {
            return Err(GraphError::InvalidGraph(String::from(
                "graph_id must not be empty",
            )));
        }
        if !self.nodes.contains_key(&self.entry_node) {
            return Err(GraphError::InvalidGraph(format!(
                "entry node `{}` is not registered",
                self.entry_node
            )));
        }
        if self.max_node_visits == 0 {
            return Err(GraphError::InvalidGraph(String::from(
                "max_node_visits must be >= 1",
            )));
        }
        for (from, edge) in &self.edges {
            if !self.nodes.contains_key(from) {
                return Err(GraphError::InvalidGraph(format!(
                    "edge source `{from}` is not a registered node"
                )));
            }
            match edge {
                GraphEdge::Sequential(to) => {
                    if !self.nodes.contains_key(to) {
                        return Err(GraphError::InvalidGraph(format!(
                            "sequential edge `{from} -> {to}` targets unknown node `{to}`"
                        )));
                    }
                }
                GraphEdge::LlmRouter(spec) => {
                    if spec.allowed_targets.is_empty() {
                        return Err(GraphError::InvalidGraph(format!(
                            "llm_router_edge on `{from}` must declare allowed_targets"
                        )));
                    }
                    for target in &spec.allowed_targets {
                        if target != "END" && !self.nodes.contains_key(target) {
                            return Err(GraphError::InvalidGraph(format!(
                                "llm_router_edge on `{from}` references unknown target `{target}`"
                            )));
                        }
                    }
                }
                GraphEdge::Conditional(_) => {}
            }
        }
        for (id, node) in &self.nodes {
            if let GraphNode::Parallel(spec) = node {
                if spec.branches.is_empty() {
                    return Err(GraphError::InvalidGraph(format!(
                        "parallel node `{id}` must declare at least one branch"
                    )));
                }
                let mut seen = BTreeSet::new();
                for branch in &spec.branches {
                    if branch.branch_id.trim().is_empty() {
                        return Err(GraphError::InvalidGraph(format!(
                            "parallel node `{id}` contains an empty branch_id"
                        )));
                    }
                    if !seen.insert(branch.branch_id.as_str()) {
                        return Err(GraphError::InvalidGraph(format!(
                            "parallel node `{id}` contains duplicate branch_id `{}`",
                            branch.branch_id
                        )));
                    }
                }
            }
        }

        Ok(CompiledGraph {
            graph_id: self.graph_id,
            entry_node: self.entry_node,
            max_node_visits: self.max_node_visits,
            nodes: self.nodes,
            edges: self.edges,
        })
    }
}

/// Validated, immutable multi-agent graph executable by [`GraphRunner`].
pub struct CompiledGraph<S> {
    graph_id: String,
    entry_node: String,
    max_node_visits: u32,
    nodes: BTreeMap<String, GraphNode<S>>,
    edges: BTreeMap<String, GraphEdge<S>>,
}

impl<S> fmt::Debug for CompiledGraph<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompiledGraph")
            .field("graph_id", &self.graph_id)
            .field("entry_node", &self.entry_node)
            .field("max_node_visits", &self.max_node_visits)
            .field("node_count", &self.nodes.len())
            .field("edge_count", &self.edges.len())
            .finish()
    }
}

impl<S> CompiledGraph<S> {
    /// Logical graph identifier.
    #[must_use]
    pub fn graph_id(&self) -> &str {
        &self.graph_id
    }

    /// Entry node identifier.
    #[must_use]
    pub fn entry_node(&self) -> &str {
        &self.entry_node
    }
}

/// Durable executor running a [`CompiledGraph<S>`] over any [`DurableHost`].
pub struct GraphRunner<S, H> {
    graph: Arc<CompiledGraph<S>>,
    host: H,
    owner_id: String,
    owner_epoch: u64,
}

impl<S, H> fmt::Debug for GraphRunner<S, H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GraphRunner")
            .field("graph_id", &self.graph.graph_id)
            .field("owner_id", &self.owner_id)
            .finish_non_exhaustive()
    }
}

impl<S, H> GraphRunner<S, H>
where
    S: Clone + Default + Serialize + DeserializeOwned + Send + Sync + 'static,
    H: DurableHost + 'static,
{
    /// Create a durable [`GraphRunner`] backed by `host`.
    #[must_use]
    pub fn new(graph: CompiledGraph<S>, host: H) -> Self {
        Self {
            graph: Arc::new(graph),
            host,
            owner_id: String::from("graph-worker-1"),
            owner_epoch: 1,
        }
    }

    /// Override `DurableHost` owner ID and fencing epoch.
    #[must_use]
    pub fn with_owner(mut self, owner_id: impl Into<String>, owner_epoch: u64) -> Self {
        self.owner_id = owner_id.into();
        self.owner_epoch = owner_epoch;
        self
    }

    /// Start a fresh durable graph run or crash-safely resume an existing run with `run_id`.
    ///
    /// # Errors
    /// Returns [`GraphError`] on durable host, node, or cycle-guard failures.
    pub async fn start_or_resume(
        &self,
        run_id: &str,
        peer: ChannelPeer,
        initial_state: S,
    ) -> Result<GraphOutcome<S>, GraphError> {
        let addr = graph_address(run_id);
        let mut env = if let Some(existing) = self.load_envelope(&addr).await? {
            existing
        } else {
            let mut state = GraphRunState {
                run_id: run_id.to_owned(),
                graph_id: self.graph.graph_id.clone(),
                peer,
                status: GraphRunStatus::Running,
                current_node: Some(self.graph.entry_node.clone()),
                visits: 0,
                state: initial_state,
                pending_approvals: Vec::new(),
                trace: Vec::new(),
                receipt_seq: 0,
            };
            let mut created = DurableExecutionEnvelope::new(
                run_id.to_owned(),
                self.graph.graph_id.clone(),
                GRAPH_SCHEMA_VERSION,
                &state,
            )?;
            created.status = ExecutionStatus::Running;
            self.persist_envelope(&addr, &mut state, &mut created)
                .await?;
            created
        };

        self.drive(&addr, &mut env).await
    }

    /// Resume an already-persisted graph run by `run_id`.
    ///
    /// # Errors
    /// Returns [`GraphError::NotFound`] if `run_id` does not exist.
    pub async fn resume(&self, run_id: &str) -> Result<GraphOutcome<S>, GraphError> {
        let addr = graph_address(run_id);
        let mut env = self
            .load_envelope(&addr)
            .await?
            .ok_or_else(|| GraphError::NotFound(run_id.to_owned()))?;
        self.drive(&addr, &mut env).await
    }

    /// Inspect persisted state for `run_id` without advancing execution.
    pub async fn inspect_run(&self, run_id: &str) -> Result<Option<GraphRunState<S>>, GraphError> {
        let addr = graph_address(run_id);
        let Some(env) = self.load_envelope(&addr).await? else {
            return Ok(None);
        };
        let state: GraphRunState<S> = load_graph_state(&env)?;
        Ok(Some(state))
    }

    /// Deliver an approval decision to one suspended approval ticket inside `run_id`
    /// (`HumanGate`, top-level `Agent`, `Parallel` branch, or `MapReduce` item) and resume
    /// graph execution once ready.
    ///
    /// # Errors
    /// Returns [`GraphError::NotFound`] if `run_id` or `approval_id` is unknown.
    #[expect(
        clippy::too_many_lines,
        reason = "routes HITL resolution across HumanGate, Agent, Parallel branch, and MapReduce item scopes"
    )]
    pub async fn decide_approval(
        &self,
        run_id: &str,
        approval_id: &str,
        approver_peer: ChannelPeer,
        approved: bool,
        edited_args: Option<Value>,
        approver_roles: &[String],
    ) -> Result<GraphOutcome<S>, GraphError> {
        let addr = graph_address(run_id);
        let mut env = self
            .load_envelope(&addr)
            .await?
            .ok_or_else(|| GraphError::NotFound(run_id.to_owned()))?;
        let mut run: GraphRunState<S> = load_graph_state(&env)?;

        let pos = run
            .pending_approvals
            .iter()
            .position(|p| p.approval_id == approval_id)
            .ok_or_else(|| {
                GraphError::NotFound(format!("approval `{approval_id}` in run `{run_id}`"))
            })?;
        let pending = run.pending_approvals.remove(pos);

        match &pending.scope {
            ApprovalScope::HumanGate {
                node_id,
                awakeable_id,
            } => {
                let node = self
                    .graph
                    .nodes
                    .get(node_id)
                    .ok_or_else(|| GraphError::NotFound(node_id.clone()))?;
                let GraphNode::HumanGate(spec) = node else {
                    return Err(GraphError::InvalidGraph(format!(
                        "node `{node_id}` is not a HumanGate"
                    )));
                };
                if approved {
                    let payload = serde_json::to_vec(&edited_args)
                        .map_err(|e| GraphError::Codec(e.to_string()))?;
                    let _ = env.awakeables.resolve(
                        awakeable_id,
                        payload,
                        Some(approver_peer.user.canonical_id()),
                        now_epoch_ms(),
                    );
                } else {
                    let _ = env.awakeables.reject(
                        awakeable_id,
                        String::from("rejected by human gate"),
                        false,
                        now_epoch_ms(),
                    );
                }
                (spec.on_decision)(&mut run.state, approved, edited_args)?;
                let step_id = format!("graph:gate:{}:{node_id}", run.visits);
                env.journal
                    .record_completed(step_id, true, &approved, now_epoch_ms())?;
                run.trace.push(GraphNodeTrace {
                    visit: run.visits,
                    node_id: node_id.clone(),
                    kind: String::from("human_gate"),
                    status: String::from("completed"),
                });
                let next = self
                    .resolve_next_node(node_id, run.visits, &run.state, &mut env)
                    .await?;
                run.visits = run.visits.saturating_add(1);
                run.current_node = next;
                run.status = GraphRunStatus::Running;
            }
            ApprovalScope::AgentNode {
                node_id,
                child_run_id,
            } => {
                let node = self
                    .graph
                    .nodes
                    .get(node_id)
                    .ok_or_else(|| GraphError::NotFound(node_id.clone()))?;
                let GraphNode::Agent(spec) = node else {
                    return Err(GraphError::InvalidGraph(format!(
                        "node `{node_id}` is not an Agent"
                    )));
                };
                let outcome = spec
                    .agent
                    .decide_approval(
                        child_run_id,
                        approval_id,
                        approver_peer,
                        approved,
                        edited_args,
                        approver_roles,
                    )
                    .await?;
                match outcome {
                    AgentTurnOutcome::Completed { answer, .. } => {
                        (spec.merge_fn)(&mut run.state, answer.clone())?;
                        let step_id = format!("graph:agent:{}:{node_id}", run.visits);
                        env.journal
                            .record_completed(step_id, true, &answer, now_epoch_ms())?;
                        run.trace.push(GraphNodeTrace {
                            visit: run.visits,
                            node_id: node_id.clone(),
                            kind: String::from("agent"),
                            status: String::from("completed"),
                        });
                        let next = self
                            .resolve_next_node(node_id, run.visits, &run.state, &mut env)
                            .await?;
                        run.visits = run.visits.saturating_add(1);
                        run.current_node = next;
                        run.status = GraphRunStatus::Running;
                    }
                    AgentTurnOutcome::AwaitingApproval {
                        approval: next_p, ..
                    } => {
                        let ticket = *next_p;
                        run.pending_approvals.push(GraphPendingApproval {
                            approval_id: ticket.approval_id.clone(),
                            scope: pending.scope,
                            ticket,
                        });
                        run.status = GraphRunStatus::AwaitingApproval;
                    }
                    other => {
                        return Err(GraphError::NodeFailed {
                            node_id: node_id.clone(),
                            message: format!("child agent ended unexpectedly: {other:?}"),
                        });
                    }
                }
            }
            ApprovalScope::ParallelBranch {
                node_id,
                branch_id,
                child_run_id,
            } => {
                let node = self
                    .graph
                    .nodes
                    .get(node_id)
                    .ok_or_else(|| GraphError::NotFound(node_id.clone()))?;
                let GraphNode::Parallel(spec) = node else {
                    return Err(GraphError::InvalidGraph(format!(
                        "node `{node_id}` is not Parallel"
                    )));
                };
                let branch = spec
                    .branches
                    .iter()
                    .find(|b| b.branch_id == *branch_id)
                    .ok_or_else(|| GraphError::NotFound(branch_id.clone()))?;
                let ParallelBranchKind::Agent { agent, .. } = &branch.kind else {
                    return Err(GraphError::InvalidGraph(format!(
                        "branch `{branch_id}` is not an Agent branch"
                    )));
                };
                let outcome = agent
                    .decide_approval(
                        child_run_id,
                        approval_id,
                        approver_peer,
                        approved,
                        edited_args,
                        approver_roles,
                    )
                    .await?;
                let step_id = format!("graph:par:{}:{node_id}:branch:{branch_id}", run.visits);
                let label = format!("parallel branch `{branch_id}`");
                let node_id_owned = node_id.clone();
                record_child_branch_approval_outcome(
                    outcome,
                    &node_id_owned,
                    &label,
                    step_id,
                    pending.scope,
                    &mut run,
                    &mut env,
                )?;
                if !run.pending_approvals.is_empty() {
                    run.status = GraphRunStatus::AwaitingApproval;
                    self.persist_envelope(&addr, &mut run, &mut env).await?;
                    return Ok(GraphOutcome::AwaitingApproval {
                        run_id: run.run_id,
                        pending: run.pending_approvals,
                        state: run.state,
                    });
                }
                run.status = GraphRunStatus::Running;
            }
            ApprovalScope::MapItem {
                node_id,
                item_index,
                child_run_id,
            } => {
                let node = self
                    .graph
                    .nodes
                    .get(node_id)
                    .ok_or_else(|| GraphError::NotFound(node_id.clone()))?;
                let GraphNode::MapReduce(spec) = node else {
                    return Err(GraphError::InvalidGraph(format!(
                        "node `{node_id}` is not MapReduce"
                    )));
                };
                let MapWorkerKind::Agent { agent, .. } = &spec.worker else {
                    return Err(GraphError::InvalidGraph(format!(
                        "map node `{node_id}` worker is not an Agent"
                    )));
                };
                let outcome = agent
                    .decide_approval(
                        child_run_id,
                        approval_id,
                        approver_peer,
                        approved,
                        edited_args,
                        approver_roles,
                    )
                    .await?;
                let step_id = format!("graph:mr:{}:{node_id}:item:{item_index}", run.visits);
                let label = format!("map item `{item_index}`");
                let node_id_owned = node_id.clone();
                record_child_branch_approval_outcome(
                    outcome,
                    &node_id_owned,
                    &label,
                    step_id,
                    pending.scope,
                    &mut run,
                    &mut env,
                )?;
                if !run.pending_approvals.is_empty() {
                    run.status = GraphRunStatus::AwaitingApproval;
                    self.persist_envelope(&addr, &mut run, &mut env).await?;
                    return Ok(GraphOutcome::AwaitingApproval {
                        run_id: run.run_id,
                        pending: run.pending_approvals,
                        state: run.state,
                    });
                }
                run.status = GraphRunStatus::Running;
            }
        }

        self.persist_envelope(&addr, &mut run, &mut env).await?;
        self.drive(&addr, &mut env).await
    }

    #[expect(
        clippy::too_many_lines,
        reason = "main durable graph execution loop dispatching RustFn, Agent, HumanGate, Parallel, and MapReduce nodes"
    )]
    async fn drive(
        &self,
        addr: &str,
        env: &mut DurableExecutionEnvelope,
    ) -> Result<GraphOutcome<S>, GraphError> {
        let mut run: GraphRunState<S> = load_graph_state(env)?;

        if run.status == GraphRunStatus::Completed {
            return Ok(GraphOutcome::Completed {
                run_id: run.run_id,
                state: run.state,
                trace: run.trace,
            });
        }
        if run.status == GraphRunStatus::AwaitingApproval && !run.pending_approvals.is_empty() {
            return Ok(GraphOutcome::AwaitingApproval {
                run_id: run.run_id,
                pending: run.pending_approvals,
                state: run.state,
            });
        }

        loop {
            let Some(node_id) = run.current_node.clone() else {
                run.status = GraphRunStatus::Completed;
                env.status = ExecutionStatus::Completed;
                self.persist_envelope(addr, &mut run, env).await?;
                return Ok(GraphOutcome::Completed {
                    run_id: run.run_id,
                    state: run.state,
                    trace: run.trace,
                });
            };

            if run.visits >= self.graph.max_node_visits {
                run.status = GraphRunStatus::Failed;
                env.status = ExecutionStatus::Failed(format!(
                    "graph exceeded max_node_visits ({}) at `{node_id}`",
                    self.graph.max_node_visits
                ));
                self.persist_envelope(addr, &mut run, env).await?;
                return Err(GraphError::MaxVisitsExceeded {
                    node_id,
                    limit: self.graph.max_node_visits,
                });
            }

            let node = self
                .graph
                .nodes
                .get(&node_id)
                .ok_or_else(|| GraphError::NotFound(node_id.clone()))?;
            let visit = run.visits;

            match node {
                GraphNode::RustFn(func) => {
                    let step_id = format!("graph:fn:{visit}:{node_id}");
                    if let Some(saved_state) = env.journal.get_completed::<S>(&step_id)? {
                        run.state = saved_state;
                    } else {
                        (func)(&mut run.state).await?;
                        env.journal
                            .record_completed(step_id, true, &run.state, now_epoch_ms())?;
                    }
                    run.trace.push(GraphNodeTrace {
                        visit,
                        node_id: node_id.clone(),
                        kind: String::from("rust_fn"),
                        status: String::from("completed"),
                    });
                }
                GraphNode::Agent(spec) => {
                    let step_id = format!("graph:agent:{visit}:{node_id}");
                    if let Some(saved_answer) = env.journal.get_completed::<String>(&step_id)? {
                        (spec.merge_fn)(&mut run.state, saved_answer)?;
                    } else {
                        let child_run_id = format!("{}:node:{visit}:{node_id}", run.run_id);
                        let prompt = (spec.prompt_fn)(&run.state);
                        match spec
                            .agent
                            .start_or_resume(&child_run_id, run.peer.clone(), prompt)
                            .await?
                        {
                            AgentTurnOutcome::Completed { answer, .. } => {
                                (spec.merge_fn)(&mut run.state, answer.clone())?;
                                env.journal.record_completed(
                                    step_id,
                                    true,
                                    &answer,
                                    now_epoch_ms(),
                                )?;
                            }
                            AgentTurnOutcome::AwaitingApproval { approval, .. } => {
                                let ticket = *approval;
                                run.status = GraphRunStatus::AwaitingApproval;
                                run.pending_approvals.push(GraphPendingApproval {
                                    approval_id: ticket.approval_id.clone(),
                                    scope: ApprovalScope::AgentNode {
                                        node_id: node_id.clone(),
                                        child_run_id,
                                    },
                                    ticket,
                                });
                                run.trace.push(GraphNodeTrace {
                                    visit,
                                    node_id,
                                    kind: String::from("agent"),
                                    status: String::from("awaiting_approval"),
                                });
                                self.persist_envelope(addr, &mut run, env).await?;
                                return Ok(GraphOutcome::AwaitingApproval {
                                    run_id: run.run_id,
                                    pending: run.pending_approvals,
                                    state: run.state,
                                });
                            }
                            other => {
                                return Err(GraphError::NodeFailed {
                                    node_id,
                                    message: format!("agent node ended unexpectedly: {other:?}"),
                                });
                            }
                        }
                    }
                    run.trace.push(GraphNodeTrace {
                        visit,
                        node_id: node_id.clone(),
                        kind: String::from("agent"),
                        status: String::from("completed"),
                    });
                }
                GraphNode::HumanGate(spec) => {
                    let step_id = format!("graph:gate:{visit}:{node_id}");
                    if env.journal.get_completed::<bool>(&step_id)?.is_none() {
                        let prompt = (spec.prompt_fn)(&run.state);
                        let now = now_epoch_ms();
                        let seq = env.next_seq();
                        let awakeable_id = AwakeableId::for_execution(addr, &run.run_id, seq);
                        env.awakeables.register(
                            awakeable_id.clone(),
                            &node_id,
                            now,
                            Some(now.saturating_add(spec.timeout_ms)),
                            None,
                        )?;
                        let approval_id = format!("{}:gate:{visit}:{node_id}", run.run_id);
                        let ticket = PendingApproval {
                            approval_id: approval_id.clone(),
                            run_id: run.run_id.clone(),
                            step_id,
                            awakeable_id: awakeable_id.as_str().to_owned(),
                            tool_name: node_id.clone(),
                            tool_description: prompt,
                            parameters_schema: json!({ "type": "object" }),
                            original_args: json!({}),
                            effective_args: json!({}),
                            requester_user: run.peer.user.canonical_id(),
                            target: spec.target.clone(),
                            allow_arg_edit: spec.allow_edit_args,
                            revision: 1,
                            created_at_ms: now,
                            expires_at_ms: now.saturating_add(spec.timeout_ms),
                            status: ApprovalStatus::Pending,
                            decided_by: None,
                            decision_note: None,
                            audit_diff: None,
                        };
                        run.status = GraphRunStatus::AwaitingApproval;
                        run.pending_approvals.push(GraphPendingApproval {
                            approval_id,
                            scope: ApprovalScope::HumanGate {
                                node_id: node_id.clone(),
                                awakeable_id,
                            },
                            ticket,
                        });
                        run.trace.push(GraphNodeTrace {
                            visit,
                            node_id,
                            kind: String::from("human_gate"),
                            status: String::from("awaiting_approval"),
                        });
                        self.persist_envelope(addr, &mut run, env).await?;
                        return Ok(GraphOutcome::AwaitingApproval {
                            run_id: run.run_id,
                            pending: run.pending_approvals,
                            state: run.state,
                        });
                    }
                }
                GraphNode::Parallel(spec) => {
                    if let Some(suspended) = self
                        .execute_parallel_node(&node_id, visit, spec, &mut run, env)
                        .await?
                    {
                        run.status = GraphRunStatus::AwaitingApproval;
                        run.pending_approvals = suspended;
                        run.trace.push(GraphNodeTrace {
                            visit,
                            node_id,
                            kind: String::from("parallel"),
                            status: String::from("awaiting_approval"),
                        });
                        self.persist_envelope(addr, &mut run, env).await?;
                        return Ok(GraphOutcome::AwaitingApproval {
                            run_id: run.run_id,
                            pending: run.pending_approvals,
                            state: run.state,
                        });
                    }
                    run.trace.push(GraphNodeTrace {
                        visit,
                        node_id: node_id.clone(),
                        kind: String::from("parallel"),
                        status: String::from("completed"),
                    });
                }
                GraphNode::MapReduce(spec) => {
                    if let Some(suspended) = self
                        .execute_map_reduce_node(&node_id, visit, spec, &mut run, env)
                        .await?
                    {
                        run.status = GraphRunStatus::AwaitingApproval;
                        run.pending_approvals = suspended;
                        run.trace.push(GraphNodeTrace {
                            visit,
                            node_id,
                            kind: String::from("map_reduce"),
                            status: String::from("awaiting_approval"),
                        });
                        self.persist_envelope(addr, &mut run, env).await?;
                        return Ok(GraphOutcome::AwaitingApproval {
                            run_id: run.run_id,
                            pending: run.pending_approvals,
                            state: run.state,
                        });
                    }
                    run.trace.push(GraphNodeTrace {
                        visit,
                        node_id: node_id.clone(),
                        kind: String::from("map_reduce"),
                        status: String::from("completed"),
                    });
                }
            }

            let next = self
                .resolve_next_node(&node_id, visit, &run.state, env)
                .await?;
            run.visits = visit.saturating_add(1);
            run.current_node = next;
            self.persist_envelope(addr, &mut run, env).await?;
        }
    }

    async fn execute_parallel_node(
        &self,
        node_id: &str,
        visit: u32,
        spec: &ParallelNodeSpec<S>,
        run: &mut GraphRunState<S>,
        env: &mut DurableExecutionEnvelope,
    ) -> Result<Option<Vec<GraphPendingApproval>>, GraphError> {
        let cap = spec.max_concurrency.max(1);
        let sem = Arc::new(Semaphore::new(cap));
        let mut results: BTreeMap<usize, Value> = BTreeMap::new();
        let mut join_set: JoinSet<(usize, String, Result<BranchExecOutcome, GraphError>)> =
            JoinSet::new();

        for (idx, branch) in spec.branches.iter().enumerate() {
            let step_id = format!("graph:par:{visit}:{node_id}:branch:{}", branch.branch_id);
            if let Some(cached) = env.journal.get_completed::<Value>(&step_id)? {
                results.insert(idx, cached);
                continue;
            }
            let sem_clone = Arc::clone(&sem);
            let branch_id = branch.branch_id.clone();
            let snapshot = run.state.clone();
            let peer = run.peer.clone();
            let child_run_id = format!("{}:par:{visit}:{node_id}:{branch_id}", run.run_id);
            let node_id_owned = node_id.to_owned();

            match &branch.kind {
                ParallelBranchKind::RustFn(f) => {
                    let f = Arc::clone(f);
                    join_set.spawn(async move {
                        let _permit = sem_clone.acquire_owned().await;
                        let out = (f)(snapshot).await.map(BranchExecOutcome::Completed);
                        (idx, branch_id, out)
                    });
                }
                ParallelBranchKind::Agent { agent, prompt_fn } => {
                    let agent = Arc::clone(agent);
                    let prompt = (prompt_fn)(&snapshot);
                    join_set.spawn(async move {
                        let _permit = sem_clone.acquire_owned().await;
                        let label = format!("branch `{branch_id}`");
                        let res = run_child_agent_branch(
                            &agent,
                            child_run_id,
                            peer,
                            prompt,
                            node_id_owned,
                            &label,
                        )
                        .await;
                        (idx, branch_id, res)
                    });
                }
            }
        }

        let mut pending = Vec::new();
        while let Some(joined) = join_set.join_next().await {
            let (idx, branch_id, outcome) = joined.map_err(|e| GraphError::NodeFailed {
                node_id: node_id.to_owned(),
                message: format!("parallel branch join error: {e}"),
            })?;
            match outcome? {
                BranchExecOutcome::Completed(val) => {
                    let step_id = format!("graph:par:{visit}:{node_id}:branch:{branch_id}");
                    env.journal
                        .record_completed(step_id, true, &val, now_epoch_ms())?;
                    results.insert(idx, val);
                }
                BranchExecOutcome::AwaitingApproval {
                    child_run_id,
                    ticket,
                } => {
                    let ticket = *ticket;
                    pending.push(GraphPendingApproval {
                        approval_id: ticket.approval_id.clone(),
                        scope: ApprovalScope::ParallelBranch {
                            node_id: node_id.to_owned(),
                            branch_id,
                            child_run_id,
                        },
                        ticket,
                    });
                }
            }
        }

        if !pending.is_empty() {
            pending.sort_by(|a, b| a.approval_id.cmp(&b.approval_id));
            return Ok(Some(pending));
        }

        // Deterministic merge in declared branch order 0..N.
        for (idx, branch) in spec.branches.iter().enumerate() {
            let val = results.remove(&idx).unwrap_or(Value::Null);
            (branch.merge_fn)(&mut run.state, val)?;
        }
        Ok(None)
    }

    async fn execute_map_reduce_node(
        &self,
        node_id: &str,
        visit: u32,
        spec: &MapReduceNodeSpec<S>,
        run: &mut GraphRunState<S>,
        env: &mut DurableExecutionEnvelope,
    ) -> Result<Option<Vec<GraphPendingApproval>>, GraphError> {
        let items_step_id = format!("graph:mr:{visit}:{node_id}:items");
        let items: Vec<Value> =
            if let Some(cached) = env.journal.get_completed::<Vec<Value>>(&items_step_id)? {
                cached
            } else {
                let computed = (spec.items_fn)(&run.state);
                env.journal
                    .record_completed(items_step_id, true, &computed, now_epoch_ms())?;
                computed
            };

        let sem = Arc::new(Semaphore::new(spec.max_concurrency.max(1)));
        let mut results: BTreeMap<usize, Value> = BTreeMap::new();
        let mut join_set: JoinSet<(usize, Result<BranchExecOutcome, GraphError>)> = JoinSet::new();

        for (idx, item) in items.iter().enumerate() {
            let step_id = format!("graph:mr:{visit}:{node_id}:item:{idx}");
            if let Some(cached) = env.journal.get_completed::<Value>(&step_id)? {
                results.insert(idx, cached);
                continue;
            }
            let sem_clone = Arc::clone(&sem);
            let snapshot = run.state.clone();
            let item_clone = item.clone();
            let peer = run.peer.clone();
            let child_run_id = format!("{}:mr:{visit}:{node_id}:{idx}", run.run_id);
            let node_id_owned = node_id.to_owned();

            match &spec.worker {
                MapWorkerKind::RustFn(f) => {
                    let f = Arc::clone(f);
                    join_set.spawn(async move {
                        let _permit = sem_clone.acquire_owned().await;
                        let out = (f)(snapshot, item_clone)
                            .await
                            .map(BranchExecOutcome::Completed);
                        (idx, out)
                    });
                }
                MapWorkerKind::Agent { agent, prompt_fn } => {
                    let agent = Arc::clone(agent);
                    let prompt = (prompt_fn)(&snapshot, &item_clone);
                    join_set.spawn(async move {
                        let _permit = sem_clone.acquire_owned().await;
                        let label = format!("map item {idx}");
                        let res = run_child_agent_branch(
                            &agent,
                            child_run_id,
                            peer,
                            prompt,
                            node_id_owned,
                            &label,
                        )
                        .await;
                        (idx, res)
                    });
                }
            }
        }

        let mut pending = Vec::new();
        while let Some(joined) = join_set.join_next().await {
            let (idx, outcome) = joined.map_err(|e| GraphError::NodeFailed {
                node_id: node_id.to_owned(),
                message: format!("map worker join error: {e}"),
            })?;
            match outcome? {
                BranchExecOutcome::Completed(val) => {
                    let step_id = format!("graph:mr:{visit}:{node_id}:item:{idx}");
                    env.journal
                        .record_completed(step_id, true, &val, now_epoch_ms())?;
                    results.insert(idx, val);
                }
                BranchExecOutcome::AwaitingApproval {
                    child_run_id,
                    ticket,
                } => {
                    let ticket = *ticket;
                    pending.push(GraphPendingApproval {
                        approval_id: ticket.approval_id.clone(),
                        scope: ApprovalScope::MapItem {
                            node_id: node_id.to_owned(),
                            item_index: idx,
                            child_run_id,
                        },
                        ticket,
                    });
                }
            }
        }

        if !pending.is_empty() {
            pending.sort_by(|a, b| a.approval_id.cmp(&b.approval_id));
            return Ok(Some(pending));
        }

        let ordered: Vec<Value> = (0..items.len())
            .map(|idx| results.remove(&idx).unwrap_or(Value::Null))
            .collect();
        (spec.reducer)(&mut run.state, ordered)?;
        Ok(None)
    }

    async fn resolve_next_node(
        &self,
        from_node: &str,
        visit: u32,
        state: &S,
        env: &mut DurableExecutionEnvelope,
    ) -> Result<Option<String>, GraphError> {
        let Some(edge) = self.graph.edges.get(from_node) else {
            return Ok(None);
        };
        match edge {
            GraphEdge::Sequential(next) => Ok(Some(next.clone())),
            GraphEdge::Conditional(pred) => Ok((pred)(state)),
            GraphEdge::LlmRouter(spec) => {
                let step_id = format!("graph:route:{visit}:{from_node}");
                if let Some(cached) = env.journal.get_completed::<Option<String>>(&step_id)? {
                    return Ok(cached);
                }
                let prompt = (spec.prompt_fn)(state);
                let allowed_csv = spec.allowed_targets.join(", ");
                let req = LlmRequest {
                    model: spec.model.clone(),
                    messages: vec![
                        ChatMessage::system(format!(
                            "You are a workflow router. Reply with ONLY one exact target identifier from: [{allowed_csv}]."
                        )),
                        ChatMessage::user(prompt),
                    ],
                    tools: Vec::new(),
                    temperature: Some(0.0),
                    max_tokens: Some(32),
                    traceparent: None,
                    cache_policy: PromptCachePolicy::default(),
                    reasoning_budget_tokens: None,
                };
                let resp = spec.provider.complete(req).await?;
                let raw = resp.content.unwrap_or_default();
                let picked = raw.trim();
                let chosen = if let Some(exact) = spec
                    .allowed_targets
                    .iter()
                    .find(|t| t.eq_ignore_ascii_case(picked) || picked.contains(t.as_str()))
                {
                    if exact == "END" {
                        None
                    } else {
                        Some(exact.clone())
                    }
                } else {
                    spec.default_target.clone()
                };
                env.journal
                    .record_completed(step_id, true, &chosen, now_epoch_ms())?;
                Ok(chosen)
            }
        }
    }

    async fn load_envelope(
        &self,
        addr: &str,
    ) -> Result<Option<DurableExecutionEnvelope>, GraphError> {
        let Some(actor) = self.host.actor(addr).await? else {
            return Ok(None);
        };
        if actor.snapshot.is_empty() {
            return Ok(None);
        }
        Ok(Some(DurableExecutionEnvelope::decode_bytes(
            &actor.snapshot,
        )?))
    }

    async fn persist_envelope(
        &self,
        addr: &str,
        run: &mut GraphRunState<S>,
        env: &mut DurableExecutionEnvelope,
    ) -> Result<(), GraphError> {
        let actor = match self.host.actor(addr).await? {
            Some(existing)
                if existing.owner_id == self.owner_id
                    && existing.owner_epoch == self.owner_epoch =>
            {
                existing
            }
            _ => {
                self.host
                    .claim_owner(addr, &self.owner_id, self.owner_epoch)
                    .await?
            }
        };
        run.receipt_seq = run.receipt_seq.saturating_add(1);
        env.save_state(run)?;
        let receipt_key = format!("graph:{addr}:{}:{}", actor.revision, run.receipt_seq);
        let admit = self
            .host
            .admit(&AdmitRequest {
                address: addr.to_owned(),
                receipt_key,
                codec: String::from(GRAPH_TURN_CODEC),
                payload: Vec::new(),
                policy: DeliveryPolicy::AtLeastOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 64,
            })
            .await?;
        let seq = match admit {
            AdmitOutcome::Accepted { seq, .. } | AdmitOutcome::Duplicate { seq, .. } => seq,
        };
        let snapshot = env.encode_bytes()?;
        let _ = self
            .host
            .complete_turn(TurnCommit {
                address: addr.to_owned(),
                expected_seq: seq,
                expected_revision: actor.revision,
                owner_id: self.owner_id.clone(),
                owner_epoch: self.owner_epoch,
                kind: TurnCommitKind::Commit {
                    schema_version: GRAPH_SCHEMA_VERSION,
                    next_snapshot: snapshot,
                    cached_reply: None,
                    operation_key: None,
                    facts: Vec::new(),
                    effects: Vec::new(),
                },
                receipt_ttl: None,
            })
            .await?;
        Ok(())
    }
}

fn record_child_branch_approval_outcome<S>(
    outcome: AgentTurnOutcome,
    node_id: &str,
    label: &str,
    step_id: String,
    scope: ApprovalScope,
    run: &mut GraphRunState<S>,
    env: &mut DurableExecutionEnvelope,
) -> Result<(), GraphError> {
    match outcome {
        AgentTurnOutcome::Completed { answer, .. } => {
            env.journal
                .record_completed(step_id, true, &Value::String(answer), now_epoch_ms())?;
            Ok(())
        }
        AgentTurnOutcome::AwaitingApproval { approval, .. } => {
            let ticket = *approval;
            run.pending_approvals.push(GraphPendingApproval {
                approval_id: ticket.approval_id.clone(),
                scope,
                ticket,
            });
            Ok(())
        }
        other => Err(GraphError::NodeFailed {
            node_id: node_id.to_owned(),
            message: format!("{label} child agent ended unexpectedly: {other:?}"),
        }),
    }
}

async fn run_child_agent_branch(
    agent: &Arc<dyn GraphAgentBridge>,
    child_run_id: String,
    peer: ChannelPeer,
    prompt: String,
    node_id: String,
    label: &str,
) -> Result<BranchExecOutcome, GraphError> {
    match agent.start_or_resume(&child_run_id, peer, prompt).await {
        Ok(AgentTurnOutcome::Completed { answer, .. }) => {
            Ok(BranchExecOutcome::Completed(Value::String(answer)))
        }
        Ok(AgentTurnOutcome::AwaitingApproval { approval, .. }) => {
            Ok(BranchExecOutcome::AwaitingApproval {
                child_run_id,
                ticket: approval,
            })
        }
        Ok(other) => Err(GraphError::NodeFailed {
            node_id,
            message: format!("{label} ended unexpectedly: {other:?}"),
        }),
        Err(err) => Err(GraphError::Agent(err)),
    }
}

fn load_graph_state<S: DeserializeOwned>(
    env: &DurableExecutionEnvelope,
) -> Result<GraphRunState<S>, GraphError> {
    serde_json::from_value(env.state_json.clone()).map_err(|e| GraphError::Codec(e.to_string()))
}

fn graph_address(run_id: &str) -> String {
    format!("relega:graph:{run_id}")
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
