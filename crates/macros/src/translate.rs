//! Compile-time checked `t!` and `t_plural!` localization proc-macros (zero-dependency).
//!
//! Reads locale files from `i18n.toml` (`locales_dir = "..."`, `default_locale = "..."`),
//! or defaults to `<CARGO_MANIFEST_DIR>/locales`, or accepts an explicit `dir = "..."`
//! prefix inside the macro call. Emits `const _: &[u8] = ::core::include_bytes!(...);` for
//! every discovered locale file so Cargo recompiles whenever translations change.
//!
//! Supports TOML (`.toml`), JSON (`.json`), and Fluent (`.ftl`) locale files.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::mem;
use std::path::{Path, PathBuf};
use std::str;

use proc_macro::{Literal, Span, TokenStream, TokenTree};

use crate::{Error, is_ident, parse_string_literal};

struct MacroCall {
    dir_override: Option<String>,
    crate_path: String,
    source_expr: String,
    key: String,
    key_span: Span,
    count_expr: Option<String>,
    args: Vec<(String, Span, String)>,
}

#[derive(Default)]
struct ParsedCatalog {
    files: Vec<PathBuf>,
    /// Key -> union of `{placeholder}` / `{$var}` names referenced across locales.
    keys: BTreeMap<String, BTreeSet<String>>,
    /// True if key came from an FTL message (which handles plurals directly on `key`).
    ftl_keys: BTreeSet<String>,
}

pub(crate) fn expand_translate(input: TokenStream, is_plural: bool) -> Result<TokenStream, Error> {
    let call = parse_call(input, is_plural)?;
    let catalog = load_catalog(call.dir_override.as_deref(), call.key_span)?;
    validate_call(&call, &catalog, is_plural)?;
    emit_code(&call, &catalog)
}

fn split_top_level_commas(input: TokenStream) -> Vec<(Vec<TokenTree>, Span)> {
    let mut parts = Vec::new();
    let mut current = Vec::new();
    let mut start_span = Span::call_site();
    for tok in input {
        if current.is_empty() {
            start_span = tok.span();
        }
        if matches!(&tok, TokenTree::Punct(p) if p.as_char() == ',') {
            parts.push((mem::take(&mut current), start_span));
        } else {
            current.push(tok);
        }
    }
    if !current.is_empty() {
        parts.push((current, start_span));
    }
    parts
}

fn tokens_to_string(tokens: &[TokenTree]) -> String {
    let mut stream = TokenStream::new();
    for tok in tokens {
        stream.extend([tok.clone()]);
    }
    stream.to_string()
}

fn parse_named_kv(tokens: &[TokenTree]) -> Option<(String, Span, &[TokenTree])> {
    if tokens.len() >= 3
        && let TokenTree::Ident(key) = &tokens[0]
        && matches!(&tokens[1], TokenTree::Punct(p) if p.as_char() == '=')
    {
        return Some((key.to_string(), key.span(), &tokens[2..]));
    }
    None
}

fn parse_call(input: TokenStream, is_plural: bool) -> Result<MacroCall, Error> {
    let parts = split_top_level_commas(input);
    let mut idx = 0_usize;
    let mut dir_override = None;
    let mut crate_path = String::from("::relega_core");

    // Optional leading named options: `dir = "locales"`, `crate = relega`
    while idx < parts.len() {
        let (ref toks, span) = parts[idx];
        if let Some((name, _, val_toks)) = parse_named_kv(toks) {
            if name == "dir" {
                if val_toks.len() != 1 {
                    return Err((span, "expected string literal for `dir = \"...\"`"));
                }
                dir_override = Some(parse_string_literal(&val_toks[0])?);
                idx += 1;
                continue;
            }
            if name == "crate" {
                let path = tokens_to_string(val_toks);
                if path.is_empty() {
                    return Err((span, "expected module path for `crate = ...`"));
                }
                crate_path = path;
                idx += 1;
                continue;
            }
        }
        break;
    }

    let Some((src_toks, _)) = parts.get(idx) else {
        return Err((
            Span::call_site(),
            "expected translator/scope expression as first argument",
        ));
    };
    let source_expr = tokens_to_string(src_toks);
    idx += 1;

    let Some((key_toks, key_span)) = parts.get(idx) else {
        return Err((Span::call_site(), "expected translation key string literal"));
    };
    if key_toks.len() != 1 {
        return Err((*key_span, "translation key must be a string literal"));
    }
    let key = parse_string_literal(&key_toks[0])?;
    let key_span = key_toks[0].span();
    idx += 1;

    let count_expr = if is_plural {
        let Some((cnt_toks, _)) = parts.get(idx) else {
            return Err((
                key_span,
                "t_plural! requires a count expression after the translation key",
            ));
        };
        idx += 1;
        Some(tokens_to_string(cnt_toks))
    } else {
        None
    };

    let mut args = Vec::new();
    for (toks, span) in &parts[idx..] {
        if toks.is_empty() {
            continue;
        }
        if let Some((arg_name, arg_span, val_toks)) = parse_named_kv(toks) {
            let val_expr = tokens_to_string(val_toks);
            if val_expr.is_empty() {
                return Err((arg_span, "expected value expression after `=`"));
            }
            args.push((arg_name, arg_span, val_expr));
        } else if toks.len() == 1 && is_ident(toks.first(), &tokens_to_string(toks)) {
            // Shorthand `t!(tr, "hi", name)` == `name = name`
            let arg_name = tokens_to_string(toks);
            args.push((arg_name.clone(), *span, arg_name));
        } else {
            return Err((*span, "expected `arg = value` or shorthand `arg`"));
        }
    }

    Ok(MacroCall {
        dir_override,
        crate_path,
        source_expr,
        key,
        key_span,
        count_expr,
        args,
    })
}

fn load_catalog(dir_override: Option<&str>, span: Span) -> Result<ParsedCatalog, Error> {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .map_err(|_| (span, "CARGO_MANIFEST_DIR is not set"))?;

    let locales_dir = if let Some(explicit) = dir_override {
        let p = PathBuf::from(explicit);
        if p.is_absolute() {
            p
        } else {
            manifest_dir.join(p)
        }
    } else {
        resolve_dir_from_config(&manifest_dir)
    };

    if !locales_dir.is_dir() {
        return Err((
            span,
            "i18n locales directory not found (configure `locales_dir` in i18n.toml, create `locales/`, or pass `dir = \"...\"`)",
        ));
    }

    let mut files = Vec::new();
    let entries =
        fs::read_dir(&locales_dir).map_err(|_| (span, "failed to read i18n locales directory"))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && let Some(ext) = path.extension().and_then(|e| e.to_str())
            && matches!(ext, "toml" | "json" | "ftl")
        {
            files.push(path);
        }
    }
    files.sort();
    if files.is_empty() {
        return Err((
            span,
            "i18n locales directory contains no .toml, .json, or .ftl files",
        ));
    }

    let mut catalog = ParsedCatalog {
        files: files.clone(),
        keys: BTreeMap::new(),
        ftl_keys: BTreeSet::new(),
    };

    for path in &files {
        let content = fs::read_to_string(path).map_err(|_| {
            (
                span,
                "failed to read locale file for compile-time validation",
            )
        })?;
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        match ext {
            "toml" => parse_toml_keys(&content, &mut catalog.keys, span)?,
            "json" => parse_json_keys(&content, &mut catalog.keys, span)?,
            "ftl" => parse_ftl_keys(&content, &mut catalog.keys, &mut catalog.ftl_keys),
            _ => {}
        }
    }

    Ok(catalog)
}

fn resolve_dir_from_config(manifest_dir: &Path) -> PathBuf {
    let config_path = manifest_dir.join("i18n.toml");
    if let Ok(content) = fs::read_to_string(&config_path) {
        let mut parsed = BTreeMap::new();
        if parse_toml_keys_raw(&content, &mut parsed).is_ok()
            && let Some(dir) = parsed
                .get("locales_dir")
                .or_else(|| parsed.get("i18n.locales_dir"))
        {
            return manifest_dir.join(dir);
        }
    }
    manifest_dir.join("locales")
}

fn validate_call(call: &MacroCall, catalog: &ParsedCatalog, is_plural: bool) -> Result<(), Error> {
    let required: BTreeSet<String> = if is_plural {
        let mut found = false;
        let mut placeholders = BTreeSet::new();
        if catalog.ftl_keys.contains(&call.key)
            && let Some(vars) = catalog.keys.get(&call.key)
        {
            found = true;
            placeholders.extend(vars.iter().cloned());
        }
        for suffix in ["one", "few", "many", "other", "zero", "two"] {
            let k = format!("{}.{suffix}", call.key);
            if let Some(vars) = catalog.keys.get(&k) {
                found = true;
                placeholders.extend(vars.iter().cloned());
            }
        }
        if !found {
            return Err((
                call.key_span,
                "unknown plural translation key (neither `<key>.other` nor Fluent `<key>` found in locale files)",
            ));
        }
        placeholders
    } else {
        let Some(vars) = catalog.keys.get(&call.key) else {
            return Err((
                call.key_span,
                "unknown translation key (not found in any locale file)",
            ));
        };
        vars.clone()
    };

    let mut provided = BTreeSet::new();
    for (arg_name, arg_span, _) in &call.args {
        if !provided.insert(arg_name.clone()) {
            return Err((*arg_span, "duplicate translation argument"));
        }
        if !(required.contains(arg_name) || (is_plural && arg_name == "count")) {
            return Err((
                *arg_span,
                "unknown placeholder argument not referenced by this translation key",
            ));
        }
    }

    for needed in &required {
        if is_plural && needed == "count" {
            continue;
        }
        if !provided.contains(needed) {
            return Err((
                call.key_span,
                "missing required placeholder argument for this translation key",
            ));
        }
    }

    Ok(())
}

fn emit_code(call: &MacroCall, catalog: &ParsedCatalog) -> Result<TokenStream, Error> {
    let root = &call.crate_path;
    let key_lit = Literal::string(&call.key);

    let mut includes = String::new();
    for file in &catalog.files {
        let path_lit = Literal::string(&file.to_string_lossy());
        let _ = writeln!(
            includes,
            "const _: &[u8] = ::core::include_bytes!({path_lit});"
        );
    }

    let mut bindings = String::new();
    let mut slice_items = String::new();
    for (idx, (name, _, expr)) in call.args.iter().enumerate() {
        let name_lit = Literal::string(name);
        let _ = writeln!(
            bindings,
            "let __arg_{idx} = {root}::translate::arg_to_string(&({expr}));"
        );
        let _ = write!(slice_items, "({name_lit}, __arg_{idx}.as_str()),");
    }

    let src = &call.source_expr;
    let invoke = if let Some(count_expr) = &call.count_expr {
        format!(
            "{root}::translate::TranslateSource::translate_count_with(&({src}), {key_lit}, ({count_expr}) as i64, &[{slice_items}])"
        )
    } else {
        format!(
            "{root}::translate::TranslateSource::translate_with(&({src}), {key_lit}, &[{slice_items}])"
        )
    };

    let code = format!(
        "{{
            {includes}
            {bindings}
            {invoke}
        }}"
    );
    code.parse()
        .map_err(|_| (call.key_span, "failed to emit translation call"))
}

// ---------------------------------------------------------------------------
// Zero-dependency TOML, JSON, and Fluent (.ftl) extractors
// ---------------------------------------------------------------------------

fn extract_brace_placeholders(template: &str) -> BTreeSet<String> {
    let mut vars = BTreeSet::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            break;
        };
        let inside = &after[..close];
        if let Some(nested) = inside.find('{') {
            rest = &after[nested..];
            continue;
        }
        let name = inside.trim();
        if !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            vars.insert(name.to_owned());
        }
        rest = &after[close + 1..];
    }
    vars
}

fn parse_toml_keys(
    content: &str,
    out: &mut BTreeMap<String, BTreeSet<String>>,
    span: Span,
) -> Result<(), Error> {
    let mut raw = BTreeMap::new();
    parse_toml_keys_raw(content, &mut raw)
        .map_err(|()| (span, "failed to parse TOML locale file"))?;
    for (k, v) in raw {
        out.entry(k)
            .or_default()
            .extend(extract_brace_placeholders(&v));
    }
    Ok(())
}

fn parse_toml_keys_raw(content: &str, out: &mut BTreeMap<String, String>) -> Result<(), ()> {
    let mut section = String::new();
    let mut lines = content.lines().peekable();
    while let Some(raw_line) = lines.next() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && !line.starts_with("[[") {
            let Some(end) = line.find(']') else {
                return Err(());
            };
            line[1..end]
                .trim()
                .trim_matches('"')
                .clone_into(&mut section);
            continue;
        }
        let Some((lhs, rhs)) = line.split_once('=') else {
            continue;
        };
        let key_part = lhs.trim().trim_matches('"').trim_matches('\'');
        if key_part.is_empty() {
            continue;
        }
        let full_key = if section.is_empty() {
            key_part.to_owned()
        } else {
            format!("{section}.{key_part}")
        };
        let mut rhs_trim = rhs.trim();
        let value = if let Some(after) = rhs_trim.strip_prefix("\"\"\"") {
            let mut acc = String::new();
            if let Some(end) = after.find("\"\"\"") {
                acc.push_str(&after[..end]);
            } else {
                acc.push_str(after);
                for next in lines.by_ref() {
                    if let Some(end) = next.find("\"\"\"") {
                        acc.push('\n');
                        acc.push_str(&next[..end]);
                        break;
                    }
                    acc.push('\n');
                    acc.push_str(next);
                }
            }
            acc
        } else if rhs_trim.starts_with('"') {
            parse_quoted_str(rhs_trim, '"')?
        } else if rhs_trim.starts_with('\'') {
            parse_quoted_str(rhs_trim, '\'')?
        } else {
            if let Some(comment) = rhs_trim.find('#') {
                rhs_trim = rhs_trim[..comment].trim();
            }
            rhs_trim.to_owned()
        };
        out.insert(full_key, value);
    }
    Ok(())
}

fn parse_quoted_str(s: &str, quote: char) -> Result<String, ()> {
    let mut chars = s.chars();
    if chars.next() != Some(quote) {
        return Err(());
    }
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        if ch == quote {
            return Ok(out);
        }
        if quote == '"' && ch == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => return Err(()),
            }
        } else {
            out.push(ch);
        }
    }
    Err(())
}

fn parse_json_keys(
    content: &str,
    out: &mut BTreeMap<String, BTreeSet<String>>,
    span: Span,
) -> Result<(), Error> {
    let mut cursor = JsonCursor {
        bytes: content.as_bytes(),
        pos: 0,
    };
    cursor.skip_ws();
    let mut raw = BTreeMap::new();
    cursor
        .parse_object("", &mut raw)
        .map_err(|()| (span, "failed to parse JSON locale file"))?;
    for (k, v) in raw {
        out.entry(k)
            .or_default()
            .extend(extract_brace_placeholders(&v));
    }
    Ok(())
}

struct JsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl JsonCursor<'_> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_object(&mut self, prefix: &str, out: &mut BTreeMap<String, String>) -> Result<(), ()> {
        self.skip_ws();
        if self.peek() != Some(b'{') {
            return Err(());
        }
        self.pos += 1;
        loop {
            self.skip_ws();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                return Ok(());
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(());
            }
            self.pos += 1;
            self.skip_ws();
            let full_key = if prefix.is_empty() {
                key
            } else {
                format!("{prefix}.{key}")
            };
            match self.peek() {
                Some(b'{') => self.parse_object(&full_key, out)?,
                Some(b'"') => {
                    let val = self.parse_string()?;
                    out.insert(full_key, val);
                }
                _ => {
                    let scalar = self.skip_primitive()?;
                    out.insert(full_key, scalar);
                }
            }
            self.skip_ws();
            if self.peek() == Some(b',') {
                self.pos += 1;
            } else if self.peek() == Some(b'}') {
                self.pos += 1;
                return Ok(());
            } else {
                return Err(());
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, ()> {
        if self.peek() != Some(b'"') {
            return Err(());
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'"' {
                return Ok(out);
            }
            if b == b'\\' {
                let esc = *self.bytes.get(self.pos).ok_or(())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hex = str::from_utf8(self.bytes.get(self.pos..self.pos + 4).ok_or(())?)
                            .map_err(|_| ())?;
                        let code = u32::from_str_radix(hex, 16).map_err(|_| ())?;
                        self.pos += 4;
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                    }
                    _ => return Err(()),
                }
            } else if b < 0x80 {
                out.push(char::from(b));
            } else {
                let start = self.pos - 1;
                let rest = str::from_utf8(&self.bytes[start..]).map_err(|_| ())?;
                let ch = rest.chars().next().ok_or(())?;
                out.push(ch);
                self.pos = start + ch.len_utf8();
            }
        }
        Err(())
    }

    fn skip_primitive(&mut self) -> Result<String, ()> {
        let start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if matches!(b, b',' | b'}' | b']') || b.is_ascii_whitespace() {
                break;
            }
            self.pos += 1;
        }
        str::from_utf8(&self.bytes[start..self.pos])
            .map(str::to_owned)
            .map_err(|_| ())
    }
}

/// Compact zero-dependency Fluent (`.ftl`) message ID and `$variable` scanner.
fn parse_ftl_keys(
    content: &str,
    out: &mut BTreeMap<String, BTreeSet<String>>,
    ftl_keys: &mut BTreeSet<String>,
) {
    let mut current_id: Option<String> = None;
    let mut current_body = String::new();

    let flush = |id: &mut Option<String>,
                 body: &mut String,
                 out: &mut BTreeMap<String, BTreeSet<String>>,
                 ftl_keys: &mut BTreeSet<String>| {
        if let Some(key) = id.take() {
            let vars = extract_ftl_vars(body);
            out.entry(key.clone()).or_default().extend(vars);
            ftl_keys.insert(key);
            body.clear();
        }
    };

    for line in content.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            continue;
        }
        if !line.starts_with(' ') && !line.starts_with('\t') && !trimmed.is_empty() {
            // New top-level message (`id = ...`) or term (`-term = ...`; skip terms).
            flush(&mut current_id, &mut current_body, out, ftl_keys);
            if trimmed.starts_with('-') {
                continue;
            }
            if let Some((lhs, rhs)) = line.split_once('=') {
                let id = lhs.trim();
                if !id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    current_id = Some(id.to_owned());
                    current_body.push_str(rhs);
                    current_body.push('\n');
                }
            }
        } else if current_id.is_some() {
            current_body.push_str(line);
            current_body.push('\n');
        }
    }
    flush(&mut current_id, &mut current_body, out, ftl_keys);
}

fn extract_ftl_vars(body: &str) -> BTreeSet<String> {
    let mut vars = BTreeSet::new();
    let bytes = body.as_bytes();
    let mut i = 0_usize;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'-')
            {
                end += 1;
            }
            if end > start
                && let Ok(name) = str::from_utf8(&bytes[start..end])
            {
                vars.insert(name.to_owned());
            }
            i = end;
        } else {
            i += 1;
        }
    }
    vars
}
