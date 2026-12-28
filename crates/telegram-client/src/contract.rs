//! Structural wire checks using the vendored JSON directly, independent of xtask's parser.
//! The full shape exercises every field together, including mutually exclusive options.
//! Actual address and payload combinations are exercised separately through the client.

use alloc::vec;
use alloc::vec::Vec;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, from_str, from_value, json, to_value};

use crate::Request;

pub(crate) struct Contract {
    spec: Value,
}

pub(crate) fn expected_counts(version: &str) -> (usize, usize, usize) {
    match version {
        "Bot API 10.4" => (193, 982, 29),
        "Bot API 10.5" => (194, 997, 29),
        other => {
            panic!(
                "add expected contract counts for `{other}` in crates/telegram-client/src/contract.rs"
            )
        }
    }
}

impl Contract {
    pub(crate) fn load() -> Self {
        Self::from_json(include_str!("../../../codegen/telegram/api.json"))
    }

    pub(crate) fn from_json(raw: &str) -> Self {
        let spec: Value = from_str(raw).expect("Bot API spec");
        let version = spec["version"].as_str().expect("Bot API version");
        let (expected_methods, expected_fields, expected_updates) = expected_counts(version);
        let methods = spec["methods"].as_object().expect("methods");
        assert_eq!(methods.len(), expected_methods, "{version} method count");
        assert_eq!(
            methods.values().map(|m| fields(m).len()).sum::<usize>(),
            expected_fields,
            "{version} method field count"
        );
        let update_kinds = fields(&spec["types"]["Update"])
            .iter()
            .filter(|f| f["required"] != true)
            .count();
        assert_eq!(update_kinds, expected_updates, "{version} update kinds");
        Self { spec }
    }

    pub(crate) fn check<R: Request + DeserializeOwned>(&mut self)
    where
        R::Output: Serialize,
    {
        let name = R::METHOD;
        let method = self.spec["methods"]
            .as_object_mut()
            .expect("methods")
            .remove(name)
            .unwrap_or_else(|| panic!("unexpected or duplicate request for {name}"));
        let mut minimal = json!({});
        let mut full = json!({});
        let mut files = Vec::new();
        for field in fields(&method) {
            let key = field["name"].as_str().expect("field name");
            full[key] = self.field_sample(field);
            if field["required"] == true {
                minimal[key] = full[key].clone();
            }
            if field["types"] == json!(["InputFile"]) {
                files.push(key);
            }
        }

        let mut binary = full.clone();
        let mut keys = Vec::new();
        for field in fields(&method) {
            if field["types"]
                .as_array()
                .expect("parameter types")
                .iter()
                .any(|t| t == "InputFile")
            {
                let key = field["name"].as_str().expect("file parameter name");
                binary[key] = self.sample("InputFile");
                keys.push(key);
            }
        }
        assert_eq!(R::FILE_FIELDS, keys, "{name} file-capable fields");
        if !keys.is_empty() {
            let request = from_value::<R>(binary).expect("upload sample");
            let parameters = to_value(&request).expect("non-binary fields");
            let parts = request.into_files();
            assert_eq!(parts.len(), keys.len(), "{name}");
            for ((actual, file), expected) in parts.iter().zip(keys) {
                assert_eq!(actual, expected, "{name}");
                assert!(parameters.get(expected).is_none(), "{name}.{expected}");
                assert_eq!(file.as_bytes(), Some([1, 2].as_slice()));
            }
        }

        self.check_alternatives::<R>(&method, &full);
        for key in minimal.as_object().expect("parameters").keys() {
            let mut missing = minimal.clone();
            missing.as_object_mut().expect("parameters").remove(key);
            assert!(
                from_value::<R>(missing).is_err(),
                "{name} accepted missing {key}"
            );
        }
        for mut body in [minimal, full] {
            let request = from_value::<R>(body.clone())
                .unwrap_or_else(|e| panic!("{name} cannot read {body}: {e}"));
            let mut expected = Vec::new();
            for &key in &files {
                if body
                    .as_object_mut()
                    .expect("parameters")
                    .remove(key)
                    .is_some()
                {
                    expected.push(key);
                }
            }
            assert_eq!(to_value(&request).expect("encode request"), body, "{name}");
            let actual: Vec<_> = request
                .into_files()
                .into_iter()
                .map(|(key, _)| key)
                .collect();
            assert_eq!(actual, expected, "{name} multipart keys");
        }

        for ty in method["returns"].as_array().expect("response types") {
            let result = self.sample(ty.as_str().expect("response type"));
            let decoded = from_value::<R::Output>(result.clone())
                .unwrap_or_else(|e| panic!("{name} cannot decode {ty} {result}: {e}"));
            assert_eq!(
                to_value(decoded).expect("encode result"),
                result,
                "{name} {ty}"
            );
        }
    }

    fn check_alternatives<R: Request + DeserializeOwned>(&self, method: &Value, full: &Value) {
        for field in fields(method) {
            let key = field["name"].as_str().expect("parameter");
            let types = field["types"].as_array().expect("types");
            if types.len() < 2 {
                continue;
            }
            for ty in types {
                if ty == "InputFile" {
                    // Binary fields have their own multipart checks.
                    continue;
                }
                let mut sample = full.clone();
                sample[key] = self.sample(ty.as_str().expect("alternative type"));
                let request = from_value::<R>(sample.clone())
                    .unwrap_or_else(|e| panic!("{}.{} as {ty}: {e}", R::METHOD, key));
                let params = to_value(request).expect("wire parameters");
                assert_eq!(params[key], sample[key], "{}.{key} as {ty}", R::METHOD);
            }
        }
    }

    pub(crate) fn finish(self) {
        let remaining = &self.spec["methods"];
        assert_eq!(remaining, &json!({}), "methods without a request");
    }

    fn field_sample(&self, field: &Value) -> Value {
        // Telegram records constant subtype tags in prose, including on album items.
        if matches!(field["name"].as_str(), Some("type" | "source" | "status")) {
            let text = field["description"].as_str().unwrap_or_default();
            if let Some((_, tag)) = text
                .split_once("always ")
                .or_else(|| text.split_once("must be "))
            {
                return json!(tag.trim_matches(['"', '“', '”']));
            }
        }
        let types = &field["types"];
        if types == &json!(["InputFile", "String"]) {
            return json!("file-id");
        }
        self.sample(types[0].as_str().expect("field type"))
    }

    fn sample(&self, ty: &str) -> Value {
        if let Some(item) = ty.strip_prefix("Array of ") {
            return Value::Array(vec![self.sample(item)]);
        }
        match ty {
            "Integer" => json!(0),
            "Float" | "Float number" => json!(1.25),
            "Boolean" => json!(false),
            "True" => json!(true),
            "String" => json!("example"),
            "InputFile" => json!({"filename": "a.bin", "bytes": [1, 2]}),
            _ => {
                let model = &self.spec["types"][ty];
                assert!(model.is_object(), "unknown Bot API type {ty}");
                if let Some(first) = model["subtypes"][0].as_str() {
                    return self.sample(first);
                }
                // Follow only required edges to stop at optional recursive references.
                let mut value = json!({});
                for field in fields(model).iter().filter(|f| f["required"] == true) {
                    value[field["name"].as_str().expect("field name")] = self.field_sample(field);
                }
                value
            }
        }
    }
}

fn fields(item: &Value) -> &[Value] {
    item["fields"].as_array().map_or(&[], Vec::as_slice)
}

#[test]
fn every_update_dispatches_by_wire_field_and_round_trips() {
    use crate::model::Update;

    let contract = Contract::load();
    let mut count = 0;
    for field in fields(&contract.spec["types"]["Update"]) {
        let key = field["name"].as_str().expect("update key");
        if key == "update_id" {
            continue;
        }
        let mut raw = json!({"update_id": 71});
        raw[key] = contract.field_sample(field);
        let update =
            from_value::<Update>(raw.clone()).unwrap_or_else(|e| panic!("Update.{key}: {e}"));
        let kind = update.event().expect("one event").kind().expect("known");
        assert_eq!(kind.as_str(), key);
        assert_eq!(to_value(update).expect("round trip"), raw, "Update.{key}");
        count += 1;
    }
    assert_eq!(count, 29);
}

#[test]
fn mutating_spec_type_requiredness_method_or_tag_stops_contract_check() {
    extern crate std;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use crate::requests::{GetMe, SendMediaGroup, SendMessage};

    let base: Value = from_str(include_str!("../../../codegen/telegram/api.json")).expect("spec");

    // 1. Mutating a field type without changing method count fails check.
    let mut bad_type = base.clone();
    let send_fields = bad_type["methods"]["sendMessage"]["fields"]
        .as_array_mut()
        .expect("fields");
    send_fields
        .iter_mut()
        .find(|f| f["name"] == "text")
        .expect("text")["types"] = json!(["Integer"]);
    let mut contract = Contract { spec: bad_type };
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            contract.check::<SendMessage>();
        }))
        .is_err(),
        "mutated field type must fail contract check"
    );

    // 2. Mutating a return type fails check.
    let mut bad_return = base.clone();
    bad_return["methods"]["getMe"]["returns"] = json!(["User"]);
    let mut contract = Contract { spec: bad_return };
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            contract.check::<GetMe>();
        }))
        .is_err(),
        "mutated return type must fail contract check"
    );

    // 3. Mutating field requiredness fails check.
    let mut bad_req = base.clone();
    bad_req["methods"]["sendMessage"]["fields"]
        .as_array_mut()
        .expect("fields")
        .iter_mut()
        .find(|f| f["name"] == "text")
        .expect("text")["required"] = json!(false);
    let mut contract = Contract { spec: bad_req };
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            contract.check::<SendMessage>();
        }))
        .is_err(),
        "mutated field requiredness must fail contract check"
    );

    // 4. Adding an unknown method fails finish().
    let mut extra_method = base.clone();
    extra_method["methods"]["futureMethod"] =
        json!({"name": "futureMethod", "returns": ["Boolean"], "fields": []});
    let contract = Contract { spec: extra_method };
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            contract.finish();
        }))
        .is_err(),
        "uncovered method must fail contract finish"
    );

    // 5. Mutating a subtype tag fails check.
    let mut bad_tag = base.clone();
    let photo_fields = bad_tag["types"]["InputMediaPhoto"]["fields"]
        .as_array_mut()
        .expect("InputMediaPhoto fields");
    photo_fields
        .iter_mut()
        .find(|f| f["name"] == "type")
        .expect("type field")["description"] = json!("Type of the result, must be \"photox\"");
    let mut contract = Contract { spec: bad_tag };
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            contract.check::<SendMediaGroup>();
        }))
        .is_err(),
        "mutated subtype tag must fail contract check"
    );

    // 6. Mutating Update event kinds fails Contract::from_json().
    let mut bad_events = base;
    bad_events["types"]["Update"]["fields"]
        .as_array_mut()
        .expect("Update fields")
        .push(json!({
            "name": "future_event",
            "types": ["Message"],
            "required": false,
            "description": "Future event"
        }));
    let raw = serde_json::to_string(&bad_events).expect("serialize bad_events");
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            let _ = Contract::from_json(&raw);
        }))
        .is_err(),
        "mutated Update event kinds must fail contract check"
    );
}
