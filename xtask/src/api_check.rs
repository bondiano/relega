//! Verifies that the Bot API version and pinned source metadata agree across
//! `codegen/telegram/api.json`, `codegen/telegram/source.json`, generated tables, and `README.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use miette::{IntoDiagnostic, Result, WrapErr, bail};
use serde::Deserialize;

#[derive(Deserialize)]
struct SpecHeader {
    version: String,
    #[serde(default)]
    methods: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    types: BTreeMap<String, SpecType>,
}

#[derive(Deserialize)]
struct SpecType {
    #[serde(default)]
    fields: Vec<SpecField>,
}

#[derive(Deserialize)]
struct SpecField {
    name: String,
    #[serde(default)]
    required: bool,
}

/// Explicit allowlist of Telegram `Update` event fields whose DSL entrypoints are exposed
/// through composite/specialized matchers rather than an identically named function.
pub(crate) const DSL_UPDATE_ALLOWLIST: &[(&str, &str)] = &[(
    "message",
    "exposed via `on_message`, `text`, `command`, `bot_commands`, `photo`, and media matchers",
)];

/// Explicit allowlist of Telegram Bot API methods intentionally omitted from generated
/// public request constructors (empty: 100% of Bot API methods generate `pub struct` + `new`).
pub(crate) const DSL_METHOD_ALLOWLIST: &[(&str, &str)] = &[];

#[derive(Deserialize)]
struct SourceMetadata {
    repository: String,
    revision: String,
    version: String,
    sha256: String,
}

const TABLES: &[&str] = &[
    "crates/telegram-client/src/generated.rs",
    "crates/telegram-types/src/generated/method_info.rs",
    "crates/telegram-types/src/generated/update_info.rs",
];

pub(super) fn check(repo_root: &Path) -> Result<()> {
    let spec_path = repo_root.join("codegen/telegram/api.json");
    let spec_bytes = fs::read(&spec_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", spec_path.display()))?;
    let spec: SpecHeader = serde_json::from_slice(&spec_bytes)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to parse {}", spec_path.display()))?;

    let mut mismatches = Vec::new();

    let source_path = repo_root.join("codegen/telegram/source.json");
    if source_path.exists() {
        let source_bytes = fs::read(&source_path)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", source_path.display()))?;
        let source: SourceMetadata = serde_json::from_slice(&source_bytes)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to parse {}", source_path.display()))?;
        if source.repository.is_empty() || source.revision.len() < 7 {
            mismatches.push(
                "codegen/telegram/source.json must pin a non-empty repository and revision"
                    .to_owned(),
            );
        }
        if source.version != spec.version {
            mismatches.push(format!(
                "codegen/telegram/source.json declares `{}`, but codegen/telegram/api.json is `{}`",
                source.version, spec.version
            ));
        }
        let actual_sha = sha256_hex(&spec_bytes);
        if source.sha256 != actual_sha {
            mismatches.push(format!(
                "codegen/telegram/source.json sha256 `{}` does not match codegen/telegram/api.json `{actual_sha}`",
                source.sha256
            ));
        }
    }

    for rel in TABLES {
        let path = repo_root.join(rel);
        let content = fs::read_to_string(&path)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", path.display()))?;
        match extract_const_version(&content) {
            Some(found) if found == spec.version => {}
            Some(found) => mismatches.push(format!(
                "{rel} declares `{found}`, but codegen/telegram/api.json is `{}`",
                spec.version
            )),
            None => mismatches.push(format!("{rel} is missing `pub const BOT_API_VERSION`")),
        }
    }

    let readme_path = repo_root.join("README.md");
    let readme = fs::read_to_string(&readme_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", readme_path.display()))?;
    match extract_readme_version(&readme) {
        Some(found) if found == spec.version => {}
        Some(found) => mismatches.push(format!(
            "README.md documents `{found}`, but codegen/telegram/api.json is `{}`",
            spec.version
        )),
        None => mismatches
            .push("README.md is missing `**Bot API version:** Bot API <X.Y>` line".to_owned()),
    }

    if !spec.methods.is_empty() || !spec.types.is_empty() {
        let coverage = audit_dsl_coverage(repo_root, &spec)?;
        mismatches.extend(coverage);
    }

    if mismatches.is_empty() {
        println!(
            "Bot API version and DSL coverage agree everywhere: {} ({} methods, {} update kinds)",
            spec.version,
            spec.methods.len(),
            spec.types
                .get("Update")
                .map_or(0, |u| u.fields.iter().filter(|f| !f.required).count())
        );
        Ok(())
    } else {
        bail!(
            "Bot API version/DSL drift detected:\n  {}",
            mismatches.join("\n  ")
        );
    }
}

fn to_pascal_case(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut cap_next = true;
    for ch in raw.chars() {
        if ch == '_' || ch == '-' {
            cap_next = true;
        } else if cap_next {
            out.push(ch.to_ascii_uppercase());
            cap_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

fn collect_router_exports(router_src: &str) -> BTreeSet<String> {
    let mut exports = BTreeSet::new();
    let mut in_pub_use_message = false;
    for line in router_src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("pub use message::{") {
            in_pub_use_message = true;
        }
        if in_pub_use_message {
            let body = trimmed
                .strip_prefix("pub use message::{")
                .unwrap_or(trimmed);
            for part in body.split([',', '{', '}', ';']) {
                let ident = part.trim();
                if !ident.is_empty()
                    && ident
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    exports.insert(ident.to_owned());
                }
            }
            if trimmed.contains("};") {
                in_pub_use_message = false;
            }
        }
    }
    exports
}

fn audit_dsl_coverage(repo_root: &Path, spec: &SpecHeader) -> Result<Vec<String>> {
    let mut gaps = Vec::new();
    let generated_client_path = repo_root.join("crates/telegram-client/src/generated.rs");
    let update_info_path = repo_root.join("crates/telegram-types/src/generated/update_info.rs");
    let router_path = repo_root.join("crates/core/src/router.rs");

    if !generated_client_path.exists() || !update_info_path.exists() || !router_path.exists() {
        return Ok(gaps);
    }

    let generated_client = fs::read_to_string(&generated_client_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", generated_client_path.display()))?;
    let update_info = fs::read_to_string(&update_info_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", update_info_path.display()))?;
    let router_src = fs::read_to_string(&router_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", router_path.display()))?;

    let method_allow: BTreeSet<&str> = DSL_METHOD_ALLOWLIST.iter().map(|(k, _)| *k).collect();
    for method_name in spec.methods.keys() {
        if method_allow.contains(method_name.as_str()) {
            continue;
        }
        let struct_name = to_pascal_case(method_name);
        let struct_decl = format!("pub struct {struct_name}");
        let ctor_decl = format!("impl {struct_name} {{");
        if !generated_client.contains(&struct_decl) || !generated_client.contains(&ctor_decl) {
            gaps.push(format!(
                "Bot API method `{method_name}` missing public constructor `{struct_name}::new` in crates/telegram-client/src/generated.rs (not in DSL_METHOD_ALLOWLIST)"
            ));
        }
    }

    let update_allow: BTreeSet<&str> = DSL_UPDATE_ALLOWLIST.iter().map(|(k, _)| *k).collect();
    let router_exports = collect_router_exports(&router_src);
    if let Some(update_ty) = spec.types.get("Update") {
        let spec_update_fields: BTreeSet<&str> = update_ty
            .fields
            .iter()
            .filter(|f| !f.required)
            .map(|f| f.name.as_str())
            .collect();
        for field in &spec_update_fields {
            let quoted = format!("\"{field}\"");
            if !update_info.contains(&quoted) {
                gaps.push(format!(
                    "Update event `{field}` missing from generated UPDATE_FIELDS in crates/telegram-types/src/generated/update_info.rs"
                ));
            }
            if !update_allow.contains(field) && !router_exports.contains(*field) {
                gaps.push(format!(
                    "Update event `{field}` has no public DSL matcher `{field}()` exported in crates/core/src/router.rs (and is not in DSL_UPDATE_ALLOWLIST)"
                ));
            }
        }
        for (allowed, _) in DSL_UPDATE_ALLOWLIST {
            if !spec_update_fields.contains(allowed) {
                gaps.push(format!(
                    "stale DSL_UPDATE_ALLOWLIST entry `{allowed}` no longer exists in Update spec"
                ));
            }
        }
    }
    Ok(gaps)
}

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

fn sha256_compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut schedule = [0_u32; 64];
    for (idx, word) in block.as_chunks::<4>().0.iter().enumerate() {
        schedule[idx] = u32::from_be_bytes(*word);
    }
    for idx in 16..64 {
        let s0 = schedule[idx - 15].rotate_right(7)
            ^ schedule[idx - 15].rotate_right(18)
            ^ (schedule[idx - 15] >> 3);
        let s1 = schedule[idx - 2].rotate_right(17)
            ^ schedule[idx - 2].rotate_right(19)
            ^ (schedule[idx - 2] >> 10);
        schedule[idx] = schedule[idx - 16]
            .wrapping_add(s0)
            .wrapping_add(schedule[idx - 7])
            .wrapping_add(s1);
    }
    let [
        mut v0,
        mut v1,
        mut v2,
        mut v3,
        mut v4,
        mut v5,
        mut v6,
        mut v7,
    ] = *state;
    for idx in 0..64 {
        let s1 = v4.rotate_right(6) ^ v4.rotate_right(11) ^ v4.rotate_right(25);
        let ch = (v4 & v5) ^ ((!v4) & v6);
        let temp1 = v7
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[idx])
            .wrapping_add(schedule[idx]);
        let s0 = v0.rotate_right(2) ^ v0.rotate_right(13) ^ v0.rotate_right(22);
        let maj = (v0 & v1) ^ (v0 & v2) ^ (v1 & v2);
        let temp2 = s0.wrapping_add(maj);
        v7 = v6;
        v6 = v5;
        v5 = v4;
        v4 = v3.wrapping_add(temp1);
        v3 = v2;
        v2 = v1;
        v1 = v0;
        v0 = temp1.wrapping_add(temp2);
    }
    for (slot, delta) in state.iter_mut().zip([v0, v1, v2, v3, v4, v5, v6, v7]) {
        *slot = slot.wrapping_add(delta);
    }
}

fn sha256_hex(data: &[u8]) -> String {
    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for block in padded.as_chunks::<64>().0 {
        sha256_compress(&mut state, block);
    }
    let mut out = String::with_capacity(64);
    for word in state {
        let _ = write!(out, "{word:08x}");
    }
    out
}

fn extract_const_version(source: &str) -> Option<&str> {
    const PREFIX: &str = "pub const BOT_API_VERSION: &str = \"";
    for line in source.lines() {
        if let Some(rest) = line.trim().strip_prefix(PREFIX)
            && let Some(version) = rest.strip_suffix("\";")
        {
            return Some(version);
        }
    }
    None
}

fn extract_readme_version(readme: &str) -> Option<&str> {
    const PREFIX: &str = "**Bot API version:** ";
    for line in readme.lines() {
        if let Some(rest) = line.trim().strip_prefix(PREFIX) {
            let trimmed = rest.trim();
            if let Some(after_bot_api) = trimmed.strip_prefix("Bot API ") {
                let digits_len = after_bot_api
                    .bytes()
                    .take_while(|b| b.is_ascii_digit() || *b == b'.')
                    .count();
                if digits_len > 0 {
                    return Some(trimmed[.."Bot API ".len() + digits_len].trim_end_matches('.'));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use tempfile::tempdir;

    #[test]
    fn extracts_const_and_readme_versions() {
        assert_eq!(
            extract_const_version("pub const BOT_API_VERSION: &str = \"Bot API 10.4\";\n"),
            Some("Bot API 10.4")
        );
        assert_eq!(
            extract_readme_version("**Bot API version:** Bot API 10.4. More details.\n"),
            Some("Bot API 10.4")
        );
    }

    #[test]
    fn detects_version_mismatch_across_files() {
        let dir = tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("codegen/telegram")).expect("mkdir codegen/telegram");

        fs::write(
            dir.path().join("codegen/telegram/api.json"),
            r#"{"version":"Bot API 10.4"}"#,
        )
        .expect("write spec");
        for relative in TABLES {
            let path = dir.path().join(relative);
            fs::create_dir_all(path.parent().expect("table directory")).expect("mkdir generated");
            fs::write(
                path,
                "pub const BOT_API_VERSION: &str = \"Bot API 10.4\";\n",
            )
            .expect("write generated version");
        }
        fs::write(
            dir.path().join("README.md"),
            "# Relega\n\n**Bot API version:** Bot API 10.4 (generated from `codegen/telegram/api.json`).\n",
        )
        .expect("write readme");

        assert!(check(dir.path()).is_ok());

        fs::write(
            dir.path().join("README.md"),
            "# Relega\n\n**Bot API version:** Bot API 10.3\n",
        )
        .expect("write stale readme");
        let err = check(dir.path()).expect_err("stale README must fail");
        assert!(
            err.to_string()
                .contains("README.md documents `Bot API 10.3`")
        );
    }

    #[test]
    fn workspace_dsl_coverage_passes_and_control_mutation_reports_gaps() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("workspace root");
        let spec_bytes =
            fs::read(repo_root.join("codegen/telegram/api.json")).expect("read api.json");
        let mut spec: SpecHeader = serde_json::from_slice(&spec_bytes).expect("parse api.json");

        let clean_gaps = audit_dsl_coverage(repo_root, &spec).expect("clean coverage audit");
        assert!(
            clean_gaps.is_empty(),
            "workspace Bot API -> DSL coverage should have 0 gaps, got: {clean_gaps:?}"
        );

        // Control mutation: add a synthetic Bot API method and Update event not in allowlist.
        spec.methods
            .insert("sendFutureCard".to_owned(), serde_json::json!({}));
        spec.types
            .get_mut("Update")
            .expect("Update type in spec")
            .fields
            .push(SpecField {
                name: "future_story_reaction".to_owned(),
                required: false,
            });
        let mutated_gaps = audit_dsl_coverage(repo_root, &spec).expect("mutated coverage audit");
        assert!(
            mutated_gaps
                .iter()
                .any(|g| g.contains("sendFutureCard") && g.contains("SendFutureCard::new")),
            "expected missing public constructor gap, got: {mutated_gaps:?}"
        );
        assert!(
            mutated_gaps
                .iter()
                .any(|g| g.contains("future_story_reaction") && g.contains("router.rs")),
            "expected missing DSL matcher gap, got: {mutated_gaps:?}"
        );
    }
}
