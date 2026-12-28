//! Pure-Rust static style, totality, and CI workflow invariant checks.
//!
//! Enforces five repo-wide guardrails without external script runtimes:
//! 1. **No IIFEs** (`(|| ...)()` / `(move || ...)()`), mirroring `wss-boost`'s style gate.
//! 2. **No two-arm wildcard `match`** (`match x { A => ..., B => ..., _ => {} }`), which
//!    must be written with `if let ... else if let ...` (supports `--fix` for pure place
//!    scrutinees).
//! 3. **No `cfg(test)` behavioral branching**: forbids `#[cfg(not(test))]`, `cfg!(...test...)`,
//!    `#[cfg_attr(...test...)]`, `#[cfg(any(...test...))]`, and `#[cfg(test)]` outside private
//!    `mod <name>` test modules so production and test code stay identical outside DI/IoC.
//! 4. **Totality on `relega-telegram-types`**, forbidding panic/unwrap/expect macros and methods on
//!    Telegram Bot API decode and model paths (outside `#[cfg(test)]`).
//! 5. **CI workflow invariants** in `.github/workflows/ci.yml` (`permissions: contents: read`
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
    run(repo_root, false)
}

pub(super) fn run(repo_root: &Path, fix: bool) -> Result<()> {
    let mut errors = Vec::new();

    let rs_files = collect_rust_files(repo_root)?;
    let mut fixed_count = 0_usize;
    if fix {
        fixed_count = fix_two_arm_matches(&rs_files)?;
    }

    let iife_findings = lint_no_iife(repo_root, &rs_files)?;
    errors.extend(iife_findings);

    let two_arm_findings = lint_no_two_arm_wildcard_match(repo_root, &rs_files)?;
    errors.extend(two_arm_findings);

    let cfg_test_findings = lint_no_cfg_test_branching(repo_root, &rs_files)?;
    errors.extend(cfg_test_findings);

    let telegram_types_src = repo_root.join("crates/telegram-types/src");
    errors.extend(lint_totality(repo_root, &telegram_types_src)?);

    let discord_types_src = repo_root.join("crates/discord-types/src");
    errors.extend(lint_totality(repo_root, &discord_types_src)?);

    if let Err(err) = check_ci_workflow(&repo_root.join(".github/workflows/ci.yml")) {
        errors.push(err.to_string());
    }

    errors.extend(lint_crate_manifests(repo_root)?);

    if errors.is_empty() {
        if fixed_count > 0 {
            println!(
                "style OK ({} Rust files checked, {fixed_count} two-arm wildcard match(es) rewritten; run `cargo fmt --all`)",
                rs_files.len()
            );
        } else {
            println!(
                "style OK ({} Rust files checked: no IIFEs, no two-arm wildcard matches, no cfg(test) branching, telegram/discord types totality, ci.yml invariants)",
                rs_files.len()
            );
        }
        Ok(())
    } else {
        if fixed_count > 0 {
            eprintln!(
                "style --fix rewrote {fixed_count} two-arm wildcard match(es); remaining issues require manual edits:"
            );
        }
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
                .map_or("", str::trim);
            findings.push(format!(
                "{}:{line}: immediately-invoked closure `(|| ...)()` — extract a helper or use combinators ({snippet})",
                rel.display()
            ));
        }
    }
    Ok(findings)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MatchArmSpan {
    has_attr: bool,
    has_cfg_attr: bool,
    pat_start: usize,
    pat_end: usize,
    guard: Option<(usize, usize)>,
    body_start: usize,
    body_end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TwoArmMatch {
    line: usize,
    match_start: usize,
    match_end: usize,
    open_brace: usize,
    scrutinee_start: usize,
    scrutinee_end: usize,
    arms: [MatchArmSpan; 3],
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn trim_span(bytes: &[u8], mut start: usize, mut end: usize) -> (usize, usize) {
    while start < end && bytes[start].is_ascii_whitespace() {
        start += 1;
    }
    while end > start && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    (start, end)
}

fn starts_with_keyword(bytes: &[u8], pos: usize, kw: &[u8]) -> bool {
    if !bytes[pos..].starts_with(kw) {
        return false;
    }
    if pos > 0 && is_ident_byte(bytes[pos - 1]) {
        return false;
    }
    let after = pos + kw.len();
    after >= bytes.len() || !is_ident_byte(bytes[after])
}

fn find_match_open_brace(bytes: &[u8], start: usize) -> Option<usize> {
    let mut paren = 0_usize;
    let mut bracket = 0_usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => paren += 1,
            b')' => {
                if paren == 0 {
                    return None;
                }
                paren -= 1;
            }
            b'[' => bracket += 1,
            b']' => {
                if bracket == 0 {
                    return None;
                }
                bracket -= 1;
            }
            b'{' if paren == 0 && bracket == 0 => return Some(i),
            b';' | b'}' if paren == 0 && bracket == 0 => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

fn find_top_level_arrow(bytes: &[u8], start: usize, end: usize) -> Option<usize> {
    let mut paren = 0_usize;
    let mut bracket = 0_usize;
    let mut brace = 0_usize;
    let mut i = start;
    while i + 1 < end {
        match bytes[i] {
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            b'=' if paren == 0 && bracket == 0 && brace == 0 && bytes[i + 1] == b'>' => {
                return Some(i);
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn split_pattern_and_guard(
    bytes: &[u8],
    start: usize,
    end: usize,
) -> ((usize, usize), Option<(usize, usize)>) {
    let mut paren = 0_usize;
    let mut bracket = 0_usize;
    let mut brace = 0_usize;
    let mut i = start;
    while i < end {
        match bytes[i] {
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            b'i' if paren == 0
                && bracket == 0
                && brace == 0
                && starts_with_keyword(bytes, i, b"if") =>
            {
                let pat = trim_span(bytes, start, i);
                let guard = trim_span(bytes, i + 2, end);
                return (pat, Some(guard));
            }
            _ => {}
        }
        i += 1;
    }
    (trim_span(bytes, start, end), None)
}

fn skip_leading_attrs(bytes: &[u8], mut cursor: usize, end: usize) -> Option<(usize, bool, bool)> {
    let mut has_attr = false;
    let mut has_cfg_attr = false;
    loop {
        cursor = skip_space(bytes, cursor);
        if cursor + 1 >= end || bytes[cursor] != b'#' || bytes[cursor + 1] != b'[' {
            return Some((cursor, has_attr, has_cfg_attr));
        }
        let close = find_matching_close(bytes, cursor + 1, b'[', b']')?;
        if close >= end {
            return None;
        }
        has_attr = true;
        let inner = trim_span(bytes, cursor + 2, close);
        if bytes[inner.0..inner.1].starts_with(b"cfg") {
            let next_after = inner.0 + 3;
            if next_after < inner.1
                && (bytes[next_after] == b'(' || bytes[inner.0..inner.1].starts_with(b"cfg_attr"))
            {
                has_cfg_attr = true;
            }
        }
        cursor = close + 1;
    }
}

fn find_block_expr_end(bytes: &[u8], start: usize, end: usize) -> Option<usize> {
    let mut pos = skip_space(bytes, start);
    if pos >= end {
        return None;
    }
    // Optional loop/block label `'label:`.
    if bytes[pos] == b'\'' {
        let mut j = pos + 1;
        while j < end && is_ident_byte(bytes[j]) {
            j += 1;
        }
        let colon = skip_space(bytes, j);
        if colon < end && bytes[colon] == b':' && (colon + 1 >= end || bytes[colon + 1] != b':') {
            pos = skip_space(bytes, colon + 1);
            if pos >= end {
                return None;
            }
        }
    }
    if bytes[pos] == b'{' {
        let close = find_matching_close(bytes, pos, b'{', b'}')?;
        return (close < end).then_some(close + 1);
    }
    if starts_with_keyword(bytes, pos, b"if") {
        return skip_if_chain_end(bytes, pos, end);
    }
    for kw in [
        b"match".as_slice(),
        b"loop".as_slice(),
        b"while".as_slice(),
        b"for".as_slice(),
        b"unsafe".as_slice(),
        b"async".as_slice(),
        b"const".as_slice(),
    ] {
        if starts_with_keyword(bytes, pos, kw) {
            let open = find_block_open_before_break(bytes, pos + kw.len(), end)?;
            let close = find_matching_close(bytes, open, b'{', b'}')?;
            return (close < end).then_some(close + 1);
        }
    }
    None
}

fn find_block_open_before_break(bytes: &[u8], start: usize, end: usize) -> Option<usize> {
    let mut paren = 0_usize;
    let mut bracket = 0_usize;
    let mut i = start;
    while i < end {
        match bytes[i] {
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'{' if paren == 0 && bracket == 0 => return Some(i),
            b',' | b';' | b'|' if paren == 0 && bracket == 0 => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

fn skip_if_chain_end(bytes: &[u8], mut pos: usize, end: usize) -> Option<usize> {
    loop {
        let open = find_block_open_before_break(bytes, pos + 2, end)?;
        let close = find_matching_close(bytes, open, b'{', b'}')?;
        if close >= end {
            return None;
        }
        let next = skip_space(bytes, close + 1);
        if next < end && starts_with_keyword(bytes, next, b"else") {
            let after_else = skip_space(bytes, next + 4);
            if after_else < end && bytes[after_else] == b'{' {
                let else_close = find_matching_close(bytes, after_else, b'{', b'}')?;
                return (else_close < end).then_some(else_close + 1);
            }
            if after_else < end && starts_with_keyword(bytes, after_else, b"if") {
                pos = after_else;
                continue;
            }
            return None;
        }
        return Some(close + 1);
    }
}

fn starts_expr_continuation(bytes: &[u8], pos: usize, end: usize) -> bool {
    if pos >= end {
        return false;
    }
    let b = bytes[pos];
    if matches!(b, b'.' | b'?' | b'+' | b'/' | b'%' | b'^') {
        return true;
    }
    if starts_with_keyword(bytes, pos, b"as") {
        return true;
    }
    pos + 1 < end
        && matches!(
            &bytes[pos..pos + 2],
            b"==" | b"!=" | b"&&" | b"||" | b"<=" | b">="
        )
}

fn parse_match_arm_body(bytes: &[u8], start: usize, end: usize) -> Option<(usize, usize)> {
    let (expr_pos, _, _) = skip_leading_attrs(bytes, start, end)?;
    if let Some(after_block) = find_block_expr_end(bytes, expr_pos, end) {
        let next = skip_space(bytes, after_block);
        if next >= end {
            let (_, body_end) = trim_span(bytes, start, after_block);
            return Some((body_end, end));
        }
        if bytes[next] == b',' {
            let (_, body_end) = trim_span(bytes, start, after_block);
            return Some((body_end, next + 1));
        }
        if !starts_expr_continuation(bytes, next, end) {
            let (_, body_end) = trim_span(bytes, start, after_block);
            return Some((body_end, next));
        }
    }

    let mut paren = 0_usize;
    let mut bracket = 0_usize;
    let mut brace = 0_usize;
    let mut i = expr_pos;
    while i < end {
        match bytes[i] {
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            b',' if paren == 0 && bracket == 0 && brace == 0 => {
                let (_, body_end) = trim_span(bytes, start, i);
                return Some((body_end, i + 1));
            }
            _ => {}
        }
        i += 1;
    }
    let (_, body_end) = trim_span(bytes, start, end);
    Some((body_end, end))
}

fn parse_match_arms(bytes: &[u8], start: usize, end: usize) -> Option<Vec<MatchArmSpan>> {
    let mut arms = Vec::new();
    let mut cursor = start;
    while cursor < end {
        let (pat_start, has_attr, has_cfg_attr) = skip_leading_attrs(bytes, cursor, end)?;
        if pat_start >= end {
            break;
        }
        let arrow = find_top_level_arrow(bytes, pat_start, end)?;
        let ((pat_start, pat_end), guard) = split_pattern_and_guard(bytes, pat_start, arrow);
        if pat_start >= pat_end {
            return None;
        }
        let body_start = skip_space(bytes, arrow + 2);
        if body_start >= end {
            return None;
        }
        let (body_end, next_cursor) = parse_match_arm_body(bytes, body_start, end)?;
        if body_start >= body_end {
            return None;
        }
        arms.push(MatchArmSpan {
            has_attr,
            has_cfg_attr,
            pat_start,
            pat_end,
            guard,
            body_start,
            body_end,
        });
        cursor = next_cursor;
    }
    Some(arms)
}

fn is_empty_arm_body(body: &str) -> bool {
    let trimmed = body.trim();
    if let Some(inner) = trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        return inner.trim().is_empty();
    }
    if let Some(inner) = trimmed.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        return inner.trim().is_empty();
    }
    false
}

/// Detect `match` expressions with exactly two meaningful arms followed by an empty wildcard
/// `_ => {}` or `_ => ()`, which should be written with `if let ... else if let ...`.
fn find_two_arm_wildcard_matches(source: &str) -> Vec<TwoArmMatch> {
    let stripped = strip_comments_and_literals(source);
    debug_assert_eq!(stripped.len(), source.len());
    let bytes = stripped.as_bytes();
    let len = bytes.len();
    let mut hits = Vec::new();
    let mut i = 0;

    while i + 5 < len {
        if bytes[i] == b'm'
            && starts_with_keyword(bytes, i, b"match")
            && (i == 0 || (bytes[i - 1] != b'.' && bytes[i - 1] != b'#'))
        {
            if let Some(found) = try_parse_two_arm_match(&stripped, bytes, i) {
                hits.push(found);
            }
            i += 5;
            continue;
        }
        i += 1;
    }
    hits
}

fn try_parse_two_arm_match(
    stripped: &str,
    bytes: &[u8],
    match_start: usize,
) -> Option<TwoArmMatch> {
    let scrutinee_cursor = skip_space(bytes, match_start + 5);
    if scrutinee_cursor >= bytes.len()
        || matches!(
            bytes[scrutinee_cursor],
            b'{' | b';' | b':' | b'=' | b',' | b')' | b']' | b'}' | b'!'
        )
    {
        return None;
    }
    let open_brace = find_match_open_brace(bytes, scrutinee_cursor)?;
    let (scrutinee_start, scrutinee_end) = trim_span(bytes, scrutinee_cursor, open_brace);
    if scrutinee_start >= scrutinee_end {
        return None;
    }
    let close_brace = find_matching_close(bytes, open_brace, b'{', b'}')?;
    let parsed_arms = parse_match_arms(bytes, open_brace + 1, close_brace)?;
    let [first, second, wildcard]: [MatchArmSpan; 3] = parsed_arms.try_into().ok()?;
    if first.has_cfg_attr || second.has_cfg_attr || wildcard.has_cfg_attr || wildcard.has_attr {
        return None;
    }
    if wildcard.guard.is_some() || &stripped[wildcard.pat_start..wildcard.pat_end] != "_" {
        return None;
    }
    if !is_empty_arm_body(&stripped[wildcard.body_start..wildcard.body_end]) {
        return None;
    }
    if is_empty_arm_body(&stripped[first.body_start..first.body_end])
        || is_empty_arm_body(&stripped[second.body_start..second.body_end])
    {
        return None;
    }
    if (first.guard.is_none() && &stripped[first.pat_start..first.pat_end] == "_")
        || (second.guard.is_none() && &stripped[second.pat_start..second.pat_end] == "_")
    {
        return None;
    }
    Some(TwoArmMatch {
        line: line_number_at(stripped, match_start),
        match_start,
        match_end: close_brace + 1,
        open_brace,
        scrutinee_start,
        scrutinee_end,
        arms: [first, second, wildcard],
    })
}

fn is_pure_place_scrutinee(scrutinee: &str) -> bool {
    let trimmed = scrutinee.trim();
    if trimmed.is_empty() {
        return false;
    }
    if !trimmed.bytes().all(|b| {
        is_ident_byte(b) || matches!(b, b'.' | b':' | b'&' | b'*') || b.is_ascii_whitespace()
    }) {
        return false;
    }
    // Reject `.await` because re-evaluating it would poll a future twice.
    let bytes = trimmed.as_bytes();
    for (idx, window) in bytes.windows(6).enumerate() {
        if window == b".await" {
            let after = idx + 6;
            if after >= bytes.len() || !is_ident_byte(bytes[after]) {
                return false;
            }
        }
    }
    true
}

fn normalize_body_for_eq(body: &str) -> String {
    let mut trimmed = body.trim();
    if let Some(inner) = trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        trimmed = inner.trim();
    }
    trimmed = trimmed.trim_end_matches(';').trim();
    trimmed.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn has_comment_in_slice(slice: &str) -> bool {
    slice.contains("//") || slice.contains("/*")
}

fn contains_top_level_or(guard: &str) -> bool {
    let bytes = guard.as_bytes();
    let mut paren = 0_usize;
    let mut bracket = 0_usize;
    let mut brace = 0_usize;
    let mut i = 0;
    while i + 1 < bytes.len() {
        match bytes[i] {
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            b'|' if paren == 0 && bracket == 0 && brace == 0 && bytes[i + 1] == b'|' => {
                return true;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

fn render_two_arm_autofix(source: &str, stripped: &str, m: &TwoArmMatch) -> Option<String> {
    if m.arms[0].has_attr || m.arms[1].has_attr {
        return None;
    }
    if !is_pure_place_scrutinee(&stripped[m.scrutinee_start..m.scrutinee_end]) {
        return None;
    }
    // Never drop comments located between match arms or around the wildcard arm.
    let gaps = [
        &source[m.open_brace + 1..m.arms[0].pat_start],
        &source[m.arms[0].body_end..m.arms[1].pat_start],
        &source[m.arms[1].body_end..m.match_end - 1],
    ];
    if gaps.iter().any(|gap| has_comment_in_slice(gap)) {
        return None;
    }
    let body0 = source[m.arms[0].body_start..m.arms[0].body_end].trim();
    let body1 = source[m.arms[1].body_start..m.arms[1].body_end].trim();
    // Skip identical arm bodies so autofix never introduces `clippy::if_same_then_else`.
    if normalize_body_for_eq(body0) == normalize_body_for_eq(body1) {
        return None;
    }

    let scrutinee = source[m.scrutinee_start..m.scrutinee_end].trim();
    let branch0 = format_if_let_arm("if", source, stripped, scrutinee, &m.arms[0]);
    let branch1 = format_if_let_arm("else if", source, stripped, scrutinee, &m.arms[1]);
    Some(format!("{branch0} {branch1}"))
}

fn format_if_let_arm(
    keyword: &str,
    source: &str,
    stripped: &str,
    scrutinee: &str,
    arm: &MatchArmSpan,
) -> String {
    let pat = source[arm.pat_start..arm.pat_end].trim();
    let body = source[arm.body_start..arm.body_end].trim();
    let body_block = if body.starts_with('{') && body.ends_with('}') {
        body.to_owned()
    } else if body.ends_with(';') || body.ends_with('}') {
        format!("{{ {body} }}")
    } else {
        format!("{{ {body}; }}")
    };
    if let Some((g_start, g_end)) = arm.guard {
        let guard_src = source[g_start..g_end].trim();
        let guard_stripped = stripped[g_start..g_end].trim();
        if contains_top_level_or(guard_stripped) {
            format!("{keyword} let {pat} = {scrutinee} && ({guard_src}) {body_block}")
        } else {
            format!("{keyword} let {pat} = {scrutinee} && {guard_src} {body_block}")
        }
    } else {
        format!("{keyword} let {pat} = {scrutinee} {body_block}")
    }
}

fn autofix_two_arm_matches_in_str(source: &str) -> (String, usize) {
    let mut current = source.to_owned();
    let mut total_fixed = 0_usize;

    loop {
        let stripped = strip_comments_and_literals(&current);
        let candidates = find_two_arm_wildcard_matches(&current);
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for m in &candidates {
            if let Some(replacement) = render_two_arm_autofix(&current, &stripped, m) {
                edits.push((m.match_start, m.match_end, replacement));
            }
        }
        if edits.is_empty() {
            break;
        }
        // Keep only non-overlapping outermost edits in this pass.
        edits.sort_by_key(|(start, _, _)| *start);
        let mut non_overlapping: Vec<(usize, usize, String)> = Vec::new();
        let mut last_end = 0_usize;
        for edit in edits {
            if edit.0 >= last_end {
                last_end = edit.1;
                non_overlapping.push(edit);
            }
        }
        total_fixed += non_overlapping.len();
        for (start, end, replacement) in non_overlapping.into_iter().rev() {
            current.replace_range(start..end, &replacement);
        }
    }

    (current, total_fixed)
}

fn fix_two_arm_matches(files: &[PathBuf]) -> Result<usize> {
    let mut total_fixed = 0_usize;
    for file in files {
        let source = fs::read_to_string(file)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", file.display()))?;
        let (updated, fixed) = autofix_two_arm_matches_in_str(&source);
        if fixed > 0 {
            fs::write(file, updated)
                .into_diagnostic()
                .wrap_err_with(|| format!("failed to write {}", file.display()))?;
            total_fixed += fixed;
        }
    }
    Ok(total_fixed)
}

fn lint_no_two_arm_wildcard_match(repo_root: &Path, files: &[PathBuf]) -> Result<Vec<String>> {
    let mut findings = Vec::new();
    for file in files {
        let source = fs::read_to_string(file)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", file.display()))?;
        let rel = file.strip_prefix(repo_root).unwrap_or(file);
        for m in find_two_arm_wildcard_matches(&source) {
            let snippet = source
                .lines()
                .nth(m.line.saturating_sub(1))
                .map_or("", str::trim);
            findings.push(format!(
                "{}:{}: `match` with two meaningful arms and empty `_` wildcard — rewrite with `if let ... else if let ...` (or run `cargo relega style --fix`) ({snippet})",
                rel.display(),
                m.line
            ));
        }
    }
    Ok(findings)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TestPredKind {
    None,
    PositiveOnly,
    Negated,
    Disjunctive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CfgOp {
    All,
    Any,
    Not,
    Other,
}

fn classify_cfg_test_predicate(expr: &str) -> TestPredKind {
    let bytes = expr.as_bytes();
    let len = bytes.len();
    let mut stack: Vec<CfgOp> = Vec::new();
    let mut i = 0;
    let mut saw_positive = false;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() || b == b',' || b == b'=' {
            i += 1;
            continue;
        }
        if b == b')' {
            let _ = stack.pop();
            i += 1;
            continue;
        }
        if b == b'(' {
            stack.push(CfgOp::Other);
            i += 1;
            continue;
        }
        if is_ident_byte(b) {
            let start = i;
            while i < len && is_ident_byte(bytes[i]) {
                i += 1;
            }
            let ident = &expr[start..i];
            let next = skip_space(bytes, i);
            if next < len && bytes[next] == b'(' {
                let op = match ident {
                    "all" => CfgOp::All,
                    "any" => CfgOp::Any,
                    "not" => CfgOp::Not,
                    _ => CfgOp::Other,
                };
                stack.push(op);
                i = next + 1;
                continue;
            }
            // Standalone predicate flag `test` (not `test = "..."`).
            if ident == "test" && (next >= len || bytes[next] != b'=') {
                if stack.contains(&CfgOp::Not) {
                    return TestPredKind::Negated;
                }
                if stack.contains(&CfgOp::Any) {
                    return TestPredKind::Disjunctive;
                }
                saw_positive = true;
            }
            continue;
        }
        i += 1;
    }

    if saw_positive {
        TestPredKind::PositiveOnly
    } else {
        TestPredKind::None
    }
}

/// Returns `true` if `stripped[after_attr..]` (skipping whitespace and chained outer attributes)
/// starts directly with a private module declaration `mod <ident> {` or `mod <ident>;`.
fn annotates_private_mod(stripped: &str, mut cursor: usize) -> bool {
    let bytes = stripped.as_bytes();
    let len = bytes.len();
    loop {
        cursor = skip_space(bytes, cursor);
        if cursor + 1 < len && bytes[cursor] == b'#' && bytes[cursor + 1] == b'[' {
            let Some(close) = find_matching_close(bytes, cursor + 1, b'[', b']') else {
                return false;
            };
            cursor = close + 1;
            continue;
        }
        break;
    }
    if !stripped[cursor..].starts_with("mod") {
        return false;
    }
    let after_mod = cursor + 3;
    if after_mod >= len || !bytes[after_mod].is_ascii_whitespace() {
        return false;
    }
    let name_start = skip_space(bytes, after_mod);
    let mut name_end = name_start;
    while name_end < len && is_ident_byte(bytes[name_end]) {
        name_end += 1;
    }
    if name_end == name_start {
        return false;
    }
    let after_name = skip_space(bytes, name_end);
    after_name < len && matches!(bytes[after_name], b'{' | b';')
}

fn scan_cfg_macro_at(
    stripped: &str,
    bytes: &[u8],
    i: usize,
    hits: &mut Vec<(usize, &'static str)>,
) -> Option<usize> {
    let len = bytes.len();
    if bytes[i] != b'c'
        || !stripped[i..].starts_with("cfg")
        || (i > 0 && is_ident_byte(bytes[i - 1]))
        || (i + 3 < len && is_ident_byte(bytes[i + 3]))
    {
        return None;
    }
    let bang = skip_space(bytes, i + 3);
    if bang >= len || bytes[bang] != b'!' {
        return None;
    }
    let open = skip_space(bytes, bang + 1);
    let (o, c) = match bytes.get(open) {
        Some(b'(') => (b'(', b')'),
        Some(b'[') => (b'[', b']'),
        Some(b'{') => (b'{', b'}'),
        _ => return None,
    };
    let close = find_matching_close(bytes, open, o, c)?;
    let inner = &stripped[open + 1..close];
    if classify_cfg_test_predicate(inner) != TestPredKind::None {
        hits.push((
            line_number_at(stripped, i),
            "`cfg!(...test...)` diverges runtime behavior in tests — inject dependencies (DI/IoC) instead",
        ));
    }
    Some(close + 1)
}

fn first_top_level_arg(raw_inner: &str) -> &str {
    let mut depth = 0_usize;
    for (idx, b) in raw_inner.bytes().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => return &raw_inner[..idx],
            _ => {}
        }
    }
    raw_inner
}

fn classify_cfg_attr_violation(
    stripped: &str,
    attr_name: &str,
    is_inner: bool,
    kind: TestPredKind,
    after_bracket: usize,
) -> Option<&'static str> {
    if kind == TestPredKind::None {
        return None;
    }
    if attr_name == "cfg_attr" {
        return Some(
            "`#[cfg_attr(...test...)]` changes derives/attributes in tests — gate strictly behind an explicit Cargo feature or DI/IoC instead",
        );
    }
    if is_inner {
        return Some(
            "`#![cfg(...test...)]` changes module compilation in tests — use a private `#[cfg(test)] mod <name>` module instead",
        );
    }
    match kind {
        TestPredKind::Negated => Some(
            "`#[cfg(not(test))]` diverges production behavior from tests — remove test-conditional branching and use DI/IoC instead",
        ),
        TestPredKind::Disjunctive => Some(
            "`#[cfg(any(...test...))]` exposes test-only APIs/impls — gate strictly behind an explicit Cargo feature instead",
        ),
        TestPredKind::PositiveOnly => {
            if annotates_private_mod(stripped, after_bracket) {
                None
            } else {
                Some(
                    "`#[cfg(test)]` is only allowed on private `mod <name>` test modules — remove test-only fields/methods/statements from production code and use DI/IoC instead",
                )
            }
        }
        TestPredKind::None => None,
    }
}

fn scan_cfg_attribute_at(
    stripped: &str,
    bytes: &[u8],
    i: usize,
    hits: &mut Vec<(usize, &'static str)>,
) -> Option<usize> {
    let len = bytes.len();
    if bytes[i] != b'#' {
        return None;
    }
    let (is_inner, bracket) = if i + 2 < len && bytes[i + 1] == b'!' && bytes[i + 2] == b'[' {
        (true, i + 2)
    } else if i + 1 < len && bytes[i + 1] == b'[' {
        (false, i + 1)
    } else {
        return None;
    };
    let close_bracket = find_matching_close(bytes, bracket, b'[', b']')?;
    let attr_start = skip_space(bytes, bracket + 1);
    let mut attr_end = attr_start;
    while attr_end < close_bracket && is_ident_byte(bytes[attr_end]) {
        attr_end += 1;
    }
    let attr_name = &stripped[attr_start..attr_end];
    if matches!(attr_name, "cfg" | "cfg_attr") {
        let open_paren = skip_space(bytes, attr_end);
        if open_paren < close_bracket
            && bytes[open_paren] == b'('
            && let Some(close_paren) = find_matching_close(bytes, open_paren, b'(', b')')
        {
            let raw_inner = &stripped[open_paren + 1..close_paren];
            let pred = if attr_name == "cfg_attr" {
                first_top_level_arg(raw_inner)
            } else {
                raw_inner
            };
            let kind = classify_cfg_test_predicate(pred);
            if let Some(reason) =
                classify_cfg_attr_violation(stripped, attr_name, is_inner, kind, close_bracket + 1)
            {
                hits.push((line_number_at(stripped, i), reason));
            }
        }
    }
    Some(close_bracket + 1)
}

/// Scan a Rust source file for forbidden test-only compilation branches outside private
/// `#[cfg(test)] mod <name>` test modules.
fn find_cfg_test_branching_violations(source: &str) -> Vec<(usize, &'static str)> {
    let stripped = strip_comments_and_literals(source);
    let bytes = stripped.as_bytes();
    let len = bytes.len();
    let mut hits = Vec::new();
    let mut i = 0;

    while i < len {
        if let Some(next) = scan_cfg_macro_at(&stripped, bytes, i, &mut hits)
            .or_else(|| scan_cfg_attribute_at(&stripped, bytes, i, &mut hits))
        {
            i = next;
        } else {
            i += 1;
        }
    }

    hits
}

fn lint_no_cfg_test_branching(repo_root: &Path, files: &[PathBuf]) -> Result<Vec<String>> {
    let mut findings = Vec::new();
    for file in files {
        let source = fs::read_to_string(file)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", file.display()))?;
        let rel = file.strip_prefix(repo_root).unwrap_or(file);
        for (line, reason) in find_cfg_test_branching_violations(&source) {
            let snippet = source
                .lines()
                .nth(line.saturating_sub(1))
                .map_or("", str::trim);
            findings.push(format!("{}:{line}: {reason} ({snippet})", rel.display()));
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

/// Enforce release-package hygiene across root and every `crates/*` manifest:
/// each crate must declare `description`, `license`, and `readme = "README.md"`,
/// and ship a non-empty `README.md` alongside its `Cargo.toml`.
fn lint_crate_manifests(repo_root: &Path) -> Result<Vec<String>> {
    let mut dirs = vec![repo_root.to_path_buf()];
    let crates_dir = repo_root.join("crates");
    if crates_dir.exists() {
        for entry in fs::read_dir(&crates_dir)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", crates_dir.display()))?
        {
            let entry = entry.into_diagnostic()?;
            if entry.file_type().into_diagnostic()?.is_dir()
                && entry.path().join("Cargo.toml").exists()
            {
                dirs.push(entry.path());
            }
        }
    }
    dirs.sort();
    let mut findings = Vec::new();
    for dir in dirs {
        let manifest_path = dir.join("Cargo.toml");
        let rel = manifest_path
            .strip_prefix(repo_root)
            .unwrap_or(&manifest_path);
        let text = fs::read_to_string(&manifest_path)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", manifest_path.display()))?;
        if !text.contains("description =") {
            findings.push(format!("{}: missing package `description`", rel.display()));
        }
        if !text.contains("license.workspace = true") && !text.contains("license =") {
            findings.push(format!("{}: missing package `license`", rel.display()));
        }
        if !text.contains(r#"readme = "README.md""#) {
            findings.push(format!(
                r#"{}: missing `readme = "README.md"`"#,
                rel.display()
            ));
        }
        let readme_path = dir.join("README.md");
        if !readme_path.exists() {
            findings.push(format!("{}: missing sibling README.md", rel.display()));
        } else if fs::read_to_string(&readme_path)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", readme_path.display()))?
            .trim()
            .is_empty()
        {
            findings.push(format!("{}: sibling README.md is empty", rel.display()));
        }
    }
    Ok(findings)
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

    #[test]
    fn two_arm_wildcard_match_flags_only_two_meaningful_arms_with_empty_wildcard() {
        let src = r"
fn flagged(target: &EditTarget) {
    match target {
        EditTarget::ChatMessage(binding) => {
            do_chat(binding);
        }
        EditTarget::Inline { id } => {
            do_inline(id);
        }
        _ => {}
    }
}

fn flagged_unit_wildcard(x: Option<i32>) {
    match x {
        Some(1) => a(),
        Some(2) => b(),
        _ => (),
    }
}

fn allowed_exhaustive(x: Two) {
    match x {
        Two::A => a(),
        Two::B => b(),
    }
}

fn allowed_named_empty_third(x: Three) {
    match x {
        Three::A => a(),
        Three::B => b(),
        Three::C => {}
    }
}

fn allowed_three_meaningful(x: Four) {
    match x {
        Four::A => a(),
        Four::B => b(),
        Four::C => c(),
        _ => {}
    }
}

fn allowed_non_empty_wildcard(x: Four) {
    match x {
        Four::A => a(),
        Four::B => b(),
        _ => fallback(),
    }
}
";
        let lines: Vec<usize> = find_two_arm_wildcard_matches(src)
            .into_iter()
            .map(|m| m.line)
            .collect();
        assert_eq!(lines, vec![3, 15]);
    }

    #[test]
    fn two_arm_wildcard_match_autofix_rewrites_pure_place_and_skips_impure_or_duplicate_bodies() {
        let src = r"
fn apply(target: &EditTarget) {
    match target {
        EditTarget::ChatMessage(binding) => {
            do_chat(binding);
        }
        EditTarget::Inline { id } => {
            do_inline(id);
        }
        _ => {}
    }
}

fn impure() {
    match next_event() {
        Event::A(v) => handle_a(v),
        Event::B(v) => handle_b(v),
        _ => {}
    }
}

fn duplicate(state: &State) {
    match state {
        State::Idle => return,
        State::Busy if flag => return,
        _ => {}
    }
}
";
        let (fixed, count) = autofix_two_arm_matches_in_str(src);
        assert_eq!(count, 1);
        assert!(
            fixed.contains("if let EditTarget::ChatMessage(binding) = target {"),
            "{fixed}"
        );
        assert!(
            fixed.contains("else if let EditTarget::Inline { id } = target {"),
            "{fixed}"
        );
        // Impure scrutinee and duplicate bodies are left for manual rewrite.
        assert!(fixed.contains("match next_event()"), "{fixed}");
        assert!(fixed.contains("match state"), "{fixed}");
    }

    #[test]
    fn no_cfg_test_branching_forbids_test_flags_outside_private_test_modules() {
        let allowed = r#"
#[cfg(feature = "test-pki")]
pub mod test_pki {}

fn uses_feature_cfg() -> bool {
    cfg!(feature = "durable")
}

#[cfg(test)]
mod tests {
    #[test]
    fn ok() {}
}

#[cfg(all(test, feature = "serde-deserialize"))]
#[allow(dead_code)]
mod external_tests;

#[cfg(all(test, not(feature = "std")))]
mod no_std_tests {}
"#;
        assert_eq!(find_cfg_test_branching_violations(allowed), vec![]);

        let forbidden = r#"
struct Service {
    #[cfg(test)]
    pause: bool,
}

#[cfg_attr(any(test, feature = "serde-deserialize"), derive(Deserialize))]
struct Req;

#[cfg(any(test, feature = "test-pki"))]
pub mod leaked {}

#[cfg(test)]
pub mod pub_test_mod {}

impl Service {
    #[cfg(test)]
    fn test_only_helper(&self) {}

    fn run(&self) {
        #[cfg(not(test))]
        let _ = 1;
        if cfg!(test) {
            let _ = 2;
        }
    }
}
"#;
        let lines: Vec<usize> = find_cfg_test_branching_violations(forbidden)
            .into_iter()
            .map(|(line, _)| line)
            .collect();
        assert_eq!(lines, vec![3, 7, 10, 13, 17, 21, 23]);
    }
}
