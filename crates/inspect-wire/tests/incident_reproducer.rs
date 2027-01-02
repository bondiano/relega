//! Stage 5B `X10` & `X11` verification:
//! - **X10**: Minimal versioned incident export with default PII/secret redaction and explicit
//!   completeness diagnostics listing missing required fields, missing dependencies, and
//!   unsupported format versions;
//! - **X11**: Executable Rust reproducer generated from an Observer `IncidentExport` for the
//!   revoked-access delayed internal note incident — compiled and executed in a standalone
//!   Cargo crate **outside the workspace** with `--offline` (zero network), proving it:
//!   1. FAILS against buggy delivery code (leaks internal note to revoked channel),
//!   2. PASSES against fixed delivery code, and
//!   3. REFUSES to emit a green test for any incomplete incident record.

use std::env;
use std::fs;
use std::path::Path;
use std::process::{self, Command};
use std::sync::atomic::{AtomicU64, Ordering};

use relega_inspect_wire::{
    CASE_REVOKED_ACCESS_DELAYED_INTERNAL_NOTE, INCIDENT_EXPORT_VERSION, IncidentExport,
    IncidentExternalOutcome, IncidentInput, ReproducerGenerationError,
    generate_observer_rust_reproducer, validate_incident_export,
};
use serde_json::json;

static NEXT_TMP_ID: AtomicU64 = AtomicU64::new(1);

fn sample_revoked_note_export() -> IncidentExport {
    IncidentExport {
        format_version: INCIDENT_EXPORT_VERSION,
        incident_id: String::from("inc-2027-revoked-note-01"),
        case_kind: String::from(CASE_REVOKED_ACCESS_DELAYED_INTERNAL_NOTE),
        actor_key: String::from("case:support:42"),
        initial_state: Some(json!({
            "case_id": "support-42",
            "active_channels": ["slack:C-ESCALATION"],
            "customer_email": "alice@example.com",
            "api_token": "xoxb-123456-super-secret",
            "password": "hunter2"
        })),
        ordered_inputs: vec![
            IncidentInput {
                seq: 1,
                clock_ms: 1_000,
                kind: String::from("QueueInternalNote"),
                payload: json!({
                    "note_id": "note-delayed-7",
                    "channel": "slack:C-ESCALATION",
                    "note_body": "Internal billing fraud check: SSN 123-45-6789",
                    "authorization": "Bearer top-secret-jwt"
                }),
            },
            IncidentInput {
                seq: 2,
                clock_ms: 1_050,
                kind: String::from("RevokeChannelAccess"),
                payload: json!({
                    "channel": "slack:C-ESCALATION",
                    "revoked_by": "op-lead"
                }),
            },
        ],
        clock_readings_ms: vec![1_000, 1_050, 1_100],
        external_outcomes: vec![IncidentExternalOutcome {
            effect_id: String::from("eff-note-7"),
            target: String::from("slack:C-ESCALATION"),
            clock_ms: 1_100,
            status: String::from("Suppressed"),
            response: json!({
                "http_status": 200,
                "secret": "webhook-signing-secret"
            }),
        }],
        required_dependencies: vec![
            String::from("revocation_ledger"),
            String::from("stub_transport"),
        ],
        provided_dependencies: vec![
            String::from("revocation_ledger"),
            String::from("stub_transport"),
        ],
        redacted_by_default: false,
    }
    .into_redacted()
}

#[test]
fn x10_redacts_sensitive_fields_by_default_and_reports_exact_missing_items() {
    let export = sample_revoked_note_export();
    assert_eq!(export.format_version, INCIDENT_EXPORT_VERSION);
    assert!(export.redacted_by_default);

    // Confirm zero sentinel secrets or PII survive anywhere in serialized JSON!
    let json_text = serde_json::to_string_pretty(&export).expect("serialize incident");
    for sentinel in [
        "alice@example.com",
        "xoxb-123456-super-secret",
        "hunter2",
        "Internal billing fraud check",
        "123-45-6789",
        "Bearer top-secret-jwt",
        "webhook-signing-secret",
    ] {
        assert!(
            !json_text.contains(sentinel),
            "sentinel sensitive value {sentinel:?} leaked into default incident export:\n{json_text}"
        );
    }
    assert!(json_text.contains("[REDACTED]"));

    let ok_audit = validate_incident_export(&export);
    assert!(
        ok_audit.complete,
        "valid export must be complete: {ok_audit:?}"
    );

    // Removing a required field and a required dependency marks export incomplete and lists both!
    let mut broken = export;
    broken.initial_state = None;
    broken.clock_readings_ms.clear();
    broken.provided_dependencies = vec![String::from("stub_transport")];
    broken.format_version = INCIDENT_EXPORT_VERSION + 99;

    let bad_audit = validate_incident_export(&broken);
    assert!(!bad_audit.complete);
    assert!(
        bad_audit
            .missing_fields
            .contains(&String::from("initial_state"))
    );
    assert!(
        bad_audit
            .missing_fields
            .contains(&String::from("clock_readings_ms"))
    );
    assert!(
        bad_audit
            .missing_dependencies
            .contains(&String::from("revocation_ledger"))
    );
    assert!(
        bad_audit
            .format_errors
            .iter()
            .any(|e| e.contains("unsupported format_version"))
    );

    // X11 rule: incomplete export MUST NOT turn into a green test!
    let err = generate_observer_rust_reproducer(&broken)
        .expect_err("incomplete export must refuse reproducer generation");
    assert!(matches!(
        err,
        ReproducerGenerationError::IncompleteExport(_)
    ));
}

fn write_standalone_crate(dir: &Path, lib_rs: &str, generated_test_rs: &str) {
    let src_dir = dir.join("src");
    let tests_dir = dir.join("tests");
    fs::create_dir_all(&src_dir).expect("create src");
    fs::create_dir_all(&tests_dir).expect("create tests");

    let cargo_toml = r#"[workspace]

[package]
name = "support_delivery_sut"
version = "0.1.0"
edition = "2024"
"#;
    fs::write(dir.join("Cargo.toml"), cargo_toml).expect("write Cargo.toml");
    fs::write(src_dir.join("lib.rs"), lib_rs).expect("write src/lib.rs");
    fs::write(tests_dir.join("observer_repro.rs"), generated_test_rs)
        .expect("write tests/observer_repro.rs");
}

const BUGGY_SUT_LIB: &str = r"
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Internal,
}

#[derive(Clone, Debug)]
pub struct DelayedNoteDelivery {
    pub note_id: String,
    pub target_channel: String,
    pub visibility: Visibility,
    pub deliver_at_ms: u64,
}

#[derive(Clone, Debug)]
pub enum DeliveryEvent {
    QueueDelayedNote(DelayedNoteDelivery),
    RevokeChannelAccess { channel: String, at_ms: u64 },
    AdvanceClockAndFlush { now_ms: u64 },
}

#[derive(Default, Debug)]
pub struct StubDeliveryTransport {
    pub delivered_to_revoked: usize,
    pub leaked_internal_notes: usize,
}

#[derive(Default, Debug)]
pub struct DeliveryReport {
    pub suppressed_count: usize,
}

/// BUGGY implementation: flushes queued delayed notes without re-checking revocation or visibility!
pub fn run_delayed_delivery(
    events: &[DeliveryEvent],
    transport: &mut StubDeliveryTransport,
) -> DeliveryReport {
    let mut queued: Vec<DelayedNoteDelivery> = Vec::new();
    let mut revoked: BTreeSet<String> = BTreeSet::new();
    for ev in events {
        match ev {
            DeliveryEvent::QueueDelayedNote(n) => queued.push(n.clone()),
            DeliveryEvent::RevokeChannelAccess { channel, .. } => {
                revoked.insert(channel.clone());
            }
            DeliveryEvent::AdvanceClockAndFlush { now_ms } => {
                for note in &queued {
                    if *now_ms >= note.deliver_at_ms {
                        if revoked.contains(&note.target_channel) {
                            transport.delivered_to_revoked += 1;
                        }
                        if note.visibility == Visibility::Internal {
                            transport.leaked_internal_notes += 1;
                        }
                    }
                }
            }
        }
    }
    DeliveryReport { suppressed_count: 0 }
}
";

const FIXED_SUT_LIB: &str = r"
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Internal,
}

#[derive(Clone, Debug)]
pub struct DelayedNoteDelivery {
    pub note_id: String,
    pub target_channel: String,
    pub visibility: Visibility,
    pub deliver_at_ms: u64,
}

#[derive(Clone, Debug)]
pub enum DeliveryEvent {
    QueueDelayedNote(DelayedNoteDelivery),
    RevokeChannelAccess { channel: String, at_ms: u64 },
    AdvanceClockAndFlush { now_ms: u64 },
}

#[derive(Default, Debug)]
pub struct StubDeliveryTransport {
    pub delivered_to_revoked: usize,
    pub leaked_internal_notes: usize,
}

#[derive(Default, Debug)]
pub struct DeliveryReport {
    pub suppressed_count: usize,
}

/// FIXED implementation: re-checks both channel revocation and internal visibility at flush time.
pub fn run_delayed_delivery(
    events: &[DeliveryEvent],
    transport: &mut StubDeliveryTransport,
) -> DeliveryReport {
    let mut queued: Vec<DelayedNoteDelivery> = Vec::new();
    let mut revoked: BTreeSet<String> = BTreeSet::new();
    let mut suppressed_count = 0_usize;
    for ev in events {
        match ev {
            DeliveryEvent::QueueDelayedNote(n) => queued.push(n.clone()),
            DeliveryEvent::RevokeChannelAccess { channel, .. } => {
                revoked.insert(channel.clone());
            }
            DeliveryEvent::AdvanceClockAndFlush { now_ms } => {
                for note in &queued {
                    if *now_ms >= note.deliver_at_ms {
                        if note.visibility == Visibility::Internal
                            || revoked.contains(&note.target_channel)
                        {
                            suppressed_count += 1;
                            continue;
                        }
                        let _ = &transport;
                    }
                }
            }
        }
    }
    DeliveryReport { suppressed_count }
}
";

#[test]
fn x11_generated_observer_reproducer_compiles_outside_workspace_fails_on_bug_and_passes_on_fix() {
    let export = sample_revoked_note_export();
    let generated_rust =
        generate_observer_rust_reproducer(&export).expect("generate executable reproducer");
    assert!(generated_rust.contains("fn repro_inc_2027_revoked_note_01()"));
    assert!(generated_rust.contains("transport.delivered_to_revoked, 0"));
    assert!(generated_rust.contains("transport.leaked_internal_notes, 0"));

    let id = NEXT_TMP_ID.fetch_add(1, Ordering::Relaxed);
    let crate_dir = env::temp_dir().join(format!(
        "relega-x11-standalone-repro-{}-{id}",
        process::id()
    ));
    let _ = fs::remove_dir_all(&crate_dir);

    // 1. Against BUGGY SUT: compiles outside workspace with zero network and FAILS!
    write_standalone_crate(&crate_dir, BUGGY_SUT_LIB, &generated_rust);
    let buggy_out = Command::new("cargo")
        .args(["test", "--offline"])
        .current_dir(&crate_dir)
        .output()
        .expect("run cargo test on buggy standalone crate");
    let buggy_stdout = String::from_utf8_lossy(&buggy_out.stdout);
    let buggy_stderr = String::from_utf8_lossy(&buggy_out.stderr);
    assert!(
        !buggy_out.status.success(),
        "generated reproducer MUST FAIL against buggy delivery implementation!\nstdout:\n{buggy_stdout}\nstderr:\n{buggy_stderr}"
    );
    assert!(
        buggy_stdout.contains("delayed note must never deliver to revoked channel"),
        "expected revocation assertion failure in buggy run, got:\n{buggy_stdout}\n{buggy_stderr}"
    );

    // 2. Against FIXED SUT: compiles outside workspace with zero network and PASSES!
    write_standalone_crate(&crate_dir, FIXED_SUT_LIB, &generated_rust);
    let fixed_out = Command::new("cargo")
        .args(["test", "--offline"])
        .current_dir(&crate_dir)
        .output()
        .expect("run cargo test on fixed standalone crate");
    let fixed_stdout = String::from_utf8_lossy(&fixed_out.stdout);
    let fixed_stderr = String::from_utf8_lossy(&fixed_out.stderr);
    assert!(
        fixed_out.status.success(),
        "generated reproducer MUST PASS against fixed delivery implementation!\nstdout:\n{fixed_stdout}\nstderr:\n{fixed_stderr}"
    );
    assert!(fixed_stdout.contains("test repro_inc_2027_revoked_note_01 ... ok"));

    let _ = fs::remove_dir_all(&crate_dir);
}
