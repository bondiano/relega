//! `mdBook` documentation site builder, HTML link verifier, and built-in preprocessor.
//!
//! Keeps Markdown files in `docs/` clean and directly browsable on GitHub while
//! transforming them cleanly for the generated static book (`target/book`):
//! - Strips raw GitHub breadcrumb bars right below `# Title`.
//! - Converts GitHub alert blockquotes (`> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`,
//!   `> [!WARNING]`, `> [!CAUTION]`) into styled `.relega-callout` components.
//! - Rewrites links escaping `docs/` (such as `../crates/...`, `../examples/...`, or
//!   ADRs omitted from `SUMMARY.md`) to canonical GitHub repository URLs so the
//!   published book never ships broken relative links.

use std::collections::BTreeSet;
use std::env;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode};

use miette::{IntoDiagnostic, Result, WrapErr, bail};
use serde_json::Value;

use crate::command;

const GITHUB_BLOB_BASE: &str = "https://github.com/bondiano/relega/blob/main/";

pub(super) fn run(repo_root: &Path, serve: bool, open: bool, with_api: bool) -> Result<()> {
    let exe = env::current_exe()
        .into_diagnostic()
        .wrap_err("failed to resolve current xtask executable path")?;
    let preprocessor_cmd = format!("{} book-preprocess", shell_quote(&exe));

    let mut cmd = Command::new("mdbook");
    cmd.current_dir(repo_root)
        .env("MDBOOK_PREPROCESSOR__RELEGA__COMMAND", preprocessor_cmd);

    if serve {
        cmd.arg("serve");
        if open {
            cmd.arg("--open");
        }
        let status = cmd.status().into_diagnostic().wrap_err(
            "failed to run `mdbook serve` — install mdBook with `cargo install mdbook`",
        )?;
        if !status.success() {
            bail!("mdbook serve exited with {status}");
        }
        return Ok(());
    }

    cmd.arg("build");
    if open {
        cmd.arg("--open");
    }
    let status = cmd
        .status()
        .into_diagnostic()
        .wrap_err("failed to run `mdbook build` — install mdBook with `cargo install mdbook`")?;
    if !status.success() {
        bail!("mdbook build exited with {status}");
    }

    let book_dir = repo_root.join("target/book");
    if with_api {
        build_and_copy_api_docs(repo_root, &book_dir)?;
    }

    let checked = verify_generated_html(&book_dir)?;
    println!(
        "Book built at {} ({checked} HTML pages verified, 0 broken local links)",
        book_dir.display()
    );
    Ok(())
}

pub(super) fn preprocess(supports: Option<&str>) -> Result<ExitCode> {
    if let Some(renderer) = supports {
        return Ok(if renderer == "html" {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }

    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .into_diagnostic()
        .wrap_err("failed to read mdBook preprocessor stdin")?;

    let mut payload: Value = serde_json::from_str(&input)
        .into_diagnostic()
        .wrap_err("failed to parse mdBook preprocessor JSON payload")?;
    let Some(items) = payload.as_array_mut() else {
        bail!("mdBook preprocessor expected a 2-element JSON array");
    };
    if items.len() != 2 {
        bail!(
            "mdBook preprocessor expected [context, book], got {} elements",
            items.len()
        );
    }

    let mut book = items.remove(1);
    let mut chapter_paths = BTreeSet::new();
    collect_chapter_paths(&book, &mut chapter_paths);
    transform_book(&mut book, &chapter_paths);

    let out = serde_json::to_string(&book)
        .into_diagnostic()
        .wrap_err("failed to serialize preprocessed mdBook JSON")?;
    io::stdout()
        .write_all(out.as_bytes())
        .into_diagnostic()
        .wrap_err("failed to write preprocessed mdBook JSON")?;
    Ok(ExitCode::SUCCESS)
}

fn shell_quote(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b':'))
    {
        raw.into_owned()
    } else {
        format!("'{}'", raw.replace('\'', "'\\''"))
    }
}

fn build_and_copy_api_docs(repo_root: &Path, book_dir: &Path) -> Result<()> {
    let status = command()
        .env("RUSTDOCFLAGS", "-D warnings")
        .args(["doc", "--workspace", "--no-deps", "--locked"])
        .status()
        .into_diagnostic()
        .wrap_err("failed to start cargo doc for --with-api")?;
    if !status.success() {
        bail!("cargo doc failed ({status})");
    }
    let src_doc = repo_root.join("target/doc");
    let dst_api = book_dir.join("api");
    if dst_api.exists() {
        fs::remove_dir_all(&dst_api)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to clean {}", dst_api.display()))?;
    }
    copy_dir_recursive(&src_doc, &dst_api)?;
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to create {}", dst.display()))?;
    for entry in fs::read_dir(src)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", src.display()))?
    {
        let entry = entry.into_diagnostic()?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if entry.file_type().into_diagnostic()?.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            fs::copy(&src_path, &dst_path)
                .into_diagnostic()
                .wrap_err_with(|| format!("failed to copy {}", src_path.display()))?;
        }
    }
    Ok(())
}

fn collect_chapter_paths(book: &Value, out: &mut BTreeSet<String>) {
    let Some(sections) = book.get("sections").and_then(Value::as_array) else {
        return;
    };
    for section in sections {
        collect_section_paths(section, out);
    }
}

fn collect_section_paths(section: &Value, out: &mut BTreeSet<String>) {
    let Some(chapter) = section.get("Chapter") else {
        return;
    };
    if let Some(path) = chapter.get("source_path").and_then(Value::as_str) {
        out.insert(normalize_slashes(path));
    }
    if let Some(sub_items) = chapter.get("sub_items").and_then(Value::as_array) {
        for sub in sub_items {
            collect_section_paths(sub, out);
        }
    }
}

fn transform_book(book: &mut Value, chapter_paths: &BTreeSet<String>) {
    let Some(sections) = book.get_mut("sections").and_then(Value::as_array_mut) else {
        return;
    };
    for section in sections {
        transform_section(section, chapter_paths);
    }
}

fn transform_section(section: &mut Value, chapter_paths: &BTreeSet<String>) {
    let Some(chapter) = section.get_mut("Chapter") else {
        return;
    };
    let source_path = chapter
        .get("source_path")
        .and_then(Value::as_str)
        .map(normalize_slashes);
    if let Some(path) = source_path.as_deref()
        && let Some(content) = chapter.get("content").and_then(Value::as_str)
    {
        let transformed = preprocess_markdown(content, path, chapter_paths);
        if let Some(slot) = chapter.get_mut("content") {
            *slot = Value::String(transformed);
        }
    }
    if let Some(sub_items) = chapter.get_mut("sub_items").and_then(Value::as_array_mut) {
        for sub in sub_items {
            transform_section(sub, chapter_paths);
        }
    }
}

fn normalize_slashes(raw: &str) -> String {
    raw.replace('\\', "/")
}

fn preprocess_markdown(
    markdown: &str,
    chapter_path: &str,
    chapter_paths: &BTreeSet<String>,
) -> String {
    let without_nav = strip_top_breadcrumb(markdown);
    let with_links = rewrite_links(&without_nav, chapter_path, chapter_paths);
    transform_github_alerts(&with_links)
}

/// Remove the raw-GitHub top-of-page `[Home](...) · [Guide](...)` breadcrumb line
/// directly under `# Title` when rendering inside `mdBook`.
fn strip_top_breadcrumb(markdown: &str) -> String {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    let mut seen_h1 = false;
    let mut stripped_nav = false;

    while i < lines.len() {
        let trimmed = lines[i].trim();
        if !seen_h1 && trimmed.starts_with("# ") {
            seen_h1 = true;
            out.push(lines[i]);
            i += 1;
            continue;
        }
        if seen_h1 && !stripped_nav && is_breadcrumb_line(trimmed) {
            stripped_nav = true;
            // Skip one trailing blank line right after the removed breadcrumb.
            if i + 1 < lines.len() && lines[i + 1].trim().is_empty() {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if seen_h1 && !trimmed.is_empty() {
            // Stop looking once real content begins.
            stripped_nav = true;
        }
        out.push(lines[i]);
        i += 1;
    }

    let mut result = out.join("\n");
    if markdown.ends_with('\n') {
        result.push('\n');
    }
    result
}

fn is_breadcrumb_line(trimmed: &str) -> bool {
    if !trimmed.contains(" · ") {
        return false;
    }
    let parts: Vec<&str> = trimmed.split(" · ").collect();
    parts.len() >= 2
        && parts
            .iter()
            .all(|part| part.trim().starts_with('[') && part.trim().ends_with(')'))
}

fn rewrite_links(markdown: &str, chapter_path: &str, chapter_paths: &BTreeSet<String>) -> String {
    let mut out = String::with_capacity(markdown.len() + 256);
    let mut in_fence = false;

    for line in markdown.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            out.push_str(line);
            continue;
        }
        if in_fence {
            out.push_str(line);
            continue;
        }
        rewrite_links_in_line(line, chapter_path, chapter_paths, &mut out);
    }

    out
}

fn rewrite_links_in_line(
    line: &str,
    chapter_path: &str,
    chapter_paths: &BTreeSet<String>,
    out: &mut String,
) {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut in_code = false;

    while i < len {
        if bytes[i] == b'`' {
            in_code = !in_code;
            out.push('`');
            i += 1;
            continue;
        }
        if !in_code
            && bytes[i] == b']'
            && i + 1 < len
            && bytes[i + 1] == b'('
            && let Some(close) = find_link_close(bytes, i + 2)
        {
            let target = &line[i + 2..close];
            let rewritten = rewrite_target(target, chapter_path, chapter_paths);
            out.push_str("](");
            out.push_str(&rewritten);
            out.push(')');
            i = close + 1;
            continue;
        }
        let Some(ch) = line[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
}

fn find_link_close(bytes: &[u8], start: usize) -> Option<usize> {
    let mut depth = 0_usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            }
            b'\n' | b'\r' => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

fn rewrite_target(target: &str, chapter_path: &str, chapter_paths: &BTreeSet<String>) -> String {
    let trimmed = target.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('#')
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("mailto:")
    {
        return target.to_owned();
    }

    let (raw_path, anchor) = match trimmed.split_once('#') {
        Some((p, a)) => (p, Some(a)),
        None => (trimmed, None),
    };
    if raw_path.is_empty() {
        return target.to_owned();
    }

    let chapter_dir = Path::new("docs")
        .join(chapter_path)
        .parent()
        .map_or_else(|| PathBuf::from("docs"), Path::to_path_buf);
    let resolved = normalize_rel_path(&chapter_dir.join(raw_path));
    let Some(repo_rel) = resolved else {
        return target.to_owned();
    };
    let repo_rel_str = normalize_slashes(&repo_rel.to_string_lossy());

    // Link to repository root README.md -> book introduction (`index.html`).
    if repo_rel_str == "README.md" {
        let depth = chapter_dir.components().count().saturating_sub(1);
        let mut back = String::new();
        for _ in 0..depth {
            back.push_str("../");
        }
        back.push_str("index.html");
        return back;
    }

    // Link staying inside `docs/`: keep if it is an included chapter or a static asset.
    // mdBook renders every `README.md` chapter as `index.html`, so map `README.md` links
    // to `index.html` while keeping raw Markdown files valid on GitHub.
    if let Some(in_docs) = repo_rel_str.strip_prefix("docs/") {
        let is_md = Path::new(in_docs)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
        if !is_md {
            return target.to_owned();
        }
        if chapter_paths.contains(in_docs) {
            if let Some(rewritten_readme) = rewrite_readme_to_index(raw_path, anchor) {
                return rewritten_readme;
            }
            return target.to_owned();
        }
    }

    // Link escaping `docs/` (or an unlisted `.md` file such as an individual ADR):
    // rewrite cleanly to the GitHub repository URL so the generated book has zero 404s.
    let mut url = format!("{GITHUB_BLOB_BASE}{repo_rel_str}");
    if let Some(fragment) = anchor {
        let _ = write!(url, "#{fragment}");
    }
    url
}

fn rewrite_readme_to_index(raw_path: &str, anchor: Option<&str>) -> Option<String> {
    let prefix = if raw_path == "README.md" {
        ""
    } else {
        raw_path.strip_suffix("/README.md")?
    };
    let mut out = if prefix.is_empty() {
        String::from("index.html")
    } else {
        format!("{prefix}/index.html")
    };
    if let Some(fragment) = anchor {
        let _ = write!(out, "#{fragment}");
    }
    Some(out)
}

fn normalize_rel_path(path: &Path) -> Option<PathBuf> {
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => parts.push(seg.to_os_string()),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    let mut out = PathBuf::new();
    for seg in parts {
        out.push(seg);
    }
    Some(out)
}

/// Convert GitHub alert blockquotes (`> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`,
/// `> [!WARNING]`, `> [!CAUTION]`) into styled `.relega-callout` HTML blocks.
fn transform_github_alerts(markdown: &str) -> String {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    let mut in_fence = false;

    while i < lines.len() {
        let trimmed = lines[i].trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            out.push(lines[i].to_owned());
            i += 1;
            continue;
        }
        if !in_fence && let Some((kind, title, icon)) = parse_alert_header(trimmed) {
            i += 1;
            let mut body_lines = Vec::new();
            while i < lines.len() {
                let next = lines[i].trim_start();
                if let Some(rest) = next.strip_prefix('>') {
                    body_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
                    i += 1;
                } else {
                    break;
                }
            }
            let body = body_lines.join("\n");
            out.push(format!(
                "<div class=\"relega-callout relega-callout--{kind}\">\n<div class=\"relega-callout-title\">{icon}<span>{title}</span></div>\n<div class=\"relega-callout-body\">\n\n{body}\n\n</div>\n</div>"
            ));
            continue;
        }
        out.push(lines[i].to_owned());
        i += 1;
    }

    let mut result = out.join("\n");
    if markdown.ends_with('\n') {
        result.push('\n');
    }
    result
}

fn parse_alert_header(trimmed: &str) -> Option<(&'static str, &'static str, &'static str)> {
    const INFO_ICON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="10"/><line x1="12" y1="16" x2="12" y2="12"/><line x1="12" y1="8" x2="12.01" y2="8"/></svg>"#;
    const TIP_ICON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 18h6"/><path d="M10 22h4"/><path d="M12 2a7 7 0 0 0-4 12.7V17h8v-2.3A7 7 0 0 0 12 2z"/></svg>"#;
    const WARN_ICON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z"/><line x1="12" y1="9" x2="12" y2="13"/><line x1="12" y1="17" x2="12.01" y2="17"/></svg>"#;

    let rest = trimmed.strip_prefix('>')?.trim();
    match rest {
        "[!NOTE]" => Some(("note", "Note", INFO_ICON)),
        "[!TIP]" => Some(("tip", "Tip", TIP_ICON)),
        "[!IMPORTANT]" => Some(("note", "Important", INFO_ICON)),
        "[!WARNING]" => Some(("warning", "Warning", WARN_ICON)),
        "[!CAUTION]" => Some(("caution", "Caution", WARN_ICON)),
        _ => None,
    }
}

/// Verify that every local `href` / `src` inside generated book HTML files resolves to
/// an existing file in `book_dir`.
fn verify_generated_html(book_dir: &Path) -> Result<usize> {
    let mut html_files = Vec::new();
    collect_html_files(book_dir, &mut html_files)?;
    html_files.sort();

    let mut errors = Vec::new();
    for file in &html_files {
        // Skip copied sub-sites with independent routing (interactive atlas, rustdoc api, print).
        let rel = file.strip_prefix(book_dir).unwrap_or(file);
        if rel.starts_with("atlas") || rel.starts_with("api") || rel == Path::new("print.html") {
            continue;
        }
        let html = fs::read_to_string(file)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", file.display()))?;
        for target in extract_main_hrefs(&html) {
            if target.is_empty()
                || target.starts_with('#')
                || target.starts_with("http://")
                || target.starts_with("https://")
                || target.starts_with("mailto:")
                || target.starts_with("javascript:")
                || target.starts_with("data:")
            {
                continue;
            }
            let path_only = target.split('#').next().unwrap_or("");
            let path_only = path_only.split('?').next().unwrap_or("");
            if path_only.is_empty() {
                continue;
            }
            let base = file.parent().unwrap_or(book_dir);
            let candidate = base.join(path_only);
            if !candidate.exists() {
                errors.push(format!("{}: broken local target `{target}`", rel.display()));
            }
        }
    }

    if !errors.is_empty() {
        bail!(
            "generated book has broken local links:\n  {}",
            errors.join("\n  ")
        );
    }
    Ok(html_files.len())
}

fn collect_html_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", dir.display()))?
    {
        let entry = entry.into_diagnostic()?;
        let path = entry.path();
        if entry.file_type().into_diagnostic()?.is_dir() {
            collect_html_files(&path, out)?;
        } else if path.extension() == Some(OsStr::new("html")) {
            out.push(path);
        }
    }
    Ok(())
}

fn extract_main_hrefs(html: &str) -> Vec<&str> {
    let Some((_, after_main)) = html.split_once("<main>") else {
        return Vec::new();
    };
    let body = after_main
        .split_once("</main>")
        .map_or(after_main, |(inner, _)| inner);

    let mut targets = Vec::new();
    for attr in ["href=\"", "src=\""] {
        let mut cursor = body;
        while let Some((_, rest)) = cursor.split_once(attr) {
            if let Some((val, tail)) = rest.split_once('"') {
                targets.push(val);
                cursor = tail;
            } else {
                break;
            }
        }
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn strips_top_github_breadcrumb_only() {
        let src = "# Router\n\n[Documentation Hub](README.md) · [Project README](../README.md)\n\nIntro paragraph.\n";
        assert_eq!(strip_top_breadcrumb(src), "# Router\n\nIntro paragraph.\n");
    }

    #[test]
    fn rewrites_repo_links_and_preserves_book_links() {
        let chapters = BTreeSet::from([
            String::from("README.md"),
            String::from("router.md"),
            String::from("decisions/README.md"),
        ]);
        let src = "See [Router](router.md#commands), [Decisions](decisions/README.md), [Client](../crates/client/README.md#retry), [ADR](decisions/accepted/architecture/esp32.md), [Root](../README.md), and [Diagram](diagrams/d2/01.svg).\n";
        let got = rewrite_links(src, "dsl.md", &chapters);
        assert_eq!(
            got,
            "See [Router](router.md#commands), [Decisions](decisions/index.html), [Client](https://github.com/bondiano/relega/blob/main/crates/client/README.md#retry), [ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/esp32.md), [Root](index.html), and [Diagram](diagrams/d2/01.svg).\n"
        );
    }

    #[test]
    fn converts_github_alerts_to_callout_divs() {
        let src = "> [!WARNING]\n> Keep `BOT_TOKEN` out of logs.\n";
        let got = transform_github_alerts(src);
        assert!(got.contains("relega-callout relega-callout--warning"));
        assert!(got.contains("<span>Warning</span>"));
        assert!(got.contains("Keep `BOT_TOKEN` out of logs."));
    }
}
