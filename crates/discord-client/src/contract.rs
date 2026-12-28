//! Independent wire contract test verifying all 250 REST operations, 552 schemas,
//! and 79 Gateway dispatch events directly against `codegen/discord/openapi.json`
//! and `codegen/discord/gateway.json`.

use alloc::borrow::ToOwned as _;
use alloc::collections::BTreeSet;

use pretty_assertions::assert_eq;
use relega_discord_types::{
    DISPATCH_EVENT_COUNT, GatewayDispatchKind, OPERATION_COUNT, OPERATIONS, SCHEMA_COUNT,
    operation_meta,
};
use serde_json::Value;

use crate::generated::GENERATED_OPERATION_IDS;

#[test]
fn generated_discord_requests_match_vendored_openapi_spec_one_to_one() {
    let spec: Value = serde_json::from_str(include_str!("../../../codegen/discord/openapi.json"))
        .expect("valid discord openapi.json");
    let paths = spec["paths"].as_object().expect("paths object");
    let schemas = spec["components"]["schemas"]
        .as_object()
        .expect("schemas object");

    assert_eq!(schemas.len(), SCHEMA_COUNT, "Discord schema count");

    let mut expected_ops = BTreeSet::new();
    for item in paths.values() {
        for method in ["get", "post", "put", "patch", "delete"] {
            if let Some(op) = item.get(method) {
                let id = op["operationId"].as_str().expect("operationId");
                assert!(
                    expected_ops.insert(id.to_owned()),
                    "duplicate operationId {id}"
                );
            }
        }
    }

    assert_eq!(expected_ops.len(), OPERATION_COUNT, "operation count");
    assert_eq!(OPERATIONS.len(), expected_ops.len());

    let generated: BTreeSet<&str> = GENERATED_OPERATION_IDS.iter().copied().collect();
    assert_eq!(generated.len(), expected_ops.len());
    for op_id in &expected_ops {
        assert!(
            generated.contains(op_id.as_str()),
            "missing generated Request for `{op_id}`"
        );
        let meta = operation_meta(op_id).expect("operation_meta present");
        assert_eq!(meta.operation_id, op_id.as_str());
    }
}

#[test]
fn gateway_dispatch_table_matches_vendored_gateway_spec() {
    let gw: Value = serde_json::from_str(include_str!("../../../codegen/discord/gateway.json"))
        .expect("valid discord gateway.json");
    let events = gw["dispatch_events"]
        .as_array()
        .expect("dispatch_events array");
    assert_eq!(events.len(), DISPATCH_EVENT_COUNT);
    for ev in events {
        let wire = ev["wire"].as_str().expect("wire name");
        let parsed = GatewayDispatchKind::from_wire_name(wire);
        assert!(
            !matches!(parsed, GatewayDispatchKind::Unknown(_)),
            "unmapped gateway event {wire}"
        );
        assert_eq!(parsed.as_str(), wire);
    }
}
