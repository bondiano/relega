//! Runs the standalone external consumer matrix outside the workspace boundary.
//!
//! Copies each consumer under `tests/standalone/` into a temporary directory outside
//! the repository (preventing `.cargo/config.toml` or workspace inheritance), rewrites
//! path dependencies to absolute paths into this checkout, runs `cargo test --offline`,
//! and verifies `cargo tree --edges normal` excludes forbidden dependencies and test mocks.

use std::collections::BTreeSet;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::Instant;

use miette::{IntoDiagnostic, Result, WrapErr, bail};

struct TempDir(PathBuf);

impl TempDir {
    fn create(prefix: &str) -> Result<Self> {
        let path = env::temp_dir().join(format!("{prefix}-{}", process::id()));
        if path.exists() {
            fs::remove_dir_all(&path)
                .into_diagnostic()
                .wrap_err_with(|| format!("failed to clear {}", path.display()))?;
        }
        fs::create_dir_all(&path)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to create {}", path.display()))?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ConsumerSpec {
    dir: &'static str,
    forbidden_normal_deps: &'static [&'static str],
}

const CONSUMERS: &[ConsumerSpec] = &[
    ConsumerSpec {
        dir: "echo",
        forbidden_normal_deps: &["relega-testing"],
    },
    ConsumerSpec {
        dir: "client",
        forbidden_normal_deps: &[
            "relega",
            "relega-core",
            "relega-testing",
            "relega-tokio",
            "relega-telegram-reqwest",
            "reqwest",
            "tokio",
        ],
    },
    ConsumerSpec {
        dir: "minimal-bot",
        forbidden_normal_deps: &[
            "relega-testing",
            "relega-telegram-http",
            "relega-telegram-reqwest",
            "relega-telegram-ureq",
            "relega-tokio",
            "relega-axum",
            "reqwest",
            "ureq",
            "tokio",
            "axum",
            "rusqlite",
        ],
    },
    ConsumerSpec {
        dir: "adapters-bot",
        forbidden_normal_deps: &["relega-testing", "relega-telegram-reqwest", "reqwest"],
    },
    ConsumerSpec {
        dir: "mixed-consumer",
        forbidden_normal_deps: &["relega-testing"],
    },
];

pub(super) fn run(repo_root: &Path) -> Result<()> {
    for spec in CONSUMERS {
        run_one(repo_root, spec)?;
    }
    run_cli_starter_matrix(repo_root, &["memory", "sqlite", "postgres", "redis"], &[])?;
    Ok(())
}

/// Run generated CLI starters for external PostgreSQL and Redis backends against live services.
pub(super) fn run_cli_starters_for_backends(
    repo_root: &Path,
    pg_url: &str,
    redis_url: &str,
) -> Result<()> {
    run_cli_starter_matrix(repo_root, &["postgres"], &[("DATABASE_URL", pg_url)])?;
    run_cli_starter_matrix(repo_root, &["redis"], &[("REDIS_URL", redis_url)])?;
    Ok(())
}

const DISCORD_FORBIDDEN_TELEGRAM_DEPS: &[&str] = &[
    "relega-telegram-types",
    "relega-telegram-client",
    "relega-telegram-http",
    "relega-telegram-reqwest",
    "relega-telegram-ureq",
    "relega-telegram-webapp",
];

fn run_cli_starter_matrix(
    repo_root: &Path,
    storages: &[&str],
    extra_env: &[(&str, &str)],
) -> Result<()> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let target_dir = repo_root.join("target/standalone-consumer");
    let cli_bin = build_relega_cli(&cargo, repo_root)?;

    for template in ["telegram", "discord", "omni", "agent"] {
        for storage in storages {
            run_one_cli_starter(
                &cargo,
                &cli_bin,
                repo_root,
                &target_dir,
                template,
                storage,
                extra_env,
            )?;
        }
    }
    Ok(())
}

fn build_relega_cli(cargo: &OsStr, repo_root: &Path) -> Result<PathBuf> {
    let cli_status = Command::new(cargo)
        .args(["build", "--locked", "-p", "relega-cli", "--bin", "relega"])
        .current_dir(repo_root)
        .status()
        .into_diagnostic()
        .wrap_err("failed to build relega CLI binary")?;
    if !cli_status.success() {
        bail!("building relega CLI binary failed ({cli_status})");
    }
    let cli_target =
        env::var_os("CARGO_TARGET_DIR").map_or_else(|| repo_root.join("target"), PathBuf::from);
    let cli_bin = cli_target.join("debug").join(if cfg!(windows) {
        "relega.exe"
    } else {
        "relega"
    });
    if !cli_bin.exists() {
        bail!("relega CLI binary missing at {}", cli_bin.display());
    }
    Ok(cli_bin)
}

fn run_one_cli_starter(
    cargo: &OsStr,
    cli_bin: &Path,
    repo_root: &Path,
    target_dir: &Path,
    template: &str,
    storage: &str,
    extra_env: &[(&str, &str)],
) -> Result<()> {
    let lock_src = repo_root.join("Cargo.lock");
    let source_needle = r#"git = "https://github.com/bondiano/relega.git""#;
    let project = format!("starter-{template}-{storage}");
    let temp = TempDir::create(&format!("relega-cli-{project}"))?;
    let gen_status = Command::new(cli_bin)
        .current_dir(temp.path())
        .args([
            "new",
            &project,
            "--template",
            template,
            "--storage",
            storage,
        ])
        .status()
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to run `relega new` for `{project}`"))?;
    if !gen_status.success() {
        bail!("`relega new` failed for `{project}` ({gen_status})");
    }

    let project_dir = temp.path().join(&project);
    let manifest_path = project_dir.join("Cargo.toml");
    let raw_manifest = fs::read_to_string(&manifest_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read `{project}` Cargo.toml"))?;
    if !raw_manifest.contains(source_needle) {
        bail!(
            "expected git source `{source_needle}` in generated `{project}` Cargo.toml:\n{raw_manifest}"
        );
    }

    // Rewrite ONLY dependency sources to local checkout paths without altering `features`.
    let rewritten = rewrite_starter_manifest(&raw_manifest, repo_root, source_needle);
    fs::write(&manifest_path, rewritten)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to rewrite `{project}` Cargo.toml"))?;
    if lock_src.exists() {
        fs::copy(&lock_src, project_dir.join("Cargo.lock"))
            .into_diagnostic()
            .wrap_err("failed to copy Cargo.lock for offline starter build")?;
    }

    let start = Instant::now();
    eprintln!(
        "+ cargo test --offline (CLI starter `{project}` at {})",
        project_dir.display()
    );
    let mut test_cmd = Command::new(cargo);
    test_cmd
        .args(["test", "--offline", "--", "--nocapture"])
        .current_dir(&project_dir)
        .env_remove("CARGO_PKG_NAME")
        .env("CARGO_TARGET_DIR", target_dir);
    for (k, v) in extra_env {
        test_cmd.env(k, v);
    }
    let output = test_cmd
        .output()
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to invoke cargo test for `{project}`"))?;
    if !output.status.success() {
        bail!(
            "CLI starter `{project}` test failed ({}):\n{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout.contains("running 0 tests") {
        bail!("CLI starter `{project}` executed 0 tests; expected behavioral test coverage");
    }

    if template == "discord" {
        let full_tree = run_cargo_tree(cargo, &project_dir, target_dir, None)?;
        let resolved_names: BTreeSet<&str> = full_tree
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .collect();
        for forbidden in DISCORD_FORBIDDEN_TELEGRAM_DEPS {
            if resolved_names.contains(forbidden) {
                bail!(
                    "forbidden Telegram dependency `{forbidden}` leaked into Discord starter `{project}`:\n{full_tree}"
                );
            }
        }
    }

    println!(
        "CLI starter `{project}` OK ({:.2}s)",
        start.elapsed().as_secs_f64()
    );
    Ok(())
}

fn toml_path_literal(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn rewrite_starter_manifest(raw: &str, repo_root: &Path, source_needle: &str) -> String {
    let local_crates = [
        ("relega-storage", repo_root.join("crates/storage")),
        ("relega-sqlite", repo_root.join("crates/sqlite")),
        ("relega-postgres", repo_root.join("crates/postgres")),
        ("relega-redis", repo_root.join("crates/redis")),
    ];
    let mut out = raw.to_owned();
    for (crate_name, path) in local_crates {
        let path_str = toml_path_literal(&path);
        out = out.replace(
            &format!("{crate_name} = {{ {source_needle}"),
            &format!(r#"{crate_name} = {{ path = "{path_str}""#),
        );
    }
    let root_str = toml_path_literal(repo_root);
    out.replace(source_needle, &format!(r#"path = "{root_str}""#))
}

fn run_one(repo_root: &Path, spec: &ConsumerSpec) -> Result<()> {
    let source = repo_root.join("tests/standalone").join(spec.dir);
    if !source.exists() {
        bail!("standalone consumer missing at {}", source.display());
    }

    let temp = TempDir::create(&format!("relega-standalone-{}", spec.dir))?;
    copy_dir(&source, temp.path())?;

    let manifest_path = temp.path().join("Cargo.toml");
    let raw_manifest = fs::read_to_string(&manifest_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read standalone {}/Cargo.toml", spec.dir))?;
    let root_str = repo_root.to_string_lossy();
    let crates_path = repo_root.join("crates");
    let crates_str = crates_path.to_string_lossy();
    let rewritten = raw_manifest
        .replace(
            r#"path = "../../../crates/"#,
            &format!(r#"path = "{crates_str}/"#),
        )
        .replace(r#"path = "../../..""#, &format!(r#"path = "{root_str}""#));
    fs::write(&manifest_path, rewritten)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to rewrite standalone {}/Cargo.toml", spec.dir))?;

    let lock_src = repo_root.join("Cargo.lock");
    if lock_src.exists() {
        fs::copy(&lock_src, temp.path().join("Cargo.lock"))
            .into_diagnostic()
            .wrap_err("failed to copy Cargo.lock for offline consumer build")?;
    }

    let target_dir = repo_root.join("target/standalone-consumer");
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());

    let start = Instant::now();
    eprintln!(
        "+ cargo test --offline (standalone consumer `{}` at {})",
        spec.dir,
        temp.path().display()
    );
    let status = Command::new(&cargo)
        .args(["test", "--offline"])
        .current_dir(temp.path())
        .env_remove("CARGO_PKG_NAME")
        .env("CARGO_TARGET_DIR", &target_dir)
        .status()
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to invoke cargo test for standalone `{}`", spec.dir))?;
    if !status.success() {
        bail!("standalone consumer `{}` test failed ({status})", spec.dir);
    }

    let direct_tree = run_cargo_tree(&cargo, temp.path(), &target_dir, Some("1"))?;
    let direct_deps = direct_tree.lines().count().saturating_sub(1);

    let full_tree = run_cargo_tree(&cargo, temp.path(), &target_dir, None)?;
    let resolved_names: BTreeSet<&str> = full_tree
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    for forbidden in spec.forbidden_normal_deps {
        if resolved_names.contains(forbidden) {
            bail!(
                "forbidden normal dependency `{forbidden}` leaked into standalone consumer `{}`:\n{full_tree}",
                spec.dir
            );
        }
    }

    println!(
        "standalone consumer `{}` OK ({direct_deps} direct normal deps, {:.2}s)",
        spec.dir,
        start.elapsed().as_secs_f64()
    );
    Ok(())
}

fn run_cargo_tree(
    cargo: &OsStr,
    cwd: &Path,
    target_dir: &Path,
    depth: Option<&str>,
) -> Result<String> {
    let mut cmd = Command::new(cargo);
    cmd.args(["tree", "--offline", "--edges", "normal", "--prefix", "none"]);
    if let Some(d) = depth {
        cmd.args(["--depth", d]);
    }
    let output = cmd
        .current_dir(cwd)
        .env_remove("CARGO_PKG_NAME")
        .env("CARGO_TARGET_DIR", target_dir)
        .output()
        .into_diagnostic()
        .wrap_err("failed to inspect standalone dependency tree")?;
    if !output.status.success() {
        bail!(
            "standalone cargo tree failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    for entry in fs::read_dir(src)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", src.display()))?
    {
        let entry = entry.into_diagnostic()?;
        let from = entry.path();
        let name = entry.file_name();
        if name == "target" || name == "Cargo.lock" {
            continue;
        }
        let to = dst.join(name);
        if entry.file_type().into_diagnostic()?.is_dir() {
            fs::create_dir_all(&to).into_diagnostic()?;
            copy_dir(&from, &to)?;
        } else {
            fs::copy(&from, &to).into_diagnostic()?;
        }
    }
    Ok(())
}
