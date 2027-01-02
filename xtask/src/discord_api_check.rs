//! Verifies that `codegen/discord/openapi.json`, `codegen/discord/source.json`,
//! and generated Discord API tables agree in SHA-256 and version.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Command;

use miette::{IntoDiagnostic, Result, WrapErr, bail};
use serde::Deserialize;

use crate::discord_api_diff;

const DISCORD_UPSTREAM_OPENAPI_URL: &str =
    "https://raw.githubusercontent.com/discord/discord-api-spec/main/specs/openapi.json";

#[derive(Deserialize)]
struct OpenApiInfo {
    version: String,
}

#[derive(Deserialize)]
struct OpenApiHeader {
    openapi: String,
    info: OpenApiInfo,
}

#[derive(Deserialize)]
struct SourceMetadata {
    repository: String,
    revision: String,
    api_version: String,
    openapi_version: String,
    sha256: String,
}

const TABLES: &[&str] = &[
    "crates/discord-types/src/generated/method_info.rs",
    "crates/discord-client/src/generated.rs",
];

pub(super) fn check(repo_root: &Path) -> Result<()> {
    let spec_path = repo_root.join("codegen/discord/openapi.json");
    let spec_bytes = fs::read(&spec_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", spec_path.display()))?;
    let spec: OpenApiHeader = serde_json::from_slice(&spec_bytes)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to parse {}", spec_path.display()))?;

    let mut mismatches = Vec::new();

    let source_path = repo_root.join("codegen/discord/source.json");
    let source_bytes = fs::read(&source_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", source_path.display()))?;
    let source: SourceMetadata = serde_json::from_slice(&source_bytes)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to parse {}", source_path.display()))?;

    if source.repository.is_empty() || source.revision.len() < 7 {
        mismatches.push(
            "codegen/discord/source.json must pin a non-empty repository and revision".to_owned(),
        );
    }
    if source.api_version != spec.info.version {
        mismatches.push(format!(
            "codegen/discord/source.json declares `{}`, but openapi.json is `{}`",
            source.api_version, spec.info.version
        ));
    }
    if source.openapi_version != spec.openapi {
        mismatches.push(format!(
            "codegen/discord/source.json openapi_version `{}` differs from `{}`",
            source.openapi_version, spec.openapi
        ));
    }
    let actual_sha = sha256_hex(&spec_bytes);
    if source.sha256 != actual_sha {
        mismatches.push(format!(
            "codegen/discord/source.json sha256 `{}` does not match openapi.json `{actual_sha}`",
            source.sha256
        ));
    }

    for rel in TABLES {
        let path = repo_root.join(rel);
        let content = fs::read_to_string(&path)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", path.display()))?;
        match extract_const_version(&content) {
            Some(found) if found == spec.info.version => {}
            Some(found) => mismatches.push(format!(
                "{rel} declares Discord API `{found}`, but openapi.json is `{}`",
                spec.info.version
            )),
            None => mismatches.push(format!("{rel} is missing `pub const DISCORD_API_VERSION`")),
        }
    }

    if mismatches.is_empty() {
        println!(
            "Discord API version agrees everywhere: v{} (OpenAPI {})",
            spec.info.version, spec.openapi
        );
        Ok(())
    } else {
        bail!(
            "Discord API version drift detected:\n  {}",
            mismatches.join("\n  ")
        );
    }
}

/// Read-only periodic Discord `OpenAPI` 3.1 watch: compares the pinned `codegen/discord/openapi.json`
/// against upstream `discord/discord-api-spec` and reports affected types and fixtures without
/// mutating any workspace files or public API.
pub(super) fn watch(repo_root: &Path) -> Result<()> {
    check(repo_root)?;
    let local_bytes = fs::read(repo_root.join("codegen/discord/openapi.json"))
        .into_diagnostic()
        .wrap_err("failed to read local codegen/discord/openapi.json")?;
    let output = Command::new("curl")
        .args(["-fsSL", "--max-time", "20", DISCORD_UPSTREAM_OPENAPI_URL])
        .output()
        .into_diagnostic()
        .wrap_err("failed to execute curl for Discord upstream OpenAPI spec")?;
    if !output.status.success() {
        bail!(
            "upstream Discord OpenAPI fetch failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let upstream_sha = sha256_hex(&output.stdout);
    let local_sha = sha256_hex(&local_bytes);
    if upstream_sha == local_sha {
        println!("Discord OpenAPI up to date (sha256 {local_sha})");
        return Ok(());
    }
    let diff = discord_api_diff::diff_json(&local_bytes, &output.stdout, Some(repo_root))?;
    println!(
        "Discord OpenAPI upstream changes detected (read-only report; no public API auto-mutated):"
    );
    print!("{}", diff.render());
    Ok(())
}

fn extract_const_version(source: &str) -> Option<&str> {
    const PREFIX: &str = "pub const DISCORD_API_VERSION: &str = \"";
    for line in source.lines() {
        if let Some(rest) = line.trim().strip_prefix(PREFIX)
            && let Some(version) = rest.strip_suffix("\";")
        {
            return Some(version);
        }
    }
    None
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
        ] = state;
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
    let mut out = String::with_capacity(64);
    for word in state {
        let _ = write!(out, "{word:08x}");
    }
    out
}
