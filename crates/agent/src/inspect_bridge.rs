//! Opt-in [`relega_inspect::AgentInspectBackend`] adapter over [`DurableAgentRunner`]
//! (`feature = "inspect"`), keeping `relega-inspect` completely decoupled from `relega-agent`.

use std::sync::Arc;

use relega_core::scope::extract_w3c_trace_id;
use relega_inspect::wire::{
    ActionResultResponse, AgentForkRequestWire, AgentRunSummaryWire, AgentStepTraceWire,
    AgentsSnapshotWire, HitlApprovalWire, HitlDecisionRequestWire, McpServerWire,
};
use relega_inspect::{AgentInspectBackend, InspectFuture};
use relega_storage::DurableHost;

use crate::hitl::{ApprovalStatus, ApprovalTarget};
use crate::provider::LlmProvider;
use crate::runner::{AgentRunStatus, DurableAgentRunner, ForkOverride};

/// Adapter exposing a live [`DurableAgentRunner`] to [`relega_inspect::InspectHost::with_agent`].
pub struct AgentInspectAdapter<P, H> {
    runner: Arc<DurableAgentRunner<P, H>>,
}

impl<P, H> AgentInspectAdapter<P, H> {
    /// Wrap a [`DurableAgentRunner`] as a type-erased [`AgentInspectBackend`].
    #[must_use]
    pub const fn new(runner: Arc<DurableAgentRunner<P, H>>) -> Self {
        Self { runner }
    }
}

impl<P, H> AgentInspectBackend for AgentInspectAdapter<P, H>
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
{
    fn snapshot(&self) -> InspectFuture<'_, AgentsSnapshotWire> {
        Box::pin(async move {
            let _ = self.runner.recover_persisted_runs().await;
            let budget = &self.runner.config().budget;
            let max_tokens = budget
                .max_input_tokens
                .saturating_add(budget.max_output_tokens);
            let runs = self
                .runner
                .telemetry()
                .list_runs()
                .into_iter()
                .map(|run| {
                    let status = match run.status {
                        AgentRunStatus::Running => "running",
                        AgentRunStatus::AwaitingApproval => "awaiting_approval",
                        AgentRunStatus::BlockedByUnknown => "blocked_by_unknown",
                        AgentRunStatus::Completed => "completed",
                        AgentRunStatus::BudgetExceeded => "budget_exceeded",
                        AgentRunStatus::GuardrailBlocked => "guardrail_blocked",
                        AgentRunStatus::Failed => "failed",
                    };
                    let trace_id = run
                        .traceparent
                        .as_deref()
                        .map(|tp| extract_w3c_trace_id(tp).unwrap_or(tp).to_owned());
                    let pending_hitl = run
                        .pending_approval
                        .filter(|p| p.status == ApprovalStatus::Pending)
                        .map(|p| HitlApprovalWire {
                            approval_id: p.approval_id,
                            step_id: p.step_id,
                            tool_name: p.tool_name,
                            revision: p.revision,
                            target: format_target(&p.target),
                            args_preview: p.effective_args.to_string(),
                            expires_at_ms: p.expires_at_ms,
                        });
                    let trace = run
                        .trace
                        .into_iter()
                        .map(|step| AgentStepTraceWire {
                            step_id: step.step_id,
                            kind: step.kind,
                            summary: step.summary,
                            status: step.status,
                            input_tokens: step.input_tokens,
                            output_tokens: step.output_tokens,
                            cost_microdollars: step.cost_microdollars,
                            latency_ms: step.latency_ms,
                        })
                        .collect();
                    AgentRunSummaryWire {
                        run_id: run.run_id,
                        agent_id: run.agent_id,
                        model: run.model,
                        actor_key: run.actor_key,
                        status: status.to_owned(),
                        steps: run.steps,
                        max_steps: run.max_steps,
                        input_tokens: run.input_tokens,
                        output_tokens: run.output_tokens,
                        max_tokens,
                        cost_microdollars: run.cost_microdollars,
                        max_cost_microdollars: run.max_cost_microdollars,
                        trace_id,
                        pending_hitl,
                        trace,
                        updated_at_ms: run.updated_at_ms,
                    }
                })
                .collect();

            let mcp_servers = self
                .runner
                .telemetry()
                .mcp_servers()
                .into_iter()
                .map(|srv| McpServerWire {
                    name: srv.name,
                    transport: srv.transport,
                    status: srv.status,
                    tools_count: srv.tools_count,
                    hitl_gated_tools: srv.hitl_gated_tools,
                })
                .collect();

            AgentsSnapshotWire { runs, mcp_servers }
        })
    }

    fn decide_hitl<'a>(
        &'a self,
        run_id: &'a str,
        req: HitlDecisionRequestWire,
    ) -> InspectFuture<'a, Result<ActionResultResponse, String>> {
        Box::pin(async move {
            let operator = req.operator_id.as_deref().unwrap_or("observer-tui");
            let (ticket, _outcome) = self
                .runner
                .operator_decide_approval(run_id, &req.approval_id, operator, req.approve, req.note)
                .await
                .map_err(|err| err.to_string())?;
            Ok(ActionResultResponse {
                ok: true,
                detail: format!(
                    "HITL `{}` ({}) -> {:?} by {operator}",
                    ticket.tool_name, ticket.approval_id, ticket.status
                ),
            })
        })
    }

    fn fork_run<'a>(
        &'a self,
        run_id: &'a str,
        req: AgentForkRequestWire,
    ) -> InspectFuture<'a, Result<ActionResultResponse, String>> {
        Box::pin(async move {
            let operator = req.operator_id.as_deref().unwrap_or("observer-tui");
            let forked = self
                .runner
                .fork_from_step(
                    run_id,
                    req.up_to_step,
                    ForkOverride {
                        new_run_id: req.new_run_id,
                        replace_prompt: req.replace_prompt,
                        replace_tool_output: req.replace_tool_output,
                    },
                )
                .await
                .map_err(|err| err.to_string())?;
            Ok(ActionResultResponse {
                ok: true,
                detail: format!(
                    "Forked `{}` at step #{} ({} copied) -> `{}` by {operator}",
                    forked.source_run_id,
                    forked.forked_from_step,
                    forked.copied_steps,
                    forked.forked_run_id
                ),
            })
        })
    }
}

fn format_target(target: &ApprovalTarget) -> String {
    match target {
        ApprovalTarget::SelfUser => String::from("self"),
        ApprovalTarget::ChannelPeer(peer) => format!("peer:{}", peer.user.canonical_id()),
        ApprovalTarget::LinkedAccount(acc) => format!("acc:{acc}"),
        ApprovalTarget::RoleGroup { role_id, .. } => format!("role:{role_id}"),
    }
}
