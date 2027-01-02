//! Semantic diff between two Discord `OpenAPI` 3.1 snapshots with read-only impact
//! reporting for affected generated Rust types and test fixtures (D06).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use miette::{IntoDiagnostic, Result, WrapErr};
use serde_json::Value;

/// Property-level change on an existing Discord `OpenAPI` schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SchemaChange {
    pub(crate) name: String,
    pub(crate) added_properties: Vec<String>,
    pub(crate) removed_properties: Vec<String>,
    pub(crate) changed_properties: Vec<String>,
}

/// Complete structural diff and read-only impact report between two Discord `OpenAPI` snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiscordSpecDiff {
    pub(crate) old_ops: usize,
    pub(crate) new_ops: usize,
    pub(crate) old_schemas: usize,
    pub(crate) new_schemas: usize,
    pub(crate) added_ops: Vec<String>,
    pub(crate) removed_ops: Vec<String>,
    pub(crate) changed_ops: Vec<String>,
    pub(crate) added_schemas: Vec<String>,
    pub(crate) removed_schemas: Vec<String>,
    pub(crate) changed_schemas: Vec<SchemaChange>,
    pub(crate) affected_types: Vec<String>,
    pub(crate) affected_fixtures: Vec<String>,
}

impl DiscordSpecDiff {
    pub(crate) fn is_empty(&self) -> bool {
        self.added_ops.is_empty()
            && self.removed_ops.is_empty()
            && self.changed_ops.is_empty()
            && self.added_schemas.is_empty()
            && self.removed_schemas.is_empty()
            && self.changed_schemas.is_empty()
    }

    pub(crate) fn render(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "Discord OpenAPI: operations {} -> {}, schemas {} -> {}",
            self.old_ops, self.new_ops, self.old_schemas, self.new_schemas
        );
        if self.is_empty() {
            let _ = writeln!(out, "No operation or schema differences.");
            return out;
        }
        if !self.added_ops.is_empty() {
            let _ = writeln!(out, "Added operations: {}", self.added_ops.join(", "));
        }
        if !self.removed_ops.is_empty() {
            let _ = writeln!(out, "Removed operations: {}", self.removed_ops.join(", "));
        }
        if !self.changed_ops.is_empty() {
            let _ = writeln!(out, "Changed operations: {}", self.changed_ops.join(", "));
        }
        if !self.added_schemas.is_empty() {
            let _ = writeln!(out, "Added schemas: {}", self.added_schemas.join(", "));
        }
        if !self.removed_schemas.is_empty() {
            let _ = writeln!(out, "Removed schemas: {}", self.removed_schemas.join(", "));
        }
        for schema in &self.changed_schemas {
            let _ = writeln!(out, "Changed schema `{}`:", schema.name);
            if !schema.added_properties.is_empty() {
                let _ = writeln!(out, "  +properties: {}", schema.added_properties.join(", "));
            }
            if !schema.removed_properties.is_empty() {
                let _ = writeln!(
                    out,
                    "  -properties: {}",
                    schema.removed_properties.join(", ")
                );
            }
            if !schema.changed_properties.is_empty() {
                let _ = writeln!(
                    out,
                    "  ~properties: {}",
                    schema.changed_properties.join(", ")
                );
            }
        }
        if !self.affected_types.is_empty() {
            let _ = writeln!(out, "Affected types: {}", self.affected_types.join(", "));
        }
        if !self.affected_fixtures.is_empty() {
            let _ = writeln!(
                out,
                "Affected fixtures: {}",
                self.affected_fixtures.join(", ")
            );
        }
        out
    }
}

pub(super) fn run(old_path: &Path, new_path: &Path, repo_root: &Path) -> Result<()> {
    let old_bytes = fs::read(old_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", old_path.display()))?;
    let new_bytes = fs::read(new_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", new_path.display()))?;
    let diff = diff_json(&old_bytes, &new_bytes, Some(repo_root))?;
    print!("{}", diff.render());
    Ok(())
}

pub(crate) fn diff_json(
    old_bytes: &[u8],
    new_bytes: &[u8],
    repo_root: Option<&Path>,
) -> Result<DiscordSpecDiff> {
    let old: Value = serde_json::from_slice(old_bytes)
        .into_diagnostic()
        .wrap_err("failed to parse old Discord OpenAPI snapshot")?;
    let new: Value = serde_json::from_slice(new_bytes)
        .into_diagnostic()
        .wrap_err("failed to parse new Discord OpenAPI snapshot")?;

    let old_ops = extract_ops(&old);
    let new_ops = extract_ops(&new);
    let old_schemas = extract_schemas(&old);
    let new_schemas = extract_schemas(&new);

    let added_ops: Vec<_> = new_ops
        .keys()
        .filter(|k| !old_ops.contains_key(*k))
        .cloned()
        .collect();
    let removed_ops: Vec<_> = old_ops
        .keys()
        .filter(|k| !new_ops.contains_key(*k))
        .cloned()
        .collect();
    let changed_ops: Vec<_> = old_ops
        .iter()
        .filter_map(|(k, old_val)| {
            let new_val = new_ops.get(k)?;
            (old_val != new_val).then(|| k.clone())
        })
        .collect();

    let added_schemas: Vec<_> = new_schemas
        .keys()
        .filter(|k| !old_schemas.contains_key(*k))
        .cloned()
        .collect();
    let removed_schemas: Vec<_> = old_schemas
        .keys()
        .filter(|k| !new_schemas.contains_key(*k))
        .cloned()
        .collect();
    let mut changed_schemas = Vec::new();
    for (name, old_schema) in &old_schemas {
        if let Some(new_schema) = new_schemas.get(name)
            && old_schema != new_schema
        {
            let (added_properties, removed_properties, changed_properties) =
                diff_schema_properties(old_schema, new_schema);
            changed_schemas.push(SchemaChange {
                name: name.clone(),
                added_properties,
                removed_properties,
                changed_properties,
            });
        }
    }

    let mut affected_types_set = BTreeSet::new();
    for s in added_schemas
        .iter()
        .chain(&removed_schemas)
        .chain(changed_schemas.iter().map(|c| &c.name))
    {
        affected_types_set.insert(s.clone());
    }
    for op in added_ops.iter().chain(&removed_ops).chain(&changed_ops) {
        affected_types_set.insert(to_pascal_case(op));
    }
    let mut fixture_needles: BTreeSet<String> = affected_types_set.clone();
    for op in added_ops.iter().chain(&removed_ops).chain(&changed_ops) {
        fixture_needles.insert(op.clone());
    }
    if !added_ops.is_empty() || !removed_ops.is_empty() {
        fixture_needles.insert("OPERATION_COUNT".to_owned());
    }
    if !added_schemas.is_empty() || !removed_schemas.is_empty() {
        fixture_needles.insert("SCHEMA_COUNT".to_owned());
    }
    let affected_types: Vec<String> = affected_types_set.into_iter().collect();
    let needle_list: Vec<String> = fixture_needles.into_iter().collect();
    let affected_fixtures = repo_root
        .map(|root| find_affected_fixtures(root, &needle_list))
        .unwrap_or_default();

    Ok(DiscordSpecDiff {
        old_ops: old_ops.len(),
        new_ops: new_ops.len(),
        old_schemas: old_schemas.len(),
        new_schemas: new_schemas.len(),
        added_ops,
        removed_ops,
        changed_ops,
        added_schemas,
        removed_schemas,
        changed_schemas,
        affected_types,
        affected_fixtures,
    })
}

fn extract_ops(spec: &Value) -> BTreeMap<String, &Value> {
    let mut out = BTreeMap::new();
    if let Some(paths) = spec["paths"].as_object() {
        for item in paths.values() {
            for m in ["get", "post", "put", "patch", "delete"] {
                if let Some(op) = item.get(m)
                    && let Some(id) = op.get("operationId").and_then(Value::as_str)
                {
                    out.insert(id.to_owned(), op);
                }
            }
        }
    }
    out
}

fn extract_schemas(spec: &Value) -> BTreeMap<String, &Value> {
    spec["components"]["schemas"]
        .as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v)).collect())
        .unwrap_or_default()
}

fn diff_schema_properties(old: &Value, new: &Value) -> (Vec<String>, Vec<String>, Vec<String>) {
    let empty = serde_json::Map::new();
    let old_props = old
        .get("properties")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let new_props = new
        .get("properties")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let added = new_props
        .keys()
        .filter(|k| !old_props.contains_key(*k))
        .cloned()
        .collect();
    let removed = old_props
        .keys()
        .filter(|k| !new_props.contains_key(*k))
        .cloned()
        .collect();
    let changed = old_props
        .iter()
        .filter(|&(k, v)| new_props.get(k).is_some_and(|nv| nv != v))
        .map(|(k, _)| k.clone())
        .collect();
    (added, removed, changed)
}

fn to_pascal_case(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut cap_next = true;
    for ch in raw.chars() {
        if ch == '_' || ch == '-' {
            cap_next = true;
        } else if cap_next {
            out.push(ch.to_ascii_uppercase());
            cap_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

const DISCORD_FIXTURE_FILES: &[&str] = &[
    "crates/discord-types/tests/roundtrip.rs",
    "crates/discord/tests/ack_race_and_deadline.rs",
    "crates/discord/tests/compile_fail.rs",
    "crates/discord/tests/hybrid_commands.rs",
    "crates/discord-gateway/tests/gateway_fsm_and_ws.rs",
    "examples/discord/src/tests.rs",
];

fn find_affected_fixtures(repo_root: &Path, symbols: &[String]) -> Vec<String> {
    if symbols.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for rel in DISCORD_FIXTURE_FILES {
        let Ok(content) = fs::read_to_string(repo_root.join(rel)) else {
            continue;
        };
        if symbols.iter().any(|sym| content.contains(sym.as_str())) {
            out.push((*rel).to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use serde_json::{from_slice, json, to_vec};

    #[test]
    fn control_spec_mutation_reports_affected_types_and_fixtures_without_mutating_files() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("workspace root");
        let spec_path = repo_root.join("codegen/discord/openapi.json");
        let base_bytes = fs::read(&spec_path).expect("read openapi.json");

        // Identical snapshots yield an empty diff.
        let clean = diff_json(&base_bytes, &base_bytes, Some(repo_root)).expect("clean diff");
        assert!(clean.is_empty());

        // Control mutation: add a synthetic property to `MessageCreateRequest`, a new schema,
        // and a new operation in memory without touching any workspace file.
        let mut mutated: Value = from_slice(&base_bytes).expect("parse openapi.json");
        mutated["components"]["schemas"]["MessageCreateRequest"]["properties"]["synthetic_audit_tag"] =
            json!({ "type": "string" });
        mutated["components"]["schemas"]["FutureThreadPinResponse"] = json!({
            "type": "object",
            "properties": { "pinned": { "type": "boolean" } }
        });
        mutated["paths"]["/channels/{channel_id}/future-pin"] = json!({
            "post": { "operationId": "pin_future_thread", "responses": { "200": { "description": "ok" } } }
        });
        let mutated_bytes = to_vec(&mutated).expect("serialize mutated");

        let diff = diff_json(&base_bytes, &mutated_bytes, Some(repo_root)).expect("mutated diff");
        assert!(!diff.is_empty());
        assert_eq!(diff.added_ops, ["pin_future_thread"]);
        assert_eq!(diff.added_schemas, ["FutureThreadPinResponse"]);
        assert_eq!(diff.changed_schemas.len(), 1);
        assert_eq!(diff.changed_schemas[0].name, "MessageCreateRequest");
        assert_eq!(
            diff.changed_schemas[0].added_properties,
            ["synthetic_audit_tag"]
        );
        assert!(
            diff.affected_types
                .contains(&"MessageCreateRequest".to_owned())
        );
        assert!(
            diff.affected_types
                .contains(&"FutureThreadPinResponse".to_owned())
        );
        assert!(diff.affected_types.contains(&"PinFutureThread".to_owned()));
        assert!(
            diff.affected_fixtures
                .contains(&"crates/discord-types/tests/roundtrip.rs".to_owned()),
            "expected affected Discord test fixtures referencing MessageCreateRequest/SCHEMA_COUNT, got: {:?}",
            diff.affected_fixtures
        );
        let rendered = diff.render();
        assert!(rendered.contains("Affected types:"));
        assert!(rendered.contains("Affected fixtures:"));

        // Verify pinned spec file on disk was never mutated.
        assert_eq!(
            fs::read(&spec_path).expect("re-read openapi.json"),
            base_bytes
        );
    }
}
