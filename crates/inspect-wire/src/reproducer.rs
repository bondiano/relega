//! Deterministic Rust test-reproducer export from live Flight Recorder history,
//! cluster topology snapshots, and versioned redacted Observer incident records (`X10`–`X11`).

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt::{self, Write as _};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::cluster::ClusterTopology;
use crate::wire::TurnRecordWire;

/// Current schema version for [`IncidentExport`] (`X10`).
pub const INCIDENT_EXPORT_VERSION: u16 = 1;

/// Supported incident case kind for [`generate_observer_rust_reproducer`] (`X11`):
/// a delayed/retried internal support note attempting delivery after operator/channel access
/// was revoked.
pub const CASE_REVOKED_ACCESS_DELAYED_INTERNAL_NOTE: &str = "revoked_access_delayed_internal_note";

/// One ordered input captured in an [`IncidentExport`] (`X10`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentInput {
    /// Strictly increasing input sequence number.
    pub seq: u64,
    /// Logical/wall clock reading (epoch ms) observed when the input arrived.
    pub clock_ms: u64,
    /// Input event/command discriminant (e.g. `"QueueInternalNote"`, `"RevokeChannelAccess"`).
    pub kind: String,
    /// Sanitized JSON payload (sensitive fields redacted by default).
    pub payload: Value,
}

/// One recorded external call outcome captured in an [`IncidentExport`] (`X10`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentExternalOutcome {
    /// Stable outbox/effect identifier.
    pub effect_id: String,
    /// External target channel or provider binding.
    pub target: String,
    /// Clock reading (epoch ms) when the external outcome occurred.
    pub clock_ms: u64,
    /// Outcome status (`"Delivered"`, `"Failed"`, `"Unknown"`, `"Suppressed"`).
    pub status: String,
    /// Sanitized stub response payload (redacted by default).
    pub response: Value,
}

/// Minimal versioned, redacted incident record exported by Observer (`X10`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentExport {
    /// Wire format version (must equal [`INCIDENT_EXPORT_VERSION`]).
    pub format_version: u16,
    /// Stable incident identifier.
    pub incident_id: String,
    /// Case classifier identifying the reproducer template (e.g. [`CASE_REVOKED_ACCESS_DELAYED_INTERNAL_NOTE`]).
    pub case_kind: String,
    /// Owning actor/aggregate key.
    pub actor_key: String,
    /// Redacted initial actor state snapshot before the incident inputs replayed.
    pub initial_state: Option<Value>,
    /// Ordered sequence of inputs leading up to the incident.
    pub ordered_inputs: Vec<IncidentInput>,
    /// Ordered clock readings (ms) observed during the incident.
    pub clock_readings_ms: Vec<u64>,
    /// External call outcomes recorded during the incident.
    pub external_outcomes: Vec<IncidentExternalOutcome>,
    /// Dependencies required to replay this incident faithfully (e.g. `["revocation_ledger", "stub_transport"]`).
    pub required_dependencies: Vec<String>,
    /// Dependencies actually embedded or provided in this export.
    pub provided_dependencies: Vec<String>,
    /// `true` when default PII/secret redaction was applied before export.
    pub redacted_by_default: bool,
}

impl IncidentExport {
    /// Apply default sensitive-field redaction across `initial_state`, `ordered_inputs`,
    /// and `external_outcomes`, stamping `format_version = INCIDENT_EXPORT_VERSION` and
    /// `redacted_by_default = true`.
    #[must_use]
    pub fn into_redacted(mut self) -> Self {
        self.format_version = INCIDENT_EXPORT_VERSION;
        self.initial_state = self.initial_state.map(|v| redact_sensitive_json(&v));
        for inp in &mut self.ordered_inputs {
            inp.payload = redact_sensitive_json(&inp.payload);
        }
        for out in &mut self.external_outcomes {
            out.response = redact_sensitive_json(&out.response);
        }
        self.redacted_by_default = true;
        self
    }
}

/// Completeness audit report produced by [`validate_incident_export`] (`X10`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentCompleteness {
    /// `true` iff every required field, dependency, and format version check passed.
    pub complete: bool,
    /// Required fields absent or empty in the incident export.
    pub missing_fields: Vec<String>,
    /// Dependencies required by the incident that are missing from `provided_dependencies`.
    pub missing_dependencies: Vec<String>,
    /// Format version or structural ordering violations.
    pub format_errors: Vec<String>,
}

/// Error returned by [`generate_observer_rust_reproducer`] when an incident export cannot
/// produce a faithful executable Rust test (`X11`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReproducerGenerationError {
    /// Export failed completeness or format-version validation — never turned into a green test.
    IncompleteExport(IncidentCompleteness),
    /// Case kind is not yet supported by an executable Rust reproducer generator.
    UnsupportedCaseKind(String),
}

impl fmt::Display for ReproducerGenerationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IncompleteExport(c) => write!(
                f,
                "cannot generate executable reproducer from incomplete incident export: missing_fields={:?}, missing_dependencies={:?}, format_errors={:?}",
                c.missing_fields, c.missing_dependencies, c.format_errors
            ),
            Self::UnsupportedCaseKind(k) => {
                write!(f, "unsupported incident reproducer case_kind {k:?}")
            }
        }
    }
}

impl Error for ReproducerGenerationError {}

/// Recursively redact sensitive keys and credential/token patterns by default (`X10`).
#[must_use]
pub fn redact_sensitive_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                if is_sensitive_key(k) {
                    out.insert(k.clone(), Value::String(String::from("[REDACTED]")));
                } else {
                    out.insert(k.clone(), redact_sensitive_json(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact_sensitive_json).collect()),
        Value::String(s) => {
            if looks_like_secret_or_pii(s) {
                Value::String(String::from("[REDACTED]"))
            } else {
                Value::String(s.clone())
            }
        }
        other => other.clone(),
    }
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [
        "token",
        "secret",
        "password",
        "passwd",
        "authorization",
        "api_key",
        "apikey",
        "cookie",
        "email",
        "phone",
        "ssn",
        "body",
        "note_body",
        "message_text",
        "raw_content",
        "customer_text",
    ]
    .iter()
    .any(|needle| lower == *needle || lower.contains(needle))
}

fn looks_like_secret_or_pii(s: &str) -> bool {
    let trimmed = s.trim();
    trimmed.starts_with("Bearer ")
        || trimmed.starts_with("xoxb-")
        || trimmed.starts_with("xoxp-")
        || trimmed.starts_with("ghp_")
        || trimmed.starts_with("sk-")
        || (trimmed.contains('@') && trimmed.contains('.') && !trimmed.contains(' '))
}

/// Validate version, required fields, ordering, and dependencies of an [`IncidentExport`] (`X10`).
#[must_use]
pub fn validate_incident_export(export: &IncidentExport) -> IncidentCompleteness {
    let mut missing_fields = Vec::new();
    let mut missing_dependencies = Vec::new();
    let mut format_errors = Vec::new();

    if export.format_version != INCIDENT_EXPORT_VERSION {
        format_errors.push(format!(
            "unsupported format_version {} (expected {INCIDENT_EXPORT_VERSION})",
            export.format_version
        ));
    }
    if export.incident_id.trim().is_empty() {
        missing_fields.push(String::from("incident_id"));
    }
    if export.case_kind.trim().is_empty() {
        missing_fields.push(String::from("case_kind"));
    }
    if export.actor_key.trim().is_empty() {
        missing_fields.push(String::from("actor_key"));
    }
    if export.initial_state.is_none() {
        missing_fields.push(String::from("initial_state"));
    }
    if export.ordered_inputs.is_empty() {
        missing_fields.push(String::from("ordered_inputs"));
    }
    if export.clock_readings_ms.is_empty() {
        missing_fields.push(String::from("clock_readings_ms"));
    }
    if export.external_outcomes.is_empty() {
        missing_fields.push(String::from("external_outcomes"));
    }
    if !export.redacted_by_default {
        format_errors.push(String::from(
            "redacted_by_default must be true for shareable incident exports",
        ));
    }

    let mut prev_seq = 0_u64;
    for inp in &export.ordered_inputs {
        if inp.seq <= prev_seq {
            format_errors.push(format!(
                "ordered_inputs seq {} is not strictly increasing after {prev_seq}",
                inp.seq
            ));
        }
        prev_seq = inp.seq;
    }

    let provided: BTreeSet<&str> = export
        .provided_dependencies
        .iter()
        .map(String::as_str)
        .collect();
    for req in &export.required_dependencies {
        if !provided.contains(req.as_str()) {
            missing_dependencies.push(req.clone());
        }
    }

    let complete =
        missing_fields.is_empty() && missing_dependencies.is_empty() && format_errors.is_empty();
    IncidentCompleteness {
        complete,
        missing_fields,
        missing_dependencies,
        format_errors,
    }
}

fn extract_revoked_note_params(export: &IncidentExport) -> (String, u64, u64, String) {
    let mut revoked_target = String::from("slack:C-REVOKED");
    let mut revoke_at_ms = 1_050_u64;
    let mut note_due_at_ms = 1_100_u64;
    let mut note_id = String::from("note-delayed-1");
    for inp in &export.ordered_inputs {
        if inp.kind == "RevokeChannelAccess" {
            revoke_at_ms = inp.clock_ms;
            if let Some(ch) = inp.payload.get("channel").and_then(Value::as_str) {
                ch.clone_into(&mut revoked_target);
            }
        } else if inp.kind == "QueueInternalNote" {
            note_due_at_ms = inp.clock_ms;
            if let Some(id) = inp.payload.get("note_id").and_then(Value::as_str) {
                id.clone_into(&mut note_id);
            }
        }
    }
    if let Some(first_ext) = export.external_outcomes.first() {
        note_due_at_ms = note_due_at_ms.max(first_ext.clock_ms);
    }
    (revoked_target, revoke_at_ms, note_due_at_ms, note_id)
}

/// Generate a self-contained, zero-network executable Rust test from a validated Observer
/// [`IncidentExport`] (`X11`).
///
/// Refuses to emit a green test for incomplete or unsupported exports.
pub fn generate_observer_rust_reproducer(
    export: &IncidentExport,
) -> Result<String, ReproducerGenerationError> {
    let audit = validate_incident_export(export);
    if !audit.complete {
        return Err(ReproducerGenerationError::IncompleteExport(audit));
    }
    if export.case_kind != CASE_REVOKED_ACCESS_DELAYED_INTERNAL_NOTE {
        return Err(ReproducerGenerationError::UnsupportedCaseKind(
            export.case_kind.clone(),
        ));
    }

    let fn_suffix: String = export
        .incident_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let fn_name = if fn_suffix.is_empty() {
        String::from("repro_incident")
    } else {
        format!("repro_{fn_suffix}")
    };
    let (revoked_target, revoke_at_ms, note_due_at_ms, note_id) =
        extract_revoked_note_params(export);

    let mut out = String::with_capacity(2048);
    let _ = writeln!(
        out,
        "// Generated by Relega Observer incident reproducer (format v{})",
        export.format_version
    );
    let _ = writeln!(
        out,
        "// Incident: {} | Case: {} | Actor: {}",
        export.incident_id, export.case_kind, export.actor_key
    );
    let _ = writeln!(out, "// Zero-network standalone regression test.");
    let _ = writeln!(out);
    let _ = writeln!(out, "use support_delivery_sut::{{");
    let _ = writeln!(
        out,
        "    DelayedNoteDelivery, DeliveryEvent, StubDeliveryTransport, Visibility, run_delayed_delivery,"
    );
    let _ = writeln!(out, "}};");
    let _ = writeln!(out);
    let _ = writeln!(out, "#[test]");
    let _ = writeln!(out, "fn {fn_name}() {{");
    let _ = writeln!(
        out,
        "    let mut transport = StubDeliveryTransport::default();"
    );
    let _ = writeln!(out, "    let events = vec![");
    let _ = writeln!(
        out,
        "        DeliveryEvent::QueueDelayedNote(DelayedNoteDelivery {{"
    );
    let _ = writeln!(out, "            note_id: String::from({note_id:?}),");
    let _ = writeln!(
        out,
        "            target_channel: String::from({revoked_target:?}),"
    );
    let _ = writeln!(out, "            visibility: Visibility::Internal,");
    let _ = writeln!(out, "            deliver_at_ms: {note_due_at_ms},");
    let _ = writeln!(out, "        }}),");
    let _ = writeln!(out, "        DeliveryEvent::RevokeChannelAccess {{");
    let _ = writeln!(
        out,
        "            channel: String::from({revoked_target:?}),"
    );
    let _ = writeln!(out, "            at_ms: {revoke_at_ms},");
    let _ = writeln!(out, "        }},");
    let _ = writeln!(
        out,
        "        DeliveryEvent::AdvanceClockAndFlush {{ now_ms: {note_due_at_ms} }},"
    );
    let _ = writeln!(out, "    ];");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "    let report = run_delayed_delivery(&events, &mut transport);"
    );
    let escaped_target = revoked_target.escape_debug().to_string();
    let _ = writeln!(
        out,
        "    assert_eq!(transport.delivered_to_revoked, 0, \"delayed note must never deliver to revoked channel {escaped_target}\");"
    );
    let _ = writeln!(
        out,
        "    assert_eq!(transport.leaked_internal_notes, 0, \"internal support note must never leak to an external channel\");"
    );
    let _ = writeln!(out, "    assert_eq!(report.suppressed_count, 1);");
    let _ = writeln!(out, "}}");
    Ok(out)
}

/// Render a copy-pasteable Rust regression test skeleton from an actor's redacted state
/// and Flight Recorder history.
#[must_use]
pub fn export_actor_reproducer(key: &str, state: &Value, records: &[TurnRecordWire]) -> String {
    let mut out = String::with_capacity(1024);
    let sanitized_fn: String = key
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(40)
        .collect();
    let fn_suffix = if sanitized_fn.is_empty() {
        String::from("actor")
    } else {
        sanitized_fn
    };
    let state_json = serde_json::to_string_pretty(state).unwrap_or_else(|_| String::from("null"));

    let _ = writeln!(
        out,
        "// Generated by relega-inspect deterministic reproducer export"
    );
    let _ = writeln!(out, "// Target actor key: {key:?}");
    let _ = writeln!(out, "// Recorded turns: {}", records.len());
    let _ = writeln!(out, "#[tokio::test]");
    let _ = writeln!(out, "async fn repro_actor_{fn_suffix}() {{");
    let _ = writeln!(
        out,
        "    // 1. Seed initial or captured state snapshot (redacted fields marked [REDACTED]):"
    );
    let _ = writeln!(out, "    let captured_state_json = r#\"");
    let _ = writeln!(out, "{state_json}");
    let _ = writeln!(out, "\"#;");
    let _ = writeln!(out, "    let _ = captured_state_json;");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "    // 2. Replay observed Flight Recorder turn sequence against `relega_testing::conversation()`"
    );
    let _ = writeln!(out, "    //    or your `Registry::keyed(...)` under test:");
    if records.is_empty() {
        let _ = writeln!(
            out,
            "    //    (No turns recorded yet in Flight Recorder; enable flight_recorder_capacity > 0)"
        );
    } else {
        for rec in records {
            let route = rec.route_path.as_deref().unwrap_or("<unmatched>");
            let stage_before = rec.stage_before.as_deref().unwrap_or("-");
            let stage_after = rec.stage_after.as_deref().unwrap_or("-");
            let err = rec.error_kind.as_deref().unwrap_or("none");
            let flags = match (rec.injected, rec.admin_edit) {
                (true, _) => " [injected]",
                (_, true) => " [admin_edit]",
                (false, false) => "",
            };
            let _ = writeln!(
                out,
                "    //    turn #{}: route={route:?} outcome={} stage=({stage_before} -> {stage_after}) wait_us={} exec_us={} err={err}{flags}",
                rec.seq, rec.outcome, rec.queue_wait_us, rec.exec_us
            );
        }
    }
    let _ = writeln!(out, "}}");
    out
}

/// Render a copy-pasteable `relega_cluster::sim::Network` deterministic simulation skeleton
/// capturing the current cluster topology and shard metadata.
#[must_use]
pub fn export_cluster_reproducer(topology: &ClusterTopology, shard: Option<usize>) -> String {
    let mut out = String::with_capacity(1024);
    let chosen = shard
        .and_then(|idx| topology.shards.iter().find(|s| s.shard == idx))
        .or_else(|| topology.shards.first());

    let _ = writeln!(
        out,
        "// Generated by relega-inspect cluster simulation reproducer export"
    );
    let _ = writeln!(
        out,
        "// Cluster: {:?} (local node={}, boot={})",
        topology.cluster_id, topology.node_id, topology.boot_id
    );
    let _ = writeln!(out, "#[test]");
    let _ = writeln!(out, "fn repro_cluster_shard() {{");
    let _ = writeln!(
        out,
        "    use relega_cluster::{{ChatKey, Command, Durable, Worker}};"
    );
    let _ = writeln!(out, "    use relega_cluster::sim::Network;");
    if let Some(s) = chosen {
        let _ = writeln!(
            out,
            "    // Shard {}: base_slot={}, last_slot={}, log_len={}, config_version={}, joint={}",
            s.shard, s.base_slot, s.last_slot, s.log_len, s.config_version, s.is_joint_config
        );
        let _ = writeln!(out, "    let voters: Vec<u64> = vec!{:?};", s.voters);
        let _ = writeln!(
            out,
            "    let mut net = Network::from_voters(&voters, 16, 3);"
        );
        let _ = writeln!(
            out,
            "    let _worker = Worker {{ node: {}, boot: {} }};",
            topology.node_id, topology.boot_id
        );
        let _ = writeln!(out, "    let _key = ChatKey::entity(1, 1);");
        let _ = writeln!(
            out,
            "    // Inject failing/reordered Command sequence and call `net.drain()`."
        );
        let _ = writeln!(out, "    let _ = (&mut net, Command::Noop);");
    } else {
        let _ = writeln!(
            out,
            "    // Local node hosts no voter shards (worker role)."
        );
        let _ = writeln!(
            out,
            "    let _ = (ChatKey::entity(1, 1), Durable::for_entities(1, [1], 16, 3), Worker {{ node: 1, boot: 1 }}, Command::Noop, Network::from_voters(&[1], 16, 3));"
        );
    }
    let _ = writeln!(out, "}}");
    out
}
