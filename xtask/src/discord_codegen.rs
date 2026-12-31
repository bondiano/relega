//! Discord API v10 + Gateway v10 code generator.
//!
//! Reads the vendored official `OpenAPI` 3.1.0 specification (`codegen/discord/openapi.json`)
//! and Gateway/Voice/Webhook specification (`codegen/discord/gateway.json`) and generates:
//!
//! - `crates/discord-types/src/generated/models.rs` (all 552 `OpenAPI` schemas + deduped unions)
//! - `crates/discord-types/src/generated/method_info.rs` (all 250 REST operations metadata)
//! - `crates/discord-types/src/generated/gateway_info.rs` (79 Gateway events, opcodes, Voice v8, Webhook Events)
//! - `crates/discord-client/src/generated.rs` (all 250 typed `Request` implementations)

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use miette::{IntoDiagnostic, Result, WrapErr, bail, miette};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::codegen::Mode;

const OPENAPI_REL_PATH: &str = "codegen/discord/openapi.json";
const GATEWAY_REL_PATH: &str = "codegen/discord/gateway.json";
const MODELS_REL_PATH: &str = "crates/discord-types/src/generated/models.rs";
const METHOD_INFO_REL_PATH: &str = "crates/discord-types/src/generated/method_info.rs";
const GATEWAY_INFO_REL_PATH: &str = "crates/discord-types/src/generated/gateway_info.rs";
const CLIENT_GEN_REL_PATH: &str = "crates/discord-client/src/generated.rs";

#[derive(Debug, Deserialize)]
struct GatewaySpec {
    gateway_version: u8,
    voice_gateway_version: u8,
    opcodes: Vec<GatewayOpcodeSpec>,
    close_codes: Vec<GatewayCloseCodeSpec>,
    dispatch_events: Vec<WireNamedSpec>,
    voice_opcodes: Vec<VoiceOpcodeSpec>,
    voice_close_codes: Vec<VoiceCloseCodeSpec>,
    webhook_event_types: Vec<WireNamedSpec>,
}

#[derive(Debug, Deserialize)]
struct GatewayOpcodeSpec {
    code: u8,
    name: String,
    direction: String,
    description: String,
}

#[derive(Debug, Deserialize)]
struct GatewayCloseCodeSpec {
    code: u16,
    name: String,
    reconnect: bool,
    resume: bool,
}

#[derive(Debug, Deserialize)]
struct WireNamedSpec {
    name: String,
    wire: String,
}

#[derive(Debug, Deserialize)]
struct VoiceOpcodeSpec {
    code: u8,
    name: String,
    direction: String,
}

#[derive(Debug, Deserialize)]
struct VoiceCloseCodeSpec {
    code: u16,
    name: String,
    reconnect: bool,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors OpenAPI operation media-type capabilities and retry idempotency flags"
)]
#[derive(Clone, Debug)]
struct OperationSpec {
    operation_id: String,
    struct_name: String,
    http_method: &'static str,
    path_template: String,
    summary: String,
    major_param: &'static str,
    auth: &'static str,
    supports_json: bool,
    supports_multipart: bool,
    supports_form: bool,
    is_idempotent: bool,
    path_params: Vec<ParamSpec>,
    query_params: Vec<ParamSpec>,
    body: Option<BodySpec>,
    response: ResponseSpec,
}

#[derive(Clone, Debug)]
struct ParamSpec {
    wire_name: String,
    rust_name: String,
    rust_type: String,
    required: bool,
    is_array: bool,
}

#[derive(Clone, Debug)]
enum BodyKind {
    NamedModel(String),
    InlineStruct {
        struct_name: String,
        fields: Vec<FieldDef>,
    },
    ArrayOf(String),
    Union(String),
    FreeMap,
}

#[derive(Clone, Debug)]
struct BodySpec {
    required: bool,
    kind: BodyKind,
}

#[derive(Clone, Debug)]
enum ResponseSpec {
    Empty,
    Bytes,
    Text,
    Json(String),
    OptionalJson(String),
}

#[derive(Clone, Debug)]
struct FieldDef {
    wire_name: String,
    rust_name: String,
    rust_type: String,
    optional: bool,
    use_patch: bool,
    description: String,
    direct_deps: Vec<String>,
}

#[derive(Clone, Debug)]
struct StructDef {
    name: String,
    description: String,
    fields: Vec<FieldDef>,
    has_additional_map: Option<String>,
}

#[derive(Clone, Debug)]
struct IntEnumDef {
    name: String,
    description: String,
    variants: Vec<(String, i64, String)>,
}

#[derive(Clone, Debug)]
struct StrEnumDef {
    name: String,
    description: String,
    variants: Vec<(String, String, String)>,
}

#[derive(Clone, Debug)]
enum UnionDispatch {
    TaggedInt {
        field: String,
        variants: Vec<(String, String, i64)>,
    },
    TaggedStr {
        field: String,
        variants: Vec<(String, String, String)>,
    },
    Untagged {
        variants: Vec<(String, String)>,
    },
    IntOrString,
    StringOrSnowflakeList,
    ErrorDetails,
}

#[derive(Clone, Debug)]
struct UnionDef {
    name: String,
    description: String,
    dispatch: UnionDispatch,
    direct_deps: Vec<String>,
}

struct Generator<'a> {
    schemas: &'a Map<String, Value>,
    structs: BTreeMap<String, StructDef>,
    int_enums: BTreeMap<String, IntEnumDef>,
    str_enums: BTreeMap<String, StrEnumDef>,
    unions: BTreeMap<String, UnionDef>,
    union_key_to_name: BTreeMap<Vec<String>, String>,
    /// Map from object schema name to its unique constant discriminator `(field, int_or_str)`.
    discriminators: BTreeMap<String, (String, Value)>,
}

pub(super) fn run(repo_root: &Path, mode: Mode) -> Result<()> {
    let openapi_path = repo_root.join(OPENAPI_REL_PATH);
    let openapi_bytes = fs::read(&openapi_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", openapi_path.display()))?;
    let openapi: Value = serde_json::from_slice(&openapi_bytes)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to parse {}", openapi_path.display()))?;

    let gateway_path = repo_root.join(GATEWAY_REL_PATH);
    let gateway_bytes = fs::read(&gateway_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", gateway_path.display()))?;
    let gateway: GatewaySpec = serde_json::from_slice(&gateway_bytes)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to parse {}", gateway_path.display()))?;

    let generated = generate_all(&openapi, &gateway)?;
    let mut formatted = Vec::with_capacity(generated.len());
    for (rel_path, raw_source) in generated {
        let pretty = format_rust(repo_root, &raw_source)
            .wrap_err_with(|| format!("failed to rustfmt generated {rel_path}"))?;
        formatted.push((rel_path, pretty));
    }

    let api_ver = openapi["info"]["version"].as_str().unwrap_or("10");
    let schema_count = openapi["components"]["schemas"]
        .as_object()
        .map_or(0, Map::len);
    let op_count = count_operations(&openapi);

    match mode {
        Mode::Write => {
            for (rel_path, content) in &formatted {
                let full = repo_root.join(rel_path);
                if fs::read_to_string(&full)
                    .as_ref()
                    .is_ok_and(|disk| disk == content)
                {
                    continue;
                }
                if let Some(parent) = full.parent() {
                    fs::create_dir_all(parent)
                        .into_diagnostic()
                        .wrap_err_with(|| format!("failed to create {}", parent.display()))?;
                }
                fs::write(&full, content)
                    .into_diagnostic()
                    .wrap_err_with(|| format!("failed to write {}", full.display()))?;
            }
            println!(
                "generated Discord API v{api_ver} ({schema_count} schemas, {op_count} operations, {} gateway events) cleanly",
                gateway.dispatch_events.len()
            );
            Ok(())
        }
        Mode::Check => {
            let mut drifted = Vec::new();
            for (rel_path, expected) in &formatted {
                let full = repo_root.join(rel_path);
                let actual = fs::read_to_string(&full).ok();
                if actual.as_deref() != Some(expected.as_str()) {
                    let detail = actual.as_deref().map_or_else(
                        || "file is missing".to_owned(),
                        |disk| first_diff_summary(disk, expected),
                    );
                    drifted.push(format!("{rel_path}: {detail}"));
                }
            }
            if drifted.is_empty() {
                println!(
                    "discord codegen OK (Discord API v{api_ver}, {schema_count} schemas, {op_count} ops, {} files up to date)",
                    formatted.len()
                );
                Ok(())
            } else {
                bail!(
                    "generated Discord API code is out of date — run `cargo relega discord-codegen`:\n  {}",
                    drifted.join("\n  ")
                );
            }
        }
    }
}

fn count_operations(openapi: &Value) -> usize {
    let Some(paths) = openapi["paths"].as_object() else {
        return 0;
    };
    let mut n = 0;
    for item in paths.values() {
        for m in ["get", "post", "put", "patch", "delete"] {
            if item.get(m).is_some() {
                n += 1;
            }
        }
    }
    n
}

fn generate_all(openapi: &Value, gateway: &GatewaySpec) -> Result<Vec<(&'static str, String)>> {
    let Some(schemas) = openapi["components"]["schemas"].as_object() else {
        bail!("OpenAPI spec missing components.schemas object");
    };
    let mut generator = Generator {
        schemas,
        structs: BTreeMap::new(),
        int_enums: BTreeMap::new(),
        str_enums: BTreeMap::new(),
        unions: BTreeMap::new(),
        union_key_to_name: BTreeMap::new(),
        discriminators: BTreeMap::new(),
    };
    generator.collect_discriminators();
    generator.collect_all_schemas()?;
    let ops = generator.collect_all_operations(openapi)?;

    let boxed_edges = generator.compute_cycle_box_edges();
    let models_rs = generator.render_models(openapi, &boxed_edges);
    let method_info_rs = render_method_info(openapi, &ops);
    let gateway_info_rs = render_gateway_info(gateway);
    let client_gen_rs = render_client_generated(openapi, &ops);

    Ok(vec![
        (MODELS_REL_PATH, models_rs),
        (METHOD_INFO_REL_PATH, method_info_rs),
        (GATEWAY_INFO_REL_PATH, gateway_info_rs),
        (CLIENT_GEN_REL_PATH, client_gen_rs),
    ])
}

impl Generator<'_> {
    fn collect_discriminators(&mut self) {
        for (name, schema) in self.schemas {
            let Some(props) = schema.get("properties").and_then(Value::as_object) else {
                continue;
            };
            for candidate in ["type", "entity_type", "trigger_type", "kind"] {
                if let Some(prop) = props.get(candidate)
                    && let Some(arr) = prop.get("enum").and_then(Value::as_array)
                    && arr.len() == 1
                {
                    self.discriminators
                        .insert(name.clone(), (candidate.to_owned(), arr[0].clone()));
                    break;
                }
            }
        }
    }

    fn collect_all_schemas(&mut self) -> Result<()> {
        let names: Vec<String> = self.schemas.keys().cloned().collect();
        for name in names {
            if matches!(name.as_str(), "SnowflakeType" | "Int53Type" | "UInt32Type") {
                continue;
            }
            let schema = &self.schemas[&name];
            if name == "ErrorDetails" {
                self.unions.insert(
                    name.clone(),
                    UnionDef {
                        name: name.clone(),
                        description: sanitize_doc(
                            schema
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or("Discord validation error details."),
                        ),
                        dispatch: UnionDispatch::ErrorDetails,
                        direct_deps: vec!["InnerErrors".to_owned()],
                    },
                );
                continue;
            }
            if let Some(one_of) = schema.get("oneOf").and_then(Value::as_array)
                && one_of.iter().all(|v| v.get("const").is_some())
            {
                let ty = schema.get("type").and_then(Value::as_str).unwrap_or("");
                if ty == "integer" {
                    self.int_enums
                        .insert(name.clone(), parse_int_enum(&name, schema, one_of)?);
                    continue;
                }
                if ty == "string" {
                    self.str_enums
                        .insert(name.clone(), parse_str_enum(&name, schema, one_of)?);
                    continue;
                }
            }
            let st = self.parse_object_schema(&name, schema)?;
            self.structs.insert(name, st);
        }
        Ok(())
    }

    fn parse_object_schema(&mut self, name: &str, schema: &Value) -> Result<StructDef> {
        let mut merged_props: BTreeMap<String, Value> = BTreeMap::new();
        let mut required: BTreeSet<String> = BTreeSet::new();

        if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
            for part in all_of {
                let resolved = if let Some(r) = part.get("$ref").and_then(Value::as_str) {
                    let ref_name = ref_target(r)?;
                    &self.schemas[ref_name]
                } else {
                    part
                };
                if let Some(req) = resolved.get("required").and_then(Value::as_array) {
                    for r in req.iter().filter_map(Value::as_str) {
                        required.insert(r.to_owned());
                    }
                }
                if let Some(props) = resolved.get("properties").and_then(Value::as_object) {
                    for (k, v) in props {
                        merged_props.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        if let Some(req) = schema.get("required").and_then(Value::as_array) {
            for r in req.iter().filter_map(Value::as_str) {
                required.insert(r.to_owned());
            }
        }
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            for (k, v) in props {
                merged_props.insert(k.clone(), v.clone());
            }
        }

        let is_patch_model =
            (name.contains("Patch") || name.contains("Edit") || name.contains("Update"))
                && name.contains("Request");
        let mut fields = Vec::with_capacity(merged_props.len());
        for (prop_name, prop_schema) in &merged_props {
            let is_req = required.contains(prop_name);
            let field = self.parse_field(name, prop_name, prop_schema, is_req, is_patch_model)?;
            fields.push(field);
        }

        let has_additional_map = if fields.is_empty()
            && let Some(ap) = schema.get("additionalProperties")
            && ap.is_object()
        {
            let (ty, _, _) = self.resolve_type(name, "value", ap)?;
            Some(ty)
        } else {
            None
        };

        let description = sanitize_doc(
            schema
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("Discord API v10 schema."),
        );

        Ok(StructDef {
            name: name.to_owned(),
            description,
            fields,
            has_additional_map,
        })
    }

    fn parse_field(
        &mut self,
        owner: &str,
        prop_name: &str,
        prop_schema: &Value,
        is_required: bool,
        is_patch_model: bool,
    ) -> Result<FieldDef> {
        let (base_ty, is_nullable, direct_deps) =
            self.resolve_type(owner, prop_name, prop_schema)?;
        let use_patch = is_patch_model && !is_required && is_nullable;
        let optional = !is_required || is_nullable;

        let description = sanitize_doc(
            prop_schema
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );

        Ok(FieldDef {
            wire_name: prop_name.to_owned(),
            rust_name: sanitize_field_ident(prop_name),
            rust_type: base_ty,
            optional,
            use_patch,
            description,
            direct_deps,
        })
    }

    /// Returns `(rust_type_without_outer_option, is_nullable, direct_unboxed_model_deps)`.
    fn resolve_type(
        &mut self,
        owner: &str,
        field_name: &str,
        schema: &Value,
    ) -> Result<(String, bool, Vec<String>)> {
        if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
            let target = ref_target(r)?;
            return Ok(map_ref_type(target));
        }

        if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
            for item in all_of {
                if let Some(r) = item.get("$ref").and_then(Value::as_str) {
                    let target = ref_target(r)?;
                    return Ok(map_ref_type(target));
                }
            }
        }

        if let Some(variants) = schema
            .get("oneOf")
            .or_else(|| schema.get("anyOf"))
            .and_then(Value::as_array)
        {
            let mut nullable = false;
            let mut non_null = Vec::new();
            for v in variants {
                if v.get("type").and_then(Value::as_str) == Some("null") {
                    nullable = true;
                } else {
                    non_null.push(v);
                }
            }
            if non_null.len() == 1 {
                let (ty, inner_null, deps) = self.resolve_type(owner, field_name, non_null[0])?;
                return Ok((ty, nullable || inner_null, deps));
            }
            if non_null.len() > 1 {
                let union_name = self.register_union(owner, field_name, &non_null)?;
                return Ok((union_name.clone(), nullable, vec![union_name]));
            }
        }

        let (prim, nullable) = extract_primary_type(schema);
        match prim {
            Some("string") => Ok(("String".to_owned(), nullable, Vec::new())),
            Some("integer") => Ok(("i64".to_owned(), nullable, Vec::new())),
            Some("number") => Ok(("f64".to_owned(), nullable, Vec::new())),
            Some("boolean") => Ok(("bool".to_owned(), nullable, Vec::new())),
            Some("array") => {
                if let Some(items) = schema.get("items") {
                    let (inner_ty, inner_null, _) =
                        self.resolve_type(owner, &format!("{field_name}_item"), items)?;
                    let elem = if inner_null {
                        format!("Option<{inner_ty}>")
                    } else {
                        inner_ty
                    };
                    Ok((format!("Vec<{elem}>"), nullable, Vec::new()))
                } else {
                    Ok(("Vec<Value>".to_owned(), nullable, Vec::new()))
                }
            }
            Some("object") => {
                if let Some(ap) = schema.get("additionalProperties")
                    && ap.is_object()
                {
                    let (val_ty, val_null, _) =
                        self.resolve_type(owner, &format!("{field_name}_value"), ap)?;
                    let v = if val_null {
                        format!("Option<{val_ty}>")
                    } else {
                        val_ty
                    };
                    Ok((format!("BTreeMap<String, {v}>"), nullable, Vec::new()))
                } else {
                    Ok(("Value".to_owned(), nullable, Vec::new()))
                }
            }
            _ => Ok(("Value".to_owned(), true, Vec::new())),
        }
    }

    fn register_union(
        &mut self,
        owner: &str,
        field_name: &str,
        variants: &[&Value],
    ) -> Result<String> {
        // Primitive union: i64 | String (Nonce)
        if variants.len() == 2 {
            let types: BTreeSet<&str> = variants
                .iter()
                .filter_map(|v| v.get("type").and_then(Value::as_str))
                .collect();
            if types == BTreeSet::from(["integer", "string"]) {
                let name = "NonceValue".to_owned();
                self.unions.entry(name.clone()).or_insert_with(|| UnionDef {
                    name: name.clone(),
                    description: "Integer or string nonce value.".to_owned(),
                    dispatch: UnionDispatch::IntOrString,
                    direct_deps: Vec::new(),
                });
                return Ok(name);
            }
            if types == BTreeSet::from(["string", "array"]) {
                let name = "StringOrSnowflakeList".to_owned();
                self.unions.entry(name.clone()).or_insert_with(|| UnionDef {
                    name: name.clone(),
                    description: "Single string or list of Discord Snowflakes.".to_owned(),
                    dispatch: UnionDispatch::StringOrSnowflakeList,
                    direct_deps: Vec::new(),
                });
                return Ok(name);
            }
        }

        // Ref-based union
        let mut ref_names = Vec::new();
        for v in variants {
            if let Some(r) = v.get("$ref").and_then(Value::as_str) {
                ref_names.push(ref_target(r)?.to_owned());
            } else {
                // Heterogeneous fallback: Value
                return Ok("Value".to_owned());
            }
        }
        let mut key = ref_names.clone();
        key.sort();
        key.dedup();
        if let Some(existing) = self.union_key_to_name.get(&key) {
            return Ok(existing.clone());
        }

        let name = choose_union_name(owner, field_name, &key, &self.unions, &self.structs);
        let dispatch = self.build_union_dispatch(&key);
        let direct_deps = key.clone();
        self.union_key_to_name.insert(key, name.clone());
        self.unions.insert(
            name.clone(),
            UnionDef {
                name: name.clone(),
                description: format!("Union type generated for `{owner}.{field_name}`."),
                dispatch,
                direct_deps,
            },
        );
        Ok(name)
    }

    fn build_union_dispatch(&self, refs: &[String]) -> UnionDispatch {
        // Check if every ref has a unique constant discriminator on the same field name.
        let mut field_name: Option<String> = None;
        let mut int_tags = Vec::new();
        let mut str_tags = Vec::new();
        let mut seen_ints = BTreeSet::new();
        let mut seen_strs = BTreeSet::new();
        let mut all_int = true;
        let mut all_str = true;

        for r in refs {
            let Some((f, val)) = self.discriminators.get(r) else {
                all_int = false;
                all_str = false;
                break;
            };
            if let Some(prev) = &field_name {
                if prev != f {
                    all_int = false;
                    all_str = false;
                    break;
                }
            } else {
                field_name = Some(f.clone());
            }
            if let Some(n) = val.as_i64() {
                all_str = false;
                if !seen_ints.insert(n) {
                    all_int = false;
                    break;
                }
                int_tags.push((variant_name_from_type(r), r.clone(), n));
            } else if let Some(s) = val.as_str() {
                all_int = false;
                if !seen_strs.insert(s.to_owned()) {
                    all_str = false;
                    break;
                }
                str_tags.push((variant_name_from_type(r), r.clone(), s.to_owned()));
            } else {
                all_int = false;
                all_str = false;
                break;
            }
        }

        if all_int
            && !int_tags.is_empty()
            && let Some(field) = field_name.clone()
        {
            return UnionDispatch::TaggedInt {
                field,
                variants: dedup_variant_names_int(int_tags),
            };
        }
        if all_str
            && !str_tags.is_empty()
            && let Some(field) = field_name
        {
            return UnionDispatch::TaggedStr {
                field,
                variants: dedup_variant_names_str(str_tags),
            };
        }

        let variants = dedup_variant_names_plain(
            refs.iter()
                .map(|r| (variant_name_from_type(r), r.clone()))
                .collect(),
        );
        UnionDispatch::Untagged { variants }
    }

    fn compute_cycle_box_edges(&self) -> BTreeSet<(String, String)> {
        // Direct value-size dependency graph across structs and unions.
        let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (name, st) in &self.structs {
            let mut deps = Vec::new();
            for f in &st.fields {
                deps.extend(f.direct_deps.iter().cloned());
            }
            adj.insert(name.clone(), deps);
        }
        for (name, u) in &self.unions {
            adj.insert(name.clone(), u.direct_deps.clone());
        }

        let mut tarjan = Tarjan {
            adj: &adj,
            index: 0,
            indices: BTreeMap::new(),
            lowlink: BTreeMap::new(),
            stack: Vec::new(),
            on_stack: BTreeSet::new(),
            sccs: Vec::new(),
        };
        let nodes: Vec<String> = adj.keys().cloned().collect();
        for n in &nodes {
            if !tarjan.indices.contains_key(n) {
                tarjan.visit(n);
            }
        }

        let mut boxed = BTreeSet::new();
        for scc in &tarjan.sccs {
            let members: BTreeSet<&str> = scc.iter().map(String::as_str).collect();
            for u in scc {
                if let Some(neighbors) = adj.get(u) {
                    for v in neighbors {
                        if members.contains(v.as_str()) && (scc.len() > 1 || u == v) {
                            boxed.insert((u.clone(), v.clone()));
                        }
                    }
                }
            }
        }
        boxed
    }

    #[expect(
        clippy::too_many_lines,
        reason = "OpenAPI path, parameter, body, response, and security extraction"
    )]
    fn collect_all_operations(&mut self, openapi: &Value) -> Result<Vec<OperationSpec>> {
        let Some(paths) = openapi["paths"].as_object() else {
            bail!("OpenAPI spec missing paths object");
        };
        let components_params = openapi["components"]["parameters"].as_object();
        let components_resps = openapi["components"]["responses"].as_object();

        let mut ops = Vec::new();
        for (path, item) in paths {
            let shared_params = item
                .get("parameters")
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            for (method_key, method_ident) in [
                ("get", "Get"),
                ("post", "Post"),
                ("put", "Put"),
                ("patch", "Patch"),
                ("delete", "Delete"),
            ] {
                let Some(op) = item.get(method_key) else {
                    continue;
                };
                let operation_id = op["operationId"]
                    .as_str()
                    .ok_or_else(|| miette!("missing operationId on {method_key} {path}"))?
                    .to_owned();
                let struct_name = snake_to_pascal(&operation_id);
                let summary = sanitize_doc(
                    op.get("description")
                        .or_else(|| op.get("summary"))
                        .and_then(Value::as_str)
                        .unwrap_or(&operation_id),
                );

                // Parameters
                let mut path_params = Vec::new();
                let mut query_params = Vec::new();
                let op_params = op
                    .get("parameters")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice);
                let mut seen_names = BTreeSet::new();

                for raw_par in shared_params.iter().chain(op_params.iter()) {
                    let par = if let Some(r) = raw_par.get("$ref").and_then(Value::as_str) {
                        let key = ref_target(r)?;
                        components_params
                            .and_then(|m| m.get(key))
                            .ok_or_else(|| miette!("missing parameter ref {key}"))?
                    } else {
                        raw_par
                    };
                    let loc = par["in"].as_str().unwrap_or("");
                    let wire_name = par["name"].as_str().unwrap_or("").to_owned();
                    let req = par
                        .get("required")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let pschema = par.get("schema").unwrap_or(&Value::Null);
                    let (ty, _, _) = self.resolve_type(&struct_name, &wire_name, pschema)?;
                    let is_array = ty.starts_with("Vec<");
                    let rust_type = qualify_model_type(&ty);
                    let mut rust_name = sanitize_field_ident(&wire_name);
                    if !seen_names.insert(rust_name.clone()) {
                        rust_name = format!("query_{rust_name}");
                        seen_names.insert(rust_name.clone());
                    }
                    let spec = ParamSpec {
                        wire_name,
                        rust_name,
                        rust_type,
                        required: req,
                        is_array,
                    };
                    if loc == "path" {
                        path_params.push(spec);
                    } else if loc == "query" {
                        query_params.push(spec);
                    }
                }

                // Request body
                let rb = op.get("requestBody");
                let mut supports_json = false;
                let mut supports_multipart = false;
                let mut supports_form = false;
                let mut body = None;
                if let Some(rb) = rb
                    && let Some(content) = rb.get("content").and_then(Value::as_object)
                {
                    supports_json = content.contains_key("application/json");
                    supports_multipart = content.contains_key("multipart/form-data");
                    supports_form = content.contains_key("application/x-www-form-urlencoded");
                    let req = rb.get("required").and_then(Value::as_bool).unwrap_or(false);
                    let chosen = content
                        .get("application/json")
                        .or_else(|| content.get("multipart/form-data"))
                        .or_else(|| content.get("application/x-www-form-urlencoded"))
                        .and_then(|c| c.get("schema"));
                    if let Some(bs) = chosen {
                        let kind = self.parse_request_body_kind(&struct_name, bs)?;
                        body = Some(BodySpec {
                            required: req && !matches!(kind, BodyKind::FreeMap),
                            kind,
                        });
                    }
                }

                // 2xx Response
                let response = self.parse_response_spec(&struct_name, op, components_resps)?;

                // Security
                let auth = classify_auth(op);
                let major_param = classify_major_param(path);
                let is_idempotent = classify_idempotency(method_ident, &operation_id);

                ops.push(OperationSpec {
                    operation_id,
                    struct_name,
                    http_method: method_ident,
                    path_template: path.clone(),
                    summary,
                    major_param,
                    auth,
                    supports_json,
                    supports_multipart,
                    supports_form,
                    is_idempotent,
                    path_params,
                    query_params,
                    body,
                    response,
                });
            }
        }
        ops.sort_by(|a, b| a.operation_id.cmp(&b.operation_id));
        Ok(ops)
    }

    fn parse_request_body_kind(&mut self, op_struct: &str, schema: &Value) -> Result<BodyKind> {
        if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
            let target = ref_target(r)?;
            return Ok(BodyKind::NamedModel(format!("models::{target}")));
        }
        if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
            for item in all_of {
                if let Some(r) = item.get("$ref").and_then(Value::as_str) {
                    let target = ref_target(r)?;
                    return Ok(BodyKind::NamedModel(format!("models::{target}")));
                }
            }
        }
        if let Some(variants) = schema
            .get("anyOf")
            .or_else(|| schema.get("oneOf"))
            .and_then(Value::as_array)
        {
            let non_null: Vec<&Value> = variants
                .iter()
                .filter(|v| v.get("type").and_then(Value::as_str) != Some("null"))
                .collect();
            if non_null.len() == 1
                && let Some(r) = non_null[0].get("$ref").and_then(Value::as_str)
            {
                let target = ref_target(r)?;
                return Ok(BodyKind::NamedModel(format!("models::{target}")));
            }
            if non_null.len() > 1 {
                let u = self.register_union(op_struct, "body", &non_null)?;
                return Ok(BodyKind::Union(qualify_model_type(&u)));
            }
        }
        let (prim, _) = extract_primary_type(schema);
        if prim == Some("array")
            && let Some(items) = schema.get("items")
        {
            let (ty, _, _) = self.resolve_type(op_struct, "body_item", items)?;
            return Ok(BodyKind::ArrayOf(qualify_model_type(&ty)));
        }
        if prim == Some("object")
            && let Some(props) = schema.get("properties").and_then(Value::as_object)
            && !props.is_empty()
        {
            let body_struct_name = format!("{op_struct}Body");
            let req_set: BTreeSet<String> = schema
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            let mut fields = Vec::new();
            for (k, v) in props {
                // Skip multipart binary `files` property — handled via `DiscordFile` list.
                if k == "files" && v.get("format").and_then(Value::as_str) == Some("binary") {
                    continue;
                }
                let mut f =
                    self.parse_field(&body_struct_name, k, v, req_set.contains(k), false)?;
                f.rust_type = qualify_model_type(&f.rust_type);
                fields.push(f);
            }
            return Ok(BodyKind::InlineStruct {
                struct_name: body_struct_name,
                fields,
            });
        }
        Ok(BodyKind::FreeMap)
    }

    fn parse_response_spec(
        &mut self,
        op_struct: &str,
        op: &Value,
        components_resps: Option<&Map<String, Value>>,
    ) -> Result<ResponseSpec> {
        let Some(responses) = op.get("responses").and_then(Value::as_object) else {
            return Ok(ResponseSpec::Empty);
        };
        let has_204 = responses.contains_key("204");
        for code in ["200", "201", "202", "204"] {
            let Some(raw) = responses.get(code) else {
                continue;
            };
            let robj = if let Some(r) = raw.get("$ref").and_then(Value::as_str) {
                let key = ref_target(r)?;
                components_resps.and_then(|m| m.get(key)).unwrap_or(raw)
            } else {
                raw
            };
            let Some(content) = robj.get("content").and_then(Value::as_object) else {
                return Ok(ResponseSpec::Empty);
            };
            if let Some(json_obj) = content.get("application/json")
                && let Some(schema) = json_obj.get("schema")
            {
                let (ty, nullable, _) = self.resolve_type(op_struct, "response", schema)?;
                let q = qualify_model_type(&ty);
                let out = if nullable { format!("Option<{q}>") } else { q };
                return Ok(if has_204 {
                    ResponseSpec::OptionalJson(out)
                } else {
                    ResponseSpec::Json(out)
                });
            }
            if content.contains_key("image/png") {
                return Ok(ResponseSpec::Bytes);
            }
            if content.contains_key("text/csv") {
                return Ok(ResponseSpec::Text);
            }
            return Ok(ResponseSpec::Empty);
        }
        Ok(ResponseSpec::Empty)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "renders integer enums, string enums, structs, and unions into models.rs"
    )]
    fn render_models(&self, openapi: &Value, boxed_edges: &BTreeSet<(String, String)>) -> String {
        let ver = openapi["info"]["version"].as_str().unwrap_or("10");
        let box_import = if boxed_edges.is_empty() {
            ""
        } else {
            "use alloc::boxed::Box;\n"
        };
        let mut out = String::with_capacity(256 * 1024);
        let _ = writeln!(
            out,
            "//! Discord API v{ver} data models generated from `codegen/discord/openapi.json`.\n\
             //!\n\
             //! Do not edit by hand — run `cargo relega discord-codegen` to regenerate.\n\
             #![allow(\n\
                 clippy::doc_markdown,\n\
                 clippy::large_enum_variant,\n\
                 clippy::struct_excessive_bools,\n\
                 clippy::too_many_lines,\n\
                 clippy::derive_partial_eq_without_eq,\n\
                 clippy::pub_underscore_fields,\n\
                 missing_docs,\n\
             )]\n\
             \n\
             {box_import}\
             use alloc::collections::BTreeMap;\n\
             use alloc::string::{{String, ToString as _}};\n\
             use alloc::vec::Vec;\n\
             use core::fmt;\n\
             \n\
             use serde::de::{{self, Visitor}};\n\
             use serde::{{Deserialize, Deserializer, Serialize, Serializer}};\n\
             use serde_json::{{Value, from_value}};\n\
             \n\
             use crate::{{Patch, Snowflake}};\n"
        );

        // 1. Integer enums
        for e in self.int_enums.values() {
            let _ = writeln!(out, "/// {}", e.description);
            let _ = writeln!(
                out,
                "#[non_exhaustive]\n#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]"
            );
            let _ = writeln!(out, "pub enum {} {{", e.name);
            for (vname, val, vdoc) in &e.variants {
                if vdoc.is_empty() {
                    let _ = writeln!(out, "    /// Wire value `{val}`.");
                } else {
                    let _ = writeln!(out, "    /// {vdoc}");
                }
                let _ = writeln!(out, "    {vname},");
            }
            let _ = writeln!(
                out,
                "    /// Forward-compatible unknown wire value.\n    Unknown(i64),\n}}\n"
            );
            let _ = writeln!(out, "impl {} {{", e.name);
            let _ = writeln!(
                out,
                "    /// Convert to Discord wire integer.\n    #[must_use]\n    pub const fn as_i64(self) -> i64 {{\n        match self {{"
            );
            for (vname, val, _) in &e.variants {
                let _ = writeln!(out, "            Self::{vname} => {val},");
            }
            let _ = writeln!(
                out,
                "            Self::Unknown(v) => v,\n        }}\n    }}\n"
            );
            let _ = writeln!(
                out,
                "    /// Parse from Discord wire integer.\n    #[must_use]\n    pub const fn from_i64(value: i64) -> Self {{\n        match value {{"
            );
            for (vname, val, _) in &e.variants {
                let _ = writeln!(out, "            {val} => Self::{vname},");
            }
            let _ = writeln!(
                out,
                "            other => Self::Unknown(other),\n        }}\n    }}\n}}\n"
            );
            let _ = writeln!(
                out,
                "impl Serialize for {} {{\n    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{\n        serializer.serialize_i64(self.as_i64())\n    }}\n}}\n",
                e.name
            );
            let _ = writeln!(
                out,
                "impl<'de> Deserialize<'de> for {} {{\n    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{\n        i64::deserialize(deserializer).map(Self::from_i64)\n    }}\n}}\n",
                e.name
            );
        }

        // 2. String enums
        for e in self.str_enums.values() {
            let _ = writeln!(out, "/// {}", e.description);
            let _ = writeln!(
                out,
                "#[non_exhaustive]\n#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]"
            );
            let _ = writeln!(out, "pub enum {} {{", e.name);
            for (vname, wire, vdoc) in &e.variants {
                if vdoc.is_empty() {
                    let _ = writeln!(out, "    /// Wire value `{wire}`.");
                } else {
                    let _ = writeln!(out, "    /// {vdoc}");
                }
                let _ = writeln!(out, "    {vname},");
            }
            let _ = writeln!(
                out,
                "    /// Forward-compatible unknown wire string.\n    Unknown(String),\n}}\n"
            );
            let _ = writeln!(out, "impl {} {{", e.name);
            let _ = writeln!(
                out,
                "    /// Wire string representation.\n    #[must_use]\n    pub fn as_str(&self) -> &str {{\n        match self {{"
            );
            for (vname, wire, _) in &e.variants {
                let _ = writeln!(out, "            Self::{vname} => {wire:?},");
            }
            let _ = writeln!(
                out,
                "            Self::Unknown(s) => s.as_str(),\n        }}\n    }}\n"
            );
            let _ = writeln!(
                out,
                "    /// Parse from wire string.\n    #[must_use]\n    pub fn from_wire(value: &str) -> Self {{\n        match value {{"
            );
            for (vname, wire, _) in &e.variants {
                let _ = writeln!(out, "            {wire:?} => Self::{vname},");
            }
            let _ = writeln!(
                out,
                "            other => Self::Unknown(other.to_string()),\n        }}\n    }}\n}}\n"
            );
            let _ = writeln!(
                out,
                "impl Serialize for {} {{\n    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{\n        serializer.serialize_str(self.as_str())\n    }}\n}}\n",
                e.name
            );
            let _ = writeln!(
                out,
                "impl<'de> Deserialize<'de> for {} {{\n    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{\n        String::deserialize(deserializer).map(|s| Self::from_wire(&s))\n    }}\n}}\n",
                e.name
            );
        }

        // 3. Structs
        let defaultable = self.compute_defaultable_structs();
        for st in self.structs.values() {
            let _ = writeln!(out, "/// {}", st.description);
            if let Some(map_val) = &st.has_additional_map {
                let _ = writeln!(
                    out,
                    "#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]\n#[serde(transparent)]\npub struct {}(pub BTreeMap<String, {map_val}>);\n",
                    st.name
                );
                continue;
            }
            let derives = if defaultable.contains(&st.name) {
                "#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]"
            } else {
                "#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]"
            };
            let _ = writeln!(out, "{derives}\npub struct {} {{", st.name);
            for f in &st.fields {
                if !f.description.is_empty() {
                    let _ = writeln!(out, "    /// {}", f.description);
                }
                let inner_ty = if boxed_edges.contains(&(st.name.clone(), f.rust_type.clone())) {
                    format!("Box<{}>", f.rust_type)
                } else {
                    f.rust_type.clone()
                };
                if f.rust_name.trim_start_matches("r#") != f.wire_name {
                    let _ = writeln!(out, "    #[serde(rename = {:?})]", f.wire_name);
                }
                if f.use_patch {
                    let _ = writeln!(
                        out,
                        "    #[serde(default, skip_serializing_if = \"Patch::is_unchanged\")]\n    pub {}: Patch<{inner_ty}>,",
                        f.rust_name
                    );
                } else if f.optional {
                    let _ = writeln!(
                        out,
                        "    #[serde(default, skip_serializing_if = \"Option::is_none\")]\n    pub {}: Option<{inner_ty}>,",
                        f.rust_name
                    );
                } else {
                    let _ = writeln!(out, "    pub {}: {inner_ty},", f.rust_name);
                }
            }
            let _ = writeln!(out, "}}\n");
        }

        // 4. Union enums
        for u in self.unions.values() {
            render_union(&mut out, u, boxed_edges);
        }

        out
    }

    fn compute_defaultable_structs(&self) -> BTreeSet<String> {
        let mut defaultable = BTreeSet::new();
        for (name, st) in &self.structs {
            if st.has_additional_map.is_some() {
                defaultable.insert(name.clone());
            }
        }
        loop {
            let mut changed = false;
            for (name, st) in &self.structs {
                if defaultable.contains(name) {
                    continue;
                }
                let all_default = st.fields.iter().all(|f| {
                    f.optional
                        || f.use_patch
                        || matches!(
                            f.rust_type.as_str(),
                            "String" | "bool" | "i64" | "u32" | "f64" | "Snowflake" | "Value"
                        )
                        || f.rust_type.starts_with("Vec<")
                        || f.rust_type.starts_with("BTreeMap<")
                        || defaultable.contains(&f.rust_type)
                });
                if all_default {
                    defaultable.insert(name.clone());
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        defaultable
    }
}

struct Tarjan<'g> {
    adj: &'g BTreeMap<String, Vec<String>>,
    index: usize,
    indices: BTreeMap<String, usize>,
    lowlink: BTreeMap<String, usize>,
    stack: Vec<String>,
    on_stack: BTreeSet<String>,
    sccs: Vec<Vec<String>>,
}

impl Tarjan<'_> {
    fn visit(&mut self, v: &str) {
        self.indices.insert(v.to_owned(), self.index);
        self.lowlink.insert(v.to_owned(), self.index);
        self.index += 1;
        self.stack.push(v.to_owned());
        self.on_stack.insert(v.to_owned());

        if let Some(neighbors) = self.adj.get(v) {
            for w in neighbors {
                if !self.adj.contains_key(w) {
                    continue;
                }
                if !self.indices.contains_key(w) {
                    self.visit(w);
                    let low_v = self.lowlink[v];
                    let low_w = self.lowlink[w];
                    if low_w < low_v {
                        self.lowlink.insert(v.to_owned(), low_w);
                    }
                } else if self.on_stack.contains(w) {
                    let low_v = self.lowlink[v];
                    let idx_w = self.indices[w];
                    if idx_w < low_v {
                        self.lowlink.insert(v.to_owned(), idx_w);
                    }
                }
            }
        }

        if self.lowlink[v] == self.indices[v] {
            let mut comp = Vec::new();
            while let Some(w) = self.stack.pop() {
                self.on_stack.remove(&w);
                let done = w == v;
                comp.push(w);
                if done {
                    break;
                }
            }
            self.sccs.push(comp);
        }
    }
}

fn map_ref_type(target: &str) -> (String, bool, Vec<String>) {
    match target {
        "SnowflakeType" => ("Snowflake".to_owned(), false, Vec::new()),
        "Int53Type" => ("i64".to_owned(), false, Vec::new()),
        "UInt32Type" => ("u32".to_owned(), false, Vec::new()),
        other => (other.to_owned(), false, vec![other.to_owned()]),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "emits Serialize and Deserialize implementations for every OpenAPI union dispatch strategy"
)]
fn render_union(out: &mut String, u: &UnionDef, boxed_edges: &BTreeSet<(String, String)>) {
    let _ = writeln!(out, "/// {}", u.description);
    match &u.dispatch {
        UnionDispatch::IntOrString => {
            let _ = writeln!(
                out,
                "#[derive(Clone, Debug, PartialEq, Eq, Hash)]\npub enum {} {{\n    Integer(i64),\n    String(String),\n}}\n",
                u.name
            );
            let _ = writeln!(
                out,
                "impl Serialize for {0} {{\n    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{\n        match self {{\n            Self::Integer(v) => serializer.serialize_i64(*v),\n            Self::String(s) => serializer.serialize_str(s),\n        }}\n    }}\n}}\n",
                u.name
            );
            let _ = writeln!(
                out,
                "impl<'de> Deserialize<'de> for {0} {{\n    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{\n        struct V;\n        impl Visitor<'_> for V {{\n            type Value = {0};\n            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {{ f.write_str(\"integer or string\") }}\n            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {{ Ok({0}::Integer(v)) }}\n            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {{ i64::try_from(v).map({0}::Integer).map_err(|_| E::custom(\"out of i64 range\")) }}\n            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {{ Ok({0}::String(v.to_string())) }}\n        }}\n        deserializer.deserialize_any(V)\n    }}\n}}\n",
                u.name
            );
        }
        UnionDispatch::StringOrSnowflakeList => {
            let _ = writeln!(
                out,
                "#[derive(Clone, Debug, PartialEq, Eq)]\npub enum {} {{\n    String(String),\n    List(Vec<Snowflake>),\n}}\n",
                u.name
            );
            let _ = writeln!(
                out,
                "impl Serialize for {0} {{\n    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{\n        match self {{\n            Self::String(s) => serializer.serialize_str(s),\n            Self::List(xs) => xs.serialize(serializer),\n        }}\n    }}\n}}\n",
                u.name
            );
            let _ = writeln!(
                out,
                "impl<'de> Deserialize<'de> for {0} {{\n    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{\n        let raw = Value::deserialize(deserializer)?;\n        if let Some(s) = raw.as_str() {{\n            Ok(Self::String(s.to_string()))\n        }} else {{\n            from_value::<Vec<Snowflake>>(raw).map(Self::List).map_err(de::Error::custom)\n        }}\n    }}\n}}\n",
                u.name
            );
        }
        UnionDispatch::ErrorDetails => {
            let _ = writeln!(
                out,
                "#[derive(Clone, Debug, PartialEq)]\npub enum ErrorDetails {{\n    Inner(InnerErrors),\n    Nested(BTreeMap<String, ErrorDetails>),\n}}\n"
            );
            let _ = writeln!(
                out,
                "impl Serialize for ErrorDetails {{\n    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{\n        match self {{\n            Self::Inner(v) => v.serialize(serializer),\n            Self::Nested(m) => m.serialize(serializer),\n        }}\n    }}\n}}\n"
            );
            let _ = writeln!(
                out,
                "impl<'de> Deserialize<'de> for ErrorDetails {{\n    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{\n        let raw = Value::deserialize(deserializer)?;\n        if raw.get(\"_errors\").is_some() {{\n            from_value::<InnerErrors>(raw).map(Self::Inner).map_err(de::Error::custom)\n        }} else {{\n            from_value::<BTreeMap<String, ErrorDetails>>(raw).map(Self::Nested).map_err(de::Error::custom)\n        }}\n    }}\n}}\n"
            );
        }
        UnionDispatch::TaggedInt { field, variants } => {
            let _ = writeln!(
                out,
                "#[non_exhaustive]\n#[derive(Clone, Debug, PartialEq)]\npub enum {} {{",
                u.name
            );
            for (vname, ty, _) in variants {
                let wrapped = if boxed_edges.contains(&(u.name.clone(), ty.clone())) {
                    format!("Box<{ty}>")
                } else {
                    ty.clone()
                };
                let _ = writeln!(out, "    {vname}({wrapped}),");
            }
            let _ = writeln!(out, "    Unknown(Value),\n}}\n");
            let _ = writeln!(
                out,
                "impl Serialize for {} {{\n    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{\n        match self {{",
                u.name
            );
            for (vname, _, _) in variants {
                let _ = writeln!(
                    out,
                    "            Self::{vname}(v) => v.serialize(serializer),"
                );
            }
            let _ = writeln!(
                out,
                "            Self::Unknown(v) => v.serialize(serializer),\n        }}\n    }}\n}}\n"
            );
            let _ = writeln!(
                out,
                "impl<'de> Deserialize<'de> for {} {{\n    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{\n        let raw = Value::deserialize(deserializer)?;\n        match raw.get({field:?}).and_then(Value::as_i64) {{",
                u.name
            );
            for (vname, ty, tag) in variants {
                if boxed_edges.contains(&(u.name.clone(), ty.clone())) {
                    let _ = writeln!(
                        out,
                        "            Some({tag}) => from_value::<{ty}>(raw).map(|v| Self::{vname}(Box::new(v))).map_err(de::Error::custom),"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "            Some({tag}) => from_value::<{ty}>(raw).map(Self::{vname}).map_err(de::Error::custom),"
                    );
                }
            }
            let _ = writeln!(
                out,
                "            _ => Ok(Self::Unknown(raw)),\n        }}\n    }}\n}}\n"
            );
        }
        UnionDispatch::TaggedStr { field, variants } => {
            let _ = writeln!(
                out,
                "#[non_exhaustive]\n#[derive(Clone, Debug, PartialEq)]\npub enum {} {{",
                u.name
            );
            for (vname, ty, _) in variants {
                let wrapped = if boxed_edges.contains(&(u.name.clone(), ty.clone())) {
                    format!("Box<{ty}>")
                } else {
                    ty.clone()
                };
                let _ = writeln!(out, "    {vname}({wrapped}),");
            }
            let _ = writeln!(out, "    Unknown(Value),\n}}\n");
            let _ = writeln!(
                out,
                "impl Serialize for {} {{\n    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{\n        match self {{",
                u.name
            );
            for (vname, _, _) in variants {
                let _ = writeln!(
                    out,
                    "            Self::{vname}(v) => v.serialize(serializer),"
                );
            }
            let _ = writeln!(
                out,
                "            Self::Unknown(v) => v.serialize(serializer),\n        }}\n    }}\n}}\n"
            );
            let _ = writeln!(
                out,
                "impl<'de> Deserialize<'de> for {} {{\n    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{\n        let raw = Value::deserialize(deserializer)?;\n        match raw.get({field:?}).and_then(Value::as_str) {{",
                u.name
            );
            for (vname, ty, tag) in variants {
                if boxed_edges.contains(&(u.name.clone(), ty.clone())) {
                    let _ = writeln!(
                        out,
                        "            Some({tag:?}) => from_value::<{ty}>(raw).map(|v| Self::{vname}(Box::new(v))).map_err(de::Error::custom),"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "            Some({tag:?}) => from_value::<{ty}>(raw).map(Self::{vname}).map_err(de::Error::custom),"
                    );
                }
            }
            let _ = writeln!(
                out,
                "            _ => Ok(Self::Unknown(raw)),\n        }}\n    }}\n}}\n"
            );
        }
        UnionDispatch::Untagged { variants } => {
            let _ = writeln!(
                out,
                "#[non_exhaustive]\n#[derive(Clone, Debug, PartialEq)]\npub enum {} {{",
                u.name
            );
            for (vname, ty) in variants {
                let wrapped = if boxed_edges.contains(&(u.name.clone(), ty.clone())) {
                    format!("Box<{ty}>")
                } else {
                    ty.clone()
                };
                let _ = writeln!(out, "    {vname}({wrapped}),");
            }
            let _ = writeln!(out, "    Unknown(Value),\n}}\n");
            let _ = writeln!(
                out,
                "impl Serialize for {} {{\n    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{\n        match self {{",
                u.name
            );
            for (vname, _) in variants {
                let _ = writeln!(
                    out,
                    "            Self::{vname}(v) => v.serialize(serializer),"
                );
            }
            let _ = writeln!(
                out,
                "            Self::Unknown(v) => v.serialize(serializer),\n        }}\n    }}\n}}\n"
            );
            let _ = writeln!(
                out,
                "impl<'de> Deserialize<'de> for {} {{\n    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{\n        let raw = Value::deserialize(deserializer)?;",
                u.name
            );
            for (vname, ty) in variants {
                if boxed_edges.contains(&(u.name.clone(), ty.clone())) {
                    let _ = writeln!(
                        out,
                        "        if let Ok(v) = from_value::<{ty}>(raw.clone()) {{\n            return Ok(Self::{vname}(Box::new(v)));\n        }}"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "        if let Ok(v) = from_value::<{ty}>(raw.clone()) {{\n            return Ok(Self::{vname}(v));\n        }}"
                    );
                }
            }
            let _ = writeln!(out, "        Ok(Self::Unknown(raw))\n    }}\n}}\n");
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "emits method_info.rs enums, static table, and binary-search helpers"
)]
fn render_method_info(openapi: &Value, ops: &[OperationSpec]) -> String {
    let api_ver = openapi["info"]["version"].as_str().unwrap_or("10");
    let openapi_ver = openapi["openapi"].as_str().unwrap_or("3.1.0");
    let schema_count = openapi["components"]["schemas"]
        .as_object()
        .map_or(0, Map::len);

    let mut out = String::with_capacity(32 * 1024);
    let _ = writeln!(
        out,
        "//! Discord REST API v{api_ver} operation metadata generated from `codegen/discord/openapi.json`.\n\
         //!\n\
         //! Do not edit by hand — run `cargo relega discord-codegen` to regenerate.\n\
         \n\
         /// Discord API version string.\n\
         pub const DISCORD_API_VERSION: &str = {api_ver:?};\n\
         /// `OpenAPI` schema version used for generation.\n\
         pub const DISCORD_OPENAPI_VERSION: &str = {openapi_ver:?};\n\
         /// Total REST operations generated from `codegen/discord/openapi.json`.\n\
         pub const OPERATION_COUNT: usize = {};\n\
         /// Total component schemas in `codegen/discord/openapi.json`.\n\
         pub const SCHEMA_COUNT: usize = {schema_count};\n\
         \n\
         /// HTTP verb for a Discord REST operation.\n\
         #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]\n\
         pub enum HttpMethod {{\n\
             /// `GET`\n\
             Get,\n\
             /// `POST`\n\
             Post,\n\
             /// `PUT`\n\
             Put,\n\
             /// `PATCH`\n\
             Patch,\n\
             /// `DELETE`\n\
             Delete,\n\
         }}\n\
         \n\
         impl HttpMethod {{\n\
             /// Uppercase HTTP verb string.\n\
             #[must_use]\n\
             pub const fn as_str(self) -> &'static str {{\n\
                 match self {{\n\
                     Self::Get => \"GET\",\n\
                     Self::Post => \"POST\",\n\
                     Self::Put => \"PUT\",\n\
                     Self::Patch => \"PATCH\",\n\
                     Self::Delete => \"DELETE\",\n\
                 }}\n\
             }}\n\
         }}\n\
         \n\
         /// Authentication mode accepted by a Discord REST endpoint.\n\
         #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]\n\
         pub enum AuthMode {{\n\
             /// Bot token (`Authorization: Bot <token>`).\n\
             Bot,\n\
             /// `OAuth2` Bearer token (`Authorization: Bearer <token>`).\n\
             OAuth2,\n\
             /// Either Bot token or `OAuth2` Bearer token.\n\
             BotOrOAuth2,\n\
             /// No Authorization header required (token embedded in URL path).\n\
             None,\n\
         }}\n\
         \n\
         /// Major rate-limit parameter class for a Discord REST route.\n\
         #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]\n\
         pub enum MajorParamKind {{\n\
             /// No major parameter.\n\
             None,\n\
             /// Bucketed by `channel_id`.\n\
             ChannelId,\n\
             /// Bucketed by `guild_id`.\n\
             GuildId,\n\
             /// Bucketed by `webhook_id` (and optional `webhook_token`).\n\
             WebhookId,\n\
             /// Bucketed by `interaction_token`.\n\
             InteractionToken,\n\
         }}\n\
         \n\
         /// Static metadata for one Discord REST API operation.\n\
         #[derive(Clone, Copy, Debug, PartialEq, Eq)]\n\
         pub struct OperationMeta {{\n\
             /// Stable `OpenAPI` `operationId`.\n\
             pub operation_id: &'static str,\n\
             /// HTTP verb.\n\
             pub method: HttpMethod,\n\
             /// `OpenAPI` path template.\n\
             pub path_template: &'static str,\n\
             /// Major rate-limit parameter kind.\n\
             pub major_param: MajorParamKind,\n\
             /// Required authentication mode.\n\
             pub auth: AuthMode,\n\
             /// Whether `multipart/form-data` uploads are accepted.\n\
             pub supports_multipart: bool,\n\
             /// Whether `application/x-www-form-urlencoded` bodies are accepted.\n\
             pub supports_form: bool,\n\
             /// Fail-closed idempotency classification for retry policies.\n\
             pub is_idempotent: bool,\n\
         }}\n\
         \n\
         /// Sorted metadata table covering all Discord REST API operations.\n\
         pub const OPERATIONS: &[OperationMeta] = &[",
        ops.len()
    );
    for op in ops {
        let _ = writeln!(
            out,
            "    OperationMeta {{\n\
                 operation_id: {:?},\n\
                 method: HttpMethod::{},\n\
                 path_template: {:?},\n\
                 major_param: MajorParamKind::{},\n\
                 auth: AuthMode::{},\n\
                 supports_multipart: {},\n\
                 supports_form: {},\n\
                 is_idempotent: {},\n\
             }},",
            op.operation_id,
            op.http_method,
            op.path_template,
            op.major_param,
            op.auth,
            op.supports_multipart,
            op.supports_form,
            op.is_idempotent
        );
    }
    let _ = writeln!(
        out,
        "];\n\
         \n\
         /// Look up metadata for `operation_id` by binary search.\n\
         #[must_use]\n\
         pub fn operation_meta(operation_id: &str) -> Option<&'static OperationMeta> {{\n\
             OPERATIONS\n\
                 .binary_search_by(|m| m.operation_id.cmp(operation_id))\n\
                 .ok()\n\
                 .map(|idx| &OPERATIONS[idx])\n\
         }}\n\
         \n\
         /// Fail-closed idempotency check by `OpenAPI` `operation_id`.\n\
         #[must_use]\n\
         pub fn is_idempotent(operation_id: &str) -> bool {{\n\
             operation_meta(operation_id).is_some_and(|m| m.is_idempotent)\n\
         }}\n"
    );
    out
}

#[expect(
    clippy::too_many_lines,
    reason = "emits Gateway, Voice, and Application Webhook Events metadata enums"
)]
fn render_gateway_info(gw: &GatewaySpec) -> String {
    let mut out = String::with_capacity(24 * 1024);
    let _ = writeln!(
        out,
        "//! Discord Gateway v{}, Voice Gateway v{}, and Webhook Events metadata.\n\
         //!\n\
         //! Generated from `codegen/discord/gateway.json` — run `cargo relega discord-codegen`.\n\
         \n\
         use alloc::string::{{String, ToString as _}};\n\
         \n\
         /// Discord Gateway protocol version.\n\
         pub const GATEWAY_VERSION: u8 = {};\n\
         /// Discord Voice Gateway protocol version.\n\
         pub const VOICE_GATEWAY_VERSION: u8 = {};\n\
         /// Number of known Gateway v{} dispatch events.\n\
         pub const DISPATCH_EVENT_COUNT: usize = {};\n",
        gw.gateway_version,
        gw.voice_gateway_version,
        gw.gateway_version,
        gw.voice_gateway_version,
        gw.gateway_version,
        gw.dispatch_events.len()
    );

    // GatewayOpcode
    let _ = writeln!(
        out,
        "/// Discord Gateway v{} opcodes.\n#[non_exhaustive]\n#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]\npub enum GatewayOpcode {{",
        gw.gateway_version
    );
    for op in &gw.opcodes {
        let _ = writeln!(
            out,
            "    /// `{}` ({}): {}\n    {},",
            op.code,
            op.direction,
            sanitize_doc(&op.description),
            op.name
        );
    }
    let _ = writeln!(out, "    /// Unrecognized opcode.\n    Unknown(u8),\n}}\n");
    let _ = writeln!(
        out,
        "impl GatewayOpcode {{\n    /// Convert from numeric opcode.\n    #[must_use]\n    pub const fn from_u8(code: u8) -> Self {{\n        match code {{"
    );
    for op in &gw.opcodes {
        let _ = writeln!(out, "            {} => Self::{},", op.code, op.name);
    }
    let _ = writeln!(
        out,
        "            other => Self::Unknown(other),\n        }}\n    }}\n"
    );
    let _ = writeln!(
        out,
        "    /// Convert to numeric opcode.\n    #[must_use]\n    pub const fn as_u8(self) -> u8 {{\n        match self {{"
    );
    for op in &gw.opcodes {
        let _ = writeln!(out, "            Self::{} => {},", op.name, op.code);
    }
    let _ = writeln!(
        out,
        "            Self::Unknown(c) => c,\n        }}\n    }}\n}}\n"
    );

    // GatewayCloseCode
    let _ = writeln!(
        out,
        "/// Discord Gateway WebSocket close codes (`4000..=4014`).\n#[non_exhaustive]\n#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]\npub enum GatewayCloseCode {{"
    );
    for cc in &gw.close_codes {
        let _ = writeln!(
            out,
            "    /// Close code `{}` (reconnect={}, resume={}).\n    {},",
            cc.code, cc.reconnect, cc.resume, cc.name
        );
    }
    let _ = writeln!(
        out,
        "    /// Other WebSocket close code.\n    Unknown(u16),\n}}\n"
    );
    let _ = writeln!(
        out,
        "impl GatewayCloseCode {{\n    /// Parse a numeric WebSocket close code.\n    #[must_use]\n    pub const fn from_u16(code: u16) -> Self {{\n        match code {{"
    );
    for cc in &gw.close_codes {
        let _ = writeln!(out, "            {} => Self::{},", cc.code, cc.name);
    }
    let _ = writeln!(
        out,
        "            other => Self::Unknown(other),\n        }}\n    }}\n"
    );
    let _ = writeln!(
        out,
        "    /// Returns `true` when the shard should reconnect after this close code.\n    #[must_use]\n    pub const fn should_reconnect(self) -> bool {{\n        match self {{"
    );
    let reconnect_true: Vec<String> = gw
        .close_codes
        .iter()
        .filter(|cc| cc.reconnect)
        .map(|cc| format!("Self::{}", cc.name))
        .collect();
    let reconnect_false: Vec<String> = gw
        .close_codes
        .iter()
        .filter(|cc| !cc.reconnect)
        .map(|cc| format!("Self::{}", cc.name))
        .collect();
    if !reconnect_true.is_empty() {
        let _ = writeln!(out, "            {} => true,", reconnect_true.join(" | "));
    }
    if !reconnect_false.is_empty() {
        let _ = writeln!(out, "            {} => false,", reconnect_false.join(" | "));
    }
    let _ = writeln!(
        out,
        "            Self::Unknown(code) => code < 4000,\n        }}\n    }}\n"
    );
    let _ = writeln!(
        out,
        "    /// Returns `true` when the existing session may be resumed instead of re-identifying.\n    #[must_use]\n    pub const fn can_resume(self) -> bool {{\n        match self {{"
    );
    let resume_true: Vec<String> = gw
        .close_codes
        .iter()
        .filter(|cc| cc.resume)
        .map(|cc| format!("Self::{}", cc.name))
        .collect();
    let resume_false: Vec<String> = gw
        .close_codes
        .iter()
        .filter(|cc| !cc.resume)
        .map(|cc| format!("Self::{}", cc.name))
        .collect();
    if !resume_true.is_empty() {
        let _ = writeln!(out, "            {} => true,", resume_true.join(" | "));
    }
    if !resume_false.is_empty() {
        let _ = writeln!(out, "            {} => false,", resume_false.join(" | "));
    }
    let _ = writeln!(
        out,
        "            Self::Unknown(code) => code < 4000,\n        }}\n    }}\n}}\n"
    );

    // GatewayDispatchKind (all 79 events)
    let _ = writeln!(
        out,
        "/// All {} Discord Gateway v{} dispatch event kinds.\n#[non_exhaustive]\n#[derive(Clone, Debug, PartialEq, Eq, Hash)]\npub enum GatewayDispatchKind {{",
        gw.dispatch_events.len(),
        gw.gateway_version
    );
    for ev in &gw.dispatch_events {
        let _ = writeln!(out, "    /// `{}`.\n    {},", ev.wire, ev.name);
    }
    let _ = writeln!(
        out,
        "    /// Forward-compatible unknown dispatch event.\n    Unknown(String),\n}}\n"
    );
    let _ = writeln!(
        out,
        "impl GatewayDispatchKind {{\n    /// Parse from Discord `t` event string.\n    #[must_use]\n    pub fn from_wire_name(name: &str) -> Self {{\n        match name {{"
    );
    for ev in &gw.dispatch_events {
        let _ = writeln!(out, "            {:?} => Self::{},", ev.wire, ev.name);
    }
    let _ = writeln!(
        out,
        "            other => Self::Unknown(other.to_string()),\n        }}\n    }}\n"
    );
    let _ = writeln!(
        out,
        "    /// Return the Discord `t` wire name.\n    #[must_use]\n    pub fn as_str(&self) -> &str {{\n        match self {{"
    );
    for ev in &gw.dispatch_events {
        let _ = writeln!(out, "            Self::{} => {:?},", ev.name, ev.wire);
    }
    let _ = writeln!(
        out,
        "            Self::Unknown(s) => s.as_str(),\n        }}\n    }}\n}}\n"
    );

    // VoiceOpcode
    let _ = writeln!(
        out,
        "/// Discord Voice Gateway v{} opcodes (including DAVE E2EE MLS transitions `21..=31`).\n#[non_exhaustive]\n#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]\npub enum VoiceOpcode {{",
        gw.voice_gateway_version
    );
    for op in &gw.voice_opcodes {
        let _ = writeln!(
            out,
            "    /// Voice opcode `{}` ({}).\n    {},",
            op.code, op.direction, op.name
        );
    }
    let _ = writeln!(out, "    /// Unknown voice opcode.\n    Unknown(u8),\n}}\n");
    let _ = writeln!(
        out,
        "impl VoiceOpcode {{\n    /// Convert from numeric voice opcode.\n    #[must_use]\n    pub const fn from_u8(code: u8) -> Self {{\n        match code {{"
    );
    for op in &gw.voice_opcodes {
        let _ = writeln!(out, "            {} => Self::{},", op.code, op.name);
    }
    let _ = writeln!(
        out,
        "            other => Self::Unknown(other),\n        }}\n    }}\n"
    );
    let _ = writeln!(
        out,
        "    /// Convert to numeric voice opcode.\n    #[must_use]\n    pub const fn as_u8(self) -> u8 {{\n        match self {{"
    );
    for op in &gw.voice_opcodes {
        let _ = writeln!(out, "            Self::{} => {},", op.name, op.code);
    }
    let _ = writeln!(
        out,
        "            Self::Unknown(c) => c,\n        }}\n    }}\n}}\n"
    );

    // VoiceCloseCode
    let _ = writeln!(
        out,
        "/// Discord Voice Gateway v{} close codes (including `4017` `DaveRequired`).\n#[non_exhaustive]\n#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]\npub enum VoiceCloseCode {{",
        gw.voice_gateway_version
    );
    for cc in &gw.voice_close_codes {
        let _ = writeln!(
            out,
            "    /// Voice close code `{}` (reconnect={}).\n    {},",
            cc.code, cc.reconnect, cc.name
        );
    }
    let _ = writeln!(
        out,
        "    /// Unknown voice close code.\n    Unknown(u16),\n}}\n"
    );
    let _ = writeln!(
        out,
        "impl VoiceCloseCode {{\n    /// Parse numeric voice close code.\n    #[must_use]\n    pub const fn from_u16(code: u16) -> Self {{\n        match code {{"
    );
    for cc in &gw.voice_close_codes {
        let _ = writeln!(out, "            {} => Self::{},", cc.code, cc.name);
    }
    let _ = writeln!(
        out,
        "            other => Self::Unknown(other),\n        }}\n    }}\n"
    );
    let _ = writeln!(
        out,
        "    /// Returns `true` when the voice connection should attempt reconnection.\n    #[must_use]\n    pub const fn should_reconnect(self) -> bool {{\n        match self {{"
    );
    let v_reconnect_true: Vec<String> = gw
        .voice_close_codes
        .iter()
        .filter(|cc| cc.reconnect)
        .map(|cc| format!("Self::{}", cc.name))
        .collect();
    let v_reconnect_false: Vec<String> = gw
        .voice_close_codes
        .iter()
        .filter(|cc| !cc.reconnect)
        .map(|cc| format!("Self::{}", cc.name))
        .collect();
    if !v_reconnect_true.is_empty() {
        let _ = writeln!(out, "            {} => true,", v_reconnect_true.join(" | "));
    }
    if !v_reconnect_false.is_empty() {
        let _ = writeln!(
            out,
            "            {} => false,",
            v_reconnect_false.join(" | ")
        );
    }
    let _ = writeln!(
        out,
        "            Self::Unknown(code) => code < 4000,\n        }}\n    }}\n}}\n"
    );

    // ApplicationWebhookEventKind
    let _ = writeln!(
        out,
        "/// Application Webhook Event types delivered over HTTP with Ed25519 signatures.\n#[non_exhaustive]\n#[derive(Clone, Debug, PartialEq, Eq, Hash)]\npub enum ApplicationWebhookEventKind {{"
    );
    for ev in &gw.webhook_event_types {
        let _ = writeln!(out, "    /// `{}`.\n    {},", ev.wire, ev.name);
    }
    let _ = writeln!(
        out,
        "    /// Forward-compatible unknown webhook event.\n    Unknown(String),\n}}\n"
    );
    let _ = writeln!(
        out,
        "impl ApplicationWebhookEventKind {{\n    /// Parse from wire event type string.\n    #[must_use]\n    pub fn from_wire_name(name: &str) -> Self {{\n        match name {{"
    );
    for ev in &gw.webhook_event_types {
        let _ = writeln!(out, "            {:?} => Self::{},", ev.wire, ev.name);
    }
    let _ = writeln!(
        out,
        "            other => Self::Unknown(other.to_string()),\n        }}\n    }}\n"
    );
    let _ = writeln!(
        out,
        "    /// Wire event string.\n    #[must_use]\n    pub fn as_str(&self) -> &str {{\n        match self {{"
    );
    for ev in &gw.webhook_event_types {
        let _ = writeln!(out, "            Self::{} => {:?},", ev.name, ev.wire);
    }
    let _ = writeln!(
        out,
        "            Self::Unknown(s) => s.as_str(),\n        }}\n    }}\n}}\n"
    );

    out
}

#[expect(
    clippy::too_many_lines,
    reason = "emits all 250 typed Request structs, builders, and prepare implementations"
)]
fn render_client_generated(openapi: &Value, ops: &[OperationSpec]) -> String {
    let api_ver = openapi["info"]["version"].as_str().unwrap_or("10");
    let mut out = String::with_capacity(256 * 1024);
    let _ = writeln!(
        out,
        "//! Typed Discord REST API v{api_ver} requests generated from `codegen/discord/openapi.json`.\n\
         //!\n\
         //! Do not edit by hand — run `cargo relega discord-codegen` to regenerate.\n\
         #![allow(\n\
             clippy::doc_markdown,\n\
             clippy::too_many_arguments,\n\
             clippy::too_many_lines,\n\
             clippy::return_self_not_must_use,\n\
             clippy::struct_excessive_bools,\n\
             clippy::derive_partial_eq_without_eq,\n\
             missing_docs,\n\
         )]\n\
         \n\
         /// Discord API version used to generate these typed request structs.\n\
         pub const DISCORD_API_VERSION: &str = {api_ver:?};\n\
         /// Total generated request operations.\n\
         pub const OPERATION_COUNT: usize = {};\n\
         \n\
         /// All 250 typed Discord REST API v{api_ver} operations.\n\
         pub mod requests {{\n\
             use alloc::borrow::Cow;\n\
             use alloc::collections::BTreeMap;\n\
             use alloc::format;\n\
             use alloc::string::{{String, ToString as _}};\n\
             use alloc::vec::Vec;\n\
             \n\
             use relega_discord_types::{{AuthMode, HttpMethod, MajorParamKind, Snowflake, models}};\n\
             use serde::{{Deserialize, Serialize}};\n\
             use serde_json::{{Error as JsonError, Value, to_value, to_vec}};\n\
             \n\
             use crate::{{DiscordFile, JsonOutput, MajorParam, OptionalJsonOutput, PreparedRequest, RawBytes, RawText, Request, RequestBody, ResponseKind, encode_path_segment}};\n",
        ops.len()
    );

    for op in ops {
        // Emit inline body struct if needed
        if let Some(BodySpec {
            kind:
                BodyKind::InlineStruct {
                    struct_name,
                    fields,
                },
            ..
        }) = &op.body
        {
            let _ = writeln!(
                out,
                "    /// Request body for [`{}`].\n    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]\n    pub struct {struct_name} {{",
                op.struct_name
            );
            for f in fields {
                if f.rust_name.trim_start_matches("r#") != f.wire_name {
                    let _ = writeln!(out, "        #[serde(rename = {:?})]", f.wire_name);
                }
                if f.use_patch {
                    let _ = writeln!(
                        out,
                        "        #[serde(default, skip_serializing_if = \"Patch::is_unchanged\")]\n        pub {}: Patch<{}>,",
                        f.rust_name, f.rust_type
                    );
                } else if f.optional {
                    let _ = writeln!(
                        out,
                        "        #[serde(default, skip_serializing_if = \"Option::is_none\")]\n        pub {}: Option<{}>,",
                        f.rust_name, f.rust_type
                    );
                } else {
                    let _ = writeln!(out, "        pub {}: {},", f.rust_name, f.rust_type);
                }
            }
            let _ = writeln!(out, "    }}\n");
        }

        // Request struct
        let _ = writeln!(
            out,
            "    /// `{}` `{}` — {}\n    #[derive(Clone, Debug, PartialEq)]\n    pub struct {} {{",
            op.http_method.to_ascii_uppercase(),
            op.path_template,
            op.summary,
            op.struct_name
        );
        for p in &op.path_params {
            let _ = writeln!(out, "        pub {}: {},", p.rust_name, p.rust_type);
        }
        for q in &op.query_params {
            if q.required {
                let _ = writeln!(out, "        pub {}: {},", q.rust_name, q.rust_type);
            } else {
                let _ = writeln!(out, "        pub {}: Option<{}>,", q.rust_name, q.rust_type);
            }
        }
        if let Some(body) = &op.body {
            let bty = body_rust_type(&body.kind);
            if body.required {
                let _ = writeln!(out, "        pub body: {bty},");
            } else {
                let _ = writeln!(out, "        pub body: Option<{bty}>,");
            }
        }
        if op.supports_multipart {
            let _ = writeln!(out, "        pub files: Vec<DiscordFile>,");
        }
        if op.http_method != "Get" {
            let _ = writeln!(out, "        pub audit_log_reason: Option<String>,");
        }
        let _ = writeln!(out, "    }}\n");

        // Constructor + builders
        let _ = writeln!(out, "    impl {} {{", op.struct_name);
        let mut ctor_args = Vec::new();
        let mut init_fields = Vec::new();
        for p in &op.path_params {
            if p.rust_type == "String" {
                ctor_args.push(format!("{}: impl Into<String>", p.rust_name));
                init_fields.push(format!("{}: {}.into()", p.rust_name, p.rust_name));
            } else if p.rust_type == "Snowflake" {
                ctor_args.push(format!("{}: impl Into<Snowflake>", p.rust_name));
                init_fields.push(format!("{}: {}.into()", p.rust_name, p.rust_name));
            } else {
                ctor_args.push(format!("{}: {}", p.rust_name, p.rust_type));
                init_fields.push(p.rust_name.clone());
            }
        }
        for q in &op.query_params {
            if q.required {
                if q.rust_type == "String" {
                    ctor_args.push(format!("{}: impl Into<String>", q.rust_name));
                    init_fields.push(format!("{}: {}.into()", q.rust_name, q.rust_name));
                } else if q.rust_type == "Snowflake" {
                    ctor_args.push(format!("{}: impl Into<Snowflake>", q.rust_name));
                    init_fields.push(format!("{}: {}.into()", q.rust_name, q.rust_name));
                } else {
                    ctor_args.push(format!("{}: {}", q.rust_name, q.rust_type));
                    init_fields.push(q.rust_name.clone());
                }
            } else {
                init_fields.push(format!("{}: None", q.rust_name));
            }
        }
        if let Some(body) = &op.body {
            let bty = body_rust_type(&body.kind);
            if body.required {
                ctor_args.push(format!("body: {bty}"));
                init_fields.push("body".to_owned());
            } else {
                init_fields.push("body: None".to_owned());
            }
        }
        if op.supports_multipart {
            init_fields.push("files: Vec::new()".to_owned());
        }
        if op.http_method != "Get" {
            init_fields.push("audit_log_reason: None".to_owned());
        }

        let _ = writeln!(
            out,
            "        /// Construct a new `{}` request.\n        #[must_use]\n        pub fn new({}) -> Self {{\n            Self {{ {} }}\n        }}",
            op.struct_name,
            ctor_args.join(", "),
            init_fields.join(", ")
        );

        let mut used_methods: BTreeSet<String> = BTreeSet::from(["new".to_owned()]);
        for q in &op.query_params {
            if q.required {
                continue;
            }
            let mname = unique_method_name(&q.rust_name, &mut used_methods);
            if q.rust_type == "String" {
                let _ = writeln!(
                    out,
                    "        pub fn {mname}(mut self, value: impl Into<String>) -> Self {{ self.{} = Some(value.into()); self }}",
                    q.rust_name
                );
            } else if q.rust_type == "Snowflake" {
                let _ = writeln!(
                    out,
                    "        pub fn {mname}(mut self, value: impl Into<Snowflake>) -> Self {{ self.{} = Some(value.into()); self }}",
                    q.rust_name
                );
            } else {
                let _ = writeln!(
                    out,
                    "        pub fn {mname}(mut self, value: {}) -> Self {{ self.{} = Some(value); self }}",
                    q.rust_type, q.rust_name
                );
            }
        }
        if let Some(body) = &op.body
            && !body.required
        {
            let mname = unique_method_name("body", &mut used_methods);
            let bty = body_rust_type(&body.kind);
            let _ = writeln!(
                out,
                "        pub fn {mname}(mut self, body: {bty}) -> Self {{ self.body = Some(body); self }}"
            );
        }
        if op.supports_multipart {
            let add_file = unique_method_name("file", &mut used_methods);
            let set_files = unique_method_name("files", &mut used_methods);
            let _ = writeln!(
                out,
                "        pub fn {add_file}(mut self, file: DiscordFile) -> Self {{ self.files.push(file); self }}"
            );
            let _ = writeln!(
                out,
                "        pub fn {set_files}(mut self, files: Vec<DiscordFile>) -> Self {{ self.files = files; self }}"
            );
        }
        if op.http_method != "Get" {
            let reason_m = unique_method_name("audit_log_reason", &mut used_methods);
            let _ = writeln!(
                out,
                "        pub fn {reason_m}(mut self, reason: impl Into<String>) -> Self {{ self.audit_log_reason = Some(reason.into()); self }}"
            );
        }
        let _ = writeln!(out, "    }}\n");
        if ctor_args.is_empty() {
            let _ = writeln!(
                out,
                "    impl Default for {} {{\n        fn default() -> Self {{\n            Self::new()\n        }}\n    }}\n",
                op.struct_name
            );
        }

        // impl Request
        let (resp_kind, output_ty) = match &op.response {
            ResponseSpec::Empty => ("ResponseKind::Empty", "()".to_owned()),
            ResponseSpec::Bytes => ("ResponseKind::Bytes", "RawBytes".to_owned()),
            ResponseSpec::Text => ("ResponseKind::Text", "RawText".to_owned()),
            ResponseSpec::Json(ty) => ("ResponseKind::Json", format!("JsonOutput<{ty}>")),
            ResponseSpec::OptionalJson(ty) => {
                ("ResponseKind::Json", format!("OptionalJsonOutput<{ty}>"))
            }
        };

        let _ = writeln!(
            out,
            "    impl Request for {} {{\n\
                 const OPERATION_ID: &'static str = {:?};\n\
                 const HTTP_METHOD: HttpMethod = HttpMethod::{};\n\
                 const ROUTE_TEMPLATE: &'static str = {:?};\n\
                 const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::{};\n\
                 const AUTH: AuthMode = AuthMode::{};\n\
                 const IS_IDEMPOTENT: bool = {};\n\
                 const RESPONSE_KIND: ResponseKind = {resp_kind};\n\
                 type Output = {output_ty};\n\
                 \n\
                 fn prepare(self) -> Result<PreparedRequest, JsonError> {{",
            op.struct_name,
            op.operation_id,
            op.http_method,
            op.path_template,
            op.major_param,
            op.auth,
            op.is_idempotent
        );

        // Build concrete path
        let path_expr = render_path_builder(&op.path_template, &op.path_params);
        let _ = writeln!(out, "            let path = {path_expr};");

        // Build query params
        if op.query_params.is_empty() {
            let _ = writeln!(out, "            let query = Vec::new();");
        } else {
            let _ = writeln!(out, "            let mut query = Vec::new();");
            for q in &op.query_params {
                if q.required {
                    if q.is_array {
                        let _ = writeln!(
                            out,
                            "            for item in &self.{} {{ query.push((Cow::Borrowed({:?}), format_query_value(item))); }}",
                            q.rust_name, q.wire_name
                        );
                    } else {
                        let _ = writeln!(
                            out,
                            "            query.push((Cow::Borrowed({:?}), format_query_value(&self.{})));",
                            q.wire_name, q.rust_name
                        );
                    }
                } else if q.is_array {
                    let _ = writeln!(
                        out,
                        "            if let Some(ref items) = self.{} {{ for item in items {{ query.push((Cow::Borrowed({:?}), format_query_value(item))); }} }}",
                        q.rust_name, q.wire_name
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "            if let Some(ref value) = self.{} {{ query.push((Cow::Borrowed({:?}), format_query_value(value))); }}",
                        q.rust_name, q.wire_name
                    );
                }
            }
        }

        // MajorParam
        let major_expr = render_major_param_expr(op);
        let _ = writeln!(out, "            let major_param = {major_expr};");

        // Body encoding
        let body_stmt = render_body_stmt(op);
        let _ = writeln!(out, "{body_stmt}");

        let audit_expr = if op.http_method == "Get" {
            "None"
        } else {
            "self.audit_log_reason"
        };
        let _ = writeln!(
            out,
            "            Ok(PreparedRequest {{\n\
                 operation_id: Self::OPERATION_ID,\n\
                 method: Self::HTTP_METHOD,\n\
                 route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),\n\
                 path,\n\
                 query,\n\
                 major_param,\n\
                 auth: Self::AUTH,\n\
                 is_idempotent: Self::IS_IDEMPOTENT,\n\
                 audit_log_reason: {audit_expr},\n\
                 body,\n\
             }})\n        }}\n    }}\n"
        );
    }

    // Helper for formatting query parameters via serde_json without panics
    let needs_form_helper = ops.iter().any(|op| {
        op.body.is_some() && op.supports_form && !op.supports_json && !op.supports_multipart
    });
    let form_helper = if needs_form_helper {
        "\n\
         fn json_object_to_form(value: &Value) -> Vec<(Cow<'static, str>, String)> {\n\
             let mut out = Vec::new();\n\
             if let Value::Object(map) = value {\n\
                 for (k, v) in map {\n\
                     if v.is_null() { continue; }\n\
                     let rendered = match v {\n\
                         Value::String(s) => s.clone(),\n\
                         other => other.to_string(),\n\
                     };\n\
                     out.push((Cow::Owned(k.clone()), rendered));\n\
                 }\n\
             }\n\
             out\n\
         }\n"
    } else {
        ""
    };
    let _ = writeln!(
        out,
        "    fn format_query_value<T: Serialize>(value: &T) -> String {{\n\
             match to_value(value) {{\n\
                 Ok(Value::String(s)) => s,\n\
                 Ok(Value::Bool(b)) => if b {{ String::from(\"true\") }} else {{ String::from(\"false\") }},\n\
                 Ok(Value::Number(n)) => n.to_string(),\n\
                 Ok(other) => other.to_string(),\n\
                 Err(_) => String::new(),\n\
             }}\n\
         }}\n\
         {form_helper}\
         }}"
    );

    // Contract verification constant
    let _ = writeln!(
        out,
        "\nuse crate::Request as _;\n\
         \n\
         /// All 250 generated operation IDs in sorted order.\n\
         pub const GENERATED_OPERATION_IDS: &[&str] = &["
    );
    for op in ops {
        let _ = writeln!(out, "    requests::{}::OPERATION_ID,", op.struct_name);
    }
    let _ = writeln!(out, "];");

    out
}

fn body_rust_type(kind: &BodyKind) -> String {
    match kind {
        BodyKind::NamedModel(m) | BodyKind::Union(m) => m.clone(),
        BodyKind::InlineStruct { struct_name, .. } => struct_name.clone(),
        BodyKind::ArrayOf(elem) => format!("Vec<{elem}>"),
        BodyKind::FreeMap => "BTreeMap<String, Value>".to_owned(),
    }
}

fn render_path_builder(template: &str, path_params: &[ParamSpec]) -> String {
    if path_params.is_empty() {
        return format!("String::from({template:?})");
    }
    let param_map: BTreeMap<&str, &ParamSpec> = path_params
        .iter()
        .map(|p| (p.wire_name.as_str(), p))
        .collect();
    let mut fmt_str = String::new();
    let mut args = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        fmt_str.push_str(&rest[..open]);
        if let Some(close) = rest[open..].find('}') {
            let key = &rest[open + 1..open + close];
            fmt_str.push_str("{}");
            if let Some(par) = param_map.get(key) {
                if par.rust_type == "Snowflake" || par.rust_type == "i64" {
                    args.push(format!("self.{}", par.rust_name));
                } else {
                    args.push(format!("encode_path_segment(&self.{})", par.rust_name));
                }
            } else {
                args.push(format!("{key:?}"));
            }
            rest = &rest[open + close + 1..];
        } else {
            break;
        }
    }
    fmt_str.push_str(rest);
    format!("format!({fmt_str:?}, {})", args.join(", "))
}

fn render_major_param_expr(op: &OperationSpec) -> String {
    match op.major_param {
        "ChannelId" => {
            if let Some(p) = op.path_params.iter().find(|p| p.wire_name == "channel_id") {
                format!("MajorParam::Channel(self.{})", p.rust_name)
            } else {
                "MajorParam::None".to_owned()
            }
        }
        "GuildId" => {
            if let Some(p) = op.path_params.iter().find(|p| p.wire_name == "guild_id") {
                format!("MajorParam::Guild(self.{})", p.rust_name)
            } else {
                "MajorParam::None".to_owned()
            }
        }
        "WebhookId" => {
            if let Some(id_p) = op.path_params.iter().find(|p| p.wire_name == "webhook_id") {
                let tok = op
                    .path_params
                    .iter()
                    .find(|p| p.wire_name == "webhook_token")
                    .map_or_else(
                        || "None".to_owned(),
                        |tp| format!("Some(self.{}.clone())", tp.rust_name),
                    );
                format!(
                    "MajorParam::Webhook {{ id: self.{}, token: {tok} }}",
                    id_p.rust_name
                )
            } else {
                "MajorParam::None".to_owned()
            }
        }
        "InteractionToken" => {
            if let Some(p) = op
                .path_params
                .iter()
                .find(|p| p.wire_name == "interaction_token")
            {
                format!("MajorParam::Interaction(self.{}.clone())", p.rust_name)
            } else {
                "MajorParam::None".to_owned()
            }
        }
        _ => "MajorParam::None".to_owned(),
    }
}

fn render_body_stmt(op: &OperationSpec) -> String {
    let Some(body) = &op.body else {
        if op.supports_multipart {
            return "            let body = if self.files.is_empty() { RequestBody::Empty } else { RequestBody::Multipart { payload_json: None, files: self.files } };".to_owned();
        }
        return "            let body = RequestBody::Empty;".to_owned();
    };
    let form_only = op.supports_form && !op.supports_json && !op.supports_multipart;
    if form_only {
        if body.required {
            return "            let val = to_value(&self.body)?;\n            let body = RequestBody::Form(json_object_to_form(&val));".to_owned();
        }
        return "            let body = match &self.body {\n                Some(b) => RequestBody::Form(json_object_to_form(&to_value(b)?)),\n                None => RequestBody::Empty,\n            };".to_owned();
    }
    if op.supports_multipart {
        if body.required {
            return "            let payload = to_vec(&self.body)?;\n            let body = if self.files.is_empty() {\n                RequestBody::Json(payload)\n            } else {\n                RequestBody::Multipart { payload_json: Some(payload), files: self.files }\n            };".to_owned();
        }
        return "            let payload = match &self.body {\n                Some(b) => Some(to_vec(b)?),\n                None => None,\n            };\n            let body = if !self.files.is_empty() {\n                RequestBody::Multipart { payload_json: payload, files: self.files }\n            } else if let Some(bytes) = payload {\n                RequestBody::Json(bytes)\n            } else {\n                RequestBody::Empty\n            };".to_owned();
    }
    if body.required {
        "            let body = RequestBody::Json(to_vec(&self.body)?);".to_owned()
    } else {
        "            let body = match &self.body {\n                Some(b) => RequestBody::Json(to_vec(b)?),\n                None => RequestBody::Empty,\n            };".to_owned()
    }
}

fn parse_int_enum(name: &str, schema: &Value, one_of: &[Value]) -> Result<IntEnumDef> {
    let mut variants = Vec::new();
    let mut used = BTreeSet::new();
    let mut seen_vals = BTreeSet::new();
    for item in one_of {
        let val = item["const"]
            .as_i64()
            .ok_or_else(|| miette!("non-integer const in enum {name}"))?;
        if !seen_vals.insert(val) {
            continue;
        }
        let raw_title = item.get("title").and_then(Value::as_str).unwrap_or("Value");
        let vname = unique_variant_name(&enum_variant_pascal(raw_title, val), &mut used);
        let vdoc = sanitize_doc(
            item.get("description")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        variants.push((vname, val, vdoc));
    }
    Ok(IntEnumDef {
        name: name.to_owned(),
        description: sanitize_doc(
            schema
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("Discord integer enumeration."),
        ),
        variants,
    })
}

fn parse_str_enum(name: &str, schema: &Value, one_of: &[Value]) -> Result<StrEnumDef> {
    let mut variants = Vec::new();
    let mut used = BTreeSet::new();
    let mut seen_vals = BTreeSet::new();
    for (idx, item) in one_of.iter().enumerate() {
        let val = item["const"]
            .as_str()
            .ok_or_else(|| miette!("non-string const in enum {name}"))?
            .to_owned();
        if !seen_vals.insert(val.clone()) {
            continue;
        }
        let raw_title = item.get("title").and_then(Value::as_str).unwrap_or(&val);
        let base = enum_variant_pascal(raw_title, i64::try_from(idx).unwrap_or(0));
        let vname = unique_variant_name(&base, &mut used);
        let vdoc = sanitize_doc(
            item.get("description")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        variants.push((vname, val, vdoc));
    }
    Ok(StrEnumDef {
        name: name.to_owned(),
        description: sanitize_doc(
            schema
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("Discord string enumeration."),
        ),
        variants,
    })
}

fn ref_target(r: &str) -> Result<&str> {
    r.rsplit('/')
        .next()
        .ok_or_else(|| miette!("invalid $ref `{r}`"))
}

fn extract_primary_type(schema: &Value) -> (Option<&str>, bool) {
    match schema.get("type") {
        Some(Value::String(s)) => (Some(s.as_str()), s == "null"),
        Some(Value::Array(arr)) => {
            let mut nullable = false;
            let mut primary = None;
            for item in arr {
                if let Some(s) = item.as_str() {
                    if s == "null" {
                        nullable = true;
                    } else if primary.is_none() {
                        primary = Some(s);
                    }
                }
            }
            (primary, nullable)
        }
        _ => (None, false),
    }
}

fn qualify_model_type(ty: &str) -> String {
    if let Some(inner) = ty.strip_prefix("Vec<").and_then(|s| s.strip_suffix('>')) {
        return format!("Vec<{}>", qualify_model_type(inner));
    }
    if let Some(inner) = ty.strip_prefix("Option<").and_then(|s| s.strip_suffix('>')) {
        return format!("Option<{}>", qualify_model_type(inner));
    }
    if let Some(inner) = ty
        .strip_prefix("BTreeMap<String, ")
        .and_then(|s| s.strip_suffix('>'))
    {
        return format!("BTreeMap<String, {}>", qualify_model_type(inner));
    }
    if matches!(
        ty,
        "String" | "i64" | "u32" | "f64" | "bool" | "Snowflake" | "Value"
    ) {
        ty.to_owned()
    } else {
        format!("models::{ty}")
    }
}

fn classify_auth(op: &Value) -> &'static str {
    let Some(sec) = op.get("security").and_then(Value::as_array) else {
        return "None";
    };
    let mut bot = false;
    let mut oauth = false;
    for entry in sec {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        if obj.contains_key("BotToken") {
            bot = true;
        }
        if obj.contains_key("OAuth2") {
            oauth = true;
        }
    }
    if bot && oauth {
        "BotOrOAuth2"
    } else if bot {
        "Bot"
    } else if oauth {
        "OAuth2"
    } else {
        "None"
    }
}

fn classify_major_param(path: &str) -> &'static str {
    if path.contains("{interaction_token}") {
        "InteractionToken"
    } else if path.contains("{webhook_id}") {
        "WebhookId"
    } else if path.contains("{channel_id}") {
        "ChannelId"
    } else if path.contains("{guild_id}") {
        "GuildId"
    } else {
        "None"
    }
}

fn classify_idempotency(http_method: &str, operation_id: &str) -> bool {
    if matches!(http_method, "Get" | "Put" | "Delete") {
        return true;
    }
    // POST / PATCH are fail-closed non-idempotent except explicit safe operations.
    matches!(operation_id, "trigger_typing_indicator")
}

fn choose_union_name(
    owner: &str,
    field_name: &str,
    _key: &[String],
    existing_unions: &BTreeMap<String, UnionDef>,
    existing_structs: &BTreeMap<String, StructDef>,
) -> String {
    let base = format!("{}{}Union", owner, snake_to_pascal(field_name));
    if !existing_unions.contains_key(&base) && !existing_structs.contains_key(&base) {
        return base;
    }
    for idx in 2_usize.. {
        let cand = format!("{base}{idx}");
        if !existing_unions.contains_key(&cand) && !existing_structs.contains_key(&cand) {
            return cand;
        }
    }
    base
}

fn variant_name_from_type(ty: &str) -> String {
    let stripped = ty
        .trim_end_matches("ForMessageRequest")
        .trim_end_matches("ForModalRequest")
        .trim_end_matches("ComponentResponse")
        .trim_end_matches("Component")
        .trim_end_matches("Response")
        .trim_end_matches("Request");
    if stripped.is_empty() {
        ty.to_owned()
    } else {
        stripped.to_owned()
    }
}

fn dedup_variant_names_int(items: Vec<(String, String, i64)>) -> Vec<(String, String, i64)> {
    let mut used = BTreeSet::new();
    items
        .into_iter()
        .map(|(v, ty, tag)| (unique_variant_name(&v, &mut used), ty, tag))
        .collect()
}

fn dedup_variant_names_str(items: Vec<(String, String, String)>) -> Vec<(String, String, String)> {
    let mut used = BTreeSet::new();
    items
        .into_iter()
        .map(|(v, ty, tag)| (unique_variant_name(&v, &mut used), ty, tag))
        .collect()
}

fn dedup_variant_names_plain(items: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut used = BTreeSet::new();
    items
        .into_iter()
        .map(|(v, ty)| (unique_variant_name(&v, &mut used), ty))
        .collect()
}

fn unique_variant_name(base: &str, used: &mut BTreeSet<String>) -> String {
    let clean = if base.is_empty() || base == "Unknown" {
        "Value".to_owned()
    } else {
        base.to_owned()
    };
    if used.insert(clean.clone()) {
        return clean;
    }
    for idx in 2_usize.. {
        let cand = format!("{clean}{idx}");
        if used.insert(cand.clone()) {
            return cand;
        }
    }
    clean
}

fn unique_method_name(base: &str, used: &mut BTreeSet<String>) -> String {
    let clean = base.trim_start_matches("r#");
    let candidate = if used.contains(clean) {
        format!("with_{clean}")
    } else {
        base.to_owned()
    };
    if used.insert(candidate.trim_start_matches("r#").to_owned()) {
        return candidate;
    }
    for idx in 2_usize.. {
        let cand = format!("with_{clean}_{idx}");
        if used.insert(cand.clone()) {
            return cand;
        }
    }
    candidate
}

fn enum_variant_pascal(raw: &str, fallback_num: i64) -> String {
    let mut out = String::new();
    let mut cap = true;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            if cap {
                out.push(ch.to_ascii_uppercase());
                cap = false;
            } else {
                out.push(ch.to_ascii_lowercase());
            }
        } else {
            cap = true;
        }
    }
    if out.is_empty() || out.as_bytes()[0].is_ascii_digit() {
        let prefix = if fallback_num < 0 { "Neg" } else { "V" };
        if out.is_empty() {
            format!("{prefix}{}", fallback_num.unsigned_abs())
        } else {
            format!("V{out}")
        }
    } else {
        out
    }
}

fn snake_to_pascal(raw: &str) -> String {
    let mut out = String::new();
    let mut cap = true;
    for ch in raw.chars() {
        if ch == '_' || ch == '-' || ch == '.' || ch == ' ' {
            cap = true;
        } else if cap {
            out.push(ch.to_ascii_uppercase());
            cap = false;
        } else {
            out.push(ch);
        }
    }
    out
}

fn sanitize_field_ident(raw: &str) -> String {
    let mut ident = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            ident.push(ch.to_ascii_lowercase());
        } else {
            ident.push('_');
        }
    }
    if ident.is_empty() || ident.as_bytes()[0].is_ascii_digit() {
        ident.insert(0, '_');
    }
    match ident.as_str() {
        "self" | "super" | "crate" | "Self" => format!("{ident}_"),
        "as" | "async" | "await" | "break" | "const" | "continue" | "dyn" | "else" | "enum"
        | "extern" | "false" | "fn" | "for" | "gen" | "if" | "impl" | "in" | "let" | "loop"
        | "match" | "mod" | "move" | "mut" | "pub" | "ref" | "return" | "static" | "struct"
        | "trait" | "true" | "type" | "unsafe" | "use" | "where" | "while" | "abstract"
        | "become" | "box" | "do" | "final" | "macro" | "override" | "priv" | "try" | "typeof"
        | "unsized" | "virtual" | "yield" => format!("r#{ident}"),
        _ => ident,
    }
}

fn sanitize_doc(raw: &str) -> String {
    let collapsed = raw
        .replace(['\r', '\n'], " ")
        .replace('[', "(")
        .replace(']', ")")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let mut out = String::new();
    for word in collapsed.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        if word.starts_with("http://") || word.starts_with("https://") {
            let _ = write!(out, "`{word}`");
        } else {
            out.push_str(word);
        }
    }
    out
}

fn format_rust(repo_root: &Path, source: &str) -> Result<String> {
    let mut child = Command::new("rustfmt")
        .args(["--edition", "2024"])
        .current_dir(repo_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .into_diagnostic()
        .wrap_err("failed to invoke rustfmt")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(source.as_bytes())
            .into_diagnostic()
            .wrap_err("failed to pipe generated Discord Rust code to rustfmt")?;
    }
    let output = child
        .wait_with_output()
        .into_diagnostic()
        .wrap_err("failed to wait for rustfmt")?;
    if !output.status.success() {
        bail!(
            "rustfmt exited with {}:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    String::from_utf8(output.stdout)
        .into_diagnostic()
        .wrap_err("rustfmt returned non-UTF-8 output")
}

fn first_diff_summary(actual: &str, expected: &str) -> String {
    for (idx, (a, e)) in actual.lines().zip(expected.lines()).enumerate() {
        if a != e {
            return format!("first difference at line {}", idx + 1);
        }
    }
    format!(
        "line count differs (disk {}, expected {})",
        actual.lines().count(),
        expected.lines().count()
    )
}
