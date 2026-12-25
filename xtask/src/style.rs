//! Pure-Rust static style, totality, and CI workflow invariant checks.
//!
//! Enforces three repo-wide guardrails without external script runtimes:
//! 1. **No IIFEs** (`(|| ...)()` / `(move || ...)()`), mirroring `wss-boost`'s style gate.
//! 2. **Totality on `relega-types`**, forbidding panic/unwrap/expect macros and methods on
//!    Telegram Bot API decode and model paths (outside `#[cfg(test)]`).
//! 3. **CI workflow invariants** in `.github/workflows/ci.yml` (`permissions: contents: read`
//!    and concurrency rules that supersede main/PR runs while keeping release tags separate).

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::str;

use miette::{IntoDiagnostic, Result, WrapErr, bail};

const SKIP_DIRS: &[&str] = &["target", "node_modules", ".git", "dist", "tmp", "vendor"];

const TOTALITY_FORBIDDEN: &[(&str, &str)] = &[
    ("panic!(", "return a typed error instead of panicking"),
    ("todo!(", "replace `todo!` with a total implementation"),
    (
        "unimplemented!(",
        "replace `unimplemented!` with a total implementation",
    ),
    (
        "unreachable!(",
        "avoid `unreachable!` on untrusted Telegram payloads; return a decode error",
    ),
    (
        ".unwrap(",
        "avoid `.unwrap()` on decode/model paths; propagate `Result` or match `Option`",
    ),
    (
        ".expect(",
        "avoid `.expect()` on decode/model paths; return a structured error instead",
    ),
];

pub(super) fn check(repo_root: &Path) -> Result<()> {
    let mut errors = Vec::new();

    let rs_files = collect_rust_files(repo_root)?;
    let iife_findings = lint_no_iife(repo_root, &rs_files)?;
    errors.extend(iife_findings);

    let types_src = repo_root.join("crates/types/src");
    let totality_findings = lint_totality(repo_root, &types_src)?;
    errors.extend(totality_findings);

    if let Err(err) = check_ci_workflow(&repo_root.join(".github/workflows/ci.yml")) {
        errors.push(err.to_string());
    }

    if errors.is_empty() {
        println!(
            "style OK ({} Rust files checked: no IIFEs, relega-types totality, ci.yml invariants)",
            rs_files.len()
        );
        Ok(())
    } else {
        bail!("style checks failed:\n  {}", errors.join("\n  "));
    }
}

fn collect_rust_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    walk_rust_files(dir, &mut out)?;
    out.sort();
    Ok(out)
}

fn walk_rust_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = fs::read_dir(dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read directory {}", dir.display()))?;
    for entry in entries {
        let entry = entry
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read entry in {}", dir.display()))?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(OsStr::to_str) else {
            continue;
        };
        if SKIP_DIRS.contains(&name) {
            continue;
        }
        let file_type = entry
            .file_type()
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to inspect {}", path.display()))?;
        if file_type.is_dir() {
            walk_rust_files(&path, out)?;
        } else if file_type.is_file() && path.extension() == Some(OsStr::new("rs")) {
            out.push(path);
        }
    }
    Ok(())
}

/// Strip comments, string literals, raw strings, and character/byte literals while preserving
/// exact line breaks so reported line numbers match the original source.
fn strip_comments_and_literals(source: &str) -> String {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        // Line comment `// ...`
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < len && bytes[i] != b'\n' {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        // Nested block comment `/* ... */`
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            let mut depth = 1_usize;
            out.push_str("  ");
            i += 2;
            while i < len && depth > 0 {
                if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    out.push_str("  ");
                    i += 2;
                } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    out.push_str("  ");
                    i += 2;
                } else {
                    out.push(if bytes[i] == b'\n' { '\n' } else { ' ' });
                    i += 1;
                }
            }
            continue;
        }
        // Raw string `r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`
        if let Some((prefix_len, hashes)) = match_raw_string_start(bytes, i) {
            for _ in 0..prefix_len {
                out.push(' ');
            }
            i += prefix_len;
            while i < len {
                if bytes[i] == b'"' && has_n_hashes(bytes, i + 1, hashes) {
                    out.push(' ');
                    for _ in 0..hashes {
                        out.push(' ');
                    }
                    i += 1 + hashes;
                    break;
                }
                out.push(if bytes[i] == b'\n' { '\n' } else { ' ' });
                i += 1;
            }
            continue;
        }
        // Normal string literal `"..."`
        if bytes[i] == b'"' {
            out.push('"');
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    out.push(' ');
                    out.push(if bytes[i + 1] == b'\n' { '\n' } else { ' ' });
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    out.push('"');
                    i += 1;
                    break;
                }
                out.push(if bytes[i] == b'\n' { '\n' } else { ' ' });
                i += 1;
            }
            continue;
        }
        // Character/byte literal `'a'` or `'\''` (must not eat lifetimes like `'a` or `'static`)
        if bytes[i] == b'\''
            && let Some(end) = match_char_literal(bytes, i)
        {
            for &b in &bytes[i..end] {
                out.push(if b == b'\n' { '\n' } else { ' ' });
            }
            i = end;
            continue;
        }

        let Some(ch) = source[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_raw_string_start(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    let r_pos = match bytes[i] {
        b'r' => i,
        b'b' | b'c' if i + 1 < bytes.len() && bytes[i + 1] == b'r' => i + 1,
        _ => return None,
    };
    // Ensure `r` is not part of a longer identifier (e.g. `bar#` or `str"`).
    if i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_') {
        return None;
    }
    let mut j = r_pos + 1;
    let mut hashes = 0_usize;
    while j < bytes.len() && bytes[j] == b'#' {
        hashes += 1;
        j += 1;
    }
    if j < bytes.len() && bytes[j] == b'"' {
        Some((j + 1 - i, hashes))
    } else {
        None
    }
}

fn has_n_hashes(bytes: &[u8], start: usize, count: usize) -> bool {
    if start + count > bytes.len() {
        return false;
    }
    bytes[start..start + count].iter().all(|&b| b == b'#')
}

fn match_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
    if start + 2 >= bytes.len() {
        return None;
    }
    if bytes[start + 1] == b'\\' {
        // Escaped char literal: `'\\'`, `'\''`, `'\n'`, `'\x7f'`, `'\u{1234}'`
        let mut j = start + 2;
        while j < bytes.len() && j - start <= 12 {
            if bytes[j] == b'\n' {
                return None;
            }
            if bytes[j] == b'\'' && j > start + 2 {
                return Some(j + 1);
            }
            j += 1;
        }
        None
    } else {
        // Single Unicode scalar between single quotes
        let rest = str::from_utf8(&bytes[start + 1..]).ok()?;
        let ch = rest.chars().next()?;
        let close = start + 1 + ch.len_utf8();
        if close < bytes.len() && bytes[close] == b'\'' {
            Some(close + 1)
        } else {
            None
        }
    }
}

fn skip_space(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn match_empty_call_parens(bytes: &[u8], i: usize) -> Option<usize> {
    let i = skip_space(bytes, i);
    if i >= bytes.len() || bytes[i] != b'(' {
        return None;
    }
    let i = skip_space(bytes, i + 1);
    if i < bytes.len() && bytes[i] == b')' {
        Some(i + 1)
    } else {
        None
    }
}

fn find_matching_close(bytes: &[u8], open: usize, open_ch: u8, close_ch: u8) -> Option<usize> {
    let mut depth = 0_usize;
    for (idx, &b) in bytes.iter().enumerate().skip(open) {
        if b == open_ch {
            depth += 1;
        } else if b == close_ch {
            depth -= 1;
            if depth == 0 {
                return Some(idx);
            }
        }
    }
    None
}

fn line_number_at(source: &str, byte_index: usize) -> usize {
    source[..byte_index].bytes().filter(|&b| b == b'\n').count() + 1
}

/// Detect immediately-invoked throwaway closures `(|| ...)()` / `(move || ...)()`.
fn find_iife_lines(source: &str) -> Vec<usize> {
    let stripped = strip_comments_and_literals(source);
    let bytes = stripped.as_bytes();
    let len = bytes.len();
    let mut hits = Vec::new();
    let mut i = 0;

    while i < len {
        if bytes[i] != b'(' {
            i += 1;
            continue;
        }
        let start = i;
        let mut cursor = skip_space(bytes, i + 1);
        // Optional `async` / `move` modifiers before `||`
        for kw in [b"async".as_slice(), b"move".as_slice()] {
            if bytes[cursor..].starts_with(kw) {
                let after_kw = cursor + kw.len();
                if after_kw < len && bytes[after_kw].is_ascii_whitespace() {
                    cursor = skip_space(bytes, after_kw);
                }
            }
        }
        if cursor + 1 >= len || bytes[cursor] != b'|' || bytes[cursor + 1] != b'|' {
            i += 1;
            continue;
        }
        let body_start = skip_space(bytes, cursor + 2);
        if body_start < len && bytes[body_start] == b'{' {
            if let Some(close_brace) = find_matching_close(bytes, body_start, b'{', b'}') {
                let after_brace = skip_space(bytes, close_brace + 1);
                if after_brace < len
                    && bytes[after_brace] == b')'
                    && let Some(end) = match_empty_call_parens(bytes, after_brace + 1)
                {
                    hits.push(line_number_at(&stripped, start));
                    i = end;
                    continue;
                }
            }
        } else if let Some(close_paren) = find_matching_close(bytes, start, b'(', b')')
            && let Some(end) = match_empty_call_parens(bytes, close_paren + 1)
        {
            hits.push(line_number_at(&stripped, start));
            i = end;
            continue;
        }
        i += 1;
    }
    hits
}

fn lint_no_iife(repo_root: &Path, files: &[PathBuf]) -> Result<Vec<String>> {
    let mut findings = Vec::new();
    for file in files {
        let source = fs::read_to_string(file)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", file.display()))?;
        let rel = file.strip_prefix(repo_root).unwrap_or(file);
        for line in find_iife_lines(&source) {
            let snippet = source
                .lines()
                .nth(line.saturating_sub(1))
                .map_or_default(str::trim);
            findings.push(format!(
                "{}:{line}: immediately-invoked closure `(|| ...)()` — extract a helper or use combinators ({snippet})",
                rel.display()
            ));
        }
    }
    Ok(findings)
}

/// Remove `#[cfg(test)] mod ... { ... }` blocks from stripped source before totality scanning.
fn strip_cfg_test_blocks(stripped: &str) -> String {
    let bytes = stripped.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        if stripped[i..].starts_with("#[cfg(test)]") {
            let mut cursor = i + "#[cfg(test)]".len();
            while cursor < bytes.len() && bytes[cursor] != b'{' && bytes[cursor] != b';' {
                cursor += 1;
            }
            if cursor < bytes.len()
                && bytes[cursor] == b'{'
                && let Some(close) = find_matching_close(bytes, cursor, b'{', b'}')
            {
                for &b in &bytes[i..=close] {
                    out.push(if b == b'\n' { '\n' } else { ' ' });
                }
                i = close + 1;
                continue;
            }
        }
        let Some(ch) = stripped[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn find_totality_violations(source: &str) -> Vec<(usize, &'static str, &'static str)> {
    let stripped = strip_cfg_test_blocks(&strip_comments_and_literals(source));
    let mut hits = Vec::new();
    for (line_idx, line) in stripped.lines().enumerate() {
        for &(needle, reason) in TOTALITY_FORBIDDEN {
            if line.contains(needle) {
                hits.push((line_idx + 1, needle, reason));
            }
        }
    }
    hits
}

fn lint_totality(repo_root: &Path, types_src: &Path) -> Result<Vec<String>> {
    if !types_src.exists() {
        bail!("totality target directory missing: {}", types_src.display());
    }
    let files = collect_rust_files(types_src)?;
    let mut findings = Vec::new();
    for file in files {
        let source = fs::read_to_string(&file)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", file.display()))?;
        let rel = file.strip_prefix(repo_root).unwrap_or(&file);
        for (line, needle, reason) in find_totality_violations(&source) {
            findings.push(format!(
                "{}:{line}: totality lint forbids `{needle}` on model/decode paths — {reason}",
                rel.display()
            ));
        }
    }
    Ok(findings)
}

fn check_ci_workflow(path: &Path) -> Result<()> {
    let yaml = fs::read_to_string(path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", path.display()))?;
    check_ci_workflow_str(&yaml)
}

fn check_ci_workflow_str(yaml: &str) -> Result<()> {
    let has_read_only_perms = yaml.contains("permissions:\n  contents: read");
    if !has_read_only_perms {
        bail!(".github/workflows/ci.yml must declare minimal `permissions:\\n  contents: read`");
    }

    let expected_group = "  group: ci-${{ github.workflow }}-${{ github.ref }}";
    let expected_cancel = "  cancel-in-progress: ${{ github.event_name == 'pull_request' || github.ref == 'refs/heads/main' }}";

    let mut lines = yaml.lines();
    let Some(_) = lines.find(|line| *line == "concurrency:") else {
        bail!(".github/workflows/ci.yml is missing a top-level `concurrency:` block");
    };
    let block: Vec<&str> = lines.take_while(|line| line.starts_with("  ")).collect();
    if !block.contains(&expected_group) {
        bail!(".github/workflows/ci.yml concurrency group must be `{expected_group}`");
    }
    if !block.contains(&expected_cancel) {
        bail!(
            ".github/workflows/ci.yml concurrency cancel-in-progress must be `{expected_cancel}`"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn no_iife_catches_block_and_expression_forms_and_ignores_comments_and_strings() {
        let src = r##"
// (|| 1)()
/* (move || { 2 })() */
const S: &str = "(|| 3)()";
const R: &str = r#"(move || 4)()"#;
fn ok() {
    let f = || 42;
    let _ = f();
}
fn bad_block() -> i32 {
    (|| {
        1 + 2
    })()
}
fn bad_expr() -> i32 {
    (move || 1 + 2)()
}
"##;
        assert_eq!(find_iife_lines(src), vec![11, 16]);
    }

    #[test]
    fn strip_preserves_lifetimes_and_handles_char_literals() {
        let src = r#"fn f<'a>(s: &'a str) -> char { let _ = '"'; let _ = '\''; 'a' }"#;
        let stripped = strip_comments_and_literals(src);
        assert!(
            stripped.contains("fn f<'a>(s: &'a str) -> char"),
            "{stripped}"
        );
        assert!(find_iife_lines(src).is_empty());
    }

    #[test]
    fn totality_forbids_panics_outside_cfg_test_and_allows_them_in_tests() {
        let src = r#"
pub fn decode(v: Option<i32>) -> i32 {
    v.unwrap()
}

pub fn other() {
    panic!("boom");
}

#[cfg(test)]
mod tests {
    #[test]
    fn allowed_in_tests() {
        let x = Some(1).unwrap();
        assert_eq!(x, 1);
    }
}
"#;
        let violations = find_totality_violations(src);
        assert_eq!(violations.len(), 2, "{violations:?}");
        assert_eq!(violations[0].0, 3);
        assert_eq!(violations[0].1, ".unwrap(");
        assert_eq!(violations[1].0, 7);
        assert_eq!(violations[1].1, "panic!(");
    }

    #[test]
    fn ci_workflow_invariant_accepts_valid_and_rejects_drifted_config() {
        let valid = "name: Relega checks\npermissions:\n  contents: read\nconcurrency:\n  group: ci-${{ github.workflow }}-${{ github.ref }}\n  cancel-in-progress: ${{ github.event_name == 'pull_request' || github.ref == 'refs/heads/main' }}\n";
        assert!(check_ci_workflow_str(valid).is_ok());

        let missing_perms = "name: Relega checks\nconcurrency:\n  group: ci-${{ github.workflow }}-${{ github.ref }}\n  cancel-in-progress: ${{ github.event_name == 'pull_request' || github.ref == 'refs/heads/main' }}\n";
        assert!(check_ci_workflow_str(missing_perms).is_err());

        let bad_cancel = "name: Relega checks\npermissions:\n  contents: read\nconcurrency:\n  group: ci-${{ github.workflow }}-${{ github.ref }}\n  cancel-in-progress: true\n";
        assert!(check_ci_workflow_str(bad_cancel).is_err());
    }
}
