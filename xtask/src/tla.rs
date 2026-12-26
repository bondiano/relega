//! TLA+ / TLC model-checking harness (`cargo relega tla`).
//!
//! Runs TLC over every formal specification in `specs/tla/` using either
//! `TLA2TOOLS_JAR` (with `java` on `PATH`) or a `tlc` binary on `PATH`.

use std::env;
use std::fs;
use std::path::Path;
use std::process::{self, Command};

use miette::{IntoDiagnostic, Result, WrapErr, miette};

const SPECS: &[(&str, &str)] = &[
    (
        "specs/tla/RelegaOwnershipHandoff.tla",
        "specs/tla/RelegaOwnershipHandoff.cfg",
    ),
    (
        "specs/tla/RelegaConsensus.tla",
        "specs/tla/RelegaConsensus.cfg",
    ),
    (
        "specs/tla/RelegaConsensus.tla",
        "specs/tla/RelegaConsensusMultiSlot.cfg",
    ),
    (
        "specs/tla/RelegaReconfigCompaction.tla",
        "specs/tla/RelegaReconfigCompaction.cfg",
    ),
    (
        "specs/tla/RelegaReconfigCompaction.tla",
        "specs/tla/RelegaReconfigCompaction3to5.cfg",
    ),
    (
        "specs/tla/RelegaReconfigCompaction.tla",
        "specs/tla/RelegaReconfigCompaction5to3.cfg",
    ),
];

pub(super) fn run(root: &Path) -> Result<()> {
    let jar = env::var_os("TLA2TOOLS_JAR");
    let meta_root = env::temp_dir().join(format!("relega-tlc-{}", process::id()));
    let _ = fs::remove_dir_all(&meta_root);
    fs::create_dir_all(&meta_root)
        .into_diagnostic()
        .wrap_err("failed to create temporary TLC metadata dir")?;

    let mut result = Ok(());
    for (idx, (spec, cfg)) in SPECS.iter().enumerate() {
        let spec_path = root.join(spec);
        let cfg_path = root.join(cfg);
        if !spec_path.exists() || !cfg_path.exists() {
            result = Err(miette!("missing TLA+ files: {spec} / {cfg}"));
            break;
        }
        let meta = meta_root.join(format!("run-{idx}"));
        let mut cmd = if let Some(ref jar_path) = jar {
            let mut c = Command::new("java");
            c.arg("-XX:+UseParallelGC")
                .arg("-cp")
                .arg(jar_path)
                .arg("tlc2.TLC");
            c
        } else {
            Command::new("tlc")
        };
        cmd.current_dir(root)
            .args(["-workers", "auto", "-deadlock", "-cleanup", "-metadir"])
            .arg(&meta)
            .arg("-config")
            .arg(&cfg_path)
            .arg(&spec_path);

        eprintln!("+ TLC {spec} ({cfg})");
        let status = match cmd.status() {
            Ok(s) => s,
            Err(err) => {
                result = Err(err).into_diagnostic().wrap_err(
                    "failed to invoke TLC (install `tlc` or set `TLA2TOOLS_JAR=/path/to/tla2tools.jar`)",
                );
                break;
            }
        };
        if !status.success() {
            result = Err(miette!("TLC failed for {spec} ({cfg}): {status}"));
            break;
        }
    }

    let _ = fs::remove_dir_all(&meta_root);
    result
}
