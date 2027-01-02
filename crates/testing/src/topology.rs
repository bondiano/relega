//! Execution topology validation and deployment diffing (`X06`, `X12`, `X14`).
//!
//! Keeps an application's logical [`AppMetadata`] strictly separate from its concrete
//! deployment environment (local SQLite vs 3-node replicated cluster), binding each
//! logical owner to:
//! - a partition key,
//! - a concrete storage tier and store instance identifier,
//! - a read consistency strategy, and
//! - an atomicity boundary.
//!
//! Rejects impossible atomic operations spanning two independent stores or non-transactional
//! KV-only backends before deployment, and produces deterministic diffs showing every
//! guarantee that changed between local and cluster deployments.

use std::collections::{BTreeMap, BTreeSet};

use relega_core::metadata::AppMetadata;
use serde::{Deserialize, Serialize};

/// Concrete storage tier bound to one logical owner in an [`ExecutionTopology`] (`X06`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentStorageTier {
    /// Volatile in-memory storage (state lost on restart).
    EphemeralMemory,
    /// Single-host SQLite (`WAL` + `PRAGMA synchronous = FULL`).
    LocalSqlite,
    /// Single-primary PostgreSQL database.
    ServerPostgres,
    /// External Redis KV-only store without transactional multi-entity turns.
    ServerRedisKvOnly,
    /// Multi-node quorum-replicated cluster storage (`ClusterDurableHost`).
    ClusterQuorum,
}

impl DeploymentStorageTier {
    /// Whether this tier provides ACID transactional entity turns.
    #[must_use]
    pub const fn supports_transactional_entity_turns(self) -> bool {
        !matches!(self, Self::ServerRedisKvOnly)
    }

    /// Whether this tier survives process restarts.
    #[must_use]
    pub const fn survives_restart(self) -> bool {
        !matches!(self, Self::EphemeralMemory)
    }

    /// Whether this tier replicates writes across a multi-node quorum.
    #[must_use]
    pub const fn is_quorum_replicated(self) -> bool {
        matches!(self, Self::ClusterQuorum)
    }
}

/// Read consistency strategy used by queries against an owner (`X06`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadStrategy {
    /// Direct in-process memory read on a single host.
    LocalInProcess,
    /// Primary-database read-your-writes snapshot.
    ReadYourWritesPrimary,
    /// Clock-free quorum `ReadIndex` against replicated MVCC state.
    LinearizableReadIndex,
    /// Asynchronous event-sourced read projection (may lag authoritative owner).
    EventualProjection,
}

/// Atomicity scope guaranteed for commands touching an owner (`X06`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AtomicityBoundary {
    /// Atomic strictly within one single partitioned entity key.
    SingleEntityTransaction,
    /// Atomic across multiple entity keys colocated inside the same transactional database.
    SingleStoreMultiEntity,
    /// Cross-owner workflows must use an asynchronous durable saga with compensation (`X08`).
    CrossStoreSagaOnly,
}

/// Deployment binding attaching one logical [`AppMetadata`] owner to physical execution settings (`X06`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerExecutionBinding {
    /// Logical owner name matching `OwnerMetadata::name` (e.g. `"booking.room"`).
    pub owner_name: String,
    /// Partition key expression used for sharding / actor addressing (e.g. `"room_id"`).
    pub partition_key: String,
    /// Backing storage tier.
    pub storage_tier: DeploymentStorageTier,
    /// Logical store instance identifier (e.g. `"sqlite-main"`, `"cluster-sharded-a"`, `"pg-billing"`).
    /// Two owners with distinct `store_instance_id`s live in independent failure/transaction domains.
    pub store_instance_id: String,
    /// Read consistency strategy for queries.
    pub read_strategy: ReadStrategy,
    /// Atomicity scope available for commands on this owner.
    pub atomicity_boundary: AtomicityBoundary,
}

/// Declared atomic operation asserting that all listed owners commit in one atomic transaction (`X06`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclaredAtomicOperation {
    /// Operation name (e.g. `"hold_and_confirm_order"`).
    pub operation_name: String,
    /// Logical owners that the caller claims commit atomically together.
    pub involved_owners: Vec<String>,
}

/// Concrete deployment topology attached to a logical [`AppMetadata`] model (`X06`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionTopology {
    /// Environment or profile label (e.g. `"local-sqlite"`, `"prod-cluster-3node"`).
    pub deployment_name: String,
    /// Logical application name matching `AppMetadata::app_name`.
    pub app_name: String,
    /// Per-owner deployment bindings.
    pub bindings: Vec<OwnerExecutionBinding>,
    /// Optional atomic multi-owner operation assertions validated against store boundaries.
    #[serde(default)]
    pub atomic_operations: Vec<DeclaredAtomicOperation>,
}

/// Structural violation detected while validating an [`ExecutionTopology`] (`X06`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TopologyViolation {
    /// An owner present in [`AppMetadata`] has no binding in [`ExecutionTopology`].
    MissingOwnerBinding {
        /// Unbound logical owner name.
        owner_name: String,
    },
    /// A binding claims transactional atomicity on a non-transactional storage tier (e.g. Redis KV).
    UnsupportedStorageAtomicity {
        /// Offending owner name.
        owner_name: String,
        /// Configured storage tier.
        storage_tier: DeploymentStorageTier,
        /// Requested atomicity boundary.
        atomicity_boundary: AtomicityBoundary,
    },
    /// An atomic operation spans two independent stores or owners restricted to single-entity/saga boundaries.
    ImpossibleCrossStoreAtomicity {
        /// Violating operation name.
        operation_name: String,
        /// Owners involved in the declared atomic operation.
        owners: Vec<String>,
        /// Distinct independent `(storage_tier, store_instance_id)` boundaries crossed.
        distinct_stores: Vec<String>,
        /// Human-readable remediation guidance.
        reason: String,
    },
}

/// Validation report returned by [`validate_execution_topology`] (`X06`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopologyAuditReport {
    /// `true` when zero topology violations exist.
    pub passed: bool,
    /// Blocking topology errors.
    pub violations: Vec<TopologyViolation>,
}

/// Validate that `topology` covers every logical owner in `app` and never claims an
/// impossible atomic transaction across independent stores (`X06`).
#[must_use]
pub fn validate_execution_topology(
    app: &AppMetadata,
    topology: &ExecutionTopology,
) -> TopologyAuditReport {
    let mut violations = Vec::new();
    let by_owner: BTreeMap<&str, &OwnerExecutionBinding> = topology
        .bindings
        .iter()
        .map(|b| (b.owner_name.as_str(), b))
        .collect();

    for owner in &app.owners {
        if !by_owner.contains_key(owner.name.as_str()) {
            violations.push(TopologyViolation::MissingOwnerBinding {
                owner_name: owner.name.clone(),
            });
        }
    }

    for binding in &topology.bindings {
        if !binding.storage_tier.supports_transactional_entity_turns()
            && matches!(
                binding.atomicity_boundary,
                AtomicityBoundary::SingleEntityTransaction
                    | AtomicityBoundary::SingleStoreMultiEntity
            )
        {
            violations.push(TopologyViolation::UnsupportedStorageAtomicity {
                owner_name: binding.owner_name.clone(),
                storage_tier: binding.storage_tier,
                atomicity_boundary: binding.atomicity_boundary,
            });
        }
    }

    for op in &topology.atomic_operations {
        if op.involved_owners.len() < 2 {
            continue;
        }
        let mut distinct_stores = BTreeSet::new();
        let mut non_multi_owners = Vec::new();
        for owner_name in &op.involved_owners {
            if let Some(binding) = by_owner.get(owner_name.as_str()) {
                distinct_stores.insert(format!(
                    "{:?}:{}",
                    binding.storage_tier, binding.store_instance_id
                ));
                if binding.atomicity_boundary != AtomicityBoundary::SingleStoreMultiEntity {
                    non_multi_owners.push(owner_name.clone());
                }
            } else {
                distinct_stores.insert(format!("unbound:{owner_name}"));
            }
        }
        if distinct_stores.len() > 1 || !non_multi_owners.is_empty() {
            let reason = if distinct_stores.len() > 1 {
                String::from(
                    "atomic operation crosses independent stores; split into a correlated durable saga (X08) with explicit compensation",
                )
            } else {
                format!(
                    "owners {non_multi_owners:?} are scoped to single-entity/saga boundaries and cannot join a multi-entity atomic transaction"
                )
            };
            violations.push(TopologyViolation::ImpossibleCrossStoreAtomicity {
                operation_name: op.operation_name.clone(),
                owners: op.involved_owners.clone(),
                distinct_stores: distinct_stores.into_iter().collect(),
                reason,
            });
        }
    }

    TopologyAuditReport {
        passed: violations.is_empty(),
        violations,
    }
}

/// One guarantee change detected when comparing two deployments of the same logical app (`X06`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerGuaranteeChange {
    /// Affected logical owner name.
    pub owner_name: String,
    /// Guarantee dimension that changed (`"storage_tier"`, `"read_strategy"`, `"atomicity_boundary"`, `"partition_key"`, `"store_instance_id"`, `"quorum_replicated"`).
    pub dimension: String,
    /// Value in the baseline/local deployment.
    pub before: String,
    /// Value in the target/cluster deployment.
    pub after: String,
}

/// Structured deployment diff produced by [`diff_execution_topologies`] (`X06`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopologyDiff {
    /// Baseline deployment label (e.g. `"local-sqlite"`).
    pub from_deployment: String,
    /// Target deployment label (e.g. `"prod-cluster-3node"`).
    pub to_deployment: String,
    /// Deterministic list of changed operational and consistency guarantees.
    pub changes: Vec<OwnerGuaranteeChange>,
}

/// Compare two [`ExecutionTopology`] deployments of the same logical model and surface every
/// changed durability, partitioning, read-consistency, and atomicity guarantee (`X06`).
#[must_use]
pub fn diff_execution_topologies(from: &ExecutionTopology, to: &ExecutionTopology) -> TopologyDiff {
    let left: BTreeMap<&str, &OwnerExecutionBinding> = from
        .bindings
        .iter()
        .map(|b| (b.owner_name.as_str(), b))
        .collect();
    let right: BTreeMap<&str, &OwnerExecutionBinding> = to
        .bindings
        .iter()
        .map(|b| (b.owner_name.as_str(), b))
        .collect();

    let all_owners: BTreeSet<&str> = left.keys().chain(right.keys()).copied().collect();
    let mut changes = Vec::new();

    for owner in all_owners {
        match (left.get(owner), right.get(owner)) {
            (Some(a), Some(b)) => {
                if a.storage_tier != b.storage_tier {
                    changes.push(OwnerGuaranteeChange {
                        owner_name: owner.to_owned(),
                        dimension: String::from("storage_tier"),
                        before: format!("{:?}", a.storage_tier),
                        after: format!("{:?}", b.storage_tier),
                    });
                }
                if a.storage_tier.is_quorum_replicated() != b.storage_tier.is_quorum_replicated() {
                    changes.push(OwnerGuaranteeChange {
                        owner_name: owner.to_owned(),
                        dimension: String::from("quorum_replicated"),
                        before: a.storage_tier.is_quorum_replicated().to_string(),
                        after: b.storage_tier.is_quorum_replicated().to_string(),
                    });
                }
                if a.store_instance_id != b.store_instance_id {
                    changes.push(OwnerGuaranteeChange {
                        owner_name: owner.to_owned(),
                        dimension: String::from("store_instance_id"),
                        before: a.store_instance_id.clone(),
                        after: b.store_instance_id.clone(),
                    });
                }
                if a.partition_key != b.partition_key {
                    changes.push(OwnerGuaranteeChange {
                        owner_name: owner.to_owned(),
                        dimension: String::from("partition_key"),
                        before: a.partition_key.clone(),
                        after: b.partition_key.clone(),
                    });
                }
                if a.read_strategy != b.read_strategy {
                    changes.push(OwnerGuaranteeChange {
                        owner_name: owner.to_owned(),
                        dimension: String::from("read_strategy"),
                        before: format!("{:?}", a.read_strategy),
                        after: format!("{:?}", b.read_strategy),
                    });
                }
                if a.atomicity_boundary != b.atomicity_boundary {
                    changes.push(OwnerGuaranteeChange {
                        owner_name: owner.to_owned(),
                        dimension: String::from("atomicity_boundary"),
                        before: format!("{:?}", a.atomicity_boundary),
                        after: format!("{:?}", b.atomicity_boundary),
                    });
                }
            }
            (Some(_), None) => changes.push(OwnerGuaranteeChange {
                owner_name: owner.to_owned(),
                dimension: String::from("owner_presence"),
                before: String::from("present"),
                after: String::from("removed"),
            }),
            (None, Some(_)) => changes.push(OwnerGuaranteeChange {
                owner_name: owner.to_owned(),
                dimension: String::from("owner_presence"),
                before: String::from("absent"),
                after: String::from("added"),
            }),
            (None, None) => {}
        }
    }

    TopologyDiff {
        from_deployment: from.deployment_name.clone(),
        to_deployment: to.deployment_name.clone(),
        changes,
    }
}
