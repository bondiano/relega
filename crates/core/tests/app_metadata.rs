//! Integration tests for `X02`: Telegram-independent [`AppMetadata`] combining
//! [`DomainContract`] owners, [`ProgramTopology`] routes, and explicit dynamic-edge markers
//! into deterministic canonical JSON under `#![no_std]` / `--no-default-features`.

use relega_core::domain::{
    ContractCounterexample, ContractViolationKind, DomainContract, EffectClass,
};
use relega_core::metadata::{
    ALL_UPDATE_MASK, AppEdge, AppMetadata, EdgeOrigin, EdgeResolution, ProgramTopology,
    RouteDescriptor,
};

const SUPPORT_CONTRACT: DomainContract = DomainContract {
    name: "support.case",
    namespace: 1001,
    data_owner: "SupportCase aggregate keyed by (org_id, case_id)",
    commands: &["Assign", "PostPublicReply", "PostInternalNote", "CloseCase"],
    events: &[
        "OperatorAssigned",
        "PublicReplyRecorded",
        "InternalNoteRecorded",
        "CaseClosed",
    ],
    allowed_effects: &[
        EffectClass::CommittedOutboxJob,
        EffectClass::DomainFactPublication,
    ],
    invariants: &["SC-INV-1: internal notes never target external client bindings"],
    success_outcome: "Support case replies fan out to authorized bindings atomically",
    counterexamples: &[
        ContractCounterexample {
            kind: ContractViolationKind::Model,
            id: "SC-CE-MODEL-1",
            scenario: "Client internal note rejected",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DistributedExecution,
            id: "SC-CE-DIST-1",
            scenario: "Conflicting command_id payload rejected",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DataAccess,
            id: "SC-CE-DATA-1",
            scenario: "Cross-org access rejected",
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
        EffectClass::DurableRevisionTimer,
        EffectClass::DomainFactPublication,
    ],
    invariants: &["RR-INV-1: no overlapping active reservations"],
    success_outcome: "Hold confirmed or expired once",
    counterexamples: &[
        ContractCounterexample {
            kind: ContractViolationKind::Model,
            id: "RR-CE-MODEL-1",
            scenario: "Overlap rejected",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DistributedExecution,
            id: "RR-CE-DIST-1",
            scenario: "Stale revision expire rejected",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DataAccess,
            id: "RR-CE-DATA-1",
            scenario: "Wrong tenant confirm rejected",
        },
    ],
};

fn static_route(group: &str, leaf: &str, handler: &'static str) -> RouteDescriptor {
    RouteDescriptor {
        group_path: vec![String::from(group)],
        stage: None,
        leaf: Some(String::from(leaf)),
        handler,
        update_mask: 1,
        is_opaque: false,
        has_guard: true,
        has_auth: true,
        layers: 1,
        is_catch_all: false,
    }
}

fn dynamic_fallback_route(group: &str, handler: &'static str) -> RouteDescriptor {
    RouteDescriptor {
        group_path: vec![String::from(group)],
        stage: None,
        leaf: Some(String::from("fallback")),
        handler,
        update_mask: ALL_UPDATE_MASK,
        is_opaque: true,
        has_guard: false,
        has_auth: false,
        layers: 0,
        is_catch_all: true,
    }
}

#[test]
fn x02_two_builds_with_different_registration_orders_produce_identical_canonical_json() {
    let topo_a = ProgramTopology {
        routes: vec![
            static_route("support", "reply", "app::handlers::post_reply"),
            static_route("booking", "hold", "app::handlers::place_hold"),
            dynamic_fallback_route("ingress", "app::handlers::dynamic_dispatch"),
        ],
    };
    let topo_b = ProgramTopology {
        routes: vec![
            dynamic_fallback_route("ingress", "app::handlers::dynamic_dispatch"),
            static_route("booking", "hold", "app::handlers::place_hold"),
            static_route("support", "reply", "app::handlers::post_reply"),
        ],
    };

    let build_a = AppMetadata::new("relega-reference-app")
        .with_contract(&SUPPORT_CONTRACT)
        .with_contract(&BOOKING_CONTRACT)
        .with_topology(&topo_a)
        .with_edge(AppEdge {
            from: String::from("handler:app::handlers::place_hold"),
            to: String::from("owner:booking.room"),
            label: String::from("submits"),
            origin: EdgeOrigin::Declared,
            resolution: EdgeResolution::Static,
        })
        .with_dynamic_edge(
            "handler:app::handlers::dynamic_dispatch",
            "owner:*",
            "dispatches",
            EdgeOrigin::Extracted,
            "runtime_tenant_table_lookup",
        );

    let build_b = AppMetadata::new("relega-reference-app")
        .with_dynamic_edge(
            "handler:app::handlers::dynamic_dispatch",
            "owner:*",
            "dispatches",
            EdgeOrigin::Extracted,
            "runtime_tenant_table_lookup",
        )
        .with_edge(AppEdge {
            from: String::from("handler:app::handlers::place_hold"),
            to: String::from("owner:booking.room"),
            label: String::from("submits"),
            origin: EdgeOrigin::Declared,
            resolution: EdgeResolution::Static,
        })
        .with_topology(&topo_b)
        .with_contract(&BOOKING_CONTRACT)
        .with_contract(&SUPPORT_CONTRACT);

    let json_a = build_a.to_canonical_json();
    let json_b = build_b.to_canonical_json();
    assert_eq!(
        json_a, json_b,
        "two builds must produce byte-for-byte identical canonical JSON"
    );

    // Explicitly verify dynamic route and dynamic edge markers appear in both API and JSON.
    assert_eq!(build_a.dynamic_routes().len(), 1);
    assert_eq!(build_a.dynamic_routes()[0].path, "ingress/fallback");
    assert_eq!(build_a.dynamic_edges().len(), 2);
    assert!(
        json_a.contains(r#""resolution":{"kind":"dynamic","reason":"opaque_matcher_or_fallback"}"#),
        "opaque route must carry explicit dynamic resolution marker: {json_a}"
    );
    assert!(
        json_a
            .contains(r#""resolution":{"kind":"dynamic","reason":"runtime_tenant_table_lookup"}"#),
        "dynamic dispatch edge must carry explicit dynamic resolution marker: {json_a}"
    );
    assert!(json_a.contains(r#""name":"support.case""#));
    assert!(json_a.contains(r#""name":"booking.room""#));
}
