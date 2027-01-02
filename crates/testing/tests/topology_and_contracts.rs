//! `X06` & `X07`: Execution topology validation / local-vs-cluster guarantee diffing AND
//! CI contract compatibility checking (compatible optional fields pass; removed fields,
//! incompatible versions without migration, and changed partition keys fail naming owner + consumers).

use relega_core::metadata::{AppMetadata, OwnerMetadata};
use relega_testing::contracts::{
    ContractCatalog, ContractChangeKind, ContractChangeSeverity, FieldSchema, MessageSchema,
    MigrationNote, OwnerContractSchema, diff_contract_catalogs,
};
use relega_testing::topology::{
    AtomicityBoundary, DeclaredAtomicOperation, DeploymentStorageTier, ExecutionTopology,
    OwnerExecutionBinding, ReadStrategy, TopologyViolation, diff_execution_topologies,
    validate_execution_topology,
};

fn logical_booking_app() -> AppMetadata {
    AppMetadata::new("booking_platform")
        .with_owner(OwnerMetadata {
            name: String::from("booking.room"),
            namespace: 2001,
            data_owner: String::from("room_id"),
            commands: vec![
                String::from("PlaceHold"),
                String::from("Confirm"),
                String::from("Cancel"),
            ],
            events: vec![
                String::from("HoldPlaced"),
                String::from("Confirmed"),
                String::from("Cancelled"),
            ],
            allowed_effects: vec![String::from("durable_revision_timer")],
            invariants: vec![String::from("no overlapping active holds")],
        })
        .with_owner(OwnerMetadata {
            name: String::from("billing.order"),
            namespace: 2002,
            data_owner: String::from("order_id"),
            commands: vec![String::from("ConfirmOrder"), String::from("RefundOrder")],
            events: vec![
                String::from("OrderConfirmed"),
                String::from("OrderRejected"),
            ],
            allowed_effects: vec![String::from("committed_outbox_job")],
            invariants: vec![String::from("at most one confirmation per order_id")],
        })
}

#[test]
fn x06_local_vs_cluster_topology_diff_and_impossible_cross_store_atomicity_rejection() {
    let app = logical_booking_app();

    let local_sqlite = ExecutionTopology {
        deployment_name: String::from("local-sqlite"),
        app_name: String::from("booking_platform"),
        bindings: vec![
            OwnerExecutionBinding {
                owner_name: String::from("booking.room"),
                partition_key: String::from("room_id"),
                storage_tier: DeploymentStorageTier::LocalSqlite,
                store_instance_id: String::from("sqlite-single"),
                read_strategy: ReadStrategy::ReadYourWritesPrimary,
                atomicity_boundary: AtomicityBoundary::SingleStoreMultiEntity,
            },
            OwnerExecutionBinding {
                owner_name: String::from("billing.order"),
                partition_key: String::from("order_id"),
                storage_tier: DeploymentStorageTier::LocalSqlite,
                store_instance_id: String::from("sqlite-single"),
                read_strategy: ReadStrategy::ReadYourWritesPrimary,
                atomicity_boundary: AtomicityBoundary::SingleStoreMultiEntity,
            },
        ],
        atomic_operations: vec![DeclaredAtomicOperation {
            operation_name: String::from("hold_and_confirm_order"),
            involved_owners: vec![String::from("booking.room"), String::from("billing.order")],
        }],
    };
    assert!(validate_execution_topology(&app, &local_sqlite).passed);

    // Valid 3-node cluster deployment: cross-domain workflow uses saga (no impossible atomic op!).
    let valid_cluster = ExecutionTopology {
        deployment_name: String::from("prod-cluster-3node"),
        app_name: String::from("booking_platform"),
        bindings: vec![
            OwnerExecutionBinding {
                owner_name: String::from("booking.room"),
                partition_key: String::from("room_id"),
                storage_tier: DeploymentStorageTier::ClusterQuorum,
                store_instance_id: String::from("cluster-rooms"),
                read_strategy: ReadStrategy::LinearizableReadIndex,
                atomicity_boundary: AtomicityBoundary::SingleEntityTransaction,
            },
            OwnerExecutionBinding {
                owner_name: String::from("billing.order"),
                partition_key: String::from("order_id"),
                storage_tier: DeploymentStorageTier::ServerPostgres,
                store_instance_id: String::from("pg-billing"),
                read_strategy: ReadStrategy::ReadYourWritesPrimary,
                atomicity_boundary: AtomicityBoundary::CrossStoreSagaOnly,
            },
        ],
        atomic_operations: Vec::new(),
    };
    assert!(validate_execution_topology(&app, &valid_cluster).passed);

    // Comparing local SQLite vs cluster deployment clearly surfaces changed guarantees!
    let diff = diff_execution_topologies(&local_sqlite, &valid_cluster);
    assert!(diff.changes.iter().any(|c| c.owner_name == "booking.room"
        && c.dimension == "quorum_replicated"
        && c.after == "true"));
    assert!(diff.changes.iter().any(|c| c.owner_name == "booking.room"
        && c.dimension == "read_strategy"
        && c.after == "LinearizableReadIndex"));
    assert!(diff.changes.iter().any(|c| c.owner_name == "billing.order"
        && c.dimension == "atomicity_boundary"
        && c.after == "CrossStoreSagaOnly"));

    // Impossible atomic operation spanning TWO independent stores MUST be rejected with error!
    let mut invalid_cluster = valid_cluster;
    invalid_cluster
        .atomic_operations
        .push(DeclaredAtomicOperation {
            operation_name: String::from("hold_and_confirm_order"),
            involved_owners: vec![String::from("booking.room"), String::from("billing.order")],
        });
    let audit = validate_execution_topology(&app, &invalid_cluster);
    assert!(!audit.passed);
    assert!(matches!(
        &audit.violations[0],
        TopologyViolation::ImpossibleCrossStoreAtomicity {
            operation_name,
            distinct_stores,
            ..
        } if operation_name == "hold_and_confirm_order" && distinct_stores.len() == 2
    ));
}

#[test]
fn x07_ci_contract_diff_allows_optional_field_and_rejects_breaking_changes_with_owner_and_consumers()
 {
    let baseline = ContractCatalog {
        app_name: String::from("booking_platform"),
        owners: vec![OwnerContractSchema {
            owner_name: String::from("booking.room"),
            partition_key: String::from("room_id"),
            commands: vec![MessageSchema {
                name: String::from("PlaceHold"),
                schema_version: 1,
                fields: vec![
                    FieldSchema {
                        name: String::from("tenant_id"),
                        field_type: String::from("string"),
                        required: true,
                    },
                    FieldSchema {
                        name: String::from("slot_start_ms"),
                        field_type: String::from("u64"),
                        required: true,
                    },
                ],
            }],
            events: vec![MessageSchema {
                name: String::from("HoldPlaced"),
                schema_version: 1,
                fields: vec![FieldSchema {
                    name: String::from("reservation_id"),
                    field_type: String::from("string"),
                    required: true,
                }],
            }],
            consumers: vec![
                String::from("availability-projection"),
                String::from("billing-saga-worker"),
            ],
        }],
    };

    // 1. Adding a compatible optional field passes cleanly!
    let mut compatible = baseline.clone();
    compatible.owners[0].commands[0].fields.push(FieldSchema {
        name: String::from("promo_code"),
        field_type: String::from("Option<string>"),
        required: false,
    });
    let compat_report = diff_contract_catalogs(&baseline, &compatible, &[]);
    assert!(compat_report.passed);
    assert_eq!(compat_report.compatible_count, 1);
    assert_eq!(compat_report.breaking_count, 0);

    // 2. Removing a field, bumping version without migration, and changing partition_key FAIL CI
    //    and cite BOTH owner_name and affected_consumers!
    let mut breaking = baseline.clone();
    breaking.owners[0].partition_key = String::from("(tenant_id, room_id)");
    breaking.owners[0].commands[0].schema_version = 2;
    breaking.owners[0].commands[0]
        .fields
        .retain(|f| f.name != "slot_start_ms");

    let bad_report = diff_contract_catalogs(&baseline, &breaking, &[]);
    assert!(!bad_report.passed);
    assert_eq!(bad_report.breaking_count, 3);
    for finding in &bad_report.findings {
        assert_eq!(finding.severity, ContractChangeSeverity::Breaking);
        assert_eq!(finding.owner_name, "booking.room");
        assert_eq!(
            finding.affected_consumers,
            vec!["availability-projection", "billing-saga-worker"]
        );
    }
    assert!(bad_report.findings.iter().any(|f| matches!(
        f.kind,
        ContractChangeKind::FieldRemoved { ref field } if field == "slot_start_ms"
    )));
    assert!(bad_report.findings.iter().any(|f| matches!(
        f.kind,
        ContractChangeKind::IncompatibleSchemaVersion {
            old_version: 1,
            new_version: 2
        }
    )));
    assert!(
        bad_report
            .findings
            .iter()
            .any(|f| matches!(f.kind, ContractChangeKind::PartitionKeyChanged { .. }))
    );

    // 3. Providing explicit MigrationNotes authorizes the planned v1 -> v2 + partition migration!
    let migrations = vec![
        MigrationNote {
            owner_name: String::from("booking.room"),
            target_name: String::from("PlaceHold"),
            from_version: 1,
            to_version: 2,
            migration_id: String::from("ADR-050-place-hold-v2"),
        },
        MigrationNote {
            owner_name: String::from("booking.room"),
            target_name: String::from("partition_key"),
            from_version: 1,
            to_version: 2,
            migration_id: String::from("ADR-050-room-repartition"),
        },
    ];
    let migrated_report = diff_contract_catalogs(&baseline, &breaking, &migrations);
    assert!(migrated_report.passed);
    assert_eq!(migrated_report.breaking_count, 0);
    assert_eq!(migrated_report.migrated_count, 3);
}
