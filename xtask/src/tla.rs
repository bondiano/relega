//! TLA+ / TLC model-checking and NDJSON `TraceSpec` refinement harness (`cargo relega tla`).
//!
//! Automatically resolves TLC in order:
//! 1. `TLA2TOOLS_JAR` env var (with `java` on `PATH`),
//! 2. Cached JAR keyed and verified by SHA-256 under `$XDG_CACHE_HOME/relega/`
//!    or `$HOME/.cache/relega/`,
//! 3. `tlc` binary on `PATH`,
//! 4. Automatic pinned download + SHA-256 verification of `tla2tools-v1.8.0.jar`.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

use miette::{IntoDiagnostic, Result, WrapErr, bail, miette};
use serde_json::Value;
use sha2::{Digest, Sha256};

const TLA_JAR_VERSION: &str = "v1.8.0";
const TLA_JAR_URL: &str =
    "https://github.com/tlaplus/tlaplus/releases/download/v1.8.0/tla2tools.jar";
const TLA_JAR_SHA256: &str = "31fe0a81bb10c68f42b1a3fbfb9b3134122e866bfe6191869291b4d41a55191c";

struct SpecRun {
    spec: &'static str,
    cfg: &'static str,
    check_deadlock: bool,
}

const SPECS_PR: &[SpecRun] = &[
    SpecRun {
        spec: "specs/tla/RelegaOwnershipHandoff.tla",
        cfg: "specs/tla/RelegaOwnershipHandoff.cfg",
        check_deadlock: false,
    },
    SpecRun {
        spec: "specs/tla/RelegaConsensus.tla",
        cfg: "specs/tla/RelegaConsensusLiveness.cfg",
        // Strictly check deadlock-freedom AND temporal WF_vars liveness!
        check_deadlock: true,
    },
    SpecRun {
        spec: "specs/tla/RelegaConsensus.tla",
        cfg: "specs/tla/RelegaConsensus.cfg",
        check_deadlock: false,
    },
    SpecRun {
        spec: "specs/tla/RelegaConsensus.tla",
        cfg: "specs/tla/RelegaConsensusMultiSlot.cfg",
        check_deadlock: false,
    },
    SpecRun {
        spec: "specs/tla/RelegaConsensus.tla",
        cfg: "specs/tla/RelegaConsensusLease.cfg",
        check_deadlock: false,
    },
    SpecRun {
        spec: "specs/tla/RelegaReconfigCompaction.tla",
        cfg: "specs/tla/RelegaReconfigCompaction.cfg",
        check_deadlock: false,
    },
    SpecRun {
        spec: "specs/tla/RelegaReconfigCompaction.tla",
        cfg: "specs/tla/RelegaReconfigCompaction3to5Fast.cfg",
        check_deadlock: false,
    },
    SpecRun {
        spec: "specs/tla/RelegaReconfigCompaction.tla",
        cfg: "specs/tla/RelegaReconfigCompaction5to3Fast.cfg",
        check_deadlock: false,
    },
];

const SPECS_DEEP_EXTRA: &[SpecRun] = &[
    SpecRun {
        spec: "specs/tla/RelegaConsensus.tla",
        cfg: "specs/tla/RelegaConsensusMultiSlotDeep.cfg",
        check_deadlock: false,
    },
    SpecRun {
        spec: "specs/tla/RelegaConsensus.tla",
        cfg: "specs/tla/RelegaConsensusLeaseDeep.cfg",
        check_deadlock: false,
    },
    SpecRun {
        spec: "specs/tla/RelegaReconfigCompaction.tla",
        cfg: "specs/tla/RelegaReconfigCompactionDeep.cfg",
        check_deadlock: false,
    },
    SpecRun {
        spec: "specs/tla/RelegaReconfigCompaction.tla",
        cfg: "specs/tla/RelegaReconfigCompaction3to5.cfg",
        check_deadlock: false,
    },
    SpecRun {
        spec: "specs/tla/RelegaReconfigCompaction.tla",
        cfg: "specs/tla/RelegaReconfigCompaction5to3.cfg",
        check_deadlock: false,
    },
];

enum TlcBackend {
    Jar(PathBuf),
    Binary,
}

pub(super) fn run(root: &Path, trace: bool, deep: bool) -> Result<()> {
    let backend = resolve_tlc_backend()?;
    let meta_root = env::temp_dir().join(format!("relega-tlc-{}", process::id()));
    let _ = fs::remove_dir_all(&meta_root);
    fs::create_dir_all(&meta_root)
        .into_diagnostic()
        .wrap_err("failed to create temporary TLC metadata dir")?;

    let mut result = Ok(());
    if !trace || deep {
        let mut specs: Vec<&SpecRun> = SPECS_PR.iter().collect();
        if deep {
            specs.extend(SPECS_DEEP_EXTRA.iter());
        }
        for (idx, run_spec) in specs.iter().enumerate() {
            let spec_path = root.join(run_spec.spec);
            let cfg_path = root.join(run_spec.cfg);
            if !spec_path.exists() || !cfg_path.exists() {
                result = Err(miette!(
                    "missing TLA+ files: {} / {}",
                    run_spec.spec,
                    run_spec.cfg
                ));
                break;
            }
            let meta = meta_root.join(format!("run-{idx}"));
            if let Err(err) = invoke_tlc(
                &backend,
                root,
                &spec_path,
                &cfg_path,
                &meta,
                run_spec.check_deadlock,
                None,
            ) {
                result = Err(err);
                break;
            }
        }
    }

    if result.is_ok() && trace {
        result = run_trace_refinement(&backend, root, &meta_root);
    }

    let _ = fs::remove_dir_all(&meta_root);
    result
}

fn run_trace_refinement(backend: &TlcBackend, root: &Path, meta_root: &Path) -> Result<()> {
    let trace_dir = meta_root.join("traces");
    fs::create_dir_all(&trace_dir)
        .into_diagnostic()
        .wrap_err("failed to create trace dir")?;

    eprintln!("+ Exporting real Rust execution NDJSON traces (`relega-cluster::tla_trace_export`)");
    let cargo_bin = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo_bin)
        .current_dir(root)
        .env("RELEGA_TLA_TRACE_DIR", &trace_dir)
        .args([
            "test",
            "--locked",
            "-p",
            "relega-cluster",
            "--test",
            "tla_trace_export",
            "--",
            "--nocapture",
        ])
        .status()
        .into_diagnostic()
        .wrap_err("failed to invoke cargo test tla_trace_export")?;
    if !status.success() {
        bail!("tla_trace_export failed: {status}");
    }

    // Copy base specs & trace specs into an isolated temp directory alongside generated TraceData modules.
    let tla_work = meta_root.join("tla-trace-work");
    fs::create_dir_all(&tla_work)
        .into_diagnostic()
        .wrap_err("create tla trace workdir")?;
    for file in [
        "RelegaConsensus.tla",
        "RelegaConsensusTrace.tla",
        "RelegaConsensusTrace.cfg",
        "RelegaOwnershipHandoff.tla",
        "RelegaOwnershipTrace.tla",
        "RelegaOwnershipTrace.cfg",
    ] {
        fs::copy(root.join("specs/tla").join(file), tla_work.join(file))
            .into_diagnostic()
            .wrap_err_with(|| format!("copy {file}"))?;
    }

    let consensus_ndjson = fs::read_to_string(trace_dir.join("consensus_trace.ndjson"))
        .into_diagnostic()
        .wrap_err("read consensus_trace.ndjson")?;
    let consensus_tla = render_consensus_trace_module(&consensus_ndjson)?;
    fs::write(tla_work.join("RelegaConsensusTraceData.tla"), consensus_tla)
        .into_diagnostic()
        .wrap_err("write RelegaConsensusTraceData.tla")?;

    let ownership_ndjson = fs::read_to_string(trace_dir.join("ownership_trace.ndjson"))
        .into_diagnostic()
        .wrap_err("read ownership_trace.ndjson")?;
    let ownership_tla = render_ownership_trace_module(&ownership_ndjson)?;
    fs::write(tla_work.join("RelegaOwnershipTraceData.tla"), ownership_tla)
        .into_diagnostic()
        .wrap_err("write RelegaOwnershipTraceData.tla")?;

    invoke_tlc(
        backend,
        &tla_work,
        &tla_work.join("RelegaConsensusTrace.tla"),
        &tla_work.join("RelegaConsensusTrace.cfg"),
        &meta_root.join("trace-consensus"),
        true,
        Some("RelegaConsensusTrace (NDJSON refinement)"),
    )?;
    invoke_tlc(
        backend,
        &tla_work,
        &tla_work.join("RelegaOwnershipTrace.tla"),
        &tla_work.join("RelegaOwnershipTrace.cfg"),
        &meta_root.join("trace-ownership"),
        true,
        Some("RelegaOwnershipTrace (NDJSON refinement)"),
    )?;
    Ok(())
}

fn format_tla_str_seq(arr: &Value) -> String {
    let items: Vec<String> = arr
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| format!("\"{}\"", x.as_str().unwrap_or("")))
                .collect()
        })
        .unwrap_or_default();
    format!("<<{}>>", items.join(", "))
}

fn format_tla_u64_seq(arr: &Value) -> String {
    let items: Vec<String> = arr
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| x.as_u64().unwrap_or(0).to_string())
                .collect()
        })
        .unwrap_or_default();
    format!("<<{}>>", items.join(", "))
}

fn format_tla_u64_triple(arr: &[Value]) -> String {
    format!(
        "<<{}, {}, {}>>",
        arr[0].as_u64().unwrap_or(0),
        arr[1].as_u64().unwrap_or(0),
        arr[2].as_u64().unwrap_or(0)
    )
}

fn format_consensus_trace_record(v: &Value) -> Result<String> {
    let action = v["action"]
        .as_str()
        .ok_or_else(|| miette!("missing action"))?;
    let node = v["node"].as_u64().ok_or_else(|| miette!("missing node"))?;
    let target = v["target"].as_u64().unwrap_or(0);
    let slot = v["slot"].as_u64().ok_or_else(|| miette!("missing slot"))?;
    let bc = v["ballot_c"]
        .as_u64()
        .ok_or_else(|| miette!("missing ballot_c"))?;
    let bn = v["ballot_n"]
        .as_u64()
        .ok_or_else(|| miette!("missing ballot_n"))?;
    let val = v["val"].as_str().ok_or_else(|| miette!("missing val"))?;
    let logs = v["logs"]
        .as_array()
        .ok_or_else(|| miette!("missing logs"))?;
    let proms_c = v["promised_c"]
        .as_array()
        .ok_or_else(|| miette!("missing promised_c"))?;
    let proms_n = v["promised_n"]
        .as_array()
        .ok_or_else(|| miette!("missing promised_n"))?;
    let acc_c = v["accepted_c"]
        .as_array()
        .ok_or_else(|| miette!("missing accepted_c"))?;
    let steady_c = v["steady_c"]
        .as_array()
        .ok_or_else(|| miette!("missing steady_c"))?;
    let steady_n = v["steady_n"]
        .as_array()
        .ok_or_else(|| miette!("missing steady_n"))?;
    let last_steady = v["last_steady"]
        .as_array()
        .ok_or_else(|| miette!("missing last_steady"))?;
    if logs.len() != 3
        || proms_c.len() != 3
        || proms_n.len() != 3
        || acc_c.len() != 3
        || steady_c.len() != 3
        || steady_n.len() != 3
        || last_steady.len() != 3
    {
        bail!("consensus trace state arrays must have 3 voter entries");
    }
    let logs_tla = format!(
        "<<{}, {}, {}>>",
        format_tla_str_seq(&logs[0]),
        format_tla_str_seq(&logs[1]),
        format_tla_str_seq(&logs[2])
    );
    let acc_tla = format!(
        "<<{}, {}, {}>>",
        format_tla_u64_seq(&acc_c[0]),
        format_tla_u64_seq(&acc_c[1]),
        format_tla_u64_seq(&acc_c[2])
    );
    let mut rec = String::new();
    let _ = write!(
        rec,
        "  [action |-> \"{action}\", node |-> {node}, target |-> {target}, slot |-> {slot}, ballot_c |-> {bc}, ballot_n |-> {bn}, val |-> \"{val}\", logs |-> {logs_tla}, promised_c |-> {}, promised_n |-> {}, accepted_c |-> {acc_tla}, steady_c |-> {}, steady_n |-> {}, last_steady |-> {}]",
        format_tla_u64_triple(proms_c),
        format_tla_u64_triple(proms_n),
        format_tla_u64_triple(steady_c),
        format_tla_u64_triple(steady_n),
        format_tla_u64_triple(last_steady),
    );
    Ok(rec)
}

fn render_consensus_trace_module(ndjson: &str) -> Result<String> {
    let mut records = Vec::new();
    for line in ndjson.lines().filter(|l| !l.trim().is_empty()) {
        let v: Value = serde_json::from_str(line)
            .into_diagnostic()
            .wrap_err("invalid consensus trace JSON line")?;
        records.push(format_consensus_trace_record(&v)?);
    }
    if records.is_empty() {
        bail!("consensus_trace.ndjson is empty");
    }
    Ok(format!(
        "----------------------- MODULE RelegaConsensusTraceData -----------------------\nEXTENDS Integers, Sequences\n\nTrace == <<\n{}\n>>\n=============================================================================\n",
        records.join(",\n")
    ))
}

fn render_ownership_trace_module(ndjson: &str) -> Result<String> {
    let mut records = Vec::new();
    for line in ndjson.lines().filter(|l| !l.trim().is_empty()) {
        let v: Value = serde_json::from_str(line)
            .into_diagnostic()
            .wrap_err("invalid ownership trace JSON line")?;
        let action = v["action"]
            .as_str()
            .ok_or_else(|| miette!("missing action"))?;
        let worker = v["worker"]
            .as_str()
            .ok_or_else(|| miette!("missing worker"))?;
        let seq = v["seq"].as_u64().ok_or_else(|| miette!("missing seq"))?;
        let idemp = if v["idemp"].as_bool().unwrap_or(false) {
            "TRUE"
        } else {
            "FALSE"
        };
        let owner_w = v["owner_w"]
            .as_str()
            .ok_or_else(|| miette!("missing owner_w"))?;
        let owner_epoch = v["owner_epoch"].as_u64().unwrap_or(0);
        let done = v["done"].as_u64().unwrap_or(0);
        let exhausted = if v["exhausted"].as_bool().unwrap_or(false) {
            "TRUE"
        } else {
            "FALSE"
        };
        let dead_letters = v["dead_letters"].as_u64().unwrap_or(0);
        let outbox_len = v["outbox_len"].as_u64().unwrap_or(0);
        let mut rec = String::new();
        let _ = write!(
            rec,
            "  [action |-> \"{action}\", worker |-> \"{worker}\", seq |-> {seq}, idemp |-> {idemp}, owner_w |-> \"{owner_w}\", owner_epoch |-> {owner_epoch}, done |-> {done}, exhausted |-> {exhausted}, dead_letters |-> {dead_letters}, outbox_len |-> {outbox_len}]"
        );
        records.push(rec);
    }
    if records.is_empty() {
        bail!("ownership_trace.ndjson is empty");
    }
    Ok(format!(
        "----------------------- MODULE RelegaOwnershipTraceData -----------------------\nEXTENDS Integers, Sequences\n\nTrace == <<\n{}\n>>\n=============================================================================\n",
        records.join(",\n")
    ))
}

fn invoke_tlc(
    backend: &TlcBackend,
    workdir: &Path,
    spec_path: &Path,
    cfg_path: &Path,
    meta: &Path,
    check_deadlock: bool,
    label: Option<&str>,
) -> Result<()> {
    let mut cmd = match backend {
        TlcBackend::Jar(jar_path) => {
            let mut c = Command::new("java");
            c.arg("-XX:+UseParallelGC")
                .arg("-cp")
                .arg(jar_path)
                .arg("tlc2.TLC");
            c
        }
        TlcBackend::Binary => Command::new("tlc"),
    };
    cmd.current_dir(workdir).args(["-workers", "auto"]);
    if !check_deadlock {
        cmd.arg("-deadlock");
    }
    cmd.args(["-cleanup", "-metadir"])
        .arg(meta)
        .arg("-config")
        .arg(cfg_path)
        .arg(spec_path);

    let title = label.map_or_else(
        || format!("{} ({})", spec_path.display(), cfg_path.display()),
        str::to_owned,
    );
    eprintln!(
        "+ TLC {title}{}",
        if check_deadlock {
            " [strict deadlock+liveness]"
        } else {
            ""
        }
    );
    let status = cmd
        .status()
        .into_diagnostic()
        .wrap_err("failed to invoke TLC (install `java` + curl or set `TLA2TOOLS_JAR`)")?;
    if !status.success() {
        bail!("TLC failed for {title}: {status}");
    }
    Ok(())
}

fn resolve_tlc_backend() -> Result<TlcBackend> {
    if let Some(jar) = env::var_os("TLA2TOOLS_JAR") {
        let path = PathBuf::from(jar);
        if path.exists() {
            return Ok(TlcBackend::Jar(path));
        }
        bail!("TLA2TOOLS_JAR points to missing file: {}", path.display());
    }

    let cache_path = cached_tla_jar_path();
    if cache_path.exists() {
        verify_sha256(&cache_path, TLA_JAR_SHA256)?;
        return Ok(TlcBackend::Jar(cache_path));
    }

    if Command::new("tlc")
        .arg("-h")
        .output()
        .is_ok_and(|out| out.status.success())
    {
        return Ok(TlcBackend::Binary);
    }

    if let Some(parent) = cache_path.parent() {
        fs::create_dir_all(parent)
            .into_diagnostic()
            .wrap_err("create tla cache dir")?;
    }
    let tmp_path = cache_path.with_extension("jar.tmp");
    eprintln!(
        "+ Downloading pinned tla2tools.jar ({TLA_JAR_VERSION}) to {}",
        cache_path.display()
    );
    let status = Command::new("curl")
        .args(["-fsSL", "-o"])
        .arg(&tmp_path)
        .arg(TLA_JAR_URL)
        .status()
        .into_diagnostic()
        .wrap_err("failed to run curl to download tla2tools.jar")?;
    if !status.success() {
        let _ = fs::remove_file(&tmp_path);
        bail!("failed to download tla2tools.jar from {TLA_JAR_URL}: {status}");
    }
    if let Err(err) = verify_sha256(&tmp_path, TLA_JAR_SHA256) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    fs::rename(&tmp_path, &cache_path)
        .into_diagnostic()
        .wrap_err("atomically move verified tla2tools.jar into cache")?;
    Ok(TlcBackend::Jar(cache_path))
}

fn cached_tla_jar_path() -> PathBuf {
    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(env::temp_dir);
    // The v1.8.0 asset was replaced upstream without a version change.
    base.join("relega")
        .join(format!("tla2tools-{TLA_JAR_VERSION}-{TLA_JAR_SHA256}.jar"))
}

fn verify_sha256(path: &Path, expected_hex: &str) -> Result<()> {
    let bytes = fs::read(path)
        .into_diagnostic()
        .wrap_err_with(|| format!("read {} for SHA-256 verification", path.display()))?;
    let digest = Sha256::digest(&bytes);
    let mut actual = String::with_capacity(64);
    for b in digest {
        let _ = write!(actual, "{b:02x}");
    }
    if actual != expected_hex {
        bail!(
            "SHA-256 mismatch for {}: expected {expected_hex}, got {actual}",
            path.display()
        );
    }
    Ok(())
}
