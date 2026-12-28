//! Bilingual `mdBook` documentation site builder (EN + RU), HTML link verifier,
//! and built-in preprocessor.
//!
//! Keeps Markdown files in `docs/` (English) and `docs/ru/` (Russian) directly
//! browsable on GitHub while generating a unified static site under `target/book/`:
//! - English edition at `target/book/` (`book.toml`, `src = "docs"`).
//! - Russian edition at `target/book/ru/` (`docs/ru/book.toml`, `src = "."`).
//! - Strips raw GitHub breadcrumb bars right below `# Title`.
//! - Converts GitHub alert blockquotes (`> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`,
//!   `> [!WARNING]`, `> [!CAUTION]`) into localized `.relega-callout` blocks.
//! - Rewrites `README.md` chapters to `index.html`, preserves shared static assets
//!   (`diagrams/`, `assets/`, `atlas/`), and rewrites links escaping `docs/` (or
//!   unlisted `.md` files such as individual ADRs) to canonical GitHub URLs.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, SystemTime};

use miette::{IntoDiagnostic, Result, WrapErr, bail};
use serde_json::Value;

use crate::command;

const GITHUB_BLOB_BASE: &str = "https://github.com/bondiano/relega/blob/main/";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BookLang {
    En,
    Ru,
}

impl BookLang {
    fn from_code(code: &str) -> Self {
        if code.eq_ignore_ascii_case("ru") {
            Self::Ru
        } else {
            Self::En
        }
    }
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
    let exe = env::current_exe()
        .into_diagnostic()
        .wrap_err("failed to resolve current xtask executable path")?;
    let preprocessor_cmd = format!("{} book-preprocess", shell_quote(&exe));

    match opts.mode {
        BookMode::Serve { port } => serve_book(repo_root, &preprocessor_cmd, opts, port),
        BookMode::Build => {
            let book_dir = build_book(repo_root, &preprocessor_cmd, opts.with_api)?;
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

fn serve_book(
    repo_root: &Path,
    preprocessor_cmd: &str,
    opts: BookOptions,
    port: u16,
) -> Result<()> {
    let book_dir = build_book(repo_root, preprocessor_cmd, opts.with_api)?;
    let listener = TcpListener::bind(("127.0.0.1", port))
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to bind local docs server on 127.0.0.1:{port}"))?;
    let bound_port = listener
        .local_addr()
        .into_diagnostic()
        .wrap_err("failed to query bound local address")?
        .port();

    let base_url = format!("http://127.0.0.1:{bound_port}");
    println!("Serving bilingual Relega book from {}:", book_dir.display());
    println!("  English: {base_url}/");
    println!("  Русский: {base_url}/ru/");
    println!(
        "Watching book.toml, docs/, .config/mdbook/, .config/mdbook-ru/ for changes (Ctrl+C to stop)"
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
        preprocessor_cmd.to_owned(),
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

fn spawn_book_watcher(
    repo_root: PathBuf,
    preprocessor_cmd: String,
    with_api: bool,
    build_lock: Arc<RwLock<()>>,
) {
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
            match build_book(&repo_root, &preprocessor_cmd, with_api) {
                Ok(_) => println!("Rebuilt bilingual book after source change."),
                Err(err) => eprintln!("Book rebuild failed: {err:#}"),
            }
        }
    });
}

fn watch_fingerprint(repo_root: &Path) -> BTreeMap<PathBuf, (u64, Option<SystemTime>)> {
    let mut out = BTreeMap::new();
    for rel in ["book.toml", "docs", ".config/mdbook", ".config/mdbook-ru"] {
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
        return ServeTarget::NotFound(not_found_page(book_dir, request_path));
    }

    let trimmed = request_path.trim_start_matches('/');
    let mut candidate = book_dir.to_path_buf();
    for segment in trimmed.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return ServeTarget::NotFound(not_found_page(book_dir, request_path));
        }
        candidate.push(segment);
    }

    if candidate.is_dir() {
        if request_path != "/" && !request_path.ends_with('/') {
            return ServeTarget::Redirect(format!("{request_path}/"));
        }
        let index = candidate.join("index.html");
        if is_inside_root(book_dir, &index) && index.is_file() {
            return ServeTarget::File(index);
        }
        let api_index = candidate.join("relega/index.html");
        if request_path == "/api/" && is_inside_root(book_dir, &api_index) && api_index.is_file() {
            return ServeTarget::Redirect(String::from("/api/relega/index.html"));
        }
        return ServeTarget::NotFound(not_found_page(book_dir, request_path));
    }

    if candidate.is_file() && is_inside_root(book_dir, &candidate) {
        return ServeTarget::File(candidate);
    }

    ServeTarget::NotFound(not_found_page(book_dir, request_path))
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

fn not_found_page(book_dir: &Path, request_path: &str) -> Option<PathBuf> {
    if request_path == "/ru" || request_path.starts_with("/ru/") {
        let ru_404 = book_dir.join("ru/404.html");
        if ru_404.is_file() {
            return Some(ru_404);
        }
    }
    let en_404 = book_dir.join("404.html");
    if en_404.is_file() { Some(en_404) } else { None }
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

fn build_book(repo_root: &Path, preprocessor_cmd: &str, with_api: bool) -> Result<PathBuf> {
    let book_dir = repo_root.join("target/book");
    let ru_dir = repo_root.join("docs/ru");

    // 1. Build English edition into `target/book/`.
    run_mdbook_build(repo_root, preprocessor_cmd)?;

    // Remove any non-`.md` files copied from `docs/ru/` into `target/book/ru/` before
    // building the dedicated Russian edition cleanly into `target/book/ru/`.
    let ru_out = book_dir.join("ru");
    if ru_out.exists() {
        fs::remove_dir_all(&ru_out)
            .into_diagnostic()
            .wrap_err_with(|| format!("failed to clean {}", ru_out.display()))?;
    }

    // 2. Build Russian edition into `target/book/ru/` when `docs/ru/book.toml` exists.
    if ru_dir.join("book.toml").exists() {
        run_mdbook_build(&ru_dir, preprocessor_cmd)?;
    }

    // 3. Optionally bundle workspace rustdoc API reference under `target/book/api/`.
    if with_api {
        build_and_copy_api_docs(repo_root, &book_dir)?;
    }

    // 4. Write `.nojekyll` so GitHub Pages serves underscore-prefixed rustdoc/search assets verbatim.
    let nojekyll = book_dir.join(".nojekyll");
    fs::write(&nojekyll, "")
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to write {}", nojekyll.display()))?;

    // 5. Verify every local link and image across both EN and RU generated HTML pages.
    let checked = verify_generated_html(&book_dir)?;
    println!(
        "Bilingual book built at {} ({checked} HTML pages verified across EN + RU, 0 broken local links)",
        book_dir.display()
    );
    Ok(book_dir)
}

fn run_mdbook_build(book_root: &Path, preprocessor_cmd: &str) -> Result<()> {
    let status = Command::new("mdbook")
        .current_dir(book_root)
        .env("MDBOOK_PREPROCESSOR__RELEGA__COMMAND", preprocessor_cmd)
        .arg("build")
        .status()
        .into_diagnostic()
        .wrap_err("failed to run `mdbook build` — install mdBook with `cargo install mdbook`")?;
    if !status.success() {
        bail!(
            "mdbook build in {} exited with {status}",
            book_root.display()
        );
    }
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

    let context = items.remove(0);
    let mut book = items.remove(0);

    let lang = context
        .pointer("/config/book/language")
        .and_then(Value::as_str)
        .map_or(BookLang::En, BookLang::from_code);
    let book_src_rel = resolve_book_src_rel(&context);

    let mut chapter_paths = BTreeSet::new();
    collect_chapter_paths(&book, &mut chapter_paths);
    transform_book(&mut book, &book_src_rel, lang, &chapter_paths);

    let out = serde_json::to_string(&book)
        .into_diagnostic()
        .wrap_err("failed to serialize preprocessed mdBook JSON")?;
    io::stdout()
        .write_all(out.as_bytes())
        .into_diagnostic()
        .wrap_err("failed to write preprocessed mdBook JSON")?;
    Ok(ExitCode::SUCCESS)
}

/// Determine the book's source directory relative to the git repository root
/// (`"docs"` for English, `"docs/ru"` for Russian).
fn resolve_book_src_rel(context: &Value) -> PathBuf {
    let repo_root = crate::root();
    let root_path = context
        .get("root")
        .and_then(Value::as_str)
        .map_or_else(|| repo_root.to_path_buf(), PathBuf::from);
    let src_cfg = context
        .pointer("/config/book/src")
        .and_then(Value::as_str)
        .unwrap_or("src");
    let joined = root_path.join(src_cfg);
    let canon_repo = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let canon_src = fs::canonicalize(&joined).unwrap_or(joined);
    canon_src
        .strip_prefix(&canon_repo)
        .map_or_else(|_| PathBuf::from("docs"), Path::to_path_buf)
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

fn transform_book(
    book: &mut Value,
    book_src_rel: &Path,
    lang: BookLang,
    chapter_paths: &BTreeSet<String>,
) {
    let Some(sections) = book.get_mut("sections").and_then(Value::as_array_mut) else {
        return;
    };
    for section in sections {
        transform_section(section, book_src_rel, lang, chapter_paths);
    }
}

fn transform_section(
    section: &mut Value,
    book_src_rel: &Path,
    lang: BookLang,
    chapter_paths: &BTreeSet<String>,
) {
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
        let transformed = preprocess_markdown(content, path, book_src_rel, lang, chapter_paths);
        if let Some(slot) = chapter.get_mut("content") {
            *slot = Value::String(transformed);
        }
    }
    if let Some(sub_items) = chapter.get_mut("sub_items").and_then(Value::as_array_mut) {
        for sub in sub_items {
            transform_section(sub, book_src_rel, lang, chapter_paths);
        }
    }
}

fn normalize_slashes(raw: &str) -> String {
    raw.replace('\\', "/")
}

fn preprocess_markdown(
    markdown: &str,
    chapter_path: &str,
    book_src_rel: &Path,
    lang: BookLang,
    chapter_paths: &BTreeSet<String>,
) -> String {
    let without_nav = strip_top_breadcrumb(markdown);
    let with_links = rewrite_links(&without_nav, chapter_path, book_src_rel, chapter_paths);
    transform_github_alerts(&with_links, lang)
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
            if i + 1 < lines.len() && lines[i + 1].trim().is_empty() {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if seen_h1 && !trimmed.is_empty() {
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

fn rewrite_links(
    markdown: &str,
    chapter_path: &str,
    book_src_rel: &Path,
    chapter_paths: &BTreeSet<String>,
) -> String {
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
        rewrite_links_in_line(line, chapter_path, book_src_rel, chapter_paths, &mut out);
    }

    out
}

fn rewrite_links_in_line(
    line: &str,
    chapter_path: &str,
    book_src_rel: &Path,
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
            let rewritten = rewrite_target(target, chapter_path, book_src_rel, chapter_paths);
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

fn rewrite_target(
    target: &str,
    chapter_path: &str,
    book_src_rel: &Path,
    chapter_paths: &BTreeSet<String>,
) -> String {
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

    let chapter_full = book_src_rel.join(chapter_path);
    let chapter_dir = chapter_full
        .parent()
        .map_or_else(|| book_src_rel.to_path_buf(), Path::to_path_buf);
    let resolved = normalize_rel_path(&chapter_dir.join(raw_path));
    let Some(repo_rel) = resolved else {
        return target.to_owned();
    };
    let repo_rel_str = normalize_slashes(&repo_rel.to_string_lossy());

    // Link to repository root README.md -> current edition's `index.html`.
    if repo_rel_str == "README.md" {
        let depth = Path::new(chapter_path)
            .parent()
            .map_or(0, |p| p.components().count());
        let mut back = String::new();
        for _ in 0..depth {
            back.push_str("../");
        }
        back.push_str("index.html");
        return back;
    }

    let is_md = Path::new(&repo_rel_str)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));

    // Link to another chapter inside THIS language edition's `SUMMARY.md`.
    let src_prefix = format!("{}/", normalize_slashes(&book_src_rel.to_string_lossy()));
    if is_md
        && let Some(in_edition) = repo_rel_str.strip_prefix(&src_prefix)
        && chapter_paths.contains(in_edition)
    {
        if let Some(rewritten_readme) = rewrite_readme_to_index(raw_path, anchor) {
            return rewritten_readme;
        }
        return target.to_owned();
    }

    // Link to shared non-Markdown assets under `docs/` (`diagrams/`, `assets/`, `atlas/`):
    // both EN (`target/book/`) and RU (`target/book/ru/`) resolve these directly on disk.
    if !is_md && repo_rel_str.starts_with("docs/") {
        return target.to_owned();
    }

    // Anything outside `docs/` or an unlisted `.md` (such as individual ADRs under
    // `docs/decisions/accepted/...`) rewrites to canonical GitHub blob URLs.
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
/// `> [!WARNING]`, `> [!CAUTION]`) into styled, localized `.relega-callout` HTML blocks.
fn transform_github_alerts(markdown: &str, lang: BookLang) -> String {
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
        if !in_fence && let Some((kind, title, icon)) = parse_alert_header(trimmed, lang) {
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

fn parse_alert_header(
    trimmed: &str,
    lang: BookLang,
) -> Option<(&'static str, &'static str, &'static str)> {
    const INFO_ICON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="10"/><line x1="12" y1="16" x2="12" y2="12"/><line x1="12" y1="8" x2="12.01" y2="8"/></svg>"#;
    const TIP_ICON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 18h6"/><path d="M10 22h4"/><path d="M12 2a7 7 0 0 0-4 12.7V17h8v-2.3A7 7 0 0 0 12 2z"/></svg>"#;
    const WARN_ICON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z"/><line x1="12" y1="9" x2="12" y2="13"/><line x1="12" y1="17" x2="12.01" y2="17"/></svg>"#;

    let rest = trimmed.strip_prefix('>')?.trim();
    match (rest, lang) {
        ("[!NOTE]", BookLang::En) => Some(("note", "Note", INFO_ICON)),
        ("[!NOTE]", BookLang::Ru) => Some(("note", "Примечание", INFO_ICON)),
        ("[!TIP]", BookLang::En) => Some(("tip", "Tip", TIP_ICON)),
        ("[!TIP]", BookLang::Ru) => Some(("tip", "Совет", TIP_ICON)),
        ("[!IMPORTANT]", BookLang::En) => Some(("note", "Important", INFO_ICON)),
        ("[!IMPORTANT]", BookLang::Ru) => Some(("note", "Важно", INFO_ICON)),
        ("[!WARNING]", BookLang::En) => Some(("warning", "Warning", WARN_ICON)),
        ("[!WARNING]", BookLang::Ru) => Some(("warning", "Предупреждение", WARN_ICON)),
        ("[!CAUTION]", BookLang::En) => Some(("caution", "Caution", WARN_ICON)),
        ("[!CAUTION]", BookLang::Ru) => Some(("caution", "Осторожно", WARN_ICON)),
        _ => None,
    }
}

/// Verify that every local `href` / `src` inside generated book HTML files (both EN
/// and RU) resolves to an existing file in `book_dir`.
fn verify_generated_html(book_dir: &Path) -> Result<usize> {
    let mut html_files = Vec::new();
    collect_html_files(book_dir, &mut html_files)?;
    html_files.sort();

    let mut errors = Vec::new();
    let mut verified_count = 0_usize;
    for file in &html_files {
        let rel = file.strip_prefix(book_dir).unwrap_or(file);
        if rel.starts_with("atlas")
            || rel.starts_with("api")
            || rel == Path::new("print.html")
            || rel == Path::new("ru/print.html")
            || rel == Path::new("404.html")
            || rel == Path::new("ru/404.html")
        {
            continue;
        }
        verified_count += 1;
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
    Ok(verified_count)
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
    use std::process;

    use pretty_assertions::assert_eq;

    #[test]
    fn strips_top_github_breadcrumb_only() {
        let src = "# Router\n\n[Documentation Hub](README.md) · [Project README](../README.md)\n\nIntro paragraph.\n";
        assert_eq!(strip_top_breadcrumb(src), "# Router\n\nIntro paragraph.\n");
    }

    #[test]
    fn rewrites_repo_links_and_preserves_book_links_for_en_and_ru() {
        let chapters = BTreeSet::from([
            String::from("README.md"),
            String::from("router.md"),
            String::from("decisions/README.md"),
        ]);

        let en_src = "See [Router](router.md#commands), [Decisions](decisions/README.md), [Client](../crates/telegram-client/README.md#retry), [ADR](decisions/accepted/architecture/esp32.md), [Root](../README.md), and [Diagram](diagrams/d2/01.svg).\n";
        let en_got = rewrite_links(en_src, "dsl.md", Path::new("docs"), &chapters);
        assert_eq!(
            en_got,
            "See [Router](router.md#commands), [Decisions](decisions/index.html), [Client](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md#retry), [ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/esp32.md), [Root](index.html), and [Diagram](diagrams/d2/01.svg).\n"
        );

        let ru_src = "См. [Роутер](router.md), [ADR](../decisions/accepted/architecture/esp32.md), [Клиент](../../crates/telegram-client/README.md), [Корень](../../README.md) и [Схема](../diagrams/d2/08.svg).\n";
        let ru_got = rewrite_links(ru_src, "dsl.md", Path::new("docs/ru"), &chapters);
        assert_eq!(
            ru_got,
            "См. [Роутер](router.md), [ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/esp32.md), [Клиент](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md), [Корень](index.html) и [Схема](../diagrams/d2/08.svg).\n"
        );
    }

    #[test]
    fn converts_github_alerts_with_localized_titles() {
        let src = "> [!WARNING]\n> Keep `BOT_TOKEN` out of logs.\n";
        let en = transform_github_alerts(src, BookLang::En);
        assert!(en.contains("relega-callout relega-callout--warning"));
        assert!(en.contains("<span>Warning</span>"));

        let ru = transform_github_alerts(src, BookLang::Ru);
        assert!(ru.contains("<span>Предупреждение</span>"));
    }

    #[test]
    fn decodes_percent_encoded_paths_and_rejects_malformed_hex() {
        assert_eq!(
            percent_decode_path("/ru/index.html").as_deref(),
            Some("/ru/index.html")
        );
        assert_eq!(
            percent_decode_path("/assets/my%20file.svg").as_deref(),
            Some("/assets/my file.svg")
        );
        assert_eq!(
            percent_decode_path("/%D1%80%D1%83/").as_deref(),
            Some("/ру/")
        );
        assert_eq!(percent_decode_path("/bad%2"), None);
        assert_eq!(percent_decode_path("/bad%ZZ"), None);
    }

    #[test]
    fn resolves_bilingual_routes_redirects_and_blocks_traversal() {
        let root = env::temp_dir().join(format!("relega-book-serve-test-{}", process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("ru")).expect("create ru dir");
        fs::create_dir_all(root.join("api/relega")).expect("create api dir");
        fs::write(root.join("index.html"), "en").expect("write en index");
        fs::write(root.join("404.html"), "en 404").expect("write en 404");
        fs::write(root.join("ru/index.html"), "ru").expect("write ru index");
        fs::write(root.join("ru/404.html"), "ru 404").expect("write ru 404");
        fs::write(root.join("ru/router.html"), "ru router").expect("write ru router");
        fs::write(root.join("api/relega/index.html"), "api").expect("write api index");

        assert_eq!(
            resolve_serve_target(&root, "/"),
            ServeTarget::File(root.join("index.html"))
        );
        assert_eq!(
            resolve_serve_target(&root, "/ru"),
            ServeTarget::Redirect(String::from("/ru/"))
        );
        assert_eq!(
            resolve_serve_target(&root, "/ru/"),
            ServeTarget::File(root.join("ru/index.html"))
        );
        assert_eq!(
            resolve_serve_target(&root, "/ru/router.html"),
            ServeTarget::File(root.join("ru/router.html"))
        );
        assert_eq!(
            resolve_serve_target(&root, "/api/"),
            ServeTarget::Redirect(String::from("/api/relega/index.html"))
        );
        assert_eq!(
            resolve_serve_target(&root, "/../Cargo.toml"),
            ServeTarget::NotFound(Some(root.join("404.html")))
        );
        assert_eq!(
            resolve_serve_target(&root, "/ru/missing.html"),
            ServeTarget::NotFound(Some(root.join("ru/404.html")))
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn maps_common_static_content_types() {
        assert_eq!(
            content_type_for(Path::new("index.html")),
            "text/html; charset=utf-8"
        );
        assert_eq!(
            content_type_for(Path::new("relega.css")),
            "text/css; charset=utf-8"
        );
        assert_eq!(
            content_type_for(Path::new("relega.js")),
            "application/javascript; charset=utf-8"
        );
        assert_eq!(
            content_type_for(Path::new("08-router.svg")),
            "image/svg+xml"
        );
        assert_eq!(content_type_for(Path::new("hero.jpg")), "image/jpeg");
        assert_eq!(content_type_for(Path::new("manrope.woff2")), "font/woff2");
        assert_eq!(
            content_type_for(Path::new("noext")),
            "application/octet-stream"
        );
    }
}
