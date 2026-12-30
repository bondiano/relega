//! Rasa CALM (Conversational AI with Language Models) deterministic-first orchestration bridge.
//!
//! Architecture invariant:
//! - Slash commands (`OmniEvent::Command`), button actions (`OmniEvent::Action`), form submits
//!   (`OmniEvent::FormSubmit`), active strict dialog steps, and deterministic `SKILL.md` keyword
//!   triggers execute **deterministically at 0 LLM tokens** — the LLM is never consulted.
//! - Free-form natural language (`OmniEvent::Text` when no strict dialog/form holds focus) is
//!   routed to [`CalmBridge`], which classifies user intent into typed decisions:
//!   1. [`CalmDecision::DispatchCommand`] — invoke a deterministic typed `OmniCommand`
//!   2. [`CalmDecision::StartDialog`] — launch a deterministic `omni_dialog!` with prefilled slots
//!   3. [`CalmDecision::AnswerStream`] — stream a read-only conversational answer (`OmniReply::Stream`)
//!   4. [`CalmDecision::Clarify`] — ask a structured disambiguation question with buttons
//!   5. [`CalmDecision::RunAgentLoop`] — escalate a complex multi-step task into `DurableAgentRunner`
//!      (where all critical mutations still require HITL `!Sync Grant<ToolApproved>`).
//!   6. [`CalmDecision::ActivateSkill`] — deterministically load a triggered `SKILL.md` playbook at 0 tokens.

use std::collections::BTreeMap;
use std::sync::Arc;

use relega_omni::{OmniCommandSpec, OmniEvent};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::media::PromptCachePolicy;
use crate::provider::{ChatMessage, LlmProvider, LlmRequest, ProviderError, TokenUsage};
use crate::resilience::{ModelRole, ModelRouter};
use crate::skills::SkillCatalog;

/// Descriptor of one deterministic dialog startable by [`CalmBridge`] with prefilled slots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalmDialogSpec {
    /// Dialog identifier matching `omni_dialog!`'s `id: "..."`.
    pub dialog_id: String,
    /// Natural-language summary of when to launch this dialog.
    pub description: String,
    /// Named state slots the planner may prefill from the user's message.
    #[serde(default)]
    pub slots: Vec<String>,
}

/// Structured intent decision returned by [`CalmBridge`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum CalmDecision {
    /// Route to an existing deterministic `OmniCommand` with extracted arguments.
    DispatchCommand {
        /// Command name without leading `/` (must exist in registered `OmniCommandSpec`s).
        name: String,
        /// Extracted `(arg_name, value)` pairs.
        #[serde(default)]
        args: Vec<(String, String)>,
    },
    /// Launch a deterministic `omni_dialog!` with optional prefilled JSON slots.
    StartDialog {
        /// Registered dialog ID.
        dialog_id: String,
        /// Prefilled slot map merged into the dialog state before first render.
        #[serde(default)]
        prefilled_slots: BTreeMap<String, Value>,
    },
    /// Answer a read-only question directly via streaming chunks (`OmniReply::Stream`).
    AnswerStream {
        /// Final answer text.
        answer: String,
        /// Ordered token chunks for `OmniReply::Stream`.
        #[serde(default)]
        chunks: Vec<String>,
    },
    /// Ask a concise clarifying question with suggested quick-reply choices.
    Clarify {
        /// Clarifying question text.
        question: String,
        /// Optional quick-reply labels/commands.
        #[serde(default)]
        options: Vec<String>,
    },
    /// Escalate a complex multi-step goal to the durable `ReAct` [`crate::DurableAgentRunner`].
    RunAgentLoop {
        /// Normalized goal statement for the `ReAct` loop.
        goal: String,
    },
    /// Deterministically activate a matched `SKILL.md` playbook (0 LLM tokens when triggered by keyword).
    ActivateSkill {
        /// Matched skill identifier from [`SkillCatalog`].
        skill_name: String,
        /// Full Phase-2 playbook instructions body.
        instructions: String,
        /// Original user goal utterance.
        goal: String,
    },
}

/// Outcome of routing one [`OmniEvent`] through [`CalmBridge`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CalmRouteOutcome {
    /// Event bypassed the LLM completely (**0 tokens**) and should be handled deterministically
    /// by `OmniBot` / `omni_dialog!` / `Aggregate`.
    DeterministicBypass,
    /// Free-text utterance was classified by [`CalmBridge`] (or matched a deterministic skill trigger).
    Planned {
        /// Typed CALM decision.
        decision: CalmDecision,
        /// Token & cost accounting for the planning call (`0` tokens on deterministic skill triggers).
        usage: TokenUsage,
    },
}

/// Rasa CALM planner + deterministic-first router over any [`LlmProvider`].
pub struct CalmBridge<P> {
    provider: Arc<P>,
    model: String,
    commands: Vec<OmniCommandSpec>,
    dialogs: Vec<CalmDialogSpec>,
    skills: Option<Arc<SkillCatalog>>,
    model_router: Option<Arc<ModelRouter>>,
    allow_agent_escalation: bool,
    extra_instructions: Option<String>,
}

impl<P: LlmProvider> CalmBridge<P> {
    /// Construct a new [`CalmBridge`] backed by `provider` and `model`.
    #[must_use]
    pub fn new(provider: Arc<P>, model: impl Into<String>) -> Self {
        Self {
            provider,
            model: model.into(),
            commands: Vec::new(),
            dialogs: Vec::new(),
            skills: None,
            model_router: None,
            allow_agent_escalation: true,
            extra_instructions: None,
        }
    }

    /// Advertise deterministic `OmniCommandSpec` commands the planner may dispatch.
    #[must_use]
    pub fn with_commands(mut self, commands: Vec<OmniCommandSpec>) -> Self {
        self.commands = commands;
        self
    }

    /// Advertise deterministic `omni_dialog!` flows the planner may start with prefilled slots.
    #[must_use]
    pub fn with_dialogs(mut self, dialogs: Vec<CalmDialogSpec>) -> Self {
        self.dialogs = dialogs;
        self
    }

    /// Attach a [`SkillCatalog`] for 0-token deterministic trigger matching before consulting the LLM.
    #[must_use]
    pub fn with_skills(mut self, skills: Arc<SkillCatalog>) -> Self {
        self.skills = Some(skills);
        self
    }

    /// Route LLM intent planning through [`ModelRouter`] using [`ModelRole::Calm`].
    #[must_use]
    pub fn with_model_router(mut self, router: Arc<ModelRouter>) -> Self {
        self.model_router = Some(router);
        self
    }

    /// Control whether the planner is allowed to emit [`CalmDecision::RunAgentLoop`].
    #[must_use]
    pub const fn allow_agent_escalation(mut self, allow: bool) -> Self {
        self.allow_agent_escalation = allow;
        self
    }

    /// Append domain-specific planner instructions (e.g. policy rules or FAQ context).
    #[must_use]
    pub fn with_instructions(mut self, instructions: impl Into<String>) -> Self {
        self.extra_instructions = Some(instructions.into());
        self
    }

    /// Route an incoming [`OmniEvent`].
    ///
    /// - If `has_strict_active_dialog` is `true` OR the event is NOT plain free text
    ///   (`Command`, `Action`, `FormSubmit`, `Media`, `Reaction`, `BgDialog`), returns
    ///   [`CalmRouteOutcome::DeterministicBypass`] immediately with **0 LLM calls / 0 tokens**.
    /// - If a registered [`SkillCatalog`] matches a deterministic keyword trigger, returns
    ///   [`CalmDecision::ActivateSkill`] at **0 LLM tokens**.
    /// - Only uncaptured free-form [`OmniEvent::Text`] calls the planner LLM.
    pub async fn route(
        &self,
        event: &OmniEvent,
        has_strict_active_dialog: bool,
        traceparent: Option<String>,
    ) -> Result<CalmRouteOutcome, ProviderError> {
        if has_strict_active_dialog {
            return Ok(CalmRouteOutcome::DeterministicBypass);
        }
        let OmniEvent::Text { text, .. } = event else {
            return Ok(CalmRouteOutcome::DeterministicBypass);
        };
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.starts_with('/') {
            return Ok(CalmRouteOutcome::DeterministicBypass);
        }

        if let Some(catalog) = &self.skills
            && let Some(skill) = catalog.match_trigger(trimmed)
        {
            return Ok(CalmRouteOutcome::Planned {
                decision: CalmDecision::ActivateSkill {
                    skill_name: skill.meta.name.clone(),
                    instructions: skill.body.clone(),
                    goal: trimmed.to_owned(),
                },
                usage: TokenUsage::default(),
            });
        }

        let (decision, usage) = self.plan_free_text(trimmed, traceparent).await?;
        Ok(CalmRouteOutcome::Planned { decision, usage })
    }

    /// Invoke the CALM planner LLM directly for a free-text utterance.
    pub async fn plan_free_text(
        &self,
        utterance: &str,
        traceparent: Option<String>,
    ) -> Result<(CalmDecision, TokenUsage), ProviderError> {
        let cmd_json: Vec<Value> = self
            .commands
            .iter()
            .map(|c| {
                let args: Vec<Value> = c
                    .args
                    .iter()
                    .map(|a| {
                        json!({
                            "name": a.name,
                            "description": a.description,
                            "required": a.required,
                        })
                    })
                    .collect();
                json!({
                    "name": c.name,
                    "description": c.description,
                    "args": args,
                })
            })
            .collect();
        let dlg_json = serde_json::to_value(&self.dialogs).unwrap_or(Value::Null);
        let escalation_note = if self.allow_agent_escalation {
            "5) {\"decision\":\"run_agent_loop\",\"goal\":\"...\"}"
        } else {
            "(run_agent_loop is disabled; use clarify or answer_stream instead)"
        };

        let mut system = format!(
            "You are a Relega CALM intent router. Respond ONLY with a single JSON object matching one of:\n\
             1) {{\"decision\":\"dispatch_command\",\"name\":\"<cmd>\",\"args\":[[\"k\",\"v\"]]}}\n\
             2) {{\"decision\":\"start_dialog\",\"dialog_id\":\"<id>\",\"prefilled_slots\":{{}}}}\n\
             3) {{\"decision\":\"answer_stream\",\"answer\":\"...\"}}\n\
             4) {{\"decision\":\"clarify\",\"question\":\"...\",\"options\":[\"...\"]}}\n\
             {escalation_note}\n\
             Available commands: {}\n\
             Available dialogs: {}",
            Value::Array(cmd_json),
            dlg_json
        );
        if let Some(extra) = &self.extra_instructions {
            system.push('\n');
            system.push_str(extra);
        }

        let req = LlmRequest {
            model: self.model.clone(),
            messages: vec![ChatMessage::system(system), ChatMessage::user(utterance)],
            tools: Vec::new(),
            temperature: Some(0.0),
            max_tokens: Some(512),
            traceparent,
            cache_policy: PromptCachePolicy::Disabled,
            reasoning_budget_tokens: None,
        };
        let resp = if let Some(router) = &self.model_router {
            router.complete_role(ModelRole::Calm, req).await?
        } else {
            self.provider.complete(req).await?
        };

        let raw = resp.content.as_deref().unwrap_or("").trim();
        let decision = self.parse_and_validate_decision(raw, utterance);
        Ok((decision, resp.usage))
    }

    fn parse_and_validate_decision(&self, raw: &str, original_utterance: &str) -> CalmDecision {
        // Strip optional ```json ... ``` fences emitted by smaller models.
        let cleaned = raw
            .strip_prefix("```json")
            .or_else(|| raw.strip_prefix("```"))
            .map_or(raw, |s| s.trim_end_matches("```").trim());

        if let Ok(parsed) = serde_json::from_str::<CalmDecision>(cleaned) {
            return match parsed {
                CalmDecision::DispatchCommand { name, args } => {
                    if self.commands.iter().any(|c| c.name == name) {
                        CalmDecision::DispatchCommand { name, args }
                    } else {
                        CalmDecision::Clarify {
                            question: format!(
                                "I did not recognize command `/{name}`. Could you clarify what you'd like to do?"
                            ),
                            options: self
                                .commands
                                .iter()
                                .map(|c| format!("/{}", c.name))
                                .collect(),
                        }
                    }
                }
                CalmDecision::StartDialog {
                    dialog_id,
                    prefilled_slots,
                } => {
                    if self.dialogs.iter().any(|d| d.dialog_id == dialog_id) {
                        CalmDecision::StartDialog {
                            dialog_id,
                            prefilled_slots,
                        }
                    } else {
                        CalmDecision::Clarify {
                            question: format!("Unknown workflow `{dialog_id}`. Please clarify."),
                            options: Vec::new(),
                        }
                    }
                }
                CalmDecision::RunAgentLoop { goal } if !self.allow_agent_escalation => {
                    CalmDecision::Clarify {
                        question: format!(
                            "I cannot run an autonomous tool loop for `{goal}`. Please use a command."
                        ),
                        options: Vec::new(),
                    }
                }
                CalmDecision::AnswerStream { answer, chunks } => {
                    let final_chunks = if chunks.is_empty() && !answer.is_empty() {
                        vec![answer.clone()]
                    } else {
                        chunks
                    };
                    CalmDecision::AnswerStream {
                        answer,
                        chunks: final_chunks,
                    }
                }
                other => other,
            };
        }

        // Plain non-JSON response falls back safely to a read-only AnswerStream (never mutates).
        let text = if cleaned.is_empty() {
            format!("Could you clarify: {original_utterance}")
        } else {
            cleaned.to_owned()
        };
        CalmDecision::AnswerStream {
            chunks: vec![text.clone()],
            answer: text,
        }
    }
}
