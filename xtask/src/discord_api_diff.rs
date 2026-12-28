//! Semantic diff between two Discord `OpenAPI` 3.1 snapshots.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use miette::{IntoDiagnostic, Result, WrapErr};
use serde_json::Value;

pub(super) fn run(old_path: &Path, new_path: &Path) -> Result<()> {
    let old: Value = serde_json::from_slice(
        &fs::read(old_path)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", old_path.display()))?,
    )
    .into_diagnostic()?;
    let new: Value = serde_json::from_slice(
        &fs::read(new_path)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", new_path.display()))?,
    )
    .into_diagnostic()?;

    let old_ops = extract_ops(&old);
    let new_ops = extract_ops(&new);
    let old_schemas = extract_schemas(&old);
    let new_schemas = extract_schemas(&new);

    println!(
        "Discord OpenAPI: operations {} -> {}, schemas {} -> {}",
        old_ops.len(),
        new_ops.len(),
        old_schemas.len(),
        new_schemas.len()
    );
    let added_ops: Vec<_> = new_ops.difference(&old_ops).cloned().collect();
    let removed_ops: Vec<_> = old_ops.difference(&new_ops).cloned().collect();
    let added_schemas: Vec<_> = new_schemas.difference(&old_schemas).cloned().collect();
    let removed_schemas: Vec<_> = old_schemas.difference(&new_schemas).cloned().collect();

    if added_ops.is_empty()
        && removed_ops.is_empty()
        && added_schemas.is_empty()
        && removed_schemas.is_empty()
    {
        println!("No operation or schema differences.");
        return Ok(());
    }
    if !added_ops.is_empty() {
        println!("Added operations: {}", added_ops.join(", "));
    }
    if !removed_ops.is_empty() {
        println!("Removed operations: {}", removed_ops.join(", "));
    }
    if !added_schemas.is_empty() {
        println!("Added schemas: {}", added_schemas.join(", "));
    }
    if !removed_schemas.is_empty() {
        println!("Removed schemas: {}", removed_schemas.join(", "));
    }
    Ok(())
}

fn extract_ops(spec: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(paths) = spec["paths"].as_object() {
        for item in paths.values() {
            for m in ["get", "post", "put", "patch", "delete"] {
                if let Some(id) = item
                    .get(m)
                    .and_then(|o| o.get("operationId"))
                    .and_then(Value::as_str)
                {
                    out.insert(id.to_owned());
                }
            }
        }
    }
    out
}

fn extract_schemas(spec: &Value) -> BTreeSet<String> {
    spec["components"]["schemas"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}
