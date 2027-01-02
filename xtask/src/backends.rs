//! External backend test orchestration (`cargo relega test backends`).
//!
//! Runs the full PostgreSQL, Redis, and separate Valkey verification suites with zero
//! skipped tests. Honors explicit `RELEGA_PG_URL`, `RELEGA_REDIS_URL`, and
//! `RELEGA_VALKEY_URL` environment variables, or launches ephemeral Docker containers
//! (`postgres:17-alpine`, `redis:7.4-alpine`, `valkey/valkey:8-alpine`) with dynamic
//! Docker port allocation, protocol-level readiness probes, stale-container pruning,
//! and automatic teardown on drop.

use std::env;
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

use miette::{IntoDiagnostic, Result, WrapErr, bail, miette};

use crate::command;
use crate::consumer::run_cli_starters_for_backends;
use crate::root;

const BACKENDS_LABEL: &str = "relega.test.backends=1";

struct DockerContainer {
    id: String,
    label: String,
}

impl Drop for DockerContainer {
    fn drop(&mut self) {
        eprintln!("+ docker rm -f {} ({})", self.id, self.label);
        let _ = Command::new("docker").args(["rm", "-f", &self.id]).output();
    }
}

pub(super) fn run() -> Result<()> {
    let pg_env = env_non_empty("RELEGA_PG_URL");
    let redis_env = env_non_empty("RELEGA_REDIS_URL");
    let valkey_env = env_non_empty("RELEGA_VALKEY_URL");

    if pg_env.is_none() || redis_env.is_none() || valkey_env.is_none() {
        prune_stale_containers()?;
    }

    let mut owned = Vec::new();
    let pg_url = ensure_postgres(pg_env, &mut owned)?;
    let redis_url = ensure_kv_service(
        redis_env,
        "redis",
        "redis:7.4-alpine",
        "redis-cli",
        &mut owned,
    )?;
    let valkey_url = ensure_kv_service(
        valkey_env,
        "valkey",
        "valkey/valkey:8-alpine",
        "valkey-cli",
        &mut owned,
    )?;

    eprintln!("=== Running PostgreSQL integration suite ===");
    run_cargo_with_env(
        &[
            "test",
            "--locked",
            "-p",
            "relega-postgres",
            "--test",
            "postgres_integration",
            "--",
            "--ignored",
            "--nocapture",
        ],
        &[("RELEGA_PG_URL", &pg_url)],
    )?;

    eprintln!("=== Running Redis integration suite ===");
    run_cargo_with_env(
        &[
            "test",
            "--locked",
            "-p",
            "relega-redis",
            "--test",
            "redis_integration",
            "--",
            "--ignored",
            "--nocapture",
        ],
        &[
            ("RELEGA_REDIS_URL", &redis_url),
            ("RELEGA_REDIS_BACKEND_LABEL", "redis"),
        ],
    )?;

    eprintln!("=== Running Valkey compatibility suite (separate run) ===");
    run_cargo_with_env(
        &[
            "test",
            "--locked",
            "-p",
            "relega-redis",
            "--test",
            "redis_integration",
            "--",
            "--ignored",
            "--nocapture",
        ],
        &[
            ("RELEGA_REDIS_URL", &valkey_url),
            ("RELEGA_REDIS_BACKEND_LABEL", "valkey"),
        ],
    )?;

    eprintln!("=== Running generated CLI starters against live PostgreSQL & Redis ===");
    run_cli_starters_for_backends(root(), &pg_url, &redis_url)?;

    drop(owned);
    Ok(())
}

fn ensure_postgres(
    existing_url: Option<String>,
    owned: &mut Vec<DockerContainer>,
) -> Result<String> {
    if let Some(url) = existing_url {
        return Ok(url);
    }
    let (c, port) = start_container(
        "postgres",
        "postgres:17-alpine",
        5432,
        &[
            "-e",
            "POSTGRES_USER=relega",
            "-e",
            "POSTGRES_PASSWORD=relega",
            "-e",
            "POSTGRES_DB=relega_test",
        ],
    )?;
    let id = c.id.clone();
    owned.push(c);
    wait_pg_ready(&id, Duration::from_secs(30))?;
    Ok(format!(
        "postgres://relega:relega@127.0.0.1:{port}/relega_test"
    ))
}

fn ensure_kv_service(
    existing_url: Option<String>,
    label: &str,
    image: &str,
    cli_bin: &str,
    owned: &mut Vec<DockerContainer>,
) -> Result<String> {
    if let Some(url) = existing_url {
        return Ok(url);
    }
    let (c, port) = start_container(label, image, 6379, &[])?;
    let id = c.id.clone();
    owned.push(c);
    wait_kv_ping_ready(&id, cli_bin, Duration::from_secs(15))?;
    Ok(format!("redis://127.0.0.1:{port}/"))
}

fn env_non_empty(key: &str) -> Option<String> {
    env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn prune_stale_containers() -> Result<()> {
    let filter = format!("label={BACKENDS_LABEL}");
    let out = Command::new("docker")
        .args(["ps", "-aq", "--filter", &filter])
        .output()
        .into_diagnostic()
        .wrap_err("failed to inspect stale backend Docker containers")?;
    if !out.status.success() {
        bail!("docker ps failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    let ids: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    eprintln!(
        "+ docker rm -f {} (pruning stale backend containers)",
        ids.join(" ")
    );
    let mut rm = Command::new("docker");
    rm.args(["rm", "-f"]);
    rm.args(&ids);
    let _ = rm.output();
    Ok(())
}

fn start_container(
    label: &str,
    image: &str,
    container_port: u16,
    extra_args: &[&str],
) -> Result<(DockerContainer, u16)> {
    let mapping = format!("127.0.0.1::{container_port}");
    let mut cmd = Command::new("docker");
    cmd.args([
        "run",
        "-d",
        "--rm",
        "--label",
        BACKENDS_LABEL,
        "-p",
        &mapping,
    ]);
    cmd.args(extra_args);
    cmd.arg(image);
    eprintln!("+ docker run -d --rm --label {BACKENDS_LABEL} -p {mapping} {image}");
    let output = cmd
        .output()
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to launch Docker container for {label}"))?;
    if !output.status.success() {
        bail!(
            "docker run {image} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let id = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if id.is_empty() {
        bail!("docker run {image} returned empty container id");
    }
    let container = DockerContainer {
        id,
        label: label.to_owned(),
    };
    let host_port = query_mapped_port(&container.id, container_port)?;
    Ok((container, host_port))
}

fn query_mapped_port(container_id: &str, container_port: u16) -> Result<u16> {
    let port_spec = format!("{container_port}/tcp");
    let out = Command::new("docker")
        .args(["port", container_id, &port_spec])
        .output()
        .into_diagnostic()
        .wrap_err("failed to query Docker mapped port")?;
    if !out.status.success() {
        bail!(
            "docker port {container_id} {port_spec} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let first_line = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| miette!("docker port returned no binding for {port_spec}"))?;
    let port_str = first_line
        .rsplit(':')
        .next()
        .ok_or_else(|| miette!("unexpected docker port output: {first_line:?}"))?;
    port_str
        .parse::<u16>()
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to parse host port from {first_line:?}"))
}

#[expect(
    clippy::disallowed_methods,
    reason = "synchronous xtask CLI polling loop waiting for Docker Postgres readiness"
)]
fn wait_pg_ready(container_id: &str, deadline_dur: Duration) -> Result<()> {
    let deadline = Instant::now() + deadline_dur;
    while Instant::now() < deadline {
        let out = Command::new("docker")
            .args([
                "exec",
                container_id,
                "pg_isready",
                "-U",
                "relega",
                "-d",
                "relega_test",
            ])
            .output()
            .into_diagnostic()?;
        if out.status.success() {
            // Brief settle pause after initial pg_isready during Postgres initdb restart.
            sleep(Duration::from_millis(400));
            let second = Command::new("docker")
                .args([
                    "exec",
                    container_id,
                    "psql",
                    "-U",
                    "relega",
                    "-d",
                    "relega_test",
                    "-c",
                    "SELECT 1",
                ])
                .output()
                .into_diagnostic()?;
            if second.status.success() {
                return Ok(());
            }
        }
        sleep(Duration::from_millis(200));
    }
    bail!("PostgreSQL container {container_id} did not become ready in {deadline_dur:?}");
}

#[expect(
    clippy::disallowed_methods,
    reason = "synchronous xtask CLI polling loop waiting for Docker Redis/Valkey PING readiness"
)]
fn wait_kv_ping_ready(container_id: &str, cli_bin: &str, deadline_dur: Duration) -> Result<()> {
    let deadline = Instant::now() + deadline_dur;
    while Instant::now() < deadline {
        let out = Command::new("docker")
            .args(["exec", container_id, cli_bin, "ping"])
            .output()
            .into_diagnostic()?;
        if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "PONG" {
            return Ok(());
        }
        sleep(Duration::from_millis(100));
    }
    bail!("{cli_bin} PING on container {container_id} did not succeed in {deadline_dur:?}");
}

fn run_cargo_with_env(args: &[&str], envs: &[(&str, &str)]) -> Result<()> {
    let line = args.join(" ");
    eprintln!("+ cargo {line}");
    let mut cmd = command();
    cmd.args(args);
    for &(k, v) in envs {
        cmd.env(k, v);
    }
    let status = cmd
        .status()
        .into_diagnostic()
        .wrap_err_with(|| format!("cannot start cargo ({line})"))?;
    if !status.success() {
        bail!("cargo {line} failed ({status})");
    }
    Ok(())
}
