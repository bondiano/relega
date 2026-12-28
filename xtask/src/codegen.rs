//! Telegram Bot API code generator.
//!
//! Reads the vendored `PaulSonOfLars` machine-readable specification (`codegen/telegram/api.json`) and
//! generates the data model, metadata and client bindings:
//!
//! - `types.rs` — every Bot API struct and union enum with `serde` support, doc comments,
//!   compile-time cycle breaking, and constant discriminator tags;
//! - `method_info.rs` — complete sorted method list and fail-closed idempotency table;
//! - `update_info.rs` — typed update dispatch and `allowed_updates` metadata;
//! - client `generated.rs` — request parameters, constructors and result types.

mod builders;
mod requests;
mod updates;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use miette::{IntoDiagnostic, Result, WrapErr, bail};
use serde::Deserialize;

const SPEC_REL_PATH: &str = "codegen/telegram/api.json";
const REQUESTS_REL_PATH: &str = "crates/telegram-client/src/generated.rs";
const TYPES_REL_PATH: &str = "crates/telegram-types/src/generated/types.rs";
const METHOD_INFO_REL_PATH: &str = "crates/telegram-types/src/generated/method_info.rs";
const UPDATE_INFO_REL_PATH: &str = "crates/telegram-types/src/generated/update_info.rs";

/// Spec types handled outside JSON struct generation.
const SKIP_TYPES: &[&str] = &["InputFile"];

/// Synthetic enum name for `InputRichMessageMedia.media`'s six-type inline union.
const INPUT_RICH_MESSAGE_MEDIA_ENUM: &str = "InputRichMessageMediaItem";

/// Method prefixes that only inspect or mutate an already-identified resource, so replaying
/// them after a transport error or 5xx is safe.
const IDEMPOTENT_PREFIXES: &[&str] = &[
    "answer", "approve", "ban", "close", "decline", "delete", "edit", "get", "hide", "leave",
    "logOut", "pin", "promote", "read", "remove", "reopen", "restrict", "revoke", "set", "stop",
    "unban", "unhide", "unpin", "verify",
];

/// Method prefixes that create a new resource (message, link, sticker, story, transaction),
/// so blind retries risk duplicates.
const NON_IDEMPOTENT_PREFIXES: &[&str] = &[
    "add", "convert", "copy", "create", "export", "forward", "gift", "post", "refund", "replace",
    "repost", "save", "send", "transfer", "upgrade", "upload",
];

/// Methods whose prefix would misclassify them as non-idempotent.
const IDEMPOTENT_OVERRIDES: &[&str] = &["sendChatAction"];

/// `answer*` queries that create a new message as a side effect.
const NON_IDEMPOTENT_OVERRIDES: &[&str] = &["answerGuestQuery", "answerWebAppQuery"];

/// `InlineQueryResult` pairs that share a `"type"` tag and are distinguished by `<key>_file_id`.
const INLINE_QUERY_CACHED_KEYS: &[(&str, &str)] = &[
    ("audio", "audio_file_id"),
    ("document", "document_file_id"),
    ("gif", "gif_file_id"),
    ("mpeg4_gif", "mpeg4_file_id"),
    ("photo", "photo_file_id"),
    ("video", "video_file_id"),
    ("voice", "voice_file_id"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Write,
    Check,
}

#[derive(Debug, Deserialize)]
struct RawSpec {
    version: String,
    methods: BTreeMap<String, RawMethod>,
    types: BTreeMap<String, RawType>,
}

#[derive(Debug, Deserialize)]
struct RawMethod {
    name: String,
    description: Vec<String>,
    returns: Vec<String>,
    #[serde(default)]
    fields: Vec<RawField>,
}

#[derive(Debug, Deserialize)]
struct RawType {
    name: String,
    #[serde(default)]
    description: Vec<String>,
    #[serde(default)]
    fields: Vec<RawField>,
    #[serde(default)]
    subtypes: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawField {
    name: String,
    types: Vec<String>,
    required: bool,
    #[serde(default)]
    description: String,
}

#[derive(Clone, Debug)]
struct TaggedVariantSpec {
    variant_name: String,
    type_name: String,
    tag_value: String,
}

#[derive(Clone, Debug)]
enum UnionSpec {
    Tagged {
        name: String,
        description: String,
        disc_field: &'static str,
        variants: Vec<TaggedVariantSpec>,
    },
    MaybeInaccessibleMessage {
        name: String,
        description: String,
    },
    RichText {
        name: String,
        description: String,
        object_variants: Vec<TaggedVariantSpec>,
    },
    InlineQueryResult {
        name: String,
        description: String,
        variants: Vec<TaggedVariantSpec>,
    },
    InputMessageContent {
        name: String,
        description: String,
        variants: Vec<(String, String)>,
    },
}

impl UnionSpec {
    fn name(&self) -> &str {
        match self {
            Self::Tagged { name, .. }
            | Self::MaybeInaccessibleMessage { name, .. }
            | Self::RichText { name, .. }
            | Self::InlineQueryResult { name, .. }
            | Self::InputMessageContent { name, .. } => name,
        }
    }

    fn subtype_type_names(&self) -> Vec<&str> {
        match self {
            Self::Tagged { variants, .. } | Self::InlineQueryResult { variants, .. } => {
                variants.iter().map(|v| v.type_name.as_str()).collect()
            }
            Self::MaybeInaccessibleMessage { .. } => vec!["Message", "InaccessibleMessage"],
            Self::RichText {
                object_variants, ..
            } => object_variants
                .iter()
                .map(|v| v.type_name.as_str())
                .collect(),
            Self::InputMessageContent { variants, .. } => {
                variants.iter().map(|(_, ty)| ty.as_str()).collect()
            }
        }
    }
}

pub(super) fn run(repo_root: &Path, mode: Mode) -> Result<()> {
    let spec_path = repo_root.join(SPEC_REL_PATH);
    let bytes = fs::read(&spec_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", spec_path.display()))?;
    let spec: RawSpec = serde_json::from_slice(&bytes)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to parse {}", spec_path.display()))?;

    let generated = generate_all(&spec)?;
    let mut formatted = Vec::with_capacity(generated.len());
    for (rel_path, raw_source) in generated {
        let pretty = format_rust(repo_root, &raw_source)
            .wrap_err_with(|| format!("failed to rustfmt generated {rel_path}"))?;
        formatted.push((rel_path, pretty));
    }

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
                "generated {} ({} types, {} methods) cleanly",
                spec.version,
                spec.types.len(),
                spec.methods.len()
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
                    "codegen OK ({}, {} files up to date)",
                    spec.version,
                    formatted.len()
                );
                Ok(())
            } else {
                bail!(
                    "generated Bot API code is out of date — run `cargo relega codegen`:\n  {}",
                    drifted.join("\n  ")
                );
            }
        }
    }
}

// A changed derive or doc comment belongs to the item below it. A completed
// impl above it must not be reported as the owner of the changed field.
fn generated_item(source: &str, index: usize) -> &str {
    let is_item = |line: &&str| {
        line.starts_with("pub struct ")
            || line.starts_with("pub enum ")
            || line.starts_with("impl ")
    };
    let mut lines = source.lines();
    let mut current = None;
    for line in lines.by_ref().take(index + 1) {
        if line == "}" {
            current = None;
        } else if is_item(&line) {
            current = Some(line);
        }
    }
    current.or_else(|| lines.find(is_item)).unwrap_or_default()
}

fn first_diff_summary(actual: &str, expected: &str) -> String {
    for (idx, (a, e)) in actual.lines().zip(expected.lines()).enumerate() {
        if a != e {
            let disk = generated_item(actual, idx);
            let fresh = generated_item(expected, idx);
            let context = match (disk, fresh) {
                ("", "") => String::new(),
                (a, b) if a == b => format!(" near {a:?}"),
                (a, b) => format!(" near {a:?} -> {b:?}"),
            };
            let found: String = a.trim().chars().take(100).collect();
            let wanted: String = e.trim().chars().take(100).collect();
            return format!(
                "first difference at line {}{context}, found {found:?}, expected {wanted:?}",
                idx + 1
            );
        }
    }
    let a_lines = actual.lines().count();
    let e_lines = expected.lines().count();
    format!("line count differs (disk: {a_lines}, generated: {e_lines})")
}

fn format_rust(repo_root: &Path, source: &str) -> Result<String> {
    let config_path = repo_root.join("rustfmt.toml");
    let mut child = Command::new("rustfmt")
        .arg("--edition")
        .arg("2024")
        .arg("--config-path")
        .arg(&config_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .into_diagnostic()
        .wrap_err("cannot spawn rustfmt")?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(source.as_bytes())
            .into_diagnostic()
            .wrap_err("failed to pipe generated source to rustfmt")?;
    }

    let output = child
        .wait_with_output()
        .into_diagnostic()
        .wrap_err("failed while waiting for rustfmt")?;
    if !output.status.success() {
        bail!(
            "rustfmt exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    String::from_utf8(output.stdout)
        .into_diagnostic()
        .wrap_err("rustfmt emitted non-UTF-8 output")
}

fn generate_all(spec: &RawSpec) -> Result<Vec<(&'static str, String)>> {
    let method_info = generate_method_info(spec)?;
    let update_info = generate_update_info(spec)?;
    let (types, has_float) = generate_types(spec)?;
    let requests = requests::generate(spec, &has_float)?;
    Ok(vec![
        (METHOD_INFO_REL_PATH, method_info),
        (UPDATE_INFO_REL_PATH, update_info),
        (TYPES_REL_PATH, types),
        (REQUESTS_REL_PATH, requests),
    ])
}

// --- Method idempotency table ------------------------------------------------

fn classify_method(name: &str) -> Option<bool> {
    if IDEMPOTENT_OVERRIDES.contains(&name) {
        return Some(true);
    }
    if NON_IDEMPOTENT_OVERRIDES.contains(&name) {
        return Some(false);
    }
    let is_idem = IDEMPOTENT_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix));
    let is_non_idem = NON_IDEMPOTENT_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix));
    match (is_idem, is_non_idem) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

fn generate_method_info(spec: &RawSpec) -> Result<String> {
    let mut classified = Vec::with_capacity(spec.methods.len());
    for name in spec.methods.keys() {
        let Some(idempotent) = classify_method(name) else {
            bail!(
                "method `{name}` matches neither or both idempotency prefix tables; \
                 classify it explicitly in xtask/src/codegen.rs"
            );
        };
        classified.push((name.as_str(), idempotent));
    }

    let mut out = String::with_capacity(16 * 1024);
    let _ = writeln!(
        out,
        "//! Per-method metadata generated from `{SPEC_REL_PATH}` ({}).",
        spec.version
    );
    let _ = writeln!(out, "//!");
    let _ = writeln!(
        out,
        "//! Do not edit by hand — run `cargo relega codegen` to regenerate."
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Telegram Bot API version this method table was generated from."
    );
    let _ = writeln!(out, "pub const BOT_API_VERSION: &str = {:?};", spec.version);
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Total number of Telegram Bot API methods covered by this table."
    );
    let _ = writeln!(out, "pub const METHOD_COUNT: usize = {};", classified.len());
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Every Telegram Bot API method in this spec version, sorted lexicographically."
    );
    let _ = writeln!(out, "pub const METHODS: &[&str] = &[");
    for &(name, _) in &classified {
        let _ = writeln!(out, "    {name:?},");
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Returns whether replaying `method` after a transport error or 5xx is safe,"
    );
    let _ = writeln!(
        out,
        "/// or `None` if `method` does not exist in this Bot API version."
    );
    let _ = writeln!(
        out,
        "#[expect(clippy::too_many_lines, reason = \"generated lookup table covering every Bot API method\")]"
    );
    let _ = writeln!(
        out,
        "pub fn lookup_idempotent(method: &str) -> Option<bool> {{"
    );
    let idempotent: Vec<&str> = classified
        .iter()
        .filter_map(|&(name, idem)| idem.then_some(name))
        .collect();
    let non_idempotent: Vec<&str> = classified
        .iter()
        .filter_map(|&(name, idem)| (!idem).then_some(name))
        .collect();
    let _ = writeln!(out, "    match method {{");
    for (idx, name) in idempotent.iter().enumerate() {
        let prefix = if idx == 0 { "        " } else { "        | " };
        let _ = writeln!(out, "{prefix}{name:?}");
    }
    let _ = writeln!(out, "        => Some(true),");
    for (idx, name) in non_idempotent.iter().enumerate() {
        let prefix = if idx == 0 { "        " } else { "        | " };
        let _ = writeln!(out, "{prefix}{name:?}");
    }
    let _ = writeln!(out, "        => Some(false),");
    let _ = writeln!(out, "        _ => None,");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Returns `true` if replaying `method` is safe; unknown methods return `false`."
    );
    let _ = writeln!(out, "pub fn is_idempotent(method: &str) -> bool {{");
    let _ = writeln!(out, "    lookup_idempotent(method).unwrap_or(false)");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Returns `true` if `method` is a known method in this Bot API version."
    );
    let _ = writeln!(out, "pub fn is_method(method: &str) -> bool {{");
    let _ = writeln!(out, "    lookup_idempotent(method).is_some()");
    let _ = writeln!(out, "}}");

    Ok(out)
}

// --- Update-kind table -------------------------------------------------------

#[expect(
    clippy::too_many_lines,
    reason = "emits UpdateKind enum, Display impl, and lookup helpers in one module"
)]
fn generate_update_info(spec: &RawSpec) -> Result<String> {
    let Some(update_type) = spec.types.get("Update") else {
        bail!("spec is missing the `Update` type");
    };
    let mut fields = Vec::new();
    for field in &update_type.fields {
        if field.required {
            continue;
        }
        let [carried] = field.types.as_slice() else {
            bail!("Update.{} must have exactly one payload type", field.name);
        };
        if !spec.types.contains_key(carried) {
            bail!("unknown payload type `{carried}` for Update.{}", field.name);
        }
        fields.push((field.name.as_str(), carried.as_str()));
    }
    if fields.is_empty() {
        bail!("spec `Update` type has no optional update-kind fields");
    }

    let mut out = String::with_capacity(8 * 1024);
    let _ = writeln!(
        out,
        "//! Update-kind metadata generated from `{SPEC_REL_PATH}` ({}).",
        spec.version
    );
    let _ = writeln!(out, "//!");
    let _ = writeln!(
        out,
        "//! Do not edit by hand — run `cargo relega codegen` to regenerate."
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "use core::fmt;");
    let _ = writeln!(out);
    let _ = writeln!(out, "use serde::{{Deserialize, Serialize}};");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Telegram Bot API version this update table was generated from."
    );
    let _ = writeln!(out, "pub const BOT_API_VERSION: &str = {:?};", spec.version);
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Number of update kinds accepted in Telegram's `allowed_updates`."
    );
    let _ = writeln!(
        out,
        "pub const UPDATE_KIND_COUNT: usize = {};",
        fields.len()
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Optional field names of `Update` in spec order (valid `allowed_updates` values)."
    );
    let _ = writeln!(out, "pub const UPDATE_FIELDS: &[&str] = &[");
    for &(field, _) in &fields {
        let _ = writeln!(out, "    {field:?},");
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Strongly typed representation of every Telegram `allowed_updates` kind."
    );
    let _ = writeln!(out, "#[non_exhaustive]");
    let _ = writeln!(
        out,
        "#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]"
    );
    let _ = writeln!(out, "#[serde(rename_all = \"snake_case\")]");
    let _ = writeln!(out, "pub enum UpdateKind {{");
    for &(field, carried) in &fields {
        let variant = snake_to_pascal(field);
        let _ = writeln!(out, "    /// Update carrying `{field}` (`{carried}`).");
        let _ = writeln!(out, "    {variant},");
    }
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl UpdateKind {{");
    let _ = writeln!(
        out,
        "    /// Returns the wire `allowed_updates` field name for this update kind."
    );
    let _ = writeln!(out, "    pub const fn as_str(self) -> &'static str {{");
    let _ = writeln!(out, "        match self {{");
    for &(field, _) in &fields {
        let variant = snake_to_pascal(field);
        let _ = writeln!(out, "            Self::{variant} => {field:?},");
    }
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "    /// Returns the Bot API payload type carried by this update kind."
    );
    let _ = writeln!(out, "    pub const fn spec_type(self) -> &'static str {{");
    let mut by_carried: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for &(field, carried) in &fields {
        by_carried
            .entry(carried)
            .or_default()
            .push(snake_to_pascal(field));
    }
    let _ = writeln!(out, "        match self {{");
    for (carried, variants) in by_carried {
        let patterns = variants
            .iter()
            .map(|v| format!("Self::{v}"))
            .collect::<Vec<_>>()
            .join(" | ");
        let _ = writeln!(out, "            {patterns} => {carried:?},");
    }
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "    /// Parses an `allowed_updates` field name into an [`UpdateKind`]."
    );
    let _ = writeln!(
        out,
        "    pub fn from_field_name(name: &str) -> Option<Self> {{"
    );
    let _ = writeln!(out, "        match name {{");
    for &(field, _) in &fields {
        let variant = snake_to_pascal(field);
        let _ = writeln!(out, "            {field:?} => Some(Self::{variant}),");
    }
    let _ = writeln!(out, "            _ => None,");
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl fmt::Display for UpdateKind {{");
    let _ = writeln!(
        out,
        "    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {{"
    );
    let _ = writeln!(out, "        f.write_str(self.as_str())");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Returns `true` if `name` is accepted by Telegram in `allowed_updates`."
    );
    let _ = writeln!(out, "pub fn is_update_field(name: &str) -> bool {{");
    let _ = writeln!(out, "    UpdateKind::from_field_name(name).is_some()");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Returns the Bot API payload type carried by `field` (e.g. `\"message\"` -> `Some(\"Message\")`)."
    );
    let _ = writeln!(
        out,
        "pub fn update_field_type(field: &str) -> Option<&'static str> {{"
    );
    let _ = writeln!(
        out,
        "    UpdateKind::from_field_name(field).map(UpdateKind::spec_type)"
    );
    let _ = writeln!(out, "}}");

    updates::emit_events(&mut out, &fields);
    Ok(out)
}

// --- Bot API model generation ------------------------------------------------

#[expect(
    clippy::too_many_lines,
    reason = "top-level codegen orchestration across structs, unions, cycles, and derives"
)]
fn generate_types(spec: &RawSpec) -> Result<(String, BTreeSet<String>)> {
    let skip: BTreeSet<&str> = SKIP_TYPES.iter().copied().collect();

    let mut raw_unions: Vec<&RawType> = Vec::new();
    let mut raw_structs: Vec<&RawType> = Vec::new();
    for raw in spec.types.values() {
        if skip.contains(raw.name.as_str()) {
            continue;
        }
        if raw.subtypes.is_empty() {
            raw_structs.push(raw);
        } else {
            raw_unions.push(raw);
        }
    }

    let mut unions = Vec::with_capacity(raw_unions.len() + 1);
    for raw in &raw_unions {
        unions.push(classify_union(raw, &spec.types)?);
    }
    if let Some(synth) = build_synthetic_rich_media_union(&spec.types)? {
        unions.push(synth);
    }
    unions.sort_by(|a, b| a.name().cmp(b.name()));

    // Collect constant discriminator metadata for every tagged subtype struct.
    let mut tagged_subtypes: BTreeMap<String, (&'static str, String)> = BTreeMap::new();
    for union in &unions {
        match union {
            UnionSpec::Tagged {
                disc_field,
                variants,
                ..
            } => {
                for v in variants {
                    record_tagged_subtype(
                        &mut tagged_subtypes,
                        &v.type_name,
                        disc_field,
                        &v.tag_value,
                    )?;
                }
            }
            UnionSpec::RichText {
                object_variants, ..
            } => {
                for v in object_variants {
                    record_tagged_subtype(
                        &mut tagged_subtypes,
                        &v.type_name,
                        "type",
                        &v.tag_value,
                    )?;
                }
            }
            UnionSpec::InlineQueryResult { variants, .. } => {
                for v in variants {
                    record_tagged_subtype(
                        &mut tagged_subtypes,
                        &v.type_name,
                        "type",
                        &v.tag_value,
                    )?;
                }
            }
            UnionSpec::MaybeInaccessibleMessage { .. } | UnionSpec::InputMessageContent { .. } => {}
        }
    }

    let struct_map: BTreeMap<&str, &RawType> =
        raw_structs.iter().map(|s| (s.name.as_str(), *s)).collect();
    let union_map: BTreeMap<&str, &UnionSpec> = unions.iter().map(|u| (u.name(), u)).collect();

    let has_float = compute_transitive_floats(&struct_map, &union_map, &tagged_subtypes);
    let weights = compute_type_weights(&struct_map, &union_map, &tagged_subtypes);
    let scc_id = compute_non_trivial_sccs(&struct_map, &union_map, &tagged_subtypes);
    let boxed_variants = compute_boxed_variants(&unions, &weights, &scc_id);
    let boxed_fields =
        compute_boxed_fields(&struct_map, &union_map, &tagged_subtypes, &weights, &scc_id);

    verify_no_unboxed_cycles(
        &struct_map,
        &union_map,
        &tagged_subtypes,
        &boxed_fields,
        &boxed_variants,
    )?;

    let mut out = String::with_capacity(512 * 1024);
    let _ = writeln!(
        out,
        "//! Telegram Bot API data types generated from `{SPEC_REL_PATH}` ({}).",
        spec.version
    );
    let _ = writeln!(out, "//!");
    let _ = writeln!(
        out,
        "//! Do not edit by hand — run `cargo relega codegen` to regenerate."
    );
    let _ = writeln!(out, "#![allow(clippy::doc_markdown)]");
    let _ = writeln!(out, "use alloc::boxed::Box;");
    let _ = writeln!(out, "use alloc::collections::BTreeMap;");
    let _ = writeln!(out, "use alloc::format;");
    let _ = writeln!(out, "use alloc::string::String;");
    let _ = writeln!(out, "use alloc::vec::Vec;");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "use serde::{{Deserialize, Deserializer, Serialize, Serializer, de}};"
    );
    let _ = writeln!(out, "use serde_json::{{Value, from_value}};");
    let _ = writeln!(out);
    let _ = writeln!(out, "use crate::codec::{{");
    let _ = writeln!(
        out,
        "    InlineQueryDispatch, InputMessageContentDispatch, MaybeInaccessibleDispatch,"
    );
    let _ = writeln!(
        out,
        "    RichTextDispatch, TaggedDispatch, deserialize_inline_query_result,"
    );
    let _ = writeln!(
        out,
        "    deserialize_input_message_content, deserialize_maybe_inaccessible,"
    );
    let _ = writeln!(
        out,
        "    deserialize_rich_text, deserialize_tagged_union, serialize_with_tag,"
    );
    let _ = writeln!(out, "}};");
    let _ = writeln!(out, "use crate::primitives::{{ChatId, TaggedVariant}};");
    let _ = writeln!(out);

    for union in &unions {
        let eq = !has_float.contains(union.name());
        emit_union(&mut out, union, eq, &boxed_variants);
    }

    let inputs = builders::input_types(spec);
    for raw in &raw_structs {
        let eq = !has_float.contains(raw.name.as_str());
        emit_struct(
            &mut out,
            raw,
            eq,
            &tagged_subtypes,
            &boxed_fields,
            inputs.contains(raw.name.as_str()),
        )?;
    }

    Ok((out, has_float))
}

fn record_tagged_subtype(
    map: &mut BTreeMap<String, (&'static str, String)>,
    type_name: &str,
    disc_field: &'static str,
    tag_value: &str,
) -> Result<()> {
    if let Some((prev_field, prev_val)) = map.get(type_name) {
        if *prev_field != disc_field || prev_val != tag_value {
            bail!(
                "subtype `{type_name}` has conflicting discriminators: \
                 ({prev_field:?}, {prev_val:?}) vs ({disc_field:?}, {tag_value:?})"
            );
        }
    } else {
        map.insert(type_name.to_owned(), (disc_field, tag_value.to_owned()));
    }
    Ok(())
}

fn build_synthetic_rich_media_union(
    types: &BTreeMap<String, RawType>,
) -> Result<Option<UnionSpec>> {
    let Some(owner) = types.get("InputRichMessageMedia") else {
        return Ok(None);
    };
    let Some(media_field) = owner.fields.iter().find(|f| f.name == "media") else {
        return Ok(None);
    };
    if media_field.types.len() <= 1 {
        return Ok(None);
    }
    let mut variants = Vec::with_capacity(media_field.types.len());
    for sub_name in &media_field.types {
        let Some(sub) = types.get(sub_name) else {
            bail!("InputRichMessageMedia.media references unknown type `{sub_name}`");
        };
        let Some((disc_field, tag_value)) = extract_discriminator(sub) else {
            bail!("InputRichMessageMedia.media member `{sub_name}` has no constant discriminator");
        };
        if disc_field != "type" {
            bail!(
                "InputRichMessageMedia.media member `{sub_name}` uses unexpected discriminator `{disc_field}`"
            );
        }
        variants.push(TaggedVariantSpec {
            variant_name: variant_name_for("InputMedia", sub_name),
            type_name: sub_name.clone(),
            tag_value,
        });
    }
    Ok(Some(UnionSpec::Tagged {
        name: INPUT_RICH_MESSAGE_MEDIA_ENUM.to_owned(),
        description: "Media item embedded in an outgoing rich message (`InputRichMessageMedia`)."
            .to_owned(),
        disc_field: "type",
        variants,
    }))
}

#[expect(
    clippy::too_many_lines,
    reason = "classifies standard tagged unions and the four spec-specific custom union shapes"
)]
fn classify_union(raw: &RawType, types: &BTreeMap<String, RawType>) -> Result<UnionSpec> {
    let description = raw.description.join(" ");

    if raw.name == "MaybeInaccessibleMessage" {
        return Ok(UnionSpec::MaybeInaccessibleMessage {
            name: raw.name.clone(),
            description,
        });
    }

    if raw.name == "RichText" {
        let mut object_variants = Vec::new();
        for sub in &raw.subtypes {
            if sub == "String" || sub == "Array of RichText" {
                continue;
            }
            let Some(rt) = types.get(sub) else {
                bail!("RichText references unknown subtype `{sub}`");
            };
            let Some(("type", tag_value)) = extract_discriminator(rt) else {
                bail!("RichText subtype `{sub}` is missing a constant `type` discriminator");
            };
            object_variants.push(TaggedVariantSpec {
                variant_name: variant_name_for("RichText", sub),
                type_name: sub.clone(),
                tag_value,
            });
        }
        return Ok(UnionSpec::RichText {
            name: raw.name.clone(),
            description,
            object_variants,
        });
    }

    if raw.name == "InlineQueryResult" {
        let mut variants = Vec::with_capacity(raw.subtypes.len());
        for sub in &raw.subtypes {
            let Some(rt) = types.get(sub) else {
                bail!("InlineQueryResult references unknown subtype `{sub}`");
            };
            let Some(("type", tag_value)) = extract_discriminator(rt) else {
                bail!(
                    "InlineQueryResult subtype `{sub}` is missing a constant `type` discriminator"
                );
            };
            variants.push(TaggedVariantSpec {
                variant_name: variant_name_for("InlineQueryResult", sub),
                type_name: sub.clone(),
                tag_value,
            });
        }
        return Ok(UnionSpec::InlineQueryResult {
            name: raw.name.clone(),
            description,
            variants,
        });
    }

    if raw.name == "InputMessageContent" {
        let mut variants = Vec::with_capacity(raw.subtypes.len());
        for sub in &raw.subtypes {
            variants.push((variant_name_for("InputMessageContent", sub), sub.clone()));
        }
        return Ok(UnionSpec::InputMessageContent {
            name: raw.name.clone(),
            description,
            variants,
        });
    }

    // Standard internally-tagged union: every subtype must share one discriminator field
    // with unique constant values.
    let mut disc_field: Option<&'static str> = None;
    let mut seen_values = BTreeSet::new();
    let mut variants = Vec::with_capacity(raw.subtypes.len());
    for sub in &raw.subtypes {
        let Some(rt) = types.get(sub) else {
            bail!(
                "union `{}` has non-object subtype `{sub}` without a dedicated handler",
                raw.name
            );
        };
        let Some((field, value)) = extract_discriminator(rt) else {
            bail!(
                "union `{}` subtype `{sub}` has no extractable discriminator; add a handler in xtask/src/codegen.rs",
                raw.name
            );
        };
        match disc_field {
            None => disc_field = Some(field),
            Some(existing) if existing != field => {
                bail!(
                    "union `{}` mixes discriminator fields `{existing}` and `{field}`",
                    raw.name
                );
            }
            Some(_) => {}
        }
        if !seen_values.insert(value.clone()) {
            bail!(
                "union `{}` has duplicate discriminator value `{value}` (subtype `{sub}`)",
                raw.name
            );
        }
        variants.push(TaggedVariantSpec {
            variant_name: variant_name_for(&raw.name, sub),
            type_name: sub.clone(),
            tag_value: value,
        });
    }
    let Some(disc_field) = disc_field else {
        bail!("union `{}` has no subtypes", raw.name);
    };
    Ok(UnionSpec::Tagged {
        name: raw.name.clone(),
        description,
        disc_field,
        variants,
    })
}

/// Extract a constant discriminator `("type" | "status" | "source", value)` from a subtype's
/// field descriptions (matching `always "foo"`, `always “foo”`, or `must be foo`).
fn extract_discriminator(rt: &RawType) -> Option<(&'static str, String)> {
    const DISC_FIELDS: &[&str] = &["type", "status", "source"];
    for field in &rt.fields {
        let Some(&disc_name) = DISC_FIELDS.iter().find(|&&d| d == field.name) else {
            continue;
        };
        if let Some(value) = parse_constant_tag(&field.description) {
            return Some((disc_name, value));
        }
    }
    None
}

fn parse_constant_tag(description: &str) -> Option<String> {
    let lower = description.to_ascii_lowercase();
    for marker in ["always ", "must be "] {
        if let Some(pos) = lower.find(marker) {
            let rest = &description[pos + marker.len()..];
            let trimmed = rest.trim_start_matches(['"', '\u{201c}', '`', ' ']);
            let token: String = trimmed
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
                .collect();
            if !token.is_empty() {
                return Some(token);
            }
        }
    }
    None
}

fn variant_name_for(union_name: &str, subtype_name: &str) -> String {
    if union_name == "InputMessageContent"
        && let Some(trimmed) = subtype_name
            .strip_prefix("Input")
            .and_then(|s| s.strip_suffix("MessageContent"))
        && !trimmed.is_empty()
    {
        return trimmed.to_owned();
    }
    if matches!(union_name, "InputPollMedia" | "InputPollOptionMedia")
        && let Some(trimmed) = subtype_name.strip_prefix("InputMedia")
        && !trimmed.is_empty()
    {
        return trimmed.to_owned();
    }
    if let Some(trimmed) = subtype_name.strip_prefix(union_name)
        && !trimmed.is_empty()
    {
        return trimmed.to_owned();
    }
    subtype_name.to_owned()
}

fn field_base_type_names(field: &RawField) -> Vec<&str> {
    if field.types.len() > 1 {
        if field.types.iter().any(|t| t == "InputMediaPhoto") {
            return vec![INPUT_RICH_MESSAGE_MEDIA_ENUM];
        }
        return Vec::new();
    }
    let Some(raw) = field.types.first() else {
        return Vec::new();
    };
    let mut inner = raw.as_str();
    while let Some(stripped) = inner.strip_prefix("Array of ") {
        inner = stripped;
    }
    vec![inner]
}

fn field_is_direct_non_vec(field: &RawField) -> Option<&str> {
    if field.types.len() > 1 {
        if field.types.iter().any(|t| t == "InputMediaPhoto") {
            return Some(INPUT_RICH_MESSAGE_MEDIA_ENUM);
        }
        return None;
    }
    let raw = field.types.first()?;
    if raw.starts_with("Array of ") {
        None
    } else {
        Some(raw.as_str())
    }
}

fn compute_transitive_floats(
    structs: &BTreeMap<&str, &RawType>,
    unions: &BTreeMap<&str, &UnionSpec>,
    tagged_subtypes: &BTreeMap<String, (&'static str, String)>,
) -> BTreeSet<String> {
    let mut floats = BTreeSet::new();
    for (name, raw) in structs {
        let omitted = tagged_subtypes.get(*name).map(|(f, _)| *f);
        for field in &raw.fields {
            if omitted == Some(field.name.as_str()) {
                continue;
            }
            if field_base_type_names(field)
                .iter()
                .any(|t| matches!(*t, "Float" | "Float number"))
            {
                floats.insert((*name).to_owned());
            }
        }
    }
    loop {
        let mut changed = false;
        for (name, raw) in structs {
            if floats.contains(*name) {
                continue;
            }
            let omitted = tagged_subtypes.get(*name).map(|(f, _)| *f);
            let hits = raw.fields.iter().any(|field| {
                omitted != Some(field.name.as_str())
                    && field_base_type_names(field)
                        .iter()
                        .any(|t| floats.contains(*t))
            });
            if hits {
                floats.insert((*name).to_owned());
                changed = true;
            }
        }
        for (name, union) in unions {
            if floats.contains(*name) {
                continue;
            }
            if union
                .subtype_type_names()
                .iter()
                .any(|sub| floats.contains(*sub))
            {
                floats.insert((*name).to_owned());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    floats
}

fn compute_type_weights(
    structs: &BTreeMap<&str, &RawType>,
    unions: &BTreeMap<&str, &UnionSpec>,
    tagged_subtypes: &BTreeMap<String, (&'static str, String)>,
) -> BTreeMap<String, usize> {
    fn estimate(
        name: &str,
        structs: &BTreeMap<&str, &RawType>,
        unions: &BTreeMap<&str, &UnionSpec>,
        tagged_subtypes: &BTreeMap<String, (&'static str, String)>,
        memo: &mut BTreeMap<String, usize>,
        visiting: &mut BTreeSet<String>,
    ) -> usize {
        if let Some(&w) = memo.get(name) {
            return w;
        }
        if !visiting.insert(name.to_owned()) {
            return 1;
        }
        let weight = if let Some(raw) = structs.get(name) {
            let omitted = tagged_subtypes.get(name).map(|(f, _)| *f);
            let total: usize = raw
                .fields
                .iter()
                .filter(|f| omitted != Some(f.name.as_str()))
                .map(|f| match field_is_direct_non_vec(f) {
                    Some(target) if structs.contains_key(target) || unions.contains_key(target) => {
                        estimate(target, structs, unions, tagged_subtypes, memo, visiting).min(64)
                    }
                    _ => 1,
                })
                .sum();
            total.max(1)
        } else if let Some(union) = unions.get(name) {
            union
                .subtype_type_names()
                .iter()
                .map(|sub| estimate(sub, structs, unions, tagged_subtypes, memo, visiting))
                .max()
                .unwrap_or(1)
                .min(16)
        } else {
            1
        };
        visiting.remove(name);
        memo.insert(name.to_owned(), weight);
        weight
    }

    let mut memo = BTreeMap::new();
    let mut visiting = BTreeSet::new();
    for &name in structs.keys() {
        estimate(
            name,
            structs,
            unions,
            tagged_subtypes,
            &mut memo,
            &mut visiting,
        );
    }
    for &name in unions.keys() {
        estimate(
            name,
            structs,
            unions,
            tagged_subtypes,
            &mut memo,
            &mut visiting,
        );
    }
    memo
}

fn compute_non_trivial_sccs(
    structs: &BTreeMap<&str, &RawType>,
    unions: &BTreeMap<&str, &UnionSpec>,
    tagged_subtypes: &BTreeMap<String, (&'static str, String)>,
) -> BTreeMap<String, usize> {
    let mut adj: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (name, raw) in structs {
        let omitted = tagged_subtypes.get(*name).map(|(f, _)| *f);
        let entry = adj.entry(*name).or_default();
        for field in &raw.fields {
            if omitted == Some(field.name.as_str()) {
                continue;
            }
            if let Some(target) = field_is_direct_non_vec(field)
                && (structs.contains_key(target) || unions.contains_key(target))
            {
                entry.insert(target);
            }
        }
    }
    for (name, union) in unions {
        let entry = adj.entry(*name).or_default();
        for sub in union.subtype_type_names() {
            if structs.contains_key(sub) || unions.contains_key(sub) {
                entry.insert(sub);
            }
        }
    }

    let mut state = TarjanState::default();
    let nodes: Vec<&str> = adj.keys().copied().collect();
    for node in nodes {
        if !state.indices.contains_key(node) {
            state.visit(node, &adj);
        }
    }
    state.scc_map
}

#[derive(Default)]
struct TarjanState<'a> {
    next_index: usize,
    indices: BTreeMap<&'a str, usize>,
    lowlink: BTreeMap<&'a str, usize>,
    stack: Vec<&'a str>,
    on_stack: BTreeSet<&'a str>,
    next_scc: usize,
    scc_map: BTreeMap<String, usize>,
}

impl<'a> TarjanState<'a> {
    fn visit(&mut self, v: &'a str, adj: &BTreeMap<&'a str, BTreeSet<&'a str>>) {
        let idx = self.next_index;
        self.next_index += 1;
        self.indices.insert(v, idx);
        self.lowlink.insert(v, idx);
        self.stack.push(v);
        self.on_stack.insert(v);

        if let Some(neighbors) = adj.get(v) {
            for &w in neighbors {
                if !self.indices.contains_key(w) {
                    self.visit(w, adj);
                    let low_w = self.lowlink[w];
                    if let Some(low_v) = self.lowlink.get_mut(v) {
                        *low_v = (*low_v).min(low_w);
                    }
                } else if self.on_stack.contains(w) {
                    let idx_w = self.indices[w];
                    if let Some(low_v) = self.lowlink.get_mut(v) {
                        *low_v = (*low_v).min(idx_w);
                    }
                }
            }
        }

        if self.lowlink[v] == self.indices[v] {
            let mut component = Vec::new();
            while let Some(w) = self.stack.pop() {
                self.on_stack.remove(w);
                component.push(w);
                if w == v {
                    break;
                }
            }
            let self_loop = component.len() == 1
                && adj
                    .get(component[0])
                    .is_some_and(|edges| edges.contains(component[0]));
            if component.len() > 1 || self_loop {
                let id = self.next_scc;
                self.next_scc += 1;
                for member in component {
                    self.scc_map.insert(member.to_owned(), id);
                }
            }
        }
    }
}

fn compute_boxed_variants(
    unions: &[UnionSpec],
    weights: &BTreeMap<String, usize>,
    scc_id: &BTreeMap<String, usize>,
) -> BTreeSet<(String, String)> {
    let mut boxed = BTreeSet::new();
    for union in unions {
        let uname = union.name();
        match union {
            UnionSpec::MaybeInaccessibleMessage { .. } => {
                boxed.insert((uname.to_owned(), "Message".to_owned()));
            }
            UnionSpec::RichText {
                object_variants, ..
            } => {
                for v in object_variants {
                    boxed.insert((uname.to_owned(), v.type_name.clone()));
                }
            }
            UnionSpec::InlineQueryResult { variants, .. } => {
                for v in variants {
                    boxed.insert((uname.to_owned(), v.type_name.clone()));
                }
            }
            UnionSpec::Tagged { .. } | UnionSpec::InputMessageContent { .. } => {
                let subs = union.subtype_type_names();
                let min_w = subs
                    .iter()
                    .filter_map(|s| weights.get(*s).copied())
                    .min()
                    .unwrap_or(1);
                let max_w = subs
                    .iter()
                    .filter_map(|s| weights.get(*s).copied())
                    .max()
                    .unwrap_or(1);
                let skew = max_w.saturating_sub(min_w) > 4 || max_w >= 8;
                for sub in subs {
                    let w = weights.get(sub).copied().unwrap_or(1);
                    let in_same_scc =
                        scc_id.get(uname).is_some() && scc_id.get(uname) == scc_id.get(sub);
                    if in_same_scc || (skew && w > 4) {
                        boxed.insert((uname.to_owned(), sub.to_owned()));
                    }
                }
            }
        }
    }
    boxed
}

fn compute_boxed_fields(
    structs: &BTreeMap<&str, &RawType>,
    unions: &BTreeMap<&str, &UnionSpec>,
    tagged_subtypes: &BTreeMap<String, (&'static str, String)>,
    weights: &BTreeMap<String, usize>,
    scc_id: &BTreeMap<String, usize>,
) -> BTreeSet<(String, String)> {
    let mut boxed = BTreeSet::new();
    for (name, raw) in structs {
        let my_scc = scc_id.get(*name);
        let omitted = tagged_subtypes.get(*name).map(|(f, _)| *f);
        for field in &raw.fields {
            if omitted == Some(field.name.as_str()) {
                continue;
            }
            let Some(target) = field_is_direct_non_vec(field) else {
                continue;
            };
            if !structs.contains_key(target) && !unions.contains_key(target) {
                continue;
            }
            // Keep `Update` compact (~240 bytes) for async futures and debug stack frames.
            if *name == "Update" {
                boxed.insert(((*name).to_owned(), field.name.clone()));
                continue;
            }
            // Always box `Message` fields so nested/replied messages stay small everywhere.
            if target == "Message" {
                boxed.insert(((*name).to_owned(), field.name.clone()));
                continue;
            }
            // Keep `Message` compact (~1 KiB instead of >3 KiB) by boxing all non-empty
            // optional struct/union payload fields (payments, polls, service events, etc.).
            if *name == "Message"
                && !field.required
                && !structs.get(target).is_some_and(|s| s.fields.is_empty())
            {
                boxed.insert(((*name).to_owned(), field.name.clone()));
                continue;
            }
            // Box heavy optional payload fields on large structs (e.g. `Message`, `ChatFullInfo`)
            // so `size_of::<Message>()` stays compact in async state machines and debug builds.
            let target_weight = weights.get(target).copied().unwrap_or(1);
            if !field.required && target_weight >= 8 && target != "RichText" {
                boxed.insert(((*name).to_owned(), field.name.clone()));
                continue;
            }
            // `RichText` already boxes all of its object variants, breaking that entire SCC cleanly.
            if target == "RichText" {
                continue;
            }
            if my_scc.is_some()
                && scc_id.get(target) == my_scc
                && (target == "MaybeInaccessibleMessage" || target == *name)
            {
                boxed.insert(((*name).to_owned(), field.name.clone()));
            }
        }
    }
    boxed
}

/// Fail codegen immediately if any unboxed recursive cycle remains after applying boxing rules.
fn verify_no_unboxed_cycles(
    structs: &BTreeMap<&str, &RawType>,
    unions: &BTreeMap<&str, &UnionSpec>,
    tagged_subtypes: &BTreeMap<String, (&'static str, String)>,
    boxed_fields: &BTreeSet<(String, String)>,
    boxed_variants: &BTreeSet<(String, String)>,
) -> Result<()> {
    let mut adj: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (name, raw) in structs {
        let omitted = tagged_subtypes.get(*name).map(|(f, _)| *f);
        let entry = adj.entry(*name).or_default();
        for field in &raw.fields {
            if omitted == Some(field.name.as_str())
                || boxed_fields.contains(&((*name).to_owned(), field.name.clone()))
            {
                continue;
            }
            if let Some(target) = field_is_direct_non_vec(field)
                && (structs.contains_key(target) || unions.contains_key(target))
            {
                entry.insert(target);
            }
        }
    }
    for (name, union) in unions {
        let entry = adj.entry(*name).or_default();
        for sub in union.subtype_type_names() {
            if boxed_variants.contains(&((*name).to_owned(), sub.to_owned())) {
                continue;
            }
            if structs.contains_key(sub) || unions.contains_key(sub) {
                entry.insert(sub);
            }
        }
    }

    let mut state = TarjanState::default();
    let nodes: Vec<&str> = adj.keys().copied().collect();
    for node in nodes {
        if !state.indices.contains_key(node) {
            state.visit(node, &adj);
        }
    }
    if !state.scc_map.is_empty() {
        let members: Vec<String> = state.scc_map.into_keys().collect();
        bail!(
            "unboxed recursive type cycle remains after boxing rules: {}",
            members.join(", ")
        );
    }
    Ok(())
}

// --- Code emission -----------------------------------------------------------

fn emit_union(
    out: &mut String,
    union: &UnionSpec,
    derive_eq: bool,
    boxed_variants: &BTreeSet<(String, String)>,
) {
    match union {
        UnionSpec::Tagged {
            name,
            description,
            disc_field,
            variants,
        } => {
            emit_tagged_union(
                out,
                name,
                description,
                disc_field,
                derive_eq,
                variants,
                boxed_variants,
            );
        }
        UnionSpec::MaybeInaccessibleMessage { name, description } => {
            emit_maybe_inaccessible_message(out, name, description, derive_eq);
        }
        UnionSpec::RichText {
            name,
            description,
            object_variants,
        } => {
            emit_rich_text(out, name, description, derive_eq, object_variants);
        }
        UnionSpec::InlineQueryResult {
            name,
            description,
            variants,
        } => {
            emit_inline_query_result(out, name, description, derive_eq, variants);
        }
        UnionSpec::InputMessageContent {
            name,
            description,
            variants,
        } => {
            emit_input_message_content(out, name, description, derive_eq, variants, boxed_variants);
        }
    }
}

fn format_variant_payload(
    union_name: &str,
    sub_name: &str,
    boxed_variants: &BTreeSet<(String, String)>,
) -> String {
    if boxed_variants.contains(&(union_name.to_owned(), sub_name.to_owned())) {
        format!("Box<{sub_name}>")
    } else {
        sub_name.to_owned()
    }
}

fn emit_tagged_union(
    out: &mut String,
    name: &str,
    description: &str,
    disc_field: &str,
    derive_eq: bool,
    variants: &[TaggedVariantSpec],
    boxed_variants: &BTreeSet<(String, String)>,
) {
    write_doc(out, "", description);
    let _ = writeln!(out, "#[non_exhaustive]");
    let eq = if derive_eq { ", Eq" } else { "" };
    let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq{eq})]");
    let _ = writeln!(out, "pub enum {name} {{");
    for v in variants {
        let payload = format_variant_payload(name, &v.type_name, boxed_variants);
        let _ = writeln!(
            out,
            "    /// `{}` variant (`{disc_field} = {:?}`).",
            v.type_name, v.tag_value
        );
        let _ = writeln!(out, "    {}({payload}),", v.variant_name);
    }
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl Serialize for {name} {{");
    let _ = writeln!(
        out,
        "    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{"
    );
    let _ = writeln!(out, "        match self {{");
    for v in variants {
        let is_boxed = boxed_variants.contains(&(name.to_owned(), v.type_name.clone()));
        let arg = if is_boxed { "inner.as_ref()" } else { "inner" };
        let _ = writeln!(
            out,
            "            Self::{}(inner) => serialize_with_tag({disc_field:?}, {:?}, {arg}, serializer),",
            v.variant_name, v.tag_value
        );
    }
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl<'de> TaggedDispatch<'de> for {name} {{");
    let _ = writeln!(out, "    const TAG_KEY: &'static str = {disc_field:?};");
    emit_tagged_union_dispatch(out, name, disc_field, variants, boxed_variants);
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl<'de> Deserialize<'de> for {name} {{");
    let _ = writeln!(
        out,
        "    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{"
    );
    let _ = writeln!(out, "        deserialize_tagged_union(deserializer)");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
}

fn emit_tagged_union_dispatch(
    out: &mut String,
    name: &str,
    disc_field: &str,
    variants: &[TaggedVariantSpec],
    boxed_variants: &BTreeSet<(String, String)>,
) {
    let _ = writeln!(
        out,
        "    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {{"
    );
    if variants.len() <= 2 {
        for (idx, v) in variants.iter().enumerate() {
            let kw = if idx == 0 { "if" } else { "else if" };
            let is_boxed = boxed_variants.contains(&(name.to_owned(), v.type_name.clone()));
            let _ = writeln!(out, "        {kw} tag == {:?} {{", v.tag_value);
            if is_boxed {
                let _ = writeln!(
                    out,
                    "            {}::deserialize(deserializer).map(|v| Self::{}(Box::new(v)))",
                    v.type_name, v.variant_name
                );
            } else {
                let _ = writeln!(
                    out,
                    "            {}::deserialize(deserializer).map(Self::{})",
                    v.type_name, v.variant_name
                );
            }
            let _ = writeln!(out, "        }}");
        }
        let _ = writeln!(out, "        else {{");
        let _ = writeln!(
            out,
            "            Err(de::Error::custom(format!(\"unknown {name} {disc_field}: {{tag}}\")))"
        );
        let _ = writeln!(out, "        }}");
    } else {
        let _ = writeln!(out, "        match tag {{");
        for v in variants {
            let is_boxed = boxed_variants.contains(&(name.to_owned(), v.type_name.clone()));
            if is_boxed {
                let _ = writeln!(
                    out,
                    "            {:?} => {}::deserialize(deserializer).map(|v| Self::{}(Box::new(v))),",
                    v.tag_value, v.type_name, v.variant_name
                );
            } else {
                let _ = writeln!(
                    out,
                    "            {:?} => {}::deserialize(deserializer).map(Self::{}),",
                    v.tag_value, v.type_name, v.variant_name
                );
            }
        }
        let _ = writeln!(
            out,
            "            other => Err(de::Error::custom(format!(\"unknown {name} {disc_field}: {{other}}\"))),"
        );
        let _ = writeln!(out, "        }}");
    }
    let _ = writeln!(out, "    }}");
}

fn emit_maybe_inaccessible_message(
    out: &mut String,
    name: &str,
    description: &str,
    derive_eq: bool,
) {
    write_doc(out, "", description);
    let _ = writeln!(out, "#[non_exhaustive]");
    let eq = if derive_eq { ", Eq" } else { "" };
    let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq{eq})]");
    let _ = writeln!(out, "pub enum {name} {{");
    let _ = writeln!(out, "    /// Regular accessible Telegram message.");
    let _ = writeln!(out, "    Message(Box<Message>),");
    let _ = writeln!(
        out,
        "    /// Deleted or otherwise inaccessible message (`date == 0`)."
    );
    let _ = writeln!(out, "    Inaccessible(InaccessibleMessage),");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl Serialize for {name} {{");
    let _ = writeln!(
        out,
        "    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{"
    );
    let _ = writeln!(out, "        match self {{");
    let _ = writeln!(
        out,
        "            Self::Message(msg) => msg.serialize(serializer),"
    );
    let _ = writeln!(
        out,
        "            Self::Inaccessible(msg) => msg.serialize(serializer),"
    );
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "impl<'de> MaybeInaccessibleDispatch<'de> for {name} {{"
    );
    let _ = writeln!(
        out,
        "    fn dispatch<D: Deserializer<'de>>(is_inaccessible: bool, deserializer: D) -> Result<Self, D::Error> {{"
    );
    let _ = writeln!(out, "        if is_inaccessible {{");
    let _ = writeln!(
        out,
        "            InaccessibleMessage::deserialize(deserializer).map(Self::Inaccessible)"
    );
    let _ = writeln!(out, "        }} else {{");
    let _ = writeln!(
        out,
        "            Message::deserialize(deserializer).map(|msg| Self::Message(Box::new(msg)))"
    );
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl<'de> Deserialize<'de> for {name} {{");
    let _ = writeln!(
        out,
        "    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{"
    );
    let _ = writeln!(out, "        deserialize_maybe_inaccessible(deserializer)");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
}

fn emit_rich_text(
    out: &mut String,
    name: &str,
    description: &str,
    derive_eq: bool,
    object_variants: &[TaggedVariantSpec],
) {
    write_doc(out, "", description);
    let _ = writeln!(out, "#[non_exhaustive]");
    let eq = if derive_eq { ", Eq" } else { "" };
    let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq{eq})]");
    let _ = writeln!(out, "pub enum {name} {{");
    let _ = writeln!(out, "    /// Plain unformatted text string.");
    let _ = writeln!(out, "    Plain(String),");
    let _ = writeln!(out, "    /// Sequence of rich text nodes.");
    let _ = writeln!(out, "    Group(Vec<Self>),");
    for v in object_variants {
        let _ = writeln!(
            out,
            "    /// `{}` rich text node (`type = {:?}`).",
            v.type_name, v.tag_value
        );
        let _ = writeln!(out, "    {}(Box<{}>),", v.variant_name, v.type_name);
    }
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl Serialize for {name} {{");
    let _ = writeln!(
        out,
        "    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{"
    );
    let _ = writeln!(out, "        match self {{");
    let _ = writeln!(
        out,
        "            Self::Plain(text) => text.serialize(serializer),"
    );
    let _ = writeln!(
        out,
        "            Self::Group(items) => items.serialize(serializer),"
    );
    for v in object_variants {
        let _ = writeln!(
            out,
            "            Self::{}(inner) => serialize_with_tag(\"type\", {:?}, inner.as_ref(), serializer),",
            v.variant_name, v.tag_value
        );
    }
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl<'de> RichTextDispatch<'de> for {name} {{");
    let _ = writeln!(
        out,
        "    fn from_plain(text: String) -> Self {{ Self::Plain(text) }}"
    );
    let _ = writeln!(
        out,
        "    fn from_group(items: Vec<Self>) -> Self {{ Self::Group(items) }}"
    );
    let _ = writeln!(
        out,
        "    fn dispatch_object<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error> {{"
    );
    let _ = writeln!(out, "        match tag {{");
    for v in object_variants {
        let _ = writeln!(
            out,
            "            {:?} => {}::deserialize(deserializer).map(|v| Self::{}(Box::new(v))),",
            v.tag_value, v.type_name, v.variant_name
        );
    }
    let _ = writeln!(
        out,
        "            other => Err(de::Error::custom(format!(\"unknown RichText type: {{other}}\"))),"
    );
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl<'de> Deserialize<'de> for {name} {{");
    let _ = writeln!(
        out,
        "    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{"
    );
    let _ = writeln!(out, "        deserialize_rich_text(deserializer)");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
}

fn emit_inline_query_result(
    out: &mut String,
    name: &str,
    description: &str,
    derive_eq: bool,
    variants: &[TaggedVariantSpec],
) {
    write_doc(out, "", description);
    let _ = writeln!(out, "#[non_exhaustive]");
    let eq = if derive_eq { ", Eq" } else { "" };
    let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq{eq})]");
    let _ = writeln!(out, "pub enum {name} {{");
    for v in variants {
        let _ = writeln!(
            out,
            "    /// `{}` inline query result (`type = {:?}`).",
            v.type_name, v.tag_value
        );
        let _ = writeln!(out, "    {}(Box<{}>),", v.variant_name, v.type_name);
    }
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl Serialize for {name} {{");
    let _ = writeln!(
        out,
        "    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{"
    );
    let _ = writeln!(out, "        match self {{");
    for v in variants {
        let _ = writeln!(
            out,
            "            Self::{}(inner) => serialize_with_tag(\"type\", {:?}, inner.as_ref(), serializer),",
            v.variant_name, v.tag_value
        );
    }
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);

    // Group variants by tag so shared cached/uncached tags dispatch deterministically.
    let mut by_tag: BTreeMap<&str, Vec<&TaggedVariantSpec>> = BTreeMap::new();
    for v in variants {
        by_tag.entry(v.tag_value.as_str()).or_default().push(v);
    }

    let _ = writeln!(out, "impl<'de> InlineQueryDispatch<'de> for {name} {{");
    let _ = writeln!(
        out,
        "    fn cached_file_id_key(tag: &str) -> Option<&'static str> {{"
    );
    let _ = writeln!(out, "        match tag {{");
    for &(tag, key) in INLINE_QUERY_CACHED_KEYS {
        let _ = writeln!(out, "            {tag:?} => Some({key:?}),");
    }
    let _ = writeln!(out, "            _ => None,");
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "    fn dispatch<D: Deserializer<'de>>(tag: &str, cached: bool, deserializer: D) -> Result<Self, D::Error> {{"
    );
    let _ = writeln!(out, "        match tag {{");
    for (tag, group) in by_tag {
        if let [single] = group.as_slice() {
            let _ = writeln!(
                out,
                "            {tag:?} => {}::deserialize(deserializer).map(|v| Self::{}(Box::new(v))),",
                single.type_name, single.variant_name
            );
        } else if let (Some(cached), Some(uncached)) = (
            group.iter().find(|v| v.variant_name.starts_with("Cached")),
            group.iter().find(|v| !v.variant_name.starts_with("Cached")),
        ) {
            let _ = writeln!(out, "            {tag:?} => {{");
            let _ = writeln!(out, "                if cached {{");
            let _ = writeln!(
                out,
                "                    {}::deserialize(deserializer).map(|v| Self::{}(Box::new(v)))",
                cached.type_name, cached.variant_name
            );
            let _ = writeln!(out, "                }} else {{");
            let _ = writeln!(
                out,
                "                    {}::deserialize(deserializer).map(|v| Self::{}(Box::new(v)))",
                uncached.type_name, uncached.variant_name
            );
            let _ = writeln!(out, "                }}");
            let _ = writeln!(out, "            }}");
        }
    }
    let _ = writeln!(
        out,
        "            other => Err(de::Error::custom(format!(\"unknown InlineQueryResult type: {{other}}\"))),"
    );
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl<'de> Deserialize<'de> for {name} {{");
    let _ = writeln!(
        out,
        "    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{"
    );
    let _ = writeln!(out, "        deserialize_inline_query_result(deserializer)");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
}

fn emit_input_message_content(
    out: &mut String,
    name: &str,
    description: &str,
    derive_eq: bool,
    variants: &[(String, String)],
    boxed_variants: &BTreeSet<(String, String)>,
) {
    write_doc(out, "", description);
    let _ = writeln!(out, "#[non_exhaustive]");
    let eq = if derive_eq { ", Eq" } else { "" };
    let _ = writeln!(out, "#[derive(Debug, Clone, PartialEq{eq})]");
    let _ = writeln!(out, "pub enum {name} {{");
    for (variant, ty) in variants {
        let payload = format_variant_payload(name, ty, boxed_variants);
        let _ = writeln!(out, "    /// `{ty}` content variant.");
        let _ = writeln!(out, "    {variant}({payload}),");
    }
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl Serialize for {name} {{");
    let _ = writeln!(
        out,
        "    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{"
    );
    let _ = writeln!(out, "        match self {{");
    for (variant, _) in variants {
        let _ = writeln!(
            out,
            "            Self::{variant}(inner) => inner.serialize(serializer),"
        );
    }
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "impl<'de> InputMessageContentDispatch<'de> for {name} {{"
    );
    let _ = writeln!(
        out,
        "    fn immediate_key(key: &str) -> Option<&'static str> {{"
    );
    let _ = writeln!(out, "        match key {{");
    let key_dispatch: &[(&str, &str, &str)] = &[
        ("message_text", "Text", "InputTextMessageContent"),
        ("rich_message", "Rich", "InputRichMessageContent"),
        ("address", "Venue", "InputVenueMessageContent"),
        ("latitude", "Location", "InputLocationMessageContent"),
        ("phone_number", "Contact", "InputContactMessageContent"),
        ("currency", "Invoice", "InputInvoiceMessageContent"),
        ("html", "Widget", "InputWidgetMessageContent"),
        (
            "widget_id",
            "SharedWidget",
            "InputSharedWidgetMessageContent",
        ),
    ];
    for &(key, _, _) in key_dispatch {
        if key != "latitude" {
            let _ = writeln!(out, "            {key:?} => Some({key:?}),");
        }
    }
    let _ = writeln!(out, "            _ => None,");
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "    fn dispatch<D: Deserializer<'de>>(key: &str, deserializer: D) -> Result<Self, D::Error> {{"
    );
    let _ = writeln!(out, "        match key {{");
    for &(key, variant, ty) in key_dispatch {
        let is_boxed = boxed_variants.contains(&(name.to_owned(), ty.to_owned()));
        if is_boxed {
            let _ = writeln!(
                out,
                "            {key:?} => {ty}::deserialize(deserializer).map(|v| Self::{variant}(Box::new(v))),",
            );
        } else {
            let _ = writeln!(
                out,
                "            {key:?} => {ty}::deserialize(deserializer).map(Self::{variant}),",
            );
        }
    }
    let _ = writeln!(
        out,
        "            _ => Err(de::Error::custom(\"unrecognized InputMessageContent object shape\")),"
    );
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl<'de> Deserialize<'de> for {name} {{");
    let _ = writeln!(
        out,
        "    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{"
    );
    let _ = writeln!(
        out,
        "        deserialize_input_message_content(deserializer)"
    );
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
}

fn emit_struct(
    out: &mut String,
    raw: &RawType,
    derive_eq: bool,
    tagged_subtypes: &BTreeMap<String, (&'static str, String)>,
    boxed_fields: &BTreeSet<(String, String)>,
    input: bool,
) -> Result<()> {
    let omitted = tagged_subtypes.get(&raw.name).map(|(f, _)| *f);
    let visible_fields: Vec<&RawField> = raw
        .fields
        .iter()
        .filter(|f| omitted != Some(f.name.as_str()))
        .collect();

    let mut parameters = Vec::new();
    let description = raw.description.join(" ");
    write_doc(out, "", &description);

    let required_bools = visible_fields
        .iter()
        .filter(|f| {
            f.required && matches!(f.types.as_slice(), [t] if t == "Boolean" || t == "True")
        })
        .count();
    if required_bools > 3 {
        let _ = writeln!(
            out,
            "#[expect(clippy::struct_excessive_bools, reason = \"mirrors Telegram Bot API schema\")]"
        );
    }

    let custom_de = matches!(
        raw.name.as_str(),
        "BotFullInfo"
            | "RichBlockExpandableBlockQuotation"
            | "InputRichBlockExpandableBlockQuotation"
    );
    let eq = if derive_eq { ", Eq" } else { "" };
    if visible_fields.is_empty() {
        let _ = writeln!(
            out,
            "#[derive(Debug, Clone, Copy, PartialEq{eq}, Default, Serialize, Deserialize)]"
        );
        let _ = writeln!(out, "pub struct {} {{}}", raw.name);
    } else {
        let all_optional = visible_fields.iter().all(|f| !f.required);
        let default_derive = if all_optional { ", Default" } else { "" };
        let de_derive = if custom_de { "" } else { ", Deserialize" };
        let _ = writeln!(
            out,
            "#[derive(Debug, Clone, PartialEq{eq}{default_derive}, Serialize{de_derive})]"
        );
        let _ = writeln!(out, "pub struct {} {{", raw.name);
        let mut raw_fields = Vec::with_capacity(visible_fields.len());
        for field in &visible_fields {
            write_doc(out, "    ", &field.description);
            let rust_name = map_field_name(&field.name);
            let is_boxed = boxed_fields.contains(&(raw.name.clone(), field.name.clone()));
            let mut ty = resolve_rust_type(field)?;
            if is_boxed {
                ty = format!("Box<{ty}>");
            }
            let direct_tagged =
                field_is_direct_non_vec(field).is_some_and(|t| tagged_subtypes.contains_key(t));

            emit_model_field(out, field, rust_name, &ty, direct_tagged);
            raw_fields.push((*field, rust_name, ty.clone(), direct_tagged));
            if input {
                parameters.push(builders::Parameter {
                    raw: field,
                    key: rust_name,
                    ty,
                });
            }
        }
        if raw.name == "Update" {
            let _ = writeln!(
                out,
                "    /// Unknown top-level fields, including future update kinds."
            );
            let _ = writeln!(out, "    #[serde(flatten, default)]");
            let _ = writeln!(out, "    pub extra: BTreeMap<String, Value>,");
        }
        let _ = writeln!(out, "}}");

        if custom_de {
            emit_migration_deserialize(out, &raw.name, required_bools > 3, &raw_fields);
        }
    }

    if input {
        builders::emit(out, &raw.name, &parameters, false);
    }
    if let Some(&(tag_key, ref tag_value)) = tagged_subtypes.get(&raw.name) {
        let _ = writeln!(out);
        let _ = writeln!(out, "impl TaggedVariant for {} {{", raw.name);
        let _ = writeln!(out, "    const TAG_KEY: &'static str = {tag_key:?};");
        let _ = writeln!(out, "    const TAG_VALUE: &'static str = {tag_value:?};");
        let _ = writeln!(out, "}}");
    }

    let _ = writeln!(out);
    Ok(())
}

fn emit_migration_deserialize(
    out: &mut String,
    name: &str,
    excessive_bools: bool,
    fields: &[(&RawField, &str, String, bool)],
) {
    let _ = writeln!(out);
    let _ = writeln!(out, "impl<'de> Deserialize<'de> for {name} {{");
    let _ = writeln!(
        out,
        "    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{"
    );
    if excessive_bools {
        let _ = writeln!(
            out,
            "        #[expect(clippy::struct_excessive_bools, reason = \"mirrors Telegram Bot API schema\")]"
        );
    }
    let _ = writeln!(out, "        #[derive(Deserialize)]");
    let _ = writeln!(out, "        struct Raw {{");
    for (field, rust_name, ty, direct_tagged) in fields {
        emit_model_field(out, field, rust_name, ty, *direct_tagged);
    }
    let _ = writeln!(out, "        }}");
    let _ = writeln!(
        out,
        "        let value = Value::deserialize(deserializer)?;"
    );
    if let "BotFullInfo" = name {
        let _ = writeln!(
            out,
            "        if let Some(map) = value.as_object() && map.contains_key(\"id\") && map.contains_key(\"is_bot\") && map.contains_key(\"first_name\") && !map.contains_key(\"can_join_groups\") {{"
        );
        let _ = writeln!(
            out,
            "            return Err(de::Error::custom(\"Bot API 10.5 changed `getMe` from `User` to `BotFullInfo`: missing bot capability fields such as `can_join_groups`; migrate `getMe` fixtures and `on_start` handlers to `BotFullInfo`\"));"
        );
        let _ = writeln!(out, "        }}");
    } else if let "RichBlockExpandableBlockQuotation" | "InputRichBlockExpandableBlockQuotation" =
        name
    {
        let _ = writeln!(
            out,
            "        if let Some(map) = value.as_object() && !map.contains_key(\"blocks\") && map.contains_key(\"text\") {{"
        );
        let _ = writeln!(
            out,
            "            return Err(de::Error::custom(\"Bot API 10.5 replaced `text` with `blocks` in {name}: wrap legacy `text` into a `paragraph` block inside `blocks`\"));"
        );
        let _ = writeln!(out, "        }}");
    }
    let _ = writeln!(
        out,
        "        let raw: Raw = from_value(value).map_err(de::Error::custom)?;"
    );
    let _ = writeln!(out, "        Ok(Self {{");
    for (_, rust_name, _, _) in fields {
        let _ = writeln!(out, "            {rust_name}: raw.{rust_name},");
    }
    let _ = writeln!(out, "        }})");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
}

fn emit_model_field(out: &mut String, field: &RawField, name: &str, ty: &str, tagged: bool) {
    if name != field.name {
        let _ = writeln!(out, "    #[serde(rename = {:?})]", field.name);
    }
    let serde = match (field.required, tagged) {
        (true, false) => None,
        (true, true) => Some(r#"with = "crate::codec::tagged""#),
        (false, true) => Some(
            r#"default, skip_serializing_if = "Option::is_none", with = "crate::codec::tagged_opt""#,
        ),
        (false, false) => Some(r#"default, skip_serializing_if = "Option::is_none""#),
    };
    if let Some(attrs) = serde {
        let _ = writeln!(out, "    #[serde({attrs})]");
    }
    if field.required {
        let _ = writeln!(out, "    pub {name}: {ty},");
    } else {
        let _ = writeln!(out, "    pub {name}: Option<{ty}>,");
    }
}

fn map_field_name(name: &str) -> &str {
    match name {
        "type" => "kind",
        other => other,
    }
}

fn resolve_rust_type(field: &RawField) -> Result<String> {
    if field.types.len() > 1 {
        let set: BTreeSet<&str> = field.types.iter().map(String::as_str).collect();
        if set == BTreeSet::from(["Integer", "String"]) {
            return Ok("ChatId".to_owned());
        }
        if set
            == BTreeSet::from([
                "InputMediaAnimation",
                "InputMediaAudio",
                "InputMediaDocument",
                "InputMediaPhoto",
                "InputMediaVideo",
                "InputMediaVoiceNote",
            ])
        {
            return Ok(INPUT_RICH_MESSAGE_MEDIA_ENUM.to_owned());
        }
        bail!(
            "unsupported multi-type field `{}`: {:?}",
            field.name,
            field.types
        );
    }
    let Some(raw) = field.types.first() else {
        bail!("field `{}` has an empty `types` list", field.name);
    };
    Ok(map_single_type(raw))
}

fn map_single_type(spec_ty: &str) -> String {
    if let Some(inner) = spec_ty.strip_prefix("Array of ") {
        return format!("Vec<{}>", map_single_type(inner));
    }
    match spec_ty {
        "Integer" => "i64".to_owned(),
        "Float" | "Float number" => "f64".to_owned(),
        "String" => "String".to_owned(),
        "Boolean" | "True" => "bool".to_owned(),
        other => other.to_owned(),
    }
}

fn snake_to_pascal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for part in s.split('_').filter(|p| !p.is_empty()) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.extend(chars);
        }
    }
    out
}

/// Emit rustdoc-safe `///` lines from Telegram Bot API prose without tripping
/// `rustdoc::bare_urls`, `rustdoc::invalid_html_tags`, or `rustdoc::broken_intra_doc_links`.
fn write_doc(out: &mut String, indent: &str, raw: &str) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        let _ = writeln!(out, "{indent}/// Telegram Bot API field.");
        return;
    }
    for line in trimmed.lines() {
        let clean = sanitize_doc_line(line);
        if clean.is_empty() {
            let _ = writeln!(out, "{indent}///");
        } else {
            let _ = writeln!(out, "{indent}/// {clean}");
        }
    }
}

fn sanitize_doc_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 16);
    let chars: Vec<char> = line.chars().collect();
    let len = chars.len();
    let mut i = 0;

    while i < len {
        // Wrap bare URLs (`https://...`, `http://...`, `tg://...`). URL templates with `<...>`
        // or custom `tg://` schemes are wrapped in inline code so rustdoc never flags them.
        if starts_with_url(&chars, i) {
            let start = i;
            while i < len && !chars[i].is_whitespace() && chars[i] != ')' {
                i += 1;
            }
            let mut end = i;
            while end > start && matches!(chars[end - 1], '.' | ',' | ';' | ':') {
                end -= 1;
            }
            let url: String = chars[start..end].iter().collect();
            if url.starts_with("tg://") || url.contains('<') || url.contains('>') {
                out.push('`');
                out.push_str(&url);
                out.push('`');
            } else {
                out.push('<');
                out.push_str(&url);
                out.push('>');
            }
            for &c in &chars[end..i] {
                out.push(c);
            }
            continue;
        }
        // Escape angle brackets (HTML tags / `<placeholder>`) as inline code spans.
        if chars[i] == '<' {
            if let Some(close_rel) = chars[i + 1..].iter().position(|&c| c == '>') {
                let close = i + 1 + close_rel;
                let inner: String = chars[i + 1..close].iter().collect();
                if !inner.starts_with("http://") && !inner.starts_with("https://") {
                    out.push('`');
                    out.push('<');
                    out.push_str(&inner);
                    out.push('>');
                    out.push('`');
                    i = close + 1;
                    continue;
                }
            }
            out.push_str("&lt;");
            i += 1;
            continue;
        }
        if chars[i] == '>' {
            out.push_str("&gt;");
            i += 1;
            continue;
        }
        // Escape square brackets so prose ranges like `[0-9]` are not treated as intra-doc links.
        if chars[i] == '[' || chars[i] == ']' {
            out.push('\\');
            out.push(chars[i]);
            i += 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn starts_with_url(chars: &[char], i: usize) -> bool {
    if i > 0 && matches!(chars[i - 1], '<' | '`') {
        return false;
    }
    for prefix in ["https://", "http://", "tg://"] {
        let p_chars: Vec<char> = prefix.chars().collect();
        if i + p_chars.len() <= chars.len() && chars[i..i + p_chars.len()] == p_chars[..] {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn drift_on_a_derive_names_the_following_request() {
        let disk =
            "impl Request for GetUniqueGift {\n}\n#[derive(Default)]\npub struct GetUpdates {\n}";
        let expected = disk.replace("Default", "Debug");
        let diff = first_diff_summary(disk, &expected);
        assert!(diff.contains("GetUpdates"), "{diff}");
        assert!(!diff.contains("GetUniqueGift"), "{diff}");
    }

    #[test]
    fn classifies_idempotent_and_non_idempotent_methods_strictly() {
        assert_eq!(classify_method("getUpdates"), Some(true));
        assert_eq!(classify_method("sendChatAction"), Some(true));
        assert_eq!(classify_method("sendMessage"), Some(false));
        assert_eq!(classify_method("answerWebAppQuery"), Some(false));
        assert_eq!(classify_method("answerGuestQuery"), Some(false));
        assert_eq!(classify_method("answerCallbackQuery"), Some(true));
        assert_eq!(classify_method("mysteriousFutureMethod"), None);
    }

    #[test]
    fn extracts_constant_discriminators_from_spec_descriptions() {
        assert_eq!(
            parse_constant_tag("Type of the media, must be photo"),
            Some("photo".to_owned())
        );
        assert_eq!(
            parse_constant_tag("Type of the rich text, always \"bold\""),
            Some("bold".to_owned())
        );
        assert_eq!(
            parse_constant_tag("The member's status in the chat, always “creator”"),
            Some("creator".to_owned())
        );
        assert_eq!(parse_constant_tag("Optional. Caption text"), None);
    }

    #[test]
    fn sanitizes_doc_lines_for_strict_rustdoc() {
        assert_eq!(
            sanitize_doc_line("See https://core.telegram.org/bots/api. Uses <img> and [a-z]."),
            "See <https://core.telegram.org/bots/api>. Uses `<img>` and \\[a-z\\]."
        );
    }

    #[test]
    fn maps_snake_case_update_fields_to_pascal_case() {
        assert_eq!(snake_to_pascal("message"), "Message");
        assert_eq!(
            snake_to_pascal("stopped_message_generation"),
            "StoppedMessageGeneration"
        );
    }
}
