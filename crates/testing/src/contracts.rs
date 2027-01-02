//! CI contract compatibility checker for owners, commands, events, and partition keys (`X07`, `X13`, `X14`).
//!
//! Compares a baseline [`ContractCatalog`] against a candidate catalog:
//! - Additive optional fields and new commands/events pass automatically;
//! - Removed fields, changed field types, new required fields, incompatible schema versions
//!   without an explicit [`MigrationNote`], and changed partition keys fail CI while naming
//!   both the owning domain and every affected consumer.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One typed field inside a command or event schema (`X07`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldSchema {
    /// Wire/JSON field name.
    pub name: String,
    /// Canonical logical type string (e.g. `"string"`, `"u64"`, `"Option<string>"`).
    pub field_type: String,
    /// `true` when existing payloads/producers must always supply this field.
    pub required: bool,
}

/// Versioned schema describing one command or domain event (`X07`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageSchema {
    /// Stable command or event name (e.g. `"PlaceHold"`, `"MessageRecorded"`).
    pub name: String,
    /// Explicit schema version integer (`1`, `2`, ...).
    pub schema_version: u32,
    /// Ordered field definitions.
    pub fields: Vec<FieldSchema>,
}

/// Contract catalog entry for one authoritative state owner (`X07`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerContractSchema {
    /// Owner identifier (e.g. `"support.case"`, `"booking.room"`).
    pub owner_name: String,
    /// Partition key defining single-writer ordering and sharding (e.g. `"(org_id, case_id)"`).
    pub partition_key: String,
    /// Accepted commands.
    pub commands: Vec<MessageSchema>,
    /// Emitted domain events.
    pub events: Vec<MessageSchema>,
    /// Known downstream consumers / projections / adapters affected by breaking changes.
    pub consumers: Vec<String>,
}

/// Versioned contract catalog checked in CI and rendered by Atlas diffs (`X07`, `X13`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractCatalog {
    /// Logical application name.
    pub app_name: String,
    /// Authoritative owner contracts.
    pub owners: Vec<OwnerContractSchema>,
}

/// Explicit migration declaration permitting an intentional schema version transition (`X07`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationNote {
    /// Affected owner name.
    pub owner_name: String,
    /// Command, event, or `"partition_key"` covered by this migration.
    pub target_name: String,
    /// Prior schema version.
    pub from_version: u32,
    /// Target schema version.
    pub to_version: u32,
    /// Stable migration identifier or ADR reference.
    pub migration_id: String,
}

/// Compatibility classification for one contract diff finding (`X07`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractChangeSeverity {
    /// Backward-compatible evolution (allowed in CI without migration).
    Compatible,
    /// Explicitly migrated breaking change backed by a matching [`MigrationNote`].
    Migrated,
    /// Unmigrated breaking change (fails CI).
    Breaking,
}

/// Specific category of contract change detected by [`diff_contract_catalogs`] (`X07`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ContractChangeKind {
    /// Compatible optional field added to a command or event.
    OptionalFieldAdded {
        /// Added field name.
        field: String,
    },
    /// Compatible new command or event added.
    MessageAdded,
    /// Breaking: existing field removed.
    FieldRemoved {
        /// Removed field name.
        field: String,
    },
    /// Breaking: new required field added without default/optionality.
    RequiredFieldAdded {
        /// Newly required field name.
        field: String,
    },
    /// Breaking: field type changed incompatibly.
    FieldTypeChanged {
        /// Field name.
        field: String,
        /// Baseline type.
        old_type: String,
        /// Candidate type.
        new_type: String,
    },
    /// Breaking: field became stricter (`optional -> required`).
    FieldTightenedToRequired {
        /// Field name.
        field: String,
    },
    /// Breaking unless accompanied by a [`MigrationNote`]: schema version changed incompatibly.
    IncompatibleSchemaVersion {
        /// Baseline version.
        old_version: u32,
        /// Candidate version.
        new_version: u32,
    },
    /// Breaking unless accompanied by a [`MigrationNote`]: owner partition key changed.
    PartitionKeyChanged {
        /// Baseline partition key.
        old_key: String,
        /// Candidate partition key.
        new_key: String,
    },
    /// Breaking: owner or message removed completely.
    Removed,
}

/// One diagnostic finding emitted by [`diff_contract_catalogs`] (`X07`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractFinding {
    /// Compatibility severity.
    pub severity: ContractChangeSeverity,
    /// Owning aggregate / domain name.
    pub owner_name: String,
    /// Command/event name or `"<owner>"`.
    pub target_name: String,
    /// Exact kind of contract change.
    pub kind: ContractChangeKind,
    /// Downstream consumers impacted by this change.
    pub affected_consumers: Vec<String>,
    /// Human-readable actionable diagnostic.
    pub detail: String,
}

/// Aggregate CI report returned by [`diff_contract_catalogs`] (`X07`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractDiffReport {
    /// `true` when zero unmigrated breaking findings exist.
    pub passed: bool,
    /// All compatible, migrated, and breaking findings in deterministic order.
    pub findings: Vec<ContractFinding>,
    /// Count of compatible changes.
    pub compatible_count: usize,
    /// Count of explicitly migrated version transitions.
    pub migrated_count: usize,
    /// Count of blocking breaking changes.
    pub breaking_count: usize,
}

fn find_migration<'a>(
    migrations: &'a [MigrationNote],
    owner: &str,
    target: &str,
    from_version: u32,
    to_version: u32,
) -> Option<&'a MigrationNote> {
    migrations.iter().find(|m| {
        m.owner_name == owner
            && m.target_name == target
            && m.from_version == from_version
            && m.to_version == to_version
            && !m.migration_id.trim().is_empty()
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive field-by-field and version-by-version schema diff for commands and events"
)]
fn diff_message_list(
    owner: &OwnerContractSchema,
    category: &str,
    old_msgs: &[MessageSchema],
    new_msgs: &[MessageSchema],
    migrations: &[MigrationNote],
    findings: &mut Vec<ContractFinding>,
) {
    let old_map: BTreeMap<&str, &MessageSchema> =
        old_msgs.iter().map(|m| (m.name.as_str(), m)).collect();
    let new_map: BTreeMap<&str, &MessageSchema> =
        new_msgs.iter().map(|m| (m.name.as_str(), m)).collect();

    for (name, old_msg) in &old_map {
        let Some(new_msg) = new_map.get(name) else {
            findings.push(ContractFinding {
                severity: ContractChangeSeverity::Breaking,
                owner_name: owner.owner_name.clone(),
                target_name: format!("{category}:{name}"),
                kind: ContractChangeKind::Removed,
                affected_consumers: owner.consumers.clone(),
                detail: format!(
                    "{category} `{name}` removed from owner `{}`; impacts consumers {:?}",
                    owner.owner_name, owner.consumers
                ),
            });
            continue;
        };

        let migrated_note = if old_msg.schema_version == new_msg.schema_version {
            None
        } else {
            find_migration(
                migrations,
                &owner.owner_name,
                name,
                old_msg.schema_version,
                new_msg.schema_version,
            )
        };

        if old_msg.schema_version != new_msg.schema_version {
            if let Some(note) = migrated_note {
                findings.push(ContractFinding {
                    severity: ContractChangeSeverity::Migrated,
                    owner_name: owner.owner_name.clone(),
                    target_name: format!("{category}:{name}"),
                    kind: ContractChangeKind::IncompatibleSchemaVersion {
                        old_version: old_msg.schema_version,
                        new_version: new_msg.schema_version,
                    },
                    affected_consumers: owner.consumers.clone(),
                    detail: format!(
                        "{category} `{name}` upgraded v{} -> v{} under migration `{}`",
                        old_msg.schema_version, new_msg.schema_version, note.migration_id
                    ),
                });
            } else {
                findings.push(ContractFinding {
                    severity: ContractChangeSeverity::Breaking,
                    owner_name: owner.owner_name.clone(),
                    target_name: format!("{category}:{name}"),
                    kind: ContractChangeKind::IncompatibleSchemaVersion {
                        old_version: old_msg.schema_version,
                        new_version: new_msg.schema_version,
                    },
                    affected_consumers: owner.consumers.clone(),
                    detail: format!(
                        "{category} `{name}` on owner `{}` changed schema version v{} -> v{} without a declared MigrationNote; impacts {:?}",
                        owner.owner_name, old_msg.schema_version, new_msg.schema_version, owner.consumers
                    ),
                });
            }
        }

        let old_fields: BTreeMap<&str, &FieldSchema> = old_msg
            .fields
            .iter()
            .map(|f| (f.name.as_str(), f))
            .collect();
        let new_fields: BTreeMap<&str, &FieldSchema> = new_msg
            .fields
            .iter()
            .map(|f| (f.name.as_str(), f))
            .collect();

        for (fname, old_f) in &old_fields {
            match new_fields.get(fname) {
                None => {
                    let severity = if migrated_note.is_some() {
                        ContractChangeSeverity::Migrated
                    } else {
                        ContractChangeSeverity::Breaking
                    };
                    findings.push(ContractFinding {
                        severity,
                        owner_name: owner.owner_name.clone(),
                        target_name: format!("{category}:{name}"),
                        kind: ContractChangeKind::FieldRemoved {
                            field: (*fname).to_owned(),
                        },
                        affected_consumers: owner.consumers.clone(),
                        detail: format!(
                            "field `{fname}` removed from {category} `{name}` on owner `{}`; impacts {:?}",
                            owner.owner_name, owner.consumers
                        ),
                    });
                }
                Some(new_f) => {
                    if old_f.field_type != new_f.field_type {
                        let severity = if migrated_note.is_some() {
                            ContractChangeSeverity::Migrated
                        } else {
                            ContractChangeSeverity::Breaking
                        };
                        findings.push(ContractFinding {
                            severity,
                            owner_name: owner.owner_name.clone(),
                            target_name: format!("{category}:{name}"),
                            kind: ContractChangeKind::FieldTypeChanged {
                                field: (*fname).to_owned(),
                                old_type: old_f.field_type.clone(),
                                new_type: new_f.field_type.clone(),
                            },
                            affected_consumers: owner.consumers.clone(),
                            detail: format!(
                                "field `{fname}` on {category} `{name}` (owner `{}`) changed type `{}` -> `{}`; impacts {:?}",
                                owner.owner_name, old_f.field_type, new_f.field_type, owner.consumers
                            ),
                        });
                    }
                    if !old_f.required && new_f.required {
                        let severity = if migrated_note.is_some() {
                            ContractChangeSeverity::Migrated
                        } else {
                            ContractChangeSeverity::Breaking
                        };
                        findings.push(ContractFinding {
                            severity,
                            owner_name: owner.owner_name.clone(),
                            target_name: format!("{category}:{name}"),
                            kind: ContractChangeKind::FieldTightenedToRequired {
                                field: (*fname).to_owned(),
                            },
                            affected_consumers: owner.consumers.clone(),
                            detail: format!(
                                "optional field `{fname}` tightened to required on {category} `{name}` (owner `{}`); impacts {:?}",
                                owner.owner_name, owner.consumers
                            ),
                        });
                    }
                }
            }
        }

        for (fname, new_f) in &new_fields {
            if old_fields.contains_key(fname) {
                continue;
            }
            if new_f.required {
                let severity = if migrated_note.is_some() {
                    ContractChangeSeverity::Migrated
                } else {
                    ContractChangeSeverity::Breaking
                };
                findings.push(ContractFinding {
                    severity,
                    owner_name: owner.owner_name.clone(),
                    target_name: format!("{category}:{name}"),
                    kind: ContractChangeKind::RequiredFieldAdded {
                        field: (*fname).to_owned(),
                    },
                    affected_consumers: owner.consumers.clone(),
                    detail: format!(
                        "new required field `{fname}` added to {category} `{name}` on owner `{}` without optional fallback; impacts {:?}",
                        owner.owner_name, owner.consumers
                    ),
                });
            } else {
                findings.push(ContractFinding {
                    severity: ContractChangeSeverity::Compatible,
                    owner_name: owner.owner_name.clone(),
                    target_name: format!("{category}:{name}"),
                    kind: ContractChangeKind::OptionalFieldAdded {
                        field: (*fname).to_owned(),
                    },
                    affected_consumers: owner.consumers.clone(),
                    detail: format!(
                        "compatible optional field `{fname}` added to {category} `{name}` on owner `{}`",
                        owner.owner_name
                    ),
                });
            }
        }
    }

    for name in new_map.keys() {
        if !old_map.contains_key(name) {
            findings.push(ContractFinding {
                severity: ContractChangeSeverity::Compatible,
                owner_name: owner.owner_name.clone(),
                target_name: format!("{category}:{name}"),
                kind: ContractChangeKind::MessageAdded,
                affected_consumers: owner.consumers.clone(),
                detail: format!(
                    "new {category} `{name}` added to owner `{}`",
                    owner.owner_name
                ),
            });
        }
    }
}

/// Compare `baseline` against `candidate` contract catalogs for CI compatibility gating (`X07`).
#[must_use]
pub fn diff_contract_catalogs(
    baseline: &ContractCatalog,
    candidate: &ContractCatalog,
    migrations: &[MigrationNote],
) -> ContractDiffReport {
    let old_owners: BTreeMap<&str, &OwnerContractSchema> = baseline
        .owners
        .iter()
        .map(|o| (o.owner_name.as_str(), o))
        .collect();
    let new_owners: BTreeMap<&str, &OwnerContractSchema> = candidate
        .owners
        .iter()
        .map(|o| (o.owner_name.as_str(), o))
        .collect();

    let mut findings = Vec::new();
    for (name, old_owner) in &old_owners {
        let Some(new_owner) = new_owners.get(name) else {
            findings.push(ContractFinding {
                severity: ContractChangeSeverity::Breaking,
                owner_name: (*name).to_owned(),
                target_name: String::from("<owner>"),
                kind: ContractChangeKind::Removed,
                affected_consumers: old_owner.consumers.clone(),
                detail: format!(
                    "owner `{name}` removed from contract catalog; impacts consumers {:?}",
                    old_owner.consumers
                ),
            });
            continue;
        };

        if old_owner.partition_key != new_owner.partition_key {
            let migrated = migrations.iter().find(|m| {
                m.owner_name == old_owner.owner_name
                    && m.target_name == "partition_key"
                    && !m.migration_id.trim().is_empty()
            });
            findings.push(ContractFinding {
                severity: if migrated.is_some() {
                    ContractChangeSeverity::Migrated
                } else {
                    ContractChangeSeverity::Breaking
                },
                owner_name: old_owner.owner_name.clone(),
                target_name: String::from("partition_key"),
                kind: ContractChangeKind::PartitionKeyChanged {
                    old_key: old_owner.partition_key.clone(),
                    new_key: new_owner.partition_key.clone(),
                },
                affected_consumers: old_owner.consumers.clone(),
                detail: format!(
                    "owner `{}` changed partition_key `{}` -> `{}`; impacts consumers {:?}",
                    old_owner.owner_name,
                    old_owner.partition_key,
                    new_owner.partition_key,
                    old_owner.consumers
                ),
            });
        }

        diff_message_list(
            old_owner,
            "command",
            &old_owner.commands,
            &new_owner.commands,
            migrations,
            &mut findings,
        );
        diff_message_list(
            old_owner,
            "event",
            &old_owner.events,
            &new_owner.events,
            migrations,
            &mut findings,
        );
    }

    let compatible_count = findings
        .iter()
        .filter(|f| f.severity == ContractChangeSeverity::Compatible)
        .count();
    let migrated_count = findings
        .iter()
        .filter(|f| f.severity == ContractChangeSeverity::Migrated)
        .count();
    let breaking_count = findings
        .iter()
        .filter(|f| f.severity == ContractChangeSeverity::Breaking)
        .count();

    ContractDiffReport {
        passed: breaking_count == 0,
        findings,
        compatible_count,
        migrated_count,
        breaking_count,
    }
}
