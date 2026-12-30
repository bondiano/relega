//! Container-based [`SandboxBackend`] driving Docker or Podman CLI with strict kernel
//! hardening (`--network=none`, `--read-only`, `--cap-drop=ALL`, `--security-opt=no-new-privileges`,
//! cgroup CPU/RAM/PID caps, non-root UID, and wall-clock timeout termination).

use std::io;
use std::process::{Stdio, id as process_id};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::Command;
use tokio::time::timeout;

use crate::policy::{
    MountMode, NetworkPolicy, SandboxBackend, SandboxError, SandboxFuture, SandboxRequest,
    SandboxResult,
};

/// Container runtime CLI binary invoked by [`ContainerSandbox`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContainerRuntime {
    /// Docker CLI (`docker`).
    #[default]
    Docker,
    /// Podman CLI (`podman`).
    Podman,
}

impl ContainerRuntime {
    /// Default executable name.
    #[must_use]
    pub const fn bin_name(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
        }
    }
}

/// Configuration for [`ContainerSandbox`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerSandboxConfig {
    /// Container runtime flavor (`Docker` or `Podman`).
    pub runtime: ContainerRuntime,
    /// Optional explicit path to the CLI binary (overrides `runtime.bin_name()`).
    pub binary_override: Option<String>,
    /// OCI image used for execution (for example `"alpine:3.21"` or `"python:3.12-slim"`).
    pub image: String,
    /// Non-root `uid:gid` enforced inside the container (default: `"65532:65532"`).
    pub user: String,
    /// Ephemeral `/tmp` tmpfs mount size in MiB when `read_only_root == true` (default: `64`).
    pub tmpfs_mb: u32,
    /// Working directory inside the container (default: `"/tmp"`).
    pub workdir: String,
}

impl ContainerSandboxConfig {
    /// Create a hardened container sandbox configuration running `image`.
    #[must_use]
    pub fn new(image: impl Into<String>) -> Self {
        Self {
            runtime: ContainerRuntime::Docker,
            binary_override: None,
            image: image.into(),
            user: String::from("65532:65532"),
            tmpfs_mb: 64,
            workdir: String::from("/tmp"),
        }
    }

    /// Select Podman instead of Docker.
    #[must_use]
    pub const fn with_runtime(mut self, runtime: ContainerRuntime) -> Self {
        self.runtime = runtime;
        self
    }

    /// Override the CLI executable path (useful for custom paths or test shims).
    #[must_use]
    pub fn with_binary(mut self, binary: impl Into<String>) -> Self {
        self.binary_override = Some(binary.into());
        self
    }

    /// Override the container working directory.
    #[must_use]
    pub fn with_workdir(mut self, workdir: impl Into<String>) -> Self {
        self.workdir = workdir.into();
        self
    }

    /// Effective CLI executable string.
    #[must_use]
    pub fn executable(&self) -> &str {
        self.binary_override
            .as_deref()
            .unwrap_or_else(|| self.runtime.bin_name())
    }
}

/// Hardened Docker / Podman [`SandboxBackend`].
#[derive(Clone, Debug)]
pub struct ContainerSandbox {
    config: ContainerSandboxConfig,
}

impl ContainerSandbox {
    /// Construct a [`ContainerSandbox`] with `config`.
    #[must_use]
    pub const fn new(config: ContainerSandboxConfig) -> Self {
        Self { config }
    }

    /// Borrow the sandbox configuration.
    #[must_use]
    pub const fn config(&self) -> &ContainerSandboxConfig {
        &self.config
    }

    /// Deterministically render the `docker/podman run` argument list for `request` without
    /// spawning any OS process (ideal for auditing and unit testing).
    ///
    /// # Errors
    /// Returns [`SandboxError::InvalidPolicy`] or [`SandboxError::InvalidRequest`] if validation fails.
    pub fn build_run_args(&self, request: &SandboxRequest) -> Result<Vec<String>, SandboxError> {
        request.policy.validate()?;
        if request.command.is_empty() {
            return Err(SandboxError::InvalidRequest(String::from(
                "container sandbox request requires a non-empty command",
            )));
        }
        if self.config.image.trim().is_empty() {
            return Err(SandboxError::InvalidPolicy(String::from(
                "container image must not be empty",
            )));
        }

        let policy = &request.policy;
        let cpus = format_cpus(policy.max_cpu_millis);
        let mut args = vec![
            String::from("run"),
            String::from("--rm"),
            String::from("-i"),
            String::from("--init"),
            String::from("--cap-drop=ALL"),
            String::from("--security-opt=no-new-privileges:true"),
            format!("--user={}", self.config.user),
            format!("--workdir={}", self.config.workdir),
            format!("--memory={}", policy.max_memory_bytes),
            format!("--memory-swap={}", policy.max_memory_bytes),
            format!("--cpus={cpus}"),
            format!("--pids-limit={}", policy.max_pids),
        ];

        match policy.network {
            NetworkPolicy::Disabled => args.push(String::from("--network=none")),
            NetworkPolicy::Enabled => {}
        }

        if policy.read_only_root {
            args.push(String::from("--read-only"));
            args.push(String::from("--tmpfs"));
            args.push(format!(
                "/tmp:rw,noexec,nosuid,size={}m",
                self.config.tmpfs_mb.max(1)
            ));
        }

        for mount in &policy.mounts {
            let mode = match mount.mode {
                MountMode::ReadOnly => "ro",
                MountMode::ReadWrite => "rw",
            };
            let host = mount.host_path.to_string_lossy();
            args.push(String::from("-v"));
            args.push(format!("{host}:{}:{mode}", mount.guest_path));
        }

        for (k, v) in &request.env {
            if k.is_empty() || k.contains('=') || k.bytes().any(|b| b.is_ascii_control()) {
                return Err(SandboxError::InvalidRequest(format!(
                    "invalid environment variable name `{k}`"
                )));
            }
            args.push(String::from("-e"));
            args.push(format!("{k}={v}"));
        }

        args.push(self.config.image.clone());
        args.extend(request.command.iter().cloned());
        Ok(args)
    }
}

static CONTAINER_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_container_name() -> String {
    let seq = CONTAINER_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("relega-sb-{}-{seq}", process_id())
}

impl SandboxBackend for ContainerSandbox {
    fn backend_name(&self) -> &'static str {
        self.config.runtime.bin_name()
    }

    fn execute(
        &self,
        request: SandboxRequest,
    ) -> SandboxFuture<'_, Result<SandboxResult, SandboxError>> {
        Box::pin(async move {
            let mut args = self.build_run_args(&request)?;
            let container_name = next_container_name();
            // Insert `--name <id>` right after `run` so a timed-out container is force-removed
            // on the daemon even if killing the CLI client detaches early.
            if args.first().map(String::as_str) == Some("run") {
                args.insert(1, format!("--name={container_name}"));
            }
            let started = Instant::now();
            let max_out = request.policy.max_output_bytes;

            let mut cmd = Command::new(self.config.executable());
            cmd.args(&args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);

            let mut child = cmd.spawn().map_err(|e| {
                SandboxError::Execution(format!("failed to spawn container CLI: {e}"))
            })?;

            if let Some(mut stdin) = child.stdin.take() {
                if !request.stdin.is_empty() {
                    let _ = stdin.write_all(&request.stdin).await;
                }
                let _ = stdin.shutdown().await;
            }

            let stdout_pipe = child.stdout.take();
            let stderr_pipe = child.stderr.take();

            let stdout_task = tokio::spawn(async move {
                match stdout_pipe {
                    Some(reader) => read_bounded(reader, max_out).await,
                    None => Ok((Vec::new(), false)),
                }
            });
            let stderr_task = tokio::spawn(async move {
                match stderr_pipe {
                    Some(reader) => read_bounded(reader, max_out).await,
                    None => Ok((Vec::new(), false)),
                }
            });

            let wait_res = timeout(request.policy.timeout, child.wait()).await;
            let (exit_code, timed_out) = match wait_res {
                Ok(Ok(status)) => (status.code().unwrap_or(-1), false),
                Ok(Err(err)) => {
                    return Err(SandboxError::Execution(format!(
                        "container wait failed: {err}"
                    )));
                }
                Err(_) => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    let _ = Command::new(self.config.executable())
                        .args(["rm", "-f", &container_name])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .await;
                    (-1, true)
                }
            };

            let (stdout, stdout_truncated) = stdout_task
                .await
                .map_err(|e| SandboxError::Execution(format!("stdout reader failed: {e}")))?
                .map_err(|e| SandboxError::Execution(format!("stdout read error: {e}")))?;
            let (stderr, stderr_truncated) = stderr_task
                .await
                .map_err(|e| SandboxError::Execution(format!("stderr reader failed: {e}")))?
                .map_err(|e| SandboxError::Execution(format!("stderr read error: {e}")))?;

            let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            Ok(SandboxResult {
                exit_code,
                stdout,
                stderr,
                stdout_truncated,
                stderr_truncated,
                timed_out,
                fuel_consumed: None,
                duration_ms,
            })
        })
    }
}

fn format_cpus(millis: u64) -> String {
    let whole = millis / 1_000;
    let frac = millis % 1_000;
    if frac == 0 {
        whole.to_string()
    } else {
        format!("{whole}.{frac:03}")
    }
}

async fn read_bounded<R: AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> io::Result<(Vec<u8>, bool)> {
    let mut out = Vec::new();
    let mut buf = [0_u8; 8_192];
    let mut truncated = false;
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        let rem = max_bytes.saturating_sub(out.len());
        if rem > 0 {
            let take = n.min(rem);
            out.extend_from_slice(&buf[..take]);
            if take < n {
                truncated = true;
            }
        } else {
            truncated = true;
        }
    }
    Ok((out, truncated))
}
