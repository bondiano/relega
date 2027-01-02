//! `X05`: External-project domain boundary verification via public `relega_testing::boundary`
//! (zero private `xtask` dependency), verifying:
//! 1. Direct OR transitive `domain -> relega-slack` dependency is rejected with exact path;
//! 2. Routing through a dedicated adapter crate (`app -> adapter -> relega-slack`) passes;
//! 3. Unresolved dynamic `AppMetadata` edges are explicitly marked and optionally fail strict CI;
//! 4. Analysis scope limits are explicitly surfaced in every report.

use std::collections::BTreeSet;

use relega_core::metadata::{AppEdge, AppMetadata, EdgeOrigin, EdgeResolution, OwnerMetadata};
use relega_testing::boundary::{
    ANALYSIS_SCOPE, BoundaryViolation, CrateDepGraph, DomainBoundaryPolicy, audit_domain_boundaries,
};

fn external_policy(strict_dynamic: bool) -> DomainBoundaryPolicy {
    DomainBoundaryPolicy {
        domain_crates: BTreeSet::from([String::from("acme-domain")]),
        forbidden_crates: BTreeSet::from([
            String::from("relega-slack"),
            String::from("relega-telegram-reqwest"),
            String::from("relega-discord-reqwest"),
        ]),
        allowed_effects: BTreeSet::from([
            String::from("pure_state_only"),
            String::from("committed_outbox_job"),
        ]),
        fail_on_unknown_dynamic_edges: strict_dynamic,
    }
}

#[test]
fn x05_rejects_domain_to_slack_with_exact_path_passes_via_adapter_and_marks_dynamic_edges() {
    // 1. Failing external project: `acme-domain` reaches `relega-slack` transitively via `acme-shared`!
    let leaking_metadata = r#"{
        "packages": [
            { "name": "acme-app", "dependencies": [{ "name": "acme-domain", "kind": null }, { "name": "acme-slack-adapter", "kind": null }] },
            { "name": "acme-domain", "dependencies": [{ "name": "acme-shared", "kind": null }] },
            { "name": "acme-shared", "dependencies": [{ "name": "relega-slack", "kind": null }] },
            { "name": "acme-slack-adapter", "dependencies": [{ "name": "relega-slack", "kind": null }] },
            { "name": "relega-slack", "dependencies": [] }
        ]
    }"#;
    let bad_graph =
        CrateDepGraph::from_cargo_metadata_json(leaking_metadata).expect("parse metadata");
    let bad_report = audit_domain_boundaries(&bad_graph, None, &external_policy(false));
    assert!(!bad_report.passed);
    assert_eq!(bad_report.analysis_scope, ANALYSIS_SCOPE);
    assert_eq!(
        bad_report.violations,
        vec![BoundaryViolation::ForbiddenCrateDependency {
            domain_crate: String::from("acme-domain"),
            forbidden_crate: String::from("relega-slack"),
            path: vec![
                String::from("acme-domain"),
                String::from("acme-shared"),
                String::from("relega-slack"),
            ],
        }]
    );

    // 2. Clean external project: `acme-domain` depends ONLY on `relega-core`; `acme-slack-adapter`
    //    depends on `relega-slack` and wires into `acme-app`!
    let clean_metadata = r#"{
        "packages": [
            { "name": "acme-app", "dependencies": [{ "name": "acme-domain", "kind": null }, { "name": "acme-slack-adapter", "kind": null }] },
            { "name": "acme-domain", "dependencies": [{ "name": "relega-core", "kind": null }, { "name": "relega-slack", "kind": "dev" }] },
            { "name": "acme-slack-adapter", "dependencies": [{ "name": "relega-slack", "kind": null }] },
            { "name": "relega-core", "dependencies": [] },
            { "name": "relega-slack", "dependencies": [] }
        ]
    }"#;
    let clean_graph =
        CrateDepGraph::from_cargo_metadata_json(clean_metadata).expect("parse clean metadata");

    let app_meta = AppMetadata::new("acme_support")
        .with_owner(OwnerMetadata {
            name: String::from("support.case"),
            namespace: 1001,
            data_owner: String::from("case_id"),
            commands: vec![String::from("PostPublicReply")],
            events: vec![String::from("MessageRecorded")],
            allowed_effects: vec![String::from("committed_outbox_job")],
            invariants: vec![String::from("no internal leaks")],
        })
        .with_edge(AppEdge {
            from: String::from("route:custom_plugin"),
            to: String::from("owner:support.case"),
            label: String::from("dispatch"),
            origin: EdgeOrigin::Extracted,
            resolution: EdgeResolution::dynamic("runtime closure matcher"),
        });

    // Advisory mode: passes crate & effect checks while explicitly marking the unknown dynamic edge!
    let clean_report =
        audit_domain_boundaries(&clean_graph, Some(&app_meta), &external_policy(false));
    assert!(clean_report.passed);
    assert_eq!(clean_report.unknown_dynamic_edges.len(), 1);
    assert!(matches!(
        &clean_report.unknown_dynamic_edges[0],
        BoundaryViolation::UnknownDynamicEdge { from, reason, .. }
            if from == "route:custom_plugin" && reason == "runtime closure matcher"
    ));

    // Strict mode: fails CI on unresolved dynamic edge!
    let strict_report =
        audit_domain_boundaries(&clean_graph, Some(&app_meta), &external_policy(true));
    assert!(!strict_report.passed);
    assert_eq!(strict_report.violations.len(), 1);
}
