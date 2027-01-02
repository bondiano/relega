//! Stage 6 `R10` & `X14`: Stabilize architecture tools & verify checked-in `0.5.0` golden fixtures
//! on an external standalone Cargo project compiled **outside the workspace** without private `xtask`.
//!
//! Verifies:
//! 1. All checked-in `0.5.0` golden fixtures parse deterministically and pass integrity checks;
//! 2. An external standalone project depending ONLY on public `relega-core`, `relega-testing`,
//!    `relega-inspect-wire`, and `relega-storage` passes CI (`exit 0`) with byte-stable output;
//! 3. An intentional domain boundary violation (`ext-domain -> relega-slack`) FAILS CI with
//!    non-zero exit code and prints the exact offending dependency path;
//! 4. An incompatible future format (`format_version = 99`) NEVER passes silently (fails closed
//!    with non-zero exit code and explicit diagnostic).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::sync::atomic::{AtomicU64, Ordering};

use relega_storage::{DURABLE_SNAPSHOT_FORMAT_VERSION, DurableHostSnapshot};

static NEXT_EXT_ID: AtomicU64 = AtomicU64::new(1);

const GOLDEN_SNAPSHOT_JSON: &str =
    include_str!("../../../docs/architecture/fixtures/durable-snapshot-050-golden.json");

#[test]
fn r10_durable_snapshot_050_golden_fixture_passes_crc32_and_rejects_incompatible_version() {
    let snap: DurableHostSnapshot =
        serde_json::from_str(GOLDEN_SNAPSHOT_JSON).expect("parse 0.5.0 durable snapshot fixture");
    assert_eq!(snap.format_version, DURABLE_SNAPSHOT_FORMAT_VERSION);
    snap.validate()
        .expect("0.5.0 golden durable snapshot CRC32 and format must validate");

    // Mutating format_version to an unsupported future version MUST fail closed!
    let mut future = snap;
    future.format_version = DURABLE_SNAPSHOT_FORMAT_VERSION + 98;
    let err = future
        .validate()
        .expect_err("incompatible future DurableHostSnapshot version must fail closed");
    assert!(
        err.to_string().contains("unsupported") || err.to_string().contains("version"),
        "expected version error, got: {err}"
    );
}

fn external_arch_test_source(repo_root: &Path) -> String {
    let fixture_atlas = repo_root.join("docs/architecture/fixtures/atlas-arch-diff-v1-v2.json");
    let fixture_incident =
        repo_root.join("docs/architecture/fixtures/incident-export-050-golden.json");
    let fixture_snapshot =
        repo_root.join("docs/architecture/fixtures/durable-snapshot-050-golden.json");

    format!(
        r#"use std::collections::BTreeSet;
use std::env;
use std::fs;

use relega_core::metadata::{{AppEdge, AppMetadata, EdgeOrigin, EdgeResolution, OwnerMetadata}};
use relega_inspect_wire::{{IncidentExport, generate_observer_rust_reproducer, validate_incident_export}};
use relega_storage::DurableHostSnapshot;
use relega_testing::boundary::{{CrateDepGraph, DomainBoundaryPolicy, audit_domain_boundaries}};
use relega_testing::graph::{{of_app_metadata, to_dot, to_mermaid}};

#[test]
fn external_ci_architecture_gate() {{
    let mode = env::var("RELEGA_X14_MODE").unwrap_or_else(|_| String::from("clean"));

    // 1. Deterministic DOT & Mermaid export stability across repeated runs.
    let meta = AppMetadata::new("external_orders")
        .with_owner(OwnerMetadata {{
            name: String::from("orders.aggregate"),
            namespace: 3001,
            data_owner: String::from("order_id"),
            commands: vec![String::from("CreateOrder")],
            events: vec![String::from("OrderCreated")],
            allowed_effects: vec![String::from("committed_outbox_job")],
            invariants: vec![String::from("at most one payment per order_id")],
        }})
        .with_edge(AppEdge {{
            from: String::from("orders-http"),
            to: String::from("orders.aggregate"),
            label: String::from("CreateOrder"),
            origin: EdgeOrigin::Declared,
            resolution: EdgeResolution::Static,
        }});
    let dot_a = to_dot(&of_app_metadata(&meta));
    let dot_b = to_dot(&of_app_metadata(&meta));
    let mmd_a = to_mermaid(&of_app_metadata(&meta));
    let mmd_b = to_mermaid(&of_app_metadata(&meta));
    assert_eq!(dot_a, dot_b, "DOT output must be byte-stable");
    assert_eq!(mmd_a, mmd_b, "Mermaid output must be byte-stable");

    // 2. Domain boundary check without private xtask.
    let mut graph = CrateDepGraph::new();
    graph.add_normal_dep("ext-domain", "relega-core");
    graph.add_normal_dep("ext-adapter", "ext-domain");
    graph.add_normal_dep("ext-adapter", "relega-slack");
    if mode == "violation" {{
        graph.add_normal_dep("ext-domain", "relega-slack");
    }}
    let policy = DomainBoundaryPolicy {{
        domain_crates: BTreeSet::from([String::from("ext-domain")]),
        forbidden_crates: BTreeSet::from([String::from("relega-slack")]),
        allowed_effects: BTreeSet::from([String::from("committed_outbox_job")]),
        fail_on_unknown_dynamic_edges: true,
    }};
    let audit = audit_domain_boundaries(&graph, Some(&meta), &policy);
    assert!(
        audit.passed,
        "CI domain boundary check failed: {{:?}}",
        audit.violations
    );

    // 3. Read checked-in 0.5.0 golden fixtures (Atlas diff, IncidentExport, DurableHostSnapshot).
    let atlas_raw = fs::read_to_string({atlas:?}).expect("read atlas fixture");
    let atlas_val: serde_json::Value = serde_json::from_str(&atlas_raw).expect("parse atlas");
    assert_eq!(atlas_val["fixture_version"].as_u64(), Some(1));

    let inc_raw = fs::read_to_string({inc:?}).expect("read incident golden");
    let mut inc: IncidentExport = serde_json::from_str(&inc_raw).expect("parse incident golden");
    if mode == "bad_format" {{
        inc.format_version = 99;
    }}
    let completeness = validate_incident_export(&inc);
    assert!(
        completeness.complete,
        "incompatible incident format must fail CI: {{:?}}",
        completeness
    );
    let repro = generate_observer_rust_reproducer(&inc)
        .expect("complete golden incident must generate executable reproducer");
    assert!(repro.contains("fn repro_golden_050_revoked_note()"));

    let snap_raw = fs::read_to_string({snap:?}).expect("read snapshot golden");
    let mut snap: DurableHostSnapshot =
        serde_json::from_str(&snap_raw).expect("parse snapshot golden");
    if mode == "bad_format" {{
        snap.format_version = 99;
    }}
    snap.validate().expect("golden snapshot must validate");
}}
"#,
        atlas = fixture_atlas.display().to_string(),
        inc = fixture_incident.display().to_string(),
        snap = fixture_snapshot.display().to_string(),
    )
}

fn write_external_arch_project(project_dir: &Path, repo_root: &Path) {
    let src_dir = project_dir.join("src");
    let tests_dir = project_dir.join("tests");
    fs::create_dir_all(&src_dir).expect("create src");
    fs::create_dir_all(&tests_dir).expect("create tests");

    let core_path = repo_root.join("crates/core");
    let testing_path = repo_root.join("crates/testing");
    let wire_path = repo_root.join("crates/inspect-wire");
    let storage_path = repo_root.join("crates/storage");

    // Use the workspace Cargo.lock so `--offline` resolves identically without network.
    fs::copy(repo_root.join("Cargo.lock"), project_dir.join("Cargo.lock"))
        .expect("copy Cargo.lock for offline standalone build");

    let cargo_toml = format!(
        r#"[workspace]

[package]
name = "ext_arch_consumer"
version = "0.1.0"
edition = "2024"

[dependencies]
relega-core = {{ path = "{}", features = ["std"] }}

[dev-dependencies]
relega-testing = {{ path = "{}", features = ["dialog"] }}
relega-inspect-wire = {{ path = "{}", features = ["wire"] }}
relega-storage = {{ path = "{}" }}
serde_json = "1"
"#,
        core_path.display(),
        testing_path.display(),
        wire_path.display(),
        storage_path.display(),
    );
    fs::write(project_dir.join("Cargo.toml"), cargo_toml).expect("write Cargo.toml");
    fs::write(src_dir.join("lib.rs"), "pub fn marker() -> u32 { 50 }\n").expect("write lib.rs");
    fs::write(
        tests_dir.join("arch_ci.rs"),
        external_arch_test_source(repo_root),
    )
    .expect("write tests/arch_ci.rs");
}

#[test]
fn x14_external_standalone_project_validates_clean_violation_and_incompatible_format_exit_codes() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");

    let id = NEXT_EXT_ID.fetch_add(1, Ordering::Relaxed);
    let project_dir = env::temp_dir().join(format!("relega-x14-ext-arch-{}-{id}", process::id()));
    let _ = fs::remove_dir_all(&project_dir);
    write_external_arch_project(&project_dir, repo_root);

    // Share workspace target dir for fast offline standalone compilation without bloating /tmp!
    let target_dir = repo_root.join("target/x14-external-arch");

    // 1. Clean external project passes (exit 0) without private xtask!
    let clean = Command::new("cargo")
        .args(["test", "--offline"])
        .env("CARGO_TARGET_DIR", &target_dir)
        .env("RELEGA_X14_MODE", "clean")
        .current_dir(&project_dir)
        .output()
        .expect("run clean external arch test");
    assert!(
        clean.status.success(),
        "clean external project must pass:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&clean.stdout),
        String::from_utf8_lossy(&clean.stderr)
    );

    // 2. Intentional domain boundary violation FAILS CI (exit != 0) with clear path reason!
    let violation = Command::new("cargo")
        .args(["test", "--offline"])
        .env("CARGO_TARGET_DIR", &target_dir)
        .env("RELEGA_X14_MODE", "violation")
        .current_dir(&project_dir)
        .output()
        .expect("run violation external arch test");
    let v_stdout = String::from_utf8_lossy(&violation.stdout);
    assert!(
        !violation.status.success(),
        "intentional violation MUST fail CI!\nstdout:\n{v_stdout}"
    );
    assert!(
        v_stdout.contains("ext-domain") && v_stdout.contains("relega-slack"),
        "CI failure must explain offending dependency path, got:\n{v_stdout}"
    );

    // 3. Incompatible format version (v99) FAILS CI (exit != 0) — never a silent green pass!
    let bad_fmt = Command::new("cargo")
        .args(["test", "--offline"])
        .env("CARGO_TARGET_DIR", &target_dir)
        .env("RELEGA_X14_MODE", "bad_format")
        .current_dir(&project_dir)
        .output()
        .expect("run bad_format external arch test");
    let b_stdout = String::from_utf8_lossy(&bad_fmt.stdout);
    assert!(
        !bad_fmt.status.success(),
        "incompatible format version MUST fail CI!\nstdout:\n{b_stdout}"
    );
    assert!(
        b_stdout.contains("unsupported format_version 99"),
        "expected explicit incompatible format error, got:\n{b_stdout}"
    );

    let _ = fs::remove_dir_all(&project_dir);
    let _ = fs::remove_dir_all(&target_dir);
}
