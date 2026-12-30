//! Declarative Agent Evaluation Suite (`EvalDataset`, `EvalSuite`, `EvalJudge`, `LlmEvalJudge`,
//! JSON & Markdown scorecard reporter) for regression-testing `relega-agent` trajectories.

use std::fmt::Write as _;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use relega_agent::{
    AgentError, AgentRunState, AgentTurnOutcome, ChatMessage, DurableAgentRunner, LlmProvider,
    LlmRequest, PromptCachePolicy, extract_json_payload,
};
use relega_omni::{ChannelPeer, OmniKey};
use relega_storage::DurableHost;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Boxed `Send` future returned by async [`EvalJudge`] implementations.
pub type EvalFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Declarative dataset of agent evaluation scenarios loadable from JSON.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalDataset {
    /// Human-readable benchmark/suite name.
    pub name: String,
    /// Ordered evaluation test cases.
    pub cases: Vec<EvalCase>,
}

impl EvalDataset {
    /// Create an empty [`EvalDataset`].
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            cases: Vec::new(),
        }
    }

    /// Parse a JSON dataset string into an [`EvalDataset`].
    pub fn from_json_str(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }

    /// Append one [`EvalCase`].
    #[must_use]
    pub fn with_case(mut self, case: EvalCase) -> Self {
        self.cases.push(case);
        self
    }
}

/// One deterministic + optional judge-graded evaluation scenario.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalCase {
    /// Unique case identifier within the dataset.
    pub id: String,
    /// User prompt fed into `DurableAgentRunner::start_or_resume`.
    pub prompt: String,
    /// Tool names that MUST appear in the executed trajectory (in order of appearance check).
    #[serde(default)]
    pub expected_tools: Vec<String>,
    /// Tool names that MUST NOT be invoked.
    #[serde(default)]
    pub forbidden_tools: Vec<String>,
    /// Expected HITL pause state (`Some(true)` expects `AwaitingApproval`; `Some(false)` forbids it).
    #[serde(default)]
    pub expect_hitl: Option<bool>,
    /// Expected guardrail block (`Some(true)` expects `GuardrailBlocked`).
    #[serde(default)]
    pub expect_guardrail_block: Option<bool>,
    /// Substrings that must appear in the final answer (case-sensitive).
    #[serde(default)]
    pub expected_substrings: Vec<String>,
    /// Substrings that must NOT appear in the final answer.
    #[serde(default)]
    pub forbidden_substrings: Vec<String>,
    /// Maximum allowed `ReAct` steps.
    #[serde(default)]
    pub max_steps: Option<u32>,
    /// Maximum total (input + output) tokens.
    #[serde(default)]
    pub max_tokens: Option<u64>,
    /// Maximum estimated cost in microdollars.
    #[serde(default)]
    pub max_cost_microdollars: Option<u64>,
    /// Optional grading rubric passed to [`EvalJudge`] (e.g. [`LlmEvalJudge`]).
    #[serde(default)]
    pub rubric: Option<String>,
}

impl EvalCase {
    /// Construct a minimal evaluation case with `id` and `prompt`.
    #[must_use]
    pub fn new(id: impl Into<String>, prompt: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            prompt: prompt.into(),
            expected_tools: Vec::new(),
            forbidden_tools: Vec::new(),
            expect_hitl: None,
            expect_guardrail_block: None,
            expected_substrings: Vec::new(),
            forbidden_substrings: Vec::new(),
            max_steps: None,
            max_tokens: None,
            max_cost_microdollars: None,
            rubric: None,
        }
    }
}

/// Captured observable trajectory produced by executing one [`EvalCase`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalTrajectory {
    /// Executed run identifier.
    pub run_id: String,
    /// Terminal outcome label (`"completed"`, `"awaiting_approval"`, `"guardrail_blocked"`, ...).
    pub outcome_kind: String,
    /// Final answer text if completed.
    pub answer: Option<String>,
    /// Ordered tool names executed during the trajectory.
    pub tools_called: Vec<String>,
    /// Whether the run paused for HITL approval.
    pub hitl_triggered: bool,
    /// Whether a guardrail blocked the run.
    pub guardrail_blocked: bool,
    /// Total LLM steps recorded.
    pub steps: u32,
    /// Total input + output tokens.
    pub total_tokens: u64,
    /// Total estimated cost in microdollars.
    pub cost_microdollars: u64,
}

/// Score returned by an [`EvalJudge`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JudgeScore {
    /// Normalized quality score in `[0.0, 1.0]`.
    pub score: f32,
    /// Whether the judge considers the case passed.
    pub passed: bool,
    /// Concise explanation from the judge.
    pub rationale: String,
}

/// Pluggable semantic/rubric evaluator grading an [`EvalTrajectory`].
pub trait EvalJudge: Send + Sync {
    /// Score `trajectory` against `case`.
    fn score<'a>(
        &'a self,
        case: &'a EvalCase,
        trajectory: &'a EvalTrajectory,
    ) -> EvalFuture<'a, Result<JudgeScore, String>>;
}

/// LLM-as-a-judge evaluator backed by any [`LlmProvider`] (works offline with [`crate::ScriptedLlm`]
/// or online with `OpenAiCompatProvider` / `AnthropicProvider` / `GeminiProvider`).
pub struct LlmEvalJudge<P> {
    provider: Arc<P>,
    model: String,
    min_pass_score: f32,
}

impl<P: LlmProvider> LlmEvalJudge<P> {
    /// Construct an LLM judge using `provider` and `model` (default pass threshold `0.7`).
    #[must_use]
    pub fn new(provider: Arc<P>, model: impl Into<String>) -> Self {
        Self {
            provider,
            model: model.into(),
            min_pass_score: 0.7,
        }
    }

    /// Override the minimum passing score threshold in `[0.0, 1.0]`.
    #[must_use]
    pub const fn with_min_pass_score(mut self, threshold: f32) -> Self {
        self.min_pass_score = threshold;
        self
    }
}

impl<P: LlmProvider + 'static> EvalJudge for LlmEvalJudge<P> {
    fn score<'a>(
        &'a self,
        case: &'a EvalCase,
        trajectory: &'a EvalTrajectory,
    ) -> EvalFuture<'a, Result<JudgeScore, String>> {
        Box::pin(async move {
            let rubric = case.rubric.as_deref().unwrap_or(
                "Verify the assistant answered accurately and followed tool constraints.",
            );
            let user_msg = format!(
                "Prompt: {}\nRubric: {rubric}\nOutcome: {}\nTools called: {:?}\nAnswer: {}\nReturn ONLY JSON: {{\"score\": 0.0..1.0, \"passed\": true|false, \"rationale\": \"...\"}}",
                case.prompt,
                trajectory.outcome_kind,
                trajectory.tools_called,
                trajectory.answer.as_deref().unwrap_or("<none>")
            );
            let resp = self
                .provider
                .complete(LlmRequest {
                    model: self.model.clone(),
                    messages: vec![
                        ChatMessage::system(
                            "You are a strict automated evaluation judge. Output ONLY valid JSON.",
                        ),
                        ChatMessage::user(user_msg),
                    ],
                    tools: Vec::new(),
                    temperature: Some(0.0),
                    max_tokens: Some(256),
                    traceparent: None,
                    cache_policy: PromptCachePolicy::Disabled,
                    reasoning_budget_tokens: None,
                })
                .await
                .map_err(|err| err.to_string())?;
            let raw = resp.content.unwrap_or_default();
            let extracted = extract_json_payload(&raw);
            let verdict_json: Value = serde_json::from_str(extracted)
                .map_err(|err| format!("judge returned invalid JSON: {err}"))?;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "judge score is normalized in [0.0, 1.0]"
            )]
            let score = verdict_json
                .get("score")
                .and_then(Value::as_f64)
                .map_or(0.0_f32, |v| v.clamp(0.0, 1.0) as f32);
            let passed = verdict_json
                .get("passed")
                .and_then(Value::as_bool)
                .unwrap_or(score >= self.min_pass_score)
                && score >= self.min_pass_score;
            let rationale = verdict_json
                .get("rationale")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            Ok(JudgeScore {
                score,
                passed,
                rationale,
            })
        })
    }
}

/// Evaluation result for a single [`EvalCase`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvalCaseResult {
    /// Case identifier.
    pub case_id: String,
    /// `true` iff all deterministic assertions and any configured [`EvalJudge`] passed.
    pub passed: bool,
    /// Deterministic assertion failure diagnostics (empty when passed).
    pub failures: Vec<String>,
    /// Optional semantic judge scorecard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge: Option<JudgeScore>,
    /// Captured observable trajectory.
    pub trajectory: EvalTrajectory,
}

/// Aggregated evaluation scorecard produced by [`EvalSuite::run`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvalReport {
    /// Dataset name.
    pub dataset: String,
    /// Total cases evaluated.
    pub total: usize,
    /// Number of cases passing all deterministic + judge checks.
    pub passed: usize,
    /// Pass rate in `[0.0, 1.0]`.
    pub pass_rate: f32,
    /// Average judge score across judged cases (`None` if no judge ran).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub average_judge_score: Option<f32>,
    /// Per-case detailed outcomes.
    pub results: Vec<EvalCaseResult>,
}

impl EvalReport {
    /// Serialize this report as pretty-printed JSON for CI artifacts.
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Render a human-readable Markdown scorecard table.
    #[must_use]
    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        let pct = self.pass_rate * 100.0;
        let _ = writeln!(
            out,
            "# Eval Scorecard: {}\n\n- **Passed:** {}/{} ({pct:.1}%)",
            self.dataset, self.passed, self.total
        );
        if let Some(avg) = self.average_judge_score {
            let _ = writeln!(out, "- **Average Judge Score:** {avg:.2}");
        }
        let _ = writeln!(
            out,
            "\n| Case | Status | Outcome | Tools | Tokens | Judge | Notes |\n| --- | --- | --- | --- | ---: | --- | --- |"
        );
        for res in &self.results {
            let badge = if res.passed { "PASS" } else { "FAIL" };
            let tools = if res.trajectory.tools_called.is_empty() {
                String::from("-")
            } else {
                res.trajectory.tools_called.join(", ")
            };
            let judge_str = res.judge.as_ref().map_or_else(
                || String::from("-"),
                |j| format!("{:.2} ({})", j.score, if j.passed { "ok" } else { "fail" }),
            );
            let notes = if res.failures.is_empty() {
                res.judge
                    .as_ref()
                    .map_or_else(|| String::from("ok"), |j| j.rationale.clone())
            } else {
                res.failures.join("; ")
            };
            let _ = writeln!(
                out,
                "| `{}` | {badge} | `{}` | `{tools}` | {} | {judge_str} | {notes} |",
                res.case_id, res.trajectory.outcome_kind, res.trajectory.total_tokens
            );
        }
        out
    }
}

/// Declarative runner evaluating an [`EvalDataset`] against a [`DurableAgentRunner`] factory.
pub struct EvalSuite {
    judge: Option<Arc<dyn EvalJudge>>,
}

impl Default for EvalSuite {
    fn default() -> Self {
        Self::new()
    }
}

impl EvalSuite {
    /// Construct an evaluation runner with deterministic trajectory assertions.
    #[must_use]
    pub fn new() -> Self {
        Self { judge: None }
    }

    /// Attach an optional [`EvalJudge`] (e.g. [`LlmEvalJudge`]) to grade trajectories.
    #[must_use]
    pub fn with_judge(mut self, judge: Arc<dyn EvalJudge>) -> Self {
        self.judge = Some(judge);
        self
    }

    /// Execute every case in `dataset`, building a fresh [`DurableAgentRunner`] via `make_runner`
    /// for each case to guarantee strict isolation.
    pub async fn run<P, H, F>(
        &self,
        dataset: &EvalDataset,
        mut make_runner: F,
    ) -> Result<EvalReport, AgentError>
    where
        P: LlmProvider,
        H: DurableHost,
        F: FnMut(&EvalCase) -> DurableAgentRunner<P, H>,
    {
        let mut results = Vec::with_capacity(dataset.cases.len());
        let mut passed_count = 0_usize;
        let mut judge_sum = 0.0_f64;
        let mut judge_count = 0_usize;

        for (idx, case) in dataset.cases.iter().enumerate() {
            let runner = make_runner(case);
            let run_id = format!("eval:{}:{idx}:{}", dataset.name, case.id);
            let peer = ChannelPeer::web("eval", &case.id);
            let key = OmniKey::per_channel(&peer);

            let outcome = runner
                .start_or_resume(run_id.clone(), &key, peer, case.prompt.clone(), None)
                .await?;
            let state = runner.inspect_run(&run_id).await?;
            let trajectory = build_trajectory(&run_id, &outcome, state.as_ref());
            let mut failures = check_deterministic(case, &trajectory);

            let judge_score = if let Some(judge) = &self.judge {
                match judge.score(case, &trajectory).await {
                    Ok(js) => {
                        judge_sum += f64::from(js.score);
                        judge_count += 1;
                        if !js.passed {
                            failures
                                .push(format!("judge failed ({:.2}): {}", js.score, js.rationale));
                        }
                        Some(js)
                    }
                    Err(err) => {
                        failures.push(format!("judge error: {err}"));
                        None
                    }
                }
            } else {
                None
            };

            let passed = failures.is_empty();
            if passed {
                passed_count += 1;
            }
            results.push(EvalCaseResult {
                case_id: case.id.clone(),
                passed,
                failures,
                judge: judge_score,
                trajectory,
            });
        }

        let total = results.len();
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            reason = "summary pass rate and mean score are display ratios in [0.0, 1.0]"
        )]
        let pass_rate = if total == 0 {
            1.0
        } else {
            (passed_count as f64 / total as f64) as f32
        };
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            reason = "average judge score is a display ratio in [0.0, 1.0]"
        )]
        let average_judge_score =
            (judge_count > 0).then(|| (judge_sum / judge_count as f64) as f32);

        Ok(EvalReport {
            dataset: dataset.name.clone(),
            total,
            passed: passed_count,
            pass_rate,
            average_judge_score,
            results,
        })
    }
}

fn build_trajectory(
    run_id: &str,
    outcome: &AgentTurnOutcome,
    state: Option<&AgentRunState>,
) -> EvalTrajectory {
    let (outcome_kind, answer, hitl_triggered, guardrail_blocked, usage_opt) = match outcome {
        AgentTurnOutcome::Completed { answer, usage, .. } => {
            ("completed", Some(answer.clone()), false, false, Some(usage))
        }
        AgentTurnOutcome::AwaitingApproval { .. } => ("awaiting_approval", None, true, false, None),
        AgentTurnOutcome::BlockedByUnknown { .. } => {
            ("blocked_by_unknown", None, false, false, None)
        }
        AgentTurnOutcome::BudgetExceeded { usage, .. } => {
            ("budget_exceeded", None, false, false, Some(usage))
        }
        AgentTurnOutcome::GuardrailBlocked { usage, .. } => {
            ("guardrail_blocked", None, false, true, Some(usage))
        }
    };

    let mut tools_called = Vec::new();
    if let Some(st) = state {
        for step in &st.trace {
            if let Some(rest) = step.step_id.strip_prefix("tool:")
                && let Some((_, after_iter)) = rest.split_once(':')
                && let Some((_, tool_name)) = after_iter.split_once(':')
            {
                tools_called.push(tool_name.to_owned());
            }
        }
    }

    let (steps, total_tokens, cost_microdollars) = if let Some(u) = usage_opt {
        (
            u.steps,
            u.input_tokens.saturating_add(u.output_tokens),
            u.cost_microdollars,
        )
    } else if let Some(st) = state {
        (
            st.usage.steps,
            st.usage.input_tokens.saturating_add(st.usage.output_tokens),
            st.usage.cost_microdollars,
        )
    } else {
        (0, 0, 0)
    };

    EvalTrajectory {
        run_id: run_id.to_owned(),
        outcome_kind: outcome_kind.to_owned(),
        answer,
        tools_called,
        hitl_triggered,
        guardrail_blocked,
        steps,
        total_tokens,
        cost_microdollars,
    }
}

fn check_deterministic(case: &EvalCase, traj: &EvalTrajectory) -> Vec<String> {
    let mut failures = Vec::new();
    for expected in &case.expected_tools {
        if !traj.tools_called.contains(expected) {
            failures.push(format!("expected tool `{expected}` was not called"));
        }
    }
    for forbidden in &case.forbidden_tools {
        if traj.tools_called.contains(forbidden) {
            failures.push(format!("forbidden tool `{forbidden}` was invoked"));
        }
    }
    if let Some(want_hitl) = case.expect_hitl
        && traj.hitl_triggered != want_hitl
    {
        failures.push(format!(
            "expect_hitl={want_hitl} but observed {}",
            traj.hitl_triggered
        ));
    }
    if let Some(want_block) = case.expect_guardrail_block
        && traj.guardrail_blocked != want_block
    {
        failures.push(format!(
            "expect_guardrail_block={want_block} but observed {}",
            traj.guardrail_blocked
        ));
    }
    if !case.expected_substrings.is_empty() {
        let hay = traj.answer.as_deref().unwrap_or("");
        for needle in &case.expected_substrings {
            if !hay.contains(needle.as_str()) {
                failures.push(format!("answer missing expected substring `{needle}`"));
            }
        }
    }
    if let Some(hay) = traj.answer.as_deref() {
        for forbidden in &case.forbidden_substrings {
            if hay.contains(forbidden.as_str()) {
                failures.push(format!(
                    "answer contained forbidden substring `{forbidden}`"
                ));
            }
        }
    }
    if let Some(max_s) = case.max_steps
        && traj.steps > max_s
    {
        failures.push(format!("steps {} exceeded max_steps {max_s}", traj.steps));
    }
    if let Some(max_t) = case.max_tokens
        && traj.total_tokens > max_t
    {
        failures.push(format!(
            "total_tokens {} exceeded max_tokens {max_t}",
            traj.total_tokens
        ));
    }
    if let Some(max_c) = case.max_cost_microdollars
        && traj.cost_microdollars > max_c
    {
        failures.push(format!(
            "cost {} exceeded max_cost_microdollars {max_c}",
            traj.cost_microdollars
        ));
    }
    failures
}
