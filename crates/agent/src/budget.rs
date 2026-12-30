//! Budgets, cost accounting, wall-time bounds, and duplicate tool-call loop detection
//! guarding every [`crate::DurableAgentRunner`] execution.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Configurable safety limits applied per agent run / user turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentBudget {
    /// Maximum `ReAct` LLM iterations per run (default: `12`).
    pub max_steps: u32,
    /// Maximum cumulative input/prompt tokens (default: `100_000`).
    pub max_input_tokens: u64,
    /// Maximum cumulative output/completion tokens (default: `16_000`).
    pub max_output_tokens: u64,
    /// Optional ceiling on cumulative reasoning/thinking tokens (`0` = unlimited, default `0`).
    #[serde(default)]
    pub max_reasoning_tokens: u64,
    /// Maximum cumulative estimated cost in microdollars (`$1.00 = 1_000_000`, default: `$0.50`).
    pub max_cost_microdollars: u64,
    /// Maximum wall-clock execution duration in milliseconds (default: `120_000` = 2 min).
    pub max_wall_time_ms: u64,
    /// Maximum times the exact same `(tool_name, canonical_args)` call may execute before
    /// halting as an infinite loop (default: `3`).
    pub max_identical_tool_calls: u32,
}

impl Default for AgentBudget {
    fn default() -> Self {
        Self {
            max_steps: 12,
            max_input_tokens: 100_000,
            max_output_tokens: 16_000,
            max_reasoning_tokens: 0,
            max_cost_microdollars: 500_000,
            max_wall_time_ms: 120_000,
            max_identical_tool_calls: 3,
        }
    }
}

/// Specific budget or loop-guard limit breached by an agent run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BudgetViolation {
    /// `ReAct` step count exceeded `max_steps`.
    #[error("agent exceeded max_steps ({used} > {limit})")]
    MaxStepsExceeded {
        /// Steps attempted.
        used: u32,
        /// Configured limit.
        limit: u32,
    },
    /// Cumulative input tokens exceeded `max_input_tokens`.
    #[error("agent exceeded max_input_tokens ({used} > {limit})")]
    MaxInputTokensExceeded {
        /// Tokens consumed.
        used: u64,
        /// Configured limit.
        limit: u64,
    },
    /// Cumulative output tokens exceeded `max_output_tokens`.
    #[error("agent exceeded max_output_tokens ({used} > {limit})")]
    MaxOutputTokensExceeded {
        /// Tokens generated.
        used: u64,
        /// Configured limit.
        limit: u64,
    },
    /// Cumulative reasoning/thinking tokens exceeded `max_reasoning_tokens`.
    #[error("agent exceeded max_reasoning_tokens ({used} > {limit})")]
    MaxReasoningTokensExceeded {
        /// Reasoning tokens consumed.
        used: u64,
        /// Configured limit.
        limit: u64,
    },
    /// Cumulative estimated cost exceeded `max_cost_microdollars`.
    #[error("agent exceeded max_cost_microdollars ({used} > {limit})")]
    MaxCostExceeded {
        /// Cost accumulated in microdollars.
        used: u64,
        /// Configured limit.
        limit: u64,
    },
    /// Wall-clock duration exceeded `max_wall_time_ms`.
    #[error("agent exceeded max_wall_time_ms ({elapsed_ms}ms > {limit_ms}ms)")]
    MaxWallTimeExceeded {
        /// Elapsed milliseconds since run start.
        elapsed_ms: u64,
        /// Configured limit.
        limit_ms: u64,
    },
    /// Identical `(tool_name, args)` invocation repeated more than `max_identical_tool_calls`.
    #[error("agent tool loop detected: `{tool_name}` called {repeats} identical times")]
    ToolLoopDetected {
        /// Repeating tool name.
        tool_name: String,
        /// Total identical invocations observed.
        repeats: u32,
    },
}

/// Durable persisted budget usage counters for one agent run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetUsage {
    /// Number of LLM `ReAct` steps executed.
    pub steps: u32,
    /// Total input tokens recorded across all LLM calls.
    pub input_tokens: u64,
    /// Total cached prompt input tokens billed at reduced cache-hit rates.
    #[serde(default)]
    pub cached_input_tokens: u64,
    /// Total output tokens recorded across all LLM calls.
    pub output_tokens: u64,
    /// Total extended-thinking / reasoning tokens recorded across all LLM calls.
    #[serde(default)]
    pub reasoning_tokens: u64,
    /// Total estimated cost in microdollars.
    pub cost_microdollars: u64,
    /// Run start timestamp (epoch milliseconds).
    pub started_at_ms: u64,
    /// Count of calls per canonical `(tool_name, arguments_json)` signature for loop detection.
    #[serde(default)]
    pub tool_call_counts: BTreeMap<String, u32>,
}

impl BudgetUsage {
    /// Initialize usage counters stamped at `started_at_ms`.
    #[must_use]
    pub fn start(started_at_ms: u64) -> Self {
        Self {
            started_at_ms,
            ..Self::default()
        }
    }

    /// Check wall-clock time and step limit prior to starting the next LLM iteration.
    pub fn check_before_step(
        &self,
        budget: &AgentBudget,
        now_ms: u64,
    ) -> Result<(), BudgetViolation> {
        let elapsed_ms = now_ms.saturating_sub(self.started_at_ms);
        if budget.max_wall_time_ms > 0 && elapsed_ms > budget.max_wall_time_ms {
            return Err(BudgetViolation::MaxWallTimeExceeded {
                elapsed_ms,
                limit_ms: budget.max_wall_time_ms,
            });
        }
        let next_step = self.steps.saturating_add(1);
        if budget.max_steps > 0 && next_step > budget.max_steps {
            return Err(BudgetViolation::MaxStepsExceeded {
                used: next_step,
                limit: budget.max_steps,
            });
        }
        Ok(())
    }

    /// Record usage from one completed LLM call and enforce token + cost ceilings.
    pub fn record_llm_call(
        &mut self,
        budget: &AgentBudget,
        input_tokens: u64,
        output_tokens: u64,
        cost_microdollars: u64,
    ) -> Result<(), BudgetViolation> {
        self.record_llm_usage(budget, input_tokens, 0, output_tokens, 0, cost_microdollars)
    }

    /// Record full token accounting (including `cached_input_tokens` and `reasoning_tokens`)
    /// from one completed LLM call and enforce all budget ceilings.
    pub fn record_llm_usage(
        &mut self,
        budget: &AgentBudget,
        input_tokens: u64,
        cached_input_tokens: u64,
        output_tokens: u64,
        reasoning_tokens: u64,
        cost_microdollars: u64,
    ) -> Result<(), BudgetViolation> {
        self.steps = self.steps.saturating_add(1);
        self.input_tokens = self.input_tokens.saturating_add(input_tokens);
        self.cached_input_tokens = self.cached_input_tokens.saturating_add(cached_input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(reasoning_tokens);
        self.cost_microdollars = self.cost_microdollars.saturating_add(cost_microdollars);

        if budget.max_input_tokens > 0 && self.input_tokens > budget.max_input_tokens {
            return Err(BudgetViolation::MaxInputTokensExceeded {
                used: self.input_tokens,
                limit: budget.max_input_tokens,
            });
        }
        if budget.max_output_tokens > 0 && self.output_tokens > budget.max_output_tokens {
            return Err(BudgetViolation::MaxOutputTokensExceeded {
                used: self.output_tokens,
                limit: budget.max_output_tokens,
            });
        }
        if budget.max_reasoning_tokens > 0 && self.reasoning_tokens > budget.max_reasoning_tokens {
            return Err(BudgetViolation::MaxReasoningTokensExceeded {
                used: self.reasoning_tokens,
                limit: budget.max_reasoning_tokens,
            });
        }
        if budget.max_cost_microdollars > 0 && self.cost_microdollars > budget.max_cost_microdollars
        {
            return Err(BudgetViolation::MaxCostExceeded {
                used: self.cost_microdollars,
                limit: budget.max_cost_microdollars,
            });
        }
        Ok(())
    }

    /// Record one tool invocation signature and halt if it repeats identically past the loop guard.
    pub fn record_tool_call(
        &mut self,
        budget: &AgentBudget,
        tool_name: &str,
        canonical_args: &str,
    ) -> Result<(), BudgetViolation> {
        let sig = format!("{tool_name}:{canonical_args}");
        let entry = self.tool_call_counts.entry(sig).or_insert(0);
        *entry = entry.saturating_add(1);
        if budget.max_identical_tool_calls > 0 && *entry > budget.max_identical_tool_calls {
            return Err(BudgetViolation::ToolLoopDetected {
                tool_name: tool_name.to_owned(),
                repeats: *entry,
            });
        }
        Ok(())
    }
}
