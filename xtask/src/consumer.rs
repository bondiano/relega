//! Runs the standalone external Echo consumer outside the workspace boundary.
//!
//! Copies `tests/standalone/echo` into a temporary directory outside the repository
//! (preventing `.cargo/config.toml` or workspace inheritance), rewrites path
//! dependencies to absolute paths into this checkout, runs `cargo test --offline`,
//! and verifies clean compilation and live local-HTTP polling with SIGINT shutdown.

use std::env;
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

pub(super) fn run(repo_root: &Path) -> Result<()> {
    let source = repo_root.join("tests/standalone/echo");
    if !source.exists() {
        bail!("standalone consumer missing at {}", source.display());
    }

    let temp = TempDir::create("relega-standalone-echo")?;
    copy_dir(&source, temp.path())?;

    let manifest_path = temp.path().join("Cargo.toml");
    let raw_manifest = fs::read_to_string(&manifest_path)
        .into_diagnostic()
        .wrap_err("failed to read standalone Cargo.toml")?;
    let root_str = repo_root.to_string_lossy();
    let testing_path = repo_root.join("crates/testing");
    let testing_str = testing_path.to_string_lossy();
    let rewritten = raw_manifest
        .replace(
            r#"path = "../../../crates/testing""#,
            &format!(r#"path = "{testing_str}""#),
        )
        .replace(r#"path = "../../..""#, &format!(r#"path = "{root_str}""#));
    fs::write(&manifest_path, rewritten)
        .into_diagnostic()
        .wrap_err("failed to rewrite standalone Cargo.toml")?;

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
        "+ cargo test --offline (standalone consumer at {})",
        temp.path().display()
    );
    let status = Command::new(&cargo)
        .args(["test", "--offline"])
        .current_dir(temp.path())
        .env_remove("CARGO_PKG_NAME")
        .env("CARGO_TARGET_DIR", &target_dir)
        .status()
        .into_diagnostic()
        .wrap_err("failed to invoke cargo test for standalone consumer")?;
    if !status.success() {
        bail!("standalone consumer test failed ({status})");
    }

    let tree_output = Command::new(&cargo)
        .args([
            "tree",
            "--offline",
            "--edges",
            "normal",
            "--depth",
            "1",
            "--prefix",
            "none",
        ])
        .current_dir(temp.path())
        .env_remove("CARGO_PKG_NAME")
        .env("CARGO_TARGET_DIR", &target_dir)
        .output()
        .into_diagnostic()
        .wrap_err("failed to inspect standalone dependency tree")?;
    if !tree_output.status.success() {
        bail!(
            "standalone cargo tree failed:\n{}",
            String::from_utf8_lossy(&tree_output.stderr)
        );
    }
    let tree = String::from_utf8_lossy(&tree_output.stdout);
    let direct_deps = tree.lines().count().saturating_sub(1);
    if tree.contains("relega-testing") {
        bail!("relega-testing leaked into normal dependencies of standalone consumer:\n{tree}");
    }

    println!(
        "standalone consumer OK ({direct_deps} direct normal deps, {:.2}s)",
        start.elapsed().as_secs_f64()
    );
    Ok(())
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
