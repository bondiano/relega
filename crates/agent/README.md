# `relega-agent`

Durable AI Agent Loop, Human-in-the-Loop (HITL) Tool Approval, and Rasa CALM-style deterministic-first orchestration for Relega.

## Features
- **Durable ReAct Loop** over `relega-storage::DurableHost` (`StepJournal`, `AwakeableRegistry`, `ScheduleOp`): deterministic `step_id` per LLM call and tool call so restarts never re-burn tokens for completed steps or duplicate non-idempotent tools.
- **One-line HITL Tool Approval**: `ApprovalTarget` (`SelfUser`, `ChannelPeer`, `LinkedAccount`, `RoleGroup`), click-time authorization checks, durable timeout auto-reject + card update, `@rev`-fenced `[Approve / Edit Args / Reject]` `OmniScreen`, `Edit Args` via native `OmniForm` / Discord Modals V2 / Telegram step-form with JSON schema revalidation & audit diff, and `!Sync Grant<ToolApproved>`.
- **`CalmBridge` (Rasa CALM)**: slash commands, buttons, and strict dialog steps execute deterministically at 0 tokens; free text invokes `CalmPlanner` (`DispatchCommand` | `StartDialog` | `AnswerStream` | `Clarify` | `RunAgentLoop`).
- **Provider-agnostic**: minimal `LlmProvider` trait, built-in `openai-compat` client (OpenAI / Ollama / vLLM / llama.cpp), and optional `rig` (`rig-core`) adapter.
- **Budgets & Memory**: `AgentBudget` (steps, tokens, cost microdollars, wall time, duplicate-call loop detector) and `AgentMemory` (`WindowWithSummary` + pluggable `MemoryStore` trait).
