//! Isolated code and command execution sandboxes for Relega durable AI agents.
//!
//! Provides a unified [`SandboxBackend`] contract with two opt-in execution backends:
//! - `ContainerSandbox` (`feature = "container"`): hardened Docker / Podman CLI runner
//!   (`--network=none`, `--read-only`, `--cap-drop=ALL`, CPU/RAM/PID/timeout caps, explicit mounts).
//! - `WasmSandbox` (`feature = "wasm"`): embedded `wasmtime` + `wasmtime-wasi` (WASI Preview 1
//!   & Preview 2 CLI modules with deterministic fuel, `StoreLimits` memory caps, epoch interruption,
//!   bounded stdin/stdout/stderr pipes, and read-only preopened directories).
//! - `SandboxAgentTool` (`feature = "agent"`): fail-closed `relega-agent` `AgentTool` requiring
//!   `!Sync Grant<ToolApproved>` whenever network access or writable mounts are permitted.

#[cfg(feature = "agent")]
pub mod agent_tool;
#[cfg(feature = "container")]
pub mod container;
pub mod policy;
#[cfg(feature = "wasm")]
pub mod wasm;

#[cfg(feature = "agent")]
pub use agent_tool::{SandboxAgentTool, SandboxToolArgs};
#[cfg(feature = "container")]
pub use container::{ContainerRuntime, ContainerSandbox, ContainerSandboxConfig};
pub use policy::{
    DEFAULT_MAX_CPU_MILLIS, DEFAULT_MAX_FUEL, DEFAULT_MAX_MEMORY_BYTES, DEFAULT_MAX_OUTPUT_BYTES,
    DEFAULT_MAX_PIDS, DEFAULT_TIMEOUT, MountMode, NetworkPolicy, SandboxBackend, SandboxError,
    SandboxFuture, SandboxMount, SandboxPolicy, SandboxRequest, SandboxResult,
};
#[cfg(feature = "wasm")]
pub use wasm::WasmSandbox;
