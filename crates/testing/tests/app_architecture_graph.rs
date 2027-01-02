//! `X04`: Deterministic DOT and Mermaid application architecture maps for BOTH reference
//! applications (`SupportCase` and `RoomReservation`), verifying:
//! 1. State owner, event source, and external effect nodes appear in both DOT & Mermaid outputs;
//! 2. `Declared`, `Extracted`, `Observed`, and `Dynamic` edges stay strictly distinct;
//! 3. Adding one single edge mutates ONLY the expected node(s) and edge(s) deterministically.

use relega_core::domain::{
    ContractCounterexample, ContractViolationKind, DomainContract, EffectClass,
};
use relega_core::metadata::{AppEdge, AppMetadata, EdgeOrigin, EdgeResolution};
use relega_testing::graph::{EdgeKind, of_app_metadata, to_dot, to_mermaid};

const SUPPORT_CONTRACT: DomainContract = DomainContract {
    name: "support.case",
    namespace: 1001,
    data_owner: "SupportCase aggregate keyed by (org_id, case_id)",
    commands: &["OpenCase", "Assign", "PostPublicReply", "PostInternalNote"],
    events: &["CaseOpened", "OperatorAssigned", "MessageRecorded"],
    allowed_effects: &[
        EffectClass::PureStateOnly,
        EffectClass::CommittedOutboxJob,
        EffectClass::DomainFactPublication,
    ],
    invariants: &["SC-INV-1: internal notes never enter external client outbox"],
    success_outcome: "Multi-channel replies synchronized without leaking internal notes",
    counterexamples: &[
        ContractCounterexample {
            kind: ContractViolationKind::Model,
            id: "SC-CE-1",
            scenario: "Client posting internal note is rejected",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DistributedExecution,
            id: "SC-CE-2",
            scenario: "Concurrent assign commits at most one winner",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DataAccess,
            id: "SC-CE-3",
            scenario: "Cross-org command rejected before mutation",
        },
    ],
};

const BOOKING_CONTRACT: DomainContract = DomainContract {
    name: "booking.room",
    namespace: 2001,
    data_owner: "RoomReservation aggregate keyed by room_id",
    commands: &["PlaceHold", "Confirm", "Cancel", "Expire"],
    events: &["HoldPlaced", "Confirmed", "Cancelled", "Expired"],
    allowed_effects: &[
        EffectClass::PureStateOnly,
        EffectClass::DurableRevisionTimer,
        EffectClass::DomainFactPublication,
    ],
    invariants: &["RR-INV-1: no overlapping active holds"],
    success_outcome: "Hold placed and confirmed or expired once",
    counterexamples: &[
        ContractCounterexample {
            kind: ContractViolationKind::Model,
            id: "RR-CE-1",
            scenario: "Overlapping hold rejected",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DistributedExecution,
            id: "RR-CE-2",
            scenario: "Stale revision expire rejected",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DataAccess,
            id: "RR-CE-3",
            scenario: "Wrong tenant confirm rejected",
        },
    ],
};

fn build_support_metadata() -> AppMetadata {
    AppMetadata::new("support_desk")
        .with_contract(&SUPPORT_CONTRACT)
        .with_edge(AppEdge {
            from: String::from("route:telegram/webhook"),
            to: String::from("command:support.case:PostPublicReply"),
            label: String::from("ingests"),
            origin: EdgeOrigin::Extracted,
            resolution: EdgeResolution::Static,
        })
        .with_edge(AppEdge {
            from: String::from("effect:committed_outbox_job"),
            to: String::from("adapter:slack_thread"),
            label: String::from("delivers_to"),
            origin: EdgeOrigin::Observed,
            resolution: EdgeResolution::Static,
        })
        .with_edge(AppEdge {
            from: String::from("route:dynamic_plugin"),
            to: String::from("owner:support.case"),
            label: String::from("dispatches"),
            origin: EdgeOrigin::Extracted,
            resolution: EdgeResolution::dynamic("runtime custom router hook"),
        })
}

fn build_booking_metadata() -> AppMetadata {
    AppMetadata::new("room_booking")
        .with_contract(&BOOKING_CONTRACT)
        .with_edge(AppEdge {
            from: String::from("route:http/bookings"),
            to: String::from("command:booking.room:PlaceHold"),
            label: String::from("ingests"),
            origin: EdgeOrigin::Extracted,
            resolution: EdgeResolution::Static,
        })
        .with_edge(AppEdge {
            from: String::from("event:booking.room:HoldPlaced"),
            to: String::from("effect:durable_revision_timer"),
            label: String::from("schedules_expire"),
            origin: EdgeOrigin::Observed,
            resolution: EdgeResolution::Static,
        })
}

#[test]
fn x04_dot_and_mermaid_export_both_reference_apps_with_provenance_and_minimal_diff_on_edge_add() {
    let support_graph = of_app_metadata(&build_support_metadata());
    let support_dot = to_dot(&support_graph);
    let support_mmd = to_mermaid(&support_graph);

    // Byte-deterministic across repeated renders.
    assert_eq!(
        support_dot,
        to_dot(&of_app_metadata(&build_support_metadata()))
    );
    assert_eq!(
        support_mmd,
        to_mermaid(&of_app_metadata(&build_support_metadata()))
    );

    // Contains state owner, event source, external effect, and distinct edge provenances.
    assert!(support_dot.contains("Owner: support.case (ns=1001)"));
    assert!(support_dot.contains("Route: telegram/webhook"));
    assert!(support_dot.contains("Adapter: slack_thread"));
    assert!(support_dot.contains("[declared]"));
    assert!(support_dot.contains("[extracted]"));
    assert!(support_dot.contains("[observed]"));
    assert!(support_dot.contains("[extracted/dynamic: runtime custom router hook]"));
    assert!(support_dot.contains("style=dashed"));
    assert!(support_mmd.contains(" -.->|\"[extracted/dynamic: runtime custom router hook]"));
    assert!(
        support_graph
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::Declared)
    );
    assert!(
        support_graph
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::Probed)
    );
    assert!(
        support_graph
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::Unknown)
    );

    // Second reference app: RoomReservation (chat-free) also exports cleanly to DOT & Mermaid.
    let booking_base = build_booking_metadata();
    let booking_graph_1 = of_app_metadata(&booking_base);
    let dot_1 = to_dot(&booking_graph_1);
    let mmd_1 = to_mermaid(&booking_graph_1);
    assert!(dot_1.contains("Owner: booking.room (ns=2001)"));
    assert!(dot_1.contains("Route: http/bookings"));
    assert!(dot_1.contains("Effect: durable_revision_timer"));
    assert!(mmd_1.contains("Owner: booking.room (ns=2001)"));

    // Adding ONE edge mutates ONLY the expected new node and edge!
    let booking_plus_one = booking_base.with_edge(AppEdge {
        from: String::from("event:booking.room:Confirmed"),
        to: String::from("adapter:calendar_webhook"),
        label: String::from("notifies"),
        origin: EdgeOrigin::Observed,
        resolution: EdgeResolution::Static,
    });
    let booking_graph_2 = of_app_metadata(&booking_plus_one);
    assert_eq!(booking_graph_2.nodes.len(), booking_graph_1.nodes.len() + 1);
    assert_eq!(booking_graph_2.edges.len(), booking_graph_1.edges.len() + 1);

    let dot_2 = to_dot(&booking_graph_2);
    let added_lines: Vec<&str> = dot_2
        .lines()
        .filter(|line| !dot_1.lines().any(|old| old == *line))
        .collect();
    assert_eq!(
        added_lines.len(),
        2,
        "expected exactly 1 new node line + 1 new edge line in DOT diff, got {added_lines:?}"
    );
    assert!(
        added_lines
            .iter()
            .any(|l| l.contains("adapter:calendar_webhook"))
    );
    assert!(
        added_lines
            .iter()
            .any(|l| l.contains("[observed] notifies"))
    );
}
