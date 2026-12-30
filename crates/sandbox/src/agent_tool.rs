//! Fail-closed `relega-agent` [`AgentTool`] wrapper exposing any [`SandboxBackend`] to
//! [`relega_agent::DurableAgentRunner`].
//!
//! Enforces:
//! - Policies with network access, writable root, or any `ReadWrite` mount are automatically
//!   marked `idempotent = false` (fail-closed `StepStatus::Unknown` on crash) and require HITL
//!   approval (`!Sync Grant<ToolApproved>`).
//! - LLM-supplied arguments can NEVER escalate the configured [`SandboxPolicy`] (mounts,
//!   network access, memory, CPU, fuel, and timeout ceilings are strictly server-owned).

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use relega_agent::{
    AgentTool, ApprovalTarget, ToolApprovalPolicy, ToolApproved, ToolContext, ToolError,
    ToolFuture, ToolOutput, ToolSchema,
};
use relega_core::router::Grant;
use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::policy::{SandboxBackend, SandboxPolicy, SandboxRequest, SandboxResult};

/// Typed arguments accepted by [`SandboxAgentTool`] from the LLM.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SandboxToolArgs {
    /// Command and arguments to execute inside the sandbox (for example `["sh", "-c", "echo hi"]`).
    pub command: Vec<String>,
    /// Optional UTF-8 text fed to guest `stdin`.
    #[serde(default)]
    pub stdin: Option<String>,
    /// Optional guest environment variables (host env is never leaked).
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// Fail-closed [`AgentTool`] bridging a [`SandboxBackend`] into [`relega_agent::ToolRegistry`].
pub struct SandboxAgentTool<B> {
    name: String,
    description: String,
    backend: Arc<B>,
    policy: SandboxPolicy,
    approval_override: Option<ToolApprovalPolicy>,
    require_approval_for_readonly: bool,
    wasm_module: Option<Vec<u8>>,
}

impl<B> fmt::Debug for SandboxAgentTool<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SandboxAgentTool")
            .field("name", &self.name)
            .field("policy", &self.policy)
            .finish_non_exhaustive()
    }
}

impl<B: SandboxBackend + 'static> SandboxAgentTool<B> {
    /// Wrap `backend` as a sandboxed [`AgentTool`] bounded by server-owned `policy`.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        backend: Arc<B>,
        policy: SandboxPolicy,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            backend,
            policy,
            approval_override: None,
            require_approval_for_readonly: false,
            wasm_module: None,
        }
    }

    /// Require HITL approval even when `policy` is strictly read-only and offline.
    #[must_use]
    pub const fn require_approval_for_readonly(mut self, require: bool) -> Self {
        self.require_approval_for_readonly = require;
        self
    }

    /// Customize the HITL [`ToolApprovalPolicy`] applied when approval is required.
    #[must_use]
    pub fn with_approval_policy(mut self, policy: ToolApprovalPolicy) -> Self {
        self.approval_override = Some(policy);
        self
    }

    /// Pin a pre-approved WebAssembly module/component to run under `WasmSandbox`.
    #[must_use]
    pub fn with_wasm_module(mut self, module_bytes: Vec<u8>) -> Self {
        self.wasm_module = Some(module_bytes);
        self
    }

    fn needs_approval(&self) -> bool {
        self.policy.requires_hitl_approval() || self.require_approval_for_readonly
    }

    fn effective_approval(&self) -> ToolApprovalPolicy {
        if !self.needs_approval() {
            return ToolApprovalPolicy::AutoApprove;
        }
        self.approval_override
            .clone()
            .unwrap_or(ToolApprovalPolicy::RequireApproval {
                target: ApprovalTarget::SelfUser,
                timeout_secs: 300,
                allow_arg_edit: true,
            })
    }

    async fn run_sandbox(&self, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: SandboxToolArgs = serde_json::from_value(args)
            .map_err(|e| ToolError::definite(format!("invalid sandbox arguments: {e}")))?;
        let mut req = SandboxRequest {
            command: parsed.command,
            stdin: parsed.stdin.map_or_default(String::into_bytes),
            env: parsed.env,
            wasm_module: self.wasm_module.clone(),
            policy: self.policy.clone(),
        };
        if req.wasm_module.is_some() && req.command.is_empty() {
            req.command.push(String::from("module.wasm"));
        }
        let result: SandboxResult = self.backend.execute(req).await.map_err(|err| {
            if self.policy.is_idempotent() {
                ToolError::definite(err.to_string())
            } else {
                ToolError::ambiguous(err.to_string())
            }
        })?;
        Ok(ToolOutput::json(json!({
            "backend": self.backend.backend_name(),
            "exit_code": result.exit_code,
            "timed_out": result.timed_out,
            "stdout": result.stdout_text(),
            "stderr": result.stderr_text(),
            "stdout_truncated": result.stdout_truncated,
            "stderr_truncated": result.stderr_truncated,
            "fuel_consumed": result.fuel_consumed,
            "duration_ms": result.duration_ms,
        })))
    }
}

impl<B: SandboxBackend + 'static> AgentTool for SandboxAgentTool<B> {
    fn schema(&self) -> ToolSchema {
        let params = serde_json::to_value(schema_for!(SandboxToolArgs))
            .unwrap_or_else(|_| json!({"type": "object"}));
        let mut schema = ToolSchema::read_only(self.name.clone(), self.description.clone(), params);
        schema.idempotent = self.policy.is_idempotent();
        schema.approval = self.effective_approval();
        schema
    }

    fn execute<'a>(
        &'a self,
        _ctx: &'a ToolContext,
        args: Value,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            if self.needs_approval() {
                return Err(ToolError::definite(
                    "sandbox policy requires verified HITL Grant<ToolApproved>",
                ));
            }
            self.run_sandbox(args).await
        })
    }

    fn execute_approved<'a>(
        &'a self,
        _ctx: &'a ToolContext,
        args: Value,
        grant: Grant<ToolApproved>,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        drop(grant);
        Box::pin(async move { self.run_sandbox(args).await })
    }
}
