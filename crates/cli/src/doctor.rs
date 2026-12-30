//! Environment and workspace diagnostics for `relega doctor`.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

const MIN_RUST_MINOR: u32 = 94;

/// Severity outcome for a single `relega doctor` check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    /// Requirement satisfied.
    Ok,
    /// Optional capability missing or non-fatal configuration notice.
    Warn,
    /// Required toolchain or manifest requirement failed.
    Fail,
}

/// One diagnostic check result emitted by [`run_doctor`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorCheck {
    /// Short identifier for this check.
    pub name: String,
    /// Outcome severity.
    pub status: CheckStatus,
    /// Human-readable explanation.
    pub detail: String,
}

/// Complete report produced by [`run_doctor`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorReport {
    /// Inspected project directory.
    pub target_dir: String,
    /// Ordered list of diagnostic checks.
    pub checks: Vec<DoctorCheck>,
}

impl DoctorReport {
    /// Return `true` if any check failed with [`CheckStatus::Fail`].
    #[must_use]
    pub fn has_failures(&self) -> bool {
        self.checks.iter().any(|c| c.status == CheckStatus::Fail)
    }
}

/// Run environment and Cargo project checks for `target_dir`.
#[must_use]
pub fn run_doctor(target_dir: &Path) -> DoctorReport {
    let mut checks = vec![
        check_rustc(),
        check_binary("cargo", &["--version"], true),
        check_binary("docker", &["--version"], false),
        check_binary("redis-server", &["--version"], false),
        check_binary("psql", &["--version"], false),
        check_binary("sqlite3", &["--version"], false),
    ];
    checks.extend(check_project_manifest(target_dir));
    DoctorReport {
        target_dir: target_dir.display().to_string(),
        checks,
    }
}

fn check_rustc() -> DoctorCheck {
    match Command::new("rustc").arg("--version").output() {
        Ok(out) if out.status.success() => {
            let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if let Some((major, minor)) = parse_rustc_major_minor(&line) {
                if major > 1 || (major == 1 && minor >= MIN_RUST_MINOR) {
                    DoctorCheck {
                        name: String::from("rustc"),
                        status: CheckStatus::Ok,
                        detail: format!("{line} (satisfies MSRV 1.{MIN_RUST_MINOR})"),
                    }
                } else {
                    DoctorCheck {
                        name: String::from("rustc"),
                        status: CheckStatus::Fail,
                        detail: format!(
                            "{line} is older than Relega MSRV 1.{MIN_RUST_MINOR}; run `rustup update`"
                        ),
                    }
                }
            } else {
                DoctorCheck {
                    name: String::from("rustc"),
                    status: CheckStatus::Warn,
                    detail: format!("{line} (could not parse version number)"),
                }
            }
        }
        Ok(out) => DoctorCheck {
            name: String::from("rustc"),
            status: CheckStatus::Fail,
            detail: format!(
                "rustc failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        },
        Err(_) => DoctorCheck {
            name: String::from("rustc"),
            status: CheckStatus::Fail,
            detail: String::from("rustc not found in PATH"),
        },
    }
}

fn check_binary(bin: &str, args: &[&str], required: bool) -> DoctorCheck {
    match Command::new(bin).args(args).output() {
        Ok(out) if out.status.success() => {
            let line = String::from_utf8_lossy(&out.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_owned();
            DoctorCheck {
                name: bin.to_owned(),
                status: CheckStatus::Ok,
                detail: line,
            }
        }
        _ => DoctorCheck {
            name: bin.to_owned(),
            status: if required {
                CheckStatus::Fail
            } else {
                CheckStatus::Warn
            },
            detail: format!("{bin} not installed (optional unless using local {bin} workflows)"),
        },
    }
}

fn check_project_manifest(target_dir: &Path) -> Vec<DoctorCheck> {
    let manifest_path = target_dir.join("Cargo.toml");
    let Ok(text) = fs::read_to_string(&manifest_path) else {
        return vec![DoctorCheck {
            name: String::from("Cargo.toml"),
            status: CheckStatus::Warn,
            detail: String::from("no Cargo.toml in target directory"),
        }];
    };

    let mut out = vec![DoctorCheck {
        name: String::from("Cargo.toml"),
        status: CheckStatus::Ok,
        detail: format!("found {}", manifest_path.display()),
    }];

    if text.contains("relega") {
        let has_default_false = text.contains("default-features = false");
        let has_transport = text.contains("reqwest")
            || text.contains("ureq")
            || text.contains("discord-gateway")
            || text.contains("omni-runners")
            || text.contains("agent");
        if has_default_false && !has_transport {
            out.push(DoctorCheck {
                name: String::from("relega-features"),
                status: CheckStatus::Warn,
                detail: String::from(
                    "`relega` sets `default-features = false` without an enabled transport or agent feature; this builds core-only mode",
                ),
            });
        } else {
            out.push(DoctorCheck {
                name: String::from("relega-features"),
                status: CheckStatus::Ok,
                detail: String::from("Relega dependency configuration looks consistent"),
            });
        }
    }
    out
}

/// Parse `(major, minor)` from `rustc --version` output (`"rustc 1.94.0 (...)"`).
#[must_use]
pub fn parse_rustc_major_minor(version_line: &str) -> Option<(u32, u32)> {
    let tok = version_line.split_whitespace().nth(1)?;
    let mut parts = tok.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    Some((major, minor))
}
