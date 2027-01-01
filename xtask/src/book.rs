//! Bilingual Astro + Starlight documentation site builder (EN + RU + Atlas),
//! local preview server with file watcher, and full-document HTML/CSS asset verifier.
//!
//! Builds the static site from `website/` via Bun into `target/book/`:
//! - English landing & docs at `/relega/` and `/relega/docs/`.
//! - Russian landing & docs at `/relega/ru/` and `/relega/ru/docs/`.
//! - Bilingual Interactive Atlas at `/relega/atlas/` (EN) and `/relega/ru/atlas/` (RU).
//! - Optional workspace rustdoc API reference under `target/book/rustdoc/`.
//! - Verifies every local `href`, `src`, and CSS `url(...)` across the entire generated
//!   HTML/CSS tree (including `<head>` stylesheets, scripts, fonts, diagrams, and links).

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, SystemTime};

use miette::{IntoDiagnostic, Result, WrapErr, bail};

use crate::command;

const SITE_BASE: &str = "/relega";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BookLang {
    En,
    Ru,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BookMode {
    Build,
    Serve { port: u16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BookOptions {
    pub(super) mode: BookMode,
    pub(super) open: bool,
    pub(super) with_api: bool,
    pub(super) lang: Option<BookLang>,
}

pub(super) fn run(repo_root: &Path, opts: BookOptions) -> Result<()> {
    match opts.mode {
        BookMode::Serve { port } => serve_book(repo_root, opts, port),
        BookMode::Build => {
            let book_dir = build_book(repo_root, opts.with_api)?;
            if opts.open {
                let index = match opts.lang {
                    Some(BookLang::Ru) => book_dir.join("ru/index.html"),
                    Some(BookLang::En) | None => book_dir.join("index.html"),
                };
                open_in_browser(&index.to_string_lossy());
            }
            Ok(())
        }
    }
}

fn open_in_browser(target: &str) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = Command::new(opener).arg(target).status();
}

fn serve_book(repo_root: &Path, opts: BookOptions, port: u16) -> Result<()> {
    let book_dir = build_book(repo_root, opts.with_api)?;
    let listener = TcpListener::bind(("127.0.0.1", port))
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to bind local docs server on 127.0.0.1:{port}"))?;
    let bound_port = listener
        .local_addr()
        .into_diagnostic()
        .wrap_err("failed to query bound local address")?
        .port();

    let base_url = format!("http://127.0.0.1:{bound_port}{SITE_BASE}");
    println!("Serving bilingual Relega site from {}:", book_dir.display());
    println!("  English: {base_url}/  (Docs: {base_url}/docs/ · Atlas: {base_url}/atlas/)");
    println!("  Русский: {base_url}/ru/ (Доки: {base_url}/ru/docs/ · Атлас: {base_url}/ru/atlas/)");
    println!(
        "Watching website/src/, website/public/, website/astro.config.mjs, docs/diagrams/, docs/assets/ (Ctrl+C to stop)"
    );

    if opts.open {
        let target_url = match opts.lang {
            Some(BookLang::Ru) => format!("{base_url}/ru/"),
            Some(BookLang::En) | None => format!("{base_url}/"),
        };
        open_in_browser(&target_url);
    }

    let build_lock = Arc::new(RwLock::new(()));
    spawn_book_watcher(
        repo_root.to_path_buf(),
        opts.with_api,
        Arc::clone(&build_lock),
    );

    let shared_book_dir = Arc::new(book_dir);
    for incoming in listener.incoming() {
        let Ok(stream) = incoming else {
            continue;
        };
        let dir = Arc::clone(&shared_book_dir);
        let lock = Arc::clone(&build_lock);
        thread::spawn(move || {
            handle_http_connection(stream, &dir, &lock);
        });
    }
    Ok(())
}

fn spawn_book_watcher(repo_root: PathBuf, with_api: bool, build_lock: Arc<RwLock<()>>) {
    thread::spawn(move || {
        let mut last_snapshot = watch_fingerprint(&repo_root);
        loop {
            #[expect(
                clippy::disallowed_methods,
                reason = "dedicated synchronous file-watcher thread in non-async xtask CLI"
            )]
            thread::sleep(Duration::from_millis(750));
            let next_snapshot = watch_fingerprint(&repo_root);
            if next_snapshot == last_snapshot {
                continue;
            }
            last_snapshot = next_snapshot;
            let Ok(_write_guard) = build_lock.write() else {
                break;
            };
            match build_book(&repo_root, with_api) {
                Ok(_) => println!("Rebuilt bilingual Relega site after source change."),
                Err(err) => eprintln!("Site rebuild failed: {err:#}"),
            }
        }
    });
}

fn watch_fingerprint(repo_root: &Path) -> BTreeMap<PathBuf, (u64, Option<SystemTime>)> {
    let mut out = BTreeMap::new();
    for rel in [
        "website/astro.config.mjs",
        "website/package.json",
        "website/src",
        "website/public/fonts",
        "website/scripts",
        "docs/diagrams",
        "docs/assets",
        "crates/inspect-wire/src",
        "crates/observer/src",
        "crates/observer-wasm/src",
    ] {
        collect_watch_entries(&repo_root.join(rel), &mut out);
    }
    out
}

fn collect_watch_entries(path: &Path, out: &mut BTreeMap<PathBuf, (u64, Option<SystemTime>)>) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.is_file() {
        if is_ignored_watch_file(path) {
            return;
        }
        out.insert(path.to_path_buf(), (meta.len(), meta.modified().ok()));
        return;
    }
    if meta.is_dir()
        && let Ok(entries) = fs::read_dir(path)
    {
        for entry in entries.flatten() {
            collect_watch_entries(&entry.path(), out);
        }
    }
}

fn is_ignored_watch_file(path: &Path) -> bool {
    if let Some(name) = path.file_name().and_then(OsStr::to_str)
        && (name == ".DS_Store" || name.ends_with('~'))
    {
        return true;
    }
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("swp") || ext.eq_ignore_ascii_case("tmp"))
}

#[derive(Debug, PartialEq, Eq)]
enum ServeTarget {
    File(PathBuf),
    Redirect(String),
    NotFound(Option<PathBuf>),
}

fn handle_http_connection(mut stream: TcpStream, book_dir: &Path, build_lock: &RwLock<()>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let Some(head) = read_http_head(&mut stream) else {
        return;
    };
    let Some((method, raw_target)) = parse_request_line(&head) else {
        let _ = write_simple_response(&mut stream, "400 Bad Request", b"Bad Request\n", true);
        return;
    };

    let send_body = if method == "GET" {
        true
    } else if method == "HEAD" {
        false
    } else {
        let _ = stream.write_all(
            b"HTTP/1.1 405 Method Not Allowed\r\nAllow: GET, HEAD\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    };

    let path_only = raw_target
        .split_once('?')
        .map_or(raw_target, |(path, _)| path);
    let path_only = path_only
        .split_once('#')
        .map_or(path_only, |(path, _)| path);
    let Some(decoded_path) = percent_decode_path(path_only) else {
        let _ = write_simple_response(&mut stream, "400 Bad Request", b"Invalid path\n", send_body);
        return;
    };

    let Ok(_read_guard) = build_lock.read() else {
        return;
    };

    match resolve_serve_target(book_dir, &decoded_path) {
        ServeTarget::File(file_path) => match fs::read(&file_path) {
            Ok(bytes) => {
                let content_type = content_type_for(&file_path);
                let _ = write_http_response(&mut stream, "200 OK", content_type, &bytes, send_body);
            }
            Err(_) => {
                let _ = write_simple_response(
                    &mut stream,
                    "500 Internal Server Error",
                    b"Failed to read file\n",
                    send_body,
                );
            }
        },
        ServeTarget::Redirect(location) => {
            let header = format!(
                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(header.as_bytes());
        }
        ServeTarget::NotFound(fallback_page) => {
            if let Some(page) = fallback_page
                && let Ok(bytes) = fs::read(&page)
            {
                let _ = write_http_response(
                    &mut stream,
                    "404 Not Found",
                    "text/html; charset=utf-8",
                    &bytes,
                    send_body,
                );
            } else {
                let _ =
                    write_simple_response(&mut stream, "404 Not Found", b"Not Found\n", send_body);
            }
        }
    }
}

fn read_http_head(stream: &mut TcpStream) -> Option<String> {
    const MAX_HEAD_BYTES: usize = 8192;
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 1024];
    while buf.len() < MAX_HEAD_BYTES {
        let read = match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => return None,
        };
        let allowed = (MAX_HEAD_BYTES - buf.len()).min(read);
        buf.extend_from_slice(&chunk[..allowed]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    if buf.is_empty() {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn parse_request_line(head: &str) -> Option<(&str, &str)> {
    let first_line = head.lines().next()?;
    let mut parts = first_line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;
    let version = parts.next()?;
    if !version.starts_with("HTTP/") {
        return None;
    }
    Some((method, target))
}

fn percent_decode_path(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = decode_hex_nibble(bytes[i + 1])?;
            let lo = decode_hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn decode_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn resolve_serve_target(book_dir: &Path, request_path: &str) -> ServeTarget {
    if !request_path.starts_with('/') || request_path.contains('\0') || request_path.contains('\\')
    {
        return ServeTarget::NotFound(not_found_page(book_dir));
    }

    // Convenience redirects when opening http://127.0.0.1:<port>/ locally.
    if request_path == "/" || request_path == SITE_BASE {
        return ServeTarget::Redirect(format!("{SITE_BASE}/"));
    }
    if request_path == "/ru" || request_path == "/ru/" {
        return ServeTarget::Redirect(format!("{SITE_BASE}/ru/"));
    }

    let site_prefix = format!("{SITE_BASE}/");
    let rel_path = request_path
        .strip_prefix(&site_prefix)
        .unwrap_or_else(|| request_path.trim_start_matches('/'));

    let mut candidate = book_dir.to_path_buf();
    for segment in rel_path.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return ServeTarget::NotFound(not_found_page(book_dir));
        }
        candidate.push(segment);
    }

    if candidate.is_dir() {
        if !request_path.ends_with('/') {
            return ServeTarget::Redirect(format!("{request_path}/"));
        }
        let index = candidate.join("index.html");
        if is_inside_root(book_dir, &index) && index.is_file() {
            return ServeTarget::File(index);
        }
        let api_index = candidate.join("relega/index.html");
        if (request_path == "/api/" || request_path == format!("{SITE_BASE}/api/"))
            && is_inside_root(book_dir, &api_index)
            && api_index.is_file()
        {
            return ServeTarget::Redirect(format!("{SITE_BASE}/api/relega/index.html"));
        }
        return ServeTarget::NotFound(not_found_page(book_dir));
    }

    if candidate.is_file() && is_inside_root(book_dir, &candidate) {
        return ServeTarget::File(candidate);
    }

    ServeTarget::NotFound(not_found_page(book_dir))
}

fn is_inside_root(root: &Path, candidate: &Path) -> bool {
    let Ok(canon_root) = fs::canonicalize(root) else {
        return false;
    };
    let Ok(canon_candidate) = fs::canonicalize(candidate) else {
        return false;
    };
    canon_candidate.starts_with(&canon_root)
}

fn not_found_page(book_dir: &Path) -> Option<PathBuf> {
    let fallback = book_dir.join("404.html");
    if fallback.is_file() {
        Some(fallback)
    } else {
        None
    }
}

fn content_type_for(path: &Path) -> &'static str {
    let Some(ext) = path.extension().and_then(OsStr::to_str) else {
        return "application/octet-stream";
    };
    if ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm") {
        "text/html; charset=utf-8"
    } else if ext.eq_ignore_ascii_case("css") {
        "text/css; charset=utf-8"
    } else if ext.eq_ignore_ascii_case("js") || ext.eq_ignore_ascii_case("mjs") {
        "application/javascript; charset=utf-8"
    } else if ext.eq_ignore_ascii_case("json") {
        "application/json; charset=utf-8"
    } else if ext.eq_ignore_ascii_case("xml") {
        "application/xml; charset=utf-8"
    } else if ext.eq_ignore_ascii_case("svg") {
        "image/svg+xml"
    } else if ext.eq_ignore_ascii_case("png") {
        "image/png"
    } else if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
        "image/jpeg"
    } else if ext.eq_ignore_ascii_case("webp") {
        "image/webp"
    } else if ext.eq_ignore_ascii_case("ico") {
        "image/x-icon"
    } else if ext.eq_ignore_ascii_case("woff2") {
        "font/woff2"
    } else if ext.eq_ignore_ascii_case("woff") {
        "font/woff"
    } else if ext.eq_ignore_ascii_case("ttf") {
        "font/ttf"
    } else if ext.eq_ignore_ascii_case("wasm") {
        "application/wasm"
    } else if ext.eq_ignore_ascii_case("pf_meta")
        || ext.eq_ignore_ascii_case("pf_index")
        || ext.eq_ignore_ascii_case("pf_fragment")
        || ext.eq_ignore_ascii_case("pagefind")
    {
        "application/octet-stream"
    } else if ext.eq_ignore_ascii_case("txt")
        || ext.eq_ignore_ascii_case("md")
        || ext.eq_ignore_ascii_case("d2")
        || ext.eq_ignore_ascii_case("dot")
    {
        "text/plain; charset=utf-8"
    } else {
        "application/octet-stream"
    }
}

fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    send_body: bool,
) -> io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    if send_body {
        stream.write_all(body)?;
    }
    Ok(())
}

fn write_simple_response(
    stream: &mut TcpStream,
    status: &str,
    body: &[u8],
    send_body: bool,
) -> io::Result<()> {
    write_http_response(stream, status, "text/plain; charset=utf-8", body, send_body)
}

fn build_book(repo_root: &Path, with_api: bool) -> Result<PathBuf> {
    let website_dir = repo_root.join("website");
    let dist_dir = website_dir.join("dist");
    let book_dir = repo_root.join("target/book");

    // 1. Build the live browser WebAssembly bundle for `/course/observer/` (`relega-observer-wasm`).
    build_observer_wasm(repo_root, &website_dir)?;

    // 2. Install JS dependencies via Bun when `website/node_modules` is absent.
    if !website_dir.join("node_modules").exists() {
        run_bun(&website_dir, &["install", "--frozen-lockfile"])?;
    }

    // 3. Build the bilingual Astro + Starlight site + Pagefind index + redirects.
    run_bun(&website_dir, &["run", "build"])?;

    // 3. Copy `website/dist/` cleanly into `target/book/`.
    if book_dir.exists() {
        fs::remove_dir_all(&book_dir)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to clean {}", book_dir.display()))?;
    }
    copy_dir_recursive(&dist_dir, &book_dir)?;

    // 4. Optionally bundle raw cargo rustdoc under `target/book/rustdoc/`
    //    (our native Braun/Ulm workspace API explorer ships at `target/book/api/` & `ru/api/`).
    if with_api {
        build_and_copy_api_docs(repo_root, &book_dir)?;
    }

    // 5. Ensure `.nojekyll` is present for GitHub Pages `_astro/`, `pagefind/`, and rustdoc.
    let nojekyll = book_dir.join(".nojekyll");
    fs::write(&nojekyll, "")
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to write {}", nojekyll.display()))?;

    // 6. Verify every local HTML link/asset and CSS url() across the entire generated site.
    let (html_count, css_count) = verify_generated_site(&book_dir, with_api)?;
    println!(
        "Bilingual site built at {} ({html_count} HTML pages + {css_count} CSS files verified across EN + RU + Atlas, 0 broken local links or assets)",
        book_dir.display()
    );
    Ok(book_dir)
}

fn build_observer_wasm(repo_root: &Path, website_dir: &Path) -> Result<()> {
    let build_status = command()
        .args([
            "build",
            "--release",
            "--locked",
            "--target",
            "wasm32-unknown-unknown",
            "-p",
            "relega-observer-wasm",
        ])
        .status()
        .into_diagnostic()
        .wrap_err(
            "failed to build relega-observer-wasm — ensure `rustup target add wasm32-unknown-unknown` is installed",
        )?;
    if !build_status.success() {
        bail!(
            "cargo build --target wasm32-unknown-unknown -p relega-observer-wasm failed ({build_status})"
        );
    }

    let wasm_bin =
        repo_root.join("target/wasm32-unknown-unknown/release/relega_observer_wasm.wasm");
    let out_dir = website_dir.join("public/wasm/observer");
    if out_dir.exists() {
        fs::remove_dir_all(&out_dir)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to clean {}", out_dir.display()))?;
    }
    fs::create_dir_all(&out_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to create {}", out_dir.display()))?;

    let bindgen_status = Command::new("wasm-bindgen")
        .args(["--target", "web", "--no-typescript", "--out-dir"])
        .arg(&out_dir)
        .arg(&wasm_bin)
        .status()
        .into_diagnostic()
        .wrap_err(
            "failed to run `wasm-bindgen` — install `wasm-bindgen-cli` matching Cargo.lock's wasm-bindgen version",
        )?;
    if !bindgen_status.success() {
        bail!("wasm-bindgen failed ({bindgen_status})");
    }
    Ok(())
}

fn run_bun(website_dir: &Path, args: &[&str]) -> Result<()> {
    let status = Command::new("bun")
        .current_dir(website_dir)
        .args(args)
        .status()
        .into_diagnostic()
        .wrap_err("failed to run `bun` — install Bun from https://bun.sh")?;
    if !status.success() {
        bail!(
            "bun {} in {} exited with {status}",
            args.join(" "),
            website_dir.display()
        );
    }
    Ok(())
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
    let dst_rustdoc = book_dir.join("rustdoc");
    if dst_rustdoc.exists() {
        fs::remove_dir_all(&dst_rustdoc)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to clean {}", dst_rustdoc.display()))?;
    }
    copy_dir_recursive(&src_doc, &dst_rustdoc)?;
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

/// Verify that every local `href` / `src` across ALL generated HTML files (including
/// `<head>` stylesheets, scripts, icons, images, and navigation links) and every
/// `url(...)` inside generated CSS files resolves to an existing file in `book_dir`.
fn verify_generated_site(book_dir: &Path, with_api: bool) -> Result<(usize, usize)> {
    let mut html_files = Vec::new();
    let mut css_files = Vec::new();
    collect_site_files(book_dir, &mut html_files, &mut css_files)?;
    html_files.sort();
    css_files.sort();

    let mut errors = Vec::new();
    let mut checked_html = 0_usize;
    for file in &html_files {
        let rel = file.strip_prefix(book_dir).unwrap_or(file);
        if rel.starts_with("rustdoc") {
            continue;
        }
        checked_html += 1;
        let html = fs::read_to_string(file)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", file.display()))?;
        for target in extract_all_html_targets(&html) {
            if let Some(msg) = check_local_target(book_dir, file, target, with_api) {
                errors.push(format!("{}: {msg}", rel.display()));
            }
        }
    }

    let mut checked_css = 0_usize;
    for file in &css_files {
        let rel = file.strip_prefix(book_dir).unwrap_or(file);
        if rel.starts_with("rustdoc") || rel.starts_with("pagefind") {
            continue;
        }
        checked_css += 1;
        let css = fs::read_to_string(file)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to read {}", file.display()))?;
        for target in extract_css_urls(&css) {
            if let Some(msg) = check_local_target(book_dir, file, target, with_api) {
                errors.push(format!("{}: {msg}", rel.display()));
            }
        }
    }

    if !errors.is_empty() {
        bail!(
            "generated site has broken local links or assets ({} errors):\n  {}",
            errors.len(),
            errors.join("\n  ")
        );
    }
    Ok((checked_html, checked_css))
}

fn check_local_target(
    book_dir: &Path,
    source_file: &Path,
    raw_target: &str,
    with_api: bool,
) -> Option<String> {
    let target = raw_target.trim();
    if target.is_empty()
        || target.starts_with('#')
        || target.starts_with("http://")
        || target.starts_with("https://")
        || target.starts_with("mailto:")
        || target.starts_with("javascript:")
        || target.starts_with("data:")
    {
        return None;
    }

    let path_only = target.split('#').next().unwrap_or("");
    let path_only = path_only.split('?').next().unwrap_or("");
    if path_only.is_empty() {
        return None;
    }

    let candidate = if let Some(abs) = path_only.strip_prefix('/') {
        let site_prefix = SITE_BASE.trim_start_matches('/');
        let Some(under_base) = abs
            .strip_prefix(&format!("{site_prefix}/"))
            .or_else(|| (abs == site_prefix).then_some(""))
        else {
            return Some(format!(
                "absolute target `{target}` escapes site base `{SITE_BASE}/`"
            ));
        };
        if !with_api && (under_base == "rustdoc" || under_base.starts_with("rustdoc/")) {
            return None;
        }
        book_dir.join(under_base)
    } else {
        let base = source_file.parent().unwrap_or(book_dir);
        base.join(path_only)
    };

    let exists = if candidate.is_dir() {
        candidate.join("index.html").is_file()
    } else {
        candidate.is_file()
    };

    if exists {
        None
    } else {
        Some(format!("broken local target `{target}`"))
    }
}

fn collect_site_files(
    dir: &Path,
    html_out: &mut Vec<PathBuf>,
    css_out: &mut Vec<PathBuf>,
) -> Result<()> {
    for entry in fs::read_dir(dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read {}", dir.display()))?
    {
        let entry = entry.into_diagnostic()?;
        let path = entry.path();
        if entry.file_type().into_diagnostic()?.is_dir() {
            collect_site_files(&path, html_out, css_out)?;
        } else if path.extension() == Some(OsStr::new("html")) {
            html_out.push(path);
        } else if path.extension() == Some(OsStr::new("css")) {
            css_out.push(path);
        }
    }
    Ok(())
}

/// Extract every `href="..."` and `src="..."` across the full HTML document,
/// skipping `<script>...</script>` inline blocks where JS string templates may live.
fn extract_all_html_targets(html: &str) -> Vec<&str> {
    let mut targets = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        // Skip inline <script ...>...</script> bodies while still checking <script src="...">.
        if html[i..].starts_with("<script") {
            if let Some(tag_end) = html[i..].find('>') {
                let open_tag = &html[i..=i + tag_end];
                extract_attrs_from_fragment(open_tag, &mut targets);
                i += tag_end + 1;
                if let Some(close_rel) = html[i..].find("</script>") {
                    i += close_rel + "</script>".len();
                    continue;
                }
            }
            break;
        }
        if let Some(next_script) = html[i..].find("<script") {
            extract_attrs_from_fragment(&html[i..i + next_script], &mut targets);
            i += next_script;
        } else {
            extract_attrs_from_fragment(&html[i..], &mut targets);
            break;
        }
    }
    targets
}

fn extract_attrs_from_fragment<'a>(fragment: &'a str, out: &mut Vec<&'a str>) {
    for attr in ["href=\"", "src=\""] {
        let mut cursor = fragment;
        while let Some((before, rest)) = cursor.split_once(attr) {
            // Avoid matching `data-href="` or `data-src="` or `foo-src="`.
            let valid_boundary = before.as_bytes().last().is_none_or(u8::is_ascii_whitespace);
            if let Some((val, tail)) = rest.split_once('"') {
                if valid_boundary {
                    out.push(val);
                }
                cursor = tail;
            } else {
                break;
            }
        }
    }
}

fn extract_css_urls(css: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut cursor = css;
    while let Some((_, rest)) = cursor.split_once("url(") {
        let Some((raw_inner, tail)) = rest.split_once(')') else {
            break;
        };
        let cleaned = raw_inner.trim().trim_matches('"').trim_matches('\'');
        if !cleaned.is_empty() {
            out.push(cleaned);
        }
        cursor = tail;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::process;

    use pretty_assertions::assert_eq;

    #[test]
    fn guides_have_matching_examples_and_setup_commands() {
        use std::collections::BTreeMap;
        use std::ffi::OsString;

        fn examples(dir: &Path) -> BTreeMap<OsString, Vec<String>> {
            let mut guides = BTreeMap::new();
            for entry in fs::read_dir(dir).expect("read guide directory") {
                let entry = entry.expect("read guide entry");
                let path = entry.path();
                if !matches!(
                    path.extension().and_then(|s| s.to_str()),
                    Some("md" | "mdx")
                ) {
                    continue;
                }
                let source = fs::read_to_string(&path).expect("read guide");
                let mut blocks = Vec::new();
                let mut setup = false;
                for line in source.lines().map(str::trim) {
                    if let Some(fence) = line.strip_prefix("```") {
                        // Code samples can contain localized strings, but setup must be identical.
                        setup = matches!(fence, "sh" | "toml");
                        blocks.push(line.to_owned());
                    } else if setup && !line.is_empty() && !line.starts_with('#') {
                        blocks.push(line.to_owned());
                    }
                }
                guides.insert(entry.file_name(), blocks);
            }
            guides
        }

        let content = Path::new(env!("CARGO_MANIFEST_DIR")).join("../website/src/content/docs");
        assert_eq!(
            examples(&content.join("docs")),
            examples(&content.join("ru/docs"))
        );
    }

    #[test]
    fn decodes_percent_encoded_paths_and_rejects_malformed_hex() {
        assert_eq!(
            percent_decode_path("/relega/ru/index.html").as_deref(),
            Some("/relega/ru/index.html")
        );
        assert_eq!(
            percent_decode_path("/relega/assets/my%20file.svg").as_deref(),
            Some("/relega/assets/my file.svg")
        );
        assert_eq!(percent_decode_path("/bad%2"), None);
        assert_eq!(percent_decode_path("/bad%ZZ"), None);
    }

    #[test]
    fn resolves_bilingual_base_routes_redirects_and_blocks_traversal() {
        let root = env::temp_dir().join(format!("relega-book-serve-test-{}", process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("ru/docs/router")).expect("create ru router dir");
        fs::create_dir_all(root.join("atlas")).expect("create atlas dir");
        fs::create_dir_all(root.join("api/relega")).expect("create api dir");
        fs::write(root.join("index.html"), "en").expect("write en index");
        fs::write(root.join("404.html"), "404").expect("write 404");
        fs::write(root.join("ru/docs/router/index.html"), "ru router").expect("write ru router");
        fs::write(root.join("atlas/index.html"), "atlas").expect("write atlas");
        fs::write(root.join("api/relega/index.html"), "api").expect("write api index");

        assert_eq!(
            resolve_serve_target(&root, "/"),
            ServeTarget::Redirect(String::from("/relega/"))
        );
        assert_eq!(
            resolve_serve_target(&root, "/relega/"),
            ServeTarget::File(root.join("index.html"))
        );
        assert_eq!(
            resolve_serve_target(&root, "/relega/ru/docs/router"),
            ServeTarget::Redirect(String::from("/relega/ru/docs/router/"))
        );
        assert_eq!(
            resolve_serve_target(&root, "/relega/ru/docs/router/"),
            ServeTarget::File(root.join("ru/docs/router/index.html"))
        );
        assert_eq!(
            resolve_serve_target(&root, "/relega/atlas/index.html"),
            ServeTarget::File(root.join("atlas/index.html"))
        );
        assert_eq!(
            resolve_serve_target(&root, "/relega/api/"),
            ServeTarget::Redirect(String::from("/relega/api/relega/index.html"))
        );
        assert_eq!(
            resolve_serve_target(&root, "/relega/../Cargo.toml"),
            ServeTarget::NotFound(Some(root.join("404.html")))
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn catches_broken_head_stylesheets_and_css_font_urls() {
        let root = env::temp_dir().join(format!("relega-book-verify-test-{}", process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("_astro")).expect("create _astro");
        fs::create_dir_all(root.join("fonts")).expect("create fonts");
        fs::create_dir_all(root.join("ru")).expect("create ru");
        fs::write(root.join("fonts/manrope.woff2"), "font").expect("write font");
        fs::write(
            root.join("_astro/site.css"),
            "@font-face{src:url(/relega/fonts/manrope.woff2)}",
        )
        .expect("write css");
        fs::write(
            root.join("index.html"),
            "<html><head><link rel=\"stylesheet\" href=\"/relega/_astro/site.css\"></head><body><a href=\"/relega/rustdoc/relega/index.html\">API</a></body></html>",
        )
        .expect("write ok html");

        let (html_n, css_n) = verify_generated_site(&root, false).expect("valid site passes");
        assert_eq!((html_n, css_n), (1, 1));

        // Simulate the historical RU bug where a stylesheet path escaped `/relega/`.
        fs::write(
            root.join("ru/index.html"),
            "<html><head><link rel=\"stylesheet\" href=\"../../.config/mdbook/relega.css\"></head></html>",
        )
        .expect("write broken ru html");
        assert!(verify_generated_site(&root, false).is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
