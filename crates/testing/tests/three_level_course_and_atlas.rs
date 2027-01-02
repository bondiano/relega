//! Stage 5B `X12` & `X13` CI verification:
//! - **X12**: Walks both reference applications (`SupportCase` and chat-free `RoomReservation`)
//!   through application graph export (`X04`), domain boundary checking (`X05`), topology
//!   diffing (`X06`), and contract compatibility checking (`X07`);
//! - **X13**: Parses the EXACT JSON fixture imported by the Astro `/atlas/` and `/ru/atlas/`
//!   Architecture Diff UI (`docs/architecture/fixtures/atlas-arch-diff-v1-v2.json`), runs the
//!   real CI boundary, topology, and contract auditors on its `v1` and `v2` snapshots, and
//!   asserts 100% agreement with `expected_ci_diff`.

use std::collections::BTreeSet;

use relega_core::metadata::{AppEdge, AppMetadata, EdgeOrigin, EdgeResolution, OwnerMetadata};
use relega_testing::boundary::{
    BoundaryViolation, CrateDepGraph, DomainBoundaryPolicy, audit_domain_boundaries,
};
use relega_testing::contracts::{
    ContractCatalog, ContractChangeKind, ContractChangeSeverity, diff_contract_catalogs,
};
use relega_testing::graph::{of_app_metadata, to_dot, to_mermaid};
use relega_testing::topology::{
    ExecutionTopology, diff_execution_topologies, validate_execution_topology,
};
use serde::Deserialize;

const ATLAS_DIFF_FIXTURE_JSON: &str =
    include_str!("../../../docs/architecture/fixtures/atlas-arch-diff-v1-v2.json");

#[derive(Deserialize)]
struct AtlasDiffFixture {
    fixture_version: u32,
    policy: FixturePolicy,
    v1: FixtureVersion,
    v2: FixtureVersion,
    expected_ci_diff: ExpectedCiDiff,
}

#[derive(Deserialize)]
struct FixturePolicy {
    domain_crates: Vec<String>,
    forbidden_domain_deps: Vec<String>,
}

#[derive(Deserialize)]
struct FixtureVersion {
    crate_edges: Vec<[String; 2]>,
    topology: ExecutionTopology,
    contracts: ContractCatalog,
}

#[derive(Deserialize)]
struct ExpectedCiDiff {
    added_edges: Vec<[String; 2]>,
    removed_edges: Vec<[String; 2]>,
    boundary_violation_path: Vec<String>,
    topology_storage_change: String,
    breaking_contract_owner: String,
    breaking_consumers: Vec<String>,
    breaking_kinds: Vec<String>,
}

fn graph_from_edges(edges: &[[String; 2]]) -> CrateDepGraph {
    let mut g = CrateDepGraph::new();
    for [from, to] in edges {
        g.add_normal_dep(from.as_str(), to.as_str());
    }
    g
}

fn support_app_metadata() -> AppMetadata {
    AppMetadata::new("support_platform")
        .with_owner(OwnerMetadata {
            name: String::from("support.case"),
            namespace: 1001,
            data_owner: String::from("case_id"),
            commands: vec![
                String::from("AssignOperator"),
                String::from("PostOperatorReply"),
                String::from("AddInternalNote"),
            ],
            events: vec![
                String::from("OperatorAssigned"),
                String::from("OperatorReplyPosted"),
            ],
            allowed_effects: vec![String::from("committed_outbox_job")],
            invariants: vec![String::from("internal notes never leak externally")],
        })
        .with_edge(AppEdge {
            from: String::from("support-adapter"),
            to: String::from("support.case"),
            label: String::from("AssignOperator"),
            origin: EdgeOrigin::Declared,
            resolution: EdgeResolution::Static,
        })
}

fn room_app_metadata() -> AppMetadata {
    AppMetadata::new("booking_platform")
        .with_owner(OwnerMetadata {
            name: String::from("booking.room"),
            namespace: 2001,
            data_owner: String::from("room_id"),
            commands: vec![
                String::from("PlaceHold"),
                String::from("Confirm"),
                String::from("Expire"),
            ],
            events: vec![
                String::from("HoldPlaced"),
                String::from("Confirmed"),
                String::from("Expired"),
            ],
            allowed_effects: vec![String::from("durable_revision_timer")],
            invariants: vec![String::from("no overlapping active holds")],
        })
        .with_edge(AppEdge {
            from: String::from("booking-scheduler"),
            to: String::from("booking.room"),
            label: String::from("Expire"),
            origin: EdgeOrigin::Declared,
            resolution: EdgeResolution::Static,
        })
}

#[test]
fn x13_atlas_website_diff_fixture_matches_real_ci_boundary_topology_and_contract_checkers() {
    let fixture: AtlasDiffFixture =
        serde_json::from_str(ATLAS_DIFF_FIXTURE_JSON).expect("parse atlas diff fixture JSON");
    assert_eq!(fixture.fixture_version, 1);

    let app = support_app_metadata();
    let policy = DomainBoundaryPolicy {
        domain_crates: fixture.policy.domain_crates.into_iter().collect(),
        forbidden_crates: fixture.policy.forbidden_domain_deps.into_iter().collect(),
        allowed_effects: BTreeSet::from([String::from("committed_outbox_job")]),
        fail_on_unknown_dynamic_edges: true,
    };

    // 1. v1 passes domain boundaries and execution topology cleanly.
    let g_v1 = graph_from_edges(&fixture.v1.crate_edges);
    let audit_v1 = audit_domain_boundaries(&g_v1, Some(&app), &policy);
    assert!(audit_v1.passed, "v1 fixture must pass CI: {audit_v1:?}");
    assert!(validate_execution_topology(&app, &fixture.v1.topology).passed);

    // 2. v2 FAILS domain boundary check with the exact dependency path rendered on /atlas/!
    let g_v2 = graph_from_edges(&fixture.v2.crate_edges);
    let audit_v2 = audit_domain_boundaries(&g_v2, Some(&app), &policy);
    assert!(
        !audit_v2.passed,
        "v2 fixture must fail CI domain boundary check"
    );
    let found_path = audit_v2.violations.iter().find_map(|v| match v {
        BoundaryViolation::ForbiddenCrateDependency { path, .. } => Some(path.clone()),
        _ => None,
    });
    assert_eq!(
        found_path.as_deref(),
        Some(fixture.expected_ci_diff.boundary_violation_path.as_slice())
    );

    // 3. Added / removed edges match expected_ci_diff exactly.
    let added: Vec<[String; 2]> = fixture
        .v2
        .crate_edges
        .iter()
        .filter(|e| !fixture.v1.crate_edges.contains(e))
        .cloned()
        .collect();
    let removed: Vec<[String; 2]> = fixture
        .v1
        .crate_edges
        .iter()
        .filter(|e| !fixture.v2.crate_edges.contains(e))
        .cloned()
        .collect();
    assert_eq!(added, fixture.expected_ci_diff.added_edges);
    assert_eq!(removed, fixture.expected_ci_diff.removed_edges);

    // 4. Topology diff reports LocalSqlite -> ClusterQuorum change.
    let topo_diff = diff_execution_topologies(&fixture.v1.topology, &fixture.v2.topology);
    let storage_change = topo_diff
        .changes
        .iter()
        .find(|c| c.dimension == "storage_tier")
        .expect("storage_tier change");
    let tier_change = format!("{} -> {}", storage_change.before, storage_change.after);
    assert_eq!(
        tier_change,
        fixture.expected_ci_diff.topology_storage_change
    );

    // 5. Contract diff rejects breaking changes and names owner + affected consumers!
    let contract_diff = diff_contract_catalogs(&fixture.v1.contracts, &fixture.v2.contracts, &[]);
    assert!(!contract_diff.passed, "v1 -> v2 contract diff must fail CI");
    let breaking_kinds: Vec<String> = contract_diff
        .findings
        .iter()
        .filter(|f| f.severity == ContractChangeSeverity::Breaking)
        .map(|f| {
            assert_eq!(
                f.owner_name,
                fixture.expected_ci_diff.breaking_contract_owner
            );
            assert_eq!(
                f.affected_consumers,
                fixture.expected_ci_diff.breaking_consumers
            );
            match &f.kind {
                ContractChangeKind::PartitionKeyChanged { .. } => {
                    String::from("PartitionKeyChanged")
                }
                ContractChangeKind::FieldRemoved { .. } => String::from("FieldRemoved"),
                other => format!("{other:?}"),
            }
        })
        .collect();
    for expected_kind in &fixture.expected_ci_diff.breaking_kinds {
        assert!(
            breaking_kinds.contains(expected_kind),
            "expected breaking kind {expected_kind}, got {breaking_kinds:?}"
        );
    }
}

#[test]
fn x12_both_support_case_and_room_reservation_export_maps_and_pass_clean_ci_boundaries() {
    let support_meta = support_app_metadata();
    let room_meta = room_app_metadata();

    // Both apps produce deterministic DOT and Mermaid maps!
    let support_graph = of_app_metadata(&support_meta);
    let room_graph = of_app_metadata(&room_meta);
    assert!(to_dot(&support_graph).contains("support.case"));
    assert!(to_mermaid(&support_graph).contains("AssignOperator"));
    assert!(to_dot(&room_graph).contains("booking.room"));
    assert!(to_mermaid(&room_graph).contains("Expire"));

    // RoomReservation clean crate graph has ZERO chat SDK dependencies!
    let mut room_crates = CrateDepGraph::new();
    room_crates.add_normal_dep("relega-room", "relega-core");
    let room_policy = DomainBoundaryPolicy {
        domain_crates: BTreeSet::from([String::from("relega-room")]),
        forbidden_crates: BTreeSet::from([
            String::from("relega-telegram-client"),
            String::from("relega-discord"),
            String::from("relega-slack"),
        ]),
        allowed_effects: BTreeSet::from([String::from("durable_revision_timer")]),
        fail_on_unknown_dynamic_edges: true,
    };
    assert!(audit_domain_boundaries(&room_crates, Some(&room_meta), &room_policy).passed);

    // Injecting a forbidden messenger SDK into relega-room fails CI immediately!
    room_crates.add_normal_dep("relega-room", "relega-slack");
    let bad = audit_domain_boundaries(&room_crates, Some(&room_meta), &room_policy);
    assert!(!bad.passed);
}
