# relega-sandbox

Isolated code and command execution sandbox for Relega AI agents (`relega-agent`), preserving `#![forbid(unsafe_code)]` in Relega code while providing two opt-in execution backends behind a single `SandboxBackend` trait:

- `container` (`ContainerSandbox`): Docker / Podman CLI runner enforcing `--network=none`, `--read-only`, `--cap-drop=ALL`, `--security-opt=no-new-privileges:true`, CPU/RAM/PID/timeout caps, bounded stdout/stderr, and explicit RO/RW mounts.
- `wasm` (`WasmSandbox`): Embedded `wasmtime` + `wasmtime-wasi` (WASI Preview 1 modules & Preview 2 components) with deterministic fuel limits, `StoreLimits` memory caps, epoch timeout interruption, bounded stdin/stdout/stderr pipes, and read-only preopened directories.
- `agent` (`SandboxAgentTool`): Fail-closed `relega_agent::AgentTool` wrapper requiring `!Sync Grant<ToolApproved>` HITL approval and `idempotent = false` (`StepStatus::Unknown` on crash) whenever network access or writable mounts are enabled.
