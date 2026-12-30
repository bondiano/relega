//! Core sandbox policy, request/response contracts, and [`SandboxBackend`] trait.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Default memory ceiling per sandbox run (256 MiB).
pub const DEFAULT_MAX_MEMORY_BYTES: u64 = 256 * 1024 * 1024;
/// Default CPU quota per sandbox run in millicores (`1_000` = 1 vCPU).
pub const DEFAULT_MAX_CPU_MILLIS: u64 = 1_000;
/// Default PID ceiling per container sandbox run.
pub const DEFAULT_MAX_PIDS: u32 = 64;
/// Default deterministic fuel cap for `WasmSandbox`.
pub const DEFAULT_MAX_FUEL: u64 = 50_000_000;
/// Default wall-clock execution timeout (15 seconds).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
/// Default maximum bytes captured per stdout / stderr stream (256 KiB).
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 256 * 1024;

/// Boxed `Send` future returned by [`SandboxBackend::execute`].
pub type SandboxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Network access policy enforced by a sandbox backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkPolicy {
    /// Completely disconnected from all networks (`--network=none`; default).
    #[default]
    Disabled,
    /// Outbound network enabled (triggers mandatory HITL approval by default).
    Enabled,
}

/// Filesystem mount permission mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MountMode {
    /// Read-only mount (`:ro` / WASI `DirPerms::READ`).
    #[default]
    ReadOnly,
    /// Read-write mount (`:rw`; triggers mandatory HITL approval and `idempotent = false`).
    ReadWrite,
}

/// Explicit host-to-guest directory bind mount.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxMount {
    /// Host path to expose inside the sandbox.
    pub host_path: PathBuf,
    /// Absolute POSIX guest path inside the sandbox (for example `"/workspace"`).
    pub guest_path: String,
    /// Read-only vs read-write permission mode.
    #[serde(default)]
    pub mode: MountMode,
}

impl SandboxMount {
    /// Create a read-only mount mapping `host_path` onto `guest_path`.
    #[must_use]
    pub fn read_only(host_path: impl Into<PathBuf>, guest_path: impl Into<String>) -> Self {
        Self {
            host_path: host_path.into(),
            guest_path: guest_path.into(),
            mode: MountMode::ReadOnly,
        }
    }

    /// Create a read-write mount mapping `host_path` onto `guest_path` (fail-closed HITL by default).
    #[must_use]
    pub fn read_write(host_path: impl Into<PathBuf>, guest_path: impl Into<String>) -> Self {
        Self {
            host_path: host_path.into(),
            guest_path: guest_path.into(),
            mode: MountMode::ReadWrite,
        }
    }
}

/// Resource, filesystem, and network isolation limits for one sandbox execution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxPolicy {
    /// Network isolation mode (default: [`NetworkPolicy::Disabled`]).
    #[serde(default)]
    pub network: NetworkPolicy,
    /// Mount container root filesystem read-only (default: `true`).
    #[serde(default = "default_true")]
    pub read_only_root: bool,
    /// Explicit host mounts granted to the sandbox (default: none).
    #[serde(default)]
    pub mounts: Vec<SandboxMount>,
    /// Maximum RAM allocation in bytes (default: 256 MiB).
    #[serde(default = "default_max_memory")]
    pub max_memory_bytes: u64,
    /// Maximum CPU quota in millicores (`1000` = 1 core).
    #[serde(default = "default_max_cpu")]
    pub max_cpu_millis: u64,
    /// Maximum OS processes/threads inside container sandboxes.
    #[serde(default = "default_max_pids")]
    pub max_pids: u32,
    /// Deterministic instruction fuel ceiling for `WasmSandbox`.
    #[serde(default = "default_max_fuel")]
    pub max_fuel: u64,
    /// Maximum wall-clock execution timeout.
    #[serde(with = "duration_ms", default = "default_timeout")]
    pub timeout: Duration,
    /// Maximum bytes captured from each of `stdout` and `stderr`.
    #[serde(default = "default_max_output")]
    pub max_output_bytes: usize,
}

const fn default_true() -> bool {
    true
}

const fn default_max_memory() -> u64 {
    DEFAULT_MAX_MEMORY_BYTES
}

const fn default_max_cpu() -> u64 {
    DEFAULT_MAX_CPU_MILLIS
}

const fn default_max_pids() -> u32 {
    DEFAULT_MAX_PIDS
}

const fn default_max_fuel() -> u64 {
    DEFAULT_MAX_FUEL
}

const fn default_timeout() -> Duration {
    DEFAULT_TIMEOUT
}

const fn default_max_output() -> usize {
    DEFAULT_MAX_OUTPUT_BYTES
}

impl Default for SandboxPolicy {
    fn default() -> Self {
        Self {
            network: NetworkPolicy::Disabled,
            read_only_root: true,
            mounts: Vec::new(),
            max_memory_bytes: DEFAULT_MAX_MEMORY_BYTES,
            max_cpu_millis: DEFAULT_MAX_CPU_MILLIS,
            max_pids: DEFAULT_MAX_PIDS,
            max_fuel: DEFAULT_MAX_FUEL,
            timeout: DEFAULT_TIMEOUT,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }
}

impl SandboxPolicy {
    /// Strict read-only, network-disabled policy suitable for pure compute / analysis.
    #[must_use]
    pub fn strict_read_only() -> Self {
        Self::default()
    }

    /// True whenever the policy permits side effects outside the ephemeral sandbox
    /// (network access, writable root FS, or any `ReadWrite` host mount).
    ///
    /// Policies where this returns `true` MUST require HITL `Grant<ToolApproved>` and run
    /// with `idempotent = false` (`StepStatus::Unknown` on crash).
    #[must_use]
    pub fn requires_hitl_approval(&self) -> bool {
        self.network != NetworkPolicy::Disabled
            || !self.read_only_root
            || self.mounts.iter().any(|m| m.mode == MountMode::ReadWrite)
    }

    /// True when executing under this policy has no external side effects.
    #[must_use]
    pub fn is_idempotent(&self) -> bool {
        !self.requires_hitl_approval()
    }

    /// Validate policy bounds and mount paths before executing untrusted workloads.
    ///
    /// # Errors
    /// Returns [`SandboxError::InvalidPolicy`] on invalid limits or unsafe mount paths.
    pub fn validate(&self) -> Result<(), SandboxError> {
        if self.max_memory_bytes < 64 * 1024 {
            return Err(SandboxError::InvalidPolicy(String::from(
                "max_memory_bytes must be at least 64 KiB",
            )));
        }
        if self.max_cpu_millis == 0 {
            return Err(SandboxError::InvalidPolicy(String::from(
                "max_cpu_millis must be greater than zero",
            )));
        }
        if self.max_pids == 0 {
            return Err(SandboxError::InvalidPolicy(String::from(
                "max_pids must be greater than zero",
            )));
        }
        if self.timeout.is_zero() {
            return Err(SandboxError::InvalidPolicy(String::from(
                "timeout must be non-zero",
            )));
        }
        if self.max_output_bytes == 0 {
            return Err(SandboxError::InvalidPolicy(String::from(
                "max_output_bytes must be greater than zero",
            )));
        }
        for mount in &self.mounts {
            if mount.host_path.as_os_str().is_empty() {
                return Err(SandboxError::InvalidPolicy(String::from(
                    "mount host_path must not be empty",
                )));
            }
            if !mount.guest_path.starts_with('/')
                || mount.guest_path.contains("..")
                || mount.guest_path.contains(':')
                || mount.guest_path.bytes().any(|b| b.is_ascii_control())
            {
                return Err(SandboxError::InvalidPolicy(format!(
                    "unsafe guest mount path `{}`",
                    mount.guest_path
                )));
            }
        }
        Ok(())
    }
}

/// Execution request submitted to a [`SandboxBackend`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SandboxRequest {
    /// Command and arguments (container entrypoint argv or WASI CLI argv).
    pub command: Vec<String>,
    /// Optional bytes written to guest `stdin`.
    pub stdin: Vec<u8>,
    /// Explicit environment variables passed into the guest (host env is never inherited).
    pub env: BTreeMap<String, String>,
    /// Optional WebAssembly module / component bytes (`.wasm` or `.wat` for `WasmSandbox`).
    pub wasm_module: Option<Vec<u8>>,
    /// Isolation and resource limits enforced during execution.
    pub policy: SandboxPolicy,
}

impl SandboxRequest {
    /// Create a command execution request using strict read-only policy defaults.
    #[must_use]
    pub fn command<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            command: args.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    /// Create a WebAssembly module/component execution request.
    #[must_use]
    pub fn wasm(module_bytes: Vec<u8>) -> Self {
        Self {
            wasm_module: Some(module_bytes),
            ..Self::default()
        }
    }

    /// Attach guest `stdin` bytes.
    #[must_use]
    pub fn with_stdin(mut self, stdin: impl Into<Vec<u8>>) -> Self {
        self.stdin = stdin.into();
        self
    }

    /// Attach an explicit guest environment variable.
    #[must_use]
    pub fn with_env(mut self, key: impl Into<String>, val: impl Into<String>) -> Self {
        self.env.insert(key.into(), val.into());
        self
    }

    /// Override the isolation [`SandboxPolicy`].
    #[must_use]
    pub fn with_policy(mut self, policy: SandboxPolicy) -> Self {
        self.policy = policy;
        self
    }
}

/// Output produced by one completed or timed-out sandbox execution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxResult {
    /// Guest process exit code (`0` = success).
    pub exit_code: i32,
    /// Captured `stdout` bytes (bounded by `max_output_bytes`).
    pub stdout: Vec<u8>,
    /// Captured `stderr` bytes (bounded by `max_output_bytes`).
    pub stderr: Vec<u8>,
    /// True if `stdout` exceeded `max_output_bytes` and was truncated.
    pub stdout_truncated: bool,
    /// True if `stderr` exceeded `max_output_bytes` and was truncated.
    pub stderr_truncated: bool,
    /// True if execution was terminated because `policy.timeout` elapsed.
    pub timed_out: bool,
    /// Deterministic fuel consumed by `WasmSandbox`, if applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuel_consumed: Option<u64>,
    /// Wall-clock duration in milliseconds.
    pub duration_ms: u64,
}

impl SandboxResult {
    /// Lossy UTF-8 string view of `stdout`.
    #[must_use]
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// Lossy UTF-8 string view of `stderr`.
    #[must_use]
    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

/// Errors returned by [`SandboxBackend`] implementations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SandboxError {
    /// Policy validation failed before launching the guest.
    #[error("invalid sandbox policy: {0}")]
    InvalidPolicy(String),
    /// Request was malformed for the target backend (e.g. missing command or WASM module).
    #[error("invalid sandbox request: {0}")]
    InvalidRequest(String),
    /// Requested runtime binary or WASM engine failed to start or execute.
    #[error("sandbox execution failed: {0}")]
    Execution(String),
    /// Guest exhausted deterministic fuel or memory limits.
    #[error("sandbox resource limit exceeded: {0}")]
    ResourceLimit(String),
}

/// Pluggable isolation backend executing untrusted commands or WebAssembly workloads.
pub trait SandboxBackend: Send + Sync {
    /// Stable backend identifier (`"docker"`, `"podman"`, `"wasmtime"`, ...).
    fn backend_name(&self) -> &'static str;

    /// Execute `request` inside the isolated sandbox.
    fn execute(
        &self,
        request: SandboxRequest,
    ) -> SandboxFuture<'_, Result<SandboxResult, SandboxError>>;
}

mod duration_ms {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        let ms = u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        s.serialize_u64(ms)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        let ms = u64::deserialize(d)?;
        Ok(Duration::from_millis(ms))
    }
}
