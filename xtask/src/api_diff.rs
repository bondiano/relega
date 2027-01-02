//! Semantic diff between two local Telegram Bot API schema snapshots.
//!
//! Reports added, removed, and modified methods, return types, fields,
//! requiredness, subtypes, and `Update` event variants without network access.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use miette::{IntoDiagnostic, Result, WrapErr};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct Spec {
    version: String,
    #[serde(default)]
    release_date: String,
    methods: BTreeMap<String, MethodSpec>,
    types: BTreeMap<String, TypeSpec>,
}

#[derive(Debug, Deserialize)]
struct MethodSpec {
    returns: Vec<String>,
    #[serde(default)]
    fields: Vec<FieldSpec>,
}

#[derive(Debug, Deserialize)]
struct TypeSpec {
    #[serde(default)]
    fields: Vec<FieldSpec>,
    #[serde(default)]
    subtypes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct FieldSpec {
    name: String,
    types: Vec<String>,
    required: bool,
}

/// Summary counts for a single Bot API snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SnapshotStats {
    pub(crate) version: String,
    pub(crate) release_date: String,
    pub(crate) methods: usize,
    pub(crate) method_fields: usize,
    pub(crate) types: usize,
    pub(crate) update_kinds: usize,
}

/// A single field-level change on a method or model struct.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FieldChange {
    pub(crate) name: String,
    pub(crate) old_types: Vec<String>,
    pub(crate) new_types: Vec<String>,
    pub(crate) old_required: bool,
    pub(crate) new_required: bool,
}

/// Method changes between two Bot API snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MethodChange {
    pub(crate) name: String,
    pub(crate) old_returns: Vec<String>,
    pub(crate) new_returns: Vec<String>,
    pub(crate) added_fields: Vec<String>,
    pub(crate) removed_fields: Vec<String>,
    pub(crate) changed_fields: Vec<FieldChange>,
}

/// Type changes between two Bot API snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TypeChange {
    pub(crate) name: String,
    pub(crate) added_subtypes: Vec<String>,
    pub(crate) removed_subtypes: Vec<String>,
    pub(crate) added_fields: Vec<String>,
    pub(crate) removed_fields: Vec<String>,
    pub(crate) changed_fields: Vec<FieldChange>,
}

/// Update event variant changes between two Bot API snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UpdateEventChange {
    pub(crate) field: String,
    pub(crate) old_types: Vec<String>,
    pub(crate) new_types: Vec<String>,
}

/// Complete structural diff between two Bot API specs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpecDiff {
    pub(crate) old: SnapshotStats,
    pub(crate) new: SnapshotStats,
    pub(crate) added_methods: Vec<String>,
    pub(crate) removed_methods: Vec<String>,
    pub(crate) changed_methods: Vec<MethodChange>,
    pub(crate) added_types: Vec<String>,
    pub(crate) removed_types: Vec<String>,
    pub(crate) changed_types: Vec<TypeChange>,
    pub(crate) added_update_events: Vec<String>,
    pub(crate) removed_update_events: Vec<String>,
    pub(crate) changed_update_events: Vec<UpdateEventChange>,
}

impl SpecDiff {
    /// Returns `true` if there are no method, type, or update-event differences.
    pub(crate) fn is_empty(&self) -> bool {
        self.added_methods.is_empty()
            && self.removed_methods.is_empty()
            && self.changed_methods.is_empty()
            && self.added_types.is_empty()
            && self.removed_types.is_empty()
            && self.changed_types.is_empty()
            && self.added_update_events.is_empty()
            && self.removed_update_events.is_empty()
            && self.changed_update_events.is_empty()
    }

    /// Render a deterministic human-readable report.
    pub(crate) fn render(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "{} ({}) -> {} ({})",
            self.old.version, self.old.release_date, self.new.version, self.new.release_date
        );
        let _ = writeln!(
            out,
            "Counts: methods {} -> {}, method_fields {} -> {}, types {} -> {}, update_kinds {} -> {}",
            self.old.methods,
            self.new.methods,
            self.old.method_fields,
            self.new.method_fields,
            self.old.types,
            self.new.types,
            self.old.update_kinds,
            self.new.update_kinds,
        );
        if self.is_empty() {
            let _ = writeln!(out, "No schema differences.");
            return out;
        }
        self.render_methods(&mut out);
        self.render_types(&mut out);
        self.render_update_events(&mut out);
        self.render_dsl_impact(&mut out);
        out
    }

    fn render_dsl_impact(&self, out: &mut String) {
        let mut impacted_constructors = BTreeSet::new();
        for m in &self.added_methods {
            impacted_constructors.insert(pascal_case(m));
        }
        for m in &self.removed_methods {
            impacted_constructors.insert(pascal_case(m));
        }
        for m in &self.changed_methods {
            impacted_constructors.insert(pascal_case(&m.name));
        }
        let mut impacted_handlers = BTreeSet::new();
        for ev in &self.added_update_events {
            impacted_handlers.insert(ev.clone());
        }
        for ev in &self.removed_update_events {
            impacted_handlers.insert(ev.clone());
        }
        for ev in &self.changed_update_events {
            impacted_handlers.insert(ev.field.clone());
        }
        if !impacted_constructors.is_empty() || !impacted_handlers.is_empty() {
            let _ = writeln!(out, "DSL impact:");
            if !impacted_constructors.is_empty() {
                let list: Vec<_> = impacted_constructors.into_iter().collect();
                let _ = writeln!(out, "  affected request constructors: {}", list.join(", "));
            }
            if !impacted_handlers.is_empty() {
                let list: Vec<_> = impacted_handlers.into_iter().collect();
                let _ = writeln!(
                    out,
                    "  affected router update handlers: {}",
                    list.join(", ")
                );
            }
        }
    }

    fn render_methods(&self, out: &mut String) {
        if !self.added_methods.is_empty() {
            let _ = writeln!(out, "Added methods: {}", self.added_methods.join(", "));
        }
        if !self.removed_methods.is_empty() {
            let _ = writeln!(out, "Removed methods: {}", self.removed_methods.join(", "));
        }
        for method in &self.changed_methods {
            let _ = writeln!(out, "Changed method `{}`:", method.name);
            if method.old_returns != method.new_returns {
                let _ = writeln!(
                    out,
                    "  returns: {:?} -> {:?}",
                    method.old_returns, method.new_returns
                );
            }
            render_field_diff(
                out,
                &method.added_fields,
                &method.removed_fields,
                &method.changed_fields,
            );
        }
    }

    fn render_types(&self, out: &mut String) {
        if !self.added_types.is_empty() {
            let _ = writeln!(out, "Added types: {}", self.added_types.join(", "));
        }
        if !self.removed_types.is_empty() {
            let _ = writeln!(out, "Removed types: {}", self.removed_types.join(", "));
        }
        for ty in &self.changed_types {
            let _ = writeln!(out, "Changed type `{}`:", ty.name);
            if !ty.added_subtypes.is_empty() {
                let _ = writeln!(out, "  +subtypes: {}", ty.added_subtypes.join(", "));
            }
            if !ty.removed_subtypes.is_empty() {
                let _ = writeln!(out, "  -subtypes: {}", ty.removed_subtypes.join(", "));
            }
            render_field_diff(
                out,
                &ty.added_fields,
                &ty.removed_fields,
                &ty.changed_fields,
            );
        }
    }

    fn render_update_events(&self, out: &mut String) {
        if !self.added_update_events.is_empty() {
            let _ = writeln!(
                out,
                "Added Update events: {}",
                self.added_update_events.join(", ")
            );
        }
        if !self.removed_update_events.is_empty() {
            let _ = writeln!(
                out,
                "Removed Update events: {}",
                self.removed_update_events.join(", ")
            );
        }
        for event in &self.changed_update_events {
            let _ = writeln!(
                out,
                "Changed Update event `{}`: {:?} -> {:?}",
                event.field, event.old_types, event.new_types
            );
        }
    }
}

fn pascal_case(raw: &str) -> String {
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

fn render_field_diff(
    out: &mut String,
    added: &[String],
    removed: &[String],
    changed: &[FieldChange],
) {
    if !added.is_empty() {
        let _ = writeln!(out, "  +fields: {}", added.join(", "));
    }
    if !removed.is_empty() {
        let _ = writeln!(out, "  -fields: {}", removed.join(", "));
    }
    for field in changed {
        let _ = writeln!(
            out,
            "  ~field `{}`: ({:?}, required={}) -> ({:?}, required={})",
            field.name, field.old_types, field.old_required, field.new_types, field.new_required
        );
    }
}

pub(super) fn run(old_path: &Path, new_path: &Path) -> Result<()> {
    let old_bytes = fs::read(old_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", old_path.display()))?;
    let new_bytes = fs::read(new_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", new_path.display()))?;
    let diff = diff_json(&old_bytes, &new_bytes)?;
    print!("{}", diff.render());
    Ok(())
}

pub(crate) fn diff_json(old_bytes: &[u8], new_bytes: &[u8]) -> Result<SpecDiff> {
    let old: Spec = serde_json::from_slice(old_bytes)
        .into_diagnostic()
        .wrap_err("failed to parse old Bot API snapshot")?;
    let new: Spec = serde_json::from_slice(new_bytes)
        .into_diagnostic()
        .wrap_err("failed to parse new Bot API snapshot")?;
    Ok(compute_diff(&old, &new))
}

fn update_events(spec: &Spec) -> BTreeMap<&str, &[String]> {
    spec.types
        .get("Update")
        .into_iter()
        .flat_map(|u| &u.fields)
        .filter(|f| !f.required)
        .map(|f| (f.name.as_str(), f.types.as_slice()))
        .collect()
}

fn stats(spec: &Spec) -> SnapshotStats {
    let method_fields = spec.methods.values().map(|m| m.fields.len()).sum();
    let update_kinds = spec
        .types
        .get("Update")
        .map_or(0, |u| u.fields.iter().filter(|f| !f.required).count());
    SnapshotStats {
        version: spec.version.clone(),
        release_date: spec.release_date.clone(),
        methods: spec.methods.len(),
        method_fields,
        types: spec.types.len(),
        update_kinds,
    }
}

fn diff_fields(
    old: &[FieldSpec],
    new: &[FieldSpec],
) -> (Vec<String>, Vec<String>, Vec<FieldChange>) {
    let old_map: BTreeMap<&str, &FieldSpec> = old.iter().map(|f| (f.name.as_str(), f)).collect();
    let new_map: BTreeMap<&str, &FieldSpec> = new.iter().map(|f| (f.name.as_str(), f)).collect();
    let added = new_map
        .keys()
        .filter(|k| !old_map.contains_key(*k))
        .map(|k| (*k).to_owned())
        .collect();
    let removed = old_map
        .keys()
        .filter(|k| !new_map.contains_key(*k))
        .map(|k| (*k).to_owned())
        .collect();
    let mut changed = Vec::new();
    for (name, old_field) in &old_map {
        if let Some(new_field) = new_map.get(name)
            && (old_field.types != new_field.types || old_field.required != new_field.required)
        {
            changed.push(FieldChange {
                name: (*name).to_owned(),
                old_types: old_field.types.clone(),
                new_types: new_field.types.clone(),
                old_required: old_field.required,
                new_required: new_field.required,
            });
        }
    }
    (added, removed, changed)
}

fn diff_methods(
    old: &BTreeMap<String, MethodSpec>,
    new: &BTreeMap<String, MethodSpec>,
) -> (Vec<String>, Vec<String>, Vec<MethodChange>) {
    let added = new
        .keys()
        .filter(|k| !old.contains_key(*k))
        .cloned()
        .collect();
    let removed = old
        .keys()
        .filter(|k| !new.contains_key(*k))
        .cloned()
        .collect();
    let mut changed = Vec::new();
    for (name, old_method) in old {
        if let Some(new_method) = new.get(name) {
            let (added_fields, removed_fields, changed_fields) =
                diff_fields(&old_method.fields, &new_method.fields);
            if old_method.returns != new_method.returns
                || !added_fields.is_empty()
                || !removed_fields.is_empty()
                || !changed_fields.is_empty()
            {
                changed.push(MethodChange {
                    name: name.clone(),
                    old_returns: old_method.returns.clone(),
                    new_returns: new_method.returns.clone(),
                    added_fields,
                    removed_fields,
                    changed_fields,
                });
            }
        }
    }
    (added, removed, changed)
}

fn diff_types(
    old: &BTreeMap<String, TypeSpec>,
    new: &BTreeMap<String, TypeSpec>,
) -> (Vec<String>, Vec<String>, Vec<TypeChange>) {
    let added = new
        .keys()
        .filter(|k| !old.contains_key(*k))
        .cloned()
        .collect();
    let removed = old
        .keys()
        .filter(|k| !new.contains_key(*k))
        .cloned()
        .collect();
    let mut changed = Vec::new();
    for (name, old_ty) in old {
        if let Some(new_ty) = new.get(name) {
            let old_subs: BTreeSet<&str> = old_ty.subtypes.iter().map(String::as_str).collect();
            let new_subs: BTreeSet<&str> = new_ty.subtypes.iter().map(String::as_str).collect();
            let added_subtypes: Vec<_> = new_subs
                .difference(&old_subs)
                .map(|s| (*s).to_owned())
                .collect();
            let removed_subtypes: Vec<_> = old_subs
                .difference(&new_subs)
                .map(|s| (*s).to_owned())
                .collect();
            let (added_fields, removed_fields, changed_fields) =
                diff_fields(&old_ty.fields, &new_ty.fields);
            if !added_subtypes.is_empty()
                || !removed_subtypes.is_empty()
                || !added_fields.is_empty()
                || !removed_fields.is_empty()
                || !changed_fields.is_empty()
            {
                changed.push(TypeChange {
                    name: name.clone(),
                    added_subtypes,
                    removed_subtypes,
                    added_fields,
                    removed_fields,
                    changed_fields,
                });
            }
        }
    }
    (added, removed, changed)
}

fn diff_update_events(
    old: &Spec,
    new: &Spec,
) -> (Vec<String>, Vec<String>, Vec<UpdateEventChange>) {
    let old_events = update_events(old);
    let new_events = update_events(new);
    let added = new_events
        .keys()
        .filter(|k| !old_events.contains_key(*k))
        .map(|k| (*k).to_owned())
        .collect();
    let removed = old_events
        .keys()
        .filter(|k| !new_events.contains_key(*k))
        .map(|k| (*k).to_owned())
        .collect();
    let mut changed = Vec::new();
    for (field, old_types) in &old_events {
        if let Some(new_types) = new_events.get(field)
            && old_types != new_types
        {
            changed.push(UpdateEventChange {
                field: (*field).to_owned(),
                old_types: (*old_types).to_vec(),
                new_types: (*new_types).to_vec(),
            });
        }
    }
    (added, removed, changed)
}

fn compute_diff(old: &Spec, new: &Spec) -> SpecDiff {
    let (added_methods, removed_methods, changed_methods) =
        diff_methods(&old.methods, &new.methods);
    let (added_types, removed_types, changed_types) = diff_types(&old.types, &new.types);
    let (added_update_events, removed_update_events, changed_update_events) =
        diff_update_events(old, new);
    SpecDiff {
        old: stats(old),
        new: stats(new),
        added_methods,
        removed_methods,
        changed_methods,
        added_types,
        removed_types,
        changed_types,
        added_update_events,
        removed_update_events,
        changed_update_events,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use serde_json::{Value, from_str, to_vec};

    #[test]
    fn real_snapshots_match_bot_api_10_4_to_10_5_changelog() {
        let old = include_bytes!("../../codegen/telegram/snapshots/10.4.json");
        let new = include_bytes!("../../codegen/telegram/api.json");
        let diff = diff_json(old, new).expect("diff 10.4 -> 10.5");

        assert_eq!(diff.old.version, "Bot API 10.4");
        assert_eq!(diff.new.version, "Bot API 10.5");
        assert_eq!(
            (
                diff.old.methods,
                diff.old.method_fields,
                diff.old.types,
                diff.old.update_kinds
            ),
            (193, 982, 425, 29)
        );
        assert_eq!(
            (
                diff.new.methods,
                diff.new.method_fields,
                diff.new.types,
                diff.new.update_kinds
            ),
            (194, 997, 426, 29)
        );

        assert_eq!(diff.added_methods, ["setMySettings"]);
        assert!(diff.removed_methods.is_empty());
        assert_eq!(diff.changed_methods.len(), 1);
        assert_eq!(diff.changed_methods[0].name, "getMe");
        assert_eq!(diff.changed_methods[0].old_returns, ["User"]);
        assert_eq!(diff.changed_methods[0].new_returns, ["BotFullInfo"]);

        assert_eq!(diff.added_types, ["BotFullInfo"]);
        assert!(diff.removed_types.is_empty());
        let changed_names: Vec<_> = diff.changed_types.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            changed_names,
            [
                "InputRichBlockExpandableBlockQuotation",
                "RichBlockExpandableBlockQuotation",
                "User",
                "WriteAccessAllowed",
            ]
        );
        assert_eq!(diff.changed_types[0].removed_fields, ["text"]);
        assert_eq!(diff.changed_types[0].added_fields, ["blocks"]);
        assert_eq!(diff.changed_types[1].removed_fields, ["text"]);
        assert_eq!(diff.changed_types[1].added_fields, ["blocks"]);
        assert_eq!(diff.changed_types[2].removed_fields.len(), 10);
        assert_eq!(diff.changed_types[3].added_fields, ["inviter"]);
        assert!(diff.added_update_events.is_empty());
        assert!(diff.removed_update_events.is_empty());
        assert!(diff.changed_update_events.is_empty());
    }

    #[test]
    fn detects_type_requiredness_and_event_changes_without_changing_method_count() {
        let base_str = include_str!("../../codegen/telegram/api.json");
        let mut mutated: Value = from_str(base_str).expect("spec json");

        // Mutate a field type and requiredness without adding or removing any method.
        let send_fields = mutated["methods"]["sendMessage"]["fields"]
            .as_array_mut()
            .expect("sendMessage fields");
        let text = send_fields
            .iter_mut()
            .find(|f| f["name"] == "text")
            .expect("text field");
        text["types"] = serde_json::json!(["Integer"]);
        text["required"] = serde_json::json!(false);

        // Mutate an Update event payload type without changing count.
        let update_fields = mutated["types"]["Update"]["fields"]
            .as_array_mut()
            .expect("Update fields");
        let msg = update_fields
            .iter_mut()
            .find(|f| f["name"] == "message")
            .expect("message event");
        msg["types"] = serde_json::json!(["BotFullInfo"]);

        let mutated_bytes = to_vec(&mutated).expect("serialize mutated spec");
        let diff = diff_json(base_str.as_bytes(), &mutated_bytes).expect("diff mutated");
        assert!(!diff.is_empty());
        assert_eq!(diff.old.methods, diff.new.methods);
        assert_eq!(diff.changed_methods.len(), 1);
        assert_eq!(diff.changed_methods[0].name, "sendMessage");
        assert_eq!(diff.changed_methods[0].changed_fields.len(), 1);
        assert_eq!(diff.changed_methods[0].changed_fields[0].name, "text");
        assert_eq!(
            diff.changed_methods[0].changed_fields[0].new_types,
            ["Integer"]
        );
        assert!(!diff.changed_methods[0].changed_fields[0].new_required);
        assert_eq!(diff.changed_update_events.len(), 1);
        assert_eq!(diff.changed_update_events[0].field, "message");
        assert_eq!(diff.changed_update_events[0].new_types, ["BotFullInfo"]);
        let rendered = diff.render();
        assert!(rendered.contains("affected request constructors: SendMessage"));
        assert!(rendered.contains("affected router update handlers: message"));
    }

    #[test]
    fn control_addition_of_field_and_update_event_appears_in_dsl_impact_report() {
        let base_str = include_str!("../../codegen/telegram/api.json");
        let mut mutated: Value = from_str(base_str).expect("spec json");

        mutated["methods"]["sendMessage"]["fields"]
            .as_array_mut()
            .expect("sendMessage fields")
            .push(serde_json::json!({
                "name": "priority_hint",
                "types": ["String"],
                "required": false,
                "description": "Control synthetic field"
            }));
        mutated["types"]["Update"]["fields"]
            .as_array_mut()
            .expect("Update fields")
            .push(serde_json::json!({
                "name": "future_story_reaction",
                "types": ["MessageReactionUpdated"],
                "required": false,
                "description": "Control synthetic update event"
            }));

        let mutated_bytes = to_vec(&mutated).expect("serialize mutated");
        let diff = diff_json(base_str.as_bytes(), &mutated_bytes).expect("diff");
        let rendered = diff.render();
        assert!(rendered.contains("+fields: priority_hint"));
        assert!(rendered.contains("Added Update events: future_story_reaction"));
        assert!(rendered.contains("affected request constructors: SendMessage"));
        assert!(rendered.contains("affected router update handlers: future_story_reaction"));
    }
}
